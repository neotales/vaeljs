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
use std::io::{self, BufReader, Read, Write};

use brotli::{
    BrotliDecompressStream, BrotliResult, BrotliState, CompressorWriter, DecompressorWriter,
};
use crc32fast::Hasher as Crc32Hasher;
use flate2::Compression;
use flate2::bufread::DeflateDecoder as BufDeflateDecoder;
use flate2::write::GzDecoder;
use flate2::{Compress, Decompress, FlushCompress, FlushDecompress, GzBuilder, Status};
use zstd::stream::write::{Decoder as ZstdDecoder, Encoder as ZstdEncoder};

use crate::error::NodeCoreError;

/// Default maximum decompressed output size when the caller does not supply
/// `maxOutputLength` (`1 GiB`). Callers may raise the ceiling up to
/// [`HARD_MAX_OUTPUT_BYTES`] via `maxOutputLength`.
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 1024 * 1024 * 1024;

/// Hard ceiling for caller-supplied `max_output` (`4 GiB - 1`, the largest
/// Node `Buffer`).
pub const HARD_MAX_OUTPUT_BYTES: usize = u32::MAX as usize;

/// Maximum permitted `decompressed / compressed` expansion ratio. Only
/// enforced once output exceeds `64 MiB` and only when the caller did not
/// supply an explicit `maxOutputLength` (an explicit ceiling already bounds
/// the bomb), so legitimate highly compressible payloads such as a few
/// megabytes of zeroes round-trip.
pub const MAX_COMPRESSION_RATIO: usize = 1000;

/// Maximum input byte length accepted by compression and decompression helpers (`1 GiB`).
pub const MAX_INPUT_BYTES: usize = 1024 * 1024 * 1024;

/// Aggregate decompressed output (plus compressed output) retained across all
/// concurrently open [`ZlibStream`] handles (`1 GiB`).
pub const MAX_ZLIB_AGGREGATE_OUTPUT_BYTES: usize = 1024 * 1024 * 1024;
/// Aggregate zstd decoder window reservation across all open zstd streams.
pub const MAX_ZSTD_AGGREGATE_WINDOW_BYTES: usize = 256 * 1024 * 1024;
/// Preset dictionary size ceiling for deflate/inflate encoder and decoder.
pub const MAX_ZLIB_DICTIONARY_BYTES: usize = 64 * 1024;

/// Maximum cumulative RFC 1952 gzip member header length (`64 KiB`).
pub const MAX_GZIP_HEADER_BYTES: usize = 64 * 1024;

/// Maximum concurrently open incremental zlib/Brotli streams per isolate.
pub const MAX_ZLIB_STREAMS: usize = 4096;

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

const COMPRESSION_RATIO_CHECK_FLOOR_BYTES: usize = 64 * 1024 * 1024;
const READ_CHUNK_BYTES: usize = 8192;
const STREAM_FEED_SLICE_BYTES: usize = 8192;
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

fn adler32_update(state: &mut (u32, u32), data: &[u8]) {
    const MOD: u32 = 65521;
    for chunk in data.chunks(5552) {
        for &byte in chunk {
            state.0 += u32::from(byte);
            state.1 += state.0;
        }
        state.0 %= MOD;
        state.1 %= MOD;
    }
}

fn adler32(data: &[u8]) -> u32 {
    let mut state = (1u32, 0u32);
    adler32_update(&mut state, data);
    (state.1 << 16) | state.0
}

/// Builds a raw deflate stored-block preamble that outputs `dictionary`.
/// Feeding this to a raw decoder establishes the dictionary as window
/// history; the caller discards the reproduced dictionary bytes.
fn stored_block_preamble(dictionary: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(dictionary.len() + 5 * (dictionary.len() / 65535 + 1));
    for chunk in dictionary.chunks(65535) {
        let len = chunk.len() as u16;
        out.push(0x00);
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ManualFormat {
    Gzip,
    Zlib,
    Raw,
}

/// Incremental deflate-family encoder over `Compress` (the `flate2`
/// low-level API), used when `windowBits` or a preset `dictionary` applies
/// and for stream flush kinds the `flate2` write encoders cannot express.
/// A preset dictionary is established by compressing the dictionary behind
/// a sync flush, discarding that preamble, and (for zlib format) emitting
/// an `FDICT` header carrying the dictionary Adler-32; later blocks may
/// reference the dictionary history exactly as with `deflateSetDictionary`.
///
/// `windowBits` is conveyed by rewriting the zlib CMF/FLG header (the
/// `flate2` window-bits constructor is feature-gated off in this build):
/// the deflate coding itself uses the full 32 KiB window, so compressed
/// sizes may differ slightly from a native small-window encoder.
struct ManualEncoder<W: Write> {
    compress: Compress,
    out: W,
    format: ManualFormat,
    level: u32,
    window_bits: u8,
    dictionary: Option<Vec<u8>>,
    preamble_done: bool,
    header_patched: bool,
    patch_buf: Vec<u8>,
    gzip_crc: Crc32Hasher,
    gzip_total: u64,
    raw_dict_zlib: bool,
    payload_adler: (u32, u32),
}

fn zlib_header_bytes(window_bits: u8, level: u32, fdict: bool) -> [u8; 2] {
    let cmf = ((u16::from(window_bits - 8)) << 4) | 8;
    let flevel: u16 = match level {
        0..=1 => 0,
        2..=5 => 1,
        6 => 2,
        _ => 3,
    };
    let mut flg: u16 = (u16::from(fdict) << 5) | (flevel << 6);
    let rem = ((cmf << 8) | flg) % 31;
    if rem != 0 {
        flg |= 31 - rem;
    }
    [cmf as u8, flg as u8]
}

impl<W: Write> ManualEncoder<W> {
    fn new(
        format: ManualFormat,
        level: Compression,
        window_bits: u8,
        dictionary: Option<Vec<u8>>,
        out: W,
    ) -> Self {
        let wb = window_bits.clamp(9, 15);
        // Zlib format with a preset dictionary uses a raw compressor: the
        // FDICT header (with adler32(dictionary)) is emitted manually and
        // the trailer is adler32(payload) only, never including dictionary
        // bytes primed into the window.
        let raw_dict_zlib =
            format == ManualFormat::Zlib && dictionary.as_ref().is_some_and(|d| !d.is_empty());
        let compress = match format {
            ManualFormat::Gzip | ManualFormat::Raw => Compress::new(level, false),
            ManualFormat::Zlib if raw_dict_zlib => Compress::new(level, false),
            ManualFormat::Zlib => Compress::new(level, true),
        };
        Self {
            compress,
            out,
            format,
            level: level.level(),
            window_bits: wb,
            dictionary,
            preamble_done: false,
            header_patched: format != ManualFormat::Zlib || raw_dict_zlib,
            patch_buf: Vec::new(),
            gzip_crc: Crc32Hasher::new(),
            gzip_total: 0,
            raw_dict_zlib,
            payload_adler: (1, 0),
        }
    }

    fn drain_compress<T: Write>(
        compress: &mut Compress,
        input: &[u8],
        flush: FlushCompress,
        target: &mut T,
    ) -> io::Result<()> {
        // Loop until the compressor reports StreamEnd (Finish) or reports
        // zero produced bytes with all input consumed (Sync/Full/Partial
        // completion). A bounded zero-progress guard fails closed instead
        // of spinning or silently truncating buffered output.
        let mut offset = 0usize;
        let mut buf: Vec<u8> = Vec::new();
        let mut zero_progress_rounds = 0usize;
        let mut empty_rounds = 0usize;
        loop {
            let before_in = compress.total_in();
            let before_out = compress.total_out();
            buf.clear();
            if buf.capacity() == 0 {
                // `compress_vec` writes into spare capacity; with none
                // reserved miniz reports BufError without progress.
                buf.reserve(8192);
            }
            let status = compress
                .compress_vec(&input[offset..], &mut buf, flush)
                .map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidData, "deflate compression failed")
                })?;
            let consumed = (compress.total_in() - before_in) as usize;
            let produced = (compress.total_out() - before_out) as usize;
            offset += consumed;
            target.write_all(&buf)?;
            if status == Status::StreamEnd {
                break;
            }
            let input_done = offset >= input.len();
            if input_done && produced == 0 && flush != FlushCompress::Finish {
                break;
            }
            if consumed == 0 && produced == 0 {
                zero_progress_rounds += 1;
                if zero_progress_rounds > 16 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "deflate compression made no progress",
                    ));
                }
                continue;
            }
            zero_progress_rounds = 0;
            if input_done {
                // miniz emits a tiny empty-stored-block marker on every
                // Sync/Full/Partial call with no pending input, so a
                // produced==0-only exit can spin forever. Two consecutive
                // tiny empty-input rounds mean the buffer is drained;
                // larger rounds are genuine buffered output and continue.
                empty_rounds += 1;
                if flush != FlushCompress::Finish && produced <= 8 && empty_rounds >= 2 {
                    break;
                }
                if empty_rounds > 4096 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "deflate compression made no progress",
                    ));
                }
            } else {
                empty_rounds = 0;
            }
        }
        Ok(())
    }

    fn pump(&mut self, input: &[u8], flush: FlushCompress) -> io::Result<Vec<u8>> {
        let mut scratch: Vec<u8> = Vec::new();
        Self::drain_compress(&mut self.compress, input, flush, &mut scratch)?;
        Ok(scratch)
    }

    fn emit(&mut self, bytes: &[u8]) -> io::Result<()> {
        if self.header_patched {
            return self.out.write_all(bytes);
        }
        self.patch_buf.extend_from_slice(bytes);
        if self.patch_buf.len() < 2 {
            return Ok(());
        }
        let [cmf, flg] = zlib_header_bytes(self.window_bits, self.level, false);
        self.patch_buf[0] = cmf;
        self.patch_buf[1] = flg;
        self.header_patched = true;
        let buf = std::mem::take(&mut self.patch_buf);
        self.out.write_all(&buf)
    }

    fn ensure_preamble(&mut self) -> io::Result<()> {
        if self.preamble_done {
            return Ok(());
        }
        self.preamble_done = true;
        if self.format == ManualFormat::Gzip {
            // Manual RFC 1952 header (OS byte 3, matching Node on Unix;
            // XFL follows the level: 2 for max, 4 for fast).
            let xfl: u8 = match self.level {
                9 => 2,
                1 => 4,
                _ => 0,
            };
            let header = [0x1f, 0x8b, 8, 0, 0, 0, 0, 0, xfl, 3];
            self.out.write_all(&header)?;
            return Ok(());
        }
        let dictionary = self.dictionary.take().filter(|bytes| !bytes.is_empty());
        if let Some(dict) = dictionary {
            if self.format == ManualFormat::Zlib {
                let mut scratch: Vec<u8> = Vec::new();
                Self::drain_compress(&mut self.compress, &dict, FlushCompress::Sync, &mut scratch)?;
                let [cmf, flg] = zlib_header_bytes(self.window_bits, self.level, true);
                let mut header = [0u8; 6];
                header[0] = cmf;
                header[1] = flg;
                header[2..6].copy_from_slice(&adler32(&dict).to_be_bytes());
                self.out.write_all(&header)?;
                self.header_patched = true;
            } else {
                let mut scratch: Vec<u8> = Vec::new();
                Self::drain_compress(&mut self.compress, &dict, FlushCompress::Sync, &mut scratch)?;
            }
        }
        Ok(())
    }

    fn flush_kind(&mut self, flush: FlushCompress) -> io::Result<()> {
        self.ensure_preamble()?;
        let bytes = self.pump(&[], flush)?;
        self.emit(&bytes)
    }

    fn finish(mut self) -> io::Result<W> {
        self.ensure_preamble()?;
        let bytes = self.pump(&[], FlushCompress::Finish)?;
        self.emit(&bytes)?;
        if !self.patch_buf.is_empty() {
            let buf = std::mem::take(&mut self.patch_buf);
            self.out.write_all(&buf)?;
        }
        if self.format == ManualFormat::Gzip {
            let mut trailer = [0u8; 8];
            trailer[..4].copy_from_slice(&self.gzip_crc.finalize().to_le_bytes());
            trailer[4..].copy_from_slice(&(self.gzip_total as u32).to_le_bytes());
            self.out.write_all(&trailer)?;
        }
        if self.raw_dict_zlib {
            let trailer = ((self.payload_adler.1 << 16) | self.payload_adler.0).to_be_bytes();
            self.out.write_all(&trailer)?;
        }
        Ok(self.out)
    }
}

impl<W: Write> Write for ManualEncoder<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.ensure_preamble()?;
        if self.format == ManualFormat::Gzip {
            self.gzip_crc.update(data);
            self.gzip_total = self.gzip_total.wrapping_add(data.len() as u64);
        }
        if self.raw_dict_zlib {
            adler32_update(&mut self.payload_adler, data);
        }
        let bytes = self.pump(data, FlushCompress::None)?;
        self.emit(&bytes)?;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flush_kind(FlushCompress::Sync)
    }
}

#[derive(Debug)]
struct NeedDictHit;

impl fmt::Display for NeedDictHit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Missing dictionary")
    }
}

impl StdError for NeedDictHit {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ManualDecFormat {
    Zlib,
    Raw,
}

enum DecPhase {
    /// Accumulating the zlib header (`FDICT` handling) before streaming.
    DictCheck(Vec<u8>),
    Streaming,
}

/// Incremental inflate decoder over `Decompress`. With a preset dictionary
/// the raw decoder is primed with a stored-block preamble reproducing the
/// dictionary (discarded), which establishes window history equivalent to
/// `inflateSetDictionary`.
struct ManualDecoder<W: Write> {
    decompress: Decompress,
    out: W,
    phase: DecPhase,
    preamble: Option<Vec<u8>>,
    skip_left: usize,
    expected_adler: Option<u32>,
    has_dictionary: bool,
    saw_end: bool,
    verify_trailer: bool,
    trailer_buf: Vec<u8>,
    out_adler: (u32, u32),
    header_len: usize,
    preamble_fed: usize,
    strict_trailing: bool,
    trailing: bool,
}

impl<W: Write> ManualDecoder<W> {
    fn new(
        format: ManualDecFormat,
        _window_bits: u8,
        dictionary: Option<Vec<u8>>,
        out: W,
        strict_trailing: bool,
    ) -> Self {
        // The flate2 window-bits constructor is feature-gated off in this
        // build; decoding accepts the full 32 KiB window regardless of the
        // requested `windowBits` (a superset of Node's strict check).
        let dict = dictionary.filter(|bytes| !bytes.is_empty());
        let has_dictionary = dict.is_some();
        let decompress = if has_dictionary && format == ManualDecFormat::Zlib {
            Decompress::new(false)
        } else if format == ManualDecFormat::Zlib {
            Decompress::new(true)
        } else {
            Decompress::new(false)
        };
        let (preamble, skip_left, expected_adler) = match &dict {
            Some(bytes) => (
                Some(stored_block_preamble(bytes)),
                bytes.len(),
                (format == ManualDecFormat::Zlib).then(|| adler32(bytes)),
            ),
            None => (None, 0, None),
        };
        let phase = if format == ManualDecFormat::Zlib {
            DecPhase::DictCheck(Vec::new())
        } else {
            DecPhase::Streaming
        };
        let verify_trailer = has_dictionary && format == ManualDecFormat::Zlib;
        Self {
            decompress,
            out,
            phase,
            preamble,
            skip_left,
            expected_adler,
            has_dictionary,
            saw_end: false,
            verify_trailer,
            trailer_buf: Vec::new(),
            out_adler: (1, 0),
            header_len: 0,
            preamble_fed: 0,
            strict_trailing,
            trailing: false,
        }
    }

