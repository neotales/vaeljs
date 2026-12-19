//! `add` and `install` for `npm:`, `jsr:`, and package-form `github:` / `gh:`.
//!
//! The orchestrator resolves, verifies, and publishes into the existing CAS,
//! then writes `vael.lock` version 2 and, for `add` only, the manifest. It does
//! not execute lifecycle scripts, create `node_modules`, or construct an HTTP
//! client. Callers pass an [`NpmRegistry`], a [`JsrRegistry`], and a
//! [`GithubPackageClient`], including in-memory mocks. File-form `github:` /
//! `gh:` is not a package pin: `add` rejects it and `install` skips it.
//!
//! A `vael.jsonc` workspace keeps one `vael.lock` beside the root manifest.
//! `install` collects `npm:`, `jsr:`, and package-form GitHub imports from the
//! root and every member. A directory that is not the root and not inside a
//! declared member is not part of that workspace, even when it sits under the
//! root. `package.json` `"workspaces"` is not read.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use vaeljs_manifest::{
    DiscoveredManifest, GithubPackageSpecifier, MANIFEST_FILE_NAME, MANIFEST_FILE_NAMES,
    MANIFEST_JSON_FILE_NAME, Manifest, NormalizedSpecifier, PackageName as ManifestPackageName,
    discover_manifest, edit_string_member,
};
use vaeljs_remote::jsr::{PackageId as JsrPackageId, Specifier as JsrSpecifier};

use crate::cas::{CasStore, read_bounded_regular_file, sha256_hex};
use crate::github_install::{GithubPackageClient, prepare_github_package, read_locked_github_file};
use crate::jsr_install::{
    JsrInstallError, JsrRegistry, JsrRequest, link_npm_dependencies, resolve_jsr_graph,
};
use crate::lifecycle::{self, LifecyclePolicy};
use crate::lockfile::{
    LOCKFILE_NAME, LOCKFILE_VERSION_V1, LOCKFILE_VERSION_V2, LockedFile, LockedGithubPackage,
    Lockfile, MAX_LOCKFILE_BYTES,
};
use crate::package_json::{MAX_PACKAGE_JSON_BYTES, PackageJson, TargetPlatform};
use crate::resolver::{
    LockRequestOptions, NpmRegistry, NpmRootRequest, ResolvedNpmGraph, ResolverError,
    declared_lockfile_pins, resolve_lock_requests,
    resolve_requests_with_lockfile_and_npmrc_and_peer_policy, unambiguous_lockfile_pins,
};
use crate::semver::{NpmVersion, VersionConstraint};
use crate::specifier::{NpmSpecifier, PackageName};
use crate::tarball::NpmLimits;
use crate::workspace_install::{LockHome, classify_lock_home};

const PACKAGE_JSON: &str = "package.json";
/// Same nofollow refusal [`vaeljs_manifest::discover_manifest`] surfaces.
const MANIFEST_NOT_REGULAR: &str =
    "could not read the manifest: manifest path is not a regular file";

static WRITE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Lines produced by a successful `add` or `install`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallReport {
    /// One `added ...` line per package, in request order.
    pub stdout: String,
    /// Lifecycle-script warnings. Names only; never script bodies.
    pub stderr: String,
}

/// A usage failure (exit 2) or a resolved failure (exit 1).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InstallFailure {
    /// Bad flag, missing manifest, or refused edit.
    #[error("{0}")]
    Usage(String),
    /// Resolution, network, integrity, or lock failure.
    #[error("{0}")]
    Runtime(String),
}

impl InstallFailure {
    /// Returns true when the process should exit 2.
    pub fn is_usage(&self) -> bool {
        matches!(self, Self::Usage(_))
    }
}

/// Arguments for [`add_packages`].
///
/// `auto_install_peers` defaults to `true` via [`Default`]; set it to
/// `false` (`--no-peer`) so a missing required peer fails closed.
///
/// This is a pre-`0.1.0` options field: in this pre-`0.1.0` alpha,
/// adding `auto_install_peers` to the struct is a breaking change for
/// exhaustive struct literals that name every field. Such literals
/// must name the new field or use `..Default::default()` (recommended)
/// to receive its default.
pub struct AddOptions {
    /// Directory the command was run from.
    pub cwd: PathBuf,
    /// Explicit `--config` path. Must be named `vael.jsonc`, `vael.json`, or `package.json`.
    pub config: Option<PathBuf>,
    /// Import-map key override. Valid for `vael.jsonc` and `vael.json`.
    /// Rejected for `package.json`.
    pub name: Option<String>,
    /// Package name used only when creating `vael.jsonc`.
    pub package_name: Option<String>,
    /// Write `package.json` `devDependencies` instead of `dependencies`.
    pub dev: bool,
    /// Resolve only from `vael.lock` and the CAS.
    pub offline: bool,
    /// Auto-install missing required `peerDependencies` (default `true`).
    pub auto_install_peers: bool,
    /// Package specifiers, in order.
    pub specifiers: Vec<String>,
    /// CAS root (`$XDG_CACHE_HOME/vaeljs/packages`).
    pub cache_root: PathBuf,
}

impl Default for AddOptions {
    fn default() -> Self {
        Self {
            cwd: PathBuf::new(),
            config: None,
            name: None,
            package_name: None,
            dev: false,
            offline: false,
            auto_install_peers: true,
            specifiers: Vec::new(),
            cache_root: PathBuf::new(),
        }
    }
}

/// Arguments for [`install_project`].
///
/// `auto_install_peers` defaults to `true` via [`Default`]; set it to
/// `false` (`--no-peer`) so a missing required peer fails closed.
///
/// This is a pre-`0.1.0` options field: in this pre-`0.1.0` alpha,
/// adding `auto_install_peers` to the struct is a breaking change for
/// exhaustive struct literals that name every field. Such literals
/// must name the new field or use `..Default::default()` (recommended)
/// to receive its default.
pub struct InstallOptions {
    /// Directory the command was run from.
    pub cwd: PathBuf,
    /// Explicit `--config` path. Must be named `vael.jsonc`, `vael.json`, or `package.json`.
    pub config: Option<PathBuf>,
    /// Refuse missing pins and do not write `vael.lock`.
    pub frozen_lockfile: bool,
    /// Do not use the network and do not write `vael.lock`.
    pub offline: bool,
    /// Auto-install missing required `peerDependencies` (default `true`).
    pub auto_install_peers: bool,
    /// CAS root.
    pub cache_root: PathBuf,
}

impl Default for InstallOptions {
    fn default() -> Self {
        Self {
            cwd: PathBuf::new(),
            config: None,
            frozen_lockfile: false,
            offline: false,
            auto_install_peers: true,
            cache_root: PathBuf::new(),
        }
    }
}

#[derive(Clone, Debug)]
struct NpmAdd {
    name: PackageName,
    /// Range or tag the user typed. `None` means the version was omitted.
    explicit: Option<String>,
    import_key: String,
    stored_token: String,
    stored_value: String,
    resolved: String,
}

enum ManifestTarget {
    /// Existing `vael.jsonc` bytes to edit.
    Vael {
        path: PathBuf,
        text: String,
    },
    /// `vael.jsonc` does not exist yet. `name` is the required package name.
    CreateVael {
        path: PathBuf,
        name: String,
    },
    PackageJson {
        path: PathBuf,
        text: String,
    },
}

/// Adds `npm:` packages and writes `vael.lock` version 2 before the manifest.
///
/// `jsr:` requests fail because this entry point has no JSR registry. Use
/// [`add_packages_with_jsr`] or [`add_packages_with_clients`]. Package-form
/// `github:` fails because this entry point has no GitHub client. Use
/// [`add_packages_with_github`] or [`add_packages_with_clients`].
///
/// Inside a `vael.jsonc` workspace the manifest edit stays on the member (or
/// the file `--config` names) and `vael.lock` is written only beside the
/// workspace root. The advisory lock is that root directory.
pub fn add_packages<R: NpmRegistry + ?Sized>(
    options: &AddOptions,
    registry: Option<&R>,
) -> Result<InstallReport, InstallFailure> {
    add_packages_with_clients(options, registry, None, None::<&dyn GithubPackageClient>)
}

/// Adds `npm:` and `jsr:` packages and writes `vael.lock` version 2 before the
/// manifest.
///
/// Package-form `github:` fails because this entry point has no GitHub client.
/// Use [`add_packages_with_clients`] when one command mixes `jsr:` and
/// `github:`.
pub fn add_packages_with_jsr<R: NpmRegistry + ?Sized>(
    options: &AddOptions,
    registry: Option<&R>,
    jsr: Option<&dyn JsrRegistry>,
) -> Result<InstallReport, InstallFailure> {
    add_packages_with_clients(options, registry, jsr, None::<&dyn GithubPackageClient>)
}

/// Adds packages, using `github` for package-form `github:` / `gh:` specifiers.
///
/// `jsr:` fails because this entry point has no JSR registry. Use
/// [`add_packages_with_clients`] when one command mixes `jsr:` and `github:`.
/// `github` may be `None` when every GitHub specifier is already pinned and
/// `options.offline` is set. File-form GitHub specifiers are still rejected.
pub fn add_packages_with_github<R, G>(
    options: &AddOptions,
    registry: Option<&R>,
    github: Option<&G>,
) -> Result<InstallReport, InstallFailure>
where
    R: NpmRegistry + ?Sized,
    G: GithubPackageClient + ?Sized,
{
    add_packages_with_clients(options, registry, None, github)
}

/// Adds `npm:`, `jsr:`, and package-form `github:` / `gh:` in one project.
///
/// Fetch and CAS ingest finish before the project advisory lock is taken. After
/// the lock, `vael.lock` and the manifest are re-read and compared with the
/// pre-fetch bytes; a concurrent write aborts before either file is replaced.
/// A failure of any specifier leaves both files unchanged. Lifecycle scripts
/// are audited and never executed. `registry`, `jsr`, and `github` may be
/// `None` when `options.offline` is set, or when that ecosystem is absent from
/// the request.
///
/// Inside a `vael.jsonc` workspace the manifest edit stays on the member (or
/// the file `--config` names) and `vael.lock` is written only beside the
/// workspace root. The advisory lock is that root directory. `npm:`, `jsr:`,
/// and package-form GitHub all use that lock. File-form GitHub specifiers are
/// rejected before either file is replaced.
pub fn add_packages_with_clients<R, G>(
    options: &AddOptions,
    registry: Option<&R>,
    jsr: Option<&dyn JsrRegistry>,
    github: Option<&G>,
) -> Result<InstallReport, InstallFailure>
where
    R: NpmRegistry + ?Sized,
    G: GithubPackageClient + ?Sized,
{
    add_packages_with_clients_and_policy(
        options,
        registry,
        jsr,
        github,
        &LifecyclePolicy::default(),
    )
}

