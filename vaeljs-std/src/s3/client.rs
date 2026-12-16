//! Synchronous S3 client over `ureq` with SigV4 signing, SSRF-guarded
//! resolution, bounded responses, retries, and multipart uploads.
//!
//! Every operation is blocking and engine-neutral; runtimes dispatch async
//! variants on their worker pools (`spawn_blocking` / `HostReactor`) and
//! `*Sync` variants inline. Cancellation uses [`FetchCancelToken`]: it is
//! checked before every attempt and between retry backoffs (the `ureq`
//! transport itself is bounded by the per-request timeout).

use std::io::{self, Read, Write};
use std::sync::atomic::Ordering;
use std::time::Duration;
#[cfg(not(target_arch = "wasm32"))]
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::{Value, json};
use ureq::http::StatusCode;
use zeroize::Zeroizing;

use crate::fetch::FetchCancelToken;
use crate::fetch::security::SsrfGuardResolver;
use crate::s3::config::{
    AddressingStyle, ChecksumAlgorithm, ChecksumPolicy, DEFAULT_MAX_KEYS, MAX_PART_COUNT,
    MAX_PART_SIZE_BYTES, ResolvedEndpoint, S3Config, address, is_path_style, validate_bucket,
    validate_bucket_virtual_hosted, validate_header_name, validate_header_value, validate_key,
    validate_part_size, validate_version_id,
};
use crate::s3::error::{S3Error, S3ErrorCode, S3Result, scrub_diagnostic};
use crate::s3::sign::{
    DateTimeParts, base64_decode, base64_encode, canonical_query, format_amz_date,
    format_date_stamp, md5_base64, parse_http_date, parts_from_timestamp, sha256_hex, signing_key,
    sigv4_signature, uri_encode,
};
use crate::s3::xml::{escape_text, parse_bounded};

/// Options for a single `PutObject`.
#[derive(Clone, Debug, Default)]
pub struct PutOptions {
    /// `Content-Type`.
    pub content_type: Option<String>,
    /// `Content-Disposition`.
    pub content_disposition: Option<String>,
    /// `Content-Encoding`.
    pub content_encoding: Option<String>,
    /// `Cache-Control`.
    pub cache_control: Option<String>,
    /// `x-amz-acl`.
    pub acl: Option<String>,
    /// `x-amz-storage-class`.
    pub storage_class: Option<String>,
    /// `x-amz-meta-*` user metadata.
    pub metadata: Vec<(String, String)>,
    /// `If-Match` precondition.
    pub if_match: Option<String>,
    /// `If-None-Match` precondition (e.g. `"*"` for create-only).
    pub if_none_match: Option<String>,
    /// Multipart part size override.
    pub part_size: Option<usize>,
    /// Multipart threshold override.
    pub multipart_threshold: Option<usize>,
    /// Explicit checksum algorithm for this write.
    pub checksum_algorithm: Option<ChecksumAlgorithm>,
    /// Requester-pays (`x-amz-request-payer: requester`).
    pub request_payer: bool,
}

/// Options for one versioned/conditional `HeadObject`.
#[derive(Clone, Debug, Default)]
pub struct StatOptions {
    /// `versionId` query parameter.
    pub version_id: Option<String>,
    /// `If-Match` precondition header.
    pub if_match: Option<String>,
    /// `If-None-Match` precondition header.
    pub if_none_match: Option<String>,
    /// `If-Modified-Since` precondition header (HTTP-date string).
    pub if_modified_since: Option<String>,
    /// `If-Unmodified-Since` precondition header (HTTP-date string).
    pub if_unmodified_since: Option<String>,
    /// Requester-pays marker.
    pub request_payer: bool,
}

/// Options for one `GetObject` (version, read preconditions, requester-pays).
#[derive(Clone, Debug, Default)]
pub struct GetOptions {
    /// `versionId` query parameter.
    pub version_id: Option<String>,
    /// `If-Match` precondition header.
    pub if_match: Option<String>,
    /// `If-None-Match` precondition header.
    pub if_none_match: Option<String>,
    /// `If-Modified-Since` precondition header (HTTP-date string).
    pub if_modified_since: Option<String>,
    /// `If-Unmodified-Since` precondition header (HTTP-date string).
    pub if_unmodified_since: Option<String>,
    /// Requester-pays marker.
    pub request_payer: bool,
}

/// One `DeleteObjects` entry (key plus optional `versionId`).
#[derive(Clone, Debug, Default)]
pub struct DeleteObjectEntry {
    /// Object key.
    pub key: String,
    /// `VersionId` to delete (sent as `<VersionId>` in batch XML, or as
    /// the `versionId` query parameter in sequential mode).
    pub version_id: Option<String>,
}

/// Result of a successful write.
#[derive(Clone, Debug, Serialize)]
pub struct PutResult {
    /// Object key.
    pub key: String,
    /// Bucket written.
    pub bucket: String,
    /// `ETag` response header (as returned by the service).
    pub etag: String,
    /// Bytes written (for multipart completes, total payload bytes; for
    /// writer-completed uploads this is the uploaded byte count).
    pub size: u64,
    /// `x-amz-version-id`, when returned.
    #[serde(rename = "versionId", skip_serializing_if = "Option::is_none")]
    pub version_id: Option<String>,
    /// Checksum actually sent, when any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checksum: Option<ChecksumValue>,
}

/// A checksum algorithm/value pair.
#[derive(Clone, Debug, Serialize)]
pub struct ChecksumValue {
    /// Algorithm.
    pub algorithm: String,
    /// Base64 value sent to the service.
    pub value: String,
}

/// Object metadata from `HeadObject`.
#[derive(Clone, Debug, Serialize)]
pub struct ObjectStat {
    /// Object key.
    pub key: String,
    /// `Content-Length` in bytes.
    pub size: u64,
    /// `ETag` header.
    pub etag: String,
    /// Last-modified instant as Unix epoch milliseconds.
    #[serde(rename = "lastModifiedMs")]
    pub last_modified_ms: i64,
    /// `Content-Type`.
    #[serde(rename = "type")]
    pub content_type: String,
    /// `x-amz-version-id`, when present.
    #[serde(rename = "versionId", skip_serializing_if = "Option::is_none")]
    pub version_id: Option<String>,
    /// `x-amz-storage-class`, when present.
    #[serde(rename = "storageClass", skip_serializing_if = "Option::is_none")]
    pub storage_class: Option<String>,
    /// Checksums reported by the service, keyed by algorithm spelling.
    pub checksums: Vec<(String, String)>,
    /// `x-amz-meta-*` user metadata (names without the prefix).
    pub metadata: Vec<(String, String)>,
}

/// One entry of a `ListObjectsV2` page.
#[derive(Clone, Debug, Serialize)]
pub struct ObjectSummary {
    /// Object key.
    pub key: String,
    /// Size in bytes.
    pub size: u64,
    /// `ETag`.
    pub etag: String,
    /// Last-modified instant as Unix epoch milliseconds.
    #[serde(rename = "lastModifiedMs")]
    pub last_modified_ms: i64,
    /// Storage class, when reported.
    #[serde(rename = "storageClass", skip_serializing_if = "Option::is_none")]
    pub storage_class: Option<String>,
    /// Owner id, when `fetchOwner` was requested and reported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner_id: Option<String>,
    /// Owner display name, when reported.
    #[serde(rename = "ownerDisplayName", skip_serializing_if = "Option::is_none")]
    pub owner_display_name: Option<String>,
}

/// A `ListObjectsV2` page.
#[derive(Clone, Debug, Serialize)]
pub struct ListResult {
    /// Bucket name echoed by the service.
    pub name: String,
    /// Prefix filter echoed by the service.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    /// Delimiter echoed by the service.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delimiter: Option<String>,
    /// Maximum keys echoed by the service.
    #[serde(rename = "maxKeys")]
    pub max_keys: u32,
    /// Key count echoed by the service.
    #[serde(rename = "keyCount")]
    pub key_count: u32,
    /// Whether more results exist.
    #[serde(rename = "isTruncated")]
    pub is_truncated: bool,
    /// Continuation token for the next page, when truncated.
    #[serde(
        rename = "nextContinuationToken",
        skip_serializing_if = "Option::is_none"
    )]
    pub next_continuation_token: Option<String>,
    /// Object summaries.
    pub contents: Vec<ObjectSummary>,
    /// Common prefixes (rolled-up "directories").
    #[serde(rename = "commonPrefixes")]
    pub common_prefixes: Vec<String>,
}

/// Result of `CopyObject`.
#[derive(Clone, Debug, Serialize)]
pub struct CopyResult {
    /// New `ETag` of the destination object.
    pub etag: String,
    /// Last-modified instant as Unix epoch milliseconds, when reported.
    #[serde(rename = "lastModifiedMs", skip_serializing_if = "Option::is_none")]
    pub last_modified_ms: Option<i64>,
    /// `x-amz-version-id`, when returned.
    #[serde(rename = "versionId", skip_serializing_if = "Option::is_none")]
    pub version_id: Option<String>,
}

/// Options for `CopyObject`.
#[derive(Clone, Debug, Default)]
pub struct CopyOptions {
    /// `x-amz-copy-source-if-match`.
    pub source_if_match: Option<String>,
    /// `x-amz-metadata-directive` (`COPY` default / `REPLACE`).
    pub metadata_directive: Option<String>,
    /// Replacement `Content-Type` when replacing metadata.
    pub content_type: Option<String>,
    /// Replacement user metadata when replacing metadata.
    pub metadata: Vec<(String, String)>,
    /// Destination `x-amz-storage-class`.
    pub storage_class: Option<String>,
    /// Destination `x-amz-acl`.
    pub acl: Option<String>,
    /// Requester-pays marker for the destination write.
    pub request_payer: bool,
}

/// One uploaded multipart part.
#[derive(Clone, Debug)]
pub struct WrittenPart {
    /// 1-based part number.
    pub part_number: u32,
    /// `ETag` returned by `UploadPart`.
    pub etag: String,
}

/// Result of `DeleteObjects`.
#[derive(Clone, Debug, Default, Serialize)]
pub struct DeleteManyResult {
    /// Keys reported deleted.
    pub deleted: Vec<DeletedEntry>,
    /// Per-key errors reported by the service.
    pub errors: Vec<DeleteErrorEntry>,
}

/// One deleted entry.
#[derive(Clone, Debug, Serialize)]
pub struct DeletedEntry {
    /// Object key.
    pub key: String,
    /// Version id, when a delete marker version was returned.
    #[serde(rename = "versionId", skip_serializing_if = "Option::is_none")]
    pub version_id: Option<String>,
    /// Whether a delete marker was created.
    #[serde(rename = "deleteMarker", skip_serializing_if = "Option::is_none")]
    pub delete_marker: Option<bool>,
}

/// One per-key delete error.
#[derive(Clone, Debug, Serialize)]
pub struct DeleteErrorEntry {
    /// Object key.
    pub key: String,
    /// S3 `<Code>` value.
    pub code: String,
    /// S3 `<Message>` value.
    pub message: String,
}

/// Options for presigning.
#[derive(Clone, Debug, Default)]
pub struct PresignOptions {
    /// HTTP method (`GET` default, `HEAD`, `PUT`, `DELETE`).
    pub method: String,
    /// Expiry in seconds (`1..=604800`, default `3600`).
    pub expires_in: u64,
    /// `Content-Type` header the caller must send (signed).
    pub content_type: Option<String>,
    /// `response-content-disposition` query parameter.
    pub response_content_disposition: Option<String>,
    /// `response-content-type` query parameter.
    pub response_content_type: Option<String>,
    /// `x-amz-acl` header the caller must send (signed).
    pub acl: Option<String>,
    /// `versionId` query parameter.
    pub version_id: Option<String>,
    /// Additional query parameters.
    pub query: Vec<(String, String)>,
}

struct RawResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

/// A live, unbuffered response: status/headers plus the body reader.
struct OpenResponse {
    status: u16,
    headers: Vec<(String, String)>,
    reader: Option<Box<dyn Read + Send>>,
}

impl RawResponse {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

fn now_parts() -> DateTimeParts {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    parts_from_timestamp(secs)
}

fn invalid(message: impl Into<String>) -> S3Error {
    S3Error::invalid_option(message)
}

fn check_cancelled(cancel: Option<&FetchCancelToken>) -> S3Result<()> {
    if cancel.is_some_and(FetchCancelToken::is_cancelled) {
        return Err(S3Error::new(
            S3ErrorCode::Aborted,
            "operation cancelled via AbortSignal",
        ));
    }
    Ok(())
}

fn sleep_backoff(errors_retry_after_ms: Option<u64>, attempt: u32) {
    let base = errors_retry_after_ms.unwrap_or_else(|| 100u64 << attempt.min(4));
    let ms = base.clamp(10, 2_000);
    std::thread::sleep(Duration::from_millis(ms));
}

/// Synchronous S3 clientCore. Cheaply recreated per operation by the JS
/// dispatch layer from a validated [`S3Config`]; safe to share by reference.
pub struct S3Client {
    config: S3Config,
    endpoint: ResolvedEndpoint,
}

impl std::fmt::Debug for S3Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("S3Client")
            .field("config", &self.config)
            .field("region", &self.endpoint.region)
            .finish_non_exhaustive()
    }
}

/// Socket transport whose reads/writes abort immediately when the
/// paired [`FetchCancelToken`] is cancelled: the token holds a cloned
/// `TcpStream` handle (attached at connect, the same pattern as
/// `fetch`'s cancellable stream) so `cancel()` shuts the socket down
/// from any thread without waiting on a reader mutex.
#[derive(Debug)]
struct CancellableSocketTransport {
    stream: std::sync::Arc<std::net::TcpStream>,
    buffers: ureq::unversioned::transport::LazyBuffers,
    cancel: FetchCancelToken,
    timeout_read: Option<Duration>,
    timeout_write: Option<Duration>,
}

impl Drop for CancellableSocketTransport {
    fn drop(&mut self) {
        self.cancel.clear_stream();
    }
}

fn cancelled_io_error() -> ureq::Error {
    ureq::Error::Io(io::Error::new(
        io::ErrorKind::ConnectionAborted,
        "s3 operation cancelled",
    ))
}

impl ureq::unversioned::transport::Transport for CancellableSocketTransport {
    fn buffers(&mut self) -> &mut dyn ureq::unversioned::transport::Buffers {
        &mut self.buffers
    }