    fn feed(&mut self, input: &[u8], discard: bool) -> io::Result<()> {
        let mut offset = 0usize;
        let mut buf: Vec<u8> = Vec::new();
        let mut zero_consumed_rounds = 0usize;
        loop {
            let before_in = self.decompress.total_in();
            let before_out = self.decompress.total_out();
            buf.clear();
            if buf.capacity() == 0 {
                buf.reserve(8192);
            }
            let status = self
                .decompress
                .decompress_vec(&input[offset..], &mut buf, FlushDecompress::None)
                .map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidData, "invalid deflate stream")
                })?;
            let consumed = (self.decompress.total_in() - before_in) as usize;
            let produced = (self.decompress.total_out() - before_out) as usize;
            offset += consumed;
            if discard {
                let skip = produced.min(self.skip_left);
                self.skip_left -= skip;
                if produced > skip {
                    self.out.write_all(&buf[skip..])?;
                }
            } else {
                if self.verify_trailer && produced > 0 {
                    adler32_update(&mut self.out_adler, &buf);
                }
                self.out.write_all(&buf)?;
            }
            if status == Status::StreamEnd {
                self.saw_end = true;
                if self.verify_trailer && offset < input.len() {
                    let room = 4usize.saturating_sub(self.trailer_buf.len());
                    let take = room.min(input.len() - offset);
                    self.trailer_buf
                        .extend_from_slice(&input[offset..offset + take]);
                    if take < input.len() - offset {
                        self.trailing = true;
                    }
                } else if offset < input.len() {
                    self.trailing = true;
                }
                break;
            }
            if consumed == 0 && produced == 0 {
                if offset < input.len() {
                    // Input remains but the decoder cannot progress: the
                    // stream is corrupt rather than merely truncated.
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid deflate stream",
                    ));
                }
                break;
            }
            if consumed == 0 {
                // Output is still draining from inside the decoder; only
                // stop once a round produces nothing (handled above).
                zero_consumed_rounds += 1;
                if zero_consumed_rounds > 4096 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid deflate stream",
                    ));
                }
            } else {
                zero_consumed_rounds = 0;
            }
            if offset >= input.len() && produced == 0 {
                break;
            }
        }
        Ok(())
    }

    /// Input bytes consumed from the logical stream (excluding any
    /// synthesized dictionary preamble, including header/trailer framing
    /// that the raw decoder never saw).
    fn consumed_input(&self) -> usize {
        let total = self.decompress.total_in() as usize;
        let mut consumed = total.saturating_sub(self.preamble_fed) + self.header_len;
        if self.verify_trailer {
            consumed += self.trailer_buf.len().min(4);
        }
        consumed
    }

    fn feed_streaming(&mut self, data: &[u8]) -> io::Result<()> {
        if let Some(preamble) = self.preamble.take() {
            self.preamble_fed = preamble.len();
            self.feed(&preamble, true)?;
        }
        if self.saw_end && !data.is_empty() {
            self.trailing = true;
        }
        if !self.saw_end && !data.is_empty() {
            self.feed(data, false)?;
        }
        Ok(())
    }

    fn finish_bounded(self) -> io::Result<W> {
        if !self.saw_end {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        if self.strict_trailing && self.trailing {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "trailing data after end of compressed stream",
            ));
        }
        if self.verify_trailer {
            if self.trailer_buf.len() < 4 {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
            }
            let stored = u32::from_be_bytes([
                self.trailer_buf[0],
                self.trailer_buf[1],
                self.trailer_buf[2],
                self.trailer_buf[3],
            ]);
            let computed = (self.out_adler.1 << 16) | self.out_adler.0;
            if stored != computed {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "incorrect data check",
                ));
            }
        }
        Ok(self.out)
    }
}

impl<W: Write> Write for ManualDecoder<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.saw_end {
            if self.verify_trailer {
                let room = 4usize.saturating_sub(self.trailer_buf.len());
                let take = room.min(data.len());
                self.trailer_buf.extend_from_slice(&data[..take]);
                if take < data.len() {
                    self.trailing = true;
                }
            } else if !data.is_empty() {
                // Once `saw_end` is set, every further write byte is
                // trailing data after the stream end.
                self.trailing = true;
            }
            return Ok(data.len());
        }
        if matches!(self.phase, DecPhase::DictCheck(_)) {
            let mut buf = match std::mem::replace(&mut self.phase, DecPhase::Streaming) {
                DecPhase::DictCheck(buf) => buf,
                DecPhase::Streaming => unreachable!(),
            };
            let mut rest = data;
            // Accumulate the 2-byte zlib header first; an FDICT header
            // needs 4 more bytes (dictionary Adler-32) before streaming.
            loop {
                let need = if buf.len() < 2 {
                    2
                } else if buf[1] & 0x20 != 0 && self.has_dictionary {
                    6
                } else {
                    2
                };
                if buf.len() >= need || rest.is_empty() {
                    break;
                }
                let take = need.saturating_sub(buf.len()).min(rest.len());
                buf.extend_from_slice(&rest[..take]);
                rest = &rest[take..];
            }
            if buf.len() < 2 {
                self.phase = DecPhase::DictCheck(buf);
                return Ok(data.len());
            }
            let fdict = buf[1] & 0x20 != 0;
            if self.has_dictionary {
                // RFC 1950: CMF/FLG check bits and compression method 8.
                let cmf = u32::from(buf[0]);
                let flg = u32::from(buf[1]);
                if buf[0] & 0x0f != 8 || (cmf * 256 + flg) % 31 != 0 {
                    self.phase = DecPhase::DictCheck(buf);
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "incorrect header check",
                    ));
                }
                if fdict {
                    if buf.len() < 6 {
                        self.phase = DecPhase::DictCheck(buf);
                        return Ok(data.len());
                    }
                    let adler = u32::from_be_bytes([buf[2], buf[3], buf[4], buf[5]]);
                    if Some(adler) != self.expected_adler {
                        self.phase = DecPhase::DictCheck(buf);
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "incorrect dictionary check",
                        ));
                    }
                    self.header_len = 6;
                } else {
                    // No FDICT: only the 2 header bytes are consumed; the
                    // following bytes are deflate payload, never dropped.
                    self.header_len = 2;
                }
                self.feed_streaming(rest)?;
                return Ok(data.len());
            }
            if fdict {
                self.phase = DecPhase::DictCheck(buf);
                return Err(io::Error::new(io::ErrorKind::InvalidData, NeedDictHit));
            }
            self.feed_streaming(&buf)?;
            self.feed_streaming(rest)?;
            return Ok(data.len());
        }
        self.feed_streaming(data)?;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Resolves the effective decompression ceiling and whether the expansion
/// ratio guard applies. An explicit `maxOutputLength` bounds output directly,
/// so the ratio guard is disabled; without one the default ceiling applies
/// together with the ratio guard above a 64 MiB output floor.
fn resolve_output_limits(max_output: Option<usize>) -> Result<(usize, bool), NodeCoreError> {
    match max_output {
        None => Ok((DEFAULT_MAX_OUTPUT_BYTES, true)),
        Some(limit) if limit > HARD_MAX_OUTPUT_BYTES => Err(NodeCoreError::InputTooLarge {
            limit: HARD_MAX_OUTPUT_BYTES,
            actual: Some(limit),
        }),
        Some(limit) => Ok((limit, false)),
    }
}

