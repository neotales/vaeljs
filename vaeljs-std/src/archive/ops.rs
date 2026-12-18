//! Public archive operations (`pack_bytes`, `unpack_bytes`, `list_file`,
//! `read_entry_file`, `extract_file`, `create_file`).

use std::cell::Cell;
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use flate2::bufread::DeflateDecoder;
use flate2::write::GzEncoder;
use flate2::{Compression, Crc};

use crate::archive::error::{ArchiveError, map_io_error};
use crate::archive::format::{ArchiveFormat, detect_format_from_bytes, detect_format_from_path};
use crate::archive::limits::{
    ArchiveEntryInfo, ArchiveEntryKind, ArchiveLimits, CreateOptions, CreateResult, CreateSource,
    ExtractOptions, ExtractResult, PackEntry, UnpackedEntry,
};
use crate::archive::path_guard::{
    ExtractPins, MetaBudget, apply_extract_file_metadata, apply_strip_components,
    create_unique_temp_file, duplicate_key, is_symlink_or_reparse, open_safe_source_file,
    validate_and_normalize_archive_path, validate_host_path,
};
use crate::archive::tar::{
    COMPRESSED_INPUT_LIMIT_MSG, CompressedCounterReader, DecompressGuardReader,
    MEMBER_COUNT_LIMIT_MSG, TarWriter, ZERO_OUTPUT_LIMIT_MSG, read_tar_stream,
    read_tar_stream_budget,
};
use crate::archive::zip_fmt::{
    ZipBombTracker, ZipWriter, read_zip_index, read_zip_index_budget, stream_zip_entry,
};

/// Packs in-memory [`PackEntry`] items into a `tar`, `tar.gz`, `tar.zst`, `tar.xz`, `tar.bz2`, or `zip` byte buffer.
///
/// Validates all entry paths against [`ArchiveLimits::default()`], rejects duplicate paths,
/// uses USTAR + PAX extended headers for TAR paths longer than 100 bytes, and writes
/// Stored/Deflate + CRC-32 for ZIP archives.
pub fn pack_bytes(
    entries: &[PackEntry],
    format: ArchiveFormat,
    level: Option<i32>,
) -> Result<Vec<u8>, ArchiveError> {
    pack_bytes_with_limits(entries, format, level, &ArchiveLimits::default())
}

/// Packs in-memory entries under caller-supplied `limits` (ARCHIVE-24).
///
/// # Errors
///
/// Returns [`ArchiveError::LimitExceeded`] if `limits` fall outside the hard
/// ceilings or the entries exceed them, plus the same validation errors as
/// [`pack_bytes`].
pub fn pack_bytes_with_limits(
    entries: &[PackEntry],
    format: ArchiveFormat,
    level: Option<i32>,
    limits_in: &ArchiveLimits,
) -> Result<Vec<u8>, ArchiveError> {
    limits_in.validate()?;
    validate_compression_level(format, level)?;
    let limits = limits_in;
    if entries.len() > limits.max_entries {
        return Err(ArchiveError::LimitExceeded {
            reason: format!(
                "entry count {} exceeds max_entries limit of {}",
                entries.len(),
                limits.max_entries
            ),
        });
    }

    let mut validated = Vec::with_capacity(entries.len());
    let mut seen = BTreeSet::new();
    let mut total_bytes: u64 = 0;
    // Conservative upper bound on the serialized TAR stream (1024-byte EOF
    // marker plus, per entry, the 512-byte block header, a possible PAX
    // header+body, and 512-alignment padding). Used only to clamp the XZ
    // encoder dictionary to what the known input size can ever reference.
    let mut estimated_tar_bytes: u64 = 1024;
    let meta = MetaBudget::new();

    for entry in entries {
        let is_dir = entry.kind == ArchiveEntryKind::Directory;
        if is_dir && !entry.data.is_empty() {
            return Err(ArchiveError::InvalidArchive {
                reason: "directory PackEntry must have empty data".to_owned(),
            });
        }
        let Some(norm_path) = validate_and_normalize_archive_path(
            &entry.path,
            is_dir,
            limits.max_path_len,
            limits.max_depth,
        )?
        else {
            return Err(ArchiveError::UnsafePath {
                reason: "cannot pack root `.` entry directly".to_owned(),
            });
        };
        let key = duplicate_key(&norm_path);
        let key_len = key.len();
        if !seen.insert(key) {
            return Err(ArchiveError::DuplicateEntry);
        }
        meta.charge(key_len.saturating_add(norm_path.len()), limits, None)?;
        let size = entry.data.len() as u64;
        if size > limits.max_file_bytes {
            return Err(ArchiveError::LimitExceeded {
                reason: format!(
                    "entry size {size} exceeds max_file_bytes limit of {}",
                    limits.max_file_bytes
                ),
            });
        }
        total_bytes = total_bytes
            .checked_add(size)
            .filter(|&t| t <= limits.max_total_bytes)
            .ok_or_else(|| ArchiveError::LimitExceeded {
                reason: format!(
                    "total entry bytes exceed max_total_bytes limit of {}",
                    limits.max_total_bytes
                ),
            })?;
        let padded_size = size.saturating_add(511) & !511u64;
        estimated_tar_bytes = estimated_tar_bytes
            .saturating_add(8192)
            .saturating_add(padded_size);
        validated.push((norm_path, entry));
    }

    match format {
        ArchiveFormat::Tar => {
            let mut tar = TarWriter::new(Vec::new());
            for (norm_path, entry) in validated {
                tar.write_entry_from_slice(
                    &norm_path,
                    entry.kind,
                    &entry.data,
                    entry.mode,
                    entry.mtime,
                )?;
            }
            tar.finish()
        }
        ArchiveFormat::TarGz => {
            let comp = gzip_compression(level);
            let gz = GzEncoder::new(Vec::new(), comp);
            let mut tar = TarWriter::new(gz);
            for (norm_path, entry) in validated {
                tar.write_entry_from_slice(
                    &norm_path,
                    entry.kind,
                    &entry.data,
                    entry.mode,
                    entry.mtime,
                )?;
            }
            let gz = tar.finish()?;
            gz.finish().map_err(map_io_error)
        }
        ArchiveFormat::TarZst => {
            let zlevel = zstd_compression_level(level);
            let mut enc =
                zstd::stream::write::Encoder::new(Vec::new(), zlevel).map_err(map_io_error)?;
            // ARCHIVE-13: bound the frame window to what our decoder accepts
            // so levels 20-22 never emit self-unreadable frames.
            enc.window_log(MAX_ZSTD_WINDOW_LOG).map_err(map_io_error)?;
            let mut tar = TarWriter::new(enc);
            for (norm_path, entry) in validated {
                tar.write_entry_from_slice(
                    &norm_path,
                    entry.kind,
                    &entry.data,
                    entry.mode,
                    entry.mtime,
                )?;
            }
            let enc = tar.finish()?;
            enc.finish().map_err(map_io_error)
        }
        ArchiveFormat::TarXz => {
            let xz = lzma_rust2::XzWriter::new(
                Vec::new(),
                xz_options_capped(level, Some(estimated_tar_bytes)),
            )
            .map_err(map_io_error)?;
            let mut tar = TarWriter::new(xz);
            for (norm_path, entry) in validated {
                tar.write_entry_from_slice(
                    &norm_path,
                    entry.kind,
                    &entry.data,
                    entry.mode,
                    entry.mtime,
                )?;
            }
            let xz = tar.finish()?;
            xz.finish().map_err(map_io_error)
        }
        ArchiveFormat::TarBz2 => {
            let bz = bzip2::write::BzEncoder::new(Vec::new(), bzip2_compression(level));
            let mut tar = TarWriter::new(bz);
            for (norm_path, entry) in validated {
                tar.write_entry_from_slice(
                    &norm_path,
                    entry.kind,
                    &entry.data,
                    entry.mode,
                    entry.mtime,
                )?;
            }
            let bz = tar.finish()?;
            bz.finish().map_err(map_io_error)
        }
        ArchiveFormat::Zip => {
            let mut zip = ZipWriter::new(io::Cursor::new(Vec::new()), level, limits, &meta);
            for (norm_path, entry) in validated {
                zip.write_entry_from_slice(
                    &norm_path,
                    entry.kind,
                    &entry.data,
                    entry.mode,
                    entry.mtime,
                )?;
            }
            let cursor = zip.finish()?;
            Ok(cursor.into_inner())
        }
    }
}

/// Unpacks an in-memory archive buffer into validated [`UnpackedEntry`] values.
///
/// Enforces all path-traversal, symlink/special-entry, size/count, duplicate-entry,
/// pre-allocation, and compression-ratio bomb protections defined in `limits`.
pub fn unpack_bytes(
    archive_bytes: &[u8],
    format: Option<ArchiveFormat>,
    limits: &ArchiveLimits,
) -> Result<Vec<UnpackedEntry>, ArchiveError> {
    limits.validate()?;
    let resolved = format
        .or_else(|| detect_format_from_bytes(archive_bytes))
        .ok_or_else(|| ArchiveError::InvalidFormat {
            reason: "unable to detect archive format from bytes".to_owned(),
        })?;

    match resolved {
        ArchiveFormat::Tar => {
            let mut stream = DecompressGuardReader::new_uncompressed(archive_bytes, limits);
            unpack_tar_stream(&mut stream, limits)
        }
        ArchiveFormat::TarGz => {
            let counter = Rc::new(Cell::new(0));
            let counted = CompressedCounterReader::new(archive_bytes, Rc::clone(&counter));
            let gz = BoundedMultiGzDecoder::new(counted);
            let mut stream = DecompressGuardReader::new_compressed(gz, counter, limits);
            unpack_tar_stream(&mut stream, limits)
        }
        ArchiveFormat::TarZst => {
            let counter = Rc::new(Cell::new(0));
            let counted = CompressedCounterReader::new(archive_bytes, Rc::clone(&counter));
            let dec = new_bounded_zstd_decoder(counted, limits)?;
            let mut stream = DecompressGuardReader::new_compressed(dec, counter, limits);
            unpack_tar_stream(&mut stream, limits)
        }
        ArchiveFormat::TarXz => {
            let counter = Rc::new(Cell::new(0));
            let counted = CompressedCounterReader::new(archive_bytes, Rc::clone(&counter));
            let zero_output = Rc::new(Cell::new(0));
            let dec = new_bounded_xz_decoder(counted, Rc::clone(&zero_output));
            let mut stream = DecompressGuardReader::new_compressed(dec, counter, limits)
                .with_zero_output_watchdog(zero_output);
            unpack_tar_stream(&mut stream, limits)
        }
        ArchiveFormat::TarBz2 => {
            let counter = Rc::new(Cell::new(0));
            let counted = CompressedCounterReader::new(archive_bytes, Rc::clone(&counter));
            let zero_output = Rc::new(Cell::new(0));
            let dec = new_bounded_bz2_decoder(counted, Rc::clone(&zero_output));
            let mut stream = DecompressGuardReader::new_compressed(dec, counter, limits)
                .with_zero_output_watchdog(zero_output);
            unpack_tar_stream(&mut stream, limits)
        }
        ArchiveFormat::Zip => {
            let mut cursor = io::Cursor::new(archive_bytes);
            let index = read_zip_index(&mut cursor, limits)?;
            let mut tracker = ZipBombTracker::default();
            let mut out = Vec::with_capacity(index.entries.len());
            for entry in &index.entries {
                let mut data = Vec::new();
                if entry.kind == ArchiveEntryKind::File {
                    stream_zip_entry(
                        &mut cursor,
                        index.cd_offset,
                        entry,
                        limits,
                        &mut tracker,
                        &mut data,
                    )?;
                }
                out.push(UnpackedEntry {
                    path: entry.path.clone(),
                    kind: entry.kind,
                    size: entry.uncompressed_size,
                    data,
                    mode: entry.mode,
                    mtime: entry.mtime,
                });
            }
            Ok(out)
        }
    }
}

