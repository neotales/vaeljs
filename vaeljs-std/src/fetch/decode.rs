//! Incremental HTTP `Content-Encoding` decompression (`gzip`, `x-gzip`,
//! `deflate`, `br`, `identity`, and stacked encodings) with strict decoded-size,
//! wire-size, header-size, expansion-ratio, and Brotli allocator bounds.

use std::ops::{Index, IndexMut, Range};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use brotli::{
    Allocator, BrotliDecompressStream, BrotliResult, BrotliState, HuffmanCode, SliceWrapper,
    SliceWrapperMut,
};
use flate2::{Crc, Decompress, FlushDecompress, Status};

use crate::fetch::error::FetchError;
use crate::fetch::stream::RawWireReader;
use crate::fetch::types::FetchMemoryBudget;

const MAX_CONTENT_ENCODING_LAYERS: usize = 4;
const MAX_GZIP_HEADER_BYTES: usize = 64 * 1024;
const MAX_GZIP_MEMBERS: usize = 256;
const MAX_DEFLATE_REPLAY_BYTES: usize = 4096;
const DECODE_EXPANSION_FLOOR_BYTES: usize = 1024 * 1024;
const MAX_DECODE_EXPANSION_RATIO: usize = 1000;
const INTERMEDIATE_BUF_HIGH_WATER: usize = 16 * 1024;
const STAGE_SLICE_BYTES: usize = 16 * 1024;
const MAX_BROTLI_ALLOC_BYTES: usize = 20 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ContentCoding {
    Gzip,
    Deflate,
    Brotli,
}

/// Parses `Content-Encoding` header(s) into the ordered decode stack
/// (outermost wire layer first).
///
/// Unknown codings pass through un-decoded (`Ok(None)`) per WHATWG Fetch so
/// custom application encodings are preserved rather than half-decoded.
/// More than [`MAX_CONTENT_ENCODING_LAYERS`] non-identity layers fail closed.
pub(crate) fn parse_content_encodings(
    headers: &[(String, String)],
    redacted_url: &str,
) -> Result<Option<Vec<ContentCoding>>, FetchError> {
    let mut codings = Vec::new();
    for (name, value) in headers {
        if !name.eq_ignore_ascii_case("content-encoding") {
            continue;
        }
        for raw_token in value.split(',') {
            let token = raw_token.trim_matches(|c| c == ' ' || c == '\t');
            if token.is_empty() || token.eq_ignore_ascii_case("identity") {
                continue;
            }
            if codings.len() >= MAX_CONTENT_ENCODING_LAYERS {
                return Err(FetchError::Network {
                    url: redacted_url.to_owned(),
                    reason: "too many stacked Content-Encoding layers",
                });
            }
            if token.eq_ignore_ascii_case("gzip") || token.eq_ignore_ascii_case("x-gzip") {
                codings.push(ContentCoding::Gzip);
            } else if token.eq_ignore_ascii_case("deflate") {
                codings.push(ContentCoding::Deflate);
            } else if token.eq_ignore_ascii_case("br") {
                codings.push(ContentCoding::Brotli);
            } else {
                return Ok(None);
            }
        }
    }
    if codings.is_empty() {
        return Ok(None);
    }
    // RFC 9110 § 8.4: codings are listed in the order applied; decode outermost first.
    codings.reverse();
    Ok(Some(codings))
}

/// Like [`parse_content_encodings`], but unknown tokens fail closed.
///
/// `identity` is ignored. Used by buffered `vael:fetch`, which must not return
/// compressed bytes as if they were the entity body.
pub(crate) fn parse_content_encodings_strict(
    headers: &[(String, String)],
    redacted_url: &str,
) -> Result<Option<Vec<ContentCoding>>, FetchError> {
    let mut codings = Vec::new();
    for (name, value) in headers {
        if !name.eq_ignore_ascii_case("content-encoding") {
            continue;
        }
        for raw_token in value.split(',') {
            let token = raw_token.trim_matches(|c| c == ' ' || c == '\t');
            if token.is_empty() || token.eq_ignore_ascii_case("identity") {
                continue;
            }
            if codings.len() >= MAX_CONTENT_ENCODING_LAYERS {
                return Err(FetchError::Network {
                    url: redacted_url.to_owned(),
                    reason: "too many stacked Content-Encoding layers",
                });
            }
            if token.eq_ignore_ascii_case("gzip") || token.eq_ignore_ascii_case("x-gzip") {
                codings.push(ContentCoding::Gzip);
            } else if token.eq_ignore_ascii_case("deflate") {
                codings.push(ContentCoding::Deflate);
            } else if token.eq_ignore_ascii_case("br") {
                codings.push(ContentCoding::Brotli);
            } else {
                return Err(FetchError::Network {
                    url: redacted_url.to_owned(),
                    reason: "unsupported Content-Encoding",
                });
            }
        }
    }
    if codings.is_empty() {
        return Ok(None);
    }
    codings.reverse();
    Ok(Some(codings))
}

/// Decodes a fully buffered body with the same caps as the streaming pipeline.
#[allow(dead_code)]
pub(crate) fn decode_buffered_body(
    codings: &[ContentCoding],
    wire: Vec<u8>,
    max_response_bytes: usize,
    redacted_url: String,
) -> Result<Vec<u8>, FetchError> {
    let mut pipeline =
        ContentDecoderPipeline::new(codings, wire, max_response_bytes, redacted_url, None)?;
    let mut out = Vec::new();
    loop {
        let (chunk, done) = pipeline.drain_with_eof(true, 64 * 1024)?;
        out.extend_from_slice(&chunk);
        if done {
            return Ok(out);
        }
        if chunk.is_empty() {
            return Err(FetchError::Network {
                url: pipeline.redacted_url.clone(),
                reason: "truncated encoded HTTP response body",
            });
        }
    }
}

#[must_use]
pub(crate) fn wire_limit_for_decoded(max_response_bytes: usize) -> usize {
    // Allow modest compression container framing overhead above `max_response_bytes`
    // (e.g. a 25-byte gzip envelope on a tiny `max_response_bytes = 20` limit).
    let framing_slack = (max_response_bytes / 16384).saturating_add(64 * 1024);
    max_response_bytes.saturating_add(framing_slack)
}

#[must_use]
fn brotli_budget_for_decoded(max_response_bytes: usize) -> usize {
    max_response_bytes
        .saturating_mul(2)
        .saturating_add(1024 * 1024)
        .min(MAX_BROTLI_ALLOC_BYTES)
}

#[derive(Clone, Copy)]
struct StageStep {
    consumed: usize,
    produced: usize,
    finished: bool,
}

#[derive(Clone, Copy, Debug)]
enum StageError {
    Network(&'static str),
    MemoryBudgetExceeded(usize),
    SharedMemoryBudgetExceeded,
}

#[derive(Clone, Copy)]
enum GzipHeaderPhase {
    Fixed { len: u8 },
    ExtraLen { have_lo: bool, lo: u8 },
    ExtraData { remaining: usize },
    Name,
    Comment,
    HeaderCrc { have_lo: bool, lo: u8 },
}

struct GzipHeaderProgress {
    phase: GzipHeaderPhase,
    flg: u8,
    crc: Crc,
    bytes_seen: usize,
}

impl GzipHeaderProgress {
    fn new() -> Self {
        Self {
            phase: GzipHeaderPhase::Fixed { len: 0 },
            flg: 0,
            crc: Crc::new(),
            bytes_seen: 0,
        }
    }

    fn reset(&mut self) {
        self.phase = GzipHeaderPhase::Fixed { len: 0 };
        self.flg = 0;
        self.crc.reset();
        self.bytes_seen = 0;
    }

    fn next_phase_after(completed_stage: u8, flg: u8) -> Option<GzipHeaderPhase> {
        if completed_stage < 1 && (flg & 0x04) != 0 {
            return Some(GzipHeaderPhase::ExtraLen {
                have_lo: false,
                lo: 0,
            });
        }
        if completed_stage < 2 && (flg & 0x08) != 0 {
            return Some(GzipHeaderPhase::Name);
        }
        if completed_stage < 3 && (flg & 0x10) != 0 {
            return Some(GzipHeaderPhase::Comment);
        }
        if completed_stage < 4 && (flg & 0x02) != 0 {
            return Some(GzipHeaderPhase::HeaderCrc {
                have_lo: false,
                lo: 0,
            });
        }
        None
    }

