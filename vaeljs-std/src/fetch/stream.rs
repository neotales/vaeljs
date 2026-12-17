//! Cancellable, header-first streaming HTTP/1.1 client (`http:` and `https:`).
//!
//! Enforces strict RFC 9112 framing, bounded headers, admission-time
//! deadlines, immediate socket-level cancellation via [`FetchCancelToken`],
//! incremental HTTP `Content-Encoding` decompression, and SSRF protection
//! shared with [`crate::fetch::fetch_sync`].

use std::fmt;
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rustls_pki_types::pem::PemObject as _;
use url::Url;
use zeroize::Zeroize;

use crate::fetch::client::{
    is_redirect_status, prepare_body, prepare_headers, read_pem_limited, strip_body_headers,
};
use crate::fetch::decode::{
    ContentCoding, ContentDecoderPipeline, parse_content_encodings, wire_limit_for_decoded,
};
use crate::fetch::error::FetchError;
use crate::fetch::security::{
    SsrfGuardResolver, is_cross_origin_stripped_header, is_http_token_char,
    is_sensitive_header_name, normalize_method, redact_url, redact_url_str,
    validate_and_prepare_initial_url, validate_max_redirects, validate_max_response_bytes,
    validate_redirect_url, validate_timeout,
};
use crate::fetch::types::{
    FetchMemoryBudget, MAX_RESPONSE_HEADER_BYTES, MAX_RESPONSE_HEADERS, RedactedResponseHeaders,
};
use crate::fetch::{FetchOptions, RedirectPolicy};

const IO_POLL_SLICE: Duration = Duration::from_millis(50);
const MAX_INTERIM_RESPONSES: usize = 4;
const MAX_CHUNK_LINE_BYTES: usize = 4096;
const MAX_TRAILER_BYTES: usize = 64 * 1024;
const MAX_TRAILER_LINES: usize = 256;

/// Cooperative cancellation handle capable of interrupting an in-flight DNS
/// lookup, TCP connect, TLS handshake, header read, or body stream read.
///
/// On Unix and Windows, TCP connect is polled in 50 ms slices so cancellation
/// interrupts stalled connects promptly; on other targets, `connect_timeout`
/// waits until the connect completes or the deadline expires.
///
/// One [`FetchCancelToken`] is intended for a single live request/stream at a
/// time, as it tracks at most one attached socket handle.
#[derive(Clone, Debug)]
pub struct FetchCancelToken {
    inner: Arc<FetchCancelInner>,
}

#[derive(Debug)]
struct FetchCancelInner {
    cancelled: Arc<AtomicBool>,
    stream: Mutex<Option<TcpStream>>,
}

impl Default for FetchCancelToken {
    fn default() -> Self {
        Self::new()
    }
}

impl FetchCancelToken {
    /// Creates a new uncancelled [`FetchCancelToken`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(FetchCancelInner {
                cancelled: Arc::new(AtomicBool::new(false)),
                stream: Mutex::new(None),
            }),
        }
    }

    /// Wraps the caller's own cancellation flag (shared, never copied), so
    /// socket connects dialed on behalf of that caller observe the caller's
    /// cancellation directly instead of a detached token.
    pub(crate) fn from_caller_flag(flag: Arc<AtomicBool>) -> Self {
        Self {
            inner: Arc::new(FetchCancelInner {
                cancelled: flag,
                stream: Mutex::new(None),
            }),
        }
    }

    /// Marks this token cancelled and immediately shuts down any attached
    /// socket so blocked reads or writes wake up without waiting for timeouts.
    pub fn cancel(&self) {
        self.inner.cancelled.store(true, Ordering::Release);
        if let Some(stream) = self
            .inner
            .stream
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    /// Returns `true` if [`Self::cancel`] has been called.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::Acquire)
    }

    pub(crate) fn flag(&self) -> &AtomicBool {
        &self.inner.cancelled
    }

    pub(crate) fn attach_stream(&self, stream: &TcpStream) -> Result<(), FetchError> {
        let mut guard = self.inner.stream.lock().unwrap_or_else(|e| e.into_inner());
        if self.is_cancelled() {
            return Err(FetchError::Cancelled);
        }
        let cloned = stream.try_clone().map_err(|_| FetchError::Io {
            reason: "failed to duplicate socket handle".to_owned(),
        })?;
        *guard = Some(cloned);
        Ok(())
    }

    pub(crate) fn clear_stream(&self) {
        let _ = self
            .inner
            .stream
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
    }
}

/// RAII guard ensuring an attached socket clone on [`FetchCancelToken`] is
/// cleared on any early error return before ownership moves to [`FetchBodyReader`].
struct SocketAttachGuard<'a> {
    token: &'a FetchCancelToken,
    armed: bool,
}

impl<'a> SocketAttachGuard<'a> {
    fn attach(token: &'a FetchCancelToken, stream: &TcpStream) -> Result<Self, FetchError> {
        token.attach_stream(stream)?;
        Ok(Self { token, armed: true })
    }

    fn from_attached(token: &'a FetchCancelToken) -> Self {
        Self { token, armed: true }
    }

    fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for SocketAttachGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.token.clear_stream();
        }
    }
}

/// Header-first HTTP response returned by [`fetch_stream_open`].
pub struct FetchStreamResponse {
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
    /// Incremental response body reader (`None` for `HEAD`, `101`, `204`, `205`, `304`).
    pub body: Option<FetchBodyReader>,
}

impl fmt::Debug for FetchStreamResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FetchStreamResponse")
            .field("status", &self.status)
            .field("status_text", &self.status_text)
            .field("ok", &self.ok)
            .field("url", &redact_url_str(&self.url))
            .field("redirected", &self.redirected)
            .field("headers", &RedactedResponseHeaders(&self.headers))
            .field("body", &self.body.as_ref().map(|_| "<stream>"))
            .finish()
    }
}

struct CancellableIo {
    stream: TcpStream,
    cancel: FetchCancelToken,
    deadline: Instant,
}

impl CancellableIo {
    fn new(stream: TcpStream, cancel: FetchCancelToken, deadline: Instant) -> io::Result<Self> {
        stream.set_read_timeout(Some(IO_POLL_SLICE))?;
        stream.set_write_timeout(Some(IO_POLL_SLICE))?;
        Ok(Self {
            stream,
            cancel,
            deadline,
        })
    }

    fn check_state(&self) -> io::Result<()> {
        if self.cancel.is_cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "fetch cancelled",
            ));
        }
        if Instant::now() >= self.deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "request deadline expired",
            ));
        }
        Ok(())
    }
}

impl Read for CancellableIo {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            self.check_state()?;
            match self.stream.read(buf) {
                Ok(n) => {
                    if self.cancel.is_cancelled() {
                        return Err(io::Error::new(
                            io::ErrorKind::ConnectionAborted,
                            "fetch cancelled",
                        ));
                    }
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
                    if self.cancel.is_cancelled() {
                        return Err(io::Error::new(
                            io::ErrorKind::ConnectionAborted,
                            "fetch cancelled",
                        ));
                    }
                    return Err(err);
                }
            }
        }
    }
}

impl Write for CancellableIo {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        loop {
            self.check_state()?;
            match self.stream.write(buf) {
                Ok(n) => {
                    if self.cancel.is_cancelled() {
                        return Err(io::Error::new(
                            io::ErrorKind::ConnectionAborted,
                            "fetch cancelled",
                        ));
                    }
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
                    if self.cancel.is_cancelled() {
                        return Err(io::Error::new(
                            io::ErrorKind::ConnectionAborted,
                            "fetch cancelled",
                        ));
                    }
                    return Err(err);
                }
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.check_state()?;
        match self.stream.flush() {
            Ok(()) => Ok(()),
            Err(_) if self.cancel.is_cancelled() => Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "fetch cancelled",
            )),
            Err(err) => Err(err),
        }
    }
}

enum TransportStream {
    Plain(CancellableIo),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, CancellableIo>>),
}

impl Read for TransportStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(io) => io.read(buf),
            Self::Tls(tls) => tls.read(buf),
        }
    }
}

