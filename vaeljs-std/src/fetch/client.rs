//! Blocking HTTP fetch and streaming atomic download implementation.

use std::borrow::Cow;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use url::Url;
use zeroize::Zeroize;

use crate::fetch::error::FetchError;
use crate::fetch::security::{
    SsrfGuardResolver, constant_time_eq_32, format_sha256_hex, is_cross_origin_stripped_header,
    is_forbidden_framing_header, is_sensitive_header_name, normalize_method, parse_expected_sha256,
    redact_url, validate_and_prepare_initial_url, validate_bearer_token,
    validate_download_max_bytes, validate_header_name, validate_header_value,
    validate_max_redirects, validate_max_response_bytes, validate_redirect_url, validate_timeout,
    validate_user_agent,
};
use crate::fetch::types::{
    DEFAULT_USER_AGENT, DOWNLOAD_CHUNK_BYTES, DownloadOptions, DownloadProgress, DownloadResult,
    FetchBody, FetchOptions, FetchRequest, FetchResponse, MAX_REQUEST_BODY_BYTES,
    MAX_REQUEST_HEADER_BYTES, MAX_REQUEST_HEADERS, RedirectPolicy,
};

/// Monotonic counter ensuring unique sibling temporary file names within a process.
static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Maximum number of `AlreadyExists` collisions tolerated when creating a temp file.
const MAX_TEMP_CREATE_ATTEMPTS: usize = 64;

/// Performs a synchronous HTTP/HTTPS fetch with SSRF protection, explicit
/// redirect handling, and bounded body reading.
///
/// # Errors
///
/// Returns [`FetchError`] if URL or option validation fails, the SSRF policy
/// blocks the destination or any redirect hop, DNS/request timeouts expire,
/// redirects exceed `opts.max_redirects`, the response body exceeds
/// `opts.max_response_bytes`, or a transport error occurs.
pub fn fetch_sync(url: &str, opts: &FetchOptions) -> Result<FetchResponse, FetchError> {
    let method = normalize_method(&opts.method)?;
    let deadline = validate_timeout(opts.timeout)?;
    validate_max_response_bytes(opts.max_response_bytes)?;
    validate_max_redirects(opts.max_redirects)?;

    let mut active_headers = prepare_headers(
        &opts.headers,
        opts.bearer_token.as_deref().map(String::as_str),
        opts.user_agent.as_deref(),
    )?;

    let body_bytes = prepare_body(&method, &opts.body, &mut active_headers)?;
    let initial_url = validate_and_prepare_initial_url(url, &opts.query, opts.allow_private_ips)?;

    let agent = build_agent(
        opts.allow_private_ips,
        deadline,
        opts.timeout,
        opts.user_agent.as_deref(),
    );
    let (response, final_url, redirected) = execute_with_redirects(
        &agent,
        initial_url,
        method,
        active_headers,
        body_bytes,
        opts.max_redirects,
        opts.redirect,
        opts.allow_private_ips,
        deadline,
    )?;

    let status = response.status().as_u16();
    let status_text = response
        .status()
        .canonical_reason()
        .unwrap_or("")
        .to_owned();
    let headers = collect_response_headers(&response);

    if let Some(declared) = parse_content_length(&response)
        && declared > opts.max_response_bytes as u64
    {
        return Err(FetchError::BodyTooLarge {
            url: redact_url(&final_url),
            limit: opts.max_response_bytes as u64,
        });
    }

    let body = read_bounded_body(
        response.into_body().into_reader(),
        opts.max_response_bytes,
        deadline,
        &final_url,
    )?;

    Ok(FetchResponse {
        status,
        status_text,
        ok: (200..=299).contains(&status),
        url: final_url.to_string(),
        redirected,
        headers,
        body,
    })
}

/// Executes a [`FetchRequest`] via [`fetch_sync`].
///
/// # Errors
///
/// Propagates any [`FetchError`] returned by [`fetch_sync`].
pub fn fetch_request_sync(request: &FetchRequest) -> Result<FetchResponse, FetchError> {
    fetch_sync(&request.url, &request.options)
}

