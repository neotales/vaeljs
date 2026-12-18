//! Engine-neutral, hardened archive core for `vael:archive` (`tar`, `tar.gz`, `tar.zst`, `tar.xz`, `tar.bz2`, `zip`).
//!
//! Designed to be shared by both the V8 runtime (`vaeljs-core`) and the QuickJS
//! runtime (`vaeljs-lite-core`) with zero JavaScript engine, Tokio, Hyper, or
//! `tar` crate dependencies.
//!
//! # Security Guarantees
//!
//! * **No `unsafe` code** (`#![forbid(unsafe_code)]`) and pure-Rust TAR/ZIP parsing.
//! * **Path traversal & reserved-name rejection**: blocks `..`, absolute paths,
//!   backslashes, Windows drive prefixes, UNC paths, NUL/control bytes, and
//!   Windows reserved device names (`CON`, `NUL`, `COM1..9`, etc.).
//! * **Forbidden special entries**: rejects symlinks, hardlinks, FIFOs, sockets,
//!   device nodes, and ZIP Unix symlink external attributes (`0o120000`).
//! * **Pre-allocation bomb defense**: never allocates upfront from untrusted
//!   header sizes; streams in bounded 64 KiB chunks.
//! * **Compression bomb detection**: tracks compressed vs decompressed bytes
//!   across `tar.gz`, `tar.zst`, `tar.xz`, `tar.bz2`, and `zip` (`Deflate`)
//!   streams and aborts immediately with
//!   [`ArchiveErrorCode::ZipBombDetected`] above the 1 MiB floor. Concatenated
//!   XZ streams and multi-member BZ2 streams share the same budget.
//! * **XZ dictionary memory-bomb guard**: XZ decoding uses
//!   `lzma_rust2::XzReader::new_mem_limit` with a 72 MiB ceiling, checked
//!   against each block's declared LZMA2 dictionary before allocation, so a
//!   tiny file declaring a multi-GiB dictionary fails with
//!   [`ArchiveErrorCode::LimitExceeded`] instead of allocating gigabytes.
//!   Concatenated XZ streams are capped at 64 streams and BZ2 members at
//!   64 members, and a token-bucket zero-output watchdog (128 KiB burst
//!   for XZ, 2 MiB for BZ2) bounds compressed input consumed without
//!   decompressed output net of a `2 * n` credit per produced byte.
//! * **Symlink-safe disk extraction**: uses `O_NOFOLLOW` on Unix,
//!   `FILE_FLAG_OPEN_REPARSE_POINT` + `FILE_ATTRIBUTE_REPARSE_POINT` on Windows,
//!   per-component `symlink_metadata` + canonical containment checks, and
//!   `create_new(true)` when `overwrite == false`.
//!
//! # Example
//!
//! ```
//! use vaeljs_std::archive::{
//!     ArchiveFormat, ArchiveLimits, PackEntry, pack_bytes, unpack_bytes,
//! };
//!
//! let archive = pack_bytes(
//!     &[
//!         PackEntry::dir("pkg"),
//!         PackEntry::file("pkg/hello.txt", b"hello archive".to_vec()),
//!     ],
//!     ArchiveFormat::TarZst,
//!     None,
//! )?;
//!
//! let entries = unpack_bytes(&archive, None, &ArchiveLimits::default())?;
//! assert_eq!(entries.len(), 2);
//! assert_eq!(entries[1].path, "pkg/hello.txt");
//! assert_eq!(entries[1].data, b"hello archive");
//! # Ok::<(), vaeljs_std::archive::ArchiveError>(())
//! ```

mod error;
mod format;
mod limits;
mod ops;
mod path_guard;
mod tar;
mod zip_fmt;

pub use error::{ArchiveError, ArchiveErrorCode};
pub use format::{ArchiveFormat, detect_format_from_bytes, detect_format_from_path};
pub use limits::{
    ArchiveEntryInfo, ArchiveEntryKind, ArchiveLimits, COMPRESSION_RATIO_CHECK_FLOOR_BYTES,
    CreateOptions, CreateResult, CreateSource, DEFAULT_MAX_COMPRESSION_RATIO, DEFAULT_MAX_DEPTH,
    DEFAULT_MAX_ENTRIES, DEFAULT_MAX_FILE_BYTES, DEFAULT_MAX_PATH_LEN, DEFAULT_MAX_TOTAL_BYTES,
    ExtractOptions, ExtractResult, HARD_MAX_COMPRESSION_RATIO, HARD_MAX_DEPTH, HARD_MAX_ENTRIES,
    HARD_MAX_FILE_BYTES, HARD_MAX_PATH_LEN, HARD_MAX_TOTAL_BYTES, PackEntry, UnpackedEntry,
};
pub use ops::{
    create_file, extract_file, list_file, pack_bytes, pack_bytes_with_limits, read_entry_file,
    unpack_bytes,
};

/// The canonical `vael:archive` import specifier and module registry key.
pub const SPECIFIER: &str = "vael:archive";