/// Like [`add_packages_with_clients`], with an explicit npm-only hook policy.
/// Denied hooks and failed authorization leave project files untouched. Signed
/// allow only plans from existing pins and cached content; even a verified
/// plan returns unsupported until the provisioned Linux sandbox is validated.
///
/// ```
/// use vaeljs_npm::LifecycleArgs;
///
/// let mut args = LifecycleArgs::default();
/// assert!(args.push("--deny-lifecycle-scripts")?);
/// let policy = args.finish()?;
/// # let _ = policy;
/// # Ok::<(), String>(())
/// ```
pub fn add_packages_with_clients_and_policy<R, G>(
    options: &AddOptions,
    registry: Option<&R>,
    jsr: Option<&dyn JsrRegistry>,
    github: Option<&G>,
    policy: &LifecyclePolicy,
) -> Result<InstallReport, InstallFailure>
where
    R: NpmRegistry + ?Sized,
    G: GithubPackageClient + ?Sized,
{
    if options.specifiers.is_empty() {
        return Err(usage("`add` requires at least one package specifier"));
    }
    let parsed = parse_add_specifiers(&options.specifiers)?;
    policy.reject_non_npm(
        parsed
            .iter()
            .any(|item| !matches!(item.kind, AddKind::Npm { .. })),
    )?;
    let target = select_add_target(options)?;
    reject_unimplemented(&parsed, &target)?;
    reject_target_flags(options, &target)?;

    let edit_dir = target_dir(&target)?;
    let (lock_dir, workspace_paths) = add_lock_layout(&edit_dir)?;
    let lock_path = lock_dir.join(LOCKFILE_NAME);
    let (mut lockfile, lock_bytes) = read_lock_snapshot(&lock_path)?;
    let signed = SignedSnapshot::load(policy, &lock_dir, &lockfile, lock_bytes.as_deref())?;
    let workspace_snapshots = workspace_paths
        .iter()
        .filter(|path| path.as_path() != manifest_path(&target))
        .map(|path| read_text(path, true).map(|text| (path, text)))
        .collect::<Result<Vec<_>, _>>()?;
    let root_package = if workspace_paths.is_empty() {
        None
    } else {
        let path = lock_dir.join(PACKAGE_JSON);
        let bytes = read_destination(&path)?;
        Some((path, bytes))
    };
    // Standalone `vael` target: a sibling `package.json` is also declared
    // project state (install reads both). Snapshot its exact bytes (or
    // absence) when it can be read, so the recheck below can refuse a
    // concurrent change before `vael.lock` is replaced. An unreadable or
    // oversized sibling contributes no declared specs, as before.
    let standalone_sibling_package =
        if root_package.is_none() && matches!(target, ManifestTarget::Vael { .. }) {
            let path = edit_dir.join(PACKAGE_JSON);
            match read_destination(&path) {
                Ok(bytes)
                    if bytes
                        .as_ref()
                        .is_none_or(|b| b.len() <= MAX_PACKAGE_JSON_BYTES) =>
                {
                    Some((path, bytes))
                }
                _ => None,
            }
        } else {
            None
        };
    let offline_pins = options.offline.then(|| lockfile.clone());
    let cas = CasStore::new(&options.cache_root);
    let resolved = resolve_npm_adds(
        &parsed,
        &target,
        options,
        registry,
        &lockfile,
        signed.is_some(),
    )?;
    let github_adds = resolve_github_adds(&parsed, &target, options, github, &cas, &lock_dir)?;
    reject_key_collisions(&resolved, &github_adds)?;
    reject_existing_keys(&target, &resolved, &github_adds, options.dev)?;

    // Existing declared specs seed lazy on-demand peer pins for the new
    // packages, so adding a consumer binds the project's declared/locked
    // peer instead of auto-installing a conflicting or newer version.
    // They are never resolved as roots: an unrelated add must not fetch,
    // fail on, or drift an existing declaration it does not need. This
    // never widens the manifest edit, which still writes only the new adds.
    let existing_declared_specs = existing_declared_specs(
        &target,
        &workspace_snapshots,
        &root_package,
        &standalone_sibling_package,
    );
    // Fetch and publish CAS objects before the advisory lock. The snapshots are
    // the bytes a concurrent writer must not have changed by the time we write.
    let graph = resolve_graph(
        &resolved,
        &github_adds,
        options.offline || signed.is_some(),
        registry,
        &cas,
        &mut lockfile,
        policy,
        options.auto_install_peers,
        &existing_declared_specs,
    )?;
    let jsr_added = resolve_add_jsr(&parsed, options, jsr, &cas, &mut lockfile, registry)?;
    reject_jsr_collisions(&resolved, &github_adds, &jsr_added)?;
    reject_existing_jsr_keys(&target, &jsr_added)?;
    record_github_adds(&mut lockfile, &github_adds)?;
    policy.audit(&graph)?;
    let lock_json = if let Some(original) = offline_pins {
        if original != lockfile {
            return Err(InstallFailure::Runtime(
                "offline add cannot change vael.lock pins".into(),
            ));
        }
        // Keep the original serialization, including version and whitespace.
        None
    } else {
        lockfile.version = LOCKFILE_VERSION_V2;
        Some(
            lockfile
                .to_json_pretty()
                .map_err(|err| InstallFailure::Runtime(err.to_string()))?,
        )
    };
    let warnings = audit_warnings(&graph, &github_adds);
    let stdout = added_lines(&resolved, &jsr_added, &github_adds, &target);
    let lock_changes = lock_json
        .as_ref()
        .is_some_and(|json| Some(json.as_bytes()) != lock_bytes.as_deref());
    let recheck = || {
        ensure_unchanged(&lock_path, lock_bytes.as_deref())?;
        ensure_unchanged(manifest_path(&target), manifest_snapshot(&target))?;
        let current = select_add_target(options).map_err(|_| input_layout_changed())?;
        let (current_dir, current_paths) =
            add_lock_layout(&edit_dir).map_err(|_| input_layout_changed())?;
        if manifest_path(&current) != manifest_path(&target)
            || manifest_snapshot(&current) != manifest_snapshot(&target)
            || current_dir != lock_dir
            || current_paths != workspace_paths
        {
            return Err(input_layout_changed());
        }
        if let Some((path, bytes)) = &root_package {
            ensure_unchanged(path, bytes.as_deref())?;
        }
        if let Some((path, bytes)) = &standalone_sibling_package {
            ensure_unchanged(path, bytes.as_deref())?;
        }
        for (path, text) in &workspace_snapshots {
            ensure_unchanged(path, Some(text.as_bytes()))?;
        }
        Ok(())
    };
    let _lock = project_write_guard(
        &options.cache_root,
        &lock_dir,
        policy,
        signed.as_ref(),
        &graph,
        lock_changes,
        recheck,
    )?;
    if let Some(json) = lock_json
        && lock_changes
    {
        write_if_unchanged(&lock_path, lock_bytes.as_deref(), &json)?;
    }
    write_manifest(&target, &resolved, &jsr_added, &github_adds, options.dev)?;
    Ok(InstallReport {
        stdout,
        stderr: warnings,
    })
}

/// Installs the npm dependencies already declared by the manifest.
///
/// `jsr:` imports fail because this entry point has no JSR registry. Use
/// [`install_project_with_jsr`] or [`install_project_with_clients`].
/// Package-form `github:` fails because this entry point has no GitHub client.
/// File-form `github:` / `gh:` imports are skipped.
///
/// When the target is a `vael.jsonc` workspace root or member, imports from the
/// root and every member are installed into the single root `vael.lock`.
/// `package.json` dependencies are read only from that root. `package.json`
/// `"workspaces"` is not expanded.
pub fn install_project<R: NpmRegistry + ?Sized>(
    options: &InstallOptions,
    registry: Option<&R>,
) -> Result<InstallReport, InstallFailure> {
    install_project_with_clients(options, registry, None, None::<&dyn GithubPackageClient>)
}

/// Installs npm and JSR dependencies already declared by the manifest.
///
/// Package-form `github:` fails because this entry point has no GitHub client.
/// File-form `github:` / `gh:` imports are skipped. Use
/// [`install_project_with_clients`] when the manifest mixes `jsr:` and
/// `github:`.
pub fn install_project_with_jsr<R: NpmRegistry + ?Sized>(
    options: &InstallOptions,
    registry: Option<&R>,
    jsr: Option<&dyn JsrRegistry>,
) -> Result<InstallReport, InstallFailure> {
    install_project_with_clients(options, registry, jsr, None::<&dyn GithubPackageClient>)
}

/// Installs declared dependencies, using `github` for package-form GitHub imports.
///
/// `jsr:` fails because this entry point has no JSR registry. File-form
/// `github:` / `gh:` imports are skipped. Use [`install_project_with_clients`]
/// when the manifest mixes `jsr:` and `github:`.
pub fn install_project_with_github<R, G>(
    options: &InstallOptions,
    registry: Option<&R>,
    github: Option<&G>,
) -> Result<InstallReport, InstallFailure>
where
    R: NpmRegistry + ?Sized,
    G: GithubPackageClient + ?Sized,
{
    install_project_with_clients(options, registry, None, github)
}

/// Installs `npm:`, `jsr:`, and package-form `github:` / `gh:` already declared
/// by the manifest.
///
/// The manifest is never written. File-form `github:` / `gh:` imports are
/// skipped. They are not package pins. Fetch and CAS ingest finish before the
/// project advisory lock is taken; a concurrent lockfile or manifest write
/// aborts before `vael.lock` is replaced. `--frozen-lockfile` and `--offline`
/// do not write the lockfile. A v1 lockfile plus a `jsr:` import fails a frozen
/// install. A missing GitHub pin under `--frozen-lockfile` or `--offline` is
/// an error and writes nothing. A non-frozen install upgrades the file to
/// version 2 and prints a line when a GitHub SHA changes.
///
/// When the target is a `vael.jsonc` workspace root or member, imports from the
/// root and every member are installed into the single root `vael.lock`.
/// `package.json` dependencies are read only from that root. `package.json`
/// `"workspaces"` is not expanded.
pub fn install_project_with_clients<R, G>(
    options: &InstallOptions,
    registry: Option<&R>,
    jsr: Option<&dyn JsrRegistry>,
    github: Option<&G>,
) -> Result<InstallReport, InstallFailure>
where
    R: NpmRegistry + ?Sized,
    G: GithubPackageClient + ?Sized,
{
    install_project_with_clients_and_policy(
        options,
        registry,
        jsr,
        github,
        &LifecyclePolicy::default(),
    )
}

/// Like [`install_project_with_clients`], with an explicit npm-only hook policy.
/// It covers the workspace-wide reachable graph, including in offline/frozen mode.
/// Signed allow only reads existing pins and cached content. Even a verified
/// plan returns unsupported until the provisioned Linux sandbox is validated.
/// See [`add_packages_with_clients_and_policy`] for constructing a policy.
pub fn install_project_with_clients_and_policy<R, G>(
    options: &InstallOptions,
    registry: Option<&R>,
    jsr: Option<&dyn JsrRegistry>,
    github: Option<&G>,
    policy: &LifecyclePolicy,
) -> Result<InstallReport, InstallFailure>
where
    R: NpmRegistry + ?Sized,
    G: GithubPackageClient + ?Sized,
{
    let loaded = load_install_inputs(options)?;
    policy.reject_non_npm(loaded.has_other_sources)?;
    if loaded.requests.is_empty() && loaded.jsr.is_empty() && loaded.github.is_empty() {
        return Err(usage(
            "nothing to install; run vjs add or create vael.jsonc",
        ));
    }
    let cas = CasStore::new(&options.cache_root);
    let lock_dir = &loaded.layout.lock_dir;
    let lock_path = lock_dir.join(LOCKFILE_NAME);
    let (mut lockfile, lock_bytes) = read_lock_snapshot(&lock_path)?;
    let signed = SignedSnapshot::load(policy, lock_dir, &lockfile, lock_bytes.as_deref())?;
    let frozen = options.frozen_lockfile;
    let offline = options.offline || frozen || signed.is_some();
    if frozen && !loaded.jsr.is_empty() && lockfile.version == LOCKFILE_VERSION_V1 {
        return Err(InstallFailure::Runtime(
            "frozen lockfile violation: jsr: import is not pinned in vael.lock".to_owned(),
        ));
    }
    let jsr = if offline { None } else { jsr };
    let github = if offline { None } else { github };
    let mut github_adds =
        install_github_imports(&loaded.github, &mut lockfile, &cas, github, offline, frozen)?;
    let mut requests = loaded.requests.clone();
    for add in &github_adds {
        for (name, range) in &add.npm_dependencies {
            let spec = crate::resolver::parse_dependency_spec(name, range)
                .map_err(|err| InstallFailure::Runtime(err.to_string()))?;
            requests.push(NpmRootRequest {
                name: spec.fetch_name,
                constraint: spec.constraint,
                optional: false,
            });
        }
    }
    let (graph, modified) = if requests.is_empty() {
        (
            ResolvedNpmGraph::new(registry_origin_of(registry), cas.clone())
                .map_err(|err| InstallFailure::Runtime(err.to_string()))?,
            false,
        )
    } else {
        resolve_lock_requests(
            &requests,
            &mut lockfile,
            &cas,
            registry,
            LockRequestOptions {
                registry_origin: registry_origin_of(registry),
                frozen_lockfile: frozen || signed.is_some(),
                offline,
                limits: NpmLimits::default(),
                platform: &TargetPlatform::current(),
                npmrc: None,
                registry_origin_overridden: false,
                audit: policy.audits_scripts(),
                auto_install_peers: options.auto_install_peers,
                auto_peer_pins: BTreeMap::new(),
                // `install` already sends every declared root as a
                // request, so sibling visibility supplies declared peers.
                declared_peer_pins: BTreeMap::new(),
            },
        )
        .map_err(|err| map_resolve_error(err, frozen))?
    };
    let jsr_modified = resolve_install_jsr(
        &loaded.jsr,
        jsr,
        &cas,
        &mut lockfile,
        registry,
        offline,
        frozen,
        options.auto_install_peers,
    )
    .map_err(|err| map_jsr_error(err, frozen))?;
    fill_github_npm_keys(&mut github_adds, &lockfile)?;
    record_github_adds(&mut lockfile, &github_adds)?;
    policy.audit(&graph)?;
    let warnings = audit_warnings(&graph, &github_adds);
    let stdout = github_update_lines(&github_adds);
    let recheck = || {
        ensure_unchanged(&lock_path, lock_bytes.as_deref())?;
        if resolve_install_layout(options).map_err(|_| input_layout_changed())? != loaded.layout {
            return Err(input_layout_changed());
        }
        for (path, text) in &loaded.vael_files {
            ensure_unchanged(path, Some(text.as_bytes()))?;
        }
        ensure_unchanged(
            &loaded.layout.package_json,
            loaded.package_file.as_deref().map(str::as_bytes),
        )?;
        Ok(())
    };
    let will_write = !offline
        && (modified
            || jsr_modified
            || lockfile.version != LOCKFILE_VERSION_V2
            || !github_adds.is_empty());
    let lock_json = if will_write {
        lockfile.version = LOCKFILE_VERSION_V2;
        Some(
            lockfile
                .to_json_pretty()
                .map_err(|err| InstallFailure::Runtime(err.to_string()))?,
        )
    } else {
        None
    };
    let will_change = lock_json
        .as_ref()
        .is_some_and(|json| Some(json.as_bytes()) != lock_bytes.as_deref());
    let _lock = project_write_guard(
        &options.cache_root,
        lock_dir,
        policy,
        signed.as_ref(),
        &graph,
        will_change,
        recheck,
    )?;
    if let Some(json) = lock_json
        && will_change
    {
        write_if_unchanged(&lock_path, lock_bytes.as_deref(), &json)?;
    }
    Ok(InstallReport {
        stdout,
        stderr: warnings,
    })
}

