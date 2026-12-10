//! Bounded compression, decompression, and CRC-32 backing `node:zlib`.
//!
//! Uses `flate2`, `crc32fast`, pure-Rust `brotli`, and `zstd` (`#![forbid(unsafe_code)]`)
//! with explicit input/output size limits, a compression-ratio bomb check, and
//! a bounded RFC 1952 gzip header parser so malformed or adversarial inputs
//! fail closed without unbounded allocations. One-shot helpers and
//! [`ZlibStream`] share those limits.

use std::collections::HashMap;
use std::error::Error as StdError;
use std::fmt;
use std::io::{self, BufReader, Cursor, Read, Write};

use brotli::{CompressorWriter, DecompressorWriter};
use crc32fast::Hasher as Crc32Hasher;
use flate2::Compression;
use flate2::bufread::DeflateDecoder as BufDeflateDecoder;
use flate2::read::{DeflateDecoder, ZlibDecoder};
use flate2::write::{
    DeflateDecoder as WriteDeflateDecoder, DeflateEncoder, GzDecoder, GzEncoder,
    ZlibDecoder as WriteZlibDecoder, ZlibEncoder,
};
use zstd::stream::write::{Decoder as ZstdDecoder, Encoder as ZstdEncoder};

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

/// Maximum concurrently open incremental zlib/Brotli streams per isolate.
pub const MAX_ZLIB_STREAMS: usize = 256;

/// Node `BROTLI_MIN_QUALITY`.
pub const BROTLI_MIN_QUALITY: u32 = 0;

/// Node `BROTLI_MAX_QUALITY`.
pub const BROTLI_MAX_QUALITY: u32 = 11;

/// Node `BROTLI_DEFAULT_QUALITY` (`11`).
pub const BROTLI_DEFAULT_QUALITY: u32 = 11;

/// Node `BROTLI_MIN_WINDOW_BITS`.
pub const BROTLI_MIN_WINDOW_BITS: u32 = 10;

/// Node `BROTLI_MAX_WINDOW_BITS`.
pub const BROTLI_MAX_WINDOW_BITS: u32 = 24;

/// Node `BROTLI_DEFAULT_WINDOW` (`22`).
pub const BROTLI_DEFAULT_WINDOW: u32 = 22;

const COMPRESSION_RATIO_CHECK_FLOOR_BYTES: usize = 1024 * 1024;
const READ_CHUNK_BYTES: usize = 8192;
const STREAM_FEED_SLICE_BYTES: usize = 64;
const STREAM_PROGRESS_FLUSH_BYTES: usize = 16 * 1024;
const BROTLI_IO_BUFFER_BYTES: usize = 4096;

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

fn parse_brotli_quality(quality: Option<u32>) -> Result<u32, NodeCoreError> {
    match quality {
        None => Ok(BROTLI_DEFAULT_QUALITY),
        Some(q) if (BROTLI_MIN_QUALITY..=BROTLI_MAX_QUALITY).contains(&q) => Ok(q),
        Some(_) => Err(NodeCoreError::InvalidInput {
            reason: "brotli quality must be in 0..=11",
        }),
    }
}

fn parse_brotli_lgwin(lgwin: Option<u32>) -> Result<u32, NodeCoreError> {
    match lgwin {
        None => Ok(BROTLI_DEFAULT_WINDOW),
        Some(bits) if (BROTLI_MIN_WINDOW_BITS..=BROTLI_MAX_WINDOW_BITS).contains(&bits) => Ok(bits),
        Some(_) => Err(NodeCoreError::InvalidInput {
            reason: "brotli window bits must be in 10..=24",
        }),
    }
}

/// Compresses `input` with Brotli.
///
/// `quality` defaults to [`BROTLI_DEFAULT_QUALITY`] and must be `0..=11`.
/// `lgwin` defaults to [`BROTLI_DEFAULT_WINDOW`] and must be `10..=24`.
pub fn brotli_compress(
    input: &[u8],
    quality: Option<u32>,
    lgwin: Option<u32>,
) -> Result<Vec<u8>, NodeCoreError> {
    validate_input_len(input)?;
    let quality = parse_brotli_quality(quality)?;
    let lgwin = parse_brotli_lgwin(lgwin)?;
    let mut encoder = CompressorWriter::new(Vec::new(), BROTLI_IO_BUFFER_BYTES, quality, lgwin);
    encoder
        .write_all(input)
        .map_err(|_| NodeCoreError::InvalidInput {
            reason: "brotli compression failed",
        })?;
    encoder.finish().map_err(|_| NodeCoreError::InvalidInput {
        reason: "brotli finalization failed",
    })
}

/// Decompresses Brotli `input` with the same output and compression-bomb limits as [`gunzip`].
pub fn brotli_decompress(
    input: &[u8],
    max_output: Option<usize>,
) -> Result<Vec<u8>, NodeCoreError> {
    validate_input_len(input)?;
    let max_out = resolve_max_output(max_output)?;
    if input.is_empty() {
        return Err(NodeCoreError::InvalidInput {
            reason: "unexpected end of brotli input",
        });
    }
    let mut decoder = DecompressorWriter::new(
        BoundedOut::new(input.len(), max_out),
        BROTLI_IO_BUFFER_BYTES,
    );
    for slice in input.chunks(STREAM_FEED_SLICE_BYTES) {
        decoder.write_all(slice).map_err(map_codec_error)?;
    }
    decoder.close().map_err(map_codec_error)?;
    let out = std::mem::take(&mut decoder.get_mut().buf);
    match decoder.into_inner() {
        Ok(_) => Ok(out),
        Err(_) => Err(NodeCoreError::InvalidInput {
            reason: "invalid or corrupt brotli stream",
        }),
    }
}

/// Node `ZSTD_CLEVEL_DEFAULT`.
pub const ZSTD_DEFAULT_LEVEL: i32 = 3;

/// Minimum accepted Zstd compression level passed through the host (`0` selects the default).
pub const ZSTD_MIN_LEVEL: i32 = 0;

/// Maximum accepted Zstd compression level.
pub const ZSTD_MAX_LEVEL: i32 = 22;

/// Default streaming window log (`ZSTD_WINDOWLOG_LIMIT_DEFAULT`).
pub const ZSTD_DEFAULT_WINDOW_LOG: u32 = 27;

/// Smallest `windowLogMax` zstd will accept.
const ZSTD_MIN_WINDOW_LOG: u32 = 10;

/// Largest window log this host will allocate (`2^27` = 128 MiB).
///
/// A caller log above this, or whose window exceeds `maxOutputLength`, is
/// rejected. The decoder is never configured with a larger log, so a frame
/// whose window exceeds the output cap fails closed before the window is
/// allocated.
const ZSTD_HOST_MAX_WINDOW_LOG: u32 = 27;

fn floor_log2_usize(n: usize) -> u32 {
    if n == 0 {
        return 0;
    }
    usize::BITS - 1 - n.leading_zeros()
}

/// Window log the decoder may allocate for `max_output`.
///
/// At least [`ZSTD_MIN_WINDOW_LOG`] when the output cap is below 1 KiB, and
/// never above [`ZSTD_HOST_MAX_WINDOW_LOG`] or `floor(log2(max_output))`.
fn max_log_for_output(max_output: usize) -> u32 {
    if max_output < 1024 {
        return ZSTD_MIN_WINDOW_LOG;
    }
    floor_log2_usize(max_output).clamp(ZSTD_MIN_WINDOW_LOG, ZSTD_HOST_MAX_WINDOW_LOG)
}