/// Streams an HTTP/HTTPS `GET` response directly to disk via a sibling
/// temporary file, verifying optional SHA-256 integrity and atomically
/// committing `dest_path`.
///
/// Non-2xx HTTP status codes return [`FetchError::HttpStatus`] without creating
/// or modifying `dest_path`. Any error during streaming, size overflow, timeout,
/// or checksum mismatch deletes the temporary file via an RAII drop guard.
///
/// # Errors
///
/// Returns [`FetchError`] on invalid options or URL, SSRF block, timeout,
/// non-2xx HTTP status, `max_bytes` overflow, SHA-256 mismatch, existing
/// destination when `overwrite` is `false`, symlink/reparse destination, or I/O
/// failure.
pub fn download_sync(
    url: &str,
    dest_path: &Path,
    opts: &DownloadOptions,
    on_progress: Option<&mut dyn FnMut(DownloadProgress)>,
) -> Result<DownloadResult, FetchError> {
    match on_progress {
        Some(cb) => {
            let mut adapter = |p: DownloadProgress| {
                cb(p);
                Ok(())
            };
            download_sync_cancellable(url, dest_path, opts, None, Some(&mut adapter))
        }
        None => download_sync_cancellable(url, dest_path, opts, None, None),
    }
}

/// Streaming atomic download supporting cooperative cancellation (`cancel`) and
/// fallible progress callbacks (`on_progress`) that abort and unlink the
/// temporary file before committing `dest_path`.
///
/// # Errors
///
/// Returns [`FetchError`] on invalid options or URL, SSRF block, timeout,
/// cancellation, callback abort, non-2xx HTTP status, `max_bytes` overflow,
/// SHA-256 mismatch, existing destination when `overwrite` is `false`,
/// symlink/reparse destination, or I/O failure.
pub fn download_sync_cancellable(
    url: &str,
    dest_path: &Path,
    opts: &DownloadOptions,
    cancel: Option<&AtomicBool>,
    mut on_progress: Option<&mut dyn FnMut(DownloadProgress) -> Result<(), FetchError>>,
) -> Result<DownloadResult, FetchError> {
    let deadline = validate_timeout(opts.timeout)?;
    validate_max_redirects(opts.max_redirects)?;
    validate_download_max_bytes(opts.max_bytes)?;

    let expected_digest = opts
        .expected_sha256
        .as_deref()
        .map(parse_expected_sha256)
        .transpose()?;

    let (parent_dir, parent_canon) = validate_destination_upfront(dest_path, opts.overwrite)?;

    let active_headers = prepare_headers(
        &opts.headers,
        opts.bearer_token.as_deref().map(String::as_str),
        opts.user_agent.as_deref(),
    )?;

    let initial_url = validate_and_prepare_initial_url(url, &opts.query, opts.allow_private_ips)?;

    if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Err(FetchError::Io {
            reason: "download cancelled".to_owned(),
        });
    }

    let agent = build_agent(
        opts.allow_private_ips,
        deadline,
        opts.timeout,
        opts.user_agent.as_deref(),
    );
    let (response, final_url, _redirected) = execute_with_redirects(
        &agent,
        initial_url,
        "GET".to_owned(),
        active_headers,
        None,
        opts.max_redirects,
        RedirectPolicy::Follow,
        opts.allow_private_ips,
        deadline,
    )?;

    let status = response.status().as_u16();
    if !(200..=299).contains(&status) {
        return Err(FetchError::HttpStatus {
            status,
            url: redact_url(&final_url),
        });
    }

    let total_bytes = parse_content_length(&response);
    if let Some(declared) = total_bytes
        && declared > opts.max_bytes
    {
        return Err(FetchError::BodyTooLarge {
            url: redact_url(&final_url),
            limit: opts.max_bytes,
        });
    }

    let response_headers = collect_response_headers(&response);
    let content_type = find_header(&response_headers, "content-type").map(str::to_owned);
    let etag = find_header(&response_headers, "etag").map(str::to_owned);

    verify_parent_dir(parent_dir, &parent_canon)?;

    // Bind RAII temp guard before the file handle so the OS handle closes before
    // `TempFileGuard::drop` unlinks the file on any early error return.
    let (mut guard, file) = create_unique_temp_file(parent_dir)?;

    let mut hasher = Sha256::new();
    let mut bytes_written: u64 = 0;

    {
        let mut file = file;
        let mut reader = response.into_body().into_reader();
        let mut buf = vec![0u8; DOWNLOAD_CHUNK_BYTES];

        loop {
            if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                return Err(FetchError::Io {
                    reason: "download cancelled".to_owned(),
                });
            }
            if Instant::now() >= deadline {
                return Err(FetchError::Timeout {
                    url: redact_url(&final_url),
                });
            }
            let read_len = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) if is_timeout_io_error(&err) => {
                    return Err(FetchError::Timeout {
                        url: redact_url(&final_url),
                    });
                }
                Err(_) => {
                    return Err(FetchError::Network {
                        url: redact_url(&final_url),
                        reason: "network I/O error while reading response stream",
                    });
                }
            };

            let next_written =
                bytes_written
                    .checked_add(read_len as u64)
                    .ok_or(FetchError::BodyTooLarge {
                        url: redact_url(&final_url),
                        limit: opts.max_bytes,
                    })?;
            if next_written > opts.max_bytes {
                return Err(FetchError::BodyTooLarge {
                    url: redact_url(&final_url),
                    limit: opts.max_bytes,
                });
            }

            file.write_all(&buf[..read_len]).map_err(map_io_error)?;
            hasher.update(&buf[..read_len]);
            bytes_written = next_written;

            if let Some(cb) = on_progress.as_deref_mut() {
                cb(DownloadProgress {
                    bytes_written,
                    total_bytes,
                })?;
            }
        }

        if bytes_written == 0
            && let Some(cb) = on_progress
        {
            cb(DownloadProgress {
                bytes_written: 0,
                total_bytes,
            })?;
        }

        file.flush().map_err(map_io_error)?;
        file.sync_all().map_err(map_io_error)?;
    }

    let actual_digest: [u8; 32] = hasher.finalize().into();
    let actual_hex = format_sha256_hex(&actual_digest);

    if let Some(expected) = expected_digest
        && !constant_time_eq_32(&actual_digest, &expected)
    {
        return Err(FetchError::ChecksumMismatch {
            expected: format_sha256_hex(&expected),
            actual: actual_hex,
        });
    }

    if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Err(FetchError::Io {
            reason: "download cancelled".to_owned(),
        });
    }

    verify_parent_dir(parent_dir, &parent_canon)?;
    commit_temp_file(&mut guard, dest_path, parent_dir, opts.overwrite)?;

    Ok(DownloadResult {
        path: dest_path.to_path_buf(),
        status,
        url: final_url.to_string(),
        bytes_written,
        sha256: actual_hex,
        content_type,
        etag,
    })
}

