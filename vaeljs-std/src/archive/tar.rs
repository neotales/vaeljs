//! Bounded, zero-unsafe USTAR / PAX / GNU TAR reader and writer.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::io::{self, Read, Write};
use std::rc::Rc;

use crate::archive::error::{ArchiveError, map_io_error};
use crate::archive::limits::{
    ArchiveEntryKind, ArchiveLimits, STREAM_CHUNK_BYTES, check_compression_ratio,
};
use crate::archive::path_guard::{
    MetaBudget, charge_extract_bytes, duplicate_key, validate_and_normalize_archive_path,
};

const BLOCK_SIZE: usize = 512;
const MAX_PAX_HEADER_BYTES: usize = 64 * 1024;

/// Sentinel message for the 256 MiB compressed-input budget in `ops::BudgetRead`.
pub(crate) const COMPRESSED_INPUT_LIMIT_MSG: &str = "compressed input exceeds budget";
/// Sentinel message for bounded multi-member decoders (`MAX_BZ2_MEMBERS`, gzip members).
pub(crate) const MEMBER_COUNT_LIMIT_MSG: &str = "archive member count exceeds limit";
/// Sentinel message for the zero-output compressed-byte watchdog.
pub(crate) const ZERO_OUTPUT_LIMIT_MSG: &str = "compressed input produced no output within limit";

/// Metadata parsed from a single TAR entry header.
#[derive(Clone, Debug)]
pub(crate) struct TarEntryMeta {
    pub(crate) path: String,
    pub(crate) kind: ArchiveEntryKind,
    pub(crate) size: u64,
    pub(crate) mode: Option<u32>,
    pub(crate) mtime: Option<u64>,
}

/// Shared counter tracking compressed input bytes consumed by a decompressor.
pub(crate) struct CompressedCounterReader<R> {
    inner: R,
    bytes_read: Rc<Cell<u64>>,
}

impl<R> CompressedCounterReader<R> {
    pub(crate) fn new(inner: R, bytes_read: Rc<Cell<u64>>) -> Self {
        Self { inner, bytes_read }
    }
}

impl<R: Read> Read for CompressedCounterReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.bytes_read
            .set(self.bytes_read.get().saturating_add(n as u64));
        Ok(n)
    }
}

/// Decompressing reader enforcing compression-ratio bomb checks and a hard stream byte ceiling.
pub(crate) struct DecompressGuardReader<R> {
    inner: R,
    compressed_bytes: Option<Rc<Cell<u64>>>,
    /// Shared zero-output watchdog counter (compressed bytes read since the
    /// last decompressed output, debited by produced output). Every read
    /// producing `n` bytes subtracts `2 * n` from the counter (saturating
    /// at `0`) rather than resetting it, so a trickle of tiny outputs cannot
    /// reset the ceiling indefinitely; the watchdog reader below the
    /// decompressor fails the stream when the counter passes its
    /// per-format burst ceiling.
    zero_output_bytes: Option<Rc<Cell<u64>>>,
    decompressed_bytes: u64,
    max_decompressed_bytes: u64,
    max_compression_ratio: u32,
}

impl<R: Read> DecompressGuardReader<R> {
    pub(crate) fn new_uncompressed(inner: R, limits: &ArchiveLimits) -> Self {
        Self {
            inner,
            compressed_bytes: None,
            zero_output_bytes: None,
            decompressed_bytes: 0,
            max_decompressed_bytes: raw_tar_stream_ceiling(limits),
            max_compression_ratio: limits.max_compression_ratio,
        }
    }

    pub(crate) fn new_compressed(
        inner: R,
        compressed_bytes: Rc<Cell<u64>>,
        limits: &ArchiveLimits,
    ) -> Self {
        Self {
            inner,
            compressed_bytes: Some(compressed_bytes),
            zero_output_bytes: None,
            decompressed_bytes: 0,
            max_decompressed_bytes: raw_tar_stream_ceiling(limits),
            max_compression_ratio: limits.max_compression_ratio,
        }
    }

    /// Attaches the shared zero-output watchdog counter that the reader
    /// below the decompressor increments and this guard debits (by twice
    /// the produced byte count) on output.
    pub(crate) fn with_zero_output_watchdog(mut self, zero_output_bytes: Rc<Cell<u64>>) -> Self {
        self.zero_output_bytes = Some(zero_output_bytes);
        self
    }