fn read_bounded_stream<R: Read>(
    mut reader: R,
    input_len: usize,
    max_output: usize,
    enforce_ratio: bool,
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
            Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => {
                return Err(NodeCoreError::ZlibBufError {
                    reason: "unexpected end of file",
                });
            }
            Err(_) => {
                return Err(NodeCoreError::ZlibDataError {
                    reason: invalid_reason,
                });
            }
        };

        let next_len = out.len().saturating_add(n);
        if next_len > max_output {
            return Err(NodeCoreError::OutputTooLarge {
                limit: max_output,
                actual: Some(next_len),
            });
        }
        if enforce_ratio && next_len > COMPRESSION_RATIO_CHECK_FLOOR_BYTES && next_len > ratio_limit
        {
            return Err(NodeCoreError::OutputTooLarge {
                limit: ratio_limit,
                actual: Some(next_len),
            });
        }

        out.try_reserve_exact(n)
            .map_err(|_| NodeCoreError::OutputTooLarge {
                limit: max_output,
                actual: Some(next_len),
            })?;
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
    if hdr[0] != 0x1f {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid gzip header",
        ));
    }
    r.read_exact(&mut hdr[1..2])?;
    if hdr[1] != 0x8b {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid gzip header",
        ));
    }
    r.read_exact(&mut hdr[2..])?;
    if hdr[2] != 8 || (hdr[3] & 0xe0) != 0 {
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

/// Options for one-shot deflate-family compression.
#[derive(Clone, Debug, Default)]
pub struct CompressOptions {
    /// Compression level `None` (default) or `Some(0..=9)`.
    pub level: Option<u32>,
    /// Window bits `8..=15` (`8` behaves as `9`, matching zlib).
    pub window_bits: Option<u32>,
    /// Preset dictionary for zlib/raw formats (ignored for gzip).
    pub dictionary: Option<Vec<u8>>,
    /// Output ceiling applied to the compressed result (one-shot sync calls).
    pub max_output: Option<usize>,
}

/// Options for one-shot inflate-family decompression.
#[derive(Clone, Debug, Default)]
pub struct InflateOptions {
    /// Decompressed output ceiling.
    pub max_output: Option<usize>,
    /// Window bits `8..=15` (`8` behaves as `9`, matching zlib).
    pub window_bits: Option<u32>,
    /// Preset dictionary for zlib/raw formats.
    pub dictionary: Option<Vec<u8>>,
}

fn validate_dictionary_len(dictionary: &Option<Vec<u8>>) -> Result<(), NodeCoreError> {
    if dictionary
        .as_ref()
        .is_some_and(|bytes| bytes.len() > MAX_ZLIB_DICTIONARY_BYTES)
    {
        return Err(NodeCoreError::InvalidInput {
            reason: "zlib dictionary exceeds maximum size",
        });
    }
    Ok(())
}

fn resolve_window_bits(window_bits: Option<u32>) -> Result<u8, NodeCoreError> {
    match window_bits {
        None => Ok(15),
        Some(bits) if (8..=15).contains(&bits) => Ok(u8::try_from(bits).unwrap_or(15)),
        Some(_) => Err(NodeCoreError::InvalidInput {
            reason: "zlib windowBits must be in 8..=15",
        }),
    }
}

fn resolve_compress_cap(max_output: Option<usize>) -> Result<usize, NodeCoreError> {
    match max_output {
        Some(limit) if limit > HARD_MAX_OUTPUT_BYTES => Err(NodeCoreError::InputTooLarge {
            limit: HARD_MAX_OUTPUT_BYTES,
            actual: Some(limit),
        }),
        Some(limit) => Ok(limit),
        None => Ok(usize::MAX),
    }
}

/// Compresses `input` in RFC 1952 gzip format.
pub fn gzip_with(input: &[u8], opts: CompressOptions) -> Result<Vec<u8>, NodeCoreError> {
    validate_input_len(input)?;
    validate_dictionary_len(&opts.dictionary)?;
    let compression = parse_level(opts.level)?;
    let cap = resolve_compress_cap(opts.max_output)?;
    let has_dictionary = opts
        .dictionary
        .as_ref()
        .is_some_and(|bytes| !bytes.is_empty());
    let out = if opts.window_bits.is_none() && !has_dictionary {
        let mut encoder = GzBuilder::new()
            .operating_system(3)
            .write(Vec::new(), compression);
        encoder
            .write_all(input)
            .map_err(|_| NodeCoreError::InvalidInput {
                reason: "gzip compression failed",
            })?;
        encoder.finish().map_err(|_| NodeCoreError::InvalidInput {
            reason: "gzip finalization failed",
        })?
    } else {
        let wb = resolve_window_bits(opts.window_bits)?;
        let mut encoder = ManualEncoder::new(
            ManualFormat::Gzip,
            compression,
            wb,
            opts.dictionary,
            BoundedOut::new(input.len(), cap, false),
        );
        encoder.write_all(input).map_err(map_codec_error)?;
        let mut sink = encoder.finish().map_err(map_codec_error)?;
        sink.take_buf()
    };
    if out.len() > cap {
        return Err(NodeCoreError::OutputTooLarge {
            limit: cap,
            actual: Some(out.len()),
        });
    }
    Ok(out)
}

/// Compresses `input` in RFC 1952 gzip format.
///
/// `level` must be `None` (default level 6) or `Some(0..=9)`.
pub fn gzip(input: &[u8], level: Option<u32>) -> Result<Vec<u8>, NodeCoreError> {
    gzip_with(
        input,
        CompressOptions {
            level,
            ..CompressOptions::default()
        },
    )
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
    let (max_out, enforce_ratio) = resolve_output_limits(max_output)?;
    if input.is_empty() {
        return Err(NodeCoreError::ZlibBufError {
            reason: "unexpected end of file",
        });
    }
    read_bounded_stream(
        BoundedMultiGzDecoder::new(input),
        input.len(),
        max_out,
        enforce_ratio,
        "invalid or corrupt gzip stream",
    )
}

/// Compresses `input` in RFC 1950 zlib-wrapped deflate format.
pub fn deflate_with(input: &[u8], opts: CompressOptions) -> Result<Vec<u8>, NodeCoreError> {
    validate_input_len(input)?;
    validate_dictionary_len(&opts.dictionary)?;
    let compression = parse_level(opts.level)?;
    let cap = resolve_compress_cap(opts.max_output)?;
    let wb = resolve_window_bits(opts.window_bits)?;
    let mut encoder = ManualEncoder::new(
        ManualFormat::Zlib,
        compression,
        wb,
        opts.dictionary,
        BoundedOut::new(input.len(), cap, false),
    );
    encoder.write_all(input).map_err(map_codec_error)?;
    let mut sink = encoder.finish().map_err(map_codec_error)?;
    Ok(sink.take_buf())
}

/// Compresses `input` in RFC 1950 zlib-wrapped deflate format.
///
/// `level` must be `None` (default level 6) or `Some(0..=9)`.
pub fn deflate(input: &[u8], level: Option<u32>) -> Result<Vec<u8>, NodeCoreError> {
    deflate_with(
        input,
        CompressOptions {
            level,
            ..CompressOptions::default()
        },
    )
}

fn inflate_manual(
    input: &[u8],
    format: ManualDecFormat,
    opts: InflateOptions,
) -> Result<Vec<u8>, NodeCoreError> {
    Ok(inflate_manual_consumed(input, format, opts)?.0)
}

fn inflate_manual_consumed(
    input: &[u8],
    format: ManualDecFormat,
    opts: InflateOptions,
) -> Result<(Vec<u8>, usize), NodeCoreError> {
    validate_input_len(input)?;
    validate_dictionary_len(&opts.dictionary)?;
    let (max_out, enforce_ratio) = resolve_output_limits(opts.max_output)?;
    if input.is_empty() {
        return Err(NodeCoreError::ZlibBufError {
            reason: "unexpected end of file",
        });
    }
    let wb = resolve_window_bits(opts.window_bits)?;
    let sink = BoundedOut::new(input.len(), max_out, enforce_ratio);
    let mut decoder = ManualDecoder::new(format, wb, opts.dictionary, sink, false);
    decoder.write_all(input).map_err(map_codec_error)?;
    let consumed = decoder.consumed_input();
    let mut sink = decoder.finish_bounded().map_err(map_codec_error)?;
    Ok((sink.take_buf(), consumed))
}

/// Decompresses with the decoder's actual consumed-input byte count
/// (trailing bytes after the stream end are excluded).
pub fn inflate_with_consumed(
    input: &[u8],
    opts: InflateOptions,
) -> Result<(Vec<u8>, usize), NodeCoreError> {
    inflate_manual_consumed(input, ManualDecFormat::Zlib, opts)
}

/// Decompresses raw deflate with its consumed-input byte count.
pub fn inflate_raw_with_consumed(
    input: &[u8],
    opts: InflateOptions,
) -> Result<(Vec<u8>, usize), NodeCoreError> {
    inflate_manual_consumed(input, ManualDecFormat::Raw, opts)
}

/// Gunzips with the decoder's actual consumed-input byte count.
pub fn gunzip_with_consumed(
    input: &[u8],
    max_output: Option<usize>,
) -> Result<(Vec<u8>, usize), NodeCoreError> {
    validate_input_len(input)?;
    let (max_out, enforce_ratio) = resolve_output_limits(max_output)?;
    if input.is_empty() {
        return Err(NodeCoreError::ZlibBufError {
            reason: "unexpected end of file",
        });
    }
    let mut stream = GunzipStream::new(max_out, enforce_ratio, false);
    // One-shot gunzip surfaces corrupt-stream failures as Z_DATA_ERROR
    // (matching the read-based decoder); the streaming surface keeps
    // InvalidInput for the same condition.
    let map_corrupt = |e: NodeCoreError| match e {
        NodeCoreError::InvalidInput {
            reason: "invalid or corrupt gzip stream",
        } => NodeCoreError::ZlibDataError {
            reason: "invalid or corrupt gzip stream",
        },
        other => other,
    };
    let mut out = stream.push(input, input.len()).map_err(map_corrupt)?;
    let consumed = stream.consumed;
    out.extend(stream.finish().map_err(map_corrupt)?);
    Ok((out, consumed))
}

/// Auto-detecting decompression with its consumed-input byte count.
pub fn unzip_with_consumed(
    input: &[u8],
    opts: InflateOptions,
) -> Result<(Vec<u8>, usize), NodeCoreError> {
    if input.len() >= 2 && input[0] == 0x1f && input[1] == 0x8b {
        gunzip_with_consumed(input, opts.max_output)
    } else {
        inflate_with_consumed(input, opts)
    }
}

/// Decompresses RFC 1950 zlib-wrapped deflate `input` with bounded output.
pub fn inflate_with(input: &[u8], opts: InflateOptions) -> Result<Vec<u8>, NodeCoreError> {
    inflate_manual(input, ManualDecFormat::Zlib, opts)
}

/// Decompresses RFC 1950 zlib-wrapped deflate `input` with bounded output.
pub fn inflate(input: &[u8], max_output: Option<usize>) -> Result<Vec<u8>, NodeCoreError> {
    inflate_with(
        input,
        InflateOptions {
            max_output,
            ..InflateOptions::default()
        },
    )
}

/// Compresses `input` in raw RFC 1951 deflate format (without zlib/gzip framing).
pub fn deflate_raw_with(input: &[u8], opts: CompressOptions) -> Result<Vec<u8>, NodeCoreError> {
    validate_input_len(input)?;
    validate_dictionary_len(&opts.dictionary)?;
    let compression = parse_level(opts.level)?;
    let cap = resolve_compress_cap(opts.max_output)?;
    let wb = resolve_window_bits(opts.window_bits)?;
    let mut encoder = ManualEncoder::new(
        ManualFormat::Raw,
        compression,
        wb,
        opts.dictionary,
        BoundedOut::new(input.len(), cap, false),
    );
    encoder.write_all(input).map_err(map_codec_error)?;
    let mut sink = encoder.finish().map_err(map_codec_error)?;
    Ok(sink.take_buf())
}

/// Compresses `input` in raw RFC 1951 deflate format (without zlib/gzip framing).
///
/// `level` must be `None` (default level 6) or `Some(0..=9)`.
pub fn deflate_raw(input: &[u8], level: Option<u32>) -> Result<Vec<u8>, NodeCoreError> {
    deflate_raw_with(
        input,
        CompressOptions {
            level,
            ..CompressOptions::default()
        },
    )
}

/// Decompresses raw RFC 1951 deflate `input` with bounded output.
pub fn inflate_raw_with(input: &[u8], opts: InflateOptions) -> Result<Vec<u8>, NodeCoreError> {
    inflate_manual(input, ManualDecFormat::Raw, opts)
}

/// Decompresses raw RFC 1951 deflate `input` with bounded output.
pub fn inflate_raw(input: &[u8], max_output: Option<usize>) -> Result<Vec<u8>, NodeCoreError> {
    inflate_raw_with(
        input,
        InflateOptions {
            max_output,
            ..InflateOptions::default()
        },
    )
}

/// Auto-detects gzip (`0x1f 0x8b` magic) vs zlib-wrapped deflate and decompresses `input`.
pub fn unzip_with(input: &[u8], opts: InflateOptions) -> Result<Vec<u8>, NodeCoreError> {
    if input.len() >= 2 && input[0] == 0x1f && input[1] == 0x8b {
        gunzip(input, opts.max_output)
    } else {
        inflate_with(input, opts)
    }
}

/// Auto-detects gzip (`0x1f 0x8b` magic) vs zlib-wrapped deflate and decompresses `input`.
pub fn unzip(input: &[u8], max_output: Option<usize>) -> Result<Vec<u8>, NodeCoreError> {
    unzip_with(
        input,
        InflateOptions {
            max_output,
            ..InflateOptions::default()
        },
    )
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

/// Compresses `input` with Brotli, enforcing an optional output ceiling.
///
/// `quality` defaults to [`BROTLI_DEFAULT_QUALITY`] and must be `0..=11`.
/// `lgwin` defaults to [`BROTLI_DEFAULT_WINDOW`] and must be `10..=24`.
pub fn brotli_compress_with(
    input: &[u8],
    quality: Option<u32>,
    lgwin: Option<u32>,
    max_output: Option<usize>,
) -> Result<Vec<u8>, NodeCoreError> {
    validate_input_len(input)?;
    let cap = resolve_compress_cap(max_output)?;
    let quality = parse_brotli_quality(quality)?;
    let lgwin = parse_brotli_lgwin(lgwin)?;
    let mut encoder = CompressorWriter::new(Vec::new(), BROTLI_IO_BUFFER_BYTES, quality, lgwin);
    encoder
        .write_all(input)
        .map_err(|_| NodeCoreError::InvalidInput {
            reason: "brotli compression failed",
        })?;
    let out = encoder.finish().map_err(|_| NodeCoreError::InvalidInput {
        reason: "brotli finalization failed",
    })?;
    if out.len() > cap {
        return Err(NodeCoreError::OutputTooLarge {
            limit: cap,
            actual: Some(out.len()),
        });
    }
    Ok(out)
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
    brotli_compress_with(input, quality, lgwin, None)
}

/// Decompresses Brotli `input` with the same output and compression-bomb limits as [`gunzip`].
pub fn brotli_decompress(
    input: &[u8],
    max_output: Option<usize>,
) -> Result<Vec<u8>, NodeCoreError> {
    Ok(brotli_decompress_with_consumed(input, max_output)?.0)
}

/// Decompresses Brotli `input`, returning the output together with the
/// decoder's actual consumed-input byte count. Trailing bytes after the
/// Brotli stream end are ignored (matching Node v26, whose
/// `info.bytesWritten` reports only the consumed prefix); the returned
/// count is the `BrotliDecompressStream` input offset at
/// `ResultSuccess`, not the full input length.
pub fn brotli_decompress_with_consumed(
    input: &[u8],
    max_output: Option<usize>,
) -> Result<(Vec<u8>, usize), NodeCoreError> {
    validate_input_len(input)?;
    let (max_out, enforce_ratio) = resolve_output_limits(max_output)?;
    if input.is_empty() {
        return Err(NodeCoreError::ZlibBufError {
            reason: "unexpected end of file",
        });
    }
    let mut sink = BoundedOut::new(input.len(), max_out, enforce_ratio);
    let mut state = BrotliState::new(
        brotli::writer::StandardAlloc::default(),
        brotli::writer::StandardAlloc::default(),
        brotli::writer::StandardAlloc::default(),
    );
    let mut available_in = input.len();
    let mut in_offset = 0usize;
    let mut total_out = 0usize;
    let mut out_buf = [0u8; 8192];
    let mut last_progress = (0usize, 0usize);
    loop {
        let mut available_out = out_buf.len();
        let mut output_offset = 0usize;
        let result = BrotliDecompressStream(
            &mut available_in,
            &mut in_offset,
            input,
            &mut available_out,
            &mut output_offset,
            &mut out_buf,
            &mut total_out,
            &mut state,
        );
        if output_offset > 0
            && let Err(err) = sink.write_all(&out_buf[..output_offset])
        {
            if let Some(limit) = sink.limit_error() {
                return Err(limit);
            }
            return Err(map_codec_error(err));
        }
        match result {
            BrotliResult::ResultSuccess => {
                return Ok((sink.take_buf(), in_offset));
            }
            BrotliResult::NeedsMoreOutput => {
                let progress = (in_offset, total_out);
                if progress == last_progress {
                    return Err(NodeCoreError::ZlibDataError {
                        reason: "invalid or corrupt brotli stream",
                    });
                }
                last_progress = progress;
            }
            BrotliResult::NeedsMoreInput => {
                // Non-empty input that ends mid-stream (or in bytes the
                // decoder cannot yet classify) surfaces as a corrupt
                // stream on this surface, matching the previous
                // writer-based one-shot behaviour; only truly empty
                // input is Z_BUF_ERROR (handled above).
                return Err(NodeCoreError::ZlibDataError {
                    reason: "invalid or corrupt brotli stream",
                });
            }
            BrotliResult::ResultFailure => {
                if let Some(limit) = sink.limit_error() {
                    return Err(limit);
                }
                return Err(NodeCoreError::ZlibDataError {
                    reason: "invalid or corrupt brotli stream",
                });
            }
        }
    }
}

/// Node `ZSTD_CLEVEL_DEFAULT`.
pub const ZSTD_DEFAULT_LEVEL: i32 = 3;

/// Minimum accepted Zstd compression level (`0` selects the default; negative
/// values select zstd's fast modes, down to `-131072`).
pub const ZSTD_MIN_LEVEL: i32 = -131072;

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

fn parse_zstd_level(level: Option<i32>) -> Result<i32, NodeCoreError> {
    match level {
        None => Ok(ZSTD_DEFAULT_LEVEL),
        Some(0) => Ok(ZSTD_DEFAULT_LEVEL),
        Some(signed) if (ZSTD_MIN_LEVEL..=ZSTD_MAX_LEVEL).contains(&signed) => Ok(signed),
        Some(_) => Err(NodeCoreError::InvalidInput {
            reason: "zstd compression level is out of range",
        }),
    }
}

/// Compresses `input` with Zstandard, enforcing an optional output ceiling.
///
/// `level` defaults to [`ZSTD_DEFAULT_LEVEL`]; `0` also selects the default,
/// and negative levels down to [`ZSTD_MIN_LEVEL`] select zstd fast modes.
pub fn zstd_compress_with(
    input: &[u8],
    level: Option<i32>,
    max_output: Option<usize>,
) -> Result<Vec<u8>, NodeCoreError> {
    validate_input_len(input)?;
    let cap = resolve_compress_cap(max_output)?;
    let level = parse_zstd_level(level)?;
    let out = zstd::stream::encode_all(input, level).map_err(map_codec_error)?;
    if out.len() > cap {
        return Err(NodeCoreError::OutputTooLarge {
            limit: cap,
            actual: Some(out.len()),
        });
    }
    Ok(out)
}

/// Compresses `input` with Zstandard.
///
/// `level` defaults to [`ZSTD_DEFAULT_LEVEL`]. Values outside
/// [`ZSTD_MIN_LEVEL`]`..=`[`ZSTD_MAX_LEVEL`] are rejected. Output is capped by
/// the same input limit as gzip.
pub fn zstd_compress(input: &[u8], level: Option<i32>) -> Result<Vec<u8>, NodeCoreError> {
    zstd_compress_with(input, level, None)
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
    Ok(zstd_decompress_with_consumed(input, max_output, window_log_max)?.0)
}

/// Whether `bytes` (1..=3 bytes) is a strict prefix of a zstd standard
/// frame magic (`28 b5 2f fd`) or a skippable frame magic
/// (`(50..=5f) 2a 4d 18`). Node v26 (libzstd streaming) consumes such a
/// trailing partial magic after a completed frame and reports it in
/// `info.bytesWritten`, but a complete 4-byte magic with a truncated
/// header/body is still `Z_BUF_ERROR`.
fn zstd_is_partial_magic_prefix(bytes: &[u8]) -> bool {
    const MAGIC: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];
    if bytes.is_empty() || bytes.len() >= MAGIC.len() {
        return false;
    }
    if MAGIC.starts_with(bytes) {
        return true;
    }
    (0x50..=0x5f).contains(&bytes[0])
        && (bytes.len() < 2 || bytes[1] == 0x2a)
        && (bytes.len() < 3 || bytes[2] == 0x4d)
}

/// Whether `bytes` could begin a zstd frame (standard or skippable
/// magic, or a strict prefix of either magic).
fn zstd_looks_like_frame(bytes: &[u8]) -> bool {
    const MAGIC: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];
    if bytes.len() < MAGIC.len() {
        return zstd_is_partial_magic_prefix(bytes);
    }
    bytes[..4] == MAGIC
        || ((0x50..=0x5f).contains(&bytes[0])
            && bytes[1] == 0x2a
            && bytes[2] == 0x4d
            && bytes[3] == 0x18)
}