pub(crate) fn prepare_headers(
    raw_headers: &[(String, String)],
    bearer_token: Option<&str>,
    user_agent: Option<&str>,
) -> Result<Vec<(String, String)>, FetchError> {
    if raw_headers.len() > MAX_REQUEST_HEADERS {
        return Err(FetchError::InvalidOption {
            reason: "too many request headers (maximum is 256)",
        });
    }
    let mut total_bytes: usize = 0;
    let mut headers = Vec::with_capacity(raw_headers.len() + 2);
    for (name, value) in raw_headers {
        if is_forbidden_framing_header(name) {
            return Err(FetchError::InvalidOption {
                reason: "caller-supplied Content-Length and Transfer-Encoding headers are forbidden",
            });
        }
        validate_header_name(name)?;
        validate_header_value(value)?;
        total_bytes = total_bytes
            .checked_add(name.len())
            .and_then(|n| n.checked_add(value.len()))
            .filter(|&n| n <= MAX_REQUEST_HEADER_BYTES)
            .ok_or(FetchError::InvalidOption {
                reason: "request headers exceed 64 KiB limit",
            })?;
        headers.push((name.clone(), value.clone()));
    }
    if let Some(token) = bearer_token {
        validate_bearer_token(token)?;
        if !has_header(&headers, "authorization") {
            let val = format!("Bearer {token}");
            if headers.len() >= MAX_REQUEST_HEADERS {
                return Err(FetchError::InvalidOption {
                    reason: "too many request headers (maximum is 256)",
                });
            }
            total_bytes = total_bytes
                .checked_add("Authorization".len())
                .and_then(|n| n.checked_add(val.len()))
                .filter(|&n| n <= MAX_REQUEST_HEADER_BYTES)
                .ok_or(FetchError::InvalidOption {
                    reason: "request headers exceed 64 KiB limit",
                })?;
            headers.push(("Authorization".to_owned(), val));
        }
    }
    if let Some(ua) = user_agent {
        validate_user_agent(ua)?;
        if !has_header(&headers, "user-agent") {
            if headers.len() >= MAX_REQUEST_HEADERS {
                return Err(FetchError::InvalidOption {
                    reason: "too many request headers (maximum is 256)",
                });
            }
            total_bytes = total_bytes
                .checked_add("User-Agent".len())
                .and_then(|n| n.checked_add(ua.len()))
                .filter(|&n| n <= MAX_REQUEST_HEADER_BYTES)
                .ok_or(FetchError::InvalidOption {
                    reason: "request headers exceed 64 KiB limit",
                })?;
            let _ = total_bytes;
            headers.push(("User-Agent".to_owned(), ua.to_owned()));
        }
    }
    Ok(headers)
}

