//! Bounded, zero-unsafe PKZIP reader and writer (Stored + Deflate + CRC-32).

use std::cell::Cell;
use std::collections::BTreeSet;
use std::io::{self, Read, Seek, SeekFrom, Write};

use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::{Compression, Crc};

use crate::archive::error::{ArchiveError, map_io_error};
use crate::archive::limits::{
    ArchiveEntryKind, ArchiveLimits, HARD_MAX_PATH_LEN, STREAM_CHUNK_BYTES, check_compression_ratio,
};
use crate::archive::path_guard::{
    MetaBudget, charge_extract_bytes, duplicate_key, validate_and_normalize_archive_path,
};

const LOCAL_HEADER_SIG: u32 = 0x0403_4b50;
const CD_HEADER_SIG: u32 = 0x0201_4b50;
const EOCD_SIG: u32 = 0x0605_4b50;
const ZIP64_EOCD_SIG: u32 = 0x0606_4b50;
const ZIP64_LOCATOR_SIG: u32 = 0x0706_4b50;

const METHOD_STORED: u16 = 0;
const METHOD_DEFLATE: u16 = 8;

const FLAG_ENCRYPTED: u16 = 0x0001;
const FLAG_UTF8: u16 = 0x0800;

/// Validated metadata for a single ZIP Central Directory entry.
#[derive(Clone, Debug)]
pub(crate) struct ZipEntryMeta {
    pub(crate) path: String,
    pub(crate) kind: ArchiveEntryKind,
    pub(crate) method: u16,
    pub(crate) crc32: u32,
    pub(crate) compressed_size: u64,
    pub(crate) uncompressed_size: u64,
    pub(crate) local_header_offset: u64,
    pub(crate) mode: Option<u32>,
    pub(crate) mtime: Option<u64>,
}

/// Parsed ZIP Central Directory index validated against `limits`.
pub(crate) struct ZipIndex {
    pub(crate) entries: Vec<ZipEntryMeta>,
    pub(crate) cd_offset: u64,
}

struct SharedCompressedCounter<R> {
    inner: R,
    bytes_read: u64,
}

impl<R: Read> Read for SharedCompressedCounter<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.bytes_read = self.bytes_read.saturating_add(n as u64);
        Ok(n)
    }
}

/// Cumulative compression-bomb tracker across Deflate entries in a single ZIP archive.
#[derive(Default)]
pub(crate) struct ZipBombTracker {
    deflate_compressed_total: u64,
    deflate_decompressed_total: u64,
    total_decompressed: u64,
}

impl ZipBombTracker {
    pub(crate) fn check_total_output(&self, limits: &ArchiveLimits) -> Result<(), ArchiveError> {
        if self.total_decompressed > limits.max_total_bytes {
            return Err(ArchiveError::LimitExceeded {
                reason: format!(
                    "total decompressed ZIP size exceeds max_total_bytes limit of {}",
                    limits.max_total_bytes
                ),
            });
        }
        Ok(())
    }
}

/// Parses and validates a ZIP archive's Central Directory without reading entry payloads.
pub(crate) fn read_zip_index<R: Read + Seek>(
    reader: &mut R,
    limits: &ArchiveLimits,
) -> Result<ZipIndex, ArchiveError> {
    let meta = MetaBudget::new();
    read_zip_index_budget(reader, limits, &Cell::new(0), &meta)
}

