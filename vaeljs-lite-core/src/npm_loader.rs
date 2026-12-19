//! `npm:` and `package.json` module resolution and verified CAS loading.
//!
//! Compiled only when the `npm` Cargo feature is enabled.
//!
//! Security invariants:
//! - Never creates or reads `node_modules`.
//! - Never executes install/lifecycle scripts (`preinstall`, `install`,
//!   `postinstall`, `prepare`, etc.).
//! - Offline by default: serves packages from [`vaeljs_npm::CasStore`] (and
//!   `vael.lock`), consulting the npm registry over [`vaeljs_remote::RemoteClient`]
//!   only when remote loading is enabled and `--offline` is not set.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use url::Url;
use vaeljs_module_policy::is_path_specifier;
use vaeljs_npm::{
    CasStore, DEFAULT_REGISTRY_ORIGIN, ExportsResolver, LOCKFILE_NAME, LoadedNpmModule, Lockfile,
    MAX_DISCOVERY_DEPTH, NpmCjsTarget, NpmLimits, NpmReferrerResolution, NpmResolveOutcome,
    NpmResolvedFile, NpmRootRequest, NpmSpecifier, NpmrcConfig, PackageName,
    ProjectPackageResolver, ProjectResolution, RemoteNpmRegistry, ResolvedNpmGraph, ResolverError,
    TargetPlatform, VersionConstraint, declared_lockfile_pins,
    resolve_requests_with_lockfile_and_npmrc_and_peer_policy, split_bare_package_specifier,
    unambiguous_lockfile_pins, workspace_lock_dir,
};
use vaeljs_remote::{RemoteClient, RemoteOptions};

use crate::loader::{is_windows_drive_path, is_windows_verbatim_path};

const NPMRC_NAME: &str = ".npmrc";

/// Runtime configuration for `npm:` and `package.json` module resolution.
#[derive(Clone, Debug)]
pub struct NpmOptions {
    enabled: bool,
    frozen_lockfile: bool,
    offline: bool,
    auto_install_peers: bool,
    cache_dir: Option<PathBuf>,
    registry_origin: String,
    registry_origin_overridden: bool,
    discover_project_npmrc: bool,
    discover_workspace_lock: bool,
    allow_project_npmrc_auth: bool,
    npmrc_home_dir: Option<PathBuf>,
    #[cfg(all(test, feature = "node-compat", not(target_arch = "wasm32")))]
    small_package_meta_cache_for_tests: bool,
}

impl Default for NpmOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            frozen_lockfile: false,
            offline: false,
            auto_install_peers: true,
            cache_dir: None,
            registry_origin: DEFAULT_REGISTRY_ORIGIN.to_owned(),
            registry_origin_overridden: false,
            discover_project_npmrc: true,
            discover_workspace_lock: true,
            allow_project_npmrc_auth: false,
            npmrc_home_dir: None,
            #[cfg(all(test, feature = "node-compat", not(target_arch = "wasm32")))]
            small_package_meta_cache_for_tests: false,
        }
    }
}

impl NpmOptions {
    /// Creates default npm options: enabled, unlocked, and using the default
    /// CAS cache directory (`$XDG_CACHE_HOME/vaeljs/packages` or
    /// `$HOME/.cache/vaeljs/packages`).
    pub fn new() -> Self {
        Self::default()
    }

    /// Enables or disables `npm:` and project `package.json` resolution at runtime.
    pub fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// When `true`, refuses any npm resolution not already pinned in `vael.lock`
    /// or failing integrity verification.
    pub fn with_frozen_lockfile(mut self, frozen: bool) -> Self {
        self.frozen_lockfile = frozen;
        self
    }

    /// When `true`, refuses all network registry fetches and resolves strictly
    /// from the verified CAS cache (and `vael.lock`).
    pub fn with_offline(mut self, offline: bool) -> Self {
        self.offline = offline;
        self
    }

    /// When `true` (the default), missing required `peerDependencies`
    /// are auto-installed; `false` (`--no-peer`) fails closed for peers
    /// the project does not declare. Project-declared peers are still
    /// synthesized from their declared/locked pins under `--no-peer`,
    /// and always take precedence over the synthesized range.
    pub fn with_auto_install_peers(mut self, enabled: bool) -> Self {
        self.auto_install_peers = enabled;
        self
    }

