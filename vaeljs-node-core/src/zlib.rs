//! Bounded synchronous compression, decompression, and CRC-32 backing `node:zlib`.
//!
//! Uses `flate2` and `crc32fast` in pure safe Rust (`#![forbid(unsafe_code)]`)
//! with explicit input/output size limits, a compression-ratio bomb check, and
//! a bounded RFC 1952 gzip header parser so malformed or adversarial inputs
//! fail closed without unbounded allocations.

use std::io::{self, BufReader, Read, Write};

use crc32fast::Hasher as Crc32Hasher;
use flate2::Compression;
use flate2::bufread::DeflateDecoder as BufDeflateDecoder;
use flate2::read::{DeflateDecoder, ZlibDecoder};
use flate2::write::{DeflateEncoder, GzEncoder, ZlibEncoder};

use crate::error::NodeCoreError;

/// Default maximum decompressed output size (`64 MiB`).
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 64 * 1024 * 1024;

/// Hard ceiling for caller-supplied `max_output` (`128 MiB`).
pub const HARD_MAX_OUTPUT_BYTES: usize = 128 * 1024 * 1024;

/// Maximum permitted `decompressed / compressed` expansion ratio once output
/// exceeds `1 MiB`.
pub const MAX_COMPRESSION_RATIO: usize = 1000;

/// Maximum input byte length accepted by compression and decompression helpers (`64 MiB`).
pub const MAX_INPUT_BYTES: usize = 64 * 1024 * 1024;

/// Maximum cumulative RFC 1952 gzip member header length (`64 KiB`).
pub const MAX_GZIP_HEADER_BYTES: usize = 64 * 1024;

const COMPRESSION_RATIO_CHECK_FLOOR_BYTES: usize = 1024 * 1024;
const READ_CHUNK_BYTES: usize = 8192;

fn validate_input_len(input: &[u8]) -> Result<(), NodeCoreError> {
    if input.len() > MAX_INPUT_BYTES {
        return Err(NodeCoreError::InputTooLarge {
            limit: MAX_INPUT_BYTES,
            actual: Some(input.len()),
        });
    }
    Ok(())
}

fn parse_level(level: Option<u32>) -> Result<Compression, NodeCoreError> {
    match level {
        None => Ok(Compression::default()),
        Some(n) if n <= 9 => Ok(Compression::new(n)),
        Some(_) => Err(NodeCoreError::InvalidInput {
            reason: "zlib compression level must be in 0..=9",
        }),
    }
}

fn resolve_max_output(max_output: Option<usize>) -> Result<usize, NodeCoreError> {
    let limit = max_output.unwrap_or(DEFAULT_MAX_OUTPUT_BYTES);
    if limit > HARD_MAX_OUTPUT_BYTES {
        return Err(NodeCoreError::InputTooLarge {
            limit: HARD_MAX_OUTPUT_BYTES,
            actual: Some(limit),
        });
    }
    Ok(limit)
}

fn read_bounded_stream<R: Read>(
    mut reader: R,
    input_len: usize,
    max_output: usize,
    invalid_reason: &'static str,
) -> Result<Vec<u8>, NodeCoreError> {
    let mut out = Vec::new();
    let mut buf = [0u8; READ_CHUNK_BYTES];
    let ratio_limit = input_len.saturating_mul(MAX_COMPRESSION_RATIO);

    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => return Ok(out),
            Ok(n) => n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => {
                return Err(NodeCoreError::InvalidInput {
                    reason: invalid_reason,
                });
            }
        };

        let next_len = out.len().saturating_add(n);
        if next_len > max_output {
            return Err(NodeCoreError::InputTooLarge {
                limit: max_output,
                actual: Some(next_len),
            });
        }
        if next_len > COMPRESSION_RATIO_CHECK_FLOOR_BYTES && next_len > ratio_limit {
            return Err(NodeCoreError::InputTooLarge {
                limit: ratio_limit,
                actual: Some(next_len),
            });
        }

        out.extend_from_slice(&buf[..n]);
    }
}

