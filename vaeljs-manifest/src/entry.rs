use std::collections::HashMap;
use std::path::{Path, PathBuf};

use vaeljs_module_policy::permissions::ManifestPermissionLayer;

use crate::{Compat, DiscoveredManifest, Error, ImportResolver, Manifest, Workspace};

/// The imports and compatibility settings selected together for one entry.
#[derive(Clone, Default)]
pub struct EntryConfig {
    /// Import map, absent when no config was selected.
    pub resolver: Option<ImportResolver>,
    /// Entry settings with member overrides already applied.
    pub compat: Compat,
    /// Resolved manifest `permissions` layers (root first, then the selected
    /// workspace member), each anchored at its declaring directory. Empty
    /// when no selected manifest declares a non-empty `permissions` block.
    pub permissions: Vec<ManifestPermissionLayer>,
}

fn permission_layer(
    manifest: &Manifest,
    base: &Path,
    skip_permissions: bool,
) -> Result<Option<ManifestPermissionLayer>, Error> {
    // `--only-explicit` / `--no-config` / remote runs skip resolving
    // `permissions` selectors entirely: an invalid selector inside the
    // manifest must not fail startup (unrelated config keys still load).
    if skip_permissions || manifest.permissions.is_empty() {
        return Ok(None);
    }
    manifest
        .permissions
        .resolve(base)
        .map(Some)
        .map_err(|error| Error::InvalidField {
            field: "permissions",
            reason: error.message().to_owned(),
        })
}

impl EntryConfig {
    fn standalone(config: &DiscoveredManifest, skip_permissions: bool) -> Result<Self, Error> {
        Ok(Self {
            resolver: Some(ImportResolver::from_manifest(config)),
            compat: config.manifest.compat,
            permissions: permission_layer(&config.manifest, &config.dir, skip_permissions)?
                .into_iter()
                .collect(),
        })
    }

    fn workspace(
        workspace: &Workspace,
        member: Option<&crate::WorkspaceMember>,
        skip_permissions: bool,
    ) -> Result<Self, Error> {
        let compat = workspace
            .root_manifest()
            .compat
            .overlay(member.map_or_else(Compat::default, |m| m.manifest.compat));
        let mut permissions = Vec::new();
        if let Some(layer) = permission_layer(
            workspace.root_manifest(),
            workspace.root_dir(),
            skip_permissions,
        )? {
            permissions.push(layer);
        }
        if let Some(member) = member
            && let Some(layer) = permission_layer(&member.manifest, &member.dir, skip_permissions)?
        {
            permissions.push(layer);
        }
        Ok(Self {
            resolver: Some(ImportResolver::from_workspace(
                workspace,
                member.map(crate::WorkspaceMember::name),
            )?),
            compat,
            permissions,
        })
    }
}

/// An explicitly loaded manifest, or an explicit request to bypass discovery.
pub struct LoadedConfig {
    config: Option<Config>,
    /// When true, manifest `permissions` selectors are never resolved.
    skip_permissions: bool,
}

enum Config {
    Standalone(EntryConfig),
    Workspace(Box<Workspace>),
}

impl LoadedConfig {
    /// Bypass discovery and use no manifest.
    pub fn disabled() -> Self {
        Self {
            config: None,
            skip_permissions: true,
        }
    }

    /// Load only the named manifest and any workspace it declares.
    pub fn load(path: &Path) -> Result<Self, Error> {
        Self::load_with_options(path, false)
    }

    /// Loads the named manifest, optionally skipping `permissions`
    /// selector resolution entirely (for `--only-explicit`, `--no-config`,
    /// and remote runs, where an invalid manifest selector must not fail
    /// startup).
    pub fn load_with_options(path: &Path, skip_permissions: bool) -> Result<Self, Error> {
        let manifest = Manifest::from_path_with_options(path, skip_permissions)?;
        let path = std::fs::canonicalize(path).map_err(|source| Error::Io { source })?;
        let config = if manifest.workspaces.is_empty() {
            Config::Standalone(EntryConfig::standalone(
                &DiscoveredManifest {
                    dir: parent(&path)?.to_owned(),
                    path,
                    manifest,
                },
                skip_permissions,
            )?)
        } else {
            Config::Workspace(Box::new(Workspace::from_canonical_manifest_with_options(
                path,
                manifest,
                skip_permissions,
            )?))
        };
        Ok(Self {
            config: Some(config),
            skip_permissions,
        })
    }

