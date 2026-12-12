//! Bounded `.tgz` verification, zero-disk-unpack POSIX/ustar/PAX tar reader,
//! and canonical `.tree` manifest publication into [`CasStore`].
//!
//! Security invariants:
//! - Verifies `sha512-...` SRI integrity BEFORE opening the gzip/tar stream.
//! - Rejects missing `integrity`, weak algorithms (`sha1`, `md5`), and mismatches.
//! - Streams through [`flate2::read::GzDecoder`] with a strict uncompressed byte
//!   ceiling (stopping gzip bombs immediately).
//! - Parses tar headers strictly in memory with zero disk unpack (`ustar`,
//!   `PAX` `x`/`g`, and GNU `L` longnames), rejecting symlinks, hardlinks,
//!   devices, FIFOs, sparse entries, traversal (`..`), backslashes, absolute
//!   paths, and non-uniform top-level directories.
//! - Deduplicates duplicate normalized paths only when both entries are
//!   regular files with byte-identical content (for example GNU tar's
//!   `package/./dist/index.js` and `package/dist/index.js`). Differing bytes,
//!   duplicate directories, duplicate native binaries, and file/directory
//!   collisions fail closed with [`TarballError::DuplicatePath`]. Entry-count,
//!   aggregate-byte, and per-file caps are charged per archive entry, so a
//!   deduplicated copy still counts against them.
//! - Skips nested `node_modules/` members without storing them in CAS or the
//!   package file map, and before the per-file size cap. They stay
//!   unresolvable. Entry count and aggregate uncompressed bytes still apply.
//!   `..`, symlinks, absolute paths, and tar bombs are still rejected.
//! - Excludes native binaries (`.node`, `.dll`, `.so`, `.dylib`, versioned
//!   `.so.N`) from CAS before the per-file size cap and records them in
//!   `skipped_native`. Aggregate uncompressed and entry-count limits still apply.
//! - Collapses a single `.` path segment (`package/./dist/index.js`).

use std::collections::BTreeMap;
use std::collections::btree_map::Entry as BTreeEntry;
use std::io::Read;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha512};

use crate::cas::{
    CasError, CasStore, atomic_write_file, hex_lower, read_bounded_regular_file,
    read_verified_file, sha256_hex, sync_parent_dir,
};
use crate::package_json::{MAX_PACKAGE_JSON_BYTES, PackageJson, PackageJsonError};

const DEFAULT_MAX_COMPRESSED_BYTES: usize = 32 * 1024 * 1024;
const DEFAULT_MAX_UNCOMPRESSED_BYTES: usize = 64 * 1024 * 1024;
const DEFAULT_MAX_TARBALL_FILES: usize = 8_192;
const DEFAULT_MAX_FILE_BYTES: usize = 16 * 1024 * 1024;
const DEFAULT_MAX_PATH_BYTES: usize = 512;
const DEFAULT_MAX_PACKUMENT_BYTES: usize = 16 * 1024 * 1024;
const DEFAULT_MAX_GRAPH_PACKAGES: usize = 2_048;
const MAX_PAX_HEADER_BYTES: usize = 64 * 1024;

/// Resource and security bounds applied during npm packument, tarball, and graph processing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NpmLimits {
    /// Maximum compressed `.tgz` size in bytes (default 32 MiB).
    pub max_tarball_compressed_bytes: usize,
    /// Maximum decompressed tar stream size in bytes (default 64 MiB).
    pub max_tarball_uncompressed_bytes: usize,
    /// Maximum total entries in one tarball (default 8,192).
    pub max_tarball_files: usize,
    /// Maximum individual file size in bytes (default 16 MiB).
    pub max_file_bytes: usize,
    /// Maximum tar entry path length in bytes (default 512).
    pub max_path_bytes: usize,
    /// Maximum `package.json` size in bytes (default 1 MiB).
    pub max_package_json_bytes: usize,
    /// Maximum packument JSON size in bytes (default 16 MiB).
    pub max_packument_bytes: usize,
    /// Maximum resolved package instances in one graph (default 2,048).
    ///
    /// Also derives the cumulative graph-resolution work budget
    /// (`16 * max_graph_packages` steps, defaulting to 32,768), which bounds
    /// registry queries, manifest preparation, dependency edges, memoization
    /// comparisons, root deferrals, topological ordering, and peer-context
    /// propagation before
    /// [`ResolverError::WorkBudgetExceeded`](crate::ResolverError::WorkBudgetExceeded)
    /// is returned.
    pub max_graph_packages: usize,
}

impl Default for NpmLimits {
    fn default() -> Self {
        Self {
            max_tarball_compressed_bytes: DEFAULT_MAX_COMPRESSED_BYTES,
            max_tarball_uncompressed_bytes: DEFAULT_MAX_UNCOMPRESSED_BYTES,
            max_tarball_files: DEFAULT_MAX_TARBALL_FILES,
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            max_path_bytes: DEFAULT_MAX_PATH_BYTES,
            max_package_json_bytes: MAX_PACKAGE_JSON_BYTES,
            max_packument_bytes: DEFAULT_MAX_PACKUMENT_BYTES,
            max_graph_packages: DEFAULT_MAX_GRAPH_PACKAGES,
        }
    }
}