fn read_one_byte<R: Read>(r: &mut R) -> io::Result<Option<u8>> {
    let mut b = [0u8; 1];
    loop {
        match r.read(&mut b) {
            Ok(0) => return Ok(None),
            Ok(_) => return Ok(Some(b[0])),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

fn read_bounded_gzip_header<R: Read>(r: &mut R) -> io::Result<bool> {
    let Some(first) = read_one_byte(r)? else {
        return Ok(false);
    };
    let mut hdr = [0u8; 10];
    hdr[0] = first;
    r.read_exact(&mut hdr[1..])?;
    if hdr[0] != 0x1f || hdr[1] != 0x8b || hdr[2] != 8 || (hdr[3] & 0xe0) != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid gzip header",
        ));
    }

    let flg = hdr[3];
    let mut header_crc = Crc32Hasher::new();
    header_crc.update(&hdr);
    let mut header_bytes: usize = 10;

    if (flg & 0x04) != 0 {
        let mut xlen_buf = [0u8; 2];
        r.read_exact(&mut xlen_buf)?;
        header_crc.update(&xlen_buf);
        let xlen = usize::from(u16::from_le_bytes(xlen_buf));
        header_bytes = header_bytes
            .checked_add(2 + xlen)
            .filter(|&n| n <= MAX_GZIP_HEADER_BYTES)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "gzip extra header exceeds limit",
                )
            })?;
        let mut extra = vec![0u8; xlen];
        r.read_exact(&mut extra)?;
        header_crc.update(&extra);
    }

    for flag_bit in [0x08u8, 0x10u8] {
        if (flg & flag_bit) != 0 {
            loop {
                header_bytes = header_bytes.saturating_add(1);
                if header_bytes > MAX_GZIP_HEADER_BYTES {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "gzip header metadata exceeds limit",
                    ));
                }
                let Some(byte) = read_one_byte(r)? else {
                    return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
                };
                header_crc.update(&[byte]);
                if byte == 0 {
                    break;
                }
            }
        }
    }

    if (flg & 0x02) != 0 {
        let mut fhcrc_buf = [0u8; 2];
        r.read_exact(&mut fhcrc_buf)?;
        let stored = u16::from_le_bytes(fhcrc_buf);
        let computed = (header_crc.finalize() & 0xffff) as u16;
        if stored != computed {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "corrupt gzip header CRC",
            ));
        }
    }

    Ok(true)
}

enum GzState<R: Read> {
    Header(BufReader<R>),
    Body(BufDeflateDecoder<BufReader<R>>, Crc32Hasher, u32),
    Eof,
    Poisoned,
}

/// Multi-member RFC 1952 gzip decoder that bounds header metadata (`FEXTRA`,
/// `FNAME`, `FCOMMENT`) to [`MAX_GZIP_HEADER_BYTES`] before reading payloads.
struct BoundedMultiGzDecoder<R: Read> {
    state: GzState<R>,
}

impl<R: Read> BoundedMultiGzDecoder<R> {
    fn new(inner: R) -> Self {
        Self {
            state: GzState::Header(BufReader::new(inner)),
        }
    }
}

impl<R: Read> Read for BoundedMultiGzDecoder<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            let state = std::mem::replace(&mut self.state, GzState::Poisoned);
            match state {
                GzState::Header(mut reader) => match read_bounded_gzip_header(&mut reader) {
                    Ok(true) => {
                        self.state =
                            GzState::Body(BufDeflateDecoder::new(reader), Crc32Hasher::new(), 0);
                    }
                    Ok(false) => {
                        self.state = GzState::Eof;
                        return Ok(0);
                    }
                    Err(err) => {
                        self.state = GzState::Eof;
                        return Err(err);
                    }
                },
                GzState::Body(mut decoder, mut crc, mut isize) => match decoder.read(buf) {
                    Ok(0) => {
                        let mut reader = decoder.into_inner();
                        let mut trailer = [0u8; 8];
                        if let Err(err) = reader.read_exact(&mut trailer) {
                            self.state = GzState::Eof;
                            return Err(err);
                        }
                        let expected_crc =
                            u32::from_le_bytes([trailer[0], trailer[1], trailer[2], trailer[3]]);
                        let expected_isize =
                            u32::from_le_bytes([trailer[4], trailer[5], trailer[6], trailer[7]]);
                        if crc.finalize() != expected_crc || isize != expected_isize {
                            self.state = GzState::Eof;
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "corrupt gzip trailer",
                            ));
                        }
                        self.state = GzState::Header(reader);
                    }
                    Ok(n) => {
                        crc.update(&buf[..n]);
                        isize = isize.wrapping_add(n as u32);
                        self.state = GzState::Body(decoder, crc, isize);
                        return Ok(n);
                    }
                    Err(err) => {
                        self.state = GzState::Eof;
                        return Err(err);
                    }
                },
                GzState::Eof => {
                    self.state = GzState::Eof;
                    return Ok(0);
                }
                GzState::Poisoned => {
                    return Err(io::Error::other("gzip decoder in invalid state"));
                }
            }
        }
    }
}

/// Compresses `input` in RFC 1952 gzip format.
///
/// `level` must be `None` (default level 6) or `Some(0..=9)`.
pub fn gzip(input: &[u8], level: Option<u32>) -> Result<Vec<u8>, NodeCoreError> {
    validate_input_len(input)?;
    let compression = parse_level(level)?;
    let mut encoder = GzEncoder::new(Vec::new(), compression);
    encoder
        .write_all(input)
        .map_err(|_| NodeCoreError::InvalidInput {
            reason: "gzip compression failed",
        })?;
    encoder.finish().map_err(|_| NodeCoreError::InvalidInput {
        reason: "gzip finalization failed",
    })
}

