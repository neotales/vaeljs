//! Archive entry path validation and symlink/reparse-safe filesystem extraction guards.

use std::cell::Cell;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::archive::error::{ArchiveError, map_getrandom_error, map_io_error};
use crate::archive::limits::ArchiveLimits;

fn gated_create_dir(path: &Path) -> io::Result<()> {
    #[cfg(feature = "fs")]
    let _gate = crate::fs::creation_gate();
    fs::create_dir(path)
}

fn gated_create_dir_all(path: &Path) -> io::Result<()> {
    if path.as_os_str().is_empty() {
        return Ok(());
    }
    match gated_create_dir(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            if let Some(parent) = path.parent() {
                gated_create_dir_all(parent)?;
            }
            match gated_create_dir(path) {
                Ok(()) => Ok(()),
                Err(_) if path.is_dir() => Ok(()),
                Err(err) => Err(err),
            }
        }
        Err(_) if path.is_dir() => Ok(()),
        Err(err) => Err(err),
    }
}

fn gated_open(opts: &OpenOptions, path: &Path) -> io::Result<File> {
    #[cfg(feature = "fs")]
    let _gate = crate::fs::creation_gate();
    opts.open(path)
}

/// Validates and normalizes an archive-internal entry path.
///
/// Rejects:
/// - empty paths, NUL bytes, backslashes (`\`), and ASCII/Unicode control characters
/// - absolute paths (`/`, `//`) and Windows drive prefixes (`C:...`)
/// - `.` (except a leading `./` prefix or root `.` directory) and `..` segments
/// - empty interior segments (`a//b`) and regular-file paths ending with `/`
/// - Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1..9`, `LPT1..9`)
/// - paths exceeding `max_path_len` or `max_depth`
///
/// Returns `Ok(None)` for an archive root directory entry (`"."` or `"./"`),
/// which is a safe no-op during extraction.
pub(crate) fn validate_and_normalize_archive_path(
    raw: &str,
    is_dir: bool,
    max_path_len: usize,
    max_depth: usize,
) -> Result<Option<String>, ArchiveError> {
    if raw.is_empty() {
        return Err(ArchiveError::UnsafePath {
            reason: "empty archive entry path".to_owned(),
        });
    }
    if raw.len() > max_path_len {
        return Err(ArchiveError::LimitExceeded {
            reason: format!("archive entry path exceeds {max_path_len}-byte limit"),
        });
    }
    if raw.contains('\0') || raw.contains('\\') || raw.chars().any(char::is_control) {
        return Err(ArchiveError::UnsafePath {
            reason: "archive path contains NUL, backslash, or control characters".to_owned(),
        });
    }
    if raw.starts_with('/') || has_windows_drive_prefix(raw) {
        return Err(ArchiveError::UnsafePath {
            reason: "absolute paths and Windows drive prefixes are forbidden".to_owned(),
        });
    }

    let mut trimmed = raw;
    while let Some(rest) = trimmed.strip_prefix("./") {
        trimmed = rest;
    }

    if trimmed.is_empty() || trimmed == "." {
        if is_dir {
            return Ok(None);
        }
        return Err(ArchiveError::UnsafePath {
            reason: "regular file entry cannot target root `.`".to_owned(),
        });
    }

    let cleaned = if is_dir {
        trimmed.strip_suffix('/').unwrap_or(trimmed)
    } else {
        if trimmed.ends_with('/') {
            return Err(ArchiveError::UnsafePath {
                reason: "regular file entry path must not end with `/`".to_owned(),
            });
        }
        trimmed
    };

    if cleaned.is_empty() {
        return Err(ArchiveError::UnsafePath {
            reason: "empty archive entry path".to_owned(),
        });
    }

    let segments: Vec<&str> = cleaned.split('/').collect();
    if segments.len() > max_depth {
        return Err(ArchiveError::LimitExceeded {
            reason: format!("archive entry depth exceeds {max_depth}-segment limit"),
        });
    }

    for seg in &segments {
        if seg.is_empty() || *seg == "." || *seg == ".." {
            return Err(ArchiveError::UnsafePath {
                reason: "archive path contains empty, `.`, or `..` segment".to_owned(),
            });
        }
        // ARCHIVE-19: `:` is an ordinary POSIX filename byte; only Windows
        // treats it as a drive/ADS separator. The leading drive-prefix check
        // above stays on every platform.
        if cfg!(windows) && seg.contains(':') {
            return Err(ArchiveError::UnsafePath {
                reason: "archive path segment contains ':' (drive prefix or alternate data stream)"
                    .to_owned(),
            });
        }
        if cfg!(windows) && has_windows_drive_prefix(seg) {
            return Err(ArchiveError::UnsafePath {
                reason: "archive path segment contains a Windows drive prefix".to_owned(),
            });
        }
        if is_windows_reserved_name(seg) {
            return Err(ArchiveError::UnsafePath {
                reason: "archive path segment uses a reserved Windows device name".to_owned(),
            });
        }
        // `foo.` and `foo ` alias `foo` on Windows. Reject them before duplicate
        // detection so overwrite cannot replace a different archive entry.
        if cfg!(windows)
            && seg
                .as_bytes()
                .last()
                .is_some_and(|b| *b == b'.' || *b == b' ')
        {
            return Err(ArchiveError::UnsafePath {
                reason: "archive path segment must not end with a dot or space".to_owned(),
            });
        }
    }

    let normalized = segments.join("/");
    if normalized.len() > max_path_len {
        return Err(ArchiveError::LimitExceeded {
            reason: format!("archive entry path exceeds {max_path_len}-byte limit"),
        });
    }

    Ok(Some(normalized))
}

