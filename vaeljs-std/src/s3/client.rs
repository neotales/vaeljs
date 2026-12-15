//! Synchronous S3 client over `ureq` with SigV4 signing, SSRF-guarded
//! resolution, bounded responses, retries, and multipart uploads.
//!
//! Every operation is blocking and engine-neutral; runtimes dispatch async
//! variants on their worker pools (`spawn_blocking` / `HostReactor`) and
//! `*Sync` variants inline. Cancellation uses [`FetchCancelToken`]: it is
//! checked before every attempt and between retry backoffs (the `ureq`
//! transport itself is bounded by the per-request timeout).

use std::io::{self, Read};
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
    ResolvedEndpoint, S3Config, address, validate_bucket, validate_key, validate_part_size,
};
use crate::s3::error::{S3Error, S3ErrorCode, S3Result};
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
        Ok(bucket.to_owned())
    }

    fn target(&self, bucket: &str, key: Option<&str>) -> crate::s3::config::AddressedTarget {
        address(&self.endpoint, &self.config, bucket, key)
    }

    fn build_agent(&self, deadline: Instant) -> ureq::Agent {
        #[allow(deprecated)]
        let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
        let tls_config = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::Rustls)
            .unversioned_rustls_crypto_provider(provider)
            .root_certs(ureq::tls::RootCerts::WebPki)
            .build();
        let config = ureq::config::Config::builder()
            .https_only(false)
            .max_redirects(0)
            .http_status_as_error(false)
            // Explicit: never pick up ambient HTTP(S)_PROXY.
            .proxy(None)
            .max_idle_connections(0)
            .max_idle_connections_per_host(0)
            .timeout_global(Some(self.config.timeout))
            .tls_config(tls_config)
            .accept("")
            .accept_encoding("")
            .user_agent("")
            .build();
        ureq::Agent::with_parts(
            config,
            ureq::unversioned::transport::DefaultConnector::default(),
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
    ) -> S3Result<RawResponse> {
        let deadline = Instant::now() + self.config.timeout;
        let agent = self.build_agent(deadline);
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
        let body_out = if method == "HEAD" || status == 204 {
            Vec::new()
        } else {
            read_bounded(response.into_body().into_reader(), read_limit)?
        };
        Ok(RawResponse {
            status,
            headers,
            body: body_out,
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
        S3Error {
            code,
            message: Box::from(default_message),
            status: Some(status),
            s3_code: s3_code.map(Box::from),
            request_id: request_id.or(xml_request_id).map(Box::from),
            host_id: host_id.or(xml_host_id).map(Box::from),
            bucket: Some(Box::from(bucket)),
            key: key.map(Box::from),
            retryable,
            retry_after_ms,
        }
    }

    fn put_headers(&self, opts: &PutOptions, body_len: usize) -> Vec<(String, String)> {
        let mut headers: Vec<(String, String)> = Vec::new();
        if let Some(v) = &opts.content_type {
            headers.push(("content-type".to_owned(), v.clone()));
        }
        if let Some(v) = &opts.content_disposition {
            headers.push(("content-disposition".to_owned(), v.clone()));
        }
        if let Some(v) = &opts.content_encoding {
            headers.push(("content-encoding".to_owned(), v.clone()));
        }
        if let Some(v) = &opts.cache_control {
            headers.push(("cache-control".to_owned(), v.clone()));
        }
        if let Some(v) = &opts.acl {
            headers.push(("x-amz-acl".to_owned(), v.clone()));
        }
        if let Some(v) = &opts.storage_class {
            headers.push(("x-amz-storage-class".to_owned(), v.clone()));
        }
        if let Some(v) = &opts.if_match {
            headers.push(("if-match".to_owned(), v.clone()));
        }
        if let Some(v) = &opts.if_none_match {
            headers.push(("if-none-match".to_owned(), v.clone()));
        }
        for (name, value) in &opts.metadata {
            headers.push((format!("x-amz-meta-{name}"), value.clone()));
        }
        let _ = body_len;
        headers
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
        let bucket = self.bucket_or(bucket)?;
        validate_key(key)?;
        let target = self.target(&bucket, Some(key));
        let resp = self.execute(
            "HEAD",
            &target,
            &[],
            &[],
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
            .map(|s| s * 1000)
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
        let bucket = self.bucket_or(bucket)?;
        validate_key(key)?;
        let target = self.target(&bucket, Some(key));
        let mut headers: Vec<(String, String)> = Vec::new();
        let mut limit = limit_override.unwrap_or(self.config.max_read_bytes);
        if let Some((start, end)) = range {
            let value = match end {
                Some(end) => {
                    if end < start {
                        return Err(invalid("range end must be >= range start"));
                    }
                    limit = limit.max(
                        (end - start + 1)
                            .min(512 * 1024 * 1024u64)
                            .try_into()
                            .unwrap_or(usize::MAX),
                    );
                    format!("bytes={start}-{end}")
                }
                None => format!("bytes={start}-"),
            };
            headers.push(("range".to_owned(), value));
        }
        let resp = self.execute(
            "GET",
            &target,
            &[],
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
            .map(|s| s * 1000);
        Ok(GetBytesResult {
            bytes: resp.body,
            etag,
            content_type,
            size,
            last_modified_ms,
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
        let target = self.target(bucket, Some(key));
        let mut headers = self.put_headers(opts, data.len());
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
            bucket,
            Some(key),
            cancel,
            false,
        )?;
        Ok(PutResult {
            key: key.to_owned(),
            bucket: bucket.to_owned(),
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
        let target = self.target(&bucket, None);
        let mut headers = self.put_headers(opts, 0);
        headers.retain(|(n, _)| {
            !n.eq_ignore_ascii_case("if-match") && !n.eq_ignore_ascii_case("if-none-match")
        });
        let resp = self.execute(
            "POST",
            &target,
            &[
                ("key".to_owned(), key.to_owned()),
                ("uploads".to_owned(), String::new()),
            ],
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
        let bucket = self.bucket_or(bucket)?;
        validate_key(key)?;
        if upload_id.is_empty() {
            return Err(invalid("upload_id must not be empty"));
        }
        if part_number == 0 {
            return Err(invalid("part_number must be >= 1"));
        }
        let target = self.target(&bucket, Some(key));
        let mut headers: Vec<(String, String)> = Vec::new();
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
        let bucket = self.bucket_or(bucket)?;
        validate_key(key)?;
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
        let resp = self.execute(
            "POST",
            &target,
            &[("uploadId".to_owned(), upload_id.to_owned())],
            &[("content-type".to_owned(), "application/xml".to_owned())],
            Some(body.into_bytes()),
            crate::s3::xml::MAX_XML_BYTES,
            &bucket,
            Some(key),
            cancel,
            false,
        )?;
        if resp.body.is_empty() {
            return Ok(PutResult {
                key: key.to_owned(),
                bucket: bucket.clone(),
                etag: String::new(),
                size: 0,
                version_id: None,
                checksum: None,
            });
        }
        let doc = parse_bounded(&resp.body)?;
        if let Some(err_node) = doc.child("Error") {
            let code = err_node.child_text("Code").unwrap_or_default();
            let message = err_node
                .child_text("Message")
                .unwrap_or_else(|| "complete multipart upload failed".to_owned());
            return Err(S3Error {
                code: S3ErrorCode::Service,
                message: Box::from(message),
                status: Some(resp.status),
                s3_code: Some(Box::from(code)),
                request_id: doc.child_text("RequestId").map(Box::from),
                host_id: doc.child_text("HostId").map(Box::from),
                bucket: Some(Box::from(bucket.as_str())),
                key: Some(Box::from(key)),
                retryable: false,
                retry_after_ms: None,
            });
        }
        Ok(PutResult {
            key: key.to_owned(),
            bucket,
            etag: doc.child_text("ETag").unwrap_or_default(),
            size: 0,
            version_id: doc.child_text("VersionId"),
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
        let bucket = self.bucket_or(bucket)?;
        validate_key(key)?;
        let target = self.target(&bucket, Some(key));
        let _ = self.execute(
            "DELETE",
            &target,
            &[("uploadId".to_owned(), upload_id.to_owned())],
            &[],
            None,
            crate::s3::xml::MAX_XML_BYTES,
            &bucket,
            Some(key),
            cancel,
            true,
        )?;
        Ok(())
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
        let bucket = self.bucket_or(bucket)?;
        validate_key(key)?;
        let target = self.target(&bucket, Some(key));
        match self.execute(
            "DELETE",
            &target,
            &[],
            &[],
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
        let bucket = self.bucket_or(bucket)?;
        if keys.is_empty() {
            return Err(invalid("keys must not be empty for delete_many"));
        }
        for key in keys {
            validate_key(key)?;
        }
        if sequential_fallback {
            let mut out = DeleteManyResult::default();
            for key in keys {
                match self.delete_object(Some(&bucket), key, cancel) {
                    Ok(()) => out.deleted.push(DeletedEntry {
                        key: key.clone(),
                        version_id: None,
                        delete_marker: None,
                    }),
                    Err(e) => out.errors.push(DeleteErrorEntry {
                        key: key.clone(),
                        code: e.code.as_str().to_owned(),
                        message: e.message.into_string(),
                    }),
                }
            }
            return Ok(out);
        }
        if keys.len() > 1000 {
            return Err(S3Error::new(
                S3ErrorCode::Limit,
                "DeleteObjects accepts at most 1000 keys per request",
            ));
        }
        let mut body = String::from("<Delete>");
        if quiet {
            body.push_str("<Quiet>true</Quiet>");
        }
        for key in keys {
            body.push_str(&format!("<Object><Key>{}</Key></Object>", escape_text(key)));
        }
        body.push_str("</Delete>");
        let body_bytes = body.into_bytes();
        let target = self.target(&bucket, None);
        let headers = vec![
            ("content-type".to_owned(), "application/xml".to_owned()),
            ("content-md5".to_owned(), md5_base64(&body_bytes)),
        ];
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
            return Ok(DeleteManyResult {
                deleted: keys
                    .iter()
                    .map(|k| DeletedEntry {
                        key: k.clone(),
                        version_id: None,
                        delete_marker: None,
                    })
                    .collect(),
                errors: Vec::new(),
            });
        }
        let doc = parse_bounded(&resp.body).map_err(|e| e.with_context(Some(&bucket), None))?;
        let mut out = DeleteManyResult::default();
        for deleted in doc.children_named("Deleted") {
            out.deleted.push(DeletedEntry {
                key: deleted.child_text("Key").unwrap_or_default(),
                version_id: deleted.child_text("VersionId"),
                delete_marker: deleted
                    .child_text("DeleteMarker")
                    .map(|v| v.eq_ignore_ascii_case("true")),
            });
        }
        for err in doc.children_named("Error") {
            out.errors.push(DeleteErrorEntry {
                key: err.child_text("Key").unwrap_or_default(),
                code: err.child_text("Code").unwrap_or_default(),
                message: err.child_text("Message").unwrap_or_default(),
            });
        }
        if out.deleted.is_empty() && out.errors.is_empty() && !quiet {
            for key in keys {
                out.deleted.push(DeletedEntry {
                    key: key.clone(),
                    version_id: None,
                    delete_marker: None,
                });
            }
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
        let resp = self.execute(
            "GET",
            &target,
            &query,
            &[],
            None,
            crate::s3::xml::MAX_XML_BYTES,
            &bucket,
            None,
            cancel,
            true,
        )?;
        let doc = parse_bounded(&resp.body).map_err(|e| e.with_context(Some(&bucket), None))?;
        let mut contents: Vec<ObjectSummary> = Vec::new();
        for item in doc.children_named("Contents") {
            let owner = item.child("Owner");
            contents.push(ObjectSummary {
                key: item.child_text("Key").unwrap_or_default(),
                size: item
                    .child_text("Size")
                    .and_then(|v| v.parse().ok())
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
                .and_then(|v| v.parse().ok())
                .unwrap_or(max_keys),
            key_count: doc
                .child_text("KeyCount")
                .and_then(|v| v.parse().ok())
                .unwrap_or(contents.len() as u32),
            is_truncated: doc
                .child_text("IsTruncated")
                .is_some_and(|v| v.eq_ignore_ascii_case("true")),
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
            return Ok(CopyResult {
                etag: resp.header("etag").unwrap_or_default().to_owned(),
                last_modified_ms: None,
                version_id: resp.header("x-amz-version-id").map(ToOwned::to_owned),
            });
        }
        let doc = parse_bounded(&resp.body)
            .map_err(|e| e.with_context(Some(&dest_bucket), Some(dest_key)))?;
        if let Some(err_node) = doc.child("Error") {
            let code = err_node.child_text("Code").unwrap_or_default();
            let message = err_node
                .child_text("Message")
                .unwrap_or_else(|| "copy object failed".to_owned());
            return Err(S3Error {
                code: S3ErrorCode::Service,
                message: Box::from(message),
                status: Some(resp.status),
                s3_code: Some(Box::from(code)),
                request_id: doc.child_text("RequestId").map(Box::from),
                host_id: doc.child_text("HostId").map(Box::from),
                bucket: Some(Box::from(dest_bucket.as_str())),
                key: Some(Box::from(dest_key)),
                retryable: false,
                retry_after_ms: None,
            });
        }
        Ok(CopyResult {
            etag: doc.child_text("ETag").unwrap_or_default(),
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
            validate_bucket(&self.bucket)?;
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
        let etag = client.upload_part(
            Some(&self.bucket),
            &self.key,
            self.upload_id.as_deref().expect("upload id"),
            part_number,
            &data,
            checksum,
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
            self.upload_part_data(part_data, cancel)?;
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
        self.upload_buffered(cancel)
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
            self.ended = true;
            let mut result =
                client.put_single_inner(&self.bucket, &self.key, &data, &self.opts, cancel)?;
            result.size = data.len() as u64;
            return Ok(result);
        }
        let finish = (|| -> S3Result<PutResult> {
            if !self.buffer.is_empty() {
                self.upload_buffered(cancel)?;
            }
            let upload_id = self.upload_id.clone().expect("upload id");
            client.complete_multipart(
                Some(&self.bucket),
                &self.key,
                &upload_id,
                &self.parts,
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
        if let Some(upload_id) = self.upload_id.clone() {
            let client = self.client()?;
            client.abort_multipart(Some(&self.bucket), &self.key, &upload_id, cancel)?;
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
        return parse_http_date(text).map(|s| s * 1000);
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
    let days = crate::s3::sign::days_from_civil(year, month, day);
    Some((days * 86_400 + hour * 3600 + minute * 60 + second) * 1000)
}

fn read_bounded(mut reader: impl Read, limit: usize) -> S3Result<Vec<u8>> {
    let mut out: Vec<u8> = Vec::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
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

/// Dispatches one facade operation. `args` carries must-not-leak identifiers
/// only; `dataBase64` carries binary payloads for write/part operations.
///
/// # Errors
///
/// Returns an `{ok:false,...}` outcome object rather than `Err` for all
/// operation failures so adapters can return a uniform JSON string; `Err` is
/// reserved for unserializable internal states (never credentials).
pub fn dispatch_s3_json(op: &str, config: &Value, args: &Value) -> Value {
    match dispatch_inner(op, config, args) {
        Ok(value) => ok_json(value),
        Err(err) => error_json(&err),
    }
}

#[allow(clippy::too_many_lines)]
fn dispatch_inner(op: &str, config: &Value, args: &Value) -> S3Result<Value> {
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
            let stat = client.stat(bucket_ref, &key, None)?;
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
            Ok(json!(client.exists(bucket_ref, &key, None)?))
        }
        "getBytes" => {
            let key = key_arg.ok_or_else(|| invalid("key is required"))?;
            let result = client.get_bytes(
                bucket_ref,
                &key,
                range,
                get_u64(args, "maxBytes").and_then(|v| usize::try_from(v).ok()),
                None,
            )?;
            Ok(json!({
                "dataBase64": base64_encode(&result.bytes),
                "etag": result.etag,
                "type": result.content_type,
                "size": result.size,
                "lastModifiedMs": result.last_modified_ms,
            }))
        }
        "putBytes" => {
            let key = key_arg.ok_or_else(|| invalid("key is required"))?;
            let data = get_str(args, "dataBase64")
                .and_then(base64_decode)
                .ok_or_else(|| invalid("dataBase64 is required"))?;
            let opts = put_options_from(args);
            let result = client.put_bytes(bucket_ref, &key, &data, &opts, None)?;
            Ok(put_result_json(&result))
        }
        "delete" => {
            let key = key_arg.ok_or_else(|| invalid("key is required"))?;
            client.delete_object(bucket_ref, &key, None)?;
            Ok(json!(null))
        }
        "deleteMany" => {
            let keys: Vec<String> = args
                .get("keys")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| {
                            v.as_str().map(ToOwned::to_owned).or_else(|| {
                                v.get("key").and_then(Value::as_str).map(ToOwned::to_owned)
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            // Versioned entries are sent sequentially (DeleteObjects XML
            // here carries keys only, matching the facade contract).
            let has_versions = args
                .get("keys")
                .and_then(Value::as_array)
                .is_some_and(|arr| arr.iter().any(|v| v.get("versionId").is_some()));
            let sequential = get_bool(args, "sequentialFallback", false) || has_versions;
            let result = client.delete_many(
                bucket_ref,
                &keys,
                get_bool(args, "quiet", false),
                sequential,
                None,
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
            let result = client.list(
                bucket_ref,
                get_str(args, "prefix"),
                get_str(args, "delimiter"),
                get_str(args, "startAfter"),
                get_str(args, "continuationToken"),
                get_u64(args, "maxKeys").and_then(|v| u32::try_from(v).ok()),
                get_bool(args, "fetchOwner", false),
                None,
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
            };
            let result = client.copy_object(
                get_str(args, "sourceBucket").or(bucket_ref),
                &source_key,
                get_str(args, "sourceVersionId"),
                bucket_ref,
                &dest_key,
                &opts,
                None,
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
            let upload_id = client.create_multipart(bucket_ref, &key, &opts, None)?;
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
            let etag = client.upload_part(
                bucket_ref,
                &key,
                &upload_id,
                part_number,
                &data,
                checksum,
                None,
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
            let mut result =
                client.complete_multipart(bucket_ref, &key, &upload_id, &parts, None)?;
            result.size = get_u64(args, "size").unwrap_or(0);
            Ok(put_result_json(&result))
        }
        "abortMultipart" => {
            let key = key_arg.ok_or_else(|| invalid("key is required"))?;
            let upload_id = get_str(args, "uploadId")
                .ok_or_else(|| invalid("uploadId is required"))?
                .to_owned();
            client.abort_multipart(bucket_ref, &key, &upload_id, None)?;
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
