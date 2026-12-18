//! Blocking HTTP fetch and streaming atomic download implementation.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::os::fd::AsFd as _;

use rustls_pki_types::pem::PemObject as _;
use sha2::{Digest, Sha256};
use url::Url;
use zeroize::{Zeroize, Zeroizing};

use crate::fetch::error::FetchError;
use crate::fetch::security::{
    DeadlineBind, SsrfGuardResolver, constant_time_eq_32, format_sha256_hex,
    is_cross_origin_stripped_header, is_forbidden_framing_header, is_sensitive_header_name,
    normalize_method, parse_expected_sha256, redact_url, validate_and_prepare_initial_url,
    validate_bearer_token, validate_download_max_bytes, validate_header_name,
    validate_header_value, validate_max_redirects, validate_max_response_bytes,
    validate_redirect_url, validate_timeout, validate_user_agent,
};
use crate::fetch::types::{
    DEFAULT_USER_AGENT, DOWNLOAD_CHUNK_BYTES, DownloadOptions, DownloadProgress, DownloadResult,
    FetchBody, FetchByteBudget, FetchByteReservation, FetchMemoryBudget, FetchOptions,
    FetchRequest, FetchResponse, MAX_REQUEST_BODY_BYTES, MAX_REQUEST_HEADER_BYTES,
    MAX_REQUEST_HEADERS, RedirectPolicy,
};

/// Accumulates all-or-nothing charges against an optional isolate byte budget.
pub(crate) struct BudgetLedger {
    budget: Option<Arc<FetchByteBudget>>,
    hold: Option<FetchByteReservation>,
}

impl BudgetLedger {
    pub(crate) fn new(budget: Option<&Arc<FetchByteBudget>>) -> Self {
        Self {
            budget: budget.cloned(),
            hold: None,
        }
    }

    fn charge(&mut self, bytes: usize) -> Result<(), FetchError> {
        if bytes == 0 {
            return Ok(());
        }
        let Some(budget) = &self.budget else {
            return Ok(());
        };
        let extra = budget.try_reserve(bytes)?;
        if let Some(existing) = &mut self.hold {
            existing.merge(extra);
        } else {
            self.hold = Some(extra);
        }
        Ok(())
    }

    fn take(self) -> Option<FetchByteReservation> {
        self.hold
    }
}

/// [`FetchMemoryBudget`] adapter charging buffered-Brotli decompression
/// workspace (allocator cells) against the isolate [`FetchByteBudget`].
/// Each cell's reservation is held in a side list and released (dropped)
/// by the matching [`FetchMemoryBudget::release`] call, which the Brotli
/// cell drop path issues only after the cell storage itself is freed.
struct FetchByteBudgetBrotliAdapter {
    budget: Arc<FetchByteBudget>,
    reservations: Mutex<Vec<FetchByteReservation>>,
}

impl FetchByteBudgetBrotliAdapter {
    fn new(budget: Arc<FetchByteBudget>) -> Self {
        Self {
            budget,
            reservations: Mutex::new(Vec::new()),
        }
    }
}

impl FetchMemoryBudget for FetchByteBudgetBrotliAdapter {
    fn try_reserve(&self, bytes: usize) -> bool {
        match self.budget.try_reserve(bytes) {
            Ok(reservation) => {
                self.reservations
                    .lock()
                    .unwrap_or_else(|err| err.into_inner())
                    .push(reservation);
                true
            }
            Err(_) => false,
        }
    }

    fn release(&self, bytes: usize) {
        let reservation = {
            let mut guard = self
                .reservations
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            guard
                .iter()
                .position(|held| held.bytes() == bytes)
                .map(|idx| guard.remove(idx))
        };
        drop(reservation);
    }
}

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
    fetch_sync_cancellable(url, opts, None, None)
}

/// [`fetch_sync`] with a cooperative cancel flag checked before connect, on
/// every redirect hop, during DNS, and between body-read slices.
///
/// # Errors
///
/// Same as [`fetch_sync`], plus [`FetchError::Cancelled`] when `cancel` is set.
pub fn fetch_sync_cancellable(
    url: &str,
    opts: &FetchOptions,
    cancel: Option<&Arc<AtomicBool>>,
    byte_budget: Option<&Arc<FetchByteBudget>>,
) -> Result<FetchResponse, FetchError> {
    fetch_sync_cancellable_with_deadline(url, opts, cancel, byte_budget, None)
}

/// [`fetch_sync_cancellable`] with a caller-supplied ABSOLUTE request
/// deadline, for host bindings that queue work before running it
/// (Lite admission queues the request on the JS thread first): the
/// deadline must start at JS invocation time, before queueing, so
/// queue wait counts against `opts.timeout` instead of extending it.
/// `opts.timeout` is still validated. When `deadline` is `None`, the
/// deadline is `now + opts.timeout` as in [`fetch_sync_cancellable`].
///
/// # Errors
///
/// Same as [`fetch_sync_cancellable`].
pub fn fetch_sync_cancellable_with_deadline(
    url: &str,
    opts: &FetchOptions,
    cancel: Option<&Arc<AtomicBool>>,
    byte_budget: Option<&Arc<FetchByteBudget>>,
    deadline: Option<Instant>,
) -> Result<FetchResponse, FetchError> {
    if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Err(FetchError::Cancelled);
    }
    let _cancel_bind = crate::fetch::security::CancelBind::install(cancel);
    let method = normalize_method(&opts.method)?;
    let validated_deadline = validate_timeout(opts.timeout)?;
    let deadline = deadline.unwrap_or(validated_deadline);
    let _deadline_bind = DeadlineBind::install(deadline);
    validate_max_response_bytes(opts.max_response_bytes)?;
    validate_max_redirects(opts.max_redirects)?;

    let mut active_headers = prepare_headers(
        &opts.headers,
        opts.bearer_token.as_deref().map(String::as_str),
        opts.user_agent.as_deref(),
    )?;

    let mut body_ledger = BudgetLedger::new(byte_budget);
    let body_bytes = prepare_body(&method, &opts.body, &mut active_headers, &mut body_ledger)?;
    let initial_url = validate_and_prepare_initial_url(url, &opts.query, opts.allow_private_ips)?;
    validate_proxy_destination(
        opts.proxy.as_deref(),
        &initial_url,
        opts.allow_private_ips,
        deadline,
    )?;

    let (agent, wire_status) = build_agent(opts, deadline)?;
    let plain_agent = agent_without_client_auth(opts, deadline)?;
    let _wire_bind = WireBind::install(&wire_status);
    let (response, final_url, redirected) = execute_with_redirects(
        &agent,
        plain_agent.as_ref(),
        &wire_status,
        initial_url,
        method.clone(),
        active_headers,
        body_bytes,
        opts.max_redirects,
        opts.redirect,
        opts.allow_private_ips,
        opts.allow_insecure_redirects,
        opts.proxy.as_deref(),
        deadline,
        cancel.map(Arc::as_ref),
    )?;

    let status = response.status().as_u16();
    let status_text = wire_status_text(&wire_status, response.status());
    let mut headers = collect_response_headers(&response);

    if response_can_carry_body(&method, status)
        && let Some(declared) = parse_content_length(&response)
        && declared > opts.max_response_bytes as u64
    {
        return Err(FetchError::BodyTooLarge {
            url: redact_url(&final_url),
            limit: opts.max_response_bytes as u64,
        });
    }

    // Bodyless responses keep representation headers verbatim: do not decode
    // `Content-Encoding` or rewrite `Content-Length`.
    let (body, decoded, body_hold) = if response_can_carry_body(&method, status) {
        let (wire_body, wire_hold) = read_bounded_body(
            response.into_body().into_reader(),
            opts.max_response_bytes,
            deadline,
            &final_url,
            cancel.map(Arc::as_ref),
            byte_budget,
        )?;
        decode_if_needed(
            &headers,
            wire_body,
            wire_hold,
            opts.max_response_bytes,
            &final_url,
            byte_budget,
            deadline,
        )?
    } else {
        (Vec::new(), false, None)
    };
    if decoded {
        rewrite_decoded_headers(&mut headers, body.len());
    }

    Ok(FetchResponse {
        status,
        status_text,
        ok: (200..=299).contains(&status),
        url: final_url.to_string(),
        redirected,
        headers,
        body,
        body_hold,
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

/// Re-checks cancellation and the absolute deadline; used before the final
/// EOF progress callback, before flush/sync, and right before commit so an
/// expired or cancelled download can never commit to the destination.
fn check_download_still_live(
    cancel: Option<&Arc<AtomicBool>>,
    deadline: Instant,
    redacted: &str,
) -> Result<(), FetchError> {
    if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Err(FetchError::Io {
            reason: "download cancelled".to_owned(),
        });
    }
    if Instant::now() >= deadline {
        return Err(FetchError::Timeout {
            url: redacted.to_owned(),
        });
    }
    Ok(())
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
    cancel: Option<&Arc<AtomicBool>>,
    on_progress: Option<&mut dyn FnMut(DownloadProgress) -> Result<(), FetchError>>,
) -> Result<DownloadResult, FetchError> {
    download_sync_cancellable_with_budget(url, dest_path, opts, cancel, None, on_progress)
}

/// [`download_sync_cancellable`] charging download decoding workspace
/// (buffered Brotli allocator cells) against the caller's isolate
/// [`FetchByteBudget`] when one is supplied.
///
/// # Errors
///
/// Same as [`download_sync_cancellable`], plus budget-limit failures from
/// decoder workspace accounting.
pub fn download_sync_cancellable_with_budget(
    url: &str,
    dest_path: &Path,
    opts: &DownloadOptions,
    cancel: Option<&Arc<AtomicBool>>,
    byte_budget: Option<&Arc<FetchByteBudget>>,
    on_progress: Option<&mut dyn FnMut(DownloadProgress) -> Result<(), FetchError>>,
) -> Result<DownloadResult, FetchError> {
    download_sync_cancellable_with_budget_and_deadline(
        url,
        dest_path,
        opts,
        cancel,
        byte_budget,
        on_progress,
        None,
    )
}

/// [`download_sync_cancellable_with_budget`] with a caller-supplied
/// ABSOLUTE deadline, for host bindings that queue the download
/// before running it (the Lite async download worker): the deadline
/// must start at JS invocation time, before queueing, so queue wait
/// counts against `opts.timeout` instead of extending it.
/// `opts.timeout` is still validated. When `deadline` is `None`, the
/// deadline is `now + opts.timeout` as in
/// [`download_sync_cancellable_with_budget`].
///
/// # Errors
///
/// Same as [`download_sync_cancellable_with_budget`].
pub fn download_sync_cancellable_with_budget_and_deadline(
    url: &str,
    dest_path: &Path,
    opts: &DownloadOptions,
    cancel: Option<&Arc<AtomicBool>>,
    byte_budget: Option<&Arc<FetchByteBudget>>,
    mut on_progress: Option<&mut dyn FnMut(DownloadProgress) -> Result<(), FetchError>>,
    deadline: Option<Instant>,
) -> Result<DownloadResult, FetchError> {
    let validated_deadline = validate_timeout(opts.timeout)?;
    let deadline = deadline.unwrap_or(validated_deadline);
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
    let _cancel_bind = crate::fetch::security::CancelBind::install(cancel);
    let _deadline_bind = DeadlineBind::install(deadline);

    // Deadline/cancellation gate BEFORE creating the temporary staging
    // file: an already-expired or cancelled download must not create
    // (and then immediately unlink) a temp file on disk.
    if cancel.is_some_and(|flag| flag.load(Ordering::Acquire))
        || crate::fetch::security::bound_is_cancelled()
    {
        return Err(FetchError::Cancelled);
    }
    if Instant::now() >= deadline {
        return Err(FetchError::Timeout {
            url: redact_url(&initial_url),
        });
    }

    // Anchor the destination parent (and create the temp file inside it)
    // BEFORE proxy DNS / any network I/O, so the parent identity is pinned
    // for the whole download and a later path swap cannot redirect the
    // commit. The guard is bound before the file handle so the handle
    // closes before `TempFileGuard::drop` unlinks on early error returns.
    //
    // Recheck deadline/cancellation AFTER that parent anchoring and
    // RIGHT BEFORE the staging file is created on disk: the anchor
    // path above (destination validation) can itself take time, and
    // an expired/cancelled download must not create the temp file
    // only to unlink it again.
    if crate::fetch::security::bound_is_cancelled() {
        return Err(FetchError::Cancelled);
    }
    let redacted_initial_url = redact_url(&initial_url);
    check_download_still_live(cancel, deadline, &redacted_initial_url)?;
    let (mut guard, mut file) = create_unique_temp_file(
        parent_dir,
        &parent_canon,
        opts.overwrite,
        Some(deadline),
        &redacted_initial_url,
    )?;

    validate_proxy_destination(
        opts.proxy.as_deref(),
        &initial_url,
        opts.allow_private_ips,
        deadline,
    )?;

    let (agent, wire_status) = build_agent_for_download(opts, deadline)?;
    let plain_agent = download_agent_without_client_auth(opts, deadline)?;
    let _wire_bind = WireBind::install(&wire_status);
    let (response, final_url, _redirected) = execute_with_redirects(
        &agent,
        plain_agent.as_ref(),
        &wire_status,
        initial_url,
        "GET".to_owned(),
        active_headers,
        None,
        opts.max_redirects,
        opts.redirect,
        opts.allow_private_ips,
        opts.allow_insecure_redirects,
        opts.proxy.as_deref(),
        deadline,
        cancel.map(Arc::as_ref),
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

    let mut hasher = Sha256::new();
    let mut bytes_written: u64 = 0;
    let redacted_final = redact_url(&final_url);
    let codings = if response_can_carry_body("GET", status) {
        crate::fetch::decode::parse_content_encodings_strict(&response_headers, &redacted_final)?
    } else {
        None
    };
    let decode_limit = usize::try_from(opts.max_bytes).unwrap_or(usize::MAX);
    // Charge download Brotli workspace against the isolate budget too.
    let external_budget: Option<Arc<dyn FetchMemoryBudget>> = byte_budget.map(|budget| {
        Arc::new(FetchByteBudgetBrotliAdapter::new(Arc::clone(budget)))
            as Arc<dyn FetchMemoryBudget>
    });
    let mut decoder = match codings {
        Some(list) => Some(crate::fetch::decode::ContentDecoderPipeline::new(
            &list,
            Vec::new(),
            decode_limit,
            redacted_final,
            external_budget,
        )?),
        None => None,
    };

    {
        // Borrow (never move) the temp handle so it stays alive through
        // commit-time identity verification and, for `O_TMPFILE`, the
        // `/proc/self/fd` linkat.
        let file = &mut file;
        // Bodyless responses (204/205 within the 2xx gate; HEAD/1xx/304 are
        // already excluded by method/status handling) carry no wire body:
        // skip reading entirely and commit the empty temp file as-is.
        let bodyless = !response_can_carry_body("GET", status);
        if !bodyless {
            let mut reader = response.into_body().into_reader();
            let mut buf = vec![0u8; DOWNLOAD_CHUNK_BYTES];

            // Helper enforced inline below: deadline + cancellation are
            // re-checked before every wire read and every decoded chunk.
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

                // Drain ALL decoded output already producible from buffered
                // wire input BEFORE reading another wire chunk. A single
                // compressed chunk can expand 1000:1, so reading the next
                // wire chunk while output is pending would grow retained
                // RAM with the total compressed size instead of O(chunk).
                if let Some(decoder) = decoder.as_mut() {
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
                        if !decoder.has_pending_work() {
                            break;
                        }
                        let (produced, _done) =
                            decoder.drain_with_eof(false, DOWNLOAD_CHUNK_BYTES)?;
                        if produced.is_empty() {
                            break;
                        }
                        let next_written = bytes_written.checked_add(produced.len() as u64).ok_or(
                            FetchError::BodyTooLarge {
                                url: redact_url(&final_url),
                                limit: opts.max_bytes,
                            },
                        )?;
                        if next_written > opts.max_bytes {
                            return Err(FetchError::BodyTooLarge {
                                url: redact_url(&final_url),
                                limit: opts.max_bytes,
                            });
                        }
                        file.write_all(&produced).map_err(map_io_error)?;
                        hasher.update(&produced);
                        bytes_written = next_written;
                        if let Some(cb) = on_progress.as_deref_mut() {
                            cb(DownloadProgress {
                                bytes_written,
                                total_bytes,
                            })?;
                        }
                    }
                }

                let read_len = match reader.read(&mut buf) {
                    Ok(0) => {
                        if let Some(decoder) = decoder.as_mut() {
                            // Drain every remaining decoded byte. One 64 KiB slice is not EOF.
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
                                let (tail, done) =
                                    decoder.drain_with_eof(true, DOWNLOAD_CHUNK_BYTES)?;
                                if !tail.is_empty() {
                                    let next_written = bytes_written
                                        .checked_add(tail.len() as u64)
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
                                    file.write_all(&tail).map_err(map_io_error)?;
                                    hasher.update(&tail);
                                    bytes_written = next_written;
                                    if let Some(cb) = on_progress.as_deref_mut() {
                                        cb(DownloadProgress {
                                            bytes_written,
                                            total_bytes,
                                        })?;
                                    }
                                }
                                if done {
                                    break;
                                }
                                if tail.is_empty() {
                                    return Err(FetchError::Network {
                                        url: redact_url(&final_url),
                                        reason: "truncated encoded HTTP response body",
                                    });
                                }
                            }
                        }
                        break;
                    }
                    Ok(n) => n,
                    // Cancellation observed at blocking-read failure wins
                    // FIRST (same classification as `classify_ureq_error`
                    // with `cancel`): a cancel landing while this read
                    // is blocked surfaces as `Cancelled`, never a
                    // generic network error. A deadline that expired
                    // during the blocked read likewise surfaces as
                    // `Timeout` before the generic arm.
                    Err(_)
                        if cancel.is_some_and(|flag| flag.load(Ordering::Acquire))
                            || crate::fetch::security::bound_is_cancelled() =>
                    {
                        return Err(FetchError::Cancelled);
                    }
                    Err(_) if Instant::now() >= deadline => {
                        return Err(FetchError::Timeout {
                            url: redact_url(&final_url),
                        });
                    }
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

                if let Some(decoder) = decoder.as_mut() {
                    decoder.push_wire(&buf[..read_len])?;
                    continue;
                }
                let produced = &buf[..read_len];
                let next_written = bytes_written.checked_add(produced.len() as u64).ok_or(
                    FetchError::BodyTooLarge {
                        url: redact_url(&final_url),
                        limit: opts.max_bytes,
                    },
                )?;
                if next_written > opts.max_bytes {
                    return Err(FetchError::BodyTooLarge {
                        url: redact_url(&final_url),
                        limit: opts.max_bytes,
                    });
                }

                file.write_all(produced).map_err(map_io_error)?;
                hasher.update(produced);
                bytes_written = next_written;

                if let Some(cb) = on_progress.as_deref_mut() {
                    cb(DownloadProgress {
                        bytes_written,
                        total_bytes,
                    })?;
                }
            }
        }

        check_download_still_live(cancel, deadline, &redact_url(&final_url))?;
        if bytes_written == 0
            && let Some(cb) = on_progress
        {
            cb(DownloadProgress {
                bytes_written: 0,
                total_bytes,
            })?;
        }

        check_download_still_live(cancel, deadline, &redact_url(&final_url))?;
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

    check_download_still_live(cancel, deadline, &redact_url(&final_url))?;

    verify_parent_dir(parent_dir, &parent_canon)?;
    check_download_still_live(cancel, deadline, &redact_url(&final_url))?;
    commit_temp_file(
        &mut guard,
        &file,
        dest_path,
        parent_dir,
        opts.overwrite,
        cancel,
        deadline,
        &redact_url(&final_url),
    )?;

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
) -> Result<ZeroizingHeaders, FetchError> {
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
            let mut val = Zeroizing::new(format!("Bearer {token}"));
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
            let stored = val.to_string();
            val.zeroize();
            headers.push(("Authorization".to_owned(), stored));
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
    Ok(ZeroizingHeaders(join_cookie_headers(headers)))
}

/// Request headers whose sensitive values are wiped on drop, including early
/// validation and setup failures.
pub(crate) struct ZeroizingHeaders(pub(crate) Vec<(String, String)>);

impl Drop for ZeroizingHeaders {
    fn drop(&mut self) {
        for (name, value) in &mut self.0 {
            if is_sensitive_header_name(name) {
                value.zeroize();
            }
        }
    }
}

impl std::ops::Deref for ZeroizingHeaders {
    type Target = Vec<(String, String)>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for ZeroizingHeaders {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

/// RFC 6265 user agents send one `Cookie` header. Other names stay repeated so
/// `ureq`/`http` can emit them as separate field lines.
fn join_cookie_headers(headers: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut cookies = Vec::new();
    let mut out = Vec::with_capacity(headers.len());
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("cookie") {
            cookies.push(value);
        } else {
            out.push((name, value));
        }
    }
    if !cookies.is_empty() {
        out.push(("Cookie".to_owned(), cookies.join("; ")));
    }
    out
}

struct BoundedJsonWriter<'a> {
    buf: Vec<u8>,
    limit: usize,
    ledger: &'a mut BudgetLedger,
}

impl io::Write for BoundedJsonWriter<'_> {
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
        self.ledger.charge(data.len()).map_err(|_| {
            io::Error::new(io::ErrorKind::QuotaExceeded, "fetch byte budget exhausted")
        })?;
        // Reserve the exact increment so the buffer never carries geometric
        // doubling spare capacity beyond the charged byte count.
        self.buf.try_reserve_exact(data.len()).map_err(|_| {
            io::Error::new(io::ErrorKind::OutOfMemory, "failed to allocate json body")
        })?;
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn ensure_json_content_type(headers: &mut Vec<(String, String)>) -> Result<(), FetchError> {
    if has_header(headers, "content-type") {
        return Ok(());
    }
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
    Ok(())
}

pub(crate) fn prepare_body<'a>(
    method: &str,
    body: &'a FetchBody,
    headers: &mut Vec<(String, String)>,
    ledger: &mut BudgetLedger,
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
                ledger,
            };
            serde_json::to_writer(&mut writer, value).map_err(|err| {
                if err.io_error_kind() == Some(io::ErrorKind::QuotaExceeded) {
                    FetchError::Limit
                } else if err.is_io() {
                    FetchError::InvalidOption {
                        reason: "request body exceeds 64 MiB limit",
                    }
                } else {
                    FetchError::InvalidJson {
                        reason: err.to_string(),
                    }
                }
            })?;
            ensure_json_content_type(headers)?;
            Ok(Some(Cow::Owned(writer.buf)))
        }
        FetchBody::JsonRaw(bytes) => {
            reject_body_on_get_or_head(method)?;
            if bytes.len() > MAX_REQUEST_BODY_BYTES {
                return Err(FetchError::InvalidOption {
                    reason: "request body exceeds 64 MiB limit",
                });
            }
            ensure_json_content_type(headers)?;
            Ok(Some(Cow::Borrowed(bytes.as_slice())))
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
///
/// `epoch` is a hop generation counter incremented once per hop by
/// `slot_clear` (and by `WireBind::install`): observers reset ONLY when
/// the epoch changes. A `None` value alone must never be read as "new
/// hop started", because giving up on a malformed/oversized status line
/// also leaves the value `None` mid-response — resetting then would
/// rescan body bytes as if they were a fresh status line.
#[derive(Debug, Default)]
struct WireSlotState {
    value: Option<String>,
    epoch: u64,
}

type WireStatusSlot = Arc<Mutex<WireSlotState>>;

fn new_wire_status_slot() -> WireStatusSlot {
    Arc::new(Mutex::new(WireSlotState::default()))
}

fn slot_epoch(slot: &WireStatusSlot) -> u64 {
    match slot.lock() {
        Ok(guard) => guard.epoch,
        Err(poisoned) => poisoned.into_inner().epoch,
    }
}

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
    /// Hop epoch this observer was last reset for. It resets only when
    /// the bound slot's epoch changes (`slot_clear` per hop), never
    /// merely because the slot value is `None`.
    epoch: u64,
}