/// Applies `--strip-components` to an already-validated normalized path.
///
/// Returns `None` if the path has `<= strip` components and should be skipped.
pub(crate) fn apply_strip_components(normalized: &str, strip: usize) -> Option<String> {
    if strip == 0 {
        return Some(normalized.to_owned());
    }
    let parts: Vec<&str> = normalized.split('/').collect();
    if parts.len() <= strip {
        None
    } else {
        Some(parts[strip..].join("/"))
    }
}

/// Duplicate-detection key (ARCHIVE-18): exact path on case-sensitive
/// targets; case-folded only on Windows/macOS defaults.
pub(crate) fn duplicate_key(path: &str) -> String {
    if cfg!(any(windows, target_os = "macos")) {
        path.to_lowercase()
    } else {
        path.to_owned()
    }
}

pub(crate) fn has_windows_drive_prefix(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn is_windows_reserved_name(seg: &str) -> bool {
    let trimmed = seg.trim_end_matches([' ', '.']);
    // ARCHIVE-03: Win32 also strips trailing spaces/dots from the stem
    // (`NUL .txt` resolves to the `NUL` device), and `CONIN$`/`CONOUT$` are
    // console devices.
    let stem = trimmed
        .split('.')
        .next()
        .unwrap_or(trimmed)
        .trim_end_matches([' ', '.']);
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CONIN$"
            | "CONOUT$"
            | "COM\u{b9}"
            | "COM\u{b2}"
            | "COM\u{b3}"
            | "LPT\u{b9}"
            | "LPT\u{b2}"
            | "LPT\u{b3}"
            | "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Validates a caller-supplied host filesystem path (non-empty, no NUL bytes).
pub(crate) fn validate_host_path(path: &Path) -> Result<(), ArchiveError> {
    let raw = path.as_os_str().as_encoded_bytes();
    if raw.is_empty() {
        return Err(ArchiveError::UnsafePath {
            reason: "host filesystem path must not be empty".to_owned(),
        });
    }
    if raw.contains(&0) {
        return Err(ArchiveError::UnsafePath {
            reason: "host filesystem path must not contain NUL bytes".to_owned(),
        });
    }
    Ok(())
}

/// Converts a whole-second Unix timestamp without panicking on overflow.
pub(crate) fn unix_time(secs: u64) -> Result<std::time::SystemTime, ArchiveError> {
    std::time::UNIX_EPOCH
        .checked_add(std::time::Duration::from_secs(secs))
        .ok_or_else(|| ArchiveError::InvalidArchive {
            reason: "archive timestamp overflows SystemTime".to_owned(),
        })
}

pub(crate) fn is_symlink_or_reparse(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

fn strip_trailing_host(path: &Path) -> std::borrow::Cow<'_, Path> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        // `'\\'` is a legal filename byte on Unix. Strip only `'/'` and keep `/`.
        let raw = path.as_os_str().as_bytes();
        let end = raw
            .iter()
            .rposition(|b| *b != b'/')
            .map(|i| i + 1)
            .unwrap_or(0);
        if end == 0 {
            return std::borrow::Cow::Owned(PathBuf::from("/"));
        }
        if end == raw.len() {
            return std::borrow::Cow::Borrowed(path);
        }
        std::borrow::Cow::Owned(PathBuf::from(std::ffi::OsStr::from_bytes(&raw[..end])))
    }
    #[cfg(not(unix))]
    {
        let text = path.to_string_lossy();
        let trimmed = text.trim_end_matches(['/', '\\']);
        if trimmed.is_empty() {
            return std::borrow::Cow::Owned(path.to_path_buf());
        }
        let bytes = trimmed.as_bytes();
        let drive_root = bytes.len() == 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic();
        let unc_parts = trimmed
            .trim_start_matches(['\\', '/'])
            .split(['\\', '/'])
            .filter(|part| !part.is_empty())
            .count();
        let unc_root = text.starts_with("\\\\") && unc_parts <= 2;
        if drive_root || unc_root {
            return std::borrow::Cow::Owned(path.to_path_buf());
        }
        if trimmed.len() == text.len() {
            return std::borrow::Cow::Borrowed(path);
        }
        std::borrow::Cow::Owned(PathBuf::from(trimmed))
    }
}

/// Ensures `dest_dir` exists as a real non-symlink directory and returns its canonical path.
///
/// A trailing separator is stripped before the check so it cannot dereference a
/// terminal symlink on Unix.
pub(crate) fn ensure_safe_dest_root(dest_dir: &Path) -> Result<PathBuf, ArchiveError> {
    let owned;
    let dest_dir = match strip_trailing_host(dest_dir) {
        std::borrow::Cow::Borrowed(path) => path,
        std::borrow::Cow::Owned(path) => {
            owned = path;
            owned.as_path()
        }
    };
    validate_host_path(dest_dir)?;

    match fs::symlink_metadata(dest_dir) {
        Ok(meta) => {
            if is_symlink_or_reparse(&meta) {
                return Err(ArchiveError::UnsafePath {
                    reason: "extraction destination root must not be a symbolic link".to_owned(),
                });
            }
            if !meta.is_dir() {
                return Err(ArchiveError::UnsafePath {
                    reason: "extraction destination exists and is not a directory".to_owned(),
                });
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            gated_create_dir_all(dest_dir).map_err(map_io_error)?;
            let meta = fs::symlink_metadata(dest_dir).map_err(map_io_error)?;
            if is_symlink_or_reparse(&meta) || !meta.is_dir() {
                return Err(ArchiveError::UnsafePath {
                    reason: "extraction destination must be a regular directory".to_owned(),
                });
            }
        }
        Err(err) => return Err(map_io_error(err)),
    }

    // Open the requested root directly. Canonicalizing first follows a
    // terminal symlink that `O_NOFOLLOW` is supposed to reject.
    #[cfg(unix)]
    {
        let opened = crate::archive_pin::PinnedDir::open_root(dest_dir).map_err(map_io_error)?;
        let meta = opened.metadata().map_err(map_io_error)?;
        if is_symlink_or_reparse(&meta) || !meta.is_dir() {
            return Err(ArchiveError::UnsafePath {
                reason: "extraction destination must be a regular directory".to_owned(),
            });
        }
        Ok(dest_dir.to_path_buf())
    }
    #[cfg(not(unix))]
    {
        fs::canonicalize(dest_dir).map_err(map_io_error)
    }
}

/// Safely creates or traverses relative directory components inside `dest_dir`;
/// `canon_cache` maps each verified directory path to its canonical form
/// for one extraction call (ARCHIVE-08).
#[cfg_attr(unix, allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn ensure_safe_dir_chain_cached(
    dest_dir: &Path,
    canon_dest: &Path,
    segments: &[&str],
    canon_cache: &mut std::collections::HashMap<PathBuf, PathBuf>,
    cache_bytes: &mut usize,
    total_bytes: &Rc<Cell<u64>>,
    meta: &MetaBudget,
    limits: &ArchiveLimits,
    archive_entries: usize,
    implicit_dirs: &mut usize,
    leaf_explicit_dir: bool,
) -> Result<(PathBuf, usize), ArchiveError> {
    let mut cur = dest_dir.to_path_buf();
    let mut created = 0usize;
    for (index, seg) in segments.iter().enumerate() {
        // Containment of the parent is established before any creation below.
        let parent_canon = if cur == dest_dir {
            canon_dest.to_path_buf()
        } else if let Some(cached) = canon_cache.get(&cur) {
            cached.clone()
        } else {
            let canon_parent = fs::canonicalize(&cur).map_err(map_io_error)?;
            if !canon_parent.starts_with(canon_dest) {
                return Err(ArchiveError::UnsafePath {
                    reason: "extracted directory escapes destination root".to_owned(),
                });
            }
            charge_path_cache(cache_bytes, total_bytes, meta, &cur, &canon_parent, limits)?;
            canon_cache.insert(cur.clone(), canon_parent.clone());
            canon_parent
        };
        let _ = parent_canon;
        cur.push(seg);
        if canon_cache.contains_key(&cur) {
            // Already verified this extraction; confirm it is still a real dir.
            let meta = fs::symlink_metadata(&cur).map_err(map_io_error)?;
            if is_symlink_or_reparse(&meta) {
                return Err(ArchiveError::UnsafePath {
                    reason: "pre-existing symbolic link encountered in extraction path".to_owned(),
                });
            }
            if !meta.is_dir() {
                return Err(ArchiveError::AlreadyExists);
            }
            continue;
        }
        match fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if is_symlink_or_reparse(&meta) {
                    return Err(ArchiveError::UnsafePath {
                        reason: "pre-existing symbolic link encountered in extraction path"
                            .to_owned(),
                    });
                }
                if !meta.is_dir() {
                    return Err(ArchiveError::AlreadyExists);
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                let leaf = leaf_explicit_dir && index + 1 == segments.len();
                if !leaf {
                    reserve_implicit_dir(archive_entries, implicit_dirs, limits)?;
                }
                match gated_create_dir(&cur) {
                    Ok(()) => {
                        created += 1;
                    }
                    Err(create_err) if create_err.kind() == io::ErrorKind::AlreadyExists => {
                        let meta = fs::symlink_metadata(&cur).map_err(map_io_error)?;
                        if is_symlink_or_reparse(&meta) {
                            return Err(ArchiveError::UnsafePath {
                                reason: "symbolic link encountered during directory creation"
                                    .to_owned(),
                            });
                        }
                        if !meta.is_dir() {
                            return Err(ArchiveError::AlreadyExists);
                        }
                    }
                    Err(create_err) => return Err(map_io_error(create_err)),
                }
            }
            Err(err) => return Err(map_io_error(err)),
        }

        let canon_cur = fs::canonicalize(&cur).map_err(map_io_error)?;
        if !canon_cur.starts_with(canon_dest) {
            return Err(ArchiveError::UnsafePath {
                reason: "extracted directory escapes destination root".to_owned(),
            });
        }
        charge_path_cache(cache_bytes, total_bytes, meta, &cur, &canon_cur, limits)?;
        canon_cache.insert(cur.clone(), canon_cur);
    }
    Ok((cur, created))
}