    /// Incrementally advances gzip header parsing without re-scanning or copying
    /// trailing bytes. Returns `(bytes_consumed, header_finished)`.
    fn step(&mut self, input: &[u8]) -> Result<(usize, bool), StageError> {
        let mut pos = 0usize;
        while pos < input.len() {
            match self.phase {
                GzipHeaderPhase::Fixed { mut len } => {
                    let start = pos;
                    while len < 10 && pos < input.len() {
                        let b = input[pos];
                        match len {
                            0 if b != 0x1f => {
                                return Err(StageError::Network("invalid gzip header"));
                            }
                            1 if b != 0x8b => {
                                return Err(StageError::Network("invalid gzip header"));
                            }
                            2 if b != 8 => return Err(StageError::Network("invalid gzip header")),
                            3 => {
                                if (b & 0xe0) != 0 {
                                    return Err(StageError::Network("invalid gzip header"));
                                }
                                self.flg = b;
                            }
                            _ => {}
                        }
                        pos += 1;
                        len += 1;
                    }
                    let taken = pos - start;
                    self.crc.update(&input[start..pos]);
                    self.bytes_seen += taken;
                    if len < 10 {
                        self.phase = GzipHeaderPhase::Fixed { len };
                        return Ok((pos, false));
                    }
                    match Self::next_phase_after(0, self.flg) {
                        Some(next) => self.phase = next,
                        None => return Ok((pos, true)),
                    }
                }
                GzipHeaderPhase::ExtraLen { have_lo, lo } => {
                    if self.bytes_seen >= MAX_GZIP_HEADER_BYTES {
                        return Err(StageError::Network("gzip header exceeds limit"));
                    }
                    let b = input[pos];
                    pos += 1;
                    self.crc.update(&[b]);
                    self.bytes_seen += 1;
                    if !have_lo {
                        self.phase = GzipHeaderPhase::ExtraLen {
                            have_lo: true,
                            lo: b,
                        };
                    } else {
                        let xlen = usize::from(u16::from_le_bytes([lo, b]));
                        if self.bytes_seen.saturating_add(xlen) > MAX_GZIP_HEADER_BYTES {
                            return Err(StageError::Network("gzip header exceeds limit"));
                        }
                        if xlen == 0 {
                            match Self::next_phase_after(1, self.flg) {
                                Some(next) => self.phase = next,
                                None => return Ok((pos, true)),
                            }
                        } else {
                            self.phase = GzipHeaderPhase::ExtraData { remaining: xlen };
                        }
                    }
                }
                GzipHeaderPhase::ExtraData { remaining } => {
                    let avail = input.len() - pos;
                    let take = remaining.min(avail);
                    if take > 0 {
                        self.crc.update(&input[pos..pos + take]);
                        pos += take;
                        self.bytes_seen += take;
                    }
                    let rem = remaining - take;
                    if rem > 0 {
                        self.phase = GzipHeaderPhase::ExtraData { remaining: rem };
                        return Ok((pos, false));
                    }
                    match Self::next_phase_after(1, self.flg) {
                        Some(next) => self.phase = next,
                        None => return Ok((pos, true)),
                    }
                }
                GzipHeaderPhase::Name | GzipHeaderPhase::Comment => {
                    let stage_idx = if matches!(self.phase, GzipHeaderPhase::Name) {
                        2
                    } else {
                        3
                    };
                    let rem_in = &input[pos..];
                    if let Some(rel_nul) = rem_in.iter().position(|&b| b == 0) {
                        let take = rel_nul + 1;
                        if self.bytes_seen.saturating_add(take) > MAX_GZIP_HEADER_BYTES {
                            return Err(StageError::Network("gzip header exceeds limit"));
                        }
                        self.crc.update(&rem_in[..take]);
                        pos += take;
                        self.bytes_seen += take;
                        match Self::next_phase_after(stage_idx, self.flg) {
                            Some(next) => self.phase = next,
                            None => return Ok((pos, true)),
                        }
                    } else {
                        if self.bytes_seen.saturating_add(rem_in.len()) >= MAX_GZIP_HEADER_BYTES {
                            return Err(StageError::Network("gzip header exceeds limit"));
                        }
                        self.crc.update(rem_in);
                        pos += rem_in.len();
                        self.bytes_seen += rem_in.len();
                        return Ok((pos, false));
                    }
                }
                GzipHeaderPhase::HeaderCrc { have_lo, lo } => {
                    if self.bytes_seen >= MAX_GZIP_HEADER_BYTES {
                        return Err(StageError::Network("gzip header exceeds limit"));
                    }
                    let b = input[pos];
                    pos += 1;
                    self.bytes_seen += 1;
                    if !have_lo {
                        self.phase = GzipHeaderPhase::HeaderCrc {
                            have_lo: true,
                            lo: b,
                        };
                    } else {
                        let stored = u16::from_le_bytes([lo, b]);
                        let computed = (self.crc.sum() & 0xffff) as u16;
                        if stored != computed {
                            return Err(StageError::Network("corrupt gzip header CRC"));
                        }
                        return Ok((pos, true));
                    }
                }
            }
        }
        Ok((pos, false))
    }
}

enum GzipPhase {
    Header,
    Body,
    Trailer,
}

struct GzipStage {
    has_pending_output: bool,
    phase: GzipPhase,
    header: GzipHeaderProgress,
    decomp: Box<Decompress>,
    crc: Crc,
    trailer: [u8; 8],
    trailer_len: u8,
    member_count: usize,
    saw_bytes: bool,
}

impl GzipStage {
    fn new() -> Self {
        Self {
            has_pending_output: false,
            phase: GzipPhase::Header,
            header: GzipHeaderProgress::new(),
            decomp: Box::new(Decompress::new(false)),
            crc: Crc::new(),
            trailer: [0u8; 8],
            trailer_len: 0,
            member_count: 0,
            saw_bytes: false,
        }
    }

    fn step(
        &mut self,
        input: &[u8],
        output: &mut [u8],
        is_eof: bool,
    ) -> Result<StageStep, StageError> {
        let mut in_pos = 0usize;
        let mut out_pos = 0usize;

        loop {
            match self.phase {
                GzipPhase::Header => {
                    let rem_in = &input[in_pos..];
                    if !rem_in.is_empty() {
                        self.saw_bytes = true;
                    }
                    if rem_in.is_empty() {
                        if self.header.bytes_seen == 0 {
                            if is_eof {
                                if !self.saw_bytes || self.member_count > 0 {
                                    return Ok(StageStep {
                                        consumed: in_pos,
                                        produced: out_pos,
                                        finished: true,
                                    });
                                }
                                return Err(StageError::Network("truncated gzip stream"));
                            }
                            return Ok(StageStep {
                                consumed: in_pos,
                                produced: out_pos,
                                finished: false,
                            });
                        }
                        if is_eof {
                            return Err(StageError::Network("truncated gzip header"));
                        }
                        return Ok(StageStep {
                            consumed: in_pos,
                            produced: out_pos,
                            finished: false,
                        });
                    }

                    let (consumed_hdr, done_hdr) = self.header.step(rem_in)?;
                    in_pos += consumed_hdr;
                    if done_hdr {
                        if self.member_count >= MAX_GZIP_MEMBERS {
                            return Err(StageError::Network("gzip member count exceeds limit"));
                        }
                        self.member_count += 1;
                        self.decomp.reset(false);
                        self.crc.reset();
                        self.phase = GzipPhase::Body;
                    } else if is_eof && in_pos == input.len() {
                        return Err(StageError::Network("truncated gzip header"));
                    } else {
                        return Ok(StageStep {
                            consumed: in_pos,
                            produced: out_pos,
                            finished: false,
                        });
                    }
                }
                GzipPhase::Body => {
                    let rem_in = &input[in_pos..];
                    let rem_out = &mut output[out_pos..];
                    if rem_out.is_empty() {
                        return Ok(StageStep {
                            consumed: in_pos,
                            produced: out_pos,
                            finished: false,
                        });
                    }
                    // Pending inflater output must drain on empty non-EOF
                    // input; only skip stepping when nothing is pending.
                    if rem_in.is_empty() && !is_eof && !self.has_pending_output {
                        return Ok(StageStep {
                            consumed: in_pos,
                            produced: out_pos,
                            finished: false,
                        });
                    }

                    let flush = if is_eof && rem_in.is_empty() {
                        FlushDecompress::Finish
                    } else {
                        FlushDecompress::None
                    };
                    let before_in = self.decomp.total_in();
                    let before_out = self.decomp.total_out();
                    let status = self
                        .decomp
                        .decompress(rem_in, rem_out, flush)
                        .map_err(|_| StageError::Network("corrupt gzip deflate payload"))?;
                    let consumed_now = (self.decomp.total_in() - before_in) as usize;
                    let produced_now = (self.decomp.total_out() - before_out) as usize;
                    if produced_now > 0 {
                        self.crc.update(&rem_out[..produced_now]);
                    }
                    in_pos += consumed_now;
                    out_pos += produced_now;

                    match status {
                        Status::StreamEnd => {
                            self.trailer_len = 0;
                            self.phase = GzipPhase::Trailer;
                        }
                        Status::Ok | Status::BufError => {
                            if is_eof && in_pos == input.len() && produced_now == 0 {
                                return Err(StageError::Network("truncated gzip stream"));
                            }
                            if out_pos == output.len()
                                || (in_pos == input.len() && !is_eof)
                                || (consumed_now == 0 && produced_now == 0)
                            {
                                return Ok(StageStep {
                                    consumed: in_pos,
                                    produced: out_pos,
                                    finished: false,
                                });
                            }
                        }
                    }
                }
                GzipPhase::Trailer => {
                    let rem_in = &input[in_pos..];
                    let have = usize::from(self.trailer_len);
                    let need = 8usize.saturating_sub(have);
                    let take = need.min(rem_in.len());
                    if take > 0 {
                        self.trailer[have..have + take].copy_from_slice(&rem_in[..take]);
                        self.trailer_len += take as u8;
                        in_pos += take;
                    }
                    if self.trailer_len < 8 {
                        if is_eof && in_pos == input.len() {
                            return Err(StageError::Network("truncated gzip trailer"));
                        }
                        return Ok(StageStep {
                            consumed: in_pos,
                            produced: out_pos,
                            finished: false,
                        });
                    }
                    let expected_crc = u32::from_le_bytes([
                        self.trailer[0],
                        self.trailer[1],
                        self.trailer[2],
                        self.trailer[3],
                    ]);
                    let expected_isize = u32::from_le_bytes([
                        self.trailer[4],
                        self.trailer[5],
                        self.trailer[6],
                        self.trailer[7],
                    ]);
                    if self.crc.sum() != expected_crc || self.crc.amount() != expected_isize {
                        return Err(StageError::Network(
                            "corrupt gzip trailer checksum or length",
                        ));
                    }
                    self.header.reset();
                    self.phase = GzipPhase::Header;
                }
            }
        }
    }
}

fn looks_like_zlib_header(cmf: u8, flg: u8) -> bool {
    (cmf & 0x0f) == 8
        && (cmf >> 4) <= 7
        && (u16::from(cmf) * 256 + u16::from(flg)).is_multiple_of(31)
        && (flg & 0x20) == 0
}

enum DeflateMode {
    Sniff {
        buf: Vec<u8>,
    },
    TrialZlib {
        decomp: Box<Decompress>,
        replay: Vec<u8>,
    },
    Zlib(Box<Decompress>),
    Raw {
        decomp: Box<Decompress>,
        replay: Vec<u8>,
        replay_pos: usize,
    },
    Done,
}

struct DeflateStage {
    mode: DeflateMode,
    has_pending_output: bool,
}

impl DeflateStage {
    fn new() -> Self {
        Self {
            mode: DeflateMode::Sniff { buf: Vec::new() },
            has_pending_output: false,
        }
    }