struct SignedSnapshot<'a> {
    path: PathBuf,
    sidecar: Vec<u8>,
    lock: Lockfile,
    lock_bytes: &'a [u8],
}

impl<'a> SignedSnapshot<'a> {
    fn load(
        policy: &LifecyclePolicy,
        dir: &Path,
        lock: &Lockfile,
        lock_bytes: Option<&'a [u8]>,
    ) -> Result<Option<Self>, InstallFailure> {
        let path = dir.join(lifecycle::SIDECAR);
        let sidecar = policy.sidecar(&path, lock, lock_bytes)?;
        Ok(sidecar.zip(lock_bytes).map(|(sidecar, lock_bytes)| Self {
            path,
            sidecar,
            lock: lock.clone(),
            lock_bytes,
        }))
    }
}

/// Unsigned writes recheck under the advisory lock. Disabled signed planning
/// is entirely read-only, even when the cache lives inside the project.
/// Before enabling execution, take the advisory lock for the pre- and
/// post-execution rechecks; signed planning alone cannot commit.
fn project_write_guard(
    cache_root: &Path,
    dir: &Path,
    policy: &LifecyclePolicy,
    signed: Option<&SignedSnapshot<'_>>,
    graph: &ResolvedNpmGraph,
    lock_changes: bool,
    recheck: impl Fn() -> Result<(), InstallFailure>,
) -> Result<ProjectLock, InstallFailure> {
    let Some(signed) = signed else {
        let guard = acquire_project_lock(cache_root, dir)?;
        recheck()?;
        return Ok(guard);
    };
    if lock_changes {
        return Err(signed_lock_change());
    }
    let plan = policy.plan(graph, &signed.lock, signed.lock_bytes, &signed.sidecar)?;
    recheck()?;
    lifecycle::recheck_sidecar(&signed.path, &signed.sidecar)?;
    Err(lifecycle::unsupported(plan))
}

fn signed_lock_change() -> InstallFailure {
    InstallFailure::Runtime(
        "signed lifecycle policy refuses to change vael.lock; install without allow and review the new lock first".into(),
    )
}

struct InstallInputs {
    layout: InstallLayout,
    requests: Vec<NpmRootRequest>,
    jsr: Vec<JsrRequest>,
    github: Vec<GithubPackageSpecifier>,
    has_other_sources: bool,
    /// `vael.jsonc` bytes read before fetch. A workspace includes the root and
    /// every member.
    vael_files: Vec<(PathBuf, String)>,
    /// Original `package.json` bytes, or a snapshot of its absence.
    package_file: Option<String>,
}

#[derive(PartialEq, Eq)]
struct InstallLayout {
    lock_dir: PathBuf,
    vael_paths: Vec<PathBuf>,
    package_json: PathBuf,
}

fn load_install_inputs(options: &InstallOptions) -> Result<InstallInputs, InstallFailure> {
    let layout = resolve_install_layout(options)?;
    let mut vael_requests: Vec<(PathBuf, String, String, String)> = Vec::new();
    let mut jsr_requests = Vec::new();
    let mut github_requests = Vec::new();
    let mut github = Vec::new();
    let mut seen_github = BTreeSet::new();
    let mut has_other_sources = false;
    let mut vael_files = Vec::with_capacity(layout.vael_paths.len());
    for path in &layout.vael_paths {
        let text = read_text(path, true)?;
        let manifest = Manifest::parse(&text).map_err(|err| usage(err.to_string()))?;
        for (key, spec) in manifest.imports.iter() {
            match spec {
                NormalizedSpecifier::Npm(npm) => {
                    vael_requests.push((
                        path.clone(),
                        key.to_owned(),
                        npm.name().to_owned(),
                        npm.version().to_owned(),
                    ));
                }
                NormalizedSpecifier::Jsr(jsr) => {
                    has_other_sources = true;
                    let parsed = JsrSpecifier::parse(&jsr.canonical())
                        .map_err(|err| usage(err.to_string()))?;
                    let explicit = parsed.constraint.raw.clone().ok_or_else(|| {
                        usage(format!(
                            "import key `{key}` maps to a jsr: specifier with no version"
                        ))
                    })?;
                    jsr_requests.push((
                        path.clone(),
                        key.to_owned(),
                        jsr.canonical(),
                        parsed.package,
                        explicit,
                    ));
                }
                NormalizedSpecifier::Gh(_) => {
                    has_other_sources = true;
                    // File-form `gh:` / `github:` stays a raw URL. install does
                    // not pin it and does not fail the rest of the manifest.
                }
                NormalizedSpecifier::GithubPackage(package) => {
                    has_other_sources = true;
                    github_requests.push((
                        path.clone(),
                        key.to_owned(),
                        package.canonical().to_owned(),
                    ));
                    if seen_github.insert(package.lock_key()) {
                        github.push(package.clone());
                    }
                }
                _ => {}
            }
        }
        vael_files.push((path.clone(), text));
    }
    let mut package_requests: Vec<(String, String, bool)> = Vec::new();
    let package_file = read_optional_package_json(&layout.package_json)?;
    if let Some(text) = &package_file {
        let pkg = PackageJson::parse_str(text).map_err(|err| usage(err.to_string()))?;
        push_package_deps(&mut package_requests, &pkg.dependencies, false)?;
        push_package_deps(&mut package_requests, &pkg.dev_dependencies, false)?;
        push_package_deps(&mut package_requests, &pkg.optional_dependencies, true)?;
    }
    for (manifest_path, key, vael_name, vael_range) in &vael_requests {
        if let Some((_, pkg_range, _)) = package_requests.iter().find(|(name, _, _)| name == key) {
            let same = vael_name == key && vael_range == pkg_range;
            if !same {
                let vael_display = manifest_path.display();
                let package_display = layout.package_json.display();
                return Err(usage(format!(
                    "import key `{key}` maps to `npm:{vael_name}@{vael_range}` in `{vael_display}` and `{pkg_range}` in `{package_display}`"
                )));
            }
        }
    }
    for (manifest_path, key, canonical, _, _) in &jsr_requests {
        if let Some((_, pkg_range, _)) = package_requests.iter().find(|(name, _, _)| name == key) {
            let vael_display = manifest_path.display();
            let package_display = layout.package_json.display();
            return Err(usage(format!(
                "import key `{key}` maps to `{canonical}` in `{vael_display}` and `{pkg_range}` in `{package_display}`"
            )));
        }
    }
    for (manifest_path, key, canonical) in &github_requests {
        if let Some((_, pkg_range, _)) = package_requests.iter().find(|(name, _, _)| name == key) {
            let vael_display = manifest_path.display();
            let package_display = layout.package_json.display();
            return Err(usage(format!(
                "import key `{key}` maps to `{canonical}` in `{vael_display}` and `{pkg_range}` in `{package_display}`"
            )));
        }
    }
    let mut requests = Vec::new();
    let mut seen = BTreeMap::<String, String>::new();
    for (_manifest_path, key, name, range) in &vael_requests {
        let package = PackageName::parse(name).map_err(|err| usage(err.to_string()))?;
        let constraint = VersionConstraint::parse(range).map_err(|err| usage(err.to_string()))?;
        let id = format!("{package}@{}", constraint);
        if let Some(previous) = seen.insert(id.clone(), format!("npm:{name}@{range}"))
            && previous != format!("npm:{name}@{range}")
        {
            return Err(usage(format!(
                "import key `{key}` was requested twice with different targets"
            )));
        }
        requests.push(NpmRootRequest {
            name: package,
            constraint,
            optional: false,
        });
    }
    for (name, range, optional) in &package_requests {
        let spec = crate::resolver::parse_dependency_spec(name, range)
            .map_err(|err| usage(err.to_string()))?;
        let id = format!("{}@{}", spec.fetch_name, spec.constraint);
        if seen.contains_key(&id) {
            continue;
        }
        seen.insert(id, range.clone());
        requests.push(NpmRootRequest {
            name: spec.fetch_name,
            constraint: spec.constraint,
            optional: *optional,
        });
    }
    let jsr = jsr_requests
        .into_iter()
        .map(|(_, _, _, package, explicit)| JsrRequest {
            package,
            explicit: Some(explicit),
        })
        .collect();
    Ok(InstallInputs {
        layout,
        requests,
        jsr,
        github,
        has_other_sources,
        vael_files,
        package_file,
    })
}

fn input_layout_changed() -> InstallFailure {
    InstallFailure::Runtime("the manifest selection changed during dependency resolution".into())
}

fn read_optional_package_json(path: &Path) -> Result<Option<String>, InstallFailure> {
    match fs::symlink_metadata(path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        _ => read_text(path, false).map(Some),
    }
}

fn resolve_install_layout(options: &InstallOptions) -> Result<InstallLayout, InstallFailure> {
    if let Some(config) = &options.config {
        return layout_for_explicit_config(config);
    }
    match classify_lock_home(&options.cwd).map_err(|err| usage(err.to_string()))? {
        LockHome::Workspace {
            root_dir,
            root_manifest,
            member_manifests,
        } => Ok(workspace_layout(root_dir, root_manifest, member_manifests)),
        LockHome::Standalone => standalone_install_layout(options),
    }
}

/// Validates `--config` before workspace classification.
///
/// A bad name or a missing, non-regular, or symlinked file is
/// [`InstallFailure::Usage`] and writes nothing. The workspace root lockfile is
/// used only when the validated file is the workspace root manifest or a
/// declared member manifest.
fn layout_for_explicit_config(config: &Path) -> Result<InstallLayout, InstallFailure> {
    let kind = file_kind(config)?;
    read_text(config, kind == ManifestKind::Vael)?;
    let dir = parent_dir(config)?;
    if kind == ManifestKind::Vael
        && let LockHome::Workspace {
            root_dir,
            root_manifest,
            member_manifests,
        } = classify_lock_home(&dir).map_err(|err| usage(err.to_string()))?
    {
        let canonical =
            fs::canonicalize(config).map_err(|_| usage("could not read the manifest"))?;
        if canonical == root_manifest || member_manifests.iter().any(|path| path == &canonical) {
            return Ok(workspace_layout(root_dir, root_manifest, member_manifests));
        }
    }
    standalone_config_layout(config, kind, &dir)
}