    /// Overrides the CAS cache root directory used for npm packages.
    pub fn with_cache_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.cache_dir = Some(dir.into());
        self
    }

    #[cfg(all(test, feature = "node-compat", not(target_arch = "wasm32")))]
    pub(crate) fn with_small_package_meta_cache_for_tests(mut self) -> Self {
        self.small_package_meta_cache_for_tests = true;
        self
    }

    /// Overrides the npm registry origin URL (defaults to `https://registry.npmjs.org`).
    pub fn with_registry_origin(mut self, origin: impl Into<String>) -> Self {
        self.registry_origin = origin.into().trim_end_matches('/').to_owned();
        self.registry_origin_overridden = true;
        self
    }

    /// Returns whether `npm:` and `package.json` resolution is enabled.
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Returns whether `--frozen-lockfile` mode is enabled.
    pub fn is_frozen_lockfile(&self) -> bool {
        self.frozen_lockfile
    }

    /// Returns whether `--offline` mode is enabled.
    pub fn is_offline(&self) -> bool {
        self.offline
    }

    /// Returns whether missing required peers are auto-installed.
    pub fn auto_install_peers(&self) -> bool {
        self.auto_install_peers
    }

    /// Returns the explicit CAS cache directory, if configured.
    pub fn cache_dir(&self) -> Option<&Path> {
        self.cache_dir.as_deref()
    }

    /// Returns the configured npm registry origin URL.
    pub fn registry_origin(&self) -> &str {
        &self.registry_origin
    }

    /// Controls whether project-level `.npmrc` discovery is enabled (defaults
    /// to `true`; CLI `--no-config` sets this to `false`).
    pub fn with_discover_project_npmrc(mut self, discover: bool) -> Self {
        self.discover_project_npmrc = discover;
        self
    }

    /// Allow npm and JSR lock lookup to read Vael manifests for workspace
    /// membership. Disable for `--no-config`; ordinary lock lookup remains.
    pub fn with_discover_workspace_lock(mut self, discover: bool) -> Self {
        self.discover_workspace_lock = discover;
        self
    }

    /// Explicitly opts in to reading auth directives and `${ENV_VAR}`
    /// interpolation from project-level `.npmrc` files (defaults to `false`).
    ///
    /// Leave `false` for untrusted repositories so credentials and `${ENV_VAR}`
    /// expansion are only read from user-level `~/.npmrc`.
    pub fn with_allow_project_npmrc_auth(mut self, allow: bool) -> Self {
        self.allow_project_npmrc_auth = allow;
        self
    }

    /// Overrides the home directory used to locate `~/.npmrc`.
    pub fn with_npmrc_home_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.npmrc_home_dir = Some(dir.into());
        self
    }

    /// Returns whether project-level `.npmrc` discovery is enabled.
    pub fn discover_project_npmrc(&self) -> bool {
        self.discover_project_npmrc
    }

    /// Returns whether auth directives and `${ENV_VAR}` interpolation from
    /// project-level `.npmrc` files are allowed.
    pub fn allow_project_npmrc_auth(&self) -> bool {
        self.allow_project_npmrc_auth
    }

    /// Returns the overridden home directory used to locate `~/.npmrc`, if set.
    pub fn npmrc_home_dir(&self) -> Option<&Path> {
        self.npmrc_home_dir.as_deref()
    }
}

/// Outcome of resolving a bare specifier or `#imports` from a local project `package.json`.
pub(crate) enum ProjectTarget {
    LocalFile(PathBuf),
    NpmModule(Url),
}

/// Outcome of resolving an import specifier issued by an `npm://` module.
pub(crate) enum NpmReferrerAction {
    /// Resolved to another virtual `npm://` URL inside the verified graph.
    ResolvedUrl(Url),
    /// A canonical `vael:*` built-in specifier.
    DelegateVaelBuiltin(String),
    /// A canonical `node:*` built-in specifier.
    DelegateNodeBuiltin(String),
}

struct LockfileSlot {
    lock_path: PathBuf,
    persist_on_change: bool,
    lockfile: Lockfile,
}

/// Manages `package.json` discovery, `vael.lock` verification/updates, and
/// `CasStore`-backed virtual `npm://` module loading for one [`crate::Runtime`].
pub(crate) struct NpmLoader {
    options: NpmOptions,
    remote: Option<RemoteClient>,
    cas_root: Option<PathBuf>,
    manifest_root: Option<PathBuf>,
    npm_cjs: bool,
    graph: RefCell<Option<ResolvedNpmGraph>>,
    projects: RefCell<BTreeMap<PathBuf, Option<ProjectPackageResolver>>>,
    lockfiles: RefCell<BTreeMap<PathBuf, LockfileSlot>>,
    npmrcs: RefCell<BTreeMap<PathBuf, NpmrcConfig>>,
    jsr_lock_dir: RefCell<Option<PathBuf>>,
    locked_jsr_urls: RefCell<BTreeSet<String>>,
}

impl NpmLoader {
    #[cfg(feature = "node-compat")]
    pub(crate) fn with_virtual_entry<T>(
        &self,
        path: &str,
        operation: impl FnOnce(
            vaeljs_npm::virtual_fs::VirtualEntry<'_>,
        ) -> Result<T, vaeljs_npm::virtual_fs::VirtualFsError>,
    ) -> Result<T, vaeljs_npm::virtual_fs::VirtualFsError> {
        use vaeljs_npm::virtual_fs::VirtualFsError::NotFound;
        let tail = vaeljs_node_core::url::npm_fs_path(path).ok_or(NotFound)?;
        let graph = self.graph.borrow();
        operation(graph.as_ref().ok_or(NotFound)?.virtual_fs_entry(&tail)?)
    }

    pub(crate) fn new(
        options: NpmOptions,
        remote: Option<RemoteClient>,
        remote_cache_dir: Option<PathBuf>,
        manifest_root: Option<PathBuf>,
    ) -> Self {
        let cas_root = options
            .cache_dir
            .clone()
            .or(remote_cache_dir)
            .or_else(|| RemoteOptions::new().cache_dir().map(Path::to_path_buf));
        Self {
            options,
            remote,
            cas_root,
            manifest_root,
            npm_cjs: true,
            graph: RefCell::new(None),
            projects: RefCell::new(BTreeMap::new()),
            lockfiles: RefCell::new(BTreeMap::new()),
            npmrcs: RefCell::new(BTreeMap::new()),
            jsr_lock_dir: RefCell::new(None),
            locked_jsr_urls: RefCell::new(BTreeSet::new()),
        }
    }

    pub(crate) fn is_enabled(&self) -> bool {
        self.options.enabled
    }

    /// CAS root used for locked packages. GitHub packages use this even when
    /// `--no-npm` has disabled `npm:` resolution.
    pub(crate) fn cache_root(&self) -> Option<&Path> {
        self.cas_root.as_deref()
    }

    #[cfg(test)]
    pub(crate) fn graph_cas_verified_read_count(&self) -> Option<usize> {
        self.graph
            .borrow()
            .as_ref()
            .map(|graph| graph.cas().verified_read_count())
    }

    /// Directory of the configured manifest, when the runtime has one.
    pub(crate) fn manifest_root(&self) -> Option<&Path> {
        self.manifest_root.as_deref()
    }