    fn finish_or_reject_trailing(
        &mut self,
        in_pos: usize,
        input_len: usize,
        out_pos: usize,
    ) -> Result<StageStep, StageError> {
        if in_pos < input_len {
            return Err(StageError::Network("trailing bytes after deflate stream"));
        }
        self.mode = DeflateMode::Done;
        Ok(StageStep {
            consumed: in_pos,
            produced: out_pos,
            finished: true,
        })
    }

    fn step(
        &mut self,
        input: &[u8],
        output: &mut [u8],
        is_eof: bool,
    ) -> Result<StageStep, StageError> {
        let mut in_pos = 0usize;
        let mut out_pos = 0usize;

        loop {
            match &mut self.mode {
                DeflateMode::Done => {
                    if !input[in_pos..].is_empty() {
                        return Err(StageError::Network("trailing bytes after deflate stream"));
                    }
                    return Ok(StageStep {
                        consumed: in_pos,
                        produced: out_pos,
                        finished: true,
                    });
                }
                DeflateMode::Sniff { buf } => {
                    let rem_in = &input[in_pos..];
                    let need = 2usize.saturating_sub(buf.len());
                    let take = need.min(rem_in.len());
                    buf.extend_from_slice(&rem_in[..take]);
                    in_pos += take;

                    if buf.is_empty() {
                        if is_eof {
                            self.mode = DeflateMode::Done;
                            return Ok(StageStep {
                                consumed: in_pos,
                                produced: out_pos,
                                finished: true,
                            });
                        }
                        return Ok(StageStep {
                            consumed: in_pos,
                            produced: out_pos,
                            finished: false,
                        });
                    }
                    if buf.len() == 1 {
                        if is_eof {
                            let replay = std::mem::take(buf);
                            self.mode = DeflateMode::Raw {
                                decomp: Box::new(Decompress::new(false)),
                                replay,
                                replay_pos: 0,
                            };
                            continue;
                        }
                        return Ok(StageStep {
                            consumed: in_pos,
                            produced: out_pos,
                            finished: false,
                        });
                    }
                    let replay = std::mem::take(buf);
                    if looks_like_zlib_header(replay[0], replay[1]) {
                        self.mode = DeflateMode::TrialZlib {
                            decomp: Box::new(Decompress::new(true)),
                            replay,
                        };
                        let DeflateMode::TrialZlib { decomp, replay } = &mut self.mode else {
                            unreachable!();
                        };
                        let rem_out = &mut output[out_pos..];
                        if rem_out.is_empty() {
                            return Ok(StageStep {
                                consumed: in_pos,
                                produced: out_pos,
                                finished: false,
                            });
                        }
                        let before_in = decomp.total_in();
                        let before_out = decomp.total_out();
                        match decomp.decompress(replay, rem_out, FlushDecompress::None) {
                            Ok(status) => {
                                let c = (decomp.total_in() - before_in) as usize;
                                let p = (decomp.total_out() - before_out) as usize;
                                out_pos += p;
                                if c < replay.len() {
                                    let saved = std::mem::take(replay);
                                    self.mode = DeflateMode::Raw {
                                        decomp: Box::new(Decompress::new(false)),
                                        replay: saved,
                                        replay_pos: 0,
                                    };
                                    out_pos = 0;
                                    continue;
                                }
                                if status == Status::StreamEnd {
                                    return self.finish_or_reject_trailing(
                                        in_pos,
                                        input.len(),
                                        out_pos,
                                    );
                                }
                                if p > 0 {
                                    let d =
                                        std::mem::replace(decomp, Box::new(Decompress::new(true)));
                                    self.mode = DeflateMode::Zlib(d);
                                }
                            }
                            Err(_) => {
                                let saved = std::mem::take(replay);
                                self.mode = DeflateMode::Raw {
                                    decomp: Box::new(Decompress::new(false)),
                                    replay: saved,
                                    replay_pos: 0,
                                };
                                out_pos = 0;
                            }
                        }
                    } else {
                        self.mode = DeflateMode::Raw {
                            decomp: Box::new(Decompress::new(false)),
                            replay,
                            replay_pos: 0,
                        };
                    }
                }
                DeflateMode::TrialZlib { decomp, replay } => {
                    let rem_in = &input[in_pos..];
                    let rem_out = &mut output[out_pos..];
                    if rem_out.is_empty() {
                        return Ok(StageStep {
                            consumed: in_pos,
                            produced: out_pos,
                            finished: false,
                        });
                    }
                    if rem_in.is_empty() && !is_eof && !self.has_pending_output {
                        return Ok(StageStep {
                            consumed: in_pos,
                            produced: out_pos,
                            finished: false,
                        });
                    }
                    let flush = if is_eof && rem_in.is_empty() {
                        FlushDecompress::Finish
                    } else {
                        FlushDecompress::None
                    };
                    let before_in = decomp.total_in();
                    let before_out = decomp.total_out();
                    match decomp.decompress(rem_in, rem_out, flush) {
                        Ok(status) => {
                            let c = (decomp.total_in() - before_in) as usize;
                            let p = (decomp.total_out() - before_out) as usize;
                            if p > 0 {
                                in_pos += c;
                                out_pos += p;
                                if status == Status::StreamEnd {
                                    return self.finish_or_reject_trailing(
                                        in_pos,
                                        input.len(),
                                        out_pos,
                                    );
                                }
                                let d = std::mem::replace(decomp, Box::new(Decompress::new(true)));
                                self.mode = DeflateMode::Zlib(d);
                                if out_pos == output.len() || (in_pos == input.len() && !is_eof) {
                                    return Ok(StageStep {
                                        consumed: in_pos,
                                        produced: out_pos,
                                        finished: false,
                                    });
                                }
                                continue;
                            }
                            if status == Status::StreamEnd {
                                in_pos += c;
                                return self.finish_or_reject_trailing(
                                    in_pos,
                                    input.len(),
                                    out_pos,
                                );
                            }
                            if replay.len().saturating_add(c) <= MAX_DEFLATE_REPLAY_BYTES {
                                replay.extend_from_slice(&rem_in[..c]);
                                in_pos += c;
                                if is_eof && in_pos == input.len() {
                                    let saved = std::mem::take(replay);
                                    self.mode = DeflateMode::Raw {
                                        decomp: Box::new(Decompress::new(false)),
                                        replay: saved,
                                        replay_pos: 0,
                                    };
                                    continue;
                                }
                                if c == 0 {
                                    return Ok(StageStep {
                                        consumed: in_pos,
                                        produced: out_pos,
                                        finished: false,
                                    });
                                }
                            } else {
                                in_pos += c;
                                let d = std::mem::replace(decomp, Box::new(Decompress::new(true)));
                                self.mode = DeflateMode::Zlib(d);
                            }
                        }
                        Err(_) => {
                            let saved = std::mem::take(replay);
                            self.mode = DeflateMode::Raw {
                                decomp: Box::new(Decompress::new(false)),
                                replay: saved,
                                replay_pos: 0,
                            };
                        }
                    }
                }
                DeflateMode::Zlib(decomp) => {
                    let rem_in = &input[in_pos..];
                    let rem_out = &mut output[out_pos..];
                    if rem_out.is_empty()
                        || (rem_in.is_empty() && !is_eof && !self.has_pending_output)
                    {
                        return Ok(StageStep {
                            consumed: in_pos,
                            produced: out_pos,
                            finished: false,
                        });
                    }
                    let flush = if is_eof && rem_in.is_empty() {
                        FlushDecompress::Finish
                    } else {
                        FlushDecompress::None
                    };
                    let before_in = decomp.total_in();
                    let before_out = decomp.total_out();
                    let status = decomp
                        .decompress(rem_in, rem_out, flush)
                        .map_err(|_| StageError::Network("corrupt zlib deflate stream"))?;
                    let c = (decomp.total_in() - before_in) as usize;
                    let p = (decomp.total_out() - before_out) as usize;
                    in_pos += c;
                    out_pos += p;
                    match status {
                        Status::StreamEnd => {
                            return self.finish_or_reject_trailing(in_pos, input.len(), out_pos);
                        }
                        Status::Ok | Status::BufError => {
                            if is_eof && in_pos == input.len() && p == 0 {
                                return Err(StageError::Network("truncated zlib deflate stream"));
                            }
                            if out_pos == output.len()
                                || (in_pos == input.len() && !is_eof)
                                || (c == 0 && p == 0)
                            {
                                return Ok(StageStep {
                                    consumed: in_pos,
                                    produced: out_pos,
                                    finished: false,
                                });
                            }
                        }
                    }
                }
                DeflateMode::Raw {
                    decomp,
                    replay,
                    replay_pos,
                } => {
                    let rem_out = &mut output[out_pos..];
                    if rem_out.is_empty() {
                        return Ok(StageStep {
                            consumed: in_pos,
                            produced: out_pos,
                            finished: false,
                        });
                    }
                    if *replay_pos < replay.len() {
                        let rep_slice = &replay[*replay_pos..];
                        let before_in = decomp.total_in();
                        let before_out = decomp.total_out();
                        let status = decomp
                            .decompress(rep_slice, rem_out, FlushDecompress::None)
                            .map_err(|_| StageError::Network("corrupt deflate stream"))?;
                        let c = (decomp.total_in() - before_in) as usize;
                        let p = (decomp.total_out() - before_out) as usize;
                        *replay_pos += c;
                        out_pos += p;
                        let replay_rem = *replay_pos < replay.len();
                        if !replay_rem {
                            replay.clear();
                            *replay_pos = 0;
                        }
                        if status == Status::StreamEnd {
                            if replay_rem || in_pos < input.len() {
                                return Err(StageError::Network(
                                    "trailing bytes after deflate stream",
                                ));
                            }
                            self.mode = DeflateMode::Done;
                            return Ok(StageStep {
                                consumed: in_pos,
                                produced: out_pos,
                                finished: true,
                            });
                        }
                        if out_pos == output.len() {
                            return Ok(StageStep {
                                consumed: in_pos,
                                produced: out_pos,
                                finished: false,
                            });
                        }
                        if c == 0 && p == 0 && replay_rem {
                            return Err(StageError::Network("corrupt deflate stream"));
                        }
                        continue;
                    }

                    let rem_in = &input[in_pos..];
                    if rem_in.is_empty() && !is_eof && !self.has_pending_output {
                        return Ok(StageStep {
                            consumed: in_pos,
                            produced: out_pos,
                            finished: false,
                        });
                    }
                    let flush = if is_eof && rem_in.is_empty() {
                        FlushDecompress::Finish
                    } else {
                        FlushDecompress::None
                    };
                    let before_in = decomp.total_in();
                    let before_out = decomp.total_out();
                    let status = decomp
                        .decompress(rem_in, rem_out, flush)
                        .map_err(|_| StageError::Network("corrupt deflate stream"))?;
                    let c = (decomp.total_in() - before_in) as usize;
                    let p = (decomp.total_out() - before_out) as usize;
                    in_pos += c;
                    out_pos += p;
                    match status {
                        Status::StreamEnd => {
                            return self.finish_or_reject_trailing(in_pos, input.len(), out_pos);
                        }
                        Status::Ok | Status::BufError => {
                            if is_eof && in_pos == input.len() && p == 0 {
                                return Err(StageError::Network("truncated deflate stream"));
                            }
                            if out_pos == output.len()
                                || (in_pos == input.len() && !is_eof)
                                || (c == 0 && p == 0)
                            {
                                return Ok(StageStep {
                                    consumed: in_pos,
                                    produced: out_pos,
                                    finished: false,
                                });
                            }
                        }
                    }
                }
            }
        }
    }
}

pub(crate) struct BudgetedBrotliShared {
    live_bytes: AtomicUsize,
    peak_bytes: AtomicUsize,
    max_bytes: usize,
    local_overflowed: AtomicBool,
    external_overflowed: AtomicBool,
    external_budget: Option<Arc<dyn FetchMemoryBudget>>,
}

impl BudgetedBrotliShared {
    pub(crate) fn new(
        max_bytes: usize,
        external_budget: Option<Arc<dyn FetchMemoryBudget>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            live_bytes: AtomicUsize::new(0),
            peak_bytes: AtomicUsize::new(0),
            max_bytes,
            local_overflowed: AtomicBool::new(false),
            external_overflowed: AtomicBool::new(false),
            external_budget,
        })
    }

    fn record_peak(&self, live: usize) {
        let mut peak = self.peak_bytes.load(Ordering::Acquire);
        while live > peak {
            match self.peak_bytes.compare_exchange_weak(
                peak,
                live,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => peak = actual,
            }
        }
    }
}