    fn transmit_output(
        &mut self,
        amount: usize,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<(), ureq::Error> {
        if self.cancel.is_cancelled() {
            return Err(cancelled_io_error());
        }
        use ureq::unversioned::transport::Buffers as _;
        let limit = timeout.for_write().not_zero().map(|d| *d);
        if limit != self.timeout_write {
            self.stream.set_write_timeout(limit)?;
            self.timeout_write = limit;
        }
        let output: Vec<u8> = self.buffers.output()[..amount].to_vec();
        let mut stream_ref: &std::net::TcpStream = &self.stream;
        match stream_ref.write_all(&output) {
            Ok(()) => Ok(()),
            Err(_) if self.cancel.is_cancelled() => Err(cancelled_io_error()),
            Err(e) if e.kind() == io::ErrorKind::TimedOut => {
                Err(ureq::Error::Timeout(timeout.reason))
            }
            Err(e) => Err(e.into()),
        }
    }

    fn await_input(
        &mut self,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<bool, ureq::Error> {
        if self.cancel.is_cancelled() {
            return Err(cancelled_io_error());
        }
        use ureq::unversioned::transport::Buffers as _;
        let limit = timeout.for_read().not_zero().map(|d| *d);
        if limit != self.timeout_read {
            self.stream.set_read_timeout(limit)?;
            self.timeout_read = limit;
        }
        let amount = {
            let input = self.buffers.input_append_buf();
            let mut stream_ref: &std::net::TcpStream = &self.stream;
            loop {
                match stream_ref.read(input) {
                    Ok(n) => break n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) if self.cancel.is_cancelled() => return Err(cancelled_io_error()),
                    Err(e) if e.kind() == io::ErrorKind::TimedOut => {
                        return Err(ureq::Error::Timeout(timeout.reason));
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        };
        if self.cancel.is_cancelled() {
            return Err(cancelled_io_error());
        }
        self.buffers.input_appended(amount);
        Ok(amount > 0)
    }

    fn is_open(&mut self) -> bool {
        if self.cancel.is_cancelled() {
            return false;
        }
        // Probe like ureq's TcpTransport: non-blocking peek, then restore.
        let was_nonblocking = self.stream.set_nonblocking(true).is_err();
        if was_nonblocking {
            return false;
        }
        let mut buf = [0u8; 1];
        let mut stream_ref: &std::net::TcpStream = &self.stream;
        let open =
            matches!(stream_ref.read(&mut buf), Err(e) if e.kind() == io::ErrorKind::WouldBlock);
        let _ = self.stream.set_nonblocking(false);
        open
    }

    fn is_tls(&self) -> bool {
        false
    }
}

/// Connector producing [`CancellableSocketTransport`]s. The socket is
/// attached to the paired cancel token at connect time and registered
/// as a ureq shutdown handle, so cancellation (or `Agent::shutdown`)
/// wakes blocked reads immediately.
#[derive(Debug)]
struct CancellableSocketConnector {
    cancel: FetchCancelToken,
}

impl<In: ureq::unversioned::transport::Transport> ureq::unversioned::transport::Connector<In>
    for CancellableSocketConnector
{
    type Out = ureq::unversioned::transport::Either<In, CancellableSocketTransport>;

    fn connect(
        &self,
        details: &ureq::unversioned::transport::ConnectionDetails,
        chained: Option<In>,
    ) -> Result<Option<Self::Out>, ureq::Error> {
        use ureq::unversioned::transport::Either;
        if let Some(transport) = chained {
            return Ok(Some(Either::A(transport)));
        }
        if self.cancel.is_cancelled() {
            return Err(cancelled_io_error());
        }
        let per_addr_timeout = details.timeout.not_zero().map(|d| *d);
        let mut last_err: Option<ureq::Error> = None;
        let mut connected: Option<std::net::TcpStream> = None;
        for addr in details.addrs.iter() {
            if self.cancel.is_cancelled() {
                return Err(cancelled_io_error());
            }
            let attempt = match per_addr_timeout {
                Some(when) => std::net::TcpStream::connect_timeout(addr, when),
                None => std::net::TcpStream::connect(addr),
            };
            match attempt {
                Ok(stream) => {
                    connected = Some(stream);
                    break;
                }
                Err(e) => last_err = Some(e.into()),
            }
        }
        let stream = connected.ok_or_else(|| {
            last_err.unwrap_or_else(|| {
                ureq::Error::Io(io::Error::new(
                    io::ErrorKind::ConnectionRefused,
                    "no resolved addresses",
                ))
            })
        })?;
        if details.config.no_delay() {
            let _ = stream.set_nodelay(true);
        }
        // Attach a clone to the cancel token: `cancel()` then shuts the
        // live socket down even mid-read on another thread.
        self.cancel
            .attach_stream(&stream)
            .map_err(|_| cancelled_io_error())?;
        let shared = std::sync::Arc::new(stream);
        (details.register_shutdown)(std::sync::Arc::downgrade(&shared)
            as std::sync::Weak<dyn ureq::unversioned::transport::ShutdownHandle>)?;
        let transport = CancellableSocketTransport {
            stream: shared,
            buffers: ureq::unversioned::transport::LazyBuffers::new(
                details.config.input_buffer_size(),
                details.config.output_buffer_size(),
            ),
            cancel: self.cancel.clone(),
            timeout_read: None,
            timeout_write: None,
        };
        Ok(Some(Either::B(transport)))
    }
}

impl S3Client {
    /// Validates `config` and resolves the endpoint.
    ///
    /// # Errors
    ///
    /// Propagates [`S3Config::validate`] failures.
    pub fn new(config: S3Config) -> S3Result<Self> {
        let endpoint = config.resolved_endpoint()?;
        Ok(Self { config, endpoint })
    }

    /// Returns the underlying configuration (credentials redacted in `Debug`).
    #[must_use]
    pub const fn config(&self) -> &S3Config {
        &self.config
    }

    /// Returns the resolved region.
    #[must_use]
    pub fn region(&self) -> &str {
        &self.endpoint.region
    }

    fn diagnostic_secrets(&self) -> Vec<&str> {
        let mut secrets = Vec::new();
        if let Some(v) = &self.config.access_key_id {
            secrets.push(v.as_str());
        }
        if let Some(v) = &self.config.secret_access_key {
            secrets.push(v.as_str());
        }
        if let Some(v) = &self.config.session_token {
            secrets.push(v.as_str());
        }
        secrets
    }

    /// Returns the effective endpoint URL string (no credentials, no query).
    #[must_use]
    pub fn endpoint_url(&self) -> String {
        let mut url = self.endpoint.url.clone();
        url.set_query(None);
        url.set_fragment(None);
        url.to_string()
    }

    fn bucket_or(&self, bucket: Option<&str>) -> S3Result<String> {
        let bucket = bucket
            .or(self.config.bucket.as_deref())
            .ok_or_else(|| invalid("bucket is required (client option or per-call option)"))?;
        validate_bucket(bucket)?;
        if !is_path_style(&self.endpoint, &self.config, bucket) {
            validate_bucket_virtual_hosted(bucket)?;
        }
        Ok(bucket.to_owned())
    }

    fn payer_header(payer: bool, config_payer: bool) -> Vec<(String, String)> {
        if payer || config_payer {
            vec![("x-amz-request-payer".to_owned(), "requester".to_owned())]
        } else {
            Vec::new()
        }
    }

    fn target(&self, bucket: &str, key: Option<&str>) -> crate::s3::config::AddressedTarget {
        address(&self.endpoint, &self.config, bucket, key)
    }

    fn build_agent(&self, deadline: Instant, cancel: Option<&FetchCancelToken>) -> ureq::Agent {
        #[allow(deprecated)]
        let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
        let tls_config = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::Rustls)
            .unversioned_rustls_crypto_provider(provider)
            .root_certs(ureq::tls::RootCerts::WebPki)
            .build();
        let config = ureq::config::Config::builder()
            .https_only(!self.config.allow_insecure_http)
            .max_redirects(0)
            .http_status_as_error(false)
            // Explicit: never pick up ambient HTTP(S)_PROXY.
            .proxy(None)
            .max_idle_connections(0)
            .max_idle_connections_per_host(0)
            .timeout_global(Some(self.config.timeout))
            .timeout_connect(self.config.connect_timeout)
            .max_response_header_size(crate::fetch::MAX_RESPONSE_HEADER_BYTES)
            .tls_config(tls_config)
            .accept("")
            .accept_encoding("")
            .user_agent("")
            .build();
        use ureq::unversioned::transport::Connector as _;
        let token = cancel.cloned().unwrap_or_default();
        let connector = ()
            .chain(CancellableSocketConnector { cancel: token })
            .chain(ureq::unversioned::transport::RustlsConnector::default());
        ureq::Agent::with_parts(
            config,
            connector,
            SsrfGuardResolver::new(self.config.allow_private_ips, deadline),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn execute(
        &self,
        method: &str,
        target: &crate::s3::config::AddressedTarget,
        query: &[(String, String)],
        extra_headers: &[(String, String)],
        body: Option<Vec<u8>>,
        read_limit: usize,
        bucket: &str,
        key: Option<&str>,
        cancel: Option<&FetchCancelToken>,
        idempotent: bool,
    ) -> S3Result<RawResponse> {
        let attempts = if idempotent { 1 + self.config.retry } else { 1 };
        let mut last_err: Option<S3Error> = None;
        for attempt in 0..attempts {
            check_cancelled(cancel)?;
            if attempt > 0 {
                let retry_after = last_err.as_ref().and_then(|e| e.retry_after_ms);
                sleep_backoff(retry_after, attempt - 1);
                check_cancelled(cancel)?;
            }
            match self.execute_once(
                method,
                target,
                query,
                extra_headers,
                body.as_deref(),
                read_limit,
                cancel,
            ) {
                Ok(resp) if (200..=299).contains(&resp.status) => return Ok(resp),
                Ok(resp) => {
                    let err = self.response_error(&resp, bucket, key);
                    let retryable = err.retryable;
                    if resp.status == 404 && key.is_some() && method == "HEAD" {
                        return Err(err);
                    }
                    last_err = Some(err);
                    if !retryable || attempt + 1 >= attempts {
                        return Err(last_err.take().expect("error recorded"));
                    }
                }
                Err(err) => {
                    if cancel.is_some_and(FetchCancelToken::is_cancelled) {
                        return Err(S3Error::new(S3ErrorCode::Aborted, "operation cancelled"));
                    }
                    let retryable = err.retryable;
                    last_err = Some(err.with_context(Some(bucket), key));
                    if !retryable || attempt + 1 >= attempts {
                        return Err(last_err.take().expect("error recorded"));
                    }
                }
            }
        }
        Err(last_err.unwrap_or_else(|| S3Error::new(S3ErrorCode::Network, "request failed")))
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_once(
        &self,
        method: &str,
        target: &crate::s3::config::AddressedTarget,
        query: &[(String, String)],
        extra_headers: &[(String, String)],
        body: Option<&[u8]>,
        read_limit: usize,
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<RawResponse> {
        let open = self.execute_open(method, target, query, extra_headers, body, cancel)?;
        let status = open.status;
        let headers = open.headers;
        let body_out = if method == "HEAD" || status == 204 {
            Vec::new()
        } else if let Some(reader) = open.reader {
            read_bounded_cancellable(reader, read_limit, cancel)?
        } else {
            Vec::new()
        };
        Ok(RawResponse {
            status,
            headers,
            body: body_out,
        })
    }

    /// Sends one request and returns status/headers plus a *live* body
    /// reader (nothing is buffered). Cancellation is honoured by the
    /// caller between reads via the [`FetchCancelToken`] it supplied to
    /// the retain/handle layer; dropping the reader closes the socket.
    #[allow(clippy::too_many_arguments)]
    fn execute_open(
        &self,
        method: &str,
        target: &crate::s3::config::AddressedTarget,
        query: &[(String, String)],
        extra_headers: &[(String, String)],
        body: Option<&[u8]>,
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<OpenResponse> {
        for (name, value) in extra_headers {
            validate_header_name(name)?;
            validate_header_value(value)?;
        }
        for (name, value) in query {
            validate_header_name(name)?;
            validate_header_value(value)?;
        }
        let deadline = Instant::now() + self.config.timeout;
        check_cancelled(cancel)?;
        let agent = self.build_agent(deadline, cancel);
        let body_bytes: &[u8] = body.unwrap_or(&[]);
        let has_checksum_header = extra_headers
            .iter()
            .any(|(n, _)| n.to_ascii_lowercase().starts_with("x-amz-checksum-"));
        let payload_hash = self.payload_hash(body_bytes, has_checksum_header);
        let query_string = canonical_query(query);
        let full_url = if query_string.is_empty() {
            target.url.clone()
        } else {
            format!("{}?{}", target.url, query_string)
        };

        let mut send_headers: Vec<(String, String)> = Vec::new();
        if !self.config.anonymous {
            let payload = payload_hash.clone();
            send_headers.push(("x-amz-content-sha256".to_owned(), payload));
            send_headers.push(("x-amz-date".to_owned(), format_amz_date(&now_parts())));
            if let Some(token) = &self.config.session_token {
                validate_header_value(token)?;
                send_headers.push(("x-amz-security-token".to_owned(), token.to_string()));
            }
        }
        for (name, value) in extra_headers {
            send_headers.push((name.clone(), value.clone()));
        }

        if !self.config.anonymous {
            let authorization =
                self.authorization_header(method, target, query, &send_headers, &payload_hash)?;
            send_headers.push(("Authorization".to_owned(), authorization));
        }

        let mut builder = ureq::http::Request::builder()
            .method(method)
            .uri(full_url.as_str());
        for (name, value) in &send_headers {
            builder = builder.header(name.as_str(), value.as_str());
        }
        let request = match builder.body(body_bytes.to_vec()) {
            Ok(req) => req,
            Err(_) => {
                return Err(S3Error::new(
                    S3ErrorCode::Network,
                    "failed to construct HTTP request",
                ));
            }
        };
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| S3Error::new(S3ErrorCode::Timeout, "request timed out"))?;
        let request = agent
            .configure_request(request)
            .timeout_global(Some(remaining))
            .build();
        let response = agent.run(request).map_err(map_ureq_error)?;
        let status = response.status().as_u16();
        let mut headers: Vec<(String, String)> = Vec::new();
        for (name, value) in response.headers() {
            headers.push((
                name.as_str().to_owned(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            ));
        }
        let reader: Option<Box<dyn Read + Send>> = if method == "HEAD" || status == 204 {
            None
        } else {
            Some(Box::new(response.into_body().into_reader()))
        };
        Ok(OpenResponse {
            status,
            headers,
            reader,
        })
    }

    fn payload_hash(&self, body: &[u8], _has_checksum: bool) -> String {
        let is_https = self.endpoint.url.scheme() == "https";
        let unsigned = self.config.unsigned_payload.unwrap_or(true);
        let force_sha = self.config.checksum_policy == ChecksumPolicy::Always
            && self.config.checksum_algorithm == Some(ChecksumAlgorithm::Sha256);
        if is_https && unsigned && !force_sha {
            "UNSIGNED-PAYLOAD".to_owned()
        } else {
            sha256_hex(body)
        }
    }

    fn authorization_header(
        &self,
        method: &str,
        target: &crate::s3::config::AddressedTarget,
        query: &[(String, String)],
        send_headers: &[(String, String)],
        payload_hash: &str,
    ) -> S3Result<String> {
        let access_key = self
            .config
            .access_key_id
            .as_ref()
            .ok_or_else(|| invalid("access_key_id is required for signed requests"))?;
        let secret = self
            .config
            .secret_access_key
            .as_ref()
            .ok_or_else(|| invalid("secret_access_key is required for signed requests"))?;
        let parts = now_parts();
        // Ensure x-amz-date matches the header actually sent.
        let date_header = send_headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("x-amz-date"))
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| format_amz_date(&parts));
        let used_parts = parse_amz_date(&date_header).unwrap_or(parts);
        let mut sign_headers: Vec<(String, String)> =
            vec![("host".to_owned(), target.authority.clone())];
        for (name, value) in send_headers {
            if name.eq_ignore_ascii_case("authorization") {
                continue;
            }
            sign_headers.push((name.clone(), value.clone()));
        }
        let (signature, signed_headers) = sigv4_signature(
            secret,
            access_key,
            &target.region,
            "s3",
            method,
            &target.canonical_uri,
            query,
            &sign_headers,
            payload_hash,
            &used_parts,
        );
        let _ = signing_key; // (derivation exercised inside sigv4_signature)
        Ok(format!(
            "AWS4-HMAC-SHA256 Credential={}/{}/{}/s3/aws4_request, SignedHeaders={}, Signature={}",
            access_key.as_str(),
            format_date_stamp(&used_parts),
            target.region,
            signed_headers,
            signature
        ))
    }

    fn response_error(&self, resp: &RawResponse, bucket: &str, key: Option<&str>) -> S3Error {
        let request_id = resp.header("x-amz-request-id").map(ToOwned::to_owned);
        let host_id = resp.header("x-amz-id-2").map(ToOwned::to_owned);
        let retry_after_ms = resp
            .header("retry-after")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(|s| s.saturating_mul(1000));
        let mut s3_code: Option<String> = None;
        let mut message: Option<String> = None;
        let mut xml_request_id: Option<String> = None;
        let mut xml_host_id: Option<String> = None;
        if !resp.body.is_empty()
            && let Ok(doc) = parse_bounded(&resp.body)
        {
            s3_code = doc.child_text("Code");
            message = doc.child_text("Message");
            xml_request_id = doc.child_text("RequestId");
            xml_host_id = doc.child_text("HostId");
        }
        let status = resp.status;
        let code_str = s3_code.as_deref().unwrap_or("");
        let (code, default_message): (S3ErrorCode, String) = match status {
            301 | 307 => (
                S3ErrorCode::Service,
                "request redirected (possible wrong-region endpoint); redirects are not followed for signed requests".to_owned(),
            ),
            400 if code_str.starts_with("Invalid") || code_str == "MalformedXML" => (
                S3ErrorCode::InvalidOption,
                message.clone().unwrap_or_else(|| format!("request rejected with HTTP {status}")),
            ),
            400 => (
                S3ErrorCode::HttpStatus,
                message.clone().unwrap_or_else(|| "request rejected with HTTP 400".to_owned()),
            ),
            401 => (
                S3ErrorCode::Auth,
                message.clone().unwrap_or_else(|| "authentication failed (HTTP 401)".to_owned()),
            ),
            403 => (
                S3ErrorCode::AccessDenied,
                message.clone().unwrap_or_else(|| "access denied (HTTP 403)".to_owned()),
            ),
            404 => (
                S3ErrorCode::NotFound,
                message.clone().unwrap_or_else(|| "object or bucket not found (HTTP 404)".to_owned()),
            ),
            409 => (
                S3ErrorCode::Conflict,
                message.clone().unwrap_or_else(|| "conflict (HTTP 409)".to_owned()),
            ),
            412 => (
                S3ErrorCode::Precondition,
                message.clone().unwrap_or_else(|| "precondition failed (HTTP 412)".to_owned()),
            ),
            429 => (
                S3ErrorCode::RateLimited,
                message.clone().unwrap_or_else(|| "rate limited (HTTP 429)".to_owned()),
            ),
            500..=599 => (
                S3ErrorCode::Service,
                message.clone().unwrap_or_else(|| format!("service error (HTTP {status})")),
            ),
            300..=399 => (
                S3ErrorCode::Service,
                format!("unexpected redirect status HTTP {status}; signed redirects are not followed"),
            ),
            _ => (
                S3ErrorCode::HttpStatus,
                message.clone().unwrap_or_else(|| format!("unexpected HTTP status {status}")),
            ),
        };
        let retryable = matches!(status, 408 | 429 | 500..=599)
            || matches!(
                code_str,
                "SlowDown"
                    | "RequestTimeout"
                    | "RequestTimeTooSkewed"
                    | "InternalError"
                    | "ServiceUnavailable"
            )
            || status == 503;
        let secrets = self.diagnostic_secrets();
        S3Error {
            code,
            message: Box::from(scrub_diagnostic(&default_message, &secrets)),
            status: Some(status),
            s3_code: s3_code.map(|v| Box::from(scrub_diagnostic(&v, &secrets))),
            request_id: request_id
                .or(xml_request_id)
                .map(|v| Box::from(scrub_diagnostic(&v, &secrets))),
            host_id: host_id
                .or(xml_host_id)
                .map(|v| Box::from(scrub_diagnostic(&v, &secrets))),
            bucket: Some(Box::from(bucket)),
            key: key.map(Box::from),
            retryable,
            retry_after_ms,
        }
    }

    fn put_headers(&self, opts: &PutOptions, body_len: usize) -> S3Result<Vec<(String, String)>> {
        let mut headers: Vec<(String, String)> = Vec::new();
        let mut push = |name: &str, value: &str| -> S3Result<()> {
            validate_header_name(name)?;
            validate_header_value(value)?;
            headers.push((name.to_owned(), value.to_owned()));
            Ok(())
        };
        if let Some(v) = &opts.content_type {
            push("content-type", v)?;
        }
        if let Some(v) = &opts.content_disposition {
            push("content-disposition", v)?;
        }
        if let Some(v) = &opts.content_encoding {
            push("content-encoding", v)?;
        }
        if let Some(v) = &opts.cache_control {
            push("cache-control", v)?;
        }
        if let Some(v) = &opts.acl {
            push("x-amz-acl", v)?;
        }
        if let Some(v) = &opts.storage_class {
            push("x-amz-storage-class", v)?;
        }
        if let Some(v) = &opts.if_match {
            push("if-match", v)?;
        }
        if let Some(v) = &opts.if_none_match {
            push("if-none-match", v)?;
        }
        {
            let mut seen: Vec<String> = Vec::new();
            for (name, value) in &opts.metadata {
                validate_header_name(&format!("x-amz-meta-{name}"))?;
                validate_header_value(value)?;
                let normalized = format!("x-amz-meta-{name}").to_ascii_lowercase();
                if seen.contains(&normalized) {
                    return Err(invalid("duplicate metadata header name"));
                }
                seen.push(normalized);
                headers.push((format!("x-amz-meta-{name}"), value.clone()));
            }
        }
        headers.extend(Self::payer_header(
            opts.request_payer,
            self.config.request_payer,
        ));
        let _ = body_len;
        Ok(headers)
    }

    fn effective_checksum(&self, opts: &PutOptions) -> Option<ChecksumAlgorithm> {
        if let Some(algo) = opts.checksum_algorithm {
            return Some(algo);
        }
        if self.config.checksum_policy == ChecksumPolicy::Always {
            return self.config.checksum_algorithm;
        }
        None
    }

    /// `HeadObject`.
    ///
    /// # Errors
    ///
    /// Propagates transport errors and maps HTTP failures to [`S3Error`]
    /// (`404` becomes `VAEL_S3_NOT_FOUND`).
    pub fn stat(
        &self,
        bucket: Option<&str>,
        key: &str,
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<ObjectStat> {
        self.stat_opts(bucket, key, &StatOptions::default(), cancel)
    }

    /// `HeadObject` with an optional `versionId` and requester-pays.
    ///
    /// # Errors
    ///
    /// Propagates transport errors and maps HTTP failures to [`S3Error`]
    /// (`404` becomes `VAEL_S3_NOT_FOUND`). Control characters in
    /// `versionId` are rejected as `VAEL_S3_INVALID_OPTION`.
    pub fn stat_opts(
        &self,
        bucket: Option<&str>,
        key: &str,
        opts: &StatOptions,
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<ObjectStat> {
        let bucket = self.bucket_or(bucket)?;
        validate_key(key)?;
        if let Some(v) = &opts.version_id {
            validate_version_id(v)?;
        }
        let target = self.target(&bucket, Some(key));
        let mut query: Vec<(String, String)> = Vec::new();
        if let Some(v) = &opts.version_id {
            query.push(("versionId".to_owned(), v.clone()));
        }
        let mut headers = Self::payer_header(opts.request_payer, self.config.request_payer);
        for (name, value) in [
            ("if-match", &opts.if_match),
            ("if-none-match", &opts.if_none_match),
            ("if-modified-since", &opts.if_modified_since),
            ("if-unmodified-since", &opts.if_unmodified_since),
        ] {
            if let Some(v) = value {
                validate_header_value(v)?;
                headers.push((name.to_owned(), v.clone()));
            }
        }
        let resp = self.execute(
            "HEAD",
            &target,
            &query,
            &headers,
            None,
            0,
            &bucket,
            Some(key),
            cancel,
            true,
        )?;
        let size = resp
            .header("content-length")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(0);
        let last_modified_ms = resp
            .header("last-modified")
            .and_then(parse_http_date)
            .and_then(|s| s.checked_mul(1000))
            .unwrap_or(0);
        let mut checksums: Vec<(String, String)> = Vec::new();
        for (algo, header) in [
            ("crc32", "x-amz-checksum-crc32"),
            ("crc32c", "x-amz-checksum-crc32c"),
            ("sha256", "x-amz-checksum-sha256"),
            ("md5", "x-amz-checksum-md5"),
        ] {
            if let Some(v) = resp.header(header) {
                checksums.push((algo.to_owned(), v.to_owned()));
            }
        }
        let mut metadata: Vec<(String, String)> = Vec::new();
        for (name, value) in &resp.headers {
            let lower = name.to_ascii_lowercase();
            if let Some(short) = lower.strip_prefix("x-amz-meta-") {
                metadata.push((short.to_owned(), value.clone()));
            }
        }
        Ok(ObjectStat {
            key: key.to_owned(),
            size,
            etag: resp.header("etag").unwrap_or_default().to_owned(),
            last_modified_ms,
            content_type: resp
                .header("content-type")
                .unwrap_or("application/octet-stream")
                .to_owned(),
            version_id: resp.header("x-amz-version-id").map(ToOwned::to_owned),
            storage_class: resp.header("x-amz-storage-class").map(ToOwned::to_owned),
            checksums,
            metadata,
        })
    }

    /// Existence probe: only `404` yields `false`; auth/server failures throw.
    ///
    /// # Errors
    ///
    /// Propagates every non-`404` failure.
    pub fn exists(
        &self,
        bucket: Option<&str>,
        key: &str,
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<bool> {
        match self.stat(bucket, key, cancel) {
            Ok(_) => Ok(true),
            Err(e) if e.code == S3ErrorCode::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// `GetObject` with an optional inclusive byte range and read limit.
    ///
    /// # Errors
    ///
    /// Propagates transport/HTTP errors and `VAEL_S3_BODY_TOO_LARGE` when the
    /// response exceeds `limit`.
    pub fn get_bytes(
        &self,
        bucket: Option<&str>,
        key: &str,
        range: Option<(u64, Option<u64>)>,
        limit_override: Option<usize>,
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<GetBytesResult> {
        self.get_bytes_opts(
            bucket,
            key,
            range,
            limit_override,
            &GetOptions::default(),
            cancel,
        )
    }

    /// `GetObject` with version/preconditions/requester-pays in `opts`.
    ///
    /// # Errors
    ///
    /// Propagates transport/HTTP errors and `VAEL_S3_BODY_TOO_LARGE` when
    /// the response exceeds `limit_override` (or the configured cap).
    /// A `412` precondition failure maps to `VAEL_S3_PRECONDITION`.
    #[allow(clippy::too_many_arguments)]
    pub fn get_bytes_opts(
        &self,
        bucket: Option<&str>,
        key: &str,
        range: Option<(u64, Option<u64>)>,
        limit_override: Option<usize>,
        opts: &GetOptions,
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<GetBytesResult> {
        let bucket = self.bucket_or(bucket)?;
        validate_key(key)?;
        if let Some(v) = &opts.version_id {
            validate_version_id(v)?;
        }
        let target = self.target(&bucket, Some(key));
        let mut headers: Vec<(String, String)> = Vec::new();
        // The caller's cap is a ceiling: a ranged read never raises it.
        // An oversized explicit range fails fast with VAEL_S3_LIMIT
        // instead of silently widening the memory bound.
        let limit = limit_override
            .unwrap_or(self.config.max_read_bytes)
            .min(512 * 1024 * 1024);
        if limit == 0 {
            return Err(S3Error::new(
                S3ErrorCode::Limit,
                "maxBytes/maxReadBytes must be at least 1 byte",
            ));
        }
        if let Some((start, end)) = range {
            let value = match end {
                Some(end) => {
                    if end < start {
                        return Err(invalid("range end must be >= range start"));
                    }
                    let range_len = end - start + 1;
                    if range_len > limit as u64 {
                        return Err(S3Error::new(
                            S3ErrorCode::Limit,
                            "range length exceeds the configured maxBytes/maxReadBytes limit",
                        ));
                    }
                    format!("bytes={start}-{end}")
                }
                None => format!("bytes={start}-"),
            };
            headers.push(("range".to_owned(), value));
        }
        if let Some(v) = &opts.if_match {
            validate_header_value(v)?;
            headers.push(("if-match".to_owned(), v.clone()));
        }
        if let Some(v) = &opts.if_none_match {
            validate_header_value(v)?;
            headers.push(("if-none-match".to_owned(), v.clone()));
        }
        if let Some(v) = &opts.if_modified_since {
            validate_header_value(v)?;
            headers.push(("if-modified-since".to_owned(), v.clone()));
        }
        if let Some(v) = &opts.if_unmodified_since {
            validate_header_value(v)?;
            headers.push(("if-unmodified-since".to_owned(), v.clone()));
        }
        headers.extend(Self::payer_header(
            opts.request_payer,
            self.config.request_payer,
        ));
        let mut query: Vec<(String, String)> = Vec::new();
        if let Some(v) = &opts.version_id {
            query.push(("versionId".to_owned(), v.clone()));
        }
        let resp = self.execute(
            "GET",
            &target,
            &query,
            &headers,
            None,
            limit,
            &bucket,
            Some(key),
            cancel,
            true,
        )?;
        let size = resp.body.len() as u64;
        let etag = resp.header("etag").unwrap_or_default().to_owned();
        let content_type = resp
            .header("content-type")
            .unwrap_or("application/octet-stream")
            .to_owned();
        let last_modified_ms = resp
            .header("last-modified")
            .and_then(parse_http_date)
            .and_then(|s| s.checked_mul(1000));
        let version_id = resp.header("x-amz-version-id").map(ToOwned::to_owned);
        Ok(GetBytesResult {
            bytes: resp.body,
            etag,
            content_type,
            size,
            last_modified_ms,
            version_id,
        })
    }

    /// Opens a live `GetObject` body reader (no buffering, no
    /// buffered-read cap). Each [`S3GetStream::read_chunk`] performs one
    /// bounded socket read; dropping the stream (or calling
    /// [`S3GetStream::close`]) closes the underlying connection.
    ///
    /// # Errors
    ///
    /// Propagates transport/HTTP errors (a non-2xx status is read as a
    /// bounded error body and mapped through the usual error path).
    pub fn open_get_stream(
        &self,
        bucket: Option<&str>,
        key: &str,
        range: Option<(u64, Option<u64>)>,
        opts: &GetOptions,
        cancel: FetchCancelToken,
    ) -> S3Result<S3GetStream> {
        let bucket = self.bucket_or(bucket)?;
        validate_key(key)?;
        if let Some(v) = &opts.version_id {
            validate_version_id(v)?;
        }
        let target = self.target(&bucket, Some(key));
        let mut headers: Vec<(String, String)> = Vec::new();
        if let Some((start, end)) = range {
            let value = match end {
                Some(end) => {
                    if end < start {
                        return Err(invalid("range end must be >= range start"));
                    }
                    format!("bytes={start}-{end}")
                }
                None => format!("bytes={start}-"),
            };
            headers.push(("range".to_owned(), value));
        }
        if let Some(v) = &opts.if_match {
            validate_header_value(v)?;
            headers.push(("if-match".to_owned(), v.clone()));
        }
        if let Some(v) = &opts.if_none_match {
            validate_header_value(v)?;
            headers.push(("if-none-match".to_owned(), v.clone()));
        }
        if let Some(v) = &opts.if_modified_since {
            validate_header_value(v)?;
            headers.push(("if-modified-since".to_owned(), v.clone()));
        }
        if let Some(v) = &opts.if_unmodified_since {
            validate_header_value(v)?;
            headers.push(("if-unmodified-since".to_owned(), v.clone()));
        }
        headers.extend(Self::payer_header(
            opts.request_payer,
            self.config.request_payer,
        ));
        let mut query: Vec<(String, String)> = Vec::new();
        if let Some(v) = &opts.version_id {
            query.push(("versionId".to_owned(), v.clone()));
        }
        check_cancelled(Some(&cancel))?;
        let open = self.execute_open("GET", &target, &query, &headers, None, Some(&cancel))?;
        if !(200..=299).contains(&open.status) {
            let mut raw = RawResponse {
                status: open.status,
                headers: open.headers,
                body: Vec::new(),
            };
            if let Some(reader) = open.reader {
                raw.body =
                    read_bounded_cancellable(reader, crate::s3::xml::MAX_XML_BYTES, Some(&cancel))?;
            }
            return Err(self.response_error(&raw, &bucket, Some(key)));
        }
        let etag = open
            .headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("etag"))
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        let content_type = open
            .headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("content-type"))
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| "application/octet-stream".to_owned());
        let version_id = open
            .headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("x-amz-version-id"))
            .map(|(_, v)| v.clone());
        Ok(S3GetStream {
            reader: std::sync::Mutex::new(open.reader),
            cancel,
            etag,
            content_type,
            version_id,
        })
    }

    /// `PutObject` (single-part or multipart by threshold).
    ///
    /// # Errors
    ///
    /// Propagates transport/HTTP errors; multipart failures best-effort
    /// abort the upload before returning.
    pub fn put_bytes(
        &self,
        bucket: Option<&str>,
        key: &str,
        data: &[u8],
        opts: &PutOptions,
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<PutResult> {
        let bucket = self.bucket_or(bucket)?;
        validate_key(key)?;
        let threshold = opts
            .multipart_threshold
            .unwrap_or(self.config.multipart_threshold);
        let part_size = opts.part_size.unwrap_or(self.config.part_size);
        validate_part_size(part_size)?;
        if !data.is_empty() && data.len() >= threshold {
            let mut writer = self.writer_inner(&bucket, key, opts.clone());
            writer.write(data, cancel)?;
            return writer.end(cancel);
        }
        self.put_single(&bucket, key, data, opts, cancel)
    }

    fn put_single(
        &self,
        bucket: &str,
        key: &str,
        data: &[u8],
        opts: &PutOptions,
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<PutResult> {
        // Centralized bucket/key policy on EVERY path, including the
        // Rust writer's single-PUT finish which bypasses `put_bytes`.
        let bucket = self.bucket_or(Some(bucket))?;
        validate_key(key)?;
        let target = self.target(&bucket, Some(key));
        let mut headers = self.put_headers(opts, data.len())?;
        let mut checksum_sent: Option<ChecksumValue> = None;
        if let Some(algo) = self.effective_checksum(opts) {
            let value = algo.compute(data);
            headers.push((algo.header_name().to_owned(), value.clone()));
            checksum_sent = Some(ChecksumValue {
                algorithm: algo.as_str().to_owned(),
                value,
            });
        }
        let resp = self.execute(
            "PUT",
            &target,
            &[],
            &headers,
            Some(data.to_vec()),
            crate::s3::xml::MAX_XML_BYTES,
            &bucket,
            Some(key),
            cancel,
            false,
        )?;
        Ok(PutResult {
            key: key.to_owned(),
            bucket: bucket.clone(),
            etag: resp.header("etag").unwrap_or_default().to_owned(),
            size: data.len() as u64,
            version_id: resp.header("x-amz-version-id").map(ToOwned::to_owned),
            checksum: checksum_sent,
        })
    }

    /// Creates a streaming multipart writer core.
    #[must_use]
    pub fn writer(&self, bucket: Option<&str>, key: &str, opts: PutOptions) -> S3Writer {
        let bucket = bucket
            .or(self.config.bucket.as_deref())
            .unwrap_or_default()
            .to_owned();
        self.writer_inner(&bucket, key, opts)
    }

    fn writer_inner(&self, bucket: &str, key: &str, opts: PutOptions) -> S3Writer {
        S3Writer {
            client: ClientRef {
                config: self.config.clone(),
            },
            bucket: bucket.to_owned(),
            key: key.to_owned(),
            opts,
            upload_id: None,
            parts: Vec::new(),
            buffer: Vec::new(),
            bytes_written: 0,
            ended: false,
            aborted: false,
        }
    }

    /// `CreateMultipartUpload`.
    ///
    /// # Errors
    ///
    /// Propagates transport/HTTP errors and malformed-XML failures.
    pub fn create_multipart(
        &self,
        bucket: Option<&str>,
        key: &str,
        opts: &PutOptions,
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<String> {
        let bucket = self.bucket_or(bucket)?;
        validate_key(key)?;
        // Initiate on the OBJECT path (`POST /bucket/key?uploads=` in
        // path style, `POST bucket.host/key?uploads=` virtual-hosted);
        // the key is never a query parameter. Write conditions are
        // evaluated atomically at completion, so they are not sent here.
        let target = self.target(&bucket, Some(key));
        let mut headers = self.put_headers(opts, 0)?;
        headers.retain(|(n, _)| {
            !n.eq_ignore_ascii_case("if-match") && !n.eq_ignore_ascii_case("if-none-match")
        });
        let resp = self.execute(
            "POST",
            &target,
            &[("uploads".to_owned(), String::new())],
            &headers,
            Some(Vec::new()),
            crate::s3::xml::MAX_XML_BYTES,
            &bucket,
            Some(key),
            cancel,
            false,
        )?;
        let doc =
            parse_bounded(&resp.body).map_err(|e| e.with_context(Some(&bucket), Some(key)))?;
        if let Some(err) =
            embedded_error(&doc, resp.status, &bucket, key, &self.diagnostic_secrets())
        {
            return Err(err);
        }
        expect_root(&doc, "InitiateMultipartUploadResult", &bucket, Some(key))?;
        doc.child_text("UploadId")
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                S3Error::new(
                    S3ErrorCode::MalformedResponse,
                    "CreateMultipartUpload response missing UploadId",
                )
                .with_context(Some(&bucket), Some(key))
            })
    }

    /// `UploadPart`.
    ///
    /// # Errors
    ///
    /// Propagates transport/HTTP errors.
    #[allow(clippy::too_many_arguments)]
    pub fn upload_part(
        &self,
        bucket: Option<&str>,
        key: &str,
        upload_id: &str,
        part_number: u32,
        data: &[u8],
        checksum: Option<ChecksumAlgorithm>,
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<String> {
        self.upload_part_payer(
            bucket,
            key,
            upload_id,
            part_number,
            data,
            checksum,
            false,
            cancel,
        )
    }

    /// `UploadPart` with an explicit requester-pays marker.
    ///
    /// # Errors
    ///
    /// `VAEL_S3_LIMIT` when `part_number` exceeds `10000` or the payload
    /// exceeds the maximum part size; `VAEL_S3_INVALID_OPTION` for a
    /// zero part number or empty upload id. Bounds are enforced before
    /// any allocation or send.
    #[allow(clippy::too_many_arguments)]
    pub fn upload_part_payer(
        &self,
        bucket: Option<&str>,
        key: &str,
        upload_id: &str,
        part_number: u32,
        data: &[u8],
        checksum: Option<ChecksumAlgorithm>,
        request_payer: bool,
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<String> {
        let bucket = self.bucket_or(bucket)?;
        validate_key(key)?;
        if upload_id.is_empty() {
            return Err(invalid("upload_id must not be empty"));
        }
        if part_number == 0 {
            return Err(invalid("part_number must be >= 1"));
        }
        if part_number as usize > MAX_PART_COUNT {
            return Err(S3Error::new(
                S3ErrorCode::Limit,
                format!("part_number exceeds maximum {MAX_PART_COUNT}"),
            ));
        }
        if data.len() > MAX_PART_SIZE_BYTES {
            return Err(S3Error::new(
                S3ErrorCode::Limit,
                format!("part payload exceeds maximum part size {MAX_PART_SIZE_BYTES} bytes"),
            ));
        }
        let target = self.target(&bucket, Some(key));
        let mut headers: Vec<(String, String)> = Vec::new();
        headers.extend(Self::payer_header(request_payer, self.config.request_payer));
        if let Some(algo) = checksum.or_else(|| {
            if self.config.checksum_policy == ChecksumPolicy::Always {
                self.config.checksum_algorithm
            } else {
                None
            }
        }) {
            headers.push((algo.header_name().to_owned(), algo.compute(data)));
        }
        let resp = self.execute(
            "PUT",
            &target,
            &[
                ("partNumber".to_owned(), part_number.to_string()),
                ("uploadId".to_owned(), upload_id.to_owned()),
            ],
            &headers,
            Some(data.to_vec()),
            crate::s3::xml::MAX_XML_BYTES,
            &bucket,
            Some(key),
            cancel,
            true,
        )?;
        Ok(resp.header("etag").unwrap_or_default().to_owned())
    }

    /// `CompleteMultipartUpload`.
    ///
    /// # Errors
    ///
    /// Propagates transport/HTTP errors, embedded `<Error>` documents, and
    /// malformed XML.
    pub fn complete_multipart(
        &self,
        bucket: Option<&str>,
        key: &str,
        upload_id: &str,
        parts: &[WrittenPart],
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<PutResult> {
        self.complete_multipart_opts(
            bucket,
            key,
            upload_id,
            parts,
            &PutOptions::default(),
            cancel,
        )
    }

    /// `CompleteMultipartUpload` with write preconditions from `opts`
    /// forwarded as `If-Match` / `If-None-Match` headers so a conditional
    /// multipart write cannot silently overwrite an existing object.
    ///
    /// # Errors
    ///
    /// Propagates transport/HTTP errors, HTTP-200 embedded `<Error>`
    /// documents (root element), and malformed XML / missing `<ETag>`.
    #[allow(clippy::too_many_arguments)]
    pub fn complete_multipart_opts(
        &self,
        bucket: Option<&str>,
        key: &str,
        upload_id: &str,
        parts: &[WrittenPart],
        opts: &PutOptions,
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<PutResult> {
        let bucket = self.bucket_or(bucket)?;
        validate_key(key)?;
        if upload_id.is_empty() {
            return Err(invalid("upload_id must not be empty"));
        }
        if parts.is_empty() {
            return Err(invalid("at least one part is required to complete"));
        }
        if parts.len() > MAX_PART_COUNT {
            return Err(S3Error::new(
                S3ErrorCode::Limit,
                format!("part count exceeds {MAX_PART_COUNT}"),
            ));
        }
        let mut body = String::from("<CompleteMultipartUpload>");
        let mut sorted: Vec<&WrittenPart> = parts.iter().collect();
        sorted.sort_by_key(|p| p.part_number);
        for part in sorted {
            body.push_str(&format!(
                "<Part><PartNumber>{}</PartNumber><ETag>{}</ETag></Part>",
                part.part_number,
                escape_text(&part.etag)
            ));
        }
        body.push_str("</CompleteMultipartUpload>");
        let target = self.target(&bucket, Some(key));
        let mut headers: Vec<(String, String)> =
            vec![("content-type".to_owned(), "application/xml".to_owned())];
        if let Some(v) = &opts.if_match {
            validate_header_value(v)?;
            headers.push(("if-match".to_owned(), v.clone()));
        }
        if let Some(v) = &opts.if_none_match {
            validate_header_value(v)?;
            headers.push(("if-none-match".to_owned(), v.clone()));
        }
        headers.extend(Self::payer_header(
            opts.request_payer,
            self.config.request_payer,
        ));
        let resp = self.execute(
            "POST",
            &target,
            &[("uploadId".to_owned(), upload_id.to_owned())],
            &headers,
            Some(body.into_bytes()),
            crate::s3::xml::MAX_XML_BYTES,
            &bucket,
            Some(key),
            cancel,
            false,
        )?;
        if resp.body.is_empty() {
            let etag = resp.header("etag").unwrap_or_default().to_owned();
            if etag.is_empty() {
                return Err(S3Error::new(
                    S3ErrorCode::MalformedResponse,
                    "CompleteMultipartUpload returned an empty body without an ETag",
                )
                .with_context(Some(&bucket), Some(key)));
            }
            return Ok(PutResult {
                key: key.to_owned(),
                bucket: bucket.clone(),
                etag,
                size: 0,
                version_id: resp.header("x-amz-version-id").map(ToOwned::to_owned),
                checksum: None,
            });
        }
        let doc = parse_bounded(&resp.body)?;
        if let Some(err) =
            embedded_error(&doc, resp.status, &bucket, key, &self.diagnostic_secrets())
        {
            return Err(err);
        }
        expect_root(&doc, "CompleteMultipartUploadResult", &bucket, Some(key))?;
        let etag = doc
            .child_text("ETag")
            .filter(|v| !v.is_empty())
            .or_else(|| {
                let h = resp.header("etag").unwrap_or_default();
                if h.is_empty() {
                    None
                } else {
                    Some(h.to_owned())
                }
            })
            .ok_or_else(|| {
                S3Error::new(
                    S3ErrorCode::MalformedResponse,
                    "CompleteMultipartUpload response missing required <ETag>",
                )
                .with_context(Some(&bucket), Some(key))
            })?;
        Ok(PutResult {
            key: key.to_owned(),
            bucket,
            etag,
            size: 0,
            version_id: doc
                .child_text("VersionId")
                .or_else(|| resp.header("x-amz-version-id").map(ToOwned::to_owned)),
            checksum: None,
        })
    }

    /// `AbortMultipartUpload` (best-effort cleanup primitive).
    ///
    /// # Errors
    ///
    /// Propagates transport/HTTP errors.
    pub fn abort_multipart(
        &self,
        bucket: Option<&str>,
        key: &str,
        upload_id: &str,
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<()> {
        self.abort_multipart_payer(bucket, key, upload_id, false, cancel)
    }

    /// `AbortMultipartUpload` with an explicit requester-pays marker.
    ///
    /// # Errors
    ///
    /// Propagates transport/HTTP errors.
    pub fn abort_multipart_payer(
        &self,
        bucket: Option<&str>,
        key: &str,
        upload_id: &str,
        request_payer: bool,
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<()> {
        let bucket = self.bucket_or(bucket)?;
        validate_key(key)?;
        if upload_id.is_empty() {
            return Err(invalid("upload_id must not be empty"));
        }
        let target = self.target(&bucket, Some(key));
        let headers = Self::payer_header(request_payer, self.config.request_payer);
        let _ = self.execute(
            "DELETE",
            &target,
            &[("uploadId".to_owned(), upload_id.to_owned())],
            &headers,
            None,
            crate::s3::xml::MAX_XML_BYTES,
            &bucket,
            Some(key),
            cancel,
            true,
        )?;
        Ok(())
    }

    /// Best-effort abort cleanup under a short independent deadline
    /// (10s, no retries), ignoring the caller's cancellation token and
    /// normal request timeout/retry policy.
    ///
    /// # Errors
    ///
    /// Propagates transport/HTTP errors from the cleanup attempt.
    pub fn abort_multipart_cleanup(
        &self,
        bucket: Option<&str>,
        key: &str,
        upload_id: &str,
        request_payer: bool,
    ) -> S3Result<()> {
        let mut config = self.config.clone();
        config.timeout = Duration::from_secs(10);
        config.retry = 0;
        let client = S3Client::new(config)?;
        client.abort_multipart_payer(bucket, key, upload_id, request_payer, None)
    }

    /// `DeleteObject`.
    ///
    /// # Errors
    ///
    /// Propagates transport/HTTP errors (service `404` is treated as success
    /// because S3 delete is idempotent).
    pub fn delete_object(
        &self,
        bucket: Option<&str>,
        key: &str,
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<()> {
        self.delete_object_versioned(bucket, key, None, false, cancel)
    }

    /// `DeleteObject` for a specific `versionId` (never a delete marker
    /// on the current version) and/or requester-pays.
    ///
    /// # Errors
    ///
    /// Propagates transport/HTTP errors (service `404` is success:
    /// delete is idempotent). Control characters in `version_id` are
    /// rejected as `VAEL_S3_INVALID_OPTION`.
    pub fn delete_object_versioned(
        &self,
        bucket: Option<&str>,
        key: &str,
        version_id: Option<&str>,
        request_payer: bool,
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<()> {
        let bucket = self.bucket_or(bucket)?;
        validate_key(key)?;
        let mut query: Vec<(String, String)> = Vec::new();
        if let Some(v) = version_id {
            validate_version_id(v)?;
            query.push(("versionId".to_owned(), v.to_owned()));
        }
        let headers = Self::payer_header(request_payer, self.config.request_payer);
        let target = self.target(&bucket, Some(key));
        match self.execute(
            "DELETE",
            &target,
            &query,
            &headers,
            None,
            crate::s3::xml::MAX_XML_BYTES,
            &bucket,
            Some(key),
            cancel,
            true,
        ) {
            Ok(_) => Ok(()),
            Err(e) if e.code == S3ErrorCode::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// `DeleteObjects` (batched) or sequential single deletes.
    ///
    /// # Errors
    ///
    /// Fails up-front for an empty key list or more than `1000` keys in
    /// batched mode; per-key service errors are returned in-band.
    pub fn delete_many(
        &self,
        bucket: Option<&str>,
        keys: &[String],
        quiet: bool,
        sequential_fallback: bool,
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<DeleteManyResult> {
        let entries: Vec<DeleteObjectEntry> = keys
            .iter()
            .map(|k| DeleteObjectEntry {
                key: k.clone(),
                version_id: None,
            })
            .collect();
        self.delete_many_entries(bucket, &entries, quiet, sequential_fallback, cancel)
    }

    /// `DeleteObjects` (batched XML with `<VersionId>` per entry) or
    /// sequential single deletes (each with its own `versionId` query
    /// parameter) when `sequential_fallback` is set.
    ///
    /// # Errors
    ///
    /// Fails up-front for an empty entry list or more than `1000`
    /// entries in batched mode; per-key service errors are in-band.
    /// Control characters in any `versionId` are rejected up-front.
    #[allow(clippy::too_many_arguments)]
    pub fn delete_many_entries(
        &self,
        bucket: Option<&str>,
        entries: &[DeleteObjectEntry],
        quiet: bool,
        sequential_fallback: bool,
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<DeleteManyResult> {
        self.delete_many_entries_payer(bucket, entries, quiet, sequential_fallback, false, cancel)
    }

    /// [`Self::delete_many_entries`] with an explicit requester-pays marker.
    ///
    /// # Errors
    ///
    /// Fails up-front for an empty entry list or more than `1000`
    /// entries in batched mode; per-key service errors are in-band.
    #[allow(clippy::too_many_arguments)]
    pub fn delete_many_entries_payer(
        &self,
        bucket: Option<&str>,
        entries: &[DeleteObjectEntry],
        quiet: bool,
        sequential_fallback: bool,
        request_payer: bool,
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<DeleteManyResult> {
        let bucket = self.bucket_or(bucket)?;
        if entries.is_empty() {
            return Err(invalid("keys must not be empty for delete_many"));
        }
        for entry in entries {
            validate_key(&entry.key)?;
            if let Some(v) = &entry.version_id {
                validate_version_id(v)?;
            }
        }
        if sequential_fallback {
            let mut out = DeleteManyResult::default();
            for entry in entries {
                match self.delete_object_versioned(
                    Some(&bucket),
                    &entry.key,
                    entry.version_id.as_deref(),
                    request_payer,
                    cancel,
                ) {
                    Ok(()) => out.deleted.push(DeletedEntry {
                        key: entry.key.clone(),
                        version_id: entry.version_id.clone(),
                        delete_marker: None,
                    }),
                    Err(e) => out.errors.push(DeleteErrorEntry {
                        key: entry.key.clone(),
                        code: e.code.as_str().to_owned(),
                        message: e.message.into_string(),
                    }),
                }
            }
            return Ok(out);
        }
        if entries.len() > 1000 {
            return Err(S3Error::new(
                S3ErrorCode::Limit,
                "DeleteObjects accepts at most 1000 keys per request",
            ));
        }
        let mut body = String::from("<Delete>");
        if quiet {
            body.push_str("<Quiet>true</Quiet>");
        }
        for entry in entries {
            body.push_str(&format!("<Object><Key>{}</Key>", escape_text(&entry.key)));
            if let Some(v) = &entry.version_id {
                body.push_str(&format!("<VersionId>{}</VersionId>", escape_text(v)));
            }
            body.push_str("</Object>");
        }
        body.push_str("</Delete>");
        let body_bytes = body.into_bytes();
        let target = self.target(&bucket, None);
        let mut headers = vec![
            ("content-type".to_owned(), "application/xml".to_owned()),
            ("content-md5".to_owned(), md5_base64(&body_bytes)),
        ];
        headers.extend(Self::payer_header(request_payer, self.config.request_payer));
        let resp = self.execute(
            "POST",
            &target,
            &[("delete".to_owned(), String::new())],
            &headers,
            Some(body_bytes),
            crate::s3::xml::MAX_XML_BYTES,
            &bucket,
            None,
            cancel,
            false,
        )?;
        if resp.body.is_empty() {
            return Err(S3Error::new(
                S3ErrorCode::MalformedResponse,
                "DeleteObjects returned an empty body without a <DeleteResult>",
            )
            .with_context(Some(&bucket), None));
        }
        let doc = parse_bounded(&resp.body).map_err(|e| e.with_context(Some(&bucket), None))?;
        if let Some(err) = embedded_error(
            &doc,
            resp.status,
            &bucket,
            entries.first().map(|e| e.key.as_str()).unwrap_or(""),
            &self.diagnostic_secrets(),
        ) {
            return Err(err);
        }
        expect_root(&doc, "DeleteResult", &bucket, None)?;
        let secrets = self.diagnostic_secrets();
        let mut out = DeleteManyResult::default();
        for deleted in doc.children_named("Deleted") {
            out.deleted.push(DeletedEntry {
                key: deleted.child_text("Key").unwrap_or_default(),
                version_id: deleted.child_text("VersionId"),
                delete_marker: deleted
                    .child_text("DeleteMarker")
                    .map(|v| v.trim().eq_ignore_ascii_case("true")),
            });
        }
        for err in doc.children_named("Error") {
            out.errors.push(DeleteErrorEntry {
                key: err.child_text("Key").unwrap_or_default(),
                code: scrub_diagnostic(&err.child_text("Code").unwrap_or_default(), &secrets),
                message: scrub_diagnostic(&err.child_text("Message").unwrap_or_default(), &secrets),
            });
        }
        Ok(out)
    }

    /// `ListObjectsV2` one page.
    ///
    /// # Errors
    ///
    /// Propagates transport/HTTP errors and malformed XML.
    #[allow(clippy::too_many_arguments)]
    pub fn list(
        &self,
        bucket: Option<&str>,
        prefix: Option<&str>,
        delimiter: Option<&str>,
        start_after: Option<&str>,
        continuation_token: Option<&str>,
        max_keys: Option<u32>,
        fetch_owner: bool,
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<ListResult> {
        self.list_payer(
            bucket,
            prefix,
            delimiter,
            start_after,
            continuation_token,
            max_keys,
            fetch_owner,
            false,
            cancel,
        )
    }

    /// `ListObjectsV2` one page with an explicit requester-pays marker.
    ///
    /// # Errors
    ///
    /// Propagates transport/HTTP errors and malformed XML.
    #[allow(clippy::too_many_arguments)]
    pub fn list_payer(
        &self,
        bucket: Option<&str>,
        prefix: Option<&str>,
        delimiter: Option<&str>,
        start_after: Option<&str>,
        continuation_token: Option<&str>,
        max_keys: Option<u32>,
        fetch_owner: bool,
        request_payer: bool,
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<ListResult> {
        let bucket = self.bucket_or(bucket)?;
        let max_keys = max_keys.unwrap_or(DEFAULT_MAX_KEYS).clamp(1, 1000);
        let mut query: Vec<(String, String)> = vec![("list-type".to_owned(), "2".to_owned())];
        if let Some(p) = prefix {
            query.push(("prefix".to_owned(), p.to_owned()));
        }
        if let Some(d) = delimiter {
            query.push(("delimiter".to_owned(), d.to_owned()));
        }
        if let Some(s) = start_after {
            query.push(("start-after".to_owned(), s.to_owned()));
        }
        if let Some(t) = continuation_token {
            query.push(("continuation-token".to_owned(), t.to_owned()));
        }
        query.push(("max-keys".to_owned(), max_keys.to_string()));
        if fetch_owner {
            query.push(("fetch-owner".to_owned(), "true".to_owned()));
        }
        let target = self.target(&bucket, None);
        let headers = Self::payer_header(request_payer, self.config.request_payer);
        let resp = self.execute(
            "GET",
            &target,
            &query,
            &headers,
            None,
            crate::s3::xml::MAX_XML_BYTES,
            &bucket,
            None,
            cancel,
            true,
        )?;
        let doc = parse_bounded(&resp.body).map_err(|e| e.with_context(Some(&bucket), None))?;
        expect_root(&doc, "ListBucketResult", &bucket, None)?;
        let mut contents: Vec<ObjectSummary> = Vec::new();
        for item in doc.children_named("Contents") {
            let owner = item.child("Owner");
            contents.push(ObjectSummary {
                key: item.child_text("Key").unwrap_or_default(),
                size: item
                    .child_text("Size")
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(0),
                etag: item.child_text("ETag").unwrap_or_default(),
                last_modified_ms: item
                    .child_text("LastModified")
                    .and_then(|v| parse_xml_timestamp_ms(&v))
                    .unwrap_or(0),
                storage_class: item.child_text("StorageClass"),
                owner_id: owner.and_then(|o| o.child_text("ID")),
                owner_display_name: owner.and_then(|o| o.child_text("DisplayName")),
            });
        }
        let common_prefixes: Vec<String> = doc
            .children_named("CommonPrefixes")
            .filter_map(|n| n.child_text("Prefix"))
            .collect();
        Ok(ListResult {
            name: doc.child_text("Name").unwrap_or_else(|| bucket.clone()),
            prefix: doc.child_text("Prefix"),
            delimiter: doc.child_text("Delimiter"),
            max_keys: doc
                .child_text("MaxKeys")
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(max_keys),
            key_count: doc
                .child_text("KeyCount")
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(contents.len() as u32),
            is_truncated: doc
                .child_text("IsTruncated")
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("true")),
            next_continuation_token: doc.child_text("NextContinuationToken"),
            contents,
            common_prefixes,
        })
    }

    /// `CopyObject`.
    ///
    /// # Errors
    ///
    /// Propagates transport/HTTP errors and embedded `<Error>` documents.
    #[allow(clippy::too_many_arguments)]
    pub fn copy_object(
        &self,
        source_bucket: Option<&str>,
        source_key: &str,
        source_version_id: Option<&str>,
        dest_bucket: Option<&str>,
        dest_key: &str,
        opts: &CopyOptions,
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<CopyResult> {
        let source_bucket = self.bucket_or(source_bucket)?;
        let dest_bucket = self.bucket_or(dest_bucket)?;
        validate_key(source_key)?;
        validate_key(dest_key)?;
        let mut copy_source = format!(
            "/{}/{}",
            uri_encode(&source_bucket, true),
            crate::s3::sign::encode_key_path(source_key)
        );
        if let Some(version) = source_version_id {
            copy_source.push_str(&format!("?versionId={}", uri_encode(version, true)));
        }
        let mut headers: Vec<(String, String)> =
            vec![("x-amz-copy-source".to_owned(), copy_source)];
        if let Some(v) = &opts.source_if_match {
            headers.push(("x-amz-copy-source-if-match".to_owned(), v.clone()));
        }
        let replace = opts.metadata_directive.as_deref() == Some("REPLACE")
            || !opts.metadata.is_empty()
            || opts.content_type.is_some();
        if replace {
            headers.push(("x-amz-metadata-directive".to_owned(), "REPLACE".to_owned()));
            if let Some(v) = &opts.content_type {
                headers.push(("content-type".to_owned(), v.clone()));
            }
            for (name, value) in &opts.metadata {
                headers.push((format!("x-amz-meta-{name}"), value.clone()));
            }
        }
        if let Some(v) = &opts.storage_class {
            headers.push(("x-amz-storage-class".to_owned(), v.clone()));
        }
        if let Some(v) = &opts.acl {
            headers.push(("x-amz-acl".to_owned(), v.clone()));
        }
        if let Some(v) = source_version_id {
            validate_version_id(v)?;
        }
        headers.extend(Self::payer_header(
            opts.request_payer,
            self.config.request_payer,
        ));
        let target = self.target(&dest_bucket, Some(dest_key));
        let resp = self.execute(
            "PUT",
            &target,
            &[],
            &headers,
            Some(Vec::new()),
            crate::s3::xml::MAX_XML_BYTES,
            &dest_bucket,
            Some(dest_key),
            cancel,
            false,
        )?;
        if resp.body.is_empty() {
            let etag = resp.header("etag").unwrap_or_default().to_owned();
            if etag.is_empty() {
                return Err(S3Error::new(
                    S3ErrorCode::MalformedResponse,
                    "CopyObject returned an empty body without an ETag",
                )
                .with_context(Some(&dest_bucket), Some(dest_key)));
            }
            return Ok(CopyResult {
                etag,
                last_modified_ms: None,
                version_id: resp.header("x-amz-version-id").map(ToOwned::to_owned),
            });
        }
        let doc = parse_bounded(&resp.body)
            .map_err(|e| e.with_context(Some(&dest_bucket), Some(dest_key)))?;
        if let Some(err) = embedded_error(
            &doc,
            resp.status,
            &dest_bucket,
            dest_key,
            &self.diagnostic_secrets(),
        ) {
            return Err(err);
        }
        expect_root(&doc, "CopyObjectResult", &dest_bucket, Some(dest_key))?;
        let etag = doc
            .child_text("ETag")
            .filter(|v| !v.is_empty())
            .or_else(|| {
                let h = resp.header("etag").unwrap_or_default();
                if h.is_empty() {
                    None
                } else {
                    Some(h.to_owned())
                }
            })
            .ok_or_else(|| {
                S3Error::new(
                    S3ErrorCode::MalformedResponse,
                    "CopyObject response missing required <ETag>",
                )
                .with_context(Some(&dest_bucket), Some(dest_key))
            })?;
        Ok(CopyResult {
            etag,
            last_modified_ms: doc
                .child_text("LastModified")
                .and_then(|v| parse_xml_timestamp_ms(&v)),
            version_id: resp.header("x-amz-version-id").map(ToOwned::to_owned),
        })
    }

    /// Builds a presigned URL (pure local computation, zero network I/O).
    ///
    /// # Errors
    ///
    /// Returns `VAEL_S3_INVALID_OPTION` for anonymous clients, bad methods,
    /// or out-of-range expiry.
    pub fn presign(
        &self,
        bucket: Option<&str>,
        key: &str,
        opts: &PresignOptions,
    ) -> S3Result<String> {
        let bucket = self.bucket_or(bucket)?;
        validate_key(key)?;
        if self.config.anonymous {
            return Err(invalid("presign requires credentials (anonymous client)"));
        }
        let access_key = self
            .config
            .access_key_id
            .as_ref()
            .ok_or_else(|| invalid("access_key_id is required for presign"))?;
        let secret = self
            .config
            .secret_access_key
            .as_ref()
            .ok_or_else(|| invalid("secret_access_key is required for presign"))?;
        let method = if opts.method.is_empty() {
            "GET"
        } else {
            opts.method.as_str()
        };
        if !matches!(method, "GET" | "HEAD" | "PUT" | "DELETE") {
            return Err(invalid("presign method must be GET, HEAD, PUT, or DELETE"));
        }
        let expires = if opts.expires_in == 0 {
            3600
        } else {
            opts.expires_in
        };
        if !(1..=604_800).contains(&expires) {
            return Err(invalid("expiresIn must be between 1 and 604800 seconds"));
        }
        if let Some(v) = &opts.content_type {
            validate_header_value(v)?;
        }
        if let Some(v) = &opts.acl {
            validate_header_value(v)?;
        }
        for v in [
            &opts.response_content_disposition,
            &opts.response_content_type,
        ]
        .into_iter()
        .flatten()
        {
            validate_header_value(v)?;
        }
        if let Some(v) = &opts.version_id {
            validate_version_id(v)?;
        }
        {
            let mut seen_query: Vec<String> = Vec::new();
            for (name, value) in &opts.query {
                validate_header_name(name)?;
                validate_header_value(value)?;
                let lowered = name.to_ascii_lowercase();
                if lowered.starts_with("x-amz-") {
                    return Err(invalid(
                        "presign query must not contain reserved X-Amz-* parameters",
                    ));
                }
                if seen_query.contains(&lowered) {
                    return Err(invalid("presign query contains a duplicate parameter name"));
                }
                seen_query.push(lowered);
            }
        }
        let parts = now_parts();
        let date_stamp = format_date_stamp(&parts);
        let amz_date = format_amz_date(&parts);
        let target = self.target(&bucket, Some(key));
        let mut sign_headers: Vec<(String, String)> =
            vec![("host".to_owned(), target.authority.clone())];
        if let Some(ct) = &opts.content_type {
            sign_headers.push(("content-type".to_owned(), ct.clone()));
        }
        if let Some(acl) = &opts.acl {
            sign_headers.push(("x-amz-acl".to_owned(), acl.clone()));
        }
        sign_headers.sort();
        let signed_headers = sign_headers
            .iter()
            .map(|(n, _)| n.clone())
            .collect::<Vec<_>>()
            .join(";");
        let mut query: Vec<(String, String)> = vec![
            ("X-Amz-Algorithm".to_owned(), "AWS4-HMAC-SHA256".to_owned()),
            (
                "X-Amz-Credential".to_owned(),
                format!(
                    "{}/{date_stamp}/{}/s3/aws4_request",
                    access_key.as_str(),
                    target.region
                ),
            ),
            ("X-Amz-Date".to_owned(), amz_date.clone()),
            ("X-Amz-Expires".to_owned(), expires.to_string()),
            ("X-Amz-SignedHeaders".to_owned(), signed_headers.clone()),
        ];
        if let Some(token) = &self.config.session_token {
            query.push(("X-Amz-Security-Token".to_owned(), token.to_string()));
        }
        if let Some(v) = &opts.response_content_type {
            query.push(("response-content-type".to_owned(), v.clone()));
        }
        if let Some(v) = &opts.response_content_disposition {
            query.push(("response-content-disposition".to_owned(), v.clone()));
        }
        if let Some(v) = &opts.version_id {
            query.push(("versionId".to_owned(), v.clone()));
        }
        for (k, v) in &opts.query {
            query.push((k.clone(), v.clone()));
        }
        let (signature, _) = sigv4_signature(
            secret,
            access_key,
            &target.region,
            "s3",
            method,
            &target.canonical_uri,
            &query,
            &sign_headers,
            "UNSIGNED-PAYLOAD",
            &parts,
        );
        let _ = amz_date;
        Ok(format!(
            "{}?{}&X-Amz-Signature={}",
            target.url,
            canonical_query(&query),
            signature
        ))
    }
}

/// Result of [`S3Client::get_bytes`].
#[derive(Clone, Debug)]
pub struct GetBytesResult {
    /// Object bytes (bounded).
    pub bytes: Vec<u8>,
    /// `ETag` header.
    pub etag: String,
    /// `Content-Type` header.
    pub content_type: String,
    /// Byte count.
    pub size: u64,
    /// Last-modified epoch milliseconds, when reported.
    pub last_modified_ms: Option<i64>,
    /// `x-amz-version-id`, when reported.
    pub version_id: Option<String>,
}

/// Maximum bytes allocated by one native [`S3GetStream::read_chunk`].
pub const MAX_STREAM_READ_BYTES: usize = 4 * 1024 * 1024;

/// A live S3 object download: one bounded socket read per
/// [`Self::read_chunk`], closable immediately on cancel.
pub struct S3GetStream {
    reader: std::sync::Mutex<Option<Box<dyn Read + Send>>>,
    cancel: FetchCancelToken,
    /// `ETag` response header.
    pub etag: String,
    /// `Content-Type` response header.
    pub content_type: String,
    /// `x-amz-version-id`, when reported.
    pub version_id: Option<String>,
}

impl S3GetStream {
    /// Reads at most `max_bytes` (one bounded socket read).
    ///
    /// # Errors
    ///
    /// Returns `VAEL_S3_ABORTED` when the stream's cancellation token
    /// was cancelled, `VAEL_S3_NETWORK` on transport failure, and
    /// `VAEL_S3_CLOSED` after [`Self::close`]. An empty vec means EOF.
    pub fn read_chunk(&self, max_bytes: usize) -> S3Result<Vec<u8>> {
        // Cap the native allocation regardless of the requested size.
        let max_bytes = max_bytes.clamp(1, MAX_STREAM_READ_BYTES);
        check_cancelled(Some(&self.cancel))?;
        let mut guard = self
            .reader
            .lock()
            .map_err(|_| S3Error::new(S3ErrorCode::Network, "stream lock poisoned"))?;
        let Some(reader) = guard.as_mut() else {
            return Err(S3Error::new(S3ErrorCode::Closed, "stream is closed"));
        };
        let mut buf = vec![0u8; max_bytes];
        let n = loop {
            match reader.read(&mut buf) {
                Ok(n) => break n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                    check_cancelled(Some(&self.cancel))?;
                    continue;
                }
                Err(_) => {
                    if self.cancel.is_cancelled() {
                        return Err(S3Error::new(
                            S3ErrorCode::Aborted,
                            "operation cancelled via AbortSignal",
                        ));
                    }
                    return Err(S3Error::new(
                        S3ErrorCode::Network,
                        "failed while reading response body",
                    ));
                }
            }
        };
        check_cancelled(Some(&self.cancel))?;
        buf.truncate(n);
        Ok(buf)
    }

    /// Cancels the paired token (shutting the socket down so any
    /// blocked read wakes at once) and drops the native reader.
    /// Non-blocking: never waits on the read mutex — if a read is in
    /// flight the reader is dropped when that read unwinds. Idempotent.
    pub fn close(&self) {
        self.cancel.cancel();
        if let Ok(mut guard) = self.reader.try_lock() {
            *guard = None;
        }
    }

    /// Triggers the paired cancellation token without touching the
    /// reader lock (host `stream_close` path).
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Whether this stream was cancelled via its token or [`Self::close`].
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// The cancellation token driving this stream (host abort wiring).
    #[must_use]
    pub fn cancel_token(&self) -> &FetchCancelToken {
        &self.cancel
    }
}

#[derive(Clone)]
struct ClientRef {
    config: S3Config,
}

/// Stateful streaming multipart writer core (bounded buffering: at most one
/// part plus the caller's current chunk is held).
pub struct S3Writer {
    client: ClientRef,
    bucket: String,
    key: String,
    opts: PutOptions,
    upload_id: Option<String>,
    parts: Vec<WrittenPart>,
    buffer: Vec<u8>,
    bytes_written: u64,
    ended: bool,
    aborted: bool,
}

impl S3Writer {
    fn client(&self) -> S3Result<S3Client> {
        S3Client::new(self.client.config.clone())
    }

    /// Object key.
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Bucket.
    #[must_use]
    pub fn bucket(&self) -> &str {
        &self.bucket
    }

    /// Total bytes accepted via [`Self::write`].
    #[must_use]
    pub const fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    /// Parts uploaded so far.
    #[must_use]
    pub const fn parts_uploaded(&self) -> usize {
        self.parts.len()
    }

    fn part_size(&self) -> usize {
        self.opts.part_size.unwrap_or(self.client.config.part_size)
    }

    fn upload_part_data(
        &mut self,
        data: Vec<u8>,
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<()> {
        let client = self.client()?;
        if self.upload_id.is_none() {
            let client_check = self.client()?;
            let _ = client_check.bucket_or(Some(&self.bucket))?;
            validate_key(&self.key)?;
            let upload_id =
                client.create_multipart(Some(&self.bucket), &self.key, &self.opts, cancel)?;
            self.upload_id = Some(upload_id);
        }
        if self.parts.len() >= MAX_PART_COUNT {
            return Err(S3Error::new(
                S3ErrorCode::Limit,
                format!("part count exceeds {MAX_PART_COUNT}"),
            ));
        }
        let part_number = self.parts.len() as u32 + 1;
        let checksum = self
            .client
            .config
            .checksum_algorithm
            .filter(|_| self.client.config.checksum_policy == ChecksumPolicy::Always);
        let etag = client.upload_part_payer(
            Some(&self.bucket),
            &self.key,
            self.upload_id.as_deref().expect("upload id"),
            part_number,
            &data,
            checksum,
            self.opts.request_payer,
            cancel,
        )?;
        self.parts.push(WrittenPart { part_number, etag });
        Ok(())
    }

    fn upload_buffered(&mut self, cancel: Option<&FetchCancelToken>) -> S3Result<()> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        let data = std::mem::take(&mut self.buffer);
        self.upload_part_data(data, cancel)
    }

    /// Buffers `chunk`, uploading full parts as they fill.
    ///
    /// # Errors
    ///
    /// Propagates transport/multipart errors; on failure the caller should
    /// invoke [`Self::abort`] (which the JS facade does automatically).
    pub fn write(&mut self, chunk: &[u8], cancel: Option<&FetchCancelToken>) -> S3Result<()> {
        if self.ended || self.aborted {
            return Err(S3Error::new(S3ErrorCode::Closed, "writer is closed"));
        }
        check_cancelled(cancel)?;
        let part_size = self.part_size();
        validate_part_size(part_size)?;
        self.bytes_written = self.bytes_written.saturating_add(chunk.len() as u64);
        self.buffer.extend_from_slice(chunk);
        while self.buffer.len() >= part_size {
            let part_data: Vec<u8> = self.buffer.drain(..part_size).collect();
            if let Err(err) = self.upload_part_data(part_data, cancel) {
                // Best-effort abort cleanup; never mask the original error.
                let _ = self.abort_inner(cancel);
                return Err(err);
            }
        }
        Ok(())
    }

    /// Uploads any buffered bytes as the next part.
    ///
    /// # Errors
    ///
    /// Propagates transport/multipart errors.
    pub fn flush(&mut self, cancel: Option<&FetchCancelToken>) -> S3Result<()> {
        if self.ended || self.aborted {
            return Err(S3Error::new(S3ErrorCode::Closed, "writer is closed"));
        }
        match self.upload_buffered(cancel) {
            Ok(()) => Ok(()),
            Err(err) => {
                let _ = self.abort_inner(cancel);
                Err(err)
            }
        }
    }

    /// Finishes the upload (single `PUT` when nothing was ever multipart,
    /// otherwise `CompleteMultipartUpload`).
    ///
    /// # Errors
    ///
    /// On multipart failure the upload is aborted best-effort first.
    pub fn end(&mut self, cancel: Option<&FetchCancelToken>) -> S3Result<PutResult> {
        if self.ended || self.aborted {
            return Err(S3Error::new(S3ErrorCode::Closed, "writer is closed"));
        }
        let client = self.client()?;
        if self.upload_id.is_none() && self.parts.is_empty() {
            let data = std::mem::take(&mut self.buffer);
            let mut result =
                client.put_single_inner(&self.bucket, &self.key, &data, &self.opts, cancel)?;
            result.size = data.len() as u64;
            self.ended = true;
            return Ok(result);
        }
        let finish = (|| -> S3Result<PutResult> {
            if !self.buffer.is_empty() {
                self.upload_buffered(cancel)?;
            }
            let upload_id = self.upload_id.clone().expect("upload id");
            client.complete_multipart_opts(
                Some(&self.bucket),
                &self.key,
                &upload_id,
                &self.parts,
                &self.opts,
                cancel,
            )
        })();
        match finish {
            Ok(mut result) => {
                result.size = self.bytes_written;
                self.ended = true;
                Ok(result)
            }
            Err(err) => {
                let _ = self.abort_inner(cancel);
                Err(err)
            }
        }
    }

    fn abort_inner(&mut self, cancel: Option<&FetchCancelToken>) -> S3Result<()> {
        if self.aborted {
            return Ok(());
        }
        self.aborted = true;
        let _ = cancel; // cleanup must run even when the caller aborted
        if let Some(upload_id) = self.upload_id.clone() {
            let client = self.client()?;
            client.abort_multipart_cleanup(
                Some(&self.bucket),
                &self.key,
                &upload_id,
                self.opts.request_payer,
            )?;
        }
        Ok(())
    }

    /// Aborts the multipart upload, if one was started.
    ///
    /// # Errors
    ///
    /// Propagates transport errors from the abort request.
    pub fn abort(&mut self, cancel: Option<&FetchCancelToken>) -> S3Result<()> {
        if self.ended {
            return Ok(());
        }
        self.abort_inner(cancel)
    }
}

impl S3Client {
    fn put_single_inner(
        &self,
        bucket: &str,
        key: &str,
        data: &[u8],
        opts: &PutOptions,
        cancel: Option<&FetchCancelToken>,
    ) -> S3Result<PutResult> {
        self.put_single(bucket, key, data, opts, cancel)
    }
}

fn parse_amz_date(value: &str) -> Option<DateTimeParts> {
    // "20060102T150405Z"
    if value.len() != 16 || !value.ends_with('Z') {
        return None;
    }
    let g = |range: std::ops::Range<usize>| value.get(range)?.parse::<i64>().ok();
    Some(DateTimeParts {
        year: g(0..4)?,
        month: g(4..6)? as u32,
        day: g(6..8)? as u32,
        hour: g(9..11)? as u32,
        minute: g(11..13)? as u32,
        second: g(13..15)? as u32,
    })
}

/// Parses ISO-8601 `LastModified` values (`2024-01-02T15:04:05.000Z`) to epoch ms.
#[must_use]
pub fn parse_xml_timestamp_ms(value: &str) -> Option<i64> {
    let text = value.trim();
    // 2024-01-02T15:04:05.000Z / +00:00 suffixes share the first 19 chars.
    if text.len() < 19 {
        return parse_http_date(text).and_then(|s| s.checked_mul(1000));
    }
    let date = text.get(..10)?;
    let time = text.get(11..19)?;
    let mut dparts = date.split('-');
    let year: i64 = dparts.next()?.parse().ok()?;
    let month: u32 = dparts.next()?.parse().ok()?;
    let day: u32 = dparts.next()?.parse().ok()?;
    let mut tparts = time.split(':');
    let hour: i64 = tparts.next()?.parse().ok()?;
    let minute: i64 = tparts.next()?.parse().ok()?;
    let second: i64 = tparts.next()?.parse().ok()?;
    if !(1970..=2100).contains(&year)
        || !(1..=31).contains(&day)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=60).contains(&second)
    {
        return None;
    }
    let days = crate::s3::sign::days_from_civil(year, month, day);
    days.checked_mul(86_400)?
        .checked_add(hour.checked_mul(3600)?)?
        .checked_add(minute.checked_mul(60)?)?
        .checked_add(second)?
        .checked_mul(1000)
}

/// Requires the expected success root element for an operation.
fn expect_root(
    doc: &crate::s3::xml::XmlNode,
    expected: &str,
    bucket: &str,
    key: Option<&str>,
) -> S3Result<()> {
    if doc.name == expected {
        return Ok(());
    }
    Err(S3Error::new(
        S3ErrorCode::MalformedResponse,
        format!(
            "response root <{}> does not match expected <{expected}>",
            doc.name
        ),
    )
    .with_context(Some(bucket), key))
}

/// Detects an S3 embedded error on an HTTP 200 response. The error
/// document uses `<Error>` as the *root* element for `CopyObject` and
/// `CompleteMultipartUpload`; a child `<Error>` is also accepted.
/// Surfaces `VAEL_S3_SERVICE` with `<Code>`/`<Message>`/`RequestId`.
fn embedded_error(
    doc: &crate::s3::xml::XmlNode,
    status: u16,
    bucket: &str,
    key: &str,
    secrets: &[&str],
) -> Option<S3Error> {
    let err_node = if doc.name == "Error" {
        doc
    } else {
        doc.child("Error")?
    };
    let code = err_node.child_text("Code").unwrap_or_default();
    let message = err_node
        .child_text("Message")
        .unwrap_or_else(|| "service reported an embedded error".to_owned());
    let request_id = err_node
        .child_text("RequestId")
        .or_else(|| doc.child_text("RequestId"));
    let host_id = err_node
        .child_text("HostId")
        .or_else(|| doc.child_text("HostId"));
    Some(S3Error {
        code: S3ErrorCode::Service,
        message: Box::from(scrub_diagnostic(&message, secrets)),
        status: Some(status),
        s3_code: Some(Box::from(scrub_diagnostic(&code, secrets))),
        request_id: request_id.map(|v| Box::from(scrub_diagnostic(&v, secrets))),
        host_id: host_id.map(|v| Box::from(scrub_diagnostic(&v, secrets))),
        bucket: Some(Box::from(bucket)),
        key: Some(Box::from(key)),
        retryable: false,
        retry_after_ms: None,
    })
}

fn read_bounded_cancellable(
    mut reader: impl Read,
    limit: usize,
    cancel: Option<&FetchCancelToken>,
) -> S3Result<Vec<u8>> {
    let mut out: Vec<u8> = Vec::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        check_cancelled(cancel)?;
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if out.len() + n > limit {
                    return Err(S3Error::new(
                        S3ErrorCode::BodyTooLarge,
                        format!("response body exceeds {limit} byte limit"),
                    ));
                }
                out.extend_from_slice(&buf[..n]);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => {
                if cancel.is_some_and(FetchCancelToken::is_cancelled) {
                    return Err(S3Error::new(
                        S3ErrorCode::Aborted,
                        "operation cancelled via AbortSignal",
                    ));
                }
                return Err(S3Error::new(
                    S3ErrorCode::Network,
                    "failed while reading response body",
                ));
            }
        }
    }
    Ok(out)
}

fn map_ureq_error(err: ureq::Error) -> S3Error {
    match err {
        ureq::Error::Timeout(_) => S3Error::new(S3ErrorCode::Timeout, "request timed out"),
        ureq::Error::HostNotFound => S3Error::new(S3ErrorCode::DnsTimeout, "DNS resolution failed"),
        ureq::Error::Io(io_err) => match io_err.kind() {
            io::ErrorKind::PermissionDenied => S3Error::new(
                S3ErrorCode::SsrfBlocked,
                "connection blocked by SSRF policy",
            ),
            io::ErrorKind::TimedOut => S3Error::new(S3ErrorCode::Timeout, "request timed out"),
            _ => S3Error::new(S3ErrorCode::Network, "network I/O error"),
        },
        ureq::Error::BadUri(_) => invalid("request URI is invalid"),
        ureq::Error::Http(_) => S3Error::new(S3ErrorCode::Network, "HTTP transport error"),
        ureq::Error::Tls(_) => S3Error::new(S3ErrorCode::Network, "TLS transport error"),
        ureq::Error::Protocol(_) | ureq::Error::Other(_) => {
            S3Error::new(S3ErrorCode::Network, "network transport error")
        }
        _ => S3Error::new(S3ErrorCode::Network, "network transport error"),
    }
}

// ---------------------------------------------------------------------------
// JSON dispatch used by both runtime adapters (V8 ops + QuickJS host fns).
// The JS facade validates user options strictly before serializing; this
// layer re-validates ranges and never echoes credential material.
// ---------------------------------------------------------------------------

fn get_str<'a>(obj: &'a Value, key: &str) -> Option<&'a str> {
    obj.get(key).and_then(Value::as_str)
}

fn get_bool(obj: &Value, key: &str, default: bool) -> bool {
    obj.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn get_u64(obj: &Value, key: &str) -> Option<u64> {
    obj.get(key).and_then(Value::as_u64)
}

fn metadata_pairs(obj: &Value) -> Vec<(String, String)> {
    obj.get("metadata")
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_owned())))
                .collect()
        })
        .unwrap_or_default()
}

fn put_options_from(args: &Value) -> PutOptions {
    PutOptions {
        content_type: get_str(args, "type").map(ToOwned::to_owned),
        content_disposition: get_str(args, "contentDisposition").map(ToOwned::to_owned),
        content_encoding: get_str(args, "contentEncoding").map(ToOwned::to_owned),
        cache_control: get_str(args, "cacheControl").map(ToOwned::to_owned),
        acl: get_str(args, "acl").map(ToOwned::to_owned),
        storage_class: get_str(args, "storageClass").map(ToOwned::to_owned),
        metadata: metadata_pairs(args),
        if_match: get_str(args, "ifMatch").map(ToOwned::to_owned),
        if_none_match: get_str(args, "ifNoneMatch").map(ToOwned::to_owned),
        part_size: get_u64(args, "partSize").and_then(|v| usize::try_from(v).ok()),
        multipart_threshold: get_u64(args, "multipartThreshold")
            .and_then(|v| usize::try_from(v).ok()),
        checksum_algorithm: get_str(args, "checksumAlgorithm").and_then(ChecksumAlgorithm::parse),
        request_payer: get_str(args, "requestPayer") == Some("requester"),
    }
}

/// Builds [`GetOptions`] from facade args (version + read preconditions).
fn get_options_from(args: &Value) -> GetOptions {
    GetOptions {
        version_id: get_str(args, "versionId").map(ToOwned::to_owned),
        if_match: get_str(args, "ifMatch").map(ToOwned::to_owned),
        if_none_match: get_str(args, "ifNoneMatch").map(ToOwned::to_owned),
        if_modified_since: get_str(args, "ifModifiedSince").map(ToOwned::to_owned),
        if_unmodified_since: get_str(args, "ifUnmodifiedSince").map(ToOwned::to_owned),
        request_payer: get_str(args, "requestPayer") == Some("requester"),
    }
}

/// Builds a validated client from the facade's camelCase config JSON.
///
/// # Errors
///
/// Propagates validation failures as `VAEL_S3_INVALID_OPTION` etc.
#[allow(clippy::field_reassign_with_default)]
pub fn client_from_json(config: &Value) -> S3Result<S3Client> {
    let mut cfg = S3Config::default();
    cfg.bucket = get_str(config, "bucket").map(ToOwned::to_owned);
    cfg.endpoint = get_str(config, "endpoint").map(ToOwned::to_owned);
    cfg.region = get_str(config, "region").map(ToOwned::to_owned);
    cfg.access_key_id = get_str(config, "accessKeyId").map(|s| Zeroizing::new(s.to_owned()));
    cfg.secret_access_key =
        get_str(config, "secretAccessKey").map(|s| Zeroizing::new(s.to_owned()));
    cfg.session_token = get_str(config, "sessionToken").map(|s| Zeroizing::new(s.to_owned()));
    cfg.anonymous = get_bool(config, "anonymous", false);
    if let Some(style) = get_str(config, "addressingStyle") {
        cfg.addressing_style = AddressingStyle::parse(style)
            .ok_or_else(|| invalid("addressingStyle must be auto, path, or virtual-hosted"))?;
    }
    if let Some(forced) = config.get("forcePathStyle").and_then(Value::as_bool) {
        cfg.force_path_style = Some(forced);
    }
    if let Some(policy) = get_str(config, "checksumPolicy") {
        cfg.checksum_policy = match policy {
            "when-required" => ChecksumPolicy::WhenRequired,
            "always" => ChecksumPolicy::Always,
            _ => return Err(invalid("checksumPolicy must be when-required or always")),
        };
    }
    if let Some(algo) = get_str(config, "checksumAlgorithm") {
        cfg.checksum_algorithm = Some(
            ChecksumAlgorithm::parse(algo)
                .ok_or_else(|| invalid("checksumAlgorithm must be crc32, crc32c, or sha256"))?,
        );
    }
    if let Some(v) = config.get("unsignedPayload").and_then(Value::as_bool) {
        cfg.unsigned_payload = Some(v);
    }
    cfg.allow_insecure_http = get_bool(config, "allowInsecureHttp", false);
    cfg.allow_private_ips = get_bool(config, "allowPrivateIps", false);
    cfg.request_payer = get_str(config, "requestPayer") == Some("requester")
        || get_bool(config, "requestPayer", false);
    if let Some(ms) = get_u64(config, "connectTimeoutMs") {
        cfg.connect_timeout = Some(Duration::from_millis(ms));
    }
    if let Some(ms) = get_u64(config, "timeoutMs") {
        cfg.timeout = Duration::from_millis(ms);
    }
    if let Some(v) = get_u64(config, "maxReadBytes") {
        cfg.max_read_bytes = usize::try_from(v).unwrap_or(usize::MAX);
    }
    if let Some(v) = get_u64(config, "partSize") {
        cfg.part_size = usize::try_from(v).unwrap_or(usize::MAX);
    }
    if let Some(v) = get_u64(config, "multipartThreshold") {
        cfg.multipart_threshold = usize::try_from(v).unwrap_or(usize::MAX);
    }
    if let Some(v) = get_u64(config, "queueSize") {
        cfg.queue_size = usize::try_from(v).unwrap_or(usize::MAX);
    }
    if let Some(v) = get_u64(config, "retry") {
        cfg.retry = u32::try_from(v).unwrap_or(u32::MAX);
    }
    S3Client::new(cfg)
}

fn error_json(err: &S3Error) -> Value {
    let mut obj = json!({
        "ok": false,
        "code": err.code.as_str(),
        "message": err.message,
        "retryable": err.retryable,
    });
    if let Some(status) = err.status {
        obj["status"] = json!(status);
    }
    if let Some(code) = &err.s3_code {
        obj["s3Code"] = json!(code);
    }
    if let Some(id) = &err.request_id {
        obj["requestId"] = json!(id);
    }
    if let Some(id) = &err.host_id {
        obj["hostId"] = json!(id);
    }
    if let Some(bucket) = &err.bucket {
        obj["bucket"] = json!(bucket);
    }
    if let Some(key) = &err.key {
        obj["key"] = json!(key);
    }
    if let Some(ms) = err.retry_after_ms {
        obj["retryAfterMs"] = json!(ms);
    }
    obj
}

fn ok_json(value: Value) -> Value {
    json!({ "ok": true, "value": value })
}

/// Opens a live download stream from facade JSON config/args. The
/// returned [`S3GetStream`] is owned by the host's handle registry;
/// `cancel` is the token wired to the caller's `AbortSignal`.
///
/// # Errors
///
/// Propagates validation and transport errors from
/// [`S3Client::open_get_stream`].
pub fn open_stream_from_json(
    config: &Value,
    args: &Value,
    cancel: FetchCancelToken,
) -> S3Result<S3GetStream> {
    let client = client_from_json(config)?;
    let bucket = get_str(args, "bucket").map(ToOwned::to_owned);
    let key = get_str(args, "key")
        .ok_or_else(|| invalid("key is required"))?
        .to_owned();
    let range = match (args.get("rangeStart"), args.get("rangeEnd")) {
        (Some(_), _) => Some((
            get_u64(args, "rangeStart").unwrap_or(0),
            get_u64(args, "rangeEnd"),
        )),
        _ => None,
    };
    client.open_get_stream(
        bucket.as_deref(),
        &key,
        range,
        &get_options_from(args),
        cancel,
    )
}

/// Dispatches one facade operation. `args` carries must-not-leak identifiers
/// only; `dataBase64` carries binary payloads for write/part operations.
///
/// # Errors
///
/// Returns an `{ok:false,...}` outcome object rather than `Err` for all
/// operation failures so adapters can return a uniform JSON string; `Err` is
/// reserved for unserializable internal states (never credentials).
pub fn dispatch_s3_json(op: &str, config: &Value, args: &Value) -> Value {
    dispatch_s3_json_with_cancel(op, config, args, None)
}

/// Like [`dispatch_s3_json`] with a caller cancellation token wired to
/// the JS `AbortSignal`: in-flight body reads and retry loops observe
/// it and surface `VAEL_S3_ABORTED`.
pub fn dispatch_s3_json_with_cancel(
    op: &str,
    config: &Value,
    args: &Value,
    cancel: Option<&FetchCancelToken>,
) -> Value {
    match dispatch_inner(op, config, args, cancel) {
        Ok(value) => ok_json(value),
        Err(err) => error_json(&err),
    }
}

#[allow(clippy::too_many_lines)]
fn dispatch_inner(
    op: &str,
    config: &Value,
    args: &Value,
    cancel: Option<&FetchCancelToken>,
) -> S3Result<Value> {
    let client = client_from_json(config)?;
    let bucket_arg = get_str(args, "bucket").map(ToOwned::to_owned);
    let key_arg = get_str(args, "key").map(ToOwned::to_owned);
    let bucket = bucket_arg.clone().or_else(|| {
        config
            .get("bucket")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
    });
    let bucket_ref = bucket.as_deref();
    let range = match (args.get("rangeStart"), args.get("rangeEnd")) {
        (Some(_), _) => Some((
            get_u64(args, "rangeStart").unwrap_or(0),
            get_u64(args, "rangeEnd"),
        )),
        _ => None,
    };
    match op {
        "stat" => {
            let key = key_arg.ok_or_else(|| invalid("key is required"))?;
            let stat_opts = StatOptions {
                version_id: get_str(args, "versionId").map(ToOwned::to_owned),
                if_match: get_str(args, "ifMatch").map(ToOwned::to_owned),
                if_none_match: get_str(args, "ifNoneMatch").map(ToOwned::to_owned),
                if_modified_since: get_str(args, "ifModifiedSince").map(ToOwned::to_owned),
                if_unmodified_since: get_str(args, "ifUnmodifiedSince").map(ToOwned::to_owned),
                request_payer: get_str(args, "requestPayer") == Some("requester"),
            };
            let stat = client.stat_opts(bucket_ref, &key, &stat_opts, cancel)?;
            Ok(json!({
                "key": stat.key,
                "size": stat.size,
                "etag": stat.etag,
                "lastModifiedMs": stat.last_modified_ms,
                "type": stat.content_type,
                "versionId": stat.version_id,
                "storageClass": stat.storage_class,
                "checksums": stat.checksums.iter().map(|(a, v)| json!({"algorithm": a, "value": v})).collect::<Vec<_>>(),
                "metadata": stat.metadata.iter().map(|(k, v)| (k.clone(), json!(v))).collect::<serde_json::Map<String, Value>>(),
            }))
        }
        "exists" => {
            let key = key_arg.ok_or_else(|| invalid("key is required"))?;
            let stat_opts = StatOptions {
                version_id: get_str(args, "versionId").map(ToOwned::to_owned),
                if_match: get_str(args, "ifMatch").map(ToOwned::to_owned),
                if_none_match: get_str(args, "ifNoneMatch").map(ToOwned::to_owned),
                if_modified_since: get_str(args, "ifModifiedSince").map(ToOwned::to_owned),
                if_unmodified_since: get_str(args, "ifUnmodifiedSince").map(ToOwned::to_owned),
                request_payer: get_str(args, "requestPayer") == Some("requester"),
            };
            Ok(json!(
                client
                    .stat_opts(bucket_ref, &key, &stat_opts, cancel)
                    .map(|_| true)
                    .or_else(|e| if e.code == S3ErrorCode::NotFound {
                        Ok(false)
                    } else {
                        Err(e)
                    })?
            ))
        }
        "getBytes" => {
            let key = key_arg.ok_or_else(|| invalid("key is required"))?;
            let get_opts = get_options_from(args);
            let result = client.get_bytes_opts(
                bucket_ref,
                &key,
                range,
                get_u64(args, "maxBytes").and_then(|v| usize::try_from(v).ok()),
                &get_opts,
                cancel,
            )?;
            Ok(json!({
                "dataBase64": base64_encode(&result.bytes),
                "etag": result.etag,
                "type": result.content_type,
                "size": result.size,
                "lastModifiedMs": result.last_modified_ms,
                "versionId": result.version_id,
            }))
        }
        "putBytes" => {
            let key = key_arg.ok_or_else(|| invalid("key is required"))?;
            let data = get_str(args, "dataBase64")
                .and_then(base64_decode)
                .ok_or_else(|| invalid("dataBase64 is required"))?;
            let opts = put_options_from(args);
            let result = client.put_bytes(bucket_ref, &key, &data, &opts, cancel)?;
            Ok(put_result_json(&result))
        }
        "delete" => {
            let key = key_arg.ok_or_else(|| invalid("key is required"))?;
            client.delete_object_versioned(
                bucket_ref,
                &key,
                get_str(args, "versionId"),
                get_str(args, "requestPayer") == Some("requester"),
                cancel,
            )?;
            Ok(json!(null))
        }
        "deleteMany" => {
            let entries: Vec<DeleteObjectEntry> = args
                .get("keys")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| {
                            if let Some(k) = v.as_str() {
                                Some(DeleteObjectEntry {
                                    key: k.to_owned(),
                                    version_id: None,
                                })
                            } else {
                                Some(DeleteObjectEntry {
                                    key: v.get("key")?.as_str()?.to_owned(),
                                    version_id: v
                                        .get("versionId")
                                        .and_then(Value::as_str)
                                        .map(ToOwned::to_owned),
                                })
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();
            let result = client.delete_many_entries_payer(
                bucket_ref,
                &entries,
                get_bool(args, "quiet", false),
                get_bool(args, "sequentialFallback", false),
                get_str(args, "requestPayer") == Some("requester"),
                cancel,
            )?;
            Ok(json!({
                "deleted": result.deleted.iter().map(|d| {
                    let mut o = json!({"key": d.key});
                    if let Some(v) = &d.version_id { o["versionId"] = json!(v); }
                    if let Some(m) = d.delete_marker { o["deleteMarker"] = json!(m); }
                    o
                }).collect::<Vec<_>>(),
                "errors": result.errors,
            }))
        }
        "list" => {
            let result = client.list_payer(
                bucket_ref,
                get_str(args, "prefix"),
                get_str(args, "delimiter"),
                get_str(args, "startAfter"),
                get_str(args, "continuationToken"),
                get_u64(args, "maxKeys").and_then(|v| u32::try_from(v).ok()),
                get_bool(args, "fetchOwner", false),
                get_str(args, "requestPayer") == Some("requester"),
                cancel,
            )?;
            Ok(json!({
                "name": result.name,
                "prefix": result.prefix,
                "delimiter": result.delimiter,
                "maxKeys": result.max_keys,
                "keyCount": result.key_count,
                "isTruncated": result.is_truncated,
                "nextContinuationToken": result.next_continuation_token,
                "contents": result.contents.iter().map(|c| {
                    let mut o = json!({
                        "key": c.key,
                        "size": c.size,
                        "etag": c.etag,
                        "lastModifiedMs": c.last_modified_ms,
                        "storageClass": c.storage_class,
                    });
                    if let Some(id) = &c.owner_id { o["owner"] = json!({"id": id, "displayName": c.owner_display_name}); }
                    o
                }).collect::<Vec<_>>(),
                "commonPrefixes": result.common_prefixes.iter().map(|p| json!({"prefix": p})).collect::<Vec<_>>(),
            }))
        }
        "copyObject" => {
            let source_key = get_str(args, "sourceKey")
                .ok_or_else(|| invalid("sourceKey is required"))?
                .to_owned();
            let dest_key = get_str(args, "destKey")
                .or(key_arg.as_deref())
                .ok_or_else(|| invalid("destKey is required"))?
                .to_owned();
            let opts = CopyOptions {
                source_if_match: get_str(args, "sourceIfMatch").map(ToOwned::to_owned),
                metadata_directive: get_str(args, "metadataDirective").map(ToOwned::to_owned),
                content_type: get_str(args, "type").map(ToOwned::to_owned),
                metadata: metadata_pairs(args),
                storage_class: get_str(args, "storageClass").map(ToOwned::to_owned),
                acl: get_str(args, "acl").map(ToOwned::to_owned),
                request_payer: get_str(args, "requestPayer") == Some("requester"),
            };
            let result = client.copy_object(
                get_str(args, "sourceBucket").or(bucket_ref),
                &source_key,
                get_str(args, "sourceVersionId"),
                bucket_ref,
                &dest_key,
                &opts,
                cancel,
            )?;
            Ok(json!({
                "etag": result.etag,
                "lastModifiedMs": result.last_modified_ms,
                "versionId": result.version_id,
            }))
        }
        "presign" => {
            let key = key_arg.ok_or_else(|| invalid("key is required"))?;
            let query_pairs: Vec<(String, String)> = args
                .get("query")
                .and_then(Value::as_object)
                .map(|map| {
                    map.iter()
                        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_owned())))
                        .collect()
                })
                .unwrap_or_default();
            let opts = PresignOptions {
                method: get_str(args, "method")
                    .unwrap_or("GET")
                    .to_ascii_uppercase(),
                expires_in: get_u64(args, "expiresIn").unwrap_or(0),
                content_type: get_str(args, "type").map(ToOwned::to_owned),
                response_content_disposition: get_str(args, "responseContentDisposition")
                    .map(ToOwned::to_owned),
                response_content_type: get_str(args, "responseContentType").map(ToOwned::to_owned),
                acl: get_str(args, "acl").map(ToOwned::to_owned),
                version_id: get_str(args, "versionId").map(ToOwned::to_owned),
                query: query_pairs,
            };
            Ok(json!({"url": client.presign(bucket_ref, &key, &opts)?}))
        }
        "createMultipart" => {
            let key = key_arg.ok_or_else(|| invalid("key is required"))?;
            let opts = put_options_from(args);
            let upload_id = client.create_multipart(bucket_ref, &key, &opts, cancel)?;
            Ok(json!({"uploadId": upload_id}))
        }
        "uploadPart" => {
            let key = key_arg.ok_or_else(|| invalid("key is required"))?;
            let upload_id = get_str(args, "uploadId")
                .ok_or_else(|| invalid("uploadId is required"))?
                .to_owned();
            let part_number = u32::try_from(get_u64(args, "partNumber").unwrap_or(0)).unwrap_or(0);
            let data = get_str(args, "dataBase64")
                .and_then(base64_decode)
                .ok_or_else(|| invalid("dataBase64 is required"))?;
            let checksum = get_str(args, "checksumAlgorithm").and_then(ChecksumAlgorithm::parse);
            let etag = client.upload_part_payer(
                bucket_ref,
                &key,
                &upload_id,
                part_number,
                &data,
                checksum,
                get_str(args, "requestPayer") == Some("requester"),
                cancel,
            )?;
            Ok(json!({"etag": etag}))
        }
        "completeMultipart" => {
            let key = key_arg.ok_or_else(|| invalid("key is required"))?;
            let upload_id = get_str(args, "uploadId")
                .ok_or_else(|| invalid("uploadId is required"))?
                .to_owned();
            let parts: Vec<WrittenPart> = args
                .get("parts")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|p| {
                            Some(WrittenPart {
                                part_number: u32::try_from(p.get("partNumber")?.as_u64()?).ok()?,
                                etag: p.get("etag")?.as_str()?.to_owned(),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let complete_opts = PutOptions {
                if_match: get_str(args, "ifMatch").map(ToOwned::to_owned),
                if_none_match: get_str(args, "ifNoneMatch").map(ToOwned::to_owned),
                request_payer: get_str(args, "requestPayer") == Some("requester"),
                ..PutOptions::default()
            };
            let mut result = client.complete_multipart_opts(
                bucket_ref,
                &key,
                &upload_id,
                &parts,
                &complete_opts,
                cancel,
            )?;
            result.size = get_u64(args, "size").unwrap_or(0);
            Ok(put_result_json(&result))
        }
        "abortMultipart" => {
            let key = key_arg.ok_or_else(|| invalid("key is required"))?;
            let upload_id = get_str(args, "uploadId")
                .ok_or_else(|| invalid("uploadId is required"))?
                .to_owned();
            if get_bool(args, "cleanup", false) {
                let payer = get_str(args, "requestPayer") == Some("requester");
                client.abort_multipart_cleanup(bucket_ref, &key, &upload_id, payer)?;
            } else {
                client.abort_multipart_payer(
                    bucket_ref,
                    &key,
                    &upload_id,
                    get_str(args, "requestPayer") == Some("requester"),
                    cancel,
                )?;
            }
            Ok(json!(null))
        }
        _ => Err(invalid(format!("unknown s3 operation: {op}"))),
    }
}

fn put_result_json(result: &PutResult) -> Value {
    let mut obj = json!({
        "key": result.key,
        "bucket": result.bucket,
        "etag": result.etag,
        "size": result.size,
        "versionId": result.version_id,
    });
    if let Some(checksum) = &result.checksum {
        obj["checksum"] = json!({
            "algorithm": checksum.algorithm,
            "value": checksum.value,
        });
    }
    obj
}

/// Silences unused-import warnings on targets where the fetch cancel token
/// is only referenced indirectly.
#[allow(dead_code)]
const _UNUSED: fn() = || {
    let _ = Ordering::Relaxed;
    let _ = StatusCode::OK;
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_applies_connect_timeout_and_header_cap() {
        let cfg = S3Config {
            access_key_id: Some(Zeroizing::new("AK".to_owned())),
            secret_access_key: Some(Zeroizing::new("SK".to_owned())),
            connect_timeout: Some(Duration::from_millis(1234)),
            ..S3Config::default()
        };
        let client = S3Client::new(cfg).unwrap();
        let agent = client.build_agent(Instant::now() + Duration::from_secs(5), None);
        let config = agent.config();
        assert_eq!(config.timeouts().connect, Some(Duration::from_millis(1234)));
        assert_eq!(
            config.max_response_header_size(),
            crate::fetch::MAX_RESPONSE_HEADER_BYTES
        );
        assert!(
            config.https_only(),
            "https_only must be set without allow_insecure_http"
        );
    }

    #[test]
    fn diagnostic_scrubbing_bounds_and_redacts() {
        let err = S3Error::new(
            S3ErrorCode::Service,
            "Authorization: AWS4-HMAC-SHA256 Credential=AKID/20240101/us-east-1/s3/aws4_request, SignedHeaders=host, Signature=deadbeefcafe token TOPSECRETSECRET",
        )
        .scrub_secrets(&["TOPSECRETSECRET"]);
        let rendered = format!("{err:?} {err}");
        assert!(
            !rendered.contains("deadbeefcafe"),
            "signature leaked: {rendered}"
        );
        assert!(
            !rendered.contains("TOPSECRETSECRET"),
            "secret leaked: {rendered}"
        );
        assert!(
            !rendered.contains("Credential=AKID"),
            "credential leaked: {rendered}"
        );
        let long = S3Error::new(S3ErrorCode::Service, "x".repeat(10_000));
        assert!(long.message.len() <= crate::s3::error::MAX_DIAGNOSTIC_LEN);
    }

    #[test]
    fn presign_rejects_reserved_and_duplicate_query() {
        let cfg = S3Config {
            access_key_id: Some(Zeroizing::new("AK".to_owned())),
            secret_access_key: Some(Zeroizing::new("SK".to_owned())),
            ..S3Config::default()
        };
        let client = S3Client::new(cfg).unwrap();
        let reserved = PresignOptions {
            query: vec![("X-Amz-Signature".to_owned(), "x".to_owned())],
            ..PresignOptions::default()
        };
        assert_eq!(
            client.presign(None, "k", &reserved).unwrap_err().code,
            S3ErrorCode::InvalidOption
        );
        let dup = PresignOptions {
            query: vec![
                ("Response-Content-Type".to_owned(), "a".to_owned()),
                ("response-content-type".to_owned(), "b".to_owned()),
            ],
            ..PresignOptions::default()
        };
        assert_eq!(
            client.presign(None, "k", &dup).unwrap_err().code,
            S3ErrorCode::InvalidOption
        );
        let bad_version = PresignOptions {
            version_id: Some("a\r\nb".to_owned()),
            ..PresignOptions::default()
        };
        assert_eq!(
            client.presign(None, "k", &bad_version).unwrap_err().code,
            S3ErrorCode::InvalidOption
        );
    }

    #[test]
    fn upload_part_and_range_bounds_fail_before_send() {
        let cfg = S3Config {
            bucket: Some("bkt".to_owned()),
            endpoint: Some("http://127.0.0.1:9".to_owned()),
            allow_insecure_http: true,
            allow_private_ips: true,
            access_key_id: Some(Zeroizing::new("AK".to_owned())),
            secret_access_key: Some(Zeroizing::new("SK".to_owned())),
            max_read_bytes: 16,
            ..S3Config::default()
        };
        let client = S3Client::new(cfg).unwrap();
        let err = client
            .upload_part(None, "k", "upload", 10_001, b"x", None, None)
            .unwrap_err();
        assert_eq!(err.code, S3ErrorCode::Limit);
        let err = client
            .get_bytes(None, "k", Some((0, Some(100))), Some(10), None)
            .unwrap_err();
        assert_eq!(err.code, S3ErrorCode::Limit);
    }

    #[test]
    fn embedded_error_detects_root_and_child() {
        let root = crate::s3::xml::parse_bounded(
            b"<Error><Code>SlowDown</Code><Message>slow</Message><RequestId>R1</RequestId></Error>",
        )
        .unwrap();
        let err = embedded_error(&root, 200, "bkt", "k", &[]).unwrap();
        assert_eq!(err.code, S3ErrorCode::Service);
        assert_eq!(err.s3_code.as_deref(), Some("SlowDown"));
        assert_eq!(err.request_id.as_deref(), Some("R1"));
        let child = crate::s3::xml::parse_bounded(
            b"<CopyObjectResult><Error><Code>X</Code><Message>m</Message></Error></CopyObjectResult>",
        )
        .unwrap();
        assert!(embedded_error(&child, 200, "bkt", "k", &[]).is_some());
        let ok =
            crate::s3::xml::parse_bounded(b"<CopyObjectResult><ETag>e</ETag></CopyObjectResult>")
                .unwrap();
        assert!(embedded_error(&ok, 200, "bkt", "k", &[]).is_none());
    }
}