    /// Whether a missing GitHub pin may be fetched. Frozen and offline stay closed.
    pub(crate) fn github_fetch_allowed(&self) -> bool {
        !self.options.frozen_lockfile && !self.options.offline
    }

    /// Loads a locked npm package key into the graph and returns its `npm://` URL.
    ///
    /// Used by a `github-pkg://` module whose `dependencies.npm` pins `pkg_key`.
    /// The load is from `vael.lock` and the CAS. It does not contact a registry.
    pub(crate) fn resolve_pinned_npm_key(
        &self,
        pkg_key: &str,
        subpath: Option<&str>,
        lock_dir: &Path,
    ) -> Result<Url, String> {
        if !self.options.enabled {
            return Err("npm module resolution is disabled (--no-npm)".to_owned());
        }
        let cas = self.cas_store()?;
        let _ = self.ensure_lockfile_slot(lock_dir, Some(lock_dir))?;
        let lockfiles = self.lockfiles.borrow();
        let slot = lockfiles
            .get(lock_dir)
            .ok_or_else(|| "internal error: missing lockfile slot".to_owned())?;
        if let Some(url) = self
            .graph
            .borrow()
            .as_ref()
            .and_then(|graph| pinned_instance_url(graph, pkg_key, subpath))
        {
            return Ok(url);
        }
        let (sub_graph, url) = vaeljs_npm::load_locked_npm_package(
            &slot.lockfile,
            &cas,
            pkg_key,
            subpath,
            self.options.registry_origin.as_str(),
        )
        .map_err(|err| err.to_string())?;
        drop(lockfiles);
        self.merge_graph(sub_graph);
        Ok(url)
    }

    fn merge_graph(&self, sub_graph: ResolvedNpmGraph) {
        let mut graph_slot = self.graph.borrow_mut();
        if let Some(existing) = graph_slot.as_mut() {
            existing.merge(sub_graph);
        } else {
            #[cfg(all(test, feature = "node-compat", not(target_arch = "wasm32")))]
            let sub_graph = if self.options.small_package_meta_cache_for_tests {
                vaeljs_npm::test_support::with_small_package_meta_cache(sub_graph)
            } else {
                sub_graph
            };
            *graph_slot = Some(sub_graph);
        }
    }

    /// Enables or disables CommonJS facades inside `npm:` (`--no-npm-cjs`).
    pub(crate) fn set_npm_cjs(&mut self, enabled: bool) {
        self.npm_cjs = enabled;
    }

    /// Returns whether CommonJS facades are enabled for this loader.
    pub(crate) fn npm_cjs(&self) -> bool {
        self.npm_cjs
    }

    /// Resolves an explicit `npm:...` specifier from a local referrer.
    pub(crate) fn resolve_npm_specifier(
        &self,
        specifier_str: &str,
        referrer: &str,
    ) -> Result<Url, String> {
        if !self.options.enabled {
            return Err("npm module resolution is disabled (--no-npm)".to_owned());
        }
        let spec = NpmSpecifier::parse(specifier_str).map_err(|err| err.to_string())?;
        let req = NpmRootRequest::from_specifier(&spec).map_err(|err| err.to_string())?;

        let referrer_dir = local_referrer_dir(referrer)?;
        let project = self.discover_project_for_dir(&referrer_dir)?;
        let project_dir = project.as_ref().map(|proj| proj.root_dir().to_path_buf());
        let lock_dir = self.ensure_lockfile_slot(&referrer_dir, project_dir.as_deref())?;

        self.ensure_request_resolved(&req, &referrer_dir, &lock_dir, project.as_ref())?;
        let graph_borrow = self.graph.borrow();
        let graph = graph_borrow
            .as_ref()
            .ok_or_else(|| "internal error: npm graph not initialized".to_owned())?;
        let url = graph
            .resolve_root_specifier_with_cjs(&spec, self.npm_cjs)
            .map_err(|err| err.to_string())?;
        Ok(if self.npm_cjs && spec.subpath().is_none() {
            graph.esm_json_root_facade(url)
        } else {
            url
        })
    }

    /// Resolves a bare package specifier or `#...` import against the nearest
    /// project `package.json` for a local referrer.
    ///
    /// Returns `Ok(None)` if no `package.json` was discovered or if the specifier
    /// is a path / scheme that must not be intercepted.
    pub(crate) fn resolve_project_specifier(
        &self,
        specifier: &str,
        referrer: &str,
    ) -> Result<Option<ProjectTarget>, String> {
        if !self.options.enabled {
            return Ok(None);
        }
        if is_path_specifier(specifier) || specifier.contains(':') {
            return Ok(None);
        }
        let referrer_dir = local_referrer_dir(referrer)?;
        let Some(project) = self.discover_project_for_dir(&referrer_dir)? else {
            return Ok(None);
        };

        // Resolve local `#imports` and package self-references directly without
        // touching CasStore (works even when XDG_CACHE_HOME/HOME are unset).
        if let Some(local_res) = project
            .resolve_local_specifier(specifier)
            .map_err(|err| err.to_string())?
        {
            return match local_res {
                ProjectResolution::NotIntercepted => Ok(None),
                ProjectResolution::LocalFile { path, .. } => {
                    Ok(Some(ProjectTarget::LocalFile(path)))
                }
                ProjectResolution::NpmModule(url) => Ok(Some(ProjectTarget::NpmModule(url))),
            };
        }

        let target_name = if specifier.starts_with('#') {
            let proj_name = project
                .package_json()
                .name
                .as_deref()
                .unwrap_or("<project>");
            match ExportsResolver::resolve_project_import(
                project.package_json(),
                project.root_dir(),
                proj_name,
                specifier,
            )
            .map_err(|err| err.to_string())?
            {
                vaeljs_npm::PackageImportTarget::ExternalPackage { name, .. } => name,
                vaeljs_npm::PackageImportTarget::InternalFile(_) => {
                    unreachable!("InternalFile is handled by resolve_local_specifier")
                }
            }
        } else {
            split_bare_package_specifier(specifier)
                .map_err(|err| err.to_string())?
                .0
        };

        let Some((range_str, optional)) = project.dependency_constraint(&target_name) else {
            return Err(format!(
                "package `{target_name}` is not declared in project package.json dependencies"
            ));
        };
        let constraint = VersionConstraint::parse(range_str).map_err(|err| err.to_string())?;
        let req = NpmRootRequest {
            name: target_name,
            constraint,
            optional,
        };
        let lock_dir = self.ensure_lockfile_slot(&referrer_dir, Some(project.root_dir()))?;
        self.ensure_request_resolved(&req, &referrer_dir, &lock_dir, Some(&project))?;

        let graph_borrow = self.graph.borrow();
        let graph = graph_borrow
            .as_ref()
            .ok_or_else(|| "internal error: npm graph not initialized".to_owned())?;
        match project
            .resolve_specifier_with_cjs(specifier, graph, self.npm_cjs)
            .map_err(|err| err.to_string())?
        {
            ProjectResolution::NotIntercepted => Ok(None),
            ProjectResolution::NpmModule(url) => {
                Ok(Some(ProjectTarget::NpmModule(if self.npm_cjs {
                    graph.esm_json_root_facade_for_bare(specifier, url)
                } else {
                    url
                })))
            }
            ProjectResolution::LocalFile { path, .. } => Ok(Some(ProjectTarget::LocalFile(path))),
        }
    }