/// Decompresses RFC 1952 gzip `input` with bounded header metadata and bounded output.
///
/// Rejects inputs larger than [`MAX_INPUT_BYTES`], gzip headers larger than
/// [`MAX_GZIP_HEADER_BYTES`], decompressed outputs larger than
/// `max_output.unwrap_or(DEFAULT_MAX_OUTPUT_BYTES)` (capped at
/// [`HARD_MAX_OUTPUT_BYTES`]), and expansion ratios above
/// [`MAX_COMPRESSION_RATIO`] once output exceeds `1 MiB`.
pub fn gunzip(input: &[u8], max_output: Option<usize>) -> Result<Vec<u8>, NodeCoreError> {
    validate_input_len(input)?;
    let max_out = resolve_max_output(max_output)?;
    if input.is_empty() {
        return Err(NodeCoreError::InvalidInput {
            reason: "unexpected end of gzip input",
        });
    }
    read_bounded_stream(
        BoundedMultiGzDecoder::new(input),
        input.len(),
        max_out,
        "invalid or corrupt gzip stream",
    )
}

/// Compresses `input` in RFC 1950 zlib-wrapped deflate format.
///
/// `level` must be `None` (default level 6) or `Some(0..=9)`.
pub fn deflate(input: &[u8], level: Option<u32>) -> Result<Vec<u8>, NodeCoreError> {
    validate_input_len(input)?;
    let compression = parse_level(level)?;
    let mut encoder = ZlibEncoder::new(Vec::new(), compression);
    encoder
        .write_all(input)
        .map_err(|_| NodeCoreError::InvalidInput {
            reason: "zlib deflate compression failed",
        })?;
    encoder.finish().map_err(|_| NodeCoreError::InvalidInput {
        reason: "zlib deflate finalization failed",
    })
}

/// Decompresses RFC 1950 zlib-wrapped deflate `input` with bounded output.
pub fn inflate(input: &[u8], max_output: Option<usize>) -> Result<Vec<u8>, NodeCoreError> {
    validate_input_len(input)?;
    let max_out = resolve_max_output(max_output)?;
    if input.is_empty() {
        return Err(NodeCoreError::InvalidInput {
            reason: "unexpected end of zlib input",
        });
    }
    read_bounded_stream(
        ZlibDecoder::new(input),
        input.len(),
        max_out,
        "invalid or corrupt zlib stream",
    )
}

/// Compresses `input` in raw RFC 1951 deflate format (without zlib/gzip framing).
///
/// `level` must be `None` (default level 6) or `Some(0..=9)`.
pub fn deflate_raw(input: &[u8], level: Option<u32>) -> Result<Vec<u8>, NodeCoreError> {
    validate_input_len(input)?;
    let compression = parse_level(level)?;
    let mut encoder = DeflateEncoder::new(Vec::new(), compression);
    encoder
        .write_all(input)
        .map_err(|_| NodeCoreError::InvalidInput {
            reason: "raw deflate compression failed",
        })?;
    encoder.finish().map_err(|_| NodeCoreError::InvalidInput {
        reason: "raw deflate finalization failed",
    })
}

/// Decompresses raw RFC 1951 deflate `input` with bounded output.
pub fn inflate_raw(input: &[u8], max_output: Option<usize>) -> Result<Vec<u8>, NodeCoreError> {
    validate_input_len(input)?;
    let max_out = resolve_max_output(max_output)?;
    if input.is_empty() {
        return Err(NodeCoreError::InvalidInput {
            reason: "unexpected end of raw deflate input",
        });
    }
    read_bounded_stream(
        DeflateDecoder::new(input),
        input.len(),
        max_out,
        "invalid or corrupt raw deflate stream",
    )
}

/// Auto-detects gzip (`0x1f 0x8b` magic) vs zlib-wrapped deflate and decompresses `input`.
pub fn unzip(input: &[u8], max_output: Option<usize>) -> Result<Vec<u8>, NodeCoreError> {
    if input.len() >= 2 && input[0] == 0x1f && input[1] == 0x8b {
        gunzip(input, max_output)
    } else {
        inflate(input, max_output)
    }
}