struct BoundedJsonWriter {
    buf: Vec<u8>,
    limit: usize,
}

impl io::Write for BoundedJsonWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let next = self
            .buf
            .len()
            .checked_add(data.len())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "body too large"))?;
        if next > self.limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "request body exceeds 64 MiB limit",
            ));
        }
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn prepare_body<'a>(
    method: &str,
    body: &'a FetchBody,
    headers: &mut Vec<(String, String)>,
) -> Result<Option<Cow<'a, [u8]>>, FetchError> {
    match body {
        FetchBody::None => Ok(None),
        FetchBody::Bytes(bytes) => {
            reject_body_on_get_or_head(method)?;
            if bytes.len() > MAX_REQUEST_BODY_BYTES {
                return Err(FetchError::InvalidOption {
                    reason: "request body exceeds 64 MiB limit",
                });
            }
            Ok(Some(Cow::Borrowed(bytes.as_slice())))
        }
        FetchBody::Text(text) => {
            reject_body_on_get_or_head(method)?;
            if text.len() > MAX_REQUEST_BODY_BYTES {
                return Err(FetchError::InvalidOption {
                    reason: "request body exceeds 64 MiB limit",
                });
            }
            Ok(Some(Cow::Borrowed(text.as_bytes())))
        }
        FetchBody::Json(value) => {
            reject_body_on_get_or_head(method)?;
            let mut writer = BoundedJsonWriter {
                buf: Vec::new(),
                limit: MAX_REQUEST_BODY_BYTES,
            };
            serde_json::to_writer(&mut writer, value).map_err(|err| {
                if err.is_io() {
                    FetchError::InvalidOption {
                        reason: "request body exceeds 64 MiB limit",
                    }
                } else {
                    FetchError::InvalidJson {
                        reason: err.to_string(),
                    }
                }
            })?;
            let serialized = writer.buf;
            if !has_header(headers, "content-type") {
                if headers.len() >= MAX_REQUEST_HEADERS {
                    return Err(FetchError::InvalidOption {
                        reason: "too many request headers (maximum is 256)",
                    });
                }
                let header_bytes: usize = headers.iter().map(|(k, v)| k.len() + v.len()).sum();
                let ct_bytes = "Content-Type".len() + "application/json; charset=utf-8".len();
                if header_bytes.saturating_add(ct_bytes) > MAX_REQUEST_HEADER_BYTES {
                    return Err(FetchError::InvalidOption {
                        reason: "request headers exceed 64 KiB limit",
                    });
                }
                headers.push((
                    "Content-Type".to_owned(),
                    "application/json; charset=utf-8".to_owned(),
                ));
            }
            Ok(Some(Cow::Owned(serialized)))
        }
    }
}