/// Resolves the decoder `windowLogMax` before any zstd window is allocated.
///
/// An explicit caller log whose window (`1 << log`) exceeds `max_output`, or
/// that exceeds [`ZSTD_HOST_MAX_WINDOW_LOG`], is rejected. Otherwise the
/// decoder is capped at `min(requested_or_default, max_log_for_output)`.
fn resolve_zstd_window_log(
    requested: Option<u32>,
    max_output: usize,
) -> Result<u32, NodeCoreError> {
    let cap = max_log_for_output(max_output);
    match requested {
        None => Ok(cap.min(ZSTD_DEFAULT_WINDOW_LOG)),
        Some(bits) if !(ZSTD_MIN_WINDOW_LOG..=31).contains(&bits) => {
            Err(NodeCoreError::InvalidInput {
                reason: "zstd windowLogMax must be in 10..=31",
            })
        }
        Some(bits) => {
            let window = 1u64.checked_shl(bits).unwrap_or(u64::MAX);
            let exceeds_output = window > u64::try_from(max_output).unwrap_or(u64::MAX);
            let exceeds_host = bits > ZSTD_HOST_MAX_WINDOW_LOG;
            if exceeds_output || exceeds_host {
                return Err(NodeCoreError::InputTooLarge {
                    limit: max_output,
                    actual: Some(usize::try_from(window).unwrap_or(usize::MAX)),
                });
            }
            Ok(bits.min(cap))
        }
    }
}

fn parse_zstd_level(level: Option<u32>) -> Result<i32, NodeCoreError> {
    match level {
        None => Ok(ZSTD_DEFAULT_LEVEL),
        Some(0) => Ok(ZSTD_DEFAULT_LEVEL),
        Some(raw) => {
            let signed = i32::try_from(raw).unwrap_or(i32::MAX);
            if (1..=ZSTD_MAX_LEVEL).contains(&signed) {
                Ok(signed)
            } else {
                Err(NodeCoreError::InvalidInput {
                    reason: "zstd compression level is out of range",
                })
            }
        }
    }
}

/// Compresses `input` with Zstandard.
///
/// `level` defaults to [`ZSTD_DEFAULT_LEVEL`]. Values outside
/// [`ZSTD_MIN_LEVEL`]`..=`[`ZSTD_MAX_LEVEL`] are rejected. Output is capped by
/// the same input limit as gzip.
pub fn zstd_compress(input: &[u8], level: Option<u32>) -> Result<Vec<u8>, NodeCoreError> {
    validate_input_len(input)?;
    let level = parse_zstd_level(level)?;
    zstd::stream::encode_all(input, level).map_err(map_codec_error)
}

/// Decompresses Zstandard `input` with the same output and compression-bomb limits as [`gunzip`].
///
/// `window_log_max` is `ZSTD_d_windowLogMax`. It is clamped to
/// `min(requested, floor(log2(max_output)))` and never above 27 before the
/// decoder is created. An explicit log whose window exceeds `max_output` is
/// rejected. A frame whose window exceeds that cap fails closed when the
/// header is read, before an unbounded window is allocated.
pub fn zstd_decompress(
    input: &[u8],
    max_output: Option<usize>,
    window_log_max: Option<u32>,
) -> Result<Vec<u8>, NodeCoreError> {
    validate_input_len(input)?;
    let max_out = resolve_max_output(max_output)?;
    if input.is_empty() {
        return Err(NodeCoreError::InvalidInput {
            reason: "unexpected end of zstd input",
        });
    }
    let window = resolve_zstd_window_log(window_log_max, max_out)?;
    let mut decoder =
        ZstdDecoder::new(BoundedOut::new(input.len(), max_out)).map_err(map_codec_error)?;
    // Set the cap before any write. zstd allocates the window when the frame
    // header is read, and refuses a frame whose log exceeds this value.
    decoder.window_log_max(window).map_err(map_codec_error)?;
    for slice in input.chunks(STREAM_FEED_SLICE_BYTES) {
        decoder.write_all(slice).map_err(map_codec_error)?;
    }
    let mut sink = decoder.finish().map_err(map_codec_error)?;
    Ok(sink.take_buf())
}

/// Codec selected by [`ZlibStream::new`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ZlibStreamKind {
    /// RFC 1952 gzip compress.
    Gzip,
    /// RFC 1952 gzip decompress.
    Gunzip,
    /// RFC 1950 zlib compress.
    Deflate,
    /// RFC 1950 zlib decompress.
    Inflate,
    /// Raw RFC 1951 deflate compress.
    DeflateRaw,
    /// Raw RFC 1951 deflate decompress.
    InflateRaw,
    /// Auto-detect gzip (`0x1f 0x8b`) versus zlib and decompress.
    Unzip,
    /// Brotli compress.
    BrotliCompress,
    /// Brotli decompress.
    BrotliDecompress,
    /// Zstandard compress.
    ZstdCompress,
    /// Zstandard decompress.
    ZstdDecompress,
}

impl ZlibStreamKind {
    /// Parses the host-op kind string used by both engines.
    pub fn parse(name: &str) -> Result<Self, NodeCoreError> {
        match name {
            "gzip" => Ok(Self::Gzip),
            "gunzip" => Ok(Self::Gunzip),
            "deflate" => Ok(Self::Deflate),
            "inflate" => Ok(Self::Inflate),
            "deflateRaw" => Ok(Self::DeflateRaw),
            "inflateRaw" => Ok(Self::InflateRaw),
            "unzip" => Ok(Self::Unzip),
            "brotliCompress" => Ok(Self::BrotliCompress),
            "brotliDecompress" => Ok(Self::BrotliDecompress),
            "zstdCompress" => Ok(Self::ZstdCompress),
            "zstdDecompress" => Ok(Self::ZstdDecompress),
            _ => Err(NodeCoreError::InvalidInput {
                reason: "unknown zlib stream kind",
            }),
        }
    }

    fn is_encoder(self) -> bool {
        matches!(
            self,
            Self::Gzip
                | Self::Deflate
                | Self::DeflateRaw
                | Self::BrotliCompress
                | Self::ZstdCompress
        )
    }
}

/// Options for [`ZlibStream::new`].
///
/// Absent compression fields use the one-shot defaults (deflate level 6, Brotli
/// quality [`BROTLI_DEFAULT_QUALITY`], window [`BROTLI_DEFAULT_WINDOW`]).
/// Absent `max_output` uses [`DEFAULT_MAX_OUTPUT_BYTES`].
#[derive(Clone, Copy, Debug, Default)]
pub struct ZlibStreamOptions {
    /// Deflate/gzip/raw level, `None` or `Some(0..=9)`.
    pub level: Option<u32>,
    /// Brotli quality, `None` or `Some(0..=11)`.
    pub quality: Option<u32>,
    /// Brotli `lgwin`, `None` or `Some(10..=24)`. Also the Zstd `windowLogMax`
    /// for [`ZlibStreamKind::ZstdDecompress`].
    pub lgwin: Option<u32>,
    /// Cumulative output ceiling. Values above [`HARD_MAX_OUTPUT_BYTES`] are rejected.
    pub max_output: Option<usize>,
}