/// Computes the IEEE 802.3 CRC-32 checksum of `input`, optionally seeded with `initial`.
#[must_use]
pub fn crc32(input: &[u8], initial: Option<u32>) -> u32 {
    let mut hasher = match initial {
        Some(init) => Crc32Hasher::new_with_initial(init),
        None => Crc32Hasher::new(),
    };
    hasher.update(input);
    hasher.finalize()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::NodeCoreErrorCode;

    #[test]
    fn round_trips_gzip_deflate_raw_and_unzip() {
        let payload = b"vaeljs node:zlib round-trip test payload 1234567890!".repeat(16);

        let gz = gzip(&payload, None).unwrap();
        assert_eq!(&gz[..2], &[0x1f, 0x8b]);
        assert_eq!(gunzip(&gz, None).unwrap(), payload);
        assert_eq!(unzip(&gz, None).unwrap(), payload);

        let zl = deflate(&payload, Some(9)).unwrap();
        assert_eq!(inflate(&zl, None).unwrap(), payload);
        assert_eq!(unzip(&zl, None).unwrap(), payload);

        let raw = deflate_raw(&payload, Some(1)).unwrap();
        assert_eq!(inflate_raw(&raw, None).unwrap(), payload);
    }

    #[test]
    fn round_trips_empty_payload() {
        let gz = gzip(b"", None).unwrap();
        assert_eq!(gunzip(&gz, None).unwrap(), b"");

        let zl = deflate(b"", None).unwrap();
        assert_eq!(inflate(&zl, None).unwrap(), b"");

        let raw = deflate_raw(b"", None).unwrap();
        assert_eq!(inflate_raw(&raw, None).unwrap(), b"");
    }

    #[test]
    fn rejects_invalid_levels() {
        for level in [Some(10), Some(u32::MAX)] {
            assert_eq!(
                gzip(b"abc", level).unwrap_err().code(),
                NodeCoreErrorCode::InvalidInput
            );
            assert_eq!(
                deflate(b"abc", level).unwrap_err().code(),
                NodeCoreErrorCode::InvalidInput
            );
            assert_eq!(
                deflate_raw(b"abc", level).unwrap_err().code(),
                NodeCoreErrorCode::InvalidInput
            );
        }
    }

    #[test]
    fn rejects_corrupt_and_empty_compressed_inputs() {
        assert_eq!(
            gunzip(b"", None).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
        assert_eq!(
            inflate(b"", None).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
        assert_eq!(
            inflate_raw(b"", None).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
        assert_eq!(
            gunzip(b"not-gzip", None).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
        assert_eq!(
            inflate(b"\x78\x9c\xff\xff\xff", None).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
        assert_eq!(
            inflate_raw(b"\xff\xff\xff", None).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
    }

    #[test]
    fn rejects_unterminated_oversized_gzip_fname_header() {
        let mut bad_gz = vec![0x1f, 0x8b, 0x08, 0x08, 0, 0, 0, 0, 0, 0xff];
        bad_gz.resize(MAX_GZIP_HEADER_BYTES + 128, b'A');
        assert_eq!(
            gunzip(&bad_gz, None).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
    }

    #[test]
    fn rejects_gzip_and_deflate_bombs_via_max_output_and_ratio() {
        let zeros = vec![0u8; 2 * 1024 * 1024];
        let gz_bomb = gzip(&zeros, Some(9)).unwrap();
        let zl_bomb = deflate(&zeros, Some(9)).unwrap();
        let raw_bomb = deflate_raw(&zeros, Some(9)).unwrap();

        assert_eq!(
            gunzip(&gz_bomb, Some(1024)).unwrap_err().code(),
            NodeCoreErrorCode::InputTooLarge
        );
        assert_eq!(
            inflate(&zl_bomb, Some(1024)).unwrap_err().code(),
            NodeCoreErrorCode::InputTooLarge
        );
        assert_eq!(
            inflate_raw(&raw_bomb, Some(1024)).unwrap_err().code(),
            NodeCoreErrorCode::InputTooLarge
        );
        assert_eq!(
            gunzip(&gz_bomb, Some(HARD_MAX_OUTPUT_BYTES + 1))
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::InputTooLarge
        );

        // Ratio guard (> 1 MiB output and > 1000x expansion) rejects 4 MiB of zeros.
        let big_zeros = vec![0u8; 4 * 1024 * 1024];
        let big_gz = gzip(&big_zeros, Some(9)).unwrap();
        if big_zeros.len() > big_gz.len() * MAX_COMPRESSION_RATIO {
            assert_eq!(
                gunzip(&big_gz, None).unwrap_err().code(),
                NodeCoreErrorCode::InputTooLarge
            );
        }
    }

    #[test]
    fn crc32_matches_ieee_kat_and_incremental_seed() {
        assert_eq!(crc32(b"123456789", None), 0xcbf4_3926);
        let first = crc32(b"1234", None);
        let combined = crc32(b"56789", Some(first));
        assert_eq!(combined, 0xcbf4_3926);
        assert_eq!(crc32(b"", None), 0);
    }
}