pub(crate) fn read_zip_index_budget<R: Read + Seek>(
    reader: &mut R,
    limits: &ArchiveLimits,
    total_bytes: &Cell<u64>,
    meta: &MetaBudget,
) -> Result<ZipIndex, ArchiveError> {
    limits.validate()?;

    let file_len = reader.seek(SeekFrom::End(0)).map_err(map_io_error)?;
    if file_len < 22 {
        return Err(ArchiveError::InvalidArchive {
            reason: "ZIP archive is smaller than minimum 22-byte EOCD record".to_owned(),
        });
    }

    let tail_len = file_len.min(22 + 65_535);
    let tail_start = file_len - tail_len;
    reader
        .seek(SeekFrom::Start(tail_start))
        .map_err(map_io_error)?;
    let mut tail = vec![0u8; tail_len as usize];
    reader.read_exact(&mut tail).map_err(map_io_error)?;

    let eocd_rel = find_eocd(&tail).ok_or_else(|| ArchiveError::InvalidArchive {
        reason: "ZIP End of Central Directory record not found".to_owned(),
    })?;
    let eocd_abs = tail_start + eocd_rel as u64;
    let eocd = &tail[eocd_rel..eocd_rel + 22];

    let disk_num = le_u16(&eocd[4..6]);
    let cd_disk = le_u16(&eocd[6..8]);
    let disk_entries = le_u16(&eocd[8..10]);
    let total_entries_16 = le_u16(&eocd[10..12]);
    let cd_size_32 = le_u32(&eocd[12..16]);
    let cd_offset_32 = le_u32(&eocd[16..20]);

    if disk_num != 0 || cd_disk != 0 || disk_entries != total_entries_16 {
        return Err(ArchiveError::InvalidArchive {
            reason: "multi-disk ZIP archives are not supported".to_owned(),
        });
    }

    let mut total_entries = u64::from(total_entries_16);
    let mut cd_size = u64::from(cd_size_32);
    let mut cd_offset = u64::from(cd_offset_32);
    let mut cd_end_limit = eocd_abs;

    if (total_entries_16 == u16::MAX || cd_size_32 == u32::MAX || cd_offset_32 == u32::MAX)
        && eocd_abs >= 20
    {
        let locator_offset = eocd_abs - 20;
        reader
            .seek(SeekFrom::Start(locator_offset))
            .map_err(map_io_error)?;
        let mut loc = [0u8; 20];
        reader.read_exact(&mut loc).map_err(map_io_error)?;
        if le_u32(&loc[0..4]) == ZIP64_LOCATOR_SIG {
            let loc_disk = le_u32(&loc[4..8]);
            let zip64_eocd_off = le_u64(&loc[8..16]);
            let total_disks = le_u32(&loc[16..20]);
            if loc_disk != 0
                || total_disks != 1
                || zip64_eocd_off
                    .checked_add(56)
                    .is_none_or(|end| end > locator_offset)
            {
                return Err(ArchiveError::InvalidArchive {
                    reason: "invalid Zip64 EOCD locator".to_owned(),
                });
            }
            reader
                .seek(SeekFrom::Start(zip64_eocd_off))
                .map_err(map_io_error)?;
            let mut z64 = [0u8; 56];
            reader.read_exact(&mut z64).map_err(map_io_error)?;
            if le_u32(&z64[0..4]) != ZIP64_EOCD_SIG {
                return Err(ArchiveError::InvalidArchive {
                    reason: "invalid Zip64 EOCD signature".to_owned(),
                });
            }
            total_entries = le_u64(&z64[32..40]);
            cd_size = le_u64(&z64[40..48]);
            cd_offset = le_u64(&z64[48..56]);
            cd_end_limit = zip64_eocd_off;
        }
    }

    if total_entries > limits.max_entries as u64 {
        return Err(ArchiveError::LimitExceeded {
            reason: format!(
                "ZIP entry count {total_entries} exceeds max_entries limit of {}",
                limits.max_entries
            ),
        });
    }

    let cd_end = cd_offset
        .checked_add(cd_size)
        .ok_or_else(|| ArchiveError::InvalidArchive {
            reason: "ZIP central directory offset overflow".to_owned(),
        })?;
    if cd_end > cd_end_limit {
        return Err(ArchiveError::InvalidArchive {
            reason: "ZIP central directory extends past EOCD".to_owned(),
        });
    }

    reader
        .seek(SeekFrom::Start(cd_offset))
        .map_err(map_io_error)?;

    let mut entries = Vec::with_capacity((total_entries as usize).min(1024));
    let mut seen_paths = BTreeSet::new();

    let mut cd_read: u64 = 0;

    for _ in 0..total_entries {
        if cd_read.saturating_add(46) > cd_size {
            return Err(ArchiveError::InvalidArchive {
                reason: "truncated ZIP central directory header".to_owned(),
            });
        }
        let mut hdr = [0u8; 46];
        reader
            .read_exact(&mut hdr)
            .map_err(|_| ArchiveError::InvalidArchive {
                reason: "unexpected EOF reading ZIP central directory".to_owned(),
            })?;
        cd_read += 46;

        if le_u32(&hdr[0..4]) != CD_HEADER_SIG {
            return Err(ArchiveError::InvalidArchive {
                reason: "invalid ZIP central directory header signature".to_owned(),
            });
        }

        let flags = le_u16(&hdr[8..10]);
        let method = le_u16(&hdr[10..12]);
        let dos_time = le_u16(&hdr[12..14]);
        let dos_date = le_u16(&hdr[14..16]);
        let crc32 = le_u32(&hdr[16..20]);
        let comp_32 = le_u32(&hdr[20..24]);
        let uncomp_32 = le_u32(&hdr[24..28]);
        let name_len = usize::from(le_u16(&hdr[28..30]));
        let extra_len = usize::from(le_u16(&hdr[30..32]));
        let comment_len = usize::from(le_u16(&hdr[32..34]));
        let external_attrs = le_u32(&hdr[38..42]);
        let local_off_32 = le_u32(&hdr[42..46]);

        let var_len = (name_len + extra_len + comment_len) as u64;
        if cd_read.saturating_add(var_len) > cd_size {
            return Err(ArchiveError::InvalidArchive {
                reason: "ZIP central directory entry extends past CD bounds".to_owned(),
            });
        }

        if name_len > limits.max_path_len {
            return Err(ArchiveError::LimitExceeded {
                reason: format!(
                    "ZIP entry path length {name_len} exceeds max_path_len limit of {}",
                    limits.max_path_len
                ),
            });
        }

        let mut name_buf = vec![0u8; name_len];
        reader
            .read_exact(&mut name_buf)
            .map_err(|_| ArchiveError::InvalidArchive {
                reason: "unexpected EOF reading ZIP entry filename".to_owned(),
            })?;
        let mut extra_buf = vec![0u8; extra_len];
        reader
            .read_exact(&mut extra_buf)
            .map_err(|_| ArchiveError::InvalidArchive {
                reason: "unexpected EOF reading ZIP entry extra field".to_owned(),
            })?;
        if comment_len > 0 {
            reader
                .seek(SeekFrom::Current(comment_len as i64))
                .map_err(map_io_error)?;
        }
        cd_read += var_len;

        if flags & FLAG_ENCRYPTED != 0 {
            return Err(ArchiveError::UnsupportedEntryType {
                reason: "encrypted ZIP entries are not supported".to_owned(),
            });
        }
        if method != METHOD_STORED && method != METHOD_DEFLATE {
            return Err(ArchiveError::UnsupportedEntryType {
                reason: format!("unsupported ZIP compression method {method}"),
            });
        }

        let unix_mode_full = external_attrs >> 16;
        let unix_type = unix_mode_full & 0o170000;
        if unix_type == 0o120000 {
            return Err(ArchiveError::UnsupportedEntryType {
                reason: "ZIP symbolic link entries are forbidden".to_owned(),
            });
        }
        if unix_type != 0 && unix_type != 0o100000 && unix_type != 0o040000 {
            return Err(ArchiveError::UnsupportedEntryType {
                reason: format!("disallowed ZIP Unix file type 0o{unix_type:06o}"),
            });
        }

        let mut compressed_size = u64::from(comp_32);
        let mut uncompressed_size = u64::from(uncomp_32);
        let mut local_header_offset = u64::from(local_off_32);
        if comp_32 == u32::MAX || uncomp_32 == u32::MAX || local_off_32 == u32::MAX {
            parse_zip64_extra(
                &extra_buf,
                uncomp_32 == u32::MAX,
                comp_32 == u32::MAX,
                local_off_32 == u32::MAX,
                &mut uncompressed_size,
                &mut compressed_size,
                &mut local_header_offset,
            )?;
        }

        let raw_name = std::str::from_utf8(&name_buf).map_err(|_| ArchiveError::UnsafePath {
            reason: "ZIP entry filename is not valid UTF-8".to_owned(),
        })?;
        let is_dir = raw_name.ends_with('/')
            || unix_type == 0o040000
            || (unix_type == 0 && (external_attrs & 0x10) != 0);

        if is_dir && uncompressed_size != 0 {
            return Err(ArchiveError::InvalidArchive {
                reason: "ZIP directory entry has non-zero uncompressed size".to_owned(),
            });
        }

        let Some(norm_path) = validate_and_normalize_archive_path(
            raw_name,
            is_dir,
            limits.max_path_len,
            limits.max_depth,
        )?
        else {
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
        // The index retains `norm_path` even when the entry payload is empty.
        meta.charge(norm_path.len(), limits, Some(total_bytes))?;

        if uncompressed_size > limits.max_file_bytes {
            return Err(ArchiveError::LimitExceeded {
                reason: format!(
                    "ZIP entry size {uncompressed_size} exceeds max_file_bytes limit of {}",
                    limits.max_file_bytes
                ),
            });
        }

        charge_extract_bytes(total_bytes, uncompressed_size, limits).map_err(|_| {
            ArchiveError::LimitExceeded {
                reason: format!(
                    "ZIP total uncompressed size exceeds max_total_bytes limit of {}",
                    limits.max_total_bytes
                ),
            }
        })?;

        if local_header_offset >= cd_offset {
            return Err(ArchiveError::InvalidArchive {
                reason: "ZIP local header offset overlaps central directory".to_owned(),
            });
        }

        let mode = if unix_mode_full != 0 {
            Some(unix_mode_full & 0o7777)
        } else {
            None
        };
        let mtime = dos_datetime_to_unix(dos_date, dos_time);

        entries.push(ZipEntryMeta {
            path: norm_path,
            kind: if is_dir {
                ArchiveEntryKind::Directory
            } else {
                ArchiveEntryKind::File
            },
            method,
            crc32,
            compressed_size,
            uncompressed_size,
            local_header_offset,
            mode,
            mtime,
        });
    }

    Ok(ZipIndex { entries, cd_offset })
}

/// Streams and verifies a single ZIP file entry into `writer` in bounded 64 KiB chunks.
pub(crate) fn stream_zip_entry<R: Read + Seek, W: Write>(
    reader: &mut R,
    cd_offset: u64,
    entry: &ZipEntryMeta,
    limits: &ArchiveLimits,
    tracker: &mut ZipBombTracker,
    writer: &mut W,
) -> Result<u64, ArchiveError> {
    if entry.kind == ArchiveEntryKind::Directory {
        return Ok(0);
    }

    if entry.local_header_offset.saturating_add(30) > cd_offset {
        return Err(ArchiveError::InvalidArchive {
            reason: "ZIP local file header extends past central directory".to_owned(),
        });
    }

    reader
        .seek(SeekFrom::Start(entry.local_header_offset))
        .map_err(map_io_error)?;
    let mut lfh = [0u8; 30];
    reader
        .read_exact(&mut lfh)
        .map_err(|_| ArchiveError::InvalidArchive {
            reason: "unexpected EOF reading ZIP local file header".to_owned(),
        })?;
    if le_u32(&lfh[0..4]) != LOCAL_HEADER_SIG {
        return Err(ArchiveError::InvalidArchive {
            reason: "invalid ZIP local file header signature".to_owned(),
        });
    }

    let local_flags = le_u16(&lfh[6..8]);
    let local_method = le_u16(&lfh[8..10]);
    if (local_flags & FLAG_ENCRYPTED) != 0 || local_method != entry.method {
        return Err(ArchiveError::InvalidArchive {
            reason:
                "ZIP local file header flags or compression method mismatches central directory"
                    .to_owned(),
        });
    }

    let local_name_len = u64::from(le_u16(&lfh[26..28]));
    let local_extra_len = u64::from(le_u16(&lfh[28..30]));
    let max_lfh_name_bytes = u64::try_from(HARD_MAX_PATH_LEN.saturating_add(256)).unwrap_or(4352);
    if local_name_len > max_lfh_name_bytes {
        return Err(ArchiveError::LimitExceeded {
            reason: "ZIP local file header filename exceeds path limit".to_owned(),
        });
    }
    let data_start = entry
        .local_header_offset
        .checked_add(30)
        .and_then(|v| v.checked_add(local_name_len))
        .and_then(|v| v.checked_add(local_extra_len))
        .ok_or_else(|| ArchiveError::InvalidArchive {
            reason: "ZIP local data offset overflow".to_owned(),
        })?;
    let data_end = data_start
        .checked_add(entry.compressed_size)
        .ok_or_else(|| ArchiveError::InvalidArchive {
            reason: "ZIP entry compressed range overflow".to_owned(),
        })?;
    if data_end > cd_offset {
        return Err(ArchiveError::InvalidArchive {
            reason: "ZIP entry payload overlaps central directory".to_owned(),
        });
    }

    // Cross-check Local File Header filename against Central Directory normalized path.
    let mut local_name_buf = vec![0u8; usize::try_from(local_name_len).unwrap_or(0)];
    reader
        .read_exact(&mut local_name_buf)
        .map_err(|_| ArchiveError::InvalidArchive {
            reason: "unexpected EOF reading ZIP local file header filename".to_owned(),
        })?;
    let local_name_str =
        std::str::from_utf8(&local_name_buf).map_err(|_| ArchiveError::UnsafePath {
            reason: "ZIP local file header path is not valid UTF-8".to_owned(),
        })?;
    let Some(local_norm) = validate_and_normalize_archive_path(
        local_name_str,
        false,
        limits.max_path_len,
        limits.max_depth,
    )?
    else {
        return Err(ArchiveError::InvalidArchive {
            reason: "ZIP local file header path mismatches central directory".to_owned(),
        });
    };
    if local_norm != entry.path {
        return Err(ArchiveError::InvalidArchive {
            reason: "ZIP local file header path mismatches central directory".to_owned(),
        });
    }

    reader
        .seek(SeekFrom::Start(data_start))
        .map_err(map_io_error)?;

    let mut crc = Crc::new();
    let mut scratch = [0u8; STREAM_CHUNK_BYTES];
    let mut written: u64 = 0;

    match entry.method {
        METHOD_STORED => {
            if entry.compressed_size != entry.uncompressed_size {
                return Err(ArchiveError::InvalidArchive {
                    reason: "Stored ZIP entry compressed and uncompressed sizes differ".to_owned(),
                });
            }
            let mut remaining = entry.uncompressed_size;
            while remaining > 0 {
                let want =
                    usize::try_from(remaining.min(scratch.len() as u64)).unwrap_or(scratch.len());
                let n = reader.read(&mut scratch[..want]).map_err(map_io_error)?;
                if n == 0 {
                    return Err(ArchiveError::InvalidArchive {
                        reason: "unexpected EOF inside Stored ZIP entry".to_owned(),
                    });
                }
                tracker.total_decompressed = tracker.total_decompressed.saturating_add(n as u64);
                tracker.check_total_output(limits)?;

                crc.update(&scratch[..n]);
                writer.write_all(&scratch[..n]).map_err(map_io_error)?;
                remaining -= n as u64;
                written = written.saturating_add(n as u64);
            }
        }
        METHOD_DEFLATE => {
            let limited = reader.by_ref().take(entry.compressed_size);
            let counted = SharedCompressedCounter {
                inner: limited,
                bytes_read: 0,
            };
            let mut decoder = DeflateDecoder::new(counted);

            loop {
                let n = decoder
                    .read(&mut scratch)
                    .map_err(|err| ArchiveError::InvalidArchive {
                        reason: format!("ZIP deflate stream error: {err}"),
                    })?;
                if n == 0 {
                    break;
                }
                written = written.saturating_add(n as u64);
                tracker.total_decompressed = tracker.total_decompressed.saturating_add(n as u64);
                tracker.deflate_decompressed_total =
                    tracker.deflate_decompressed_total.saturating_add(n as u64);

                let entry_comp = decoder.get_ref().bytes_read;
                check_compression_ratio(entry_comp, written, limits.max_compression_ratio)?;
                check_compression_ratio(
                    tracker.deflate_compressed_total.saturating_add(entry_comp),
                    tracker.deflate_decompressed_total,
                    limits.max_compression_ratio,
                )?;

                if written > limits.max_file_bytes {
                    return Err(ArchiveError::LimitExceeded {
                        reason: format!(
                            "decompressed ZIP entry exceeds max_file_bytes limit of {}",
                            limits.max_file_bytes
                        ),
                    });
                }
                tracker.check_total_output(limits)?;

                crc.update(&scratch[..n]);
                writer.write_all(&scratch[..n]).map_err(map_io_error)?;
            }

            let entry_comp_consumed = decoder.into_inner().bytes_read;
            tracker.deflate_compressed_total = tracker
                .deflate_compressed_total
                .saturating_add(entry_comp_consumed);

            if written != entry.uncompressed_size {
                return Err(ArchiveError::InvalidArchive {
                    reason: format!(
                        "ZIP entry uncompressed size mismatch (expected {}, got {written})",
                        entry.uncompressed_size
                    ),
                });
            }
        }
        other => {
            return Err(ArchiveError::UnsupportedEntryType {
                reason: format!("unsupported ZIP compression method {other}"),
            });
        }
    }

    if crc.sum() != entry.crc32 {
        return Err(ArchiveError::InvalidArchive {
            reason: format!(
                "ZIP entry CRC-32 mismatch (expected 0x{:08x}, got 0x{:08x})",
                entry.crc32,
                crc.sum()
            ),
        });
    }

    Ok(written)
}

struct WrittenZipEntry {
    zip_path: String,
    method: u16,
    dos_time: u16,
    dos_date: u16,
    crc32: u32,
    compressed_size: u64,
    uncompressed_size: u64,
    local_header_offset: u64,
    external_attrs: u32,
}

/// Streaming PKZIP writer supporting Stored + Deflate + CRC-32 + Zip64 EOCD fallback.
pub(crate) struct ZipWriter<'a, W: Write + Seek> {
    writer: W,
    compression: Option<Compression>,
    entries: Vec<WrittenZipEntry>,
    /// Operation-wide metadata budget. Central-directory paths share this with
    /// collected source paths instead of a writer-local 64 MiB cap.
    meta: &'a MetaBudget,
    limits: ArchiveLimits,
}