/// Incremental gzip, deflate, raw deflate, unzip, or Brotli codec.
///
/// Each [`push_chunk`](Self::push_chunk) feeds the live encoder or decoder and
/// returns bytes emitted so far. Cumulative input is capped at [`MAX_INPUT_BYTES`].
/// Cumulative output is capped at `max_output` (default [`DEFAULT_MAX_OUTPUT_BYTES`],
/// hard max [`HARD_MAX_OUTPUT_BYTES`]). Once output exceeds `1 MiB`, expansion above
/// [`MAX_COMPRESSION_RATIO`] times the input consumed so far fails closed.
/// Gzip members are header-capped at [`MAX_GZIP_HEADER_BYTES`] before they reach
/// `flate2`.
pub struct ZlibStream {
    kind: ZlibStreamKind,
    engine: Engine,
    total_in: usize,
    since_emit: usize,
    poisoned: bool,
    max_output: usize,
}

enum Engine {
    Gzip(Box<GzEncoder<BoundedOut>>),
    Gunzip(Box<GunzipStream>),
    Deflate(Box<ZlibEncoder<BoundedOut>>),
    Inflate(Box<WriteZlibDecoder<BoundedOut>>),
    DeflateRaw(Box<DeflateEncoder<BoundedOut>>),
    InflateRaw(Box<WriteDeflateDecoder<BoundedOut>>),
    Unzip(Box<UnzipStream>),
    BrotliCompress(Box<CompressorWriter<BoundedOut>>),
    BrotliDecompress(Box<DecompressorWriter<BoundedOut>>),
    ZstdCompress(Box<ZstdEncoder<'static, BoundedOut>>),
    ZstdDecompress(Box<ZstdDecoder<'static, BoundedOut>>),
}

struct GunzipStream {
    phase: GunzipPhase,
    decoder: Option<GzDecoder<BoundedOut>>,
    sink: Option<BoundedOut>,
    saw_member: bool,
}

enum GunzipPhase {
    Header { buf: Vec<u8> },
    Body,
}

struct UnzipStream {
    state: UnzipState,
}

enum UnzipState {
    Sniff(Vec<u8>),
    Gzip(Box<GunzipStream>),
    Inflate(Box<WriteZlibDecoder<BoundedOut>>),
}

#[derive(Debug)]
struct LimitHit {
    limit: usize,
    actual: usize,
}

impl fmt::Display for LimitHit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("zlib output limit")
    }
}

impl StdError for LimitHit {}

struct BoundedOut {
    buf: Vec<u8>,
    emitted: usize,
    total_in: usize,
    max_output: usize,
    limit: Option<(usize, usize)>,
}

impl BoundedOut {
    fn new(total_in: usize, max_output: usize) -> Self {
        Self {
            buf: Vec::new(),
            emitted: 0,
            total_in,
            max_output,
            limit: None,
        }
    }

    fn take_buf(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.buf)
    }

    fn limit_error(&self) -> Option<NodeCoreError> {
        self.limit
            .map(|(limit, actual)| NodeCoreError::InputTooLarge {
                limit,
                actual: Some(actual),
            })
    }
}

impl Write for BoundedOut {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.is_empty() {
            return Ok(0);
        }
        let next = self.emitted.saturating_add(data.len());
        if next > self.max_output {
            self.limit = Some((self.max_output, next));
            return Err(limit_io_error(self.max_output, next));
        }
        let ratio_limit = self.total_in.saturating_mul(MAX_COMPRESSION_RATIO);
        if next > COMPRESSION_RATIO_CHECK_FLOOR_BYTES && next > ratio_limit {
            self.limit = Some((ratio_limit, next));
            return Err(limit_io_error(ratio_limit, next));
        }
        self.buf.extend_from_slice(data);
        self.emitted = next;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn limit_io_error(limit: usize, actual: usize) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, LimitHit { limit, actual })
}

fn map_codec_error(err: io::Error) -> NodeCoreError {
    if let Some(hit) = err
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<LimitHit>())
    {
        return NodeCoreError::InputTooLarge {
            limit: hit.limit,
            actual: Some(hit.actual),
        };
    }
    let mut current = err.source();
    while let Some(inner) = current {
        if let Some(hit) = inner.downcast_ref::<LimitHit>() {
            return NodeCoreError::InputTooLarge {
                limit: hit.limit,
                actual: Some(hit.actual),
            };
        }
        current = inner.source();
    }
    NodeCoreError::InvalidInput {
        reason: "invalid or corrupt compressed stream",
    }
}

fn gzip_header_len(buf: &[u8]) -> Result<Option<usize>, NodeCoreError> {
    if buf.len() >= 2 && (buf[0] != 0x1f || buf[1] != 0x8b) {
        return Err(NodeCoreError::InvalidInput {
            reason: "invalid or corrupt gzip stream",
        });
    }
    if buf.is_empty() {
        return Ok(None);
    }
    let mut cursor = Cursor::new(buf);
    match read_bounded_gzip_header(&mut cursor) {
        Ok(true) => Ok(Some(cursor.position() as usize)),
        Ok(false) => Ok(None),
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => {
            if buf.len() >= MAX_GZIP_HEADER_BYTES {
                Err(NodeCoreError::InvalidInput {
                    reason: "gzip header exceeds limit",
                })
            } else {
                Ok(None)
            }
        }
        Err(err) if err.to_string().contains("exceeds limit") => Err(NodeCoreError::InvalidInput {
            reason: "gzip header exceeds limit",
        }),
        Err(_) => Err(NodeCoreError::InvalidInput {
            reason: "invalid or corrupt gzip stream",
        }),
    }
}

impl GunzipStream {
    fn new(max_output: usize) -> Self {
        Self {
            phase: GunzipPhase::Header { buf: Vec::new() },
            decoder: None,
            sink: Some(BoundedOut::new(0, max_output)),
            saw_member: false,
        }
    }

    fn push(&mut self, data: &[u8], total_in: usize) -> Result<Vec<u8>, NodeCoreError> {
        let mut rest = data;
        let mut out = Vec::new();
        while !rest.is_empty() {
            match &mut self.phase {
                GunzipPhase::Header { buf } => {
                    let room = MAX_GZIP_HEADER_BYTES.saturating_sub(buf.len());
                    if room == 0 {
                        return Err(NodeCoreError::InvalidInput {
                            reason: "gzip header exceeds limit",
                        });
                    }
                    let take = room.min(rest.len());
                    buf.extend_from_slice(&rest[..take]);
                    rest = &rest[take..];
                    match gzip_header_len(buf)? {
                        None => {
                            if !rest.is_empty() || buf.len() >= MAX_GZIP_HEADER_BYTES {
                                return Err(NodeCoreError::InvalidInput {
                                    reason: "gzip header exceeds limit",
                                });
                            }
                            return Ok(out);
                        }
                        Some(_) => {
                            let buffered = std::mem::take(buf);
                            self.start_body(total_in)?;
                            let consumed = self.feed_body(&buffered, total_in, &mut out)?;
                            if consumed < buffered.len() {
                                self.rotate_member()?;
                                let mut pending = buffered[consumed..].to_vec();
                                pending.extend_from_slice(rest);
                                return self.push_owned(pending, total_in, out);
                            }
                        }
                    }
                }
                GunzipPhase::Body => {
                    let consumed = self.feed_body(rest, total_in, &mut out)?;
                    if consumed < rest.len() {
                        let pending = rest[consumed..].to_vec();
                        self.rotate_member()?;
                        return self.push_owned(pending, total_in, out);
                    }
                    break;
                }
            }
        }
        Ok(out)
    }

    fn push_owned(
        &mut self,
        data: Vec<u8>,
        total_in: usize,
        mut out: Vec<u8>,
    ) -> Result<Vec<u8>, NodeCoreError> {
        if data.is_empty() {
            return Ok(out);
        }
        out.extend(self.push(&data, total_in)?);
        Ok(out)
    }

