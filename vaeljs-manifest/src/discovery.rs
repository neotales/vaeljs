//! Bounded upward manifest discovery.
//!
//! Walks upward from a starting directory looking for [`crate::MANIFEST_FILE_NAME`],
//! then [`crate::MANIFEST_JSON_FILE_NAME`], bounded by an optional stop directory,
//! [`MAX_DISCOVERY_DEPTH`], and a canonicalized visited-directory set to
//! prevent symlink loops.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::{Error, MANIFEST_FILE_NAMES, Manifest};

/// Maximum number of directories inspected during upward manifest discovery
/// (including the starting directory).
pub const MAX_DISCOVERY_DEPTH: usize = 64;

/// A validated manifest located on disk together with its canonical paths.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredManifest {
    /// Canonical path to the manifest file.
    pub path: PathBuf,
    /// Canonical directory containing the manifest file.
    pub dir: PathBuf,
    /// Parsed and validated manifest contents.
    pub manifest: Manifest,
}

/// Searches upward from `start` for a project manifest.
///
/// Each directory is checked for `vael.jsonc` first, then `vael.json`, before
/// the walk continues to the parent. A child `vael.json` therefore wins over a
/// parent `vael.jsonc`. A present but unreadable candidate fails closed and is
/// not replaced by the other filename or by a parent manifest.
///
/// At most [`MAX_DISCOVERY_DEPTH`] directories are inspected (starting with
/// `start`). Both `start` and `stop_dir` (when provided) are canonicalized
/// before walking, so containment and the stop boundary compare resolved real
/// directories rather than symlink aliases. When `stop_dir` is provided,
/// discovery inspects directories up to and including the canonicalized
/// `stop_dir` and never walks above it; if `start` resolves outside
/// `stop_dir`, discovery returns `Ok(None)` without reading any parent.
///
/// Tracks canonicalized visited directories to avoid symlink loops.
///
/// # Errors
///
/// Fails closed if `start` or `stop_dir` cannot be resolved as a directory, if
/// a directory entry cannot be inspected, or if a candidate manifest exists
/// and is malformed, oversized (over [`crate::MAX_MANIFEST_BYTES`]), or
/// unreadable.
pub fn discover_manifest(
    start: impl AsRef<Path>,
    stop_dir: Option<&Path>,
) -> Result<Option<DiscoveredManifest>, Error> {
    discover_manifest_with_options(start, stop_dir, false)
}

/// Searches upward from `start` for a project manifest, optionally
/// skipping `permissions` validation in candidate manifests (see
/// [`Manifest::parse_with_options`]).
///
/// # Errors
///
/// Returns the same errors as [`discover_manifest`].
pub fn discover_manifest_with_options(
    start: impl AsRef<Path>,
    stop_dir: Option<&Path>,
    skip_permissions: bool,
) -> Result<Option<DiscoveredManifest>, Error> {
    let start_dir = canonical_directory(start.as_ref())?;
    let canonical_stop = stop_dir.map(canonical_directory).transpose()?;

    if let Some(ref stop) = canonical_stop
        && !start_dir.starts_with(stop)
    {
        return Ok(None);
    }

    let mut current = start_dir;
    let mut visited = HashSet::new();

    for _ in 0..MAX_DISCOVERY_DEPTH {
        let dir = std::fs::canonicalize(&current).map_err(|source| Error::Io { source })?;
        if !visited.insert(dir.clone()) {
            break;
        }
        if let Some(ref stop) = canonical_stop
            && !dir.starts_with(stop)
        {
            break;
        }

        if let Some(candidate) = manifest_in_dir(&dir)? {
            let manifest = Manifest::from_path_with_options(&candidate, skip_permissions)?;
            let path = std::fs::canonicalize(&candidate).map_err(|source| Error::Io { source })?;
            let manifest_dir = path.parent().map(Path::to_path_buf).unwrap_or(dir);
            return Ok(Some(DiscoveredManifest {
                path,
                dir: manifest_dir,
                manifest,
            }));
        }

        if canonical_stop.as_ref() == Some(&dir) {
            break;
        }
        let Some(parent) = dir.parent() else {
            break;
        };
        current = parent.to_path_buf();
    }

    Ok(None)
}

/// Returns the first manifest file in `dir`, preferring `vael.jsonc`.
///
/// `Ok(None)` means neither filename is present. A directory entry that exists
/// but cannot be inspected is [`Error::Io`]. The caller loads the returned
/// path and fails closed if it is a symlink, a directory, or malformed, rather
/// than trying the other filename.
pub(crate) fn manifest_in_dir(dir: &Path) -> Result<Option<PathBuf>, Error> {
    for name in MANIFEST_FILE_NAMES {
        let candidate = dir.join(name);
        match std::fs::symlink_metadata(&candidate) {
            Ok(_) => return Ok(Some(candidate)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => return Err(Error::Io { source }),
        }
    }
    Ok(None)
}

fn canonical_directory(path: &Path) -> Result<PathBuf, Error> {
    let canonical = std::fs::canonicalize(path).map_err(|source| Error::Io { source })?;
    if !canonical.is_dir() {
        return Err(Error::Io {
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "discovery boundary path is not a directory",
            ),
        });
    }
    Ok(canonical)
}