    /// Resolves an import specifier issued from inside an already-resolved
    /// virtual `npm://` referrer module.
    pub(crate) fn resolve_from_npm_referrer(
        &self,
        referrer: &Url,
        specifier: &str,
    ) -> Result<NpmReferrerAction, String> {
        if !self.options.enabled {
            return Err("npm module resolution is disabled (--no-npm)".to_owned());
        }
        let graph_borrow = self.graph.borrow();
        let graph = graph_borrow
            .as_ref()
            .ok_or_else(|| format!("npm module `{referrer}` is not in the resolved graph"))?;
        if self.npm_cjs {
            return match graph
                .resolve_from_npm_referrer_with_cjs(referrer, specifier, true)
                .map_err(|err| err.to_string())?
            {
                NpmResolveOutcome::NpmModule(file) => Ok(NpmReferrerAction::ResolvedUrl(
                    graph.esm_json_root_facade_for_bare(specifier, file.url),
                )),
                NpmResolveOutcome::VaelBuiltin(s) => Ok(NpmReferrerAction::DelegateVaelBuiltin(s)),
                NpmResolveOutcome::NodeBuiltin(s) => Ok(NpmReferrerAction::DelegateNodeBuiltin(s)),
            };
        }
        match graph
            .resolve_from_npm_referrer(referrer, specifier)
            .map_err(|err| err.to_string())?
        {
            NpmReferrerResolution::NpmUrl(url) => Ok(NpmReferrerAction::ResolvedUrl(url)),
            NpmReferrerResolution::VaelBuiltin(s) => Ok(NpmReferrerAction::DelegateVaelBuiltin(s)),
            NpmReferrerResolution::NodeBuiltin(s) => Ok(NpmReferrerAction::DelegateNodeBuiltin(s)),
        }
    }

    /// Whether the referrer package declares `specifier`'s package name.
    pub(crate) fn referrer_declares_package(
        &self,
        referrer: &Url,
        specifier: &str,
    ) -> Result<bool, String> {
        let graph_borrow = self.graph.borrow();
        let graph = graph_borrow
            .as_ref()
            .ok_or_else(|| format!("npm module `{referrer}` is not in the resolved graph"))?;
        graph
            .referrer_declares_package(referrer, specifier)
            .map_err(|err| err.to_string())
    }

    /// Whether `caller` and `filename` are the same instance and `filename` is a real tree file.
    pub(crate) fn caller_owns_instance_file(&self, caller: &Url, filename: &Url) -> bool {
        self.graph
            .borrow()
            .as_ref()
            .is_some_and(|graph| graph.caller_owns_instance_file(caller, filename))
    }

    /// Classifies and reads verified bytes for a CJS-capable `npm://` URL.
    pub(crate) fn load_classified(&self, url: &Url) -> Result<(NpmResolvedFile, Vec<u8>), String> {
        if !self.options.enabled {
            return Err("npm module loading is disabled (--no-npm)".to_owned());
        }
        let graph_borrow = self.graph.borrow();
        let graph = graph_borrow
            .as_ref()
            .ok_or_else(|| format!("npm module `{url}` is not in the resolved graph"))?;
        let file = graph.classify_url(url).map_err(|err| err.to_string())?;
        let bytes = graph
            .read_resolved_file_bytes(&file, usize::MAX)
            .map_err(|err| err.to_string())?;
        Ok((file, bytes))
    }

    /// Reads verified CAS bytes for an already-classified `NpmResolvedFile`
    /// without re-running `package.json` classification or re-reading `.tree`.
    pub(crate) fn read_resolved_cjs_file(
        &self,
        file: &NpmResolvedFile,
        max_bytes: usize,
    ) -> Result<Vec<u8>, String> {
        if !self.options.enabled {
            return Err("npm module loading is disabled (--no-npm)".to_owned());
        }
        let graph_borrow = self.graph.borrow();
        let graph = graph_borrow
            .as_ref()
            .ok_or_else(|| format!("npm module `{}` is not in the resolved graph", file.url))?;
        graph
            .read_resolved_file_bytes(file, max_bytes)
            .map_err(|err| err.to_string())
    }