    fn start_body(&mut self, total_in: usize) -> Result<(), NodeCoreError> {
        let mut sink = self.sink.take().ok_or(NodeCoreError::InvalidInput {
            reason: "gzip decoder in invalid state",
        })?;
        sink.total_in = total_in;
        self.decoder = Some(GzDecoder::new(sink));
        self.phase = GunzipPhase::Body;
        Ok(())
    }

    fn feed_body(
        &mut self,
        data: &[u8],
        total_in: usize,
        out: &mut Vec<u8>,
    ) -> Result<usize, NodeCoreError> {
        let decoder = self.decoder.as_mut().ok_or(NodeCoreError::InvalidInput {
            reason: "gzip decoder in invalid state",
        })?;
        decoder.get_mut().total_in = total_in;
        let mut offset = 0;
        while offset < data.len() {
            let end = (offset + STREAM_FEED_SLICE_BYTES).min(data.len());
            let n = match decoder.write(&data[offset..end]) {
                Ok(n) => n,
                Err(err) => {
                    if let Some(limit) = decoder.get_mut().limit_error() {
                        return Err(limit);
                    }
                    return Err(map_codec_error(err));
                }
            };
            out.extend(decoder.get_mut().take_buf());
            if n == 0 {
                return Ok(offset);
            }
            offset += n;
            if offset < end {
                // Short write that still made progress: keep feeding the remainder
                // of this slice before treating a later `Ok(0)` as member end.
                continue;
            }
        }
        Ok(offset)
    }

    fn rotate_member(&mut self) -> Result<(), NodeCoreError> {
        let decoder = self.decoder.take().ok_or(NodeCoreError::InvalidInput {
            reason: "gzip decoder in invalid state",
        })?;
        let sink = decoder.finish().map_err(map_codec_error)?;
        self.sink = Some(sink);
        self.phase = GunzipPhase::Header { buf: Vec::new() };
        self.saw_member = true;
        Ok(())
    }

    fn flush_pending(&mut self, total_in: usize, out: &mut Vec<u8>) -> Result<(), NodeCoreError> {
        if let Some(decoder) = self.decoder.as_mut() {
            out.extend(flush_writer(decoder, total_in)?);
        }
        Ok(())
    }

    fn finish(mut self) -> Result<Vec<u8>, NodeCoreError> {
        let mut out = Vec::new();
        match self.phase {
            GunzipPhase::Header { buf } if !buf.is_empty() => {
                return Err(NodeCoreError::InvalidInput {
                    reason: "unexpected end of gzip input",
                });
            }
            GunzipPhase::Header { .. } if !self.saw_member => {
                return Err(NodeCoreError::InvalidInput {
                    reason: "unexpected end of gzip input",
                });
            }
            GunzipPhase::Header { .. } => {
                if let Some(sink) = self.sink.as_mut() {
                    out.extend(sink.take_buf());
                }
            }
            GunzipPhase::Body => {
                let decoder = self.decoder.take().ok_or(NodeCoreError::InvalidInput {
                    reason: "gzip decoder in invalid state",
                })?;
                let mut sink = decoder.finish().map_err(map_codec_error)?;
                out.extend(sink.take_buf());
            }
        }
        Ok(out)
    }
}

impl UnzipStream {
    fn new(max_output: usize) -> Self {
        let _ = max_output;
        Self {
            state: UnzipState::Sniff(Vec::new()),
        }
    }

    fn push(
        &mut self,
        data: &[u8],
        total_in: usize,
        max_output: usize,
    ) -> Result<Vec<u8>, NodeCoreError> {
        match &mut self.state {
            UnzipState::Sniff(buf) => {
                let need = 2usize.saturating_sub(buf.len());
                let take = need.min(data.len());
                buf.extend_from_slice(&data[..take]);
                if buf.len() < 2 {
                    return Ok(Vec::new());
                }
                let sniffed = std::mem::take(buf);
                let rest = &data[take..];
                if sniffed[0] == 0x1f && sniffed[1] == 0x8b {
                    let mut gunzip = GunzipStream::new(max_output);
                    let mut pending = sniffed;
                    pending.extend_from_slice(rest);
                    let out = gunzip.push(&pending, total_in)?;
                    self.state = UnzipState::Gzip(Box::new(gunzip));
                    Ok(out)
                } else {
                    let mut decoder = WriteZlibDecoder::new(BoundedOut::new(total_in, max_output));
                    let mut pending = sniffed;
                    pending.extend_from_slice(rest);
                    let out = feed_slices(&mut decoder, &pending, total_in)?;
                    self.state = UnzipState::Inflate(Box::new(decoder));
                    Ok(out)
                }
            }
            UnzipState::Gzip(gunzip) => gunzip.push(data, total_in),
            UnzipState::Inflate(decoder) => feed_slices(decoder.as_mut(), data, total_in),
        }
    }

    fn flush(&mut self, total_in: usize) -> Result<Vec<u8>, NodeCoreError> {
        match &mut self.state {
            UnzipState::Sniff(_) => Ok(Vec::new()),
            UnzipState::Gzip(gunzip) => {
                let mut out = Vec::new();
                gunzip.flush_pending(total_in, &mut out)?;
                Ok(out)
            }
            UnzipState::Inflate(decoder) => flush_writer(decoder.as_mut(), total_in),
        }
    }

    fn finish(self) -> Result<Vec<u8>, NodeCoreError> {
        match self.state {
            UnzipState::Sniff(buf) if buf.is_empty() => Err(NodeCoreError::InvalidInput {
                reason: "unexpected end of zlib input",
            }),
            UnzipState::Sniff(_) => Err(NodeCoreError::InvalidInput {
                reason: "unexpected end of zlib input",
            }),
            UnzipState::Gzip(gunzip) => gunzip.finish(),
            UnzipState::Inflate(decoder) => finish_decoder(*decoder),
        }
    }
}

/// Sync-flushes `writer`, applying the same output and ratio caps as [`feed_slices`].
fn flush_writer<W: Write + HasBoundedOut>(
    writer: &mut W,
    total_in: usize,
) -> Result<Vec<u8>, NodeCoreError> {
    writer.bounded_mut().total_in = total_in;
    let flushed = writer.flush();
    if let Some(limit) = writer.bounded_mut().limit_error() {
        return Err(limit);
    }
    flushed.map_err(map_codec_error)?;
    Ok(writer.bounded_mut().take_buf())
}

fn feed_slices<W: Write + HasBoundedOut>(
    writer: &mut W,
    data: &[u8],
    total_in: usize,
) -> Result<Vec<u8>, NodeCoreError> {
    writer.bounded_mut().total_in = total_in;
    let mut out = Vec::new();
    for slice in data.chunks(STREAM_FEED_SLICE_BYTES) {
        if let Err(err) = writer.write_all(slice) {
            if let Some(limit) = writer.bounded_mut().limit_error() {
                return Err(limit);
            }
            return Err(map_codec_error(err));
        }
        out.extend(writer.bounded_mut().take_buf());
    }
    Ok(out)
}

fn finish_decoder<W: Write + FinishToBounded>(decoder: W) -> Result<Vec<u8>, NodeCoreError> {
    let mut sink = decoder.finish_bounded().map_err(map_codec_error)?;
    Ok(sink.take_buf())
}

trait HasBoundedOut {
    fn bounded_mut(&mut self) -> &mut BoundedOut;
}

impl HasBoundedOut for GzEncoder<BoundedOut> {
    fn bounded_mut(&mut self) -> &mut BoundedOut {
        self.get_mut()
    }
}

