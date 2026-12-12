//! Read-only view of the verified package trees in a running npm graph.

use std::collections::BTreeMap;

use serde::Serialize;
use url::Url;

use crate::cas::{CasError, CasStore};
use crate::resolver::{ResolvedNpmGraph, ResolvedNpmPackage};
use crate::specifier::{has_windows_drive_prefix, parse_virtual_url};
use crate::tarball::PackageTree;

const MAX_DIRECTORY_DEPTH: usize = 64;
const MAX_DIRECTORY_ENTRIES: usize = 65_536;

/// A virtual filesystem lookup or verified read failure.
#[derive(Debug, thiserror::Error)]
pub enum VirtualFsError {
    /// Missing, malformed, or outside the specified package instance.
    #[error("npm virtual path not found")]
    NotFound,
    /// The entry is a directory, not a readable file.
    #[error("npm virtual path is a directory")]
    IsDirectory,
    /// The entry is a file, not a directory.
    #[error("npm virtual path is not a directory")]
    NotDirectory,
    /// A directory listing exceeded its depth or entry budget.
    #[error("npm virtual directory listing exceeds its depth or entry limit")]
    DirectoryLimit,
    /// The pinned blob failed a bounded verified read.
    #[error("verified npm file read failed")]
    Read(#[source] CasError),
}

impl VirtualFsError {
    /// Stable error code for the Node filesystem facade.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound => "ENOENT",
            Self::IsDirectory => "EISDIR",
            Self::NotDirectory => "ENOTDIR",
            Self::DirectoryLimit => "ERR_OUT_OF_RANGE",
            Self::Read(CasError::TooLarge { .. }) => "ERR_FS_FILE_TOO_LARGE",
            Self::Read(_) => "EIO",
        }
    }
}

/// Snapshot of one file or synthetic directory in a resolved package.
pub struct VirtualEntry<'a> {
    package: &'a ResolvedNpmPackage,
    cas: &'a CasStore,
    identity: String,
    relative: String,
    size: Option<u64>,
}

/// An owned read plan for a single verified package-tree entry. It can be
/// moved to a blocking I/O worker without moving or re-resolving the graph.
pub struct VirtualFile {
    cas: CasStore,
    sha256: String,
    size: u64,
}

impl VirtualFile {
    /// Exact size pinned by the verified package tree, before opening the blob.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// Reads the pinned bytes within both the CAS cap and caller's byte limit.
    pub fn read(&self, max_bytes: usize) -> Result<Vec<u8>, VirtualFsError> {
        self.cas
            .read_verified_bounded(&self.sha256, self.size, max_bytes)
            .map_err(VirtualFsError::Read)
    }
}

/// Metadata sent to the shared Node facade; `None` size denotes a directory.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VirtualMetadata {
    /// Canonical slash-separated path, without the reserved mount prefix.
    pub path: String,
    /// Exact verified-tree file size, or `None` for a synthetic directory.
    pub size: Option<u64>,
}

/// One entry relative to the directory being listed.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VirtualDirEntry {
    /// Relative path with canonical slash separators.
    pub path: String,
    /// Whether this is a synthetic directory rather than a regular file.
    pub directory: bool,
}

impl ResolvedNpmGraph {
    /// Looks up an entry below a registered package instance. `tail` excludes
    /// the mount prefix and uses slash separators. No fetch or host-path
    /// lookup is attempted, and `..` can never pop the instance identity.
    pub fn virtual_fs_entry(&self, tail: &str) -> Result<VirtualEntry<'_>, VirtualFsError> {
        use VirtualFsError::NotFound;
        if tail.len() > 64 * 1024 || tail.chars().any(char::is_control) {
            return Err(NotFound);
        }
        let mut parts = tail.split('/').filter(|part| !part.is_empty());
        let host = parts.next().ok_or(NotFound)?;
        let name = parts.next().ok_or(NotFound)?;
        let name = if name.starts_with('@') {
            format!("{name}/{}", parts.next().ok_or(NotFound)?)
        } else {
            name.to_owned()
        };
        let version = parts.next().ok_or(NotFound)?;
        let ctx = parts.next().ok_or(NotFound)?;
        let identity = format!("{host}/{name}/{version}/{ctx}");
        // Reuse canonical graph URL validation for the identity only; the
        // sentinel is never looked up in the package tree.
        if identity.len() > 1024 {
            return Err(NotFound);
        }
        let raw = format!("npm://{identity}/_");
        let url = Url::parse(&raw).map_err(|_| NotFound)?;
        if url.as_str() != raw || url.port().is_some() {
            return Err(NotFound);
        }
        let parsed = parse_virtual_url(&url).map_err(|_| NotFound)?;
        let package = self.package_for_identity(&parsed).map_err(|_| NotFound)?;
        let relative = relative_path(&package.tree, parts)?;
        let size = if relative.is_empty() {
            None
        } else {
            match package.tree.get_file(&relative) {
                Some(file) if !tail.ends_with('/') => Some(file.size),
                Some(_) => return Err(VirtualFsError::NotDirectory),
                None => {
                    let prefix = format!("{relative}/");
                    if !package
                        .tree
                        .files
                        .range(prefix.clone()..)
                        .next()
                        .is_some_and(|(path, _)| path.starts_with(&prefix))
                    {
                        return Err(NotFound);
                    }
                    None
                }
            }
        };
        Ok(VirtualEntry {
            package,
            cas: self.cas(),
            identity,
            relative,
            size,
        })
    }
}

