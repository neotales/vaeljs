//! Archive format enumeration, string parsing, and magic/extension detection.

use std::fmt;
use std::path::Path;

use crate::archive::error::ArchiveError;

/// Supported archive container and compression formats.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum ArchiveFormat {
    /// Uncompressed POSIX USTAR / PAX / GNU TAR archive (`.tar`).
    Tar,
    /// Gzip-compressed TAR archive (`.tar.gz`, `.tgz`).
    TarGz,
    /// Zstandard-compressed TAR archive (`.tar.zst`, `.tzst`).
    TarZst,
    /// XZ-compressed TAR archive (`.tar.xz`, `.txz`).
    TarXz,
    /// Bzip2-compressed TAR archive (`.tar.bz2`, `.tar.bz`, `.tbz2`, `.tbz`).
    TarBz2,
    /// PKZIP archive using Stored (`0`) or Deflate (`8`) compression (`.zip`).
    Zip,
}

impl ArchiveFormat {
    /// Parses a format string (`"tar"`, `"tar.gz"`, `"tgz"`, `"tar.zst"`, `"tzst"`,
    /// `"tar.xz"`, `"txz"`, `"tar.bz2"`, `"tar.bz"`, `"tbz2"`, `"tbz"`, `"zip"`).
    ///
    /// Matching is case-insensitive and trims surrounding ASCII whitespace.
    pub fn parse(raw: &str) -> Result<Self, ArchiveError> {
        let normalized = raw.trim().to_ascii_lowercase();
        match normalized.as_str() {
            "tar" => Ok(Self::Tar),
            "tar.gz" | "tgz" => Ok(Self::TarGz),
            "tar.zst" | "tzst" => Ok(Self::TarZst),
            "tar.xz" | "txz" => Ok(Self::TarXz),
            "tar.bz2" | "tar.bz" | "tbz2" | "tbz" => Ok(Self::TarBz2),
            "zip" => Ok(Self::Zip),
            _ => Err(ArchiveError::InvalidFormat {
                reason: format!("unsupported archive format `{raw}`"),
            }),
        }
    }

    /// Returns the canonical lowercase format identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tar => "tar",
            Self::TarGz => "tar.gz",
            Self::TarZst => "tar.zst",
            Self::TarXz => "tar.xz",
            Self::TarBz2 => "tar.bz2",
            Self::Zip => "zip",
        }
    }
}

impl fmt::Display for ArchiveFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Detects an [`ArchiveFormat`] from leading archive magic bytes.
///
/// Recognizes:
/// - Gzip (`1f 8b`) -> [`ArchiveFormat::TarGz`]
/// - Zstandard (`28 b5 2f fd`) -> [`ArchiveFormat::TarZst`]
/// - XZ (`fd 37 7a 58 5a 00`, i.e. `\xfd7zXZ\x00`) -> [`ArchiveFormat::TarXz`]
/// - Bzip2 (`BZh` followed by a block-size digit `1`..=`9`) -> [`ArchiveFormat::TarBz2`]
/// - ZIP (`50 4b 03 04` or `50 4b 05 06`) -> [`ArchiveFormat::Zip`]
/// - TAR (`ustar` at byte offset `257`) -> [`ArchiveFormat::Tar`]
#[must_use]
pub fn detect_format_from_bytes(bytes: &[u8]) -> Option<ArchiveFormat> {
    if bytes.starts_with(&[0x1f, 0x8b]) {
        return Some(ArchiveFormat::TarGz);
    }
    if bytes.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        return Some(ArchiveFormat::TarZst);
    }
    if bytes.starts_with(&[0xfd, 0x37, 0x7a, 0x58, 0x5a, 0x00]) {
        return Some(ArchiveFormat::TarXz);
    }
    if bytes.len() >= 4 && &bytes[0..3] == b"BZh" && (b'1'..=b'9').contains(&bytes[3]) {
        return Some(ArchiveFormat::TarBz2);
    }
    if bytes.starts_with(&[0x50, 0x4b, 0x03, 0x04]) || bytes.starts_with(&[0x50, 0x4b, 0x05, 0x06])
    {
        return Some(ArchiveFormat::Zip);
    }
    if bytes.len() >= 262 && &bytes[257..262] == b"ustar" {
        return Some(ArchiveFormat::Tar);
    }
    // ARCHIVE-16: an empty TAR is just zero blocks (no `ustar` magic); treat
    // an all-zero buffer of at least two blocks as TAR so
    // `unpackBytesSync(packBytesSync([], {format:"tar"}))` round-trips.
    if bytes.len() >= 1024 && bytes.iter().all(|&b| b == 0) {
        return Some(ArchiveFormat::Tar);
    }
    None
}

/// Detects an [`ArchiveFormat`] from a file path's compound or single extension.
///
/// Recognizes `.tar.gz`, `.tgz`, `.tar.zst`, `.tzst`, `.tar.xz`, `.txz`,
/// `.tar.bz2`, `.tar.bz`, `.tbz2`, `.tbz`, `.tar`, and `.zip` (case-insensitive).
#[must_use]
pub fn detect_format_from_path(path: &Path) -> Option<ArchiveFormat> {
    let file_name = path.file_name()?.to_str()?.to_ascii_lowercase();
    if file_name.ends_with(".tar.gz") || file_name.ends_with(".tgz") {
        Some(ArchiveFormat::TarGz)
    } else if file_name.ends_with(".tar.zst") || file_name.ends_with(".tzst") {
        Some(ArchiveFormat::TarZst)
    } else if file_name.ends_with(".tar.xz") || file_name.ends_with(".txz") {
        Some(ArchiveFormat::TarXz)
    } else if file_name.ends_with(".tar.bz2")
        || file_name.ends_with(".tar.bz")
        || file_name.ends_with(".tbz2")
        || file_name.ends_with(".tbz")
    {
        Some(ArchiveFormat::TarBz2)
    } else if file_name.ends_with(".tar") {
        Some(ArchiveFormat::Tar)
    } else if file_name.ends_with(".zip") {
        Some(ArchiveFormat::Zip)
    } else {
        None
    }
}