/// Failure returned during tarball SRI verification, decompression, or tar parsing.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TarballError {
    /// Tarball `dist.integrity` was absent or empty.
    #[error("npm tarball missing required sha512 SRI integrity digest")]
    MissingIntegrity,

    /// Tarball only provided a weak or unsupported SRI algorithm (such as `sha1`).
    #[error("unsupported or weak tarball integrity `{algorithm}` (sha512 required)")]
    WeakIntegrity { algorithm: String },

    /// Tarball SRI format or base64 payload was malformed.
    #[error("malformed tarball SRI integrity `{integrity}`")]
    MalformedIntegrity { integrity: String },

    /// Tarball SHA-512 digest did not match the declared SRI digest.
    #[error("tarball SRI mismatch: expected {expected}, got {actual}")]
    IntegrityMismatch { expected: String, actual: String },

    /// Compressed tarball exceeded [`NpmLimits::max_tarball_compressed_bytes`].
    #[error("tarball compressed size {size} bytes exceeds {limit}-byte limit")]
    CompressedLimitExceeded { size: usize, limit: usize },

    /// Decompressed stream exceeded [`NpmLimits::max_tarball_uncompressed_bytes`].
    #[error("tarball uncompressed stream exceeds {limit}-byte limit")]
    UncompressedLimitExceeded { limit: usize },

    /// Individual entry size exceeded [`NpmLimits::max_file_bytes`].
    #[error("tarball file `{path}` size {size} bytes exceeds {limit}-byte limit")]
    FileLimitExceeded {
        path: String,
        size: usize,
        limit: usize,
    },

    /// Entry count exceeded [`NpmLimits::max_tarball_files`].
    #[error("tarball entry count exceeds {limit}-entry limit")]
    EntryCountLimitExceeded { limit: usize },

    /// Tar header, checksum, or gzip stream was malformed or truncated.
    #[error("malformed tar archive: {reason}")]
    MalformedTar { reason: String },

    /// Entry path failed traversal, encoding, or character checks.
    #[error("unsafe tarball path `{path}`: {reason}")]
    UnsafeEntryPath { path: String, reason: String },

    /// Entry had a disallowed tar type (symlink, hardlink, device, FIFO, etc.).
    #[error("disallowed tar entry type `{typeflag}` at `{path}`")]
    UnsupportedEntryType { path: String, typeflag: char },

    /// Two entries resolved to the same normalized package-relative path with
    /// differing bytes, or a non-file path collision (directory, native
    /// binary, or a file/directory mix).
    #[error("duplicate path `{path}` in tarball")]
    DuplicatePath { path: String },

    /// Archive entries did not share a single uniform top-level directory.
    #[error("tarball top-level directory mismatch: expected `{expected}`, got `{actual}`")]
    InconsistentTopDirectory { expected: String, actual: String },

    /// Tarball contained no root `package.json`.
    #[error("tarball does not contain a root package.json")]
    MissingPackageJson,

    /// A GitHub archive contained a native binary. npm ingestion skips these;
    /// GitHub extraction rejects them.
    #[error("GitHub archive contains native binary `{path}`")]
    NativeBinary { path: String },

    /// Root `package.json` failed bounded parsing.
    #[error("invalid root package.json in tarball: {0}")]
    PackageJson(#[from] PackageJsonError),

    /// CAS or `.tree` persistence failed.
    #[error("CAS error during tarball ingestion: {0}")]
    Cas(#[from] CasError),
}

/// One file entry recorded inside a canonical `.tree` manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeFileEntry {
    /// Lowercase hex SHA-256 of the verified file bytes in `cas/sha256/`.
    pub sha256: String,
    /// Exact byte length of the file.
    pub size: u64,
}

/// Canonical package tree manifest stored at `npm/<origin>/trees/sha512-<hex>.tree`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageTree {
    /// Format version (`1`).
    pub version: u32,
    /// Verified tarball `sha512-...` SRI string.
    pub integrity: String,
    /// Sorted map of normalized package-relative path -> CAS blob digest/size.
    pub files: BTreeMap<String, TreeFileEntry>,
    /// Native binaries excluded from CAS during ingestion.
    pub skipped_native: Vec<String>,
    /// Whether `binding.gyp` exists at package root.
    pub has_binding_gyp: bool,
    /// Lowercase hex SHA-256 of the canonical `.tree` JSON bytes.
    #[serde(skip)]
    pub tree_sha256: String,
}

impl PackageTree {
    /// Looks up a regular file in the tree by normalized package-relative path.
    pub fn get_file(&self, rel_path: &str) -> Option<&TreeFileEntry> {
        self.files.get(rel_path)
    }

    /// Returns `true` if `rel_path` was excluded as a native binary.
    pub fn is_skipped_native(&self, rel_path: &str) -> bool {
        self.skipped_native.iter().any(|p| p == rel_path)
    }

    /// Reads and verifies a cached `.tree` file for `(registry_origin, integrity)`
    /// against `expected_tree_sha256` (when pinned by `vael.lock`), or returns
    /// `Ok(None)` if not present on disk.
    pub fn load_verified(
        cache_root: &Path,
        registry_origin: &str,
        integrity: &str,
        expected_tree_sha256: Option<&str>,
    ) -> Result<Option<Self>, TarballError> {
        let expected_sha512 = parse_sha512_sri(integrity)?;
        let sha512_hex = hex_lower(&expected_sha512);
        let path = tree_path(cache_root, registry_origin, &sha512_hex);
        if matches!(
            std::fs::symlink_metadata(&path),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound
        ) {
            return Ok(None);
        }
        let bytes = match expected_tree_sha256 {
            Some(tree_hash) => read_verified_file(&path, tree_hash, None, 16 * 1024 * 1024)?,
            None => read_bounded_regular_file(&path, None, 16 * 1024 * 1024)?,
        };
        let tree_sha256 = sha256_hex(&bytes);
        let mut tree: Self =
            serde_json::from_slice(&bytes).map_err(|err| TarballError::MalformedTar {
                reason: format!("corrupt .tree manifest: {err}"),
            })?;
        if tree.version != 1 {
            return Err(TarballError::MalformedTar {
                reason: format!("unsupported .tree version {}", tree.version),
            });
        }
        let tree_sri = parse_sha512_sri(&tree.integrity)?;
        if tree_sri != expected_sha512 {
            return Err(TarballError::IntegrityMismatch {
                expected: integrity.to_owned(),
                actual: tree.integrity.clone(),
            });
        }
        tree.tree_sha256 = tree_sha256;
        Ok(Some(tree))
    }
}

/// Extracts a gzip-compressed tar in memory, stripping one top-level directory.
///
/// This does not check an npm SRI digest. Callers that have a `sha512` integrity
/// must use [`TarballIngestor`] instead. The bounds and rejection list match
/// that ingestor: symlinks, hardlinks, `..`, absolute paths, non-file duplicate
/// paths, and native binaries (`.node`, `.dll`, `.so`, `.dylib`, `.exe`, and
/// versioned `.so.N`) fail the extraction, while byte-identical duplicate
/// regular files are collapsed into one entry. Nested `node_modules/` members
/// are omitted and never returned. `.wasm` is an import-attribute asset, not a skipped native
/// binary. [`TarballIngestor`] still omits native binaries instead of failing,
/// so npm archives keep their existing exclusion behavior.
pub(crate) fn extract_archive_files(
    compressed: &[u8],
    limits: &NpmLimits,
) -> Result<BTreeMap<String, Vec<u8>>, TarballError> {
    if compressed.len() > limits.max_tarball_compressed_bytes {
        return Err(TarballError::CompressedLimitExceeded {
            size: compressed.len(),
            limit: limits.max_tarball_compressed_bytes,
        });
    }
    let gz = GzDecoder::new(compressed);
    let mut reader = BoundedReader::new(gz, limits.max_tarball_uncompressed_bytes);
    let parsed = read_tar_entries(&mut reader, limits)?;
    if let Some(path) = parsed.skipped_native.into_iter().next() {
        return Err(TarballError::NativeBinary { path });
    }
    let mut files = BTreeMap::new();
    for (rel_path, bytes) in parsed.files {
        if is_native_binary_path(&rel_path) {
            return Err(TarballError::NativeBinary { path: rel_path });
        }
        files.insert(rel_path, bytes);
    }
    Ok(files)
}

/// Verified tarball ingestor writing extracted regular files into [`CasStore`]
/// and publishing `.tgz` + `.tree` manifests atomically.
#[derive(Clone, Debug)]
pub struct TarballIngestor {
    cas: CasStore,
    limits: NpmLimits,
}