/// Charges `add` bytes against the one extraction budget shared by file
/// payloads and retained path-cache bytes.
pub(crate) fn charge_extract_bytes(
    total: &Cell<u64>,
    add: u64,
    limits: &ArchiveLimits,
) -> Result<(), ArchiveError> {
    let next = total
        .get()
        .checked_add(add)
        .filter(|tot| *tot <= limits.max_total_bytes)
        .ok_or_else(|| ArchiveError::LimitExceeded {
            reason: format!(
                "extracted bytes exceed max_total_bytes limit of {}",
                limits.max_total_bytes
            ),
        })?;
    total.set(next);
    Ok(())
}

/// Hard cap on retained archive metadata (paths, duplicate keys, name buffers).
///
/// Zero-length entries still have to pay for every string they keep. The live
/// cap is `min(MAX_METADATA_BYTES, max_total_bytes)`.
pub(crate) const MAX_METADATA_BYTES: u64 = 64 * 1024 * 1024;

/// Running charge for archive metadata retained by one pack, list, or extract.
pub(crate) struct MetaBudget {
    used: Cell<u64>,
}

impl MetaBudget {
    /// Starts an empty metadata budget.
    pub(crate) fn new() -> Self {
        Self { used: Cell::new(0) }
    }

    /// Charges `bytes` of retained metadata.
    ///
    /// The cap is [`MAX_METADATA_BYTES`] or `limits.max_total_bytes`, whichever
    /// is smaller. When `shared` is set, the same bytes are also added to the
    /// payload/extract counter so a zero-length entry cannot bypass it.
    ///
    /// # Errors
    ///
    /// Returns [`ArchiveError::LimitExceeded`] when either cap would overflow.
    pub(crate) fn charge(
        &self,
        bytes: usize,
        limits: &ArchiveLimits,
        shared: Option<&Cell<u64>>,
    ) -> Result<(), ArchiveError> {
        let add = u64::try_from(bytes).unwrap_or(u64::MAX);
        let cap = limits.max_total_bytes.min(MAX_METADATA_BYTES);
        let next = self
            .used
            .get()
            .checked_add(add)
            .filter(|total| *total <= cap)
            .ok_or_else(|| ArchiveError::LimitExceeded {
                reason: format!("archive metadata exceeds {cap}-byte limit"),
            })?;
        if let Some(shared) = shared {
            charge_extract_bytes(shared, add, limits)?;
        }
        self.used.set(next);
        Ok(())
    }