/// Lists validated entry metadata in an archive file without retaining entry payloads.
pub fn list_file(
    path: &Path,
    format: Option<ArchiveFormat>,
    limits: &ArchiveLimits,
) -> Result<Vec<ArchiveEntryInfo>, ArchiveError> {
    limits.validate()?;
    let (mut file, resolved) = open_archive_for_read(path, format)?;

    match resolved {
        ArchiveFormat::Tar
        | ArchiveFormat::TarGz
        | ArchiveFormat::TarZst
        | ArchiveFormat::TarXz
        | ArchiveFormat::TarBz2 => {
            let mut entries = Vec::new();
            let meta_budget = MetaBudget::new();
            visit_tar_file(
                &mut file,
                resolved,
                limits,
                &std::cell::Cell::new(0),
                &meta_budget,
                |meta, _payload| {
                    entries.push(ArchiveEntryInfo {
                        path: meta.path,
                        kind: meta.kind,
                        size: meta.size,
                        compressed_size: None,
                        mode: meta.mode,
                        mtime: meta.mtime,
                    });
                    Ok(true)
                },
            )?;
            Ok(entries)
        }
        ArchiveFormat::Zip => {
            let mut reader = BufReader::new(file);
            let index = read_zip_index(&mut reader, limits)?;
            Ok(index
                .entries
                .into_iter()
                .map(|e| ArchiveEntryInfo {
                    path: e.path,
                    kind: e.kind,
                    size: e.uncompressed_size,
                    compressed_size: Some(e.compressed_size),
                    mode: e.mode,
                    mtime: e.mtime,
                })
                .collect())
        }
    }
}

/// Reads and verifies a single regular file entry from an archive file on disk.
pub fn read_entry_file(
    path: &Path,
    entry_path: &str,
    format: Option<ArchiveFormat>,
    limits: &ArchiveLimits,
) -> Result<Vec<u8>, ArchiveError> {
    limits.validate()?;
    let Some(target) = validate_and_normalize_archive_path(
        entry_path,
        false,
        limits.max_path_len,
        limits.max_depth,
    )?
    else {
        return Err(ArchiveError::EntryNotFound);
    };

    let (mut file, resolved) = open_archive_for_read(path, format)?;

    match resolved {
        ArchiveFormat::Tar
        | ArchiveFormat::TarGz
        | ArchiveFormat::TarZst
        | ArchiveFormat::TarXz
        | ArchiveFormat::TarBz2 => {
            let mut found: Option<Vec<u8>> = None;
            let mut is_dir_match = false;
            let mut matches = 0usize;
            let meta_budget = MetaBudget::new();
            visit_tar_file(
                &mut file,
                resolved,
                limits,
                &std::cell::Cell::new(0),
                &meta_budget,
                |meta, payload| {
                    if meta.path == target {
                        matches += 1;
                        if matches > 1 && !limits.allow_duplicate_entries {
                            return Err(ArchiveError::DuplicateEntry);
                        }
                        if meta.kind == ArchiveEntryKind::Directory {
                            is_dir_match = true;
                            // Keep scanning after a directory hit so a later
                            // duplicate is rejected the same way ZIP does.
                            return Ok(true);
                        }
                        if found.is_none() {
                            found = Some(payload.read_to_vec()?);
                        }
                        return Ok(!limits.allow_duplicate_entries || found.is_none());
                    }
                    Ok(true)
                },
            )?;
            if is_dir_match {
                return Err(ArchiveError::UnsupportedEntryType {
                    reason: "requested archive entry is a directory, not a regular file".to_owned(),
                });
            }
            found.ok_or(ArchiveError::EntryNotFound)
        }
        ArchiveFormat::Zip => {
            let mut reader = BufReader::new(file);
            let index = read_zip_index(&mut reader, limits)?;
            let mut matched = None;
            let mut matches = 0usize;
            for entry in &index.entries {
                if entry.path == target {
                    matches += 1;
                    if matched.is_none() {
                        matched = Some(entry);
                    }
                    if !limits.allow_duplicate_entries && matches > 1 {
                        return Err(ArchiveError::DuplicateEntry);
                    }
                    if limits.allow_duplicate_entries {
                        break;
                    }
                }
            }
            let Some(entry) = matched else {
                return Err(ArchiveError::EntryNotFound);
            };
            if entry.kind == ArchiveEntryKind::Directory {
                return Err(ArchiveError::UnsupportedEntryType {
                    reason: "requested archive entry is a directory, not a regular file".to_owned(),
                });
            }
            let mut tracker = ZipBombTracker::default();
            let mut data = Vec::new();
            stream_zip_entry(
                &mut reader,
                index.cd_offset,
                entry,
                limits,
                &mut tracker,
                &mut data,
            )?;
            Ok(data)
        }
    }
}

/// Safely extracts an archive file into `dest_dir` using symlink/reparse guards,
/// `O_NOFOLLOW` / `FILE_FLAG_OPEN_REPARSE_POINT`, canonical containment checks,
/// and `create_new(true)` when `options.overwrite == false`.
pub fn extract_file(
    archive_path: &Path,
    dest_dir: &Path,
    options: &ExtractOptions,
) -> Result<ExtractResult, ArchiveError> {
    options.limits.validate()?;
    let (mut file, resolved) = open_archive_for_read(archive_path, options.format)?;
    let meta_budget = MetaBudget::new();
    let mut pins = ExtractPins::open(dest_dir, &meta_budget)?;

    let mut seen_stripped = BTreeSet::new();
    let mut entries_extracted: usize = 0;
    let mut files_extracted: usize = 0;
    let mut dirs_created: usize = 0;
    let mut bytes_written: u64 = 0;
    // ARCHIVE-17: directory mode/mtime applied after children land.
    let mut dir_meta: Vec<(usize, Option<u32>, Option<u64>)> = Vec::new();

    match resolved {
        ArchiveFormat::Tar
        | ArchiveFormat::TarGz
        | ArchiveFormat::TarZst
        | ArchiveFormat::TarXz
        | ArchiveFormat::TarBz2 => {
            let total = pins.total_bytes();
            visit_tar_file(
                &mut file,
                resolved,
                &options.limits,
                &total,
                &meta_budget,
                |meta, payload| {
                    let Some(rel_path) =
                        apply_strip_components(&meta.path, options.strip_components)
                    else {
                        return Ok(true);
                    };
                    if !options.limits.allow_duplicate_entries {
                        let key = duplicate_key(&rel_path);
                        let key_len = key.len();
                        if !seen_stripped.insert(key) {
                            return Err(ArchiveError::DuplicateEntry);
                        }
                        meta_budget.charge(key_len, &options.limits, Some(&total))?;
                    }

                    let segments: Vec<&str> = rel_path.split('/').collect();
                    match meta.kind {
                        ArchiveEntryKind::Directory => {
                            let dir_id = pins.ensure_dir(
                                &segments,
                                &options.limits,
                                entries_extracted + 1,
                                true,
                            )?;
                            dir_meta.push((dir_id, meta.mode, meta.mtime));
                            entries_extracted += 1;
                            dirs_created += 1;
                        }
                        ArchiveEntryKind::File => {
                            let (dir_segs, file_name) = (
                                &segments[..segments.len() - 1],
                                segments[segments.len() - 1],
                            );
                            let parent_dir = pins.ensure_dir(
                                dir_segs,
                                &options.limits,
                                entries_extracted + 1,
                                false,
                            )?;
                            // ARCHIVE-15/05: write+verify into a sibling temp;
                            // publish only on success, never truncate in place.
                            let (mut guard, mut out_file) = pins.create_temp(parent_dir)?;
                            let written = payload.copy_to_writer(&mut out_file)?;
                            out_file.flush().map_err(map_io_error)?;
                            out_file.sync_all().map_err(map_io_error)?;
                            apply_extract_file_metadata(&out_file, meta.mode, meta.mtime)?;
                            pins.publish(&mut guard, parent_dir, file_name, options.overwrite)?;
                            entries_extracted += 1;
                            files_extracted += 1;
                            bytes_written = bytes_written.saturating_add(written);
                        }
                    }
                    Ok(true)
                },
            )?;
            for (dir_id, mode, mtime) in dir_meta.iter().rev() {
                pins.apply_dir(*dir_id, *mode, *mtime)?;
            }
        }
        ArchiveFormat::Zip => {
            let mut reader = BufReader::new(file);
            let total = pins.total_bytes();
            let index = read_zip_index_budget(&mut reader, &options.limits, &total, &meta_budget)?;
            let mut tracker = ZipBombTracker::default();

            for entry in &index.entries {
                let Some(rel_path) = apply_strip_components(&entry.path, options.strip_components)
                else {
                    continue;
                };
                if !options.limits.allow_duplicate_entries {
                    let key = duplicate_key(&rel_path);
                    let key_len = key.len();
                    if !seen_stripped.insert(key) {
                        return Err(ArchiveError::DuplicateEntry);
                    }
                    meta_budget.charge(key_len, &options.limits, Some(&total))?;
                }

                let segments: Vec<&str> = rel_path.split('/').collect();
                match entry.kind {
                    ArchiveEntryKind::Directory => {
                        let dir_id = pins.ensure_dir(
                            &segments,
                            &options.limits,
                            entries_extracted + 1,
                            true,
                        )?;
                        dir_meta.push((dir_id, entry.mode, entry.mtime));
                        entries_extracted += 1;
                        dirs_created += 1;
                    }
                    ArchiveEntryKind::File => {
                        let (dir_segs, file_name) = (
                            &segments[..segments.len() - 1],
                            segments[segments.len() - 1],
                        );
                        let parent_dir = pins.ensure_dir(
                            dir_segs,
                            &options.limits,
                            entries_extracted + 1,
                            false,
                        )?;
                        let (mut guard, mut out_file) = pins.create_temp(parent_dir)?;
                        let written = stream_zip_entry(
                            &mut reader,
                            index.cd_offset,
                            entry,
                            &options.limits,
                            &mut tracker,
                            &mut out_file,
                        )?;
                        out_file.flush().map_err(map_io_error)?;
                        out_file.sync_all().map_err(map_io_error)?;
                        apply_extract_file_metadata(&out_file, entry.mode, entry.mtime)?;
                        pins.publish(&mut guard, parent_dir, file_name, options.overwrite)?;
                        entries_extracted += 1;
                        files_extracted += 1;
                        bytes_written = bytes_written.saturating_add(written);
                    }
                }
            }
            for (dir_id, mode, mtime) in dir_meta.iter().rev() {
                pins.apply_dir(*dir_id, *mode, *mtime)?;
            }
        }
    }

    Ok(ExtractResult {
        format: resolved,
        entries_extracted,
        files_extracted,
        dirs_created,
        bytes_written,
    })
}