impl Write for TransportStream {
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

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
enum ChunkedState {
    ReadSize,
    ReadData(u64),
    ReadDataCrLf,
    Done,
}

#[derive(Debug)]
enum BodyFraming {
    ContentLength(u64),
    Chunked {
        state: ChunkedState,
        buf: Vec<u8>,
        cursor: usize,
        chunk_ext_bytes: usize,
    },
    CloseDelimited,
}

/// Framed HTTP/1.1 wire reader feeding either raw response bytes or
/// [`ContentDecoderPipeline`].
pub(crate) struct RawWireReader {
    stream: Option<TransportStream>,
    framing: BodyFraming,
    pre_read: Vec<u8>,
    pre_cursor: usize,
    bytes_read: usize,
    max_wire_bytes: usize,
    reported_limit: usize,
    deadline: Instant,
    cancel: FetchCancelToken,
    redacted_url: String,
    eof: bool,
}

impl RawWireReader {
    pub(crate) fn close_transport(&mut self) {
        self.eof = true;
        self.stream.take();
        self.cancel.clear_stream();
    }

    pub(crate) fn is_eof(&self) -> bool {
        self.eof
    }

    pub(crate) fn check_cancel_or_deadline(&self) -> Result<(), FetchError> {
        if self.cancel.is_cancelled() {
            return Err(FetchError::Cancelled);
        }
        if Instant::now() >= self.deadline {
            return Err(FetchError::Timeout {
                url: self.redacted_url.clone(),
            });
        }
        Ok(())
    }

    fn charge_wire_bytes(&mut self, n: usize) -> Result<(), FetchError> {
        let next = self
            .bytes_read
            .checked_add(n)
            .ok_or_else(|| FetchError::BodyTooLarge {
                url: self.redacted_url.clone(),
                limit: self.reported_limit as u64,
            })?;
        if next > self.max_wire_bytes {
            return Err(FetchError::BodyTooLarge {
                url: self.redacted_url.clone(),
                limit: self.reported_limit as u64,
            });
        }
        self.bytes_read = next;
        Ok(())
    }

    fn take_pre_read(&mut self, max_bytes: usize) -> Option<Vec<u8>> {
        let avail = self.pre_read.len().saturating_sub(self.pre_cursor);
        if avail == 0 {
            return None;
        }
        let take = avail.min(max_bytes);
        let slice = self.pre_read[self.pre_cursor..self.pre_cursor + take].to_vec();
        self.pre_cursor += take;
        if self.pre_cursor >= self.pre_read.len() {
            self.pre_read.clear();
            self.pre_cursor = 0;
        }
        Some(slice)
    }

    fn read_from_transport(&mut self, buf: &mut [u8]) -> Result<usize, FetchError> {
        if self.cancel.is_cancelled() {
            return Err(FetchError::Cancelled);
        }
        if Instant::now() >= self.deadline {
            return Err(FetchError::Timeout {
                url: self.redacted_url.clone(),
            });
        }
        let Some(stream) = self.stream.as_mut() else {
            return Ok(0);
        };
        match stream.read(buf) {
            Ok(n) => Ok(n),
            Err(err) => Err(classify_io_error(
                &err,
                &self.cancel,
                self.deadline,
                &self.redacted_url,
                "network I/O error while reading response body",
            )),
        }
    }

    pub(crate) fn read_raw_chunk(&mut self, max_len: usize) -> Result<(Vec<u8>, bool), FetchError> {
        if self.cancel.is_cancelled() {
            self.close_transport();
            return Err(FetchError::Cancelled);
        }
        if Instant::now() >= self.deadline {
            self.close_transport();
            return Err(FetchError::Timeout {
                url: self.redacted_url.clone(),
            });
        }
        if self.eof {
            self.close_transport();
            return Ok((Vec::new(), true));
        }

        let max_len = max_len.clamp(1, 1024 * 1024);
        let result = match &mut self.framing {
            BodyFraming::ContentLength(_) => self.read_content_length(max_len),
            BodyFraming::CloseDelimited => self.read_close_delimited(max_len),
            BodyFraming::Chunked { .. } => self.read_chunked(max_len),
        };
        match &result {
            Ok((_, true)) | Err(_) => self.close_transport(),
            Ok((_, false)) => {}
        }
        result
    }

    fn read_content_length(&mut self, max_len: usize) -> Result<(Vec<u8>, bool), FetchError> {
        let BodyFraming::ContentLength(remaining) = &mut self.framing else {
            unreachable!();
        };
        if *remaining == 0 {
            self.eof = true;
            return Ok((Vec::new(), true));
        }
        let want = max_len.min(usize::try_from(*remaining).unwrap_or(max_len));

        if self.pre_cursor < self.pre_read.len() {
            let chunk = self.take_pre_read(want).unwrap_or_default();
            if !chunk.is_empty() {
                self.charge_wire_bytes(chunk.len())?;
                let hit_eof = if let BodyFraming::ContentLength(rem) = &mut self.framing {
                    *rem -= chunk.len() as u64;
                    *rem == 0
                } else {
                    false
                };
                if hit_eof {
                    self.eof = true;
                }
                return Ok((chunk, hit_eof));
            }
        }

        let mut buf = vec![0u8; want];
        let n = self.read_from_transport(&mut buf)?;
        if n == 0 {
            return Err(FetchError::Network {
                url: self.redacted_url.clone(),
                reason: "unexpected EOF before Content-Length",
            });
        }
        buf.truncate(n);
        self.charge_wire_bytes(n)?;
        let hit_eof = if let BodyFraming::ContentLength(rem) = &mut self.framing {
            *rem -= n as u64;
            *rem == 0
        } else {
            false
        };
        if hit_eof {
            self.eof = true;
        }
        Ok((buf, hit_eof))
    }

    fn read_close_delimited(&mut self, max_len: usize) -> Result<(Vec<u8>, bool), FetchError> {
        if let Some(chunk) = self.take_pre_read(max_len)
            && !chunk.is_empty()
        {
            self.charge_wire_bytes(chunk.len())?;
            return Ok((chunk, false));
        }

        let mut buf = vec![0u8; max_len];
        let n = self.read_from_transport(&mut buf)?;
        if n == 0 {
            self.eof = true;
            return Ok((Vec::new(), true));
        }
        buf.truncate(n);
        self.charge_wire_bytes(n)?;
        Ok((buf, false))
    }

    fn fill_chunk_buf(&mut self, min_avail: usize) -> Result<bool, FetchError> {
        loop {
            let avail = {
                let BodyFraming::Chunked { buf, cursor, .. } = &self.framing else {
                    unreachable!();
                };
                buf.len().saturating_sub(*cursor)
            };
            if avail >= min_avail {
                return Ok(true);
            }
            if self.cancel.is_cancelled() {
                return Err(FetchError::Cancelled);
            }
            if Instant::now() >= self.deadline {
                return Err(FetchError::Timeout {
                    url: self.redacted_url.clone(),
                });
            }

            let mut tmp = [0u8; 8192];
            let n = {
                let Some(stream) = self.stream.as_mut() else {
                    return Ok(false);
                };
                match stream.read(&mut tmp) {
                    Ok(n) => n,
                    Err(err) => {
                        return Err(classify_io_error(
                            &err,
                            &self.cancel,
                            self.deadline,
                            &self.redacted_url,
                            "network I/O error while reading chunked response",
                        ));
                    }
                }
            };
            if n == 0 {
                return Ok(false);
            }
            let BodyFraming::Chunked { buf, cursor, .. } = &mut self.framing else {
                unreachable!();
            };
            if *cursor > 0 {
                buf.drain(..*cursor);
                *cursor = 0;
            }
            buf.extend_from_slice(&tmp[..n]);
        }
    }

    fn read_chunk_line(&mut self, max_line_bytes: usize) -> Result<Vec<u8>, FetchError> {
        let mut scan_pos = 0usize;
        loop {
            {
                let BodyFraming::Chunked { buf, cursor, .. } = &mut self.framing else {
                    unreachable!();
                };
                let avail = &buf[*cursor..];
                if let Some(rel) = find_crlf(&avail[scan_pos..]) {
                    let rel_crlf = scan_pos + rel;
                    if rel_crlf > max_line_bytes {
                        return Err(FetchError::Network {
                            url: self.redacted_url.clone(),
                            reason: "chunked metadata line too large",
                        });
                    }
                    let line = avail[..rel_crlf].to_vec();
                    *cursor += rel_crlf + 2;
                    if *cursor >= buf.len() {
                        buf.clear();
                        *cursor = 0;
                    }
                    return Ok(line);
                }
                let avail_len = avail.len();
                if avail_len > max_line_bytes {
                    return Err(FetchError::Network {
                        url: self.redacted_url.clone(),
                        reason: "chunked metadata line too large",
                    });
                }
                scan_pos = avail_len.saturating_sub(1);
            }

            let mut tmp = [0u8; 4096];
            let n = self.read_from_transport(&mut tmp)?;
            if n == 0 {
                return Err(FetchError::Network {
                    url: self.redacted_url.clone(),
                    reason: "unexpected EOF in chunked response body",
                });
            }
            let BodyFraming::Chunked { buf, cursor, .. } = &mut self.framing else {
                unreachable!();
            };
            if *cursor > 0 {
                buf.drain(..*cursor);
                *cursor = 0;
            }
            buf.extend_from_slice(&tmp[..n]);
        }
    }