impl TarballIngestor {
    /// Creates an ingestor backed by `cas` and bounded by `limits`.
    pub fn new(cas: CasStore, limits: NpmLimits) -> Self {
        Self {
            cas: cas.with_max_file_bytes(limits.max_file_bytes),
            limits,
        }
    }

    /// Returns a reference to the underlying [`CasStore`].
    pub fn cas(&self) -> &CasStore {
        &self.cas
    }

    /// Re-derive a fresh resolution's unpinned tree from its SRI-bound
    /// archive. Ingest compares the derived tree to any existing cache row.
    pub(crate) fn reingest_cached(
        &self,
        origin: &str,
        integrity: &str,
    ) -> Result<PackageTree, TarballError> {
        let archive = read_cached_archive(
            &self.cas,
            origin,
            integrity,
            self.limits.max_tarball_compressed_bytes,
        )?;
        self.ingest(origin, integrity, &archive)
    }

    /// Verifies `tgz_bytes` against `integrity` (`sha512-...`), streams and
    /// validates tar entries in memory, stores regular non-native files in
    /// [`CasStore`], and atomically writes `.tgz` and `.tree`.
    pub fn ingest(
        &self,
        registry_origin: &str,
        integrity: &str,
        tgz_bytes: &[u8],
    ) -> Result<PackageTree, TarballError> {
        if tgz_bytes.len() > self.limits.max_tarball_compressed_bytes {
            return Err(TarballError::CompressedLimitExceeded {
                size: tgz_bytes.len(),
                limit: self.limits.max_tarball_compressed_bytes,
            });
        }

        let expected_sha512 = parse_sha512_sri(integrity)?;
        let actual_sha512 = Sha512::digest(tgz_bytes);
        if actual_sha512.as_slice() != expected_sha512 {
            let expected_b64 = BASE64_STANDARD.encode(expected_sha512);
            let actual_b64 = BASE64_STANDARD.encode(actual_sha512);
            return Err(TarballError::IntegrityMismatch {
                expected: format!("sha512-{expected_b64}"),
                actual: format!("sha512-{actual_b64}"),
            });
        }
        let sha512_hex = hex_lower(&actual_sha512);
        let canonical_sri = format!("sha512-{}", BASE64_STANDARD.encode(actual_sha512));

        self.cas.ensure_layout()?;

        let gz = GzDecoder::new(tgz_bytes);
        let mut reader = BoundedReader::new(gz, self.limits.max_tarball_uncompressed_bytes);
        let parsed = read_tar_entries(&mut reader, &self.limits)?;

        let mut files = BTreeMap::new();
        let mut skipped_native = parsed.skipped_native;
        let mut has_package_json = false;
        let mut has_binding_gyp = false;

        for (rel_path, bytes) in parsed.files {
            if rel_path == "package.json" {
                // Validate root package.json immediately during ingestion.
                let _ = PackageJson::parse_bytes(&bytes)?;
                has_package_json = true;
            }
            if rel_path == "binding.gyp" {
                has_binding_gyp = true;
            }
            if is_native_binary_path(&rel_path) {
                skipped_native.push(rel_path);
                continue;
            }
            // Member blobs are content-addressed. Skip per-file fsync; the
            // `.tree` commit below is the durability point.
            let digest = self.cas.write_verified_deferred(&bytes)?;
            files.insert(
                rel_path,
                TreeFileEntry {
                    sha256: digest.sha256,
                    size: digest.size,
                },
            );
        }

        if !has_package_json {
            return Err(TarballError::MissingPackageJson);
        }
        skipped_native.sort();

        let mut tree = PackageTree {
            version: 1,
            integrity: canonical_sri,
            files,
            skipped_native,
            has_binding_gyp,
            tree_sha256: String::new(),
        };

        let tree_bytes =
            serde_json::to_vec_pretty(&tree).map_err(|err| TarballError::MalformedTar {
                reason: format!("failed to serialize .tree manifest: {err}"),
            })?;
        tree.tree_sha256 = sha256_hex(&tree_bytes);

        // Publish .tgz first, then .tree ONLY after every referenced CAS blob exists.
        // Verify pre-existing artifacts rather than trusting `.exists()` so tampered
        // cache artifacts fail closed.
        let tgz_target = archive_path(self.cas.cache_root(), registry_origin, &sha512_hex);
        if tgz_target.exists() {
            let expected_tgz_sha256 = sha256_hex(tgz_bytes);
            let _ = read_verified_file(
                &tgz_target,
                &expected_tgz_sha256,
                Some(tgz_bytes.len() as u64),
                self.limits.max_tarball_compressed_bytes,
            )?;
        } else {
            atomic_write_file(&self.cas.tmp_dir(), &tgz_target, tgz_bytes, 0o444, true)?;
        }
        let tree_target = tree_path(self.cas.cache_root(), registry_origin, &sha512_hex);
        if tree_target.exists() {
            let _ = read_verified_file(
                &tree_target,
                &tree.tree_sha256,
                Some(tree_bytes.len() as u64),
                16 * 1024 * 1024,
            )?;
        } else {
            // `.tree` bytes are fsynced inside `atomic_write_file` before the
            // rename. Parent-directory sync is best-effort and must not fail
            // the ingest after that rename has published the manifest.
            atomic_write_file(&self.cas.tmp_dir(), &tree_target, &tree_bytes, 0o444, true)?;
            sync_parent_dir(&tree_target)?;
        }

        Ok(tree)
    }
}

fn archive_path(cache_root: &Path, registry_origin: &str, sha512_hex: &str) -> PathBuf {
    CasStore::new(cache_root)
        .npm_origin_dir(registry_origin)
        .join("archives")
        .join(format!("sha512-{sha512_hex}.tgz"))
}

/// Recheck the cached compressed archive against its canonical SHA-512 SRI.
pub(crate) fn verify_cached_archive(
    cas: &CasStore,
    origin: &str,
    integrity: &str,
) -> Result<(), TarballError> {
    let bytes = read_cached_archive(
        cas,
        origin,
        integrity,
        NpmLimits::default().max_tarball_compressed_bytes,
    )?;
    let actual = format!("sha512-{}", BASE64_STANDARD.encode(Sha512::digest(&bytes)));
    if actual != integrity {
        return Err(TarballError::IntegrityMismatch {
            expected: integrity.to_owned(),
            actual,
        });
    }
    Ok(())
}

fn read_cached_archive(
    cas: &CasStore,
    origin: &str,
    integrity: &str,
    limit: usize,
) -> Result<Vec<u8>, TarballError> {
    let expected = parse_sha512_sri(integrity)?;
    let path = archive_path(cas.cache_root(), origin, &hex_lower(&expected));
    Ok(read_bounded_regular_file(&path, None, limit)?)
}

