//! OTLP wire encoding, compression and success-response decoding.

mod json;
mod protobuf;
pub(crate) mod response;

use std::io::Write;

use flate2::Compression as GzipLevel;
use flate2::write::GzEncoder;

use super::config::{Compression, Protocol};
use super::error::{ErrorCode, OtelError};
use super::model::Batch;

pub use response::{DecodedSuccess, decode_success};

/// Encodes one validated batch using the selected OTLP protocol, enforcing
/// the uncompressed byte limit while writing.
///
/// # Errors
///
/// Returns `VAEL_OTEL_OVERFLOW` when the encoded batch would exceed `limit`
/// and `VAEL_OTEL_ENCODING` for invalid model semantics.
pub fn encode(batch: &Batch, protocol: Protocol, limit: usize) -> Result<Vec<u8>, OtelError> {
    match protocol {
        Protocol::Protobuf => protobuf::encode(batch, limit),
        Protocol::Json => json::encode(batch, limit),
    }
}

/// Compresses an encoded request body, enforcing both the uncompressed and
/// sent byte limits. Gzip uses a single `flate2` member at `Compression::fast()`.
///
/// # Errors
///
/// Returns `VAEL_OTEL_OVERFLOW` on size-limit failure and `VAEL_OTEL_ENCODING`
/// when gzip compression fails.
pub fn compress(
    bytes: &[u8],
    compression: Compression,
    limit: usize,
) -> Result<Vec<u8>, OtelError> {
    if bytes.len() > limit {
        return Err(OtelError::new(
            ErrorCode::Overflow,
            "encoded batch exceeds size limit",
        ));
    }
    match compression {
        Compression::None => Ok(bytes.to_vec()),
        Compression::Gzip => {
            let mut encoder = GzEncoder::new(Vec::new(), GzipLevel::fast());
            encoder
                .write_all(bytes)
                .map_err(|_| OtelError::new(ErrorCode::Encoding, "gzip compression failed"))?;
            let compressed = encoder
                .finish()
                .map_err(|_| OtelError::new(ErrorCode::Encoding, "gzip finish failed"))?;
            if compressed.len() > limit {
                return Err(OtelError::new(
                    ErrorCode::Overflow,
                    "compressed batch exceeds size limit",
                ));
            }
            Ok(compressed)
        }
    }
}

/// Encodes and optionally gzips one batch, returning the exact wire bytes
/// that will be retried unchanged across attempts.
pub(crate) fn encode_body(
    batch: &Batch,
    protocol: Protocol,
    compression: Compression,
    limit: usize,
) -> Result<Vec<u8>, OtelError> {
    let raw = encode(batch, protocol, limit)?;
    compress(&raw, compression, limit)
}