impl WireStatusObserver {
    /// Reset for a new hop IFF `epoch` differs from the epoch this
    /// observer was last reset for. Same-epoch calls (including after
    /// the scan gave up and the slot value is still `None`) are no-ops,
    /// so body bytes are never rescanned as a fresh status line.
    fn reset_for_epoch(&mut self, epoch: u64) {
        if epoch != self.epoch {
            *self = WireStatusObserver {
                epoch,
                ..WireStatusObserver::default()
            };
        }
    }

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
                            Ok(mut guard) => guard.value = Some(reason),
                            Err(poisoned) => poisoned.into_inner().value = Some(reason),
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
    /// Adopt the CURRENT request's thread-local wire-status slot when one
    /// is bound and it differs from the slot captured at connect time.
    ///
    /// A pooled direct connection is reused by later requests whose
    /// `WireBind` installs a fresh slot: without this adoption the pooled
    /// transport would keep feeding the FIRST request's (already done)
    /// observer into the FIRST request's slot, so the second request
    /// could never record its own wire reason phrase.
    ///
    /// When the bound slot is the same Arc, the observer resets ONLY
    /// when the slot's hop epoch changed (`slot_clear` at hop start).
    /// It must never infer a new hop from the slot value being `None`:
    /// giving up on a malformed/oversized status line also leaves the
    /// value `None`, and resetting then would rescan later body bytes
    /// of the SAME response as if they were a fresh status line. With
    /// no bound slot (direct unit use), the connect-time slot is
    /// retained unchanged.
    fn sync_bound_wire_slot(&mut self) {
        let Some(bound) = bound_wire_status() else {
            return;
        };
        let epoch = slot_epoch(&bound);
        if Arc::ptr_eq(&bound, &self.slot) {
            self.observer.reset_for_epoch(epoch);
            return;
        }
        self.slot = bound;
        self.observer = WireStatusObserver {
            epoch,
            ..WireStatusObserver::default()
        };
    }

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
        self.sync_bound_wire_slot();
        if crate::fetch::security::bound_is_cancelled() {
            return Err(ureq::Error::Io(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "fetch cancelled",
            )));
        }
        self.inner.buffers().output()[..amount].copy_from_slice(&self.buffers.output()[..amount]);
        // Single inner call, NEVER a retry loop: every inner transport is
        // DeadlineTcpStream-backed (direct and proxied alike) and advances
        // its own `written` offset across 50 ms socket-write slices,
        // re-checking cancellation/deadline between slices. Retrying
        // `transmit_output(amount, …)` after a timeout here would re-send
        // an already-written prefix (the inner `write_all` progress is
        // lost to this layer), duplicating request bytes on the wire.
        self.inner.transmit_output(amount, timeout)
    }

    fn await_input(
        &mut self,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<bool, ureq::Error> {
        self.sync_bound_wire_slot();
        if crate::fetch::security::bound_is_cancelled() {
            return Err(ureq::Error::Io(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "fetch cancelled",
            )));
        }
        // Single inner call (see `transmit_output`): the DeadlineTcpStream
        // transports slice internally and check cancel/deadline per slice.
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

thread_local! {
    static BOUND_WIRE: RefCell<Option<WireStatusSlot>> = const { RefCell::new(None) };
}

/// The wire-status slot bound by the CURRENT request on this thread, if
/// any. Pooled transports consult this on every I/O call so a reused
/// connection reports into the current request's slot instead of the
/// slot captured when the connection was first opened.
fn bound_wire_status() -> Option<WireStatusSlot> {
    BOUND_WIRE.with(|cell| cell.borrow().clone())
}

struct WireBind {
    prev: Option<WireStatusSlot>,
}

impl WireBind {
    fn install(slot: &WireStatusSlot) -> Self {
        // A fresh bind is a new hop generation for this slot: pooled
        // observers must reset even when the same Arc is reused.
        slot_clear(slot);
        let prev = BOUND_WIRE.with(|cell| cell.borrow_mut().replace(Arc::clone(slot)));
        Self { prev }
    }
}

impl Drop for WireBind {
    fn drop(&mut self) {
        BOUND_WIRE.with(|cell| *cell.borrow_mut() = self.prev.take());
    }
}

/// Formats an IP authority for CONNECT / absolute-form targets
/// (`ip:port`, `[ipv6]:port`).
fn format_authority_ip(ip: std::net::IpAddr, port: u16) -> String {
    match ip {
        std::net::IpAddr::V6(_) => format!("[{ip}]:{port}"),
        std::net::IpAddr::V4(_) => format!("{ip}:{port}"),
    }
}

/// Formats a hostname authority, bracketing IPv6 literals.
fn format_authority_host(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// Strict RFC 9110 CONNECT status-line check: `HTTP/1.0 ` or `HTTP/1.1 `,
/// then a 2xx status code (`200`..=`299`), then end of line or a space plus a
/// valid reason-phrase (HTAB / SP / VCHAR / obs-text only). A `200` appearing
/// anywhere else (e.g. in a 403 reason phrase) is rejected.
fn strict_connect_status_ok(head: &[u8]) -> bool {
    let line_end = head.iter().position(|b| *b == b'\n').unwrap_or(head.len());
    let mut line = &head[..line_end];
    if line.last() == Some(&b'\r') {
        line = &line[..line.len() - 1];
    }
    if !line.starts_with(b"HTTP/1.1 ") && !line.starts_with(b"HTTP/1.0 ") {
        return false;
    }
    let rest = &line[9..];
    if rest.len() < 3 || !rest[..3].iter().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let code: u16 = match std::str::from_utf8(&rest[..3])
        .ok()
        .and_then(|v| v.parse().ok())
    {
        Some(code) => code,
        None => return false,
    };
    if !(200..=299).contains(&code) {
        return false;
    }
    if rest.len() == 3 {
        return true;
    }
    if rest[3] != b' ' {
        return false;
    }
    // Reason-phrase: HTAB / SP / VCHAR (0x21..=0x7E) / obs-text (0x80..=0xFF)
    // only; bare CR/LF/NUL/other CTLs (including DEL) are malformed.
    rest[4..]
        .iter()
        .all(|&b| b == b'\t' || b == b' ' || (0x21..=0x7E).contains(&b) || b >= 0x80)
}
fn proxy_deadline_remaining(deadline: Instant) -> Result<Duration, ureq::Error> {
    if crate::fetch::security::bound_is_cancelled() {
        return Err(ureq::Error::Io(io::Error::new(
            io::ErrorKind::ConnectionAborted,
            "fetch cancelled",
        )));
    }
    // Prefer the CURRENT request's bound deadline (recomputed on every
    // handshake/I/O step) over the connect-time deadline captured when
    // this stream was established, so pooled streams can never outlive
    // — or be cut short by — an earlier reusing request's deadline.
    crate::fetch::security::bound_deadline()
        .unwrap_or(deadline)
        .checked_duration_since(Instant::now())
        .filter(|rem| !rem.is_zero())
        .ok_or(ureq::Error::Timeout(ureq::Timeout::Connect))
}

/// Per-slice socket timeout cap: each individual read/write syscall gets at
/// most this duration so cancellation is observed within ~200 ms even when
/// the absolute request deadline is far away.
const DEADLINE_IO_SLICE: Duration = Duration::from_millis(200);

/// TCP stream bound to the shared absolute request deadline and the
/// caller's cancellation flag: every syscall slice recomputes the remaining
/// time, fails immediately once expired or cancelled, and resets the socket
/// timeout to `min(remaining, 200ms)` before the syscall, so trickling
/// peers (TLS handshakes, CONNECT replies) can never extend past the
/// deadline and a blocked proxy connect or socket I/O wakes to observe
/// cancellation within ~200 ms instead of holding a worker thread until
/// the full request deadline. Timeout slices that expire before the
/// deadline retry internally after re-checking cancel/deadline.
struct DeadlineTcpStream {
    inner: std::net::TcpStream,
    deadline: Instant,
    cancel: Option<Arc<AtomicBool>>,
}

impl DeadlineTcpStream {
    fn new(inner: std::net::TcpStream, deadline: Instant) -> Self {
        Self {
            inner,
            deadline,
            cancel: crate::fetch::security::bound_cancel_flag(),
        }
    }

    /// Deadline governing THIS I/O operation: the current request's
    /// thread-local bound deadline when one is installed (every
    /// `fetch_sync_cancellable`/`download` call installs one), falling
    /// back to the connect-time deadline only outside any request. A
    /// pooled direct connection therefore enforces each reusing
    /// request's own deadline instead of retaining the first request's.
    fn effective_deadline(&self) -> Instant {
        crate::fetch::security::bound_deadline().unwrap_or(self.deadline)
    }

    fn is_cancelled(&self) -> bool {
        // While a request is bound on this thread (a bound deadline or a
        // bound cancel flag), ONLY the current request's cancellation
        // token counts: a pooled connection must neither abort on the
        // first request's later-cancelled token nor ignore the current
        // request's token. Outside any request, fall back to the
        // connect-time token captured in the struct.
        if crate::fetch::security::bound_deadline().is_some()
            || crate::fetch::security::bound_cancel_flag().is_some()
        {
            crate::fetch::security::bound_is_cancelled()
        } else {
            self.cancel
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::Acquire))
        }
    }

    fn refresh(&self) -> std::io::Result<()> {
        if self.is_cancelled() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionAborted,
                "fetch cancelled",
            ));
        }
        let remaining = self
            .effective_deadline()
            .checked_duration_since(Instant::now())
            .filter(|rem| !rem.is_zero())
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::TimedOut, "fetch deadline expired")
            })?;
        let slice = remaining.min(DEADLINE_IO_SLICE);
        self.inner.set_read_timeout(Some(slice))?;
        self.inner.set_write_timeout(Some(slice))?;
        Ok(())
    }

    fn retryable_slice(err: &io::Error) -> bool {
        matches!(
            err.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
        )
    }

    /// Socket-liveness probe for connection reuse, mirroring ureq's
    /// `TcpTransport::is_open`: a non-blocking peek that would block means
    /// the peer is still there with nothing unexpected pending (open);
    /// EOF (0 bytes), unexpected bytes, or any error means closed.
    fn socket_is_open(&self) -> bool {
        probe_tcp_stream_open(&self.inner)
    }
}

/// `true` iff `stream` is a live, idle connection (see
/// [`DeadlineTcpStream::socket_is_open`]). Uses `peek` so no byte is
/// consumed from a still-usable socket; the socket is restored to
/// blocking mode on the open path.
fn probe_tcp_stream_open(stream: &std::net::TcpStream) -> bool {
    if stream.set_nonblocking(true).is_err() {
        return false;
    }
    let mut buf = [0u8; 1];
    let open = match stream.peek(&mut buf) {
        // WouldBlock: no waiting bytes and no EOF — the correct condition
        // for a pooled idle connection.
        Err(err) if err.kind() == io::ErrorKind::WouldBlock => true,
        // Any bytes read means the peer sent something we did not ask for;
        // `Ok(0)` is a clean EOF. Both mean: do not reuse.
        Ok(_) => false,
        Err(_) => false,
    };
    if open {
        // Restore blocking mode for the next request's sliced I/O; failure
        // to restore means the socket state is unknown — treat as closed.
        return stream.set_nonblocking(false).is_ok();
    }
    let _ = stream.set_nonblocking(false);
    false
}

impl Read for DeadlineTcpStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            self.refresh()?;
            match self.inner.read(buf) {
                Ok(n) => return Ok(n),
                Err(err) if Self::retryable_slice(&err) => {
                    // Slice expired (or interrupted) before the deadline:
                    // loop to re-check cancel/deadline, then retry.
                    if self.is_cancelled() {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::ConnectionAborted,
                            "fetch cancelled",
                        ));
                    }
                    if Instant::now() >= self.effective_deadline() {
                        return Err(err);
                    }
                }
                Err(err) => return Err(err),
            }
        }
    }
}

impl Write for DeadlineTcpStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        loop {
            self.refresh()?;
            match self.inner.write(buf) {
                Ok(n) => return Ok(n),
                Err(err) if Self::retryable_slice(&err) => {
                    if self.is_cancelled() {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::ConnectionAborted,
                            "fetch cancelled",
                        ));
                    }
                    if Instant::now() >= self.effective_deadline() {
                        return Err(err);
                    }
                }
                Err(err) => return Err(err),
            }
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        loop {
            self.refresh()?;
            match self.inner.flush() {
                Ok(()) => return Ok(()),
                Err(err) if Self::retryable_slice(&err) => {
                    if self.is_cancelled() {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::ConnectionAborted,
                            "fetch cancelled",
                        ));
                    }
                    if Instant::now() >= self.effective_deadline() {
                        return Err(err);
                    }
                }
                Err(err) => return Err(err),
            }
        }
    }
}

fn retryable_io(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

fn complete_proxy_handshake_stream<S: Read + Write>(
    conn: &mut rustls::ClientConnection,
    stream: &mut S,
    deadline: Instant,
) -> Result<(), ureq::Error> {
    while conn.is_handshaking() {
        proxy_deadline_remaining(deadline)?;
        match conn.complete_io(stream) {
            Ok(_) => {}
            Err(err) if retryable_io(&err) => continue,
            Err(err) => return Err(ureq::Error::Io(err)),
        }
    }
    Ok(())
}

fn write_all_proxy<S: Write>(
    stream: &mut S,
    mut bytes: &[u8],
    deadline: Instant,
) -> Result<(), ureq::Error> {
    while !bytes.is_empty() {
        proxy_deadline_remaining(deadline)?;
        match stream.write(bytes) {
            Ok(0) => {
                return Err(ureq::Error::Io(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "proxy stream closed",
                )));
            }
            Ok(n) => bytes = &bytes[n..],
            Err(err) if retryable_io(&err) => continue,
            Err(err) => return Err(ureq::Error::Io(err)),
        }
    }
    Ok(())
}