struct BudgetedBrotliCell<T> {
    data: Box<[T]>,
    bytes: usize,
    shared: Option<Arc<BudgetedBrotliShared>>,
}

impl<T> Default for BudgetedBrotliCell<T> {
    fn default() -> Self {
        Self {
            data: Vec::new().into_boxed_slice(),
            bytes: 0,
            shared: None,
        }
    }
}

impl<T> Drop for BudgetedBrotliCell<T> {
    fn drop(&mut self) {
        // Deallocate the owned cell storage before returning reservation credit
        // so competing readers cannot allocate against headroom still held here.
        self.data = Vec::new().into_boxed_slice();
        if self.bytes > 0
            && let Some(shared) = &self.shared
        {
            if let Some(ext) = &shared.external_budget {
                ext.release(self.bytes);
            }
            shared.live_bytes.fetch_sub(self.bytes, Ordering::AcqRel);
            self.bytes = 0;
        }
    }
}

impl<T> SliceWrapper<T> for BudgetedBrotliCell<T> {
    fn slice(&self) -> &[T] {
        &self.data
    }
}

impl<T> SliceWrapperMut<T> for BudgetedBrotliCell<T> {
    fn slice_mut(&mut self) -> &mut [T] {
        &mut self.data
    }
}

impl<T> Index<usize> for BudgetedBrotliCell<T> {
    type Output = T;
    fn index(&self, index: usize) -> &T {
        &self.data[index]
    }
}

impl<T> IndexMut<usize> for BudgetedBrotliCell<T> {
    fn index_mut(&mut self, index: usize) -> &mut T {
        &mut self.data[index]
    }
}

impl<T> Index<Range<usize>> for BudgetedBrotliCell<T> {
    type Output = [T];
    fn index(&self, index: Range<usize>) -> &[T] {
        &self.data[index]
    }
}

impl<T> IndexMut<Range<usize>> for BudgetedBrotliCell<T> {
    fn index_mut(&mut self, index: Range<usize>) -> &mut [T] {
        &mut self.data[index]
    }
}

struct BudgetedBrotliAlloc<T: Clone> {
    default_value: T,
    shared: Arc<BudgetedBrotliShared>,
}

impl<T: Clone> BudgetedBrotliAlloc<T> {
    fn new(default_value: T, shared: Arc<BudgetedBrotliShared>) -> Self {
        Self {
            default_value,
            shared,
        }
    }
}

impl<T: Clone> Allocator<T> for BudgetedBrotliAlloc<T> {
    type AllocatedMemory = BudgetedBrotliCell<T>;