    /// Confined `require()` resolution for an `npm://` parent.
    pub(crate) fn resolve_cjs_specifier(
        &self,
        parent: &Url,
        specifier: &str,
        is_bare_node_builtin: impl Fn(&str) -> bool,
    ) -> Result<NpmCjsTarget, vaeljs_npm::ResolverError> {
        let graph_borrow = self.graph.borrow();
        let graph =
            graph_borrow
                .as_ref()
                .ok_or_else(|| vaeljs_npm::ResolverError::UnresolvedTarget {
                    reason: format!("npm module `{parent}` is not in the resolved graph"),
                })?;
        graph.resolve_cjs_specifier_with_builtins(parent, specifier, is_bare_node_builtin)
    }

    /// Confined `require()` resolution for an `npm://` parent during CJS
    /// re-export discovery, debiting non-cached metadata reads against `budget`.
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    pub(crate) fn resolve_cjs_specifier_with_budget(
        &self,
        parent: &Url,
        specifier: &str,
        is_bare_node_builtin: impl Fn(&str) -> bool,
        budget: &vaeljs_npm::CjsDiscoveryBudget,
    ) -> Result<NpmCjsTarget, vaeljs_npm::ResolverError> {
        let graph_borrow = self.graph.borrow();
        let graph =
            graph_borrow
                .as_ref()
                .ok_or_else(|| vaeljs_npm::ResolverError::UnresolvedTarget {
                    reason: format!("npm module `{parent}` is not in the resolved graph"),
                })?;
        graph.resolve_cjs_specifier_with_budget(parent, specifier, is_bare_node_builtin, budget)
    }

    /// Loads and content-verifies a virtual `npm://` module from [`CasStore`].
    pub(crate) fn load_module(&self, url: &Url) -> Result<LoadedNpmModule, String> {
        if !self.options.enabled {
            return Err("npm module loading is disabled (--no-npm)".to_owned());
        }
        let graph_borrow = self.graph.borrow();
        let graph = graph_borrow
            .as_ref()
            .ok_or_else(|| format!("npm module `{url}` is not in the resolved graph"))?;
        graph
            .load_module_verified(url)
            .map_err(|err| err.to_string())
    }

    /// Reads verified CAS bytes for an attribute import (`json`, `text`, `bytes`).
    pub(crate) fn read_pinned_bytes(&self, url: &Url) -> Result<Vec<u8>, String> {
        if !self.options.enabled {
            return Err("npm module loading is disabled (--no-npm)".to_owned());
        }
        let graph_borrow = self.graph.borrow();
        let graph = graph_borrow
            .as_ref()
            .ok_or_else(|| format!("npm module `{url}` is not in the resolved graph"))?;
        graph.read_pinned_bytes(url).map_err(|err| err.to_string())
    }

    pub(crate) fn cas_for_jsr(&self) -> Result<CasStore, String> {
        self.cas_store()
    }

    /// Reads `vael.lock` for a local referrer, remembering the directory so a
    /// later `jsr.io` referrer can reuse it. `--no-npm` does not disable this.
    ///
    /// QuickJS passes raw OS paths, including Windows drive paths (`C:\...`) and
    /// verbatim paths (`\\?\C:\...`), not only `file:` URLs. A non-file scheme
    /// falls back to a directory remembered from an earlier local referrer.
    ///
    /// A `vael.jsonc` workspace member reads the root lockfile via
    /// [`workspace_lock_dir`], not a nearer member file and not an ancestor
    /// outside that workspace.
    pub(crate) fn lockfile_for_jsr(&self, referrer: &str) -> Result<Option<Lockfile>, String> {
        if let Some(dir) = local_referrer_dir(referrer).ok()
            && let Some((found, lockfile)) =
                jsr_lock_near(&dir, self.options.discover_workspace_lock)?
        {
            *self.jsr_lock_dir.borrow_mut() = Some(found);
            return Ok(Some(lockfile));
        }
        if let Some(dir) = self.jsr_lock_dir.borrow().clone() {
            return Ok(vaeljs_npm::read_lockfile_near(&dir)?.map(|(_, lock)| lock));
        }
        if let Some(dir) = &self.manifest_root
            && let Some((found, lockfile)) = vaeljs_npm::read_lockfile_near(dir)?
        {
            *self.jsr_lock_dir.borrow_mut() = Some(found);
            return Ok(Some(lockfile));
        }
        Ok(None)
    }

    pub(crate) fn remember_locked_jsr(&self, url: &str) {
        self.locked_jsr_urls.borrow_mut().insert(url.to_owned());
    }

    pub(crate) fn is_locked_jsr_url(&self, url: &str) -> bool {
        self.locked_jsr_urls.borrow().contains(url)
    }

    pub(crate) fn jsr_project_dir(&self) -> Option<PathBuf> {
        self.jsr_lock_dir.borrow().clone()
    }

    fn cas_store(&self) -> Result<CasStore, String> {
        let root = self.cas_root.as_deref().ok_or_else(|| {
            "no CAS cache directory is configured; set XDG_CACHE_HOME, HOME, or NpmOptions::with_cache_dir"
                .to_owned()
        })?;
        Ok(CasStore::new(root))
    }

    fn discover_project_for_dir(
        &self,
        dir: &Path,
    ) -> Result<Option<ProjectPackageResolver>, String> {
        let canon = match std::fs::canonicalize(dir) {
            Ok(p) => p,
            Err(_) => return Ok(None),
        };
        if let Some(cached) = self.projects.borrow().get(&canon) {
            return Ok(cached.clone());
        }
        let discovered = ProjectPackageResolver::discover(&canon).map_err(|err| err.to_string())?;
        self.projects.borrow_mut().insert(canon, discovered.clone());
        Ok(discovered)
    }