    /// Returns temporary metadata (a directory listing buffer) to the budget.
    pub(crate) fn credit(&self, bytes: usize) {
        let sub = u64::try_from(bytes).unwrap_or(self.used.get());
        self.used.set(self.used.get().saturating_sub(sub));
    }
}

fn reserve_implicit_dir(
    archive_entries: usize,
    implicit_dirs: &mut usize,
    limits: &ArchiveLimits,
) -> Result<(), ArchiveError> {
    if archive_entries.saturating_add(*implicit_dirs) >= limits.max_entries {
        return Err(ArchiveError::LimitExceeded {
            reason: format!(
                "implicit parent directories exceed max_entries limit of {}",
                limits.max_entries
            ),
        });
    }
    *implicit_dirs = implicit_dirs.saturating_add(1);
    Ok(())
}

fn charge_path_cache(
    cache_bytes: &mut usize,
    total_bytes: &Rc<Cell<u64>>,
    meta: &MetaBudget,
    key: &Path,
    value: &Path,
    limits: &ArchiveLimits,
) -> Result<(), ArchiveError> {
    let add = key
        .as_os_str()
        .len()
        .saturating_add(value.as_os_str().len());
    // Directory cache strings count against the shared 64 MiB metadata cap and
    // `max_total_bytes`. `MetaBudget::charge` applies both when `shared` is set.
    meta.charge(add, limits, Some(total_bytes))?;
    *cache_bytes = cache_bytes.saturating_add(add);
    Ok(())
}

/// Creates a sibling temp file for one extraction target (ARCHIVE-15/05).
///
/// Callers write and verify the payload into the temp file, apply metadata,
/// then [`publish_extract_temp`] renames/links it into place. The existing
/// destination inode is never truncated or written through, so a pre-existing
/// hard link to an outside file is left untouched and a failed entry leaves
/// the previous target byte-for-byte intact.
#[cfg_attr(unix, allow(dead_code))]
pub(crate) fn create_extract_temp(
    parent_dir: &Path,
    canon_dest: &Path,
) -> Result<(TempFileGuard, File), ArchiveError> {
    let canon_parent = fs::canonicalize(parent_dir).map_err(map_io_error)?;
    if !canon_parent.starts_with(canon_dest) {
        return Err(ArchiveError::UnsafePath {
            reason: "extracted file parent escapes destination root".to_owned(),
        });
    }
    create_unique_temp_file(parent_dir)
}