impl<'a, W: Write + Seek> ZipWriter<'a, W> {
    /// Starts a writer that charges central-directory paths against `meta`.
    ///
    /// `meta` is the single [`MetaBudget`] for this pack. Callers that already
    /// charged source paths must pass that same budget.
    pub(crate) fn new(
        writer: W,
        level: Option<i32>,
        limits: &ArchiveLimits,
        meta: &'a MetaBudget,
    ) -> Self {
        let compression = match level {
            Some(0) => None,
            Some(lvl) => Some(Compression::new(lvl.clamp(1, 9) as u32)),
            None => Some(Compression::default()),
        };
        Self {
            writer,
            compression,
            entries: Vec::new(),
            meta,
            limits: limits.clone(),
        }
    }

    pub(crate) fn write_entry_from_slice(
        &mut self,
        norm_path: &str,
        kind: ArchiveEntryKind,
        data: &[u8],
        mode: Option<u32>,
        mtime: Option<u64>,
    ) -> Result<(), ArchiveError> {
        let mut cursor = io::Cursor::new(data);
        self.write_entry_from_reader(norm_path, kind, &mut cursor, data.len() as u64, mode, mtime)
    }

    pub(crate) fn write_entry_from_reader<R: Read>(
        &mut self,
        norm_path: &str,
        kind: ArchiveEntryKind,
        reader: &mut R,
        expected_size: u64,
        mode: Option<u32>,
        mtime: Option<u64>,
    ) -> Result<(), ArchiveError> {
        let path_len = match kind {
            ArchiveEntryKind::Directory => norm_path.len().saturating_add(1),
            ArchiveEntryKind::File => norm_path.len(),
        };
        // Charge the retained central-directory path before it is stored, so a
        // zero-payload ZIP cannot keep more than 64 MiB of entry paths.
        self.meta.charge(path_len, &self.limits, None)?;
        let zip_path = match kind {
            ArchiveEntryKind::Directory => format!("{norm_path}/"),
            ArchiveEntryKind::File => norm_path.to_owned(),
        };
        let name_bytes = zip_path.as_bytes();
        let name_len =
            u16::try_from(name_bytes.len()).map_err(|_| ArchiveError::LimitExceeded {
                reason: "ZIP entry path exceeds 65535-byte header field".to_owned(),
            })?;

        let (dos_date, dos_time) = mtime.map_or((0x5421, 0), unix_to_dos_datetime);
        let local_header_offset = self.writer.stream_position().map_err(map_io_error)?;

        let use_deflate =
            kind == ArchiveEntryKind::File && expected_size > 0 && self.compression.is_some();
        let method = if use_deflate {
            METHOD_DEFLATE
        } else {
            METHOD_STORED
        };

        let mut lfh = [0u8; 30];
        lfh[0..4].copy_from_slice(&LOCAL_HEADER_SIG.to_le_bytes());
        lfh[4..6].copy_from_slice(&20u16.to_le_bytes()); // version needed: 2.0
        lfh[6..8].copy_from_slice(&FLAG_UTF8.to_le_bytes());
        lfh[8..10].copy_from_slice(&method.to_le_bytes());
        lfh[10..12].copy_from_slice(&dos_time.to_le_bytes());
        lfh[12..14].copy_from_slice(&dos_date.to_le_bytes());
        // crc, compressed_size, uncompressed_size patched after streaming payload.
        lfh[26..28].copy_from_slice(&name_len.to_le_bytes());
        // extra_len = 0 (or 20 bytes Zip64 extra when sizes exceed u32::MAX, checked below).

        let needs_zip64_lfh = expected_size >= u64::from(u32::MAX);
        if needs_zip64_lfh {
            lfh[4..6].copy_from_slice(&45u16.to_le_bytes());
            lfh[28..30].copy_from_slice(&20u16.to_le_bytes());
        }

        self.writer.write_all(&lfh).map_err(map_io_error)?;
        self.writer.write_all(name_bytes).map_err(map_io_error)?;
        if needs_zip64_lfh {
            let placeholder = [0u8; 20];
            self.writer.write_all(&placeholder).map_err(map_io_error)?;
        }

        let payload_start = self.writer.stream_position().map_err(map_io_error)?;
        let mut crc = Crc::new();
        let mut uncompressed_size: u64 = 0;

        if kind == ArchiveEntryKind::File {
            let mut bounded_reader = reader.take(expected_size.saturating_add(1));
            let mut buf = [0u8; STREAM_CHUNK_BYTES];
            if let Some(comp) = self.compression.filter(|_| use_deflate) {
                let mut encoder = DeflateEncoder::new(&mut self.writer, comp);
                loop {
                    let n = bounded_reader.read(&mut buf).map_err(map_io_error)?;
                    if n == 0 {
                        break;
                    }
                    uncompressed_size = uncompressed_size.saturating_add(n as u64);
                    if uncompressed_size > expected_size {
                        return Err(ArchiveError::LimitExceeded {
                            reason: "source file grew past expected size while writing zip entry"
                                .to_owned(),
                        });
                    }
                    crc.update(&buf[..n]);
                    encoder.write_all(&buf[..n]).map_err(map_io_error)?;
                }
                encoder.finish().map_err(map_io_error)?;
            } else {
                loop {
                    let n = bounded_reader.read(&mut buf).map_err(map_io_error)?;
                    if n == 0 {
                        break;
                    }
                    uncompressed_size = uncompressed_size.saturating_add(n as u64);
                    if uncompressed_size > expected_size {
                        return Err(ArchiveError::LimitExceeded {
                            reason: "source file grew past expected size while writing zip entry"
                                .to_owned(),
                        });
                    }
                    crc.update(&buf[..n]);
                    self.writer.write_all(&buf[..n]).map_err(map_io_error)?;
                }
            }
        }

        // ARCHIVE-20: a source that shrank mid-read must fail loudly (as TAR
        // does), never silently store a truncated entry.
        if kind == ArchiveEntryKind::File && uncompressed_size != expected_size {
            return Err(ArchiveError::Io {
                reason: "source file changed size while archiving".to_owned(),
                source: None,
            });
        }

        let payload_end = self.writer.stream_position().map_err(map_io_error)?;
        let compressed_size = payload_end - payload_start;
        let crc32 = crc.sum();

        // Patch CRC and sizes in Local File Header.
        self.writer
            .seek(SeekFrom::Start(local_header_offset + 14))
            .map_err(map_io_error)?;
        let comp_32 = if needs_zip64_lfh {
            u32::MAX
        } else {
            u32::try_from(compressed_size).unwrap_or(u32::MAX)
        };
        let uncomp_32 = if needs_zip64_lfh {
            u32::MAX
        } else {
            u32::try_from(uncompressed_size).unwrap_or(u32::MAX)
        };
        self.writer
            .write_all(&crc32.to_le_bytes())
            .map_err(map_io_error)?;
        self.writer
            .write_all(&comp_32.to_le_bytes())
            .map_err(map_io_error)?;
        self.writer
            .write_all(&uncomp_32.to_le_bytes())
            .map_err(map_io_error)?;

        if needs_zip64_lfh {
            self.writer
                .seek(SeekFrom::Start(
                    local_header_offset + 30 + u64::from(name_len),
                ))
                .map_err(map_io_error)?;
            let mut z64_extra = [0u8; 20];
            z64_extra[0..2].copy_from_slice(&0x0001u16.to_le_bytes());
            z64_extra[2..4].copy_from_slice(&16u16.to_le_bytes());
            z64_extra[4..12].copy_from_slice(&uncompressed_size.to_le_bytes());
            z64_extra[12..20].copy_from_slice(&compressed_size.to_le_bytes());
            self.writer.write_all(&z64_extra).map_err(map_io_error)?;
        }

        self.writer
            .seek(SeekFrom::Start(payload_end))
            .map_err(map_io_error)?;

        let external_attrs = match kind {
            ArchiveEntryKind::Directory => {
                let perm = mode.map_or(0o755, |m| m & 0o777);
                ((0o040_000 | perm) << 16) | 0x10
            }
            ArchiveEntryKind::File => {
                let perm = mode.map_or(0o644, |m| m & 0o777);
                (0o100_000 | perm) << 16
            }
        };

        self.entries.push(WrittenZipEntry {
            zip_path,
            method,
            dos_time,
            dos_date,
            crc32,
            compressed_size,
            uncompressed_size,
            local_header_offset,
            external_attrs,
        });

        Ok(())
    }

