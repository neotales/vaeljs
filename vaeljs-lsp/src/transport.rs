//! Bounded LSP `Content-Length` JSON-RPC message framing transport.

use std::io::{self, BufRead, Write};

use serde::Serialize;
use thiserror::Error;

/// Maximum LSP message payload size accepted or emitted (16 MiB).
pub const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;

/// Maximum number of header lines permitted per LSP frame.
pub const MAX_HEADER_LINES: usize = 64;

/// Maximum byte length of a single LSP header line (8 KiB).
const MAX_HEADER_LINE_BYTES: usize = 8 * 1024;

/// Framing or I/O failure while reading or writing an LSP message.
#[derive(Debug, Error)]
pub enum TransportError {
    /// Underlying I/O error.
    #[error("transport I/O error: {0}")]
    Io(#[from] io::Error),
    /// Too many header lines before the blank separator line.
    #[error("LSP frame exceeded {max} header lines")]
    TooManyHeaders {
        /// Configured header line limit.
        max: usize,
    },
    /// A header line exceeded the line length bound or lacked `Name: Value` syntax.
    #[error("malformed LSP header line")]
    InvalidHeaderLine,
    /// Frame headers lacked a `Content-Length` header.
    #[error("missing Content-Length header")]
    MissingContentLength,
    /// `Content-Length` value was empty, negative, non-numeric, or overflowed.
    #[error("invalid Content-Length header value")]
    InvalidContentLength,
    /// Multiple `Content-Length` headers carried differing values.
    #[error("conflicting duplicate Content-Length headers")]
    DuplicateContentLength,
    /// Declared or serialized payload exceeded [`MAX_MESSAGE_BYTES`].
    #[error("LSP message size {len} exceeds maximum {max} bytes")]
    MessageTooLarge {
        /// Actual or declared payload length in bytes.
        len: usize,
        /// Maximum permitted payload length in bytes.
        max: usize,
    },
    /// Stream ended mid-frame (while reading headers or payload).
    #[error("unexpected EOF while reading LSP frame")]
    UnexpectedEof,
    /// Serialization error while encoding an outgoing JSON-RPC frame.
    #[error("failed to serialize LSP message: {0}")]
    Serialize(#[from] serde_json::Error),
}

/// Reads one bounded `Content-Length`-framed LSP payload from `reader` with
/// default limit [`MAX_MESSAGE_BYTES`].
///
/// Returns `Ok(None)` on clean EOF before any header byte of the next frame is
/// read. Rejects missing, negative, overflowing, or conflicting duplicate
/// `Content-Length` headers, oversized headers, and payloads larger than
/// [`MAX_MESSAGE_BYTES`].
pub fn read_message<R: BufRead>(reader: &mut R) -> Result<Option<Vec<u8>>, TransportError> {
    read_message_bounded(reader, MAX_MESSAGE_BYTES)
}

/// Reads one bounded `Content-Length`-framed payload from `reader`, rejecting
/// payloads exceeding `max_bytes` before allocating the payload buffer.
pub fn read_message_bounded<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>, TransportError> {
    let mut header_count = 0usize;
    let mut content_length: Option<usize> = None;

    loop {
        let Some(line) = read_bounded_line(reader, MAX_HEADER_LINE_BYTES)? else {
            if header_count == 0 {
                return Ok(None);
            }
            return Err(TransportError::UnexpectedEof);
        };

        let trimmed = strip_line_ending(&line)?;
        if trimmed.is_empty() {
            break;
        }

        header_count += 1;
        if header_count > MAX_HEADER_LINES {
            return Err(TransportError::TooManyHeaders {
                max: MAX_HEADER_LINES,
            });
        }

        let Some((name, value)) = trimmed.split_once(':') else {
            return Err(TransportError::InvalidHeaderLine);
        };
        let name = name.trim();
        if name.is_empty() {
            return Err(TransportError::InvalidHeaderLine);
        }

        if name.eq_ignore_ascii_case("content-length") {
            let parsed = parse_strict_content_length(value)?;
            if let Some(prev) = content_length
                && prev != parsed
            {
                return Err(TransportError::DuplicateContentLength);
            }
            content_length = Some(parsed);
        }
    }

    let len = content_length.ok_or(TransportError::MissingContentLength)?;
    if len > max_bytes {
        return Err(TransportError::MessageTooLarge {
            len,
            max: max_bytes,
        });
    }

    let mut payload = vec![0u8; len];
    if let Err(err) = reader.read_exact(&mut payload) {
        if err.kind() == io::ErrorKind::UnexpectedEof {
            return Err(TransportError::UnexpectedEof);
        }
        return Err(TransportError::Io(err));
    }

    Ok(Some(payload))
}

/// Writes one `Content-Length`-framed LSP payload to `writer` and flushes it,
/// enforcing [`MAX_MESSAGE_BYTES`].
pub fn write_message<W: Write>(writer: &mut W, payload: &[u8]) -> Result<(), TransportError> {
    write_message_bounded(writer, payload, MAX_MESSAGE_BYTES)
}

/// Writes one `Content-Length`-framed payload to `writer` and flushes it,
/// rejecting payloads exceeding `max_bytes`.
pub fn write_message_bounded<W: Write>(
    writer: &mut W,
    payload: &[u8],
    max_bytes: usize,
) -> Result<(), TransportError> {
    if payload.len() > max_bytes {
        return Err(TransportError::MessageTooLarge {
            len: payload.len(),
            max: max_bytes,
        });
    }
    write!(writer, "Content-Length: {}\r\n\r\n", payload.len())?;
    writer.write_all(payload)?;
    writer.flush()?;
    Ok(())
}

/// Serializes `value` as JSON and writes it as a `Content-Length`-framed LSP message.
pub fn write_json<W: Write, T: Serialize>(writer: &mut W, value: &T) -> Result<(), TransportError> {
    let encoded = serde_json::to_vec(value)?;
    write_message(writer, &encoded)
}

fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<String>, TransportError> {
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            return Err(TransportError::UnexpectedEof);
        }

        if let Some(newline_pos) = available.iter().position(|&b| b == b'\n') {
            let take = newline_pos + 1;
            if buf.len() + take > max_bytes {
                return Err(TransportError::InvalidHeaderLine);
            }
            buf.extend_from_slice(&available[..take]);
            reader.consume(take);
            break;
        }

        if buf.len() + available.len() > max_bytes {
            return Err(TransportError::InvalidHeaderLine);
        }
        let len = available.len();
        buf.extend_from_slice(available);
        reader.consume(len);
    }