/// Decompresses Zstandard `input`, returning the output together with
/// the decoder's actual consumed-input byte count.
///
/// Concatenated frames are all decoded (matching Node). The count is
/// the streaming decoder's `in_buffer.pos` accumulated across frames:
/// trailing non-frame garbage after a complete frame is ignored and
/// excluded from the count (matching Node v26's
/// `info.bytesWritten`), while a truncated frame is an error. A
/// trailing 1..=3 byte strict prefix of a standard/skippable magic
/// after a completed frame is consumed and counted (Node v26), but a
/// complete 4-byte magic with a truncated header/body still errors,
/// as does a partial magic when no frame has completed.
pub fn zstd_decompress_with_consumed(
    input: &[u8],
    max_output: Option<usize>,
    window_log_max: Option<u32>,
) -> Result<(Vec<u8>, usize), NodeCoreError> {
    use zstd::stream::raw::{DParameter, Decoder as RawDecoder, InBuffer, Operation, OutBuffer};

    validate_input_len(input)?;
    let (max_out, enforce_ratio) = resolve_output_limits(max_output)?;
    if input.is_empty() {
        return Err(NodeCoreError::ZlibBufError {
            reason: "unexpected end of file",
        });
    }
    let window = resolve_zstd_window_log(window_log_max, max_out)?;
    let mut decoder = RawDecoder::new().map_err(map_codec_error)?;
    // Set the cap before any input is fed. zstd allocates the window
    // when the frame header is read, and refuses a frame whose log
    // exceeds this value.
    decoder
        .set_parameter(DParameter::WindowLogMax(window))
        .map_err(map_codec_error)?;
    let mut sink = BoundedOut::new(input.len(), max_out, enforce_ratio);
    let mut offset = 0usize;
    let mut completed_any = false;
    let mut out_buf = [0u8; 8192];
    while offset < input.len() {
        if completed_any && zstd_is_partial_magic_prefix(&input[offset..]) {
            // Node v26/libzstd counts a trailing partial magic prefix
            // (1..=3 bytes) after a completed frame as consumed.
            offset = input.len();
            break;
        }
        if completed_any && !zstd_looks_like_frame(&input[offset..]) {
            break;
        }
        let mut in_buffer = InBuffer::around(&input[offset..]);
        let mut last_progress = (0usize, 0usize);
        loop {
            let mut out_buffer = OutBuffer::around(&mut out_buf[..]);
            let hint = decoder
                .run(&mut in_buffer, &mut out_buffer)
                .map_err(map_codec_error)?;
            let produced = out_buffer.pos();
            if produced > 0
                && let Err(err) = sink.write_all(&out_buf[..produced])
            {
                if let Some(limit) = sink.limit_error() {
                    return Err(limit);
                }
                return Err(map_codec_error(err));
            }
            if hint == 0 {
                // Frame complete: `in_buffer.pos` is the exact number
                // of input bytes this frame occupied.
                offset += in_buffer.pos;
                completed_any = true;
                break;
            }
            let exhausted = in_buffer.pos >= in_buffer.src.len();
            if produced == 0 && exhausted {
                return Err(NodeCoreError::ZlibBufError {
                    reason: "unexpected end of file",
                });
            }
            let progress = (in_buffer.pos, sink.emitted);
            if progress == last_progress {
                return Err(NodeCoreError::ZlibBufError {
                    reason: "unexpected end of file",
                });
            }
            last_progress = progress;
        }
    }
    if !completed_any {
        return Err(NodeCoreError::ZlibBufError {
            reason: "unexpected end of file",
        });
    }
    Ok((sink.take_buf(), offset))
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
/// Absent `max_output` uses [`DEFAULT_MAX_OUTPUT_BYTES`] with the expansion
/// ratio guard. `max_output` applies only to decompressor streams; encoder
/// streams ignore it (matching Node).
#[derive(Clone, Debug, Default)]
pub struct ZlibStreamOptions {
    /// Deflate/gzip/raw level, `None` or `Some(0..=9)`. For Zstd streams a
    /// signed level in `-131072..=22` (`0` selects the default).
    pub level: Option<i32>,
    /// Brotli quality, `None` or `Some(0..=11)`.
    pub quality: Option<u32>,
    /// Brotli `lgwin`, `None` or `Some(10..=24)`. Also the Zstd `windowLogMax`
    /// for [`ZlibStreamKind::ZstdDecompress`].
    pub lgwin: Option<u32>,
    /// Cumulative output ceiling (decompressors only). Values above
    /// [`HARD_MAX_OUTPUT_BYTES`] are rejected.
    pub max_output: Option<usize>,
    /// Deflate window bits `8..=15`.
    pub window_bits: Option<u32>,
    /// Preset dictionary for deflate/inflate streams.
    pub dictionary: Option<Vec<u8>>,
    /// When `true`, decompressor streams reject bytes trailing the end of
    /// the compressed stream (`finish` fails instead of silently accepting
    /// them, matching WHATWG `DecompressionStream`). Encoder streams ignore
    /// this flag. Defaults to `false` (Node `node:zlib` semantics).
    pub reject_trailing: bool,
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
    emitted_total: usize,
    poisoned: bool,
    output_ceiling: usize,
    zstd_window_bytes: usize,
}

enum Engine {
    Manual(Box<ManualEncoder<BoundedOut>>),
    Gunzip(Box<GunzipStream>),
    ManualInflate(Box<ManualDecoder<BoundedOut>>),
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
    consumed: usize,
    strict_trailing: bool,
}

enum GunzipPhase {
    Header {
        buf: Vec<u8>,
        parser: GzipHeaderParser,
    },
    Body,
    /// Terminal non-strict state after corrupt/non-gzip trailing bytes
    /// follow a completed member: every remaining byte (current and
    /// later chunks) is ignored, matching Node `node:zlib`.
    TrailingGarbage,
}

/// Incremental RFC 1952 gzip header parser.
///
/// Each input byte is inspected at most once: the parser advances
/// through the fixed header, optional extra field, name, comment and
/// optional header CRC in [`GzipHeaderState`], counting every consumed
/// header byte in `bytes_seen` (capped at [`MAX_GZIP_HEADER_BYTES`])
/// instead of re-parsing the buffered header from byte zero on every
/// push. A fragmented header therefore costs O(header length) work no
/// matter how the caller chunks its pushes.
#[derive(Debug)]
struct GzipHeaderParser {
    state: GzipHeaderState,
    /// Header bytes consumed so far (`saturating_add`, never wraps).
    bytes_seen: usize,
}

/// States of [`GzipHeaderParser`], following RFC 1952 field order.
#[derive(Debug)]
enum GzipHeaderState {
    /// Collecting the 10-byte fixed header (`len` bytes seen so far).
    Fixed { len: u8, flg: u8 },
    /// Collecting the 2-byte little-endian `XLEN` (`have` bytes seen).
    ExtraLen { have: u8, lo: u8, flg: u8 },
    /// Skipping `remaining` bytes of the extra field.
    ExtraBody { remaining: usize, flg: u8 },
    /// Scanning the zero-terminated original file name.
    Name { flg: u8 },
    /// Scanning the zero-terminated comment.
    Comment { flg: u8 },
    /// Collecting the 2-byte header CRC16 (`remaining` bytes to go).
    Hcrc { remaining: u8 },
    /// Header complete; the next byte belongs to the deflate body.
    Done,
    /// Terminal failure: a previous `feed` returned `Err`, so any
    /// further `feed` must also fail closed (never `Complete(0)`).
    Failed,
}

/// Classification of a [`GzipHeaderParser::feed`] failure, so callers
/// can distinguish a bounded-header limit (always fail closed) from
/// corrupt/non-gzip bytes (trailing garbage in non-strict mode).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeaderParseError {
    /// The header would exceed [`MAX_GZIP_HEADER_BYTES`].
    LimitExceeded,
    /// Bad magic/CM/reserved flags or other corrupt header bytes.
    Corrupt,
}

impl HeaderParseError {
    /// Maps this classification to its public node-core error.
    fn into_node_error(self) -> NodeCoreError {
        match self {
            Self::LimitExceeded => NodeCoreError::InvalidInput {
                reason: "gzip header exceeds limit",
            },
            Self::Corrupt => NodeCoreError::InvalidInput {
                reason: "invalid or corrupt gzip stream",
            },
        }
    }
}

/// Outcome of [`GzipHeaderParser::feed`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeaderFeed {
    /// All of `input` was consumed as header bytes; more are needed.
    NeedMore,
    /// The header ended after consuming this many bytes of `input`;
    /// the remainder (if any) is body data.
    Complete(usize),
}

impl GzipHeaderParser {
    /// Creates a parser positioned at the start of a gzip member header.
    fn new() -> Self {
        Self {
            state: GzipHeaderState::Fixed { len: 0, flg: 0 },
            bytes_seen: 0,
        }
    }

    /// State after the extra field (or immediately after the fixed
    /// header when `FEXTRA` is clear), per the `FLG` bits.
    fn after_extra(flg: u8) -> GzipHeaderState {
        if flg & 0x08 != 0 {
            GzipHeaderState::Name { flg }
        } else if flg & 0x10 != 0 {
            GzipHeaderState::Comment { flg }
        } else if flg & 0x02 != 0 {
            GzipHeaderState::Hcrc { remaining: 2 }
        } else {
            GzipHeaderState::Done
        }
    }

    /// State after the name field completes (or is absent).
    fn after_name(flg: u8) -> GzipHeaderState {
        if flg & 0x10 != 0 {
            GzipHeaderState::Comment { flg }
        } else if flg & 0x02 != 0 {
            GzipHeaderState::Hcrc { remaining: 2 }
        } else {
            GzipHeaderState::Done
        }
    }

    /// State after the comment field completes (or is absent).
    fn after_comment(flg: u8) -> GzipHeaderState {
        if flg & 0x02 != 0 {
            GzipHeaderState::Hcrc { remaining: 2 }
        } else {
            GzipHeaderState::Done
        }
    }

    /// Feeds header bytes, inspecting each byte of `input` at most once.
    ///
    /// Returns [`HeaderFeed::NeedMore`] when every byte was consumed as
    /// (still incomplete) header, or [`HeaderFeed::Complete`] with the
    /// number of bytes that completed the header. Fails closed with
    /// [`HeaderParseError::Corrupt`] on a bad magic/CM/reserved-flag
    /// byte (matching `read_bounded_gzip_header`'s error semantics) or
    /// [`HeaderParseError::LimitExceeded`] once the header would exceed
    /// [`MAX_GZIP_HEADER_BYTES`], or reaches that cap while still
    /// incomplete (any completion would exceed it). Any failure sets
    /// [`GzipHeaderState::Failed`], so later feeds keep failing closed.
    fn feed(&mut self, input: &[u8]) -> Result<HeaderFeed, HeaderParseError> {
        if matches!(self.state, GzipHeaderState::Failed) {
            return Err(HeaderParseError::Corrupt);
        }
        if matches!(self.state, GzipHeaderState::Done) {
            return Ok(HeaderFeed::Complete(0));
        }
        let mut consumed = 0usize;
        while consumed < input.len() {
            self.bytes_seen = self.bytes_seen.saturating_add(1);
            if self.bytes_seen > MAX_GZIP_HEADER_BYTES {
                self.state = GzipHeaderState::Failed;
                return Err(HeaderParseError::LimitExceeded);
            }
            let byte = input[consumed];
            consumed += 1;
            let state = std::mem::replace(&mut self.state, GzipHeaderState::Done);
            self.state = match state {
                GzipHeaderState::Fixed { len, flg } => {
                    // Validate as bytes arrive, exactly as
                    // `read_bounded_gzip_header` does: magic, CM, then
                    // reserved flag bits; `flg` is captured at byte 3.
                    let (len, flg) = match len {
                        0 => {
                            if byte != 0x1f {
                                self.state = GzipHeaderState::Failed;
                                return Err(HeaderParseError::Corrupt);
                            }
                            (1, flg)
                        }
                        1 => {
                            if byte != 0x8b {
                                self.state = GzipHeaderState::Failed;
                                return Err(HeaderParseError::Corrupt);
                            }
                            (2, flg)
                        }
                        2 => {
                            if byte != 8 {
                                self.state = GzipHeaderState::Failed;
                                return Err(HeaderParseError::Corrupt);
                            }
                            (3, flg)
                        }
                        3 => {
                            if byte & 0xe0 != 0 {
                                self.state = GzipHeaderState::Failed;
                                return Err(HeaderParseError::Corrupt);
                            }
                            (4, byte)
                        }
                        n => (n + 1, flg),
                    };
                    if len >= 10 {
                        if flg & 0x04 != 0 {
                            GzipHeaderState::ExtraLen {
                                have: 0,
                                lo: 0,
                                flg,
                            }
                        } else {
                            Self::after_extra(flg)
                        }
                    } else {
                        GzipHeaderState::Fixed { len, flg }
                    }
                }
                GzipHeaderState::ExtraLen { have, lo, flg } => {
                    if have == 0 {
                        GzipHeaderState::ExtraLen {
                            have: 1,
                            lo: byte,
                            flg,
                        }
                    } else {
                        let xlen = usize::from(u16::from_le_bytes([lo, byte]));
                        // Reject an extra field that cannot fit before
                        // consuming any of its body (mirrors the
                        // whole-header length check in
                        // `read_bounded_gzip_header`).
                        if self.bytes_seen.saturating_add(xlen) > MAX_GZIP_HEADER_BYTES {
                            self.state = GzipHeaderState::Failed;
                            return Err(HeaderParseError::LimitExceeded);
                        }
                        if xlen == 0 {
                            Self::after_extra(flg)
                        } else {
                            GzipHeaderState::ExtraBody {
                                remaining: xlen,
                                flg,
                            }
                        }
                    }
                }
                GzipHeaderState::ExtraBody { remaining, flg } => {
                    let remaining = remaining.saturating_sub(1);
                    if remaining == 0 {
                        Self::after_extra(flg)
                    } else {
                        GzipHeaderState::ExtraBody { remaining, flg }
                    }
                }
                GzipHeaderState::Name { flg } => {
                    if byte == 0 {
                        Self::after_name(flg)
                    } else {
                        GzipHeaderState::Name { flg }
                    }
                }
                GzipHeaderState::Comment { flg } => {
                    if byte == 0 {
                        Self::after_comment(flg)
                    } else {
                        GzipHeaderState::Comment { flg }
                    }
                }
                GzipHeaderState::Hcrc { remaining } => {
                    let remaining = remaining.saturating_sub(1);
                    if remaining == 0 {
                        GzipHeaderState::Done
                    } else {
                        GzipHeaderState::Hcrc { remaining }
                    }
                }
                GzipHeaderState::Done => unreachable!("Done returns above"),
                GzipHeaderState::Failed => {
                    self.state = GzipHeaderState::Failed;
                    return Err(HeaderParseError::Corrupt);
                }
            };
            if matches!(self.state, GzipHeaderState::Done) {
                return Ok(HeaderFeed::Complete(consumed));
            }
            if self.bytes_seen >= MAX_GZIP_HEADER_BYTES {
                // At the cap but incomplete: completing the header
                // would require at least one byte beyond it.
                self.state = GzipHeaderState::Failed;
                return Err(HeaderParseError::LimitExceeded);
            }
        }
        Ok(HeaderFeed::NeedMore)
    }
}

struct UnzipStream {
    state: UnzipState,
    max_output: usize,
    enforce_ratio: bool,
    window_bits: u8,
    dictionary: Option<Vec<u8>>,
}

enum UnzipState {
    Sniff(Vec<u8>),
    Gzip(Box<GunzipStream>),
    Inflate(Box<ManualDecoder<BoundedOut>>),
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
    hard_max: usize,
    enforce_ratio: bool,
    limit: Option<(usize, usize)>,
}

impl BoundedOut {
    fn new(total_in: usize, max_output: usize, enforce_ratio: bool) -> Self {
        Self {
            buf: Vec::new(),
            emitted: 0,
            total_in,
            max_output,
            hard_max: max_output,
            enforce_ratio,
            limit: None,
        }
    }

    /// Caps this sink at `hard_max` and at most `remaining` further bytes
    /// beyond what it has already emitted (aggregate budget enforcement
    /// before any decompression work).
    fn cap_remaining(&mut self, remaining: usize) {
        let cap = self.hard_max.min(self.emitted.saturating_add(remaining));
        self.max_output = cap;
    }

