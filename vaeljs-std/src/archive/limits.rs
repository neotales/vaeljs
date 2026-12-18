//! Resource bounds, policy limits, and option/result types for `vaeljs-std`.

use std::path::PathBuf;

use crate::archive::error::ArchiveError;
use crate::archive::format::ArchiveFormat;

/// Default maximum entry count per archive (`10_000`).
pub const DEFAULT_MAX_ENTRIES: usize = 10_000;
/// Hard ceiling for [`ArchiveLimits::max_entries`] (`100_000`).
pub const HARD_MAX_ENTRIES: usize = 100_000;

/// Default maximum uncompressed size of a single archive entry (`64 MiB`).
pub const DEFAULT_MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// Hard ceiling for [`ArchiveLimits::max_file_bytes`] (`1 GiB`).
pub const HARD_MAX_FILE_BYTES: u64 = 1024 * 1024 * 1024;

/// Default maximum total uncompressed bytes across an archive (`256 MiB`).
pub const DEFAULT_MAX_TOTAL_BYTES: u64 = 256 * 1024 * 1024;
/// Hard ceiling for [`ArchiveLimits::max_total_bytes`] (`4 GiB`).
pub const HARD_MAX_TOTAL_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Default maximum decompression ratio (`10_000`x) enforced above the 1 MiB
/// floor (ARCHIVE-14). Absolute `max_file_bytes`/`max_total_bytes` caps are
/// the primary bomb defence; this default must not reject this module's own
/// output for highly-compressible multi-MiB payloads.
pub const DEFAULT_MAX_COMPRESSION_RATIO: u32 = 10_000;
/// Hard ceiling for [`ArchiveLimits::max_compression_ratio`] (`10_000`x).
pub const HARD_MAX_COMPRESSION_RATIO: u32 = 10_000;

/// Minimum decompressed output (`1 MiB`) before compression-ratio bomb checks trigger.
pub const COMPRESSION_RATIO_CHECK_FLOOR_BYTES: u64 = 1024 * 1024;

/// Default maximum entry path length in bytes (`1024`).
pub const DEFAULT_MAX_PATH_LEN: usize = 1024;
/// Hard ceiling for [`ArchiveLimits::max_path_len`] (`4096`).
pub const HARD_MAX_PATH_LEN: usize = 4096;

/// Default maximum directory nesting depth (`64`).
pub const DEFAULT_MAX_DEPTH: usize = 64;
/// Hard ceiling for [`ArchiveLimits::max_depth`] (`128`).
pub const HARD_MAX_DEPTH: usize = 128;

/// Streaming chunk size (`64 KiB`) used for bounded reads and decompression.
pub(crate) const STREAM_CHUNK_BYTES: usize = 64 * 1024;

/// Security and resource bounds enforced during archive packing, listing, reading, and extraction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveLimits {
    /// Maximum number of entries permitted in a single archive (default `10_000`, max `100_000`).
    pub max_entries: usize,
    /// Maximum uncompressed bytes for any single entry (default `64 MiB`, max `1 GiB`).
    pub max_file_bytes: u64,
    /// Maximum total uncompressed bytes across all entries (default `256 MiB`, max `4 GiB`).
    pub max_total_bytes: u64,
    /// Maximum allowed `decompressed / compressed` ratio once output exceeds 1 MiB (default `10_000`, hard max `10_000`).
    pub max_compression_ratio: u32,
    /// Maximum normalized archive entry path length in bytes (default `1024`).
    pub max_path_len: usize,
    /// Maximum path segment depth (default `64`).
    pub max_depth: usize,
    /// Whether duplicate entry paths are permitted (default `false`).
    pub allow_duplicate_entries: bool,
}

impl Default for ArchiveLimits {
    fn default() -> Self {
        Self {
            max_entries: DEFAULT_MAX_ENTRIES,
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            max_total_bytes: DEFAULT_MAX_TOTAL_BYTES,
            max_compression_ratio: DEFAULT_MAX_COMPRESSION_RATIO,
            max_path_len: DEFAULT_MAX_PATH_LEN,
            max_depth: DEFAULT_MAX_DEPTH,
            allow_duplicate_entries: false,
        }
    }
}