    fn ensure_lockfile_slot(
        &self,
        referrer_dir: &Path,
        project_dir: Option<&Path>,
    ) -> Result<PathBuf, String> {
        let workspace_root =
            workspace_lock_for(referrer_dir, self.options.discover_workspace_lock)?;
        let (lock_dir, persist_on_change) = if let Some(dir) = workspace_root {
            // A vael.jsonc workspace owns one lockfile at the root, even when a
            // member directory has its own package.json.
            (dir, true)
        } else if let Some(dir) = project_dir {
            (dir.to_path_buf(), true)
        } else if let Some(dir) = &self.manifest_root {
            (dir.clone(), true)
        } else if let Some(existing_dir) = find_existing_lockfile_dir(referrer_dir) {
            (existing_dir, true)
        } else {
            (referrer_dir.to_path_buf(), false)
        };

        if self.lockfiles.borrow().contains_key(&lock_dir) {
            return Ok(lock_dir);
        }

        let lock_path = lock_dir.join(LOCKFILE_NAME);
        let slot = if std::fs::symlink_metadata(&lock_path).is_ok() {
            let lockfile = Lockfile::read_from_path(&lock_path).map_err(|err| err.to_string())?;
            LockfileSlot {
                lock_path,
                persist_on_change: true,
                lockfile,
            }
        } else if self.options.frozen_lockfile {
            return Err(format!(
                "vael.lock not found at `{}` (required by --frozen-lockfile)",
                lock_path.display()
            ));
        } else {
            LockfileSlot {
                lock_path,
                persist_on_change,
                lockfile: Lockfile::new(),
            }
        };

        self.lockfiles.borrow_mut().insert(lock_dir.clone(), slot);
        Ok(lock_dir)
    }

    fn discover_npmrc_dir(&self, referrer_dir: &Path, project_dir: Option<&Path>) -> PathBuf {
        if let Some(dir) = project_dir {
            return dir.to_path_buf();
        }
        if let Some(dir) = &self.manifest_root {
            return dir.clone();
        }
        if let Some(dir) = find_existing_npmrc_dir(referrer_dir) {
            return dir;
        }
        referrer_dir.to_path_buf()
    }

    fn load_npmrc_for_dir(&self, project_dir: Option<&Path>) -> Result<NpmrcConfig, String> {
        let key = project_dir
            .map(|dir| std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()))
            .unwrap_or_default();
        if let Some(cached) = self.npmrcs.borrow().get(&key) {
            return Ok(cached.clone());
        }
        let home_dir = self.options.npmrc_home_dir.clone().or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .filter(|val| !val.is_empty())
                .map(PathBuf::from)
        });
        let config = NpmrcConfig::load_for_project_with_options(
            project_dir.map(|_| key.as_path()),
            home_dir.as_deref(),
            &|name| std::env::var(name).ok(),
            self.options.allow_project_npmrc_auth,
        )
        .map_err(|err| err.to_string())?;
        self.npmrcs.borrow_mut().insert(key, config.clone());
        Ok(config)
    }

    fn ensure_request_resolved(
        &self,
        req: &NpmRootRequest,
        referrer_dir: &Path,
        lock_dir: &Path,
        project: Option<&ProjectPackageResolver>,
    ) -> Result<(), String> {
        let constraint_str = req.constraint.to_string();
        if self
            .graph
            .borrow()
            .as_ref()
            .is_some_and(|g| g.root_instance_id(&req.name, &constraint_str).is_some())
        {
            return Ok(());
        }

        let npmrc_dir = if self.options.discover_project_npmrc {
            Some(self.discover_npmrc_dir(referrer_dir, project.map(|p| p.root_dir())))
        } else {
            None
        };
        let npmrc = self.load_npmrc_for_dir(npmrc_dir.as_deref())?;
        let effective_origin =
            if !self.options.registry_origin_overridden && npmrc.has_explicit_default_registry() {
                npmrc.default_registry_origin().to_owned()
            } else {
                self.options.registry_origin.clone()
            };

        let cas = self.cas_store()?;
        let registry = if !self.options.offline {
            self.remote.as_ref().map(|client| {
                RemoteNpmRegistry::with_client_and_npmrc(
                    &effective_origin,
                    client.clone(),
                    npmrc.clone(),
                    self.options.registry_origin_overridden,
                )
            })
        } else {
            None
        };
        let registry_ref = registry.as_ref().map(|r| r as &dyn vaeljs_npm::NpmRegistry);

        let mut lockfiles = self.lockfiles.borrow_mut();
        let slot = lockfiles
            .get_mut(lock_dir)
            .ok_or_else(|| "internal error: missing lockfile slot".to_owned())?;

        let mut requests = vec![req.clone()];
        let mut seen_peers = BTreeSet::from([req.name.clone()]);
        let max_attempts = 1 + project.map_or(0, |p| {
            p.package_json().dependencies.len()
                + p.package_json().dev_dependencies.len()
                + p.package_json().optional_dependencies.len()
        });

        // Declared peer pins are seeded strictly from
        // `lockfile.specifiers` entries matching the project's declared
        // specs (exact locked version when pinned, otherwise the manifest
        // range), keyed by fetch name via `declared_lockfile_pins`: a lazy
        // resolve reuses the locked peer version instead of selecting a
        // newer release, and a declared peer still binds under
        // `--no-peer`. Auto-peer pins are the unambiguous specifier
        // fallback only; transitive-only locked packages never pin a peer.
        // Dual-listed `optionalDependencies` names follow
        // `root_requests`: the optional entry wins and is not also
        // declared as a required dependency.
        let declared_specs: Vec<(String, String)> = project.map_or_else(Vec::new, |proj| {
            let pkg = proj.package_json();
            let mut specs = Vec::new();
            for (name, range) in &pkg.dependencies {
                if pkg.optional_dependencies.contains_key(name) {
                    continue;
                }
                specs.push((name.clone(), range.clone()));
            }
            for (name, range) in &pkg.optional_dependencies {
                specs.push((name.clone(), range.clone()));
            }
            for (name, range) in &pkg.dev_dependencies {
                if pkg.dependencies.contains_key(name)
                    || pkg.optional_dependencies.contains_key(name)
                {
                    continue;
                }
                specs.push((name.clone(), range.clone()));
            }
            specs
        });
        let declared_peer_pins = declared_lockfile_pins(&slot.lockfile, &declared_specs);
        let auto_peer_pins = unambiguous_lockfile_pins(&slot.lockfile);

        let (sub_graph, modified) = loop {
            match resolve_requests_with_lockfile_and_npmrc_and_peer_policy(
                &requests,
                &mut slot.lockfile,
                &cas,
                registry_ref,
                &effective_origin,
                self.options.frozen_lockfile,
                self.options.offline,
                NpmLimits::default(),
                &TargetPlatform::current(),
                Some(&npmrc),
                self.options.registry_origin_overridden,
                self.options.auto_install_peers,
                &auto_peer_pins,
                &declared_peer_pins,
            ) {
                Ok(res) => break res,
                Err(ResolverError::MissingPeerDependency { ref peer, .. })
                    if !self.options.auto_install_peers && requests.len() < max_attempts =>
                {
                    let Some(proj) = project else {
                        return Err(format!(
                            "package `{}` requires peer `{peer}`, which is missing",
                            req.name
                        ));
                    };
                    let peer_name = PackageName::parse(peer).map_err(|e| e.to_string())?;
                    if !seen_peers.insert(peer_name.clone()) {
                        return Err(format!("missing peer dependency `{peer}`"));
                    }
                    let Some((range_str, optional)) = proj.dependency_constraint(&peer_name) else {
                        return Err(format!(
                            "package `{}` requires peer `{peer}`, which is not declared in project package.json",
                            req.name
                        ));
                    };
                    let constraint =
                        VersionConstraint::parse(range_str).map_err(|e| e.to_string())?;
                    requests.push(NpmRootRequest {
                        name: peer_name,
                        constraint,
                        optional,
                    });
                }
                Err(err) => return Err(err.to_string()),
            }
        };

        if modified
            && slot.persist_on_change
            && !self.options.frozen_lockfile
            && !self.options.offline
        {
            slot.lockfile
                .write_atomic(&slot.lock_path)
                .map_err(|err| err.to_string())?;
        }

        self.merge_graph(sub_graph);
        Ok(())
    }
}