fn read_connect_head<S: Read>(stream: &mut S, deadline: Instant) -> Result<Vec<u8>, ureq::Error> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        proxy_deadline_remaining(deadline)?;
        if head.len() > 8 * 1024 {
            return Err(ureq::Error::ConnectProxyFailed(
                "proxy response too large".to_owned(),
            ));
        }
        match stream.read(&mut byte) {
            Ok(0) => {
                return Err(ureq::Error::ConnectProxyFailed(
                    "proxy closed during CONNECT".to_owned(),
                ));
            }
            Ok(_) => head.push(byte[0]),
            Err(err) if retryable_io(&err) => continue,
            Err(err) => return Err(ureq::Error::Io(err)),
        }
        if head.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    Ok(head)
}

/// Resolves `host:port` through the SSRF-filtered resolver and returns the
/// first validated IP. Used to bind proxy-routed destinations to a
/// policy-checked address instead of letting the proxy re-resolve the name.
fn resolve_validated_destination_ip(
    host: &str,
    port: u16,
    deadline: Instant,
) -> Result<std::net::IpAddr, ureq::Error> {
    let resolver = SsrfGuardResolver::new(false, deadline);
    let addrs = resolver
        .resolve_cancellable(&format_authority_host(host, port), None, Some(deadline))
        .map_err(|err| match err.kind() {
            io::ErrorKind::PermissionDenied => ureq::Error::Io(err),
            io::ErrorKind::TimedOut => ureq::Error::Timeout(ureq::Timeout::Connect),
            _ => ureq::Error::Io(err),
        })?;
    addrs.first().map(|addr| addr.ip()).ok_or_else(|| {
        ureq::Error::Io(io::Error::new(
            io::ErrorKind::NotFound,
            "destination resolution returned no addresses",
        ))
    })
}

/// Stream to a proxy: plain TCP for `http://` proxies, TLS-wrapped TCP for
/// `https://` proxies. CONNECT (when used) and the origin TLS handshake run
/// over this stream with absolute-deadline checks before every I/O step.
enum TunnelStream {
    Plain(Box<DeadlineTcpStream>),
    Proxied(Box<rustls::StreamOwned<rustls::ClientConnection, DeadlineTcpStream>>),
}

impl Read for TunnelStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(stream) => stream.read(buf),
            Self::Proxied(stream) => stream.read(buf),
        }
    }
}

impl Write for TunnelStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(stream) => stream.write(buf),
            Self::Proxied(stream) => stream.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(stream) => stream.flush(),
            Self::Proxied(stream) => stream.flush(),
        }
    }
}

impl TunnelStream {
    /// Underlying TCP liveness (see [`DeadlineTcpStream::socket_is_open`]).
    fn socket_is_open(&self) -> bool {
        match self {
            Self::Plain(stream) => stream.socket_is_open(),
            Self::Proxied(stream) => stream.get_ref().socket_is_open(),
        }
    }
}

/// Connector decorator around [`ureq::unversioned::transport::DefaultConnector`]
/// that wraps every established connection in an [`ObservingTransport`]
/// reporting to the request's wire-status slot.
///
/// When a proxy must be bound to a policy-validated destination IP
/// (`allow_private_ips == false` with a hostname target), or when an HTTPS
/// proxy carries origin client-certificate material that must not be
/// presented to the proxy, this connector negotiates the proxy leg itself:
/// it always CONNECTs through the proxy — to the validated destination IP
/// in bound mode, for both `http://` and `https://` targets — so a proxy
/// can never re-resolve the `Host:` header to an unvalidated address.
/// Plain-HTTP targets then send their normal origin-form request over the
/// IP-pinned tunnel (no origin TLS); HTTPS targets add origin TLS with SNI
/// set to the original hostname. Every leg enforces the absolute request
/// deadline via [`DeadlineTcpStream`].
struct ObservingConnector {
    slot: WireStatusSlot,
    origin_tls: Option<Arc<rustls::ClientConfig>>,
    proxy_tls: Option<Arc<rustls::ClientConfig>>,
    allow_private_ips: bool,
}

impl std::fmt::Debug for ObservingConnector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ObservingConnector")
            .field("origin_tls", &self.origin_tls.is_some())
            .finish_non_exhaustive()
    }
}

impl ureq::unversioned::transport::Connector<()> for ObservingConnector {
    type Out = ObservingTransport;

    fn connect(
        &self,
        details: &ureq::unversioned::transport::ConnectionDetails,
        chained: Option<()>,
    ) -> Result<Option<Self::Out>, ureq::Error> {
        if crate::fetch::security::bound_is_cancelled() {
            return Err(ureq::Error::Io(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "fetch cancelled",
            )));
        }
        let target_host = details.uri.host().unwrap_or("").to_owned();
        let bare_host = target_host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(&target_host)
            .to_owned();
        let is_hostname = !bare_host.is_empty() && bare_host.parse::<std::net::IpAddr>().is_err();
        let needs_bind = !self.allow_private_ips && details.config.proxy().is_some() && is_hostname;
        let https_proxy_manual = self.origin_tls.is_some()
            && details
                .config
                .proxy()
                .is_some_and(|proxy| proxy.protocol() == ureq::ProxyProtocol::Https);
        // Every proxied connection (not just bound/HTTPS-proxy ones) goes
        // through the manual connector so its CONNECT reply is validated by
        // the same strict RFC 9110 `200..=299` status parser; the default
        // connector fallback now serves only direct (non-proxy) connects.
        let has_proxy = details.config.proxy().is_some();
        let _ = chained;
        let transport = if needs_bind || https_proxy_manual || has_proxy {
            Some(self.connect_via_proxy_manual(details, needs_bind)?)
        } else {
            // Direct connects ALSO go through a DeadlineTcpStream-backed
            // `IoTransport` (never ureq's default TcpTransport): only this
            // adapter tracks partial-write progress across 50 ms slices,
            // so a write timeout can never cause a re-sent prefix.
            Some(self.connect_direct_manual(details)?)
        };
        if crate::fetch::security::bound_is_cancelled() {
            return Err(ureq::Error::Io(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "fetch cancelled",
            )));
        }
        let slot = bound_wire_status().unwrap_or_else(|| Arc::clone(&self.slot));
        slot_clear(&slot);
        Ok(transport.map(|inner| ObservingTransport {
            inner,
            buffers: ureq::unversioned::transport::LazyBuffers::new(
                details.config.input_buffer_size(),
                details.config.output_buffer_size(),
            ),
            observer: WireStatusObserver::default(),
            slot,
        }))
    }
}

impl ObservingConnector {
    /// Direct (non-proxy) connect over a `DeadlineTcpStream`: bounded
    /// non-blocking connect to the resolver-validated `details.addrs`,
    /// optional origin TLS handshake, all deadline/cancel-sliced.
    fn connect_direct_manual(
        &self,
        details: &ureq::unversioned::transport::ConnectionDetails,
    ) -> Result<Box<dyn ureq::unversioned::transport::Transport>, ureq::Error> {
        if crate::fetch::security::bound_is_cancelled() {
            return Err(ureq::Error::Io(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "fetch cancelled",
            )));
        }
        let deadline = crate::fetch::security::bound_deadline()
            .unwrap_or_else(|| Instant::now() + Duration::from_secs(30));
        let cancel = crate::fetch::security::bound_cancel_flag()
            .map(super::FetchCancelToken::from_caller_flag)
            .unwrap_or_default();
        let addrs: Vec<std::net::SocketAddr> = details.addrs.iter().copied().collect();
        let stream =
            super::connect_addrs(&addrs, deadline, &cancel, "").map_err(|err| match err {
                FetchError::Cancelled => ureq::Error::Io(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "fetch cancelled",
                )),
                FetchError::Timeout { .. } | FetchError::DnsTimeout { .. } => {
                    ureq::Error::Timeout(ureq::Timeout::Connect)
                }
                other => ureq::Error::Io(io::Error::new(
                    io::ErrorKind::ConnectionRefused,
                    other.to_string(),
                )),
            })?;
        let _ = stream.set_nodelay(true);
        let mut tcp = DeadlineTcpStream::new(stream, deadline);
        let buffers = ureq::unversioned::transport::LazyBuffers::new(
            details.config.input_buffer_size(),
            details.config.output_buffer_size(),
        );
        let is_https_target = details.uri.scheme_str() == Some("https");
        if is_https_target {
            let origin_tls = self.origin_tls.clone().ok_or_else(|| {
                ureq::Error::Io(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "missing origin TLS config",
                ))
            })?;
            let target_host_raw = details.uri.host().ok_or_else(|| {
                ureq::Error::Io(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "origin host missing",
                ))
            })?;
            let origin_host = target_host_raw
                .strip_prefix('[')
                .and_then(|h| h.strip_suffix(']'))
                .unwrap_or(target_host_raw)
                .to_owned();
            let origin_name =
                rustls_pki_types::ServerName::try_from(origin_host).map_err(|_| {
                    ureq::Error::Io(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "origin server name",
                    ))
                })?;
            let mut origin_conn =
                rustls::ClientConnection::new(origin_tls, origin_name).map_err(|_| {
                    ureq::Error::Io(io::Error::new(
                        io::ErrorKind::ConnectionAborted,
                        "origin TLS configuration error",
                    ))
                })?;
            complete_proxy_handshake_stream(&mut origin_conn, &mut tcp, deadline)?;
            Ok(Box::new(IoTransport {
                stream: IoKind::OriginTunnel(Box::new(rustls::StreamOwned::new(
                    origin_conn,
                    TunnelStream::Plain(Box::new(tcp)),
                ))),
                buffers,
                is_tls: true,
                direct: true,
            }))
        } else {
            Ok(Box::new(IoTransport {
                stream: IoKind::TunnelPlain(Box::new(TunnelStream::Plain(Box::new(tcp)))),
                buffers,
                is_tls: false,
                direct: true,
            }))
        }
    }

    /// Dials the proxy (TLS first for `https://` proxies, without any origin
    /// client certificate), then CONNECTs to the validated destination IP
    /// (bound mode) or the original authority (legacy non-bound HTTPS-proxy
    /// manual mode) and returns a transport over the resulting tunnel.
    /// Origin TLS always uses the original hostname as SNI.
    fn connect_via_proxy_manual(
        &self,
        details: &ureq::unversioned::transport::ConnectionDetails,
        bind: bool,
    ) -> Result<Box<dyn ureq::unversioned::transport::Transport>, ureq::Error> {
        let proxy = details.config.proxy().ok_or_else(|| {
            ureq::Error::Io(io::Error::new(io::ErrorKind::InvalidInput, "missing proxy"))
        })?;
        let proxy_uri = proxy.uri();
        let proxy_host = proxy_uri.host().ok_or_else(|| {
            ureq::Error::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "proxy host missing",
            ))
        })?;
        let proxy_is_https = proxy.protocol() == ureq::ProxyProtocol::Https;
        let proxy_port = proxy_uri
            .port_u16()
            .unwrap_or(if proxy_is_https { 443 } else { 80 });
        let target_host_raw = details.uri.host().ok_or_else(|| {
            ureq::Error::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "origin host missing",
            ))
        })?;
        let origin_host = target_host_raw
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(target_host_raw)
            .to_owned();
        let is_https_target = details.uri.scheme_str() == Some("https");
        let origin_port = details
            .uri
            .port_u16()
            .unwrap_or(if is_https_target { 443 } else { 80 });
        // The tunneled origin-form request carries the original `Host:`
        // authority from the request URI; only the CONNECT (TCP) destination
        // is pinned to the validated IP above.
        let deadline = crate::fetch::security::bound_deadline()
            .unwrap_or_else(|| Instant::now() + Duration::from_secs(30));
        // Plumb the caller's actual cancellation flag (thread-bound by
        // `CancelBind` for this request) into the proxy connect — never a
        // detached token that no caller can ever cancel.
        let cancel = crate::fetch::security::bound_cancel_flag()
            .map(super::FetchCancelToken::from_caller_flag)
            .unwrap_or_default();
        let resolver = SsrfGuardResolver::new(self.allow_private_ips, deadline);
        let proxy_addrs = resolver
            .resolve_cancellable(
                &format_authority_host(proxy_host, proxy_port),
                None,
                Some(deadline),
            )
            .map_err(ureq::Error::Io)?;
        let mut tcp = DeadlineTcpStream::new(
            super::connect_addrs(&proxy_addrs, deadline, &cancel, proxy_host).map_err(|_| {
                ureq::Error::Io(io::Error::new(
                    io::ErrorKind::ConnectionRefused,
                    "proxy connection failed",
                ))
            })?,
            deadline,
        );

        // Bind the destination to a policy-validated IP when required.
        let connect_authority = if bind {
            let ip = resolve_validated_destination_ip(&origin_host, origin_port, deadline)?;
            format_authority_ip(ip, origin_port)
        } else {
            format_authority_host(&origin_host, origin_port)
        };

        let mut tunnel: TunnelStream = if proxy_is_https {
            let proxy_tls = self.proxy_tls.clone().ok_or_else(|| {
                ureq::Error::Io(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "missing proxy TLS config",
                ))
            })?;
            let proxy_name = rustls_pki_types::ServerName::try_from(proxy_host.to_owned())
                .map_err(|_| {
                    ureq::Error::Io(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "proxy server name",
                    ))
                })?;
            let mut proxy_conn =
                rustls::ClientConnection::new(proxy_tls, proxy_name).map_err(|_| {
                    ureq::Error::Io(io::Error::new(
                        io::ErrorKind::ConnectionAborted,
                        "proxy TLS configuration error",
                    ))
                })?;
            complete_proxy_handshake_stream(&mut proxy_conn, &mut tcp, deadline)?;
            TunnelStream::Proxied(Box::new(rustls::StreamOwned::new(proxy_conn, tcp)))
        } else {
            TunnelStream::Plain(Box::new(tcp))
        };

        // Always CONNECT in manual mode: in bound mode the authority is the
        // policy-validated destination IP, pinning the proxy's TCP
        // destination regardless of any `Host:` header ureq later sends.
        {
            let auth = proxy_connect_authorization(proxy);
            let mut request =
                format!("CONNECT {connect_authority} HTTP/1.1\r\nHost: {connect_authority}\r\n");
            if let Some(header) = auth {
                request.push_str(&format!("Proxy-Authorization: Basic {header}\r\n"));
            }
            request.push_str("\r\n");
            write_all_proxy(&mut tunnel, request.as_bytes(), deadline)?;
            let head = read_connect_head(&mut tunnel, deadline)?;
            if !strict_connect_status_ok(&head) {
                return Err(ureq::Error::ConnectProxyFailed(
                    "proxy CONNECT was refused".to_owned(),
                ));
            }
        }

        let buffers = || {
            ureq::unversioned::transport::LazyBuffers::new(
                details.config.input_buffer_size(),
                details.config.output_buffer_size(),
            )
        };
        let transport: Box<dyn ureq::unversioned::transport::Transport> = if is_https_target {
            let origin_tls = self.origin_tls.clone().ok_or_else(|| {
                ureq::Error::Io(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "missing origin TLS config",
                ))
            })?;
            let origin_name =
                rustls_pki_types::ServerName::try_from(origin_host.clone()).map_err(|_| {
                    ureq::Error::Io(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "origin server name",
                    ))
                })?;
            let mut origin_conn =
                rustls::ClientConnection::new(origin_tls, origin_name).map_err(|_| {
                    ureq::Error::Io(io::Error::new(
                        io::ErrorKind::ConnectionAborted,
                        "origin TLS configuration error",
                    ))
                })?;
            complete_proxy_handshake_stream(&mut origin_conn, &mut tunnel, deadline)?;
            Box::new(IoTransport {
                stream: IoKind::OriginTunnel(Box::new(rustls::StreamOwned::new(
                    origin_conn,
                    tunnel,
                ))),
                buffers: buffers(),
                is_tls: true,
                direct: false,
            })
        } else {
            Box::new(IoTransport {
                stream: IoKind::TunnelPlain(Box::new(tunnel)),
                buffers: buffers(),
                is_tls: false,
                direct: false,
            })
        };
        Ok(transport)
    }
}

fn proxy_connect_authorization(proxy: &ureq::Proxy) -> Option<String> {
    let user = proxy.username().unwrap_or("");
    let pass = proxy.password().unwrap_or("");
    if user.is_empty() && pass.is_empty() {
        return None;
    }
    Some(base64_basic(user, pass))
}

fn base64_basic(user: &str, pass: &str) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let raw = format!("{user}:{pass}");
    let bytes = raw.as_bytes();
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let mut buf = [0u8; 3];
        buf[..chunk.len()].copy_from_slice(chunk);
        let n = (u32::from(buf[0]) << 16) | (u32::from(buf[1]) << 8) | u32::from(buf[2]);
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

enum IoKind {
    TunnelPlain(Box<TunnelStream>),
    OriginTunnel(Box<rustls::StreamOwned<rustls::ClientConnection, TunnelStream>>),
}

impl Read for IoKind {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::TunnelPlain(stream) => stream.read(buf),
            Self::OriginTunnel(stream) => stream.read(buf),
        }
    }
}

impl Write for IoKind {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::TunnelPlain(stream) => stream.write(buf),
            Self::OriginTunnel(stream) => stream.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::TunnelPlain(stream) => stream.flush(),
            Self::OriginTunnel(stream) => stream.flush(),
        }
    }
}

impl IoKind {
    /// Underlying TCP liveness (see [`DeadlineTcpStream::socket_is_open`]).
    fn socket_is_open(&self) -> bool {
        match self {
            Self::TunnelPlain(stream) => stream.socket_is_open(),
            Self::OriginTunnel(stream) => stream.get_ref().socket_is_open(),
        }
    }
}

struct IoTransport {
    stream: IoKind,
    buffers: ureq::unversioned::transport::LazyBuffers,
    is_tls: bool,
    /// Direct (non-proxy) connects may be pooled for `keepAlive` reuse
    /// when the socket is provably still open; manual proxy transports
    /// are stateful (bound deadline + CONNECT target) and never pool.
    direct: bool,
}

impl std::fmt::Debug for IoKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("IoKind")
    }
}

impl std::fmt::Debug for IoTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IoTransport")
            .field("is_tls", &self.is_tls)
            .finish_non_exhaustive()
    }
}

impl ureq::unversioned::transport::Transport for IoTransport {
    fn buffers(&mut self) -> &mut dyn ureq::unversioned::transport::Buffers {
        &mut self.buffers
    }