fn workspace_layout(
    root_dir: PathBuf,
    root_manifest: PathBuf,
    member_manifests: Vec<PathBuf>,
) -> InstallLayout {
    let package = root_dir.join(PACKAGE_JSON);
    let mut vael_paths = Vec::with_capacity(1 + member_manifests.len());
    vael_paths.push(root_manifest);
    vael_paths.extend(member_manifests);
    InstallLayout {
        lock_dir: root_dir,
        vael_paths,
        package_json: package,
    }
}

fn standalone_config_layout(
    config: &Path,
    kind: ManifestKind,
    dir: &Path,
) -> Result<InstallLayout, InstallFailure> {
    let (vael, package) = match kind {
        ManifestKind::Vael => (Some(config.to_path_buf()), dir.join(PACKAGE_JSON)),
        ManifestKind::PackageJson => {
            let vael = existing_vael_manifest(dir)?;
            (vael, config.to_path_buf())
        }
    };
    Ok(InstallLayout {
        lock_dir: dir.to_path_buf(),
        vael_paths: vael.into_iter().collect(),
        package_json: package,
    })
}

/// Appends `deps` to `out` as `(name, range, optional)`.
///
/// A later `optionalDependencies` pass (`optional == true`) replaces an
/// existing entry, including a different range. npm's optional map overrides
/// `dependencies`; the optional flag and range both win. A required pass keeps
/// the first range and errors when another required map names the same key
/// with a different range.
fn push_package_deps(
    out: &mut Vec<(String, String, bool)>,
    deps: &BTreeMap<String, String>,
    optional: bool,
) -> Result<(), InstallFailure> {
    for (name, range) in deps {
        if let Some(index) = out.iter().position(|(n, _, _)| n == name) {
            if optional {
                out[index] = (name.clone(), range.clone(), true);
            } else if out[index].1 != *range {
                return Err(usage(format!(
                    "package.json key `{name}` was requested twice with different targets"
                )));
            }
        } else {
            out.push((name.clone(), range.clone(), optional));
        }
    }
    Ok(())
}

