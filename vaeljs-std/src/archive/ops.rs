//! Public archive operations (`pack_bytes`, `unpack_bytes`, `list_file`,
//! `read_entry_file`, `extract_file`, `create_file`).

use std::cell::Cell;
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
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
    apply_strip_components, create_unique_temp_file, ensure_safe_dest_root, ensure_safe_dir_chain,
    is_symlink_or_reparse, open_safe_extract_file, open_safe_source_file,
    validate_and_normalize_archive_path, validate_host_path,
};
use crate::archive::tar::{
    CompressedCounterReader, DecompressGuardReader, TarWriter, read_tar_stream,
};
use crate::archive::zip_fmt::{ZipBombTracker, ZipWriter, read_zip_index, stream_zip_entry};

/// Packs in-memory [`PackEntry`] items into a `tar`, `tar.gz`, `tar.zst`, or `zip` byte buffer.
///
/// Validates all entry paths against [`ArchiveLimits::default()`], rejects duplicate paths,
/// uses USTAR + PAX extended headers for TAR paths longer than 100 bytes, and writes
/// Stored/Deflate + CRC-32 for ZIP archives.
pub fn pack_bytes(
    entries: &[PackEntry],
    format: ArchiveFormat,
    level: Option<i32>,
) -> Result<Vec<u8>, ArchiveError> {
    let limits = ArchiveLimits::default();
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
        if !seen.insert(norm_path.to_lowercase()) {
            return Err(ArchiveError::DuplicateEntry);
        }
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
            let enc =
                zstd::stream::write::Encoder::new(Vec::new(), zlevel).map_err(map_io_error)?;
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
        ArchiveFormat::Zip => {
            let mut zip = ZipWriter::new(io::Cursor::new(Vec::new()), level);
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
        ArchiveFormat::Tar | ArchiveFormat::TarGz | ArchiveFormat::TarZst => {
            let mut entries = Vec::new();
            visit_tar_file(&mut file, resolved, limits, |meta, _payload| {
                entries.push(ArchiveEntryInfo {
                    path: meta.path,
                    kind: meta.kind,
                    size: meta.size,
                    compressed_size: None,
                    mode: meta.mode,
                    mtime: meta.mtime,
                });
                Ok(())
            })?;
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
        ArchiveFormat::Tar | ArchiveFormat::TarGz | ArchiveFormat::TarZst => {
            let mut found: Option<Vec<u8>> = None;
            let mut is_dir_match = false;
            visit_tar_file(&mut file, resolved, limits, |meta, payload| {
                if meta.path == target {
                    if meta.kind == ArchiveEntryKind::Directory {
                        is_dir_match = true;
                        return Ok(());
                    }
                    let data = payload.read_to_vec()?;
                    is_dir_match = false;
                    found = Some(data);
                }
                Ok(())
            })?;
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
            for entry in &index.entries {
                if entry.path == target {
                    matched = Some(entry);
                    if !limits.allow_duplicate_entries {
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
    let canon_dest = ensure_safe_dest_root(dest_dir)?;

    let mut seen_stripped = BTreeSet::new();
    let mut entries_extracted: usize = 0;
    let mut files_extracted: usize = 0;
    let mut dirs_created: usize = 0;
    let mut bytes_written: u64 = 0;

    match resolved {
        ArchiveFormat::Tar | ArchiveFormat::TarGz | ArchiveFormat::TarZst => {
            visit_tar_file(&mut file, resolved, &options.limits, |meta, payload| {
                let Some(rel_path) = apply_strip_components(&meta.path, options.strip_components)
                else {
                    return Ok(());
                };
                if !options.limits.allow_duplicate_entries
                    && !seen_stripped.insert(rel_path.to_lowercase())
                {
                    return Err(ArchiveError::DuplicateEntry);
                }

                let segments: Vec<&str> = rel_path.split('/').collect();
                match meta.kind {
                    ArchiveEntryKind::Directory => {
                        ensure_safe_dir_chain(dest_dir, &canon_dest, &segments)?;
                        entries_extracted += 1;
                        dirs_created += 1;
                    }
                    ArchiveEntryKind::File => {
                        let (dir_segs, file_name) = (
                            &segments[..segments.len() - 1],
                            segments[segments.len() - 1],
                        );
                        let parent_dir = ensure_safe_dir_chain(dest_dir, &canon_dest, dir_segs)?;
                        let mut out_file = open_safe_extract_file(
                            &parent_dir,
                            &canon_dest,
                            file_name,
                            options.overwrite,
                            meta.mode,
                        )?;
                        let written = payload.copy_to_writer(&mut out_file)?;
                        out_file.flush().map_err(map_io_error)?;
                        entries_extracted += 1;
                        files_extracted += 1;
                        bytes_written = bytes_written.saturating_add(written);
                    }
                }
                Ok(())
            })?;
        }
        ArchiveFormat::Zip => {
            let mut reader = BufReader::new(file);
            let index = read_zip_index(&mut reader, &options.limits)?;
            let mut tracker = ZipBombTracker::default();

            for entry in &index.entries {
                let Some(rel_path) = apply_strip_components(&entry.path, options.strip_components)
                else {
                    continue;
                };
                if !options.limits.allow_duplicate_entries
                    && !seen_stripped.insert(rel_path.to_lowercase())
                {
                    return Err(ArchiveError::DuplicateEntry);
                }

                let segments: Vec<&str> = rel_path.split('/').collect();
                match entry.kind {
                    ArchiveEntryKind::Directory => {
                        ensure_safe_dir_chain(dest_dir, &canon_dest, &segments)?;
                        entries_extracted += 1;
                        dirs_created += 1;
                    }
                    ArchiveEntryKind::File => {
                        let (dir_segs, file_name) = (
                            &segments[..segments.len() - 1],
                            segments[segments.len() - 1],
                        );
                        let parent_dir = ensure_safe_dir_chain(dest_dir, &canon_dest, dir_segs)?;
                        let mut out_file = open_safe_extract_file(
                            &parent_dir,
                            &canon_dest,
                            file_name,
                            options.overwrite,
                            entry.mode,
                        )?;
                        let written = stream_zip_entry(
                            &mut reader,
                            index.cd_offset,
                            entry,
                            &options.limits,
                            &mut tracker,
                            &mut out_file,
                        )?;
                        out_file.flush().map_err(map_io_error)?;
                        entries_extracted += 1;
                        files_extracted += 1;
                        bytes_written = bytes_written.saturating_add(written);
                    }
                }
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
    if raw_bytes
        .last()
        .copied()
        .is_some_and(|b| b == b'/' || b == b'\\')
    {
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

    for source in sources {
        collect_source_tree(
            source,
            options,
            &mut collected,
            &mut seen_archive_paths,
            &mut visited_dirs,
            &mut total_payload_bytes,
        )?;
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
                write_collected_to_tar(
                    &mut tar,
                    &collected,
                    options.follow_symlinks,
                    &mut entries_written,
                    &mut files_written,
                    &mut dirs_created,
                )?;
                let w = tar.finish()?;
                w.get_ref().sync_all().map_err(map_io_error)?;
            }
            ArchiveFormat::TarGz => {
                let comp = gzip_compression(options.level);
                let gz = GzEncoder::new(writer, comp);
                let mut tar = TarWriter::new(gz);
                write_collected_to_tar(
                    &mut tar,
                    &collected,
                    options.follow_symlinks,
                    &mut entries_written,
                    &mut files_written,
                    &mut dirs_created,
                )?;
                let gz = tar.finish()?;
                let w = gz.finish().map_err(map_io_error)?;
                w.get_ref().sync_all().map_err(map_io_error)?;
            }
            ArchiveFormat::TarZst => {
                let zlevel = zstd_compression_level(options.level);
                let enc =
                    zstd::stream::write::Encoder::new(writer, zlevel).map_err(map_io_error)?;
                let mut tar = TarWriter::new(enc);
                write_collected_to_tar(
                    &mut tar,
                    &collected,
                    options.follow_symlinks,
                    &mut entries_written,
                    &mut files_written,
                    &mut dirs_created,
                )?;
                let enc = tar.finish()?;
                let w = enc.finish().map_err(map_io_error)?;
                w.get_ref().sync_all().map_err(map_io_error)?;
            }
            ArchiveFormat::Zip => {
                let mut zip = ZipWriter::new(writer, options.level);
                for item in &collected {
                    match item.kind {
                        ArchiveEntryKind::Directory => {
                            zip.write_entry_from_slice(
                                &item.archive_path,
                                ArchiveEntryKind::Directory,
                                &[],
                                item.mode,
                                item.mtime,
                            )?;
                            entries_written += 1;
                            dirs_created += 1;
                        }
                        ArchiveEntryKind::File => {
                            let host =
                                item.host_path.as_deref().ok_or_else(|| ArchiveError::Io {
                                    reason: "missing host path for regular file source".to_owned(),
                                    source: None,
                                })?;
                            let (mut src_file, _) =
                                open_safe_source_file(host, options.follow_symlinks)?;
                            zip.write_entry_from_reader(
                                &item.archive_path,
                                ArchiveEntryKind::File,
                                &mut src_file,
                                item.size,
                                item.mode,
                                item.mtime,
                            )?;
                            entries_written += 1;
                            files_written += 1;
                        }
                    }
                }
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
            Err(err) if err.kind() == io::ErrorKind::Unsupported => {
                match fs::symlink_metadata(dest_path) {
                    Ok(_) => return Err(ArchiveError::AlreadyExists),
                    Err(meta_err) if meta_err.kind() == io::ErrorKind::NotFound => {
                        fs::rename(guard.path(), dest_path).map_err(map_io_error)?;
                        guard.disarm();
                    }
                    Err(meta_err) => return Err(map_io_error(meta_err)),
                }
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

fn write_collected_to_tar<W: Write>(
    tar: &mut TarWriter<W>,
    collected: &[CollectedSource],
    follow_symlinks: bool,
    entries_written: &mut usize,
    files_written: &mut usize,
    dirs_created: &mut usize,
) -> Result<(), ArchiveError> {
    for item in collected {
        match item.kind {
            ArchiveEntryKind::Directory => {
                tar.write_entry_from_slice(
                    &item.archive_path,
                    ArchiveEntryKind::Directory,
                    &[],
                    item.mode,
                    item.mtime,
                )?;
                *entries_written += 1;
                *dirs_created += 1;
            }
            ArchiveEntryKind::File => {
                let host = item.host_path.as_deref().ok_or_else(|| ArchiveError::Io {
                    reason: "missing host path for regular file source".to_owned(),
                    source: None,
                })?;
                let (mut src_file, _) = open_safe_source_file(host, follow_symlinks)?;
                tar.write_entry_from_reader(
                    &item.archive_path,
                    ArchiveEntryKind::File,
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

fn collect_source_tree(
    source: &CreateSource,
    options: &CreateOptions,
    collected: &mut Vec<CollectedSource>,
    seen_paths: &mut BTreeSet<String>,
    visited_dirs: &mut BTreeSet<PathBuf>,
    total_payload_bytes: &mut u64,
) -> Result<(), ArchiveError> {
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
        if !options.limits.allow_duplicate_entries && !seen_paths.insert(norm_dir.to_lowercase()) {
            return Err(ArchiveError::DuplicateEntry);
        }
        collected.push(CollectedSource {
            archive_path: norm_dir,
            kind: ArchiveEntryKind::Directory,
            host_path: None,
            size: 0,
            mode: extract_unix_mode(dir_meta),
            mtime: extract_mtime_secs(dir_meta),
        });
    }

    let mut children = Vec::new();
    for entry_res in fs::read_dir(dir_path).map_err(map_io_error)? {
        let entry = entry_res.map_err(map_io_error)?;
        let name_os = entry.file_name();
        let name = name_os.to_str().ok_or_else(|| ArchiveError::UnsafePath {
            reason: "directory entry name is not valid UTF-8".to_owned(),
        })?;
        children.push((name.to_owned(), entry.path()));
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

fn record_file_source(
    host_path: &Path,
    raw_archive_path: &str,
    meta: &fs::Metadata,
    options: &CreateOptions,
    collected: &mut Vec<CollectedSource>,
    seen_paths: &mut BTreeSet<String>,
    total_payload_bytes: &mut u64,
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
    if !options.limits.allow_duplicate_entries && !seen_paths.insert(norm_path.to_lowercase()) {
        return Err(ArchiveError::DuplicateEntry);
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
        Ok(())
    })?;
    Ok(out)
}

fn visit_tar_file<F>(
    file: &mut File,
    format: ArchiveFormat,
    limits: &ArchiveLimits,
    mut on_entry: F,
) -> Result<(), ArchiveError>
where
    F: FnMut(
        crate::archive::tar::TarEntryMeta,
        &mut crate::archive::tar::TarPayloadReader<'_, Box<dyn Read + '_>>,
    ) -> Result<(), ArchiveError>,
{
    match format {
        ArchiveFormat::Tar => {
            let mut stream = DecompressGuardReader::new_uncompressed(
                Box::new(BufReader::new(file)) as Box<dyn Read>,
                limits,
            );
            read_tar_stream(&mut stream, limits, |meta, payload| on_entry(meta, payload))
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
            read_tar_stream(&mut stream, limits, |meta, payload| on_entry(meta, payload))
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
            read_tar_stream(&mut stream, limits, |meta, payload| on_entry(meta, payload))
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

enum GzState<R: Read> {
    Header(BufReader<R>),
    Body(DeflateDecoder<BufReader<R>>, Crc, u32),
    Eof,
    Poisoned,
}

/// Multi-member RFC 1952 gzip decoder that bounds header metadata (`FEXTRA`,
/// `FNAME`, `FCOMMENT`) to `MAX_GZIP_HEADER_BYTES` before reading member payloads.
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
