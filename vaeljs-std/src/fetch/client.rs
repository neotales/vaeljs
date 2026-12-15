//! Blocking HTTP fetch and streaming atomic download implementation.

use std::borrow::Cow;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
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

    let (agent, wire_status) = build_agent(
        opts.allow_private_ips,
        deadline,
        opts.timeout,
        opts.user_agent.as_deref(),
    );
    let (response, final_url, redirected) = execute_with_redirects(
        &agent,
        &wire_status,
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
    let status_text = wire_status_text(&wire_status, response.status());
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

    let (agent, wire_status) = build_agent(
        opts.allow_private_ips,
        deadline,
        opts.timeout,
        opts.user_agent.as_deref(),
    );
    let (response, final_url, _redirected) = execute_with_redirects(
        &agent,
        &wire_status,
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

/// Shared slot holding the wire reason phrase observed for the current hop.
///
/// `None` means no status line has been captured for the hop yet; `Some`
/// (including `Some("")`) is the exact reason phrase sent by the peer. Cleared
/// before every hop so a value can never leak across redirects.
type WireStatusSlot = Arc<Mutex<Option<String>>>;

/// Upper bound on a single status line. Only the status-line buffer is
/// bounded by this; response headers after a final status line are never
/// buffered or scanned.
const MAX_WIRE_STATUS_SCAN_BYTES: usize = 8 * 1024;

/// Upper bound on bytes skipped while discarding an interim (1xx) response's
/// headers, matching ureq's 64 KiB response-header limit. Interim header
/// bytes are counted, never buffered.
const MAX_INTERIM_HEADER_BYTES: usize = 64 * 1024;

/// Which part of a response the [`WireStatusObserver`] is consuming.
#[derive(Debug, Default, PartialEq, Eq)]
enum WireStatusPhase {
    /// Accumulating a single status line (bounded by
    /// [`MAX_WIRE_STATUS_SCAN_BYTES`]).
    #[default]
    StatusLine,
    /// Streaming-skip of an interim response's headers until the blank line.
    InterimHeaders,
}

/// Passively extracts the wire reason phrase from incoming response bytes.
///
/// ureq 3 returns an `http::Response`, which drops the peer's reason phrase,
/// so [`WireStatusObserver`] watches the plaintext byte stream that the
/// transport hands to ureq. As soon as a status line ends (first `\n`, with
/// an optional preceding `\r` stripped — matching httparse's LF/CRLF and
/// mixed line endings), a non-interim status (including 101) records its
/// reason phrase immediately, however large the following headers are.
/// Interim 1xx responses (100, 102..=199) have their headers skipped in a
/// streaming state machine (counted up to 64 KiB, never buffered) until the
/// blank line, then the next status line is read. It never modifies or
/// delays bytes.
#[derive(Debug, Default)]
struct WireStatusObserver {
    /// The current status line being accumulated (only this is buffered).
    pending: Vec<u8>,
    /// Set once the final reason phrase was recorded or the scan gave up.
    done: bool,
    phase: WireStatusPhase,
    /// Interim header bytes consumed for the current interim response.
    interim_bytes: usize,
    /// Whether the next interim-header byte starts a new line.
    interim_at_line_start: bool,
    /// A `\r` was seen as the first byte of an interim header line; a
    /// following `\n` makes it the blank line terminating the headers.
    interim_cr_pending: bool,
}

impl WireStatusObserver {
    /// Feed newly received plaintext bytes. A final status line stores its
    /// wire reason phrase in `slot` as soon as its terminating `\n` arrives;
    /// interim responses are skipped through their blank line.
    fn feed(&mut self, bytes: &[u8], slot: &WireStatusSlot) {
        let mut i = 0;
        while i < bytes.len() && !self.done {
            match self.phase {
                WireStatusPhase::StatusLine => {
                    if let Some(rel) = bytes[i..].iter().position(|&b| b == b'\n') {
                        let line_end = i + rel;
                        if self.pending.len() + (line_end - i) > MAX_WIRE_STATUS_SCAN_BYTES {
                            self.done = true;
                            self.pending.clear();
                            return;
                        }
                        self.pending.extend_from_slice(&bytes[i..line_end]);
                        i = line_end + 1;
                        let line = std::mem::take(&mut self.pending);
                        let Some((code, reason)) = parse_status_line(&line) else {
                            self.done = true;
                            return;
                        };
                        if (100..=199).contains(&code) && code != 101 {
                            self.phase = WireStatusPhase::InterimHeaders;
                            self.interim_bytes = 0;
                            self.interim_at_line_start = true;
                            self.interim_cr_pending = false;
                            continue;
                        }
                        match slot.lock() {
                            Ok(mut guard) => *guard = Some(reason),
                            Err(poisoned) => *poisoned.into_inner() = Some(reason),
                        }
                        self.done = true;
                        return;
                    }
                    if self.pending.len() + (bytes.len() - i) > MAX_WIRE_STATUS_SCAN_BYTES {
                        self.done = true;
                        self.pending.clear();
                        return;
                    }
                    self.pending.extend_from_slice(&bytes[i..]);
                    return;
                }
                WireStatusPhase::InterimHeaders => {
                    let byte = bytes[i];
                    i += 1;
                    self.interim_bytes += 1;
                    if self.interim_bytes > MAX_INTERIM_HEADER_BYTES {
                        self.done = true;
                        return;
                    }
                    if self.interim_cr_pending {
                        self.interim_cr_pending = false;
                        if byte == b'\n' {
                            // Blank line (`\r\n` at line start, possibly
                            // after an LF-terminated previous line): the
                            // interim headers are done.
                            self.phase = WireStatusPhase::StatusLine;
                            self.interim_bytes = 0;
                            self.interim_at_line_start = false;
                        } else {
                            self.interim_at_line_start = false;
                        }
                        continue;
                    }
                    if self.interim_at_line_start && byte == b'\r' {
                        self.interim_cr_pending = true;
                        continue;
                    }
                    if self.interim_at_line_start && byte == b'\n' {
                        // Blank line (LF-only): interim headers are done.
                        self.phase = WireStatusPhase::StatusLine;
                        self.interim_bytes = 0;
                        self.interim_at_line_start = false;
                        continue;
                    }
                    self.interim_at_line_start = byte == b'\n';
                }
            }
        }
    }
}

/// Parse `HTTP/x.y <code>[ <reason>]` from a single status line (without its
/// terminating `\n`; an optional trailing `\r` is stripped, matching
/// httparse's acceptance of CRLF, LF-only, and mixed line endings),
/// returning the numeric code and the lossy-UTF-8 reason phrase (possibly
/// empty when the status line carries no reason at all).
fn parse_status_line(line: &[u8]) -> Option<(u16, String)> {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let mut parts = line.splitn(3, |b| *b == b' ');
    let version = parts.next()?;
    if !version.starts_with(b"HTTP/") {
        return None;
    }
    let code_bytes = parts.next()?;
    let code: u16 = std::str::from_utf8(code_bytes).ok()?.parse().ok()?;
    let reason = parts.next().unwrap_or(&[]);
    Some((code, String::from_utf8_lossy(reason).into_owned()))
}

/// [`ureq::unversioned::transport::Transport`] decorator that forwards every
/// call to the wrapped transport while copying each freshly read input chunk
/// into owned buffers so [`WireStatusObserver`] can scan it.
///
/// The wrapped transport's buffers are drained into `buffers` after every
/// `await_input`, and outgoing bytes are copied into the wrapped transport
/// before `transmit_output`; the peer-visible byte stream is unchanged.
#[derive(Debug)]
struct ObservingTransport {
    inner: Box<dyn ureq::unversioned::transport::Transport>,
    buffers: ureq::unversioned::transport::LazyBuffers,
    observer: WireStatusObserver,
    slot: WireStatusSlot,
}

impl ObservingTransport {
    /// Append `bytes` to the owned input buffers, growing the underlying
    /// buffer through `tmp_and_output` when no free space is available.
    fn append_input(&mut self, bytes: &[u8]) {
        use ureq::unversioned::transport::Buffers as _;
        let mut rest = bytes;
        while !rest.is_empty() {
            let copied = {
                let free = self.buffers.input_append_buf();
                let n = rest.len().min(free.len());
                free[..n].copy_from_slice(&rest[..n]);
                n
            };
            if copied == 0 {
                // `LazyBuffers::tmp_and_output` grows the input buffer when
                // fewer than 10 KiB are free; use it to guarantee progress.
                let _ = self.buffers.tmp_and_output();
                continue;
            }
            self.buffers.input_appended(copied);
            rest = &rest[copied..];
        }
    }
}

impl ureq::unversioned::transport::Transport for ObservingTransport {
    fn buffers(&mut self) -> &mut dyn ureq::unversioned::transport::Buffers {
        &mut self.buffers
    }

    fn transmit_output(
        &mut self,
        amount: usize,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<(), ureq::Error> {
        use ureq::unversioned::transport::Buffers as _;
        self.inner.buffers().output()[..amount].copy_from_slice(&self.buffers.output()[..amount]);
        self.inner.transmit_output(amount, timeout)
    }

    fn await_input(
        &mut self,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<bool, ureq::Error> {
        let progress = self.inner.await_input(timeout)?;
        let fresh: Vec<u8> = self.inner.buffers().input().to_vec();
        if !fresh.is_empty() {
            let read = fresh.len();
            self.append_input(&fresh);
            self.observer.feed(&fresh, &self.slot);
            self.inner.buffers().input_consume(read);
        }
        Ok(progress)
    }

    fn is_open(&mut self) -> bool {
        self.inner.is_open()
    }

    fn is_tls(&self) -> bool {
        self.inner.is_tls()
    }
}

/// Connector decorator around [`ureq::unversioned::transport::DefaultConnector`]
/// that wraps every established connection in an [`ObservingTransport`]
/// reporting to `slot`.
#[derive(Debug)]
struct ObservingConnector {
    inner: ureq::unversioned::transport::DefaultConnector,
    slot: WireStatusSlot,
}

impl ureq::unversioned::transport::Connector<()> for ObservingConnector {
    type Out = ObservingTransport;

    fn connect(
        &self,
        details: &ureq::unversioned::transport::ConnectionDetails,
        chained: Option<()>,
    ) -> Result<Option<Self::Out>, ureq::Error> {
        let transport = self.inner.connect(details, chained)?;
        slot_clear(&self.slot);
        Ok(transport.map(|inner| ObservingTransport {
            inner,
            buffers: ureq::unversioned::transport::LazyBuffers::new(
                details.config.input_buffer_size(),
                details.config.output_buffer_size(),
            ),
            observer: WireStatusObserver::default(),
            slot: Arc::clone(&self.slot),
        }))
    }
}

/// Clear the per-hop wire status slot, ignoring poisoning.
fn slot_clear(slot: &WireStatusSlot) {
    match slot.lock() {
        Ok(mut guard) => *guard = None,
        Err(poisoned) => *poisoned.into_inner() = None,
    }
}

/// Resolve the response text for display: the observed wire reason phrase
/// when a status line was captured for this hop, otherwise the canonical
/// reason for the code (empty for unknown codes).
fn wire_status_text(slot: &WireStatusSlot, status: ureq::http::StatusCode) -> String {
    let observed = match slot.lock() {
        Ok(guard) => guard.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    };
    observed.unwrap_or_else(|| status.canonical_reason().unwrap_or("").to_owned())
}

/// Decode a response header value with UTF-8 (lossy) semantics.
///
/// `HeaderValue::to_str` rejects any byte >= 0x80, which would silently drop
/// valid UTF-8 values such as `café`; the bytes are decoded lossily instead,
/// matching the previous ureq 2 behaviour for non-ASCII values.
fn header_value_to_string(value: &ureq::http::HeaderValue) -> String {
    String::from_utf8_lossy(value.as_bytes()).into_owned()
}

fn build_agent(
    allow_private_ips: bool,
    deadline: Instant,
    timeout: Duration,
    user_agent: Option<&str>,
) -> (ureq::Agent, WireStatusSlot) {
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
    let wire_status: WireStatusSlot = Arc::new(Mutex::new(None));
    let agent = ureq::Agent::with_parts(
        config,
        ObservingConnector {
            inner: ureq::unversioned::transport::DefaultConnector::default(),
            slot: Arc::clone(&wire_status),
        },
        SsrfGuardResolver::new(allow_private_ips, deadline),
    );
    (agent, wire_status)
}

#[allow(clippy::too_many_arguments)]
fn execute_with_redirects(
    agent: &ureq::Agent,
    wire_status: &WireStatusSlot,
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

        slot_clear(wire_status);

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
                        .map(header_value_to_string)
                    {
                        if redirects_followed >= max_redirects {
                            break Err(FetchError::TooManyRedirects {
                                url: redact_url(&current_url),
                                limit: max_redirects,
                            });
                        }

                        let next_url =
                            match validate_redirect_url(&current_url, &location, allow_private_ips)
                            {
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
        headers.push((name.as_str().to_owned(), header_value_to_string(value)));
    }
    headers
}

fn parse_content_length(response: &ureq::http::Response<ureq::Body>) -> Option<u64> {
    response
        .headers()
        .get("content-length")
        .map(header_value_to_string)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn slot_value(slot: &WireStatusSlot) -> Option<String> {
        slot.lock().unwrap().clone()
    }

    #[test]
    fn observer_records_custom_and_unknown_reasons() {
        let slot: WireStatusSlot = Arc::new(Mutex::new(None));
        let mut observer = WireStatusObserver::default();
        observer.feed(b"HTTP/1.1 200 Custom\r\nContent-Length: 0\r\n\r\n", &slot);
        assert_eq!(slot_value(&slot).as_deref(), Some("Custom"));

        let slot: WireStatusSlot = Arc::new(Mutex::new(None));
        let mut observer = WireStatusObserver::default();
        observer.feed(b"HTTP/1.1 299 Weird\r\nContent-Length: 0\r\n\r\n", &slot);
        assert_eq!(slot_value(&slot).as_deref(), Some("Weird"));
    }

    #[test]
    fn observer_records_empty_reason_and_skips_interim_responses() {
        let slot: WireStatusSlot = Arc::new(Mutex::new(None));
        let mut observer = WireStatusObserver::default();
        observer.feed(b"HTTP/1.1 200\r\nContent-Length: 0\r\n\r\n", &slot);
        assert_eq!(slot_value(&slot), Some(String::new()));

        // Interim 100 split across feeds, final chunk also split mid-line.
        let slot: WireStatusSlot = Arc::new(Mutex::new(None));
        let mut observer = WireStatusObserver::default();
        observer.feed(b"HTTP/1.1 100 Continue\r\n\r", &slot);
        assert_eq!(slot_value(&slot), None);
        observer.feed(b"\nHTTP/1.1 200 Cus", &slot);
        observer.feed(b"tom\r\nContent-Length: 0\r\n\r\n", &slot);
        assert_eq!(slot_value(&slot).as_deref(), Some("Custom"));
    }

    #[test]
    fn observer_records_reason_at_status_line_before_large_headers() {
        // The reason is captured as soon as the status line ends, without
        // waiting for (or buffering) any of the following header block.
        let slot: WireStatusSlot = Arc::new(Mutex::new(None));
        let mut observer = WireStatusObserver::default();
        observer.feed(b"HTTP/1.1 200 Custom\r\nX-Pad: ", &slot);
        assert_eq!(slot_value(&slot).as_deref(), Some("Custom"));
        assert!(observer.done);
        observer.feed(&vec![b'x'; 20 * 1024], &slot);
        assert_eq!(slot_value(&slot).as_deref(), Some("Custom"));
    }

    #[test]
    fn observer_handles_lf_only_and_mixed_line_endings() {
        let slot: WireStatusSlot = Arc::new(Mutex::new(None));
        let mut observer = WireStatusObserver::default();
        observer.feed(b"HTTP/1.1 200 Custom\nContent-Length: 0\n\n", &slot);
        assert_eq!(slot_value(&slot).as_deref(), Some("Custom"));

        // LF-only interim response, then an LF-only final response.
        let slot: WireStatusSlot = Arc::new(Mutex::new(None));
        let mut observer = WireStatusObserver::default();
        observer.feed(b"HTTP/1.1 100 Continue\n\nHTTP/1.1 200 Custom\n", &slot);
        assert_eq!(slot_value(&slot).as_deref(), Some("Custom"));

        // CRLF interim headers after an LF interim status line, split at
        // the `\r` of the blank line.
        let slot: WireStatusSlot = Arc::new(Mutex::new(None));
        let mut observer = WireStatusObserver::default();
        observer.feed(b"HTTP/1.1 103 Early Hints\nLink: </style.css>\r", &slot);
        assert_eq!(slot_value(&slot), None);
        observer.feed(b"\n\r", &slot);
        assert_eq!(slot_value(&slot), None);
        observer.feed(b"\nHTTP/1.1 200 Custom\r\nContent-Length: 0\r\n\r\n", &slot);
        assert_eq!(slot_value(&slot).as_deref(), Some("Custom"));
    }

    #[test]
    fn observer_gives_up_past_the_scan_bound() {
        let slot: WireStatusSlot = Arc::new(Mutex::new(None));
        let mut observer = WireStatusObserver::default();
        observer.feed(&vec![b'x'; MAX_WIRE_STATUS_SCAN_BYTES + 1], &slot);
        assert!(observer.done);
        assert_eq!(slot_value(&slot), None);
        // Later bytes cannot resurrect the scan.
        observer.feed(b"HTTP/1.1 200 Custom\r\n\r\n", &slot);
        assert_eq!(slot_value(&slot), None);
    }

    #[test]
    fn observer_skips_large_interim_headers_in_small_chunks() {
        // ~50 KiB of interim headers (well past the 8 KiB status-line scan
        // bound, within the 64 KiB interim cap), fed in small chunks with
        // the blank-line delimiter split across feeds: `\r`|`\n` for CRLF
        // and the final `\n` on its own for LF-only.
        for (interim_prefix, interim_suffix) in [
            ("HTTP/1.1 100 Continue\r\n", "\r\n\r\n"),
            ("HTTP/1.1 100 Continue\n", "\n\n"),
        ] {
            let header_prefix = "X-Pad: ";
            let pad_len = 50 * 1024 - header_prefix.len() - interim_suffix.len();
            let mut interim = interim_prefix.as_bytes().to_vec();
            interim.extend_from_slice(header_prefix.as_bytes());
            interim.extend_from_slice(&vec![b'x'; pad_len]);
            interim.extend_from_slice(interim_suffix.as_bytes());
            assert_eq!(interim.len() - interim_prefix.len(), 50 * 1024);

            let slot: WireStatusSlot = Arc::new(Mutex::new(None));
            let mut observer = WireStatusObserver::default();
            // Everything except the final blank-line byte, in small chunks.
            // Interim header bytes are counted, never buffered, so the
            // status-line buffer stays tiny throughout.
            let split = interim.len() - 1;
            for chunk in interim[..split].chunks(113) {
                observer.feed(chunk, &slot);
                assert!(
                    observer.pending.len() <= 128,
                    "interim headers must not be buffered: pending = {} bytes",
                    observer.pending.len()
                );
                assert_eq!(slot_value(&slot), None);
            }
            // The final blank-line byte alone completes the interim headers
            // but must not capture a status.
            observer.feed(&interim[split..], &slot);
            assert_eq!(slot_value(&slot), None);
            assert!(observer.pending.is_empty());
            for chunk in b"HTTP/1.1 200 Custom\r\nContent-Length: 0\r\n\r\n".chunks(7) {
                observer.feed(chunk, &slot);
            }
            assert_eq!(slot_value(&slot).as_deref(), Some("Custom"));
        }
    }

    #[test]
    fn observer_gives_up_on_interim_headers_past_the_cap() {
        // An interim header block exceeding MAX_INTERIM_HEADER_BYTES stops
        // the scan cleanly: no stale status is captured from the final
        // response that follows.
        let slot: WireStatusSlot = Arc::new(Mutex::new(None));
        let mut observer = WireStatusObserver::default();
        let mut bytes = b"HTTP/1.1 100 Continue\r\n".to_vec();
        bytes.extend_from_slice(b"X-Pad: ");
        bytes.extend_from_slice(&vec![b'x'; MAX_INTERIM_HEADER_BYTES + 1024]);
        bytes.extend_from_slice(b"\r\n\r\nHTTP/1.1 200 Custom\r\nContent-Length: 0\r\n\r\n");
        for chunk in bytes.chunks(1024) {
            observer.feed(chunk, &slot);
            assert!(
                observer.pending.len() <= 128,
                "interim headers must not be buffered: pending = {} bytes",
                observer.pending.len()
            );
        }
        assert!(observer.done);
        assert_eq!(slot_value(&slot), None);
        // Later bytes cannot resurrect the scan.
        observer.feed(b"HTTP/1.1 200 Custom\r\nContent-Length: 0\r\n\r\n", &slot);
        assert_eq!(slot_value(&slot), None);
    }

    #[test]
    fn header_values_decode_utf8_lossily() {
        let value = ureq::http::HeaderValue::from_bytes("café".as_bytes()).unwrap();
        assert_eq!(header_value_to_string(&value), "café");
    }
}