fn standalone_install_layout(options: &InstallOptions) -> Result<InstallLayout, InstallFailure> {
    if let Some(found) =
        discover_manifest(&options.cwd, None).map_err(|err| usage(err.to_string()))?
    {
        // An ancestor that declares `workspaces` is not this directory's
        // manifest: classification already returned [`LockHome::Standalone`].
        // Adopting it would install the parent workspace into the parent
        // lockfile. A nearer manifest with no `workspaces` is a normal
        // single-package project, including a non-member under a workspace root.
        if found.manifest.workspaces.is_empty() {
            let sibling = found.dir.join(PACKAGE_JSON);
            return Ok(InstallLayout {
                lock_dir: found.dir,
                vael_paths: vec![found.path],
                package_json: sibling,
            });
        }
    }
    let package_path = options.cwd.join(PACKAGE_JSON);
    if package_path.is_file() {
        return Ok(InstallLayout {
            lock_dir: options.cwd.clone(),
            vael_paths: Vec::new(),
            package_json: package_path,
        });
    }
    Err(usage(
        "nothing to install; run vjs add or create vael.jsonc",
    ))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ManifestKind {
    Vael,
    PackageJson,
}

fn file_kind(path: &Path) -> Result<ManifestKind, InstallFailure> {
    match path.file_name().and_then(|name| name.to_str()) {
        Some(name) if MANIFEST_FILE_NAMES.contains(&name) => Ok(ManifestKind::Vael),
        Some(PACKAGE_JSON) => Ok(ManifestKind::PackageJson),
        _ => Err(usage(
            "`--config` must name vael.jsonc, vael.json, or package.json",
        )),
    }
}

/// A regular `vael.jsonc`, or `vael.json` when `vael.jsonc` is absent.
///
/// A present name that is not a regular file fails closed with the same
/// nofollow error discovery uses. It is not replaced by the other filename.
/// Symlinks are not followed. `vael.jsonc` wins when both names are regular files.
fn existing_vael_manifest(dir: &Path) -> Result<Option<PathBuf>, InstallFailure> {
    for name in MANIFEST_FILE_NAMES {
        let path = dir.join(name);
        match fs::symlink_metadata(&path) {
            Ok(meta) if !meta.file_type().is_symlink() && meta.is_file() => return Ok(Some(path)),
            Ok(_) => return Err(usage(MANIFEST_NOT_REGULAR)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(usage("could not read the manifest")),
        }
    }
    Ok(None)
}

/// `vael.json` edits must stay valid JSON. Comments are preserved only in `vael.jsonc`.
fn manifest_allows_comments(path: &Path) -> bool {
    path.file_name().and_then(|name| name.to_str()) != Some(MANIFEST_JSON_FILE_NAME)
}

struct ParsedAdd {
    kind: AddKind,
}

enum AddKind {
    Npm {
        name: PackageName,
        explicit: Option<String>,
    },
    Jsr {
        package: JsrPackageId,
        explicit: Option<String>,
    },
    Github(GithubPackageSpecifier),
}

fn parse_add_specifiers(specifiers: &[String]) -> Result<Vec<ParsedAdd>, InstallFailure> {
    specifiers
        .iter()
        .map(|raw| parse_one_specifier(raw).map(|kind| ParsedAdd { kind }))
        .collect()
}

fn parse_one_specifier(raw: &str) -> Result<AddKind, InstallFailure> {
    if raw.is_empty() || !raw.contains(':') {
        return Err(usage(
            "package specifiers need a scheme: npm:, jsr:, github:, or gh:",
        ));
    }
    if raw.starts_with("npm://")
        || raw.starts_with("node:")
        || raw.starts_with("https:")
        || raw.starts_with("http:")
        || raw.starts_with("file:")
    {
        return Err(usage("add does not accept this scheme"));
    }
    if let Some(rest) = raw.strip_prefix("npm:") {
        return parse_npm_add(rest);
    }
    if let Some(rest) = raw.strip_prefix("jsr:") {
        if jsr_is_file(rest) {
            return Err(file_specifier());
        }
        let spec = JsrSpecifier::parse(raw).map_err(|err| usage(err.to_string()))?;
        if spec.subpath.is_some() {
            return Err(file_specifier());
        }
        return Ok(AddKind::Jsr {
            package: spec.package,
            explicit: spec.constraint.raw,
        });
    }
    if let Some(rest) = raw
        .strip_prefix("github:")
        .or_else(|| raw.strip_prefix("gh:"))
    {
        if github_is_file(rest) {
            return Err(file_specifier());
        }
        let package = GithubPackageSpecifier::parse(raw).map_err(|err| usage(err.to_string()))?;
        return Ok(AddKind::Github(package));
    }
    Err(usage("add does not accept this scheme"))
}

fn parse_npm_add(rest: &str) -> Result<AddKind, InstallFailure> {
    let spec = NpmSpecifier::parse(&format!("npm:{rest}"))
        .map_err(|_| usage("package specifiers need a scheme: npm:, jsr:, github:, or gh:"))?;
    if spec.subpath().is_some() {
        return Err(file_specifier());
    }
    Ok(AddKind::Npm {
        name: spec.name().clone(),
        explicit: spec.constraint_str().map(str::to_owned),
    })
}

fn jsr_is_file(rest: &str) -> bool {
    let Some(after_scope) = rest.strip_prefix('@') else {
        return true;
    };
    let Some((scope, rest)) = after_scope.split_once('/') else {
        return true;
    };
    if scope.is_empty() {
        return true;
    }
    let after_name = if let Some((_, after_at)) = rest.split_once('@') {
        after_at
    } else {
        rest
    };
    after_name.contains('/')
}

fn github_is_file(rest: &str) -> bool {
    if rest.is_empty() || rest.contains("//") {
        return true;
    }
    let (repo, after_at) = if let Some((head, tail)) = rest.split_once('@') {
        (head, Some(tail))
    } else {
        (rest, None)
    };
    let mut parts = repo.split('/');
    let owner = parts.next().unwrap_or("");
    let name = parts.next().unwrap_or("");
    if owner.is_empty() || name.is_empty() || parts.next().is_some() {
        return true;
    }
    after_at.is_some_and(|tail| tail.is_empty() || tail.contains('/'))
}

fn file_specifier() -> InstallFailure {
    usage("add a package, then import the subpath; this specifier names a file")
}

fn reject_unimplemented(
    parsed: &[ParsedAdd],
    target: &ManifestTarget,
) -> Result<(), InstallFailure> {
    if !matches!(target, ManifestTarget::PackageJson { .. }) {
        return Ok(());
    }
    for item in parsed {
        if matches!(item.kind, AddKind::Jsr { .. } | AddKind::Github(_)) {
            return Err(package_json_remote_scheme());
        }
    }
    Ok(())
}

fn package_json_remote_scheme() -> InstallFailure {
    usage(
        "jsr: and github: dependencies require vael.jsonc imports.\nThis directory has package.json and no vael.jsonc.\nvjs add will not create vael.jsonc beside package.json, and will not write\njsr: or github: into package.json. Create vael.jsonc, then re-run add.",
    )
}

fn reject_target_flags(
    options: &AddOptions,
    target: &ManifestTarget,
) -> Result<(), InstallFailure> {
    match target {
        ManifestTarget::Vael { .. } | ManifestTarget::CreateVael { .. } if options.dev => {
            Err(usage(
                "`--dev` applies to package.json devDependencies. vael.jsonc has one imports map; omit --dev",
            ))
        }
        ManifestTarget::PackageJson { .. } if options.name.is_some() => Err(usage(
            "`--name` is an import-map key. package.json keys are the registry package name",
        )),
        ManifestTarget::Vael { .. } | ManifestTarget::PackageJson { .. }
            if options.package_name.is_some() =>
        {
            Err(usage(
                "`--package-name` is only valid when creating vael.jsonc",
            ))
        }
        _ => Ok(()),
    }
}

fn select_add_target(options: &AddOptions) -> Result<ManifestTarget, InstallFailure> {
    if let Some(config) = &options.config {
        let kind = file_kind(config)?;
        let text = read_text(config, kind == ManifestKind::Vael)?;
        return Ok(match kind {
            ManifestKind::Vael => ManifestTarget::Vael {
                path: config.clone(),
                text,
            },
            ManifestKind::PackageJson => ManifestTarget::PackageJson {
                path: config.clone(),
                text,
            },
        });
    }
    if let Some(found) =
        discover_manifest(&options.cwd, None).map_err(|err| usage(err.to_string()))?
        && discovered_manifest_owns_dir(&options.cwd, &found)?
    {
        let text = read_text(&found.path, true)?;
        return Ok(ManifestTarget::Vael {
            path: found.path,
            text,
        });
    }
    let package_path = options.cwd.join(PACKAGE_JSON);
    if package_path.is_file() {
        let text = read_text(&package_path, false)?;
        return Ok(ManifestTarget::PackageJson {
            path: package_path,
            text,
        });
    }
    let name = if let Some(name) = &options.package_name {
        ManifestPackageName::parse(name).map_err(|_| {
            usage("`--package-name` must be `@scope/name`; or write vael.jsonc yourself")
        })?;
        name.clone()
    } else {
        default_package_name(&options.cwd)?
    };
    Ok(ManifestTarget::CreateVael {
        path: options.cwd.join(MANIFEST_FILE_NAME),
        name,
    })
}

fn default_package_name(cwd: &Path) -> Result<String, InstallFailure> {
    let base = cwd.file_name().and_then(|name| name.to_str()).unwrap_or("");
    let candidate = format!("@app/{base}");
    ManifestPackageName::parse(&candidate).map_err(|_| {
        usage(
            "the directory name is not a valid package name; pass `--package-name @scope/name` or write vael.jsonc",
        )
    })?;
    Ok(candidate)
}

fn manifest_path(target: &ManifestTarget) -> &Path {
    match target {
        ManifestTarget::Vael { path, .. }
        | ManifestTarget::CreateVael { path, .. }
        | ManifestTarget::PackageJson { path, .. } => path,
    }
}

fn manifest_snapshot(target: &ManifestTarget) -> Option<&[u8]> {
    match target {
        ManifestTarget::Vael { text, .. } | ManifestTarget::PackageJson { text, .. } => {
            Some(text.as_bytes())
        }
        ManifestTarget::CreateVael { .. } => None,
    }
}

fn target_dir(target: &ManifestTarget) -> Result<PathBuf, InstallFailure> {
    let path = match target {
        ManifestTarget::Vael { path, .. }
        | ManifestTarget::CreateVael { path, .. }
        | ManifestTarget::PackageJson { path, .. } => path,
    };
    parent_dir(path)
}

/// Directory that owns `vael.lock` and the project advisory lock.
///
/// A `vael.jsonc` workspace root or member uses the workspace root so two
/// sibling members serialize on one lock file. Anything else keeps `dir`.
fn add_lock_layout(dir: &Path) -> Result<(PathBuf, Vec<PathBuf>), InstallFailure> {
    match classify_lock_home(dir).map_err(|err| usage(err.to_string()))? {
        LockHome::Workspace {
            root_dir,
            root_manifest,
            mut member_manifests,
        } => {
            member_manifests.push(root_manifest);
            Ok((root_dir, member_manifests))
        }
        LockHome::Standalone => Ok((dir.to_path_buf(), Vec::new())),
    }
}

/// Parent directory of a manifest path.
///
/// A bare relative filename (`vael.jsonc`) has an empty parent and lives in the
/// process working directory. That is not an exit-1 runtime failure. A path
/// with no parent at all, such as a filesystem root, is a usage error.
fn parent_dir(path: &Path) -> Result<PathBuf, InstallFailure> {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => Ok(parent.to_path_buf()),
        Some(_) => Ok(PathBuf::from(".")),
        None => Err(usage("manifest path has no parent directory")),
    }
}

/// Whether `add` should edit `found` rather than a manifest in `start_dir`.
///
/// A nearest `vael.jsonc` that does not declare `workspaces` is the project
/// manifest, including a non-member under a workspace root. A manifest that
/// declares `workspaces` is adopted only when `start_dir` is that workspace's
/// root or lies inside a declared member.
fn discovered_manifest_owns_dir(
    start_dir: &Path,
    found: &DiscoveredManifest,
) -> Result<bool, InstallFailure> {
    if found.manifest.workspaces.is_empty() {
        return Ok(true);
    }
    match classify_lock_home(start_dir).map_err(|err| usage(err.to_string()))? {
        LockHome::Workspace { root_manifest, .. } => Ok(root_manifest == found.path),
        LockHome::Standalone => Ok(false),
    }
}

fn resolve_npm_adds<R: NpmRegistry + ?Sized>(
    parsed: &[ParsedAdd],
    target: &ManifestTarget,
    options: &AddOptions,
    registry: Option<&R>,
    lockfile: &Lockfile,
    signed: bool,
) -> Result<Vec<NpmAdd>, InstallFailure> {
    let mut out = Vec::new();
    for item in parsed {
        let AddKind::Npm { name, explicit } = &item.kind else {
            continue;
        };
        let import_key = match &options.name {
            Some(name) => {
                validate_import_key(name)?;
                name.clone()
            }
            None => name.to_string(),
        };
        if options.offline || signed {
            let Some(token) = explicit else {
                if signed {
                    return Err(signed_lock_change());
                }
                return Err(InstallFailure::Runtime(format!(
                    "offline npm resolution failed: specifier `{name}` is not in vael.lock and --offline disables network fetches"
                )));
            };
            let constraint = VersionConstraint::parse(token)
                .map_err(|err| InstallFailure::Runtime(err.to_string()))?;
            if signed
                && !lockfile
                    .specifiers
                    .contains_key(&format!("{name}@{constraint}"))
            {
                return Err(signed_lock_change());
            }
            let resolved = offline_resolved_version(name, &constraint, lockfile)?;
            let stored_token = token.clone();
            let stored_value = stored_value(target, name, &stored_token);
            out.push(NpmAdd {
                name: name.clone(),
                explicit: explicit.clone(),
                import_key,
                stored_token,
                stored_value,
                resolved,
            });
            continue;
        }
        let registry = registry.ok_or_else(|| {
            InstallFailure::Runtime(
                "offline npm resolution failed: remote loading is disabled".to_owned(),
            )
        })?;
        let constraint = match explicit {
            Some(token) => VersionConstraint::parse(token)
                .map_err(|err| InstallFailure::Runtime(err.to_string()))?,
            None => VersionConstraint::parse("latest")
                .map_err(|err| InstallFailure::Runtime(err.to_string()))?,
        };
        let packument = registry
            .fetch_packument(name)
            .map_err(|err| InstallFailure::Runtime(err.to_string()))?;
        let (meta, parsed_version) = packument
            .select_version(name, &constraint)
            .map_err(|err| InstallFailure::Runtime(err.to_string()))?;
        let resolved = parsed_version.to_string();
        let stored_token = match explicit {
            Some(token) => token.clone(),
            None => caret_or_exact(&parsed_version),
        };
        let _ = meta;
        let stored_value = stored_value(target, name, &stored_token);
        out.push(NpmAdd {
            name: name.clone(),
            explicit: explicit.clone(),
            import_key,
            stored_token,
            stored_value,
            resolved,
        });
    }
    Ok(out)
}

fn caret_or_exact(version: &NpmVersion) -> String {
    if version.major >= 1 && !version.is_prerelease() {
        format!("^{version}")
    } else {
        version.to_string()
    }
}

fn stored_value(target: &ManifestTarget, name: &PackageName, token: &str) -> String {
    match target {
        ManifestTarget::Vael { .. } | ManifestTarget::CreateVael { .. } => {
            format!("npm:{name}@{token}")
        }
        ManifestTarget::PackageJson { .. } => token.to_owned(),
    }
}

fn offline_resolved_version(
    name: &PackageName,
    constraint: &VersionConstraint,
    lockfile: &Lockfile,
) -> Result<String, InstallFailure> {
    let spec_key = format!("{name}@{constraint}");
    let pkg_key = lockfile.specifiers.get(&spec_key).ok_or_else(|| {
        InstallFailure::Runtime(format!(
            "offline npm resolution failed: specifier `{spec_key}` is not in vael.lock and --offline disables network fetches"
        ))
    })?;
    let pkg = lockfile.packages.get(pkg_key).ok_or_else(|| {
        InstallFailure::Runtime(format!("package `{pkg_key}` not found in vael.lock"))
    })?;
    Ok(pkg.version.clone())
}

/// Declared `npm:` specs from one `vael.jsonc`/`vael.json` text, as
/// `(package_name, version_token)` pairs for
/// [`declared_lockfile_pins`]. Parse failures yield no specs: the target
/// manifest is parsed again on the authoritative paths, which surface the
/// real error.
fn declared_specs_from_vael_text(text: &str) -> Vec<(String, String)> {
    let Ok(manifest) = Manifest::parse(text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (_, spec) in manifest.imports.iter() {
        let NormalizedSpecifier::Npm(npm) = spec else {
            continue;
        };
        out.push((npm.name().to_owned(), npm.version().to_owned()));
    }
    out
}

/// Declared specs from one `package.json` text, as `(bind_name, range)`
/// pairs for [`declared_lockfile_pins`], mirroring
/// `ProjectPackageResolver::root_requests`: a name dual-listed in
/// `optionalDependencies` is optional, so its `dependencies` and
/// `devDependencies` entries are skipped (the optional entry wins, with its
/// range) and it is never treated as a required declaration.
fn declared_specs_from_package_json_text(text: &str) -> Vec<(String, String)> {
    let Ok(pkg) = PackageJson::parse_str(text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (bind, range) in &pkg.dependencies {
        if pkg.optional_dependencies.contains_key(bind) {
            continue;
        }
        out.push((bind.clone(), range.clone()));
    }
    for (bind, range) in &pkg.optional_dependencies {
        out.push((bind.clone(), range.clone()));
    }
    for (bind, range) in &pkg.dev_dependencies {
        if pkg.dependencies.contains_key(bind) || pkg.optional_dependencies.contains_key(bind) {
            continue;
        }
        out.push((bind.clone(), range.clone()));
    }
    out
}

/// Existing declared project `npm:` specs that `add` seeds as lazy
/// on-demand peer pins: the target manifest, every other workspace `vael`
/// manifest snapshot, the workspace-root `package.json` snapshot, and
/// (standalone `vael` target only) the sibling `package.json` snapshot
/// taken before resolution. These specs are never resolved as roots;
/// [`declared_lockfile_pins`] turns them into pins at resolution time.
fn existing_declared_specs(
    target: &ManifestTarget,
    workspace_snapshots: &[(&PathBuf, String)],
    root_package: &Option<(PathBuf, Option<Vec<u8>>)>,
    standalone_sibling_package: &Option<(PathBuf, Option<Vec<u8>>)>,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    match target {
        ManifestTarget::Vael { text, .. } => out.extend(declared_specs_from_vael_text(text)),
        ManifestTarget::PackageJson { text, .. } => {
            out.extend(declared_specs_from_package_json_text(text))
        }
        ManifestTarget::CreateVael { .. } => {}
    }
    for (_, text) in workspace_snapshots {
        out.extend(declared_specs_from_vael_text(text));
    }
    for snapshot in [root_package, standalone_sibling_package] {
        if let Some((_, Some(bytes))) = snapshot
            && let Ok(text) = String::from_utf8(bytes.clone())
        {
            out.extend(declared_specs_from_package_json_text(&text));
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn resolve_graph<R: NpmRegistry + ?Sized>(
    adds: &[NpmAdd],
    github: &[GithubAdd],
    offline: bool,
    registry: Option<&R>,
    cas: &CasStore,
    lockfile: &mut Lockfile,
    policy: &LifecyclePolicy,
    auto_install_peers: bool,
    existing_declared_specs: &[(String, String)],
) -> Result<ResolvedNpmGraph, InstallFailure> {
    let mut requests = Vec::new();
    for add in adds {
        let token = if add.explicit.is_none() {
            add.resolved.clone()
        } else {
            add.stored_token.clone()
        };
        let constraint = VersionConstraint::parse(&token)
            .map_err(|err| InstallFailure::Runtime(err.to_string()))?;
        requests.push(NpmRootRequest {
            name: add.name.clone(),
            constraint,
            optional: false,
        });
    }
    for add in github {
        for (name, range) in &add.npm_dependencies {
            let spec = crate::resolver::parse_dependency_spec(name, range)
                .map_err(|err| InstallFailure::Runtime(err.to_string()))?;
            requests.push(NpmRootRequest {
                name: spec.fetch_name,
                constraint: spec.constraint,
                optional: false,
            });
        }
    }
    if requests.is_empty() {
        return ResolvedNpmGraph::new(registry_origin_of(registry), cas.clone())
            .map_err(|err| InstallFailure::Runtime(err.to_string()));
    }
    // Only the newly added requests are resolved. Existing declared
    // specs become lazy on-demand peer pins (exact locked version when
    // `lockfile.specifiers` pins them, otherwise the manifest range), so
    // a consumer binds the project's peer when it actually needs it --
    // even under `--no-peer` -- while an unrelated add never re-fetches,
    // fails on, or drifts an existing declaration. Auto-peer pins are the
    // unambiguous specifier fallback only (never transitive packages).
    // Routing through `resolve_lock_requests` (never a bare fresh graph)
    // keeps locked roots on their pinned instances and enforces
    // `ConflictingInstance` against any locked sibling in this batch, so
    // existing `vael.lock` entries are never silently overwritten.
    let declared_peer_pins = declared_lockfile_pins(lockfile, existing_declared_specs);
    let auto_peer_pins = unambiguous_lockfile_pins(lockfile);
    let platform = TargetPlatform::current();
    let (graph, _) = resolve_lock_requests(
        &requests,
        lockfile,
        cas,
        registry,
        LockRequestOptions {
            registry_origin: registry_origin_of(registry),
            frozen_lockfile: false,
            offline,
            limits: NpmLimits::default(),
            platform: &platform,
            npmrc: None,
            registry_origin_overridden: false,
            audit: policy.audits_scripts(),
            auto_install_peers,
            auto_peer_pins,
            declared_peer_pins,
        },
    )
    .map_err(|err| InstallFailure::Runtime(err.to_string()))?;
    rewrite_omitted_specifiers(lockfile, adds);
    Ok(graph)
}

fn rewrite_omitted_specifiers(lockfile: &mut Lockfile, adds: &[NpmAdd]) {
    for add in adds {
        if add.explicit.is_some() {
            continue;
        }
        let exact = format!("{}@{}", add.name, add.resolved);
        let stored = format!("{}@{}", add.name, add.stored_token);
        if exact == stored {
            continue;
        }
        if let Some(pkg_key) = lockfile.specifiers.remove(&exact) {
            lockfile.specifiers.insert(stored, pkg_key);
        }
    }
}

fn reject_key_collisions(adds: &[NpmAdd], github: &[GithubAdd]) -> Result<(), InstallFailure> {
    let mut seen: BTreeMap<&str, &str> = BTreeMap::new();
    for add in adds {
        if let Some(previous) = seen.insert(add.import_key.as_str(), add.stored_value.as_str())
            && previous != add.stored_value
        {
            return Err(usage(format!(
                "import key `{}` was requested twice with different targets",
                add.import_key
            )));
        }
    }
    for add in github {
        if let Some(previous) = seen.insert(add.import_key.as_str(), add.stored_value.as_str())
            && previous != add.stored_value
        {
            return Err(usage(format!(
                "import key `{}` was requested twice with different targets",
                add.import_key
            )));
        }
    }
    Ok(())
}

fn reject_existing_keys(
    target: &ManifestTarget,
    adds: &[NpmAdd],
    github: &[GithubAdd],
    dev: bool,
) -> Result<(), InstallFailure> {
    match target {
        ManifestTarget::Vael { text, .. } => {
            let manifest = Manifest::parse(text).map_err(|err| usage(err.to_string()))?;
            for add in adds {
                if let Some(existing) = manifest.imports.get(&add.import_key) {
                    let current = existing.canonical();
                    if current != add.stored_value {
                        return Err(usage(format!(
                            "import key `{}` already maps to `{current}`; refusing to replace it",
                            add.import_key
                        )));
                    }
                }
            }
            for add in github {
                if let Some(existing) = manifest.imports.get(&add.import_key) {
                    let current = existing.canonical();
                    if current != add.stored_value {
                        return Err(usage(format!(
                            "import key `{}` already maps to `{current}`; refusing to replace it",
                            add.import_key
                        )));
                    }
                }
            }
        }
        ManifestTarget::PackageJson { text, .. } => {
            let pkg = PackageJson::parse_str(text).map_err(|err| usage(err.to_string()))?;
            let section = if dev {
                &pkg.dev_dependencies
            } else {
                &pkg.dependencies
            };
            let other = if dev {
                &pkg.dependencies
            } else {
                &pkg.dev_dependencies
            };
            for add in adds {
                if let Some(current) = section.get(add.name.as_str())
                    && current != &add.stored_token
                {
                    return Err(usage(format!(
                        "import key `{}` already maps to `{current}`; refusing to replace it",
                        add.name
                    )));
                }
                if let Some(current) = other.get(add.name.as_str())
                    && current != &add.stored_token
                {
                    return Err(usage(format!(
                        "import key `{}` already maps to `{current}`; refusing to replace it",
                        add.name
                    )));
                }
            }
        }
        ManifestTarget::CreateVael { .. } => {}
    }
    Ok(())
}

fn write_manifest(
    target: &ManifestTarget,
    adds: &[NpmAdd],
    jsr: &[crate::jsr_install::ResolvedJsrAdd],
    github: &[GithubAdd],
    dev: bool,
) -> Result<(), InstallFailure> {
    match target {
        ManifestTarget::CreateVael { path, name } => {
            let body = render_created_manifest(name, adds, jsr, github);
            Manifest::parse(&body).map_err(|err| usage(err.to_string()))?;
            write_if_unchanged(path, None, &body)
        }
        ManifestTarget::Vael { path, text } => {
            let allow_comments = manifest_allows_comments(path);
            let mut current = text.clone();
            for add in adds {
                current = edit_string_member(
                    &current,
                    &["imports"],
                    &add.import_key,
                    &add.stored_value,
                    allow_comments,
                )
                .map_err(|err| usage(err.to_string()))?;
            }
            for add in jsr {
                current = edit_string_member(
                    &current,
                    &["imports"],
                    &add.import_key,
                    &add.stored_value,
                    allow_comments,
                )
                .map_err(|err| usage(err.to_string()))?;
            }
            for add in github {
                current = edit_string_member(
                    &current,
                    &["imports"],
                    &add.import_key,
                    &add.stored_value,
                    allow_comments,
                )
                .map_err(|err| usage(err.to_string()))?;
            }
            if current.as_str() == text.as_str() {
                return Ok(());
            }
            Manifest::parse(&current).map_err(|err| usage(err.to_string()))?;
            write_if_unchanged(path, Some(text.as_bytes()), &current)
        }
        ManifestTarget::PackageJson { path, text, .. } => {
            let section = if dev {
                "devDependencies"
            } else {
                "dependencies"
            };
            let mut current = text.clone();
            for add in adds {
                current = edit_string_member(
                    &current,
                    &[section],
                    add.name.as_str(),
                    &add.stored_token,
                    false,
                )
                .map_err(|err| usage(err.to_string()))?;
            }
            if current.as_str() == text.as_str() {
                return Ok(());
            }
            write_if_unchanged(path, Some(text.as_bytes()), &current)
        }
    }
}

fn render_created_manifest(
    name: &str,
    adds: &[NpmAdd],
    jsr: &[crate::jsr_install::ResolvedJsrAdd],
    github: &[GithubAdd],
) -> String {
    let name = serde_json::to_string(name).unwrap_or_else(|_| "\"\"".to_owned());
    let mut pairs: Vec<(&str, &str)> = Vec::new();
    let mut seen = BTreeMap::<&str, ()>::new();
    for add in adds {
        if seen.insert(add.import_key.as_str(), ()).is_none() {
            pairs.push((add.import_key.as_str(), add.stored_value.as_str()));
        }
    }
    for add in jsr {
        if seen.insert(add.import_key.as_str(), ()).is_none() {
            pairs.push((add.import_key.as_str(), add.stored_value.as_str()));
        }
    }
    for add in github {
        if seen.insert(add.import_key.as_str(), ()).is_none() {
            pairs.push((add.import_key.as_str(), add.stored_value.as_str()));
        }
    }
    let mut imports = String::new();
    for (index, (key, value)) in pairs.iter().enumerate() {
        if index > 0 {
            imports.push_str(",\n");
        }
        let key = serde_json::to_string(key).unwrap_or_else(|_| "\"\"".to_owned());
        let value = serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned());
        imports.push_str(&format!("    {key}: {value}"));
    }
    format!("{{\n  \"name\": {name},\n  \"imports\": {{\n{imports}\n  }}\n}}\n")
}

fn added_lines(
    adds: &[NpmAdd],
    jsr: &[crate::jsr_install::ResolvedJsrAdd],
    github: &[GithubAdd],
    target: &ManifestTarget,
) -> String {
    let mut lines = Vec::new();
    let mut seen = BTreeMap::<&str, ()>::new();
    for add in adds {
        if seen.insert(add.import_key.as_str(), ()).is_some() {
            continue;
        }
        let label = match target {
            ManifestTarget::Vael { .. } | ManifestTarget::CreateVael { .. } => {
                add.import_key.as_str()
            }
            ManifestTarget::PackageJson { .. } => add.name.as_str(),
        };
        lines.push(format!(
            "added {label} -> {} ({})",
            add.stored_value, add.resolved
        ));
    }
    for add in jsr {
        if seen.insert(add.import_key.as_str(), ()).is_some() {
            continue;
        }
        lines.push(format!(
            "added {} -> {} ({})",
            add.import_key, add.stored_value, add.resolved_version
        ));
    }
    for add in github {
        if seen.insert(add.import_key.as_str(), ()).is_some() {
            continue;
        }
        lines.push(format!(
            "added {} -> {} ({})",
            add.import_key, add.stored_value, add.commit
        ));
    }
    let mut out = lines.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

fn audit_warnings(graph: &ResolvedNpmGraph, github: &[GithubAdd]) -> String {
    let mut lines = Vec::new();
    for audit in graph.script_audits() {
        if audit.ignored_scripts.is_empty() {
            continue;
        }
        lines.push(format!(
            "ignored lifecycle scripts in {}@{}: {}",
            audit.package_name,
            audit.version,
            audit.ignored_scripts.join(", ")
        ));
    }
    for add in github {
        if add.ignored_scripts.is_empty() {
            continue;
        }
        lines.push(format!(
            "ignored lifecycle scripts in {}: {}",
            github_script_label(add),
            add.ignored_scripts.join(", ")
        ));
    }
    lines.sort();
    lines.dedup();
    let mut out = lines.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

fn registry_origin_of<R: NpmRegistry + ?Sized>(registry: Option<&R>) -> &str {
    registry
        .map(NpmRegistry::registry_origin)
        .unwrap_or(crate::resolver::DEFAULT_REGISTRY_ORIGIN)
}

fn resolve_add_jsr<R: NpmRegistry + ?Sized>(
    parsed: &[ParsedAdd],
    options: &AddOptions,
    jsr: Option<&dyn JsrRegistry>,
    cas: &CasStore,
    lockfile: &mut Lockfile,
    npm: Option<&R>,
) -> Result<Vec<crate::jsr_install::ResolvedJsrAdd>, InstallFailure> {
    let mut requests = Vec::new();
    for item in parsed {
        if let AddKind::Jsr { package, explicit } = &item.kind {
            requests.push(JsrRequest {
                package: package.clone(),
                explicit: explicit.clone(),
            });
        }
    }
    if requests.is_empty() {
        return Ok(Vec::new());
    }
    let output = resolve_jsr_graph(&requests, lockfile, cas, jsr, options.offline)
        .map_err(|err| map_jsr_error(err, false))?;
    if !output.npm_requests.is_empty() {
        resolve_npm_requests(
            &output.npm_requests,
            options.offline,
            npm,
            cas,
            lockfile,
            false,
            options.auto_install_peers,
        )?;
        link_npm_dependencies(lockfile, &output.npm_links)
            .map_err(|err| InstallFailure::Runtime(err.to_string()))?;
    }
    let mut added = output.added;
    if let Some(name) = &options.name {
        validate_import_key(name)?;
        for add in &mut added {
            add.import_key = name.clone();
        }
    }
    Ok(added)
}

#[allow(clippy::too_many_arguments)]
fn resolve_install_jsr<R: NpmRegistry + ?Sized>(
    requests: &[JsrRequest],
    jsr: Option<&dyn JsrRegistry>,
    cas: &CasStore,
    lockfile: &mut Lockfile,
    npm: Option<&R>,
    offline: bool,
    frozen: bool,
    auto_install_peers: bool,
) -> Result<bool, JsrInstallError> {
    if requests.is_empty() {
        return Ok(false);
    }
    let before = lockfile
        .to_json_pretty()
        .map_err(|err| JsrInstallError::Other(err.to_string()))?;
    let output = resolve_jsr_graph(requests, lockfile, cas, jsr, offline)?;
    if !output.npm_requests.is_empty() {
        resolve_npm_requests(
            &output.npm_requests,
            offline,
            npm,
            cas,
            lockfile,
            frozen,
            auto_install_peers,
        )
        .map_err(|err| JsrInstallError::Other(err.to_string()))?;
        link_npm_dependencies(lockfile, &output.npm_links)?;
    }
    let after = lockfile
        .to_json_pretty()
        .map_err(|err| JsrInstallError::Other(err.to_string()))?;
    Ok(before != after)
}

fn resolve_npm_requests<R: NpmRegistry + ?Sized>(
    requests: &[crate::resolver::NpmRootRequest],
    offline: bool,
    registry: Option<&R>,
    cas: &CasStore,
    lockfile: &mut Lockfile,
    frozen: bool,
    auto_install_peers: bool,
) -> Result<(), InstallFailure> {
    if requests.is_empty() {
        return Ok(());
    }
    // `--no-peer` must fail closed for transitive npm dependencies of a
    // JSR package exactly as it does for direct npm roots: thread the
    // caller's peer policy through instead of defaulting to
    // auto-installation. Pins come strictly from unambiguous
    // `lockfile.specifiers` roots, never from transitive packages; no
    // manifest specs are in scope here, so nothing is a declared peer
    // beyond the locked siblings `resolve_lock_requests` merges in.
    let auto_peer_pins = unambiguous_lockfile_pins(lockfile);
    resolve_requests_with_lockfile_and_npmrc_and_peer_policy(
        requests,
        lockfile,
        cas,
        registry,
        registry_origin_of(registry),
        frozen,
        offline,
        NpmLimits::default(),
        &TargetPlatform::current(),
        None,
        false,
        auto_install_peers,
        &auto_peer_pins,
        &BTreeMap::new(),
    )
    .map_err(|err| map_resolve_error(err, frozen))?;
    Ok(())
}

fn reject_jsr_collisions(
    npm: &[NpmAdd],
    github: &[GithubAdd],
    jsr: &[crate::jsr_install::ResolvedJsrAdd],
) -> Result<(), InstallFailure> {
    let mut seen: BTreeMap<&str, &str> = BTreeMap::new();
    for add in npm {
        seen.insert(add.import_key.as_str(), add.stored_value.as_str());
    }
    for add in github {
        seen.insert(add.import_key.as_str(), add.stored_value.as_str());
    }
    for add in jsr {
        if let Some(previous) = seen.insert(add.import_key.as_str(), add.stored_value.as_str())
            && previous != add.stored_value
        {
            return Err(usage(format!(
                "import key `{}` was requested twice with different targets",
                add.import_key
            )));
        }
    }
    Ok(())
}

fn reject_existing_jsr_keys(
    target: &ManifestTarget,
    jsr: &[crate::jsr_install::ResolvedJsrAdd],
) -> Result<(), InstallFailure> {
    let ManifestTarget::Vael { text, .. } = target else {
        return Ok(());
    };
    let manifest = Manifest::parse(text).map_err(|err| usage(err.to_string()))?;
    for add in jsr {
        if let Some(existing) = manifest.imports.get(&add.import_key) {
            let current = existing.canonical();
            if current != add.stored_value {
                return Err(usage(format!(
                    "import key `{}` already maps to `{current}`; refusing to replace it",
                    add.import_key
                )));
            }
        }
    }
    Ok(())
}

fn map_jsr_error(err: JsrInstallError, frozen: bool) -> InstallFailure {
    let message = err.to_string();
    if frozen && !message.starts_with("frozen lockfile violation:") {
        InstallFailure::Runtime(format!("frozen lockfile violation: {message}"))
    } else {
        InstallFailure::Runtime(message)
    }
}

fn map_resolve_error(err: ResolverError, frozen: bool) -> InstallFailure {
    if frozen && matches!(err, ResolverError::Offline { .. }) {
        return InstallFailure::Runtime(format!("frozen lockfile violation: {err}"));
    }
    InstallFailure::Runtime(err.to_string())
}

struct ProjectLock {
    _file: File,
}

/// Opens `<cache_root>/locks/project-<sha>.lock` without following a symlink.
///
/// Unix uses `O_NOFOLLOW`, the same flag CAS reads use. A symlink planted at
/// the lock path fails closed and is never locked or written.
fn acquire_project_lock(
    cache_root: &Path,
    project_dir: &Path,
) -> Result<ProjectLock, InstallFailure> {
    fs::create_dir_all(cache_root).map_err(|_| {
        InstallFailure::Runtime("could not create the cache root for the project lock".to_owned())
    })?;
    let locks = cache_root.join("locks");
    fs::create_dir_all(&locks).map_err(|_| {
        InstallFailure::Runtime("could not create the cache lock directory".to_owned())
    })?;
    let canon = fs::canonicalize(project_dir).map_err(|_| {
        InstallFailure::Runtime("could not resolve the project directory".to_owned())
    })?;
    let digest = sha256_hex(&path_bytes(&canon));
    let path = locks.join(format!("project-{digest}.lock"));
    let file = open_project_lock(&path)?;
    match file.try_lock() {
        Ok(()) => Ok(ProjectLock { _file: file }),
        Err(std::fs::TryLockError::WouldBlock) => Err(InstallFailure::Runtime(
            "vael.lock is locked by another process".to_owned(),
        )),
        Err(std::fs::TryLockError::Error(_)) => Err(InstallFailure::Runtime(
            "could not lock vael.lock".to_owned(),
        )),
    }
}

fn open_project_lock(path: &Path) -> Result<File, InstallFailure> {
    match fs::symlink_metadata(path) {
        Ok(meta) => refuse_lock_metadata(&meta)?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => {
            return Err(InstallFailure::Runtime(
                "could not open the project lock".to_owned(),
            ));
        }
    }
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = opts
        .open(path)
        .map_err(|_| InstallFailure::Runtime("could not open the project lock".to_owned()))?;
    let post = file
        .metadata()
        .map_err(|_| InstallFailure::Runtime("could not open the project lock".to_owned()))?;
    refuse_lock_metadata(&post)?;
    Ok(file)
}

fn refuse_lock_metadata(meta: &fs::Metadata) -> Result<(), InstallFailure> {
    if is_lock_symlink(meta) {
        return Err(InstallFailure::Runtime(
            "refusing to open a symlinked project lock".to_owned(),
        ));
    }
    if !meta.is_file() {
        return Err(InstallFailure::Runtime(
            "could not open the project lock".to_owned(),
        ));
    }
    Ok(())
}

fn is_lock_symlink(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

fn path_bytes(path: &Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    }
    #[cfg(not(unix))]
    {
        path.to_string_lossy().into_owned().into_bytes()
    }
}

fn read_lock_snapshot(path: &Path) -> Result<(Lockfile, Option<Vec<u8>>), InstallFailure> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(InstallFailure::Runtime(
            "vael.lock is not a regular file".to_owned(),
        )),
        Ok(_) => {
            let bytes = read_bounded_regular_file(path, None, MAX_LOCKFILE_BYTES)
                .map_err(|err| InstallFailure::Runtime(err.to_string()))?;
            let text = String::from_utf8(bytes.clone())
                .map_err(|_| InstallFailure::Runtime("vael.lock is not valid UTF-8".to_owned()))?;
            let lockfile =
                Lockfile::parse(&text).map_err(|err| InstallFailure::Runtime(err.to_string()))?;
            Ok((lockfile, Some(bytes)))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok((Lockfile::new(), None)),
        Err(_) => Err(InstallFailure::Runtime(
            "could not read vael.lock".to_owned(),
        )),
    }
}

fn write_if_unchanged(
    path: &Path,
    expected: Option<&[u8]>,
    content: &str,
) -> Result<(), InstallFailure> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|_| {
            InstallFailure::Runtime("could not create the destination directory".to_owned())
        })?;
    }
    if fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(InstallFailure::Runtime(
            "refusing to write through a symlink".to_owned(),
        ));
    }
    let current = read_destination(path)?;
    if current.as_deref() != expected {
        return Err(InstallFailure::Runtime(
            "the destination changed before it could be replaced".to_owned(),
        ));
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let seq = WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(
        ".{}.tmp.{}-{}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("vael"),
        std::process::id(),
        seq
    ));
    let write_res = (|| -> Result<(), InstallFailure> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o644);
        }
        let mut file = opts
            .open(&tmp)
            .map_err(|_| InstallFailure::Runtime("could not create a temporary file".to_owned()))?;
        file.write_all(content.as_bytes())
            .map_err(|_| InstallFailure::Runtime("could not write a temporary file".to_owned()))?;
        file.sync_data()
            .map_err(|_| InstallFailure::Runtime("could not sync a temporary file".to_owned()))?;
        drop(file);
        let again = read_destination(path)?;
        if again.as_deref() != expected {
            return Err(InstallFailure::Runtime(
                "the destination changed before it could be replaced".to_owned(),
            ));
        }
        fs::rename(&tmp, path)
            .map_err(|_| InstallFailure::Runtime("could not replace the destination".to_owned()))?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_res
}

fn ensure_unchanged(path: &Path, expected: Option<&[u8]>) -> Result<(), InstallFailure> {
    let current = read_destination(path)?;
    if current.as_deref() != expected {
        return Err(InstallFailure::Runtime(
            "the destination changed before it could be replaced".to_owned(),
        ));
    }
    Ok(())
}

fn read_destination(path: &Path) -> Result<Option<Vec<u8>>, InstallFailure> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(InstallFailure::Runtime(
            "refusing to write through a symlink".to_owned(),
        )),
        Ok(_) => {
            let limit = MAX_LOCKFILE_BYTES.max(MAX_PACKAGE_JSON_BYTES);
            let bytes = read_bounded_regular_file(path, None, limit).map_err(|_| {
                InstallFailure::Runtime("could not re-read the destination".to_owned())
            })?;
            Ok(Some(bytes))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(InstallFailure::Runtime(
            "could not inspect the destination".to_owned(),
        )),
    }
}