fn tree_path(cache_root: &Path, registry_origin: &str, sha512_hex: &str) -> PathBuf {
    CasStore::new(cache_root)
        .npm_origin_dir(registry_origin)
        .join("trees")
        .join(format!("sha512-{sha512_hex}.tree"))
}

/// Parses an SRI string, requiring a valid `sha512-<base64>` digest and
/// rejecting missing or weak (`sha1`, `md5`) digests.
pub fn parse_sha512_sri(integrity: &str) -> Result<[u8; 64], TarballError> {
    let trimmed = integrity.trim();
    if trimmed.is_empty() {
        return Err(TarballError::MissingIntegrity);
    }

    let mut weak_seen: Option<String> = None;
    for token in trimmed.split_whitespace() {
        let Some((algo, b64)) = token.split_once('-') else {
            return Err(TarballError::MalformedIntegrity {
                integrity: integrity.to_owned(),
            });
        };
        if algo == "sha512" {
            let decoded =
                BASE64_STANDARD
                    .decode(b64)
                    .map_err(|_| TarballError::MalformedIntegrity {
                        integrity: integrity.to_owned(),
                    })?;
            let arr: [u8; 64] =
                decoded
                    .try_into()
                    .map_err(|_| TarballError::MalformedIntegrity {
                        integrity: integrity.to_owned(),
                    })?;
            return Ok(arr);
        }
        weak_seen.get_or_insert_with(|| algo.to_owned());
    }

    Err(TarballError::WeakIntegrity {
        algorithm: weak_seen.unwrap_or_else(|| "unknown".to_owned()),
    })
}

fn is_native_binary_path(rel_path: &str) -> bool {
    let lower = rel_path.to_ascii_lowercase();
    let file_name = lower.rsplit('/').next().unwrap_or(&lower);
    if file_name.ends_with(".node")
        || file_name.ends_with(".dll")
        || file_name.ends_with(".so")
        || file_name.ends_with(".dylib")
        || file_name.ends_with(".exe")
    {
        return true;
    }
    if let Some((_, suffix)) = file_name.split_once(".so.")
        && suffix.bytes().next().is_some_and(|b| b.is_ascii_digit())
        && suffix.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    {
        return true;
    }
    false
}

struct BoundedReader<R> {
    inner: R,
    read_total: usize,
    limit: usize,
}

impl<R> BoundedReader<R> {
    fn new(inner: R, limit: usize) -> Self {
        Self {
            inner,
            read_total: 0,
            limit,
        }
    }

    fn remaining(&self) -> usize {
        self.limit.saturating_sub(self.read_total)
    }
}

impl<R: Read> BoundedReader<R> {
    fn read_exact_bounded(&mut self, buf: &mut [u8]) -> Result<bool, TarballError> {
        let mut filled = 0;
        while filled < buf.len() {
            let n =
                self.inner
                    .read(&mut buf[filled..])
                    .map_err(|err| TarballError::MalformedTar {
                        reason: format!("gzip/tar read error: {err}"),
                    })?;
            if n == 0 {
                if filled == 0 {
                    return Ok(false);
                }
                return Err(TarballError::MalformedTar {
                    reason: "unexpected EOF inside tar block".to_owned(),
                });
            }
            self.read_total = self.read_total.saturating_add(n);
            if self.read_total > self.limit {
                return Err(TarballError::UncompressedLimitExceeded { limit: self.limit });
            }
            filled += n;
        }
        Ok(true)
    }

    fn skip_exact_bounded(&mut self, mut remaining: usize) -> Result<(), TarballError> {
        let mut scratch = [0u8; 512];
        while remaining > 0 {
            let chunk = remaining.min(scratch.len());
            if !self.read_exact_bounded(&mut scratch[..chunk])? {
                return Err(TarballError::MalformedTar {
                    reason: "unexpected EOF inside tar padding".to_owned(),
                });
            }
            remaining -= chunk;
        }
        Ok(())
    }
}

struct ParsedTar {
    files: Vec<(String, Vec<u8>)>,
    skipped_native: Vec<String>,
}

/// First archive entry observed at a normalized package-relative path.
///
/// Only regular files may be deduplicated (and only when their bytes match).
/// Directories and skipped native binaries are tracked so any collision with
/// them fails closed instead of letting a later entry shadow the first.
enum SeenEntry {
    /// Regular file stored in `ParsedTar::files` at this index.
    File { index: usize, mode: u64 },
    /// Directory entry (never stored in the tree).
    Directory,
    /// Native binary omitted from CAS and recorded in `skipped_native`.
    SkippedNative,
}

