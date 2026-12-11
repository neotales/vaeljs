//! Archive entry path validation and symlink/reparse-safe filesystem extraction guards.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use crate::archive::error::{ArchiveError, map_getrandom_error, map_io_error};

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
        if seg.contains(':') {
            return Err(ArchiveError::UnsafePath {
                reason: "archive path segment contains ':' (drive prefix or alternate data stream)"
                    .to_owned(),
            });
        }
        if has_windows_drive_prefix(seg) {
            return Err(ArchiveError::UnsafePath {
                reason: "archive path segment contains a Windows drive prefix".to_owned(),
            });
        }
        if is_windows_reserved_name(seg) {
            return Err(ArchiveError::UnsafePath {
                reason: "archive path segment uses a reserved Windows device name".to_owned(),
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

pub(crate) fn has_windows_drive_prefix(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn is_windows_reserved_name(seg: &str) -> bool {
    let trimmed = seg.trim_end_matches([' ', '.']);
    let stem = trimmed.split('.').next().unwrap_or(trimmed);
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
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

/// Ensures `dest_dir` exists as a real non-symlink directory and returns its canonical path.
pub(crate) fn ensure_safe_dest_root(dest_dir: &Path) -> Result<PathBuf, ArchiveError> {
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

    fs::canonicalize(dest_dir).map_err(map_io_error)
}

/// Safely creates or traverses relative directory components inside `dest_dir`,
/// rejecting any pre-planted symlink/reparse point and verifying canonical containment.
pub(crate) fn ensure_safe_dir_chain(
    dest_dir: &Path,
    canon_dest: &Path,
    segments: &[&str],
) -> Result<PathBuf, ArchiveError> {
    let mut cur = dest_dir.to_path_buf();
    for seg in segments {
        cur.push(seg);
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
            Err(err) if err.kind() == io::ErrorKind::NotFound => match gated_create_dir(&cur) {
                Ok(()) => {}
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
            },
            Err(err) => return Err(map_io_error(err)),
        }

        let canon_cur = fs::canonicalize(&cur).map_err(map_io_error)?;
        if !canon_cur.starts_with(canon_dest) {
            return Err(ArchiveError::UnsafePath {
                reason: "extracted directory escapes destination root".to_owned(),
            });
        }
    }
    Ok(cur)
}

/// Safely opens an extraction target file with `O_NOFOLLOW` / `FILE_FLAG_OPEN_REPARSE_POINT`,
/// refusing symlinks, directories, and existing files when `overwrite == false`.
pub(crate) fn open_safe_extract_file(
    parent_dir: &Path,
    canon_dest: &Path,
    file_name: &str,
    overwrite: bool,
    mode: Option<u32>,
) -> Result<File, ArchiveError> {
    let canon_parent = fs::canonicalize(parent_dir).map_err(map_io_error)?;
    if !canon_parent.starts_with(canon_dest) {
        return Err(ArchiveError::UnsafePath {
            reason: "extracted file parent escapes destination root".to_owned(),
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

    let mut opts = OpenOptions::new();
    if overwrite {
        // Do NOT pass `.truncate(true)` here: defer truncation until after
        // verifying the opened handle is a non-symlink regular file inside `canon_dest`.
        opts.write(true).create(true);
    } else {
        opts.write(true).create_new(true);
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        // Strip setuid/setgid/sticky bits and keep owner read/write bits.
        let safe_mode = (mode.unwrap_or(0o644) & 0o777) | 0o600;
        opts.mode(safe_mode);
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(not(unix))]
    let _ = mode;

    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const GENERIC_WRITE: u32 = 0x4000_0000;
        const FILE_READ_ATTRIBUTES: u32 = 0x0080;
        // `file.metadata()` calls `GetFileInformationByHandle`, which requires
        // `FILE_READ_ATTRIBUTES` alongside `GENERIC_WRITE`.
        opts.access_mode(GENERIC_WRITE | FILE_READ_ATTRIBUTES);
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }

    let file = gated_open(&opts, &target).map_err(|err| {
        #[cfg(unix)]
        if err.raw_os_error() == Some(libc::ELOOP) {
            return ArchiveError::UnsafePath {
                reason: "O_NOFOLLOW refused symbolic link at extraction target".to_owned(),
            };
        }
        if fs::symlink_metadata(&target).is_ok_and(|meta| is_symlink_or_reparse(&meta)) {
            return ArchiveError::UnsafePath {
                reason: "refusing to extract onto a symbolic link".to_owned(),
            };
        }
        map_io_error(err)
    })?;

    let post_canon_parent = fs::canonicalize(parent_dir).map_err(map_io_error)?;
    if !post_canon_parent.starts_with(canon_dest) {
        return Err(ArchiveError::UnsafePath {
            reason: "extracted file parent escaped destination root".to_owned(),
        });
    }

    let post_meta = file.metadata().map_err(map_io_error)?;
    if is_symlink_or_reparse(&post_meta) || !post_meta.is_file() {
        return Err(ArchiveError::UnsafePath {
            reason: "extraction target is not a regular file".to_owned(),
        });
    }

    if overwrite {
        file.set_len(0).map_err(map_io_error)?;
    }

    Ok(file)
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
    if !follow_symlinks {
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.custom_flags(libc::O_NOFOLLOW);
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
}

impl TempFileGuard {
    pub(crate) fn path(&self) -> &Path {
        self.path
            .as_deref()
            .expect("TempFileGuard path accessed after disarm")
    }

    pub(crate) fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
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
