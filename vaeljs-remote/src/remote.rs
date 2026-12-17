//! HTTPS module transport and the user-profile module cache.
//!
//! Remote loading is opt-in per runtime; a default runtime never performs a
//! network request. When enabled, only `https:` URLs are accepted here. A
//! `gh:` or `github:` specifier is normalized to one such URL first
//! ([`crate::github`]), so this client sees the same HTTPS request and applies
//! the same policy. `http:`, `data:`, `blob:`, and `file:` are not remote
//! transports.
//!
//! The client is deliberately small:
//!
//! - When the `network` feature is enabled, TLS is provided by the reviewed
//!   `rustls` backend through `ureq`, with the Mozilla root store bundled by
//!   `webpki-roots`. No native or user root store is consulted.
//! - By default (`fetch` and `fetch_entry`), no cookies, authorization
//!   header, referrer, proxy from the environment, or client certificate is
//!   sent. A URL with a username or password is rejected before a request is
//!   made, so a credential cannot be forwarded by accident.
//! - Callers that perform explicit HTTPS registry authentication
//!   (`fetch_with_authorization` / `fetch_with_scoped_authorization`) may
//!   attach an `Authorization` header to the initial HTTPS request; in that
//!   mode the shared unauthenticated HTTP cache is bypassed completely, and
//!   `Authorization` is stripped on any cross-origin redirect or any redirect
//!   rejected by the caller's scope predicate.
//! - Redirects are followed by vaeljs, not by the HTTP client, so every hop is
//!   checked. The target must be `https:`, credential-free, and within the
//!   configured redirect limit. Cross-origin HTTPS redirects are allowed;
//!   default fetches carry no credential, cookie, or referrer, and
//!   authenticated fetches strip `Authorization` before following them.
//! - Idle connection pooling is disabled. `ureq` may otherwise reuse or retry a
//!   request on a pooled connection; every actual request must count against the
//!   request budget.
//! - The body is streamed with a byte limit and the whole fetch, including every
//!   redirect and the body, is bounded by one deadline. A declared
//!   `Content-Length` above the limit fails before the body is read.
//!
//! Downloaded modules are cached by default in one user-profile package
//! directory, `$XDG_CACHE_HOME/vaeljs/packages` or `$HOME/.cache/vaeljs/packages`
//! (`%USERPROFILE%\.cache\vaeljs\packages` on Windows). The cache key is the
//! SHA-256 of the canonical URL including its query, so a URL query never
//! appears as a file name and two URLs that differ by query are cached
//! separately. A body is written to a temporary file in the cache directory and
//! atomically renamed into place, so concurrent processes cannot publish a
//! partial entry.
//!
//! Cached responses are reused while `Cache-Control: max-age` says they are
//! fresh. Freshness includes the upstream `Age` and `Date` values, so a
//! response that was already old when it arrived is stale immediately. A stale
//! entry is revalidated with `If-None-Match` and `If-Modified-Since` when the
//! server supplied validators; a `304` reuses the cached body and recomputes
//! its age from the `304` headers. An entry with no freshness lifetime is
//! always revalidated. `Cache-Control: no-store` does not store the body; it
//! publishes an absent-entry tombstone so a slower older `200` cannot resurrect
//! the resource. `no-cache` forces revalidation.
//!
//! Each entry records the body length and SHA-256 digest; a mismatch or a
//! truncation is a cache miss, not an executable body. Header and metadata
//! lines are bounded, one file handle is used per read, the body length is
//! checked before allocation, and a body followed by extra bytes is rejected.
//! Publications are serialized by a per-key lock file. Each request receives a
//! monotonic per-key revision from a revision file updated under that lock, so
//! ordering does not depend on the wall clock. A separate representation
//! identity combines the validator (when present) with the actual body digest,
//! so a weak ETag shared by different bytes is not treated as the same
//! representation. A `200` publishes only when its request revision is newer than
//! the current entry, redirect pointer, or tombstone; a `304` publishes only
//! when the current representation still matches and its request revision is not
//! older; and `no-store` publishes an absent-entry tombstone. Lock acquisition
//! for revision allocation and publication is capped at 250 ms (`CACHE_LOCK_BUDGET`)
//! and at the remaining fetch deadline: with a longer deadline, a held or stale
//! lock skips the cache operation and the fetch continues to the network; when
//! the remaining deadline is at or below the cap, the lock may consume all of
//! it and the fetch times out before the transport is contacted.
//!
//! This detects corruption, torn writes, and lost-update races, not an
//! adversary who can write both the metadata and the body in the user's cache
//! directory. There is no signature or content-addressed store, so the cache
//! does not pin a version or provide integrity beyond transport TLS and those
//! consistency checks. A cache read or write failure is ignored: the module is
//! fetched and the program continues. Openness of the cache directory is the
//! user's responsibility.
//!
//! By default, resolved network addresses are checked against private,
//! loopback, link-local, metadata, and unspecified IP ranges (`127.0.0.0/8`,
//! `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `169.254.0.0/16`,
//! `0.0.0.0/8`, `::1`, `fc00::/7`, `fe80::/10`, and IPv4-mapped IPv6) and
//! pinned per connection to prevent SSRF and DNS rebinding (opt-in escape hatch
//! via [`RemoteOptions::with_allow_private_ips`]). Remote code has the same
//! authority as local code once it runs; it is not a sandbox. The cache is an
//! internal part of module loading; vaeljs exposes no `fetch`-style API and no
//! way for JavaScript to read the cache.
//!
//! Offline callers can use [`Cache::load_offline`] to read and SHA-256-verify
//! cached entries without taking write locks, without consulting `max-age`
//! freshness expiry, and without any network dependency, while still honoring
//! `.tomb` tombstones and bounded redirect-pointer cache records (`.redir`).

use std::collections::BTreeSet;
use std::fs::File;
use std::fs::OpenOptions;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Read;
use std::io::Write;
#[cfg(any(feature = "network", test))]
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use sha2::Digest;
use sha2::Sha256;
use url::Url;

/// Default maximum size of one remote module body.
pub const DEFAULT_MAX_MODULE_BYTES: usize = 16 * 1024 * 1024;
/// Default maximum number of redirects followed for one module.
pub const DEFAULT_MAX_REDIRECTS: u32 = 5;
/// Default deadline for one module fetch, including redirects and the body.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
/// Default maximum number of distinct modules fetched by one runtime.
const DEFAULT_MAX_REMOTE_MODULES: usize = 256;
/// Default maximum aggregate remote body bytes loaded by one runtime.
const DEFAULT_MAX_TOTAL_BYTES: usize = 64 * 1024 * 1024;
const DEFAULT_NPM_MAX_TOTAL_BYTES: usize = 128 * 1024 * 1024;
/// Default maximum HTTP requests one runtime may make, including retries and
/// redirects.
const DEFAULT_MAX_REQUESTS: usize = 512;
/// Longest a cache lock may delay one fetch, independent of the fetch deadline.
const CACHE_LOCK_BUDGET: Duration = Duration::from_millis(250);
/// The first line of a cache entry.
const CACHE_MAGIC: &str = "vaeljs-remote-cache 5";
/// The first line of an absent-entry tombstone.
const TOMBSTONE_MAGIC: &str = "vaeljs-remote-tombstone 5";
/// The first line of a redirect-pointer cache record.
const REDIRECT_MAGIC: &str = "vaeljs-remote-redirect 5";
/// Largest metadata block accepted from a cache entry or redirect record.
const MAX_META_BYTES: usize = 64 * 1024;

/// Failure returned by the remote module client, URL validator, or offline
/// cache reader.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RemoteError {
    /// The URL does not use `https:`.
    #[error("only https: module URLs are supported; `{scheme}` is not")]
    UnsupportedScheme { scheme: String },

    /// The URL carries a username or password.
    #[error("module URLs with a username or password are not supported")]
    CredentialsNotSupported,

    /// The URL has no host.
    #[error("the module URL has no host")]
    MissingHost,

    /// The configured timeout is zero.
    #[error("the remote timeout is zero")]
    ZeroTimeout,

    /// The configured timeout overflows `Instant`.
    #[error("the remote timeout is too large")]
    TimeoutOverflow,

    /// The fetch deadline expired before a response arrived.
    #[error("timed out fetching {url}")]
    FetchTimedOut { url: String },

    /// The fetch deadline expired while reading the response body.
    #[error("timed out reading the module body from {url}")]
    BodyTimedOut { url: String },

    /// The distinct module budget was exhausted.
    #[error("the remote module graph exceeds the {limit} module limit")]
    ModuleLimitExceeded { limit: usize },

    /// The HTTP request budget was exhausted.
    #[error("the remote module graph exceeds the {limit} request limit")]
    RequestLimitExceeded { limit: usize },

    /// The aggregate remote body byte budget was exhausted.
    #[error("the remote module graph exceeds the {limit} byte total limit")]
    TotalByteLimitExceeded { limit: usize },

    /// The diagnostic-redaction URL table reached the module limit.
    #[error("cannot retain another remote module URL for diagnostic redaction")]
    RedactionLimitExceeded,

    /// The underlying transport returned an error.
    #[error("request for {url} failed: {reason}")]
    RequestFailed { url: String, reason: String },

    /// The server returned `304 Not Modified` without a cached body.
    #[error("HTTP 304 from {url} without a cached module")]
    UnexpectedNotModified { url: String },

    /// A `3xx` redirect response lacked a `Location` header.
    #[error("HTTP {status} from {url} has no Location header")]
    MissingRedirectLocation { status: u16, url: String },

    /// Redirect traversal exceeded the configured hop bound.
    #[error("too many redirects fetching {url}; the limit is {limit}")]
    TooManyRedirects { url: String, limit: u32 },

    /// Cached redirect pointers formed a cycle.
    #[error("redirect loop detected while resolving {url}")]
    RedirectLoop { url: String },

    /// A redirect `Location` could not be resolved against the current URL.
    #[error("cannot resolve the redirect location from {url}: {reason}")]
    InvalidRedirectLocation { url: String, reason: String },

    /// A redirect targeted a non-`https:` scheme.
    #[error("refusing a redirect to a `{scheme}` URL; remote modules require https:")]
    RedirectUnsupportedScheme { scheme: String },

    /// A redirect target carried credentials.
    #[error("refusing a redirect URL with a username or password")]
    RedirectCredentialsNotSupported,

    /// A redirect target had no host.
    #[error("refusing a redirect URL with no host")]
    RedirectMissingHost,

    /// The server returned a non-2xx/3xx HTTP status code.
    #[error("HTTP {status} from {url}")]
    HttpStatus { status: u16, url: String },

    /// The declared `Content-Length` exceeded the module or graph byte limit.
    #[error(
        "module body from {url} declares {declared} bytes, above the {limit} byte {budget_label}"
    )]
    DeclaredLengthExceeded {
        url: String,
        declared: u64,
        limit: usize,
        budget_label: &'static str,
    },

    /// Reading the response stream failed.
    #[error("cannot read the module body from {url}: {reason}")]
    BodyReadFailed { url: String, reason: String },

    /// Streaming the response body exceeded the module or graph byte limit.
    #[error("module body from {url} is larger than the {limit} byte {budget_label}")]
    BodyLimitExceeded {
        url: String,
        limit: usize,
        budget_label: &'static str,
    },
}

/// Limits and cache settings for remote module fetches.
///
/// Create one with [`RemoteOptions::new`] and adjust it with the `with_*`
/// methods. The defaults are a 30-second per-module deadline, a 16 MiB body
/// limit, a 64 MiB aggregate byte limit, 256 remote modules, 512 HTTP requests,
/// five redirects per module, and the user-profile package cache. These are
/// resource bounds, not permissions:
/// enabling remote loading is the permission decision. There is no aggregate
/// wall-clock deadline; each module fetch has its own.
#[derive(Clone, Debug)]
pub struct RemoteOptions {
    timeout: Duration,
    max_module_bytes: usize,
    max_total_bytes: Option<usize>,
    max_remote_modules: usize,
    max_requests: usize,
    max_redirects: u32,
    cache_dir: Option<PathBuf>,
    allow_private_ips: bool,
}

impl Default for RemoteOptions {
    fn default() -> Self {
        Self {
            timeout: DEFAULT_TIMEOUT,
            max_module_bytes: DEFAULT_MAX_MODULE_BYTES,
            max_total_bytes: None,
            max_remote_modules: DEFAULT_MAX_REMOTE_MODULES,
            max_requests: DEFAULT_MAX_REQUESTS,
            max_redirects: DEFAULT_MAX_REDIRECTS,
            cache_dir: default_cache_dir(),
            allow_private_ips: false,
        }
    }
}

impl RemoteOptions {
    /// Returns the default limits and the user-profile cache directory.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the deadline for one module fetch.
    ///
    /// The deadline covers every redirect and reading one module's body. It is
    /// not a deadline for the whole module graph: code can keep running and
    /// dynamically import more modules, each with its own deadline, until the
    /// aggregate module or byte limit is reached. A zero duration makes every
    /// fetch fail immediately. DNS resolution may exceed it because the resolver
    /// API cannot be interrupted.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Sets the largest accepted module body, in bytes.
    ///
    /// A body exactly this size is accepted; one byte more is rejected. A zero
    /// limit rejects every non-empty module.
    pub fn with_max_module_bytes(mut self, max_module_bytes: usize) -> Self {
        self.max_module_bytes = max_module_bytes;
        self
    }

    /// Sets the aggregate remote body limit for one runtime, in bytes.
    ///
    /// An explicit limit replaces the separate default npm budget of 128 MiB
    /// of cold registry body transfers (excluding cache replays). The explicit
    /// limit is shared by remote modules and npm registry responses, and
    /// counts accepted bodies including cache replays and entry modules. A
    /// zero limit rejects every non-empty body.
    pub fn with_max_total_bytes(mut self, max_total_bytes: usize) -> Self {
        self.max_total_bytes = Some(max_total_bytes);
        self
    }

    /// Sets how many distinct remote modules one runtime may load.
    ///
    /// The entry module counts. A zero limit rejects the remote entry before
    /// an engine loads it.
    pub fn with_max_remote_modules(mut self, max_remote_modules: usize) -> Self {
        self.max_remote_modules = max_remote_modules;
        self
    }

    /// Sets the maximum number of HTTP requests one runtime may make.
    ///
    /// Every network request counts, including retries of the same URL and each
    /// redirect hop. Cache hits do not count. A failed entry preflight refunds
    /// its module/byte/redaction charge but not the request it already spent; a
    /// runtime that exhausts this budget needs a new client to renew it. A
    /// zero limit refuses all network requests.
    pub fn with_max_requests(mut self, max_requests: usize) -> Self {
        self.max_requests = max_requests;
        self
    }

    /// Sets how many redirects one module fetch may follow.
    ///
    /// Zero refuses every redirect. The limit counts redirect *responses*, so a
    /// value of five permits a chain of five and rejects a sixth.
    pub fn with_max_redirects(mut self, max_redirects: u32) -> Self {
        self.max_redirects = max_redirects;
        self
    }

    /// Uses `dir` for the module cache.
    ///
    /// The directory is created on the first successful download. Point it at a
    /// private location. Relative paths are used as given and depend on the
    /// process working directory. An empty path is not special.
    pub fn with_cache_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.cache_dir = Some(dir.into());
        self
    }

    /// Disables the module cache.
    ///
    /// Every remote fetch then uses the network, and no cache directory is read
    /// or written.
    pub fn without_cache(mut self) -> Self {
        self.cache_dir = None;
        self
    }

    /// Returns the deadline for one module fetch.
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// Returns the largest accepted module body, in bytes.
    pub fn max_module_bytes(&self) -> usize {
        self.max_module_bytes
    }

    /// Returns the aggregate remote body limit in bytes (64 MiB by default).
    ///
    /// Without an explicit override, npm uses a separate 128 MiB cold registry
    /// transfer budget, excluding cache replays. An explicit limit is shared
    /// by remote modules and npm and includes cache replays. Use
    /// [`Self::explicit_max_total_bytes`] when copying the override.
    pub fn max_total_bytes(&self) -> usize {
        self.max_total_bytes.unwrap_or(DEFAULT_MAX_TOTAL_BYTES)
    }

    /// Returns the explicit shared byte limit, or `None` to keep the defaults
    /// (including the separate cold npm budget).
    pub fn explicit_max_total_bytes(&self) -> Option<usize> {
        self.max_total_bytes
    }

    /// Returns how many distinct remote modules one runtime may load.
    pub fn max_remote_modules(&self) -> usize {
        self.max_remote_modules
    }

    /// Returns the maximum number of HTTP requests one runtime may make.
    pub fn max_requests(&self) -> usize {
        self.max_requests
    }

    /// Returns how many redirects one module fetch may follow.
    pub fn max_redirects(&self) -> u32 {
        self.max_redirects
    }

    /// Returns the cache directory, or `None` when caching is disabled.
    pub fn cache_dir(&self) -> Option<&Path> {
        self.cache_dir.as_deref()
    }

    /// Configures whether connections to private, loopback, link-local, or
    /// metadata IP addresses are permitted (defaults to `false`).
    ///
    /// Leaving this `false` blocks SSRF against internal network services and
    /// cloud metadata endpoints (`127.0.0.0/8`, `10.0.0.0/8`, `172.16.0.0/12`,
    /// `192.168.0.0/16`, `169.254.0.0/16`, `0.0.0.0/8`, `::1`, `fc00::/7`,
    /// `fe80::/10`, and IPv4-mapped IPv6). Enable only for trusted local
    /// development servers or integration tests.
    pub fn with_allow_private_ips(mut self, allow: bool) -> Self {
        self.allow_private_ips = allow;
        self
    }

    /// Returns whether connections to private/loopback IP addresses are allowed.
    pub fn allow_private_ips(&self) -> bool {
        self.allow_private_ips
    }
}

/// Returns the default cache directory for this user profile.
///
/// It honors `XDG_CACHE_HOME` when set to an absolute path, giving
/// `$XDG_CACHE_HOME/vaeljs/packages`. Otherwise it is
/// `$HOME/.cache/vaeljs/packages`, or `%USERPROFILE%\.cache\vaeljs\packages` when
/// `HOME` is absent. Without any of these variables there is no default cache
/// directory and remote loading proceeds without a cache.
fn default_cache_dir() -> Option<PathBuf> {
    cache_dir_from(
        std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from),
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from),
    )
}

/// Resolves the cache directory from the two environment values.
///
/// A relative `XDG_CACHE_HOME` is ignored, as the XDG base-directory
/// specification requires. This is separate from [`default_cache_dir`] so the
/// rule can be tested without changing the process environment.
fn cache_dir_from(cache_home: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    if let Some(cache_home) = cache_home
        && cache_home.is_absolute()
    {
        return Some(cache_home.join("vaeljs").join("packages"));
    }
    home.map(|home| home.join(".cache").join("vaeljs").join("packages"))
}

/// A fetched module body and the URL it was finally read from.
#[derive(Debug)]
pub struct FetchedModule {
    /// The response body bytes.
    pub body: Vec<u8>,
    /// The URL of the final response, after any redirects and without a
    /// fragment. It differs from the requested URL when a redirect was
    /// followed.
    pub final_url: Url,
    /// Whether this fetch consumed a new distinct module slot.
    pub module_charged: bool,
    /// The final response `Content-Type`, when the transport reported one.
    ///
    /// Absent for a cache entry written before content types were stored, and
    /// for a test transport that does not set one. A JSON type must not be
    /// executed as JavaScript.
    pub content_type: Option<String>,
}

/// A verified module read offline from the disk cache.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfflineModule {
    /// The verified cached body bytes.
    pub body: Vec<u8>,
    /// The canonical final URL after resolving any cached redirect pointers.
    pub final_url: Url,
}

/// One completed HTTP response whose body has already been read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawHttpResponse {
    /// The HTTP status code.
    pub status: u16,
    /// The `Location` header, when present.
    pub location: Option<String>,
    /// The response body, bounded by the caller's byte cap.
    pub body: Vec<u8>,
}

/// One HTTP response, with an unread body.
pub struct RemoteResponse {
    /// The HTTP status code.
    pub status: u16,
    /// The `Location` header, when present.
    pub location: Option<String>,
    /// The declared `Content-Length`, when present and parseable.
    pub declared_length: Option<u64>,
    /// The `ETag` header, when present.
    pub etag: Option<String>,
    /// The `Last-Modified` header, when present.
    pub last_modified: Option<String>,
    /// The `Cache-Control` header, when present.
    pub cache_control: Option<String>,
    /// The `Date` header, when present.
    pub date: Option<String>,
    /// The `Age` header, when present.
    pub age: Option<String>,
    /// The `Content-Type` header, when present.
    ///
    /// This is the raw header value, including parameters. Callers that match a
    /// media type must parse it; the transport does not classify the body.
    /// Absent when the response had no `Content-Type` header.
    pub content_type: Option<String>,
    /// The response body, read lazily so the caller can bound it.
    pub body: Box<dyn Read + Send>,
}

/// One request, including the validators for a conditional GET.
///
/// `#[non_exhaustive]` so a later field does not break downstream struct
/// literals. This crate constructs requests; transports read the public fields.
#[non_exhaustive]
pub struct RemoteRequest<'a> {
    /// The URL to request, without a fragment.
    pub url: &'a Url,
    /// The time left before the fetch deadline.
    pub timeout: Duration,
    /// An `If-None-Match` value, when a stale cache entry has an ETag.
    pub if_none_match: Option<&'a str>,
    /// An `If-Modified-Since` value, when a stale cache entry has one.
    pub if_modified_since: Option<&'a str>,
    /// Optional `Authorization` header value for HTTPS registry requests.
    pub authorization: Option<&'a str>,
    /// Optional `Accept` header value.
    ///
    /// Sent on the initial request and on every conditional revalidation
    /// (`If-None-Match` / `If-Modified-Since`) of a cached representation, so
    /// the validator matches the representation that was stored. `None` sends
    /// no `Accept` header and keeps the historical URL-only cache key, so
    /// entries written before `Accept` was part of the identity still hit.
    /// `Some` is a different representation (`Vary: Accept`): it is stored and
    /// revalidated under its own key and is never served for a request that
    /// sent a different `Accept`, including none. Callers that need the npm
    /// abbreviated packument set this to `application/vnd.npm.install-v1+json`
    /// and must not set it on tarball URLs.
    pub accept: Option<&'a str>,
}

/// Performs one request without following redirects.
pub trait RemoteTransport: Send + Sync {
    /// Requests `request.url`, returning headers and an unread body.
    ///
    /// An HTTP error status is returned as a response, not as an error, so the
    /// caller can report it uniformly.
    fn get(&self, request: &RemoteRequest<'_>) -> Result<RemoteResponse, String>;

    /// Like [`Self::get`], also setting `headers`.
    ///
    /// `Authorization` must not be supplied here. Callers that need registry
    /// auth use [`RemoteRequest::authorization`]. The default ignores extra
    /// headers so existing test transports keep working; the production
    /// transport sends them.
    fn get_with_headers(
        &self,
        request: &RemoteRequest<'_>,
        headers: &[(&str, &str)],
    ) -> Result<RemoteResponse, String> {
        let _ = headers;
        self.get(request)
    }
}

/// The aggregate limits shared by all clones of one client.
#[derive(Default)]
struct RemoteBudget {
    modules: AtomicUsize,
    bytes: AtomicUsize,
    npm_bytes: AtomicUsize,
    requests: AtomicUsize,
}

impl RemoteBudget {
    /// Admits one module before any network or cache work.
    ///
    /// The module slot is held by the returned [`Admission`] and is released if
    /// the fetch fails or the admission is dropped without a commit, unless
    /// `retain_on_error` is set. By default npm cold bytes are metered as they
    /// arrive; otherwise bytes are charged when a body is accepted.
    fn admit<'a>(
        &'a self,
        options: &'a RemoteOptions,
        charge_module: bool,
        retain_on_error: bool,
        npm_defaults: bool,
    ) -> Result<Admission<'a>, RemoteError> {
        if charge_module {
            let modules = self.modules.fetch_add(1, Ordering::SeqCst) + 1;
            if modules > options.max_remote_modules {
                self.modules.fetch_sub(1, Ordering::SeqCst);
                return Err(RemoteError::ModuleLimitExceeded {
                    limit: options.max_remote_modules,
                });
            }
        }
        Ok(Admission {
            budget: self,
            bytes: if npm_defaults {
                &self.npm_bytes
            } else {
                &self.bytes
            },
            byte_limit: if npm_defaults {
                DEFAULT_NPM_MAX_TOTAL_BYTES
            } else {
                options.max_total_bytes()
            },
            count_cached_bytes: !npm_defaults,
            module_charged: charge_module,
            retain_on_error,
            committed: false,
        })
    }

    /// Charges one network request, including retries and redirect hops.
    fn charge_request(&self, options: &RemoteOptions) -> Result<(), RemoteError> {
        let requests = self.requests.fetch_add(1, Ordering::SeqCst) + 1;
        if requests > options.max_requests {
            return Err(RemoteError::RequestLimitExceeded {
                limit: options.max_requests,
            });
        }
        Ok(())
    }
}

/// A module admitted into the graph but not yet charged for its body.
struct Admission<'a> {
    budget: &'a RemoteBudget,
    bytes: &'a AtomicUsize,
    byte_limit: usize,
    count_cached_bytes: bool,
    module_charged: bool,
    /// Failed imports keep their distinct-attempt slot; failed entry
    /// preflights do not.
    retain_on_error: bool,
    committed: bool,
}

impl Admission<'_> {
    /// Returns how many more body bytes the graph may accept.
    fn remaining_bytes(&self) -> usize {
        self.byte_limit
            .saturating_sub(self.bytes.load(Ordering::SeqCst))
    }

    /// Charges accepted body bytes and commits the module. If charging fails,
    /// the caller must not publish the cache entry.
    fn commit(&mut self, bytes: usize) -> Result<(), RemoteError> {
        self.bytes
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |total| {
                total
                    .checked_add(bytes)
                    .filter(|&next| next <= self.byte_limit)
            })
            .map_err(|_| RemoteError::TotalByteLimitExceeded {
                limit: self.byte_limit,
            })?;
        self.committed = true;
        Ok(())
    }

    fn commit_cached(&mut self, bytes: usize) -> Result<(), RemoteError> {
        if self.count_cached_bytes {
            return self.commit(bytes);
        }
        self.committed = true;
        Ok(())
    }

    /// Reserves space for a read before calling the transport. The extra byte
    /// permits an EOF probe when a response exactly fills the aggregate cap.
    fn reserve_cold_read(&self, capacity: usize) -> Result<ColdRead<'_>, RemoteError> {
        let probe_limit = self.byte_limit + 1;
        let start = self
            .bytes
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |used| {
                (used < probe_limit).then(|| used + capacity.min(probe_limit - used))
            })
            .map_err(|_| RemoteError::TotalByteLimitExceeded {
                limit: self.byte_limit,
            })?;
        let reserved = capacity.min(probe_limit - start);
        Ok(ColdRead {
            counter: self.bytes,
            reserved,
            unused: reserved,
            start,
            limit: self.byte_limit,
        })
    }
}

struct ColdRead<'a> {
    counter: &'a AtomicUsize,
    reserved: usize,
    unused: usize,
    start: usize,
    limit: usize,
}

impl ColdRead<'_> {
    fn record(&mut self, bytes: usize) -> Result<(), RemoteError> {
        self.unused = self.reserved - bytes;
        if self.start + bytes > self.limit {
            return Err(RemoteError::TotalByteLimitExceeded { limit: self.limit });
        }
        Ok(())
    }
}

impl Drop for ColdRead<'_> {
    fn drop(&mut self) {
        self.counter.fetch_sub(self.unused, Ordering::SeqCst);
    }
}