fn read_text(path: &Path, jsonc: bool) -> Result<String, InstallFailure> {
    let limit = if jsonc {
        vaeljs_manifest::MAX_MANIFEST_BYTES
    } else {
        MAX_PACKAGE_JSON_BYTES
    };
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(usage("refusing to read a symlink manifest"));
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(usage("could not read the manifest: file not found"));
        }
        Ok(_) => {}
        Err(_) => return Err(usage("could not read the manifest")),
    }
    let bytes = read_bounded_regular_file(path, None, limit)
        .map_err(|_| usage("could not read the manifest"))?;
    String::from_utf8(bytes).map_err(|_| usage("the manifest is not valid UTF-8"))
}

fn validate_import_key(key: &str) -> Result<(), InstallFailure> {
    if key.is_empty()
        || key.len() > 1024
        || key.chars().any(|ch| ch.is_control() || ch.is_whitespace())
        || key.contains('\\')
    {
        return Err(usage(
            "`--name` must be a non-empty import key without whitespace or backslash",
        ));
    }
    Ok(())
}

fn usage(message: impl Into<String>) -> InstallFailure {
    InstallFailure::Usage(message.into())
}

struct GithubAdd {
    import_key: String,
    stored_value: String,
    commit: String,
    previous_commit: Option<String>,
    prepared_files: BTreeMap<String, LockedFile>,
    prepared_exports: BTreeMap<String, String>,
    archive_sha256: String,
    requested_ref: Option<String>,
    npm_dependencies: Vec<(String, String)>,
    lock_key: String,
    ignored_scripts: Vec<String>,
}