struct CollectedSource {
    archive_path: String,
    kind: ArchiveEntryKind,
    host_path: Option<PathBuf>,
    #[cfg(unix)]
    pinned_parent: Option<usize>,
    #[cfg(unix)]
    pinned_name: Option<std::ffi::OsString>,
    size: u64,
    mode: Option<u32>,
    mtime: Option<u64>,
}

/// Creates an archive file at `dest_path` from host `sources`, walking directories safely
/// without following symlinks by default, streaming to a sibling temp file, and atomically
/// renaming into place.
pub fn create_file(
    dest_path: &Path,
    sources: &[CreateSource],
    options: &CreateOptions,
) -> Result<CreateResult, ArchiveError> {
    options.limits.validate()?;
    validate_host_path(dest_path)?;

    if dest_path.file_name().is_none() {
        return Err(ArchiveError::UnsafePath {
            reason: "archive destination path has no file name".to_owned(),
        });
    }
    let raw_bytes = dest_path.as_os_str().as_encoded_bytes();
    // A Unix filename may end in `\`. Only a trailing `/` means a directory.
    let trailing_separator = raw_bytes.last().copied().is_some_and(|b| {
        #[cfg(unix)]
        {
            b == b'/'
        }
        #[cfg(not(unix))]
        {
            b == b'/' || b == b'\\'
        }
    });
    if trailing_separator {
        return Err(ArchiveError::UnsafePath {
            reason: "archive destination path must name a file, not a directory".to_owned(),
        });
    }

    let resolved = options
        .format
        .or_else(|| detect_format_from_path(dest_path))
        .ok_or_else(|| ArchiveError::InvalidFormat {
            reason: "unable to infer archive format from destination path".to_owned(),
        })?;
    validate_compression_level(resolved, options.level)?;

    if !options.overwrite {
        match fs::symlink_metadata(dest_path) {
            Ok(_) => return Err(ArchiveError::AlreadyExists),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(map_io_error(err)),
        }
    } else if let Ok(meta) = fs::symlink_metadata(dest_path)
        && (is_symlink_or_reparse(&meta) || meta.is_dir())
    {
        return Err(ArchiveError::UnsafePath {
            reason: "refusing to overwrite directory or symbolic link at archive destination"
                .to_owned(),
        });
    }

    let mut collected = Vec::new();
    let mut seen_archive_paths = BTreeSet::new();
    let mut visited_dirs = BTreeSet::new();
    let mut total_payload_bytes: u64 = 0;
    let meta_budget = MetaBudget::new();
    #[cfg(unix)]
    let mut source_pins = Vec::new();
    // On Unix with follow_symlinks false, each top-level source is streamed
    // while its own root pin is open. Collecting first would reopen by path.
    #[cfg(unix)]
    let stream_pinned = !options.follow_symlinks;
    #[cfg(not(unix))]
    let stream_pinned = false;

    if !stream_pinned {
        for source in sources {
            collect_source_tree(
                source,
                options,
                &mut collected,
                &mut seen_archive_paths,
                &mut visited_dirs,
                &mut total_payload_bytes,
                &meta_budget,
                #[cfg(unix)]
                &mut source_pins,
            )?;
        }
    }

    let parent = match dest_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };

    let (mut guard, tmp_file) = create_unique_temp_file(parent)?;
    let mut entries_written: usize = 0;
    let mut files_written: usize = 0;
    let mut dirs_created: usize = 0;

    {
        let writer = BufWriter::new(tmp_file);
        match resolved {
            ArchiveFormat::Tar => {
                let mut tar = TarWriter::new(writer);
                emit_create_entries(
                    &mut tar,
                    sources,
                    options,
                    &collected,
                    #[cfg(unix)]
                    &source_pins,
                    stream_pinned,
                    &mut entries_written,
                    &mut files_written,
                    &mut dirs_created,
                    &meta_budget,
                )?;
                let w = tar.finish()?;
                w.get_ref().sync_all().map_err(map_io_error)?;
            }
            ArchiveFormat::TarGz => {
                let comp = gzip_compression(options.level);
                let gz = GzEncoder::new(writer, comp);
                let mut tar = TarWriter::new(gz);
                emit_create_entries(
                    &mut tar,
                    sources,
                    options,
                    &collected,
                    #[cfg(unix)]
                    &source_pins,
                    stream_pinned,
                    &mut entries_written,
                    &mut files_written,
                    &mut dirs_created,
                    &meta_budget,
                )?;
                let gz = tar.finish()?;
                let w = gz.finish().map_err(map_io_error)?;
                w.get_ref().sync_all().map_err(map_io_error)?;
            }
            ArchiveFormat::TarZst => {
                let zlevel = zstd_compression_level(options.level);
                let mut enc =
                    zstd::stream::write::Encoder::new(writer, zlevel).map_err(map_io_error)?;
                enc.window_log(MAX_ZSTD_WINDOW_LOG).map_err(map_io_error)?;
                let mut tar = TarWriter::new(enc);
                emit_create_entries(
                    &mut tar,
                    sources,
                    options,
                    &collected,
                    #[cfg(unix)]
                    &source_pins,
                    stream_pinned,
                    &mut entries_written,
                    &mut files_written,
                    &mut dirs_created,
                    &meta_budget,
                )?;
                let enc = tar.finish()?;
                let w = enc.finish().map_err(map_io_error)?;
                w.get_ref().sync_all().map_err(map_io_error)?;
            }
            ArchiveFormat::TarXz => {
                // Streaming create does not know the total TAR size up front
                // (pinned sources stream as they walk), so only the absolute
                // 8 MiB dictionary ceiling applies here.
                let xz = lzma_rust2::XzWriter::new(writer, xz_options_capped(options.level, None))
                    .map_err(map_io_error)?;
                let mut tar = TarWriter::new(xz);
                emit_create_entries(
                    &mut tar,
                    sources,
                    options,
                    &collected,
                    #[cfg(unix)]
                    &source_pins,
                    stream_pinned,
                    &mut entries_written,
                    &mut files_written,
                    &mut dirs_created,
                    &meta_budget,
                )?;
                let xz = tar.finish()?;
                let mut w = xz.finish().map_err(map_io_error)?;
                w.flush().map_err(map_io_error)?;
                w.get_ref().sync_all().map_err(map_io_error)?;
            }
            ArchiveFormat::TarBz2 => {
                let bz = bzip2::write::BzEncoder::new(writer, bzip2_compression(options.level));
                let mut tar = TarWriter::new(bz);
                emit_create_entries(
                    &mut tar,
                    sources,
                    options,
                    &collected,
                    #[cfg(unix)]
                    &source_pins,
                    stream_pinned,
                    &mut entries_written,
                    &mut files_written,
                    &mut dirs_created,
                    &meta_budget,
                )?;
                let bz = tar.finish()?;
                let mut w = bz.finish().map_err(map_io_error)?;
                w.flush().map_err(map_io_error)?;
                w.get_ref().sync_all().map_err(map_io_error)?;
            }
            ArchiveFormat::Zip => {
                let mut zip = ZipWriter::new(writer, options.level, &options.limits, &meta_budget);
                emit_create_entries(
                    &mut zip,
                    sources,
                    options,
                    &collected,
                    #[cfg(unix)]
                    &source_pins,
                    stream_pinned,
                    &mut entries_written,
                    &mut files_written,
                    &mut dirs_created,
                    &meta_budget,
                )?;
                let w = zip.finish()?;
                w.get_ref().sync_all().map_err(map_io_error)?;
            }
        }
    }

    if options.overwrite {
        fs::rename(guard.path(), dest_path).map_err(map_io_error)?;
        guard.disarm();
    } else {
        match fs::hard_link(guard.path(), dest_path) {
            Ok(()) => {
                let _ = fs::remove_file(guard.path());
                guard.disarm();
            }
            // ARCHIVE-06: never degrade to check-then-rename on filesystems
            // without hard links; that race silently overwrites despite
            // `overwrite: false`. Fail and clean up the temp instead.
            Err(err) if err.kind() == io::ErrorKind::Unsupported => {
                return Err(ArchiveError::Io {
                    reason: "filesystem does not support hard links; refusing racy no-overwrite publication"
                        .to_owned(),
                    source: None,
                });
            }
            Err(err) => return Err(map_io_error(err)),
        }
    }

    let bytes_written = fs::metadata(dest_path).map_err(map_io_error)?.len();
    Ok(CreateResult {
        format: resolved,
        entries_written,
        files_written,
        dirs_created,
        bytes_written,
    })
}