impl Drop for Admission<'_> {
    fn drop(&mut self) {
        if self.module_charged && !self.committed && !self.retain_on_error {
            self.budget.modules.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// Remote module URLs that may appear in generated engine diagnostics.
pub type Redactions = Arc<Mutex<BTreeSet<String>>>;

/// A configured remote module client.
#[derive(Clone)]
pub struct RemoteClient {
    options: RemoteOptions,
    npm_defaults: bool,
    transport: Arc<dyn RemoteTransport>,
    cache: Option<Arc<Cache>>,
    budget: Arc<RemoteBudget>,
    /// Distinct requested URLs that have consumed a module slot, including
    /// failed imports. Retrying the same URL does not consume another slot.
    attempted: Arc<Mutex<BTreeSet<String>>>,
    /// Fallback revision source when the cache is disabled.
    local_revision: Arc<AtomicU64>,
    redactions: Redactions,
}

impl RemoteClient {
    /// Creates a client using the rustls-backed HTTPS transport.
    #[cfg(feature = "network")]
    pub fn new(options: RemoteOptions) -> Self {
        let cache = options
            .cache_dir
            .as_ref()
            .map(|dir| Arc::new(Cache::new(dir.clone())));
        let allow_private_ips = options.allow_private_ips;
        let dns_timeout = options.timeout.min(DEFAULT_DNS_TIMEOUT);
        Self {
            options,
            npm_defaults: false,
            transport: Arc::new(UreqTransport::new_with_dns_timeout(
                allow_private_ips,
                dns_timeout,
            )),
            cache,
            budget: Arc::new(RemoteBudget::default()),
            attempted: Arc::new(Mutex::new(BTreeSet::new())),
            local_revision: Arc::new(AtomicU64::new(0)),
            redactions: Arc::new(Mutex::new(BTreeSet::new())),
        }
    }

    /// Creates a client over a caller-supplied [`RemoteTransport`].
    ///
    /// This is available even when the `network` feature is disabled, allowing
    /// custom or scripted transports without pulling in HTTP or TLS
    /// dependencies.
    pub fn with_transport(options: RemoteOptions, transport: Arc<dyn RemoteTransport>) -> Self {
        let cache = options
            .cache_dir
            .as_ref()
            .map(|dir| Arc::new(Cache::new(dir.clone())));
        Self {
            options,
            npm_defaults: false,
            transport,
            cache,
            budget: Arc::new(RemoteBudget::default()),
            attempted: Arc::new(Mutex::new(BTreeSet::new())),
            local_revision: Arc::new(AtomicU64::new(0)),
            redactions: Arc::new(Mutex::new(BTreeSet::new())),
        }
    }

    /// Uses the npm registry's default 128 MiB transfer budget. It accumulates
    /// across clones and registry requests made by this client. Cache hits
    /// (including 304 revalidation) still obey the per-body limit but do not
    /// spend transfer bytes. Request and module limits remain shared with
    /// ordinary remote fetches. An explicit total-byte limit keeps the shared
    /// accounting, including cache replays, unchanged.
    #[must_use]
    pub fn for_npm_registry(mut self) -> Self {
        self.npm_defaults = self.options.explicit_max_total_bytes().is_none();
        self
    }

    /// Refunds one committed module after a preflight failure.
    ///
    /// The runtime is still unused, so an entry that was fetched but rejected
    /// for its format, UTF-8, or TypeScript must not spend a module slot or
    /// bytes from a later retry.
    pub fn refund_entry(&self, requested: &Url, bytes: usize, module_charged: bool) {
        if module_charged {
            self.budget.modules.fetch_sub(1, Ordering::SeqCst);
            self.attempted
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&request_url(requested).to_string());
        }
        self.redactions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        // Entry mode always charges the ordinary module-byte counter.
        self.budget.bytes.fetch_sub(bytes, Ordering::SeqCst);
    }

    /// Returns the shared set of module URLs to redact from engine diagnostics.
    pub fn redactions(&self) -> Redactions {
        Arc::clone(&self.redactions)
    }

    /// Allocates a monotonic per-key request-order token.
    ///
    /// With a cache, the token comes from a persistent per-key revision file
    /// updated under the interprocess lock, so it does not depend on the wall
    /// clock. Without a cache there is nothing to order across processes.
    fn next_request_generation(
        &self,
        url: &Url,
        accept: Option<&str>,
        deadline: Instant,
    ) -> Option<String> {
        if let Some(cache) = &self.cache {
            // A failed revision means publication ordering is unknown. The
            // fetch may continue, but it must not publish over newer state.
            // The revision file is per representation, so an abbreviated
            // packument cannot suppress a full-packument publish.
            return cache.next_revision_for(url, accept, deadline).ok();
        }
        let revision = self.local_revision.fetch_add(1, Ordering::SeqCst) + 1;
        Some(format!("{revision:020}"))
    }

    /// Records a URL whose query must not appear in a generated diagnostic.
    ///
    /// The set is capped by the module limit: one final URL per admitted module.
    /// A successful load that would need a new entry after the cap fails instead
    /// of executing with an unredactable diagnostic URL.
    fn record_url(&self, url: &Url) -> Result<(), RemoteError> {
        let mut redactions = self
            .redactions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let url = url.to_string();
        if redactions.contains(&url) {
            return Ok(());
        }
        if redactions.len() >= self.options.max_remote_modules {
            return Err(RemoteError::RedactionLimitExceeded);
        }
        redactions.insert(url);
        Ok(())
    }

    /// Fetches one imported module.
    pub fn fetch(&self, requested: &Url) -> Result<FetchedModule, RemoteError> {
        self.fetch_impl(requested, false, None, None, None)
    }

    /// Fetches one resource, optionally attaching an `Authorization` header to
    /// matching same-origin HTTPS requests and stripping it on any cross-origin
    /// redirect.
    ///
    /// When `authorization` is `Some(_)`, the shared unauthenticated HTTP cache
    /// is bypassed so authenticated responses are never stored in or served
    /// from the unauthenticated cache.
    pub fn fetch_with_authorization(
        &self,
        requested: &Url,
        authorization: Option<&str>,
    ) -> Result<FetchedModule, RemoteError> {
        self.fetch_impl(requested, false, authorization, None, None)
    }

    /// Fetches one resource, optionally attaching `Authorization` and `Accept`.
    ///
    /// [`Self::fetch_with_authorization`] is unchanged and sends no `Accept`.
    /// `accept` is sent on the initial request and on every conditional
    /// revalidation of the same representation. A cached body is a hit only
    /// when it was stored for the same `Accept` (`None` keeps the historical
    /// URL-only key). An empty value, a non-ASCII byte, or a CR/LF is rejected
    /// so the header cannot be injected. The rejected value is not echoed.
    pub fn fetch_with_accept(
        &self,
        requested: &Url,
        authorization: Option<&str>,
        accept: Option<&str>,
    ) -> Result<FetchedModule, RemoteError> {
        self.fetch_impl(requested, false, authorization, None, accept)
    }

    /// Fetches one resource with an optional `Authorization` header and a
    /// caller-supplied `allow_redirect` predicate evaluated on each redirect
    /// target URL.
    ///
    /// `Authorization` is stripped (and never re-attached on later hops) if a
    /// redirect changes origin OR if `allow_redirect(&next)` returns `false`.
    pub fn fetch_with_scoped_authorization(
        &self,
        requested: &Url,
        authorization: Option<&str>,
        allow_redirect: &dyn Fn(&Url) -> bool,
    ) -> Result<FetchedModule, RemoteError> {
        self.fetch_impl(requested, false, authorization, Some(allow_redirect), None)
    }

    /// Like [`Self::fetch_with_scoped_authorization`], also sending `accept` on
    /// the initial request and on conditional revalidation.
    ///
    /// `Authorization` is still stripped on a cross-origin redirect or when
    /// `allow_redirect` returns false. `Accept` is preserved across those hops
    /// so a redirected packument keeps the same representation.
    pub fn fetch_with_scoped_accept(
        &self,
        requested: &Url,
        authorization: Option<&str>,
        allow_redirect: &dyn Fn(&Url) -> bool,
        accept: Option<&str>,
    ) -> Result<FetchedModule, RemoteError> {
        self.fetch_impl(
            requested,
            false,
            authorization,
            Some(allow_redirect),
            accept,
        )
    }

    /// Fetches the entry module before the runtime consumes itself.
    ///
    /// A failed entry fetch releases its slot, so a preflight failure does not
    /// spend the graph budget.
    pub fn fetch_entry(&self, requested: &Url) -> Result<FetchedModule, RemoteError> {
        self.fetch_impl(requested, true, None, None, None)
    }

    /// Performs one HTTPS GET and does not follow redirects.
    ///
    /// `headers` are sent as-is except `Authorization`, which is refused.
    /// [`RemoteRequest::authorization`] is never set. `http:` URLs fail closed.
    /// The body is bounded by `max_bytes`.
    pub fn get_once(
        &self,
        url: &Url,
        headers: &[(&str, &str)],
        max_bytes: usize,
    ) -> Result<RawHttpResponse, RemoteError> {
        validate_url(url)?;
        if headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("authorization"))
        {
            return Err(RemoteError::RequestFailed {
                url: display_url(url),
                reason: "refusing an Authorization header".to_owned(),
            });
        }
        self.budget.charge_request(&self.options)?;
        let response = self
            .transport
            .get_with_headers(
                &RemoteRequest {
                    url,
                    timeout: self.options.timeout,
                    if_none_match: None,
                    if_modified_since: None,
                    authorization: None,
                    accept: None,
                },
                headers,
            )
            .map_err(|reason| RemoteError::RequestFailed {
                url: display_url(url),
                reason,
            })?;
        let mut reader = response.body;
        let mut body = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            let n = reader
                .read(&mut chunk)
                .map_err(|_| RemoteError::RequestFailed {
                    url: display_url(url),
                    reason: "failed to read the response body".to_owned(),
                })?;
            if n == 0 {
                break;
            }
            if body.len().saturating_add(n) > max_bytes {
                return Err(RemoteError::RequestFailed {
                    url: display_url(url),
                    reason: format!("response body exceeds the {max_bytes}-byte limit"),
                });
            }
            body.extend_from_slice(&chunk[..n]);
        }
        Ok(RawHttpResponse {
            status: response.status,
            location: response.location,
            body,
        })
    }

    /// Fetches a module body, following checked redirects and using the cache.
    ///
    /// The URL is validated first. The returned body and final URL are the
    /// final response; the final URL is what the module map aliases the
    /// requested URL to.
    fn fetch_impl(
        &self,
        requested: &Url,
        entry_mode: bool,
        authorization: Option<&str>,
        redirect_auth_filter: Option<&dyn Fn(&Url) -> bool>,
        accept: Option<&str>,
    ) -> Result<FetchedModule, RemoteError> {
        validate_url(requested)?;
        if authorization
            .is_some_and(|a| a.is_empty() || a.bytes().any(|b| b != b' ' && !b.is_ascii_graphic()))
        {
            return Err(RemoteError::RequestFailed {
                url: display_url(requested),
                reason: "invalid authorization header".to_owned(),
            });
        }
        if accept.is_some_and(|value| !is_safe_accept(value)) {
            return Err(RemoteError::RequestFailed {
                url: display_url(requested),
                reason: "invalid accept header".to_owned(),
            });
        }
        if self.options.timeout.is_zero() {
            return Err(RemoteError::ZeroTimeout);
        }
        let key = request_url(requested).to_string();
        let already_attempted = self
            .attempted
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(&key);
        let mut admission = self.budget.admit(
            &self.options,
            !already_attempted,
            !entry_mode,
            self.npm_defaults && !entry_mode,
        )?;
        if !already_attempted {
            self.attempted
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(key.clone());
        }
        let result = self.fetch_body(
            requested,
            &mut admission,
            authorization,
            redirect_auth_filter,
            accept,
        );
        if result.is_err() && entry_mode {
            // The runtime has not run any module, so no redaction URL from this
            // failed entry fetch should remain charged.
            self.redactions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clear();
            if !already_attempted {
                self.attempted
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .remove(&key);
            }
        }
        result
    }

    /// Publishes a bounded redirect pointer from `initial` to `final_url` when
    /// redirects occurred within `DEFAULT_MAX_REDIRECTS` and the final entry is
    /// cached (non-`no-store`).
    fn publish_redirect_pointer(
        &self,
        initial: &Url,
        final_url: &Url,
        redirects: u32,
        initial_generation: Option<&str>,
        accept: Option<&str>,
        deadline: Instant,
    ) {
        if redirects == 0 || redirects > DEFAULT_MAX_REDIRECTS || initial == final_url {
            return;
        }
        if let (Some(generation), Some(cache)) = (initial_generation, &self.cache) {
            let _ =
                cache.store_redirect_if_newer_for(initial, accept, final_url, generation, deadline);
        }
    }

    fn fetch_body(
        &self,
        requested: &Url,
        admission: &mut Admission<'_>,
        authorization: Option<&str>,
        redirect_auth_filter: Option<&dyn Fn(&Url) -> bool>,
        accept: Option<&str>,
    ) -> Result<FetchedModule, RemoteError> {
        let deadline = Instant::now()
            .checked_add(self.options.timeout)
            .ok_or(RemoteError::TimeoutOverflow)?;
        let initial = request_url(requested);
        let initial_origin = initial.origin();
        let bypass_cache = authorization.is_some();
        let mut active_auth = authorization;
        let mut current = initial.clone();
        let mut initial_generation: Option<String> = None;
        let mut redirects = 0u32;
        let mut redirect_no_store = false;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(RemoteError::FetchTimedOut {
                    url: display_url(&current),
                });
            }

            let now = unix_now();
            let cached = if bypass_cache {
                None
            } else {
                self.cache.as_ref().and_then(|cache| {
                    cache.load_for(&current, accept, self.options.max_module_bytes)
                })
            };
            if let Some(cached) = &cached
                && cached.is_fresh(now)
            {
                self.record_url(&current)?;
                admission.commit_cached(cached.body.len())?;
                if redirects > 0 && current != initial {
                    if redirect_no_store {
                        if let (Some(gen0), Some(cache)) =
                            (initial_generation.as_deref(), &self.cache)
                        {
                            let _ = cache.tombstone_if_newer_for(&initial, accept, gen0, deadline);
                        }
                    } else {
                        self.publish_redirect_pointer(
                            &initial,
                            &current,
                            redirects,
                            initial_generation.as_deref(),
                            accept,
                            deadline,
                        );
                    }
                }
                return Ok(FetchedModule {
                    body: cached.body.clone(),
                    final_url: current,
                    module_charged: admission.module_charged,
                    content_type: cached.content_type.clone(),
                });
            }
            let etag = cached.as_ref().and_then(|entry| entry.etag.as_deref());
            let last_modified = cached
                .as_ref()
                .and_then(|entry| entry.last_modified.as_deref());
            // Reserve the request before revision-file I/O: a retry cannot
            // avoid the request budget by failing while allocating a token.
            self.budget.charge_request(&self.options)?;
            let request_generation = if bypass_cache {
                None
            } else {
                self.next_request_generation(&current, accept, deadline)
            };
            if redirects == 0 {
                initial_generation = request_generation.clone();
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(RemoteError::FetchTimedOut {
                    url: display_url(&current),
                });
            }
            let request_started = Instant::now();
            let response = self
                .transport
                .get(&RemoteRequest {
                    url: &current,
                    timeout: remaining,
                    if_none_match: etag,
                    if_modified_since: last_modified,
                    authorization: active_auth,
                    // Same Accept on the conditional GET. The cached entry was
                    // loaded for this Accept, so its ETag names this
                    // representation and not another Vary: Accept body.
                    accept,
                })
                .map_err(|reason| RemoteError::RequestFailed {
                    url: display_url(&current),
                    reason,
                })?;
            let response_content_type = response.content_type.clone();
            let received_at = unix_now();
            let response_delay = duration_secs_ceil(request_started.elapsed());

            if response.status == 304 {
                let Some(cached) = cached else {
                    return Err(RemoteError::UnexpectedNotModified {
                        url: display_url(&current),
                    });
                };
                let cache_control_present = response.cache_control.is_some();
                let directives = CacheDirectives::parse(response.cache_control.as_deref());
                let initial_age =
                    if usable_age_headers(response.date.as_deref(), response.age.as_deref()) {
                        Some(response_age(
                            response.date.as_deref(),
                            response.age.as_deref(),
                            received_at,
                            response_delay,
                        ))
                    } else {
                        None
                    };
                let update = RevalidationUpdate {
                    stored_at: received_at,
                    initial_age,
                    max_age: if cache_control_present {
                        Some(if directives.no_cache {
                            Some(0)
                        } else {
                            directives.max_age
                        })
                    } else {
                        None
                    },
                    etag: response.etag,
                    last_modified: response.last_modified,
                };
                self.record_url(&current)?;
                admission.commit_cached(cached.body.len())?;
                let expected_representation = cached.representation.clone();
                if let (Some(generation), Some(cache)) =
                    (request_generation.as_deref(), &self.cache)
                {
                    if directives.no_store {
                        let _ = cache.tombstone_revalidated_for(
                            &current,
                            accept,
                            &expected_representation,
                            generation,
                            deadline,
                        );
                        if redirects > 0
                            && current != initial
                            && let Some(gen0) = initial_generation.as_deref()
                        {
                            let _ = cache.tombstone_if_newer_for(&initial, accept, gen0, deadline);
                        }
                    } else if cache
                        .merge_revalidated_for(
                            &current,
                            accept,
                            &update,
                            &expected_representation,
                            generation,
                            deadline,
                            self.options.max_module_bytes,
                        )
                        .is_ok()
                        && redirects > 0
                        && current != initial
                    {
                        if redirect_no_store {
                            if let Some(gen0) = initial_generation.as_deref() {
                                let _ =
                                    cache.tombstone_if_newer_for(&initial, accept, gen0, deadline);
                            }
                        } else {
                            self.publish_redirect_pointer(
                                &initial,
                                &current,
                                redirects,
                                initial_generation.as_deref(),
                                accept,
                                deadline,
                            );
                        }
                    }
                }
                let content_type = cached.content_type.clone();
                return Ok(FetchedModule {
                    body: cached.body,
                    final_url: current,
                    module_charged: admission.module_charged,
                    content_type,
                });
            }

            if (300..=399).contains(&response.status) {
                let directives = CacheDirectives::parse(response.cache_control.as_deref());
                if directives.no_store {
                    redirect_no_store = true;
                    if !bypass_cache
                        && redirects == 0
                        && let (Some(gen0), Some(cache)) =
                            (initial_generation.as_deref(), &self.cache)
                    {
                        let _ = cache.tombstone_if_newer_for(&initial, accept, gen0, deadline);
                    }
                }
                let Some(location) = response.location.as_deref() else {
                    return Err(RemoteError::MissingRedirectLocation {
                        status: response.status,
                        url: display_url(&current),
                    });
                };
                if redirects >= self.options.max_redirects {
                    return Err(RemoteError::TooManyRedirects {
                        url: display_url(requested),
                        limit: self.options.max_redirects,
                    });
                }
                let target = current.join(location).map_err(|error| {
                    RemoteError::InvalidRedirectLocation {
                        url: display_url(&current),
                        reason: error.to_string(),
                    }
                })?;
                validate_redirect(&target)?;
                let next = request_url(&target);
                if next.origin() != initial_origin
                    || redirect_auth_filter.is_some_and(|pred| !pred(&next))
                {
                    active_auth = None;
                }
                current = next;
                redirects += 1;
                continue;
            }

            if !(200..=299).contains(&response.status) {
                return Err(RemoteError::HttpStatus {
                    status: response.status,
                    url: display_url(&current),
                });
            }
            let remaining_bytes = admission.remaining_bytes();
            let limit = self.options.max_module_bytes.min(remaining_bytes);
            let budget_label = if remaining_bytes < self.options.max_module_bytes {
                "remaining graph budget"
            } else {
                "limit"
            };
            if let Some(length) = response.declared_length
                && length > limit as u64
            {
                return Err(RemoteError::DeclaredLengthExceeded {
                    url: display_url(&current),
                    declared: length,
                    limit,
                    budget_label,
                });
            }
            let cold_meter = (!admission.count_cached_bytes).then_some(&*admission);
            let body = read_bounded(
                response.body,
                limit,
                deadline,
                &current,
                budget_label,
                cold_meter,
            )?;
            self.record_url(&current)?;
            if admission.count_cached_bytes {
                admission.commit(body.len())?;
            } else {
                // The transfer already spent its bytes, even on rejection.
                admission.committed = true;
            }
            let directives = CacheDirectives::parse(response.cache_control.as_deref());
            let representation = representation_id(&body, response.etag.as_deref());
            if !bypass_cache
                && let (Some(generation), Some(cache)) =
                    (request_generation.as_deref(), &self.cache)
            {
                if directives.no_store {
                    let _ = cache.tombstone_if_newer_for(&current, accept, generation, deadline);
                    if redirects > 0
                        && current != initial
                        && let Some(gen0) = initial_generation.as_deref()
                    {
                        let _ = cache.tombstone_if_newer_for(&initial, accept, gen0, deadline);
                    }
                } else {
                    let entry = CachedModule {
                        body: body.clone(),
                        stored_at: received_at,
                        initial_age: response_age(
                            response.date.as_deref(),
                            response.age.as_deref(),
                            received_at,
                            response_delay,
                        ),
                        max_age: if directives.no_cache {
                            Some(0)
                        } else {
                            directives.max_age
                        },
                        etag: response.etag,
                        last_modified: response.last_modified,
                        generation: generation.to_string(),
                        representation,
                        content_type: response_content_type.clone(),
                    };
                    if cache
                        .store_if_newer_for(&current, accept, &entry, deadline)
                        .is_ok()
                        && redirects > 0
                        && current != initial
                    {
                        if redirect_no_store {
                            if let Some(gen0) = initial_generation.as_deref() {
                                let _ =
                                    cache.tombstone_if_newer_for(&initial, accept, gen0, deadline);
                            }
                        } else {
                            self.publish_redirect_pointer(
                                &initial,
                                &current,
                                redirects,
                                initial_generation.as_deref(),
                                accept,
                                deadline,
                            );
                        }
                    }
                }
            }
            return Ok(FetchedModule {
                body,
                final_url: current,
                module_charged: admission.module_charged,
                content_type: response_content_type,
            });
        }
    }
}

/// Rejects a URL that is not a credential-free HTTPS URL.
pub fn validate_url(url: &Url) -> Result<(), RemoteError> {
    if url.scheme() != "https" {
        return Err(RemoteError::UnsupportedScheme {
            scheme: url.scheme().to_string(),
        });
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(RemoteError::CredentialsNotSupported);
    }
    if url.host_str().is_none() {
        return Err(RemoteError::MissingHost);
    }
    Ok(())
}

/// Rejects a redirect target that is not a credential-free HTTPS URL.
///
/// The message names the source URL's policy, not the target, so a credential
/// in a malformed `Location` header is not echoed.
fn validate_redirect(target: &Url) -> Result<(), RemoteError> {
    if target.scheme() != "https" {
        return Err(RemoteError::RedirectUnsupportedScheme {
            scheme: target.scheme().to_string(),
        });
    }
    if !target.username().is_empty() || target.password().is_some() {
        return Err(RemoteError::RedirectCredentialsNotSupported);
    }
    if target.host_str().is_none() {
        return Err(RemoteError::RedirectMissingHost);
    }
    Ok(())
}

/// Returns the URL to request, without a fragment.
///
/// A fragment is part of module identity but is never sent on the wire.
fn request_url(url: &Url) -> Url {
    let mut request = url.clone();
    request.set_fragment(None);
    request
}

/// Formats a URL for an error without credentials, a query, or a fragment.
///
/// A query can contain a signed token, so it is not written to an error or a
/// log line even though it is part of the cache key.
pub fn display_url(url: &Url) -> String {
    diagnostic_url(url).to_string()
}

/// Returns true when `value` is safe to send as an `Accept` header.
///
/// Rejects empty values, non-ASCII bytes, and CR/LF so a caller cannot inject
/// a second header. The value is not echoed in errors.
fn is_safe_accept(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_graphic() || byte == b' ' || byte == b'\t')
        && !value.bytes().any(|byte| byte == b'\r' || byte == b'\n')
}

/// Returns a URL safe to pass to a diagnostic producer.
///
/// Credentials, the query, and the fragment are removed, so a type-stripping
/// error cannot echo a signed query even though it names the module URL.
pub fn diagnostic_url(url: &Url) -> Url {
    let mut clean = url.clone();
    let _ = clean.set_username("");
    let _ = clean.set_password(None);
    clean.set_query(None);
    clean.set_fragment(None);
    clean
}

/// Buffers at most `limit` bytes, checking the deadline between reads.
fn read_bounded(
    mut body: Box<dyn Read + Send>,
    limit: usize,
    deadline: Instant,
    url: &Url,
    budget_label: &'static str,
    cold_meter: Option<&Admission<'_>>,
) -> Result<Vec<u8>, RemoteError> {
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        if Instant::now() >= deadline {
            return Err(RemoteError::BodyTimedOut {
                url: display_url(url),
            });
        }
        // Only the cold path reserves before reading; explicit limits still
        // count accepted bodies. Retain consumed bytes, refund the unused slice.
        let mut reservation = cold_meter
            .map(|meter| meter.reserve_cold_read(buffer.len().min(limit - bytes.len() + 1)))
            .transpose()?;
        let capacity = reservation
            .as_ref()
            .map_or(buffer.len(), |read| read.reserved);
        let read =
            body.read(&mut buffer[..capacity])
                .map_err(|error| RemoteError::BodyReadFailed {
                    url: display_url(url),
                    reason: error.to_string(),
                })?;
        if let Some(reservation) = &mut reservation {
            reservation.record(read)?;
        }
        if Instant::now() >= deadline {
            return Err(RemoteError::BodyTimedOut {
                url: display_url(url),
            });
        }
        if read == 0 {
            return Ok(bytes);
        }
        if bytes.len() + read > limit {
            return Err(RemoteError::BodyLimitExceeded {
                url: display_url(url),
                limit,
                budget_label,
            });
        }
        bytes.extend_from_slice(&buffer[..read]);
    }
}

/// Cache directives vaeljs understands.
#[derive(Clone, Copy, Debug, Default)]
struct CacheDirectives {
    no_store: bool,
    no_cache: bool,
    max_age: Option<u64>,
}

impl CacheDirectives {
    /// Parses the directives vaeljs implements; unknown directives are ignored.
    fn parse(header: Option<&str>) -> Self {
        let mut directives = Self::default();
        let Some(header) = header else {
            return directives;
        };
        for directive in header.split(',') {
            let directive = directive.trim();
            let (name, value) = directive.split_once('=').unwrap_or((directive, ""));
            let name = name.trim();
            let value = value.trim();
            if name.eq_ignore_ascii_case("no-store") {
                directives.no_store = true;
            } else if name.eq_ignore_ascii_case("no-cache") {
                // A qualified `no-cache="field"` still requires revalidation.
                directives.no_cache = true;
            } else if name.eq_ignore_ascii_case("max-age") {
                let value = value.trim_matches('"');
                if let Ok(seconds) = value.parse() {
                    directives.max_age = Some(seconds);
                }
            }
        }
        directives
    }
}

/// Headers supplied by a `304`, with absent values distinguishable from
/// explicit values.
struct RevalidationUpdate {
    stored_at: u64,
    /// `Some` only when the `304` supplied a usable Date/Age. `None` means the
    /// merge must derive the current age from the current entry.
    initial_age: Option<u64>,
    /// Outer `None`: no Cache-Control header; `Some(None)`: header without a
    /// max-age; `Some(Some(n))`: max-age supplied.
    max_age: Option<Option<u64>>,
    etag: Option<String>,
    last_modified: Option<String>,
}

/// A cached module body and the metadata needed to reuse or revalidate it.
#[derive(Clone)]
struct CachedModule {
    body: Vec<u8>,
    stored_at: u64,
    /// Upstream age at the time the response arrived, from `Date` and `Age`.
    initial_age: u64,
    /// `Cache-Control: max-age`, or `Some(0)` for `no-cache`.
    max_age: Option<u64>,
    etag: Option<String>,
    last_modified: Option<String>,
    /// Exact publication generation.
    generation: String,
    /// Stable identity of the underlying representation, independent of which
    /// request or `304` published the current headers.
    representation: String,
    /// Final `Content-Type`, when the response that stored this body had one.
    content_type: Option<String>,
}

impl CachedModule {
    /// Returns whether the entry may be used without a request.
    ///
    /// The age is the upstream age at storage plus time resident locally. A
    /// server `Age` or an old `Date` therefore makes an entry stale even while
    /// it is young in this process.
    fn is_fresh(&self, now: u64) -> bool {
        let age = self
            .initial_age
            .saturating_add(now.saturating_sub(self.stored_at));
        self.max_age.is_some_and(|max_age| age < max_age)
    }

    /// Serializes metadata without a URL or any other request-derived secret.
    fn metadata(&self) -> String {
        let mut metadata = format!(
            "stored={}\ninitial-age={}\nbody-length={}\nbody-sha256={}\ngeneration={}\nrepresentation={}\n",
            self.stored_at,
            self.initial_age,
            self.body.len(),
            hex_encode(&Sha256::digest(&self.body)),
            self.generation,
            hex_encode(self.representation.as_bytes())
        );
        if let Some(max_age) = self.max_age {
            metadata.push_str(&format!("max-age={max_age}\n"));
        }
        if let Some(etag) = &self.etag {
            metadata.push_str(&format!("etag={}\n", hex_encode(etag.as_bytes())));
        }
        if let Some(last_modified) = &self.last_modified {
            metadata.push_str(&format!(
                "last-modified={}\n",
                hex_encode(last_modified.as_bytes())
            ));
        }
        if let Some(content_type) = &self.content_type {
            metadata.push_str(&format!(
                "content-type={}\n",
                hex_encode(content_type.as_bytes())
            ));
        }
        metadata
    }
}

/// A cached redirect pointer from one URL key to its resolved target URL.
#[derive(Clone, Debug, PartialEq, Eq)]
struct RedirectRecord {
    target: Url,
    generation: String,
}

/// Reads one line without allowing the line itself to allocate past `limit`.
fn read_line_bounded<R: BufRead>(reader: &mut R, limit: usize) -> Option<String> {
    let mut bytes = Vec::new();
    loop {
        let mut byte = [0u8; 1];
        if reader.read(&mut byte).ok()? == 0 {
            break;
        }
        bytes.push(byte[0]);
        if byte[0] == b'\n' {
            break;
        }
        if bytes.len() > limit {
            return None;
        }
    }
    String::from_utf8(bytes).ok()
}

/// Parses the metadata block of a cache entry.
///
/// The body length and digest are returned separately so `load` can verify
/// them against the body bytes before using an entry.
fn parse_metadata(metadata: &str) -> Option<(CachedModule, usize, String)> {
    let mut stored_at = None;
    let mut initial_age = None;
    let mut body_length = None;
    let mut body_sha256 = None;
    let mut generation = None;
    let mut representation = None;
    let mut max_age = None;
    let mut etag = None;
    let mut last_modified = None;
    let mut content_type = None;
    for line in metadata.lines() {
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        match name {
            "stored" => stored_at = value.parse().ok(),
            "initial-age" => initial_age = value.parse().ok(),
            "body-length" => body_length = value.parse().ok(),
            "body-sha256" => body_sha256 = Some(value.to_string()),
            "generation" => generation = Some(value.to_string()),
            "representation" => representation = hex_decode(value),
            "max-age" => max_age = value.parse().ok(),
            "etag" => etag = hex_decode(value),
            "last-modified" => last_modified = hex_decode(value),
            "content-type" => content_type = hex_decode(value),
            _ => {}
        }
    }
    Some((
        CachedModule {
            body: Vec::new(),
            stored_at: stored_at?,
            initial_age: initial_age?,
            max_age,
            etag,
            last_modified,
            generation: generation?,
            representation: representation?,
            content_type,
        },
        body_length?,
        body_sha256?,
    ))
}

/// Parses the metadata block of a redirect-pointer cache record.
fn parse_redirect_metadata(metadata: &str) -> Option<RedirectRecord> {
    let mut generation = None;
    let mut target = None;
    for line in metadata.lines() {
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        match name {
            "generation" => {
                if !value.is_empty() {
                    generation = Some(value.to_string());
                }
            }
            "target" => target = hex_decode(value),
            _ => {}
        }
    }
    let target = Url::parse(&target?).ok()?;
    validate_redirect(&target).ok()?;
    Some(RedirectRecord {
        target: request_url(&target),
        generation: generation?,
    })
}

/// Returns a stable identity for the cached representation.
///
/// An ETag is the server's representation identity. Without one, the body
/// digest is the identity, so a later `304` can still be recognized as
/// revalidating the same bytes.
fn representation_id(body: &[u8], etag: Option<&str>) -> String {
    let digest = hex_encode(&Sha256::digest(body));
    match etag {
        // A weak (or even incorrect strong) validator may be shared by
        // different bytes. The digest is the independent identity.
        Some(etag) => format!("etag:{etag};sha256:{digest}"),
        None => format!("sha256:{digest}"),
    }
}

/// Encode bytes as lowercase hexadecimal.
fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(HEX[(byte >> 4) as usize] as char);
        text.push(HEX[(byte & 0x0f) as usize] as char);
    }
    text
}

/// Decode lowercase or uppercase hexadecimal into a UTF-8 string.
fn hex_decode(text: &str) -> Option<String> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let mut bytes = Vec::with_capacity(text.len() / 2);
    let text = text.as_bytes();
    for index in (0..text.len()).step_by(2) {
        let high = hex_digit(text[index])?;
        let low = hex_digit(text[index + 1])?;
        bytes.push((high << 4) | low);
    }
    String::from_utf8(bytes).ok()
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Seconds since the Unix epoch, or zero if the clock is before it.
fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