fn reject_body_on_get_or_head(method: &str) -> Result<(), FetchError> {
    if method == "GET" || method == "HEAD" {
        return Err(FetchError::InvalidOption {
            reason: "GET and HEAD requests must not carry a request body",
        });
    }
    Ok(())
}

fn build_agent(
    allow_private_ips: bool,
    deadline: Instant,
    timeout: Duration,
    user_agent: Option<&str>,
) -> ureq::Agent {
    // Deliberately use the pure-Rust `ring` provider (`rustls 0.23.48` deprecated it in favor of `aws-lc-rs`).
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
        // Explicit: never pick up ambient HTTP_PROXY / HTTPS_PROXY / ALL_PROXY.
        .proxy(None)
        .max_idle_connections(0)
        .max_idle_connections_per_host(0)
        .timeout_global(Some(timeout))
        .tls_config(tls_config)
        .accept("")
        .accept_encoding("")
        .user_agent(if user_agent.is_some() {
            DEFAULT_USER_AGENT
        } else {
            ""
        })
        .build();
    ureq::Agent::with_parts(
        config,
        ureq::unversioned::transport::DefaultConnector::default(),
        SsrfGuardResolver::new(allow_private_ips, deadline),
    )
}

#[allow(clippy::too_many_arguments)]
fn execute_with_redirects(
    agent: &ureq::Agent,
    mut current_url: Url,
    mut method: String,
    mut headers: Vec<(String, String)>,
    mut body: Option<Cow<'_, [u8]>>,
    max_redirects: usize,
    redirect_policy: RedirectPolicy,
    allow_private_ips: bool,
    deadline: Instant,
) -> Result<(ureq::http::Response<ureq::Body>, Url, bool), FetchError> {
    let mut redirects_followed: usize = 0;

    let result = loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break Err(FetchError::Timeout {
                url: redact_url(&current_url),
            });
        };
        if remaining.is_zero() {
            break Err(FetchError::Timeout {
                url: redact_url(&current_url),
            });
        }

        let mut builder = ureq::http::Request::builder()
            .method(method.as_str())
            .uri(current_url.as_str());
        for (name, value) in &headers {
            builder = builder.header(name.as_str(), value.as_str());
        }

        let call_result = match body.as_deref() {
            Some(bytes) => match builder.body(bytes) {
                Ok(req) => {
                    let req = agent
                        .configure_request(req)
                        .timeout_global(Some(remaining))
                        .build();
                    agent.run(req)
                }
                Err(err) => Err(ureq::Error::Http(err)),
            },
            None => match builder.body(()) {
                Ok(req) => {
                    let req = agent
                        .configure_request(req)
                        .timeout_global(Some(remaining))
                        .build();
                    agent.run(req)
                }
                Err(err) => Err(ureq::Error::Http(err)),
            },
        };

        let response = match call_result {
            Ok(resp) => resp,
            Err(err) => break Err(classify_ureq_error(err, &current_url, deadline)),
        };

        let status = response.status().as_u16();
        if is_redirect_status(status) {
            match redirect_policy {
                RedirectPolicy::Follow => {
                    if let Some(location) = response
                        .headers()
                        .get("location")
                        .and_then(|v| v.to_str().ok())
                    {
                        if redirects_followed >= max_redirects {
                            break Err(FetchError::TooManyRedirects {
                                url: redact_url(&current_url),
                                limit: max_redirects,
                            });
                        }

                        let next_url = match validate_redirect_url(
                            &current_url,
                            location,
                            allow_private_ips,
                        ) {
                            Ok(next) => next,
                            Err(err) => break Err(err),
                        };

                        if next_url.origin() != current_url.origin() {
                            headers.retain_mut(|(name, value)| {
                                if is_cross_origin_stripped_header(name)
                                    || name.eq_ignore_ascii_case("host")
                                {
                                    value.zeroize();
                                    false
                                } else {
                                    true
                                }
                            });
                        }

                        match status {
                            303 if method != "GET" && method != "HEAD" => {
                                method = "GET".to_owned();
                                body = None;
                                strip_body_headers(&mut headers);
                            }
                            301 | 302 if method == "POST" => {
                                method = "GET".to_owned();
                                body = None;
                                strip_body_headers(&mut headers);
                            }
                            _ => {}
                        }

                        current_url = next_url;
                        redirects_followed += 1;
                        continue;
                    }
                }
                RedirectPolicy::Manual => {
                    break Ok((response, current_url, redirects_followed > 0));
                }
                RedirectPolicy::Error => {
                    break Err(FetchError::Network {
                        url: redact_url(&current_url),
                        reason: "redirect disallowed by redirect policy",
                    });
                }
            }
        }

        break Ok((response, current_url, redirects_followed > 0));
    };

    for (name, value) in &mut headers {
        if is_sensitive_header_name(name) {
            value.zeroize();
        }
    }

    result
}

