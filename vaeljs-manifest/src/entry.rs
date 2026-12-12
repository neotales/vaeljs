use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::{Compat, DiscoveredManifest, Error, ImportResolver, Manifest, Workspace};

/// The imports and compatibility settings selected together for one entry.
#[derive(Clone, Default)]
pub struct EntryConfig {
    /// Import map, absent when no config was selected.
    pub resolver: Option<ImportResolver>,
    /// Entry settings with member overrides already applied.
    pub compat: Compat,
}

impl EntryConfig {
    fn standalone(config: &DiscoveredManifest) -> Self {
        Self {
            resolver: Some(ImportResolver::from_manifest(config)),
            compat: config.manifest.compat,
        }
    }

    fn workspace(
        workspace: &Workspace,
        member: Option<&crate::WorkspaceMember>,
    ) -> Result<Self, Error> {
        let compat = workspace
            .root_manifest()
            .compat
            .overlay(member.map_or_else(Compat::default, |m| m.manifest.compat));
        Ok(Self {
            resolver: Some(ImportResolver::from_workspace(
                workspace,
                member.map(crate::WorkspaceMember::name),
            )?),
            compat,
        })
    }
}

/// An explicitly loaded manifest, or an explicit request to bypass discovery.
pub struct LoadedConfig(Option<Config>);

enum Config {
    Standalone(EntryConfig),
    Workspace(Box<Workspace>),
}

impl LoadedConfig {
    /// Bypass discovery and use no manifest.
    pub fn disabled() -> Self {
        Self(None)
    }

    /// Load only the named manifest and any workspace it declares.
    pub fn load(path: &Path) -> Result<Self, Error> {
        let manifest = Manifest::from_path(path)?;
        let path = std::fs::canonicalize(path).map_err(|source| Error::Io { source })?;
        let config = if manifest.workspaces.is_empty() {
            Config::Standalone(EntryConfig::standalone(&DiscoveredManifest {
                dir: parent(&path)?.to_owned(),
                path,
                manifest,
            }))
        } else {
            Config::Workspace(Box::new(Workspace::from_canonical_manifest(
                path, manifest,
            )?))
        };
        Ok(Self(Some(config)))
    }

    /// Select imports and compat for an existing file/directory, or the root
    /// for a remote or missing entry.
    pub fn for_entry(&self, location: Option<&Path>) -> Result<EntryConfig, Error> {
        match &self.0 {
            None => Ok(EntryConfig::default()),
            Some(Config::Standalone(config)) => Ok(config.clone()),
            Some(Config::Workspace(workspace)) => workspace_entry(workspace, location),
        }
    }
}

/// Invocation-local cache for automatically discovered workspace snapshots.
#[derive(Default)]
pub struct EntryDiscovery {
    workspaces: HashMap<PathBuf, Workspace>,
}

impl EntryDiscovery {
    /// Discover a manifest from an entry file's directory or an eval CWD.
    /// `directory` is separate from `location` so a missing file is not
    /// treated as a workspace member, but an existing eval directory is.
    pub fn for_entry(&mut self, directory: &Path, location: &Path) -> Result<EntryConfig, Error> {
        if !directory.is_dir() {
            return Ok(EntryConfig::default());
        }
        let Some(nearest) = crate::discover_manifest(directory, None)? else {
            return Ok(EntryConfig::default());
        };
        if !nearest.manifest.workspaces.is_empty() {
            return workspace_entry(self.workspace(nearest)?, Some(location));
        }

        let mut probe = nearest.dir.parent().map(Path::to_owned);
        for _ in 0..crate::MAX_DISCOVERY_DEPTH {
            let Some(dir) = probe else { break };
            let Some(ancestor) = crate::discover_manifest(&dir, None)? else {
                break;
            };
            if !ancestor.manifest.workspaces.is_empty() {
                let workspace = self.workspace(ancestor)?;
                if let Some(member) = workspace
                    .members()
                    .find(|m| m.manifest_path == nearest.path)
                {
                    return EntryConfig::workspace(workspace, Some(member));
                }
                break;
            }
            probe = ancestor.dir.parent().map(Path::to_owned);
        }
        Ok(EntryConfig::standalone(&nearest))
    }

    fn workspace(&mut self, root: DiscoveredManifest) -> Result<&Workspace, Error> {
        use std::collections::hash_map::Entry;
        Ok(match self.workspaces.entry(root.path) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let workspace =
                    Workspace::from_canonical_manifest(entry.key().clone(), root.manifest)?;
                entry.insert(workspace)
            }
        })
    }
}

fn workspace_entry(workspace: &Workspace, location: Option<&Path>) -> Result<EntryConfig, Error> {
    let member = match location {
        Some(path) if std::fs::symlink_metadata(path).is_ok() => workspace.member_for_path(path)?,
        _ => None,
    };
    EntryConfig::workspace(workspace, member)
}

fn parent(path: &Path) -> Result<&Path, Error> {
    path.parent().ok_or_else(|| Error::Io {
        source: std::io::Error::new(std::io::ErrorKind::InvalidInput, "manifest has no parent"),
    })
}