/// Publishes a verified temp file to `parent_dir/file_name` (ARCHIVE-15/05/06).
///
/// With `overwrite == false` publication is by hard link (which fails if the
/// target exists) and never falls back to a racy check-then-rename. With
/// `overwrite == true` a rename replaces the directory entry itself, leaving
/// any foreign hard link to the old inode untouched.
#[cfg_attr(unix, allow(dead_code))]
pub(crate) fn publish_extract_temp(
    guard: &mut TempFileGuard,
    parent_dir: &Path,
    canon_dest: &Path,
    file_name: &str,
    overwrite: bool,
) -> Result<(), ArchiveError> {
    let canon_parent = fs::canonicalize(parent_dir).map_err(map_io_error)?;
    if !canon_parent.starts_with(canon_dest) {
        return Err(ArchiveError::UnsafePath {
            reason: "extracted file parent escaped destination root".to_owned(),
        });
    }
    let target = parent_dir.join(file_name);
    match fs::symlink_metadata(&target) {
        Ok(meta) => {
            if is_symlink_or_reparse(&meta) {
                return Err(ArchiveError::UnsafePath {
                    reason: "refusing to extract onto a symbolic link".to_owned(),
                });
            }
            if meta.is_dir() {
                return Err(ArchiveError::AlreadyExists);
            }
            if !overwrite {
                return Err(ArchiveError::AlreadyExists);
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(map_io_error(err)),
    }
    let temp = guard.path().to_path_buf();
    if overwrite {
        fs::rename(&temp, &target).map_err(map_io_error)?;
        guard.disarm();
        Ok(())
    } else {
        match fs::hard_link(&temp, &target) {
            Ok(()) => {
                let _ = fs::remove_file(&temp);
                guard.disarm();
                Ok(())
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                Err(ArchiveError::AlreadyExists)
            }
            Err(err) if err.kind() == io::ErrorKind::Unsupported => Err(ArchiveError::Io {
                reason:
                    "filesystem does not support hard links; refusing racy no-overwrite publication"
                        .to_owned(),
                source: None,
            }),
            Err(err) => Err(map_io_error(err)),
        }
    }
}

/// Applies archived mode (special bits stripped, ARCHIVE-17) and mtime to an
/// open extraction temp file before publication.
pub(crate) fn apply_extract_file_metadata(
    file: &File,
    mode: Option<u32>,
    mtime: Option<u64>,
) -> Result<(), ArchiveError> {
    #[cfg(unix)]
    if let Some(mode) = mode {
        use std::os::unix::fs::PermissionsExt as _;
        file.set_permissions(fs::Permissions::from_mode(mode & 0o777))
            .map_err(map_io_error)?;
    }
    #[cfg(not(unix))]
    let _ = mode;
    if let Some(mtime) = mtime {
        let when = unix_time(mtime)?;
        file.set_times(fs::FileTimes::new().set_modified(when))
            .map_err(map_io_error)?;
    }
    Ok(())
}

/// Applies archived directory mode/mtime after children are extracted.
#[cfg_attr(unix, allow(dead_code))]
pub(crate) fn apply_dir_metadata(
    path: &Path,
    mode: Option<u32>,
    mtime: Option<u64>,
) -> Result<(), ArchiveError> {
    #[cfg(unix)]
    if let Some(mode) = mode {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(mode & 0o777))
            .map_err(map_io_error)?;
    }
    #[cfg(not(unix))]
    let _ = mode;
    if let Some(mtime) = mtime {
        let when = unix_time(mtime)?;
        open_dir_for_times(path)?
            .set_times(fs::FileTimes::new().set_modified(when))
            .map_err(map_io_error)?;
    }
    Ok(())
}

/// Opens a directory so `set_times` can update it. Windows `File::open` does
/// not open directories; backup semantics plus attribute write access does,
/// with no unsafe code.
fn open_dir_for_times(path: &Path) -> Result<File, ArchiveError> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_WRITE_ATTRIBUTES,
        };
        OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .open(path)
            .map_err(map_io_error)
    }
    #[cfg(not(windows))]
    {
        File::open(path).map_err(map_io_error)
    }
}

/// Safely opens a host source file for reading, refusing symlinks when `follow_symlinks == false`.
pub(crate) fn open_safe_source_file(
    path: &Path,
    follow_symlinks: bool,
) -> Result<(File, Metadata), ArchiveError> {
    validate_host_path(path)?;

    let pre_meta = if follow_symlinks {
        fs::metadata(path).map_err(map_io_error)?
    } else {
        let meta = fs::symlink_metadata(path).map_err(map_io_error)?;
        if is_symlink_or_reparse(&meta) {
            return Err(ArchiveError::UnsafePath {
                reason: "refusing to follow symbolic link while archiving".to_owned(),
            });
        }
        meta
    };

    if !pre_meta.is_file() {
        return Err(ArchiveError::UnsupportedEntryType {
            reason: "source path is not a regular file".to_owned(),
        });
    }

    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    if !follow_symlinks {
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt as _;
            const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
            opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
    }

    let file = opts.open(path).map_err(map_io_error)?;
    let post_meta = file.metadata().map_err(map_io_error)?;
    if (!follow_symlinks && is_symlink_or_reparse(&post_meta)) || !post_meta.is_file() {
        return Err(ArchiveError::UnsafePath {
            reason: "source file changed or is not a regular file".to_owned(),
        });
    }
    #[cfg(unix)]
    crate::archive_pin::finish_regular_read(&file).map_err(map_io_error)?;
    #[cfg(unix)]
    if !follow_symlinks {
        use std::os::unix::fs::MetadataExt as _;
        if (pre_meta.dev(), pre_meta.ino()) != (post_meta.dev(), post_meta.ino()) {
            return Err(ArchiveError::UnsafePath {
                reason: "source file replaced during open".to_owned(),
            });
        }
    }

    Ok((file, post_meta))
}

/// RAII temporary file guard that removes the temporary file if not disarmed.
pub(crate) struct TempFileGuard {
    path: Option<PathBuf>,
    #[cfg(unix)]
    parent: Option<std::os::fd::OwnedFd>,
    #[cfg(unix)]
    name: Option<std::ffi::CString>,
}

impl TempFileGuard {
    pub(crate) fn path(&self) -> &Path {
        self.path
            .as_deref()
            .expect("TempFileGuard path accessed after disarm")
    }

    pub(crate) fn disarm(&mut self) {
        self.path = None;
        #[cfg(unix)]
        {
            self.parent = None;
            self.name = None;
        }
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let (Some(parent), Some(name)) = (self.parent.take(), self.name.take()) {
            crate::archive_pin::unlink_owned(&parent, &name);
            return;
        }
        if let Some(path) = self.path.take() {
            let _ = fs::remove_file(path);
        }
    }
}