#[allow(clippy::too_many_arguments)]
fn emit_create_entries<S: CreateSink>(
    sink: &mut S,
    sources: &[CreateSource],
    options: &CreateOptions,
    collected: &[CollectedSource],
    #[cfg(unix)] pins: &[crate::archive_pin::PinnedDir],
    stream_pinned: bool,
    entries_written: &mut usize,
    files_written: &mut usize,
    dirs_created: &mut usize,
    meta_budget: &MetaBudget,
) -> Result<(), ArchiveError> {
    #[cfg(unix)]
    if stream_pinned {
        return stream_pinned_sources(
            sink,
            sources,
            options,
            entries_written,
            files_written,
            dirs_created,
            meta_budget,
        );
    }
    #[cfg(not(unix))]
    let _ = (sources, stream_pinned);
    // Collected paths already charged this budget; the pinned walker is the
    // only other create-path consumer, and it returns above.
    let _ = meta_budget;
    for item in collected {
        match item.kind {
            ArchiveEntryKind::Directory => {
                sink.write_dir(&item.archive_path, item.mode, item.mtime)?;
                *entries_written += 1;
                *dirs_created += 1;
            }
            ArchiveEntryKind::File => {
                let (mut src_file, _) = open_collected_file(
                    item,
                    options.follow_symlinks,
                    #[cfg(unix)]
                    pins,
                )?;
                sink.write_file(
                    &item.archive_path,
                    &mut src_file,
                    item.size,
                    item.mode,
                    item.mtime,
                )?;
                *entries_written += 1;
                *files_written += 1;
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn open_pinned_descendant(
    root: &crate::archive_pin::PinnedDir,
    relative: &std::ffi::OsStr,
) -> Result<File, ArchiveError> {
    let text = relative.to_string_lossy();
    let mut parts = text.split('/').filter(|part| !part.is_empty());
    let Some(first) = parts.next() else {
        return Err(ArchiveError::Io {
            reason: "missing pinned file name".to_owned(),
            source: None,
        });
    };
    let mut rest: Vec<&str> = parts.collect();
    if rest.is_empty() {
        return root
            .open_regular_read(std::ffi::OsStr::new(first))
            .map_err(map_io_error);
    }
    let file_name = rest.pop().unwrap_or(first);
    let mut current = root
        .open_child(std::ffi::OsStr::new(first))
        .map_err(map_io_error)?;
    for part in &rest {
        current = current
            .open_child(std::ffi::OsStr::new(part))
            .map_err(map_io_error)?;
    }
    current
        .open_regular_read(std::ffi::OsStr::new(file_name))
        .map_err(map_io_error)
}

fn open_collected_file(
    item: &CollectedSource,
    follow_symlinks: bool,
    #[cfg(unix)] pins: &[crate::archive_pin::PinnedDir],
) -> Result<(File, fs::Metadata), ArchiveError> {
    #[cfg(unix)]
    if let (Some(parent), Some(name)) = (item.pinned_parent, item.pinned_name.as_deref()) {
        let root = pins.get(parent).ok_or_else(|| ArchiveError::Io {
            reason: "missing pinned directory for archive source".to_owned(),
            source: None,
        })?;
        let file = open_pinned_descendant(root, name)?;
        let meta = file.metadata().map_err(map_io_error)?;
        return Ok((file, meta));
    }
    let host = item.host_path.as_deref().ok_or_else(|| ArchiveError::Io {
        reason: "missing host path for regular file source".to_owned(),
        source: None,
    })?;
    open_safe_source_file(host, follow_symlinks)
}

trait CreateSink {
    fn write_dir(
        &mut self,
        path: &str,
        mode: Option<u32>,
        mtime: Option<u64>,
    ) -> Result<(), ArchiveError>;

    fn write_file(
        &mut self,
        path: &str,
        file: &mut File,
        size: u64,
        mode: Option<u32>,
        mtime: Option<u64>,
    ) -> Result<(), ArchiveError>;
}

impl<W: Write> CreateSink for TarWriter<W> {
    fn write_dir(
        &mut self,
        path: &str,
        mode: Option<u32>,
        mtime: Option<u64>,
    ) -> Result<(), ArchiveError> {
        self.write_entry_from_slice(path, ArchiveEntryKind::Directory, &[], mode, mtime)
    }

    fn write_file(
        &mut self,
        path: &str,
        file: &mut File,
        size: u64,
        mode: Option<u32>,
        mtime: Option<u64>,
    ) -> Result<(), ArchiveError> {
        self.write_entry_from_reader(path, ArchiveEntryKind::File, file, size, mode, mtime)
    }
}

impl<W: Write + Seek> CreateSink for ZipWriter<'_, W> {
    fn write_dir(
        &mut self,
        path: &str,
        mode: Option<u32>,
        mtime: Option<u64>,
    ) -> Result<(), ArchiveError> {
        self.write_entry_from_slice(path, ArchiveEntryKind::Directory, &[], mode, mtime)
    }

    fn write_file(
        &mut self,
        path: &str,
        file: &mut File,
        size: u64,
        mode: Option<u32>,
        mtime: Option<u64>,
    ) -> Result<(), ArchiveError> {
        self.write_entry_from_reader(path, ArchiveEntryKind::File, file, size, mode, mtime)
    }
}

#[cfg(unix)]
struct PinnedStream<'a> {
    entries: &'a mut usize,
    files: &'a mut usize,
    dirs: &'a mut usize,
    seen: BTreeSet<String>,
    total_payload: u64,
    depth: usize,
    meta: &'a MetaBudget,
}

#[cfg(unix)]
fn stream_pinned_sources<S: CreateSink>(
    sink: &mut S,
    sources: &[CreateSource],
    options: &CreateOptions,
    entries_written: &mut usize,
    files_written: &mut usize,
    dirs_created: &mut usize,
    // Same budget `create_file` passes to `ZipWriter`. Pinned duplicate keys
    // and directory-name buffers must not get a second 64 MiB allowance.
    meta: &MetaBudget,
) -> Result<(), ArchiveError> {
    let mut stats = PinnedStream {
        entries: entries_written,
        files: files_written,
        dirs: dirs_created,
        seen: BTreeSet::new(),
        total_payload: 0,
        depth: 0,
        meta,
    };
    for source in sources {
        stream_one_pinned(sink, source, options, &mut stats)?;
    }
    Ok(())
}

#[cfg(unix)]
fn pinned_archive_prefix(source: &CreateSource, is_dir: bool) -> Result<String, ArchiveError> {
    match &source.archive_path {
        Some(custom) => {
            if is_dir
                && custom.ends_with('/')
                && !custom.starts_with('/')
                && !custom.starts_with('\\')
            {
                let trimmed = custom.trim_end_matches('/');
                if trimmed.is_empty() {
                    return Err(ArchiveError::UnsafePath {
                        reason: "archive directory prefix must not be empty".to_owned(),
                    });
                }
                Ok(trimmed.to_owned())
            } else {
                Ok(custom.clone())
            }
        }
        None => match source
            .source_path
            .file_name()
            .and_then(|name| name.to_str())
        {
            Some(name) => Ok(name.to_owned()),
            None if is_dir => Ok(String::new()),
            None => Err(ArchiveError::UnsafePath {
                reason: "source file has no valid UTF-8 file name".to_owned(),
            }),
        },
    }
}

/// `(st_dev, st_ino)` widened to `u64`.
///
/// Darwin's `libc::stat` fields are `i32`; `MetadataExt::dev` / `ino` are `u64`.
/// The cast is a no-op on platforms where `libc` already uses `u64`.
#[cfg(unix)]
#[allow(clippy::unnecessary_cast)]
fn libc_stat_id(stat: &libc::stat) -> (u64, u64) {
    (stat.st_dev as u64, stat.st_ino as u64)
}

#[cfg(unix)]
fn stream_one_pinned<S: CreateSink>(
    sink: &mut S,
    source: &CreateSource,
    options: &CreateOptions,
    stats: &mut PinnedStream<'_>,
) -> Result<(), ArchiveError> {
    use std::os::unix::fs::MetadataExt as _;
    validate_host_path(&source.source_path)?;
    let pre = fs::symlink_metadata(&source.source_path).map_err(map_io_error)?;
    // Classified before the pin is acquired. The opened fd must still be this
    // inode; a swap between lstat and open must not be archived.
    let classified = (pre.dev(), pre.ino());
    if is_symlink_or_reparse(&pre) {
        return Err(ArchiveError::UnsafePath {
            reason: "source path is a symbolic link and follow_symlinks is false".to_owned(),
        });
    }
    if pre.is_file() {
        let parent = source
            .source_path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let name = source
            .source_path
            .file_name()
            .ok_or_else(|| ArchiveError::UnsafePath {
                reason: "source file has no file name".to_owned(),
            })?;
        let archive_path = match &source.archive_path {
            Some(custom) => custom.clone(),
            None => name
                .to_str()
                .ok_or_else(|| ArchiveError::UnsafePath {
                    reason: "source file has no valid UTF-8 file name".to_owned(),
                })?
                .to_owned(),
        };
        let parent_pin = crate::archive_pin::PinnedDir::open_root(parent).map_err(map_io_error)?;
        let stat = parent_pin.lstat(name).map_err(map_io_error)?;
        if libc_stat_id(&stat) != classified {
            return Err(ArchiveError::UnsafePath {
                reason: "source file replaced before pin".to_owned(),
            });
        }
        let mut file = parent_pin.open_regular_read(name).map_err(map_io_error)?;
        let meta = file.metadata().map_err(map_io_error)?;
        if libc_stat_id(&stat) != (meta.dev(), meta.ino()) || (meta.dev(), meta.ino()) != classified
        {
            return Err(ArchiveError::UnsafePath {
                reason: "source file replaced during open".to_owned(),
            });
        }
        let wrote = write_pinned_file(sink, &archive_path, &mut file, &meta, options, stats);
        drop(file);
        drop(parent_pin);
        return wrote;
    }
    if !pre.is_dir() {
        return Err(ArchiveError::UnsupportedEntryType {
            reason: "source path is neither a regular file nor a directory".to_owned(),
        });
    }
    let root =
        crate::archive_pin::PinnedDir::open_root(&source.source_path).map_err(map_io_error)?;
    let root_meta = root.metadata().map_err(map_io_error)?;
    if (root_meta.dev(), root_meta.ino()) != classified {
        return Err(ArchiveError::UnsafePath {
            reason: "source directory replaced before pin".to_owned(),
        });
    }
    let mut visited = BTreeSet::new();
    visited.insert((root_meta.dev(), root_meta.ino()));
    let base_prefix = pinned_archive_prefix(source, true)?;
    let walked = walk_pinned_write(
        sink,
        &root,
        &base_prefix,
        &root_meta,
        options,
        stats,
        &mut visited,
    );
    drop(root);
    walked
}

#[cfg(unix)]
fn write_pinned_file<S: CreateSink>(
    sink: &mut S,
    raw_archive_path: &str,
    file: &mut File,
    meta: &fs::Metadata,
    options: &CreateOptions,
    stats: &mut PinnedStream<'_>,
) -> Result<(), ArchiveError> {
    let Some(norm_path) = validate_and_normalize_archive_path(
        raw_archive_path,
        false,
        options.limits.max_path_len,
        options.limits.max_depth,
    )?
    else {
        return Err(ArchiveError::UnsafePath {
            reason: "invalid archive path for source file".to_owned(),
        });
    };
    if *stats.entries >= options.limits.max_entries {
        return Err(ArchiveError::LimitExceeded {
            reason: format!(
                "source entry count exceeds max_entries limit of {}",
                options.limits.max_entries
            ),
        });
    }
    if !options.limits.allow_duplicate_entries {
        let key = duplicate_key(&norm_path);
        let key_len = key.len();
        if !stats.seen.insert(key) {
            return Err(ArchiveError::DuplicateEntry);
        }
        stats.meta.charge(key_len, &options.limits, None)?;
    }
    let size = meta.len();
    if size > options.limits.max_file_bytes {
        return Err(ArchiveError::LimitExceeded {
            reason: format!(
                "source file size {size} exceeds max_file_bytes limit of {}",
                options.limits.max_file_bytes
            ),
        });
    }
    stats.total_payload = stats
        .total_payload
        .checked_add(size)
        .filter(|&tot| tot <= options.limits.max_total_bytes)
        .ok_or_else(|| ArchiveError::LimitExceeded {
            reason: format!(
                "total source bytes exceed max_total_bytes limit of {}",
                options.limits.max_total_bytes
            ),
        })?;
    sink.write_file(
        &norm_path,
        file,
        size,
        extract_unix_mode(meta),
        extract_mtime_secs(meta),
    )?;
    *stats.entries += 1;
    *stats.files += 1;
    Ok(())
}

#[cfg(unix)]
fn walk_pinned_write<S: CreateSink>(
    sink: &mut S,
    dir: &crate::archive_pin::PinnedDir,
    archive_prefix: &str,
    dir_meta: &fs::Metadata,
    options: &CreateOptions,
    stats: &mut PinnedStream<'_>,
    visited: &mut BTreeSet<(u64, u64)>,
) -> Result<(), ArchiveError> {
    use std::os::unix::fs::MetadataExt as _;
    if stats.depth > options.limits.max_depth {
        return Err(ArchiveError::LimitExceeded {
            reason: format!(
                "source directory depth exceeds max_depth limit of {}",
                options.limits.max_depth
            ),
        });
    }
    if !archive_prefix.is_empty()
        && let Some(norm_dir) = validate_and_normalize_archive_path(
            archive_prefix,
            true,
            options.limits.max_path_len,
            options.limits.max_depth,
        )?
    {
        if *stats.entries >= options.limits.max_entries {
            return Err(ArchiveError::LimitExceeded {
                reason: format!(
                    "source entry count exceeds max_entries limit of {}",
                    options.limits.max_entries
                ),
            });
        }
        if !options.limits.allow_duplicate_entries {
            let key = duplicate_key(&norm_dir);
            let key_len = key.len();
            if !stats.seen.insert(key) {
                return Err(ArchiveError::DuplicateEntry);
            }
            stats.meta.charge(key_len, &options.limits, None)?;
        }
        sink.write_dir(
            &norm_dir,
            extract_unix_mode(dir_meta),
            extract_mtime_secs(dir_meta),
        )?;
        *stats.entries += 1;
        *stats.dirs += 1;
    }
    let remaining = options.limits.max_entries.saturating_sub(*stats.entries);
    let mut charged_names = 0usize;
    let names = match dir.read_names_charged(remaining, |len| {
        stats.meta.charge(len, &options.limits, None)?;
        charged_names = charged_names.saturating_add(len);
        Ok(())
    }) {
        Ok(names) => names,
        Err(crate::archive_pin::ChargedReadError::Charge(err)) => {
            stats.meta.credit(charged_names);
            return Err(err);
        }
        Err(crate::archive_pin::ChargedReadError::Io(err))
            if err.kind() == io::ErrorKind::FileTooLarge =>
        {
            stats.meta.credit(charged_names);
            return Err(ArchiveError::LimitExceeded {
                reason: format!(
                    "inspected directory children exceed max_entries limit of {}",
                    options.limits.max_entries
                ),
            });
        }
        Err(crate::archive_pin::ChargedReadError::Io(err)) => {
            stats.meta.credit(charged_names);
            return Err(map_io_error(err));
        }
    };
    let mut names = names;
    names.sort();
    let held_names = Cell::new(charged_names);
    let _names = MetaHold {
        budget: stats.meta,
        bytes: &held_names,
    };
    let ident = (dir_meta.dev(), dir_meta.ino());
    for name in names {
        let name_str = name.to_str().ok_or_else(|| ArchiveError::UnsafePath {
            reason: "directory entry name is not valid UTF-8".to_owned(),
        })?;
        let stat = match dir.lstat(&name) {
            Ok(stat) => stat,
            Err(err) => {
                visited.remove(&ident);
                return Err(map_io_error(err));
            }
        };
        let child_archive = if archive_prefix.is_empty() {
            name_str.to_owned()
        } else {
            format!("{archive_prefix}/{name_str}")
        };
        if crate::archive_pin::is_lnk_mode(stat.st_mode) {
            continue;
        }
        if crate::archive_pin::is_dir_mode(stat.st_mode) {
            let child = match dir.open_child(&name) {
                Ok(child) => child,
                Err(err) => {
                    visited.remove(&ident);
                    return Err(map_io_error(err));
                }
            };
            let child_meta = match child.metadata() {
                Ok(meta) => meta,
                Err(err) => {
                    visited.remove(&ident);
                    return Err(map_io_error(err));
                }
            };
            if libc_stat_id(&stat) != (child_meta.dev(), child_meta.ino()) {
                visited.remove(&ident);
                return Err(ArchiveError::UnsafePath {
                    reason: "source directory replaced during open".to_owned(),
                });
            }
            let child_ident = (child_meta.dev(), child_meta.ino());
            if !visited.insert(child_ident) {
                visited.remove(&ident);
                return Err(ArchiveError::UnsafePath {
                    reason: "directory cycle detected while walking archive sources".to_owned(),
                });
            }
            stats.depth += 1;
            let walked = walk_pinned_write(
                sink,
                &child,
                &child_archive,
                &child_meta,
                options,
                stats,
                visited,
            );
            stats.depth -= 1;
            drop(child);
            if let Err(err) = walked {
                visited.remove(&ident);
                return Err(err);
            }
            visited.remove(&child_ident);
        } else if (stat.st_mode & libc::S_IFMT) == libc::S_IFREG {
            let mut file = match dir.open_regular_read(&name) {
                Ok(file) => file,
                Err(err) => {
                    visited.remove(&ident);
                    return Err(map_io_error(err));
                }
            };
            let meta = match file.metadata() {
                Ok(meta) => meta,
                Err(err) => {
                    visited.remove(&ident);
                    return Err(map_io_error(err));
                }
            };
            if libc_stat_id(&stat) != (meta.dev(), meta.ino()) {
                visited.remove(&ident);
                return Err(ArchiveError::UnsafePath {
                    reason: "source file replaced during open".to_owned(),
                });
            }
            if let Err(err) =
                write_pinned_file(sink, &child_archive, &mut file, &meta, options, stats)
            {
                drop(file);
                visited.remove(&ident);
                return Err(err);
            }
            drop(file);
        } else {
            visited.remove(&ident);
            return Err(ArchiveError::UnsupportedEntryType {
                reason: "encountered unsupported special file while walking directory".to_owned(),
            });
        }
    }
    visited.remove(&ident);
    Ok(())
}

struct MetaHold<'a> {
    budget: &'a MetaBudget,
    bytes: &'a Cell<usize>,
}

impl Drop for MetaHold<'_> {
    fn drop(&mut self) {
        self.budget.credit(self.bytes.get());
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_source_tree(
    source: &CreateSource,
    options: &CreateOptions,
    collected: &mut Vec<CollectedSource>,
    seen_paths: &mut BTreeSet<String>,
    visited_dirs: &mut BTreeSet<PathBuf>,
    total_payload_bytes: &mut u64,
    meta_budget: &MetaBudget,
    #[cfg(unix)] pins: &mut Vec<crate::archive_pin::PinnedDir>,
) -> Result<(), ArchiveError> {
    #[cfg(unix)]
    let _ = pins;
    validate_host_path(&source.source_path)?;

    let meta = if options.follow_symlinks {
        fs::metadata(&source.source_path).map_err(map_io_error)?
    } else {
        let m = fs::symlink_metadata(&source.source_path).map_err(map_io_error)?;
        if is_symlink_or_reparse(&m) {
            return Err(ArchiveError::UnsafePath {
                reason: "source path is a symbolic link and follow_symlinks is false".to_owned(),
            });
        }
        m
    };

    let base_prefix = match &source.archive_path {
        Some(custom) => {
            if meta.is_dir()
                && custom.ends_with('/')
                && !custom.starts_with('/')
                && !custom.starts_with('\\')
            {
                let trimmed = custom.trim_end_matches('/');
                if trimmed.is_empty() {
                    return Err(ArchiveError::UnsafePath {
                        reason: "archive directory prefix must not be empty".to_owned(),
                    });
                }
                trimmed.to_owned()
            } else {
                custom.clone()
            }
        }
        None => match source.source_path.file_name().and_then(|s| s.to_str()) {
            Some(name) => name.to_owned(),
            None => {
                if meta.is_dir() {
                    String::new()
                } else {
                    return Err(ArchiveError::UnsafePath {
                        reason: "source file has no valid UTF-8 file name".to_owned(),
                    });
                }
            }
        },
    };

    if meta.is_file() {
        record_file_source(
            &source.source_path,
            &base_prefix,
            &meta,
            options,
            collected,
            seen_paths,
            total_payload_bytes,
            meta_budget,
        )?;
        return Ok(());
    }

    if !meta.is_dir() {
        return Err(ArchiveError::UnsupportedEntryType {
            reason: "source path is neither a regular file nor a directory".to_owned(),
        });
    }

    walk_dir_recursive(
        &source.source_path,
        &base_prefix,
        &meta,
        options,
        collected,
        seen_paths,
        visited_dirs,
        total_payload_bytes,
        meta_budget,
    )
}

#[allow(clippy::too_many_arguments)]
fn walk_dir_recursive(
    dir_path: &Path,
    archive_prefix: &str,
    dir_meta: &fs::Metadata,
    options: &CreateOptions,
    collected: &mut Vec<CollectedSource>,
    seen_paths: &mut BTreeSet<String>,
    visited_dirs: &mut BTreeSet<PathBuf>,
    total_payload_bytes: &mut u64,
    meta_budget: &MetaBudget,
) -> Result<(), ArchiveError> {
    let canon_dir = fs::canonicalize(dir_path).map_err(map_io_error)?;
    if !visited_dirs.insert(canon_dir.clone()) {
        return Err(ArchiveError::UnsafePath {
            reason: "directory cycle detected while walking archive sources".to_owned(),
        });
    }

    if !archive_prefix.is_empty()
        && let Some(norm_dir) = validate_and_normalize_archive_path(
            archive_prefix,
            true,
            options.limits.max_path_len,
            options.limits.max_depth,
        )?
    {
        if collected.len() >= options.limits.max_entries {
            return Err(ArchiveError::LimitExceeded {
                reason: format!(
                    "source entry count exceeds max_entries limit of {}",
                    options.limits.max_entries
                ),
            });
        }
        if !options.limits.allow_duplicate_entries {
            let key = duplicate_key(&norm_dir);
            let key_len = key.len();
            if !seen_paths.insert(key) {
                return Err(ArchiveError::DuplicateEntry);
            }
            meta_budget.charge(key_len, &options.limits, None)?;
        }
        meta_budget.charge(norm_dir.len(), &options.limits, None)?;
        collected.push(CollectedSource {
            archive_path: norm_dir,
            kind: ArchiveEntryKind::Directory,
            host_path: None,
            #[cfg(unix)]
            pinned_parent: None,
            #[cfg(unix)]
            pinned_name: None,
            size: 0,
            mode: extract_unix_mode(dir_meta),
            mtime: extract_mtime_secs(dir_meta),
        });
    }

    let mut children = Vec::new();
    let held = Cell::new(0usize);
    let _child_names = MetaHold {
        budget: meta_budget,
        bytes: &held,
    };
    let mut inspected = 0usize;
    for entry_res in fs::read_dir(dir_path).map_err(map_io_error)? {
        inspected += 1;
        if inspected > options.limits.max_entries {
            return Err(ArchiveError::LimitExceeded {
                reason: format!(
                    "inspected directory children exceed max_entries limit of {}",
                    options.limits.max_entries
                ),
            });
        }
        let entry = entry_res.map_err(map_io_error)?;
        let name_os = entry.file_name();
        let name = name_os.to_str().ok_or_else(|| ArchiveError::UnsafePath {
            reason: "directory entry name is not valid UTF-8".to_owned(),
        })?;
        let owned = name.to_owned();
        let child_path = entry.path();
        let add = owned.len().saturating_add(child_path.as_os_str().len());
        meta_budget.charge(add, &options.limits, None)?;
        held.set(held.get().saturating_add(add));
        children.push((owned, child_path));
    }
    children.sort_by(|a, b| a.0.cmp(&b.0));

    for (name, child_path) in children {
        let child_meta = match fs::symlink_metadata(&child_path) {
            Ok(m) => m,
            Err(err) => {
                visited_dirs.remove(&canon_dir);
                return Err(map_io_error(err));
            }
        };

        let resolved_meta = if is_symlink_or_reparse(&child_meta) {
            if !options.follow_symlinks {
                continue;
            }
            fs::metadata(&child_path).map_err(map_io_error)?
        } else {
            child_meta
        };

        let child_archive_path = if archive_prefix.is_empty() {
            name
        } else {
            format!("{archive_prefix}/{name}")
        };

        if resolved_meta.is_dir() {
            walk_dir_recursive(
                &child_path,
                &child_archive_path,
                &resolved_meta,
                options,
                collected,
                seen_paths,
                visited_dirs,
                total_payload_bytes,
                meta_budget,
            )?;
        } else if resolved_meta.is_file() {
            record_file_source(
                &child_path,
                &child_archive_path,
                &resolved_meta,
                options,
                collected,
                seen_paths,
                total_payload_bytes,
                meta_budget,
            )?;
        } else {
            visited_dirs.remove(&canon_dir);
            return Err(ArchiveError::UnsupportedEntryType {
                reason: "encountered unsupported special file while walking directory".to_owned(),
            });
        }
    }

    visited_dirs.remove(&canon_dir);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn record_file_source(
    host_path: &Path,
    raw_archive_path: &str,
    meta: &fs::Metadata,
    options: &CreateOptions,
    collected: &mut Vec<CollectedSource>,
    seen_paths: &mut BTreeSet<String>,
    total_payload_bytes: &mut u64,
    meta_budget: &MetaBudget,
) -> Result<(), ArchiveError> {
    let Some(norm_path) = validate_and_normalize_archive_path(
        raw_archive_path,
        false,
        options.limits.max_path_len,
        options.limits.max_depth,
    )?
    else {
        return Err(ArchiveError::UnsafePath {
            reason: "invalid archive path for source file".to_owned(),
        });
    };

    if collected.len() >= options.limits.max_entries {
        return Err(ArchiveError::LimitExceeded {
            reason: format!(
                "source entry count exceeds max_entries limit of {}",
                options.limits.max_entries
            ),
        });
    }
    if !options.limits.allow_duplicate_entries {
        let key = duplicate_key(&norm_path);
        let key_len = key.len();
        if !seen_paths.insert(key) {
            return Err(ArchiveError::DuplicateEntry);
        }
        meta_budget.charge(key_len, &options.limits, None)?;
    }
    meta_budget.charge(
        norm_path.len().saturating_add(host_path.as_os_str().len()),
        &options.limits,
        None,
    )?;

    let size = meta.len();
    if size > options.limits.max_file_bytes {
        return Err(ArchiveError::LimitExceeded {
            reason: format!(
                "source file size {size} exceeds max_file_bytes limit of {}",
                options.limits.max_file_bytes
            ),
        });
    }
    *total_payload_bytes = total_payload_bytes
        .checked_add(size)
        .filter(|&tot| tot <= options.limits.max_total_bytes)
        .ok_or_else(|| ArchiveError::LimitExceeded {
            reason: format!(
                "total source bytes exceed max_total_bytes limit of {}",
                options.limits.max_total_bytes
            ),
        })?;

    collected.push(CollectedSource {
        archive_path: norm_path,
        kind: ArchiveEntryKind::File,
        host_path: Some(host_path.to_path_buf()),
        #[cfg(unix)]
        pinned_parent: None,
        #[cfg(unix)]
        pinned_name: None,
        size,
        mode: extract_unix_mode(meta),
        mtime: extract_mtime_secs(meta),
    });
    Ok(())
}

fn open_archive_for_read(
    path: &Path,
    format: Option<ArchiveFormat>,
) -> Result<(File, ArchiveFormat), ArchiveError> {
    validate_host_path(path)?;
    #[cfg(unix)]
    let mut file = crate::archive_pin::open_regular_nonblock(path).map_err(map_io_error)?;
    #[cfg(not(unix))]
    let mut file = File::open(path).map_err(map_io_error)?;
    let meta = file.metadata().map_err(map_io_error)?;
    if !meta.is_file() {
        return Err(ArchiveError::UnsupportedEntryType {
            reason: "archive path is not a regular file".to_owned(),
        });
    }

    let resolved = match format {
        Some(f) => f,
        None => {
            let mut peek = [0u8; 512];
            let mut read_len = 0usize;
            while read_len < peek.len() {
                let n = file.read(&mut peek[read_len..]).map_err(map_io_error)?;
                if n == 0 {
                    break;
                }
                read_len += n;
            }
            file.seek(SeekFrom::Start(0)).map_err(map_io_error)?;
            detect_format_from_bytes(&peek[..read_len])
                .or_else(|| detect_format_from_path(path))
                .ok_or_else(|| ArchiveError::InvalidFormat {
                    reason: "unable to detect archive format from contents or path".to_owned(),
                })?
        }
    };

    Ok((file, resolved))
}

fn unpack_tar_stream<R: Read>(
    stream: &mut DecompressGuardReader<R>,
    limits: &ArchiveLimits,
) -> Result<Vec<UnpackedEntry>, ArchiveError> {
    let mut out = Vec::new();
    read_tar_stream(stream, limits, |meta, payload| {
        let data = if meta.kind == ArchiveEntryKind::File {
            payload.read_to_vec()?
        } else {
            Vec::new()
        };
        out.push(UnpackedEntry {
            path: meta.path,
            kind: meta.kind,
            data,
            size: meta.size,
            mode: meta.mode,
            mtime: meta.mtime,
        });
        Ok(true)
    })?;
    Ok(out)
}

fn visit_tar_file<F>(
    file: &mut File,
    format: ArchiveFormat,
    limits: &ArchiveLimits,
    total_bytes: &std::cell::Cell<u64>,
    meta: &MetaBudget,
    mut on_entry: F,
) -> Result<(), ArchiveError>
where
    F: FnMut(
        crate::archive::tar::TarEntryMeta,
        &mut crate::archive::tar::TarPayloadReader<'_, Box<dyn Read + '_>>,
    ) -> Result<bool, ArchiveError>,
{
    match format {
        ArchiveFormat::Tar => {
            let mut stream = DecompressGuardReader::new_uncompressed(
                Box::new(BufReader::new(file)) as Box<dyn Read>,
                limits,
            );
            read_tar_stream_budget(&mut stream, limits, total_bytes, meta, |entry, payload| {
                on_entry(entry, payload)
            })
        }
        ArchiveFormat::TarGz => {
            let counter = Rc::new(Cell::new(0));
            let counted = CompressedCounterReader::new(BufReader::new(file), Rc::clone(&counter));
            let gz = BoundedMultiGzDecoder::new(counted);
            let mut stream = DecompressGuardReader::new_compressed(
                Box::new(gz) as Box<dyn Read>,
                counter,
                limits,
            );
            read_tar_stream_budget(&mut stream, limits, total_bytes, meta, |entry, payload| {
                on_entry(entry, payload)
            })
        }
        ArchiveFormat::TarZst => {
            let counter = Rc::new(Cell::new(0));
            let counted = CompressedCounterReader::new(BufReader::new(file), Rc::clone(&counter));
            let dec = new_bounded_zstd_decoder(counted, limits)?;
            let mut stream = DecompressGuardReader::new_compressed(
                Box::new(dec) as Box<dyn Read>,
                counter,
                limits,
            );
            read_tar_stream_budget(&mut stream, limits, total_bytes, meta, |entry, payload| {
                on_entry(entry, payload)
            })
        }
        ArchiveFormat::TarXz => {
            let counter = Rc::new(Cell::new(0));
            let counted = CompressedCounterReader::new(BufReader::new(file), Rc::clone(&counter));
            let zero_output = Rc::new(Cell::new(0));
            let dec = new_bounded_xz_decoder(counted, Rc::clone(&zero_output));
            let mut stream = DecompressGuardReader::new_compressed(
                Box::new(dec) as Box<dyn Read>,
                counter,
                limits,
            )
            .with_zero_output_watchdog(zero_output);
            read_tar_stream_budget(&mut stream, limits, total_bytes, meta, |entry, payload| {
                on_entry(entry, payload)
            })
        }
        ArchiveFormat::TarBz2 => {
            let counter = Rc::new(Cell::new(0));
            let counted = CompressedCounterReader::new(BufReader::new(file), Rc::clone(&counter));
            let zero_output = Rc::new(Cell::new(0));
            let dec = new_bounded_bz2_decoder(counted, Rc::clone(&zero_output));
            let mut stream = DecompressGuardReader::new_compressed(
                Box::new(dec) as Box<dyn Read>,
                counter,
                limits,
            )
            .with_zero_output_watchdog(zero_output);
            read_tar_stream_budget(&mut stream, limits, total_bytes, meta, |entry, payload| {
                on_entry(entry, payload)
            })
        }
        ArchiveFormat::Zip => unreachable!("visit_tar_file called for Zip"),
    }
}

const MAX_GZIP_HEADER_BYTES: usize = 64 * 1024;

const MAX_ZSTD_WINDOW_LOG: u32 = 23;

fn new_bounded_zstd_decoder<R: Read>(
    reader: R,
    _limits: &ArchiveLimits,
) -> Result<zstd::stream::read::Decoder<'static, BufReader<R>>, ArchiveError> {
    let mut dec =
        zstd::stream::read::Decoder::new(reader).map_err(|err| ArchiveError::InvalidArchive {
            reason: format!("failed to initialize zstd decoder: {err}"),
        })?;
    dec.window_log_max(MAX_ZSTD_WINDOW_LOG)
        .map_err(|err| ArchiveError::InvalidArchive {
            reason: format!("failed to configure zstd window_log_max: {err}"),
        })?;
    Ok(dec)
}

/// Hard ceiling for XZ/LZMA2 decompressor memory, in KiB (`72 MiB`).
///
/// `lzma-rust2::XzReader::new_mem_limit` checks each block's LZMA2 dictionary
/// size (plus its estimated decoder overhead of ~104 KiB) against this limit
/// *before* allocating the dictionary and reports `OutOfMemory`, which
/// [`crate::archive::tar`] surfaces as `VAEL_ARCHIVE_LIMIT_EXCEEDED`. The
/// largest legitimate preset dictionary is preset 9 at exactly 64 MiB
/// (decoder need ≈ 65,640 KiB), so 72 MiB admits every preset-0..=9 stream
/// this module (and system `xz -9`) produces while rejecting a crafted
/// tiny file that declares a multi-GiB dictionary before any large
/// allocation happens.
const MAX_XZ_MEM_LIMIT_KB: u32 = 72 * 1024;

/// Hard ceiling on concatenated XZ streams (empty streams included).
const MAX_XZ_STREAMS: usize = 64;

/// Buffered reader handed to each single-stream XZ decoder. The
/// `BudgetRead` cumulative counter survives across streams because the same
/// buffered reader is recovered with `into_inner` at each stream boundary.
type XzBufferedReader<R> = BufReader<ZeroOutputWatchdogRead<BudgetRead<R>>>;

enum XzState<R: Read> {
    Start(XzBufferedReader<R>),
    // Boxed: the single-stream XZ decoder state is several KiB, unlike the
    // compact BZ2/GZ member decoders.
    Body(Box<lzma_rust2::XzReader<XzBufferedReader<R>>>),
    Eof,
    Poisoned,
}

/// Bounded multi-stream XZ decoder built from single-stream
/// `XzReader::new_mem_limit(..., false, ...)` streams over one shared
/// `BufReader<ZeroOutputWatchdogRead<BudgetRead<…>>>`.
///
/// The blocking `XzReader` exposes no `streams_started()` counter (only the
/// sans-I/O `XzStream` does, and it rejects blocks chaining multiple
/// non-LZMA2 filters), so this wrapper mirrors
/// [`BoundedMultiBz2Decoder`]: each stream is decoded by a fresh
/// single-stream reader, the buffered input is recovered at the stream
/// boundary, and the wrapper caps concatenated streams at
/// [`MAX_XZ_STREAMS`]. Between streams it skips valid 4-byte-aligned zero
/// stream padding — bounded by the shared 256 MiB compressed-input budget
/// and the zero-output watchdog, whose counters survive across streams
/// inside the recovered buffered reader — and rejects trailing
/// non-padding garbage as an invalid archive instead of ignoring it the
/// way a finished single-stream reader would.
struct BoundedMultiXzDecoder<R: Read> {
    state: XzState<R>,
    streams: usize,
}

impl<R: Read> BoundedMultiXzDecoder<R> {
    fn new(inner: R, zero_output_bytes: Rc<Cell<u64>>) -> Self {
        Self {
            state: XzState::Start(BufReader::new(ZeroOutputWatchdogRead {
                inner: BudgetRead { inner, read: 0 },
                since_output: zero_output_bytes,
                max_burst: MAX_XZ_ZERO_OUTPUT_BURST,
            })),
            streams: 0,
        }
    }
}

impl<R: Read> Read for BoundedMultiXzDecoder<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        const XZ_MAGIC: [u8; 6] = [0xfd, b'7', b'z', b'X', b'Z', 0x00];
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            let state = std::mem::replace(&mut self.state, XzState::Poisoned);
            match state {
                XzState::Start(mut reader) => {
                    // Between streams, skip zero stream padding. The
                    // shared watchdog/budget inside `reader` bounds this
                    // loop: the buffered reader's fills charge every
                    // padding byte to both counters, and the watchdog
                    // errors once the burst ceiling is passed.
                    let mut padding_bytes: u64 = 0;
                    if self.streams > 0 {
                        loop {
                            let buffered = match reader.fill_buf() {
                                Ok(buffered) => buffered,
                                Err(err) => {
                                    self.state = XzState::Eof;
                                    return Err(err);
                                }
                            };
                            if buffered.first() != Some(&0) {
                                break;
                            }
                            let zero_len = buffered.iter().take_while(|&&b| b == 0).count();
                            padding_bytes = padding_bytes.saturating_add(zero_len as u64);
                            reader.consume(zero_len);
                        }
                    }
                    let peeked = reader.fill_buf();
                    let (available, is_xz_header) = match peeked {
                        Ok(buffered) => {
                            let is_xz_header = buffered.starts_with(&XZ_MAGIC);
                            (buffered.len(), is_xz_header)
                        }
                        Err(err) => {
                            self.state = XzState::Eof;
                            return Err(err);
                        }
                    };
                    if !padding_bytes.is_multiple_of(4) {
                        self.state = XzState::Eof;
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "invalid XZ stream padding size",
                        ));
                    }
                    if available == 0 {
                        if self.streams == 0 {
                            // 0-byte input: hand the empty reader to a
                            // single-stream decoder so it surfaces the
                            // missing stream header as an invalid archive
                            // (consistent with `TarBz2`/`TarGz`), not as a
                            // clean empty TAR stream.
                            self.streams += 1;
                            self.state =
                                XzState::Body(Box::new(lzma_rust2::XzReader::new_mem_limit(
                                    reader,
                                    false,
                                    MAX_XZ_MEM_LIMIT_KB,
                                )));
                            continue;
                        }
                        self.state = XzState::Eof;
                        return Ok(0);
                    }
                    self.streams += 1;
                    if self.streams > MAX_XZ_STREAMS {
                        self.state = XzState::Eof;
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            MEMBER_COUNT_LIMIT_MSG,
                        ));
                    }
                    if available >= XZ_MAGIC.len() && !is_xz_header {
                        self.state = XzState::Eof;
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "invalid XZ stream header",
                        ));
                    }
                    self.state = XzState::Body(Box::new(lzma_rust2::XzReader::new_mem_limit(
                        reader,
                        false,
                        MAX_XZ_MEM_LIMIT_KB,
                    )));
                }
                XzState::Body(mut decoder) => match decoder.read(buf) {
                    Ok(0) => {
                        // Single stream finished (including empty
                        // streams). Recover the buffered reader — its
                        // unconsumed bytes are stream padding, the next
                        // stream, or garbage (rejected at the `Start`
                        // peek) — and continue within this read so
                        // concatenated streams decode as one continuous
                        // stream. The stream cap and the zero-output
                        // watchdog bound this loop.
                        self.state = XzState::Start(decoder.into_inner());
                    }
                    Ok(n) => {
                        self.state = XzState::Body(decoder);
                        return Ok(n);
                    }
                    Err(err) => {
                        self.state = XzState::Eof;
                        return Err(err);
                    }
                },
                XzState::Eof => {
                    self.state = XzState::Eof;
                    return Ok(0);
                }
                XzState::Poisoned => {
                    return Err(io::Error::other("xz decoder in invalid state"));
                }
            }
        }
    }
}