pub(crate) const fn is_redirect_status(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

pub(crate) fn strip_body_headers(headers: &mut Vec<(String, String)>) {
    headers.retain(|(name, _)| {
        !name.eq_ignore_ascii_case("content-length") && !name.eq_ignore_ascii_case("content-type")
    });
}

fn has_header(headers: &[(String, String)], target: &str) -> bool {
    headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case(target))
}

fn find_header<'a>(headers: &'a [(String, String)], target: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(target))
        .map(|(_, value)| value.as_str())
}

fn collect_response_headers(response: &ureq::http::Response<ureq::Body>) -> Vec<(String, String)> {
    let mut headers = Vec::new();
    for (name, value) in response.headers() {
        if let Ok(v) = value.to_str() {
            headers.push((name.as_str().to_owned(), v.to_owned()));
        }
    }
    headers
}

fn parse_content_length(response: &ureq::http::Response<ureq::Body>) -> Option<u64> {
    response
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
}

fn read_bounded_body(
    mut reader: impl Read,
    limit: usize,
    deadline: Instant,
    url: &Url,
) -> Result<Vec<u8>, FetchError> {
    let mut body = Vec::new();
    let mut chunk = [0u8; 16 * 1024];

    loop {
        if Instant::now() >= deadline {
            return Err(FetchError::Timeout {
                url: redact_url(url),
            });
        }
        let n = match reader.read(&mut chunk) {
            Ok(0) => return Ok(body),
            Ok(n) => n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) if is_timeout_io_error(&err) => {
                return Err(FetchError::Timeout {
                    url: redact_url(url),
                });
            }
            Err(_) => {
                return Err(FetchError::Network {
                    url: redact_url(url),
                    reason: "network I/O error while reading response body",
                });
            }
        };

        let next_len = body.len().checked_add(n).ok_or(FetchError::BodyTooLarge {
            url: redact_url(url),
            limit: limit as u64,
        })?;
        if next_len > limit {
            return Err(FetchError::BodyTooLarge {
                url: redact_url(url),
                limit: limit as u64,
            });
        }
        body.extend_from_slice(&chunk[..n]);
    }
}