    /// Select imports and compat for an existing file/directory, or the root
    /// for a remote or missing entry.
    pub fn for_entry(&self, location: Option<&Path>) -> Result<EntryConfig, Error> {
        self.for_entry_with_options(location, self.skip_permissions)
    }

    /// Selects entry config, optionally skipping `permissions` selector
    /// resolution for this call (and stripping any already-resolved
    /// permission layers from a standalone config loaded without skipping).
    pub fn for_entry_with_options(
        &self,
        location: Option<&Path>,
        skip_permissions: bool,
    ) -> Result<EntryConfig, Error> {
        let skip_permissions = self.skip_permissions || skip_permissions;
        match &self.config {
            None => Ok(EntryConfig::default()),
            Some(Config::Standalone(config)) => {
                let mut config = config.clone();
                if skip_permissions {
                    config.permissions.clear();
                }
                Ok(config)
            }
            Some(Config::Workspace(workspace)) => {
                workspace_entry(workspace, location, skip_permissions)
            }
        }
    }
}

/// Invocation-local cache for automatically discovered workspace snapshots.
///
/// The cache key includes `skip_permissions`: a snapshot discovered with
/// permissions stripped (whose manifests dropped their `permissions`
/// blocks at parse time) must never poison a later normal discovery for
/// the same workspace, or vice versa.
#[derive(Default)]
pub struct EntryDiscovery {
    workspaces: HashMap<(PathBuf, bool), Workspace>,
}

impl EntryDiscovery {
    /// Discover a manifest from an entry file's directory or an eval CWD.
    /// `directory` is separate from `location` so a missing file is not
    /// treated as a workspace member, but an existing eval directory is.
    pub fn for_entry(&mut self, directory: &Path, location: &Path) -> Result<EntryConfig, Error> {
        self.for_entry_with_options(directory, location, false)
    }

    /// Discovers entry config, optionally skipping `permissions` selector
    /// resolution entirely (for `--only-explicit`, `--no-config`, and
    /// remote runs).
    pub fn for_entry_with_options(
        &mut self,
        directory: &Path,
        location: &Path,
        skip_permissions: bool,
    ) -> Result<EntryConfig, Error> {
        if !directory.is_dir() {
            return Ok(EntryConfig::default());
        }
        let Some(nearest) =
            crate::discover_manifest_with_options(directory, None, skip_permissions)?
        else {
            return Ok(EntryConfig::default());
        };
        if !nearest.manifest.workspaces.is_empty() {
            return workspace_entry(
                self.workspace(nearest, skip_permissions)?,
                Some(location),
                skip_permissions,
            );
        }

        let mut probe = nearest.dir.parent().map(Path::to_owned);
        for _ in 0..crate::MAX_DISCOVERY_DEPTH {
            let Some(dir) = probe else { break };
            let Some(ancestor) =
                crate::discover_manifest_with_options(&dir, None, skip_permissions)?
            else {
                break;
            };
            if !ancestor.manifest.workspaces.is_empty() {
                let workspace = self.workspace(ancestor, skip_permissions)?;
                if let Some(member) = workspace
                    .members()
                    .find(|m| m.manifest_path == nearest.path)
                {
                    return EntryConfig::workspace(workspace, Some(member), skip_permissions);
                }
                break;
            }
            probe = ancestor.dir.parent().map(Path::to_owned);
        }
        EntryConfig::standalone(&nearest, skip_permissions)
    }

    fn workspace(
        &mut self,
        root: DiscoveredManifest,
        skip_permissions: bool,
    ) -> Result<&Workspace, Error> {
        use std::collections::hash_map::Entry;
        Ok(match self.workspaces.entry((root.path, skip_permissions)) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let workspace = Workspace::from_canonical_manifest_with_options(
                    entry.key().0.clone(),
                    root.manifest,
                    skip_permissions,
                )?;
                entry.insert(workspace)
            }
        })
    }
}

fn workspace_entry(
    workspace: &Workspace,
    location: Option<&Path>,
    skip_permissions: bool,
) -> Result<EntryConfig, Error> {
    let member = match location {
        Some(path) if std::fs::symlink_metadata(path).is_ok() => workspace.member_for_path(path)?,
        _ => None,
    };
    EntryConfig::workspace(workspace, member, skip_permissions)
}

fn parent(path: &Path) -> Result<&Path, Error> {
    path.parent().ok_or_else(|| Error::Io {
        source: std::io::Error::new(std::io::ErrorKind::InvalidInput, "manifest has no parent"),
    })
}