    fn transmit_output(
        &mut self,
        amount: usize,
        _timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<(), ureq::Error> {
        let deadline = crate::fetch::security::bound_deadline()
            .unwrap_or_else(|| Instant::now() + Duration::from_secs(30));
        use ureq::unversioned::transport::Buffers as _;
        let output = self.buffers.output()[..amount].to_vec();
        write_all_proxy(&mut self.stream, &output, deadline)
    }

    fn await_input(
        &mut self,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<bool, ureq::Error> {
        let deadline = crate::fetch::security::bound_deadline()
            .unwrap_or_else(|| Instant::now() + Duration::from_secs(30));
        use ureq::unversioned::transport::Buffers as _;
        loop {
            if crate::fetch::security::bound_is_cancelled() {
                return Err(ureq::Error::Io(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "fetch cancelled",
                )));
            }
            if Instant::now() >= deadline {
                return Err(ureq::Error::Timeout(timeout.reason));
            }
            let amount = {
                let input = self.buffers.input_append_buf();
                match self.stream.read(input) {
                    Ok(n) => n,
                    Err(err) if retryable_io(&err) => continue,
                    Err(err) => return Err(ureq::Error::Io(err)),
                }
            };
            self.buffers.input_appended(amount);
            return Ok(amount > 0);
        }
    }

    fn is_open(&mut self) -> bool {
        // Direct `DeadlineTcpStream`-backed transports (plain TCP and
        // rustls alike) report real socket liveness so `keepAlive: true`
        // pooling can reuse a still-open connection, matching ureq's
        // `TcpTransport::is_open`. Manual proxy transports stay unpooled:
        // they are stateful (bound deadline and CONNECT target) and must
        // never be reused by a later request.
        self.direct && self.stream.socket_is_open()
    }

    fn is_tls(&self) -> bool {
        self.is_tls
    }
}

/// Clear the per-hop wire status slot and advance its hop epoch,
/// ignoring poisoning. The epoch advance is what lets pooled-transport
/// observers distinguish a genuine new hop from a same-response slot
/// that is still `None` because the status scan gave up.
fn slot_clear(slot: &WireStatusSlot) {
    match slot.lock() {
        Ok(mut guard) => {
            guard.value = None;
            guard.epoch = guard.epoch.wrapping_add(1);
        }
        Err(poisoned) => {
            let mut guard = poisoned.into_inner();
            guard.value = None;
            guard.epoch = guard.epoch.wrapping_add(1);
        }
    }
}

/// Resolve the response text for display: the observed wire reason phrase
/// when a status line was captured for this hop, otherwise the canonical
/// reason for the code (empty for unknown codes).
fn wire_status_text(slot: &WireStatusSlot, status: ureq::http::StatusCode) -> String {
    let observed = match slot.lock() {
        Ok(guard) => guard.value.clone(),
        Err(poisoned) => poisoned.into_inner().value.clone(),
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

fn default_tls_config() -> ureq::tls::TlsConfig {
    static TLS: std::sync::OnceLock<ureq::tls::TlsConfig> = std::sync::OnceLock::new();
    TLS.get_or_init(|| {
        // Deliberately use the pure-Rust `ring` provider (`rustls 0.23.48` deprecated it in favor of `aws-lc-rs`).
        #[allow(deprecated)]
        let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
        ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::Rustls)
            .unversioned_rustls_crypto_provider(provider)
            .root_certs(ureq::tls::RootCerts::WebPki)
            .build()
    })
    .clone()
}

fn agent_without_client_auth(
    opts: &FetchOptions,
    deadline: Instant,
) -> Result<Option<ureq::Agent>, FetchError> {
    if opts.tls_client_cert_pem_path.is_none() && opts.tls_client_key_pem_path.is_none() {
        return Ok(None);
    }
    // Borrow individual fields instead of cloning `FetchOptions` (which
    // would clone the request body on every mTLS request).
    Ok(Some(
        build_agent_parts(
            opts.allow_private_ips,
            opts.keep_alive,
            opts.timeout,
            opts.user_agent.as_deref(),
            opts.tls_ca_pem_path.as_deref(),
            None,
            None,
            opts.proxy.as_deref(),
            deadline,
        )?
        .0,
    ))
}

fn download_agent_without_client_auth(
    opts: &DownloadOptions,
    deadline: Instant,
) -> Result<Option<ureq::Agent>, FetchError> {
    if opts.tls_client_cert_pem_path.is_none() && opts.tls_client_key_pem_path.is_none() {
        return Ok(None);
    }
    Ok(Some(
        build_agent_parts(
            opts.allow_private_ips,
            opts.keep_alive,
            opts.timeout,
            opts.user_agent.as_deref(),
            opts.tls_ca_pem_path.as_deref(),
            None,
            None,
            opts.proxy.as_deref(),
            deadline,
        )?
        .0,
    ))
}

fn build_agent(
    opts: &FetchOptions,
    deadline: Instant,
) -> Result<(ureq::Agent, WireStatusSlot), FetchError> {
    build_agent_parts(
        opts.allow_private_ips,
        opts.keep_alive,
        opts.timeout,
        opts.user_agent.as_deref(),
        opts.tls_ca_pem_path.as_deref(),
        opts.tls_client_cert_pem_path.as_deref(),
        opts.tls_client_key_pem_path.as_deref(),
        opts.proxy.as_deref(),
        deadline,
    )
}

fn build_agent_for_download(
    opts: &DownloadOptions,
    deadline: Instant,
) -> Result<(ureq::Agent, WireStatusSlot), FetchError> {
    build_agent_parts(
        opts.allow_private_ips,
        opts.keep_alive,
        opts.timeout,
        opts.user_agent.as_deref(),
        opts.tls_ca_pem_path.as_deref(),
        opts.tls_client_cert_pem_path.as_deref(),
        opts.tls_client_key_pem_path.as_deref(),
        opts.proxy.as_deref(),
        deadline,
    )
}

const MAX_CACHED_AGENTS: usize = 8;

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
struct AgentCacheKey {
    allow_private_ips: bool,
    proxy: Option<String>,
    tls_ca: Option<PathBuf>,
    tls_cert: Option<PathBuf>,
    tls_key: Option<PathBuf>,
    /// The `User-Agent` policy baked into the agent config: `Some(_)`
    /// builds an agent whose fallback `User-Agent` is the default
    /// `vaeljs/...` string, while `None` (JS `userAgent: null`) builds
    /// one with an empty fallback. Keying on it prevents a
    /// `userAgent: null` request from reusing a pooled agent that
    /// would silently send the default header.
    user_agent: Option<String>,
}

struct AgentCache {
    entries: VecDeque<(AgentCacheKey, ureq::Agent)>,
}

fn agent_cache() -> &'static Mutex<AgentCache> {
    static CACHE: std::sync::OnceLock<Mutex<AgentCache>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        Mutex::new(AgentCache {
            entries: VecDeque::new(),
        })
    })
}

fn cached_agent(
    key: &AgentCacheKey,
    build: impl FnOnce() -> Result<ureq::Agent, FetchError>,
) -> Result<ureq::Agent, FetchError> {
    let cache = agent_cache();
    let mut guard = cache.lock().unwrap_or_else(|err| err.into_inner());
    if let Some(idx) = guard
        .entries
        .iter()
        .position(|(existing, _)| existing == key)
    {
        let (_, agent) = guard.entries.remove(idx).expect("index from position");
        let cloned = agent.clone();
        guard.entries.push_front((key.clone(), agent));
        return Ok(cloned);
    }
    drop(guard);
    let agent = build()?;
    let mut guard = cache.lock().unwrap_or_else(|err| err.into_inner());
    // Another thread may have inserted `key` while this agent was
    // being built (the lock was released above): reuse the existing
    // cached entry instead of inserting a duplicate.
    if let Some(idx) = guard
        .entries
        .iter()
        .position(|(existing, _)| existing == key)
    {
        let (_, existing_agent) = guard.entries.remove(idx).expect("index from position");
        let cloned = existing_agent.clone();
        guard.entries.push_front((key.clone(), existing_agent));
        return Ok(cloned);
    }
    guard.entries.push_front((key.clone(), agent.clone()));
    while guard.entries.len() > MAX_CACHED_AGENTS {
        guard.entries.pop_back();
    }
    Ok(agent)
}

#[allow(clippy::too_many_arguments)]
fn build_agent_parts(
    allow_private_ips: bool,
    keep_alive: bool,
    timeout: Duration,
    user_agent: Option<&str>,
    tls_ca_pem_path: Option<&Path>,
    tls_client_cert_pem_path: Option<&Path>,
    tls_client_key_pem_path: Option<&Path>,
    proxy: Option<&str>,
    deadline: Instant,
) -> Result<(ureq::Agent, WireStatusSlot), FetchError> {
    let wire_status: WireStatusSlot = new_wire_status_slot();
    let custom_tls = tls_ca_pem_path.is_some()
        || tls_client_cert_pem_path.is_some()
        || tls_client_key_pem_path.is_some();
    // Custom CA and mTLS material is never pooled: a rotated or revoked file
    // must be re-read on the next request. Proxy agents are likewise never
    // pooled or cached: manual proxy transports bind per-request deadlines
    // and CONNECT targets, and proxy setup DNS must use the shared request
    // deadline rather than a cached agent's build-time window.
    if !keep_alive || custom_tls || proxy.is_some() {
        let agent = assemble_agent(
            allow_private_ips,
            false,
            timeout,
            user_agent,
            tls_ca_pem_path,
            tls_client_cert_pem_path,
            tls_client_key_pem_path,
            proxy,
            deadline,
        )?;
        return Ok((agent, wire_status));
    }
    let key = AgentCacheKey {
        allow_private_ips,
        proxy: proxy.map(str::to_owned),
        tls_ca: tls_ca_pem_path.map(Path::to_path_buf),
        tls_cert: tls_client_cert_pem_path.map(Path::to_path_buf),
        tls_key: tls_client_key_pem_path.map(Path::to_path_buf),
        user_agent: user_agent.map(str::to_owned),
    };
    let far = Instant::now()
        .checked_add(Duration::from_secs(60 * 60 * 24 * 365))
        .unwrap_or_else(Instant::now);
    let agent = cached_agent(&key, || {
        assemble_agent(
            allow_private_ips,
            true,
            Duration::from_secs(60 * 60),
            user_agent,
            tls_ca_pem_path,
            tls_client_cert_pem_path,
            tls_client_key_pem_path,
            proxy,
            far,
        )
    })?;
    Ok((agent, wire_status))
}

#[allow(clippy::too_many_arguments)]
fn assemble_agent(
    allow_private_ips: bool,
    keep_alive: bool,
    timeout: Duration,
    user_agent: Option<&str>,
    tls_ca_pem_path: Option<&Path>,
    tls_client_cert_pem_path: Option<&Path>,
    tls_client_key_pem_path: Option<&Path>,
    proxy: Option<&str>,
    deadline: Instant,
) -> Result<ureq::Agent, FetchError> {
    let https_proxy =
        proxy.is_some_and(|raw| Url::parse(raw).is_ok_and(|url| url.scheme() == "https"));
    let hide_client_cert_from_proxy = https_proxy && tls_client_cert_pem_path.is_some();
    let tls_config = tls_config_for(
        tls_ca_pem_path,
        if hide_client_cert_from_proxy {
            None
        } else {
            tls_client_cert_pem_path
        },
        if hide_client_cert_from_proxy {
            None
        } else {
            tls_client_key_pem_path
        },
    )?;
    // Always build the origin TLS config: the manual direct connector
    // (DeadlineTcpStream-backed) needs it for `https://` origins even
    // without a proxy; with a proxy it stays the cert-bearing origin leg.
    let origin_tls = Some(rustls_config_from_paths(
        tls_ca_pem_path,
        tls_client_cert_pem_path,
        tls_client_key_pem_path,
    )?);
    let proxy_tls = if https_proxy {
        Some(rustls_config_from_paths(tls_ca_pem_path, None, None)?)
    } else {
        None
    };
    let proxy = proxy_for(proxy, allow_private_ips, deadline)?;
    let (idle, idle_per_host) = if keep_alive { (8, 2) } else { (0, 0) };
    let config = ureq::config::Config::builder()
        .https_only(false)
        .max_redirects(0)
        .http_status_as_error(false)
        // Explicit: never pick up ambient HTTP_PROXY / HTTPS_PROXY / ALL_PROXY.
        .proxy(proxy)
        .max_idle_connections(idle)
        .max_idle_connections_per_host(idle_per_host)
        .timeout_global(Some(timeout))
        .tls_config(tls_config)
        .accept("")
        .accept_encoding("gzip, deflate, br")
        .user_agent(if user_agent.is_some() {
            DEFAULT_USER_AGENT
        } else {
            ""
        })
        .build();
    let mut resolver = SsrfGuardResolver::new(allow_private_ips, deadline);
    resolver.cancel = None;
    resolver.use_cache = keep_alive;
    Ok(ureq::Agent::with_parts(
        config,
        ObservingConnector {
            slot: new_wire_status_slot(),
            origin_tls,
            proxy_tls,
            allow_private_ips,
        },
        resolver,
    ))
}