    fn read_checked(&mut self, buf: &mut [u8]) -> Result<usize, ArchiveError> {
        let n = self.inner.read(buf).map_err(|err| {
            let msg = err.to_string();
            // Bounded-decoder sentinel errors (compressed-input budget,
            // multi-member count, zero-output watchdog) are limit errors,
            // never malformed-archive errors.
            if msg.contains(COMPRESSED_INPUT_LIMIT_MSG)
                || msg.contains(MEMBER_COUNT_LIMIT_MSG)
                || msg.contains(ZERO_OUTPUT_LIMIT_MSG)
            {
                return ArchiveError::LimitExceeded { reason: msg };
            }
            // ARCHIVE-23: gzip header-limit violations are limit errors, not
            // malformed-archive errors (matching the TAR PAX cap).
            if msg.contains("exceeds 64 KiB limit") {
                return ArchiveError::LimitExceeded {
                    reason: "gzip header metadata exceeds 64 KiB limit".to_owned(),
                };
            }
            // Decompressor memory-bomb guard: `lzma-rust2` reports its
            // pre-allocation `mem_limit` rejection (a crafted LZMA2 dictionary
            // far above the preset-9 ceiling in a tiny file) as
            // `OutOfMemory`. The message is format-neutral because any
            // decompressor may surface the same guard. Surface that as a
            // limit error, never as an allocation attempt or a generic
            // corrupt-stream failure.
            if err.kind() == io::ErrorKind::OutOfMemory {
                return ArchiveError::LimitExceeded {
                    reason: "archive decompressor memory limit exceeded".to_owned(),
                };
            }
            ArchiveError::InvalidArchive {
                reason: format!("archive stream read error: {err}"),
            }
        })?;
        self.decompressed_bytes = self.decompressed_bytes.saturating_add(n as u64);
        if let Some(ref compressed) = self.compressed_bytes {
            check_compression_ratio(
                compressed.get(),
                self.decompressed_bytes,
                self.max_compression_ratio,
            )?;
        }
        if self.decompressed_bytes > self.max_decompressed_bytes {
            return Err(ArchiveError::LimitExceeded {
                reason: "decompressed tar stream exceeded safety ceiling".to_owned(),
            });
        }
        if n > 0
            && let Some(ref cell) = self.zero_output_bytes
        {
            // Token-bucket debit, never a full reset: `n` decompressed
            // bytes only credit `2 * n` bytes of compressed slack, so a
            // 1-byte drip between long silent stretches still accumulates
            // against the burst ceiling instead of resetting it.
            cell.set(cell.get().saturating_sub((n as u64).saturating_mul(2)));
        }
        Ok(n)
    }

    fn read_exact_or_eof(&mut self, buf: &mut [u8]) -> Result<bool, ArchiveError> {
        let mut filled = 0;
        while filled < buf.len() {
            let n = self.read_checked(&mut buf[filled..])?;
            if n == 0 {
                if filled == 0 {
                    return Ok(false);
                }
                return Err(ArchiveError::InvalidArchive {
                    reason: "unexpected EOF inside tar block".to_owned(),
                });
            }
            filled += n;
        }
        Ok(true)
    }

    fn skip_exact(&mut self, mut remaining: u64) -> Result<(), ArchiveError> {
        let mut scratch = [0u8; STREAM_CHUNK_BYTES];
        while remaining > 0 {
            let chunk =
                usize::try_from(remaining.min(scratch.len() as u64)).unwrap_or(scratch.len());
            let mut filled = 0;
            while filled < chunk {
                let n = self.read_checked(&mut scratch[filled..chunk])?;
                if n == 0 {
                    return Err(ArchiveError::InvalidArchive {
                        reason: "unexpected EOF inside tar entry or padding".to_owned(),
                    });
                }
                filled += n;
            }
            remaining -= chunk as u64;
        }
        Ok(())
    }
}

fn raw_tar_stream_ceiling(limits: &ArchiveLimits) -> u64 {
    // Allow entry payloads plus generous header/PAX/padding overhead.
    limits
        .max_total_bytes
        .saturating_add((limits.max_entries as u64).saturating_mul(4096))
        .saturating_add(1024 * 1024)
}