    fn alloc_cell(&mut self, len: usize) -> Self::AllocatedMemory {
        if len == 0 {
            return BudgetedBrotliCell::default();
        }
        let Some(bytes) = len.checked_mul(std::mem::size_of::<T>()) else {
            self.shared.local_overflowed.store(true, Ordering::Release);
            return BudgetedBrotliCell::default();
        };
        let mut cur = self.shared.live_bytes.load(Ordering::Acquire);
        loop {
            let Some(next) = cur.checked_add(bytes) else {
                self.shared.local_overflowed.store(true, Ordering::Release);
                return BudgetedBrotliCell::default();
            };
            if next > self.shared.max_bytes {
                self.shared.local_overflowed.store(true, Ordering::Release);
                return BudgetedBrotliCell::default();
            }
            match self.shared.live_bytes.compare_exchange_weak(
                cur,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    self.shared.record_peak(next);
                    break;
                }
                Err(actual) => cur = actual,
            }
        }
        if let Some(ext) = &self.shared.external_budget
            && !ext.try_reserve(bytes)
        {
            self.shared.live_bytes.fetch_sub(bytes, Ordering::AcqRel);
            self.shared
                .external_overflowed
                .store(true, Ordering::Release);
            return BudgetedBrotliCell::default();
        }
        let mut v = Vec::new();
        if v.try_reserve_exact(len).is_err() {
            if let Some(ext) = &self.shared.external_budget {
                ext.release(bytes);
            }
            self.shared.live_bytes.fetch_sub(bytes, Ordering::AcqRel);
            self.shared.local_overflowed.store(true, Ordering::Release);
            return BudgetedBrotliCell::default();
        }
        v.resize(len, self.default_value.clone());
        BudgetedBrotliCell {
            data: v.into_boxed_slice(),
            bytes,
            shared: Some(Arc::clone(&self.shared)),
        }
    }

    fn free_cell(&mut self, data: Self::AllocatedMemory) {
        drop(data);
    }
}

struct BrotliStage {
    state: Box<
        BrotliState<
            BudgetedBrotliAlloc<u8>,
            BudgetedBrotliAlloc<u32>,
            BudgetedBrotliAlloc<HuffmanCode>,
        >,
    >,
    alloc_shared: Arc<BudgetedBrotliShared>,
    total_out: usize,
    finished: bool,
    saw_input: bool,
    has_pending_output: bool,
}

impl BrotliStage {
    fn new(alloc_shared: Arc<BudgetedBrotliShared>) -> Self {
        let alloc_u8 = BudgetedBrotliAlloc::new(0u8, Arc::clone(&alloc_shared));
        let alloc_u32 = BudgetedBrotliAlloc::new(0u32, Arc::clone(&alloc_shared));
        let alloc_hc =
            BudgetedBrotliAlloc::new(HuffmanCode { bits: 2, value: 1 }, Arc::clone(&alloc_shared));
        // RFC 7932 standard window (<= 24 bits / 16 MiB); large-window RFC 7932+ is disabled.
        let state = Box::new(BrotliState::new_strict(alloc_u8, alloc_u32, alloc_hc));
        Self {
            state,
            alloc_shared,
            total_out: 0,
            finished: false,
            saw_input: false,
            has_pending_output: false,
        }
    }

    fn step(
        &mut self,
        input: &[u8],
        output: &mut [u8],
        is_eof: bool,
    ) -> Result<StageStep, StageError> {
        if !input.is_empty() {
            self.saw_input = true;
        }
        if self.finished {
            if !input.is_empty() {
                return Err(StageError::Network("trailing bytes after Brotli stream"));
            }
            return Ok(StageStep {
                consumed: 0,
                produced: 0,
                finished: true,
            });
        }
        if !self.saw_input && input.is_empty() && is_eof {
            self.finished = true;
            return Ok(StageStep {
                consumed: 0,
                produced: 0,
                finished: true,
            });
        }

        let mut avail_in = input.len();
        let mut input_offset = 0usize;
        let mut avail_out = output.len();
        let mut output_offset = 0usize;

        let res = BrotliDecompressStream(
            &mut avail_in,
            &mut input_offset,
            input,
            &mut avail_out,
            &mut output_offset,
            output,
            &mut self.total_out,
            &mut self.state,
        );

        match res {
            BrotliResult::ResultFailure => {
                if self
                    .alloc_shared
                    .external_overflowed
                    .load(Ordering::Acquire)
                {
                    return Err(StageError::SharedMemoryBudgetExceeded);
                }
                if self.alloc_shared.local_overflowed.load(Ordering::Acquire) {
                    return Err(StageError::MemoryBudgetExceeded(
                        self.alloc_shared.max_bytes,
                    ));
                }
                Err(StageError::Network("corrupt Brotli stream"))
            }
            BrotliResult::ResultSuccess => {
                self.has_pending_output = false;
                if input_offset < input.len() {
                    return Err(StageError::Network("trailing bytes after Brotli stream"));
                }
                self.finished = true;
                Ok(StageStep {
                    consumed: input_offset,
                    produced: output_offset,
                    finished: true,
                })
            }
            BrotliResult::NeedsMoreOutput => {
                // The decoder consumed all available input yet still holds
                // buffered decompressed bytes: callers must keep draining
                // with empty input before reading more wire bytes.
                self.has_pending_output = true;
                Ok(StageStep {
                    consumed: input_offset,
                    produced: output_offset,
                    finished: false,
                })
            }
            BrotliResult::NeedsMoreInput => {
                self.has_pending_output = false;
                if is_eof && input_offset == input.len() && output_offset == 0 {
                    return Err(StageError::Network("truncated Brotli stream"));
                }
                Ok(StageStep {
                    consumed: input_offset,
                    produced: output_offset,
                    finished: false,
                })
            }
        }
    }
}

enum DecoderStage {
    Gzip(GzipStage),
    Deflate(DeflateStage),
    Brotli(BrotliStage),
}

impl DecoderStage {
    fn from_coding(coding: ContentCoding, brotli_shared: &Arc<BudgetedBrotliShared>) -> Self {
        match coding {
            ContentCoding::Gzip => Self::Gzip(GzipStage::new()),
            ContentCoding::Deflate => Self::Deflate(DeflateStage::new()),
            ContentCoding::Brotli => Self::Brotli(BrotliStage::new(Arc::clone(brotli_shared))),
        }
    }

    fn step(
        &mut self,
        input: &[u8],
        output: &mut [u8],
        is_eof: bool,
    ) -> Result<StageStep, StageError> {
        let result = match self {
            Self::Gzip(s) => s.step(input, output, is_eof),
            Self::Deflate(s) => s.step(input, output, is_eof),
            Self::Brotli(s) => s.step(input, output, is_eof),
        }?;
        // A step that filled the output buffer without finishing may hold
        // more decompressed bytes internally (Brotli `NeedsMoreOutput`
        // after consuming every input byte, or a flate2 decoder that
        // stopped only because the output slice filled).
        let filled_output =
            !result.finished && !output.is_empty() && result.produced == output.len();
        match self {
            Self::Gzip(s) => s.has_pending_output = filled_output,
            Self::Deflate(s) => s.has_pending_output = filled_output,
            Self::Brotli(s) => {
                if result.finished {
                    s.has_pending_output = false;
                } else if filled_output {
                    s.has_pending_output = true;
                }
            }
        }
        Ok(result)
    }

    fn has_pending_output(&self) -> bool {
        match self {
            Self::Gzip(s) => s.has_pending_output,
            Self::Deflate(s) => s.has_pending_output,
            Self::Brotli(s) => s.has_pending_output,
        }
    }
}

pub(crate) struct ContentDecoderPipeline {
    stages: Vec<DecoderStage>,
    inputs: Vec<Vec<u8>>,
    cursors: Vec<usize>,
    stage_done: Vec<bool>,
    stage_produced: Vec<usize>,
    total_stage_produced: usize,
    max_total_stage_produced: usize,
    bytes_decoded: usize,
    wire_bytes_read: usize,
    max_response_bytes: usize,
    max_wire_bytes: usize,
    redacted_url: String,
}

impl ContentDecoderPipeline {
    pub(crate) fn new(
        codings: &[ContentCoding],
        initial_wire: Vec<u8>,
        max_response_bytes: usize,
        redacted_url: String,
        external_budget: Option<Arc<dyn FetchMemoryBudget>>,
    ) -> Result<Self, FetchError> {
        let max_wire_bytes = wire_limit_for_decoded(max_response_bytes);
        let wire_bytes_read = initial_wire.len();
        if wire_bytes_read > max_wire_bytes {
            return Err(FetchError::BodyTooLarge {
                url: redacted_url,
                limit: max_response_bytes as u64,
            });
        }
        let n = codings.len();
        let brotli_shared = BudgetedBrotliShared::new(
            brotli_budget_for_decoded(max_response_bytes),
            external_budget,
        );
        let stages = codings
            .iter()
            .copied()
            .map(|c| DecoderStage::from_coding(c, &brotli_shared))
            .collect();
        let mut inputs = vec![Vec::new(); n];
        inputs[0] = initial_wire;
        let max_total_stage_produced =
            max_response_bytes.saturating_add(n.saturating_sub(1).saturating_mul(max_wire_bytes));
        Ok(Self {
            stages,
            inputs,
            cursors: vec![0; n],
            stage_done: vec![false; n],
            stage_produced: vec![0; n],
            total_stage_produced: 0,
            max_total_stage_produced,
            bytes_decoded: 0,
            wire_bytes_read,
            max_response_bytes,
            max_wire_bytes,
            redacted_url,
        })
    }