/// Inside an IP-pinned proxy tunnel (`allow_private_ips == false` with a
/// proxy and a hostname target), strip any caller-supplied `Host` header
/// whose authority differs from the URL's authority, so a caller cannot
/// route via a mismatched virtual host at the pinned address. A `Host`
/// exactly matching the URL authority (default port may be omitted) is
/// kept; ureq otherwise derives `Host` from the request URI itself.
fn strip_mismatched_host_for_pinned_proxy(
    headers: &mut ZeroizingHeaders,
    url: &Url,
    allow_private_ips: bool,
    proxy: Option<&str>,
) {
    if allow_private_ips || proxy.is_none() {
        return;
    }
    let Some(raw_host) = url.host_str() else {
        return;
    };
    let bare_host = raw_host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(raw_host);
    // IP-literal targets (IPv4 and bracketed IPv6) get the EXACT SAME
    // host + port + bracket validation as hostnames: a mismatched or
    // malformed `Host` must be stripped, never bypassed.
    let scheme_default_port = match url.scheme() {
        "https" => 443,
        _ => 80,
    };
    // Effective port: explicit URL port, else the scheme default. An
    // omitted `Host` port is acceptable ONLY when the effective port is
    // the scheme default; with a non-default port the `Host` MUST carry
    // that exact `:port` (an omitted port must never silently default).
    let effective_port = url.port().unwrap_or(scheme_default_port);
    let is_default_effective = effective_port == scheme_default_port;
    headers.retain_mut(|(name, value)| {
        if !name.eq_ignore_ascii_case("host") {
            return true;
        }
        let candidate = value.trim();
        // Strict authority parse: returns (host, Option<port>) or None.
        let parsed: Option<(&str, Option<u16>)> = if let Some(rest) = candidate.strip_prefix('[') {
            match rest.split_once(']') {
                Some((inner, after)) => {
                    if !inner.is_empty()
                        && inner.parse::<std::net::Ipv6Addr>().is_ok()
                        && !after.contains(['[', ']'])
                    {
                        if after.is_empty() {
                            Some((inner, None))
                        } else if let Some(port_raw) = after.strip_prefix(':')
                            && !port_raw.is_empty()
                            && port_raw.bytes().all(|b| b.is_ascii_digit())
                            && let Ok(port) = port_raw.parse::<u16>()
                        {
                            Some((inner, Some(port)))
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                }
                None => None,
            }
        } else if candidate.contains(['[', ']']) {
            None
        } else if let Some((host_part, port_raw)) = candidate.rsplit_once(':') {
            if host_part.contains(':')
                || host_part.is_empty()
                || port_raw.is_empty()
                || !port_raw.bytes().all(|b| b.is_ascii_digit())
            {
                None
            } else {
                port_raw
                    .parse::<u16>()
                    .ok()
                    .map(|port| (host_part, Some(port)))
            }
        } else if candidate.is_empty() {
            None
        } else {
            Some((candidate, None))
        };
        let Some((host_part, port_part)) = parsed else {
            value.zeroize();
            return false;
        };
        let port_ok = match port_part {
            Some(port) => port == effective_port,
            None => is_default_effective,
        };
        let keep = host_part.eq_ignore_ascii_case(bare_host) && port_ok;
        if !keep {
            value.zeroize();
        }
        keep
    });
}

#[allow(clippy::too_many_arguments)]
fn execute_with_redirects(
    agent: &ureq::Agent,
    plain_agent: Option<&ureq::Agent>,
    wire_status: &WireStatusSlot,
    mut current_url: Url,
    mut method: String,
    mut headers: ZeroizingHeaders,
    mut body: Option<Cow<'_, [u8]>>,
    max_redirects: usize,
    redirect_policy: RedirectPolicy,
    allow_private_ips: bool,
    allow_insecure_redirects: bool,
    proxy: Option<&str>,
    deadline: Instant,
    cancel: Option<&AtomicBool>,
) -> Result<(ureq::http::Response<ureq::Body>, Url, bool), FetchError> {
    let mut redirects_followed: usize = 0;
    let initial_origin = current_url.origin();
    let mut strip_client_auth = false;

    let result = loop {
        let hop_agent = if strip_client_auth {
            plain_agent.unwrap_or(agent)
        } else {
            agent
        };
        if cancel.is_some_and(|flag| flag.load(Ordering::Acquire))
            || crate::fetch::security::bound_is_cancelled()
        {
            break Err(FetchError::Cancelled);
        }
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

        strip_mismatched_host_for_pinned_proxy(
            &mut headers,
            &current_url,
            allow_private_ips,
            proxy,
        );

        let mut builder = ureq::http::Request::builder()
            .method(method.as_str())
            .uri(current_url.as_str());
        for (name, value) in headers.iter() {
            builder = builder.header(name.as_str(), value.as_str());
        }

        let call_result = match body.as_deref() {
            Some(bytes) => match builder.body(bytes) {
                Ok(req) => {
                    let req = hop_agent
                        .configure_request(req)
                        .timeout_global(Some(remaining))
                        .build();
                    hop_agent.run(req)
                }
                Err(err) => Err(ureq::Error::Http(err)),
            },
            None => match builder.body(()) {
                Ok(req) => {
                    let req = hop_agent
                        .configure_request(req)
                        .timeout_global(Some(remaining))
                        .build();
                    hop_agent.run(req)
                }
                Err(err) => Err(ureq::Error::Http(err)),
            },
        };

        let response = match call_result {
            Ok(resp) => resp,
            Err(err) => break Err(classify_ureq_error(err, &current_url, deadline, cancel)),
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

                        let next_url = match validate_redirect_url(
                            &current_url,
                            &location,
                            allow_private_ips,
                            allow_insecure_redirects,
                        ) {
                            Ok(next) => next,
                            Err(err) => break Err(err),
                        };
                        // Re-bind destination policy on every redirect hop:
                        // a proxy must never be able to reach a private
                        // origin the direct resolver would have refused.
                        if let Err(err) = validate_proxy_destination(
                            proxy,
                            &next_url,
                            allow_private_ips,
                            deadline,
                        ) {
                            break Err(err);
                        }

                        if next_url.origin() != initial_origin {
                            // Do not present the original origin's client certificate
                            // to a different origin on later hops.
                            strip_client_auth = true;
                        }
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

    for (name, value) in headers.iter_mut() {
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

fn response_can_carry_body(method: &str, status: u16) -> bool {
    method != "HEAD" && !(100..200).contains(&status) && !matches!(status, 204 | 205 | 304)
}

fn decode_if_needed(
    headers: &[(String, String)],
    wire: Vec<u8>,
    wire_hold: Option<FetchByteReservation>,
    max_response_bytes: usize,
    url: &Url,
    byte_budget: Option<&Arc<FetchByteBudget>>,
    deadline: Instant,
) -> Result<(Vec<u8>, bool, Option<FetchByteReservation>), FetchError> {
    use crate::fetch::decode::{ContentDecoderPipeline, parse_content_encodings_strict};
    let redacted = redact_url(url);
    match parse_content_encodings_strict(headers, &redacted)? {
        Some(codings) => {
            // Charge the buffered Brotli workspace against the isolate
            // budget for the pipeline's lifetime (cells release on drop).
            let external_budget: Option<Arc<dyn FetchMemoryBudget>> = byte_budget.map(|budget| {
                Arc::new(FetchByteBudgetBrotliAdapter::new(Arc::clone(budget)))
                    as Arc<dyn FetchMemoryBudget>
            });
            let mut pipeline = ContentDecoderPipeline::new(
                &codings,
                wire,
                max_response_bytes,
                redacted.clone(),
                external_budget,
            )?;
            let mut out = Vec::new();
            let mut decoded = BudgetLedger::new(byte_budget);
            loop {
                if crate::fetch::security::bound_is_cancelled() {
                    return Err(FetchError::Cancelled);
                }
                // A slow/large compressed body must not succeed past
                // the absolute request deadline just because every
                // byte already arrived: decompression time counts.
                if Instant::now() >= deadline {
                    return Err(FetchError::Timeout {
                        url: redacted.clone(),
                    });
                }
                let (chunk, done) = pipeline.drain_with_eof(true, 64 * 1024)?;
                decoded.charge(chunk.len())?;
                out.try_reserve_exact(chunk.len())
                    .map_err(|_| FetchError::Limit)?;
                out.extend_from_slice(&chunk);
                if done {
                    // The final drain may itself have consumed the
                    // remaining budget time (or a cancel may have
                    // landed during it): re-check BOTH before
                    // reporting success past the deadline/cancel.
                    if crate::fetch::security::bound_is_cancelled() {
                        return Err(FetchError::Cancelled);
                    }
                    if Instant::now() >= deadline {
                        return Err(FetchError::Timeout {
                            url: redacted.clone(),
                        });
                    }
                    drop(wire_hold);
                    return Ok((out, true, decoded.take()));
                }
                if chunk.is_empty() {
                    return Err(FetchError::Network {
                        url: redacted,
                        reason: "truncated encoded HTTP response body",
                    });
                }
            }
        }
        None => Ok((wire, false, wire_hold)),
    }
}

fn rewrite_decoded_headers(headers: &mut Vec<(String, String)>, decoded_len: usize) {
    headers.retain(|(name, _)| !name.eq_ignore_ascii_case("content-encoding"));
    let len = decoded_len.to_string();
    if let Some((_, value)) = headers
        .iter_mut()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
    {
        *value = len;
    }
}

const MAX_PEM_BYTES: u64 = 1024 * 1024;

/// Reads a PEM file from the already-opened handle.
///
/// The file is opened with `O_NONBLOCK` on Unix, `fstat`'d, and rejected unless
/// it is a non-empty regular file of at most 1 MiB. Bytes are read from that
/// same handle, so a metadata-then-read swap cannot redirect the read.
pub(crate) fn read_pem_limited(path: &Path) -> Result<Zeroizing<Vec<u8>>, FetchError> {
    let mut file = open_pem_file(path)?;
    let meta = file.metadata().map_err(|_| FetchError::InvalidOption {
        reason: "TLS PEM path could not be read",
    })?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_PEM_BYTES {
        return Err(FetchError::InvalidOption {
            reason: "TLS PEM path must be a non-empty file of at most 1 MiB",
        });
    }
    let mut buf = Zeroizing::new(Vec::new());
    Read::by_ref(&mut file)
        .take(MAX_PEM_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|_| FetchError::InvalidOption {
            reason: "TLS PEM path could not be read",
        })?;
    if buf.is_empty() || buf.len() as u64 > MAX_PEM_BYTES {
        return Err(FetchError::InvalidOption {
            reason: "TLS PEM path must be a non-empty file of at most 1 MiB",
        });
    }
    Ok(buf)
}

fn open_pem_file(path: &Path) -> Result<File, FetchError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    options.open(path).map_err(|_| FetchError::InvalidOption {
        reason: "TLS PEM path could not be read",
    })
}

fn rustls_config_from_paths(
    ca_path: Option<&Path>,
    cert_path: Option<&Path>,
    key_path: Option<&Path>,
) -> Result<Arc<rustls::ClientConfig>, FetchError> {
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut roots = rustls::RootCertStore::empty();
    if let Some(path) = ca_path {
        let pem = read_pem_limited(path)?;
        let mut any = false;
        for item in rustls_pki_types::CertificateDer::pem_slice_iter(&pem) {
            let cert = item.map_err(|_| FetchError::InvalidOption {
                reason: "TLS CA PEM could not be parsed",
            })?;
            roots.add(cert).map_err(|_| FetchError::InvalidOption {
                reason: "TLS CA PEM could not be parsed",
            })?;
            any = true;
        }
        if !any {
            return Err(FetchError::InvalidOption {
                reason: "TLS CA PEM did not contain a certificate",
            });
        }
    } else {
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    }
    let builder = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| FetchError::InvalidOption {
            reason: "TLS configuration error",
        })?
        .with_root_certificates(roots);
    if cert_path.is_some() != key_path.is_some() {
        return Err(FetchError::InvalidOption {
            reason: "tlsClientCertPemPath and tlsClientKeyPemPath must be set together",
        });
    }
    let mut cfg = if let (Some(cert_path), Some(key_path)) = (cert_path, key_path) {
        let cert_pem = read_pem_limited(cert_path)?;
        let key_pem = read_pem_limited(key_path)?;
        prevalidate_client_auth(&cert_pem, &key_pem)?;
        let certs = rustls_pki_types::CertificateDer::pem_slice_iter(&cert_pem)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| FetchError::InvalidOption {
                reason: "TLS client certificate PEM could not be parsed",
            })?;
        let key = rustls_pki_types::PrivateKeyDer::from_pem_slice(&key_pem).map_err(|_| {
            FetchError::InvalidOption {
                reason: "TLS client key PEM could not be parsed",
            }
        })?;
        builder
            .with_client_auth_cert(certs, key)
            .map_err(|_| FetchError::InvalidOption {
                reason: "TLS client certificate and key do not match",
            })?
    } else {
        builder.with_no_client_auth()
    };
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(cfg))
}

fn tls_config_for(
    ca_path: Option<&Path>,
    cert_path: Option<&Path>,
    key_path: Option<&Path>,
) -> Result<ureq::tls::TlsConfig, FetchError> {
    if ca_path.is_none() && cert_path.is_none() && key_path.is_none() {
        return Ok(default_tls_config());
    }
    if cert_path.is_some() != key_path.is_some() {
        return Err(FetchError::InvalidOption {
            reason: "tlsClientCertPemPath and tlsClientKeyPemPath must be set together",
        });
    }
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut builder = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(provider);
    if let Some(path) = ca_path {
        let pem = read_pem_limited(path)?;
        let mut certs = Vec::new();
        for item in ureq::tls::parse_pem(&pem) {
            match item {
                Ok(ureq::tls::PemItem::Certificate(cert)) => certs.push(cert),
                Ok(_) => {}
                Err(_) => {
                    return Err(FetchError::InvalidOption {
                        reason: "TLS CA PEM could not be parsed",
                    });
                }
            }
        }
        if certs.is_empty() {
            return Err(FetchError::InvalidOption {
                reason: "TLS CA PEM did not contain a certificate",
            });
        }
        builder = builder.root_certs(ureq::tls::RootCerts::new_with_certs(&certs));
    } else {
        builder = builder.root_certs(ureq::tls::RootCerts::WebPki);
    }
    if let (Some(cert_path), Some(key_path)) = (cert_path, key_path) {
        let cert_pem = read_pem_limited(cert_path)?;
        let key_pem = read_pem_limited(key_path)?;
        let (chain, key) = parse_client_identity(&cert_pem, &key_pem)?;
        // Prove the pair parses and matches before ureq's `.expect()` can panic.
        prevalidate_client_auth(&cert_pem, &key_pem)?;
        builder = builder.client_cert(Some(ureq::tls::ClientCert::new_with_certs(&chain, key)));
    }
    Ok(builder.build())
}

fn parse_client_identity(
    cert_pem: &[u8],
    key_pem: &[u8],
) -> Result<
    (
        Vec<ureq::tls::Certificate<'static>>,
        ureq::tls::PrivateKey<'static>,
    ),
    FetchError,
> {
    let mut chain = Vec::new();
    let mut key = None;
    for item in ureq::tls::parse_pem(cert_pem) {
        match item {
            Ok(ureq::tls::PemItem::Certificate(cert)) => chain.push(cert),
            Ok(_) => {}
            Err(_) => {
                return Err(FetchError::InvalidOption {
                    reason: "TLS client certificate PEM could not be parsed",
                });
            }
        }
    }
    for item in ureq::tls::parse_pem(key_pem) {
        match item {
            Ok(ureq::tls::PemItem::PrivateKey(parsed)) => {
                key = Some(parsed);
                break;
            }
            Ok(_) => {}
            Err(_) => {
                return Err(FetchError::InvalidOption {
                    reason: "TLS client key PEM could not be parsed",
                });
            }
        }
    }
    let Some(key) = key else {
        return Err(FetchError::InvalidOption {
            reason: "TLS client key PEM did not contain a private key",
        });
    };
    if chain.is_empty() {
        return Err(FetchError::InvalidOption {
            reason: "TLS client certificate PEM did not contain a certificate",
        });
    }
    Ok((chain, key))
}

fn prevalidate_client_auth(cert_pem: &[u8], key_pem: &[u8]) -> Result<(), FetchError> {
    let certs = rustls_pki_types::CertificateDer::pem_slice_iter(cert_pem)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| FetchError::InvalidOption {
            reason: "TLS client certificate PEM could not be parsed",
        })?;
    if certs.is_empty() {
        return Err(FetchError::InvalidOption {
            reason: "TLS client certificate PEM did not contain a certificate",
        });
    }
    let key = rustls_pki_types::PrivateKeyDer::from_pem_slice(key_pem).map_err(|_| {
        FetchError::InvalidOption {
            reason: "TLS client key PEM could not be parsed",
        }
    })?;
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| FetchError::InvalidOption {
            reason: "TLS client certificate and key do not match",
        })?
        .with_root_certificates(rustls::RootCertStore::empty())
        .with_client_auth_cert(certs, key)
        .map_err(|_| FetchError::InvalidOption {
            reason: "TLS client certificate and key do not match",
        })?;
    Ok(())
}

fn validate_proxy_destination(
    proxy: Option<&str>,
    destination: &Url,
    allow_private_ips: bool,
    deadline: Instant,
) -> Result<(), FetchError> {
    let Some(proxy) = proxy else {
        return Ok(());
    };
    if allow_private_ips {
        return Ok(());
    }
    // Literal private destinations and proxy hosts are already rejected. Resolve
    // both names before the proxy is dialed so a public proxy cannot reach a
    // private origin that this process never looked up.
    crate::fetch::security::check_url_ssrf(destination, false)?;
    resolve_host_for_ssrf(destination, deadline)?;
    let parsed = Url::parse(proxy).map_err(|_| FetchError::InvalidOption {
        reason: "proxy URL is invalid",
    })?;
    resolve_host_for_ssrf(&parsed, deadline)?;
    Ok(())
}

fn resolve_host_for_ssrf(url: &Url, deadline: Instant) -> Result<(), FetchError> {
    let host = url.host_str().ok_or(FetchError::InvalidOption {
        reason: "proxy host is blocked by SSRF policy",
    })?;
    let port = url.port_or_known_default().unwrap_or(80);
    let netloc = format!("{host}:{port}");
    let resolver = SsrfGuardResolver::new(false, deadline);
    // Pass the request's bound cancellation token into the proxy DNS
    // wait so aborting a proxied fetch unblocks the lookup immediately
    // instead of waiting until the DNS deadline.
    let bound_cancel = crate::fetch::security::bound_cancel_flag();
    match resolver.resolve_cancellable(&netloc, bound_cancel.as_deref(), Some(deadline)) {
        Ok(_) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::ConnectionAborted => Err(FetchError::Cancelled),
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => Err(FetchError::SsrfBlocked {
            url: redact_url(url),
        }),
        Err(err) if err.kind() == io::ErrorKind::TimedOut => Err(FetchError::DnsTimeout {
            url: redact_url(url),
        }),
        Err(_) => Err(FetchError::InvalidOption {
            reason: "proxy host is blocked by SSRF policy",
        }),
    }
}

fn proxy_for(
    proxy: Option<&str>,
    allow_private_ips: bool,
    deadline: Instant,
) -> Result<Option<ureq::Proxy>, FetchError> {
    let Some(proxy) = proxy else {
        return Ok(None);
    };
    if proxy.len() > 2048 || proxy.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0) {
        return Err(FetchError::InvalidOption {
            reason: "proxy URL is invalid",
        });
    }
    let parsed = Url::parse(proxy).map_err(|_| FetchError::InvalidOption {
        reason: "proxy URL is invalid",
    })?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err(FetchError::InvalidOption {
            reason: "proxy URL must use http or https (CONNECT); socks proxies are not supported",
        });
    }
    if parsed.scheme() == "http" && (!parsed.username().is_empty() || parsed.password().is_some()) {
        return Err(FetchError::InvalidOption {
            reason: "cleartext http proxy URLs must not embed proxy credentials",
        });
    }
    crate::fetch::security::check_url_ssrf(&parsed, allow_private_ips).map_err(|_| {
        FetchError::InvalidOption {
            reason: "proxy host is blocked by SSRF policy",
        }
    })?;
    if !allow_private_ips {
        // Proxy setup DNS shares the request's absolute deadline; it must
        // never start a fresh DNS timeout window.
        resolve_host_for_ssrf(&parsed, deadline)?;
    }
    // ureq speaks HTTP CONNECT for HTTPS targets, so the TLS session is
    // end-to-end with the origin. A cleartext http:// proxy sees only the
    // target authority, not the HTTPS payload. Credentials are refused above
    // unless the proxy URL itself is https.
    ureq::Proxy::new(proxy)
        .map(Some)
        .map_err(|_| FetchError::InvalidOption {
            reason: "proxy URL is invalid",
        })
}