    pub(crate) fn finish(mut self) -> Result<W, ArchiveError> {
        let cd_offset = self.writer.stream_position().map_err(map_io_error)?;

        for entry in &self.entries {
            let name_bytes = entry.zip_path.as_bytes();
            let name_len = name_bytes.len() as u16;
            let needs_z64_uncomp = entry.uncompressed_size >= u64::from(u32::MAX);
            let needs_z64_comp = entry.compressed_size >= u64::from(u32::MAX);
            let needs_z64_off = entry.local_header_offset >= u64::from(u32::MAX);

            let mut z64_fields = Vec::new();
            if needs_z64_uncomp {
                z64_fields.extend_from_slice(&entry.uncompressed_size.to_le_bytes());
            }
            if needs_z64_comp {
                z64_fields.extend_from_slice(&entry.compressed_size.to_le_bytes());
            }
            if needs_z64_off {
                z64_fields.extend_from_slice(&entry.local_header_offset.to_le_bytes());
            }
            let extra_len: u16 = if z64_fields.is_empty() {
                0
            } else {
                (4 + z64_fields.len()) as u16
            };

            let ver_needed: u16 = if extra_len > 0 { 45 } else { 20 };
            let comp_32 = if needs_z64_comp {
                u32::MAX
            } else {
                entry.compressed_size as u32
            };
            let uncomp_32 = if needs_z64_uncomp {
                u32::MAX
            } else {
                entry.uncompressed_size as u32
            };
            let off_32 = if needs_z64_off {
                u32::MAX
            } else {
                entry.local_header_offset as u32
            };

            let mut cd = [0u8; 46];
            cd[0..4].copy_from_slice(&CD_HEADER_SIG.to_le_bytes());
            cd[4..6].copy_from_slice(&((3u16 << 8) | 20u16).to_le_bytes()); // Unix + 2.0
            cd[6..8].copy_from_slice(&ver_needed.to_le_bytes());
            cd[8..10].copy_from_slice(&FLAG_UTF8.to_le_bytes());
            cd[10..12].copy_from_slice(&entry.method.to_le_bytes());
            cd[12..14].copy_from_slice(&entry.dos_time.to_le_bytes());
            cd[14..16].copy_from_slice(&entry.dos_date.to_le_bytes());
            cd[16..20].copy_from_slice(&entry.crc32.to_le_bytes());
            cd[20..24].copy_from_slice(&comp_32.to_le_bytes());
            cd[24..28].copy_from_slice(&uncomp_32.to_le_bytes());
            cd[28..30].copy_from_slice(&name_len.to_le_bytes());
            cd[30..32].copy_from_slice(&extra_len.to_le_bytes());
            cd[38..42].copy_from_slice(&entry.external_attrs.to_le_bytes());
            cd[42..46].copy_from_slice(&off_32.to_le_bytes());

            self.writer.write_all(&cd).map_err(map_io_error)?;
            self.writer.write_all(name_bytes).map_err(map_io_error)?;
            if !z64_fields.is_empty() {
                self.writer
                    .write_all(&0x0001u16.to_le_bytes())
                    .map_err(map_io_error)?;
                self.writer
                    .write_all(&(z64_fields.len() as u16).to_le_bytes())
                    .map_err(map_io_error)?;
                self.writer.write_all(&z64_fields).map_err(map_io_error)?;
            }
        }

        let cd_end = self.writer.stream_position().map_err(map_io_error)?;
        let cd_size = cd_end - cd_offset;
        let total_entries = self.entries.len() as u64;

        let needs_zip64_eocd = total_entries >= u64::from(u16::MAX)
            || cd_size >= u64::from(u32::MAX)
            || cd_offset >= u64::from(u32::MAX);

        if needs_zip64_eocd {
            let z64_eocd_offset = cd_end;
            let mut z64 = [0u8; 56];
            z64[0..4].copy_from_slice(&ZIP64_EOCD_SIG.to_le_bytes());
            z64[4..12].copy_from_slice(&44u64.to_le_bytes());
            z64[12..14].copy_from_slice(&((3u16 << 8) | 45u16).to_le_bytes());
            z64[14..16].copy_from_slice(&45u16.to_le_bytes());
            z64[24..32].copy_from_slice(&total_entries.to_le_bytes());
            z64[32..40].copy_from_slice(&total_entries.to_le_bytes());
            z64[40..48].copy_from_slice(&cd_size.to_le_bytes());
            z64[48..56].copy_from_slice(&cd_offset.to_le_bytes());
            self.writer.write_all(&z64).map_err(map_io_error)?;

            let mut loc = [0u8; 20];
            loc[0..4].copy_from_slice(&ZIP64_LOCATOR_SIG.to_le_bytes());
            loc[8..16].copy_from_slice(&z64_eocd_offset.to_le_bytes());
            loc[16..20].copy_from_slice(&1u32.to_le_bytes());
            self.writer.write_all(&loc).map_err(map_io_error)?;
        }

        let entries_16 = total_entries.min(u64::from(u16::MAX)) as u16;
        let cd_size_32 = cd_size.min(u64::from(u32::MAX)) as u32;
        let cd_offset_32 = cd_offset.min(u64::from(u32::MAX)) as u32;

        let mut eocd = [0u8; 22];
        eocd[0..4].copy_from_slice(&EOCD_SIG.to_le_bytes());
        eocd[8..10].copy_from_slice(&entries_16.to_le_bytes());
        eocd[10..12].copy_from_slice(&entries_16.to_le_bytes());
        eocd[12..16].copy_from_slice(&cd_size_32.to_le_bytes());
        eocd[16..20].copy_from_slice(&cd_offset_32.to_le_bytes());
        self.writer.write_all(&eocd).map_err(map_io_error)?;
        self.writer.flush().map_err(map_io_error)?;

        Ok(self.writer)
    }
}