/// Rounds a duration up to whole seconds, so an age is never understated.
fn duration_secs_ceil(duration: Duration) -> u64 {
    duration.as_secs() + u64::from(duration.subsec_nanos() > 0)
}

/// Returns the response's age when it arrived, from `Date` and `Age`.
///
/// This follows the conservative part of RFC 9111's age calculation: the
/// apparent age from `Date` and the corrected `Age` value (server age plus the
/// request delay) are both considered, and the larger is used. An `Age` above
/// the freshness lifetime makes an entry stale immediately. A missing or
/// malformed `Date` contributes no apparent age, and a malformed `Age` is
/// ignored.
fn usable_age_headers(date: Option<&str>, age: Option<&str>) -> bool {
    let date_usable = date
        .and_then(|date| httpdate::parse_http_date(date).ok())
        .is_some();
    let age_usable = age.and_then(|age| age.trim().parse::<u64>().ok()).is_some();
    date_usable || age_usable
}

fn response_age(date: Option<&str>, age: Option<&str>, now: u64, response_delay: u64) -> u64 {
    let apparent = date
        .and_then(|date| httpdate::parse_http_date(date).ok())
        .and_then(|date| date.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |date| now.saturating_sub(date.as_secs()));
    let age_value = age
        .and_then(|age| age.trim().parse::<u64>().ok())
        .unwrap_or(0);
    apparent.max(age_value.saturating_add(response_delay))
}

/// The user-profile module cache.
///
/// One file per URL holds a short metadata block and the body. Writes go to a
/// unique temporary file in the same directory and are renamed into place, so a
/// reader sees either the old entry or the new one, never a partial file. A
/// per-key lock file serializes publication across processes so an older `304`
/// cannot replace a newer `200`.
#[derive(Clone, Debug)]
pub struct Cache {
    dir: PathBuf,
}

/// State of a `.tomb` file on disk.
enum TombstoneState {
    Absent,
    Present(String),
    Corrupt,
}

/// State of a direct cache entry file on disk.
enum EntryState {
    Absent,
    Present(CachedModule),
    CorruptOrOversized,
}

/// State of a `.redir` file on disk.
enum RedirectState {
    Absent,
    Present(RedirectRecord),
    Corrupt,
}

impl Cache {
    /// Creates a cache handle rooted at `dir`.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// Returns the default user-profile cache directory, when available from
    /// environment variables (`XDG_CACHE_HOME`, `HOME`, or `USERPROFILE`).
    pub fn default_dir() -> Option<PathBuf> {
        default_cache_dir()
    }

    /// Returns the root directory of this cache.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Returns the canonical cache key: the URL without credentials or a
    /// fragment, plus `Accept` when the request selected a representation.
    ///
    /// `accept: None` keeps the historical URL-only key so entries written
    /// before `Accept` was part of the identity still hit. A present `Accept`
    /// is a different representation (`Vary: Accept`) and is keyed as
    /// `{url}\0accept={value}`. The NUL never appears in a file name: the key
    /// is hashed. A full packument is therefore never served for an abbreviated
    /// request, and `If-None-Match` / `If-Modified-Since` are taken only from
    /// the entry stored for the same `Accept`.
    fn key(url: &Url, accept: Option<&str>) -> String {
        let mut key = url.clone();
        let _ = key.set_username("");
        let _ = key.set_password(None);
        key.set_fragment(None);
        match accept {
            Some(accept) => format!("{key}\0accept={accept}"),
            None => key.to_string(),
        }
    }

    /// Returns the hashed file name for a URL and optional `Accept`.
    ///
    /// Hashing keeps the host, path, query, and `Accept` out of the file name.
    fn path_for(&self, url: &Url, accept: Option<&str>) -> PathBuf {
        let digest = Sha256::digest(Self::key(url, accept).as_bytes());
        self.dir.join(hex_encode(&digest))
    }

    /// Returns the hashed file name for a URL with no `Accept`.
    ///
    /// Tests use this historical key. Production loads go through
    /// [`Self::path_for`].
    #[cfg(test)]
    fn path(&self, url: &Url) -> PathBuf {
        self.path_for(url, None)
    }

    fn tombstone_path_for(&self, url: &Url, accept: Option<&str>) -> PathBuf {
        let mut path = self.path_for(url, accept).into_os_string();
        path.push(".tomb");
        PathBuf::from(path)
    }

    #[cfg(test)]
    fn tombstone_path(&self, url: &Url) -> PathBuf {
        self.tombstone_path_for(url, None)
    }

    fn revision_path_for(&self, url: &Url, accept: Option<&str>) -> PathBuf {
        let mut path = self.path_for(url, accept).into_os_string();
        path.push(".rev");
        PathBuf::from(path)
    }

    #[cfg(test)]
    fn revision_path(&self, url: &Url) -> PathBuf {
        self.revision_path_for(url, None)
    }

    fn redirect_path_for(&self, url: &Url, accept: Option<&str>) -> PathBuf {
        let mut path = self.path_for(url, accept).into_os_string();
        path.push(".redir");
        PathBuf::from(path)
    }

    #[cfg(test)]
    fn redirect_path(&self, url: &Url) -> PathBuf {
        self.redirect_path_for(url, None)
    }

    /// Opens an entry and reads its bounded header and metadata block.
    ///
    /// The returned reader is positioned at the body and is the same file
    /// handle used for the metadata, so a concurrent rename cannot mix two
    /// entries. The caller must check `expected_length` before allocating.
    #[cfg(test)]
    fn open_entry(&self, url: &Url) -> Option<(BufReader<File>, CachedModule, usize, String)> {
        self.open_entry_for(url, None)
    }

    fn open_entry_for(
        &self,
        url: &Url,
        accept: Option<&str>,
    ) -> Option<(BufReader<File>, CachedModule, usize, String)> {
        let path = self.path_for(url, accept);
        let file = open_regular_nofollow(&path).ok()?;
        let mut reader = BufReader::new(file);
        let magic = read_line_bounded(&mut reader, 64)?;
        if magic.trim_end() != CACHE_MAGIC {
            return None;
        }
        let length_line = read_line_bounded(&mut reader, 32)?;
        let metadata_length: usize = length_line.trim().parse().ok()?;
        if metadata_length > MAX_META_BYTES {
            return None;
        }
        let mut metadata = vec![0u8; metadata_length];
        reader.read_exact(&mut metadata).ok()?;
        let (entry, expected_length, expected_digest) =
            parse_metadata(std::str::from_utf8(&metadata).ok()?)?;
        Some((reader, entry, expected_length, expected_digest))
    }

    /// Returns the metadata for an entry, without reading the body.
    fn read_metadata_for(
        &self,
        url: &Url,
        accept: Option<&str>,
    ) -> Option<(CachedModule, usize, String)> {
        let (_reader, entry, expected_length, expected_digest) =
            self.open_entry_for(url, accept)?;
        Some((entry, expected_length, expected_digest))
    }

    /// Loads an entry stored with no `Accept`.
    ///
    /// [`Self::load_for`] is the representation-aware load. This wrapper keeps
    /// the historical URL-only key for tests.
    #[cfg(test)]
    fn load(&self, url: &Url, max_body: usize) -> Option<CachedModule> {
        self.load_for(url, None, max_body)
    }

    /// Loads the entry for `url` and `accept`.
    ///
    /// `accept: None` is the historical URL-only key. A present `Accept` does
    /// not see that entry, and a URL-only load does not see an abbreviated
    /// packument. Returns `None` when the entry is absent, tombstoned,
    /// superseded by a newer redirect pointer, corrupt, or oversized.
    fn load_for(&self, url: &Url, accept: Option<&str>, max_body: usize) -> Option<CachedModule> {
        let tomb = self.read_tombstone_state_for(url, accept);
        if matches!(tomb, TombstoneState::Corrupt) {
            return None;
        }
        let EntryState::Present(entry) = self.load_entry_state_for(url, accept, max_body) else {
            return None;
        };
        if let TombstoneState::Present(tomb_gen) = tomb
            && tomb_gen.as_str() >= entry.generation.as_str()
        {
            return None;
        }
        match self.read_redirect_state_for(url, accept) {
            RedirectState::Corrupt => return None,
            RedirectState::Present(redirect)
                if redirect.generation.as_str() > entry.generation.as_str() =>
            {
                return None;
            }
            _ => {}
        }
        match self.read_tombstone_state_for(url, accept) {
            TombstoneState::Corrupt => return None,
            TombstoneState::Present(tomb_gen) if tomb_gen.as_str() >= entry.generation.as_str() => {
                return None;
            }
            _ => {}
        }
        Some(entry)
    }

    fn load_entry_state(&self, url: &Url, max_body: usize) -> EntryState {
        self.load_entry_state_for(url, None, max_body)
    }

    fn load_entry_state_for(&self, url: &Url, accept: Option<&str>, max_body: usize) -> EntryState {
        let path = self.path_for(url, accept);
        let file = match open_regular_nofollow(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return EntryState::Absent;
            }
            Err(_) => return EntryState::CorruptOrOversized,
        };
        let mut reader = BufReader::new(file);
        let Some(magic) = read_line_bounded(&mut reader, 64) else {
            return EntryState::CorruptOrOversized;
        };
        if magic.trim_end() != CACHE_MAGIC {
            return EntryState::CorruptOrOversized;
        }
        let Some(length_line) = read_line_bounded(&mut reader, 32) else {
            return EntryState::CorruptOrOversized;
        };
        let Ok(metadata_length) = length_line.trim().parse::<usize>() else {
            return EntryState::CorruptOrOversized;
        };
        if metadata_length > MAX_META_BYTES {
            return EntryState::CorruptOrOversized;
        }
        let mut metadata = vec![0u8; metadata_length];
        if reader.read_exact(&mut metadata).is_err() {
            return EntryState::CorruptOrOversized;
        }
        let Ok(metadata_str) = std::str::from_utf8(&metadata) else {
            return EntryState::CorruptOrOversized;
        };
        let Some((mut entry, expected_length, expected_digest)) = parse_metadata(metadata_str)
        else {
            return EntryState::CorruptOrOversized;
        };
        if expected_length > max_body {
            return EntryState::CorruptOrOversized;
        }
        let mut body = vec![0u8; expected_length];
        if reader.read_exact(&mut body).is_err() {
            return EntryState::CorruptOrOversized;
        }
        let mut extra = [0u8; 1];
        match reader.read(&mut extra) {
            Ok(0) => {}
            _ => return EntryState::CorruptOrOversized,
        }
        if !expected_digest.eq_ignore_ascii_case(&hex_encode(&Sha256::digest(&body))) {
            return EntryState::CorruptOrOversized;
        }
        entry.body = body;
        EntryState::Present(entry)
    }

    /// Reads and SHA-256-verifies a cached entry offline using
    /// [`DEFAULT_MAX_MODULE_BYTES`] (16 MiB).
    ///
    /// This takes no write locks, ignores `max-age` freshness expiry (returning
    /// valid verified cached bytes even if stale), honors `.tomb` tombstones
    /// (failing closed on corrupt tombstones or corrupt/oversized entries), and
    /// resolves bounded `.redir` redirect pointers (up to
    /// [`DEFAULT_MAX_REDIRECTS`] hops).
    ///
    /// Returns:
    /// - `Ok(Some(module))` on a verified cache hit (possibly after following
    ///   redirect pointers).
    /// - `Ok(None)` when the entry is absent, tombstoned, corrupt, malformed, or
    ///   exceeds the size bound.
    /// - `Err(RemoteError)` when `url` is not a valid credential-free `https:`
    ///   URL, or when cached redirect pointers form a loop or exceed
    ///   [`DEFAULT_MAX_REDIRECTS`] hops.
    ///
    /// # Example
    ///
    /// ```
    /// use vaeljs_remote::{Cache, RemoteError};
    /// use url::Url;
    ///
    /// let dir = tempfile::tempdir().unwrap();
    /// let cache = Cache::new(dir.path());
    ///
    /// let url = Url::parse("https://example.test/mod.js").unwrap();
    /// assert_eq!(cache.load_offline(&url).unwrap(), None);
    ///
    /// let bad = Url::parse("http://example.test/mod.js").unwrap();
    /// assert!(matches!(
    ///     cache.load_offline(&bad),
    ///     Err(RemoteError::UnsupportedScheme { .. })
    /// ));
    /// ```
    pub fn load_offline(&self, url: &Url) -> Result<Option<OfflineModule>, RemoteError> {
        self.load_offline_with_limit(url, DEFAULT_MAX_MODULE_BYTES)
    }

    /// Reads and SHA-256-verifies a cached entry offline with an explicit
    /// `max_body` limit in bytes.
    ///
    /// Behaves identically to [`Self::load_offline`], except that cached bodies
    /// larger than `max_body` bytes are treated as a miss (`Ok(None)`) without
    /// falling back to any `.redir` pointer.
    pub fn load_offline_with_limit(
        &self,
        url: &Url,
        max_body: usize,
    ) -> Result<Option<OfflineModule>, RemoteError> {
        validate_url(url)?;
        let mut current = request_url(url);
        let mut visited = BTreeSet::new();
        visited.insert(Self::key(&current, None));
        let mut hops = 0u32;
        loop {
            let tomb = self.read_tombstone_state(&current);
            if matches!(tomb, TombstoneState::Corrupt) {
                return Ok(None);
            }
            let entry = self.load_entry_state(&current, max_body);
            if matches!(entry, EntryState::CorruptOrOversized) {
                return Ok(None);
            }
            let redir = self.read_redirect_state(&current);
            if matches!(redir, RedirectState::Corrupt) {
                return Ok(None);
            }

            let tomb_gen = match &tomb {
                TombstoneState::Present(generation) => Some(generation.as_str()),
                _ => None,
            };
            let entry_gen = match &entry {
                EntryState::Present(cached) => Some(cached.generation.as_str()),
                _ => None,
            };
            let redir_gen = match &redir {
                RedirectState::Present(record) => Some(record.generation.as_str()),
                _ => None,
            };

            if let Some(tg) = tomb_gen
                && tg >= entry_gen.unwrap_or("")
                && tg >= redir_gen.unwrap_or("")
            {
                return Ok(None);
            }

            if let EntryState::Present(cached) = entry
                && cached.generation.as_str() >= redir_gen.unwrap_or("")
            {
                match self.read_tombstone_state(&current) {
                    TombstoneState::Corrupt => return Ok(None),
                    TombstoneState::Present(tg) if tg.as_str() >= cached.generation.as_str() => {
                        return Ok(None);
                    }
                    _ => {}
                }
                return Ok(Some(OfflineModule {
                    body: cached.body,
                    final_url: current,
                }));
            }

            let RedirectState::Present(redirect) = redir else {
                return Ok(None);
            };
            let target = request_url(&redirect.target);
            let target_key = Self::key(&target, None);
            if visited.contains(&target_key) {
                return Err(RemoteError::RedirectLoop {
                    url: display_url(url),
                });
            }
            if hops >= DEFAULT_MAX_REDIRECTS {
                return Err(RemoteError::TooManyRedirects {
                    url: display_url(url),
                    limit: DEFAULT_MAX_REDIRECTS,
                });
            }
            match self.read_tombstone_state(&current) {
                TombstoneState::Corrupt => return Ok(None),
                TombstoneState::Present(tg) if tg.as_str() >= redirect.generation.as_str() => {
                    return Ok(None);
                }
                _ => {}
            }
            visited.insert(target_key);
            current = target;
            hops += 1;
        }
    }

    /// Acquires the per-key publication lock for a URL with no `Accept`.
    #[cfg(test)]
    fn lock(&self, url: &Url, deadline: Instant) -> std::io::Result<CacheLock> {
        self.lock_for(url, None, deadline)
    }

    /// Acquires the publication lock for one URL and `Accept` representation,
    /// capped at [`CACHE_LOCK_BUDGET`] so a contended lock cannot stall a fetch.
    fn lock_for(
        &self,
        url: &Url,
        accept: Option<&str>,
        deadline: Instant,
    ) -> std::io::Result<CacheLock> {
        self.lock_for_until(
            url,
            accept,
            deadline.min(Instant::now() + CACHE_LOCK_BUDGET),
        )
    }

    /// Acquires the publication lock until the exact `deadline` without the
    /// fetch lock-budget cap. Test helpers use this to give concurrent writers
    /// realistic headroom on loaded CI runners.
    fn lock_for_until(
        &self,
        url: &Url,
        accept: Option<&str>,
        deadline: Instant,
    ) -> std::io::Result<CacheLock> {
        ensure_cache_dir_ready(&self.dir)?;
        let mut lock_path = self.path_for(url, accept).into_os_string();
        lock_path.push(".lock");
        let lock_path = PathBuf::from(lock_path);
        #[cfg(windows)]
        let mut transient_retries = 0usize;
        loop {
            if Instant::now() >= deadline {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "cache publication lock timed out",
                ));
            }
            match open_create_new_nofollow(&lock_path) {
                Ok(_file) => return Ok(CacheLock { path: lock_path }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    std::thread::sleep(remaining.min(Duration::from_millis(5)));
                }
                #[cfg(windows)]
                Err(error)
                    if transient_retries < WINDOWS_NTFS_MAX_RETRIES
                        && is_transient_ntfs_error(&error) =>
                {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(error);
                    }
                    transient_retries += 1;
                    std::thread::sleep(remaining.min(WINDOWS_NTFS_RETRY_DELAY));
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Allocates the next request-order revision for a key.
    ///
    /// The revision file is updated under the same per-key lock as publication
    /// and is never removed when the body or tombstone changes. It therefore
    /// remains monotonic across processes even if the system clock moves
    /// backwards.
    #[cfg(test)]
    fn next_revision(&self, url: &Url, deadline: Instant) -> std::io::Result<String> {
        self.next_revision_for(url, None, deadline)
    }

    /// Allocates the next request-order revision for one representation.
    ///
    /// `accept: None` uses the historical URL-only revision file. A present
    /// `Accept` has its own file so generations do not interleave across
    /// `Vary: Accept` bodies.
    fn next_revision_for(
        &self,
        url: &Url,
        accept: Option<&str>,
        deadline: Instant,
    ) -> std::io::Result<String> {
        let _lock = self.lock_for(url, accept, deadline)?;
        let path = self.revision_path_for(url, accept);
        let current = open_regular_nofollow(&path)
            .ok()
            .and_then(|file| {
                let mut reader = BufReader::new(file);
                read_line_bounded(&mut reader, 32)
            })
            .and_then(|text| text.trim().parse::<u64>().ok())
            .unwrap_or(0);
        let next = current.saturating_add(1);
        let temporary = self.dir.join(format!(
            ".rev-{}-{}-{}",
            std::process::id(),
            unix_now(),
            TEMPORARY_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let result = (|| {
            let mut file = open_create_new_nofollow(&temporary)?;
            writeln!(file, "{next}")?;
            drop(file);
            rename_replacing(&temporary, &path)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        result?;
        Ok(format!("{next:020}"))
    }

    fn read_tombstone_state(&self, url: &Url) -> TombstoneState {
        self.read_tombstone_state_for(url, None)
    }

    fn read_tombstone_state_for(&self, url: &Url, accept: Option<&str>) -> TombstoneState {
        let file = match open_regular_nofollow(&self.tombstone_path_for(url, accept)) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return TombstoneState::Absent;
            }
            Err(_) => return TombstoneState::Corrupt,
        };
        let mut reader = BufReader::new(file);
        let Some(magic) = read_line_bounded(&mut reader, 64) else {
            return TombstoneState::Corrupt;
        };
        if magic.trim_end() != TOMBSTONE_MAGIC {
            return TombstoneState::Corrupt;
        }
        let Some(generation) = read_line_bounded(&mut reader, 128) else {
            return TombstoneState::Corrupt;
        };
        let generation = generation.trim().to_string();
        if generation.is_empty() {
            TombstoneState::Corrupt
        } else {
            TombstoneState::Present(generation)
        }
    }

    fn read_redirect_state(&self, url: &Url) -> RedirectState {
        self.read_redirect_state_for(url, None)
    }

    fn read_redirect_state_for(&self, url: &Url, accept: Option<&str>) -> RedirectState {
        let file = match open_regular_nofollow(&self.redirect_path_for(url, accept)) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return RedirectState::Absent;
            }
            Err(_) => return RedirectState::Corrupt,
        };
        let mut reader = BufReader::new(file);
        let Some(magic) = read_line_bounded(&mut reader, 64) else {
            return RedirectState::Corrupt;
        };
        if magic.trim_end() != REDIRECT_MAGIC {
            return RedirectState::Corrupt;
        }
        let Some(length_line) = read_line_bounded(&mut reader, 32) else {
            return RedirectState::Corrupt;
        };
        let Ok(metadata_length) = length_line.trim().parse::<usize>() else {
            return RedirectState::Corrupt;
        };
        if metadata_length > MAX_META_BYTES {
            return RedirectState::Corrupt;
        }
        let mut metadata = vec![0u8; metadata_length];
        if reader.read_exact(&mut metadata).is_err() {
            return RedirectState::Corrupt;
        }
        let mut extra = [0u8; 1];
        match reader.read(&mut extra) {
            Ok(0) => {}
            _ => return RedirectState::Corrupt,
        }
        let Ok(metadata_str) = std::str::from_utf8(&metadata) else {
            return RedirectState::Corrupt;
        };
        match parse_redirect_metadata(metadata_str) {
            Some(record) => RedirectState::Present(record),
            None => RedirectState::Corrupt,
        }
    }

    #[cfg(test)]
    fn read_redirect(&self, url: &Url) -> Option<RedirectRecord> {
        match self.read_redirect_state(url) {
            RedirectState::Present(record) => Some(record),
            RedirectState::Absent | RedirectState::Corrupt => None,
        }
    }

    /// Returns the highest published generation for the URL-only representation.
    #[cfg(test)]
    fn state(&self, url: &Url) -> Option<String> {
        self.state_for(url, None)
    }

    /// Returns the highest published generation for one `Accept` representation.
    fn state_for(&self, url: &Url, accept: Option<&str>) -> Option<String> {
        let mut best: Option<String> = None;
        if let TombstoneState::Present(generation) = self.read_tombstone_state_for(url, accept) {
            best = Some(best.map_or(generation.clone(), |current| current.max(generation)));
        }
        if let RedirectState::Present(redirect) = self.read_redirect_state_for(url, accept) {
            best = Some(best.map_or(redirect.generation.clone(), |current| {
                current.max(redirect.generation)
            }));
        }
        if let Some((entry, _, _)) = self.read_metadata_for(url, accept) {
            best = Some(best.map_or(entry.generation.clone(), |current| {
                current.max(entry.generation)
            }));
        }
        best
    }

    /// Writes an entry atomically, returning a filesystem error on failure.
    #[cfg(test)]
    fn store(&self, url: &Url, entry: &CachedModule) -> std::io::Result<()> {
        let _lock = self.lock_for_until(url, None, Instant::now() + Duration::from_secs(5))?;
        self.write_entry_for(url, None, entry)?;
        let _ = std::fs::remove_file(self.tombstone_path_for(url, None));
        let _ = std::fs::remove_file(self.redirect_path_for(url, None));
        Ok(())
    }

    /// Publishes a fresh `200` for the URL-only representation.
    #[cfg(test)]
    fn store_if_newer(
        &self,
        url: &Url,
        entry: &CachedModule,
        deadline: Instant,
    ) -> std::io::Result<bool> {
        self.store_if_newer_for(url, None, entry, deadline)
    }

    /// Publishes a fresh `200` only when its request is newer than the current
    /// generation, redirect pointer, or tombstone of the same `Accept`.
    fn store_if_newer_for(
        &self,
        url: &Url,
        accept: Option<&str>,
        entry: &CachedModule,
        deadline: Instant,
    ) -> std::io::Result<bool> {
        let _lock = self.lock_for(url, accept, deadline)?;
        if self
            .state_for(url, accept)
            .is_some_and(|current| current.as_str() >= entry.generation.as_str())
        {
            return Ok(false);
        }
        self.write_entry_for(url, accept, entry)?;
        let _ = std::fs::remove_file(self.tombstone_path_for(url, accept));
        let _ = std::fs::remove_file(self.redirect_path_for(url, accept));
        Ok(true)
    }

    /// Publishes a bounded redirect pointer for the URL-only representation.
    #[cfg(test)]
    fn store_redirect_if_newer(
        &self,
        url: &Url,
        target: &Url,
        generation: &str,
        deadline: Instant,
    ) -> std::io::Result<bool> {
        self.store_redirect_if_newer_for(url, None, target, generation, deadline)
    }

    /// Publishes a bounded redirect pointer only when its request is newer than
    /// the current entry, redirect pointer, or tombstone of the same `Accept`.
    fn store_redirect_if_newer_for(
        &self,
        url: &Url,
        accept: Option<&str>,
        target: &Url,
        generation: &str,
        deadline: Instant,
    ) -> std::io::Result<bool> {
        let _lock = self.lock_for(url, accept, deadline)?;
        if self
            .state_for(url, accept)
            .is_some_and(|current| current.as_str() >= generation)
        {
            return Ok(false);
        }
        self.write_redirect_for(url, accept, target, generation)?;
        let _ = std::fs::remove_file(self.path_for(url, accept));
        let _ = std::fs::remove_file(self.tombstone_path_for(url, accept));
        Ok(true)
    }

    /// Merges a `304`'s supplied metadata into the current matching
    /// representation under the publication lock.
    ///
    /// Fields absent from the `304` keep the current entry's value, so a newer
    /// `304` built from an old snapshot cannot undo a directive supplied by an
    /// earlier revalidation.
    #[cfg(test)]
    fn merge_revalidated(
        &self,
        url: &Url,
        update: &RevalidationUpdate,
        expected_representation: &str,
        generation: &str,
        deadline: Instant,
        max_body: usize,
    ) -> std::io::Result<bool> {
        self.merge_revalidated_for(
            url,
            None,
            update,
            expected_representation,
            generation,
            deadline,
            max_body,
        )
    }

    /// Merges a `304` into the entry stored for the same `Accept`.
    ///
    /// A validator from another representation is never applied: `load_for`
    /// only returns the matching key, so a mismatched `Accept` is a miss.
    #[allow(clippy::too_many_arguments)]
    fn merge_revalidated_for(
        &self,
        url: &Url,
        accept: Option<&str>,
        update: &RevalidationUpdate,
        expected_representation: &str,
        generation: &str,
        deadline: Instant,
        max_body: usize,
    ) -> std::io::Result<bool> {
        let _lock = self.lock_for(url, accept, deadline)?;
        if !matches!(
            self.read_tombstone_state_for(url, accept),
            TombstoneState::Absent
        ) {
            return Ok(false);
        }
        let Some(mut current) = self.load_for(url, accept, max_body) else {
            return Ok(false);
        };
        if current.representation != expected_representation
            || current.generation.as_str() > generation
        {
            return Ok(false);
        }
        let resident = update.stored_at.saturating_sub(current.stored_at);
        let current_age = current.initial_age.saturating_add(resident);
        current.stored_at = update.stored_at;
        current.initial_age = update.initial_age.unwrap_or(current_age);
        if let Some(max_age) = update.max_age {
            current.max_age = max_age;
        }
        if let Some(etag) = &update.etag {
            current.etag = Some(etag.clone());
        }
        if let Some(last_modified) = &update.last_modified {
            current.last_modified = Some(last_modified.clone());
        }
        current.generation = generation.to_string();
        self.write_entry_for(url, accept, &current)?;
        let _ = std::fs::remove_file(self.tombstone_path_for(url, accept));
        let _ = std::fs::remove_file(self.redirect_path_for(url, accept));
        Ok(true)
    }

    /// Test-facing wrapper that treats every field of `entry` as supplied.
    #[cfg(test)]
    fn store_revalidated(
        &self,
        url: &Url,
        entry: &CachedModule,
        expected_representation: &str,
        deadline: Instant,
    ) -> std::io::Result<bool> {
        let update = RevalidationUpdate {
            stored_at: entry.stored_at,
            initial_age: Some(entry.initial_age),
            max_age: Some(entry.max_age),
            etag: entry.etag.clone(),
            last_modified: entry.last_modified.clone(),
        };
        self.merge_revalidated(
            url,
            &update,
            expected_representation,
            &entry.generation,
            deadline,
            DEFAULT_MAX_MODULE_BYTES,
        )
    }

    /// Publishes a `304` `no-store` tombstone only when the current
    /// representation still matches and its request is not older.
    /// Publishes a `304` `no-store` tombstone only for the matching `Accept`.
    fn tombstone_revalidated_for(
        &self,
        url: &Url,
        accept: Option<&str>,
        expected_representation: &str,
        generation: &str,
        deadline: Instant,
    ) -> std::io::Result<bool> {
        let _lock = self.lock_for(url, accept, deadline)?;
        if !matches!(
            self.read_tombstone_state_for(url, accept),
            TombstoneState::Absent
        ) {
            return Ok(false);
        }
        let Some((current, _, _)) = self.read_metadata_for(url, accept) else {
            return Ok(false);
        };
        if current.representation != expected_representation
            || current.generation.as_str() > generation
        {
            return Ok(false);
        }
        self.write_tombstone_for(url, accept, generation)?;
        let _ = std::fs::remove_file(self.path_for(url, accept));
        let _ = std::fs::remove_file(self.redirect_path_for(url, accept));
        Ok(true)
    }

    /// Publishes a `no-store` tombstone for the URL-only representation.
    #[cfg(test)]
    fn tombstone_if_newer(
        &self,
        url: &Url,
        generation: &str,
        deadline: Instant,
    ) -> std::io::Result<bool> {
        self.tombstone_if_newer_for(url, None, generation, deadline)
    }

    /// Publishes a `no-store` tombstone only when its request is newer than the
    /// current generation of the same `Accept`.
    fn tombstone_if_newer_for(
        &self,
        url: &Url,
        accept: Option<&str>,
        generation: &str,
        deadline: Instant,
    ) -> std::io::Result<bool> {
        let _lock = self.lock_for(url, accept, deadline)?;
        if self
            .state_for(url, accept)
            .is_some_and(|current| current.as_str() >= generation)
        {
            return Ok(false);
        }
        self.write_tombstone_for(url, accept, generation)?;
        let _ = std::fs::remove_file(self.path_for(url, accept));
        let _ = std::fs::remove_file(self.redirect_path_for(url, accept));
        Ok(true)
    }

    #[cfg(test)]
    fn write_tombstone(&self, url: &Url, generation: &str) -> std::io::Result<()> {
        self.write_tombstone_for(url, None, generation)
    }

    fn write_tombstone_for(
        &self,
        url: &Url,
        accept: Option<&str>,
        generation: &str,
    ) -> std::io::Result<()> {
        ensure_cache_dir_ready(&self.dir)?;
        let temporary = self.dir.join(format!(
            ".tomb-{}-{}-{}",
            std::process::id(),
            unix_now(),
            TEMPORARY_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let result = (|| {
            let mut file = open_create_new_nofollow(&temporary)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            }
            writeln!(file, "{TOMBSTONE_MAGIC}\n{generation}")?;
            drop(file);
            rename_replacing(&temporary, &self.tombstone_path_for(url, accept))
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        result
    }

    #[cfg(test)]
    fn write_redirect(&self, url: &Url, target: &Url, generation: &str) -> std::io::Result<()> {
        self.write_redirect_for(url, None, target, generation)
    }

    fn write_redirect_for(
        &self,
        url: &Url,
        accept: Option<&str>,
        target: &Url,
        generation: &str,
    ) -> std::io::Result<()> {
        ensure_cache_dir_ready(&self.dir)?;
        let metadata = format!(
            "generation={generation}\ntarget={}\n",
            hex_encode(request_url(target).as_str().as_bytes())
        );
        if metadata.len() > MAX_META_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "redirect metadata exceeds maximum size",
            ));
        }
        let temporary = self.dir.join(format!(
            ".redir-{}-{}-{}",
            std::process::id(),
            unix_now(),
            TEMPORARY_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let result = (|| {
            let mut file = open_create_new_nofollow(&temporary)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            }
            write!(file, "{REDIRECT_MAGIC}\n{}\n{metadata}", metadata.len())?;
            drop(file);
            rename_replacing(&temporary, &self.redirect_path_for(url, accept))
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        result
    }

    #[cfg(test)]
    fn write_entry(&self, url: &Url, entry: &CachedModule) -> std::io::Result<()> {
        self.write_entry_for(url, None, entry)
    }

    fn write_entry_for(
        &self,
        url: &Url,
        accept: Option<&str>,
        entry: &CachedModule,
    ) -> std::io::Result<()> {
        ensure_cache_dir_ready(&self.dir)?;
        let metadata = entry.metadata();
        let path = self.path_for(url, accept);
        let temporary = self.dir.join(format!(
            ".tmp-{}-{}-{}",
            std::process::id(),
            unix_now(),
            TEMPORARY_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let result = (|| {
            let mut file = open_create_new_nofollow(&temporary)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            }
            write!(file, "{CACHE_MAGIC}\n{}\n{}", metadata.len(), metadata)?;
            file.write_all(&entry.body)?;
            drop(file);
            rename_replacing(&temporary, &path)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        result
    }
}

#[cfg(unix)]
const fn o_nofollow_flag() -> i32 {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        0x0100
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(
            target_arch = "aarch64",
            target_arch = "arm",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "m68k"
        )
    ))]
    {
        0x8000
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(
            target_arch = "x86",
            target_arch = "x86_64",
            target_arch = "riscv64",
            target_arch = "s390x"
        )
    ))]
    {
        0x20000
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        all(
            any(target_os = "linux", target_os = "android"),
            any(
                target_arch = "aarch64",
                target_arch = "arm",
                target_arch = "powerpc",
                target_arch = "powerpc64",
                target_arch = "m68k",
                target_arch = "x86",
                target_arch = "x86_64",
                target_arch = "riscv64",
                target_arch = "s390x"
            )
        )
    )))]
    {
        0
    }
}