/// Creates a unique sibling temporary file in `dir` using OS CSPRNG entropy.
pub(crate) fn create_unique_temp_file(dir: &Path) -> Result<(TempFileGuard, File), ArchiveError> {
    for _ in 0..32 {
        let mut entropy = [0u8; 16];
        getrandom::fill(&mut entropy).map_err(map_getrandom_error)?;
        let mut hex = String::with_capacity(32);
        for b in entropy {
            use std::fmt::Write as _;
            let _ = write!(hex, "{b:02x}");
        }
        let candidate = dir.join(format!(".vael-archive-tmp-{hex}"));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(0o600);
        }
        match gated_open(&opts, &candidate) {
            Ok(file) => {
                return Ok((
                    TempFileGuard {
                        path: Some(candidate),
                        #[cfg(unix)]
                        parent: None,
                        #[cfg(unix)]
                        name: None,
                    },
                    file,
                ));
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(map_io_error(err)),
        }
    }

    Err(ArchiveError::Io {
        reason: "failed to allocate unique temporary archive path".to_owned(),
        source: None,
    })
}

#[cfg(unix)]
const MAX_LIVE_PINNED_DIRS: usize = 64;

#[cfg(unix)]
struct CachedDir {
    rel: String,
    dir: crate::archive_pin::PinnedDir,
    stamp: u64,
}

/// Destination tree pinned at open so later creates cannot escape via ancestor swaps.
pub(crate) struct ExtractPins<'a> {
    #[cfg(unix)]
    open: Vec<CachedDir>,
    #[cfg(unix)]
    clock: u64,
    #[cfg(unix)]
    paths: Vec<String>,
    #[cfg(unix)]
    index: std::collections::HashMap<String, usize>,
    #[cfg(not(unix))]
    root: PathBuf,
    #[cfg(not(unix))]
    canon: PathBuf,
    #[cfg(not(unix))]
    dirs: Vec<PathBuf>,
    #[cfg(not(unix))]
    cache: std::collections::HashMap<PathBuf, PathBuf>,
    created_dirs: usize,
    implicit_dirs: usize,
    cache_bytes: usize,
    max_total_bytes: Cell<u64>,
    /// File payloads and retained path bytes share this counter.
    total_bytes: Rc<Cell<u64>>,
    /// Shared 64 MiB cap for retained directory-cache and live pin paths.
    meta: &'a MetaBudget,
}

impl<'a> ExtractPins<'a> {
    /// Pin `dest_dir`, creating it when missing. Trailing separators are stripped.
    ///
    /// `meta` is the caller's shared metadata budget. Directory caches and live
    /// pin paths charge it (and `max_total_bytes`) and credit it on eviction.
    pub(crate) fn open(dest_dir: &Path, meta: &'a MetaBudget) -> Result<Self, ArchiveError> {
        let canon = ensure_safe_dest_root(dest_dir)?;
        #[cfg(unix)]
        {
            let root = crate::archive_pin::PinnedDir::open_root(&canon).map_err(map_io_error)?;
            let mut index = std::collections::HashMap::new();
            index.insert(String::new(), 0);
            Ok(Self {
                open: vec![CachedDir {
                    rel: String::new(),
                    dir: root,
                    stamp: 0,
                }],
                clock: 1,
                paths: vec![String::new()],
                index,
                created_dirs: 0,
                implicit_dirs: 0,
                cache_bytes: 0,
                max_total_bytes: Cell::new(u64::MAX),
                total_bytes: Rc::new(Cell::new(0)),
                meta,
            })
        }
        #[cfg(not(unix))]
        {
            Ok(Self {
                root: canon.clone(),
                canon: canon.clone(),
                dirs: vec![canon],
                cache: std::collections::HashMap::new(),
                created_dirs: 0,
                implicit_dirs: 0,
                cache_bytes: 0,
                max_total_bytes: Cell::new(u64::MAX),
                total_bytes: Rc::new(Cell::new(0)),
                meta,
            })
        }
    }

    #[allow(dead_code)]
    pub(crate) fn created_dirs(&self) -> usize {
        self.created_dirs
    }

    /// Running extraction budget shared with archive payload accounting.
    pub(crate) fn total_bytes(&self) -> Rc<Cell<u64>> {
        Rc::clone(&self.total_bytes)
    }

    /// Walk or create `segments` relative to the pinned root. Returns a directory id.
    ///
    /// Newly created parents that are not the explicit archive directory entry
    /// count against `limits.max_entries`. Retained path-cache bytes count
    /// against `limits.max_total_bytes`.
    pub(crate) fn ensure_dir(
        &mut self,
        segments: &[&str],
        limits: &ArchiveLimits,
        archive_entries: usize,
        leaf_explicit_dir: bool,
    ) -> Result<usize, ArchiveError> {
        self.max_total_bytes.set(limits.max_total_bytes);
        #[cfg(unix)]
        {
            self.ensure_dir_unix(segments, limits, archive_entries, leaf_explicit_dir)
        }
        #[cfg(not(unix))]
        {
            if archive_entries.saturating_add(self.implicit_dirs) > limits.max_entries {
                return Err(ArchiveError::LimitExceeded {
                    reason: format!(
                        "extracted entries exceed max_entries limit of {}",
                        limits.max_entries
                    ),
                });
            }
            let total = Rc::clone(&self.total_bytes);
            let (path, created) = ensure_safe_dir_chain_cached(
                &self.root,
                &self.canon,
                segments,
                &mut self.cache,
                &mut self.cache_bytes,
                &total,
                self.meta,
                limits,
                archive_entries,
                &mut self.implicit_dirs,
                leaf_explicit_dir,
            )?;
            self.created_dirs = self.created_dirs.saturating_add(created);
            let retained = path.as_os_str().len();
            self.meta
                .charge(retained, limits, Some(&self.total_bytes))?;
            self.dirs.push(path);
            Ok(self.dirs.len() - 1)
        }
    }