fn find_eocd(tail: &[u8]) -> Option<usize> {
    if tail.len() < 22 {
        return None;
    }
    let mut i = tail.len() - 22;
    loop {
        if le_u32(&tail[i..i + 4]) == EOCD_SIG {
            let comment_len = usize::from(le_u16(&tail[i + 20..i + 22]));
            if i + 22 + comment_len == tail.len() {
                return Some(i);
            }
        }
        if i == 0 {
            break;
        }
        i -= 1;
    }
    None
}

fn parse_zip64_extra(
    extra: &[u8],
    need_uncomp: bool,
    need_comp: bool,
    need_offset: bool,
    uncomp: &mut u64,
    comp: &mut u64,
    offset: &mut u64,
) -> Result<(), ArchiveError> {
    let mut pos = 0;
    while pos + 4 <= extra.len() {
        let id = le_u16(&extra[pos..pos + 2]);
        let size = usize::from(le_u16(&extra[pos + 2..pos + 4]));
        pos += 4;
        if pos + size > extra.len() {
            return Err(ArchiveError::InvalidArchive {
                reason: "truncated ZIP extra field".to_owned(),
            });
        }
        if id == 0x0001 {
            let data = &extra[pos..pos + size];
            let mut off = 0;
            if need_uncomp {
                if off + 8 > data.len() {
                    return Err(ArchiveError::InvalidArchive {
                        reason: "truncated Zip64 uncompressed size".to_owned(),
                    });
                }
                *uncomp = le_u64(&data[off..off + 8]);
                off += 8;
            }
            if need_comp {
                if off + 8 > data.len() {
                    return Err(ArchiveError::InvalidArchive {
                        reason: "truncated Zip64 compressed size".to_owned(),
                    });
                }
                *comp = le_u64(&data[off..off + 8]);
                off += 8;
            }
            if need_offset {
                if off + 8 > data.len() {
                    return Err(ArchiveError::InvalidArchive {
                        reason: "truncated Zip64 local header offset".to_owned(),
                    });
                }
                *offset = le_u64(&data[off..off + 8]);
            }
            return Ok(());
        }
        pos += size;
    }
    Err(ArchiveError::InvalidArchive {
        reason: "missing Zip64 extended information extra field".to_owned(),
    })
}