fn is_symlink_or_reparse(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

fn ensure_cache_dir_ready(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let meta = std::fs::symlink_metadata(dir)?;
    if is_symlink_or_reparse(&meta) || !meta.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "cache directory is not a regular directory",
        ));
    }
    Ok(())
}

fn open_regular_nofollow(path: &Path) -> std::io::Result<File> {
    let pre_meta = std::fs::symlink_metadata(path)?;
    if is_symlink_or_reparse(&pre_meta) || !pre_meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "cache entry is not a regular file",
        ));
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let flags = o_nofollow_flag();
        if flags != 0 {
            opts.custom_flags(flags);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = opts.open(path)?;
    let post_meta = file.metadata()?;
    if is_symlink_or_reparse(&post_meta) || !post_meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "cache entry is not a regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (pre_meta.dev(), pre_meta.ino()) != (post_meta.dev(), post_meta.ino()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "cache entry changed concurrently",
            ));
        }
    }
    Ok(file)
}

fn open_create_new_nofollow(path: &Path) -> std::io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let flags = o_nofollow_flag();
        if flags != 0 {
            opts.custom_flags(flags);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    opts.open(path)
}

/// Maximum retries for transient Windows NTFS sharing/delete-pending errors.
#[cfg(windows)]
const WINDOWS_NTFS_MAX_RETRIES: usize = 20;
/// Delay between transient Windows NTFS retries.
#[cfg(windows)]
const WINDOWS_NTFS_RETRY_DELAY: Duration = Duration::from_millis(5);

/// Returns `true` when `error` is a transient Windows NTFS contention code
/// (`ERROR_ACCESS_DENIED = 5` or `ERROR_SHARING_VIOLATION = 32`).
#[cfg(windows)]
fn is_transient_ntfs_error(error: &std::io::Error) -> bool {
    matches!(error.raw_os_error(), Some(5 | 32))
}

/// Atomically renames `from` over `to`, retrying transient Windows NTFS access
/// and sharing violations after the temporary handle has been closed.
#[cfg(not(windows))]
fn rename_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::rename(from, to)
}

/// Atomically renames `from` over `to`, retrying transient Windows NTFS access
/// and sharing violations after the temporary handle has been closed.
#[cfg(windows)]
fn rename_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut attempt = 0usize;
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(error) if attempt < WINDOWS_NTFS_MAX_RETRIES && is_transient_ntfs_error(&error) => {
                attempt += 1;
                std::thread::sleep(WINDOWS_NTFS_RETRY_DELAY);
            }
            Err(error) => return Err(error),
        }
    }
}

/// Holds a per-key cache publication lock until dropped.
struct CacheLock {
    path: PathBuf,
}

impl Drop for CacheLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Makes temporary cache file names unique within one process.
static TEMPORARY_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Returns `true` when `ip` belongs to a private, loopback, link-local,
/// metadata, unspecified, multicast, or reserved address range.
#[cfg(any(feature = "network", test))]
fn is_disallowed_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_disallowed_ipv4(v4),
        IpAddr::V6(v6) => is_disallowed_ipv6(v6),
    }
}

#[cfg(any(feature = "network", test))]
fn is_disallowed_ipv4(v4: Ipv4Addr) -> bool {
    let [a, b, c, _d] = v4.octets();
    a == 0 // 0.0.0.0/8 (unspecified / "this network")
        || a == 10 // 10.0.0.0/8 (RFC 1918)
        || (a == 100 && (64..=127).contains(&b)) // 100.64.0.0/10 (CGNAT)
        || a == 127 // 127.0.0.0/8 (loopback)
        || (a == 169 && b == 254) // 169.254.0.0/16 (link-local & cloud metadata)
        || (a == 172 && (16..=31).contains(&b)) // 172.16.0.0/12 (RFC 1918)
        || (a == 192 && b == 0 && c == 0) // 192.0.0.0/24 (IETF protocol assignments)
        || (a == 192 && b == 168) // 192.168.0.0/16 (RFC 1918)
        || a >= 224 // 224.0.0.0/4 (multicast, reserved, 255.255.255.255)
}

#[cfg(any(feature = "network", test))]
fn is_disallowed_ipv6(v6: Ipv6Addr) -> bool {
    if let Some(mapped_v4) = v6.to_ipv4_mapped() {
        return is_disallowed_ipv4(mapped_v4);
    }
    if let Some(compat_v4) = v6.to_ipv4() {
        return is_disallowed_ipv4(compat_v4);
    }
    let segs = v6.segments();
    // NAT64 well-known prefix 64:ff9b::/96.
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
    v6.is_unspecified() // ::
        || v6.is_loopback() // ::1
        || v6.is_multicast() // ff00::/8
        || (segs[0] & 0xfe00) == 0xfc00 // fc00::/7 (ULA)
        || (segs[0] & 0xffc0) == 0xfe80 // fe80::/10 (link-local)
}

#[cfg(any(feature = "network", test))]
fn filter_resolved_addrs(
    addrs: Vec<SocketAddr>,
    allow_private_ips: bool,
) -> std::io::Result<Vec<SocketAddr>> {
    if addrs.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "no socket addresses resolved",
        ));
    }
    if !allow_private_ips && addrs.iter().any(|addr| is_disallowed_ip(addr.ip())) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "connection to private or non-public IP address refused",
        ));
    }
    Ok(addrs)
}

#[cfg(feature = "network")]
const DEFAULT_DNS_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(feature = "network")]
#[derive(Debug)]
struct SsrfGuardResolver {
    allow_private_ips: bool,
    timeout: Duration,
}

#[cfg(feature = "network")]
impl SsrfGuardResolver {
    fn resolve_netloc(&self, netloc: &str, timeout: Duration) -> std::io::Result<Vec<SocketAddr>> {
        use std::net::ToSocketAddrs as _;
        use std::sync::mpsc;

        if timeout.is_zero() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "DNS resolution timed out",
            ));
        }
        let host = netloc.to_owned();
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("vaeljs-dns-resolve".to_owned())
            .spawn(move || {
                let res = host.to_socket_addrs().map(|iter| iter.collect::<Vec<_>>());
                let _ = tx.send(res);
            })?;
        match rx.recv_timeout(timeout) {
            Ok(Ok(addrs)) => filter_resolved_addrs(addrs, self.allow_private_ips),
            Ok(Err(err)) => Err(err),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "DNS resolution timed out",
            )),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(std::io::Error::other(
                "DNS resolution worker exited unexpectedly",
            )),
        }
    }
}

#[cfg(feature = "network")]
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
            ureq::unversioned::transport::time::Duration::Exact(d) => self.timeout.min(d),
            ureq::unversioned::transport::time::Duration::NotHappening => self.timeout,
        };

        let addrs = match self.resolve_netloc(&netloc, effective_timeout) {
            Ok(addrs) => addrs,
            Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
                return Err(ureq::Error::Io(err));
            }
            Err(err) if err.kind() == std::io::ErrorKind::TimedOut => {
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

/// The production transport: blocking HTTPS through `ureq` and `rustls`.
#[cfg(feature = "network")]
struct UreqTransport {
    agent: ureq::Agent,
    allow_private_ips: bool,
}

#[cfg(feature = "network")]
impl UreqTransport {
    /// Returns the production `rustls` TLS configuration using the pure-Rust
    /// `ring` crypto provider and bundled `webpki-roots` store.
    fn default_tls_config() -> ureq::tls::TlsConfig {
        // Deliberately use the pure-Rust `ring` provider (`rustls 0.23.48` deprecated it in favor of `aws-lc-rs`).
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::Rustls)
            .unversioned_rustls_crypto_provider(provider)
            .root_certs(ureq::tls::RootCerts::WebPki)
            .build()
    }

    /// Returns the production `ureq::config::Config` with explicit TLS,
    /// HTTPS-only, no redirects, no environment proxy, and bounded timeouts.
    ///
    /// Tests with a local CA or pooling override must start from this helper so
    /// the security policy is shared rather than duplicated.
    fn config_with_policy(
        timeout: Duration,
        max_idle_connections: usize,
        max_idle_connections_per_host: usize,
        tls_config: ureq::tls::TlsConfig,
    ) -> ureq::config::Config {
        // `https_only` and `max_redirects(0)` mirror the policy in `RemoteClient`;
        // they are defence in depth, because every hop is already checked there.
        // Environment proxy detection is disabled via `.proxy(None)`, and no
        // cookie store or authorization header exists on this agent.
        // The custom `SsrfGuardResolver` blocks private/loopback/link-local/metadata
        // IPs and pins the checked `SocketAddr`s to prevent DNS rebinding.
        ureq::config::Config::builder()
            .https_only(true)
            .max_redirects(0)
            .http_status_as_error(false)
            // Explicit: never pick up ambient HTTP_PROXY / HTTPS_PROXY / ALL_PROXY.
            .proxy(None)
            // A pooled connection that the server has closed can otherwise be
            // reused across requests. Every actual request must be visible to
            // the request budget, so keep no idle connections.
            .max_idle_connections(max_idle_connections)
            .max_idle_connections_per_host(max_idle_connections_per_host)
            .timeout_global(Some(timeout))
            .tls_config(tls_config)
            .accept("")
            .accept_encoding("")
            .user_agent(concat!("vaeljs/", env!("CARGO_PKG_VERSION")))
            .build()
    }

    fn agent_with_config_and_policy(
        config: ureq::config::Config,
        allow_private_ips: bool,
        dns_timeout: Duration,
    ) -> ureq::Agent {
        ureq::Agent::with_parts(
            config,
            ureq::unversioned::transport::DefaultConnector::default(),
            SsrfGuardResolver {
                allow_private_ips,
                timeout: dns_timeout,
            },
        )
    }

    fn new_with_dns_timeout(allow_private_ips: bool, dns_timeout: Duration) -> Self {
        let config = Self::config_with_policy(DEFAULT_TIMEOUT, 0, 0, Self::default_tls_config());
        Self {
            agent: Self::agent_with_config_and_policy(config, allow_private_ips, dns_timeout),
            allow_private_ips,
        }
    }

    #[cfg(test)]
    fn new(allow_private_ips: bool) -> Self {
        Self::new_with_dns_timeout(allow_private_ips, DEFAULT_DNS_TIMEOUT)
    }

    /// Wraps an agent built from [`Self::config_with_policy`] with a test trust store.
    #[cfg(test)]
    fn with_agent_allowing_private_ips(agent: ureq::Agent, allow_private_ips: bool) -> Self {
        Self {
            agent,
            allow_private_ips,
        }
    }
}

/// Returns a fixed classification for a transport error.
///
/// Neither `ureq`'s message nor its URL is used: a URL can carry a signed query
/// and the transport message can include it. The category is enough to act on.
#[cfg(feature = "network")]
fn ureq_error_reason(error: ureq::Error) -> String {
    let reason = match error {
        ureq::Error::Io(io_err) => {
            if io_err.kind() == std::io::ErrorKind::PermissionDenied {
                "connection to private or non-public IP address refused"
            } else {
                "network I/O error"
            }
        }
        ureq::Error::Timeout(ureq::Timeout::Resolve) | ureq::Error::HostNotFound => {
            "DNS resolution failed"
        }
        ureq::Error::Timeout(_) => "request timed out",
        ureq::Error::BadUri(_) => "invalid URL",
        ureq::Error::RequireHttpsOnly(_) => "non-HTTPS request refused",
        ureq::Error::ConnectionFailed => "connection failed",
        ureq::Error::TooManyRedirects | ureq::Error::RedirectFailed => "too many redirects",
        ureq::Error::InvalidProxyUrl => "invalid proxy URL",
        ureq::Error::ConnectProxyFailed(_) => "proxy connection failed",
        ureq::Error::Protocol(_) => "HTTP protocol error",
        ureq::Error::LargeResponseHeader(_, _) => "invalid HTTP header",
        ureq::Error::Tls(_)
        | ureq::Error::Pem(_)
        | ureq::Error::Rustls(_)
        | ureq::Error::TlsRequired => "TLS connection failed",
        ureq::Error::StatusCode(_)
        | ureq::Error::Http(_)
        | ureq::Error::BodyExceedsLimit(_)
        | ureq::Error::BodyStalled
        | ureq::Error::Other(_) => "HTTP transport error",
        _ => "HTTP transport error",
    };
    reason.to_string()
}

/// Decode a response header value with UTF-8 (lossy) semantics.
///
/// `HeaderValue::to_str` rejects any byte >= 0x80, which would silently drop
/// valid UTF-8 values such as a `Location: /café` redirect target; the bytes
/// are decoded lossily instead, matching the previous ureq 2 behaviour for
/// non-ASCII values.
#[cfg(feature = "network")]
fn header_str(response: &ureq::http::Response<ureq::Body>, name: &str) -> Option<String> {
    response
        .headers()
        .get(name)
        .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
}

#[cfg(feature = "network")]
impl RemoteTransport for UreqTransport {
    fn get(&self, request: &RemoteRequest<'_>) -> Result<RemoteResponse, String> {
        self.get_with_headers(request, &[])
    }

    fn get_with_headers(
        &self,
        request: &RemoteRequest<'_>,
        headers: &[(&str, &str)],
    ) -> Result<RemoteResponse, String> {
        if !self.allow_private_ips {
            let blocked_literal = match request.url.host() {
                Some(url::Host::Ipv4(v4)) => is_disallowed_ip(IpAddr::V4(v4)),
                Some(url::Host::Ipv6(v6)) => is_disallowed_ip(IpAddr::V6(v6)),
                _ => false,
            };
            if blocked_literal {
                return Err("connection to private or non-public IP address refused".to_owned());
            }
        }
        let mut call = self
            .agent
            .get(request.url.as_str())
            .config()
            .timeout_global(Some(request.timeout))
            .build();
        if let Some(etag) = request.if_none_match {
            call = call.header("If-None-Match", etag);
        }
        if let Some(last_modified) = request.if_modified_since {
            call = call.header("If-Modified-Since", last_modified);
        }
        // Registry auth stays on RemoteRequest. Extra headers cannot inject it.
        if let Some(authorization) = request.authorization {
            call = call.header("Authorization", authorization);
        }
        if let Some(accept) = request.accept {
            call = call.header("Accept", accept);
        }
        for (name, value) in headers {
            if name.eq_ignore_ascii_case("authorization") {
                return Err("refusing an Authorization header on this request".to_owned());
            }
            call = call.header(*name, *value);
        }
        // `http_status_as_error(false)` returns 4xx and 5xx responses directly
        // so the policy reports them uniformly.
        let response = call.call().map_err(ureq_error_reason)?;
        let status = response.status().as_u16();
        let location = header_str(&response, "location");
        let declared_length =
            header_str(&response, "content-length").and_then(|value| value.parse().ok());
        let etag = header_str(&response, "etag");
        let last_modified = header_str(&response, "last-modified");
        let cache_control = header_str(&response, "cache-control");
        let date = header_str(&response, "date");
        let age = header_str(&response, "age");
        let content_type = header_str(&response, "content-type");
        Ok(RemoteResponse {
            status,
            location,
            declared_length,
            etag,
            last_modified,
            cache_control,
            date,
            age,
            content_type,
            body: Box::new(response.into_body().into_reader()),
        })
    }
}

/// A scripted response for the test-only transport hook.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
#[derive(Clone, Debug, Default)]
pub struct TestRemoteResponse {
    /// The HTTP status code.
    pub status: u16,
    /// The `Location` header, if any.
    pub location: Option<String>,
    /// The declared `Content-Length`, if any.
    pub declared_length: Option<u64>,
    /// The `ETag` header, if any.
    pub etag: Option<String>,
    /// The `Last-Modified` header, if any.
    pub last_modified: Option<String>,
    /// The `Cache-Control` header, if any.
    pub cache_control: Option<String>,
    /// The `Date` header, if any.
    pub date: Option<String>,
    /// The `Age` header, if any.
    pub age: Option<String>,
    /// The `Content-Type` header, if any.
    pub content_type: Option<String>,
    /// The response body.
    pub body: Vec<u8>,
}

#[cfg(any(test, feature = "test-support"))]
struct ClosureTransport<F>(F);

#[cfg(any(test, feature = "test-support"))]
impl<F> RemoteTransport for ClosureTransport<F>
where
    F: Fn(&str, Duration, Option<&str>, Option<&str>) -> Result<TestRemoteResponse, String>
        + Send
        + Sync,
{
    fn get(&self, request: &RemoteRequest<'_>) -> Result<RemoteResponse, String> {
        let reply = (self.0)(
            request.url.as_str(),
            request.timeout,
            request.if_none_match,
            request.if_modified_since,
        )?;
        Ok(RemoteResponse {
            status: reply.status,
            location: reply.location,
            declared_length: reply.declared_length,
            etag: reply.etag,
            last_modified: reply.last_modified,
            cache_control: reply.cache_control,
            date: reply.date,
            age: reply.age,
            content_type: reply.content_type,
            body: Box::new(std::io::Cursor::new(reply.body)),
        })
    }
}

/// Wraps a closure as an injected transport.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn test_transport<F>(fetch: F) -> Arc<dyn RemoteTransport>
where
    F: Fn(&str, Duration, Option<&str>, Option<&str>) -> Result<TestRemoteResponse, String>
        + Send
        + Sync
        + 'static,
{
    Arc::new(ClosureTransport(fetch))
}

#[cfg(any(test, feature = "test-support"))]
struct AuthClosureTransport<F>(F);

#[cfg(any(test, feature = "test-support"))]
impl<F> RemoteTransport for AuthClosureTransport<F>
where
    F: Fn(
            &str,
            Duration,
            Option<&str>,
            Option<&str>,
            Option<&str>,
        ) -> Result<TestRemoteResponse, String>
        + Send
        + Sync,
{
    fn get(&self, request: &RemoteRequest<'_>) -> Result<RemoteResponse, String> {
        let reply = (self.0)(
            request.url.as_str(),
            request.timeout,
            request.if_none_match,
            request.if_modified_since,
            request.authorization,
        )?;
        Ok(RemoteResponse {
            status: reply.status,
            location: reply.location,
            declared_length: reply.declared_length,
            etag: reply.etag,
            last_modified: reply.last_modified,
            cache_control: reply.cache_control,
            date: reply.date,
            age: reply.age,
            content_type: reply.content_type,
            body: Box::new(std::io::Cursor::new(reply.body)),
        })
    }
}

/// Wraps a closure that also inspects `Authorization` headers as an injected transport.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn test_transport_with_auth<F>(fetch: F) -> Arc<dyn RemoteTransport>
where
    F: Fn(
            &str,
            Duration,
            Option<&str>,
            Option<&str>,
            Option<&str>,
        ) -> Result<TestRemoteResponse, String>
        + Send
        + Sync
        + 'static,
{
    Arc::new(AuthClosureTransport(fetch))
}

#[cfg(test)]
mod tests {
    use std::fs::OpenOptions;
    use std::io::Read;
    use std::io::Write;
    use std::path::Path;
    use std::path::PathBuf;
    use std::process::Command;
    use std::process::Stdio;
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::time::Duration;
    use std::time::Instant;
    use std::time::SystemTime;

    use sha2::Digest;
    use sha2::Sha256;
    use url::Url;

    use super::RemoteClient;
    use super::RemoteError;
    use super::RemoteOptions;
    use super::RemoteRequest;
    use super::RemoteResponse;
    use super::RemoteTransport;
    use super::hex_encode;

    type SeenRequest = (String, Option<String>, Option<String>, Option<String>);

    /// Records requested URLs and replies from a queue of responses.
    struct ScriptedTransport {
        responses: Mutex<Vec<RemoteResponse>>,
        seen: Mutex<Vec<SeenRequest>>,
    }

    impl ScriptedTransport {
        fn new(responses: Vec<RemoteResponse>) -> Arc<Self> {
            Arc::new(Self {
                responses: Mutex::new(responses),
                seen: Mutex::new(Vec::new()),
            })
        }
    }

    impl RemoteTransport for ScriptedTransport {
        fn get(&self, request: &RemoteRequest<'_>) -> Result<RemoteResponse, String> {
            self.seen.lock().expect("seen lock").push((
                request.url.to_string(),
                request.if_none_match.map(str::to_owned),
                request.if_modified_since.map(str::to_owned),
                request.accept.map(str::to_owned),
            ));
            if self.responses.lock().expect("responses lock").is_empty() {
                return Err("no scripted response".to_string());
            }
            Ok(self.responses.lock().expect("responses lock").remove(0))
        }
    }

    fn response(status: u16, location: Option<&str>, body: &str) -> RemoteResponse {
        RemoteResponse {
            status,
            location: location.map(str::to_owned),
            declared_length: None,
            etag: None,
            last_modified: None,
            cache_control: Some("no-store".to_string()),
            date: None,
            age: None,
            content_type: None,
            body: Box::new(std::io::Cursor::new(body.as_bytes().to_vec())),
        }
    }

    fn cacheable_redirect(location: &str) -> RemoteResponse {
        RemoteResponse {
            status: 302,
            location: Some(location.to_owned()),
            declared_length: None,
            etag: None,
            last_modified: None,
            cache_control: None,
            date: None,
            age: None,
            content_type: None,
            body: Box::new(std::io::Cursor::new(Vec::new())),
        }
    }

    fn client(options: RemoteOptions, transport: Arc<ScriptedTransport>) -> RemoteClient {
        RemoteClient::with_transport(options, transport)
    }

    fn test_deadline() -> Instant {
        Instant::now() + Duration::from_secs(5)
    }

    /// A client with caching disabled, so these policy tests touch no disk.
    fn options() -> RemoteOptions {
        RemoteOptions::new().without_cache()
    }

    #[test]
    fn relative_and_absolute_redirects_are_followed_and_recorded() {
        let transport = ScriptedTransport::new(vec![
            response(302, Some("/next.js"), ""),
            response(200, None, "export default 1;\n"),
        ]);
        let saw = Arc::clone(&transport);
        let client = client(options(), transport);

        let url = Url::parse("https://example.test/start.js").expect("url");
        let fetched = client.fetch(&url).expect("fetch");
        assert_eq!(fetched.body, b"export default 1;\n");
        assert_eq!(
            fetched.final_url,
            Url::parse("https://example.test/next.js").unwrap()
        );
        assert_eq!(
            *saw.seen.lock().expect("seen"),
            [
                (
                    "https://example.test/start.js".to_string(),
                    None,
                    None,
                    None
                ),
                ("https://example.test/next.js".to_string(), None, None, None)
            ]
        );
    }

    #[test]
    fn cross_origin_https_redirects_are_allowed() {
        let transport = ScriptedTransport::new(vec![
            response(301, Some("https://cdn.example.test/mod.js"), ""),
            response(200, None, "export default 2;\n"),
        ]);
        let client = client(options(), transport);
        let url = Url::parse("https://example.test/mod.js").expect("url");

        assert_eq!(
            client.fetch(&url).expect("fetch").body,
            b"export default 2;\n"
        );
    }

    #[test]
    fn downgrade_redirect_is_rejected_without_requesting_the_target() {
        let transport =
            ScriptedTransport::new(vec![response(302, Some("http://example.test/mod.js"), "")]);
        let saw = Arc::clone(&transport);
        let client = client(options(), transport);
        let url = Url::parse("https://example.test/mod.js").expect("url");

        let error = client
            .fetch(&url)
            .expect_err("downgrade must fail")
            .to_string();
        assert!(error.contains("https"), "{error}");
        assert_eq!(saw.seen.lock().expect("seen").len(), 1);
    }

    #[test]
    fn file_redirect_target_is_rejected() {
        let transport = ScriptedTransport::new(vec![response(302, Some("file:///etc/passwd"), "")]);
        let client = client(options(), transport);
        let url = Url::parse("https://example.test/mod.js").expect("url");

        let error = client
            .fetch(&url)
            .expect_err("file target must fail")
            .to_string();
        assert!(error.contains("file"), "{error}");
    }

    #[test]
    fn redirect_limit_is_enforced() {
        let transport = ScriptedTransport::new(vec![
            response(302, Some("/1.js"), ""),
            response(302, Some("/2.js"), ""),
        ]);
        let client = client(options().with_max_redirects(1), Arc::clone(&transport));
        let url = Url::parse("https://example.test/mod.js").expect("url");

        let error = client
            .fetch(&url)
            .expect_err("second redirect must fail")
            .to_string();
        assert!(error.contains("too many redirects"), "{error}");
    }

    #[test]
    fn zero_redirects_refuses_even_one() {
        let transport = ScriptedTransport::new(vec![response(302, Some("/next.js"), "")]);
        let client = client(options().with_max_redirects(0), transport);
        let url = Url::parse("https://example.test/mod.js").expect("url");

        let error = client
            .fetch(&url)
            .expect_err("redirect must fail")
            .to_string();
        assert!(error.contains("too many redirects"), "{error}");
    }

    #[test]
    fn credential_bearing_urls_are_rejected_before_any_request() {
        let transport = ScriptedTransport::new(Vec::new());
        let saw = Arc::clone(&transport);
        let client = client(options(), transport);
        let url = Url::parse("https://user:secret@example.test/mod.js").expect("url");

        let error = client
            .fetch(&url)
            .expect_err("credentials must fail")
            .to_string();
        assert!(error.contains("username or password"), "{error}");
        assert!(!error.contains("secret"), "{error}");
        assert!(saw.seen.lock().expect("seen").is_empty());
    }

    #[test]
    fn scripted_content_type_reaches_fetch_and_fails_closed() {
        use vaeljs_module_policy::import_attr::{
            allow_json_body, is_json_path, refuse_json_as_javascript,
        };

        let cases = [
            (
                "https://example.test/data.json",
                "/data.json",
                "text/html",
                false,
            ),
            (
                "https://example.test/data.json",
                "/data.json",
                "Text/HTML",
                false,
            ),
            (
                "https://example.test/mod.js",
                "/mod.js",
                "application/json",
                true,
            ),
            (
                "https://example.test/mod.js",
                "/mod.js",
                "Application/JSON",
                true,
            ),
        ];
        for (url, path, content_type, typed_json_ok) in cases {
            let transport = ScriptedTransport::new(vec![RemoteResponse {
                status: 200,
                location: None,
                declared_length: None,
                etag: None,
                last_modified: None,
                cache_control: Some("no-store".to_string()),
                date: None,
                age: None,
                content_type: Some(content_type.to_owned()),
                body: Box::new(std::io::Cursor::new(b"{\"n\":1}".to_vec())),
            }]);
            let client = client(options(), transport);
            let fetched = client
                .fetch(&Url::parse(url).expect("url"))
                .unwrap_or_else(|err| panic!("{url} {content_type}: {err}"));
            assert_eq!(fetched.content_type.as_deref(), Some(content_type));
            let reported = fetched.content_type.as_deref();
            assert!(
                refuse_json_as_javascript(reported).is_err() || is_json_path(path),
                "untyped {path} {content_type} must fail closed"
            );
            assert_eq!(
                allow_json_body(path, reported).is_ok(),
                typed_json_ok,
                "typed json {path} {content_type}"
            );
        }
    }

    #[test]
    fn queries_are_not_written_to_errors() {
        let transport = ScriptedTransport::new(Vec::new());
        let client = client(options(), transport);
        let url = Url::parse("https://example.test/mod.js?token=secret").expect("url");

        let error = client
            .fetch(&url)
            .expect_err("missing response must fail")
            .to_string();
        assert!(!error.contains("token"), "{error}");
        assert!(!error.contains("secret"), "{error}");
    }

    #[test]
    fn declared_length_above_the_limit_fails_without_reading_the_body() {
        let transport = ScriptedTransport::new(vec![RemoteResponse {
            status: 200,
            location: None,
            declared_length: Some(11),
            etag: None,
            last_modified: None,
            cache_control: None,
            date: None,
            age: None,
            content_type: None,
            body: Box::new(std::io::Cursor::new(b"0123456789".to_vec())),
        }]);
        let client = client(options().with_max_module_bytes(10), transport);
        let url = Url::parse("https://example.test/mod.js").expect("url");

        let error = client
            .fetch(&url)
            .expect_err("length must fail")
            .to_string();
        assert!(error.contains("10 byte limit"), "{error}");
    }