    fn all_stages_and_buffers_finished(&self) -> bool {
        self.stage_done.iter().enumerate().all(|(i, &done)| {
            done && self.cursors[i] >= self.inputs[i].len() && !self.stages[i].has_pending_output()
        })
    }

    /// Returns `true` while any stage still holds unconsumed input bytes, so
    /// callers must keep draining decoded output before reading more wire
    /// bytes from the socket (bounding RAM at O(chunk) for expansion bombs).
    pub(crate) fn has_buffered_input(&self) -> bool {
        self.cursors
            .iter()
            .zip(&self.inputs)
            .any(|(&cursor, input)| cursor < input.len())
    }

    /// Returns `true` while either buffered wire input OR pending decoder
    /// output (e.g. Brotli `NeedsMoreOutput` after `avail_in == 0`) remains,
    /// so callers must drain before the next wire read.
    pub(crate) fn has_pending_work(&self) -> bool {
        self.has_buffered_input() || self.stages.iter().any(DecoderStage::has_pending_output)
    }

    fn map_stage_err(&self, err: StageError) -> FetchError {
        match err {
            StageError::Network(reason) => FetchError::Network {
                url: self.redacted_url.clone(),
                reason,
            },
            StageError::MemoryBudgetExceeded(limit_bytes) => {
                FetchError::DecompressionMemoryExceeded {
                    url: self.redacted_url.clone(),
                    limit_bytes,
                }
            }
            StageError::SharedMemoryBudgetExceeded => {
                FetchError::SharedDecompressionMemoryExceeded {
                    url: self.redacted_url.clone(),
                }
            }
        }
    }

    fn record_stage_output(&mut self, idx: usize, produced: usize) -> Result<(), FetchError> {
        if produced == 0 {
            return Ok(());
        }
        let last = self.stages.len() - 1;
        let stage_limit = if idx == last {
            self.max_response_bytes
        } else {
            self.max_wire_bytes
        };
        let next_stage = self.stage_produced[idx]
            .checked_add(produced)
            .ok_or_else(|| FetchError::BodyTooLarge {
                url: self.redacted_url.clone(),
                limit: self.max_response_bytes as u64,
            })?;
        if next_stage > stage_limit {
            return Err(FetchError::BodyTooLarge {
                url: self.redacted_url.clone(),
                limit: self.max_response_bytes as u64,
            });
        }
        let next_total = self
            .total_stage_produced
            .checked_add(produced)
            .ok_or_else(|| FetchError::BodyTooLarge {
                url: self.redacted_url.clone(),
                limit: self.max_response_bytes as u64,
            })?;
        if next_total > self.max_total_stage_produced {
            return Err(FetchError::BodyTooLarge {
                url: self.redacted_url.clone(),
                limit: self.max_response_bytes as u64,
            });
        }
        let ratio_limit = self
            .wire_bytes_read
            .saturating_mul(MAX_DECODE_EXPANSION_RATIO);
        if next_total > DECODE_EXPANSION_FLOOR_BYTES && next_total > ratio_limit {
            return Err(FetchError::DecompressionRatioExceeded {
                url: self.redacted_url.clone(),
                max_ratio: MAX_DECODE_EXPANSION_RATIO,
                floor_bytes: DECODE_EXPANSION_FLOOR_BYTES,
            });
        }
        self.stage_produced[idx] = next_stage;
        self.total_stage_produced = next_total;
        if idx == last {
            self.bytes_decoded = next_stage;
        }
        Ok(())
    }

    pub(crate) fn read_chunk(
        &mut self,
        raw: &mut RawWireReader,
        max_len: usize,
    ) -> Result<(Vec<u8>, bool), FetchError> {
        let last = self.stages.len() - 1;
        if raw.is_eof() && self.all_stages_and_buffers_finished() {
            raw.close_transport();
            return Ok((Vec::new(), true));
        }

        let rem_decoded = self.max_response_bytes.saturating_sub(self.bytes_decoded);
        // Probe at least 1 byte if already at `max_response_bytes` so we distinguish
        // exact-limit EOF from over-limit overflow (`BodyTooLarge`).
        let target_out = if rem_decoded == 0 {
            1
        } else {
            max_len.min(rem_decoded.saturating_add(1))
        };

        let mut out = Vec::with_capacity(target_out.min(STAGE_SLICE_BYTES));
        let mut scratch = [0u8; STAGE_SLICE_BYTES];

        loop {
            raw.check_cancel_or_deadline()?;
            if crate::fetch::security::bound_is_cancelled() {
                return Err(FetchError::Cancelled);
            }
            let mut progressed = false;

            for idx in (0..self.stages.len()).rev() {
                let avail_len = self.inputs[idx].len().saturating_sub(self.cursors[idx]);
                if self.stage_done[idx] && avail_len == 0 {
                    continue;
                }
                let prev_eof = if idx == 0 {
                    raw.is_eof()
                } else {
                    self.stage_done[idx - 1] && self.cursors[idx - 1] >= self.inputs[idx - 1].len()
                };
                if !self.stage_done[idx]
                    && avail_len == 0
                    && !prev_eof
                    && !self.stages[idx].has_pending_output()
                {
                    continue;
                }

                if idx == last {
                    let room = target_out.saturating_sub(out.len());
                    if room == 0 && !self.stage_done[idx] {
                        continue;
                    }
                    let slice_cap = if self.stage_done[idx] {
                        0
                    } else {
                        room.min(scratch.len())
                    };
                    let input_slice = &self.inputs[idx][self.cursors[idx]..];
                    let step = self.stages[idx]
                        .step(input_slice, &mut scratch[..slice_cap], prev_eof)
                        .map_err(|err| self.map_stage_err(err))?;
                    self.advance_input(idx, step.consumed);
                    if step.produced > 0 {
                        self.record_stage_output(idx, step.produced)?;
                        out.extend_from_slice(&scratch[..step.produced]);
                    }
                    if step.finished {
                        self.stage_done[idx] = true;
                    }
                    if step.consumed > 0 || step.produced > 0 || step.finished {
                        progressed = true;
                    }
                } else {
                    let downstream_avail = self.inputs[idx + 1]
                        .len()
                        .saturating_sub(self.cursors[idx + 1]);
                    if !self.stage_done[idx] && downstream_avail >= INTERMEDIATE_BUF_HIGH_WATER {
                        continue;
                    }
                    let input_slice = &self.inputs[idx][self.cursors[idx]..];
                    let step = self.stages[idx]
                        .step(input_slice, &mut scratch, prev_eof)
                        .map_err(|err| self.map_stage_err(err))?;
                    self.advance_input(idx, step.consumed);
                    if step.produced > 0 {
                        self.record_stage_output(idx, step.produced)?;
                        self.compact_input(idx + 1);
                        self.inputs[idx + 1].extend_from_slice(&scratch[..step.produced]);
                    }
                    if step.finished {
                        self.stage_done[idx] = true;
                    }
                    if step.consumed > 0 || step.produced > 0 || step.finished {
                        progressed = true;
                    }
                }
            }

            if out.len() >= target_out {
                break;
            }
            if raw.is_eof() && self.all_stages_and_buffers_finished() {
                raw.close_transport();
                break;
            }
            if progressed {
                continue;
            }
            if !out.is_empty() && !raw.is_eof() {
                // Deliver decoded bytes already produced without blocking on future wire reads;
                // subsequent read_chunk calls still drain and validate HTTP framing/outer stages.
                break;
            }
            if raw.is_eof() {
                return Err(FetchError::Network {
                    url: self.redacted_url.clone(),
                    reason: "truncated encoded HTTP response body",
                });
            }

            let (wire_chunk, _wire_eof) = raw.read_raw_chunk(STAGE_SLICE_BYTES)?;
            if !wire_chunk.is_empty() {
                self.wire_bytes_read = self
                    .wire_bytes_read
                    .checked_add(wire_chunk.len())
                    .ok_or_else(|| FetchError::BodyTooLarge {
                        url: self.redacted_url.clone(),
                        limit: self.max_response_bytes as u64,
                    })?;
                if self.wire_bytes_read > self.max_wire_bytes {
                    return Err(FetchError::BodyTooLarge {
                        url: self.redacted_url.clone(),
                        limit: self.max_response_bytes as u64,
                    });
                }
                self.compact_input(0);
                self.inputs[0].extend_from_slice(&wire_chunk);
            }
        }

        let eof = raw.is_eof() && self.all_stages_and_buffers_finished();
        if eof {
            raw.close_transport();
        }
        Ok((out, eof))
    }