/// Bounded reader yielding at most `remaining` bytes of a single TAR entry payload.
pub(crate) struct TarPayloadReader<'a, R: Read> {
    stream: &'a mut DecompressGuardReader<R>,
    remaining: u64,
}

impl<R: Read> TarPayloadReader<'_, R> {
    pub(crate) fn remaining(&self) -> u64 {
        self.remaining
    }

    /// Reads the entire remaining payload into a `Vec<u8>` using bounded 64 KiB chunks.
    ///
    /// Never pre-allocates based on untrusted header size.
    pub(crate) fn read_to_vec(&mut self) -> Result<Vec<u8>, ArchiveError> {
        let mut out = Vec::new();
        let mut scratch = [0u8; STREAM_CHUNK_BYTES];
        while self.remaining > 0 {
            let want =
                usize::try_from(self.remaining.min(scratch.len() as u64)).unwrap_or(scratch.len());
            let n = self.stream.read_checked(&mut scratch[..want])?;
            if n == 0 {
                return Err(ArchiveError::InvalidArchive {
                    reason: "unexpected EOF while reading tar entry payload".to_owned(),
                });
            }
            out.extend_from_slice(&scratch[..n]);
            self.remaining -= n as u64;
        }
        Ok(out)
    }

    /// Streams the remaining payload into `writer` in 64 KiB chunks.
    pub(crate) fn copy_to_writer<W: Write>(&mut self, writer: &mut W) -> Result<u64, ArchiveError> {
        let mut written = 0u64;
        let mut scratch = [0u8; STREAM_CHUNK_BYTES];
        while self.remaining > 0 {
            let want =
                usize::try_from(self.remaining.min(scratch.len() as u64)).unwrap_or(scratch.len());
            let n = self.stream.read_checked(&mut scratch[..want])?;
            if n == 0 {
                return Err(ArchiveError::InvalidArchive {
                    reason: "unexpected EOF while reading tar entry payload".to_owned(),
                });
            }
            writer.write_all(&scratch[..n]).map_err(map_io_error)?;
            self.remaining -= n as u64;
            written = written.saturating_add(n as u64);
        }
        Ok(written)
    }
}