    #[cfg(unix)]
    fn charge_cache(&mut self, bytes: usize, limits: &ArchiveLimits) -> Result<(), ArchiveError> {
        self.meta.charge(bytes, limits, Some(&self.total_bytes))?;
        self.cache_bytes = self.cache_bytes.saturating_add(bytes);
        Ok(())
    }

    #[cfg(unix)]
    fn charge_cached_copy(&mut self, bytes: usize) -> Result<(), ArchiveError> {
        let limits = ArchiveLimits {
            max_total_bytes: self.max_total_bytes.get(),
            ..ArchiveLimits::default()
        };
        self.charge_cache(bytes, &limits)
    }

    #[cfg(unix)]
    fn credit_cache(&mut self, bytes: usize) {
        let credit = bytes.min(self.cache_bytes);
        self.cache_bytes -= credit;
        self.meta.credit(credit);
        let total = self.total_bytes.get();
        self.total_bytes.set(total.saturating_sub(credit as u64));
    }

    #[cfg(unix)]
    fn charge_implicit(
        &mut self,
        limits: &ArchiveLimits,
        archive_entries: usize,
    ) -> Result<(), ArchiveError> {
        reserve_implicit_dir(archive_entries, &mut self.implicit_dirs, limits)
    }

    #[cfg(unix)]
    fn ensure_dir_unix(
        &mut self,
        segments: &[&str],
        limits: &ArchiveLimits,
        archive_entries: usize,
        leaf_explicit_dir: bool,
    ) -> Result<usize, ArchiveError> {
        if archive_entries.saturating_add(self.implicit_dirs) > limits.max_entries {
            return Err(ArchiveError::LimitExceeded {
                reason: format!(
                    "extracted entries exceed max_entries limit of {}",
                    limits.max_entries
                ),
            });
        }
        let mut parent = 0usize;
        let mut rel = String::new();
        for (index, seg) in segments.iter().enumerate() {
            if !rel.is_empty() {
                rel.push('/');
            }
            rel.push_str(seg);
            if let Some(id) = self.index.get(&rel).copied() {
                parent = id;
                continue;
            }
            let parent_rel = self.paths[parent].clone();
            let slot = self.reopen(&parent_rel)?;
            let name = std::ffi::OsStr::new(seg);
            match self.open[slot].dir.lstat(name) {
                Ok(stat) if crate::archive_pin::is_lnk_mode(stat.st_mode) => {
                    return Err(ArchiveError::UnsafePath {
                        reason: "pre-existing symbolic link encountered in extraction path"
                            .to_owned(),
                    });
                }
                Ok(stat) if crate::archive_pin::is_dir_mode(stat.st_mode) => {}
                Ok(_) => return Err(ArchiveError::AlreadyExists),
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    let leaf = leaf_explicit_dir && index + 1 == segments.len();
                    if !leaf {
                        self.charge_implicit(limits, archive_entries)?;
                    }
                    let slot = self.reopen(&parent_rel)?;
                    self.open[slot]
                        .dir
                        .mkdir_child(name, 0o755)
                        .map_err(map_io_error)?;
                    self.created_dirs += 1;
                }
                Err(err) => return Err(map_io_error(err)),
            }
            let slot = self.reopen(&parent_rel)?;
            let child = self.open[slot].dir.open_child(name).map_err(map_io_error)?;
            // `paths` and `index` each retain a copy. The live pin cache copy
            // is charged in `insert_open` and credited when that slot is evicted.
            self.charge_cache(rel.len().saturating_mul(2), limits)?;
            self.paths.push(rel.clone());
            parent = self.paths.len() - 1;
            self.index.insert(rel.clone(), parent);
            self.insert_open(rel.clone(), child)?;
        }
        Ok(parent)
    }

    #[cfg(unix)]
    fn reopen(&mut self, rel: &str) -> Result<usize, ArchiveError> {
        if let Some(pos) = self.open.iter().position(|dir| dir.rel == rel) {
            self.clock = self.clock.saturating_add(1);
            self.open[pos].stamp = self.clock;
            return Ok(pos);
        }
        let mut parent_rel = String::new();
        let mut parent_pos = self.reopen("")?;
        for seg in rel.split('/').filter(|seg| !seg.is_empty()) {
            if !parent_rel.is_empty() {
                parent_rel.push('/');
            }
            parent_rel.push_str(seg);
            if let Some(pos) = self.open.iter().position(|dir| dir.rel == parent_rel) {
                self.clock = self.clock.saturating_add(1);
                self.open[pos].stamp = self.clock;
                parent_pos = pos;
                continue;
            }
            let child = self.open[parent_pos]
                .dir
                .open_child(std::ffi::OsStr::new(seg))
                .map_err(map_io_error)?;
            parent_pos = self.insert_open(parent_rel.clone(), child)?;
        }
        Ok(parent_pos)
    }

    #[cfg(unix)]
    fn insert_open(
        &mut self,
        rel: String,
        dir: crate::archive_pin::PinnedDir,
    ) -> Result<usize, ArchiveError> {
        if self.open.len() >= MAX_LIVE_PINNED_DIRS
            && let Some(victim) = self
                .open
                .iter()
                .enumerate()
                .filter(|(_, dir)| !dir.rel.is_empty() && dir.rel != rel)
                .min_by_key(|(_, dir)| dir.stamp)
                .map(|(index, _)| index)
        {
            let evicted = self.open.swap_remove(victim);
            self.credit_cache(evicted.rel.len());
        }
        self.charge_cached_copy(rel.len())?;
        self.clock = self.clock.saturating_add(1);
        self.open.push(CachedDir {
            rel,
            dir,
            stamp: self.clock,
        });
        Ok(self.open.len() - 1)
    }

    pub(crate) fn create_temp(
        &mut self,
        parent: usize,
    ) -> Result<(TempFileGuard, File), ArchiveError> {
        #[cfg(unix)]
        {
            for _ in 0..32 {
                let mut entropy = [0u8; 16];
                getrandom::fill(&mut entropy).map_err(map_getrandom_error)?;
                let mut hex = String::with_capacity(32);
                for b in entropy {
                    use std::fmt::Write as _;
                    let _ = write!(hex, "{b:02x}");
                }
                let name = format!(".vael-archive-tmp-{hex}");
                let slot = self.reopen(&self.paths[parent].clone())?;
                match self.open[slot]
                    .dir
                    .create_exclusive(std::ffi::OsStr::new(&name), 0o600)
                {
                    Ok(file) => {
                        let slot = self.reopen(&self.paths[parent].clone())?;
                        let parent_fd = self.open[slot].dir.dup().map_err(map_io_error)?;
                        let c_name = std::ffi::CString::new(name).map_err(|_| {
                            map_io_error(io::Error::from(io::ErrorKind::InvalidInput))
                        })?;
                        return Ok((
                            TempFileGuard {
                                path: None,
                                parent: Some(parent_fd),
                                name: Some(c_name),
                            },
                            file,
                        ));
                    }
                    Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(err) => return Err(map_io_error(err)),
                }
            }
            Err(ArchiveError::Io {
                reason: "failed to allocate unique temporary archive path".to_owned(),
                source: None,
            })
        }
        #[cfg(not(unix))]
        {
            let parent_dir = self
                .dirs
                .get(parent)
                .cloned()
                .unwrap_or_else(|| self.root.clone());
            create_extract_temp(&parent_dir, &self.canon)
        }
    }

    pub(crate) fn publish(
        &mut self,
        guard: &mut TempFileGuard,
        parent: usize,
        file_name: &str,
        overwrite: bool,
    ) -> Result<(), ArchiveError> {
        #[cfg(unix)]
        {
            let slot = self.reopen(&self.paths[parent].clone())?;
            let name = std::ffi::OsStr::new(file_name);
            match self.open[slot].dir.lstat(name) {
                Ok(stat) if crate::archive_pin::is_lnk_mode(stat.st_mode) => {
                    return Err(ArchiveError::UnsafePath {
                        reason: "refusing to extract onto a symbolic link".to_owned(),
                    });
                }
                Ok(stat) if crate::archive_pin::is_dir_mode(stat.st_mode) => {
                    return Err(ArchiveError::AlreadyExists);
                }
                Ok(_) if !overwrite => return Err(ArchiveError::AlreadyExists),
                Ok(_) => {}
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(map_io_error(err)),
            }
            let tmp = guard
                .name
                .as_ref()
                .ok_or_else(|| ArchiveError::Io {
                    reason: "extraction temp file was already published".to_owned(),
                    source: None,
                })?
                .to_string_lossy();
            let tmp_name = std::ffi::OsStr::new(tmp.as_ref());
            let slot = self.reopen(&self.paths[parent].clone())?;
            if overwrite {
                self.open[slot]
                    .dir
                    .rename_within(tmp_name, name)
                    .map_err(map_io_error)?;
            } else {
                match self.open[slot].dir.link_within(tmp_name, name) {
                    Ok(()) => {
                        let _ = self.open[slot].dir.unlink(tmp_name);
                    }
                    Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                        return Err(ArchiveError::AlreadyExists);
                    }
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
            guard.disarm();
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let parent_dir = self
                .dirs
                .get(parent)
                .cloned()
                .unwrap_or_else(|| self.root.clone());
            publish_extract_temp(guard, &parent_dir, &self.canon, file_name, overwrite)
        }
    }

    pub(crate) fn apply_dir(
        &mut self,
        parent: usize,
        mode: Option<u32>,
        mtime: Option<u64>,
    ) -> Result<(), ArchiveError> {
        #[cfg(unix)]
        {
            let slot = self.reopen(&self.paths[parent].clone())?;
            if let Some(mode) = mode {
                let file = File::from(self.open[slot].dir.dup().map_err(map_io_error)?);
                crate::archive_pin::fchmod(&file, mode & 0o777).map_err(map_io_error)?;
                if let Some(mtime) = mtime {
                    let _ = unix_time(mtime)?;
                    crate::archive_pin::futimens_mtime(&file, mtime).map_err(map_io_error)?;
                }
                return Ok(());
            }
            if let Some(mtime) = mtime {
                let _ = unix_time(mtime)?;
                let slot = self.reopen(&self.paths[parent].clone())?;
                let file = File::from(self.open[slot].dir.dup().map_err(map_io_error)?);
                crate::archive_pin::futimens_mtime(&file, mtime).map_err(map_io_error)?;
            }
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let parent_dir = self
                .dirs
                .get(parent)
                .cloned()
                .unwrap_or_else(|| self.root.clone());
            apply_dir_metadata(&parent_dir, mode, mtime)
        }
    }
}