impl ArchiveLimits {
    /// Validates that configured limits fall within hard safety bounds.
    pub fn validate(&self) -> Result<(), ArchiveError> {
        if self.max_entries == 0 || self.max_entries > HARD_MAX_ENTRIES {
            return Err(ArchiveError::LimitExceeded {
                reason: format!("max_entries must be in 1..={HARD_MAX_ENTRIES}"),
            });
        }
        if self.max_file_bytes > HARD_MAX_FILE_BYTES {
            return Err(ArchiveError::LimitExceeded {
                reason: format!("max_file_bytes exceeds hard limit of {HARD_MAX_FILE_BYTES} bytes"),
            });
        }
        if self.max_total_bytes > HARD_MAX_TOTAL_BYTES {
            return Err(ArchiveError::LimitExceeded {
                reason: format!(
                    "max_total_bytes exceeds hard limit of {HARD_MAX_TOTAL_BYTES} bytes"
                ),
            });
        }
        if self.max_compression_ratio == 0
            || self.max_compression_ratio > HARD_MAX_COMPRESSION_RATIO
        {
            return Err(ArchiveError::LimitExceeded {
                reason: format!(
                    "max_compression_ratio must be in 1..={HARD_MAX_COMPRESSION_RATIO}"
                ),
            });
        }
        if self.max_path_len == 0 || self.max_path_len > HARD_MAX_PATH_LEN {
            return Err(ArchiveError::LimitExceeded {
                reason: format!("max_path_len must be in 1..={HARD_MAX_PATH_LEN}"),
            });
        }
        if self.max_depth == 0 || self.max_depth > HARD_MAX_DEPTH {
            return Err(ArchiveError::LimitExceeded {
                reason: format!("max_depth must be in 1..={HARD_MAX_DEPTH}"),
            });
        }
        Ok(())
    }
}

/// Checks compression ratio once `decompressed` exceeds [`COMPRESSION_RATIO_CHECK_FLOOR_BYTES`].
pub(crate) fn check_compression_ratio(
    compressed: u64,
    decompressed: u64,
    max_ratio: u32,
) -> Result<(), ArchiveError> {
    if decompressed <= COMPRESSION_RATIO_CHECK_FLOOR_BYTES {
        return Ok(());
    }
    let denom = compressed.max(1);
    // ARCHIVE-14: ratio applies to output beyond the floor, so legitimately
    // produced archives of compressible data are not rejected wholesale.
    let excess = decompressed - COMPRESSION_RATIO_CHECK_FLOOR_BYTES;
    let max_allowed = denom.saturating_mul(u64::from(max_ratio));
    if excess > max_allowed {
        return Err(ArchiveError::ZipBombDetected {
            ratio: decompressed / denom,
            max_ratio,
        });
    }
    Ok(())
}

/// Options controlling [`crate::archive::extract_file`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExtractOptions {
    /// Explicit archive format override; auto-detected from bytes/path when `None`.
    pub format: Option<ArchiveFormat>,
    /// Resource and security bounds applied during extraction.
    pub limits: ArchiveLimits,
    /// Whether existing regular files at destination may be overwritten (default `false`).
    pub overwrite: bool,
    /// Number of leading path components to strip from extracted entry paths (default `0`).
    pub strip_components: usize,
}

/// Options controlling [`crate::archive::create_file`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CreateOptions {
    /// Explicit archive format override; inferred from `dest_path` extension when `None`.
    pub format: Option<ArchiveFormat>,
    /// Optional compression level (gzip/xz/zip `0..=9`, bzip2 `1..=9`, zstd `0..=22`).
    pub level: Option<i32>,
    /// Whether an existing file at `dest_path` may be atomically replaced (default `false`).
    pub overwrite: bool,
    /// Whether symlinks encountered during source traversal are followed (default `false`).
    pub follow_symlinks: bool,
    /// Resource and path bounds applied while walking source inputs.
    pub limits: ArchiveLimits,
}

/// Kind of entry stored in or read from an archive.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum ArchiveEntryKind {
    /// Regular file entry.
    File,
    /// Directory entry.
    Directory,
}