fn new_bounded_xz_decoder<R: Read>(
    reader: R,
    zero_output_bytes: Rc<Cell<u64>>,
) -> BoundedMultiXzDecoder<R> {
    BoundedMultiXzDecoder::new(reader, zero_output_bytes)
}

/// Buffered reader handed to each single-stream BZ2 member decoder. The
/// `BudgetRead` cumulative counter survives across members because the same
/// buffered reader is recovered with `into_inner` at each member boundary.
type Bz2BufferedReader<R> = BufReader<BudgetRead<ZeroOutputWatchdogRead<R>>>;

enum BzState<R: Read> {
    Start(Bz2BufferedReader<R>),
    Body(bzip2::bufread::BzDecoder<Bz2BufferedReader<R>>),
    Eof,
    Poisoned,
}

/// Bounded multi-member BZ2 decoder built from single-stream
/// `bzip2::bufread::BzDecoder` members over one shared
/// `BufReader<BudgetRead<…>>`.
///
/// Enforces the 256 MiB compressed-input ceiling and the zero-output
/// watchdog through the shared inner readers, caps concatenated members at
/// [`MAX_BZ2_MEMBERS`], and rejects trailing garbage after the final member
/// while still decoding legitimate concatenated `.tar.bz2` streams.
struct BoundedMultiBz2Decoder<R: Read> {
    state: BzState<R>,
    members: usize,
}