fn read_bounded_body(
    mut reader: impl Read,
    limit: usize,
    deadline: Instant,
    url: &Url,
    cancel: Option<&AtomicBool>,
    byte_budget: Option<&Arc<FetchByteBudget>>,
) -> Result<(Vec<u8>, Option<FetchByteReservation>), FetchError> {
    let mut body = Vec::new();
    let mut ledger = BudgetLedger::new(byte_budget);
    let mut chunk = [0u8; 16 * 1024];

    loop {
        if cancel.is_some_and(|flag| flag.load(Ordering::Acquire))
            || crate::fetch::security::bound_is_cancelled()
        {
            return Err(FetchError::Cancelled);
        }
        if Instant::now() >= deadline {
            return Err(FetchError::Timeout {
                url: redact_url(url),
            });
        }
        let n = match reader.read(&mut chunk) {
            // EOF arriving AFTER cancellation or deadline expiry is not
            // a successful body: recheck both on the `Ok(0)` branch
            // before returning `Ok`.
            Ok(0) => {
                if cancel.is_some_and(|flag| flag.load(Ordering::Acquire))
                    || crate::fetch::security::bound_is_cancelled()
                {
                    return Err(FetchError::Cancelled);
                }
                if Instant::now() >= deadline {
                    return Err(FetchError::Timeout {
                        url: redact_url(url),
                    });
                }
                return Ok((body, ledger.take()));
            }
            Ok(n) => n,
            // Cancellation observed at blocking-read failure wins
            // FIRST (same classification as the ureq transport path):
            // a cancel landing while `read` is blocked surfaces here
            // as that read's error, never as a generic network error.
            Err(_)
                if cancel.is_some_and(|flag| flag.load(Ordering::Acquire))
                    || crate::fetch::security::bound_is_cancelled() =>
            {
                return Err(FetchError::Cancelled);
            }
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
        ledger.charge(n)?;
        body.try_reserve_exact(n).map_err(|_| FetchError::Io {
            reason: "failed to allocate response body".to_owned(),
        })?;
        body.extend_from_slice(&chunk[..n]);
    }
}

fn classify_ureq_error(
    error: ureq::Error,
    url: &Url,
    deadline: Instant,
    cancel_flag: Option<&AtomicBool>,
) -> FetchError {
    let redacted = redact_url(url);
    let flag_cancelled = cancel_flag.is_some_and(|flag| flag.load(Ordering::Acquire));

    // Cancellation wins over every transport-flavoured error: the
    // internal cancel sentinel is `ConnectionAborted` I/O (including
    // cancelled proxy DNS resolution in the connector), and a
    // connector may also surface it as a proxy-connect failure. It
    // must never be flattened to a generic network error.
    if flag_cancelled || crate::fetch::security::bound_is_cancelled() {
        return FetchError::Cancelled;
    }

    match error {
        ureq::Error::Io(io_err) => {
            let kind = io_err.kind();
            // `ConnectionAborted` is cancellation ONLY when this
            // request was actually cancelled (flag or bound cancel,
            // both handled above). A genuine TLS/socket
            // `ConnectionAborted` failure with no cancellation in
            // flight stays a network/TLS error — conflating the two
            // reported every aborted TLS handshake as `Cancelled`.
            if kind == io::ErrorKind::ConnectionAborted
                && (flag_cancelled || crate::fetch::security::bound_is_cancelled())
            {
                return FetchError::Cancelled;
            }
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

#[allow(clippy::too_many_arguments)]
fn commit_temp_file(
    guard: &mut TempFileGuard,
    file: &File,
    dest_path: &Path,
    parent_dir: &Path,
    overwrite: bool,
    cancel: Option<&Arc<AtomicBool>>,
    deadline: Instant,
    redacted: &str,
) -> Result<(), FetchError> {
    let _ = parent_dir;
    let _ = file;
    #[cfg(unix)]
    {
        commit_temp_file_unix(
            guard, file, dest_path, overwrite, cancel, deadline, redacted,
        )
    }
    #[cfg(windows)]
    {
        let parent = guard.parent_dir.as_ref().ok_or_else(|| FetchError::Io {
            reason: "anchored parent directory unavailable".to_owned(),
        })?;
        // Rename the SAME exclusively-held temp handle used for writing —
        // never close and reopen the temp file by name.
        let temp = guard.temp_file.as_ref().ok_or_else(|| FetchError::Io {
            reason: "temporary download handle unavailable".to_owned(),
        })?;
        let final_name = dest_path.file_name().ok_or(FetchError::InvalidOption {
            reason: "destination path must name a file",
        })?;
        check_download_still_live(cancel, deadline, redacted)?;
        let pre_commit = || {
            // Preserve the deadline-vs-cancel distinction through the
            // `io::Error` callback boundary: a deadline expiry must
            // surface as `FetchError::Timeout` after the rename, not
            // be flattened to a generic abort/I/O error.
            check_download_still_live(cancel, deadline, redacted).map_err(|err| {
                let kind = if matches!(err, FetchError::Timeout { .. }) {
                    io::ErrorKind::TimedOut
                } else {
                    io::ErrorKind::ConnectionAborted
                };
                io::Error::new(kind, err.to_string())
            })
        };
        match crate::fetch_socket_windows::rename_temp_relative(
            parent,
            temp,
            final_name,
            overwrite,
            Some(&pre_commit),
        ) {
            Ok(()) => guard.disarm(),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                return Err(FetchError::AlreadyExists);
            }
            Err(err) if err.kind() == io::ErrorKind::InvalidInput => {
                return Err(FetchError::InvalidOption {
                    reason: "destination path must not be a symlink, reparse point, or directory",
                });
            }
            Err(err) if err.kind() == io::ErrorKind::TimedOut => {
                return Err(FetchError::Timeout {
                    url: redacted.to_owned(),
                });
            }
            Err(err) => return Err(map_io_error(err)),
        }
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = parent_dir;
        check_download_still_live(cancel, deadline, redacted)?;
        if overwrite {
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
                Err(_) => {
                    return Err(FetchError::Io {
                        reason: "atomic no-replace commit unsupported by filesystem".to_owned(),
                    });
                }
            }
        }
        Ok(())
    }
}

#[cfg(unix)]
#[allow(clippy::useless_conversion)]
fn stat_dev_u64<Dev: TryInto<u64>>(dev: Dev) -> u64 {
    dev.try_into().unwrap_or(u64::MAX)
}

#[cfg(unix)]
fn rustix_io_error(err: rustix::io::Errno) -> FetchError {
    map_io_error(io::Error::from_raw_os_error(err.raw_os_error()))
}

/// Verifies the committed `final_name` inside the anchored parent is the
/// exact inode our open temp `File` refers to (`st_dev`/`st_ino` via the
/// `stat_dev_u64` cast, which is also the macOS `i32`-`st_dev` fix).
#[cfg(unix)]
fn verify_committed_file_matches(
    parent_fd: &rustix::fd::OwnedFd,
    final_name: &std::ffi::OsStr,
    want: (u64, u64),
) -> Result<(), FetchError> {
    let current = rustix::fs::statat(
        parent_fd.as_fd(),
        final_name,
        rustix::fs::AtFlags::SYMLINK_NOFOLLOW,
    )
    .map_err(rustix_io_error)?;
    if stat_dev_u64(current.st_dev) != want.0 || current.st_ino != want.1 {
        return Err(FetchError::InvalidOption {
            reason: "destination parent directory changed during download",
        });
    }
    Ok(())
}

#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
fn commit_temp_file_unix(
    guard: &mut TempFileGuard,
    file: &File,
    dest_path: &Path,
    overwrite: bool,
    cancel: Option<&Arc<AtomicBool>>,
    deadline: Instant,
    redacted: &str,
) -> Result<(), FetchError> {
    use rustix::fs::{AtFlags, FileType};
    let parent_fd_owned = guard
        .parent_fd
        .as_ref()
        .ok_or_else(|| FetchError::Io {
            reason: "anchored parent directory unavailable".to_owned(),
        })?
        .try_clone()
        .map_err(map_io_error)?;
    let parent_fd = &parent_fd_owned;
    let final_name = dest_path.file_name().ok_or(FetchError::InvalidOption {
        reason: "destination path must name a file",
    })?;
    // Identity of our open temp handle, from its own fd.
    let file_stat = rustix::fs::fstat(file).map_err(rustix_io_error)?;
    let file_identity = (stat_dev_u64(file_stat.st_dev), file_stat.st_ino);

    // Linux `O_TMPFILE` path (no-replace commits only): the anonymous temp
    // inode has no visible directory name to substitute. Link it into place
    // by fd (`/proc/self/fd/N`, following the fd symlink) inside the
    // anchored parent, then prove the final name is our inode.
    #[cfg(target_os = "linux")]
    if guard.is_anonymous_tmpfile {
        use std::os::unix::io::AsRawFd as _;
        if guard.tmp_identity.is_some_and(|id| id != file_identity) {
            return Err(FetchError::InvalidOption {
                reason: "destination parent directory changed during download",
            });
        }
        check_download_still_live(cancel, deadline, redacted)?;
        let proc_fd = format!("/proc/self/fd/{}", file.as_raw_fd());
        match rustix::fs::linkat(
            rustix::fs::CWD,
            proc_fd.as_str(),
            parent_fd.as_fd(),
            final_name,
            AtFlags::SYMLINK_FOLLOW,
        ) {
            Ok(()) => {}
            Err(err) if err.raw_os_error() == libc::EEXIST => {
                return Err(FetchError::AlreadyExists);
            }
            Err(err) => return Err(rustix_io_error(err)),
        }
        if verify_committed_file_matches(parent_fd, final_name, file_identity).is_err() {
            // NEVER unlink `final_name` here: a mismatch means a concurrent
            // writer already replaced it after our atomic commit, and
            // unlinking would delete THEIR file. Just fail; the anonymous
            // inode is reclaimed by closing our fd.
            return Err(FetchError::InvalidOption {
                reason: "destination parent directory changed during download",
            });
        }
        guard.disarm();
        if let Ok(cloned) = parent_fd.try_clone() {
            let _ = File::from(cloned).sync_all();
        }
        return Ok(());
    }
    if guard.is_anonymous_tmpfile {
        // `O_TMPFILE` guards are only created on Linux.
        return Err(FetchError::Io {
            reason: "anonymous temporary download unavailable on this platform".to_owned(),
        });
    }
    // Staged path: temp lives as "part" inside the private 0700 staging
    // directory. Re-verify staging ownership/mode and part identity right
    // before the commit syscall, then move/link out of the staging dirfd
    // directly into the anchored parent.
    let staging_fd_owned = guard
        .staging_fd
        .as_ref()
        .ok_or_else(|| FetchError::Io {
            reason: "temporary download staging unavailable".to_owned(),
        })?
        .try_clone()
        .map_err(map_io_error)?;
    let staging_dir_name = guard
        .staging_dir_name
        .clone()
        .ok_or_else(|| FetchError::Io {
            reason: "temporary download staging unavailable".to_owned(),
        })?;
    let staging_fd = &staging_fd_owned;
    {
        let stage_stat = rustix::fs::fstat(staging_fd).map_err(rustix_io_error)?;
        if stage_stat.st_uid != rustix::process::geteuid().as_raw()
            || (stage_stat.st_mode & 0o077) != 0
        {
            return Err(FetchError::InvalidOption {
                reason: "destination parent directory changed during download",
            });
        }
        let current = rustix::fs::statat(staging_fd.as_fd(), "part", AtFlags::SYMLINK_NOFOLLOW)
            .map_err(rustix_io_error)?;
        let current_identity = (stat_dev_u64(current.st_dev), current.st_ino);
        if current_identity != file_identity
            || guard.tmp_identity.is_some_and(|id| id != current_identity)
        {
            return Err(FetchError::InvalidOption {
                reason: "destination parent directory changed during download",
            });
        }
    }
    if overwrite {
        match rustix::fs::statat(parent_fd.as_fd(), final_name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => {
                let kind = FileType::from_raw_mode(stat.st_mode);
                if kind.is_symlink() || kind.is_dir() {
                    return Err(FetchError::InvalidOption {
                        reason: "destination path must not be a symlink, reparse point, or directory",
                    });
                }
            }
            Err(err) if err.raw_os_error() == libc::ENOENT => {}
            Err(err) => return Err(rustix_io_error(err)),
        }
        check_download_still_live(cancel, deadline, redacted)?;
        rustix::fs::renameat(staging_fd.as_fd(), "part", parent_fd.as_fd(), final_name)
            .map_err(rustix_io_error)?;
        if verify_committed_file_matches(parent_fd, final_name, file_identity).is_err() {
            // NEVER unlink `final_name` here: a concurrent writer may have
            // replaced it after our rename; unlinking would delete THEIR
            // file. Fail instead — `guard`'s drop still removes our
            // staging dir (and any leftover "part").
            return Err(FetchError::InvalidOption {
                reason: "destination parent directory changed during download",
            });
        }
        let _ = rustix::fs::unlinkat(
            parent_fd.as_fd(),
            staging_dir_name.as_str(),
            AtFlags::REMOVEDIR,
        );
        guard.disarm();
    } else {
        check_download_still_live(cancel, deadline, redacted)?;
        match rustix::fs::linkat(
            staging_fd.as_fd(),
            "part",
            parent_fd.as_fd(),
            final_name,
            AtFlags::empty(),
        ) {
            Ok(()) => {
                let _ = rustix::fs::unlinkat(staging_fd.as_fd(), "part", AtFlags::empty());
                if verify_committed_file_matches(parent_fd, final_name, file_identity).is_err() {
                    // NEVER unlink `final_name` (see above): it may be a
                    // concurrent writer's file. Fail; guard drop cleans
                    // our staging dir.
                    return Err(FetchError::InvalidOption {
                        reason: "destination parent directory changed during download",
                    });
                }
                let _ = rustix::fs::unlinkat(
                    parent_fd.as_fd(),
                    staging_dir_name.as_str(),
                    AtFlags::REMOVEDIR,
                );
                guard.disarm();
            }
            Err(err) if err.raw_os_error() == libc::EEXIST => {
                return Err(FetchError::AlreadyExists);
            }
            Err(err)
                if matches!(
                    err.raw_os_error(),
                    libc::EOPNOTSUPP | libc::ENOSYS | libc::EPERM
                ) =>
            {
                #[cfg(target_os = "linux")]
                {
                    check_download_still_live(cancel, deadline, redacted)?;
                    match rustix::fs::renameat_with(
                        staging_fd.as_fd(),
                        "part",
                        parent_fd.as_fd(),
                        final_name,
                        rustix::fs::RenameFlags::NOREPLACE,
                    ) {
                        Ok(()) => {
                            if verify_committed_file_matches(parent_fd, final_name, file_identity)
                                .is_err()
                            {
                                // NEVER unlink `final_name` (see above): it
                                // may be a concurrent writer's file. Fail;
                                // guard drop cleans our staging dir.
                                return Err(FetchError::InvalidOption {
                                    reason: "destination parent directory changed during download",
                                });
                            }
                            let _ = rustix::fs::unlinkat(
                                parent_fd.as_fd(),
                                staging_dir_name.as_str(),
                                AtFlags::REMOVEDIR,
                            );
                            guard.disarm();
                        }
                        Err(rename_err) if rename_err.raw_os_error() == libc::EEXIST => {
                            return Err(FetchError::AlreadyExists);
                        }
                        Err(rename_err) => return Err(rustix_io_error(rename_err)),
                    }
                }
                #[cfg(not(target_os = "linux"))]
                {
                    return Err(FetchError::Io {
                        reason: "atomic no-replace commit unsupported by filesystem".to_owned(),
                    });
                }
            }
            Err(err) => return Err(rustix_io_error(err)),
        }
    }
    if let Ok(cloned) = parent_fd.try_clone() {
        let _ = File::from(cloned).sync_all();
    }
    Ok(())
}

/// RAII guard that removes the temporary download file if not disarmed.
struct TempFileGuard {
    path: PathBuf,
    #[cfg(unix)]
    parent_fd: Option<rustix::fd::OwnedFd>,
    #[cfg(unix)]
    tmp_name: Option<String>,
    #[cfg(unix)]
    tmp_identity: Option<(u64, u64)>,
    /// Anonymous `O_TMPFILE` inode: closing the fd reclaims it; `Drop`
    /// must NEVER unlink `path` (which is the parent directory!).
    #[cfg(unix)]
    is_anonymous_tmpfile: bool,
    /// Private `0700` staging directory inside the anchored parent (the
    /// swap-window fix): the `"part"` temp lives inside it, never as a
    /// named entry directly in the caller-visible parent.
    #[cfg(unix)]
    staging_dir_name: Option<String>,
    #[cfg(unix)]
    staging_fd: Option<rustix::fd::OwnedFd>,
    #[cfg(windows)]
    parent_dir: Option<File>,
    #[cfg(windows)]
    tmp_name: Option<String>,
    #[cfg(windows)]
    temp_file: Option<File>,
    active: bool,
}

impl TempFileGuard {
    #[cfg(not(any(unix, windows)))]
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            #[cfg(windows)]
            parent_dir: None,
            #[cfg(windows)]
            tmp_name: None,
            #[cfg(windows)]
            temp_file: None,
            active: true,
        }
    }

    #[cfg(unix)]
    fn anchored_staged(
        path: PathBuf,
        parent_fd: rustix::fd::OwnedFd,
        staging_dir_name: String,
        staging_fd: rustix::fd::OwnedFd,
        tmp_identity: (u64, u64),
    ) -> Self {
        Self {
            path,
            parent_fd: Some(parent_fd),
            tmp_name: Some("part".to_owned()),
            tmp_identity: Some(tmp_identity),
            is_anonymous_tmpfile: false,
            staging_dir_name: Some(staging_dir_name),
            staging_fd: Some(staging_fd),
            active: true,
        }
    }

    /// Anonymous `O_TMPFILE` guard: no directory entry exists until the
    /// fd is linked into place, so `Drop` has nothing to unlink (closing
    /// the last fd discards the inode).
    #[cfg(target_os = "linux")]
    fn anchored_tmpfile(
        path: PathBuf,
        parent_fd: rustix::fd::OwnedFd,
        tmp_identity: (u64, u64),
    ) -> Self {
        Self {
            path,
            parent_fd: Some(parent_fd),
            tmp_name: None,
            tmp_identity: Some(tmp_identity),
            is_anonymous_tmpfile: true,
            staging_dir_name: None,
            staging_fd: None,
            active: true,
        }
    }

    #[cfg(windows)]
    fn anchored_windows(
        path: PathBuf,
        parent_dir: File,
        tmp_name: String,
        temp_file: File,
    ) -> Self {
        Self {
            path,
            parent_dir: Some(parent_dir),
            tmp_name: Some(tmp_name),
            temp_file: Some(temp_file),
            active: true,
        }
    }

    /// Interim guard constructed IMMEDIATELY after the temp file is
    /// created, holding the original (not yet duplicated) handle: if
    /// either `try_clone` below fails, dropping this guard deletes the
    /// staging file through the still-open handle instead of leaking
    /// it in the destination directory.
    #[cfg(windows)]
    fn anchored_windows_pending(path: PathBuf, tmp_name: String, temp_file: File) -> Self {
        Self {
            path,
            parent_dir: None,
            tmp_name: Some(tmp_name),
            temp_file: Some(temp_file),
            active: true,
        }
    }

    #[cfg(not(unix))]
    #[allow(dead_code)]
    fn path(&self) -> &Path {
        &self.path
    }

    fn disarm(&mut self) {
        self.active = false;
    }
}

/// RAII cleanup for a freshly-created private staging directory during
/// `create_unique_temp_file`: constructed IMMEDIATELY after `mkdirat`
/// succeeds (and updated as soon as `"part"` is opened), so ANY failure
/// between then and the handoff to [`TempFileGuard`] — `fstat` failure,
/// `try_clone` failure, `openat` failure — unlinks `"part"` (when created)
/// and `REMOVEDIR`s the staging directory with zero leftovers. Holds its
/// own clones of the parent/staging fds; `disarm` transfers ownership to
/// the returned [`TempFileGuard`].
#[cfg(unix)]
struct StagingCleanupGuard {
    parent_fd: Option<rustix::fd::OwnedFd>,
    staging_fd: Option<rustix::fd::OwnedFd>,
    staging_name: String,
    part_created: bool,
    active: bool,
}

#[cfg(unix)]
impl StagingCleanupGuard {
    fn new(parent_fd: rustix::fd::OwnedFd, staging_name: String) -> Self {
        Self {
            parent_fd: Some(parent_fd),
            staging_fd: None,
            staging_name,
            part_created: false,
            active: true,
        }
    }

    fn set_staging_fd(&mut self, staging_fd: rustix::fd::OwnedFd) {
        self.staging_fd = Some(staging_fd);
    }

    fn mark_part_created(&mut self) {
        self.part_created = true;
    }

    fn disarm(&mut self) {
        self.active = false;
    }
}

