//! Workspace-root lockfile location for `add` and `install`.
//!
//! A `vael.jsonc` or `vael.json` workspace has one `vael.lock`, beside the root manifest.
//! Member directories never get their own. Discovery uses [`Workspace::load`],
//! so the existing member cap, glob-entry cap, and symlink refusal still apply.
//! `package.json` `"workspaces"` is not read and is not a second workspace.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use vaeljs_manifest::{
    DiscoveredManifest, Error, MAX_DISCOVERY_DEPTH, Workspace, discover_manifest,
};

/// Where `vael.lock` lives relative to a directory that may sit in a workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LockHome {
    /// One lockfile beside the workspace root. Members do not get another.
    Workspace {
        /// Canonical directory of the workspace root manifest.
        root_dir: PathBuf,
        /// Canonical path of the root `vael.jsonc` or `vael.json`.
        root_manifest: PathBuf,
        /// Canonical member `vael.jsonc` paths, in [`Workspace::members`] order.
        member_manifests: Vec<PathBuf>,
    },
    /// No `vael.jsonc` or `vael.json` workspace owns this directory.
    ///
    /// Callers keep the single-manifest layout. This is also the result when
    /// the only workspace signal is `package.json` `"workspaces"`, which this
    /// module does not read, and when `start_dir` sits under a workspace root
    /// but is neither that root nor inside a declared member.
    Standalone,
}

/// Classifies `start_dir` as a workspace root, a workspace member, or neither.
///
/// `start_dir` may be the workspace root, a member directory, or a subdirectory
/// of either. A directory under the workspace root that is not the root and
/// does not lie inside a declared member is [`LockHome::Standalone`], even when
/// the nearest `vael.jsonc` is the workspace root. [`Workspace::load`] decides
/// membership. A load failure (member cap, glob cap, symlink escape, nested
/// workspace, missing member) is returned and must not be replaced with a
/// member-local lockfile.
///
/// # Errors
///
/// Returns the [`Workspace::load`] or discovery error. Those errors are not
/// softened.
pub(crate) fn classify_lock_home(start_dir: &Path) -> Result<LockHome, Error> {
    let Some(discovered) = discover_manifest(start_dir, None)? else {
        return Ok(LockHome::Standalone);
    };
    if !discovered.manifest.workspaces.is_empty() {
        let workspace = Workspace::load(&discovered.path)?;
        if start_uses_workspace_lock(start_dir, &workspace)? {
            return Ok(lock_home_from_workspace(workspace));
        }
        return Ok(LockHome::Standalone);
    }
    if let Some(workspace) = enclosing_member_workspace(&discovered)? {
        return Ok(lock_home_from_workspace(workspace));
    }
    Ok(LockHome::Standalone)
}

/// Whether canonical `start_dir` is the workspace root or lies inside a member.
///
/// A sibling such as `neighbor/` is not a member, even when it has no
/// `vael.jsonc` of its own and discovery walked up to the workspace root.
fn start_uses_workspace_lock(start_dir: &Path, workspace: &Workspace) -> Result<bool, Error> {
    let canonical = std::fs::canonicalize(start_dir).map_err(|source| Error::Io { source })?;
    if canonical == workspace.root_dir() {
        return Ok(true);
    }
    Ok(workspace.member_for_path(&canonical)?.is_some())
}

/// Returns the workspace root that owns `vael.lock`, if `start_dir` is inside one.
///
/// `Ok(None)` means there is no `vael.jsonc` or `vael.json` workspace. Callers keep their
/// existing lockfile search. A missing `start_dir` is `Ok(None)` so a referrer
/// that cannot be canonicalized does not become a workspace error. A workspace
/// that fails [`Workspace::load`] is `Err` and must not be bypassed.
///
/// # Errors
///
/// Returns discovery and [`Workspace::load`] failures other than a missing start
/// directory.
pub fn workspace_lock_dir(start_dir: &Path) -> Result<Option<PathBuf>, Error> {
    if let Err(err) = std::fs::canonicalize(start_dir) {
        if err.kind() == ErrorKind::NotFound {
            return Ok(None);
        }
        return Err(Error::Io { source: err });
    }
    match classify_lock_home(start_dir)? {
        LockHome::Workspace { root_dir, .. } => Ok(Some(root_dir)),
        LockHome::Standalone => Ok(None),
    }
}

fn lock_home_from_workspace(workspace: Workspace) -> LockHome {
    LockHome::Workspace {
        root_dir: workspace.root_dir().to_path_buf(),
        root_manifest: workspace.root_manifest_path().to_path_buf(),
        member_manifests: workspace
            .members()
            .map(|member| member.manifest_path.clone())
            .collect(),
    }
}

/// Walks parents of a non-root manifest for a workspace that lists it as a member.
///
/// The first ancestor `vael.jsonc` that declares `workspaces` is loaded. If that
/// load fails, the error is returned. If the manifest is not a member, this is
/// not that workspace and the search stops.
fn enclosing_member_workspace(member: &DiscoveredManifest) -> Result<Option<Workspace>, Error> {
    let mut probe = member.dir.parent().map(Path::to_path_buf);
    for _ in 0..MAX_DISCOVERY_DEPTH {
        let Some(parent_dir) = probe else {
            break;
        };
        let Some(parent) = discover_manifest(&parent_dir, None)? else {
            break;
        };
        if !parent.manifest.workspaces.is_empty() {
            let workspace = Workspace::load(&parent.path)?;
            let is_member = workspace
                .members()
                .any(|candidate| candidate.manifest_path == member.path);
            if is_member {
                return Ok(Some(workspace));
            }
            return Ok(None);
        }
        probe = parent.dir.parent().map(Path::to_path_buf);
    }
    Ok(None)
}