fn unix_to_dos_datetime(unix_secs: u64) -> (u16, u16) {
    let days = (unix_secs / 86_400) as i64;
    let secs_of_day = (unix_secs % 86_400) as u32;
    let (year, month, day) = civil_from_days(days);
    if year < 1980 {
        return (0x0021, 0);
    }
    let year_clamped = (year - 1980).clamp(0, 127) as u16;
    let dos_date = (year_clamped << 9) | ((month as u16) << 5) | (day as u16);
    let hour = (secs_of_day / 3600) as u16;
    let min = ((secs_of_day % 3600) / 60) as u16;
    let sec2 = ((secs_of_day % 60) / 2) as u16;
    let dos_time = (hour << 11) | (min << 5) | sec2;
    (dos_date, dos_time)
}

fn dos_datetime_to_unix(dos_date: u16, dos_time: u16) -> Option<u64> {
    if dos_date == 0 {
        return None;
    }
    let year = i64::from((dos_date >> 9) & 0x7f) + 1980;
    let month = u32::from((dos_date >> 5) & 0x0f);
    let day = u32::from(dos_date & 0x1f);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let hour = u64::from((dos_time >> 11) & 0x1f);
    let min = u64::from((dos_time >> 5) & 0x3f);
    let sec = u64::from(dos_time & 0x1f) * 2;
    if hour > 23 || min > 59 || sec > 59 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    if days < 0 {
        return None;
    }
    Some((days as u64) * 86_400 + hour * 3600 + min * 60 + sec)
}

// Howard Hinnant's civil calendar conversions (public domain).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let y = y + i64::from(m <= 2);
    (y, m, d)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - i64::from(m <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m64 = u64::from(m);
    let doy = (153 * (if m64 > 2 { m64 - 3 } else { m64 + 9 }) + 2) / 5 + u64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

#[inline]
fn le_u16(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}

#[inline]
fn le_u32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

#[inline]
fn le_u64(b: &[u8]) -> u64 {
    u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}