/// Workspace root lock when `start` is inside a `vael.jsonc` workspace.
///
fn workspace_lock_for(start: &Path, discover: bool) -> Result<Option<PathBuf>, String> {
    if discover {
        workspace_lock_dir(start).map_err(|err| err.to_string())
    } else {
        Ok(None)
    }
}

/// A missing root lock is absence, not a walk into a lock outside the
/// workspace. Standalone directories keep [`vaeljs_npm::read_lockfile_near`].
fn jsr_lock_near(start: &Path, discover: bool) -> Result<Option<(PathBuf, Lockfile)>, String> {
    match workspace_lock_for(start, discover)? {
        Some(root) => read_regular_lock(&root),
        None => vaeljs_npm::read_lockfile_near(start),
    }
}

fn read_regular_lock(dir: &Path) -> Result<Option<(PathBuf, Lockfile)>, String> {
    let path = dir.join(LOCKFILE_NAME);
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            Err("refusing to read a symlinked vael.lock".to_owned())
        }
        Ok(_) => {
            let lockfile = Lockfile::read_from_path(&path).map_err(|err| err.to_string())?;
            Ok(Some((dir.to_path_buf(), lockfile)))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.to_string()),
    }
}

fn pinned_instance_url(
    graph: &ResolvedNpmGraph,
    pkg_key: &str,
    subpath: Option<&str>,
) -> Option<Url> {
    let instance_id = graph.instances().iter().find_map(|(id, pkg)| {
        let key = if pkg.ctx == "0" {
            format!("{}@{}", pkg.name, pkg.version)
        } else {
            format!("{}@{}~{}", pkg.name, pkg.version, pkg.ctx)
        };
        (key == pkg_key).then(|| id.clone())
    })?;
    graph.resolve_instance_entry(&instance_id, subpath).ok()
}

/// Directory containing a local module referrer.
///
/// QuickJS local module names are raw OS paths, not only `file:` URLs. Windows
/// verbatim paths (`\\?\C:\...`) are checked before [`Url::parse`], which
/// rejects `\\?\`, and drive paths (`C:\...`, `C:/...`) are checked before that
/// parser can treat `C:` as a scheme. Non-file schemes (`https:`, `http:`,
/// `npm:`, `github-pkg:`, `jsr:`, `vael:`, `node:`) and an empty referrer are
/// errors so [`NpmLoader::lockfile_for_jsr`] can fall back to a remembered
/// directory.
pub(crate) fn local_referrer_dir(referrer: &str) -> Result<PathBuf, String> {
    if referrer.is_empty() {
        return Err("cannot resolve npm dependency from empty referrer".to_owned());
    }
    let path = if is_windows_verbatim_path(referrer) || is_windows_drive_path(referrer) {
        PathBuf::from(referrer)
    } else if let Ok(url) = Url::parse(referrer) {
        if url.scheme() != "file" {
            return Err("cannot resolve npm dependency from non-file referrer".to_owned());
        }
        url.to_file_path()
            .map_err(|()| "cannot resolve npm dependency from non-file referrer".to_owned())?
    } else {
        PathBuf::from(referrer)
    };
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => Ok(parent.to_path_buf()),
        _ => Ok(PathBuf::from(".")),
    }
}