impl HasBoundedOut for GzDecoder<BoundedOut> {
    fn bounded_mut(&mut self) -> &mut BoundedOut {
        self.get_mut()
    }
}

impl HasBoundedOut for ZlibEncoder<BoundedOut> {
    fn bounded_mut(&mut self) -> &mut BoundedOut {
        self.get_mut()
    }
}

impl HasBoundedOut for DeflateEncoder<BoundedOut> {
    fn bounded_mut(&mut self) -> &mut BoundedOut {
        self.get_mut()
    }
}

impl HasBoundedOut for WriteZlibDecoder<BoundedOut> {
    fn bounded_mut(&mut self) -> &mut BoundedOut {
        self.get_mut()
    }
}

impl HasBoundedOut for WriteDeflateDecoder<BoundedOut> {
    fn bounded_mut(&mut self) -> &mut BoundedOut {
        self.get_mut()
    }
}

impl HasBoundedOut for CompressorWriter<BoundedOut> {
    fn bounded_mut(&mut self) -> &mut BoundedOut {
        self.get_mut()
    }
}

impl HasBoundedOut for DecompressorWriter<BoundedOut> {
    fn bounded_mut(&mut self) -> &mut BoundedOut {
        self.get_mut()
    }
}

impl HasBoundedOut for ZstdEncoder<'static, BoundedOut> {
    fn bounded_mut(&mut self) -> &mut BoundedOut {
        self.get_mut()
    }
}

impl HasBoundedOut for ZstdDecoder<'static, BoundedOut> {
    fn bounded_mut(&mut self) -> &mut BoundedOut {
        self.get_mut()
    }
}

trait FinishToBounded {
    fn finish_bounded(self) -> io::Result<BoundedOut>;
}

impl FinishToBounded for WriteZlibDecoder<BoundedOut> {
    fn finish_bounded(self) -> io::Result<BoundedOut> {
        self.finish()
    }
}

impl FinishToBounded for WriteDeflateDecoder<BoundedOut> {
    fn finish_bounded(self) -> io::Result<BoundedOut> {
        self.finish()
    }
}

impl FinishToBounded for GzEncoder<BoundedOut> {
    fn finish_bounded(self) -> io::Result<BoundedOut> {
        self.finish()
    }
}

impl FinishToBounded for ZlibEncoder<BoundedOut> {
    fn finish_bounded(self) -> io::Result<BoundedOut> {
        self.finish()
    }
}

impl FinishToBounded for DeflateEncoder<BoundedOut> {
    fn finish_bounded(self) -> io::Result<BoundedOut> {
        self.finish()
    }
}

impl ZlibStream {
    /// Creates a stream for `kind`.
    pub fn new(kind: ZlibStreamKind, opts: ZlibStreamOptions) -> Result<Self, NodeCoreError> {
        let max_output = resolve_max_output(opts.max_output)?;
        let level = if matches!(
            kind,
            ZlibStreamKind::Gzip | ZlibStreamKind::Deflate | ZlibStreamKind::DeflateRaw
        ) {
            Some(parse_level(opts.level)?)
        } else {
            None
        };
        let quality = if kind == ZlibStreamKind::BrotliCompress {
            Some(parse_brotli_quality(opts.quality)?)
        } else {
            None
        };
        let lgwin = if kind == ZlibStreamKind::BrotliCompress {
            Some(parse_brotli_lgwin(opts.lgwin)?)
        } else {
            None
        };
        let sink = BoundedOut::new(0, max_output);
        let engine = match kind {
            ZlibStreamKind::Gzip => {
                Engine::Gzip(Box::new(GzEncoder::new(sink, level.expect("level"))))
            }
            ZlibStreamKind::Gunzip => Engine::Gunzip(Box::new(GunzipStream::new(max_output))),
            ZlibStreamKind::Deflate => {
                Engine::Deflate(Box::new(ZlibEncoder::new(sink, level.expect("level"))))
            }
            ZlibStreamKind::Inflate => Engine::Inflate(Box::new(WriteZlibDecoder::new(sink))),
            ZlibStreamKind::DeflateRaw => {
                Engine::DeflateRaw(Box::new(DeflateEncoder::new(sink, level.expect("level"))))
            }
            ZlibStreamKind::InflateRaw => {
                Engine::InflateRaw(Box::new(WriteDeflateDecoder::new(sink)))
            }
            ZlibStreamKind::Unzip => Engine::Unzip(Box::new(UnzipStream::new(max_output))),
            ZlibStreamKind::BrotliCompress => {
                Engine::BrotliCompress(Box::new(CompressorWriter::new(
                    sink,
                    BROTLI_IO_BUFFER_BYTES,
                    quality.expect("quality"),
                    lgwin.expect("lgwin"),
                )))
            }
            ZlibStreamKind::BrotliDecompress => Engine::BrotliDecompress(Box::new(
                DecompressorWriter::new(sink, BROTLI_IO_BUFFER_BYTES),
            )),
            ZlibStreamKind::ZstdCompress => {
                let level = parse_zstd_level(opts.level)?;
                Engine::ZstdCompress(Box::new(
                    ZstdEncoder::new(sink, level).map_err(map_codec_error)?,
                ))
            }
            ZlibStreamKind::ZstdDecompress => {
                let window = resolve_zstd_window_log(opts.lgwin, max_output)?;
                let mut decoder = ZstdDecoder::new(sink).map_err(map_codec_error)?;
                decoder.window_log_max(window).map_err(map_codec_error)?;
                Engine::ZstdDecompress(Box::new(decoder))
            }
        };
        Ok(Self {
            kind,
            engine,
            total_in: 0,
            since_emit: 0,
            poisoned: false,
            max_output,
        })
    }

    /// Feeds `chunk` and returns bytes emitted by this call.
    pub fn push_chunk(&mut self, chunk: &[u8]) -> Result<Vec<u8>, NodeCoreError> {
        if self.poisoned {
            return Err(NodeCoreError::InvalidInput {
                reason: "zlib stream already failed",
            });
        }
        if chunk.is_empty() {
            return Ok(Vec::new());
        }
        let next_in = self.total_in.saturating_add(chunk.len());
        if next_in > MAX_INPUT_BYTES {
            self.poisoned = true;
            return Err(NodeCoreError::InputTooLarge {
                limit: MAX_INPUT_BYTES,
                actual: Some(next_in),
            });
        }
        let result = self.push_accounted(chunk);
        if result.is_err() {
            self.poisoned = true;
        }
        result
    }

    fn push_accounted(&mut self, chunk: &[u8]) -> Result<Vec<u8>, NodeCoreError> {
        if self.kind.is_encoder() {
            self.total_in = self.total_in.saturating_add(chunk.len());
            self.since_emit = self.since_emit.saturating_add(chunk.len());
            let mut out = self.feed_encoder(chunk)?;
            if out.is_empty() && self.since_emit >= STREAM_PROGRESS_FLUSH_BYTES {
                out.extend(self.flush_encoder()?);
            }
            if !out.is_empty() {
                self.since_emit = 0;
            }
            return Ok(out);
        }
        self.feed_decoder(chunk)
    }

    fn feed_encoder(&mut self, chunk: &[u8]) -> Result<Vec<u8>, NodeCoreError> {
        let total_in = self.total_in;
        match &mut self.engine {
            Engine::Gzip(enc) => feed_slices(enc.as_mut(), chunk, total_in),
            Engine::Deflate(enc) => feed_slices(enc.as_mut(), chunk, total_in),
            Engine::DeflateRaw(enc) => feed_slices(enc.as_mut(), chunk, total_in),
            Engine::BrotliCompress(enc) => feed_slices(enc.as_mut(), chunk, total_in),
            Engine::ZstdCompress(enc) => feed_slices(enc.as_mut(), chunk, total_in),
            _ => Err(NodeCoreError::InvalidInput {
                reason: "zlib stream in invalid state",
            }),
        }
    }