impl<R: Read> BoundedMultiBz2Decoder<R> {
    fn new(inner: R, zero_output_bytes: Rc<Cell<u64>>) -> Self {
        Self {
            state: BzState::Start(BufReader::new(BudgetRead {
                inner: ZeroOutputWatchdogRead {
                    inner,
                    since_output: zero_output_bytes,
                    max_burst: MAX_BZ2_ZERO_OUTPUT_BURST,
                },
                read: 0,
            })),
            members: 0,
        }
    }
}

impl<R: Read> Read for BoundedMultiBz2Decoder<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            let state = std::mem::replace(&mut self.state, BzState::Poisoned);
            match state {
                BzState::Start(mut reader) => {
                    let peeked = reader.fill_buf();
                    let (available, is_bz2_header) = match peeked {
                        Ok(buffered) => {
                            let is_bz2_header = buffered.len() >= 4
                                && buffered[0] == b'B'
                                && buffered[1] == b'Z'
                                && buffered[2] == b'h'
                                && (b'1'..=b'9').contains(&buffered[3]);
                            (buffered.len(), is_bz2_header)
                        }
                        Err(err) => {
                            self.state = BzState::Eof;
                            return Err(err);
                        }
                    };
                    if available == 0 {
                        self.state = BzState::Eof;
                        if self.members == 0 {
                            // 0-byte input is not a valid (empty) bzip2
                            // stream: fail as an invalid archive, matching
                            // `TarXz` and `TarGz`, instead of decoding as a
                            // clean empty TAR stream.
                            return Err(io::Error::new(
                                io::ErrorKind::UnexpectedEof,
                                "empty bzip2 stream",
                            ));
                        }
                        return Ok(0);
                    }
                    self.members += 1;
                    if self.members > MAX_BZ2_MEMBERS {
                        self.state = BzState::Eof;
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            MEMBER_COUNT_LIMIT_MSG,
                        ));
                    }
                    if available >= 4 && !is_bz2_header {
                        self.state = BzState::Eof;
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "invalid bzip2 member header",
                        ));
                    }
                    self.state = BzState::Body(bzip2::bufread::BzDecoder::new(reader));
                }
                BzState::Body(mut decoder) => match decoder.read(buf) {
                    Ok(0) => {
                        // Single-stream member finished (including empty
                        // members). Recover the buffered reader — its
                        // unconsumed bytes are the next member (or garbage,
                        // rejected at the `Start` peek) — and continue within
                        // this read so concatenated members decode as one
                        // continuous stream. Member count and the zero-output
                        // watchdog bound this loop.
                        self.state = BzState::Start(decoder.into_inner());
                    }
                    Ok(n) => {
                        self.state = BzState::Body(decoder);
                        return Ok(n);
                    }
                    Err(err) => {
                        self.state = BzState::Eof;
                        return Err(err);
                    }
                },
                BzState::Eof => {
                    self.state = BzState::Eof;
                    return Ok(0);
                }
                BzState::Poisoned => {
                    return Err(io::Error::other("bzip2 decoder in invalid state"));
                }
            }
        }
    }
}