    fn try_finish_chunked_if_buffered(&mut self) -> Result<bool, FetchError> {
        let BodyFraming::Chunked {
            state,
            buf,
            cursor,
            chunk_ext_bytes,
        } = &mut self.framing
        else {
            return Ok(false);
        };
        if *state != ChunkedState::ReadDataCrLf {
            return Ok(false);
        }
        let avail = &buf[*cursor..];
        if avail.len() < 2 {
            return Ok(false);
        }
        if avail[0] != b'\r' || avail[1] != b'\n' {
            return Err(FetchError::Network {
                url: self.redacted_url.clone(),
                reason: "malformed CRLF terminator in chunked body",
            });
        }
        *cursor += 2;
        *state = ChunkedState::ReadSize;
        if *cursor >= buf.len() {
            buf.clear();
            *cursor = 0;
            return Ok(false);
        }

        let after_crlf = &buf[*cursor..];
        let Some(size_line_len) = find_crlf(after_crlf) else {
            return Ok(false);
        };
        if size_line_len > MAX_CHUNK_LINE_BYTES {
            return Err(FetchError::Network {
                url: self.redacted_url.clone(),
                reason: "chunked metadata line too large",
            });
        }

        let mut ext_acc = *chunk_ext_bytes;
        let size = parse_chunk_size_line(
            &after_crlf[..size_line_len],
            &mut ext_acc,
            &self.redacted_url,
        )?;
        if size != 0 {
            return Ok(false);
        }

        // Check if trailers + closing empty CRLF line are already completely buffered.
        let mut t_pos = size_line_len + 2;
        let mut trailer_lines = 0usize;
        let mut trailer_bytes = 0usize;
        loop {
            let Some(rel) = find_crlf(&after_crlf[t_pos..]) else {
                return Ok(false);
            };
            if rel > MAX_CHUNK_LINE_BYTES {
                return Err(FetchError::Network {
                    url: self.redacted_url.clone(),
                    reason: "chunked metadata line too large",
                });
            }
            let t_line = &after_crlf[t_pos..t_pos + rel];
            t_pos += rel + 2;
            if t_line.is_empty() {
                *chunk_ext_bytes = ext_acc;
                *cursor += t_pos;
                if *cursor >= buf.len() {
                    buf.clear();
                    *cursor = 0;
                }
                *state = ChunkedState::Done;
                self.eof = true;
                return Ok(true);
            }
            trailer_lines += 1;
            trailer_bytes = trailer_bytes.saturating_add(t_line.len() + 2);
            if trailer_lines > MAX_TRAILER_LINES || trailer_bytes > MAX_TRAILER_BYTES {
                return Err(FetchError::Network {
                    url: self.redacted_url.clone(),
                    reason: "chunked trailer headers exceed limit",
                });
            }
            let _ = parse_header_line_bytes(t_line, &self.redacted_url)?;
        }
    }

    fn read_chunked(&mut self, max_len: usize) -> Result<(Vec<u8>, bool), FetchError> {
        loop {
            let state = {
                let BodyFraming::Chunked { state, .. } = &self.framing else {
                    unreachable!();
                };
                *state
            };

            match state {
                ChunkedState::Done => {
                    self.eof = true;
                    return Ok((Vec::new(), true));
                }
                ChunkedState::ReadSize => {
                    let line = self.read_chunk_line(MAX_CHUNK_LINE_BYTES)?;
                    let size = {
                        let BodyFraming::Chunked {
                            chunk_ext_bytes, ..
                        } = &mut self.framing
                        else {
                            unreachable!();
                        };
                        parse_chunk_size_line(&line, chunk_ext_bytes, &self.redacted_url)?
                    };
                    if size == 0 {
                        self.consume_chunk_trailers()?;
                        let BodyFraming::Chunked { state, .. } = &mut self.framing else {
                            unreachable!();
                        };
                        *state = ChunkedState::Done;
                        self.eof = true;
                        return Ok((Vec::new(), true));
                    }
                    let BodyFraming::Chunked { state, .. } = &mut self.framing else {
                        unreachable!();
                    };
                    *state = ChunkedState::ReadData(size);
                }
                ChunkedState::ReadData(rem) => {
                    if rem == 0 {
                        let BodyFraming::Chunked { state, .. } = &mut self.framing else {
                            unreachable!();
                        };
                        *state = ChunkedState::ReadDataCrLf;
                        continue;
                    }
                    let want = max_len.min(usize::try_from(rem).unwrap_or(max_len));
                    let avail = {
                        let BodyFraming::Chunked { buf, cursor, .. } = &self.framing else {
                            unreachable!();
                        };
                        buf.len().saturating_sub(*cursor)
                    };
                    if avail > 0 {
                        let take = avail.min(want);
                        let (out, next_rem) = {
                            let BodyFraming::Chunked {
                                state, buf, cursor, ..
                            } = &mut self.framing
                            else {
                                unreachable!();
                            };
                            let slice = buf[*cursor..*cursor + take].to_vec();
                            *cursor += take;
                            if *cursor >= buf.len() {
                                buf.clear();
                                *cursor = 0;
                            }
                            let next_rem = rem - (take as u64);
                            *state = if next_rem == 0 {
                                ChunkedState::ReadDataCrLf
                            } else {
                                ChunkedState::ReadData(next_rem)
                            };
                            (slice, next_rem)
                        };
                        self.charge_wire_bytes(out.len())?;
                        let hit_eof = if next_rem == 0 {
                            self.try_finish_chunked_if_buffered()?
                        } else {
                            false
                        };
                        return Ok((out, hit_eof));
                    }

                    let mut out = vec![0u8; want];
                    let n = self.read_from_transport(&mut out)?;
                    if n == 0 {
                        return Err(FetchError::Network {
                            url: self.redacted_url.clone(),
                            reason: "unexpected EOF in chunked response body",
                        });
                    }
                    out.truncate(n);
                    self.charge_wire_bytes(n)?;
                    let BodyFraming::Chunked { state, .. } = &mut self.framing else {
                        unreachable!();
                    };
                    let next_rem = rem - (n as u64);
                    *state = if next_rem == 0 {
                        ChunkedState::ReadDataCrLf
                    } else {
                        ChunkedState::ReadData(next_rem)
                    };
                    return Ok((out, false));
                }
                ChunkedState::ReadDataCrLf => {
                    if !self.fill_chunk_buf(2)? {
                        return Err(FetchError::Network {
                            url: self.redacted_url.clone(),
                            reason: "unexpected EOF after chunk data",
                        });
                    }
                    let BodyFraming::Chunked {
                        state, buf, cursor, ..
                    } = &mut self.framing
                    else {
                        unreachable!();
                    };
                    if buf[*cursor] != b'\r' || buf[*cursor + 1] != b'\n' {
                        return Err(FetchError::Network {
                            url: self.redacted_url.clone(),
                            reason: "malformed CRLF terminator in chunked body",
                        });
                    }
                    *cursor += 2;
                    if *cursor >= buf.len() {
                        buf.clear();
                        *cursor = 0;
                    }
                    *state = ChunkedState::ReadSize;
                }
            }
        }
    }