    fn flush_encoder(&mut self) -> Result<Vec<u8>, NodeCoreError> {
        let total_in = self.total_in;
        match &mut self.engine {
            Engine::Gzip(enc) => flush_writer(enc.as_mut(), total_in),
            Engine::Deflate(enc) => flush_writer(enc.as_mut(), total_in),
            Engine::DeflateRaw(enc) => flush_writer(enc.as_mut(), total_in),
            Engine::BrotliCompress(enc) => flush_writer(enc.as_mut(), total_in),
            Engine::ZstdCompress(enc) => flush_writer(enc.as_mut(), total_in),
            _ => Ok(Vec::new()),
        }
    }

    fn feed_decoder(&mut self, chunk: &[u8]) -> Result<Vec<u8>, NodeCoreError> {
        let mut out = Vec::new();
        for slice in chunk.chunks(STREAM_FEED_SLICE_BYTES) {
            self.total_in = self.total_in.saturating_add(slice.len());
            let piece = match &mut self.engine {
                Engine::Gunzip(dec) => dec.push(slice, self.total_in)?,
                Engine::Inflate(dec) => feed_slices(dec.as_mut(), slice, self.total_in)?,
                Engine::InflateRaw(dec) => feed_slices(dec.as_mut(), slice, self.total_in)?,
                Engine::Unzip(dec) => dec.push(slice, self.total_in, self.max_output)?,
                Engine::BrotliDecompress(dec) => feed_slices(dec.as_mut(), slice, self.total_in)?,
                Engine::ZstdDecompress(dec) => feed_slices(dec.as_mut(), slice, self.total_in)?,
                _ => {
                    return Err(NodeCoreError::InvalidInput {
                        reason: "zlib stream in invalid state",
                    });
                }
            };
            out.extend(piece);
        }
        Ok(out)
    }

    /// Emits a sync flush (`Z_SYNC_FLUSH` / Brotli flush) from an encoder.
    ///
    /// Decompressors flush only already-decoded pending bytes.
    pub fn flush_sync(&mut self) -> Result<Vec<u8>, NodeCoreError> {
        if self.poisoned {
            return Err(NodeCoreError::InvalidInput {
                reason: "zlib stream already failed",
            });
        }
        let result = self.flush_inner();
        if result.is_err() {
            self.poisoned = true;
        } else if result.as_ref().is_ok_and(|buf| !buf.is_empty()) {
            self.since_emit = 0;
        }
        result
    }

    fn flush_inner(&mut self) -> Result<Vec<u8>, NodeCoreError> {
        let total_in = self.total_in;
        if self.kind.is_encoder() {
            return self.flush_encoder();
        }
        match &mut self.engine {
            Engine::Gunzip(dec) => {
                let mut out = Vec::new();
                dec.flush_pending(total_in, &mut out)?;
                Ok(out)
            }
            Engine::Inflate(dec) => flush_writer(dec.as_mut(), total_in),
            Engine::InflateRaw(dec) => flush_writer(dec.as_mut(), total_in),
            Engine::Unzip(dec) => dec.flush(total_in),
            Engine::BrotliDecompress(dec) => flush_writer(dec.as_mut(), total_in),
            Engine::ZstdDecompress(dec) => flush_writer(dec.as_mut(), total_in),
            _ => Ok(Vec::new()),
        }
    }

    /// Finalizes trailers and checksums, returning the tail bytes.
    pub fn finish(self) -> Result<Vec<u8>, NodeCoreError> {
        if self.poisoned {
            return Err(NodeCoreError::InvalidInput {
                reason: "zlib stream already failed",
            });
        }
        match self.engine {
            Engine::Gzip(enc) => finish_encoder(*enc),
            Engine::Deflate(enc) => finish_encoder(*enc),
            Engine::DeflateRaw(enc) => finish_encoder(*enc),
            Engine::BrotliCompress(enc) => {
                let mut sink = enc.finish().map_err(map_codec_error)?;
                Ok(sink.take_buf())
            }
            Engine::ZstdCompress(enc) => {
                let mut sink = enc.finish().map_err(map_codec_error)?;
                Ok(sink.take_buf())
            }
            Engine::Gunzip(dec) => dec.finish(),
            Engine::Inflate(dec) => finish_decoder(*dec),
            Engine::InflateRaw(dec) => finish_decoder(*dec),
            Engine::Unzip(dec) => dec.finish(),
            Engine::BrotliDecompress(mut dec) => {
                dec.close().map_err(map_codec_error)?;
                let out = dec.get_mut().take_buf();
                match dec.into_inner() {
                    Ok(_) => Ok(out),
                    Err(_) => Err(NodeCoreError::InvalidInput {
                        reason: "unexpected end of brotli input",
                    }),
                }
            }
            Engine::ZstdDecompress(dec) => {
                let mut sink = dec.finish().map_err(map_codec_error)?;
                Ok(sink.take_buf())
            }
        }
    }
}

fn finish_encoder<W>(encoder: W) -> Result<Vec<u8>, NodeCoreError>
where
    W: FinishToBounded,
{
    let mut sink = encoder.finish_bounded().map_err(map_codec_error)?;
    Ok(sink.take_buf())
}

/// Per-isolate table of open [`ZlibStream`] handles.
///
/// Capped at [`MAX_ZLIB_STREAMS`]. Dropping the table drops every remaining
/// stream so an isolate teardown cannot leak compressor state.
pub struct ZlibStreamTable {
    entries: HashMap<u32, ZlibStream>,
    next_id: u32,
}

impl Default for ZlibStreamTable {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            next_id: 1,
        }
    }
}

impl Drop for ZlibStreamTable {
    fn drop(&mut self) {
        self.entries.clear();
    }
}

impl ZlibStreamTable {
    /// Number of currently open streams.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no streams are open.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Inserts a new stream and returns its id.
    pub fn create(
        &mut self,
        kind: ZlibStreamKind,
        opts: ZlibStreamOptions,
    ) -> Result<u32, NodeCoreError> {
        if self.entries.len() >= MAX_ZLIB_STREAMS {
            return Err(NodeCoreError::InvalidInput {
                reason: "too many open zlib streams",
            });
        }
        let stream = ZlibStream::new(kind, opts)?;
        let id = self.allocate_id()?;
        self.entries.insert(id, stream);
        Ok(id)
    }

    fn allocate_id(&mut self) -> Result<u32, NodeCoreError> {
        let start = self.next_id;
        loop {
            let candidate = self.next_id;
            self.next_id = self.next_id.wrapping_add(1);
            if self.next_id == 0 {
                self.next_id = 1;
            }
            if candidate != 0 && !self.entries.contains_key(&candidate) {
                return Ok(candidate);
            }
            if self.next_id == start {
                return Err(NodeCoreError::InvalidInput {
                    reason: "too many open zlib streams",
                });
            }
        }
    }

    /// Feeds `chunk` to `id` and returns emitted bytes.
    pub fn write(&mut self, id: u32, chunk: &[u8]) -> Result<Vec<u8>, NodeCoreError> {
        let result = {
            let stream = self
                .entries
                .get_mut(&id)
                .ok_or(NodeCoreError::InvalidInput {
                    reason: "zlib stream is closed",
                })?;
            stream.push_chunk(chunk)
        };
        if result.is_err() {
            self.entries.remove(&id);
        }
        result
    }