fn resolve_github_adds<G: GithubPackageClient + ?Sized>(
    parsed: &[ParsedAdd],
    target: &ManifestTarget,
    options: &AddOptions,
    github: Option<&G>,
    cas: &CasStore,
    lock_dir: &Path,
) -> Result<Vec<GithubAdd>, InstallFailure> {
    let mut out = Vec::new();
    for item in parsed {
        let AddKind::Github(spec) = &item.kind else {
            continue;
        };
        if matches!(target, ManifestTarget::PackageJson { .. }) {
            return Err(package_json_remote_scheme());
        }
        let lock_path = lock_dir.join(LOCKFILE_NAME);
        let (lockfile, _) = read_lock_snapshot(&lock_path)?;
        let prepared = if options.offline {
            offline_github(spec, &lockfile, cas)?
        } else {
            let client = github.ok_or_else(|| {
                InstallFailure::Runtime(
                    "github package install requires a GitHub client".to_owned(),
                )
            })?;
            let fetched = client
                .fetch_package(spec.owner(), spec.repo(), spec.requested_ref())
                .map_err(InstallFailure::Runtime)?;
            prepare_github_package(
                cas,
                spec.owner(),
                spec.repo(),
                &fetched,
                &NpmLimits::default(),
            )
            .map_err(InstallFailure::Runtime)?
        };
        let import_key = match &options.name {
            Some(name) => {
                validate_import_key(name)?;
                name.clone()
            }
            None => prepared.import_name.clone().ok_or_else(|| {
                usage("`--name` is required; the GitHub package has no usable import key")
            })?,
        };
        let previous = lockfile
            .github
            .specifiers
            .get(&spec.lock_key())
            .and_then(|key| key.rsplit_once('@'))
            .map(|(_, sha)| sha.to_owned());
        out.push(GithubAdd {
            import_key,
            stored_value: spec.canonical().to_owned(),
            commit: prepared.locked.commit.clone(),
            previous_commit: previous,
            prepared_files: prepared.locked.files.clone(),
            prepared_exports: prepared.locked.exports.clone(),
            archive_sha256: prepared.locked.archive_sha256.clone(),
            requested_ref: prepared.locked.requested_ref.clone(),
            npm_dependencies: prepared.npm_dependencies.clone(),
            lock_key: spec.lock_key(),
            ignored_scripts: prepared.ignored_scripts.clone(),
        });
    }
    Ok(out)
}