    fn take_buf(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.buf)
    }

    fn limit_error(&self) -> Option<NodeCoreError> {
        self.limit
            .map(|(limit, actual)| NodeCoreError::OutputTooLarge {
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
        if self.enforce_ratio {
            let ratio_limit = self.total_in.saturating_mul(MAX_COMPRESSION_RATIO);
            if next > COMPRESSION_RATIO_CHECK_FLOOR_BYTES && next > ratio_limit {
                self.limit = Some((ratio_limit, next));
                return Err(limit_io_error(ratio_limit, next));
            }
        }
        self.buf
            .try_reserve_exact(data.len())
            .map_err(|_| limit_io_error(self.max_output, next))?;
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
    fn classify(err: &io::Error) -> Option<NodeCoreError> {
        let inner = err.get_ref()?;
        if let Some(hit) = inner.downcast_ref::<LimitHit>() {
            return Some(NodeCoreError::OutputTooLarge {
                limit: hit.limit,
                actual: Some(hit.actual),
            });
        }
        if inner.downcast_ref::<NeedDictHit>().is_some() {
            return Some(NodeCoreError::ZlibNeedDict);
        }
        None
    }
    if let Some(mapped) = classify(&err) {
        return mapped;
    }
    let mut current = err.source();
    while let Some(inner) = current {
        if let Some(hit) = inner.downcast_ref::<LimitHit>() {
            return NodeCoreError::OutputTooLarge {
                limit: hit.limit,
                actual: Some(hit.actual),
            };
        }
        if inner.downcast_ref::<NeedDictHit>().is_some() {
            return NodeCoreError::ZlibNeedDict;
        }
        current = inner.source();
    }
    match err.kind() {
        io::ErrorKind::UnexpectedEof => NodeCoreError::ZlibBufError {
            reason: "unexpected end of file",
        },
        io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput => NodeCoreError::ZlibDataError {
            reason: "invalid or corrupt compressed stream",
        },
        _ => NodeCoreError::ZlibDataError {
            reason: "invalid or corrupt compressed stream",
        },
    }
}

impl GunzipStream {
    fn new(max_output: usize, enforce_ratio: bool, strict_trailing: bool) -> Self {
        Self {
            phase: GunzipPhase::Header {
                buf: Vec::new(),
                parser: GzipHeaderParser::new(),
            },
            decoder: None,
            sink: Some(BoundedOut::new(0, max_output, enforce_ratio)),
            saw_member: false,
            consumed: 0,
            strict_trailing,
        }
    }

    /// Feeds `data` iteratively, one gzip member at a time.
    ///
    /// The loop never recurses per member (a stream may legally carry
    /// thousands of concatenated members) and never copies the
    /// unconsumed tail per member: after a member ends, `rest` simply
    /// advances past the bytes the decoder consumed and the loop
    /// continues in the header phase over the remaining slice, so a
    /// multi-member push is O(N).
    ///
    /// Header parsing is incremental: the [`GzipHeaderParser`] stored
    /// in the header phase inspects each incoming byte at most once,
    /// however pushes are fragmented. On `NeedMore` every byte of the
    /// input is appended to the header buffer and the push returns; on
    /// `Complete(consumed)` only `&input[..consumed]` is appended, the
    /// buffered header is handed to the decoder, and the remainder is
    /// streamed directly in the body phase — with an empty header
    /// buffer (and a fresh parser) for any following member.
    ///
    /// Strict mode (`strict_trailing`, WHATWG `DecompressionStream`)
    /// permits exactly one gzip member: any byte after that member —
    /// including a second valid member — is `InvalidInput`.
    /// Non-strict mode (Node `node:zlib`) decodes concatenated
    /// members iteratively and, on corrupt/non-gzip trailing bytes
    /// after a member, enters the terminal `TrailingGarbage` phase
    /// ignoring all remaining bytes — while a header-limit failure
    /// always propagates fail-closed instead.
    fn push(&mut self, data: &[u8], total_in: usize) -> Result<Vec<u8>, NodeCoreError> {
        fn trailing_err() -> NodeCoreError {
            NodeCoreError::InvalidInput {
                reason: "trailing data after gzip stream",
            }
        }
        let mut rest = data;
        let mut out = Vec::new();
        loop {
            if matches!(self.phase, GunzipPhase::TrailingGarbage) {
                // Terminal non-strict state: ignore every remaining
                // byte in this and any later chunk, across chunk
                // boundaries, matching Node `node:zlib`.
                return Ok(out);
            }
            if matches!(self.phase, GunzipPhase::Body) {
                if rest.is_empty() {
                    break;
                }
                let consumed = self.feed_body(rest, total_in, &mut out)?;
                if consumed < rest.len() {
                    rest = &rest[consumed..];
                    self.rotate_member()?;
                    if self.strict_trailing {
                        return Err(trailing_err());
                    }
                    continue;
                }
                break;
            }
            // Header phase. In strict mode the first member has
            // already finished (`saw_member`), so any further byte —
            // buffered or in `rest` — is trailing data.
            if self.saw_member && self.strict_trailing {
                let buffered_nonempty = match &self.phase {
                    GunzipPhase::Header { buf, .. } => !buf.is_empty(),
                    GunzipPhase::Body | GunzipPhase::TrailingGarbage => false,
                };
                if buffered_nonempty || !rest.is_empty() {
                    return Err(trailing_err());
                }
            }
            if rest.is_empty() {
                break;
            }
            // Feed the incremental parser. `NeedMore` stages all of
            // `rest` in the header buffer for the next push;
            // `Complete(consumed)` stages only the header tail and
            // leaves the body bytes in `rest` to stream directly.
            let parsed: Result<Option<Vec<u8>>, HeaderParseError> = {
                let (buf, parser) = match &mut self.phase {
                    GunzipPhase::Header { buf, parser } => (buf, parser),
                    GunzipPhase::Body | GunzipPhase::TrailingGarbage => return Ok(out),
                };
                match parser.feed(rest) {
                    Ok(HeaderFeed::NeedMore) => {
                        buf.extend_from_slice(rest);
                        Ok(None)
                    }
                    Ok(HeaderFeed::Complete(consumed)) => {
                        debug_assert!(consumed <= rest.len());
                        buf.extend_from_slice(&rest[..consumed]);
                        rest = &rest[consumed..];
                        Ok(Some(std::mem::take(buf)))
                    }
                    Err(err) => Err(err),
                }
            };
            let header_buf = match parsed {
                Ok(Some(buf)) => buf,
                Ok(None) => return Ok(out),
                Err(err) => {
                    // A header-limit failure is never trailing garbage:
                    // propagate it fail-closed even in non-strict mode
                    // after a valid member.
                    if err == HeaderParseError::LimitExceeded {
                        return Err(err.into_node_error());
                    }
                    if self.saw_member {
                        if self.strict_trailing {
                            return Err(trailing_err());
                        }
                        // Non-strict: corrupt/non-gzip trailing bytes
                        // after a member are terminal — ignore all
                        // remaining bytes here and in later chunks.
                        self.phase = GunzipPhase::TrailingGarbage;
                        return Ok(out);
                    }
                    return Err(err.into_node_error());
                }
            };
            // The parser collects the optional FHCRC bytes; verify
            // them here against the buffered header, mirroring
            // `read_bounded_gzip_header`.
            if header_buf.len() >= 10 && header_buf[3] & 0x02 != 0 {
                let split = header_buf.len() - 2;
                let stored = u16::from_le_bytes([header_buf[split], header_buf[split + 1]]);
                let computed = (crc32(&header_buf[..split], None) & 0xffff) as u16;
                if stored != computed {
                    let err = NodeCoreError::InvalidInput {
                        reason: "invalid or corrupt gzip stream",
                    };
                    if self.saw_member {
                        if self.strict_trailing {
                            return Err(trailing_err());
                        }
                        // Bad FHCRC is corrupt trailing data, not a
                        // limit failure: terminally ignore the rest.
                        self.phase = GunzipPhase::TrailingGarbage;
                        return Ok(out);
                    }
                    return Err(err);
                }
            }
            self.start_body(total_in)?;
            // Hand the buffered header bytes to the decoder, then
            // loop around to stream `rest` directly in the body
            // phase (which also handles members following in `rest`).
            let mut header_rest = header_buf.as_slice();
            while !header_rest.is_empty() {
                let consumed = self.feed_body(header_rest, total_in, &mut out)?;
                if consumed == 0 {
                    // The decoder made no progress on header bytes
                    // alone; fail closed rather than spin or desync.
                    return Err(NodeCoreError::InvalidInput {
                        reason: "invalid or corrupt gzip stream",
                    });
                }
                if consumed >= header_rest.len() {
                    break;
                }
                header_rest = &header_rest[consumed..];
            }
        }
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
            self.consumed += n;
            offset += n;
            if offset < end {
                // Short write that still made progress: keep feeding the remainder
                // of this slice before treating a later `Ok(0)` as member end.
                continue;
            }
        }
        // The flate2 write decoder buffers up to 32 KiB internally; flush so
        // output limits trip during this push rather than at finish.
        match decoder.flush() {
            Ok(()) => {}
            Err(err) => {
                if let Some(limit) = decoder.get_mut().limit_error() {
                    return Err(limit);
                }
                return Err(map_codec_error(err));
            }
        }
        if let Some(limit) = decoder.get_mut().limit_error() {
            return Err(limit);
        }
        out.extend(decoder.get_mut().take_buf());
        Ok(offset)
    }

    fn rotate_member(&mut self) -> Result<(), NodeCoreError> {
        let decoder = self.decoder.take().ok_or(NodeCoreError::InvalidInput {
            reason: "gzip decoder in invalid state",
        })?;
        let sink = decoder.finish().map_err(map_codec_error)?;
        self.sink = Some(sink);
        self.phase = GunzipPhase::Header {
            buf: Vec::new(),
            parser: GzipHeaderParser::new(),
        };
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
            GunzipPhase::Header { buf, .. }
                if self.strict_trailing && self.saw_member && !buf.is_empty() =>
            {
                return Err(NodeCoreError::InvalidInput {
                    reason: "trailing data after gzip stream",
                });
            }
            GunzipPhase::Header { buf, .. } if !buf.is_empty() && !self.saw_member => {
                return Err(NodeCoreError::ZlibBufError {
                    reason: "unexpected end of file",
                });
            }
            GunzipPhase::Header { .. } if !self.saw_member => {
                return Err(NodeCoreError::ZlibBufError {
                    reason: "unexpected end of file",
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
            GunzipPhase::TrailingGarbage => {
                // Clean finish: trailing garbage was already ignored.
                if let Some(sink) = self.sink.as_mut() {
                    out.extend(sink.take_buf());
                }
            }
        }
        Ok(out)
    }
}

impl UnzipStream {
    fn new(
        max_output: usize,
        enforce_ratio: bool,
        window_bits: u8,
        dictionary: Option<Vec<u8>>,
    ) -> Self {
        Self {
            state: UnzipState::Sniff(Vec::new()),
            max_output,
            enforce_ratio,
            window_bits,
            dictionary,
        }
    }

    fn push(&mut self, data: &[u8], total_in: usize) -> Result<Vec<u8>, NodeCoreError> {
        let max_output = self.max_output;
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
                    let mut gunzip = GunzipStream::new(max_output, self.enforce_ratio, false);
                    let mut pending = sniffed;
                    pending.extend_from_slice(rest);
                    let out = gunzip.push(&pending, total_in)?;
                    self.state = UnzipState::Gzip(Box::new(gunzip));
                    Ok(out)
                } else {
                    let sink = BoundedOut::new(total_in, max_output, self.enforce_ratio);
                    let mut decoder = ManualDecoder::new(
                        ManualDecFormat::Zlib,
                        self.window_bits,
                        self.dictionary.clone(),
                        sink,
                        false,
                    );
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
            UnzipState::Sniff(_) => Err(NodeCoreError::ZlibBufError {
                reason: "unexpected end of file",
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

impl HasBoundedOut for GzDecoder<BoundedOut> {
    fn bounded_mut(&mut self) -> &mut BoundedOut {
        self.get_mut()
    }
}

impl HasBoundedOut for ManualEncoder<BoundedOut> {
    fn bounded_mut(&mut self) -> &mut BoundedOut {
        &mut self.out
    }
}

impl HasBoundedOut for ManualDecoder<BoundedOut> {
    fn bounded_mut(&mut self) -> &mut BoundedOut {
        &mut self.out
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

impl FinishToBounded for ManualDecoder<BoundedOut> {
    fn finish_bounded(self) -> io::Result<BoundedOut> {
        self.finish_bounded()
    }
}

impl FinishToBounded for ManualEncoder<BoundedOut> {
    fn finish_bounded(self) -> io::Result<BoundedOut> {
        self.finish()
    }
}

impl ZlibStream {
    /// Creates a stream for `kind`.
    pub fn new(kind: ZlibStreamKind, opts: ZlibStreamOptions) -> Result<Self, NodeCoreError> {
        let (max_output, enforce_ratio) = if kind.is_encoder() {
            // Node ignores `maxOutputLength` on compressor streams.
            (usize::MAX, false)
        } else {
            resolve_output_limits(opts.max_output)?
        };
        let deflate_level = if matches!(
            kind,
            ZlibStreamKind::Gzip | ZlibStreamKind::Deflate | ZlibStreamKind::DeflateRaw
        ) {
            let converted = match opts.level {
                None => None,
                Some(v) if v >= 0 => Some(u32::try_from(v).unwrap_or(u32::MAX)),
                Some(_) => {
                    return Err(NodeCoreError::InvalidInput {
                        reason: "zlib compression level must be in 0..=9",
                    });
                }
            };
            Some(parse_level(converted)?)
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
        let window_bits = resolve_window_bits(opts.window_bits)?;
        if opts
            .dictionary
            .as_ref()
            .is_some_and(|bytes| bytes.len() > MAX_ZLIB_DICTIONARY_BYTES)
        {
            return Err(NodeCoreError::InvalidInput {
                reason: "zlib dictionary exceeds maximum size",
            });
        }
        let mut zstd_window_bytes = 0usize;
        let sink = BoundedOut::new(0, max_output, enforce_ratio);
        let engine = match kind {
            ZlibStreamKind::Gzip => Engine::Manual(Box::new(ManualEncoder::new(
                ManualFormat::Gzip,
                deflate_level.expect("level"),
                window_bits,
                opts.dictionary.clone(),
                sink,
            ))),
            ZlibStreamKind::Gunzip => Engine::Gunzip(Box::new(GunzipStream::new(
                max_output,
                enforce_ratio,
                opts.reject_trailing,
            ))),
            ZlibStreamKind::Deflate => Engine::Manual(Box::new(ManualEncoder::new(
                ManualFormat::Zlib,
                deflate_level.expect("level"),
                window_bits,
                opts.dictionary.clone(),
                sink,
            ))),
            ZlibStreamKind::Inflate => Engine::ManualInflate(Box::new(ManualDecoder::new(
                ManualDecFormat::Zlib,
                window_bits,
                opts.dictionary.clone(),
                sink,
                opts.reject_trailing,
            ))),
            ZlibStreamKind::DeflateRaw => Engine::Manual(Box::new(ManualEncoder::new(
                ManualFormat::Raw,
                deflate_level.expect("level"),
                window_bits,
                opts.dictionary.clone(),
                sink,
            ))),
            ZlibStreamKind::InflateRaw => Engine::ManualInflate(Box::new(ManualDecoder::new(
                ManualDecFormat::Raw,
                window_bits,
                opts.dictionary.clone(),
                sink,
                opts.reject_trailing,
            ))),
            ZlibStreamKind::Unzip => Engine::Unzip(Box::new(UnzipStream::new(
                max_output,
                enforce_ratio,
                window_bits,
                opts.dictionary.clone(),
            ))),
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
                zstd_window_bytes = usize::try_from(1u64.checked_shl(window).unwrap_or(u64::MAX))
                    .unwrap_or(usize::MAX);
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
            emitted_total: 0,
            poisoned: false,
            output_ceiling: usize::MAX,
            zstd_window_bytes,
        })
    }

    /// Total bytes emitted by this stream so far (for aggregate budgeting).
    #[must_use]
    pub fn emitted_total(&self) -> usize {
        self.emitted_total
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
        match &result {
            Ok(out) => {
                self.emitted_total = self.emitted_total.saturating_add(out.len());
            }
            Err(_) => {
                self.poisoned = true;
            }
        }
        result
    }

    /// Pushes the aggregate remaining-output ceiling into every live
    /// `BoundedOut` sink so the next decompression cannot allocate past
    /// the shared budget.
    fn apply_output_ceiling(&mut self) {
        let ceiling = self.output_ceiling;
        if ceiling == usize::MAX {
            return;
        }
        fn cap(sink: &mut BoundedOut, ceiling: usize) {
            sink.cap_remaining(ceiling);
        }
        match &mut self.engine {
            Engine::Manual(enc) => cap(enc.bounded_mut(), ceiling),
            Engine::ManualInflate(dec) => cap(dec.bounded_mut(), ceiling),
            Engine::BrotliCompress(enc) => cap(enc.bounded_mut(), ceiling),
            Engine::BrotliDecompress(dec) => cap(dec.bounded_mut(), ceiling),
            Engine::ZstdCompress(enc) => cap(enc.bounded_mut(), ceiling),
            Engine::ZstdDecompress(dec) => cap(dec.bounded_mut(), ceiling),
            Engine::Gunzip(gunzip) => {
                if let Some(sink) = gunzip.sink.as_mut() {
                    cap(sink, ceiling);
                }
                if let Some(decoder) = gunzip.decoder.as_mut() {
                    cap(decoder.get_mut(), ceiling);
                }
            }
            Engine::Unzip(unzip) => {
                // `ceiling` is the incremental remaining aggregate room.
                // While still sniffing (no inner sink, nothing emitted by
                // this stream yet) clamp the pending inner `max_output`
                // to it; once an inner sink is active it is capped
                // incrementally via `cap_remaining` below instead.
                if matches!(unzip.state, UnzipState::Sniff(_)) {
                    unzip.max_output = unzip.max_output.min(ceiling);
                }
                match &mut unzip.state {
                    UnzipState::Gzip(gunzip) => {
                        if let Some(sink) = gunzip.sink.as_mut() {
                            cap(sink, ceiling);
                        }
                        if let Some(decoder) = gunzip.decoder.as_mut() {
                            cap(decoder.get_mut(), ceiling);
                        }
                    }
                    UnzipState::Inflate(dec) => cap(dec.bounded_mut(), ceiling),
                    UnzipState::Sniff(_) => {}
                }
            }
        }
    }

    fn push_accounted(&mut self, chunk: &[u8]) -> Result<Vec<u8>, NodeCoreError> {
        self.apply_output_ceiling();
        if self.kind.is_encoder() {
            self.total_in = self.total_in.saturating_add(chunk.len());
            // Deflate-family encoders emit through their own internal
            // buffering (no forced `Z_SYNC_FLUSH`), matching Node. The
            // Rust Brotli writer, however, buffers all input until an
            // explicit flush, so Brotli streams flush on a 16 KiB cadence
            // to surface output before `finish` (a Brotli flush is its
            // native streaming operation, not a deflate sync flush).
            if self.kind == ZlibStreamKind::BrotliCompress {
                self.since_emit = self.since_emit.saturating_add(chunk.len());
                let mut out = self.feed_encoder(chunk)?;
                if out.is_empty() && self.since_emit >= 16 * 1024 {
                    out.extend(self.flush_encoder_kind(FlushCompress::Sync)?);
                }
                if !out.is_empty() {
                    self.since_emit = 0;
                }
                return Ok(out);
            }
            return self.feed_encoder(chunk);
        }
        self.feed_decoder(chunk)
    }

    fn feed_encoder(&mut self, chunk: &[u8]) -> Result<Vec<u8>, NodeCoreError> {
        let total_in = self.total_in;
        match &mut self.engine {
            Engine::Manual(enc) => feed_slices(enc.as_mut(), chunk, total_in),
            Engine::BrotliCompress(enc) => feed_slices(enc.as_mut(), chunk, total_in),
            Engine::ZstdCompress(enc) => feed_slices(enc.as_mut(), chunk, total_in),
            _ => Err(NodeCoreError::InvalidInput {
                reason: "zlib stream in invalid state",
            }),
        }
    }

    fn flush_encoder_kind(&mut self, flush: FlushCompress) -> Result<Vec<u8>, NodeCoreError> {
        let total_in = self.total_in;
        match &mut self.engine {
            Engine::Manual(enc) => {
                enc.bounded_mut().total_in = total_in;
                enc.flush_kind(flush).map_err(map_codec_error)?;
                if let Some(limit) = enc.bounded_mut().limit_error() {
                    return Err(limit);
                }
                Ok(enc.bounded_mut().take_buf())
            }
            Engine::BrotliCompress(enc) => flush_writer(enc.as_mut(), total_in),
            Engine::ZstdCompress(enc) => flush_writer(enc.as_mut(), total_in),
            _ => Ok(Vec::new()),
        }
    }

    fn feed_decoder(&mut self, chunk: &[u8]) -> Result<Vec<u8>, NodeCoreError> {
        self.total_in = self.total_in.saturating_add(chunk.len());
        let total_in = self.total_in;
        match &mut self.engine {
            Engine::Gunzip(dec) => dec.push(chunk, total_in),
            Engine::ManualInflate(dec) => feed_slices(dec.as_mut(), chunk, total_in),
            Engine::Unzip(dec) => dec.push(chunk, total_in),
            Engine::BrotliDecompress(dec) => feed_slices(dec.as_mut(), chunk, total_in),
            Engine::ZstdDecompress(dec) => feed_slices(dec.as_mut(), chunk, total_in),
            _ => Err(NodeCoreError::InvalidInput {
                reason: "zlib stream in invalid state",
            }),
        }
    }

    /// Emits a sync flush (`Z_SYNC_FLUSH` / Brotli flush) from an encoder.
    ///
    /// Decompressors flush only already-decoded pending bytes.
    pub fn flush_sync(&mut self) -> Result<Vec<u8>, NodeCoreError> {
        self.flush_kind(2)
    }

    /// Flushes with an explicit Node flush constant kind.
    ///
    /// Deflate-family encoders honour `Z_NO_FLUSH` (0), `Z_PARTIAL_FLUSH` (1),
    /// `Z_SYNC_FLUSH` (2), `Z_FULL_FLUSH` (3), and `Z_BLOCK` (5, mapped to a
    /// partial flush). Brotli and Zstd streams map the flush kinds onto their
    /// native flush operation. `Z_FINISH` (4) is rejected by the JS layer and
    /// never reaches this API from Node-compatible callers.
    pub fn flush_kind(&mut self, kind: i32) -> Result<Vec<u8>, NodeCoreError> {
        if self.poisoned {
            return Err(NodeCoreError::InvalidInput {
                reason: "zlib stream already failed",
            });
        }
        let result = self.flush_inner(kind);
        match &result {
            Ok(out) => {
                self.emitted_total = self.emitted_total.saturating_add(out.len());
            }
            Err(_) => {
                self.poisoned = true;
            }
        }
        result
    }

    fn flush_inner(&mut self, kind: i32) -> Result<Vec<u8>, NodeCoreError> {
        self.apply_output_ceiling();
        let total_in = self.total_in;
        if self.kind.is_encoder() {
            if matches!(
                self.kind,
                ZlibStreamKind::BrotliCompress | ZlibStreamKind::ZstdCompress
            ) && kind == 0
            {
                // `Z_NO_FLUSH` / `BROTLI_OPERATION_PROCESS`: emit nothing.
                return Ok(Vec::new());
            }
            let flush = match kind {
                0 => FlushCompress::None,
                1 => FlushCompress::Partial,
                3 => FlushCompress::Full,
                5 => FlushCompress::Partial,
                _ => FlushCompress::Sync,
            };
            return self.flush_encoder_kind(flush);
        }
        match &mut self.engine {
            Engine::Gunzip(dec) => {
                let mut out = Vec::new();
                dec.flush_pending(total_in, &mut out)?;
                Ok(out)
            }
            Engine::ManualInflate(dec) => flush_writer(dec.as_mut(), total_in),
            Engine::Unzip(dec) => dec.flush(total_in),
            Engine::BrotliDecompress(dec) => flush_writer(dec.as_mut(), total_in),
            Engine::ZstdDecompress(dec) => flush_writer(dec.as_mut(), total_in),
            _ => Ok(Vec::new()),
        }
    }

    /// Finalizes trailers and checksums, returning the tail bytes.
    pub fn finish(mut self) -> Result<Vec<u8>, NodeCoreError> {
        self.apply_output_ceiling();
        if self.poisoned {
            return Err(NodeCoreError::InvalidInput {
                reason: "zlib stream already failed",
            });
        }
        match self.engine {
            Engine::Manual(enc) => finish_encoder(*enc),
            Engine::BrotliCompress(enc) => {
                let mut sink = enc.finish().map_err(map_codec_error)?;
                Ok(sink.take_buf())
            }
            Engine::ZstdCompress(enc) => {
                let mut sink = enc.finish().map_err(map_codec_error)?;
                Ok(sink.take_buf())
            }
            Engine::Gunzip(dec) => dec.finish(),
            Engine::ManualInflate(dec) => finish_decoder(*dec),
            Engine::Unzip(dec) => dec.finish(),
            Engine::BrotliDecompress(mut dec) => {
                dec.close().map_err(map_codec_error)?;
                let out = dec.get_mut().take_buf();
                match dec.into_inner() {
                    Ok(_) => Ok(out),
                    Err(sink) => match sink.limit_error() {
                        Some(limit) => Err(limit),
                        None => Err(NodeCoreError::ZlibBufError {
                            reason: "unexpected end of file",
                        }),
                    },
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
    total_emitted: usize,
    total_zstd_window: usize,
}

impl Default for ZlibStreamTable {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            next_id: 1,
            total_emitted: 0,
            total_zstd_window: 0,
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
        let window = stream.zstd_window_bytes;
        if window > 0 {
            let next = self.total_zstd_window.saturating_add(window);
            if next > MAX_ZSTD_AGGREGATE_WINDOW_BYTES {
                return Err(NodeCoreError::OutputTooLarge {
                    limit: MAX_ZSTD_AGGREGATE_WINDOW_BYTES,
                    actual: Some(next),
                });
            }
            self.total_zstd_window = next;
        }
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

    fn release_stream_accounting(&mut self, stream: &ZlibStream) {
        self.total_emitted = self.total_emitted.saturating_sub(stream.emitted_total());
        self.total_zstd_window = self
            .total_zstd_window
            .saturating_sub(stream.zstd_window_bytes);
    }

    fn forget(&mut self, id: u32) {
        if let Some(stream) = self.entries.remove(&id) {
            self.release_stream_accounting(&stream);
        }
    }

    /// True incremental aggregate room left for the next emission across
    /// all open streams. `total_emitted` already includes every stream's
    /// emitted bytes (including the target stream's), so subtracting the
    /// target stream's own total again would double-count its headroom
    /// and let two streams overshoot the aggregate pre-allocation.
    fn aggregate_remaining(&self) -> usize {
        MAX_ZLIB_AGGREGATE_OUTPUT_BYTES.saturating_sub(self.total_emitted)
    }

    fn aggregate_exceeded(&self) -> bool {
        self.total_emitted >= MAX_ZLIB_AGGREGATE_OUTPUT_BYTES
    }

    /// Feeds `chunk` to `id` and returns emitted bytes.
    pub fn write(&mut self, id: u32, chunk: &[u8]) -> Result<Vec<u8>, NodeCoreError> {
        if self.entries.contains_key(&id) && self.aggregate_exceeded() {
            return Err(NodeCoreError::OutputTooLarge {
                limit: MAX_ZLIB_AGGREGATE_OUTPUT_BYTES,
                actual: Some(self.total_emitted),
            });
        }
        let result = {
            let stream = self
                .entries
                .get_mut(&id)
                .ok_or(NodeCoreError::InvalidInput {
                    reason: "zlib stream is closed",
                })?;
            let remaining = MAX_ZLIB_AGGREGATE_OUTPUT_BYTES.saturating_sub(self.total_emitted);
            if remaining == 0 {
                return Err(NodeCoreError::OutputTooLarge {
                    limit: MAX_ZLIB_AGGREGATE_OUTPUT_BYTES,
                    actual: Some(self.total_emitted),
                });
            }
            stream.output_ceiling = remaining;
            stream.push_chunk(chunk)
        };
        match &result {
            Ok(out) => {
                self.total_emitted = self.total_emitted.saturating_add(out.len());
                if self.aggregate_exceeded() {
                    self.forget(id);
                    return Err(NodeCoreError::OutputTooLarge {
                        limit: MAX_ZLIB_AGGREGATE_OUTPUT_BYTES,
                        actual: Some(self.total_emitted),
                    });
                }
            }
            Err(_) => {
                self.forget(id);
            }
        }
        result
    }

    /// Sync-flushes `id`.
    ///
    /// Encoder and decoder flushes go through `BoundedOut`, so the same
    /// incremental output ceiling and compression-ratio cap as [`Self::write`]
    /// apply. A failed flush removes the handle; the caller must not reuse `id`.
    pub fn flush(&mut self, id: u32) -> Result<Vec<u8>, NodeCoreError> {
        self.flush_kind(id, 2)
    }

    /// Flushes `id` with an explicit Node flush constant kind.
    pub fn flush_kind(&mut self, id: u32, kind: i32) -> Result<Vec<u8>, NodeCoreError> {
        let result = {
            let stream = self
                .entries
                .get_mut(&id)
                .ok_or(NodeCoreError::InvalidInput {
                    reason: "zlib stream is closed",
                })?;
            let remaining = MAX_ZLIB_AGGREGATE_OUTPUT_BYTES.saturating_sub(self.total_emitted);
            if remaining == 0 {
                return Err(NodeCoreError::OutputTooLarge {
                    limit: MAX_ZLIB_AGGREGATE_OUTPUT_BYTES,
                    actual: Some(self.total_emitted),
                });
            }
            stream.output_ceiling = remaining;
            stream.flush_kind(kind)
        };
        match &result {
            Ok(out) => {
                self.total_emitted = self.total_emitted.saturating_add(out.len());
                if self.aggregate_exceeded() {
                    self.forget(id);
                    return Err(NodeCoreError::OutputTooLarge {
                        limit: MAX_ZLIB_AGGREGATE_OUTPUT_BYTES,
                        actual: Some(self.total_emitted),
                    });
                }
            }
            Err(_) => {
                self.forget(id);
            }
        }
        result
    }

    /// Finishes and removes `id`.
    pub fn finish(&mut self, id: u32) -> Result<Vec<u8>, NodeCoreError> {
        let mut stream = self
            .entries
            .remove(&id)
            .ok_or(NodeCoreError::InvalidInput {
                reason: "zlib stream is closed",
            })?;
        // Compute the incremental room before releasing this stream's
        // accounting, so the finish emission is capped at the true
        // remaining aggregate budget.
        let remaining = self.aggregate_remaining();
        self.release_stream_accounting(&stream);
        if remaining == 0 {
            return Err(NodeCoreError::OutputTooLarge {
                limit: MAX_ZLIB_AGGREGATE_OUTPUT_BYTES,
                actual: Some(self.total_emitted),
            });
        }
        stream.output_ceiling = remaining;
        let result = stream.finish();
        if let Ok(out) = &result {
            let _ = out;
        }
        result
    }

    /// Removes `id` if it is still open. Already-closed ids are ignored.
    pub fn destroy(&mut self, id: u32) {
        self.forget(id);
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
            NodeCoreErrorCode::ZlibBufError
        );
        assert_eq!(
            inflate(b"", None).unwrap_err().code(),
            NodeCoreErrorCode::ZlibBufError
        );
        assert_eq!(
            inflate_raw(b"", None).unwrap_err().code(),
            NodeCoreErrorCode::ZlibBufError
        );
        assert_eq!(
            gunzip(b"not-gzip", None).unwrap_err().code(),
            NodeCoreErrorCode::ZlibDataError
        );
        assert_eq!(
            inflate(b"\x78\x9c\xff\xff\xff", None).unwrap_err().code(),
            NodeCoreErrorCode::ZlibDataError
        );
        assert_eq!(
            inflate_raw(b"\xff\xff\xff", None).unwrap_err().code(),
            NodeCoreErrorCode::ZlibDataError
        );
    }

    #[test]
    fn rejects_unterminated_oversized_gzip_fname_header() {
        let mut bad_gz = vec![0x1f, 0x8b, 0x08, 0x08, 0, 0, 0, 0, 0, 0xff];
        bad_gz.resize(MAX_GZIP_HEADER_BYTES + 128, b'A');
        assert_eq!(
            gunzip(&bad_gz, None).unwrap_err().code(),
            NodeCoreErrorCode::ZlibDataError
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
            NodeCoreErrorCode::OutputTooLarge
        );
        assert_eq!(
            inflate(&zl_bomb, Some(1024)).unwrap_err().code(),
            NodeCoreErrorCode::OutputTooLarge
        );
        assert_eq!(
            inflate_raw(&raw_bomb, Some(1024)).unwrap_err().code(),
            NodeCoreErrorCode::OutputTooLarge
        );
        assert_eq!(
            gunzip(&gz_bomb, Some(HARD_MAX_OUTPUT_BYTES + 1))
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::InputTooLarge
        );

        // Legitimate highly compressible payloads round-trip: the ratio
        // guard only engages above a 64 MiB output floor (and only when the
        // caller supplied no explicit `maxOutputLength`).
        assert_eq!(gunzip(&gz_bomb, None).unwrap(), zeros);
        let eight_mib = vec![b'a'; 8 * 1024 * 1024];
        let gz8 = gzip(&eight_mib, Some(9)).unwrap();
        assert_eq!(gunzip(&gz8, None).unwrap(), eight_mib);

        // A `maxOutputLength` above the old 128 MiB hard cap is accepted.
        assert_eq!(gunzip(&gz_bomb, Some(200 * 1024 * 1024)).unwrap(), zeros);

        // Ratio guard (> 64 MiB output and > 1000x expansion, no explicit
        // `maxOutputLength`) rejects 80 MiB of zeros before full output.
        let big_zeros = vec![0u8; 80 * 1024 * 1024];
        let big_gz = gzip(&big_zeros, Some(9)).unwrap();
        assert_eq!(
            gunzip(&big_gz, None).unwrap_err().code(),
            NodeCoreErrorCode::OutputTooLarge
        );
        // With an explicit ceiling the ratio guard is disabled.
        assert_eq!(gunzip(&big_gz, Some(100 * 1024 * 1024)).unwrap(), big_zeros);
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
        let mut payload = Vec::with_capacity(512 * 1024);
        let mut state: u32 = 0x1234_5678;
        for _ in 0..512 * 1024u32 {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            payload.push((state >> 24) as u8);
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
            NodeCoreErrorCode::ZlibBufError
        );
        assert_eq!(
            brotli_decompress(b"not-brotli", None).unwrap_err().code(),
            NodeCoreErrorCode::ZlibDataError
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
            NodeCoreErrorCode::ZlibDataError
        );
        let opts = ZlibStreamOptions {
            level: Some(3),
            lgwin: Some(23),
            ..ZlibStreamOptions::default()
        };
        let mut enc = ZlibStream::new(ZlibStreamKind::ZstdCompress, opts.clone()).unwrap();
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
                NodeCoreErrorCode::OutputTooLarge
                    | NodeCoreErrorCode::InputTooLarge
                    | NodeCoreErrorCode::InvalidInput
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
        assert_eq!(err.code(), NodeCoreErrorCode::OutputTooLarge);

        let mut enc = ZlibStream::new(ZlibStreamKind::Gzip, ZlibStreamOptions::default()).unwrap();
        let too_big = vec![0u8; MAX_INPUT_BYTES + 1];
        assert_eq!(
            enc.push_chunk(&too_big).unwrap_err().code(),
            NodeCoreErrorCode::InputTooLarge
        );
    }

    #[test]
    fn streaming_ratio_bomb_trips_before_full_output() {
        // The ratio guard engages only above the 64 MiB output floor.
        let zeros = vec![0u8; 80 * 1024 * 1024];
        let gz = gzip(&zeros, Some(9)).unwrap();
        let mut dec =
            ZlibStream::new(ZlibStreamKind::Gunzip, ZlibStreamOptions::default()).unwrap();
        let err = dec.push_chunk(&gz).unwrap_err();
        match err {
            NodeCoreError::OutputTooLarge { limit, .. } => {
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
            NodeCoreErrorCode::ZlibBufError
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
        assert!(
            matches!(
                finish_err,
                Some(NodeCoreErrorCode::ZlibBufError | NodeCoreErrorCode::ZlibDataError)
            ),
            "truncated brotli must fail closed with a zlib code, got {finish_err:?}"
        );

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
    fn brotli_and_zstd_with_consumed_report_real_consumed_bytes() {
        let payload = b"hello world hello world hello world";
        let brotli = brotli_compress(payload, None, None).unwrap();
        let mut brotli_trailing = brotli.clone();
        brotli_trailing.extend_from_slice(b"12345678");
        let (out, consumed) = brotli_decompress_with_consumed(&brotli_trailing, None).unwrap();
        assert_eq!(out, payload);
        assert_eq!(consumed, brotli.len());

        let zstd = zstd_compress(payload, None).unwrap();
        let mut zstd_trailing = zstd.clone();
        zstd_trailing.extend_from_slice(b"12345678");
        let (out, consumed) = zstd_decompress_with_consumed(&zstd_trailing, None, None).unwrap();
        assert_eq!(out, payload);
        assert_eq!(consumed, zstd.len());
        // Concatenated frames still decode fully with a summed count.
        let second = zstd_compress(b"!", None).unwrap();
        let mut multi = zstd.clone();
        multi.extend_from_slice(&second);
        multi.extend_from_slice(b"12345678");
        let (out, consumed) = zstd_decompress_with_consumed(&multi, None, None).unwrap();
        assert_eq!(out, b"hello world hello world hello world!");
        assert_eq!(consumed, zstd.len() + second.len());
    }

    #[test]
    fn zstd_trailing_partial_magic_prefix_is_consumed() {
        // Node v26.14.0 (probed): after a completed frame, a 1..=3 byte
        // strict prefix of the standard (`28 b5 2f fd`) or skippable
        // (`(50..=5f) 2a 4d 18`) magic succeeds and is counted in
        // bytesWritten; non-magic trailing garbage is excluded; a
        // complete magic with truncated header/body errors, as does a
        // partial magic with no completed frame.
        let payload = b"hello world hello world";
        let frame = zstd_compress(payload, None).unwrap();
        for tail in [
            vec![0x28u8],
            vec![0x28, 0xb5],
            vec![0x28, 0xb5, 0x2f],
            vec![0x50],
            vec![0x50, 0x2a],
            vec![0x50, 0x2a, 0x4d],
            vec![0x5f, 0x2a, 0x4d],
        ] {
            let mut input = frame.clone();
            input.extend_from_slice(&tail);
            let (out, consumed) = zstd_decompress_with_consumed(&input, None, None).unwrap();
            assert_eq!(out, payload, "tail {tail:?}");
            assert_eq!(consumed, frame.len() + tail.len(), "tail {tail:?}");
        }
        for tail in [vec![0u8, 0, 0, 0], b"12345678".to_vec(), vec![0x28, 0x00]] {
            let mut input = frame.clone();
            input.extend_from_slice(&tail);
            let (out, consumed) = zstd_decompress_with_consumed(&input, None, None).unwrap();
            assert_eq!(out, payload, "tail {tail:?}");
            assert_eq!(consumed, frame.len(), "tail {tail:?}");
        }
        for tail in [
            vec![0x28u8, 0xb5, 0x2f, 0xfd],
            vec![0x28, 0xb5, 0x2f, 0xfd, 0x00],
            vec![0x50, 0x2a, 0x4d, 0x18],
        ] {
            let mut input = frame.clone();
            input.extend_from_slice(&tail);
            assert_eq!(
                zstd_decompress_with_consumed(&input, None, None)
                    .unwrap_err()
                    .code(),
                NodeCoreErrorCode::ZlibBufError,
                "tail {tail:?}",
            );
        }
        // No completed frame: a partial magic alone still errors.
        assert_eq!(
            zstd_decompress_with_consumed(&[0x28], None, None)
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::ZlibBufError
        );
        assert_eq!(
            zstd_decompress_with_consumed(&[0x50], None, None)
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::ZlibBufError
        );
    }

    #[test]
    fn aggregate_budget_caps_two_streams_preallocation() {
        // Two streams share one aggregate budget. After a stream has
        // emitted some bytes, the next emission must be capped at the
        // true remaining room (`MAX - total_emitted`), not at
        // `MAX - (total_emitted - emitted)` — the latter double-counts
        // this stream's own emissions and overshoots pre-allocation.
        let payload = vec![b'a'; 64 * 1024];
        let compressed = deflate(&payload, Some(9)).unwrap();
        let mut table = ZlibStreamTable::default();
        let id = table
            .create(ZlibStreamKind::Inflate, ZlibStreamOptions::default())
            .unwrap();
        let mut fed = 0usize;
        let mut emitted = 0usize;
        for chunk in compressed.chunks(16) {
            emitted += table.write(id, chunk).unwrap().len();
            fed += chunk.len();
            if emitted > 0 {
                break;
            }
        }
        assert!(emitted > 0, "first chunks emitted nothing");
        assert!(fed < compressed.len(), "stream finished before test setup");
        // Simulate other streams occupying the budget to within ten
        // bytes of the aggregate ceiling (without allocating 1 GiB).
        table.total_emitted = MAX_ZLIB_AGGREGATE_OUTPUT_BYTES - 10;
        let err = table.write(id, &compressed[fed..]).unwrap_err();
        assert_eq!(err.code(), NodeCoreErrorCode::OutputTooLarge);
        assert!(table.total_emitted <= MAX_ZLIB_AGGREGATE_OUTPUT_BYTES);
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
    fn split_header_then_two_members_same_chunk_no_further_push() {
        // Header of member 1 split across pushes, then members 2 and 3
        // arrive in the SAME chunk as the rest of member 1, with no
        // further chunk before finish(): all three payloads must decode
        // (the buffered-header drain must not return early on empty
        // `rest` with members stranded in the header buffer).
        let m1 = gzip(b"member-one-payload", None).unwrap();
        let m2 = gzip(b"member-two-payload", None).unwrap();
        let m3 = gzip(b"member-three-payload", None).unwrap();
        let mut chunk2 = m1[5..].to_vec();
        chunk2.extend_from_slice(&m2);
        chunk2.extend_from_slice(&m3);
        let mut dec =
            ZlibStream::new(ZlibStreamKind::Gunzip, ZlibStreamOptions::default()).unwrap();
        let mut out = dec.push_chunk(&m1[..5]).unwrap();
        out.extend(dec.push_chunk(&chunk2).unwrap());
        out.extend(dec.finish().unwrap());
        assert_eq!(
            out,
            b"member-one-payloadmember-two-payloadmember-three-payload"
        );
    }

    #[test]
    fn split_header_then_5000_empty_members_same_chunk() {
        // Header of member 1 split across pushes, then 5,000 empty
        // members in chunk 2: must complete in O(N) (no per-member
        // copy of the remaining tail, no recursion/stack overflow).
        let empty = gzip(b"", None).unwrap();
        assert!(empty.len() > 5, "empty member too short to split header");
        let mut chunk2 = Vec::with_capacity(empty.len() * 5001);
        chunk2.extend_from_slice(&empty[5..]);
        for _ in 0..5000 {
            chunk2.extend_from_slice(&empty);
        }
        let mut dec =
            ZlibStream::new(ZlibStreamKind::Gunzip, ZlibStreamOptions::default()).unwrap();
        let mut out = dec.push_chunk(&empty[..5]).unwrap();
        out.extend(dec.push_chunk(&chunk2).unwrap());
        out.extend(dec.finish().unwrap());
        assert!(out.is_empty(), "empty members must decode to nothing");
    }

    #[test]
    fn fragmented_long_gzip_header_one_byte_at_a_time_is_linear() {
        // Regression test for the former O(N^2) header re-parse: a
        // ~48 KiB FNAME+FCOMMENT header (~50 KiB total, under the
        // 64 KiB cap) fed one byte at a time must decode linearly,
        // and an over-limit FNAME must fail closed as soon as the
        // header crosses `MAX_GZIP_HEADER_BYTES`.
        let payload = b"fragmented long header payload fragmented long header payload";
        let plain = gzip(payload, None).unwrap();

        let make_stream = |name_len: usize, comment_len: usize| {
            let mut stream = vec![0x1f, 0x8b, 8, 0x18, 0, 0, 0, 0, 0, 3];
            stream.resize(stream.len() + name_len, b'n');
            stream.push(0);
            stream.resize(stream.len() + comment_len, b'c');
            stream.push(0);
            stream.extend_from_slice(&plain[10..]);
            stream
        };

        let custom = make_stream(24 * 1024, 24 * 1024);
        let header_len = custom.len() - (plain.len() - 10);
        assert!(
            header_len > 48 * 1024 && header_len < MAX_GZIP_HEADER_BYTES,
            "test header should be ~50 KiB under the cap, got {header_len}"
        );
        let mut dec = GunzipStream::new(DEFAULT_MAX_OUTPUT_BYTES, false, false);
        let mut out = Vec::new();
        for (i, byte) in custom.iter().enumerate() {
            out.extend(dec.push(&[*byte], i + 1).unwrap());
        }
        out.extend(dec.finish().unwrap());
        assert_eq!(out, payload);

        // Over-limit FNAME (no terminating NUL): pushes before the
        // cap succeed, and reaching the cap still incomplete fails
        // closed immediately (completion would exceed it).
        let mut bad = vec![0x1f, 0x8b, 8, 0x08, 0, 0, 0, 0, 0, 3];
        bad.resize(MAX_GZIP_HEADER_BYTES + 128, b'A');
        let mut dec = GunzipStream::new(DEFAULT_MAX_OUTPUT_BYTES, false, false);
        let mut error_at = None;
        let mut error = None;
        for (i, byte) in bad.iter().enumerate() {
            match dec.push(&[*byte], i + 1) {
                Ok(_) => {}
                Err(err) => {
                    error_at = Some(i);
                    error = Some(err);
                    break;
                }
            }
        }
        assert_eq!(
            error_at,
            Some(MAX_GZIP_HEADER_BYTES - 1),
            "oversized header must fail at the cap, while still incomplete"
        );
        assert_eq!(
            error.unwrap().code(),
            NodeCoreErrorCode::InvalidInput,
            "oversized header must fail closed with InvalidInput"
        );
    }

    #[test]
    fn oversized_second_member_header_fails_closed_non_strict() {
        // Reviewer R4 blocker: a header-limit failure on a second
        // member must propagate fail-closed even when trailing data
        // is not rejected — never treated as ignored trailing garbage.
        let first = gzip(b"first member", None).unwrap();
        let mut oversized = vec![0x1f, 0x8b, 8, 0x08, 0, 0, 0, 0, 0, 3];
        oversized.resize(MAX_GZIP_HEADER_BYTES + 128, b'A');
        let mut both = first.clone();
        both.extend_from_slice(&oversized);
        let mut dec = ZlibStream::new(
            ZlibStreamKind::Gunzip,
            ZlibStreamOptions {
                reject_trailing: false,
                ..ZlibStreamOptions::default()
            },
        )
        .unwrap();
        let err = dec.push_chunk(&both).unwrap_err();
        assert!(
            matches!(
                err,
                NodeCoreError::InvalidInput {
                    reason: "gzip header exceeds limit"
                }
            ),
            "oversized 2nd-member header must fail closed, got {err:?}"
        );

        // Same failure when the oversized header arrives in a later
        // chunk after the valid member completed in an earlier push.
        let mut dec = ZlibStream::new(
            ZlibStreamKind::Gunzip,
            ZlibStreamOptions {
                reject_trailing: false,
                ..ZlibStreamOptions::default()
            },
        )
        .unwrap();
        dec.push_chunk(&first).unwrap();
        let err = dec.push_chunk(&oversized).unwrap_err();
        assert!(
            matches!(
                err,
                NodeCoreError::InvalidInput {
                    reason: "gzip header exceeds limit"
                }
            ),
            "oversized 2nd-member header chunk must fail closed, got {err:?}"
        );
    }

    #[test]
    fn trailing_garbage_then_valid_member_later_chunk_stays_ignored() {
        // Non-strict (Node `node:zlib`): corrupt trailing bytes after
        // a member are terminal — a valid gzip member in a later
        // chunk stays ignored rather than resynchronizing.
        let first = gzip(b"keep", None).unwrap();
        let second = gzip(b"must be ignored", None).unwrap();
        let mut dec = ZlibStream::new(
            ZlibStreamKind::Gunzip,
            ZlibStreamOptions {
                reject_trailing: false,
                ..ZlibStreamOptions::default()
            },
        )
        .unwrap();
        let mut with_garbage = first.clone();
        with_garbage.extend_from_slice(b"garbage!");
        let mut out = dec.push_chunk(&with_garbage).unwrap();
        out.extend(dec.push_chunk(&second).unwrap());
        out.extend(dec.push_chunk(b"more garbage").unwrap());
        out.extend(dec.finish().unwrap());
        assert_eq!(out, b"keep");
    }

    #[test]
    fn gzip_header_parser_failed_state_stays_failed() {
        // Sec L1: after a feed error the parser is `Failed`, so a
        // later feed fails closed instead of reporting `Complete(0)`
        // (which would hand a bogus empty header to the decoder).
        let mut parser = GzipHeaderParser::new();
        assert_eq!(parser.feed(&[0x00]), Err(HeaderParseError::Corrupt));
        assert!(matches!(parser.state, GzipHeaderState::Failed));
        assert_eq!(
            parser.feed(&[0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3]),
            Err(HeaderParseError::Corrupt)
        );
    }

    #[test]
    fn strict_gunzip_rejects_second_concatenated_member() {
        // WHATWG Compression §3: a gzip `DecompressionStream`
        // decodes exactly one member, so a concatenated second
        // member is trailing data (`InvalidInput`), in the same
        // chunk or a later one.
        let strict = ZlibStreamOptions {
            reject_trailing: true,
            ..ZlibStreamOptions::default()
        };
        let member = gzip(b"one-member-only", None).unwrap();
        let mut both = member.clone();
        both.extend_from_slice(&member);

        let mut dec = ZlibStream::new(ZlibStreamKind::Gunzip, strict.clone()).unwrap();
        let push_result = dec.push_chunk(&both);
        let err = match push_result {
            Err(err) => err,
            Ok(_) => dec
                .finish()
                .expect_err("strict gzip second member must fail"),
        };
        assert_eq!(err.code(), NodeCoreErrorCode::InvalidInput);

        let mut dec = ZlibStream::new(ZlibStreamKind::Gunzip, strict).unwrap();
        dec.push_chunk(&member).unwrap();
        let push_result = dec.push_chunk(&member);
        let err = match push_result {
            Err(err) => err,
            Ok(_) => dec
                .finish()
                .expect_err("strict gzip second member chunk must fail"),
        };
        assert_eq!(err.code(), NodeCoreErrorCode::InvalidInput);
    }

    #[test]
    fn non_strict_many_empty_members_decode_iteratively() {
        // 5,000 concatenated empty members in a single push must
        // decode in O(N) without per-member recursion (the former
        // recursive `push_owned` path overflowed the stack here)
        // and without copying the remaining tail per member.
        let empty = gzip(b"", None).unwrap();
        let mut both = Vec::with_capacity(empty.len() * 5000);
        for _ in 0..5000 {
            both.extend_from_slice(&empty);
        }
        let mut dec =
            ZlibStream::new(ZlibStreamKind::Gunzip, ZlibStreamOptions::default()).unwrap();
        let out = dec.push_chunk(&both).unwrap();
        let tail = dec.finish().unwrap();
        assert!(out.is_empty(), "empty members must decode to nothing");
        assert!(tail.is_empty(), "empty members must decode to nothing");

        // The same concatenation split at a member boundary AND
        // mid-header across pushes still decodes fully.
        let mut dec =
            ZlibStream::new(ZlibStreamKind::Gunzip, ZlibStreamOptions::default()).unwrap();
        let mut split = dec.push_chunk(&both[..both.len() / 2 - 3]).unwrap();
        split.extend(dec.push_chunk(&both[both.len() / 2 - 3..]).unwrap());
        split.extend(dec.finish().unwrap());
        assert!(split.is_empty(), "split members must decode to nothing");
    }

    #[test]
    fn strict_trailing_rejects_garbage_after_stream_end() {
        let payload = b"strict trailing payload strict trailing payload";
        let strict = ZlibStreamOptions {
            reject_trailing: true,
            ..ZlibStreamOptions::default()
        };
        // gzip: trailing garbage in the same chunk, a later chunk, and a
        // lone partial header byte all fail; under WHATWG strict mode
        // a second gzip member is trailing data too (exactly one).
        let gz = gzip(payload, None).unwrap();
        let mut with_tail = gz.clone();
        with_tail.extend_from_slice(b"garbage!");
        let mut dec = ZlibStream::new(ZlibStreamKind::Gunzip, strict.clone()).unwrap();
        let push_result = dec.push_chunk(&with_tail);
        let err = match push_result {
            Err(err) => err,
            Ok(_) => dec.finish().expect_err("strict gzip trailing must fail"),
        };
        assert_eq!(err.code(), NodeCoreErrorCode::InvalidInput);

        let mut dec = ZlibStream::new(ZlibStreamKind::Gunzip, strict.clone()).unwrap();
        dec.push_chunk(&gz).unwrap();
        let push_result = dec.push_chunk(b"x");
        let err = match push_result {
            Err(err) => err,
            Ok(_) => dec
                .finish()
                .expect_err("strict gzip trailing byte must fail"),
        };
        assert_eq!(err.code(), NodeCoreErrorCode::InvalidInput);

        let mut dec = ZlibStream::new(ZlibStreamKind::Gunzip, strict.clone()).unwrap();
        dec.push_chunk(&gz).unwrap();
        let push_result = dec.push_chunk(&[0x1f]);
        let err = match push_result {
            Err(err) => err,
            Ok(_) => dec
                .finish()
                .expect_err("strict gzip trailing header byte must fail"),
        };
        assert_eq!(err.code(), NodeCoreErrorCode::InvalidInput);

        // WHATWG `DecompressionStream("gzip")` permits strictly one
        // gzip member: a second valid member in the same chunk is
        // trailing data, not a concatenation to decode.
        let mut two_members = gz.clone();
        two_members.extend_from_slice(&gzip(payload, None).unwrap());
        let mut dec = ZlibStream::new(ZlibStreamKind::Gunzip, strict.clone()).unwrap();
        let push_result = dec.push_chunk(&two_members);
        let err = match push_result {
            Err(err) => err,
            Ok(_) => dec
                .finish()
                .expect_err("strict gzip second member must fail"),
        };
        assert_eq!(err.code(), NodeCoreErrorCode::InvalidInput);

        // The second member in a later chunk fails the same way.
        let mut dec = ZlibStream::new(ZlibStreamKind::Gunzip, strict.clone()).unwrap();
        dec.push_chunk(&gz).unwrap();
        let push_result = dec.push_chunk(&gzip(payload, None).unwrap());
        let err = match push_result {
            Err(err) => err,
            Ok(_) => dec
                .finish()
                .expect_err("strict gzip second member chunk must fail"),
        };
        assert_eq!(err.code(), NodeCoreErrorCode::InvalidInput);

        // zlib and raw deflate: trailing bytes after stream end fail.
        for (enc_kind, dec_kind, compressed) in [
            (
                ZlibStreamKind::Deflate,
                ZlibStreamKind::Inflate,
                deflate(payload, None).unwrap(),
            ),
            (
                ZlibStreamKind::DeflateRaw,
                ZlibStreamKind::InflateRaw,
                deflate_raw(payload, None).unwrap(),
            ),
        ] {
            let _ = enc_kind;
            let mut tailed = compressed.clone();
            tailed.extend_from_slice(&[9, 9, 9]);
            let mut dec = ZlibStream::new(dec_kind, strict.clone()).unwrap();
            dec.push_chunk(&tailed).unwrap();
            assert_eq!(
                dec.finish().unwrap_err().code(),
                NodeCoreErrorCode::ZlibDataError,
                "strict trailing must fail for {dec_kind:?}"
            );
            // Non-strict streams keep Node semantics: trailing bytes are
            // ignored and the payload still round-trips.
            let mut lax = ZlibStream::new(dec_kind, ZlibStreamOptions::default()).unwrap();
            let mut out = lax.push_chunk(&tailed).unwrap();
            out.extend(lax.finish().unwrap());
            assert_eq!(out, payload);
            // Truncated input still fails closed under strict mode.
            let cut = &compressed[..compressed.len() - 1];
            let mut trunc = ZlibStream::new(dec_kind, strict.clone()).unwrap();
            trunc.push_chunk(cut).unwrap();
            assert!(
                trunc.finish().is_err(),
                "truncated strict stream must fail for {dec_kind:?}"
            );
        }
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
            NodeCoreErrorCode::ZlibBufError
        );

        let mut truncated_zlib =
            ZlibStream::new(ZlibStreamKind::Unzip, ZlibStreamOptions::default()).unwrap();
        truncated_zlib.push_chunk(&[0x78]).unwrap();
        assert_eq!(
            truncated_zlib.finish().unwrap_err().code(),
            NodeCoreErrorCode::ZlibBufError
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

        // Compressor streams ignore `maxOutputLength` (Node semantics): the
        // same payload compresses fully despite a tiny supplied ceiling.
        let capped = table
            .create(
                ZlibStreamKind::Gzip,
                ZlibStreamOptions {
                    max_output: Some(12),
                    ..ZlibStreamOptions::default()
                },
            )
            .unwrap();
        let mut compressed = table.write(capped, payload).unwrap();
        compressed.extend(table.write(capped, payload).unwrap());
        compressed.extend(table.finish(capped).unwrap());
        let mut expected = payload.to_vec();
        expected.extend_from_slice(payload);
        assert_eq!(gunzip(&compressed, None).unwrap(), expected);
    }

    #[test]
    fn dictionary_round_trips_and_missing_dictionary_is_z_need_dict() {
        let dictionary = b"hello world dictionary ".repeat(4);
        let payload = b"hello world dictionary hello hello".repeat(4);
        let compressed = deflate_with(
            &payload,
            CompressOptions {
                dictionary: Some(dictionary.clone()),
                ..CompressOptions::default()
            },
        )
        .unwrap();
        assert_eq!(compressed[1] & 0x20, 0x20, "FDICT bit must be set");
        assert_eq!(
            inflate_with(
                &compressed,
                InflateOptions {
                    dictionary: Some(dictionary.clone()),
                    ..InflateOptions::default()
                },
            )
            .unwrap(),
            payload
        );
        assert_eq!(
            inflate(&compressed, None).unwrap_err().code(),
            NodeCoreErrorCode::ZlibNeedDict
        );
        // A wrong dictionary is rejected by its Adler-32 header check.
        assert_eq!(
            inflate_with(
                &compressed,
                InflateOptions {
                    dictionary: Some(b"a different dictionary entirely".to_vec()),
                    ..InflateOptions::default()
                },
            )
            .unwrap_err()
            .code(),
            NodeCoreErrorCode::ZlibDataError
        );
    }

    #[test]
    fn window_bits_changes_zlib_cmf_header() {
        let payload = b"hello hello hello hello";
        let wb9 = deflate_with(
            payload,
            CompressOptions {
                window_bits: Some(9),
                ..CompressOptions::default()
            },
        )
        .unwrap();
        assert_eq!(wb9[0], 0x18);
        assert_eq!(inflate(&wb9, None).unwrap(), payload);
        let wb15 = deflate_with(
            payload,
            CompressOptions {
                window_bits: Some(15),
                ..CompressOptions::default()
            },
        )
        .unwrap();
        assert_eq!(wb15[0], 0x78);
    }

    #[test]
    fn flush_kinds_are_distinct_and_round_trip() {
        let block = b"flush-kind payload flush-kind payload ".repeat(64);
        let render = |kind: i32| {
            let mut enc =
                ZlibStream::new(ZlibStreamKind::Deflate, ZlibStreamOptions::default()).unwrap();
            let mut out = enc.push_chunk(&block).unwrap();
            out.extend(enc.flush_kind(kind).unwrap());
            out.extend(enc.push_chunk(&block).unwrap());
            out.extend(enc.finish().unwrap());
            out
        };
        let sync = render(2);
        let full = render(3);
        let none = render(0);
        assert_ne!(sync, full, "Z_FULL_FLUSH must reset compressor history");
        assert_ne!(sync, none, "Z_SYNC_FLUSH must emit a sync marker");
        assert_eq!(
            inflate(&sync, None).unwrap(),
            [block.clone(), block.clone()].concat()
        );
        assert_eq!(
            inflate(&full, None).unwrap(),
            [block.clone(), block.clone()].concat()
        );
        assert_eq!(
            inflate(&none, None).unwrap(),
            [block.clone(), block].concat()
        );
    }

    #[test]
    fn zstd_negative_levels_and_one_shot_compress_output_cap() {
        let payload = b"zstd fast level payload".repeat(8);
        let compressed = zstd_compress(&payload, Some(-5)).unwrap();
        assert_eq!(zstd_decompress(&compressed, None, None).unwrap(), payload);
        assert!(
            zstd_compress(&payload, Some(-131072)).is_ok(),
            "minimum zstd level must be accepted"
        );
        assert_eq!(
            gzip_with(
                b"hello world hello world",
                CompressOptions {
                    max_output: Some(8),
                    ..CompressOptions::default()
                },
            )
            .unwrap_err()
            .code(),
            NodeCoreErrorCode::OutputTooLarge
        );
    }
}