    /// Sync-flushes `id`.
    ///
    /// Encoder and decoder flushes go through `BoundedOut`, so the same
    /// incremental output ceiling and compression-ratio cap as [`Self::write`]
    /// apply. A failed flush removes the handle; the caller must not reuse `id`.
    pub fn flush(&mut self, id: u32) -> Result<Vec<u8>, NodeCoreError> {
        let result = {
            let stream = self
                .entries
                .get_mut(&id)
                .ok_or(NodeCoreError::InvalidInput {
                    reason: "zlib stream is closed",
                })?;
            stream.flush_sync()
        };
        if result.is_err() {
            self.entries.remove(&id);
        }
        result
    }

    /// Finishes and removes `id`.
    pub fn finish(&mut self, id: u32) -> Result<Vec<u8>, NodeCoreError> {
        let stream = self
            .entries
            .remove(&id)
            .ok_or(NodeCoreError::InvalidInput {
                reason: "zlib stream is closed",
            })?;
        stream.finish()
    }

    /// Removes `id` if it is still open. Already-closed ids are ignored.
    pub fn destroy(&mut self, id: u32) {
        self.entries.remove(&id);
    }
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

    fn chunked_round_trip(kind_enc: ZlibStreamKind, kind_dec: ZlibStreamKind, payload: &[u8]) {
        let mut enc = ZlibStream::new(kind_enc, ZlibStreamOptions::default()).unwrap();
        let mut compressed = Vec::new();
        let mut saw_incremental = false;
        for chunk in payload.chunks(16 * 1024) {
            let out = enc.push_chunk(chunk).unwrap();
            if !out.is_empty() {
                saw_incremental = true;
            }
            compressed.extend(out);
        }
        compressed.extend(enc.finish().unwrap());
        assert!(
            saw_incremental,
            "{kind_enc:?} emitted no bytes before finish"
        );

        let mut dec = ZlibStream::new(kind_dec, ZlibStreamOptions::default()).unwrap();
        let mut restored = Vec::new();
        let mut saw_dec = false;
        for chunk in compressed.chunks(1024) {
            let out = dec.push_chunk(chunk).unwrap();
            if !out.is_empty() {
                saw_dec = true;
            }
            restored.extend(out);
        }
        restored.extend(dec.finish().unwrap());
        assert!(saw_dec, "{kind_dec:?} emitted no bytes before finish");
        assert_eq!(restored, payload);
    }

    #[test]
    fn streaming_round_trips_and_emits_before_finish() {
        let mut payload = Vec::with_capacity(128 * 1024);
        for i in 0..128 * 1024u32 {
            payload.push((i.wrapping_mul(17) ^ (i >> 3)) as u8);
        }
        chunked_round_trip(ZlibStreamKind::Gzip, ZlibStreamKind::Gunzip, &payload);
        chunked_round_trip(ZlibStreamKind::Deflate, ZlibStreamKind::Inflate, &payload);
        chunked_round_trip(
            ZlibStreamKind::DeflateRaw,
            ZlibStreamKind::InflateRaw,
            &payload,
        );
        chunked_round_trip(ZlibStreamKind::Gzip, ZlibStreamKind::Unzip, &payload);
        chunked_round_trip(ZlibStreamKind::Deflate, ZlibStreamKind::Unzip, &payload);

        let brotli_opts = ZlibStreamOptions {
            quality: Some(1),
            lgwin: Some(18),
            ..ZlibStreamOptions::default()
        };
        let mut enc = ZlibStream::new(ZlibStreamKind::BrotliCompress, brotli_opts).unwrap();
        let mut compressed = Vec::new();
        let mut saw = false;
        for chunk in payload.chunks(16 * 1024) {
            let out = enc.push_chunk(chunk).unwrap();
            if !out.is_empty() {
                saw = true;
            }
            compressed.extend(out);
        }
        compressed.extend(enc.finish().unwrap());
        assert!(saw, "brotli compress emitted no bytes before finish");
        let mut dec = ZlibStream::new(
            ZlibStreamKind::BrotliDecompress,
            ZlibStreamOptions::default(),
        )
        .unwrap();
        let mut restored = Vec::new();
        let mut saw_dec = false;
        for chunk in compressed.chunks(1024) {
            let out = dec.push_chunk(chunk).unwrap();
            if !out.is_empty() {
                saw_dec = true;
            }
            restored.extend(out);
        }
        restored.extend(dec.finish().unwrap());
        assert!(saw_dec, "brotli decompress emitted no bytes before finish");
        assert_eq!(restored, payload);
    }