fn offline_github(
    spec: &GithubPackageSpecifier,
    lockfile: &Lockfile,
    cas: &CasStore,
) -> Result<crate::github_install::PreparedGithubPackage, InstallFailure> {
    let pkg_key = lockfile
        .github
        .specifiers
        .get(&spec.lock_key())
        .ok_or_else(|| {
            InstallFailure::Runtime(format!(
                "offline github resolution failed: `{}` is not in vael.lock and --offline disables network fetches",
                spec.canonical()
            ))
        })?;
    let locked = lockfile.github.packages.get(pkg_key).ok_or_else(|| {
        InstallFailure::Runtime(format!("github package `{pkg_key}` is not in vael.lock"))
    })?;
    for (path, file) in &locked.files {
        read_locked_github_file(
            cas,
            lockfile,
            &crate::github_pkg_url(spec.owner(), spec.repo(), &locked.commit, path)
                .map_err(InstallFailure::Runtime)?,
        )
        .map_err(|_| {
            InstallFailure::Runtime(format!(
                "offline github resolution failed: `{path}` is not in the CAS"
            ))
        })?;
        let _ = file;
    }
    let ignored_scripts = locked_github_scripts(cas, lockfile, spec, locked)?;
    Ok(crate::github_install::PreparedGithubPackage {
        import_name: None,
        locked: locked.clone(),
        npm_dependencies: locked
            .dependencies
            .npm
            .iter()
            .filter_map(|(name, key)| {
                let version = key.split('@').next_back()?;
                Some((name.clone(), version.to_owned()))
            })
            .collect(),
        ignored_scripts,
    })
}

fn locked_github_scripts(
    cas: &CasStore,
    lockfile: &Lockfile,
    spec: &GithubPackageSpecifier,
    locked: &LockedGithubPackage,
) -> Result<Vec<String>, InstallFailure> {
    let Some(file) = locked.files.get("package.json") else {
        return Ok(Vec::new());
    };
    let url = crate::github_pkg_url(spec.owner(), spec.repo(), &locked.commit, "package.json")
        .map_err(InstallFailure::Runtime)?;
    let bytes = read_locked_github_file(cas, lockfile, &url).map_err(InstallFailure::Runtime)?;
    let _ = file;
    Ok(PackageJson::parse_bytes(&bytes)
        .map(|pkg| pkg.ignored_lifecycle_scripts())
        .unwrap_or_default())
}

fn install_github_imports<G: GithubPackageClient + ?Sized>(
    specs: &[GithubPackageSpecifier],
    lockfile: &mut Lockfile,
    cas: &CasStore,
    github: Option<&G>,
    offline: bool,
    frozen: bool,
) -> Result<Vec<GithubAdd>, InstallFailure> {
    let mut out = Vec::new();
    for spec in specs {
        let existing = lockfile
            .github
            .specifiers
            .get(&spec.lock_key())
            .and_then(|key| lockfile.github.packages.get(key))
            .cloned();
        if offline || frozen {
            let Some(locked) = existing else {
                let reason = format!("`{}` is not in vael.lock", spec.canonical());
                return Err(if frozen {
                    InstallFailure::Runtime(format!("frozen lockfile violation: {reason}"))
                } else {
                    InstallFailure::Runtime(format!(
                        "offline github resolution failed: {reason} and --offline disables network fetches"
                    ))
                });
            };
            for path in locked.files.keys() {
                let url = crate::github_pkg_url(spec.owner(), spec.repo(), &locked.commit, path)
                    .map_err(InstallFailure::Runtime)?;
                read_locked_github_file(cas, lockfile, &url).map_err(|err| {
                    if frozen {
                        InstallFailure::Runtime(format!("frozen lockfile violation: {err}"))
                    } else {
                        InstallFailure::Runtime(err)
                    }
                })?;
            }
            out.push(github_add_from_locked(
                spec,
                &locked,
                None,
                locked_github_scripts(cas, lockfile, spec, &locked)?,
            ));
            continue;
        }
        let client = github.ok_or_else(|| {
            InstallFailure::Runtime("github package install requires a GitHub client".to_owned())
        })?;
        let fetched = client
            .fetch_package(spec.owner(), spec.repo(), spec.requested_ref())
            .map_err(InstallFailure::Runtime)?;
        let prepared = prepare_github_package(
            cas,
            spec.owner(),
            spec.repo(),
            &fetched,
            &NpmLimits::default(),
        )
        .map_err(InstallFailure::Runtime)?;
        let previous = existing.as_ref().map(|pkg| pkg.commit.clone());
        out.push(GithubAdd {
            import_key: spec.lock_key(),
            stored_value: spec.canonical().to_owned(),
            commit: prepared.locked.commit.clone(),
            previous_commit: previous,
            prepared_files: prepared.locked.files,
            prepared_exports: prepared.locked.exports,
            archive_sha256: prepared.locked.archive_sha256,
            requested_ref: prepared.locked.requested_ref,
            npm_dependencies: prepared.npm_dependencies,
            lock_key: spec.lock_key(),
            ignored_scripts: prepared.ignored_scripts,
        });
    }
    Ok(out)
}

fn github_add_from_locked(
    spec: &GithubPackageSpecifier,
    locked: &LockedGithubPackage,
    npm: Option<Vec<(String, String)>>,
    ignored_scripts: Vec<String>,
) -> GithubAdd {
    GithubAdd {
        import_key: spec.lock_key(),
        stored_value: spec.canonical().to_owned(),
        commit: locked.commit.clone(),
        previous_commit: Some(locked.commit.clone()),
        prepared_files: locked.files.clone(),
        prepared_exports: locked.exports.clone(),
        archive_sha256: locked.archive_sha256.clone(),
        requested_ref: locked.requested_ref.clone(),
        npm_dependencies: npm.unwrap_or_else(|| {
            locked
                .dependencies
                .npm
                .iter()
                .filter_map(|(name, key)| {
                    key.rsplit_once('@')
                        .map(|(_, version)| (name.clone(), version.to_owned()))
                })
                .collect()
        }),
        lock_key: spec.lock_key(),
        ignored_scripts,
    }
}

fn github_script_label(add: &GithubAdd) -> String {
    let owner_repo = add
        .lock_key
        .split_once('@')
        .map(|(head, _)| head)
        .unwrap_or(add.lock_key.as_str());
    format!("{owner_repo}@{}", add.commit)
}

fn fill_github_npm_keys(adds: &mut [GithubAdd], lockfile: &Lockfile) -> Result<(), InstallFailure> {
    for add in adds {
        let mut npm = BTreeMap::new();
        for (name, range) in &add.npm_dependencies {
            let (bind_name, pkg_key) = github_npm_pin(name, range, lockfile).ok_or_else(|| {
                InstallFailure::Runtime(format!(
                    "npm dependency `{name}@{range}` of `{}` was not pinned",
                    add.stored_value
                ))
            })?;
            npm.insert(bind_name, pkg_key);
        }
        add.npm_dependencies = npm.into_iter().collect();
    }
    Ok(())
}

/// Resolves a GitHub npm dependency to the lockfile package key the resolver
/// recorded.
///
/// `npm:react-is@^18.3.1` is fetched as `react-is` and pinned under
/// `react-is@^18.3.1`, not under the alias object key. The returned bind name
/// is the object key (`react-is-18`), which is what `dependencies.npm` stores.
/// After [`fill_github_npm_keys`] the second field is already a package key;
/// that form is accepted so a later record does not look the pin up twice.
fn github_npm_pin(name: &str, range: &str, lockfile: &Lockfile) -> Option<(String, String)> {
    if let Ok(spec) = crate::resolver::parse_dependency_spec(name, range) {
        let spec_key = format!("{}@{}", spec.fetch_name, spec.constraint);
        if let Some(pkg_key) = lockfile.specifiers.get(&spec_key) {
            return Some((spec.bind_name.to_string(), pkg_key.clone()));
        }
    }
    if lockfile.packages.contains_key(range) {
        return Some((name.to_owned(), range.to_owned()));
    }
    None
}

fn record_github_adds(lockfile: &mut Lockfile, adds: &[GithubAdd]) -> Result<(), InstallFailure> {
    for add in adds {
        let owner_repo = add
            .lock_key
            .split_once('@')
            .map(|(head, _)| head)
            .unwrap_or(add.lock_key.as_str());
        let pkg_key = format!("{owner_repo}@{}", add.commit);
        let mut dependencies = crate::lockfile::LockedEcosystemDependencies::default();
        for (name, range) in &add.npm_dependencies {
            if let Some((bind_name, pkg_key)) = github_npm_pin(name, range, lockfile) {
                dependencies.npm.insert(bind_name, pkg_key);
            }
        }
        lockfile
            .github
            .specifiers
            .insert(add.lock_key.clone(), pkg_key.clone());
        lockfile.github.packages.insert(
            pkg_key,
            LockedGithubPackage {
                commit: add.commit.clone(),
                requested_ref: add.requested_ref.clone(),
                archive_sha256: add.archive_sha256.clone(),
                exports: add.prepared_exports.clone(),
                files: add.prepared_files.clone(),
                dependencies,
            },
        );
    }
    Ok(())
}

fn github_update_lines(adds: &[GithubAdd]) -> String {
    let mut lines = Vec::new();
    for add in adds {
        match &add.previous_commit {
            Some(previous) if previous != &add.commit => {
                lines.push(format!(
                    "updated {} -> {} (was {previous})",
                    add.stored_value, add.commit
                ));
            }
            None => lines.push(format!(
                "added {} -> {} ({})",
                add.lock_key, add.stored_value, add.commit
            )),
            Some(_) => {}
        }
    }
    let mut out = lines.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

#[cfg(all(test, unix))]
mod tests {
    use super::acquire_project_lock;
    use super::path_bytes;
    use super::sha256_hex;
    use std::fs;
    use std::os::unix::fs::symlink;

    #[test]
    fn symlinked_project_lock_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("app");
        fs::create_dir(&project).unwrap();
        let cache = root.path().join("cache");
        fs::create_dir_all(cache.join("locks")).unwrap();
        let canon = fs::canonicalize(&project).unwrap();
        let digest = sha256_hex(&path_bytes(&canon));
        let lock_path = cache.join("locks").join(format!("project-{digest}.lock"));
        let target = cache.join("locks").join("elsewhere");
        fs::write(&target, b"untouched").unwrap();
        symlink(&target, &lock_path).unwrap();

        let err = match acquire_project_lock(&cache, &project) {
            Err(err) => err,
            Ok(_) => panic!("symlinked project lock was opened"),
        };
        assert!(
            err.to_string()
                .contains("refusing to open a symlinked project lock"),
            "{err}"
        );
        assert_eq!(fs::read(&target).unwrap(), b"untouched");
        assert!(
            lock_path
                .symlink_metadata()
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }
}