    #[test]
    fn streamed_body_above_the_limit_fails() {
        let transport = ScriptedTransport::new(vec![RemoteResponse {
            status: 200,
            location: None,
            declared_length: None,
            etag: None,
            last_modified: None,
            cache_control: None,
            date: None,
            age: None,
            content_type: None,
            body: Box::new(std::io::Cursor::new(b"0123456789".to_vec())),
        }]);
        let client = client(options().with_max_module_bytes(9), transport);
        let url = Url::parse("https://example.test/mod.js").expect("url");

        let error = client.fetch(&url).expect_err("body must fail").to_string();
        assert!(error.contains("larger than the 9 byte limit"), "{error}");
    }

    #[test]
    fn http_and_other_schemes_are_rejected() {
        for (specifier, scheme) in [
            ("http://example.test/mod.js", "http"),
            ("data:text/javascript,1", "data"),
            ("blob:https://example.test/id", "blob"),
        ] {
            let client = client(options(), ScriptedTransport::new(Vec::new()));
            let url = Url::parse(specifier).expect("url");
            let error = client
                .fetch(&url)
                .expect_err("scheme must fail")
                .to_string();
            assert!(error.contains(scheme), "{specifier}: {error}");
        }
    }

    #[test]
    fn fragments_are_not_sent_but_queries_are() {
        let transport = ScriptedTransport::new(vec![response(200, None, "")]);
        let saw = Arc::clone(&transport);
        let client = client(options(), transport);
        let url = Url::parse("https://example.test/mod.js?v=1#part").expect("url");
        client.fetch(&url).expect("fetch");
        assert_eq!(
            saw.seen.lock().expect("seen")[0].0,
            "https://example.test/mod.js?v=1"
        );
        assert_eq!(url.fragment(), Some("part"));
    }

    #[test]
    fn zero_timeout_fails_before_a_request() {
        let transport = ScriptedTransport::new(Vec::new());
        let saw = Arc::clone(&transport);
        let client = client(options().with_timeout(Duration::ZERO), transport);
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let error = client
            .fetch(&url)
            .expect_err("zero timeout must fail")
            .to_string();
        assert!(error.contains("timeout"), "{error}");
        assert!(saw.seen.lock().expect("seen").is_empty());
    }

    #[test]
    fn a_fresh_entry_is_reused_without_a_request() {
        let dir = tempfile::tempdir().expect("temp dir");
        let transport = ScriptedTransport::new(vec![RemoteResponse {
            status: 200,
            location: None,
            declared_length: None,
            etag: Some("\"v1\"".to_string()),
            last_modified: None,
            cache_control: Some("max-age=60".to_string()),
            date: None,
            age: None,
            content_type: None,
            body: Box::new(std::io::Cursor::new(b"export default 1;".to_vec())),
        }]);
        let saw = Arc::clone(&transport);
        let options = RemoteOptions::new().with_cache_dir(dir.path());
        let url = Url::parse("https://example.test/mod.js?v=1").expect("url");

        let first = client(options.clone(), Arc::clone(&transport));
        assert_eq!(first.fetch(&url).expect("first").body, b"export default 1;");
        // A second client over the same directory sees the entry.
        let second = client(options, Arc::clone(&transport));
        assert_eq!(
            second.fetch(&url).expect("second").body,
            b"export default 1;"
        );
        assert_eq!(saw.seen.lock().expect("seen").len(), 1);
    }