fn find_existing_lockfile_dir(start_dir: &Path) -> Option<PathBuf> {
    find_existing_file_dir(start_dir, LOCKFILE_NAME)
}

fn find_existing_npmrc_dir(start_dir: &Path) -> Option<PathBuf> {
    find_existing_file_dir(start_dir, NPMRC_NAME)
}

fn find_existing_file_dir(start_dir: &Path, file_name: &str) -> Option<PathBuf> {
    let mut current = std::fs::canonicalize(start_dir).ok()?;
    for _ in 0..MAX_DISCOVERY_DEPTH {
        let candidate = current.join(file_name);
        if std::fs::symlink_metadata(&candidate).is_ok() {
            return Some(current);
        }
        if !current.pop() {
            break;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parent_of(referrer: &str) -> PathBuf {
        Path::new(referrer)
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    }

    #[test]
    fn local_referrer_dir_uses_native_parents_for_raw_paths() {
        for referrer in [
            "/foo/bar.js",
            "./bar.js",
            "C:/Users/app/direct.js",
            r"C:\Users\app\direct.js",
            r"\\?\C:\Users\app\direct.js",
        ] {
            assert_eq!(
                local_referrer_dir(referrer).unwrap(),
                parent_of(referrer),
                "{referrer}"
            );
        }
    }

    #[test]
    fn local_referrer_dir_accepts_file_urls_this_os_can_map() {
        let referrer = "file:///tmp/app/direct.js";
        let url = Url::parse(referrer).unwrap();
        match url.to_file_path() {
            Ok(path) => {
                let expected = path
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from("."));
                assert_eq!(local_referrer_dir(referrer).unwrap(), expected);
            }
            Err(()) => assert!(local_referrer_dir(referrer).is_err()),
        }
    }

    #[test]
    fn local_referrer_dir_rejects_non_file_schemes() {
        for referrer in [
            "https://jsr.io/@std/assert/1.0.13/mod.ts",
            "http://example.com/a.js",
            "npm://registry.npmjs.org/pkg/1.0.0/mod.js",
            "github-pkg://acme/widgets/mod.ts",
            "jsr:@std/assert@1.0.13",
            "jsr:@scope/pkg",
            "vael:foo",
            "node:fs",
            "",
        ] {
            let error = local_referrer_dir(referrer).expect_err(referrer);
            assert!(
                error.contains("non-file") || error.contains("empty"),
                "{referrer}: {error}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn local_referrer_dir_splits_windows_drive_and_verbatim_paths() {
        assert_eq!(
            local_referrer_dir(r"C:\Users\app\direct.js").unwrap(),
            PathBuf::from(r"C:\Users\app")
        );
        assert_eq!(
            local_referrer_dir("C:/Users/app/direct.js").unwrap(),
            PathBuf::from("C:/Users/app")
        );
        assert_eq!(
            local_referrer_dir(r"\\?\C:\Users\app\direct.js").unwrap(),
            PathBuf::from(r"\\?\C:\Users\app")
        );
    }

    fn loader() -> NpmLoader {
        NpmLoader::new(NpmOptions::new().with_enabled(false), None, None, None)
    }

    fn write_lock(dir: &Path) {
        std::fs::write(
            dir.join("vael.lock"),
            "{\"version\":2,\"specifiers\":{},\"packages\":{}}\n",
        )
        .unwrap();
    }

    #[test]
    fn lockfile_for_jsr_reads_lock_from_a_raw_os_referrer() {
        let tmp = tempfile::tempdir().unwrap();
        write_lock(tmp.path());
        let canonical = std::fs::canonicalize(tmp.path()).unwrap();
        let referrer = canonical.join("direct.js");
        let referrer = referrer.to_str().expect("utf-8 canonical path");
        let found = loader()
            .lockfile_for_jsr(referrer)
            .expect("lock read")
            .expect("raw OS referrer must discover vael.lock");
        assert_eq!(found.version, 2);

        let plain = referrer.trim_start_matches(r"\\?\");
        let file_url = Url::from_file_path(plain).expect("file url");
        let from_url = loader()
            .lockfile_for_jsr(file_url.as_str())
            .expect("file url lock read")
            .expect("file: referrer must discover vael.lock");
        assert_eq!(from_url.version, 2);

        #[cfg(windows)]
        {
            assert!(
                referrer.starts_with(r"\\?\") || is_windows_drive_path(referrer),
                "Windows canonicalize should be a drive or verbatim path, got {referrer}"
            );
            let drive = referrer.trim_start_matches(r"\\?\");
            let from_drive = loader()
                .lockfile_for_jsr(drive)
                .expect("drive path lock read")
                .expect("drive referrer must discover vael.lock");
            assert_eq!(from_drive.version, 2);
            if !referrer.starts_with(r"\\?\") {
                let verbatim = format!(r"\\?\{drive}");
                let from_verbatim = loader()
                    .lockfile_for_jsr(&verbatim)
                    .expect("verbatim lock read")
                    .expect("verbatim referrer must discover vael.lock");
                assert_eq!(from_verbatim.version, 2);
            }
        }
    }

    #[test]
    fn lockfile_for_jsr_ignores_non_file_referrers() {
        let loader = loader();
        for referrer in [
            "https://jsr.io/@std/assert/1.0.13/mod.ts",
            "http://example.com/a.js",
            "npm://registry.npmjs.org/left-pad/1.0.0/index.js",
            "github-pkg://acme/widgets/mod.ts",
            "jsr:@std/assert@1.0.13",
            "jsr:@scope/pkg",
            "vael:fs",
            "node:fs",
            "",
        ] {
            assert!(
                loader.lockfile_for_jsr(referrer).unwrap().is_none(),
                "{referrer}"
            );
        }
    }
}