fn classify_ureq_error(error: ureq::Error, url: &Url, deadline: Instant) -> FetchError {
    let redacted = redact_url(url);

    match error {
        ureq::Error::Io(io_err) => {
            let kind = io_err.kind();
            if kind == io::ErrorKind::PermissionDenied {
                return FetchError::SsrfBlocked { url: redacted };
            }
            if kind == io::ErrorKind::TimedOut
                || kind == io::ErrorKind::WouldBlock
                || Instant::now() >= deadline
            {
                return FetchError::Timeout { url: redacted };
            }
            FetchError::Network {
                url: redacted,
                reason: "network I/O error",
            }
        }
        ureq::Error::Timeout(ureq::Timeout::Resolve) => {
            if Instant::now() >= deadline {
                FetchError::Timeout { url: redacted }
            } else {
                FetchError::DnsTimeout { url: redacted }
            }
        }
        ureq::Error::Timeout(_) => FetchError::Timeout { url: redacted },
        ureq::Error::HostNotFound => {
            if Instant::now() >= deadline {
                FetchError::Timeout { url: redacted }
            } else {
                FetchError::Network {
                    url: redacted,
                    reason: "DNS resolution failed",
                }
            }
        }
        ureq::Error::BadUri(_) => FetchError::Network {
            url: redacted,
            reason: "invalid URL",
        },
        ureq::Error::RequireHttpsOnly(_) => FetchError::Network {
            url: redacted,
            reason: "non-HTTPS request refused",
        },
        ureq::Error::ConnectionFailed => FetchError::Network {
            url: redacted,
            reason: "connection failed",
        },
        ureq::Error::TooManyRedirects | ureq::Error::RedirectFailed => FetchError::Network {
            url: redacted,
            reason: "too many redirects",
        },
        ureq::Error::InvalidProxyUrl => FetchError::Network {
            url: redacted,
            reason: "invalid proxy URL",
        },
        ureq::Error::ConnectProxyFailed(_) => FetchError::Network {
            url: redacted,
            reason: "proxy connection failed",
        },
        ureq::Error::Protocol(_) => FetchError::Network {
            url: redacted,
            reason: "HTTP protocol error",
        },
        ureq::Error::LargeResponseHeader(_, _) => FetchError::Network {
            url: redacted,
            reason: "response headers exceed size limit",
        },
        ureq::Error::Tls(_)
        | ureq::Error::Pem(_)
        | ureq::Error::Rustls(_)
        | ureq::Error::TlsRequired => FetchError::Network {
            url: redacted,
            reason: "TLS connection failed",
        },
        ureq::Error::StatusCode(_)
        | ureq::Error::Http(_)
        | ureq::Error::BodyExceedsLimit(_)
        | ureq::Error::BodyStalled
        | ureq::Error::Other(_) => FetchError::Network {
            url: redacted,
            reason: "HTTP transport error",
        },
        _ => FetchError::Network {
            url: redacted,
            reason: "HTTP transport error",
        },
    }
}

fn is_timeout_io_error(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    ) || err
        .get_ref()
        .and_then(|src| src.downcast_ref::<ureq::Error>())
        .is_some_and(|ue| matches!(ue, ureq::Error::Timeout(_)))
}