#[cfg(unix)]
impl Drop for StagingCleanupGuard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        if self.part_created
            && let Some(staging_fd) = &self.staging_fd
        {
            let _ = rustix::fs::unlinkat(staging_fd.as_fd(), "part", rustix::fs::AtFlags::empty());
        }
        if let Some(parent_fd) = &self.parent_fd {
            let _ = rustix::fs::unlinkat(
                parent_fd.as_fd(),
                self.staging_name.as_str(),
                rustix::fs::AtFlags::REMOVEDIR,
            );
        }
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if self.active {
            // Anonymous O_TMPFILE: closing the open File reclaims the
            // inode. `self.path` is the PARENT directory — unlinking it
            // here would be catastrophic. Return unconditionally.
            #[cfg(unix)]
            if self.is_anonymous_tmpfile {
                return;
            }
            // Staged temp: unlink "part" inside the private staging dirfd,
            // then remove the staging directory itself via the anchored
            // parent. Never fall through to `remove_file(&self.path)`.
            #[cfg(unix)]
            if let (Some(parent_fd), Some(staging_name)) = (&self.parent_fd, &self.staging_dir_name)
            {
                if let Some(staging_fd) = &self.staging_fd {
                    let _ = rustix::fs::unlinkat(
                        staging_fd.as_fd(),
                        "part",
                        rustix::fs::AtFlags::empty(),
                    );
                }
                let _ = rustix::fs::unlinkat(
                    parent_fd.as_fd(),
                    staging_name.as_str(),
                    rustix::fs::AtFlags::REMOVEDIR,
                );
                return;
            }
            #[cfg(unix)]
            if let (Some(fd), Some(name)) = (&self.parent_fd, &self.tmp_name) {
                let _ =
                    rustix::fs::unlinkat(fd.as_fd(), name.as_str(), rustix::fs::AtFlags::empty());
                return;
            }
            #[cfg(windows)]
            if let Some(temp) = self.temp_file.take() {
                // Delete through the same held handle — never reopen by name.
                crate::fetch_socket_windows::delete_open_temp(&temp);
                return;
            }
            #[cfg(windows)]
            if let (Some(parent), Some(name)) = (&self.parent_dir, &self.tmp_name) {
                crate::fetch_socket_windows::delete_temp_relative(
                    parent,
                    std::ffi::OsStr::new(name.as_str()),
                );
                return;
            }
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Opens the validated parent directory as an anchored descriptor, walking
/// canonical components with `O_NOFOLLOW|O_DIRECTORY|O_CLOEXEC` so a swapped
/// symlink component can never redirect temp creation or the commit.
#[cfg(unix)]
fn open_parent_dir_anchored(expected_canon: &Path) -> Result<rustix::fd::OwnedFd, FetchError> {
    use rustix::fs::{CWD, Mode, OFlags, openat};
    use std::os::unix::fs::MetadataExt as _;
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
    let mut cur = if expected_canon.is_absolute() {
        openat(CWD, "/", flags, Mode::empty()).map_err(rustix_io_error)?
    } else {
        openat(CWD, ".", flags, Mode::empty()).map_err(rustix_io_error)?
    };
    for component in expected_canon.components() {
        match component {
            std::path::Component::RootDir
            | std::path::Component::CurDir
            | std::path::Component::Prefix(_) => {}
            std::path::Component::ParentDir => {
                return Err(FetchError::InvalidOption {
                    reason: "destination parent directory must be a non-symlink directory",
                });
            }
            std::path::Component::Normal(name) => {
                cur = openat(cur.as_fd(), name, flags, Mode::empty()).map_err(rustix_io_error)?;
            }
        }
    }
    let fd_stat = rustix::fs::fstat(&cur).map_err(rustix_io_error)?;
    let path_meta = std::fs::metadata(expected_canon).map_err(map_io_error)?;
    // `st_dev` is `i32` on macOS and `u64` on Linux: cast both to `u64`.
    if (fd_stat.st_dev as u64, fd_stat.st_ino as u64) != (path_meta.dev(), path_meta.ino()) {
        return Err(FetchError::InvalidOption {
            reason: "destination parent directory changed during download",
        });
    }
    Ok(cur)
}

#[cfg(unix)]
fn staging_dir_name() -> Result<String, FetchError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| FetchError::Io {
        reason: "could not allocate unique temporary download file".to_owned(),
    })?;
    let mut name = String::with_capacity(48);
    name.push_str(".vael-fetch-stage-");
    for byte in bytes {
        name.push_str(&format!("{byte:02x}"));
    }
    Ok(name)
}

/// Random temp-file name: 16 `getrandom` bytes hex-encoded (32 chars).
fn temp_file_name() -> Result<String, FetchError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| FetchError::Io {
        reason: "could not allocate unique temporary download file".to_owned(),
    })?;
    let mut name = String::with_capacity(48);
    name.push_str(".vael-fetch-");
    for byte in bytes {
        name.push_str(&format!("{byte:02x}"));
    }
    name.push_str(".part");
    Ok(name)
}

fn create_unique_temp_file(
    parent_dir: &Path,
    parent_canon: &Path,
    overwrite: bool,
    deadline: Option<Instant>,
    redacted_url: &str,
) -> Result<(TempFileGuard, File), FetchError> {
    // Post-anchoring liveness recheck: bound cancellation (installed
    // by the caller via `CancelBind`) plus the absolute deadline,
    // re-tested INSIDE here — immediately after the parent directory
    // is opened/verified and again right before each on-disk staging
    // creation below — so a download that expires/cancels while the
    // parent anchor syscall runs never creates a temp file only to
    // unlink it again.
    let check_live = |deadline: Option<Instant>| -> Result<(), FetchError> {
        if crate::fetch::security::bound_is_cancelled() {
            return Err(FetchError::Cancelled);
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            return Err(FetchError::Timeout {
                url: redacted_url.to_owned(),
            });
        }
        Ok(())
    };
    #[cfg(unix)]
    let parent_fd = open_parent_dir_anchored(parent_canon)?;
    #[cfg(windows)]
    let parent_handle = crate::fetch_socket_windows::open_parent_dir_anchored(parent_canon)
        .map_err(map_io_error)?;
    #[cfg(not(any(unix, windows)))]
    let _ = parent_canon;
    let _ = overwrite;
    check_live(deadline)?;

    // Linux no-replace commits prefer an anonymous `O_TMPFILE` inode inside
    // the anchored parent: there is no visible temp filename in the
    // directory for another process to substitute between create and
    // commit. Filesystems without `O_TMPFILE` support
    // (`EOPNOTSUPP`/`EISDIR`) fall through to the named `O_EXCL` path.
    #[cfg(target_os = "linux")]
    // Pre-probe `/proc/self/fd`: the commit path links the anonymous inode
    // by fd (`/proc/self/fd/N`), so an unmounted procfs (containers/chroots)
    // must fall back to the staged path BEFORE any downloading happens.
    if !overwrite && rustix::fs::stat("/proc/self/fd").is_ok() {
        use rustix::fs::{Mode, OFlags, openat};
        // Immediately before the `O_TMPFILE` creation syscall (after
        // the `/proc/self/fd` probe): an expired/cancelled download
        // must create nothing, even if the deadline passed during
        // the probe.
        check_live(deadline)?;
        match openat(
            parent_fd.as_fd(),
            ".",
            OFlags::RDWR | OFlags::TMPFILE | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        ) {
            Ok(fd) => {
                let file = File::from(fd);
                // Verify `/proc/self/fd/<fd>` is reachable right after the
                // open; if not, drop the anonymous fd (reclaiming the
                // inode) and fall through to the staged path below.
                let proc_fd_path = {
                    use std::os::unix::io::AsRawFd as _;
                    format!("/proc/self/fd/{}", file.as_raw_fd())
                };
                if rustix::fs::stat(proc_fd_path.as_str()).is_err() {
                    drop(file);
                } else {
                    let opened = rustix::fs::fstat(&file).map_err(rustix_io_error)?;
                    let identity = (stat_dev_u64(opened.st_dev), opened.st_ino);
                    let cloned = parent_fd.try_clone().map_err(map_io_error)?;
                    return Ok((
                        TempFileGuard::anchored_tmpfile(parent_dir.to_path_buf(), cloned, identity),
                        file,
                    ));
                }
            }
            Err(err)
                if matches!(
                    err.raw_os_error(),
                    libc::EOPNOTSUPP | libc::EISDIR | libc::ENOSYS | libc::EINVAL
                ) =>
            {
                // Fall through to the named temp path below.
            }
            Err(err) => return Err(rustix_io_error(err)),
        }
    }

    for _ in 0..MAX_TEMP_CREATE_ATTEMPTS {
        // Right before creating the staging entry on disk (Unix
        // `mkdirat`/`openat` below, Windows `create_new`): re-test
        // liveness so an expired/cancelled download creates nothing.
        check_live(deadline)?;
        let tmp_name = temp_file_name()?;
        #[cfg(unix)]
        {
            // Private staging directory inside the anchored parent: the
            // temp file is created inside a `0700` directory only we own,
            // so no other process can observe/swap a named temp entry in
            // the caller-visible parent between create and commit.
            use rustix::fs::{AtFlags, Mode, OFlags, mkdirat, openat};
            let _ = &tmp_name;
            let staging_name = staging_dir_name()?;
            // Immediately before the `mkdirat` creation syscall
            // (after random staging-name generation): re-test
            // liveness so an expired/cancelled download creates
            // nothing on disk.
            check_live(deadline)?;
            if let Err(err) = mkdirat(
                parent_fd.as_fd(),
                staging_name.as_str(),
                Mode::from_raw_mode(0o700),
            ) {
                if err.raw_os_error() == libc::EEXIST {
                    continue;
                }
                return Err(rustix_io_error(err));
            }
            // RAII guard IMMEDIATELY after `mkdirat`: any error below
            // (`openat`/`fstat`/`statat`/`try_clone` failures included)
            // drops it, unlinking "part" (once created) and REMOVEDIR-ing
            // the staging directory — zero leftovers on every path. The
            // parent-fd clone for the guard itself can fail before the
            // guard exists, so that one step cleans up manually.
            let guard_parent_fd = match parent_fd.try_clone() {
                Ok(fd) => fd,
                Err(err) => {
                    let _ = rustix::fs::unlinkat(
                        parent_fd.as_fd(),
                        staging_name.as_str(),
                        AtFlags::REMOVEDIR,
                    );
                    return Err(map_io_error(err));
                }
            };
            let mut stage_guard = StagingCleanupGuard::new(guard_parent_fd, staging_name.clone());
            let staging_fd = match openat(
                parent_fd.as_fd(),
                staging_name.as_str(),
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            ) {
                Ok(fd) => fd,
                Err(err) => return Err(rustix_io_error(err)),
            };
            match staging_fd.try_clone() {
                Ok(cloned_stage) => stage_guard.set_staging_fd(cloned_stage),
                Err(err) => return Err(map_io_error(err)),
            }
            // Verify ownership + exact private mode of the staging dir.
            // (`?` drops `stage_guard`, removing the staging directory.)
            let stage_stat = rustix::fs::fstat(&staging_fd).map_err(rustix_io_error)?;
            if stage_stat.st_uid != rustix::process::geteuid().as_raw()
                || (stage_stat.st_mode & 0o777) != 0o700
            {
                return Err(FetchError::InvalidOption {
                    reason: "destination parent directory changed during download",
                });
            }
            // Right before creating the staging FILE on disk: final
            // liveness re-test (`?` drops `stage_guard`, removing the
            // now-empty staging directory).
            check_live(deadline)?;
            match openat(
                staging_fd.as_fd(),
                "part",
                OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                Mode::from_raw_mode(0o600),
            ) {
                Ok(fd) => {
                    stage_guard.mark_part_created();
                    let file = File::from(fd);
                    // On any failure from here the guard drops and unlinks
                    // "part" + the staging dir.
                    let opened = rustix::fs::fstat(&file).map_err(rustix_io_error)?;
                    let named =
                        rustix::fs::statat(staging_fd.as_fd(), "part", AtFlags::SYMLINK_NOFOLLOW)
                            .map_err(rustix_io_error)?;
                    let identity = (stat_dev_u64(opened.st_dev), opened.st_ino);
                    if opened.st_dev != named.st_dev || opened.st_ino != named.st_ino {
                        return Err(FetchError::InvalidOption {
                            reason: "destination parent directory changed during download",
                        });
                    }
                    let cloned = parent_fd.try_clone().map_err(map_io_error)?;
                    let path = parent_dir.join(&staging_name).join("part");
                    stage_guard.disarm();
                    return Ok((
                        TempFileGuard::anchored_staged(
                            path,
                            cloned,
                            staging_name,
                            staging_fd,
                            identity,
                        ),
                        file,
                    ));
                }
                Err(err) if err.raw_os_error() == libc::EEXIST => {
                    continue;
                }
                Err(err) => {
                    return Err(rustix_io_error(err));
                }
            }
        }
        #[cfg(windows)]
        {
            // Immediately before the `create_new` staging-file
            // creation (after random staging-name generation at the
            // top of this loop): re-test liveness so an
            // expired/cancelled download creates nothing on disk.
            check_live(deadline)?;
            // The same liveness re-test runs AGAIN inside
            // `create_temp_file_relative` — after the UTF-16 name
            // preparation and immediately before `NtCreateFile` —
            // mapped onto io kinds here and back to `FetchError`
            // in the match arms below (as commit's `pre_commit`).
            let live_before_create = || {
                check_live(deadline).map_err(|err| {
                    let kind = if matches!(err, FetchError::Timeout { .. }) {
                        io::ErrorKind::TimedOut
                    } else {
                        io::ErrorKind::ConnectionAborted
                    };
                    io::Error::new(kind, err.to_string())
                })
            };
            match crate::fetch_socket_windows::create_temp_file_relative(
                &parent_handle,
                &tmp_name,
                Some(&live_before_create),
            ) {
                Ok(file) => {
                    // Cleanup guard IMMEDIATELY after creation, BEFORE
                    // any handle duplication: the original handle moves
                    // into the guard, so a failing `try_clone` below
                    // drops the guard and deletes the staging file
                    // instead of leaking it.
                    let path = parent_dir.join(&tmp_name);
                    let mut pending_guard = TempFileGuard::anchored_windows_pending(
                        path.clone(),
                        tmp_name.clone(),
                        file,
                    );
                    let cloned = parent_handle.try_clone().map_err(map_io_error)?;
                    // Keep a duplicate of the SAME exclusively-opened temp
                    // handle for the rename/delete at commit — the file is
                    // never closed and reopened by name.
                    let temp_clone = pending_guard
                        .temp_file
                        .as_ref()
                        .expect("pending guard holds the temp handle")
                        .try_clone()
                        .map_err(map_io_error)?;
                    let file = pending_guard
                        .temp_file
                        .take()
                        .expect("pending guard holds the temp handle");
                    pending_guard.disarm();
                    return Ok((
                        TempFileGuard::anchored_windows(path, cloned, tmp_name, temp_clone),
                        file,
                    ));
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) if err.kind() == io::ErrorKind::TimedOut => {
                    return Err(FetchError::Timeout {
                        url: redacted_url.to_owned(),
                    });
                }
                Err(err) if err.kind() == io::ErrorKind::ConnectionAborted => {
                    return Err(FetchError::Cancelled);
                }
                Err(err) => return Err(map_io_error(err)),
            }
        }
        #[cfg(not(any(unix, windows)))]
        {
            let candidate = parent_dir.join(&tmp_name);
            match open_create_new_nofollow(&candidate) {
                Ok(file) => return Ok((TempFileGuard::new(candidate), file)),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(map_io_error(err)),
            }
        }
    }

    Err(FetchError::Io {
        reason: "could not allocate unique temporary download file".to_owned(),
    })
}