/// Input entry for [`crate::archive::pack_bytes`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackEntry {
    /// Archive-relative entry path (POSIX `/` separators).
    pub path: String,
    /// Entry kind (`File` or `Directory`).
    pub kind: ArchiveEntryKind,
    /// File contents (must be empty for directory entries).
    pub data: Vec<u8>,
    /// Optional Unix permission bits (masked to `0o777` on write).
    pub mode: Option<u32>,
    /// Optional modification time in Unix epoch seconds.
    pub mtime: Option<u64>,
}

impl PackEntry {
    /// Constructs a regular file [`PackEntry`] with default metadata.
    #[must_use]
    pub fn file(path: impl Into<String>, data: impl Into<Vec<u8>>) -> Self {
        Self {
            path: path.into(),
            kind: ArchiveEntryKind::File,
            data: data.into(),
            mode: None,
            mtime: None,
        }
    }

    /// Constructs a directory [`PackEntry`] with default metadata.
    #[must_use]
    pub fn dir(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            kind: ArchiveEntryKind::Directory,
            data: Vec::new(),
            mode: None,
            mtime: None,
        }
    }
}

/// Materialized entry returned by [`crate::archive::unpack_bytes`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnpackedEntry {
    /// Validated, normalized archive-relative path.
    pub path: String,
    /// Entry kind (`File` or `Directory`).
    pub kind: ArchiveEntryKind,
    /// Uncompressed payload bytes (empty for directories).
    pub data: Vec<u8>,
    /// Uncompressed entry size in bytes.
    pub size: u64,
    /// Unix mode bits reported by the archive header, if present.
    pub mode: Option<u32>,
    /// Modification time in Unix epoch seconds, if present.
    pub mtime: Option<u64>,
}

/// Metadata summary returned by [`crate::archive::list_file`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveEntryInfo {
    /// Validated, normalized archive-relative path.
    pub path: String,
    /// Entry kind (`File` or `Directory`).
    pub kind: ArchiveEntryKind,
    /// Uncompressed entry size in bytes.
    pub size: u64,
    /// Compressed entry size in bytes (available for ZIP entries).
    pub compressed_size: Option<u64>,
    /// Unix mode bits reported by the archive header, if present.
    pub mode: Option<u32>,
    /// Modification time in Unix epoch seconds, if present.
    pub mtime: Option<u64>,
}

/// Summary returned by [`crate::archive::extract_file`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractResult {
    /// Detected or explicitly selected archive format.
    pub format: ArchiveFormat,
    /// Total number of entries written/created after `strip_components`.
    pub entries_extracted: usize,
    /// Number of regular files written to disk.
    pub files_extracted: usize,
    /// Number of directories created or ensured on disk.
    pub dirs_created: usize,
    /// Total file payload bytes written to disk.
    pub bytes_written: u64,
}

/// Source file or directory input for [`crate::archive::create_file`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreateSource {
    /// Host filesystem path to a regular file or directory.
    pub source_path: PathBuf,
    /// Optional archive-relative prefix or target path; defaults to `source_path.file_name()`.
    pub archive_path: Option<String>,
}

impl CreateSource {
    /// Creates a [`CreateSource`] using `source_path`'s final filename as its archive path.
    #[must_use]
    pub fn new(source_path: impl Into<PathBuf>) -> Self {
        Self {
            source_path: source_path.into(),
            archive_path: None,
        }
    }

    /// Creates a [`CreateSource`] mapped to a specific `archive_path` inside the archive.
    #[must_use]
    pub fn with_archive_path(
        source_path: impl Into<PathBuf>,
        archive_path: impl Into<String>,
    ) -> Self {
        Self {
            source_path: source_path.into(),
            archive_path: Some(archive_path.into()),
        }
    }
}

/// Summary returned by [`crate::archive::create_file`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreateResult {
    /// Archive format written.
    pub format: ArchiveFormat,
    /// Total archive entries written (files + directories).
    pub entries_written: usize,
    /// Number of regular file entries written.
    pub files_written: usize,
    /// Number of directory entries written.
    pub dirs_created: usize,
    /// Total compressed/container bytes written to `dest_path`.
    pub bytes_written: u64,
}