/// Strict bounded POSIX/ustar/PAX tar reader operating purely in memory.
fn read_tar_entries<R: Read>(
    reader: &mut BoundedReader<R>,
    limits: &NpmLimits,
) -> Result<ParsedTar, TarballError> {
    let mut header = [0u8; 512];
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut skipped_native = Vec::new();
    let mut seen: BTreeMap<String, SeenEntry> = BTreeMap::new();
    let mut top_dir: Option<String> = None;
    let mut entry_count = 0usize;

    let mut next_pax_path: Option<String> = None;
    let mut next_pax_size: Option<u64> = None;
    let mut next_gnu_longname: Option<String> = None;

    loop {
        if !reader.read_exact_bounded(&mut header)? {
            if next_pax_path.is_some() || next_pax_size.is_some() || next_gnu_longname.is_some() {
                return Err(TarballError::MalformedTar {
                    reason: "dangling extended tar header at EOF".to_owned(),
                });
            }
            break;
        }
        if header.iter().all(|&b| b == 0) {
            if next_pax_path.is_some() || next_pax_size.is_some() || next_gnu_longname.is_some() {
                return Err(TarballError::MalformedTar {
                    reason: "dangling extended tar header before EOF marker".to_owned(),
                });
            }
            // Standard tar ends with two 512-byte zero blocks; consume optional second zero block.
            if reader.read_exact_bounded(&mut header)? && !header.iter().all(|&b| b == 0) {
                return Err(TarballError::MalformedTar {
                    reason: "unexpected non-zero block after tar EOF marker".to_owned(),
                });
            }
            break;
        }

        verify_tar_checksum(&header)?;
        let header_size = parse_tar_size(&header[124..136])?;
        let header_mode =
            parse_octal(&header[100..108]).ok_or_else(|| TarballError::MalformedTar {
                reason: "invalid tar mode field".to_owned(),
            })?;
        let typeflag = header[156];

        match typeflag {
            b'x' => {
                let data = read_meta_payload(reader, header_size, MAX_PAX_HEADER_BYTES)?;
                let (p, s) = parse_pax_records(&data)?;
                if p.is_some() {
                    next_pax_path = p;
                }
                if s.is_some() {
                    next_pax_size = s;
                }
                continue;
            }
            b'g' => {
                let _ = read_meta_payload(reader, header_size, MAX_PAX_HEADER_BYTES)?;
                continue;
            }
            b'L' => {
                let data = read_meta_payload(reader, header_size, limits.max_path_bytes + 1)?;
                let trimmed = data.split(|&b| b == 0).next().unwrap_or(&[]);
                let name =
                    std::str::from_utf8(trimmed).map_err(|_| TarballError::MalformedTar {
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
                    next_gnu_longname.take(),
                );
                let raw_name =
                    parse_ustar_path(&header).unwrap_or_else(|_| "<invalid-utf8-path>".to_owned());
                return Err(TarballError::UnsupportedEntryType {
                    path: raw_name,
                    typeflag: other as char,
                });
            }
        }

        entry_count += 1;
        if entry_count > limits.max_tarball_files {
            return Err(TarballError::EntryCountLimitExceeded {
                limit: limits.max_tarball_files,
            });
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
            return Err(TarballError::MalformedTar {
                reason: format!("directory entry `{raw_path}` has non-zero size"),
            });
        }

        let rel_opt =
            normalize_tar_entry_path(&raw_path, is_dir, limits.max_path_bytes, &mut top_dir)?;

        let size_usize = match usize::try_from(size) {
            Ok(size) => size,
            Err(_) => {
                return Err(TarballError::UncompressedLimitExceeded {
                    limit: limits.max_tarball_uncompressed_bytes,
                });
            }
        };
        // Native binaries and nested `node_modules/` members are never stored.
        // Skip them before the per-file cap so a vendored `node_modules/**/*.node`
        // over 16 MiB does not fail the package it was meant to ignore. Entry
        // count was already charged. Aggregate uncompressed bytes still count.
        // `Ok(None)` from the normalizer is a nested `node_modules` member;
        // regular files and directories both carry a normalized path.
        let skip_node_modules = rel_opt.is_none() && !is_dir;
        let native = !is_dir && rel_opt.as_deref().is_some_and(is_native_binary_path);
        if !native && !skip_node_modules && size_usize > limits.max_file_bytes {
            return Err(TarballError::FileLimitExceeded {
                path: raw_path,
                size: size_usize,
                limit: limits.max_file_bytes,
            });
        }
        if size_usize > reader.remaining() {
            return Err(TarballError::UncompressedLimitExceeded {
                limit: limits.max_tarball_uncompressed_bytes,
            });
        }

        let pad = (512 - (size_usize % 512)) % 512;

        if is_dir {
            // Directory entries were rejected above unless size is zero, so
            // nothing remains to read. Track the normalized path so a later
            // file at the same path fails closed rather than shadowing it.
            if let Some(dir_path) = rel_opt
                && seen
                    .insert(dir_path.clone(), SeenEntry::Directory)
                    .is_some()
            {
                return Err(TarballError::DuplicatePath { path: dir_path });
            }
            continue;
        }

        if native || skip_node_modules {
            if size_usize > 0 {
                reader.skip_exact_bounded(size_usize)?;
            }
            if pad > 0 {
                reader.skip_exact_bounded(pad)?;
            }
            if native && let Some(rel_path) = rel_opt {
                // Two native entries at one path still fail closed: they are
                // never stored or compared, so byte identity is unprovable.
                if seen
                    .insert(rel_path.clone(), SeenEntry::SkippedNative)
                    .is_some()
                {
                    return Err(TarballError::DuplicatePath { path: rel_path });
                }
                skipped_native.push(rel_path);
            }
            continue;
        }

        let mut payload = vec![0u8; size_usize];
        if size_usize > 0 && !reader.read_exact_bounded(&mut payload)? {
            return Err(TarballError::MalformedTar {
                reason: format!("unexpected EOF reading `{raw_path}`"),
            });
        }
        if pad > 0 {
            reader.skip_exact_bounded(pad)?;
        }

        if let Some(rel_path) = rel_opt {
            match seen.entry(rel_path.clone()) {
                BTreeEntry::Occupied(occupied) => match occupied.get() {
                    // Byte- and mode-identical duplicate regular files are
                    // safe to collapse: keep the first stored copy and drop
                    // this one. Differing bytes or modes fail closed.
                    SeenEntry::File { index, mode }
                        if *mode == header_mode && entries[*index].1 == payload => {}
                    // Differing bytes (tar shadowing), a differing mode, and
                    // any non-file collision fail closed.
                    _ => return Err(TarballError::DuplicatePath { path: rel_path }),
                },
                BTreeEntry::Vacant(vacant) => {
                    let index = entries.len();
                    entries.push((rel_path, payload));
                    vacant.insert(SeenEntry::File {
                        index,
                        mode: header_mode,
                    });
                }
            }
        }
    }

    Ok(ParsedTar {
        files: entries,
        skipped_native,
    })
}

fn verify_tar_checksum(header: &[u8; 512]) -> Result<(), TarballError> {
    let declared = parse_octal(&header[148..156]).ok_or_else(|| TarballError::MalformedTar {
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
        return Err(TarballError::MalformedTar {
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

fn parse_tar_size(field: &[u8]) -> Result<u64, TarballError> {
    if field[0] & 0x80 != 0 {
        // GNU/POSIX base-256 positive integer encoding.
        if field[0] & 0x40 != 0 {
            return Err(TarballError::MalformedTar {
                reason: "negative tar entry size".to_owned(),
            });
        }
        let mut val: u64 = u64::from(field[0] & 0x7f);
        for &b in &field[1..] {
            val = val
                .checked_mul(256)
                .ok_or_else(|| TarballError::MalformedTar {
                    reason: "tar size overflow".to_owned(),
                })?
                | u64::from(b);
        }
        return Ok(val);
    }
    parse_octal(field).ok_or_else(|| TarballError::MalformedTar {
        reason: "invalid octal size field in tar header".to_owned(),
    })
}

fn read_meta_payload<R: Read>(
    reader: &mut BoundedReader<R>,
    size: u64,
    limit: usize,
) -> Result<Vec<u8>, TarballError> {
    let size_usize = usize::try_from(size).map_err(|_| TarballError::MalformedTar {
        reason: "extended tar header size overflow".to_owned(),
    })?;
    if size_usize > limit {
        return Err(TarballError::MalformedTar {
            reason: format!("extended tar header exceeds {limit}-byte limit"),
        });
    }
    let mut buf = vec![0u8; size_usize];
    if size_usize > 0 && !reader.read_exact_bounded(&mut buf)? {
        return Err(TarballError::MalformedTar {
            reason: "unexpected EOF inside extended tar header".to_owned(),
        });
    }
    let pad = (512 - (size_usize % 512)) % 512;
    if pad > 0 {
        reader.skip_exact_bounded(pad)?;
    }
    Ok(buf)
}

fn parse_pax_records(data: &[u8]) -> Result<(Option<String>, Option<u64>), TarballError> {
    let mut pos = 0;
    let mut path = None;
    let mut size = None;
    while pos < data.len() {
        let rest = &data[pos..];
        let Some(space_rel) = rest.iter().position(|&b| b == b' ') else {
            return Err(TarballError::MalformedTar {
                reason: "PAX record missing length separator".to_owned(),
            });
        };
        let len_str =
            std::str::from_utf8(&rest[..space_rel]).map_err(|_| TarballError::MalformedTar {
                reason: "PAX record length is not UTF-8".to_owned(),
            })?;
        let rec_len: usize = len_str.parse().map_err(|_| TarballError::MalformedTar {
            reason: "PAX record length is not an integer".to_owned(),
        })?;
        if rec_len <= space_rel + 1 || rec_len > rest.len() {
            return Err(TarballError::MalformedTar {
                reason: "PAX record length out of bounds".to_owned(),
            });
        }
        let record = &rest[space_rel + 1..rec_len];
        let line = record.strip_suffix(b"\n").unwrap_or(record);
        if let Some(eq_pos) = line.iter().position(|&b| b == b'=') {
            let key = &line[..eq_pos];
            let val = std::str::from_utf8(&line[eq_pos + 1..]).map_err(|_| {
                TarballError::MalformedTar {
                    reason: "PAX record value is not valid UTF-8".to_owned(),
                }
            })?;
            if key == b"path" {
                path = Some(val.to_owned());
            } else if key == b"size" {
                size = Some(val.parse::<u64>().map_err(|_| TarballError::MalformedTar {
                    reason: "invalid PAX size record".to_owned(),
                })?);
            }
        }
        pos += rec_len;
    }
    Ok((path, size))
}

fn parse_ustar_path(header: &[u8; 512]) -> Result<String, TarballError> {
    let name_bytes = header[0..100].split(|&b| b == 0).next().unwrap_or(&[]);
    let prefix_bytes = header[345..500].split(|&b| b == 0).next().unwrap_or(&[]);
    let name = std::str::from_utf8(name_bytes).map_err(|_| TarballError::MalformedTar {
        reason: "tar entry name is not valid UTF-8".to_owned(),
    })?;
    if prefix_bytes.is_empty() {
        Ok(name.to_owned())
    } else {
        let prefix = std::str::from_utf8(prefix_bytes).map_err(|_| TarballError::MalformedTar {
            reason: "tar entry prefix is not valid UTF-8".to_owned(),
        })?;
        Ok(format!("{prefix}/{name}"))
    }
}

fn normalize_tar_entry_path(
    raw: &str,
    is_dir: bool,
    max_path_bytes: usize,
    top_dir: &mut Option<String>,
) -> Result<Option<String>, TarballError> {
    if raw.is_empty() {
        return Err(TarballError::UnsafeEntryPath {
            path: raw.to_owned(),
            reason: "empty entry path".to_owned(),
        });
    }
    if raw.len() > max_path_bytes {
        return Err(TarballError::UnsafeEntryPath {
            path: raw.to_owned(),
            reason: format!("path exceeds {max_path_bytes}-byte limit"),
        });
    }
    if raw.contains('\0') || raw.contains('\\') || raw.chars().any(char::is_control) {
        return Err(TarballError::UnsafeEntryPath {
            path: raw.to_owned(),
            reason: "path contains NUL, backslash, or control characters".to_owned(),
        });
    }
    if raw.starts_with('/') || crate::specifier::has_windows_drive_prefix(raw) {
        return Err(TarballError::UnsafeEntryPath {
            path: raw.to_owned(),
            reason: "absolute paths and drive prefixes are forbidden".to_owned(),
        });
    }

    let trimmed = if is_dir {
        raw.strip_suffix('/').unwrap_or(raw)
    } else {
        if raw.ends_with('/') {
            return Err(TarballError::UnsafeEntryPath {
                path: raw.to_owned(),
                reason: "regular file path ends with `/`".to_owned(),
            });
        }
        raw
    };

    let mut segments = Vec::new();
    let mut skip_node_modules = false;
    for seg in trimmed.split('/') {
        if seg.is_empty() {
            return Err(TarballError::UnsafeEntryPath {
                path: raw.to_owned(),
                reason: "path contains an empty segment".to_owned(),
            });
        }
        if seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(TarballError::UnsafeEntryPath {
                path: raw.to_owned(),
                reason: "path contains a `..` segment".to_owned(),
            });
        }
        if crate::specifier::has_windows_drive_prefix(seg) {
            return Err(TarballError::UnsafeEntryPath {
                path: raw.to_owned(),
                reason: "path segment contains a Windows drive prefix".to_owned(),
            });
        }
        if seg.eq_ignore_ascii_case("node_modules") {
            // Omit the member. Do not store it and do not make it resolvable.
            // `..` and absolute paths were already rejected above.
            skip_node_modules = true;
        }
        segments.push(seg);
    }
    if segments.is_empty() {
        return Err(TarballError::UnsafeEntryPath {
            path: raw.to_owned(),
            reason: "path collapsed to empty".to_owned(),
        });
    }

    let first = segments[0];
    match top_dir {
        Some(expected) if expected != first => {
            return Err(TarballError::InconsistentTopDirectory {
                expected: expected.clone(),
                actual: first.to_owned(),
            });
        }
        None => {
            *top_dir = Some(first.to_owned());
        }
        _ => {}
    }

    if skip_node_modules {
        return Ok(None);
    }
    if !is_dir && segments.len() < 2 {
        return Err(TarballError::UnsafeEntryPath {
            path: raw.to_owned(),
            reason: "file entry must live under the top-level package directory".to_owned(),
        });
    }
    // Directories are returned too (the package root collapses to `""`) so
    // duplicate-path tracking can reject a file/directory collision. The `""`
    // key cannot collide with a file, which always has at least two segments.
    Ok(Some(segments[1..].join("/")))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Unit test category: SRI parsing boundary check rejecting sha1/missing/malformed.
    #[test]
    fn rejects_missing_and_weak_sri() {
        assert!(matches!(
            parse_sha512_sri(""),
            Err(TarballError::MissingIntegrity)
        ));
        assert!(matches!(
            parse_sha512_sri("sha1-2jmj7l5rSw0yVb/vlWAYkK/YBwk="),
            Err(TarballError::WeakIntegrity { .. })
        ));
        assert!(matches!(
            parse_sha512_sri("sha512-not-valid"),
            Err(TarballError::MalformedIntegrity { .. })
        ));
    }

    #[test]
    fn native_binary_path_checks_versioned_so_suffixes() {
        assert!(is_native_binary_path("lib/addon.node"));
        assert!(is_native_binary_path("lib/libfoo.so"));
        assert!(is_native_binary_path("lib/libfoo.so.1"));
        assert!(is_native_binary_path("lib/libfoo.so.1.2.3"));
        assert!(!is_native_binary_path("dist/foo.so.js"));
        assert!(!is_native_binary_path("dist/foo.so.1.js"));
        assert!(!is_native_binary_path("dist/foo.so."));
        assert!(
            !is_native_binary_path("mod.wasm"),
            ".wasm is an import-attribute asset, not a skipped native binary"
        );
        assert!(is_native_binary_path("addon.node"));
    }

    #[test]
    fn oversized_node_modules_member_is_skipped_before_the_per_file_cap() {
        let limits = NpmLimits {
            max_file_bytes: 32,
            max_tarball_uncompressed_bytes: 64 * 1024,
            ..NpmLimits::default()
        };
        let huge = vec![b'N'; 64];
        let mut tar = Vec::new();
        append_tar_file(
            &mut tar,
            "package/package.json",
            br#"{"name":"pkg","version":"1.0.0"}"#,
        );
        append_tar_file(&mut tar, "package/index.js", b"module.exports = 1;\n");
        append_tar_file(&mut tar, "package/node_modules/native/binding.node", &huge);
        tar.resize(tar.len() + 1024, 0);

        let mut reader = BoundedReader::new(
            std::io::Cursor::new(tar),
            limits.max_tarball_uncompressed_bytes,
        );
        let parsed = read_tar_entries(&mut reader, &limits).expect("skipped node_modules member");
        assert!(
            parsed.files.iter().any(|(path, _)| path == "index.js"),
            "package files must still be ingested"
        );
        assert!(
            parsed
                .files
                .iter()
                .all(|(path, _)| !path.contains("node_modules")),
            "node_modules member must not be stored"
        );
        assert!(parsed.skipped_native.is_empty());
    }

    fn append_tar_file(tar: &mut Vec<u8>, name: &str, bytes: &[u8]) {
        append_tar_entry(tar, name, b'0', bytes);
    }

    fn append_tar_file_mode(tar: &mut Vec<u8>, name: &str, mode: u32, bytes: &[u8]) {
        append_tar_entry_mode(tar, name, b'0', mode, bytes);
    }

    fn append_tar_entry(tar: &mut Vec<u8>, name: &str, typeflag: u8, bytes: &[u8]) {
        append_tar_entry_mode(tar, name, typeflag, 0o644, bytes);
    }

    fn append_tar_entry_mode(tar: &mut Vec<u8>, name: &str, typeflag: u8, mode: u32, bytes: &[u8]) {
        let mut header = [0u8; 512];
        let name_bytes = name.as_bytes();
        header[..name_bytes.len().min(100)]
            .copy_from_slice(&name_bytes[..name_bytes.len().min(100)]);
        header[100..108].copy_from_slice(format!("{mode:07o}\0").as_bytes());
        header[108..116].copy_from_slice(b"0000000\0");
        header[116..124].copy_from_slice(b"0000000\0");
        let size = format!("{:011o}\0", bytes.len());
        header[124..136].copy_from_slice(size.as_bytes());
        header[136..148].copy_from_slice(b"00000000000\0");
        header[148..156].copy_from_slice(b"        ");
        header[156] = typeflag;
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        let mut sum = 0u32;
        for byte in &header {
            sum += u32::from(*byte);
        }
        let checksum = format!("{sum:06o}\0 ");
        header[148..156].copy_from_slice(checksum.as_bytes());
        tar.extend_from_slice(&header);
        tar.extend_from_slice(bytes);
        let pad = (512 - (bytes.len() % 512)) % 512;
        tar.resize(tar.len() + pad, 0);
    }

    fn gzip_tar(tar: &[u8]) -> Vec<u8> {
        use flate2::Compression;
        use flate2::write::GzEncoder;
        use std::io::Write as _;

        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(tar).unwrap();
        encoder.finish().unwrap()
    }

    fn finish_tar(tar: &mut Vec<u8>) {
        tar.resize(tar.len() + 1024, 0);
    }

    // Reproduction of https-proxy-agent@7.0.6 / agent-base@7.1.4: GNU tar
    // records both `package/./dist/index.js` and `package/dist/index.js` with
    // identical bytes, which normalize to the same package-relative path.
    #[test]
    fn dedups_byte_identical_duplicate_files_after_path_normalization() {
        let body = b"export const value = 1;\n";
        let mut tar = Vec::new();
        append_tar_file(
            &mut tar,
            "package/package.json",
            br#"{"name":"dup","version":"1.0.0"}"#,
        );
        append_tar_file(&mut tar, "package/./dist/index.js", body);
        append_tar_file(&mut tar, "package/dist/index.js", body);
        finish_tar(&mut tar);

        let files = extract_archive_files(&gzip_tar(&tar), &NpmLimits::default())
            .expect("byte-identical duplicates must be deduplicated");
        assert_eq!(files.len(), 2, "duplicate must collapse to one tree entry");
        assert_eq!(
            files.get("dist/index.js").map(Vec::as_slice),
            Some(body.as_slice())
        );
    }

    #[test]
    fn ingestor_publishes_one_tree_entry_for_identical_duplicates() {
        let body = b"export const value = 1;\n";
        let mut tar = Vec::new();
        append_tar_file(
            &mut tar,
            "package/package.json",
            br#"{"name":"dup","version":"1.0.0"}"#,
        );
        append_tar_file(&mut tar, "package/./dist/index.js", body);
        append_tar_file(&mut tar, "package/dist/index.js", body);
        finish_tar(&mut tar);

        let tgz = gzip_tar(&tar);
        let sri = format!("sha512-{}", BASE64_STANDARD.encode(Sha512::digest(&tgz)));
        let dir = tempfile::tempdir().unwrap();
        let ingestor = TarballIngestor::new(CasStore::new(dir.path()), NpmLimits::default());
        let tree = ingestor
            .ingest("https://registry.npmjs.org", &sri, &tgz)
            .expect("ingest must deduplicate byte-identical files");

        assert_eq!(tree.files.len(), 2);
        let entry = tree.get_file("dist/index.js").unwrap();
        assert_eq!(entry.size, body.len() as u64);
        assert_eq!(entry.sha256, sha256_hex(body));
        assert!(tree.skipped_native.is_empty());

        let loaded =
            PackageTree::load_verified(dir.path(), "https://registry.npmjs.org", &sri, None)
                .unwrap()
                .unwrap();
        assert_eq!(loaded.files, tree.files);
    }

    #[test]
    fn rejects_normalized_duplicate_files_with_different_bytes() {
        let mut tar = Vec::new();
        append_tar_file(
            &mut tar,
            "package/package.json",
            br#"{"name":"dup","version":"1.0.0"}"#,
        );
        append_tar_file(&mut tar, "package/./dist/index.js", b"export const a = 1;");
        append_tar_file(&mut tar, "package/dist/index.js", b"export const a = 2;");
        finish_tar(&mut tar);

        match extract_archive_files(&gzip_tar(&tar), &NpmLimits::default()) {
            Err(TarballError::DuplicatePath { path }) => assert_eq!(path, "dist/index.js"),
            other => panic!("differing duplicate bytes must fail closed, got {other:?}"),
        }
    }

    #[test]
    fn rejects_duplicate_files_with_different_modes() {
        let body = b"export const value = 1;\n";
        let mut tar = Vec::new();
        append_tar_file(
            &mut tar,
            "package/package.json",
            br#"{"name":"dup","version":"1.0.0"}"#,
        );
        append_tar_file_mode(&mut tar, "package/dist/index.js", 0o644, body);
        append_tar_file_mode(&mut tar, "package/dist/index.js", 0o755, body);
        finish_tar(&mut tar);

        match extract_archive_files(&gzip_tar(&tar), &NpmLimits::default()) {
            Err(TarballError::DuplicatePath { path }) => assert_eq!(path, "dist/index.js"),
            other => panic!("same bytes with differing modes must fail closed, got {other:?}"),
        }
    }

    #[test]
    fn dedups_duplicate_files_with_matching_modes() {
        let body = b"export const value = 1;\n";
        let mut tar = Vec::new();
        append_tar_file(
            &mut tar,
            "package/package.json",
            br#"{"name":"dup","version":"1.0.0"}"#,
        );
        append_tar_file_mode(&mut tar, "package/dist/index.js", 0o755, body);
        append_tar_file_mode(&mut tar, "package/dist/index.js", 0o755, body);
        finish_tar(&mut tar);

        let files = extract_archive_files(&gzip_tar(&tar), &NpmLimits::default())
            .expect("same bytes and mode must be deduplicated");
        assert_eq!(files.len(), 2);
        assert_eq!(
            files.get("dist/index.js").map(Vec::as_slice),
            Some(body.as_slice())
        );
    }

    #[test]
    fn rejects_non_file_path_collisions_fail_closed() {
        // A regular file cannot replace an earlier directory entry at the same
        // normalized path, a directory cannot replace an earlier file, and two
        // directory entries at one path are still a duplicate.
        let name_for = |typeflag: u8| {
            if typeflag == b'5' {
                "package/dist/"
            } else {
                "package/dist"
            }
        };
        let body_for = |typeflag: u8| -> &[u8] { if typeflag == b'5' { b"" } else { b"content" } };
        for (first_type, second_type) in [(b'5', b'0'), (b'0', b'5'), (b'5', b'5')] {
            let mut tar = Vec::new();
            append_tar_file(
                &mut tar,
                "package/package.json",
                br#"{"name":"collide","version":"1.0.0"}"#,
            );
            append_tar_entry(
                &mut tar,
                name_for(first_type),
                first_type,
                body_for(first_type),
            );
            append_tar_entry(
                &mut tar,
                name_for(second_type),
                second_type,
                body_for(second_type),
            );
            finish_tar(&mut tar);

            match extract_archive_files(&gzip_tar(&tar), &NpmLimits::default()) {
                Err(TarballError::DuplicatePath { path }) => assert_eq!(path, "dist"),
                other => panic!(
                    "non-file collision {first_type:?}/{second_type:?} must fail closed, got {other:?}"
                ),
            }
        }
    }

    #[test]
    fn rejects_duplicate_native_binary_entries_fail_closed() {
        let mut tar = Vec::new();
        append_tar_file(
            &mut tar,
            "package/package.json",
            br#"{"name":"native","version":"1.0.0"}"#,
        );
        append_tar_file(&mut tar, "package/build/addon.node", b"same-bytes");
        append_tar_file(&mut tar, "package/./build/addon.node", b"same-bytes");
        finish_tar(&mut tar);

        match extract_archive_files(&gzip_tar(&tar), &NpmLimits::default()) {
            Err(TarballError::DuplicatePath { path }) => assert_eq!(path, "build/addon.node"),
            other => panic!("duplicate native entries must fail closed, got {other:?}"),
        }
    }

    #[test]
    fn duplicate_files_still_charge_entry_and_per_file_caps() {
        let body = vec![b'x'; 64];
        let manifest = br#"{"name":"caps","version":"1.0.0"}"#;
        let mut tar = Vec::new();
        append_tar_file(&mut tar, "package/package.json", manifest);
        append_tar_file(&mut tar, "package/./index.js", &body);
        append_tar_file(&mut tar, "package/index.js", &body);
        finish_tar(&mut tar);

        let count_limits = NpmLimits {
            max_tarball_files: 2,
            ..NpmLimits::default()
        };
        match extract_archive_files(&gzip_tar(&tar), &count_limits) {
            Err(TarballError::EntryCountLimitExceeded { limit }) => assert_eq!(limit, 2),
            other => panic!("duplicates must still charge the entry-count cap, got {other:?}"),
        }

        let file_limits = NpmLimits {
            max_file_bytes: 40,
            ..NpmLimits::default()
        };
        match extract_archive_files(&gzip_tar(&tar), &file_limits) {
            Err(TarballError::FileLimitExceeded { path, limit, .. }) => {
                assert_eq!(path, "package/./index.js");
                assert_eq!(limit, 40);
            }
            other => panic!("duplicates must still charge the per-file cap, got {other:?}"),
        }

        // Aggregate uncompressed bytes count the duplicate too. Use a payload
        // that dominates the metadata so the chosen limit admits the complete
        // single-copy archive (including both EOF blocks) and the failure below
        // can only come from charging the second, byte-identical copy.
        let big_body = vec![b'y'; 4096];
        let pad = |len: usize| (512 - (len % 512)) % 512;
        let manifest_block = 512 + manifest.len() + pad(manifest.len());
        let file_block = 512 + big_body.len() + pad(big_body.len());
        let eof_blocks = 1024;
        let byte_limit = manifest_block + file_block + eof_blocks;

        let mut single = Vec::new();
        append_tar_file(&mut single, "package/package.json", manifest);
        append_tar_file(&mut single, "package/index.js", &big_body);
        finish_tar(&mut single);
        let byte_limits = NpmLimits {
            max_tarball_uncompressed_bytes: byte_limit,
            ..NpmLimits::default()
        };
        extract_archive_files(&gzip_tar(&single), &byte_limits)
            .expect("one copy of the file must fit under the aggregate limit");

        let mut duplicated = Vec::new();
        append_tar_file(&mut duplicated, "package/package.json", manifest);
        append_tar_file(&mut duplicated, "package/./index.js", &big_body);
        append_tar_file(&mut duplicated, "package/index.js", &big_body);
        finish_tar(&mut duplicated);
        match extract_archive_files(&gzip_tar(&duplicated), &byte_limits) {
            Err(TarballError::UncompressedLimitExceeded { limit }) => {
                assert_eq!(limit, byte_limit);
            }
            other => panic!(
                "the identical second copy must exceed the same aggregate limit, got {other:?}"
            ),
        }
    }
}