    String::from_utf8(buf)
        .map(Some)
        .map_err(|_| TransportError::InvalidHeaderLine)
}

fn strip_line_ending(line: &str) -> Result<&str, TransportError> {
    let without_lf = line
        .strip_suffix('\n')
        .ok_or(TransportError::InvalidHeaderLine)?;
    Ok(without_lf.strip_suffix('\r').unwrap_or(without_lf))
}

fn parse_strict_content_length(raw: &str) -> Result<usize, TransportError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(TransportError::InvalidContentLength);
    }
    trimmed
        .parse::<usize>()
        .map_err(|_| TransportError::InvalidContentLength)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn roundtrip_valid_message() {
        let mut buf = Vec::new();
        write_message(&mut buf, br#"{"jsonrpc":"2.0"}"#).expect("write");
        let mut cursor = Cursor::new(buf);
        let msg = read_message(&mut cursor)
            .expect("read")
            .expect("some payload");
        assert_eq!(msg, br#"{"jsonrpc":"2.0"}"#);
        assert!(read_message(&mut cursor).expect("eof").is_none());
    }

    #[test]
    fn rejects_invalid_content_lengths() {
        for header in [
            b"Content-Type: application/vscode-jsonrpc\r\n\r\n{}".as_slice(),
            b"Content-Length: -1\r\n\r\n".as_slice(),
            b"Content-Length: +5\r\n\r\nhello".as_slice(),
            b"Content-Length: 99999999999999999999999999\r\n\r\n".as_slice(),
            b"Content-Length: 5\r\nContent-Length: 6\r\n\r\nhello".as_slice(),
            b"Content-Length: 16777217\r\n\r\n".as_slice(),
        ] {
            let mut cursor = Cursor::new(header);
            assert!(
                read_message(&mut cursor).is_err(),
                "expected error for {:?}",
                String::from_utf8_lossy(header)
            );
        }
    }

    #[test]
    fn rejects_too_many_headers() {
        let mut frame = String::new();
        for i in 0..=MAX_HEADER_LINES {
            frame.push_str(&format!("X-Extra-{i}: 1\r\n"));
        }
        frame.push_str("Content-Length: 2\r\n\r\n{}");
        let mut cursor = Cursor::new(frame.into_bytes());
        assert!(matches!(
            read_message(&mut cursor),
            Err(TransportError::TooManyHeaders { .. })
        ));
    }

    #[test]
    fn bounded_helpers_enforce_custom_max_bytes() {
        let mut out = Vec::new();
        assert!(matches!(
            write_message_bounded(&mut out, b"12345", 4),
            Err(TransportError::MessageTooLarge { len: 5, max: 4 })
        ));
        write_message_bounded(&mut out, b"1234", 4).expect("write within limit");

        let mut cursor = Cursor::new(b"Content-Length: 5\r\n\r\n12345".as_slice());
        assert!(matches!(
            read_message_bounded(&mut cursor, 4),
            Err(TransportError::MessageTooLarge { len: 5, max: 4 })
        ));
    }
}