#[cfg(not(any(unix, windows)))]
fn open_create_new_nofollow(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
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
        slot.lock().unwrap().value.clone()
    }

    #[test]
    fn observer_resets_only_on_hop_epoch_change_not_on_none_slot() {
        // A malformed (oversized) status line makes the observer give
        // up with the slot still `None`. Syncing for the SAME epoch
        // must not reset it, so status-like body bytes later in the
        // same response are never rescanned as a fresh status line.
        let slot = new_wire_status_slot();
        let mut observer = WireStatusObserver::default();
        observer.reset_for_epoch(slot_epoch(&slot));
        observer.feed(&vec![b'x'; MAX_WIRE_STATUS_SCAN_BYTES + 1], &slot);
        assert!(observer.done);
        assert_eq!(slot_value(&slot), None);

        observer.reset_for_epoch(slot_epoch(&slot));
        assert!(
            observer.done,
            "same epoch must not reset a gave-up observer"
        );
        observer.feed(b"HTTP/1.1 200 BodyFake\r\n\r\n", &slot);
        assert_eq!(
            slot_value(&slot),
            None,
            "body bytes must not be rescanned within the same hop"
        );

        // A genuine new hop (`slot_clear` advances the epoch) is the
        // only thing that resets the observer.
        slot_clear(&slot);
        observer.reset_for_epoch(slot_epoch(&slot));
        assert!(!observer.done);
        observer.feed(b"HTTP/1.1 200 Custom\r\nContent-Length: 0\r\n\r\n", &slot);
        assert_eq!(slot_value(&slot).as_deref(), Some("Custom"));
    }

    #[test]
    fn observer_records_custom_and_unknown_reasons() {
        let slot: WireStatusSlot = new_wire_status_slot();
        let mut observer = WireStatusObserver::default();
        observer.feed(b"HTTP/1.1 200 Custom\r\nContent-Length: 0\r\n\r\n", &slot);
        assert_eq!(slot_value(&slot).as_deref(), Some("Custom"));

        let slot: WireStatusSlot = new_wire_status_slot();
        let mut observer = WireStatusObserver::default();
        observer.feed(b"HTTP/1.1 299 Weird\r\nContent-Length: 0\r\n\r\n", &slot);
        assert_eq!(slot_value(&slot).as_deref(), Some("Weird"));
    }

    #[test]
    fn observer_records_empty_reason_and_skips_interim_responses() {
        let slot: WireStatusSlot = new_wire_status_slot();
        let mut observer = WireStatusObserver::default();
        observer.feed(b"HTTP/1.1 200\r\nContent-Length: 0\r\n\r\n", &slot);
        assert_eq!(slot_value(&slot), Some(String::new()));

        // Interim 100 split across feeds, final chunk also split mid-line.
        let slot: WireStatusSlot = new_wire_status_slot();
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
        let slot: WireStatusSlot = new_wire_status_slot();
        let mut observer = WireStatusObserver::default();
        observer.feed(b"HTTP/1.1 200 Custom\r\nX-Pad: ", &slot);
        assert_eq!(slot_value(&slot).as_deref(), Some("Custom"));
        assert!(observer.done);
        observer.feed(&vec![b'x'; 20 * 1024], &slot);
        assert_eq!(slot_value(&slot).as_deref(), Some("Custom"));
    }

    #[test]
    fn observer_handles_lf_only_and_mixed_line_endings() {
        let slot: WireStatusSlot = new_wire_status_slot();
        let mut observer = WireStatusObserver::default();
        observer.feed(b"HTTP/1.1 200 Custom\nContent-Length: 0\n\n", &slot);
        assert_eq!(slot_value(&slot).as_deref(), Some("Custom"));

        // LF-only interim response, then an LF-only final response.
        let slot: WireStatusSlot = new_wire_status_slot();
        let mut observer = WireStatusObserver::default();
        observer.feed(b"HTTP/1.1 100 Continue\n\nHTTP/1.1 200 Custom\n", &slot);
        assert_eq!(slot_value(&slot).as_deref(), Some("Custom"));

        // CRLF interim headers after an LF interim status line, split at
        // the `\r` of the blank line.
        let slot: WireStatusSlot = new_wire_status_slot();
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
        let slot: WireStatusSlot = new_wire_status_slot();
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

            let slot: WireStatusSlot = new_wire_status_slot();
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
        let slot: WireStatusSlot = new_wire_status_slot();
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
    fn mtls_cert_key_pair_must_be_complete() {
        let cert_only =
            rustls_config_from_paths(None, Some(Path::new("/nonexistent/cert.pem")), None)
                .unwrap_err();
        assert!(
            matches!(cert_only, FetchError::InvalidOption { .. }),
            "cert-only mTLS config must be rejected as InvalidOption"
        );
        let key_only =
            rustls_config_from_paths(None, None, Some(Path::new("/nonexistent/key.pem")))
                .unwrap_err();
        assert!(
            matches!(key_only, FetchError::InvalidOption { .. }),
            "key-only mTLS config must be rejected as InvalidOption"
        );
        assert!(matches!(
            tls_config_for(None, Some(Path::new("/nonexistent/cert.pem")), None).unwrap_err(),
            FetchError::InvalidOption { .. }
        ));
    }

    #[test]
    fn proxy_deadline_remaining_expires_and_validated_resolution_blocks_private() {
        let past = Instant::now() - Duration::from_millis(1);
        assert!(matches!(
            proxy_deadline_remaining(past),
            Err(ureq::Error::Timeout(ureq::Timeout::Connect))
        ));
        let err = resolve_validated_destination_ip(
            "localhost",
            80,
            Instant::now() + Duration::from_secs(5),
        )
        .unwrap_err();
        assert!(
            matches!(&err, ureq::Error::Io(io_err) if io_err.kind() == io::ErrorKind::PermissionDenied),
            "{err:?}"
        );
    }

    #[test]
    fn classify_connection_aborted_and_cancelled_proxy_errors_as_cancelled() {
        // `ConnectionAborted` I/O is the internal cancellation
        // sentinel (e.g. cancelled proxy DNS resolution in the
        // connector) ONLY when this request was actually cancelled.
        // With no cancel flag set and none bound, a genuine TLS /
        // socket `ConnectionAborted` failure must NOT be conflated
        // with cancellation: it stays a network error.
        let url = url::Url::parse("http://127.0.0.1:9/thing").expect("url");
        let future = Instant::now() + Duration::from_secs(30);
        let genuine = classify_ureq_error(
            ureq::Error::Io(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "tls handshake aborted by peer",
            )),
            &url,
            future,
            None,
        );
        assert!(
            matches!(genuine, FetchError::Network { .. }),
            "uncancelled ConnectionAborted must stay Network, got {genuine:?}"
        );

        // With the request cancel flag set, the same error is the
        // cancellation sentinel and classifies as `Cancelled`.
        let flag = Arc::new(AtomicBool::new(true));
        let aborted = classify_ureq_error(
            ureq::Error::Io(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "cancelled",
            )),
            &url,
            future,
            Some(&flag),
        );
        assert!(
            matches!(aborted, FetchError::Cancelled),
            "cancelled ConnectionAborted must map to Cancelled, got {aborted:?}"
        );

        // With the request cancel flag bound (proxy connector path),
        // even a proxy-connect failure classifies as cancelled.
        let _bind = crate::fetch::security::CancelBind::install(Some(&flag));
        let proxied = classify_ureq_error(
            ureq::Error::ConnectProxyFailed("proxy DNS cancelled".to_owned()),
            &url,
            future,
            None,
        );
        assert!(
            matches!(proxied, FetchError::Cancelled),
            "cancelled proxy failure must map to Cancelled, got {proxied:?}"
        );
    }

    #[test]
    fn read_bounded_body_classifies_cancellation_during_blocking_read() {
        // A reader whose blocking `read` fails AFTER the cancel flag
        // lands must surface `Cancelled`, not a generic network
        // error; the same failure with no cancellation stays Network.
        struct CancellingReader {
            flag: Arc<AtomicBool>,
            kind: io::ErrorKind,
        }
        impl Read for CancellingReader {
            fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
                self.flag.store(true, Ordering::Release);
                Err(io::Error::new(self.kind, "read failed"))
            }
        }
        struct PlainReader;
        impl Read for PlainReader {
            fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "peer aborted",
                ))
            }
        }
        let url = url::Url::parse("http://127.0.0.1:9/thing").expect("url");
        let deadline = Instant::now() + Duration::from_secs(30);

        let flag = Arc::new(AtomicBool::new(false));
        let cancelled = read_bounded_body(
            CancellingReader {
                flag: Arc::clone(&flag),
                kind: io::ErrorKind::BrokenPipe,
            },
            1024,
            deadline,
            &url,
            Some(&flag),
            None,
        )
        .unwrap_err();
        assert!(
            matches!(cancelled, FetchError::Cancelled),
            "blocking-read failure after cancel must be Cancelled, got {cancelled:?}"
        );

        let genuine = read_bounded_body(PlainReader, 1024, deadline, &url, None, None).unwrap_err();
        assert!(
            matches!(genuine, FetchError::Network { .. }),
            "uncancelled ConnectionAborted body read must stay Network, got {genuine:?}"
        );
    }

    #[test]
    fn header_values_decode_utf8_lossily() {
        let value = ureq::http::HeaderValue::from_bytes("café".as_bytes()).unwrap();
        assert_eq!(header_value_to_string(&value), "café");
    }

    #[test]
    fn strict_connect_status_line_accepts_any_2xx_and_validates_reason() {
        // Justification (unit test): pure RFC 9110 status-line predicate;
        // the forbidden substring scan (`windows(3).any(200)`) would accept
        // the 403 case below.
        assert!(strict_connect_status_ok(b"HTTP/1.1 200 OK\r\n\r\n"));
        assert!(strict_connect_status_ok(b"HTTP/1.1 201 Created\r\n"));
        assert!(strict_connect_status_ok(b"HTTP/1.0 299 \r\n"));
        assert!(strict_connect_status_ok(b"HTTP/1.0 200\r\n"));
        assert!(strict_connect_status_ok(
            b"HTTP/1.1 200 Connection Established\r\n"
        ));
        assert!(strict_connect_status_ok(b"HTTP/1.1 200 tab\there\r\n"));
        assert!(strict_connect_status_ok(b"HTTP/1.1 200 caf\xc3\xa9\r\n"));
        assert!(!strict_connect_status_ok(
            b"HTTP/1.1 403 Proxy Error 200\r\n\r\n"
        ));
        assert!(!strict_connect_status_ok(b"HTTP/1.1 300 Nope\r\n"));
        assert!(!strict_connect_status_ok(b"HTTP/1.1 2000 Nope\r\n"));
        assert!(!strict_connect_status_ok(b"HTTP/1.2 200 Nope\r\n"));
        assert!(!strict_connect_status_ok(b"HTTP/1.1 20 Nope\r\n"));
        assert!(!strict_connect_status_ok(b"ICY 200 Nope\r\n"));
        assert!(!strict_connect_status_ok(b"HTTP/1.1 200 bad\x01reason\r\n"));
        assert!(!strict_connect_status_ok(b"HTTP/1.1 200 bad\x7freason\r\n"));
        assert!(!strict_connect_status_ok(b"HTTP/1.1 200 bad\x00reason\r\n"));
        assert!(!strict_connect_status_ok(b"HTTP/1.1 200\tTabbed\r\n"));
    }

    #[test]
    fn ip_authority_formatting_brackets_ipv6() {
        assert_eq!(
            format_authority_ip("127.0.0.1".parse().unwrap(), 8443),
            "127.0.0.1:8443"
        );
        assert_eq!(
            format_authority_ip("::1".parse().unwrap(), 8443),
            "[::1]:8443"
        );
        assert_eq!(format_authority_host("example.com", 443), "example.com:443");
    }

    #[test]
    fn deadline_tcp_stream_expired_deadline_fails_before_syscall() {
        // Justification (unit test): DeadlineTcpStream must refuse I/O once
        // the shared absolute deadline has passed instead of performing a
        // trickling read past it.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut client = DeadlineTcpStream::new(
            std::net::TcpStream::connect(addr).unwrap(),
            Instant::now() - Duration::from_millis(1),
        );
        let (_peer, _) = listener.accept().unwrap();
        let mut buf = [0u8; 8];
        let err = client.read(&mut buf).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut, "{err:?}");
        let err = client.write(b"x").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut, "{err:?}");
    }

    #[test]
    fn direct_io_transport_is_open_reports_socket_liveness() {
        // Justification (unit test): `keepAlive` reuse depends on
        // `IoTransport::is_open` probing the real socket (ureq
        // `TcpTransport::is_open` semantics) instead of always returning
        // `false`: live idle socket => open, peer EOF => closed, and a
        // non-direct (proxy) transport never pools.
        use ureq::unversioned::transport::Transport as _;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client_sock = std::net::TcpStream::connect(addr).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        let mut transport = IoTransport {
            stream: IoKind::TunnelPlain(Box::new(TunnelStream::Plain(Box::new(
                DeadlineTcpStream::new(client_sock, Instant::now() + Duration::from_secs(30)),
            )))),
            buffers: ureq::unversioned::transport::LazyBuffers::new(1024, 1024),
            is_tls: false,
            direct: true,
        };
        assert!(transport.is_open(), "live idle socket must report open");
        // Unexpected pending bytes also mean "do not reuse".
        peer.write_all(b"x").unwrap();
        // Loopback delivery can lag a tick on loaded/macOS runners;
        // poll briefly instead of asserting on the first probe.
        let pending_deadline = Instant::now() + Duration::from_millis(200);
        while transport.is_open() && Instant::now() < pending_deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!transport.is_open(), "pending garbage must report closed");
        drop(peer);
        // Clean EOF (peer closed with nothing pending) also reports closed.
        let listener3 = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr3 = listener3.local_addr().unwrap();
        let client_sock3 = std::net::TcpStream::connect(addr3).unwrap();
        let (peer3, _) = listener3.accept().unwrap();
        let mut eof_transport = IoTransport {
            stream: IoKind::TunnelPlain(Box::new(TunnelStream::Plain(Box::new(
                DeadlineTcpStream::new(client_sock3, Instant::now() + Duration::from_secs(30)),
            )))),
            buffers: ureq::unversioned::transport::LazyBuffers::new(1024, 1024),
            is_tls: false,
            direct: true,
        };
        assert!(eof_transport.is_open(), "live socket must report open");
        drop(peer3);
        // As above, EOF delivery over loopback can lag briefly.
        let eof_deadline = Instant::now() + Duration::from_millis(200);
        while eof_transport.is_open() && Instant::now() < eof_deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!eof_transport.is_open(), "EOF socket must report closed");
        // Non-direct transports never report open, even on a live socket.
        let listener2 = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr2 = listener2.local_addr().unwrap();
        let client_sock2 = std::net::TcpStream::connect(addr2).unwrap();
        let (_peer2, _) = listener2.accept().unwrap();
        let mut proxy_transport = IoTransport {
            stream: IoKind::TunnelPlain(Box::new(TunnelStream::Plain(Box::new(
                DeadlineTcpStream::new(client_sock2, Instant::now() + Duration::from_secs(30)),
            )))),
            buffers: ureq::unversioned::transport::LazyBuffers::new(1024, 1024),
            is_tls: false,
            direct: false,
        };
        assert!(
            !proxy_transport.is_open(),
            "proxy transports must never pool"
        );
    }

    #[test]
    fn pinned_proxy_host_requires_exact_effective_port_and_valid_brackets() {
        fn kept(url: &str, host: &str) -> bool {
            let mut headers = ZeroizingHeaders(vec![("Host".to_owned(), host.to_owned())]);
            strip_mismatched_host_for_pinned_proxy(
                &mut headers,
                &Url::parse(url).unwrap(),
                false,
                Some("http://proxy:8080"),
            );
            !headers.is_empty()
        }
        // Omitted port with explicit non-default URL port -> stripped.
        assert!(!kept("http://example.com:8080/", "example.com"));
        assert!(kept("http://example.com:8080/", "example.com:8080"));
        assert!(kept("http://example.com:8080/", "EXAMPLE.COM:8080"));
        assert!(!kept("http://example.com:8080/", "example.com:80"));
        // Default port: omitted or exact default are both kept.
        assert!(kept("http://example.com/", "example.com"));
        assert!(kept("http://example.com/", "example.com:80"));
        assert!(!kept("http://example.com/", "example.com:8080"));
        // Malformed bracketed authorities are always stripped.
        assert!(!kept("http://example.com/", "[::1]junk"));
        assert!(!kept("http://example.com/", "[not-ip]"));
        assert!(!kept("http://example.com/", "[::1]:abc"));
        assert!(!kept("http://example.com/", "[::1]:"));
        assert!(!kept("http://example.com/", "[::1]]"));
        assert!(!kept("http://example.com/", "[::1"));
        assert!(!kept("http://example.com/", "example.com:abc"));
        assert!(!kept("http://example.com/", "example.com:99999"));
    }

    #[test]
    fn pinned_proxy_host_validates_ip_literal_targets_too() {
        fn kept(url: &str, host: &str) -> bool {
            let mut headers = ZeroizingHeaders(vec![("Host".to_owned(), host.to_owned())]);
            strip_mismatched_host_for_pinned_proxy(
                &mut headers,
                &Url::parse(url).unwrap(),
                false,
                Some("http://proxy:8080"),
            );
            !headers.is_empty()
        }
        // IPv4 literal target: exact host+port kept, anything else stripped.
        assert!(kept("http://127.0.0.1:8080/", "127.0.0.1:8080"));
        assert!(!kept("http://127.0.0.1:8080/", "127.0.0.1"));
        assert!(!kept("http://127.0.0.1:8080/", "127.0.0.1:9999"));
        assert!(!kept("http://127.0.0.1:8080/", "10.0.0.1:8080"));
        assert!(!kept("http://127.0.0.1:8080/", "[127.0.0.1]:8080"));
        assert!(kept("http://127.0.0.1/", "127.0.0.1"));
        assert!(kept("http://127.0.0.1/", "127.0.0.1:80"));
        assert!(!kept("http://127.0.0.1/", "127.0.0.1:8080"));
        // Bracketed IPv6 literal target: same validation, brackets required.
        assert!(kept("http://[::1]:8080/", "[::1]:8080"));
        assert!(!kept("http://[::1]:8080/", "[::1]"));
        assert!(!kept("http://[::1]:8080/", "[::1]junk"));
        assert!(!kept("http://[::1]:8080/", "[::1]:9999"));
        assert!(!kept("http://[::1]:8080/", "::1:8080"));
        assert!(!kept("http://[::1]:8080/", "[::2]:8080"));
        assert!(kept("http://[::1]/", "[::1]"));
        assert!(kept("http://[::1]/", "[::1]:80"));
    }

    #[test]
    fn write_all_proxy_advances_past_partial_writes_without_duplication() {
        // Justification (unit test): a writer that accepts a prefix, then
        // times out (WouldBlock), then accepts the rest must yield the
        // exact byte stream exactly once — `written` advances past the
        // prefix instead of restarting at byte 0.
        struct PartialWriter {
            out: Vec<u8>,
            step: usize,
        }
        impl Write for PartialWriter {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                self.step += 1;
                match self.step {
                    1 => {
                        let n = 3.min(buf.len());
                        self.out.extend_from_slice(&buf[..n]);
                        Ok(n)
                    }
                    2 => Err(io::Error::new(io::ErrorKind::WouldBlock, "slice timed out")),
                    3 => {
                        let n = 2.min(buf.len());
                        self.out.extend_from_slice(&buf[..n]);
                        Ok(n)
                    }
                    _ => {
                        self.out.extend_from_slice(buf);
                        Ok(buf.len())
                    }
                }
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut writer = PartialWriter {
            out: Vec::new(),
            step: 0,
        };
        write_all_proxy(
            &mut writer,
            b"0123456789",
            Instant::now() + Duration::from_secs(30),
        )
        .expect("partial writes complete");
        assert_eq!(writer.out, b"0123456789");
    }

    #[cfg(unix)]
    fn stage_leftovers(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .expect("read parent")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".vael-fetch-stage-"))
            .collect();
        names.sort();
        names
    }

    #[cfg(unix)]
    #[test]
    fn staged_temp_commit_and_drop_leave_no_stage_dirs() {
        use std::io::Write as _;
        let dir = tempfile::tempdir().expect("tempdir");
        let parent = dir.path().canonicalize().expect("canonicalize tempdir");
        // Success (overwrite): commit out of the private staging dir.
        {
            let (mut guard, mut file) =
                create_unique_temp_file(&parent, &parent, true, None, "").expect("staged temp");
            file.write_all(b"staged-bytes").expect("write temp");
            file.sync_all().expect("sync temp");
            commit_temp_file(
                &mut guard,
                &file,
                &parent.join("dest.txt"),
                &parent,
                true,
                None,
                Instant::now() + Duration::from_secs(30),
                "redacted",
            )
            .expect("commit staged temp");
        }
        assert_eq!(
            std::fs::read(parent.join("dest.txt")).unwrap(),
            b"staged-bytes"
        );
        assert!(
            stage_leftovers(&parent).is_empty(),
            "stage dirs leaked on commit"
        );
        // Error path: dropping an uncommitted guard cleans the staging dir
        // and must never touch the parent directory itself.
        {
            let (guard, file) =
                create_unique_temp_file(&parent, &parent, true, None, "").expect("staged temp");
            drop(file);
            drop(guard);
        }
        assert!(parent.is_dir(), "anonymous/staged drop unlinked the parent");
        assert!(
            stage_leftovers(&parent).is_empty(),
            "stage dirs leaked on drop"
        );
    }

    #[test]
    fn expired_deadline_inside_create_unique_temp_file_creates_nothing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let parent = dir.path().canonicalize().expect("canonicalize tempdir");
        let past = Instant::now() - Duration::from_millis(1);
        let err = match create_unique_temp_file(
            &parent,
            &parent,
            true,
            Some(past),
            "https://example.com/redacted",
        ) {
            Ok(_) => panic!("expired deadline must fail inside temp creation"),
            Err(err) => err,
        };
        assert!(
            matches!(err, FetchError::Timeout { ref url } if url == "https://example.com/redacted"),
            "expected timeout with redacted url, got {err:?}"
        );
        assert_eq!(
            std::fs::read_dir(&parent).expect("read parent").count(),
            0,
            "expired download must not create any temp/staging entry"
        );
    }

    #[cfg(all(unix, target_os = "linux"))]
    #[test]
    fn anonymous_tmpfile_guard_drop_never_unlinks_parent() {
        let dir = tempfile::tempdir().expect("tempdir");
        let parent = dir.path().to_path_buf();
        let (guard, file) =
            create_unique_temp_file(&parent, &parent, false, None, "").expect("tmpfile temp");
        assert!(
            guard.is_anonymous_tmpfile,
            "expected anonymous O_TMPFILE guard"
        );
        drop(file);
        drop(guard);
        assert!(parent.is_dir(), "drop removed the parent directory path");
        assert!(stage_leftovers(&parent).is_empty());
    }
}