    /// Appends already-framed wire bytes (caller enforces the wire cap).
    pub(crate) fn push_wire(&mut self, chunk: &[u8]) -> Result<(), FetchError> {
        if chunk.is_empty() {
            return Ok(());
        }
        self.wire_bytes_read = self
            .wire_bytes_read
            .checked_add(chunk.len())
            .ok_or_else(|| FetchError::BodyTooLarge {
                url: self.redacted_url.clone(),
                limit: self.max_response_bytes as u64,
            })?;
        if self.wire_bytes_read > self.max_wire_bytes {
            return Err(FetchError::BodyTooLarge {
                url: self.redacted_url.clone(),
                limit: self.max_response_bytes as u64,
            });
        }
        self.compact_input(0);
        self.inputs[0].extend_from_slice(chunk);
        Ok(())
    }

    /// Drains decoded bytes. `wire_eof` means no further wire bytes will arrive.
    pub(crate) fn drain_with_eof(
        &mut self,
        wire_eof: bool,
        max_len: usize,
    ) -> Result<(Vec<u8>, bool), FetchError> {
        let last = self.stages.len() - 1;
        if wire_eof && self.all_stages_and_buffers_finished() {
            return Ok((Vec::new(), true));
        }
        let rem_decoded = self.max_response_bytes.saturating_sub(self.bytes_decoded);
        let target_out = if rem_decoded == 0 {
            1
        } else {
            max_len.max(1).min(rem_decoded.saturating_add(1))
        };
        let mut out = Vec::new();
        let mut scratch = [0u8; STAGE_SLICE_BYTES];
        let mut spins = 0usize;
        loop {
            if crate::fetch::security::bound_is_cancelled() {
                return Err(FetchError::Cancelled);
            }
            let mut progressed = false;
            for idx in (0..self.stages.len()).rev() {
                let avail_len = self.inputs[idx].len().saturating_sub(self.cursors[idx]);
                if self.stage_done[idx] && avail_len == 0 {
                    continue;
                }
                let prev_eof = if idx == 0 {
                    wire_eof
                } else {
                    self.stage_done[idx - 1] && self.cursors[idx - 1] >= self.inputs[idx - 1].len()
                };
                if !self.stage_done[idx]
                    && avail_len == 0
                    && !prev_eof
                    && !self.stages[idx].has_pending_output()
                {
                    continue;
                }
                if idx == last {
                    let room = target_out.saturating_sub(out.len());
                    if room == 0 && !self.stage_done[idx] {
                        continue;
                    }
                    let slice_cap = if self.stage_done[idx] {
                        0
                    } else {
                        room.min(scratch.len())
                    };
                    let input_slice = &self.inputs[idx][self.cursors[idx]..];
                    let step = self.stages[idx]
                        .step(input_slice, &mut scratch[..slice_cap], prev_eof)
                        .map_err(|err| self.map_stage_err(err))?;
                    self.advance_input(idx, step.consumed);
                    if step.produced > 0 {
                        self.record_stage_output(idx, step.produced)?;
                        out.extend_from_slice(&scratch[..step.produced]);
                    }
                    if step.finished {
                        self.stage_done[idx] = true;
                    }
                    if step.consumed > 0 || step.produced > 0 || step.finished {
                        progressed = true;
                    }
                } else {
                    let downstream_avail = self.inputs[idx + 1]
                        .len()
                        .saturating_sub(self.cursors[idx + 1]);
                    // Staging stays at a fixed high-water, independent of `max_response_bytes`.
                    if !self.stage_done[idx] && downstream_avail >= INTERMEDIATE_BUF_HIGH_WATER {
                        continue;
                    }
                    let input_slice = &self.inputs[idx][self.cursors[idx]..];
                    let step = self.stages[idx]
                        .step(input_slice, &mut scratch, prev_eof)
                        .map_err(|err| self.map_stage_err(err))?;
                    self.advance_input(idx, step.consumed);
                    if step.produced > 0 {
                        self.record_stage_output(idx, step.produced)?;
                        self.compact_input(idx + 1);
                        let room = INTERMEDIATE_BUF_HIGH_WATER.saturating_add(STAGE_SLICE_BYTES);
                        if self.inputs[idx + 1].len().saturating_add(step.produced) > room {
                            return Err(FetchError::BodyTooLarge {
                                url: self.redacted_url.clone(),
                                limit: self.max_response_bytes as u64,
                            });
                        }
                        self.inputs[idx + 1].extend_from_slice(&scratch[..step.produced]);
                    }
                    if step.finished {
                        self.stage_done[idx] = true;
                    }
                    if step.consumed > 0 || step.produced > 0 || step.finished {
                        progressed = true;
                    }
                }
            }
            if out.len() >= target_out || (wire_eof && self.all_stages_and_buffers_finished()) {
                break;
            }
            if progressed {
                spins = 0;
                continue;
            }
            spins += 1;
            if spins > 8 {
                if wire_eof {
                    return Err(FetchError::Network {
                        url: self.redacted_url.clone(),
                        reason: "truncated encoded HTTP response body",
                    });
                }
                break;
            }
        }
        let done = wire_eof && self.all_stages_and_buffers_finished();
        Ok((out, done))
    }

    fn advance_input(&mut self, idx: usize, consumed: usize) {
        self.cursors[idx] += consumed;
        if self.cursors[idx] >= self.inputs[idx].len() {
            self.inputs[idx].clear();
            self.cursors[idx] = 0;
        }
    }