    #[test]
    fn brotli_one_shot_round_trips_and_rejects_bad_params() {
        let payload = b"vaeljs brotli one-shot payload".repeat(8);
        let compressed = brotli_compress(&payload, Some(4), Some(18)).unwrap();
        assert_eq!(brotli_decompress(&compressed, None).unwrap(), payload);
        assert_eq!(
            brotli_compress(b"abc", Some(12), None).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
        assert_eq!(
            brotli_compress(b"abc", None, Some(9)).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
        assert_eq!(
            brotli_decompress(b"", None).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
        assert_eq!(
            brotli_decompress(b"not-brotli", None).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
    }

    #[test]
    fn zstd_one_shot_and_stream_round_trip() {
        let payload = b"vaeljs zstd one-shot payload".repeat(8);
        let compressed = zstd_compress(&payload, Some(3)).unwrap();
        assert_eq!(
            zstd_decompress(&compressed, None, Some(23)).unwrap(),
            payload
        );
        assert_eq!(
            zstd_decompress(b"not-zstd", None, None).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
        let opts = ZlibStreamOptions {
            level: Some(3),
            lgwin: Some(23),
            ..ZlibStreamOptions::default()
        };
        let mut enc = ZlibStream::new(ZlibStreamKind::ZstdCompress, opts).unwrap();
        let mut out = enc.push_chunk(&payload).unwrap();
        out.extend(enc.finish().unwrap());
        let mut dec = ZlibStream::new(ZlibStreamKind::ZstdDecompress, opts).unwrap();
        let mut plain = dec.push_chunk(&out).unwrap();
        plain.extend(dec.finish().unwrap());
        assert_eq!(plain, payload);
    }

    #[test]
    fn zstd_window_log_above_output_cap_is_rejected_before_decode() {
        let err = zstd_decompress(b"not-used", Some(1024), Some(31)).unwrap_err();
        assert_eq!(err.code(), NodeCoreErrorCode::InputTooLarge);
        let stream_err = match ZlibStream::new(
            ZlibStreamKind::ZstdDecompress,
            ZlibStreamOptions {
                lgwin: Some(31),
                max_output: Some(1024),
                ..ZlibStreamOptions::default()
            },
        ) {
            Err(err) => err,
            Ok(_) => panic!("windowLogMax 31 must be rejected before decoder allocation"),
        };
        assert_eq!(stream_err.code(), NodeCoreErrorCode::InputTooLarge);

        let payload = vec![b'a'; 4096];
        let compressed = zstd_compress(&payload, Some(1)).unwrap();
        let mut dec = ZlibStream::new(
            ZlibStreamKind::ZstdDecompress,
            ZlibStreamOptions {
                max_output: Some(1024),
                ..ZlibStreamOptions::default()
            },
        )
        .unwrap();
        let pushed = dec.push_chunk(&compressed);
        let err = match pushed {
            Err(err) => err,
            Ok(_) => dec.finish().expect_err("expanding zstd payload must fail"),
        };
        assert!(
            matches!(
                err.code(),
                NodeCoreErrorCode::InputTooLarge | NodeCoreErrorCode::InvalidInput
            ),
            "streaming zstd maxOutputLength must fail closed, got {err:?}"
        );
    }

    #[test]
    fn streaming_max_output_and_input_caps_trip_on_push() {
        let payload = vec![b'a'; 8 * 1024];
        let gz = gzip(&payload, Some(1)).unwrap();
        let mut dec = ZlibStream::new(
            ZlibStreamKind::Gunzip,
            ZlibStreamOptions {
                max_output: Some(1024),
                ..ZlibStreamOptions::default()
            },
        )
        .unwrap();
        let err = dec.push_chunk(&gz).unwrap_err();
        assert_eq!(err.code(), NodeCoreErrorCode::InputTooLarge);

        let mut enc = ZlibStream::new(ZlibStreamKind::Gzip, ZlibStreamOptions::default()).unwrap();
        let too_big = vec![0u8; MAX_INPUT_BYTES + 1];
        assert_eq!(
            enc.push_chunk(&too_big).unwrap_err().code(),
            NodeCoreErrorCode::InputTooLarge
        );
    }

    #[test]
    fn streaming_ratio_bomb_trips_before_full_output() {
        let zeros = vec![0u8; 4 * 1024 * 1024];
        let gz = gzip(&zeros, Some(9)).unwrap();
        let mut dec =
            ZlibStream::new(ZlibStreamKind::Gunzip, ZlibStreamOptions::default()).unwrap();
        let err = dec.push_chunk(&gz).unwrap_err();
        match err {
            NodeCoreError::InputTooLarge { limit, .. } => {
                assert!(
                    limit < zeros.len(),
                    "ratio guard limit {limit} was not below full output {}",
                    zeros.len()
                );
            }
            other => panic!("expected ratio bomb, got {other:?}"),
        }
    }

    #[test]
    fn streaming_truncated_and_malformed_fail_closed() {
        let mut dec =
            ZlibStream::new(ZlibStreamKind::Gunzip, ZlibStreamOptions::default()).unwrap();
        dec.push_chunk(&[0x1f, 0x8b, 0x08]).unwrap();
        assert_eq!(
            dec.finish().unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );

        let mut bad =
            ZlibStream::new(ZlibStreamKind::Gunzip, ZlibStreamOptions::default()).unwrap();
        assert_eq!(
            bad.push_chunk(b"not-gzip").unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );

        let mut brotli = ZlibStream::new(
            ZlibStreamKind::BrotliDecompress,
            ZlibStreamOptions::default(),
        )
        .unwrap();
        let err = brotli.push_chunk(b"not-brotli").err().map(|e| e.code());
        let finish_err = if err.is_none() {
            Some(brotli.finish().unwrap_err().code())
        } else {
            err
        };
        assert_eq!(finish_err, Some(NodeCoreErrorCode::InvalidInput));

        let mut header = vec![0x1f, 0x8b, 0x08, 0x08, 0, 0, 0, 0, 0, 0xff];
        header.resize(MAX_GZIP_HEADER_BYTES + 8, b'A');
        let mut bomb =
            ZlibStream::new(ZlibStreamKind::Gunzip, ZlibStreamOptions::default()).unwrap();
        assert_eq!(
            bomb.push_chunk(&header).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
    }

    #[test]
    fn stream_table_caps_and_drop_clears_handles() {
        let mut table = ZlibStreamTable::default();
        let mut ids = Vec::new();
        for _ in 0..MAX_ZLIB_STREAMS {
            ids.push(
                table
                    .create(ZlibStreamKind::Gzip, ZlibStreamOptions::default())
                    .unwrap(),
            );
        }
        assert_eq!(
            table
                .create(ZlibStreamKind::Gzip, ZlibStreamOptions::default())
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::InvalidInput
        );
        table.destroy(ids[0]);
        assert!(
            table
                .create(ZlibStreamKind::Gzip, ZlibStreamOptions::default())
                .is_ok()
        );
        drop(table);
    }

    #[test]
    fn multi_member_gzip_streams() {
        let a = gzip(b"alpha-member-payload", None).unwrap();
        let b = gzip(b"beta-member-payload", None).unwrap();
        let mut both = a.clone();
        both.extend_from_slice(&b);
        let mut dec =
            ZlibStream::new(ZlibStreamKind::Gunzip, ZlibStreamOptions::default()).unwrap();
        let mut out = dec.push_chunk(&both).unwrap();
        out.extend(dec.finish().unwrap());
        assert_eq!(out, b"alpha-member-payloadbeta-member-payload");
    }

    #[test]
    fn unzip_sniffs_headers_split_at_one_byte_and_rejects_truncated_finish() {
        let payload = b"unzip one-byte sniff payload";
        let gz = gzip(payload, None).unwrap();
        let zl = deflate(payload, None).unwrap();
        assert!(gz.len() > 2 && zl.len() > 2);
        assert_eq!(&gz[..2], &[0x1f, 0x8b]);
        assert!(
            zl[0] != 0x1f || zl[1] != 0x8b,
            "deflate payload looked like gzip"
        );

        for compressed in [&gz, &zl] {
            let mut dec =
                ZlibStream::new(ZlibStreamKind::Unzip, ZlibStreamOptions::default()).unwrap();
            let first = dec.push_chunk(&compressed[..1]).unwrap();
            assert!(first.is_empty(), "1-byte sniff must not emit");
            let mut out = dec.push_chunk(&compressed[1..]).unwrap();
            out.extend(dec.finish().unwrap());
            assert_eq!(out, payload);
        }

        let mut truncated =
            ZlibStream::new(ZlibStreamKind::Unzip, ZlibStreamOptions::default()).unwrap();
        truncated.push_chunk(&[0x1f]).unwrap();
        assert_eq!(
            truncated.finish().unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );

        let mut truncated_zlib =
            ZlibStream::new(ZlibStreamKind::Unzip, ZlibStreamOptions::default()).unwrap();
        truncated_zlib.push_chunk(&[0x78]).unwrap();
        assert_eq!(
            truncated_zlib.finish().unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
    }

    #[test]
    fn stream_table_flush_emits_and_drops_handle_when_output_cap_trips() {
        let payload = b"table flush payload table flush payload";
        let mut table = ZlibStreamTable::default();
        let id = table
            .create(ZlibStreamKind::Gzip, ZlibStreamOptions::default())
            .unwrap();
        let mut all = table.write(id, payload).unwrap();
        let flushed = table.flush(id).unwrap();
        assert!(
            !flushed.is_empty(),
            "sync flush emitted no gzip bytes after write"
        );
        all.extend(&flushed);
        all.extend(table.finish(id).unwrap());
        assert_eq!(gunzip(&all, None).unwrap(), payload);
        assert_eq!(
            table.flush(id).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );

        let capped = table
            .create(
                ZlibStreamKind::Gzip,
                ZlibStreamOptions {
                    max_output: Some(12),
                    ..ZlibStreamOptions::default()
                },
            )
            .unwrap();
        let before = table.len();
        let tripped = match table.write(capped, payload) {
            Err(err) => {
                assert_eq!(err.code(), NodeCoreErrorCode::InputTooLarge);
                true
            }
            Ok(_) => table.flush(capped).is_err(),
        };
        assert!(tripped, "output cap must trip on write or flush");
        assert_eq!(
            table.len(),
            before - 1,
            "failed flush/write must drop the handle"
        );
        assert_eq!(
            table.flush(capped).unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
    }
}