    fn consume_chunk_trailers(&mut self) -> Result<(), FetchError> {
        let mut trailer_bytes = 0usize;
        let mut trailer_lines = 0usize;
        loop {
            let line = self.read_chunk_line(MAX_CHUNK_LINE_BYTES)?;
            if line.is_empty() {
                return Ok(());
            }
            trailer_lines += 1;
            trailer_bytes = trailer_bytes.saturating_add(line.len() + 2);
            if trailer_lines > MAX_TRAILER_LINES || trailer_bytes > MAX_TRAILER_BYTES {
                return Err(FetchError::Network {
                    url: self.redacted_url.clone(),
                    reason: "chunked trailer headers exceed limit",
                });
            }
            let _ = parse_header_line_bytes(&line, &self.redacted_url)?;
        }
    }
}

/// Incremental HTTP/1.1 response body reader enforcing decoded byte limits,
/// `Content-Encoding` decompression, an independent 1000:1 expansion-ratio
/// guard above a 1 MiB floor (raising
/// [`FetchError::DecompressionRatioExceeded`] with code
/// [`crate::fetch::FetchErrorCode::BodyTooLarge`]), bounded Brotli decoder memory, deadlines,
/// and immediate socket cancellation.
pub struct FetchBodyReader {
    raw: RawWireReader,
    decoder: Option<ContentDecoderPipeline>,
    eof: bool,
}

impl Drop for FetchBodyReader {
    fn drop(&mut self) {
        self.close_transport();
    }
}

impl FetchBodyReader {
    /// Reads up to `max_len` decoded body bytes alongside an EOF indicator.
    ///
    /// Returns `(chunk, eof)` where `chunk` is non-empty unless `eof` is `true`
    /// (`(Vec::new(), true)` on empty EOF). Enforces `max_response_bytes` on
    /// decoded output, per-stage and cumulative wire/expansion limits (1000:1
    /// above a 1 MiB floor), Brotli decoder state memory caps, the admission
    /// deadline, and [`FetchCancelToken`], closing the underlying socket
    /// immediately on EOF, cancellation, or error.
    ///
    /// # Errors
    ///
    /// Returns [`FetchError::Cancelled`], [`FetchError::Timeout`],
    /// [`FetchError::BodyTooLarge`],
    /// [`FetchError::DecompressionRatioExceeded`],
    /// [`FetchError::DecompressionMemoryExceeded`],
    /// [`FetchError::SharedDecompressionMemoryExceeded`], or
    /// [`FetchError::Network`] on stream failures, corrupt encoded payloads, or
    /// premature EOF.
    pub fn read_chunk(&mut self, max_len: usize) -> Result<(Vec<u8>, bool), FetchError> {
        if self.raw.cancel.is_cancelled() {
            self.close_transport();
            return Err(FetchError::Cancelled);
        }
        if Instant::now() >= self.raw.deadline {
            self.close_transport();
            return Err(FetchError::Timeout {
                url: self.raw.redacted_url.clone(),
            });
        }
        if self.eof {
            self.close_transport();
            return Ok((Vec::new(), true));
        }

        let max_len = max_len.clamp(1, 1024 * 1024);
        let result = match &mut self.decoder {
            Some(pipeline) => pipeline.read_chunk(&mut self.raw, max_len),
            None => self.raw.read_raw_chunk(max_len),
        };
        match result {
            Ok((chunk, eof)) => {
                let exact = chunk.into_boxed_slice().into_vec();
                if eof {
                    self.close_transport();
                }
                Ok((exact, eof))
            }
            Err(err) => {
                self.close_transport();
                Err(err)
            }
        }
    }

    /// Returns `true` if this stream has cleanly reached end-of-body
    /// (for example `Content-Length: 0`).
    #[must_use]
    pub fn is_eof(&self) -> bool {
        self.eof
    }

    /// Returns `true` if this stream has been cancelled or its deadline has
    /// expired. Clean EOF (`self.is_eof()`) does not count as expiry so an
    /// undelivered empty response is never reaped as aborted.
    #[must_use]
    pub fn is_expired(&self) -> bool {
        self.raw.cancel.is_cancelled() || Instant::now() >= self.raw.deadline
    }