    #[test]
    fn a_stale_entry_revalidates_with_its_validators() {
        let dir = tempfile::tempdir().expect("temp dir");
        let transport = ScriptedTransport::new(vec![
            RemoteResponse {
                status: 200,
                location: None,
                declared_length: None,
                etag: Some("\"v1\"".to_string()),
                last_modified: Some("Wed, 21 Oct 2015 07:28:00 GMT".to_string()),
                cache_control: Some("max-age=0".to_string()),
                date: None,
                age: None,
                content_type: None,
                body: Box::new(std::io::Cursor::new(b"export default 1;".to_vec())),
            },
            RemoteResponse {
                status: 304,
                location: None,
                declared_length: None,
                etag: Some("\"v1\"".to_string()),
                last_modified: None,
                cache_control: Some("max-age=0".to_string()),
                date: None,
                age: None,
                content_type: None,
                body: Box::new(std::io::Cursor::new(Vec::new())),
            },
        ]);
        let saw = Arc::clone(&transport);
        let options = RemoteOptions::new().with_cache_dir(dir.path());
        let url = Url::parse("https://example.test/mod.js").expect("url");

        client(options.clone(), Arc::clone(&transport))
            .fetch(&url)
            .expect("first");
        let second = client(options, Arc::clone(&transport))
            .fetch(&url)
            .expect("second");
        assert_eq!(second.body, b"export default 1;");
        let seen = saw.seen.lock().expect("seen");
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[1].1.as_deref(), Some("\"v1\""));
        assert_eq!(seen[1].2.as_deref(), Some("Wed, 21 Oct 2015 07:28:00 GMT"));
        assert_eq!(seen[1].3, None);
    }

    #[test]
    fn conditional_revalidation_preserves_the_accept_header() {
        let dir = tempfile::tempdir().expect("temp dir");
        let transport = ScriptedTransport::new(vec![
            RemoteResponse {
                status: 200,
                location: None,
                declared_length: None,
                etag: Some("\"abbr\"".to_string()),
                last_modified: Some("Wed, 21 Oct 2015 07:28:00 GMT".to_string()),
                cache_control: Some("max-age=0".to_string()),
                date: None,
                age: None,
                content_type: Some("application/vnd.npm.install-v1+json".to_string()),
                body: Box::new(std::io::Cursor::new(b"{\"name\":\"pkg\"}".to_vec())),
            },
            RemoteResponse {
                status: 304,
                location: None,
                declared_length: None,
                etag: Some("\"abbr\"".to_string()),
                last_modified: None,
                cache_control: Some("max-age=0".to_string()),
                date: None,
                age: None,
                content_type: None,
                body: Box::new(std::io::Cursor::new(Vec::new())),
            },
        ]);
        let saw = Arc::clone(&transport);
        let options = RemoteOptions::new().with_cache_dir(dir.path());
        let url = Url::parse("https://registry.npmjs.org/pkg").expect("url");
        let accept = "application/vnd.npm.install-v1+json";

        client(options.clone(), Arc::clone(&transport))
            .fetch_with_accept(&url, None, Some(accept))
            .expect("first");
        let second = client(options, Arc::clone(&transport))
            .fetch_with_accept(&url, None, Some(accept))
            .expect("revalidated");
        assert_eq!(second.body, b"{\"name\":\"pkg\"}");
        let seen = saw.seen.lock().expect("seen");
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0].3.as_deref(), Some(accept));
        assert_eq!(seen[1].1.as_deref(), Some("\"abbr\""));
        assert_eq!(seen[1].2.as_deref(), Some("Wed, 21 Oct 2015 07:28:00 GMT"));
        assert_eq!(
            seen[1].3.as_deref(),
            Some(accept),
            "conditional revalidation must resend Accept"
        );
    }

    #[test]
    fn fresh_cache_entry_is_not_reused_across_accept_values() {
        let dir = tempfile::tempdir().expect("temp dir");
        let url = Url::parse("https://registry.npmjs.org/pkg").expect("url");
        let accept = "application/vnd.npm.install-v1+json";
        let full = b"{\"name\":\"pkg\",\"versions\":{\"1.0.0\":{}}}";
        let abbreviated = b"{\"name\":\"pkg\",\"modified\":\"abbr\"}";

        let store_none = ScriptedTransport::new(vec![RemoteResponse {
            status: 200,
            location: None,
            declared_length: None,
            etag: Some("\"full\"".to_string()),
            last_modified: Some("Wed, 21 Oct 2015 07:28:00 GMT".to_string()),
            cache_control: Some("max-age=3600".to_string()),
            date: None,
            age: None,
            content_type: Some("application/json".to_string()),
            body: Box::new(std::io::Cursor::new(full.to_vec())),
        }]);
        let options = RemoteOptions::new().with_cache_dir(dir.path());
        client(options.clone(), store_none)
            .fetch_with_accept(&url, None, None)
            .expect("store full packument");

        let abbreviated_transport = ScriptedTransport::new(vec![RemoteResponse {
            status: 200,
            location: None,
            declared_length: None,
            etag: Some("\"abbr\"".to_string()),
            last_modified: None,
            cache_control: Some("max-age=3600".to_string()),
            date: None,
            age: None,
            content_type: Some(accept.to_string()),
            body: Box::new(std::io::Cursor::new(abbreviated.to_vec())),
        }]);
        let saw = Arc::clone(&abbreviated_transport);
        let fetched = client(options, abbreviated_transport)
            .fetch_with_accept(&url, None, Some(accept))
            .expect("abbreviated must not reuse the full entry");
        assert_eq!(fetched.body, abbreviated);
        let seen = saw.seen.lock().expect("seen");
        assert_eq!(seen.len(), 1, "a different Accept must contact the origin");
        assert_eq!(seen[0].1, None, "must not revalidate the other Accept");
        assert_eq!(seen[0].2, None);
        assert_eq!(seen[0].3.as_deref(), Some(accept));
        drop(seen);

        let dir = tempfile::tempdir().expect("temp dir");
        let store_accept = ScriptedTransport::new(vec![RemoteResponse {
            status: 200,
            location: None,
            declared_length: None,
            etag: Some("\"abbr\"".to_string()),
            last_modified: Some("Wed, 21 Oct 2015 07:28:00 GMT".to_string()),
            cache_control: Some("max-age=3600".to_string()),
            date: None,
            age: None,
            content_type: Some(accept.to_string()),
            body: Box::new(std::io::Cursor::new(abbreviated.to_vec())),
        }]);
        let options = RemoteOptions::new().with_cache_dir(dir.path());
        client(options.clone(), store_accept)
            .fetch_with_accept(&url, None, Some(accept))
            .expect("store abbreviated");
        let full_transport = ScriptedTransport::new(vec![RemoteResponse {
            status: 200,
            location: None,
            declared_length: None,
            etag: None,
            last_modified: None,
            cache_control: Some("max-age=60".to_string()),
            date: None,
            age: None,
            content_type: Some("application/json".to_string()),
            body: Box::new(std::io::Cursor::new(full.to_vec())),
        }]);
        let saw = Arc::clone(&full_transport);
        let fetched = client(options, full_transport)
            .fetch(&url)
            .expect("full fetch must not reuse the abbreviated entry");
        assert_eq!(fetched.body, full);
        let seen = saw.seen.lock().expect("seen");
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].1, None);
        assert_eq!(seen[0].3, None);
    }

    #[test]
    fn fetch_with_accept_rejects_unsafe_header_without_echoing_it() {
        let transport = ScriptedTransport::new(vec![]);
        let client = client(RemoteOptions::new().without_cache(), transport);
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let bad = [
            "application/json\r\nX-Injected: 1",
            "application/json\nX-Injected: 1",
            "application/json\0injected",
            "application/json\u{00e9}",
        ];
        for value in bad {
            let err = client
                .fetch_with_accept(&url, None, Some(value))
                .expect_err("unsafe accept");
            let text = err.to_string();
            assert!(
                text.contains("invalid accept header"),
                "missing rejection: {text}"
            );
            assert!(
                !text.contains(value),
                "error echoed the rejected accept header: {text}"
            );
            assert!(!text.contains("X-Injected"), "{text}");
            assert!(!text.contains('\u{00e9}'), "{text}");
        }
    }

    #[test]
    fn a_server_age_counts_toward_freshness() {
        let dir = tempfile::tempdir().expect("temp dir");
        let transport = ScriptedTransport::new(vec![
            RemoteResponse {
                status: 200,
                location: None,
                declared_length: None,
                etag: None,
                last_modified: None,
                cache_control: Some("max-age=60".to_string()),
                date: None,
                age: Some("120".to_string()),
                content_type: None,
                body: Box::new(std::io::Cursor::new(b"body".to_vec())),
            },
            RemoteResponse {
                status: 200,
                location: None,
                declared_length: None,
                etag: None,
                last_modified: None,
                cache_control: Some("max-age=60".to_string()),
                date: None,
                age: Some("0".to_string()),
                content_type: None,
                body: Box::new(std::io::Cursor::new(b"body".to_vec())),
            },
        ]);
        let saw = Arc::clone(&transport);
        let options = RemoteOptions::new().with_cache_dir(dir.path());
        let url = Url::parse("https://example.test/mod.js").expect("url");

        client(options.clone(), Arc::clone(&transport))
            .fetch(&url)
            .expect("first");
        client(options, Arc::clone(&transport))
            .fetch(&url)
            .expect("second");
        assert_eq!(saw.seen.lock().expect("seen").len(), 2);
    }

    #[test]
    fn an_old_date_counts_toward_freshness() {
        let dir = tempfile::tempdir().expect("temp dir");
        let date = httpdate::fmt_http_date(
            SystemTime::now()
                .checked_sub(Duration::from_secs(120))
                .expect("past time"),
        );
        let transport = ScriptedTransport::new(vec![
            RemoteResponse {
                status: 200,
                location: None,
                declared_length: None,
                etag: None,
                last_modified: None,
                cache_control: Some("max-age=60".to_string()),
                date: Some(date),
                age: None,
                content_type: None,
                body: Box::new(std::io::Cursor::new(b"body".to_vec())),
            },
            RemoteResponse {
                status: 200,
                location: None,
                declared_length: None,
                etag: None,
                last_modified: None,
                cache_control: Some("max-age=60".to_string()),
                date: Some(httpdate::fmt_http_date(SystemTime::now())),
                age: None,
                content_type: None,
                body: Box::new(std::io::Cursor::new(b"body".to_vec())),
            },
        ]);
        let saw = Arc::clone(&transport);
        let options = RemoteOptions::new().with_cache_dir(dir.path());
        let url = Url::parse("https://example.test/mod.js").expect("url");

        client(options.clone(), Arc::clone(&transport))
            .fetch(&url)
            .expect("first");
        client(options, Arc::clone(&transport))
            .fetch(&url)
            .expect("second");
        assert_eq!(saw.seen.lock().expect("seen").len(), 2);
    }

    #[test]
    fn a_304_with_a_server_age_does_not_refresh_the_entry() {
        let dir = tempfile::tempdir().expect("temp dir");
        let transport = ScriptedTransport::new(vec![
            RemoteResponse {
                status: 200,
                location: None,
                declared_length: None,
                etag: Some("\"v1\"".to_string()),
                last_modified: None,
                cache_control: Some("max-age=0".to_string()),
                date: None,
                age: None,
                content_type: None,
                body: Box::new(std::io::Cursor::new(b"body".to_vec())),
            },
            RemoteResponse {
                status: 304,
                location: None,
                declared_length: None,
                etag: Some("\"v1\"".to_string()),
                last_modified: None,
                cache_control: Some("max-age=60".to_string()),
                date: None,
                age: Some("120".to_string()),
                content_type: None,
                body: Box::new(std::io::Cursor::new(Vec::new())),
            },
            RemoteResponse {
                status: 200,
                location: None,
                declared_length: None,
                etag: Some("\"v1\"".to_string()),
                last_modified: None,
                cache_control: Some("max-age=0".to_string()),
                date: None,
                age: None,
                content_type: None,
                body: Box::new(std::io::Cursor::new(b"body".to_vec())),
            },
        ]);
        let saw = Arc::clone(&transport);
        let options = RemoteOptions::new().with_cache_dir(dir.path());
        let url = Url::parse("https://example.test/mod.js").expect("url");

        client(options.clone(), Arc::clone(&transport))
            .fetch(&url)
            .expect("first");
        client(options.clone(), Arc::clone(&transport))
            .fetch(&url)
            .expect("revalidate");
        client(options, Arc::clone(&transport))
            .fetch(&url)
            .expect("third");
        let seen = saw.seen.lock().expect("seen");
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[2].1.as_deref(), Some("\"v1\""));
    }

    #[test]
    fn a_malformed_304_date_and_age_keep_the_previous_age() {
        let dir = tempfile::tempdir().expect("temp dir");
        let old_date = httpdate::fmt_http_date(
            SystemTime::now()
                .checked_sub(Duration::from_secs(120))
                .expect("past time"),
        );
        let transport = ScriptedTransport::new(vec![
            RemoteResponse {
                status: 200,
                location: None,
                declared_length: None,
                etag: Some("\"v1\"".to_string()),
                last_modified: None,
                cache_control: Some("max-age=60".to_string()),
                date: Some(old_date),
                age: None,
                content_type: None,
                body: Box::new(std::io::Cursor::new(b"body".to_vec())),
            },
            RemoteResponse {
                status: 304,
                location: None,
                declared_length: None,
                etag: Some("\"v1\"".to_string()),
                last_modified: None,
                cache_control: Some("max-age=60".to_string()),
                date: Some("not-a-date".to_string()),
                age: Some("not-a-number".to_string()),
                content_type: None,
                body: Box::new(std::io::Cursor::new(Vec::new())),
            },
            RemoteResponse {
                status: 200,
                location: None,
                declared_length: None,
                etag: Some("\"v1\"".to_string()),
                last_modified: None,
                cache_control: Some("max-age=0".to_string()),
                date: None,
                age: None,
                content_type: None,
                body: Box::new(std::io::Cursor::new(b"body".to_vec())),
            },
        ]);
        let saw = Arc::clone(&transport);
        let options = RemoteOptions::new().with_cache_dir(dir.path());
        let url = Url::parse("https://example.test/mod.js").expect("url");

        client(options.clone(), Arc::clone(&transport))
            .fetch(&url)
            .expect("first");
        client(options.clone(), Arc::clone(&transport))
            .fetch(&url)
            .expect("malformed revalidation");
        client(options, Arc::clone(&transport))
            .fetch(&url)
            .expect("still stale");
        assert_eq!(saw.seen.lock().expect("seen").len(), 3);
    }

    #[test]
    fn a_fresh_304_metadata_update_allows_reuse() {
        let dir = tempfile::tempdir().expect("temp dir");
        let transport = ScriptedTransport::new(vec![
            RemoteResponse {
                status: 200,
                location: None,
                declared_length: None,
                etag: Some("\"v1\"".to_string()),
                last_modified: None,
                cache_control: Some("max-age=0".to_string()),
                date: None,
                age: None,
                content_type: None,
                body: Box::new(std::io::Cursor::new(b"body".to_vec())),
            },
            RemoteResponse {
                status: 304,
                location: None,
                declared_length: None,
                etag: Some("\"v1\"".to_string()),
                last_modified: None,
                cache_control: Some("max-age=60".to_string()),
                date: Some(httpdate::fmt_http_date(SystemTime::now())),
                age: Some("0".to_string()),
                content_type: None,
                body: Box::new(std::io::Cursor::new(Vec::new())),
            },
        ]);
        let saw = Arc::clone(&transport);
        let options = RemoteOptions::new().with_cache_dir(dir.path());
        let url = Url::parse("https://example.test/mod.js").expect("url");

        client(options.clone(), Arc::clone(&transport))
            .fetch(&url)
            .expect("first");
        client(options.clone(), Arc::clone(&transport))
            .fetch(&url)
            .expect("revalidate");
        let third = client(options, Arc::clone(&transport))
            .fetch(&url)
            .expect("a fresh 304 must make the entry reusable");
        assert_eq!(third.body, b"body");
        assert_eq!(saw.seen.lock().expect("seen").len(), 2);
    }

    #[test]
    fn no_store_is_not_written() {
        let dir = tempfile::tempdir().expect("temp dir");
        let transport = ScriptedTransport::new(vec![response(200, None, "body")]);
        let options = RemoteOptions::new().with_cache_dir(dir.path());
        let url = Url::parse("https://example.test/mod.js").expect("url");
        client(options, Arc::clone(&transport))
            .fetch(&url)
            .expect("fetch");
        let cache = super::Cache::new(dir.path().to_path_buf());
        assert!(cache.load(&url, 1024).is_none());
        assert!(
            cache.state(&url).is_some(),
            "no-store publishes a tombstone"
        );
    }

    #[test]
    fn no_store_removes_a_stale_entry() {
        let dir = tempfile::tempdir().expect("temp dir");
        let transport = ScriptedTransport::new(vec![
            RemoteResponse {
                status: 200,
                location: None,
                declared_length: None,
                etag: Some("\"v1\"".to_string()),
                last_modified: None,
                cache_control: Some("max-age=0".to_string()),
                date: None,
                age: None,
                content_type: None,
                body: Box::new(std::io::Cursor::new(b"body".to_vec())),
            },
            response(200, None, "body"),
        ]);
        let options = RemoteOptions::new().with_cache_dir(dir.path());
        let url = Url::parse("https://example.test/mod.js").expect("url");
        client(options.clone(), Arc::clone(&transport))
            .fetch(&url)
            .expect("first");
        client(options, transport).fetch(&url).expect("second");
        let cache = super::Cache::new(dir.path().to_path_buf());
        assert!(cache.load(&url, 1024).is_none());
        assert!(
            cache.state(&url).is_some(),
            "no-store publishes a tombstone"
        );
    }

    #[test]
    fn cache_file_names_do_not_contain_the_url_or_query() {
        let dir = tempfile::tempdir().expect("temp dir");
        let transport = ScriptedTransport::new(vec![RemoteResponse {
            status: 200,
            location: None,
            declared_length: None,
            etag: None,
            last_modified: None,
            cache_control: Some("max-age=60".to_string()),
            date: None,
            age: None,
            content_type: None,
            body: Box::new(std::io::Cursor::new(b"body".to_vec())),
        }]);
        let options = RemoteOptions::new().with_cache_dir(dir.path());
        let url = Url::parse("https://example.test/mod.js?token=secret").expect("url");
        client(options, transport).fetch(&url).expect("fetch");

        for entry in std::fs::read_dir(dir.path()).expect("cache dir") {
            let name = entry.expect("entry").file_name();
            let name = name.to_string_lossy();
            assert!(!name.contains("example"), "{name}");
            assert!(!name.contains("token"), "{name}");
            assert!(!name.contains("secret"), "{name}");
        }
    }

    #[test]
    fn concurrent_writers_publish_one_complete_entry() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = Arc::new(super::Cache::new(dir.path().to_path_buf()));
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let mut threads = Vec::new();
        for length in 1..=2 {
            let cache = Arc::clone(&cache);
            let url = url.clone();
            threads.push(std::thread::spawn(move || {
                let entry = super::CachedModule {
                    body: vec![b'x'; length * 1024],
                    stored_at: 0,
                    initial_age: 0,
                    max_age: Some(60),
                    etag: None,
                    last_modified: None,
                    generation: "test".to_string(),
                    representation: "test".to_string(),
                    content_type: None,
                };
                cache.store(&url, &entry).expect("store");
            }));
        }
        for thread in threads {
            thread.join().expect("writer");
        }
        let entry = cache.load(&url, 8192).expect("complete entry");
        assert!(matches!(entry.body.len(), 1024 | 2048 | 3072 | 4096));
    }

    #[test]
    fn the_cache_directory_honors_xdg_cache_home_when_absolute() {
        let xdg_abs = std::path::PathBuf::from(if cfg!(windows) {
            r"C:\tmp\xdg-cache"
        } else {
            "/tmp/xdg-cache"
        });
        let home = std::path::PathBuf::from(if cfg!(windows) {
            r"C:\Users\user"
        } else {
            "/home/user"
        });
        assert_eq!(
            super::cache_dir_from(Some(xdg_abs.clone()), Some(home.clone())),
            Some(xdg_abs.join("vaeljs").join("packages"))
        );
        assert_eq!(
            super::cache_dir_from(
                Some(std::path::PathBuf::from("relative-cache")),
                Some(home.clone()),
            ),
            Some(home.join(".cache").join("vaeljs").join("packages"))
        );
        assert_eq!(
            super::cache_dir_from(None, Some(home.clone())),
            Some(home.join(".cache").join("vaeljs").join("packages"))
        );
        assert_eq!(super::cache_dir_from(None, None), None);
    }

    #[test]
    fn the_module_and_total_byte_budgets_are_enforced() {
        let transport = ScriptedTransport::new(vec![
            response(200, None, "aaaa"),
            response(200, None, "bbbb"),
        ]);
        let module_limited = client(options().with_max_remote_modules(1), Arc::clone(&transport));
        let one = Url::parse("https://example.test/one.js").expect("url");
        let two = Url::parse("https://example.test/two.js").expect("url");
        module_limited.fetch(&one).expect("first module");
        let error = module_limited
            .fetch(&two)
            .expect_err("module limit")
            .to_string();
        assert!(error.contains("1 module limit"), "{error}");

        let transport = ScriptedTransport::new(vec![
            response(200, None, "aaaa"),
            response(200, None, "bbbb"),
        ]);
        let byte_limited = client(options().with_max_total_bytes(7), Arc::clone(&transport));
        byte_limited.fetch(&one).expect("first bytes");
        let error = byte_limited
            .fetch(&two)
            .expect_err("byte limit")
            .to_string();
        assert!(
            error.contains("remaining graph budget") || error.contains("byte total limit"),
            "{error}"
        );
    }

    #[test]
    fn the_default_request_limit_is_explicit() {
        assert_eq!(RemoteOptions::new().max_requests(), 512);
        assert_eq!(RemoteOptions::new().with_max_requests(3).max_requests(), 3);
    }

    #[test]
    fn the_request_limit_counts_retries_and_redirects() {
        let transport =
            ScriptedTransport::new(vec![response(200, None, "a"), response(200, None, "b")]);
        let saw = Arc::clone(&transport);
        let request_limited = client(options().with_max_requests(1), transport);
        let url = Url::parse("https://example.test/one.js").expect("url");
        request_limited.fetch(&url).expect("first request");
        let error = request_limited
            .fetch(&url)
            .expect_err("the retry exceeds the request cap")
            .to_string();
        assert!(error.contains("1 request limit"), "{error}");
        assert_eq!(saw.seen.lock().expect("seen").len(), 1);

        let transport = ScriptedTransport::new(vec![response(302, Some("/next.js"), "")]);
        let saw = Arc::clone(&transport);
        let client = client(options().with_max_requests(1), transport);
        let error = client
            .fetch(&url)
            .expect_err("the redirect hop exceeds the request cap")
            .to_string();
        assert!(error.contains("1 request limit"), "{error}");
        assert_eq!(saw.seen.lock().expect("seen").len(), 1);
    }

    #[test]
    fn a_request_rejected_by_the_cap_does_not_write_a_revision() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path().to_path_buf());
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let transport = ScriptedTransport::new(vec![response(200, None, "a")]);
        let client = client(
            RemoteOptions::new()
                .with_cache_dir(dir.path())
                .with_max_requests(1),
            transport,
        );
        client.fetch(&url).expect("first request");
        let error = client
            .fetch(&url)
            .expect_err("second request rejected")
            .to_string();
        assert!(error.contains("1 request limit"), "{error}");
        let revision = std::fs::read_to_string(cache.revision_path(&url)).expect("revision file");
        assert_eq!(revision, "1\n");
    }

    #[test]
    fn a_failed_import_keeps_its_distinct_attempt_slot() {
        let transport =
            ScriptedTransport::new(vec![response(200, None, "aa"), response(200, None, "bb")]);
        let saw = Arc::clone(&transport);
        let client = client(
            options()
                .with_max_module_bytes(1)
                .with_max_remote_modules(1),
            transport,
        );
        let one = Url::parse("https://example.test/one.js").expect("url");
        let two = Url::parse("https://example.test/two.js").expect("url");
        client.fetch(&one).expect_err("the first body is oversized");
        let error = client
            .fetch(&two)
            .expect_err("the failed import kept its slot")
            .to_string();
        assert!(error.contains("1 module limit"), "{error}");
        assert_eq!(saw.seen.lock().expect("seen").len(), 1);
    }

    #[test]
    fn retrying_the_same_failed_import_does_not_consume_another_slot() {
        let transport = ScriptedTransport::new(vec![
            response(200, None, "aaa"),
            response(200, None, "aa"),
            response(200, None, "bb"),
        ]);
        let saw = Arc::clone(&transport);
        let client = client(
            options()
                .with_max_module_bytes(2)
                .with_max_remote_modules(1),
            transport,
        );
        let one = Url::parse("https://example.test/one.js").expect("url");
        let two = Url::parse("https://example.test/two.js").expect("url");
        client.fetch(&one).expect_err("the first attempt fails");
        client
            .fetch(&one)
            .expect("retrying the same URL reuses its distinct slot");
        let error = client
            .fetch(&two)
            .expect_err("a new URL needs another slot")
            .to_string();
        assert!(error.contains("1 module limit"), "{error}");
        assert_eq!(saw.seen.lock().expect("seen").len(), 2);
    }

    #[test]
    fn the_retained_redaction_url_set_is_bounded() {
        let transport = ScriptedTransport::new(vec![
            response(200, None, "a"),
            response(302, Some("https://example.test/redirected.js"), ""),
            response(200, None, "b"),
        ]);
        let client = client(options().with_max_remote_modules(1), transport);
        let one = Url::parse("https://example.test/one.js").expect("url");
        client.fetch(&one).expect("first final URL is recorded");
        let error = client
            .fetch(&one)
            .expect_err("a retry with a new final URL exceeds the redaction cap")
            .to_string();
        assert!(error.contains("cannot retain"), "{error}");
    }

    #[test]
    fn a_lock_shorter_than_the_lock_budget_times_out_after_the_deadline() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path().to_path_buf());
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let _held = cache
            .lock(&url, Instant::now() + Duration::from_secs(5))
            .expect("held lock");
        let transport = ScriptedTransport::new(vec![response(200, None, "body")]);
        let saw = Arc::clone(&transport);
        let client = client(
            RemoteOptions::new()
                .with_cache_dir(dir.path())
                .with_timeout(Duration::from_millis(50)),
            transport,
        );
        let started = Instant::now();
        let error = client
            .fetch(&url)
            .expect_err("deadline is exhausted by the lock")
            .to_string();
        assert!(error.contains("timed out"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(saw.seen.lock().expect("seen").is_empty());
    }

    #[test]
    fn a_held_lock_does_not_block_the_fetch_for_the_whole_deadline() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path().to_path_buf());
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let _held = cache
            .lock(&url, Instant::now() + Duration::from_secs(5))
            .expect("held lock");
        let transport = ScriptedTransport::new(vec![RemoteResponse {
            status: 200,
            location: None,
            declared_length: None,
            etag: None,
            last_modified: None,
            cache_control: Some("max-age=60".to_string()),
            date: None,
            age: None,
            content_type: None,
            body: Box::new(std::io::Cursor::new(b"body".to_vec())),
        }]);
        let client = client(RemoteOptions::new().with_cache_dir(dir.path()), transport);
        let started = Instant::now();
        let fetched = client.fetch(&url).expect("network fallback");
        assert_eq!(fetched.body, b"body");
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(cache.load(&url, 1024).is_none());
    }

    #[test]
    fn a_held_cache_lock_is_bounded_by_the_fetch_deadline() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path().to_path_buf());
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let _held = cache
            .lock(&url, Instant::now() + Duration::from_secs(5))
            .expect("held lock");

        let started = Instant::now();
        let error = cache
            .next_revision(&url, Instant::now() + Duration::from_millis(50))
            .expect_err("revision lock must expire");
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(1));

        let entry = super::CachedModule {
            body: b"body".to_vec(),
            stored_at: 1,
            initial_age: 0,
            max_age: Some(60),
            etag: None,
            last_modified: None,
            generation: "0001".to_string(),
            representation: "test".to_string(),
            content_type: None,
        };
        let started = Instant::now();
        let error = cache
            .store_if_newer(&url, &entry, Instant::now() + Duration::from_millis(50))
            .expect_err("publication lock must expire");
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn a_failed_revision_allocation_skips_cache_publication() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path().to_path_buf());
        let url = Url::parse("https://example.test/mod.js").expect("url");
        std::fs::create_dir_all(cache.revision_path(&url)).expect("revision blocker");
        let transport = ScriptedTransport::new(vec![RemoteResponse {
            status: 200,
            location: None,
            declared_length: None,
            etag: None,
            last_modified: None,
            cache_control: Some("max-age=60".to_string()),
            date: None,
            age: None,
            content_type: None,
            body: Box::new(std::io::Cursor::new(b"body".to_vec())),
        }]);
        let client = client(RemoteOptions::new().with_cache_dir(dir.path()), transport);
        client.fetch(&url).expect("network fetch still succeeds");
        assert!(
            cache.load(&url, 1024).is_none(),
            "a request without a revision must not publish"
        );
    }

    #[test]
    fn a_failed_revision_does_not_apply_a_no_store_tombstone() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path().to_path_buf());
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let old = super::CachedModule {
            body: b"old".to_vec(),
            stored_at: 1,
            initial_age: 0,
            max_age: Some(0),
            etag: None,
            last_modified: None,
            generation: "0001".to_string(),
            representation: "test".to_string(),
            content_type: None,
        };
        cache.store(&url, &old).expect("old store");
        std::fs::create_dir_all(cache.revision_path(&url)).expect("revision blocker");
        let transport = ScriptedTransport::new(vec![response(200, None, "new")]);
        let client = client(RemoteOptions::new().with_cache_dir(dir.path()), transport);
        client.fetch(&url).expect("network fetch still succeeds");
        assert_eq!(
            cache.load(&url, 1024).expect("old entry remains").body,
            b"old"
        );
    }

    #[test]
    fn an_entry_failed_on_a_cached_over_budget_body_clears_redactions() {
        let dir = tempfile::tempdir().expect("temp dir");
        let transport = ScriptedTransport::new(vec![
            RemoteResponse {
                status: 200,
                location: None,
                declared_length: None,
                etag: None,
                last_modified: None,
                cache_control: Some("max-age=60".to_string()),
                date: None,
                age: None,
                content_type: None,
                body: Box::new(std::io::Cursor::new(b"0123456789".to_vec())),
            },
            response(200, None, "ok"),
        ]);
        let url = Url::parse("https://example.test/cached.js").expect("url");
        let other = Url::parse("https://example.test/other.js").expect("url");
        client(
            RemoteOptions::new()
                .with_max_total_bytes(100)
                .with_cache_dir(dir.path()),
            Arc::clone(&transport),
        )
        .fetch_entry(&url)
        .expect("prime cache");

        let retry = client(
            RemoteOptions::new()
                .with_max_total_bytes(5)
                .with_max_remote_modules(1)
                .with_cache_dir(dir.path()),
            Arc::clone(&transport),
        );
        let error = retry
            .fetch_entry(&url)
            .expect_err("the cached body exceeds the total budget")
            .to_string();
        assert!(error.contains("5 byte total limit"), "{error}");
        retry
            .fetch_entry(&other)
            .expect("the failed cached entry must not retain a redaction URL");
    }

    // Inspect the exact counter without transferring the default 128 MiB.
    #[test]
    fn cold_npm_budget_charges_partial_and_oversized_bodies() {
        use std::sync::atomic::Ordering;

        struct FailedBody;
        impl Read for FailedBody {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("scripted body failure"))
            }
        }
        let partial = || RemoteResponse {
            body: Box::new((&b"ab"[..]).chain(FailedBody)),
            ..response(200, None, "")
        };
        let url = Url::parse("https://example.test/registry").unwrap();
        let options = RemoteOptions::new().with_max_module_bytes(3);
        assert_eq!(options.explicit_max_total_bytes(), None);
        for explicit in [None, Some(3)] {
            let options = match explicit {
                Some(limit) => options.clone().with_max_total_bytes(limit),
                None => options.clone(),
            };
            assert_eq!(options.explicit_max_total_bytes(), explicit);
            let client = client(
                options,
                ScriptedTransport::new(vec![
                    partial(),
                    response(200, None, "abcd"),
                    response(200, None, "abc"),
                ]),
            )
            .for_npm_registry();
            assert!(matches!(
                client.fetch(&url),
                Err(RemoteError::BodyReadFailed { .. })
            ));
            assert!(matches!(
                client.fetch(&url),
                Err(RemoteError::BodyLimitExceeded { .. })
            ));
            assert_eq!(
                client.budget.npm_bytes.load(Ordering::SeqCst),
                if explicit.is_none() { 6 } else { 0 }
            );
            assert_eq!(client.budget.bytes.load(Ordering::SeqCst), 0);
            assert_eq!(client.fetch(&url).unwrap().body, b"abc");
            assert_eq!(
                client.budget.npm_bytes.load(Ordering::SeqCst),
                if explicit.is_none() { 9 } else { 0 }
            );
            assert_eq!(
                client.budget.bytes.load(Ordering::SeqCst),
                explicit.unwrap_or(0)
            );
        }
    }

    #[test]
    fn a_rejected_graph_admission_does_not_publish_a_cache_entry() {
        let dir = tempfile::tempdir().expect("temp dir");
        let transport = ScriptedTransport::new(vec![
            RemoteResponse {
                status: 200,
                location: None,
                declared_length: None,
                etag: None,
                last_modified: None,
                cache_control: Some("max-age=60".to_string()),
                date: None,
                age: None,
                content_type: None,
                body: Box::new(std::io::Cursor::new(b"aa".to_vec())),
            },
            RemoteResponse {
                status: 200,
                location: None,
                declared_length: None,
                etag: None,
                last_modified: None,
                cache_control: Some("max-age=60".to_string()),
                date: None,
                age: None,
                content_type: None,
                body: Box::new(std::io::Cursor::new(b"bb".to_vec())),
            },
        ]);
        let client = client(
            RemoteOptions::new()
                .with_max_total_bytes(3)
                .with_cache_dir(dir.path()),
            transport,
        );
        let one = Url::parse("https://example.test/one.js").expect("url");
        let two = Url::parse("https://example.test/two.js").expect("url");
        client.fetch(&one).expect("first body fits");
        let error = client
            .fetch(&two)
            .expect_err("remaining budget is one byte")
            .to_string();
        assert!(error.contains("remaining graph budget"), "{error}");
        assert_eq!(
            std::fs::read_dir(dir.path())
                .expect("cache dir")
                .filter_map(Result::ok)
                .filter(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .chars()
                        .all(|character| character.is_ascii_hexdigit())
                })
                .count(),
            1,
            "the rejected module must not be cached"
        );
    }

    #[test]
    fn malformed_cache_headers_and_lengths_are_rejected_before_allocation() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path().to_path_buf());
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let path = cache.path(&url);
        std::fs::create_dir_all(dir.path()).expect("cache dir");

        let mut huge_line = format!("{}\n", super::CACHE_MAGIC).into_bytes();
        huge_line.extend(std::iter::repeat_n(b'9', 1_000_000));
        std::fs::write(&path, huge_line).expect("huge line");
        assert!(cache.load(&url, 1024).is_none());

        let metadata =
            "stored=1\ninitial-age=0\nbody-length=999999999\nbody-sha256=00\ngeneration=test\n";
        std::fs::write(
            &path,
            format!("{}\n{}\n{}", super::CACHE_MAGIC, metadata.len(), metadata),
        )
        .expect("huge body length");
        assert!(
            cache.load(&url, 1024).is_none(),
            "an oversized body length must be rejected before allocation"
        );
    }

    #[test]
    fn a_replaced_cache_file_does_not_mix_metadata_and_body() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path().to_path_buf());
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let old = super::CachedModule {
            body: b"old body".to_vec(),
            stored_at: 1,
            initial_age: 0,
            max_age: Some(60),
            etag: None,
            last_modified: None,
            generation: "0001".to_string(),
            representation: "test".to_string(),
            content_type: None,
        };
        cache.store(&url, &old).expect("old store");
        let (mut reader, _entry, expected_length, expected_digest) =
            cache.open_entry(&url).expect("open old");

        let new = super::CachedModule {
            body: b"new body".to_vec(),
            stored_at: 2,
            initial_age: 0,
            max_age: Some(60),
            etag: None,
            last_modified: None,
            generation: "0002".to_string(),
            representation: "test".to_string(),
            content_type: None,
        };
        cache.store(&url, &new).expect("new store");

        let mut body = vec![0u8; expected_length];
        reader.read_exact(&mut body).expect("old handle body");
        assert_eq!(body, b"old body");
        assert!(
            expected_digest.eq_ignore_ascii_case(&hex_encode(&Sha256::digest(&body))),
            "the opened handle must stay on one generation"
        );
        assert_eq!(cache.load(&url, 1024).expect("new").body, b"new body");
    }

    #[test]
    fn cache_rejects_a_modified_or_truncated_body() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path().to_path_buf());
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let entry = super::CachedModule {
            body: b"export default 1;\n".to_vec(),
            stored_at: 1,
            initial_age: 0,
            max_age: Some(60),
            etag: None,
            last_modified: None,
            generation: "test".to_string(),
            representation: "test".to_string(),
            content_type: None,
        };
        cache.store(&url, &entry).expect("store");
        assert!(cache.load(&url, 1024).is_some());

        let path = cache.path(&url);
        let original = std::fs::read(&path).expect("read cache");
        let needle = b"export default 1;\n";
        let replacement = b"export default 2;\n";
        let offset = original
            .windows(needle.len())
            .position(|window| window == needle)
            .expect("body in cache file");
        let mut tampered = original.clone();
        tampered[offset..offset + needle.len()].copy_from_slice(replacement);
        std::fs::write(&path, &tampered).expect("write tampered");
        assert!(
            cache.load(&url, 1024).is_none(),
            "a modified body must miss"
        );

        std::fs::write(&path, &original[..original.len() - 2]).expect("truncate");
        assert!(
            cache.load(&url, 1024).is_none(),
            "a truncated body must miss"
        );

        std::fs::write(&path, &original).expect("restore");
        assert_eq!(cache.load(&url, 1024).expect("restored").body, entry.body);

        let mut appended = original;
        appended.push(b'x');
        std::fs::write(&path, appended).expect("append");
        assert!(
            cache.load(&url, 1024).is_none(),
            "appended bytes must be rejected"
        );
    }

    #[test]
    fn a_corrupt_cache_entry_is_refetched_not_executed() {
        let dir = tempfile::tempdir().expect("temp dir");
        let transport = ScriptedTransport::new(vec![
            RemoteResponse {
                status: 200,
                location: None,
                declared_length: None,
                etag: None,
                last_modified: None,
                cache_control: Some("max-age=60".to_string()),
                date: None,
                age: None,
                content_type: None,
                body: Box::new(std::io::Cursor::new(b"export default 1;".to_vec())),
            },
            RemoteResponse {
                status: 200,
                location: None,
                declared_length: None,
                etag: None,
                last_modified: None,
                cache_control: Some("max-age=60".to_string()),
                date: None,
                age: None,
                content_type: None,
                body: Box::new(std::io::Cursor::new(b"export default 2;".to_vec())),
            },
        ]);
        let saw = Arc::clone(&transport);
        let options = RemoteOptions::new().with_cache_dir(dir.path());
        let url = Url::parse("https://example.test/mod.js").expect("url");
        client(options.clone(), Arc::clone(&transport))
            .fetch(&url)
            .expect("first fetch");

        let cache = super::Cache::new(dir.path().to_path_buf());
        let path = cache.path(&url);
        let original = std::fs::read(&path).expect("cache file");
        let mut tampered = original.clone();
        let needle = b"export default 1;";
        let replacement = b"export default 9;";
        let offset = tampered
            .windows(needle.len())
            .position(|window| window == needle)
            .expect("body");
        tampered[offset..offset + needle.len()].copy_from_slice(replacement);
        std::fs::write(&path, tampered).expect("tamper");

        let fetched = client(options, transport).fetch(&url).expect("refetch");
        assert_eq!(fetched.body, b"export default 2;");
        assert_eq!(saw.seen.lock().expect("seen").len(), 2);
    }

    #[test]
    fn concurrent_readers_never_observe_a_partial_entry() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = Arc::new(super::Cache::new(dir.path().to_path_buf()));
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut readers = Vec::new();
        for _ in 0..2 {
            let cache = Arc::clone(&cache);
            let url = url.clone();
            let stop = Arc::clone(&stop);
            readers.push(std::thread::spawn(move || {
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    if let Some(entry) = cache.load(&url, 8192) {
                        assert_eq!(entry.body.len(), 1024);
                        assert!(matches!(entry.body[0], b'a'..=b'd'));
                    }
                    std::thread::yield_now();
                }
            }));
        }
        let mut writers = Vec::new();
        for index in 0..2u8 {
            let cache = Arc::clone(&cache);
            let url = url.clone();
            writers.push(std::thread::spawn(move || {
                for _ in 0..10 {
                    let entry = super::CachedModule {
                        body: vec![b'a' + index; 1024],
                        stored_at: 1,
                        initial_age: 0,
                        max_age: Some(60),
                        etag: None,
                        last_modified: None,
                        generation: "test".to_string(),
                        representation: "test".to_string(),
                        content_type: None,
                    };
                    // Cache publication is best-effort; a lock timeout is
                    // allowed and must never expose a partial entry.
                    let _ = cache.store(&url, &entry);
                }
            }));
        }
        for writer in writers {
            writer.join().expect("writer");
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        for reader in readers {
            reader.join().expect("reader");
        }
        assert_eq!(cache.load(&url, 8192).expect("final").body.len(), 1024);
    }

    #[cfg(feature = "network")]
    mod network_tests {
        use std::io::Read;
        use std::io::Write;
        use std::net::TcpListener;
        use std::process::Command;
        use std::process::Stdio;
        use std::sync::Arc;
        use std::sync::atomic::AtomicUsize;
        use std::sync::atomic::Ordering;
        use std::time::Duration;

        use url::Url;

        use super::super::RemoteClient;
        use super::super::RemoteOptions;
        use super::super::RemoteRequest;
        use super::super::RemoteTransport;
        use super::super::UreqTransport;

        fn certificate() -> (Vec<u8>, Vec<u8>) {
            let certified = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string()])
                .expect("self-signed certificate");
            (
                certified.cert.der().to_vec(),
                certified.signing_key.serialize_der(),
            )
        }

        fn spawn_tls_server(
            cert_der: Vec<u8>,
            key_der: Vec<u8>,
        ) -> (u16, std::thread::JoinHandle<()>) {
            use rustls::pki_types::CertificateDer;
            use rustls::pki_types::PrivateKeyDer;
            use rustls::pki_types::PrivatePkcs8KeyDer;

            let config = {
                // Deliberately use the pure-Rust `ring` provider (`rustls 0.23.48` deprecated it in favor of `aws-lc-rs`).
                #[allow(deprecated)]
                let provider = Arc::new(rustls::crypto::ring::default_provider());
                rustls::ServerConfig::builder_with_provider(provider)
            }
            .with_safe_default_protocol_versions()
            .expect("server protocol versions")
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(cert_der)],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_der)),
            )
            .expect("server config");
            let config = Arc::new(config);
            let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
            let port = listener.local_addr().expect("addr").port();
            let handle = std::thread::spawn(move || {
                let Ok((tcp, _)) = listener.accept() else {
                    return;
                };
                let Ok(connection) = rustls::ServerConnection::new(config) else {
                    return;
                };
                let mut stream = rustls::StreamOwned::new(connection, tcp);
                let mut request = [0u8; 4096];
                let _ = stream.read(&mut request);
                let body = b"export default 1;\n";
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.write_all(body);
                let _ = stream.flush();
            });
            (port, handle)
        }

        fn spawn_tls_server_with_response(
            cert_der: Vec<u8>,
            key_der: Vec<u8>,
            response: Vec<u8>,
        ) -> (u16, std::thread::JoinHandle<()>) {
            use rustls::pki_types::CertificateDer;
            use rustls::pki_types::PrivateKeyDer;
            use rustls::pki_types::PrivatePkcs8KeyDer;

            let config = {
                // Deliberately use the pure-Rust `ring` provider (`rustls 0.23.48` deprecated it in favor of `aws-lc-rs`).
                #[allow(deprecated)]
                let provider = Arc::new(rustls::crypto::ring::default_provider());
                rustls::ServerConfig::builder_with_provider(provider)
            }
            .with_safe_default_protocol_versions()
            .expect("server protocol versions")
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(cert_der)],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_der)),
            )
            .expect("server config");
            let config = Arc::new(config);
            let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
            let port = listener.local_addr().expect("addr").port();
            let handle = std::thread::spawn(move || {
                let Ok((tcp, _)) = listener.accept() else {
                    return;
                };
                let Ok(connection) = rustls::ServerConnection::new(config) else {
                    return;
                };
                let mut stream = rustls::StreamOwned::new(connection, tcp);
                let mut request = [0u8; 4096];
                let _ = stream.read(&mut request);
                let _ = stream.write_all(&response);
                let _ = stream.flush();
            });
            (port, handle)
        }

        fn spawn_counting_tls_server(
            cert_der: Vec<u8>,
            key_der: Vec<u8>,
            expected: usize,
        ) -> (u16, Arc<AtomicUsize>, std::thread::JoinHandle<()>) {
            use rustls::pki_types::CertificateDer;
            use rustls::pki_types::PrivateKeyDer;
            use rustls::pki_types::PrivatePkcs8KeyDer;

            let config = {
                // Deliberately use the pure-Rust `ring` provider (`rustls 0.23.48` deprecated it in favor of `aws-lc-rs`).
                #[allow(deprecated)]
                let provider = Arc::new(rustls::crypto::ring::default_provider());
                rustls::ServerConfig::builder_with_provider(provider)
            }
            .with_safe_default_protocol_versions()
            .expect("server protocol versions")
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(cert_der)],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_der)),
            )
            .expect("server config");
            let config = Arc::new(config);
            let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
            listener
                .set_nonblocking(true)
                .expect("nonblocking listener");
            let port = listener.local_addr().expect("addr").port();
            let accepted = Arc::new(AtomicUsize::new(0));
            let count = Arc::clone(&accepted);
            let handle = std::thread::spawn(move || {
                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                while count.load(Ordering::SeqCst) < expected
                    && std::time::Instant::now() < deadline
                {
                    match listener.accept() {
                        Ok((tcp, _)) => {
                            // macOS/BSD `accept()` inherits `O_NONBLOCK` from a non-blocking
                            // listener; restore blocking mode for `rustls::StreamOwned`.
                            let _ = tcp.set_nonblocking(false);
                            count.fetch_add(1, Ordering::SeqCst);
                            let config = Arc::clone(&config);
                            std::thread::spawn(move || {
                                let Ok(connection) = rustls::ServerConnection::new(config) else {
                                    return;
                                };
                                let mut stream = rustls::StreamOwned::new(connection, tcp);
                                let mut request = [0u8; 4096];
                                let _ = stream.read(&mut request);
                                let body = b"export default 1;\n";
                                let response = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
                                    body.len()
                                );
                                let _ = stream.write_all(response.as_bytes());
                                let _ = stream.write_all(body);
                                let _ = stream.flush();
                                // Hold the connection open long enough that a
                                // pooling client would try to reuse it.
                                std::thread::sleep(Duration::from_secs(2));
                            });
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => return,
                    }
                }
            });
            (port, accepted, handle)
        }

        fn trusted_tls_config(cert_der: &[u8]) -> ureq::tls::TlsConfig {
            // Deliberately use the pure-Rust `ring` provider (`rustls 0.23.48` deprecated it in favor of `aws-lc-rs`).
            #[allow(deprecated)]
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::Rustls)
                .unversioned_rustls_crypto_provider(provider)
                .root_certs(ureq::tls::RootCerts::Specific(Arc::new(vec![
                    ureq::tls::Certificate::from_der(cert_der).to_owned(),
                ])))
                .build()
        }

        fn trusted_agent(cert_der: &[u8]) -> ureq::Agent {
            let config = UreqTransport::config_with_policy(
                Duration::from_secs(5),
                0,
                0,
                trusted_tls_config(cert_der),
            );
            UreqTransport::agent_with_config_and_policy(
                config,
                true,
                super::super::DEFAULT_DNS_TIMEOUT,
            )
        }

        #[test]
        fn transport_preserves_non_ascii_utf8_location_and_etag_headers() {
            let (cert_der, key_der) = certificate();
            let body = b"redirecting";
            let mut response = format!(
                "HTTP/1.1 302 Found\r\nLocation: /café\r\nETag: \"café-tag\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .into_bytes();
            response.extend_from_slice(body);
            let (port, handle) =
                spawn_tls_server_with_response(cert_der.clone(), key_der, response);
            let url = Url::parse(&format!("https://127.0.0.1:{port}/mod.js")).expect("url");
            let transport =
                UreqTransport::with_agent_allowing_private_ips(trusted_agent(&cert_der), true);
            let response = transport
                .get(&RemoteRequest {
                    url: &url,
                    timeout: Duration::from_secs(5),
                    if_none_match: None,
                    if_modified_since: None,
                    authorization: None,
                    accept: None,
                })
                .expect("request succeeds");
            handle.join().expect("server");
            assert_eq!(response.status, 302);
            assert_eq!(response.location.as_deref(), Some("/café"));
            assert_eq!(
                response.etag.as_deref(),
                Some("\"caf\u{e9}-tag\""),
                "non-ASCII UTF-8 header values must be preserved, not dropped"
            );
        }

        #[test]
        fn default_transport_blocks_private_and_loopback_ips_without_connecting() {
            // Default `UreqTransport::new(false)` must refuse private/loopback/metadata
            // literals and `localhost` DNS before touching any socket.
            let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
            let port = listener.local_addr().expect("addr").port();
            listener.set_nonblocking(true).expect("nonblocking");

            let client = RemoteClient::new(RemoteOptions::new().without_cache());
            for bad_url in [
                format!("https://127.0.0.1:{port}/mod.js?token=sentinel"),
                format!("https://localhost:{port}/mod.js?token=sentinel"),
                "https://[::1]/mod.js?token=sentinel".to_owned(),
                "https://169.254.169.254/latest/meta-data?token=sentinel".to_owned(),
                "https://10.0.0.1/mod.js?token=sentinel".to_owned(),
                "https://172.16.0.1/mod.js?token=sentinel".to_owned(),
                "https://192.168.1.1/mod.js?token=sentinel".to_owned(),
                "https://0.0.0.0/mod.js?token=sentinel".to_owned(),
                "https://[fc00::1]/mod.js?token=sentinel".to_owned(),
                "https://[fe80::1]/mod.js?token=sentinel".to_owned(),
                "https://[::ffff:127.0.0.1]/mod.js?token=sentinel".to_owned(),
                "https://[::ffff:169.254.169.254]/mod.js?token=sentinel".to_owned(),
            ] {
                let url = Url::parse(&bad_url).expect("url");
                let err = client
                    .fetch(&url)
                    .expect_err("private IP must be blocked by default");
                let msg = err.to_string();
                assert!(!msg.contains("sentinel"), "{msg}");
                assert!(
                    msg.contains("private or non-public IP address refused"),
                    "expected SSRF refusal for {bad_url}, got: {msg}"
                );
            }
            assert!(
                listener.accept().is_err(),
                "SSRF guard must block before opening TCP connection"
            );
        }

        #[test]
        fn a_real_transport_error_never_echoes_the_query() {
            let url = Url::parse("https://127.0.0.1:1/mod.js?token=sentinel").expect("url");
            let error = UreqTransport::new(true)
                .get(&RemoteRequest {
                    url: &url,
                    timeout: Duration::from_secs(1),
                    if_none_match: None,
                    if_modified_since: None,
                    authorization: None,
                    accept: None,
                })
                .err()
                .expect("connection refused");
            assert!(!error.contains("sentinel"), "{error}");
            assert!(!error.contains("token"), "{error}");
        }

        #[test]
        fn the_production_transport_negotiates_tls_and_rejects_an_untrusted_certificate() {
            let (cert_der, key_der) = certificate();

            let (port, handle) = spawn_tls_server(cert_der.clone(), key_der.clone());
            let url = Url::parse(&format!("https://127.0.0.1:{port}/mod.js?token=sentinel"))
                .expect("url");
            let untrusted = UreqTransport::new(true);
            let error = untrusted
                .get(&RemoteRequest {
                    url: &url,
                    timeout: Duration::from_secs(5),
                    if_none_match: None,
                    if_modified_since: None,
                    authorization: None,
                    accept: None,
                })
                .err()
                .expect("a self-signed certificate is untrusted");
            assert!(!error.contains("sentinel"), "{error}");
            assert!(!error.contains(&port.to_string()), "{error}");
            handle.join().expect("server");

            let (port, handle) = spawn_tls_server(cert_der.clone(), key_der);
            let url = Url::parse(&format!("https://127.0.0.1:{port}/mod.js")).expect("url");
            let transport =
                UreqTransport::with_agent_allowing_private_ips(trusted_agent(&cert_der), true);
            let response = transport
                .get(&RemoteRequest {
                    url: &url,
                    timeout: Duration::from_secs(5),
                    if_none_match: None,
                    if_modified_since: None,
                    authorization: None,
                    accept: None,
                })
                .expect("trusted TLS response");
            assert_eq!(response.status, 200);
            let mut body = Vec::new();
            response
                .body
                .take(1024)
                .read_to_end(&mut body)
                .expect("body");
            assert_eq!(body, b"export default 1;\n");
            handle.join().expect("server");
        }

        #[test]
        fn production_transport_does_not_hide_pooled_retries() {
            let (cert_der, key_der) = certificate();
            let (port, accepted, handle) = spawn_counting_tls_server(cert_der.clone(), key_der, 2);
            let url = Url::parse(&format!("https://127.0.0.1:{port}/mod.js")).expect("url");
            let transport =
                UreqTransport::with_agent_allowing_private_ips(trusted_agent(&cert_der), true);
            for _ in 0..2 {
                let response = transport
                    .get(&RemoteRequest {
                        url: &url,
                        timeout: Duration::from_secs(5),
                        if_none_match: None,
                        if_modified_since: None,
                        authorization: None,
                        accept: None,
                    })
                    .expect("TLS response");
                assert_eq!(response.status, 200);
                let mut body = Vec::new();
                response
                    .body
                    .take(1024)
                    .read_to_end(&mut body)
                    .expect("consume body");
            }
            handle.join().expect("server");
            assert_eq!(
                accepted.load(Ordering::SeqCst),
                2,
                "two consumed responses must open two connections with pooling disabled"
            );
        }

        #[test]
        fn enabling_idle_pooling_breaks_the_connection_count() {
            let (cert_der, key_der) = certificate();
            let (port, accepted, _handle) = spawn_counting_tls_server(cert_der.clone(), key_der, 2);
            let url = Url::parse(&format!("https://127.0.0.1:{port}/mod.js")).expect("url");
            // Deliberately override the shared production policy to allow pooling.
            let config = UreqTransport::config_with_policy(
                Duration::from_millis(500),
                1,
                1,
                trusted_tls_config(&cert_der),
            );
            let agent = UreqTransport::agent_with_config_and_policy(
                config,
                true,
                super::super::DEFAULT_DNS_TIMEOUT,
            );
            let transport = UreqTransport::with_agent_allowing_private_ips(agent, true);
            let first = transport
                .get(&RemoteRequest {
                    url: &url,
                    timeout: Duration::from_millis(500),
                    if_none_match: None,
                    if_modified_since: None,
                    authorization: None,
                    accept: None,
                })
                .expect("first response");
            let mut body = Vec::new();
            first
                .body
                .take(1024)
                .read_to_end(&mut body)
                .expect("consume first body");
            let second = transport.get(&RemoteRequest {
                url: &url,
                timeout: Duration::from_millis(500),
                if_none_match: None,
                if_modified_since: None,
                authorization: None,
                accept: None,
            });
            assert!(
                second.is_err(),
                "with pooling enabled the second request reuses the held connection"
            );
            assert_eq!(
                accepted.load(Ordering::SeqCst),
                1,
                "pooling hides the second request from the connection count"
            );
        }

        /// Child half of [`production_transport_does_not_use_an_ambient_proxy`].
        #[test]
        fn ambient_proxy_child() {
            let Some(destination) = std::env::var_os("VAELJS_DIRECT_DEST") else {
                return;
            };
            let Some(marker) = std::env::var_os("VAELJS_PROXY_MARKER") else {
                return;
            };
            let url = Url::parse(&format!(
                "https://127.0.0.1:{}/mod.js?token=sentinel",
                destination.to_string_lossy()
            ))
            .expect("url");
            let transport = UreqTransport::new(true);
            let _ = transport.get(&RemoteRequest {
                url: &url,
                timeout: Duration::from_secs(2),
                if_none_match: None,
                if_modified_since: None,
                authorization: None,
                accept: None,
            });
            std::fs::write(marker, "completed").expect("completion marker");
        }

        #[test]
        fn production_transport_does_not_use_an_ambient_proxy() {
            if std::env::var_os("VAELJS_PROXY_CHILD").is_some() {
                return;
            }
            let proxy_listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind proxy observer");
            proxy_listener
                .set_nonblocking(true)
                .expect("nonblocking proxy listener");
            let proxy_port = proxy_listener.local_addr().expect("proxy addr").port();
            let direct_listener =
                TcpListener::bind(("127.0.0.1", 0)).expect("bind direct observer");
            direct_listener
                .set_nonblocking(true)
                .expect("nonblocking direct listener");
            let direct_port = direct_listener.local_addr().expect("direct addr").port();
            let dir = tempfile::tempdir().expect("marker dir");
            let marker = dir.path().join("completed");
            let proxy = format!("http://user:secret@127.0.0.1:{proxy_port}");
            let mut child = Command::new(std::env::current_exe().expect("test binary"))
                .args([
                    "remote::tests::network_tests::ambient_proxy_child",
                    "--exact",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env("HTTPS_PROXY", &proxy)
                .env("HTTP_PROXY", &proxy)
                .env("ALL_PROXY", &proxy)
                .env("VAELJS_PROXY_CHILD", "1")
                .env("VAELJS_DIRECT_DEST", direct_port.to_string())
                .env("VAELJS_PROXY_MARKER", &marker)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn child test");
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            let mut direct_reached = false;
            loop {
                if let Ok((_stream, _)) = proxy_listener.accept() {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("production transport contacted an ambient proxy");
                }
                if let Ok((_stream, _)) = direct_listener.accept() {
                    direct_reached = true;
                }
                if marker.exists() {
                    assert!(
                        direct_reached,
                        "the direct synthetic destination was not reached"
                    );
                    let status = child.wait().expect("child status");
                    assert!(status.success(), "child test failed: {status}");
                    return;
                }
                if let Some(status) = child.try_wait().expect("child status") {
                    if !direct_reached {
                        direct_reached = direct_listener.accept().is_ok();
                    }
                    assert!(status.success(), "child test failed: {status}");
                    assert!(
                        direct_reached,
                        "the direct synthetic destination was not reached"
                    );
                    assert!(
                        marker.exists(),
                        "the child did not write its completion marker"
                    );
                    return;
                }
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("child test did not finish");
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    #[test]
    fn an_older_304_cannot_replace_a_newer_200() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path().to_path_buf());
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let old = super::CachedModule {
            body: b"old".to_vec(),
            stored_at: 1,
            initial_age: 0,
            max_age: Some(60),
            etag: Some("\"old\"".to_string()),
            last_modified: None,
            generation: "0001".to_string(),
            representation: "test".to_string(),
            content_type: None,
        };
        cache.store(&url, &old).expect("old store");
        let loaded = cache.load(&url, 1024).expect("old entry");
        let new = super::CachedModule {
            body: b"new".to_vec(),
            stored_at: 2,
            initial_age: 0,
            max_age: Some(60),
            etag: Some("\"new\"".to_string()),
            last_modified: None,
            generation: "0002".to_string(),
            representation: "test".to_string(),
            content_type: None,
        };
        cache.store(&url, &new).expect("new store");

        let published = cache
            .store_revalidated(&url, &loaded, &loaded.representation, test_deadline())
            .expect("conditional store");
        assert!(!published, "the old generation must lose");
        assert_eq!(cache.load(&url, 1024).expect("current").body, b"new");
    }

    #[test]
    fn cache_revisions_are_monotonic_and_survive_tombstones() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path().to_path_buf());
        let url = Url::parse("https://example.test/mod.js").expect("url");
        assert_eq!(
            cache.next_revision(&url, test_deadline()).expect("first"),
            "00000000000000000001"
        );
        assert_eq!(
            cache.next_revision(&url, test_deadline()).expect("second"),
            "00000000000000000002"
        );
        assert!(
            cache
                .tombstone_if_newer(&url, "0002", test_deadline())
                .expect("tombstone")
        );
        assert_eq!(
            cache.next_revision(&url, test_deadline()).expect("third"),
            "00000000000000000003"
        );
    }

    /// Child half of [`cache_revisions_are_monotonic_across_processes`].
    #[test]
    fn cache_revision_child() {
        let Some(out) = std::env::var_os("VAELJS_REVISION_OUT") else {
            return;
        };
        let dir = std::env::var_os("VAELJS_CACHE_DIR").expect("cache dir");
        let url = Url::parse(&std::env::var("VAELJS_CACHE_URL").expect("cache url")).expect("url");
        let cache = super::Cache::new(PathBuf::from(dir));
        let revision = cache
            .next_revision(&url, test_deadline())
            .expect("revision");
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(out)
            .expect("open revision output");
        writeln!(file, "{revision}").expect("write revision");
    }

    #[test]
    fn cache_revisions_are_monotonic_across_processes() {
        if std::env::var_os("VAELJS_REVISION_OUT").is_some() {
            return;
        }
        let dir = tempfile::tempdir().expect("temp dir");
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let out = dir.path().join("revisions");
        let cache = super::Cache::new(dir.path().to_path_buf());
        let first = cache.next_revision(&url, test_deadline()).expect("first");
        assert_eq!(first, "00000000000000000001");
        for _ in 0..2 {
            let mut child = Command::new(std::env::current_exe().expect("test binary"))
                .args([
                    "remote::tests::cache_revision_child",
                    "--exact",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env("VAELJS_REVISION_OUT", &out)
                .env("VAELJS_CACHE_DIR", dir.path())
                .env("VAELJS_CACHE_URL", url.as_str())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn revision child");
            let status = child.wait().expect("child status");
            assert!(status.success(), "revision child failed: {status}");
        }
        let fourth = cache.next_revision(&url, test_deadline()).expect("fourth");
        assert_eq!(fourth, "00000000000000000004");
        let revisions = std::fs::read_to_string(&out).expect("revision output");
        assert_eq!(
            revisions.lines().collect::<Vec<_>>(),
            ["00000000000000000002", "00000000000000000003",]
        );
    }

    #[test]
    fn a_cold_cache_tombstone_blocks_an_older_200_in_both_orders() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path().to_path_buf());
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let old = super::CachedModule {
            body: b"old".to_vec(),
            stored_at: 1,
            initial_age: 0,
            max_age: Some(60),
            etag: None,
            last_modified: None,
            generation: "0001".to_string(),
            representation: "test".to_string(),
            content_type: None,
        };

        assert!(
            cache
                .tombstone_if_newer(&url, "0002", test_deadline())
                .expect("tombstone")
        );
        assert!(
            !cache
                .store_if_newer(&url, &old, test_deadline())
                .expect("old store"),
            "the older 200 must lose to the tombstone"
        );
        assert!(cache.load(&url, 1024).is_none());
        assert_eq!(cache.state(&url).as_deref(), Some("0002"));

        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path().to_path_buf());
        assert!(
            cache
                .store_if_newer(&url, &old, test_deadline())
                .expect("old store")
        );
        assert!(
            cache
                .tombstone_if_newer(&url, "0002", test_deadline())
                .expect("tombstone")
        );
        assert!(
            cache.load(&url, 1024).is_none(),
            "the newer no-store must remove the older 200"
        );
        assert_eq!(cache.state(&url).as_deref(), Some("0002"));
    }

    #[test]
    fn an_older_no_store_304_cannot_remove_a_newer_200() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path().to_path_buf());
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let old = super::CachedModule {
            body: b"old".to_vec(),
            stored_at: 1,
            initial_age: 0,
            max_age: Some(60),
            etag: None,
            last_modified: None,
            generation: "0001".to_string(),
            representation: "test".to_string(),
            content_type: None,
        };
        cache.store(&url, &old).expect("old store");
        let new = super::CachedModule {
            body: b"new".to_vec(),
            stored_at: 2,
            initial_age: 0,
            max_age: Some(60),
            etag: None,
            last_modified: None,
            generation: "0002".to_string(),
            representation: "test".to_string(),
            content_type: None,
        };
        cache.store(&url, &new).expect("new store");
        assert!(
            !cache
                .tombstone_if_newer(&url, "0001", test_deadline())
                .expect("conditional tombstone")
        );
        assert_eq!(cache.load(&url, 1024).expect("current").body, b"new");
    }

    #[test]
    fn a_304_publishes_when_its_generation_is_current() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path().to_path_buf());
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let entry = super::CachedModule {
            body: b"body".to_vec(),
            stored_at: 1,
            initial_age: 0,
            max_age: Some(0),
            etag: Some("\"v1\"".to_string()),
            last_modified: None,
            generation: "generation-1".to_string(),
            representation: "test".to_string(),
            content_type: None,
        };
        cache.store(&url, &entry).expect("store");
        let mut revalidated = cache.load(&url, 1024).expect("entry");
        revalidated.max_age = Some(60);
        revalidated.stored_at = 2;
        revalidated.generation = "generation-2".to_string();
        assert!(
            cache
                .store_revalidated(
                    &url,
                    &revalidated,
                    &revalidated.representation,
                    test_deadline()
                )
                .expect("conditional store")
        );
        assert_eq!(cache.load(&url, 1024).expect("entry").max_age, Some(60));
    }

    #[test]
    fn a_304_without_usable_age_derives_age_from_current_metadata() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path().to_path_buf());
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let cached = super::CachedModule {
            body: b"body".to_vec(),
            stored_at: 100,
            initial_age: 0,
            max_age: Some(1000),
            etag: None,
            last_modified: None,
            generation: "0001".to_string(),
            representation: "test".to_string(),
            content_type: None,
        };
        let aged = super::RevalidationUpdate {
            stored_at: 101,
            initial_age: Some(500),
            max_age: None,
            etag: None,
            last_modified: None,
        };
        let no_age = super::RevalidationUpdate {
            stored_at: 110,
            initial_age: None,
            max_age: None,
            etag: None,
            last_modified: None,
        };

        cache.store(&url, &cached).expect("cached");
        assert!(
            cache
                .merge_revalidated(
                    &url,
                    &aged,
                    &cached.representation,
                    "0002",
                    test_deadline(),
                    1024,
                )
                .expect("aged 304")
        );
        assert!(
            cache
                .merge_revalidated(
                    &url,
                    &no_age,
                    &cached.representation,
                    "0003",
                    test_deadline(),
                    1024,
                )
                .expect("no-age 304")
        );
        assert_eq!(cache.load(&url, 1024).expect("current").initial_age, 509);

        // Reversed order: the later no-age 304 publishes first, and the older
        // age-500 304 cannot overwrite it.
        cache.store(&url, &cached).expect("cached again");
        assert!(
            cache
                .merge_revalidated(
                    &url,
                    &no_age,
                    &cached.representation,
                    "0003",
                    test_deadline(),
                    1024,
                )
                .expect("no-age 304")
        );
        assert!(
            !cache
                .merge_revalidated(
                    &url,
                    &aged,
                    &cached.representation,
                    "0002",
                    test_deadline(),
                    1024,
                )
                .expect("older aged 304")
        );
        assert_eq!(cache.load(&url, 1024).expect("current").initial_age, 10);
    }

    #[test]
    fn a_newer_304_keeps_directives_supplied_by_an_earlier_304() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path().to_path_buf());
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let cached = super::CachedModule {
            body: b"body".to_vec(),
            stored_at: 1,
            initial_age: 0,
            max_age: Some(60),
            etag: Some("\"v1\"".to_string()),
            last_modified: None,
            generation: "0001".to_string(),
            representation: "test".to_string(),
            content_type: None,
        };
        let no_cache = super::RevalidationUpdate {
            stored_at: 2,
            initial_age: Some(0),
            max_age: Some(Some(0)),
            etag: None,
            last_modified: None,
        };
        let omit_cache_control = super::RevalidationUpdate {
            stored_at: 3,
            initial_age: Some(0),
            max_age: None,
            etag: None,
            last_modified: None,
        };

        // Older 304 supplies no-cache, then newer 304 omits Cache-Control.
        cache.store(&url, &cached).expect("cached");
        assert!(
            cache
                .merge_revalidated(
                    &url,
                    &no_cache,
                    &cached.representation,
                    "0002",
                    test_deadline(),
                    1024,
                )
                .expect("older 304")
        );
        assert!(
            cache
                .merge_revalidated(
                    &url,
                    &omit_cache_control,
                    &cached.representation,
                    "0003",
                    test_deadline(),
                    1024,
                )
                .expect("newer 304")
        );
        let current = cache.load(&url, 1024).expect("current");
        assert_eq!(current.max_age, Some(0), "no-cache must be retained");
        assert_eq!(current.generation, "0003");
        assert_eq!(current.etag.as_deref(), Some("\"v1\""));

        // Newer 304 omits Cache-Control first; the older no-cache 304 loses.
        cache.store(&url, &cached).expect("cached again");
        assert!(
            cache
                .merge_revalidated(
                    &url,
                    &omit_cache_control,
                    &cached.representation,
                    "0003",
                    test_deadline(),
                    1024,
                )
                .expect("newer 304")
        );
        assert!(
            !cache
                .merge_revalidated(
                    &url,
                    &no_cache,
                    &cached.representation,
                    "0002",
                    test_deadline(),
                    1024,
                )
                .expect("older 304")
        );
        assert_eq!(cache.load(&url, 1024).expect("current").max_age, Some(60));

        // A newer 200 with a different representation wins over a 304.
        let mut changed = cached.clone();
        changed.body = b"changed".to_vec();
        changed.representation = "changed".to_string();
        changed.generation = "0004".to_string();
        cache.store(&url, &cached).expect("cached third time");
        assert!(
            cache
                .store_if_newer(&url, &changed, test_deadline())
                .expect("200")
        );
        assert!(
            !cache
                .merge_revalidated(
                    &url,
                    &omit_cache_control,
                    &cached.representation,
                    "0005",
                    test_deadline(),
                    1024,
                )
                .expect("304 against changed representation")
        );
        assert_eq!(cache.load(&url, 1024).expect("current").body, b"changed");

        // A newer no-store tombstone also blocks the old representation.
        cache.store(&url, &cached).expect("cached fourth time");
        assert!(
            cache
                .tombstone_if_newer(&url, "0006", test_deadline())
                .expect("no-store")
        );
        assert!(
            !cache
                .merge_revalidated(
                    &url,
                    &omit_cache_control,
                    &cached.representation,
                    "0007",
                    test_deadline(),
                    1024,
                )
                .expect("304 against tombstone")
        );
        assert!(cache.load(&url, 1024).is_none());
    }

    #[test]
    fn a_weak_etag_does_not_make_different_bodies_the_same_representation() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path().to_path_buf());
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let weak = Some("W/\"shared\"");
        let body_a = b"body-a";
        let body_b = b"body-b";
        assert_ne!(
            super::representation_id(body_a, weak),
            super::representation_id(body_b, weak)
        );

        let cached = super::CachedModule {
            body: body_a.to_vec(),
            stored_at: 1,
            initial_age: 0,
            max_age: Some(0),
            etag: Some("W/\"shared\"".to_string()),
            last_modified: None,
            generation: "0001".to_string(),
            representation: super::representation_id(body_a, weak),
            content_type: None,
        };
        let mut revalidated = cached.clone();
        revalidated.generation = "0002".to_string();
        let mut changed = cached.clone();
        changed.body = body_b.to_vec();
        changed.generation = "0003".to_string();
        changed.representation = super::representation_id(body_b, weak);

        // 200 B completes after 304 A: B wins.
        cache.store(&url, &cached).expect("cached");
        assert!(
            cache
                .store_revalidated(&url, &revalidated, &cached.representation, test_deadline())
                .expect("304")
        );
        assert!(
            cache
                .store_if_newer(&url, &changed, test_deadline())
                .expect("200 B")
        );
        assert_eq!(cache.load(&url, 1024).expect("current").body, body_b);

        // 200 B completes first: 304 A cannot replace it despite same weak tag.
        cache.store(&url, &cached).expect("cached again");
        assert!(
            cache
                .store_if_newer(&url, &changed, test_deadline())
                .expect("200 B")
        );
        assert!(
            !cache
                .store_revalidated(&url, &revalidated, &cached.representation, test_deadline())
                .expect("old 304")
        );
        assert_eq!(cache.load(&url, 1024).expect("current").body, body_b);
    }

    #[test]
    fn a_newer_304_can_supersede_an_older_304_for_the_same_representation() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path().to_path_buf());
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let cached = super::CachedModule {
            body: b"body".to_vec(),
            stored_at: 1,
            initial_age: 0,
            max_age: Some(0),
            etag: Some("\"v1\"".to_string()),
            last_modified: None,
            generation: "0001".to_string(),
            representation: "etag:\"v1\"".to_string(),
            content_type: None,
        };
        let mut older = cached.clone();
        older.generation = "0002".to_string();
        older.max_age = Some(30);
        let mut newer = cached.clone();
        newer.generation = "0003".to_string();
        newer.max_age = Some(60);

        cache.store(&url, &cached).expect("cached");
        assert!(
            cache
                .store_revalidated(&url, &older, &cached.representation, test_deadline())
                .expect("older 304")
        );
        assert!(
            cache
                .store_revalidated(&url, &newer, &cached.representation, test_deadline())
                .expect("newer 304 supersedes")
        );
        let current = cache.load(&url, 1024).expect("current");
        assert_eq!(current.generation, "0003");
        assert_eq!(current.max_age, Some(60));

        assert!(
            !cache
                .store_revalidated(&url, &older, &cached.representation, test_deadline())
                .expect("older 304 after newer")
        );
        assert_eq!(cache.load(&url, 1024).expect("current").max_age, Some(60));

        let mut changed = cached.clone();
        changed.generation = "0004".to_string();
        changed.body = b"changed".to_vec();
        changed.representation = "etag:\"v2\"".to_string();
        assert!(
            cache
                .store_if_newer(&url, &changed, test_deadline())
                .expect("changed 200")
        );
        assert!(
            !cache
                .store_revalidated(&url, &newer, &cached.representation, test_deadline())
                .expect("old representation")
        );
        assert_eq!(
            cache.load(&url, 1024).expect("current").representation,
            "etag:\"v2\""
        );
    }

    #[test]
    fn a_304_cannot_outrank_a_later_started_200_or_no_store() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path().to_path_buf());
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let cached = super::CachedModule {
            body: b"cached".to_vec(),
            stored_at: 1,
            initial_age: 0,
            max_age: Some(0),
            etag: None,
            last_modified: None,
            generation: "0001".to_string(),
            representation: "test".to_string(),
            content_type: None,
        };
        let mut revalidated = cached.clone();
        revalidated.body = b"revalidated".to_vec();
        revalidated.generation = "0002".to_string();
        let mut later = cached.clone();
        later.body = b"later".to_vec();
        later.generation = "0003".to_string();

        // 304 completes first, then the later-started 200 wins.
        cache.store(&url, &cached).expect("cached");
        assert!(
            cache
                .store_revalidated(&url, &revalidated, &cached.representation, test_deadline())
                .expect("304")
        );
        assert!(
            cache
                .store_if_newer(&url, &later, test_deadline())
                .expect("later 200")
        );
        assert_eq!(cache.load(&url, 1024).expect("current").body, b"later");

        // Later-started 200 completes first; the older 304 cannot publish.
        cache.store(&url, &cached).expect("cached again");
        assert!(
            cache
                .store_if_newer(&url, &later, test_deadline())
                .expect("later 200")
        );
        assert!(
            !cache
                .store_revalidated(&url, &revalidated, &cached.representation, test_deadline())
                .expect("old 304")
        );
        assert_eq!(cache.load(&url, 1024).expect("current").body, b"later");

        // A later-started no-store outranks a completed 304.
        cache.store(&url, &cached).expect("cached third time");
        assert!(
            cache
                .store_revalidated(&url, &revalidated, &cached.representation, test_deadline())
                .expect("304")
        );
        assert!(
            cache
                .tombstone_if_newer(&url, "0003", test_deadline())
                .expect("no-store")
        );
        assert!(cache.load(&url, 1024).is_none());
        assert_eq!(cache.state(&url).as_deref(), Some("0003"));
    }

    #[test]
    fn a_successful_304_advances_generation_and_blocks_an_older_304() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path().to_path_buf());
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let initial = super::CachedModule {
            body: b"body".to_vec(),
            stored_at: 1,
            initial_age: 0,
            max_age: Some(0),
            etag: Some("\"v1\"".to_string()),
            last_modified: None,
            generation: "0001".to_string(),
            representation: "test".to_string(),
            content_type: None,
        };
        cache.store(&url, &initial).expect("store");
        let first = cache.load(&url, 1024).expect("first load");
        let second = cache.load(&url, 1024).expect("second load");

        let mut newer_headers = first.clone();
        newer_headers.max_age = Some(60);
        newer_headers.generation = "0003".to_string();
        assert!(
            cache
                .store_revalidated(
                    &url,
                    &newer_headers,
                    &initial.representation,
                    test_deadline()
                )
                .expect("first 304")
        );

        let mut older_headers = second.clone();
        older_headers.max_age = Some(0);
        older_headers.generation = "0002".to_string();
        assert!(
            !cache
                .store_revalidated(
                    &url,
                    &older_headers,
                    &initial.representation,
                    test_deadline()
                )
                .expect("second 304")
        );
        let current = cache.load(&url, 1024).expect("current");
        assert_eq!(current.max_age, Some(60));
        assert_eq!(current.generation, "0003");
    }

    #[test]
    fn concurrent_generations_settle_on_the_newer_publication() {
        let dir = tempfile::tempdir().expect("temp dir");
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let old_cache = Arc::new(super::Cache::new(dir.path().to_path_buf()));
        let old = super::CachedModule {
            body: b"old".to_vec(),
            stored_at: 1,
            initial_age: 0,
            max_age: Some(60),
            etag: None,
            last_modified: None,
            generation: "0001".to_string(),
            representation: "test".to_string(),
            content_type: None,
        };
        old_cache.store(&url, &old).expect("old store");
        let loaded = old_cache.load(&url, 1024).expect("old entry");

        for _ in 0..20 {
            let new_cache = Arc::new(super::Cache::new(dir.path().to_path_buf()));
            let right_cache = Arc::clone(&old_cache);
            let url_for_old = url.clone();
            let old_entry = loaded.clone();
            let new = super::CachedModule {
                body: b"new".to_vec(),
                stored_at: 2,
                initial_age: 0,
                max_age: Some(60),
                etag: None,
                last_modified: None,
                generation: "0002".to_string(),
                representation: "test".to_string(),
                content_type: None,
            };
            let barrier = Arc::new(std::sync::Barrier::new(2));
            let left = {
                let barrier = Arc::clone(&barrier);
                let cache = Arc::clone(&new_cache);
                let url = url.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    cache
                        .store_if_newer(&url, &new, test_deadline())
                        .expect("new store");
                })
            };
            let right = {
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    right_cache
                        .store_revalidated(
                            &url_for_old,
                            &old_entry,
                            &old_entry.representation,
                            test_deadline(),
                        )
                        .expect("old conditional store");
                })
            };
            left.join().expect("new writer");
            right.join().expect("old writer");
            assert_eq!(
                old_cache.load(&url, 1024).expect("current").body,
                b"new",
                "an older generation replaced the newer body"
            );
        }
    }

    /// Child half of [`an_older_304_loses_to_a_newer_200_across_processes`].
    #[test]
    fn cache_generation_child() {
        let Some(role) = std::env::var_os("VAELJS_CACHE_CHILD") else {
            return;
        };
        let dir = std::env::var_os("VAELJS_CACHE_DIR").expect("cache dir");
        let url = Url::parse(&std::env::var("VAELJS_CACHE_URL").expect("cache url")).expect("url");
        let cache = super::Cache::new(PathBuf::from(dir));
        let entry = super::CachedModule {
            body: if role == "new" {
                b"new".to_vec()
            } else {
                b"old".to_vec()
            },
            stored_at: 1,
            initial_age: 0,
            max_age: Some(60),
            etag: None,
            last_modified: None,
            generation: if role == "new" {
                "0002".to_string()
            } else {
                std::env::var("VAELJS_CACHE_OLD_GENERATION").expect("old generation")
            },
            representation: "test".to_string(),
            content_type: None,
        };
        if role == "new" {
            cache
                .store_if_newer(&url, &entry, test_deadline())
                .expect("new store");
        } else {
            cache
                .store_revalidated(&url, &entry, &entry.representation, test_deadline())
                .expect("old conditional store");
        }
    }

    /// Child half of [`a_cold_cache_race_between_processes_keeps_the_tombstone`].
    #[test]
    fn cold_cache_race_child() {
        let Some(role) = std::env::var_os("VAELJS_COLD_CACHE_CHILD") else {
            return;
        };
        let dir = std::env::var_os("VAELJS_CACHE_DIR").expect("cache dir");
        let url = Url::parse(&std::env::var("VAELJS_CACHE_URL").expect("cache url")).expect("url");
        let generation = std::env::var("VAELJS_CACHE_GENERATION").expect("generation");
        let cache = super::Cache::new(PathBuf::from(dir));
        if role == "no-store" {
            cache
                .tombstone_if_newer(&url, &generation, test_deadline())
                .expect("tombstone");
        } else {
            let entry = super::CachedModule {
                body: b"old".to_vec(),
                stored_at: 1,
                initial_age: 0,
                max_age: Some(60),
                etag: None,
                last_modified: None,
                generation,
                representation: "test".to_string(),
                content_type: None,
            };
            cache
                .store_if_newer(&url, &entry, test_deadline())
                .expect("old store");
        }
    }

    fn run_cold_cache_child(dir: &Path, url: &Url, role: &str, generation: &str) {
        let mut child = Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "remote::tests::cold_cache_race_child",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VAELJS_COLD_CACHE_CHILD", role)
            .env("VAELJS_CACHE_DIR", dir)
            .env("VAELJS_CACHE_URL", url.as_str())
            .env("VAELJS_CACHE_GENERATION", generation)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn cold cache child");
        let status = child.wait().expect("child status");
        assert!(status.success(), "cold cache child failed: {status}");
    }

    #[test]
    fn a_cold_cache_race_between_processes_keeps_the_tombstone() {
        if std::env::var_os("VAELJS_COLD_CACHE_CHILD").is_some() {
            return;
        }
        let url = Url::parse("https://example.test/mod.js").expect("url");

        // Newer no-store completes first, then the older 200 arrives.
        let dir = tempfile::tempdir().expect("temp dir");
        run_cold_cache_child(dir.path(), &url, "no-store", "0002");
        run_cold_cache_child(dir.path(), &url, "old-200", "0001");
        let cache = super::Cache::new(dir.path().to_path_buf());
        assert!(
            cache.load(&url, 1024).is_none(),
            "an older 200 published after the newer no-store tombstone"
        );
        assert_eq!(cache.state(&url).as_deref(), Some("0002"));

        // Older 200 completes first, then the newer no-store removes it.
        let dir = tempfile::tempdir().expect("temp dir");
        run_cold_cache_child(dir.path(), &url, "old-200", "0001");
        run_cold_cache_child(dir.path(), &url, "no-store", "0002");
        let cache = super::Cache::new(dir.path().to_path_buf());
        assert!(
            cache.load(&url, 1024).is_none(),
            "the newer no-store did not remove the older 200"
        );
        assert_eq!(cache.state(&url).as_deref(), Some("0002"));
    }

    #[test]
    fn an_older_304_loses_to_a_newer_200_across_processes() {
        if std::env::var_os("VAELJS_CACHE_CHILD").is_some() {
            return;
        }
        let dir = tempfile::tempdir().expect("temp dir");
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let cache = super::Cache::new(dir.path().to_path_buf());
        let old = super::CachedModule {
            body: b"old".to_vec(),
            stored_at: 1,
            initial_age: 0,
            max_age: Some(60),
            etag: None,
            last_modified: None,
            generation: "0001".to_string(),
            representation: "test".to_string(),
            content_type: None,
        };
        cache.store(&url, &old).expect("old store");

        // The newer 200 completes first; the older 304 then loses.
        for role in ["new", "old"] {
            let mut child = Command::new(std::env::current_exe().expect("test binary"))
                .args([
                    "remote::tests::cache_generation_child",
                    "--exact",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env("VAELJS_CACHE_CHILD", role)
                .env("VAELJS_CACHE_DIR", dir.path())
                .env("VAELJS_CACHE_URL", url.as_str())
                .env("VAELJS_CACHE_OLD_GENERATION", "0001")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn cache child");
            let status = child.wait().expect("cache child status");
            assert!(status.success(), "cache child failed: {status}");
        }
        assert_eq!(
            cache.load(&url, 1024).expect("current entry").body,
            b"new",
            "an older 304 replaced a newer 200 across processes"
        );
    }

    #[test]
    fn cache_metadata_never_contains_the_url() {
        let entry = super::CachedModule {
            body: Vec::new(),
            stored_at: 1,
            initial_age: 0,
            max_age: Some(60),
            etag: Some("\"v1\"".to_string()),
            last_modified: None,
            generation: "test".to_string(),
            representation: "test".to_string(),
            content_type: None,
        };
        assert!(!entry.metadata().contains("https://"));
        assert!(!entry.metadata().contains("example"));
    }

    #[test]
    fn load_offline_reads_stale_verified_entries_without_locks_and_honors_tombstones() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path().to_path_buf());
        let url = Url::parse("https://example.test/stale.js?v=1").expect("url");

        // Store a stale entry (`max-age=0`) and hold a `.lock` file simultaneously.
        let stale = super::CachedModule {
            body: b"export const offline = 42;\n".to_vec(),
            stored_at: 1,
            initial_age: 999,
            max_age: Some(0),
            etag: Some("\"v1\"".to_string()),
            last_modified: None,
            generation: "0001".to_string(),
            representation: "test".to_string(),
            content_type: None,
        };
        cache.store(&url, &stale).expect("store");
        assert!(!stale.is_fresh(super::unix_now()));

        // Holding a write lock must NOT block or fail `load_offline`.
        let _held_lock = cache
            .lock(&url, Instant::now() + Duration::from_secs(5))
            .expect("held lock");

        let hit = cache
            .load_offline(&url)
            .expect("load_offline succeeds")
            .expect("stale entry must be returned offline");
        assert_eq!(hit.body, b"export const offline = 42;\n");
        assert_eq!(hit.final_url, url);

        // Tampering with the body fails SHA-256 verification and returns Ok(None).
        let path = cache.path(&url);
        let original = std::fs::read(&path).expect("read");
        let mut tampered = original.clone();
        let last = tampered.len() - 2;
        tampered[last] ^= 0xff;
        std::fs::write(&path, &tampered).expect("write tampered");
        assert!(cache.load_offline(&url).expect("ok").is_none());

        // Restore valid entry, then apply a tombstone -> load_offline returns Ok(None).
        std::fs::write(&path, &original).expect("restore");
        assert!(cache.load_offline(&url).expect("ok").is_some());
        drop(_held_lock);
        assert!(
            cache
                .tombstone_if_newer(&url, "0002", test_deadline())
                .expect("tombstone")
        );
        assert!(
            cache.load_offline(&url).expect("ok").is_none(),
            "tombstone must hide entry offline"
        );
    }

    #[test]
    fn live_redirect_publishes_pointer_resolved_by_load_offline() {
        let dir = tempfile::tempdir().expect("temp dir");
        let transport = ScriptedTransport::new(vec![
            cacheable_redirect("https://cdn.example.test/v2/mod.ts"),
            RemoteResponse {
                status: 200,
                location: None,
                declared_length: None,
                etag: Some("\"v2\"".to_string()),
                last_modified: None,
                cache_control: Some("max-age=0".to_string()),
                date: None,
                age: None,
                content_type: None,
                body: Box::new(std::io::Cursor::new(b"export const v = 2;\n".to_vec())),
            },
        ]);
        let options = RemoteOptions::new().with_cache_dir(dir.path());
        let requested = Url::parse("https://example.test/latest.ts?ref=main#frag").expect("url");
        let expected_final = Url::parse("https://cdn.example.test/v2/mod.ts").expect("final");

        let fetched = client(options, transport)
            .fetch(&requested)
            .expect("live redirect fetch");
        assert_eq!(fetched.final_url, expected_final);
        assert_eq!(fetched.body, b"export const v = 2;\n");

        let cache = super::Cache::new(dir.path());
        let offline = cache
            .load_offline(&requested)
            .expect("offline redirect resolution")
            .expect("offline cache hit");
        assert_eq!(offline.final_url, expected_final);
        assert_eq!(offline.body, b"export const v = 2;\n");

        // Redirect pointer filenames must not expose the URL or query.
        for entry in std::fs::read_dir(dir.path()).expect("cache dir") {
            let name = entry.expect("entry").file_name();
            let name = name.to_string_lossy();
            assert!(!name.contains("example"), "{name}");
            assert!(!name.contains("latest"), "{name}");
            assert!(!name.contains("main"), "{name}");
        }
    }

    #[test]
    fn live_redirect_to_no_store_does_not_publish_redirect_pointer() {
        let dir = tempfile::tempdir().expect("temp dir");
        let transport = ScriptedTransport::new(vec![
            cacheable_redirect("https://cdn.example.test/secret.js"),
            response(200, None, "export const secret = 1;\n"),
        ]);
        let options = RemoteOptions::new().with_cache_dir(dir.path());
        let requested = Url::parse("https://example.test/start.js").expect("url");
        client(options, transport)
            .fetch(&requested)
            .expect("live fetch");

        let cache = super::Cache::new(dir.path().to_path_buf());
        assert!(cache.read_redirect(&requested).is_none());
        assert!(cache.load_offline(&requested).expect("ok").is_none());
    }

    #[test]
    fn load_offline_rejects_redirect_loops_and_excess_hops() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path().to_path_buf());

        // Self-loop: a -> a
        let a = Url::parse("https://example.test/a.js").expect("url");
        cache
            .store_redirect_if_newer(&a, &a, "0001", test_deadline())
            .expect("store self loop");
        let err = cache
            .load_offline(&a)
            .expect_err("self-loop must be rejected");
        assert!(matches!(err, RemoteError::RedirectLoop { .. }), "{err}");

        // 2-cycle: b -> c -> b
        let b = Url::parse("https://example.test/b.js").expect("url");
        let c = Url::parse("https://example.test/c.js").expect("url");
        cache
            .store_redirect_if_newer(&b, &c, "0001", test_deadline())
            .expect("b->c");
        cache
            .store_redirect_if_newer(&c, &b, "0001", test_deadline())
            .expect("c->b");
        let err = cache
            .load_offline(&b)
            .expect_err("2-cycle must be rejected");
        assert!(matches!(err, RemoteError::RedirectLoop { .. }), "{err}");

        // Bounded chain: exactly DEFAULT_MAX_REDIRECTS (5) hops succeeds, 6 fails.
        let urls: Vec<Url> = (0..=6)
            .map(|i| Url::parse(&format!("https://example.test/hop{i}.js")).expect("url"))
            .collect();
        for i in 0..6 {
            cache
                .store_redirect_if_newer(&urls[i], &urls[i + 1], "0001", test_deadline())
                .expect("store hop");
        }
        let target_entry = super::CachedModule {
            body: b"export default 5;\n".to_vec(),
            stored_at: 1,
            initial_age: 0,
            max_age: Some(60),
            etag: None,
            last_modified: None,
            generation: "0001".to_string(),
            representation: "test".to_string(),
            content_type: None,
        };
        cache.store(&urls[6], &target_entry).expect("store target");

        // Starting at urls[1] takes 5 hops (1->2->3->4->5->6) -> succeeds.
        let five_hops = cache
            .load_offline(&urls[1])
            .expect("5 hops allowed")
            .expect("target reached");
        assert_eq!(five_hops.final_url, urls[6]);
        assert_eq!(five_hops.body, b"export default 5;\n");

        // Starting at urls[0] takes 6 hops (0->1->2->3->4->5->6) -> rejected.
        let err = cache
            .load_offline(&urls[0])
            .expect_err("6 hops exceeds DEFAULT_MAX_REDIRECTS");
        assert!(
            matches!(err, RemoteError::TooManyRedirects { limit: 5, .. }),
            "{err}"
        );
    }

    #[test]
    fn load_offline_ignores_tampered_redirect_records_and_tombstoned_targets() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path().to_path_buf());
        std::fs::create_dir_all(dir.path()).expect("cache dir");

        // Tampered `.redir` pointing to `http:` or `file:` must be ignored.
        let src = Url::parse("https://example.test/tampered.js").expect("url");
        for bad_target in [
            "http://example.test/insecure.js",
            "file:///etc/passwd",
            "https://user:secret@example.test/x.js",
        ] {
            let meta = format!(
                "generation=0001\ntarget={}\n",
                hex_encode(bad_target.as_bytes())
            );
            let payload = format!("{}\n{}\n{meta}", super::REDIRECT_MAGIC, meta.len());
            std::fs::write(cache.redirect_path(&src), payload).expect("write bad redir");
            assert!(
                cache.load_offline(&src).expect("ok").is_none(),
                "tampered redirect to {bad_target} must miss"
            );
        }

        // Valid redirect whose target is tombstoned returns Ok(None).
        let target = Url::parse("https://example.test/tombstoned.js").expect("target");
        cache
            .store_redirect_if_newer(&src, &target, "0002", test_deadline())
            .expect("store redir");
        cache
            .tombstone_if_newer(&target, "0001", test_deadline())
            .expect("tombstone target");
        assert!(cache.load_offline(&src).expect("ok").is_none());
    }

    #[test]
    fn redirect_and_direct_publications_supersede_each_other_by_generation() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path().to_path_buf());
        let src = Url::parse("https://example.test/entry.js").expect("src");
        let dst = Url::parse("https://cdn.example.test/final.js").expect("dst");

        let direct = super::CachedModule {
            body: b"export default 'direct';\n".to_vec(),
            stored_at: 1,
            initial_age: 0,
            max_age: Some(60),
            etag: None,
            last_modified: None,
            generation: "0001".to_string(),
            representation: "direct".to_string(),
            content_type: None,
        };
        let target_body = super::CachedModule {
            body: b"export default 'redirected';\n".to_vec(),
            stored_at: 1,
            initial_age: 0,
            max_age: Some(60),
            etag: None,
            last_modified: None,
            generation: "0001".to_string(),
            representation: "dst".to_string(),
            content_type: None,
        };
        cache
            .store_if_newer(&src, &direct, test_deadline())
            .expect("direct");
        cache
            .store_if_newer(&dst, &target_body, test_deadline())
            .expect("dst");

        // Newer redirect supersedes direct entry.
        assert!(
            cache
                .store_redirect_if_newer(&src, &dst, "0002", test_deadline())
                .expect("redir")
        );
        let hit = cache.load_offline(&src).expect("ok").expect("hit");
        assert_eq!(hit.final_url, dst);
        assert_eq!(hit.body, b"export default 'redirected';\n");

        // Even newer direct entry supersedes redirect.
        let mut newer_direct = direct;
        newer_direct.body = b"export default 'direct2';\n".to_vec();
        newer_direct.generation = "0003".to_string();
        assert!(
            cache
                .store_if_newer(&src, &newer_direct, test_deadline())
                .expect("newer direct")
        );
        let hit = cache.load_offline(&src).expect("ok").expect("hit");
        assert_eq!(hit.final_url, src);
        assert_eq!(hit.body, b"export default 'direct2';\n");
    }

    #[test]
    fn live_redirect_to_fresh_cached_target_and_304_publish_redirect_pointer() {
        let dir = tempfile::tempdir().expect("temp dir");
        let requested = Url::parse("https://example.test/alias.js").expect("requested");
        let target = Url::parse("https://cdn.example.test/target.js").expect("target");

        // Prime target with stale cacheable body (etag + max-age=0).
        let transport = ScriptedTransport::new(vec![
            RemoteResponse {
                status: 200,
                location: None,
                declared_length: None,
                etag: Some("\"t1\"".to_string()),
                last_modified: None,
                cache_control: Some("max-age=0".to_string()),
                date: None,
                age: None,
                content_type: None,
                body: Box::new(std::io::Cursor::new(b"export const t = 1;\n".to_vec())),
            },
            // Now request `requested` -> 302 to `target`, `target` -> 304 (max-age=60).
            cacheable_redirect("https://cdn.example.test/target.js"),
            RemoteResponse {
                status: 304,
                location: None,
                declared_length: None,
                etag: Some("\"t1\"".to_string()),
                last_modified: None,
                cache_control: Some("max-age=60".to_string()),
                date: Some(httpdate::fmt_http_date(SystemTime::now())),
                age: Some("0".to_string()),
                content_type: None,
                body: Box::new(std::io::Cursor::new(Vec::new())),
            },
        ]);
        let options = RemoteOptions::new().with_cache_dir(dir.path());
        let c = client(options.clone(), transport);
        c.fetch(&target).expect("prime target");
        let via_304 = c.fetch(&requested).expect("redirect to 304");
        assert_eq!(via_304.final_url, target);
        assert_eq!(via_304.body, b"export const t = 1;\n");

        let cache = super::Cache::new(dir.path());
        let offline = cache.load_offline(&requested).expect("ok").expect("hit");
        assert_eq!(offline.final_url, target);
        assert_eq!(offline.body, b"export const t = 1;\n");

        // Now a second alias redirects to `target`, which is now a fresh cache hit.
        let alias2 = Url::parse("https://example.test/alias2.js").expect("alias2");
        let transport2 = ScriptedTransport::new(vec![cacheable_redirect(
            "https://cdn.example.test/target.js",
        )]);
        let fetched2 = client(options, transport2)
            .fetch(&alias2)
            .expect("redirect to fresh cache hit");
        assert_eq!(fetched2.final_url, target);
        let offline2 = cache.load_offline(&alias2).expect("ok").expect("hit2");
        assert_eq!(offline2.final_url, target);
        assert_eq!(offline2.body, b"export const t = 1;\n");
    }

    #[test]
    fn corrupt_tombstone_blocks_offline_entry_and_redirect_fail_closed() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path());
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let target = Url::parse("https://cdn.example.test/target.js").expect("target");

        let entry = super::CachedModule {
            body: b"export default 1;\n".to_vec(),
            stored_at: 1,
            initial_age: 0,
            max_age: Some(60),
            etag: None,
            last_modified: None,
            generation: "0001".to_string(),
            representation: "test".to_string(),
            content_type: None,
        };
        cache.store(&url, &entry).expect("store entry");
        assert!(cache.load_offline(&url).expect("ok").is_some());

        // Write a truncated/corrupt `.tomb` alongside the valid entry -> must fail closed.
        std::fs::write(cache.tombstone_path(&url), b"corrupt-tombstone").expect("corrupt tomb");
        assert!(
            cache.load_offline(&url).expect("ok").is_none(),
            "corrupt tombstone must fail closed over entry"
        );
        assert!(
            cache.load(&url, 1024).is_none(),
            "corrupt tombstone must fail closed on live cache read too"
        );

        // Also block following a valid `.redir` when `.tomb` is corrupt.
        let _ = std::fs::remove_file(cache.tombstone_path(&url));
        cache
            .store_redirect_if_newer(&url, &target, "0002", test_deadline())
            .expect("store redir");
        cache.store(&target, &entry).expect("store target");
        assert!(cache.load_offline(&url).expect("ok").is_some());

        std::fs::write(cache.tombstone_path(&url), b"vaeljs-remote-tombstone 5\n")
            .expect("truncated tomb");
        assert!(
            cache.load_offline(&url).expect("ok").is_none(),
            "truncated tombstone must block following redirect"
        );
    }

    #[test]
    fn corrupt_or_oversized_direct_entry_does_not_fall_through_to_redirect() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path());
        let url = Url::parse("https://example.test/entry.js").expect("url");
        let target = Url::parse("https://cdn.example.test/fallback.js").expect("target");

        let target_entry = super::CachedModule {
            body: b"export default 'fallback';\n".to_vec(),
            stored_at: 1,
            initial_age: 0,
            max_age: Some(60),
            etag: None,
            last_modified: None,
            generation: "0001".to_string(),
            representation: "fallback".to_string(),
            content_type: None,
        };
        cache.store(&target, &target_entry).expect("store target");
        cache
            .store_redirect_if_newer(&url, &target, "0001", test_deadline())
            .expect("store redir");
        assert_eq!(
            cache
                .load_offline(&url)
                .expect("ok")
                .expect("via redir")
                .final_url,
            target
        );

        // Place a corrupt direct entry file alongside `.redir` -> must stop and return Ok(None).
        std::fs::write(cache.path(&url), b"corrupt-entry-bytes").expect("corrupt entry");
        assert!(
            cache.load_offline(&url).expect("ok").is_none(),
            "corrupt direct entry must not fall through to .redir"
        );

        // Place a valid but oversized direct entry alongside `.redir` -> must stop and return Ok(None).
        let big_entry = super::CachedModule {
            body: b"0123456789abcdef".to_vec(),
            stored_at: 1,
            initial_age: 0,
            max_age: Some(60),
            etag: None,
            last_modified: None,
            generation: "0002".to_string(),
            representation: "big".to_string(),
            content_type: None,
        };
        cache
            .write_entry(&url, &big_entry)
            .expect("write big entry");
        assert!(
            cache
                .load_offline_with_limit(&url, 8)
                .expect("ok")
                .is_none(),
            "oversized direct entry must not fall through to .redir"
        );
    }

    #[test]
    fn generation_ordering_resolves_overlapping_cache_artifacts() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = super::Cache::new(dir.path());
        let url = Url::parse("https://example.test/multi.js").expect("url");
        let target = Url::parse("https://cdn.example.test/target.js").expect("target");

        let old_entry = super::CachedModule {
            body: b"old".to_vec(),
            stored_at: 1,
            initial_age: 0,
            max_age: Some(60),
            etag: None,
            last_modified: None,
            generation: "0001".to_string(),
            representation: "old".to_string(),
            content_type: None,
        };
        let target_entry = super::CachedModule {
            body: b"target".to_vec(),
            stored_at: 1,
            initial_age: 0,
            max_age: Some(60),
            etag: None,
            last_modified: None,
            generation: "0002".to_string(),
            representation: "target".to_string(),
            content_type: None,
        };
        std::fs::create_dir_all(dir.path()).expect("dir");
        cache.store(&target, &target_entry).expect("store target");

        // Simulate crash leaving older entry ("0001") alongside newer redirect ("0002").
        cache
            .write_entry(&url, &old_entry)
            .expect("write old entry");
        cache
            .write_redirect(&url, &target, "0002")
            .expect("write newer redir");
        assert_eq!(cache.state(&url).as_deref(), Some("0002"));
        assert!(cache.load(&url, 1024).is_none());
        let hit = cache
            .load_offline(&url)
            .expect("ok")
            .expect("newer redir wins");
        assert_eq!(hit.final_url, target);
        assert_eq!(hit.body, b"target");

        // Simulate crash leaving newer tombstone ("0003") alongside older entry + redirect.
        cache
            .write_tombstone(&url, "0003")
            .expect("write newer tomb");
        assert_eq!(cache.state(&url).as_deref(), Some("0003"));
        assert!(
            cache.load_offline(&url).expect("ok").is_none(),
            "newer tombstone wins over entry and redirect"
        );
    }

    #[test]
    fn no_store_on_3xx_and_redirect_target_clears_or_tombstones_prior_redirect() {
        let dir = tempfile::tempdir().expect("temp dir");
        let requested = Url::parse("https://example.test/start.js").expect("requested");
        let target = Url::parse("https://cdn.example.test/v1.js").expect("target");
        let next_target = Url::parse("https://cdn.example.test/v2.js").expect("next");
        let options = RemoteOptions::new().with_cache_dir(dir.path());
        let cache = super::Cache::new(dir.path());

        // 1. Prime cacheable redirect: requested -> target (200 max-age=60).
        let t1 = ScriptedTransport::new(vec![
            cacheable_redirect("https://cdn.example.test/v1.js"),
            RemoteResponse {
                status: 200,
                location: None,
                declared_length: None,
                etag: None,
                last_modified: None,
                cache_control: Some("max-age=60".to_string()),
                date: None,
                age: None,
                content_type: None,
                body: Box::new(std::io::Cursor::new(b"v1".to_vec())),
            },
        ]);
        client(options.clone(), t1)
            .fetch(&requested)
            .expect("prime redirect");
        assert_eq!(
            cache
                .load_offline(&requested)
                .expect("ok")
                .expect("v1")
                .body,
            b"v1"
        );

        // 2. First hop returns `302 Cache-Control: no-store` -> tombstones `requested`,
        // clears prior `.redir`, and does not publish a new `.redir`.
        let t2 = ScriptedTransport::new(vec![
            response(302, Some("https://cdn.example.test/v2.js"), ""),
            RemoteResponse {
                status: 200,
                location: None,
                declared_length: None,
                etag: None,
                last_modified: None,
                cache_control: Some("max-age=60".to_string()),
                date: None,
                age: None,
                content_type: None,
                body: Box::new(std::io::Cursor::new(b"v2".to_vec())),
            },
        ]);
        let fetched = client(options.clone(), t2)
            .fetch(&requested)
            .expect("302 no-store fetch");
        assert_eq!(fetched.final_url, next_target);
        assert_eq!(fetched.body, b"v2");
        assert!(cache.read_redirect(&requested).is_none());
        assert!(cache.load_offline(&requested).expect("ok").is_none());

        // 3. Re-prime cacheable redirect, then have final 200 return `Cache-Control: no-store`.
        // Must clear/tombstone `requested` so stale `v1` is not served offline.
        let t3 = ScriptedTransport::new(vec![
            cacheable_redirect("https://cdn.example.test/v1.js"),
            RemoteResponse {
                status: 200,
                location: None,
                declared_length: None,
                etag: None,
                last_modified: None,
                cache_control: Some("max-age=60".to_string()),
                date: None,
                age: None,
                content_type: None,
                body: Box::new(std::io::Cursor::new(b"v1".to_vec())),
            },
        ]);
        client(options.clone(), t3)
            .fetch(&requested)
            .expect("re-prime");
        assert!(cache.load_offline(&requested).expect("ok").is_some());

        let t4 = ScriptedTransport::new(vec![
            cacheable_redirect("https://cdn.example.test/v3-no-store.js"),
            response(200, None, "secret-v3"),
        ]);
        client(options.clone(), t4)
            .fetch(&requested)
            .expect("redirect to no-store 200");
        assert!(cache.read_redirect(&requested).is_none());
        assert!(
            cache.load_offline(&requested).expect("ok").is_none(),
            "stale redirect must not survive redirect to a no-store target"
        );

        // 4. Subsequent 3xx hop (`redirects > 0`) with `no-store` also suppresses `.redir`.
        let hop2 = Url::parse("https://example.test/hop2.js").expect("hop2");
        let t5 = ScriptedTransport::new(vec![
            cacheable_redirect("https://example.test/hop2.js"),
            response(302, Some("https://cdn.example.test/v1.js"), ""),
        ]);
        let fetched = client(options, t5).fetch(&requested).expect("multi-hop");
        assert_eq!(fetched.final_url, target);
        assert!(cache.read_redirect(&requested).is_none());
        assert!(cache.read_redirect(&hop2).is_none());
        assert!(cache.load_offline(&requested).expect("ok").is_none());
    }

    #[test]
    fn fetch_with_authorization_keeps_same_origin_and_strips_on_cross_origin_redirect() {
        let seen = Arc::new(Mutex::new(Vec::<(String, Option<String>)>::new()));
        let seen_clone = Arc::clone(&seen);
        let transport = super::test_transport_with_auth(move |url, _timeout, _etag, _ims, auth| {
            seen_clone
                .lock()
                .expect("lock")
                .push((url.to_owned(), auth.map(str::to_owned)));
            match url {
                "https://priv.example.test/pkg/-/1.0.0.tgz" => Ok(super::TestRemoteResponse {
                    status: 302,
                    location: Some("https://priv.example.test/blobs/1.0.0.tgz".to_owned()),
                    cache_control: Some("max-age=60".to_owned()),
                    ..Default::default()
                }),
                "https://priv.example.test/blobs/1.0.0.tgz" => Ok(super::TestRemoteResponse {
                    status: 302,
                    location: Some("https://cdn.other.test/tarballs/1.0.0.tgz".to_owned()),
                    cache_control: Some("max-age=60".to_owned()),
                    ..Default::default()
                }),
                "https://cdn.other.test/tarballs/1.0.0.tgz" => Ok(super::TestRemoteResponse {
                    status: 302,
                    location: Some("https://priv.example.test/bounce-back".to_owned()),
                    ..Default::default()
                }),
                "https://priv.example.test/bounce-back" => Ok(super::TestRemoteResponse {
                    status: 200,
                    cache_control: Some("max-age=60".to_owned()),
                    content_type: None,
                    body: b"tarball-bytes".to_vec(),
                    ..Default::default()
                }),
                other => panic!("unexpected URL: {other}"),
            }
        });

        let dir = tempfile::tempdir().expect("tempdir");
        let options = RemoteOptions::new().with_cache_dir(dir.path());
        let c = RemoteClient::with_transport(options, transport);
        let url = Url::parse("https://priv.example.test/pkg/-/1.0.0.tgz").expect("url");
        let fetched = c
            .fetch_with_authorization(&url, Some("Bearer tok_secret"))
            .expect("fetch succeeds");
        assert_eq!(fetched.body, b"tarball-bytes");

        let recorded = seen.lock().expect("lock").clone();
        assert_eq!(
            recorded,
            vec![
                (
                    "https://priv.example.test/pkg/-/1.0.0.tgz".to_owned(),
                    Some("Bearer tok_secret".to_owned())
                ),
                (
                    "https://priv.example.test/blobs/1.0.0.tgz".to_owned(),
                    Some("Bearer tok_secret".to_owned())
                ),
                ("https://cdn.other.test/tarballs/1.0.0.tgz".to_owned(), None),
                ("https://priv.example.test/bounce-back".to_owned(), None),
            ]
        );

        // Authenticated fetch must not populate the unauthenticated HTTP cache
        // nor create any `.rev`/`.lock` cache artifacts on disk.
        let cache = super::Cache::new(dir.path());
        assert_eq!(cache.load_offline(&url).expect("ok"), None);
        assert_eq!(
            std::fs::read_dir(dir.path())
                .expect("read cache_dir")
                .count(),
            0,
            "authenticated fetch must perform zero cache disk I/O"
        );
    }

    #[test]
    fn fetch_with_scoped_authorization_strips_on_out_of_scope_same_origin_redirect() {
        for (redirect_target, expected_third_auth) in [
            ("https://priv.example.test/other/1.0.0.tgz", None),
            ("https://priv.example.test/team-evil/1.0.0.tgz", None),
        ] {
            let seen = Arc::new(Mutex::new(Vec::<(String, Option<String>)>::new()));
            let seen_clone = Arc::clone(&seen);
            let target_owned = redirect_target.to_owned();
            let transport =
                super::test_transport_with_auth(move |url, _timeout, _etag, _ims, auth| {
                    seen_clone
                        .lock()
                        .expect("lock")
                        .push((url.to_owned(), auth.map(str::to_owned)));
                    if url == "https://priv.example.test/team/pkg.tgz" {
                        Ok(super::TestRemoteResponse {
                            status: 302,
                            location: Some("https://priv.example.test/team/sub/pkg.tgz".to_owned()),
                            ..Default::default()
                        })
                    } else if url == "https://priv.example.test/team/sub/pkg.tgz" {
                        Ok(super::TestRemoteResponse {
                            status: 302,
                            location: Some(target_owned.clone()),
                            ..Default::default()
                        })
                    } else if url == target_owned {
                        Ok(super::TestRemoteResponse {
                            status: 302,
                            location: Some("https://priv.example.test/team/bounce".to_owned()),
                            ..Default::default()
                        })
                    } else if url == "https://priv.example.test/team/bounce" {
                        Ok(super::TestRemoteResponse {
                            status: 200,
                            content_type: None,
                            body: b"ok".to_vec(),
                            ..Default::default()
                        })
                    } else {
                        panic!("unexpected URL: {url}");
                    }
                });

            let c = RemoteClient::with_transport(RemoteOptions::new().without_cache(), transport);
            let url = Url::parse("https://priv.example.test/team/pkg.tgz").expect("url");
            let fetched = c
                .fetch_with_scoped_authorization(&url, Some("Bearer team_tok"), &|next| {
                    let p = next.path();
                    p.starts_with("/team/") || p == "/team"
                })
                .expect("fetch succeeds");
            assert_eq!(fetched.body, b"ok");

            let recorded = seen.lock().expect("lock").clone();
            assert_eq!(
                recorded,
                vec![
                    (
                        "https://priv.example.test/team/pkg.tgz".to_owned(),
                        Some("Bearer team_tok".to_owned())
                    ),
                    (
                        "https://priv.example.test/team/sub/pkg.tgz".to_owned(),
                        Some("Bearer team_tok".to_owned())
                    ),
                    (redirect_target.to_owned(), expected_third_auth),
                    ("https://priv.example.test/team/bounce".to_owned(), None),
                ]
            );
        }
    }

    #[test]
    fn fetch_with_authorization_rejects_non_ascii_and_control_chars() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let called = Arc::new(AtomicUsize::new(0));
        let called_clone = Arc::clone(&called);
        let transport = super::test_transport_with_auth(move |_, _, _, _, _| {
            called_clone.fetch_add(1, Ordering::SeqCst);
            Ok(super::TestRemoteResponse {
                status: 200,
                content_type: None,
                body: b"ok".to_vec(),
                ..Default::default()
            })
        });
        let c = RemoteClient::with_transport(RemoteOptions::new().without_cache(), transport);
        let url = Url::parse("https://priv.example.test/pkg.tgz").expect("url");
        for bad in [
            "",
            "Bearer\ttok",
            "Bearer tok\r\nX-Evil: 1",
            "Bearer tok\x00",
            "Bearer tok\x7f",
            "Bearer toké",
        ] {
            let err = c
                .fetch_with_authorization(&url, Some(bad))
                .expect_err("invalid header must fail closed");
            assert!(
                matches!(err, RemoteError::RequestFailed { .. }),
                "unexpected err for {bad:?}: {err}"
            );
        }
        assert_eq!(called.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn ssrf_ip_filter_rejects_private_loopback_link_local_metadata_and_mapped_ips() {
        use std::net::{IpAddr, SocketAddr};

        assert!(!RemoteOptions::new().allow_private_ips());
        assert!(
            RemoteOptions::new()
                .with_allow_private_ips(true)
                .allow_private_ips()
        );

        let disallowed = [
            "127.0.0.1",
            "127.255.255.254",
            "10.0.0.1",
            "10.255.255.254",
            "172.16.0.1",
            "172.31.255.254",
            "192.168.0.1",
            "192.168.255.254",
            "169.254.169.254",
            "0.0.0.0",
            "0.1.2.3",
            "100.64.0.1",
            "::1",
            "::",
            "fc00::1",
            "fd12:3456:789a::1",
            "fe80::1",
            "febf::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "::ffff:169.254.169.254",
            "::ffff:172.16.0.1",
            "::ffff:192.168.1.1",
            "64:ff9b::169.254.169.254",
        ];
        for raw in disallowed {
            let ip: IpAddr = raw.parse().expect("valid IP");
            assert!(
                super::is_disallowed_ip(ip),
                "expected {raw} to be disallowed"
            );
        }

        let allowed = [
            "93.184.216.34",
            "1.1.1.1",
            "172.15.255.254",
            "172.32.0.1",
            "2606:4700:4700::1111",
        ];
        for raw in allowed {
            let ip: IpAddr = raw.parse().expect("valid IP");
            assert!(!super::is_disallowed_ip(ip), "expected {raw} to be allowed");
        }

        // Mixed DNS resolution containing both public and private IP must fail closed.
        let mixed = vec![
            "93.184.216.34:443".parse::<SocketAddr>().unwrap(),
            "127.0.0.1:443".parse::<SocketAddr>().unwrap(),
        ];
        let err = super::filter_resolved_addrs(mixed.clone(), false).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        // Opt-in allows private IPs when explicitly requested.
        assert_eq!(super::filter_resolved_addrs(mixed, true).unwrap().len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn cache_rejects_symlinks_with_nofollow() {
        let dir = tempfile::tempdir().expect("tempdir");
        let outside = tempfile::tempdir().expect("outside");
        let target = outside.path().join("secret");
        std::fs::write(&target, b"secret-content").expect("write target");

        let cache = super::Cache::new(dir.path().to_path_buf());
        let url = Url::parse("https://example.test/mod.js").expect("url");
        let entry_path = cache.path(&url);
        std::os::unix::fs::symlink(&target, &entry_path).expect("symlink entry");

        assert!(
            cache.load_offline(&url).unwrap().is_none(),
            "symlinked cache entry must be rejected"
        );
        assert!(
            cache.load(&url, 1024).is_none(),
            "symlinked cache entry must not load"
        );
    }

    #[cfg(feature = "network")]
    #[test]
    fn ssrf_guard_resolver_enforces_timeout_and_filters_ips() {
        use ureq::unversioned::resolver::Resolver as _;

        let zero = super::SsrfGuardResolver {
            allow_private_ips: false,
            timeout: Duration::ZERO,
        };
        let err = zero
            .resolve_netloc("127.0.0.1:443", zero.timeout)
            .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::TimedOut);

        let public_only = super::SsrfGuardResolver {
            allow_private_ips: false,
            timeout: super::DEFAULT_DNS_TIMEOUT,
        };
        let err = public_only
            .resolve_netloc("127.0.0.1:443", public_only.timeout)
            .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);

        let allowed = super::SsrfGuardResolver {
            allow_private_ips: true,
            timeout: super::DEFAULT_DNS_TIMEOUT,
        };
        let addrs = allowed
            .resolve_netloc("127.0.0.1:443", allowed.timeout)
            .expect("loopback allowed");
        assert_eq!(addrs, vec!["127.0.0.1:443".parse().unwrap()]);

        let uri: ureq::http::Uri = "https://127.0.0.1:443/mod.js".parse().unwrap();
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
            Err(ureq::Error::Io(e)) if e.kind() == std::io::ErrorKind::PermissionDenied
        ));
        let resolved = allowed
            .resolve(&uri, &config, timeout)
            .expect("loopback allowed via ureq::Resolver");
        assert_eq!(&resolved[..], &["127.0.0.1:443".parse().unwrap()]);
    }
}