fn new_bounded_bz2_decoder<R: Read>(
    reader: R,
    zero_output_bytes: Rc<Cell<u64>>,
) -> BoundedMultiBz2Decoder<R> {
    BoundedMultiBz2Decoder::new(reader, zero_output_bytes)
}

/// Rejects compression levels outside the range each new format accepts.
///
/// Existing formats keep their historical direct-Rust-API behaviour: plain
/// `tar` ignores `level`, and `tar.gz`/`tar.zst`/`zip` clamp out-of-range
/// levels inside their encoder helpers (`gzip_compression` clamps `0..=9`,
/// `zstd_compression_level` clamps `0..=22`, `ZipWriter` clamps `1..=9`), so
/// existing Rust callers are unaffected. The JS host bindings still
/// range-check every format and reject bad levels with `RangeError` before
/// reaching this core. Only the new formats validate here: `tar.xz`
/// `0..=9` and `tar.bz2` `1..=9` (libbz2 has no level 0, and
/// `bzip2::Compression::new` would panic outside that range).
fn validate_compression_level(
    format: ArchiveFormat,
    level: Option<i32>,
) -> Result<(), ArchiveError> {
    let Some(lvl) = level else {
        return Ok(());
    };
    let (min, max) = match format {
        ArchiveFormat::Tar | ArchiveFormat::TarGz | ArchiveFormat::TarZst | ArchiveFormat::Zip => {
            return Ok(());
        }
        ArchiveFormat::TarXz => (0, 9),
        ArchiveFormat::TarBz2 => (1, 9),
    };
    if !(min..=max).contains(&lvl) {
        return Err(ArchiveError::InvalidFormat {
            reason: format!(
                "compression level {lvl} out of range {min}..={max} for {}",
                format.as_str()
            ),
        });
    }
    Ok(())
}