fn validate_destination_upfront(
    dest_path: &Path,
    overwrite: bool,
) -> Result<(&Path, PathBuf), FetchError> {
    let encoded = dest_path.as_os_str().as_encoded_bytes();
    if encoded.is_empty() || encoded.contains(&0) {
        return Err(FetchError::InvalidOption {
            reason: "destination path must not be empty or contain NUL bytes",
        });
    }
    if encoded
        .last()
        .copied()
        .is_some_and(|b| b == b'/' || b == b'\\')
        || encoded == b"."
        || dest_path.file_name().is_none()
    {
        return Err(FetchError::InvalidOption {
            reason: "destination path must name a file",
        });
    }

    let parent = match dest_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };

    let parent_meta = std::fs::symlink_metadata(parent).map_err(map_io_error)?;
    if is_symlink_or_reparse(&parent_meta) || !parent_meta.is_dir() {
        return Err(FetchError::InvalidOption {
            reason: "destination parent directory must be a non-symlink directory",
        });
    }
    let parent_canon = std::fs::canonicalize(parent).map_err(map_io_error)?;

    match std::fs::symlink_metadata(dest_path) {
        Ok(meta) => {
            if !overwrite {
                return Err(FetchError::AlreadyExists);
            }
            if is_symlink_or_reparse(&meta) || meta.is_dir() {
                return Err(FetchError::InvalidOption {
                    reason: "destination path must not be a symlink, reparse point, or directory",
                });
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(map_io_error(err)),
    }

    Ok((parent, parent_canon))
}

fn verify_parent_dir(parent_dir: &Path, expected_canon: &Path) -> Result<(), FetchError> {
    let meta = std::fs::symlink_metadata(parent_dir).map_err(map_io_error)?;
    if is_symlink_or_reparse(&meta) || !meta.is_dir() {
        return Err(FetchError::InvalidOption {
            reason: "destination parent directory must be a non-symlink directory",
        });
    }
    let canon = std::fs::canonicalize(parent_dir).map_err(map_io_error)?;
    if canon != expected_canon {
        return Err(FetchError::InvalidOption {
            reason: "destination parent directory changed during download",
        });
    }
    Ok(())
}

fn commit_temp_file(
    guard: &mut TempFileGuard,
    dest_path: &Path,
    parent_dir: &Path,
    overwrite: bool,
) -> Result<(), FetchError> {
    if overwrite {
        match std::fs::symlink_metadata(dest_path) {
            Ok(meta) => {
                if is_symlink_or_reparse(&meta) || meta.is_dir() {
                    return Err(FetchError::InvalidOption {
                        reason: "destination path must not be a symlink, reparse point, or directory",
                    });
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(map_io_error(err)),
        }
        std::fs::rename(guard.path(), dest_path).map_err(map_io_error)?;
        guard.disarm();
    } else {
        match std::fs::hard_link(guard.path(), dest_path) {
            Ok(()) => {
                let _ = std::fs::remove_file(guard.path());
                guard.disarm();
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                return Err(FetchError::AlreadyExists);
            }
            Err(err) if err.kind() == io::ErrorKind::Unsupported => {
                match std::fs::symlink_metadata(dest_path) {
                    Ok(_) => return Err(FetchError::AlreadyExists),
                    Err(meta_err) if meta_err.kind() == io::ErrorKind::NotFound => {
                        std::fs::rename(guard.path(), dest_path).map_err(map_io_error)?;
                        guard.disarm();
                    }
                    Err(meta_err) => return Err(map_io_error(meta_err)),
                }
            }
            Err(err) => return Err(map_io_error(err)),
        }
    }

    #[cfg(unix)]
    if let Ok(dir) = File::open(parent_dir) {
        let _ = dir.sync_all();
    }
    #[cfg(not(unix))]
    let _ = parent_dir;

    Ok(())
}

/// RAII guard that removes the temporary download file if not disarmed.
struct TempFileGuard {
    path: PathBuf,
    active: bool,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, active: true }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn create_unique_temp_file(parent_dir: &Path) -> Result<(TempFileGuard, File), FetchError> {
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());

    for _ in 0..MAX_TEMP_CREATE_ATTEMPTS {
        let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent_dir.join(format!(".vael-fetch-{pid}-{nanos:x}-{seq}.part"));
        match open_create_new_nofollow(&candidate) {
            Ok(file) => return Ok((TempFileGuard::new(candidate), file)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(map_io_error(err)),
        }
    }

    Err(FetchError::Io {
        reason: "could not allocate unique temporary download file".to_owned(),
    })
}

fn open_create_new_nofollow(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let flags = o_nofollow_flag();
        let mode_flags = 0o600;
        let _ = mode_flags;
        opts.mode(0o600);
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

fn map_io_error(err: io::Error) -> FetchError {
    if err.kind() == io::ErrorKind::AlreadyExists {
        return FetchError::AlreadyExists;
    }
    FetchError::Io {
        reason: err.to_string(),
    }
}