fn relative_path<'a>(
    tree: &PackageTree,
    parts: impl Iterator<Item = &'a str>,
) -> Result<String, VirtualFsError> {
    use VirtualFsError::{NotDirectory, NotFound};
    let mut offsets = Vec::new();
    let mut relative = String::new();
    for part in parts {
        if !relative.is_empty() && tree.get_file(&relative).is_some() {
            return Err(NotDirectory);
        }
        match part {
            "." => {}
            ".." => relative.truncate(offsets.pop().ok_or(NotFound)?),
            part if part.contains('\\')
                || has_windows_drive_prefix(part)
                || part.eq_ignore_ascii_case("node_modules") =>
            {
                return Err(NotFound);
            }
            part => {
                offsets.push(relative.len());
                if !relative.is_empty() {
                    relative.push('/');
                }
                relative.push_str(part);
            }
        }
    }
    Ok(relative)
}

impl VirtualEntry<'_> {
    /// Returns the canonical tail and file size without reading the blob.
    pub fn metadata(&self) -> VirtualMetadata {
        let path = if self.relative.is_empty() {
            self.identity.clone()
        } else {
            format!("{}/{}", self.identity, self.relative)
        };
        VirtualMetadata {
            path,
            size: self.size,
        }
    }

    /// Returns an owned plan for a file, or `EISDIR` for a directory.
    pub fn file(&self) -> Result<VirtualFile, VirtualFsError> {
        let file = self
            .package
            .tree
            .get_file(&self.relative)
            .ok_or(VirtualFsError::IsDirectory)?;
        Ok(VirtualFile {
            cas: self.cas.clone(),
            sha256: file.sha256.clone(),
            size: file.size,
        })
    }

    /// Lists children (or all descendants) in lexicographic relative-path order.
    /// Rejects walks beyond 64 nested directories or 65,536 entries.
    pub fn read_dir(&self, recursive: bool) -> Result<Vec<VirtualDirEntry>, VirtualFsError> {
        if self.size.is_some() {
            return Err(VirtualFsError::NotDirectory);
        }
        let prefix = if self.relative.is_empty() {
            String::new()
        } else {
            format!("{}/", self.relative)
        };
        let mut entries = BTreeMap::new();
        for (path, _) in self.package.tree.files.range(prefix.clone()..) {
            let Some(relative) = path.strip_prefix(&prefix) else {
                break;
            };
            if recursive {
                for (depth, (offset, _)) in relative.match_indices('/').enumerate() {
                    if depth >= MAX_DIRECTORY_DEPTH {
                        return Err(VirtualFsError::DirectoryLimit);
                    }
                    entries.insert(&relative[..offset], true);
                }
                entries.insert(relative, false);
            } else if let Some((dir, _)) = relative.split_once('/') {
                entries.insert(dir, true);
            } else {
                entries.insert(relative, false);
            }
            if entries.len() > MAX_DIRECTORY_ENTRIES {
                return Err(VirtualFsError::DirectoryLimit);
            }
        }
        Ok(entries
            .into_iter()
            .map(|(path, directory)| VirtualDirEntry {
                path: path.to_owned(),
                directory,
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tarball::TreeFileEntry;

    // Exercise path traversal without building a registered package and CAS.
    #[test]
    fn regular_file_prefix_is_not_a_directory() {
        let tree = PackageTree {
            version: 1,
            integrity: String::new(),
            files: BTreeMap::from([(
                "dir/file".into(),
                TreeFileEntry {
                    sha256: String::new(),
                    size: 0,
                },
            )]),
            skipped_native: Vec::new(),
            has_binding_gyp: false,
            tree_sha256: String::new(),
        };
        for path in ["dir/file/.", "dir/file/child", "dir/file/../file"] {
            assert!(matches!(
                relative_path(&tree, path.split('/')),
                Err(VirtualFsError::NotDirectory)
            ));
        }
        assert_eq!(
            relative_path(&tree, "dir/./../dir/file".split('/')).unwrap(),
            "dir/file"
        );
        assert!(matches!(
            relative_path(&tree, "dir/../../file".split('/')),
            Err(VirtualFsError::NotFound)
        ));
    }
}