    fn compact_input(&mut self, idx: usize) {
        if self.cursors[idx] > 0 {
            self.inputs[idx].drain(..self.cursors[idx]);
            self.cursors[idx] = 0;
        }
        // Bound retained spare capacity: staging buffers are fixed-size by
        // design, so any large capacity is growth slack, not live input.
        if self.inputs[idx].capacity() > 64 * 1024 {
            self.inputs[idx].shrink_to_fit();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::{GzEncoder, ZlibEncoder};
    use std::io::Write;

    #[test]
    fn brotli_budgeted_allocator_enforces_cap_and_rejects_large_window() {
        // Justification (unit test): tests internal `BrotliStage` / `BudgetedBrotliAlloc`
        // and `BrotliState::new_strict` accounting directly without constructing HTTP fixtures.
        let mut big_payload = Vec::with_capacity(512 * 1024);
        for i in 0..(512 * 1024) {
            big_payload.push(((i * 37) ^ (i >> 5)) as u8);
        }
        let mut compressed = Vec::new();
        {
            let mut enc = brotli::CompressorWriter::new(&mut compressed, 4096, 5, 22);
            enc.write_all(&big_payload).unwrap();
        }

        let cap = 64 * 1024;
        let shared = BudgetedBrotliShared::new(cap, None);
        {
            let mut stage = BrotliStage::new(Arc::clone(&shared));
            let mut out = vec![0u8; 16 * 1024];
            let mut pos = 0usize;
            let mut hit_budget = false;
            while pos < compressed.len() {
                let end = (pos + 4096).min(compressed.len());
                match stage.step(&compressed[pos..end], &mut out, end == compressed.len()) {
                    Ok(step) => {
                        pos += step.consumed;
                        if step.finished {
                            break;
                        }
                    }
                    Err(StageError::MemoryBudgetExceeded(limit)) => {
                        assert_eq!(limit, cap);
                        hit_budget = true;
                        break;
                    }
                    Err(other) => panic!("unexpected error: {other:?}"),
                }
            }
            assert!(
                hit_budget,
                "expected 512 KiB Brotli stream to exceed 64 KiB allocator budget"
            );
            assert!(
                shared.peak_bytes.load(Ordering::Acquire) <= cap,
                "Brotli allocator exceeded configured cap: {} > {cap}",
                shared.peak_bytes.load(Ordering::Acquire)
            );
        }
        assert_eq!(
            shared.live_bytes.load(Ordering::Acquire),
            0,
            "all budgeted Brotli cells must release on drop"
        );

        // Large-window RFC 7932+ stream (30-bit window, empty ISLAST+ISLASTEMPTY metablock):
        // `BrotliState::new` accepts `[0x11, 0xde]`, whereas `BrotliStage` (`new_strict`) rejects it.
        let lw_probe = [0x11u8, 0xdeu8];
        {
            let mut permissive = BrotliState::new(
                brotli::HeapAlloc::new(0u8),
                brotli::HeapAlloc::new(0u32),
                brotli::HeapAlloc::new(HuffmanCode { bits: 2, value: 1 }),
            );
            let mut avail_in = lw_probe.len();
            let mut in_off = 0;
            let mut avail_out = 0;
            let mut out_off = 0;
            let mut total_out = 0;
            assert!(matches!(
                BrotliDecompressStream(
                    &mut avail_in,
                    &mut in_off,
                    &lw_probe,
                    &mut avail_out,
                    &mut out_off,
                    &mut [],
                    &mut total_out,
                    &mut permissive,
                ),
                BrotliResult::ResultSuccess
            ));
        }
        let shared_lw = BudgetedBrotliShared::new(1024 * 1024, None);
        let mut lw_stage = BrotliStage::new(Arc::clone(&shared_lw));
        let mut out = [0u8; 64];
        let err = lw_stage
            .step(&lw_probe, &mut out, true)
            .err()
            .expect("large-window Brotli must fail under new_strict");
        assert!(matches!(err, StageError::Network("corrupt Brotli stream")));
        assert_eq!(shared_lw.live_bytes.load(Ordering::Acquire), 0);
    }

    #[test]
    fn buffered_input_reports_pending_until_fully_drained() {
        // Justification (unit test): the download loop must know a single
        // wire chunk still holds unproduced output (expansion bomb) before
        // reading more wire bytes; `has_buffered_input` is that signal.
        let plain = vec![0u8; 200 * 1024];
        let compressed = {
            let mut enc = GzEncoder::new(Vec::new(), Compression::default());
            enc.write_all(&plain).unwrap();
            enc.finish().unwrap()
        };
        let mut pipeline = ContentDecoderPipeline::new(
            &[ContentCoding::Gzip],
            Vec::new(),
            1024 * 1024,
            "https://example.invalid/bomb".to_owned(),
            None,
        )
        .unwrap();
        pipeline.push_wire(&compressed).unwrap();
        assert!(pipeline.has_buffered_input());
        let mut total = 0usize;
        let mut chunks = 0usize;
        loop {
            let (chunk, _done) = pipeline.drain_with_eof(false, 16 * 1024).unwrap();
            if chunk.is_empty() {
                break;
            }
            total += chunk.len();
            chunks += 1;
            if total < plain.len() {
                assert!(
                    pipeline.has_buffered_input(),
                    "pending output must remain drainable without new wire bytes"
                );
            }
        }
        assert_eq!(total, plain.len());
        assert!(chunks > 4, "expected many drained chunks, got {chunks}");
        assert!(!pipeline.has_buffered_input());
    }

    #[test]
    fn brotli_pending_output_drains_after_all_input_consumed() {
        // Justification (unit test): one wire chunk expands across many
        // output chunks; Brotli reports `NeedsMoreOutput` even after
        // `avail_in == 0`, so `has_pending_work` (not buffered input) must
        // keep the caller draining before the next wire read.
        let plain: Vec<u8> = (0..300 * 1024).map(|i| (i % 251) as u8).collect();
        let mut compressed = Vec::new();
        {
            let mut enc = brotli::CompressorWriter::new(&mut compressed, 4096, 5, 22);
            enc.write_all(&plain).unwrap();
        }
        let mut pipeline = ContentDecoderPipeline::new(
            &[ContentCoding::Brotli],
            Vec::new(),
            1024 * 1024,
            "https://example.invalid/brotli".to_owned(),
            None,
        )
        .unwrap();
        pipeline.push_wire(&compressed).unwrap();
        let mut total = Vec::new();
        let mut saw_pending_without_buffered_input = false;
        for _ in 0..10_000 {
            if !pipeline.has_pending_work() {
                break;
            }
            if !pipeline.has_buffered_input() {
                saw_pending_without_buffered_input = true;
            }
            let (chunk, _done) = pipeline.drain_with_eof(false, 8 * 1024).unwrap();
            if chunk.is_empty() {
                assert!(
                    !pipeline.has_pending_work(),
                    "drain made no progress while pending work remains"
                );
                break;
            }
            total.extend_from_slice(&chunk);
        }
        assert!(
            saw_pending_without_buffered_input,
            "expected a phase with pending Brotli output but no buffered input"
        );
        assert_eq!(total, plain);
        assert!(!pipeline.has_pending_work());
    }

    #[test]
    fn gzip_and_deflate_single_wire_chunk_drain_all_pending_output_before_next_read() {
        // Justification (unit test): one high-ratio wire chunk expands to
        // many output chunks. After the wire input is fully consumed the
        // inflater may still hold pending output, so the stage must keep
        // stepping on empty non-EOF input (gated on `has_pending_output`)
        // until every pending chunk is drained — proven here by draining
        // the entire plain body from a single `push_wire` with no further
        // wire reads.
        let plain: Vec<u8> = (0..300 * 1024).map(|i| (i % 251) as u8).collect();

        let gzip_wire = {
            let mut enc = GzEncoder::new(Vec::new(), Compression::best());
            enc.write_all(&plain).unwrap();
            enc.finish().unwrap()
        };
        let mut pipeline = ContentDecoderPipeline::new(
            &[ContentCoding::Gzip],
            Vec::new(),
            1024 * 1024,
            "https://example.invalid/gzip-pending".to_owned(),
            None,
        )
        .unwrap();
        pipeline.push_wire(&gzip_wire).unwrap();
        let mut total = Vec::new();
        let mut saw_pending_without_buffered_input = false;
        for _ in 0..10_000 {
            if !pipeline.has_pending_work() {
                break;
            }
            if !pipeline.has_buffered_input() {
                saw_pending_without_buffered_input = true;
            }
            let (chunk, _done) = pipeline.drain_with_eof(false, 8 * 1024).unwrap();
            if chunk.is_empty() {
                assert!(
                    !pipeline.has_pending_work(),
                    "gzip drain made no progress while pending work remains"
                );
                break;
            }
            total.extend_from_slice(&chunk);
        }
        assert_eq!(total, plain, "gzip single chunk must drain fully");
        assert!(!pipeline.has_pending_work());
        let _ = saw_pending_without_buffered_input;

        let deflate_wire = {
            let mut enc = ZlibEncoder::new(Vec::new(), Compression::best());
            enc.write_all(&plain).unwrap();
            enc.finish().unwrap()
        };
        let mut pipeline = ContentDecoderPipeline::new(
            &[ContentCoding::Deflate],
            Vec::new(),
            1024 * 1024,
            "https://example.invalid/deflate-pending".to_owned(),
            None,
        )
        .unwrap();
        pipeline.push_wire(&deflate_wire).unwrap();
        let mut total = Vec::new();
        for _ in 0..10_000 {
            if !pipeline.has_pending_work() {
                break;
            }
            let (chunk, _done) = pipeline.drain_with_eof(false, 8 * 1024).unwrap();
            if chunk.is_empty() {
                assert!(
                    !pipeline.has_pending_work(),
                    "deflate drain made no progress while pending work remains"
                );
                break;
            }
            total.extend_from_slice(&chunk);
        }
        assert_eq!(total, plain, "deflate single chunk must drain fully");
        assert!(!pipeline.has_pending_work());
    }

    #[test]
    fn gzip_incremental_header_1byte_fragmented_and_member_cap() {
        // Justification (unit test): verifies `GzipStage` byte-by-byte fragmented FEXTRA/FNAME/FCOMMENT/FHCRC
        // state machine, inflater reuse, and `MAX_GZIP_MEMBERS = 256` cap directly.
        let mut raw_member = Vec::new();
        {
            let mut enc = GzEncoder::new(Vec::new(), Compression::default());
            enc.write_all(b"member-ok").unwrap();
            let plain = enc.finish().unwrap();
            // Build an RFC 1952 header with FEXTRA + FNAME + FCOMMENT + FHCRC.
            let extra = b"EX";
            let fname = b"file.txt\0";
            let fcomment = b"note\0";
            let mut hdr = vec![0x1f, 0x8b, 8, 0x04 | 0x08 | 0x10 | 0x02, 0, 0, 0, 0, 0, 255];
            hdr.extend_from_slice(&(extra.len() as u16).to_le_bytes());
            hdr.extend_from_slice(extra);
            hdr.extend_from_slice(fname);
            hdr.extend_from_slice(fcomment);
            let mut hcrc = Crc::new();
            hcrc.update(&hdr);
            hdr.extend_from_slice(&((hcrc.sum() & 0xffff) as u16).to_le_bytes());
            raw_member.extend_from_slice(&hdr);
            raw_member.extend_from_slice(&plain[10..]);
        }

        // Concatenate 256 members -> succeeds when fed 1 byte at a time (testing first 2 and 256).
        let mut two_members = Vec::new();
        two_members.extend_from_slice(&raw_member);
        two_members.extend_from_slice(&raw_member);
        let mut stage = GzipStage::new();
        let mut decoded = Vec::new();
        let mut out = [0u8; 64];
        for (idx, &b) in two_members.iter().enumerate() {
            let is_last = idx + 1 == two_members.len();
            let step = stage.step(&[b], &mut out, is_last).unwrap();
            assert_eq!(step.consumed, 1);
            decoded.extend_from_slice(&out[..step.produced]);
            if is_last {
                assert!(step.finished);
            }
        }
        assert_eq!(decoded, b"member-okmember-ok");

        // 257th member triggers `MAX_GZIP_MEMBERS = 256` rejection.
        let empty_gz = {
            let enc = GzEncoder::new(Vec::new(), Compression::default());
            enc.finish().unwrap()
        };
        let mut many_stage = GzipStage::new();
        for _ in 0..256 {
            let step = many_stage.step(&empty_gz, &mut out, false).unwrap();
            assert_eq!(step.consumed, empty_gz.len());
            assert!(!step.finished);
        }
        let err = many_stage
            .step(&empty_gz, &mut out, true)
            .err()
            .expect("257th gzip member must be rejected");
        assert!(matches!(
            err,
            StageError::Network("gzip member count exceeds limit")
        ));
    }
}