fn xz_preset(level: Option<i32>) -> u32 {
    // Default preset 6, matching gzip's `Compression::default` tier. The
    // level was already range-checked by `validate_compression_level` for
    // `tar.xz`; the clamp here is defensive only.
    match level {
        Some(lvl) => u32::try_from(lvl.clamp(0, 9)).unwrap_or(6),
        None => 6,
    }
}

/// Encoder dictionary ceiling (8 MiB), mirroring `MAX_ZSTD_WINDOW_LOG`
/// (`2^23`). Preset 9 would otherwise select a 64 MiB dictionary — and a
/// ~674 MiB encoder allocation — even for an empty archive.
const MAX_XZ_DICT_SIZE: u32 = 8 * 1024 * 1024;
/// Smallest LZMA2 dictionary the encoder accepts.
const MIN_XZ_DICT_SIZE: u32 = 4096;

/// Builds XZ encoder options with the dictionary capped at
/// [`MAX_XZ_DICT_SIZE`] and, when the uncompressed TAR size is known
/// (`pack_bytes_with_limits`), clamped down to that size (floored at
/// [`MIN_XZ_DICT_SIZE`] and rounded down to a power of two, which is always
/// a representable LZMA2 dictionary size). A dictionary larger than the
/// input can never be referenced by a match, so shrinking it loses no
/// compression for the known-size case while keeping encoder allocation
/// proportional to the input instead of the preset.
fn xz_options_capped(level: Option<i32>, uncompressed_size: Option<u64>) -> lzma_rust2::XzOptions {
    let mut options = lzma_rust2::XzOptions::with_preset(xz_preset(level));
    let mut dict_size = options.lzma_options.dict_size.min(MAX_XZ_DICT_SIZE);
    if let Some(size) = uncompressed_size {
        let target = size.clamp(u64::from(MIN_XZ_DICT_SIZE), u64::from(MAX_XZ_DICT_SIZE));
        dict_size = dict_size.min(target as u32);
        let pow2_floor = if dict_size == 0 {
            MIN_XZ_DICT_SIZE
        } else {
            1u32 << (31 - dict_size.leading_zeros())
        };
        dict_size = pow2_floor.max(MIN_XZ_DICT_SIZE);
    }
    options.lzma_options.dict_size = dict_size;
    options
}

fn bzip2_compression(level: Option<i32>) -> bzip2::Compression {
    // Default level 6. `try_new` (never the panicking `new`) keeps an
    // unvalidated caller from crashing the process; ranges are rejected
    // earlier by `validate_compression_level` and by the JS bindings.
    match level {
        Some(lvl) => u32::try_from(lvl)
            .ok()
            .and_then(bzip2::Compression::try_new)
            .unwrap_or_default(),
        None => bzip2::Compression::default(),
    }
}

enum GzState<R: Read> {
    Header(BufReader<BudgetRead<R>>),
    Body(DeflateDecoder<BufReader<BudgetRead<R>>>, Crc, u32),
    Eof,
    Poisoned,
}

/// Multi-member RFC 1952 gzip decoder that bounds header metadata (`FEXTRA`,
/// `FNAME`, `FCOMMENT`) to `MAX_GZIP_HEADER_BYTES` before reading member payloads.
const MAX_GZIP_MEMBERS: usize = 64;
/// Hard ceiling on concatenated BZ2 members (empty members included).
const MAX_BZ2_MEMBERS: usize = 64;
/// Shared 256 MiB compressed-input ceiling for the bounded gzip, XZ, and
/// BZ2 decoders (matching `TarGz`).
const MAX_COMPRESSED_INPUT_BYTES: u64 = 256 * 1024 * 1024;
/// Per-format zero-output watchdog burst ceilings: at most this many
/// compressed bytes may be consumed (net of the token-bucket debit in
/// `DecompressGuardReader`) without producing decompressed output.
///
/// * XZ (`128 KiB`): covers one maximal silent stretch of a legitimate
///   stream — a maximum 65,536-byte LZMA2 chunk plus its header, a maximal
///   1,024-byte block header, and stream framing — all of which the decoder
///   consumes before emitting the chunk's first byte.
/// * BZ2 (`2 MiB`): covers a worst-case level-9 block — up to ~900 KiB of
///   incompressible BWT data the decoder must consume in full before byte
///   0 of the block exists — plus `BufReader` chunking slack.
const MAX_XZ_ZERO_OUTPUT_BURST: u64 = 128 * 1024;
const MAX_BZ2_ZERO_OUTPUT_BURST: u64 = 2 * 1024 * 1024;

struct BudgetRead<R: Read> {
    inner: R,
    read: u64,
}

impl<R: Read> Read for BudgetRead<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.read > MAX_COMPRESSED_INPUT_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                COMPRESSED_INPUT_LIMIT_MSG,
            ));
        }
        // EOF exactly at the ceiling is a complete input. Fail only when at
        // least one more byte exists past 256 MiB.
        if self.read == MAX_COMPRESSED_INPUT_BYTES {
            let mut probe = [0u8; 1];
            let extra = self.inner.read(&mut probe)?;
            if extra == 0 {
                return Ok(0);
            }
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                COMPRESSED_INPUT_LIMIT_MSG,
            ));
        }
        let room = (MAX_COMPRESSED_INPUT_BYTES - self.read) as usize;
        let limit = buf.len().min(room);
        let n = self.inner.read(&mut buf[..limit])?;
        self.read = self.read.saturating_add(n as u64);
        Ok(n)
    }
}

/// Reader that fails once more than `max_burst` compressed bytes have been
/// read since the last decompressed output (net of token-bucket debit).
///
/// The shared counter is debited by `2 * n` by `DecompressGuardReader`
/// whenever it reads `n > 0` decompressed bytes (never reset to `0`), so
/// the watchdog fires for compressed input consumed by decompressor reads
/// that return little or no output — trailing stream padding,
/// concatenated empty streams/members, long silent block headers, or a
/// 1-byte drip between empty blocks — while a legitimate silent stretch
/// (one maximal LZMA2 chunk, one maximal BWT block) stays under its
/// per-format burst ceiling.
struct ZeroOutputWatchdogRead<R: Read> {
    inner: R,
    since_output: Rc<Cell<u64>>,
    max_burst: u64,
}

impl<R: Read> Read for ZeroOutputWatchdogRead<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n > 0 {
            let total = self.since_output.get().saturating_add(n as u64);
            self.since_output.set(total);
            if total > self.max_burst {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    ZERO_OUTPUT_LIMIT_MSG,
                ));
            }
        }
        Ok(n)
    }
}

struct BoundedMultiGzDecoder<R: Read> {
    state: GzState<R>,
    members: usize,
}

impl<R: Read> BoundedMultiGzDecoder<R> {
    fn new(inner: R) -> Self {
        Self {
            state: GzState::Header(BufReader::new(BudgetRead { inner, read: 0 })),
            members: 0,
        }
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
    let mut header_crc = Crc::new();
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
                    "gzip extra header exceeds 64 KiB limit",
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
                        "gzip header metadata exceeds 64 KiB limit",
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
        let computed = (header_crc.sum() & 0xffff) as u16;
        if stored != computed {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "corrupt gzip header CRC",
            ));
        }
    }

    Ok(true)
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
                        self.members += 1;
                        if self.members > MAX_GZIP_MEMBERS {
                            self.state = GzState::Eof;
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                MEMBER_COUNT_LIMIT_MSG,
                            ));
                        }
                        self.state = GzState::Body(DeflateDecoder::new(reader), Crc::new(), 0);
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
                        if crc.sum() != expected_crc || isize != expected_isize {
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

fn gzip_compression(level: Option<i32>) -> Compression {
    match level {
        Some(lvl) => Compression::new(lvl.clamp(0, 9) as u32),
        None => Compression::default(),
    }
}

fn zstd_compression_level(level: Option<i32>) -> i32 {
    match level {
        Some(lvl) => lvl.clamp(0, 22),
        None => 0,
    }
}

fn extract_unix_mode(meta: &fs::Metadata) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        Some(meta.permissions().mode() & 0o777)
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

fn extract_mtime_secs(meta: &fs::Metadata) -> Option<u64> {
    meta.modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}