    fn close_transport(&mut self) {
        self.eof = true;
        self.decoder = None;
        self.raw.close_transport();
    }
}

/// Opens a cancellable HTTP/1.1 stream, returning as soon as final response
/// headers are received (or returning an error on policy/network/timeout/abort).
///
/// # Errors
///
/// Returns [`FetchError`] on invalid options or URL, SSRF block, cancellation,
/// timeout, redirect limit/policy violation, malformed HTTP/1.1 response or
/// ambiguous framing, unsupported stacked `Content-Encoding` count, or declared
/// `Content-Length` exceeding limits.
pub fn fetch_stream_open(
    url: &str,
    opts: &FetchOptions,
    cancel: &FetchCancelToken,
) -> Result<FetchStreamResponse, FetchError> {
    let deadline = validate_timeout(opts.timeout)?;
    fetch_stream_open_with_deadline(url, opts, deadline, cancel)
}

/// Variant of [`fetch_stream_open`] taking a pre-computed admission `deadline`
/// so queue wait time counts toward the caller's request budget.
///
/// # Errors
///
/// Same error contract as [`fetch_stream_open`].
pub fn fetch_stream_open_with_deadline(
    url: &str,
    opts: &FetchOptions,
    deadline: Instant,
    cancel: &FetchCancelToken,
) -> Result<FetchStreamResponse, FetchError> {
    fetch_stream_open_with_budget(url, opts, deadline, cancel, None)
}

/// Variant of [`fetch_stream_open_with_deadline`] enforcing an optional shared
/// [`FetchMemoryBudget`] across concurrent open Brotli decoders.
///
/// Passing `None` omits this additional external constraint while still
/// enforcing all built-in per-pipeline limits (decoded body size,
/// expansion-ratio guard, and the per-pipeline Brotli allocator cap). See
/// [`FetchMemoryBudget`] for metered coverage (Brotli allocator cells only),
/// exclusions, all-or-nothing reservation semantics, concurrency requirements,
/// and release lifecycle.
///
/// # Errors
///
/// Same error contract as [`fetch_stream_open`]; exhaustion of `memory_budget`
/// during Brotli decoding fails [`FetchBodyReader::read_chunk`] with
/// [`FetchError::SharedDecompressionMemoryExceeded`].
pub fn fetch_stream_open_with_budget(
    url: &str,
    opts: &FetchOptions,
    deadline: Instant,
    cancel: &FetchCancelToken,
    memory_budget: Option<Arc<dyn FetchMemoryBudget>>,
) -> Result<FetchStreamResponse, FetchError> {
    if cancel.is_cancelled() {
        return Err(FetchError::Cancelled);
    }
    let _ = validate_timeout(opts.timeout)?;
    let mut method = normalize_method(&opts.method)?;
    validate_max_response_bytes(opts.max_response_bytes)?;
    validate_max_redirects(opts.max_redirects)?;

    let mut headers = prepare_headers(
        &opts.headers,
        opts.bearer_token.as_deref().map(String::as_str),
        opts.user_agent.as_deref(),
    )?;
    let mut body_ledger = crate::fetch::client::BudgetLedger::new(None);
    let mut body = prepare_body(&method, &opts.body, &mut headers, &mut body_ledger)?;
    if opts.proxy.is_some() {
        return Err(FetchError::InvalidOption {
            reason: "proxy is not supported on streaming fetch",
        });
    }
    let mut current_url =
        validate_and_prepare_initial_url(url, &opts.query, opts.allow_private_ips)?;
    let initial_origin = current_url.origin();
    let mut use_client_auth = true;
    let mut redirects_followed: usize = 0;

    let result = loop {
        if cancel.is_cancelled() {
            break Err(FetchError::Cancelled);
        }
        if Instant::now() >= deadline {
            break Err(FetchError::Timeout {
                url: redact_url(&current_url),
            });
        }

        let mut stream =
            match connect_transport(&current_url, opts, deadline, cancel, use_client_auth) {
                Ok(stream) => stream,
                Err(err) => break Err(err),
            };
        let attach_guard = SocketAttachGuard::from_attached(cancel);

        if let Err(err) = write_http_request(
            &mut stream,
            &method,
            &current_url,
            &headers,
            body.as_deref(),
            cancel,
            deadline,
        ) {
            drop(stream);
            drop(attach_guard);
            break Err(err);
        }

        let head = match read_response_head(
            &mut stream,
            &method,
            &current_url,
            opts.max_response_bytes,
            cancel,
            deadline,
        ) {
            Ok(head) => head,
            Err(err) => {
                drop(stream);
                drop(attach_guard);
                break Err(err);
            }
        };

        if is_redirect_status(head.status) {
            match opts.redirect {
                RedirectPolicy::Error => {
                    drop(stream);
                    drop(attach_guard);
                    break Err(FetchError::Network {
                        url: redact_url(&current_url),
                        reason: "redirect disallowed by redirect policy",
                    });
                }
                RedirectPolicy::Manual => {
                    attach_guard.disarm();
                    let body_reader = build_body_reader(
                        stream,
                        head.framing,
                        head.codings,
                        head.rest,
                        opts.max_response_bytes,
                        deadline,
                        cancel.clone(),
                        redact_url(&current_url),
                        memory_budget,
                    )?;
                    break Ok(FetchStreamResponse {
                        status: head.status,
                        status_text: head.status_text,
                        ok: (200..=299).contains(&head.status),
                        url: current_url.to_string(),
                        redirected: redirects_followed > 0,
                        headers: head.headers,
                        body: body_reader,
                    });
                }
                RedirectPolicy::Follow => {
                    if let Some(location) = head
                        .headers
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("location"))
                        .map(|(_, v)| v.as_str())
                    {
                        drop(stream);
                        drop(attach_guard);

                        if redirects_followed >= opts.max_redirects {
                            break Err(FetchError::TooManyRedirects {
                                url: redact_url(&current_url),
                                limit: opts.max_redirects,
                            });
                        }

                        let next_url = match validate_redirect_url(
                            &current_url,
                            location,
                            opts.allow_private_ips,
                            opts.allow_insecure_redirects,
                        ) {
                            Ok(next) => next,
                            Err(err) => break Err(err),
                        };

                        if next_url.origin() != initial_origin {
                            use_client_auth = false;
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

                        match head.status {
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
            }
        }

        attach_guard.disarm();
        let body_reader = build_body_reader(
            stream,
            head.framing,
            head.codings,
            head.rest,
            opts.max_response_bytes,
            deadline,
            cancel.clone(),
            redact_url(&current_url),
            memory_budget,
        )?;
        break Ok(FetchStreamResponse {
            status: head.status,
            status_text: head.status_text,
            ok: (200..=299).contains(&head.status),
            url: current_url.to_string(),
            redirected: redirects_followed > 0,
            headers: head.headers,
            body: body_reader,
        });
    };

    for (name, value) in headers.iter_mut() {
        if is_sensitive_header_name(name) {
            value.zeroize();
        }
    }

    result
}

#[allow(clippy::too_many_arguments)]
fn build_body_reader(
    stream: TransportStream,
    framing: Option<InitialBodyFraming>,
    codings: Option<Vec<ContentCoding>>,
    rest: Vec<u8>,
    max_response_bytes: usize,
    deadline: Instant,
    cancel: FetchCancelToken,
    redacted_url: String,
    memory_budget: Option<Arc<dyn FetchMemoryBudget>>,
) -> Result<Option<FetchBodyReader>, FetchError> {
    let Some(framing) = framing else {
        drop(stream);
        cancel.clear_stream();
        return Ok(None);
    };
    let max_wire_bytes = if codings.is_some() {
        wire_limit_for_decoded(max_response_bytes)
    } else {
        max_response_bytes
    };
    let (body_framing, pre_read, immediate_eof, validate_empty_only) = match framing {
        InitialBodyFraming::ContentLength(0) => {
            (BodyFraming::ContentLength(0), Vec::new(), true, false)
        }
        InitialBodyFraming::ContentLength(len) => {
            (BodyFraming::ContentLength(len), rest, false, false)
        }
        InitialBodyFraming::CloseDelimited => (BodyFraming::CloseDelimited, rest, false, false),
        InitialBodyFraming::Chunked => (
            BodyFraming::Chunked {
                state: ChunkedState::ReadSize,
                buf: rest,
                cursor: 0,
                chunk_ext_bytes: 0,
            },
            Vec::new(),
            false,
            false,
        ),
        InitialBodyFraming::EmptyChunked => (
            BodyFraming::Chunked {
                state: ChunkedState::ReadSize,
                buf: rest,
                cursor: 0,
                chunk_ext_bytes: 0,
            },
            Vec::new(),
            false,
            true,
        ),
    };
    let mut raw = RawWireReader {
        stream: if immediate_eof { None } else { Some(stream) },
        framing: body_framing,
        pre_read,
        pre_cursor: 0,
        bytes_read: 0,
        max_wire_bytes: if validate_empty_only {
            1
        } else {
            max_wire_bytes
        },
        reported_limit: max_response_bytes,
        deadline,
        cancel,
        redacted_url: redacted_url.clone(),
        eof: immediate_eof,
    };
    if immediate_eof {
        raw.close_transport();
    }
    if validate_empty_only {
        loop {
            let (chunk, eof) = raw.read_raw_chunk(1)?;
            if !chunk.is_empty() {
                raw.close_transport();
                return Err(FetchError::Network {
                    url: redacted_url,
                    reason: "205 response must not contain body content",
                });
            }
            if eof {
                break;
            }
        }
        raw.close_transport();
        return Ok(None);
    }
    let decoder = match codings {
        Some(list) => Some(ContentDecoderPipeline::new(
            &list,
            Vec::new(),
            max_response_bytes,
            redacted_url,
            memory_budget,
        )?),
        None => None,
    };
    Ok(Some(FetchBodyReader {
        raw,
        decoder,
        eof: immediate_eof,
    }))
}

fn shared_tls_config() -> Arc<rustls::ClientConfig> {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    Arc::clone(CONFIG.get_or_init(|| {
        let root_store = rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        // `ClientConfig::builder_with_provider` below is not deprecated;
        // spell the ring provider explicitly, as the other VaelJS TLS
        // configs do. (`ring::default_provider` itself is deprecated since
        // rustls 0.23.48 for lacking post-quantum support, hence the
        // narrowly scoped allow on this line only.)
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

fn tls_server_name(url: &Url) -> Result<rustls_pki_types::ServerName<'static>, FetchError> {
    match url.host() {
        Some(url::Host::Ipv4(v4)) => Ok(rustls_pki_types::ServerName::IpAddress(
            std::net::IpAddr::V4(v4).into(),
        )),
        Some(url::Host::Ipv6(v6)) => Ok(rustls_pki_types::ServerName::IpAddress(
            std::net::IpAddr::V6(v6).into(),
        )),
        Some(url::Host::Domain(domain)) => {
            let trimmed = domain.trim_end_matches('.');
            rustls_pki_types::ServerName::try_from(trimmed.to_owned()).map_err(|_| {
                FetchError::InvalidUrl {
                    reason: "invalid TLS server name".to_owned(),
                }
            })
        }
        None => Err(FetchError::InvalidUrl {
            reason: "URL must include a host".to_owned(),
        }),
    }
}

fn stream_tls_config(
    opts: &FetchOptions,
    use_client_auth: bool,
) -> Result<Arc<rustls::ClientConfig>, FetchError> {
    if opts.tls_ca_pem_path.is_none()
        && opts.tls_client_cert_pem_path.is_none()
        && opts.tls_client_key_pem_path.is_none()
    {
        return Ok(shared_tls_config());
    }
    if opts.tls_client_cert_pem_path.is_some() != opts.tls_client_key_pem_path.is_some() {
        return Err(FetchError::InvalidOption {
            reason: "tlsClientCertPemPath and tlsClientKeyPemPath must be set together",
        });
    }
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut roots = rustls::RootCertStore::empty();
    if let Some(path) = opts.tls_ca_pem_path.as_deref() {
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
    let mut cfg = if use_client_auth
        && let (Some(cert_path), Some(key_path)) = (
            opts.tls_client_cert_pem_path.as_deref(),
            opts.tls_client_key_pem_path.as_deref(),
        ) {
        let cert_pem = read_pem_limited(cert_path)?;
        let key_pem = read_pem_limited(key_path)?;
        let certs: Vec<_> = rustls_pki_types::CertificateDer::pem_slice_iter(&cert_pem)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| FetchError::InvalidOption {
                reason: "TLS client certificate PEM could not be parsed",
            })?;
        if certs.is_empty() {
            return Err(FetchError::InvalidOption {
                reason: "TLS client certificate PEM did not contain a certificate",
            });
        }
        let key = rustls_pki_types::PrivateKeyDer::from_pem_slice(&key_pem).map_err(|_| {
            FetchError::InvalidOption {
                reason: "TLS client key PEM could not be parsed",
            }
        })?;
        builder
            .with_client_auth_cert(certs, key)
            .map_err(|_| FetchError::InvalidOption {
                reason: "TLS client certificate PEM could not be parsed",
            })?
    } else {
        builder.with_no_client_auth()
    };
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(cfg))
}

fn connect_transport(
    url: &Url,
    opts: &FetchOptions,
    deadline: Instant,
    cancel: &FetchCancelToken,
    use_client_auth: bool,
) -> Result<TransportStream, FetchError> {
    if opts.proxy.is_some() {
        return Err(FetchError::InvalidOption {
            reason: "proxy is not supported on streaming fetch",
        });
    }
    let redacted = redact_url(url);
    let host_str = url.host_str().ok_or_else(|| FetchError::InvalidUrl {
        reason: "URL must include a host".to_owned(),
    })?;
    let port = url
        .port_or_known_default()
        .ok_or_else(|| FetchError::InvalidUrl {
            reason: "URL must include a port".to_owned(),
        })?;
    let netloc = format!("{host_str}:{port}");

    let resolver = SsrfGuardResolver::new(opts.allow_private_ips, deadline);
    let addrs = resolver
        .resolve_cancellable(&netloc, Some(cancel.flag()), None)
        .map_err(|err| classify_dns_or_connect_io(&err, cancel, deadline, &redacted, true))?;

    let tcp = connect_addrs(&addrs, deadline, cancel, &redacted)?;
    let attach_guard = SocketAttachGuard::attach(cancel, &tcp)?;
    let mut io = CancellableIo::new(tcp, cancel.clone(), deadline).map_err(|_| FetchError::Io {
        reason: "failed to configure socket timeouts".to_owned(),
    })?;

    if url.scheme() == "https" {
        let server_name = tls_server_name(url)?;
        let mut conn =
            rustls::ClientConnection::new(stream_tls_config(opts, use_client_auth)?, server_name)
                .map_err(|_| FetchError::Network {
                url: redacted.clone(),
                reason: "TLS configuration error",
            })?;
        while conn.is_handshaking() {
            if cancel.is_cancelled() {
                return Err(FetchError::Cancelled);
            }
            if let Err(err) = conn.complete_io(&mut io) {
                return Err(classify_io_error(
                    &err,
                    cancel,
                    deadline,
                    &redacted,
                    "TLS handshake failed",
                ));
            }
        }
        attach_guard.disarm();
        Ok(TransportStream::Tls(Box::new(rustls::StreamOwned::new(
            conn, io,
        ))))
    } else {
        attach_guard.disarm();
        Ok(TransportStream::Plain(io))
    }
}

pub(crate) fn connect_addrs(
    addrs: &[SocketAddr],
    deadline: Instant,
    cancel: &FetchCancelToken,
    redacted_url: &str,
) -> Result<TcpStream, FetchError> {
    connect_addrs_with_deadline_hook(addrs, deadline, cancel, redacted_url, None)
}

/// Shared bounded connect used by fetch and the OTLP `ureq` connector. The
/// optional hook runs at every existing cancellation checkpoint and may only
/// shorten the effective deadline; `None` preserves ordinary fetch behavior.
pub(crate) fn connect_addrs_with_deadline_hook(
    addrs: &[SocketAddr],
    deadline: Instant,
    cancel: &FetchCancelToken,
    redacted_url: &str,
    deadline_hook: Option<&dyn Fn() -> Instant>,
) -> Result<TcpStream, FetchError> {
    let effective = |base: Instant| deadline_hook.map_or(base, |hook| base.min(hook()));
    let mut last_err: Option<io::Error> = None;
    for &addr in addrs {
        if cancel.is_cancelled() {
            return Err(FetchError::Cancelled);
        }
        if Instant::now() >= effective(deadline) {
            return Err(FetchError::Timeout {
                url: redacted_url.to_owned(),
            });
        }
        #[cfg(unix)]
        let attempt = crate::fetch_socket_unix::connect_nonblocking_unix(
            addr,
            deadline,
            cancel.flag(),
            deadline_hook,
        );
        #[cfg(windows)]
        let attempt = crate::fetch_socket_windows::connect_nonblocking_windows(
            addr,
            deadline,
            cancel.flag(),
            deadline_hook,
        );
        #[cfg(not(any(unix, windows)))]
        let attempt = {
            let rem = effective(deadline).saturating_duration_since(Instant::now());
            TcpStream::connect_timeout(&addr, rem)
        };
        match attempt {
            Ok(stream) => return Ok(stream),
            Err(err) => {
                if cancel.is_cancelled() {
                    return Err(FetchError::Cancelled);
                }
                if err.kind() == io::ErrorKind::TimedOut || Instant::now() >= effective(deadline) {
                    return Err(FetchError::Timeout {
                        url: redacted_url.to_owned(),
                    });
                }
                last_err = Some(err);
            }
        }
    }
    match last_err {
        Some(err) => Err(classify_dns_or_connect_io(
            &err,
            cancel,
            deadline,
            redacted_url,
            false,
        )),
        None => Err(FetchError::Network {
            url: redacted_url.to_owned(),
            reason: "connection failed",
        }),
    }
}

fn write_http_request(
    stream: &mut TransportStream,
    method: &str,
    url: &Url,
    headers: &[(String, String)],
    body: Option<&[u8]>,
    cancel: &FetchCancelToken,
    deadline: Instant,
) -> Result<(), FetchError> {
    let redacted = redact_url(url);
    let host_str = url.host_str().ok_or_else(|| FetchError::InvalidUrl {
        reason: "URL must include a host".to_owned(),
    })?;
    let host_header = match url.port() {
        Some(port) => format!("{host_str}:{port}"),
        None => host_str.to_owned(),
    };
    let path = if url.path().is_empty() {
        "/"
    } else {
        url.path()
    };
    let target = match url.query() {
        Some(q) => format!("{path}?{q}"),
        None => path.to_owned(),
    };

    let mut head = Vec::with_capacity(512);
    let _ = write!(head, "{method} {target} HTTP/1.1\r\n");
    let _ = write!(head, "Host: {host_header}\r\n");
    let _ = write!(head, "Connection: close\r\n");
    if let Some(bytes) = body {
        let _ = write!(head, "Content-Length: {}\r\n", bytes.len());
    }
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("host")
            || name.eq_ignore_ascii_case("connection")
            || name.eq_ignore_ascii_case("content-length")
            || name.eq_ignore_ascii_case("transfer-encoding")
        {
            continue;
        }
        let _ = write!(head, "{name}: {value}\r\n");
    }
    head.extend_from_slice(b"\r\n");

    stream.write_all(&head).map_err(|err| {
        classify_io_error(
            &err,
            cancel,
            deadline,
            &redacted,
            "failed to write HTTP request",
        )
    })?;
    if let Some(bytes) = body {
        stream.write_all(bytes).map_err(|err| {
            classify_io_error(
                &err,
                cancel,
                deadline,
                &redacted,
                "failed to write HTTP request body",
            )
        })?;
    }
    stream.flush().map_err(|err| {
        classify_io_error(
            &err,
            cancel,
            deadline,
            &redacted,
            "failed to flush HTTP request",
        )
    })?;
    Ok(())
}

enum InitialBodyFraming {
    ContentLength(u64),
    Chunked,
    EmptyChunked,
    CloseDelimited,
}

struct ParsedResponseHead {
    status: u16,
    status_text: String,
    headers: Vec<(String, String)>,
    framing: Option<InitialBodyFraming>,
    codings: Option<Vec<ContentCoding>>,
    rest: Vec<u8>,
}

fn read_response_head(
    stream: &mut TransportStream,
    method: &str,
    url: &Url,
    max_response_bytes: usize,
    cancel: &FetchCancelToken,
    deadline: Instant,
) -> Result<ParsedResponseHead, FetchError> {
    let redacted = redact_url(url);
    let mut buf = Vec::with_capacity(4096);
    let mut interim_count: usize = 0;

    loop {
        let mut scan_pos = 0usize;
        let head_end = loop {
            if let Some(rel) = find_double_crlf(&buf[scan_pos..]) {
                break scan_pos + rel;
            }
            if buf.len() >= MAX_RESPONSE_HEADER_BYTES {
                return Err(FetchError::Network {
                    url: redacted,
                    reason: "response header block exceeds 64 KiB limit",
                });
            }
            scan_pos = buf.len().saturating_sub(3);

            let mut chunk = [0u8; 8192];
            let n = stream.read(&mut chunk).map_err(|err| {
                classify_io_error(
                    &err,
                    cancel,
                    deadline,
                    &redacted,
                    "network I/O error while reading response headers",
                )
            })?;
            if n == 0 {
                if cancel.is_cancelled() {
                    return Err(FetchError::Cancelled);
                }
                return Err(FetchError::Network {
                    url: redacted,
                    reason: "unexpected EOF while reading response headers",
                });
            }
            buf.extend_from_slice(&chunk[..n]);
        };

        if head_end + 4 > MAX_RESPONSE_HEADER_BYTES {
            return Err(FetchError::Network {
                url: redacted,
                reason: "response header block exceeds 64 KiB limit",
            });
        }

        let head_bytes = &buf[..head_end];
        let rest = buf[head_end + 4..].to_vec();
        let head_block = parse_header_block(head_bytes, &redacted)?;
        let status = head_block.status;
        let status_text = head_block.status_text;
        let headers = head_block.headers;

        let (has_chunked, content_length) = validate_response_framing(&headers, &redacted)?;

        if (100..=199).contains(&status) && status != 101 {
            if has_chunked || content_length.is_some() {
                return Err(FetchError::Network {
                    url: redacted,
                    reason: "interim 1xx response must not contain framing headers",
                });
            }
            interim_count += 1;
            if interim_count > MAX_INTERIM_RESPONSES {
                return Err(FetchError::Network {
                    url: redacted,
                    reason: "too many 1xx interim responses",
                });
            }
            buf = rest;
            continue;
        }

        if matches!(status, 101 | 204) && (has_chunked || content_length.is_some()) {
            return Err(FetchError::Network {
                url: redacted,
                reason: "101 and 204 responses must not contain framing headers",
            });
        }
        if status == 205 && content_length.is_some_and(|n| n > 0) {
            return Err(FetchError::Network {
                url: redacted,
                reason: "205 response must not contain non-zero body framing headers",
            });
        }

        let is_bodyless = method == "HEAD" || matches!(status, 101 | 204 | 205 | 304);
        let is_empty_chunked_205 = method != "HEAD" && status == 205 && has_chunked;
        let codings = if is_bodyless {
            None
        } else {
            parse_content_encodings(&headers, &redacted)?
        };
        let wire_limit = if codings.is_some() {
            wire_limit_for_decoded(max_response_bytes)
        } else {
            max_response_bytes
        };
        let framing = if is_empty_chunked_205 {
            Some(InitialBodyFraming::EmptyChunked)
        } else if is_bodyless {
            None
        } else if has_chunked {
            Some(InitialBodyFraming::Chunked)
        } else if let Some(declared_len) = content_length {
            if declared_len > wire_limit as u64 {
                return Err(FetchError::BodyTooLarge {
                    url: redacted,
                    limit: max_response_bytes as u64,
                });
            }
            Some(InitialBodyFraming::ContentLength(declared_len))
        } else {
            Some(InitialBodyFraming::CloseDelimited)
        };

        return Ok(ParsedResponseHead {
            status,
            status_text,
            headers,
            framing,
            codings,
            rest,
        });
    }
}

struct RawHeaderBlock {
    status: u16,
    status_text: String,
    headers: Vec<(String, String)>,
}

fn parse_header_line_bytes(
    line_bytes: &[u8],
    redacted_url: &str,
) -> Result<(String, String), FetchError> {
    if line_bytes.is_empty() {
        return Err(FetchError::Network {
            url: redacted_url.to_owned(),
            reason: "unexpected empty line in HTTP response headers",
        });
    }
    if line_bytes[0] == b' ' || line_bytes[0] == b'\t' {
        return Err(FetchError::Network {
            url: redacted_url.to_owned(),
            reason: "obsolete header line folding is not supported",
        });
    }
    let colon_pos =
        line_bytes
            .iter()
            .position(|&b| b == b':')
            .ok_or_else(|| FetchError::Network {
                url: redacted_url.to_owned(),
                reason: "invalid HTTP header line",
            })?;
    let name_bytes = &line_bytes[..colon_pos];
    if name_bytes.is_empty() || !name_bytes.iter().all(|&b| is_http_token_char(b)) {
        return Err(FetchError::Network {
            url: redacted_url.to_owned(),
            reason: "invalid HTTP header name",
        });
    }
    let name_str = std::str::from_utf8(name_bytes).map_err(|_| FetchError::Network {
        url: redacted_url.to_owned(),
        reason: "invalid HTTP header name",
    })?;

    let val_bytes = trim_ows_bytes(&line_bytes[colon_pos + 1..]);
    for &b in val_bytes {
        if b == b'\r' || b == b'\n' || b == 0 || (b < 0x20 && b != b'\t') || b == 0x7F {
            return Err(FetchError::Network {
                url: redacted_url.to_owned(),
                reason: "invalid HTTP header value",
            });
        }
    }
    // Always map octets as ByteString / Latin-1 so RFC 9110 obs-text survives
    // regardless of whether the wire bytes happen to form valid UTF-8.
    let val_str: String = val_bytes.iter().map(|&b| char::from(b)).collect();
    Ok((name_str.to_owned(), val_str))
}

fn parse_header_block(head_bytes: &[u8], redacted_url: &str) -> Result<RawHeaderBlock, FetchError> {
    let mut lines = split_crlf_lines(head_bytes).ok_or_else(|| FetchError::Network {
        url: redacted_url.to_owned(),
        reason: "invalid line endings in HTTP response header block",
    })?;
    let status_line_bytes = lines.next().ok_or_else(|| FetchError::Network {
        url: redacted_url.to_owned(),
        reason: "empty HTTP response",
    })?;
    let (status, status_text) = parse_status_line(status_line_bytes, redacted_url)?;

    let mut headers = Vec::new();
    for line_bytes in lines {
        if line_bytes.is_empty() {
            return Err(FetchError::Network {
                url: redacted_url.to_owned(),
                reason: "unexpected empty line in HTTP response headers",
            });
        }
        if headers.len() >= MAX_RESPONSE_HEADERS {
            return Err(FetchError::Network {
                url: redacted_url.to_owned(),
                reason: "response exceeds 256 header limit",
            });
        }
        headers.push(parse_header_line_bytes(line_bytes, redacted_url)?);
    }

    Ok(RawHeaderBlock {
        status,
        status_text,
        headers,
    })
}

fn parse_status_line(line: &[u8], redacted_url: &str) -> Result<(u16, String), FetchError> {
    if !(line.starts_with(b"HTTP/1.1 ") || line.starts_with(b"HTTP/1.0 ")) {
        return Err(FetchError::Network {
            url: redacted_url.to_owned(),
            reason: "invalid HTTP status line",
        });
    }
    let rest = &line[9..];
    if rest.len() < 3 || !rest[0..3].iter().all(u8::is_ascii_digit) {
        return Err(FetchError::Network {
            url: redacted_url.to_owned(),
            reason: "invalid HTTP status code",
        });
    }
    let code = (u16::from(rest[0] - b'0') * 100)
        + (u16::from(rest[1] - b'0') * 10)
        + u16::from(rest[2] - b'0');
    if !(100..=599).contains(&code) {
        return Err(FetchError::Network {
            url: redacted_url.to_owned(),
            reason: "HTTP status code out of range",
        });
    }
    let reason_bytes = if rest.len() == 3 {
        &b""[..]
    } else if rest[3] == b' ' {
        &rest[4..]
    } else {
        return Err(FetchError::Network {
            url: redacted_url.to_owned(),
            reason: "invalid HTTP status line",
        });
    };
    for &b in reason_bytes {
        if b == b'\r' || b == b'\n' || b == 0 || (b < 0x20 && b != b'\t') || b == 0x7F {
            return Err(FetchError::Network {
                url: redacted_url.to_owned(),
                reason: "invalid HTTP status reason phrase",
            });
        }
    }
    let status_text: String = reason_bytes.iter().map(|&b| char::from(b)).collect();
    Ok((code, status_text))
}

fn validate_response_framing(
    headers: &[(String, String)],
    redacted_url: &str,
) -> Result<(bool, Option<u64>), FetchError> {
    let mut te_count: usize = 0;
    let mut is_chunked = false;
    let mut content_length: Option<u64> = None;

    for (name, value) in headers {
        if name.eq_ignore_ascii_case("transfer-encoding") {
            te_count += 1;
            let trimmed = value.trim_matches(|c| c == ' ' || c == '\t');
            if te_count > 1 || !trimmed.eq_ignore_ascii_case("chunked") {
                return Err(FetchError::Network {
                    url: redacted_url.to_owned(),
                    reason: "unsupported Transfer-Encoding header",
                });
            }
            is_chunked = true;
        } else if name.eq_ignore_ascii_case("content-length") {
            let mut saw_part = false;
            for part in value.split(',') {
                saw_part = true;
                let trimmed = part.trim_matches(|c| c == ' ' || c == '\t');
                if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(FetchError::Network {
                        url: redacted_url.to_owned(),
                        reason: "invalid Content-Length header",
                    });
                }
                let parsed = trimmed.parse::<u64>().map_err(|_| FetchError::Network {
                    url: redacted_url.to_owned(),
                    reason: "invalid Content-Length header",
                })?;
                if let Some(prev) = content_length {
                    if prev != parsed {
                        return Err(FetchError::Network {
                            url: redacted_url.to_owned(),
                            reason: "conflicting Content-Length headers",
                        });
                    }
                } else {
                    content_length = Some(parsed);
                }
            }
            if !saw_part {
                return Err(FetchError::Network {
                    url: redacted_url.to_owned(),
                    reason: "empty Content-Length header",
                });
            }
        }
    }

    if is_chunked && content_length.is_some() {
        return Err(FetchError::Network {
            url: redacted_url.to_owned(),
            reason: "conflicting Transfer-Encoding and Content-Length headers",
        });
    }

    Ok((is_chunked, content_length))
}

fn parse_chunk_size_line(
    line: &[u8],
    chunk_ext_bytes: &mut usize,
    redacted_url: &str,
) -> Result<u64, FetchError> {
    let (size_part, ext_part) = match line.iter().position(|&b| b == b';') {
        Some(idx) => {
            let size_trimmed = trim_end_ows_bytes(&line[..idx]);
            // Charge leading BWS before `;` together with the extension suffix.
            (size_trimmed, Some(&line[size_trimmed.len()..]))
        }
        None => (line, None),
    };
    if size_part.is_empty() || !size_part.iter().all(u8::is_ascii_hexdigit) {
        return Err(FetchError::Network {
            url: redacted_url.to_owned(),
            reason: "invalid chunk size in chunked response",
        });
    }
    if let Some(ext) = ext_part {
        let next_ext = chunk_ext_bytes
            .checked_add(ext.len())
            .filter(|&n| n <= MAX_RESPONSE_HEADER_BYTES)
            .ok_or_else(|| FetchError::Network {
                url: redacted_url.to_owned(),
                reason: "chunk extensions exceed 64 KiB limit",
            })?;
        validate_chunk_extensions(ext, redacted_url)?;
        *chunk_ext_bytes = next_ext;
    }
    let hex_str = std::str::from_utf8(size_part).map_err(|_| FetchError::Network {
        url: redacted_url.to_owned(),
        reason: "invalid chunk size in chunked response",
    })?;
    u64::from_str_radix(hex_str, 16).map_err(|_| FetchError::Network {
        url: redacted_url.to_owned(),
        reason: "chunk size overflow in chunked response",
    })
}

/// Validates RFC 9112 § 7.1.1 chunk extensions:
/// `*( BWS ";" BWS chunk-ext-name [ BWS "=" BWS ( token / quoted-string ) ] )`.
fn validate_chunk_extensions(ext: &[u8], redacted_url: &str) -> Result<(), FetchError> {
    let bad = || FetchError::Network {
        url: redacted_url.to_owned(),
        reason: "malformed chunk extension in chunked response",
    };
    let mut pos = 0usize;
    while pos < ext.len() {
        while pos < ext.len() && (ext[pos] == b' ' || ext[pos] == b'\t') {
            pos += 1;
        }
        if pos >= ext.len() || ext[pos] != b';' {
            return Err(bad());
        }
        pos += 1;
        while pos < ext.len() && (ext[pos] == b' ' || ext[pos] == b'\t') {
            pos += 1;
        }
        let name_start = pos;
        while pos < ext.len() && is_http_token_char(ext[pos]) {
            pos += 1;
        }
        if pos == name_start {
            return Err(bad());
        }
        let name_bws_start = pos;
        while pos < ext.len() && (ext[pos] == b' ' || ext[pos] == b'\t') {
            pos += 1;
        }
        if pos >= ext.len() {
            if pos > name_bws_start {
                return Err(bad());
            }
            break;
        }
        if ext[pos] == b';' {
            continue;
        }
        if ext[pos] != b'=' {
            return Err(bad());
        }
        pos += 1;
        while pos < ext.len() && (ext[pos] == b' ' || ext[pos] == b'\t') {
            pos += 1;
        }
        if pos >= ext.len() {
            return Err(bad());
        }
        if ext[pos] == b'"' {
            pos += 1;
            let mut closed = false;
            while pos < ext.len() {
                let b = ext[pos];
                if b == b'"' {
                    pos += 1;
                    closed = true;
                    break;
                }
                if b == b'\\' {
                    pos += 1;
                    if pos >= ext.len() {
                        return Err(bad());
                    }
                    let esc = ext[pos];
                    if !(esc == b'\t' || esc == b' ' || (0x21..=0x7E).contains(&esc) || esc >= 0x80)
                    {
                        return Err(bad());
                    }
                    pos += 1;
                    continue;
                }
                if !(b == b'\t'
                    || b == b' '
                    || b == 0x21
                    || (0x23..=0x5B).contains(&b)
                    || (0x5D..=0x7E).contains(&b)
                    || b >= 0x80)
                {
                    return Err(bad());
                }
                pos += 1;
            }
            if !closed {
                return Err(bad());
            }
        } else {
            let val_start = pos;
            while pos < ext.len() && is_http_token_char(ext[pos]) {
                pos += 1;
            }
            if pos == val_start {
                return Err(bad());
            }
        }
        let val_bws_start = pos;
        while pos < ext.len() && (ext[pos] == b' ' || ext[pos] == b'\t') {
            pos += 1;
        }
        if pos >= ext.len() {
            if pos > val_bws_start {
                return Err(bad());
            }
            break;
        }
        if ext[pos] != b';' {
            return Err(bad());
        }
    }
    Ok(())
}

fn trim_end_ows_bytes(mut s: &[u8]) -> &[u8] {
    while let Some(&b) = s.last() {
        if b == b' ' || b == b'\t' {
            s = &s[..s.len() - 1];
        } else {
            break;
        }
    }
    s
}

fn trim_ows_bytes(mut s: &[u8]) -> &[u8] {
    while let Some(&b) = s.first() {
        if b == b' ' || b == b'\t' {
            s = &s[1..];
        } else {
            break;
        }
    }
    while let Some(&b) = s.last() {
        if b == b' ' || b == b'\t' {
            s = &s[..s.len() - 1];
        } else {
            break;
        }
    }
    s
}

fn find_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(2).position(|w| w == b"\r\n")
}

fn find_double_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn split_crlf_lines(bytes: &[u8]) -> Option<impl Iterator<Item = &[u8]>> {
    // Reject bare CR or bare LF anywhere in the header block.
    let mut idx = 0usize;
    let mut ranges = Vec::new();
    let mut start = 0usize;
    while idx < bytes.len() {
        match bytes[idx] {
            b'\r' => {
                if idx + 1 >= bytes.len() || bytes[idx + 1] != b'\n' {
                    return None;
                }
                ranges.push(start..idx);
                idx += 2;
                start = idx;
            }
            b'\n' => return None,
            _ => idx += 1,
        }
    }
    ranges.push(start..bytes.len());
    Some(ranges.into_iter().map(move |r| &bytes[r]))
}

fn classify_dns_or_connect_io(
    err: &io::Error,
    cancel: &FetchCancelToken,
    deadline: Instant,
    redacted_url: &str,
    is_dns: bool,
) -> FetchError {
    if cancel.is_cancelled() {
        return FetchError::Cancelled;
    }
    if err.kind() == io::ErrorKind::PermissionDenied {
        return FetchError::SsrfBlocked {
            url: redacted_url.to_owned(),
        };
    }
    if is_dns && err.kind() == io::ErrorKind::TimedOut {
        return if Instant::now() >= deadline {
            FetchError::Timeout {
                url: redacted_url.to_owned(),
            }
        } else {
            FetchError::DnsTimeout {
                url: redacted_url.to_owned(),
            }
        };
    }
    if matches!(
        err.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    ) || Instant::now() >= deadline
    {
        return FetchError::Timeout {
            url: redacted_url.to_owned(),
        };
    }
    FetchError::Network {
        url: redacted_url.to_owned(),
        reason: if is_dns {
            "DNS resolution failed"
        } else {
            "connection failed"
        },
    }
}

fn classify_io_error(
    err: &io::Error,
    cancel: &FetchCancelToken,
    deadline: Instant,
    redacted_url: &str,
    default_reason: &'static str,
) -> FetchError {
    if cancel.is_cancelled() {
        return FetchError::Cancelled;
    }
    if matches!(
        err.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    ) || Instant::now() >= deadline
    {
        return FetchError::Timeout {
            url: redacted_url.to_owned(),
        };
    }
    FetchError::Network {
        url: redacted_url.to_owned(),
        reason: default_reason,
    }
}