/// Streams and validates a TAR archive, invoking `on_entry` for each regular file or directory.
pub(crate) fn read_tar_stream<R, F>(
    stream: &mut DecompressGuardReader<R>,
    limits: &ArchiveLimits,
    on_entry: F,
) -> Result<(), ArchiveError>
where
    R: Read,
    F: FnMut(TarEntryMeta, &mut TarPayloadReader<'_, R>) -> Result<bool, ArchiveError>,
{
    let meta = MetaBudget::new();
    read_tar_stream_budget(stream, limits, &Rc::new(Cell::new(0)), &meta, on_entry)
}

pub(crate) fn read_tar_stream_budget<R, F>(
    stream: &mut DecompressGuardReader<R>,
    limits: &ArchiveLimits,
    total_bytes: &Cell<u64>,
    meta: &MetaBudget,
    mut on_entry: F,
) -> Result<(), ArchiveError>
where
    R: Read,
    // Callback returns `Ok(false)` to stop scanning immediately (ARCHIVE-07).
    F: FnMut(TarEntryMeta, &mut TarPayloadReader<'_, R>) -> Result<bool, ArchiveError>,
{
    limits.validate()?;

    let mut header = [0u8; BLOCK_SIZE];
    let mut seen_paths = BTreeSet::new();
    let mut entry_count: usize = 0;

    let mut next_pax_path: Option<String> = None;
    let mut next_pax_size: Option<u64> = None;
    let mut next_pax_mtime: Option<u64> = None;
    let mut next_gnu_longname: Option<String> = None;
    // ARCHIVE-04: every 512-byte header (incl. x/g/L metadata) counts
    // against a header budget derived from max_entries.
    let mut header_count: usize = 0;
    let max_headers = limits.max_entries.saturating_mul(8).saturating_add(16);

    loop {
        if !stream.read_exact_or_eof(&mut header)? {
            if next_pax_path.is_some()
                || next_pax_size.is_some()
                || next_pax_mtime.is_some()
                || next_gnu_longname.is_some()
            {
                return Err(ArchiveError::InvalidArchive {
                    reason: "dangling extended tar header at EOF".to_owned(),
                });
            }
            break;
        }

        if header.iter().all(|&b| b == 0) {
            if next_pax_path.is_some()
                || next_pax_size.is_some()
                || next_pax_mtime.is_some()
                || next_gnu_longname.is_some()
            {
                return Err(ArchiveError::InvalidArchive {
                    reason: "dangling extended tar header before EOF marker".to_owned(),
                });
            }
            // Standard tar ends with two 512-byte zero blocks; consume optional second block.
            if stream.read_exact_or_eof(&mut header)? && !header.iter().all(|&b| b == 0) {
                return Err(ArchiveError::InvalidArchive {
                    reason: "unexpected non-zero block after tar EOF marker".to_owned(),
                });
            }
            // ARCHIVE-22: any remaining bytes must be zero padding.
            while stream.read_exact_or_eof(&mut header)? {
                if !header.iter().all(|&b| b == 0) {
                    return Err(ArchiveError::InvalidArchive {
                        reason: "non-zero trailing data after tar EOF marker".to_owned(),
                    });
                }
            }
            break;
        }

        verify_tar_checksum(&header)?;
        let header_size = parse_tar_size(&header[124..136])?;
        let typeflag = header[156];

        match typeflag {
            b'x' | b'g' | b'L' => {
                header_count = header_count.saturating_add(1);
                if header_count > max_headers {
                    return Err(ArchiveError::LimitExceeded {
                        reason: format!(
                            "archive exceeds tar header limit of {max_headers} (from max_entries {})",
                            limits.max_entries
                        ),
                    });
                }
            }
            _ => {}
        }
        match typeflag {
            b'x' => {
                let data = read_meta_payload(stream, header_size, MAX_PAX_HEADER_BYTES)?;
                let (p, s, m) = parse_pax_records(&data)?;
                if p.is_some() {
                    next_pax_path = p;
                }
                if s.is_some() {
                    next_pax_size = s;
                }
                if m.is_some() {
                    next_pax_mtime = m;
                }
                continue;
            }
            b'g' => {
                let _ = read_meta_payload(stream, header_size, MAX_PAX_HEADER_BYTES)?;
                continue;
            }
            b'L' => {
                let data =
                    read_meta_payload(stream, header_size, limits.max_path_len.saturating_add(1))?;
                let trimmed = data.split(|&b| b == 0).next().unwrap_or(&[]);
                let name = std::str::from_utf8(trimmed).map_err(|_| ArchiveError::UnsafePath {
                    reason: "GNU longname is not valid UTF-8".to_owned(),
                })?;
                next_gnu_longname = Some(name.to_owned());
                continue;
            }
            b'0' | b'\0' | b'5' => {}
            other => {
                let _ = (
                    next_pax_path.take(),
                    next_pax_size.take(),
                    next_pax_mtime.take(),
                    next_gnu_longname.take(),
                );
                return Err(ArchiveError::UnsupportedEntryType {
                    reason: format!(
                        "disallowed tar entry type `{}` (0x{:02x})",
                        if other.is_ascii_graphic() {
                            other as char
                        } else {
                            '?'
                        },
                        other
                    ),
                });
            }
        }

        let pax_path = next_pax_path.take();
        let gnu_long = next_gnu_longname.take();
        let raw_path = match pax_path.or(gnu_long) {
            Some(path) => path,
            None => parse_ustar_path(&header)?,
        };
        let size = next_pax_size.take().unwrap_or(header_size);
        let is_dir = typeflag == b'5';

        if is_dir && size != 0 {
            return Err(ArchiveError::InvalidArchive {
                reason: "tar directory entry has non-zero size".to_owned(),
            });
        }

        entry_count = entry_count.saturating_add(1);
        if entry_count > limits.max_entries {
            return Err(ArchiveError::LimitExceeded {
                reason: format!(
                    "archive exceeds max_entries limit of {}",
                    limits.max_entries
                ),
            });
        }

        let Some(norm_path) = validate_and_normalize_archive_path(
            &raw_path,
            is_dir,
            limits.max_path_len,
            limits.max_depth,
        )?
        else {
            // Root `.` / `./` directory entry: safe no-op (size verified 0 above),
            // still counted against `max_entries`.
            continue;
        };

        if !limits.allow_duplicate_entries {
            let key = duplicate_key(&norm_path);
            let key_len = key.len();
            if !seen_paths.insert(key) {
                return Err(ArchiveError::DuplicateEntry);
            }
            meta.charge(key_len, limits, Some(total_bytes))?;
        }
        // Retained even when `size` is zero, so empty entries cannot grow the
        // path table without touching the metadata budget.
        meta.charge(norm_path.len(), limits, Some(total_bytes))?;

        if size > limits.max_file_bytes {
            return Err(ArchiveError::LimitExceeded {
                reason: format!(
                    "entry size {size} exceeds max_file_bytes limit of {}",
                    limits.max_file_bytes
                ),
            });
        }

        charge_extract_bytes(total_bytes, size, limits)?;

        let mode = parse_octal(&header[100..108]).map(|m| (m & 0o7777) as u32);
        let mtime = next_pax_mtime
            .take()
            .or_else(|| parse_octal(&header[136..148]));
        let meta = TarEntryMeta {
            path: norm_path,
            kind: if is_dir {
                ArchiveEntryKind::Directory
            } else {
                ArchiveEntryKind::File
            },
            size,
            mode,
            mtime,
        };

        let mut payload_reader = TarPayloadReader {
            stream,
            remaining: size,
        };
        if !on_entry(meta, &mut payload_reader)? {
            // ARCHIVE-07: caller found what it needed; stop without
            // decompressing or scanning the rest of the archive.
            return Ok(());
        }

        // Drain any unconsumed payload bytes (e.g. during list_file / read_entry_file).
        let unconsumed = payload_reader.remaining();
        if unconsumed > 0 {
            stream.skip_exact(unconsumed)?;
        }

        let pad = (BLOCK_SIZE as u64 - (size % BLOCK_SIZE as u64)) % BLOCK_SIZE as u64;
        if pad > 0 {
            stream.skip_exact(pad)?;
        }
    }

    Ok(())
}

fn verify_tar_checksum(header: &[u8; BLOCK_SIZE]) -> Result<(), ArchiveError> {
    let declared = parse_octal(&header[148..156]).ok_or_else(|| ArchiveError::InvalidArchive {
        reason: "invalid tar header checksum field".to_owned(),
    })?;
    let mut sum: u64 = 0;
    for (idx, &byte) in header.iter().enumerate() {
        sum += if (148..156).contains(&idx) {
            u64::from(b' ')
        } else {
            u64::from(byte)
        };
    }
    if sum != declared {
        return Err(ArchiveError::InvalidArchive {
            reason: format!("tar header checksum mismatch (declared {declared}, actual {sum})"),
        });
    }
    Ok(())
}

fn parse_octal(field: &[u8]) -> Option<u64> {
    let trimmed = field
        .iter()
        .copied()
        .take_while(|&b| b != 0)
        .collect::<Vec<u8>>();
    let s = std::str::from_utf8(&trimmed).ok()?.trim();
    if s.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(s, 8).ok()
}

fn parse_tar_size(field: &[u8]) -> Result<u64, ArchiveError> {
    if field[0] & 0x80 != 0 {
        if field[0] & 0x40 != 0 {
            return Err(ArchiveError::InvalidArchive {
                reason: "negative tar entry size".to_owned(),
            });
        }
        let mut val: u64 = u64::from(field[0] & 0x7f);
        for &b in &field[1..] {
            val = val
                .checked_mul(256)
                .ok_or_else(|| ArchiveError::InvalidArchive {
                    reason: "tar size overflow".to_owned(),
                })?
                | u64::from(b);
        }
        return Ok(val);
    }
    parse_octal(field).ok_or_else(|| ArchiveError::InvalidArchive {
        reason: "invalid octal size field in tar header".to_owned(),
    })
}

fn read_meta_payload<R: Read>(
    stream: &mut DecompressGuardReader<R>,
    size: u64,
    limit: usize,
) -> Result<Vec<u8>, ArchiveError> {
    let size_usize = usize::try_from(size).map_err(|_| ArchiveError::InvalidArchive {
        reason: "extended tar header size overflow".to_owned(),
    })?;
    if size_usize > limit {
        return Err(ArchiveError::LimitExceeded {
            reason: format!("extended tar header exceeds {limit}-byte limit"),
        });
    }
    let mut reader = TarPayloadReader {
        stream,
        remaining: size_usize as u64,
    };
    let buf = reader.read_to_vec()?;
    let pad = (BLOCK_SIZE - (size_usize % BLOCK_SIZE)) % BLOCK_SIZE;
    if pad > 0 {
        stream.skip_exact(pad as u64)?;
    }
    Ok(buf)
}

type PaxFields = (Option<String>, Option<u64>, Option<u64>);

fn parse_pax_records(data: &[u8]) -> Result<PaxFields, ArchiveError> {
    let mut pos = 0;
    let mut path = None;
    let mut size = None;
    let mut mtime = None;
    while pos < data.len() {
        let rest = &data[pos..];
        let Some(space_rel) = rest.iter().position(|&b| b == b' ') else {
            return Err(ArchiveError::InvalidArchive {
                reason: "PAX record missing length separator".to_owned(),
            });
        };
        let len_str =
            std::str::from_utf8(&rest[..space_rel]).map_err(|_| ArchiveError::InvalidArchive {
                reason: "PAX record length is not UTF-8".to_owned(),
            })?;
        let rec_len: usize = len_str.parse().map_err(|_| ArchiveError::InvalidArchive {
            reason: "PAX record length is not an integer".to_owned(),
        })?;
        if rec_len <= space_rel + 1 || rec_len > rest.len() {
            return Err(ArchiveError::InvalidArchive {
                reason: "PAX record length out of bounds".to_owned(),
            });
        }
        let record = &rest[space_rel + 1..rec_len];
        let line = record.strip_suffix(b"\n").unwrap_or(record);
        if let Some(eq_pos) = line.iter().position(|&b| b == b'=') {
            let key = &line[..eq_pos];
            let val =
                std::str::from_utf8(&line[eq_pos + 1..]).map_err(|_| ArchiveError::UnsafePath {
                    reason: "PAX record value is not valid UTF-8".to_owned(),
                })?;
            if key == b"path" {
                path = Some(val.to_owned());
            } else if key == b"size" {
                size = Some(
                    val.parse::<u64>()
                        .map_err(|_| ArchiveError::InvalidArchive {
                            reason: "invalid PAX size record".to_owned(),
                        })?,
                );
            } else if key == b"mtime" {
                // ARCHIVE-21: PAX mtime may carry a fractional part; keep
                // the whole-second prefix.
                let whole = val.split('.').next().unwrap_or(val);
                let secs = whole
                    .parse::<u64>()
                    .map_err(|_| ArchiveError::InvalidArchive {
                        reason: "invalid PAX mtime record".to_owned(),
                    })?;
                if std::time::UNIX_EPOCH
                    .checked_add(std::time::Duration::from_secs(secs))
                    .is_none()
                {
                    return Err(ArchiveError::InvalidArchive {
                        reason: "PAX mtime overflows SystemTime".to_owned(),
                    });
                }
                mtime = Some(secs);
            }
        }
        pos += rec_len;
    }
    Ok((path, size, mtime))
}

fn parse_ustar_path(header: &[u8; BLOCK_SIZE]) -> Result<String, ArchiveError> {
    let name_bytes = extract_nul_padded_field(&header[0..100])?;
    let prefix_bytes = extract_nul_padded_field(&header[345..500])?;
    let name = std::str::from_utf8(name_bytes).map_err(|_| ArchiveError::UnsafePath {
        reason: "tar entry name is not valid UTF-8".to_owned(),
    })?;
    if prefix_bytes.is_empty() {
        Ok(name.to_owned())
    } else {
        let prefix = std::str::from_utf8(prefix_bytes).map_err(|_| ArchiveError::UnsafePath {
            reason: "tar entry prefix is not valid UTF-8".to_owned(),
        })?;
        Ok(format!("{prefix}/{name}"))
    }
}

fn extract_nul_padded_field(field: &[u8]) -> Result<&[u8], ArchiveError> {
    match field.iter().position(|&b| b == 0) {
        Some(nul_pos) => {
            if field[nul_pos + 1..].iter().any(|&b| b != 0) {
                return Err(ArchiveError::UnsafePath {
                    reason: "tar path field contains embedded NUL byte".to_owned(),
                });
            }
            Ok(&field[..nul_pos])
        }
        None => Ok(field),
    }
}

/// Streaming USTAR + PAX TAR writer.
pub(crate) struct TarWriter<W: Write> {
    writer: W,
}

impl<W: Write> TarWriter<W> {
    pub(crate) fn new(writer: W) -> Self {
        Self { writer }
    }

    pub(crate) fn write_entry_from_slice(
        &mut self,
        norm_path: &str,
        kind: ArchiveEntryKind,
        data: &[u8],
        mode: Option<u32>,
        mtime: Option<u64>,
    ) -> Result<(), ArchiveError> {
        let size = match kind {
            ArchiveEntryKind::Directory => {
                if !data.is_empty() {
                    return Err(ArchiveError::InvalidArchive {
                        reason: "directory entry cannot carry file data".to_owned(),
                    });
                }
                0
            }
            ArchiveEntryKind::File => data.len() as u64,
        };
        self.write_entry_header(norm_path, kind, size, mode, mtime)?;
        if !data.is_empty() {
            self.writer.write_all(data).map_err(map_io_error)?;
            self.write_padding(data.len() as u64)?;
        }
        Ok(())
    }

    pub(crate) fn write_entry_from_reader<R: Read>(
        &mut self,
        norm_path: &str,
        kind: ArchiveEntryKind,
        reader: &mut R,
        size: u64,
        mode: Option<u32>,
        mtime: Option<u64>,
    ) -> Result<(), ArchiveError> {
        self.write_entry_header(norm_path, kind, size, mode, mtime)?;
        if size > 0 {
            let mut remaining = size;
            let mut buf = [0u8; STREAM_CHUNK_BYTES];
            while remaining > 0 {
                let want = usize::try_from(remaining.min(buf.len() as u64)).unwrap_or(buf.len());
                let n = reader.read(&mut buf[..want]).map_err(map_io_error)?;
                if n == 0 {
                    return Err(ArchiveError::Io {
                        reason: "source file truncated while writing tar entry".to_owned(),
                        source: None,
                    });
                }
                self.writer.write_all(&buf[..n]).map_err(map_io_error)?;
                remaining -= n as u64;
            }
            self.write_padding(size)?;
        }
        Ok(())
    }

    fn write_entry_header(
        &mut self,
        norm_path: &str,
        kind: ArchiveEntryKind,
        size: u64,
        mode: Option<u32>,
        mtime: Option<u64>,
    ) -> Result<(), ArchiveError> {
        let tar_path = match kind {
            ArchiveEntryKind::Directory => format!("{norm_path}/"),
            ArchiveEntryKind::File => norm_path.to_owned(),
        };

        let (ustar_prefix, ustar_name, needs_pax_path) = split_ustar_path(&tar_path);
        let needs_pax_size = size > 0o77_777_777_777;
        // ARCHIVE-21: mtimes beyond 11 octal digits (year 2242) go in PAX
        // instead of silently wrapping in the octal field.
        let needs_pax_mtime = mtime.is_some_and(|m| m > 0o77_777_777_777);

        if needs_pax_path || needs_pax_size || needs_pax_mtime {
            let mut pax_body = Vec::new();
            if needs_pax_path {
                append_pax_record(&mut pax_body, "path", &tar_path);
            }
            if needs_pax_size {
                append_pax_record(&mut pax_body, "size", &size.to_string());
            }
            if needs_pax_mtime {
                append_pax_record(&mut pax_body, "mtime", &mtime.unwrap_or(0).to_string());
            }
            let pax_name = format!("PaxHeader/{}", truncate_utf8(&tar_path, 85));
            let pax_header =
                build_ustar_header("", &pax_name, 0o644, pax_body.len() as u64, 0, b'x');
            self.writer.write_all(&pax_header).map_err(map_io_error)?;
            self.writer.write_all(&pax_body).map_err(map_io_error)?;
            self.write_padding(pax_body.len() as u64)?;
        }

        let default_mode = match kind {
            ArchiveEntryKind::Directory => 0o755,
            ArchiveEntryKind::File => 0o644,
        };
        let safe_mode = mode.map_or(default_mode, |m| m & 0o777);
        let typeflag = match kind {
            ArchiveEntryKind::Directory => b'5',
            ArchiveEntryKind::File => b'0',
        };
        let header_size = if needs_pax_size { 0 } else { size };
        let header = build_ustar_header(
            ustar_prefix,
            ustar_name,
            safe_mode,
            header_size,
            mtime.unwrap_or(0),
            typeflag,
        );
        self.writer.write_all(&header).map_err(map_io_error)?;
        Ok(())
    }

    fn write_padding(&mut self, size: u64) -> Result<(), ArchiveError> {
        let pad = (BLOCK_SIZE as u64 - (size % BLOCK_SIZE as u64)) % BLOCK_SIZE as u64;
        if pad > 0 {
            let zeros = [0u8; BLOCK_SIZE];
            self.writer
                .write_all(&zeros[..pad as usize])
                .map_err(map_io_error)?;
        }
        Ok(())
    }

    pub(crate) fn finish(mut self) -> Result<W, ArchiveError> {
        let eof_blocks = [0u8; BLOCK_SIZE * 2];
        self.writer.write_all(&eof_blocks).map_err(map_io_error)?;
        self.writer.flush().map_err(map_io_error)?;
        Ok(self.writer)
    }
}

fn split_ustar_path(path: &str) -> (&str, &str, bool) {
    if path.len() <= 100 {
        return ("", path, false);
    }
    // Try splitting on `/` into prefix (<=155 bytes) and name (<=100 bytes, non-empty).
    for (idx, ch) in path.char_indices() {
        if ch == '/' && idx > 0 && idx <= 155 {
            let name = &path[idx + 1..];
            if !name.is_empty() && name.len() <= 100 {
                return (&path[..idx], name, false);
            }
        }
    }
    // Needs PAX extended header; provide truncated UTF-8 fallback in USTAR name field.
    ("", truncate_utf8(path, 100), true)
}

fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn append_pax_record(out: &mut Vec<u8>, key: &str, val: &str) {
    let body = format!("{key}={val}\n");
    let mut total_len = body.len() + 2;
    loop {
        let candidate = format!("{total_len} {body}");
        if candidate.len() == total_len {
            out.extend_from_slice(candidate.as_bytes());
            break;
        }
        total_len = candidate.len();
    }
}

fn build_ustar_header(
    prefix: &str,
    name: &str,
    mode: u32,
    size: u64,
    mtime: u64,
    typeflag: u8,
) -> [u8; BLOCK_SIZE] {
    let mut header = [0u8; BLOCK_SIZE];

    let name_bytes = name.as_bytes();
    let name_copy = name_bytes.len().min(100);
    header[0..name_copy].copy_from_slice(&name_bytes[..name_copy]);

    write_octal(&mut header[100..108], u64::from(mode & 0o7777));
    write_octal(&mut header[108..116], 0);
    write_octal(&mut header[116..124], 0);
    write_octal(&mut header[124..136], size);
    write_octal(&mut header[136..148], mtime);

    header[148..156].fill(b' ');
    header[156] = typeflag;

    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");

    let prefix_bytes = prefix.as_bytes();
    let prefix_copy = prefix_bytes.len().min(155);
    header[345..345 + prefix_copy].copy_from_slice(&prefix_bytes[..prefix_copy]);

    let checksum: u64 = header.iter().map(|&b| u64::from(b)).sum();
    let csum_str = format!("{checksum:06o}\0 ");
    header[148..156].copy_from_slice(csum_str.as_bytes());

    header
}

fn write_octal(dst: &mut [u8], val: u64) {
    let digits = dst.len() - 1;
    let formatted = format!("{:0width$o}", val, width = digits);
    let bytes = formatted.as_bytes();
    let start = bytes.len().saturating_sub(digits);
    dst[..digits].copy_from_slice(&bytes[start..]);
    dst[digits] = 0;
}
