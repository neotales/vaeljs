//! JSR package resolution for `add` and `install`.
//!
//! The walk follows `moduleGraph2` static edges, stores only reachable files in
//! the existing CAS, and records `vael.lock` `jsr` pins. Production fetches go
//! through [`RemoteJsrRegistry`], which uses a caller-built
//! [`vaeljs_remote::RemoteClient`]. Tests inject [`JsrRegistry`]. There is no
//! plaintext HTTP client in this module.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use vaeljs_remote::jsr::{
    self, ModuleGraphNode, PackageId, PackageMetadata, PackageVersion, SemVerVersion as Version,
    Specifier, VersionConstraint, VersionMetadata,
};
use vaeljs_remote::{RemoteClient, RemoteError};

use crate::cas::{CasStore, sha256_hex};
use crate::lockfile::{
    LockedEcosystemDependencies, LockedFile, LockedJsrPackage, LockedPackage, Lockfile,
};
use crate::resolver::{DEFAULT_REGISTRY_ORIGIN, NpmRootRequest};
use crate::semver::VersionConstraint as NpmConstraint;
use crate::specifier::{NpmSpecifier, PackageName};
use crate::tarball::{NpmLimits, PackageTree};

/// A JSR registry fetch failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum JsrFetchError {
    /// The registry has no such document.
    #[error("the registry document was not found")]
    NotFound,
    /// The transport or document could not be used.
    #[error("{0}")]
    Unavailable(String),
}

/// Synchronous JSR metadata and file source.
///
/// Implementations must not follow a redirect the caller did not already check.
/// [`RemoteJsrRegistry`] lets [`RemoteClient`] follow its existing HTTPS policy.
pub trait JsrRegistry {
    /// Returns the raw `meta.json` bytes for a package.
    fn package_metadata(&self, package: &PackageId) -> Result<Vec<u8>, JsrFetchError>;

    /// Returns the raw `<version>_meta.json` bytes for an exact version.
    fn version_metadata(&self, package: &PackageVersion) -> Result<Vec<u8>, JsrFetchError>;

    /// Returns one manifest file's bytes. `path` is a leading-`/` manifest key.
    fn file(&self, package: &PackageVersion, path: &str) -> Result<Vec<u8>, JsrFetchError>;
}

/// [`JsrRegistry`] backed by a caller-built [`RemoteClient`].
///
/// Available in every build. Constructing the client still requires the remote
/// crate's `network` feature; this type never opens a plaintext HTTP socket.
/// The client is cloned so the registry can outlive the borrow passed to
/// [`Self::with_client`].
pub struct RemoteJsrRegistry {
    client: RemoteClient,
}

impl RemoteJsrRegistry {
    /// Creates a registry over an existing remote client.
    pub fn with_client(client: &RemoteClient) -> Self {
        Self {
            client: client.clone(),
        }
    }

    fn fetch(&self, url: url::Url) -> Result<Vec<u8>, JsrFetchError> {
        match self.client.fetch(&url) {
            Ok(fetched) => Ok(fetched.body),
            Err(RemoteError::HttpStatus {
                status: 404 | 410, ..
            }) => Err(JsrFetchError::NotFound),
            Err(error) => Err(JsrFetchError::Unavailable(error.to_string())),
        }
    }
}

impl JsrRegistry for RemoteJsrRegistry {
    fn package_metadata(&self, package: &PackageId) -> Result<Vec<u8>, JsrFetchError> {
        let url = jsr::package_metadata_url(package)
            .map_err(|error| JsrFetchError::Unavailable(error.to_string()))?;
        self.fetch(url)
    }

    fn version_metadata(&self, package: &PackageVersion) -> Result<Vec<u8>, JsrFetchError> {
        let url = jsr::version_metadata_url(package)
            .map_err(|error| JsrFetchError::Unavailable(error.to_string()))?;
        self.fetch(url)
    }

    fn file(&self, package: &PackageVersion, path: &str) -> Result<Vec<u8>, JsrFetchError> {
        let url = jsr::file_url(package, path)
            .map_err(|error| JsrFetchError::Unavailable(error.to_string()))?;
        self.fetch(url)
    }
}

/// One JSR package `add` or `install` should pin.
#[derive(Clone, Debug)]
pub struct JsrRequest {
    /// Package identity.
    pub package: PackageId,
    /// Constraint text the user typed. `None` means the version was omitted.
    pub explicit: Option<String>,
}

/// A resolved JSR request, ready to write into `vael.jsonc`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedJsrAdd {
    /// Import-map key, `@scope/name` unless the caller overrides it.
    pub import_key: String,
    /// Stored request, `jsr:@scope/name@<token>`.
    pub stored_value: String,
    /// Exact resolved version.
    pub resolved_version: String,
}

/// npm edge discovered while walking a JSR package.
///
/// `spec_key` is the npm lockfile specifier key (`name@constraint`) the npm
/// resolver records. After that resolve, [`link_npm_dependencies`] copies the
/// package key into the parent JSR package.
#[derive(Clone, Debug)]
pub struct PendingNpmLink {
    /// JSR package key that imported the npm package.
    pub jsr_package_key: String,
    /// npm package name.
    pub npm_name: String,
    /// Specifier key the npm resolver writes.
    pub spec_key: String,
}

/// Pins produced by one JSR resolve.
#[derive(Clone, Debug)]
pub struct JsrResolveOutput {
    /// Manifest edits, in request order. Transitive packages are not listed.
    pub added: Vec<ResolvedJsrAdd>,
    /// npm roots the caller must resolve into top-level `packages`.
    pub npm_requests: Vec<NpmRootRequest>,
    /// Links applied after the npm resolve.
    pub npm_links: Vec<PendingNpmLink>,
}

/// Failure while resolving a JSR graph.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum JsrInstallError {
    /// The request is not pinned and the network is not allowed.
    #[error("{0}")]
    MissingPin(String),
    /// A file did not match its manifest, or the CAS blob is unusable.
    #[error("{0}")]
    Integrity(String),
    /// Any other closed failure.
    #[error("{0}")]
    Other(String),
}

struct Selected {
    version: Version,
    stored_token: String,
    meta_sha256: String,
}

struct BuiltPackage {
    version: String,
    meta_sha256: String,
    version_meta_sha256: String,
    exports: BTreeMap<String, String>,
    files: BTreeMap<String, LockedFile>,
    jsr_deps: BTreeMap<String, String>,
}

/// Resolves `requests` into `lockfile.jsr` and the CAS.
///
/// `registry` may be `None` when `offline` is set. A missing `moduleGraph2`,
/// or a reachable file with no graph node, fails closed. Unreachable manifest
/// files are not downloaded. Offline resolution verifies every pinned JSR file
/// and every transitive `dependencies.npm` pin in the CAS, and does not contact
/// a registry. `npm_requests` still lists those npm pins so the caller can
/// re-check them with the frozen-lockfile flag. This function does not write
/// the lockfile.
pub fn resolve_jsr_graph<J: JsrRegistry + ?Sized>(
    requests: &[JsrRequest],
    lockfile: &mut Lockfile,
    cas: &CasStore,
    registry: Option<&J>,
    offline: bool,
) -> Result<JsrResolveOutput, JsrInstallError> {
    let mut state = WalkState {
        registry,
        cas,
        lockfile,
        offline,
        built: BTreeMap::new(),
        in_progress: BTreeSet::new(),
        meta_cache: BTreeMap::new(),
        specifiers: BTreeMap::new(),
        npm_requests: Vec::new(),
        npm_links: Vec::new(),
        seen_npm: BTreeSet::new(),
        limit: NpmLimits::default().max_graph_packages,
    };
    let mut added = Vec::new();
    for request in requests {
        let selected = select_package(&mut state, &request.package, request.explicit.as_deref())?;
        let spec_key = format!("{}@{}", request.package, selected.stored_token);
        let pkg_key = if state.offline {
            verify_offline_tree(&mut state, &request.package, &selected)?
        } else {
            install_package(&mut state, &request.package, &selected)?
        };
        state.specifiers.insert(spec_key, pkg_key);
        added.push(ResolvedJsrAdd {
            import_key: request.package.to_string(),
            stored_value: format!("jsr:{}@{}", request.package, selected.stored_token),
            resolved_version: selected.version.to_string(),
        });
    }
    commit_built(&mut state)?;
    Ok(JsrResolveOutput {
        added,
        npm_requests: state.npm_requests,
        npm_links: state.npm_links,
    })
}

/// Writes npm package keys into the JSR packages that imported them.
///
/// Call this after the npm resolver has recorded `spec_key` in
/// `lockfile.specifiers`. A missing npm pin fails closed.
pub fn link_npm_dependencies(
    lockfile: &mut Lockfile,
    links: &[PendingNpmLink],
) -> Result<(), JsrInstallError> {
    for link in links {
        let pkg_key = lockfile
            .specifiers
            .get(&link.spec_key)
            .cloned()
            .ok_or_else(|| {
                JsrInstallError::Other(format!(
                    "npm dependency `{}` did not resolve to a vael.lock package",
                    link.npm_name
                ))
            })?;
        let package = lockfile
            .jsr
            .packages
            .get_mut(&link.jsr_package_key)
            .ok_or_else(|| {
                JsrInstallError::Other(format!(
                    "JSR package `{}` is missing from vael.lock",
                    link.jsr_package_key
                ))
            })?;
        match package.dependencies.npm.get(&link.npm_name) {
            Some(existing) if existing != &pkg_key => {
                return Err(JsrInstallError::Other(format!(
                    "JSR package `{}` depends on `{}` twice with different pins",
                    link.jsr_package_key, link.npm_name
                )));
            }
            Some(_) => {}
            None => {
                package
                    .dependencies
                    .npm
                    .insert(link.npm_name.clone(), pkg_key);
            }
        }
    }
    Ok(())
}

struct WalkState<'a, J: JsrRegistry + ?Sized> {
    registry: Option<&'a J>,
    cas: &'a CasStore,
    lockfile: &'a mut Lockfile,
    offline: bool,
    built: BTreeMap<String, BuiltPackage>,
    in_progress: BTreeSet<String>,
    meta_cache: BTreeMap<String, (PackageMetadata, String)>,
    specifiers: BTreeMap<String, String>,
    npm_requests: Vec<NpmRootRequest>,
    npm_links: Vec<PendingNpmLink>,
    seen_npm: BTreeSet<String>,
    limit: usize,
}

fn select_package<J: JsrRegistry + ?Sized>(
    state: &mut WalkState<'_, J>,
    package: &PackageId,
    explicit: Option<&str>,
) -> Result<Selected, JsrInstallError> {
    if state.offline {
        return offline_selected(state.lockfile, package, explicit);
    }
    let (metadata, digest) = package_meta(state, package)?;
    let constraint = match explicit {
        Some(token) => VersionConstraint::parse(token)
            .map_err(|error| JsrInstallError::Other(error.to_string()))?,
        None => VersionConstraint::unconstrained(),
    };
    let selected = metadata
        .select(&constraint)
        .map_err(|error| JsrInstallError::Other(error.to_string()))?;
    let stored_token = match explicit {
        Some(token) => token.to_owned(),
        None => caret_or_exact(&selected.version),
    };
    Ok(Selected {
        version: selected.version,
        stored_token,
        meta_sha256: digest,
    })
}

fn package_meta<J: JsrRegistry + ?Sized>(
    state: &mut WalkState<'_, J>,
    package: &PackageId,
) -> Result<(PackageMetadata, String), JsrInstallError> {
    let key = package.to_string();
    if let Some((metadata, digest)) = state.meta_cache.get(&key) {
        return Ok((metadata.clone(), digest.clone()));
    }
    let registry = state.registry.ok_or_else(|| {
        JsrInstallError::Other("jsr: resolution requires a registry client".to_owned())
    })?;
    let bytes = registry
        .package_metadata(package)
        .map_err(|error| map_fetch("package metadata", &key, error))?;
    let digest = sha256_hex(&bytes);
    let text = std::str::from_utf8(&bytes).map_err(|_| {
        JsrInstallError::Other(format!("package metadata for `{key}` is not valid UTF-8"))
    })?;
    let metadata =
        PackageMetadata::parse(text).map_err(|error| JsrInstallError::Other(error.to_string()))?;
    if metadata.package != *package {
        return Err(JsrInstallError::Other(format!(
            "the registry returned metadata for `{}` when `{key}` was requested",
            metadata.package
        )));
    }
    state
        .meta_cache
        .insert(key, (metadata.clone(), digest.clone()));
    Ok((metadata, digest))
}

fn offline_selected(
    lockfile: &Lockfile,
    package: &PackageId,
    explicit: Option<&str>,
) -> Result<Selected, JsrInstallError> {
    let Some(token) = explicit else {
        return Err(JsrInstallError::MissingPin(format!(
            "offline jsr resolution failed: specifier `{package}` is not in vael.lock and --offline disables network fetches"
        )));
    };
    let spec_key = format!("{package}@{token}");
    let pkg_key = lockfile.jsr.specifiers.get(&spec_key).ok_or_else(|| {
        JsrInstallError::MissingPin(format!(
            "specifier `{spec_key}` is not in vael.lock and --offline disables network fetches"
        ))
    })?;
    let pinned = lockfile.jsr.packages.get(pkg_key).ok_or_else(|| {
        JsrInstallError::MissingPin(format!("package `{pkg_key}` is not in vael.lock"))
    })?;
    let version = Version::parse(&pinned.version).map_err(|_| {
        JsrInstallError::Other(format!(
            "pinned version `{}` is not valid SemVer",
            pinned.version
        ))
    })?;
    Ok(Selected {
        version,
        stored_token: token.to_owned(),
        meta_sha256: pinned.meta_sha256.clone(),
    })
}

fn verify_offline_tree<J: JsrRegistry + ?Sized>(
    state: &mut WalkState<'_, J>,
    package: &PackageId,
    selected: &Selected,
) -> Result<String, JsrInstallError> {
    let spec_key = format!("{package}@{}", selected.stored_token);
    let pkg_key = state
        .lockfile
        .jsr
        .specifiers
        .get(&spec_key)
        .cloned()
        .ok_or_else(|| {
            JsrInstallError::MissingPin(format!("specifier `{spec_key}` is not in vael.lock"))
        })?;
    let mut seen = BTreeSet::new();
    let mut npm_pins = BTreeSet::new();
    verify_pinned_tree(
        state.lockfile,
        state.cas,
        &pkg_key,
        &mut seen,
        &mut npm_pins,
    )?;
    queue_locked_npm_pins(state, &npm_pins)?;
    Ok(pkg_key)
}

fn verify_pinned_tree(
    lockfile: &Lockfile,
    cas: &CasStore,
    pkg_key: &str,
    seen: &mut BTreeSet<String>,
    npm_pins: &mut BTreeSet<String>,
) -> Result<(), JsrInstallError> {
    if !seen.insert(pkg_key.to_owned()) {
        return Ok(());
    }
    let package = lockfile.jsr.packages.get(pkg_key).ok_or_else(|| {
        JsrInstallError::MissingPin(format!("package `{pkg_key}` is not in vael.lock"))
    })?;
    for (path, file) in &package.files {
        cas.read_verified(&file.sha256, file.size)
            .map_err(|error| {
                JsrInstallError::Integrity(format!("cannot read `{path}` from the CAS: {error}"))
            })?;
    }
    npm_pins.extend(package.dependencies.npm.values().cloned());
    for child in package.dependencies.jsr.values() {
        verify_pinned_tree(lockfile, cas, child, seen, npm_pins)?;
    }
    Ok(())
}

/// Verifies every npm pin in the CAS and records a root request when a
/// specifier round-trips, so the caller can re-check with `--frozen-lockfile`.
fn queue_locked_npm_pins<J: JsrRegistry + ?Sized>(
    state: &mut WalkState<'_, J>,
    pins: &BTreeSet<String>,
) -> Result<(), JsrInstallError> {
    let mut verified = BTreeSet::new();
    for pin in pins {
        if !state.lockfile.packages.contains_key(pin) {
            return Err(JsrInstallError::MissingPin(format!(
                "npm dependency `{pin}` is not in vael.lock"
            )));
        }
        verify_npm_closure(state.lockfile, state.cas, pin, &mut verified)?;
        if let Some(request) = npm_request_for_pin(state.lockfile, pin) {
            let spec_key = format!("{}@{}", request.name, request.constraint);
            if state.seen_npm.insert(spec_key) {
                state.npm_requests.push(request);
            }
        }
    }
    Ok(())
}

fn verify_npm_closure(
    lockfile: &Lockfile,
    cas: &CasStore,
    pin: &str,
    seen: &mut BTreeSet<String>,
) -> Result<(), JsrInstallError> {
    if !seen.insert(pin.to_owned()) {
        return Ok(());
    }
    let package = lockfile.packages.get(pin).ok_or_else(|| {
        JsrInstallError::MissingPin(format!("npm dependency `{pin}` is not in vael.lock"))
    })?;
    read_locked_npm_tree(cas, pin, package)?;
    for child in package.dependencies.values() {
        verify_npm_closure(lockfile, cas, child, seen)?;
    }
    Ok(())
}

fn read_locked_npm_tree(
    cas: &CasStore,
    pin: &str,
    package: &LockedPackage,
) -> Result<(), JsrInstallError> {
    let mut origins = Vec::new();
    if let Some(origin) = origin_from_tarball(&package.tarball_url) {
        origins.push(origin);
    }
    if !origins
        .iter()
        .any(|origin| origin == DEFAULT_REGISTRY_ORIGIN)
    {
        origins.push(DEFAULT_REGISTRY_ORIGIN.to_owned());
    }
    let mut last_error = None;
    for origin in &origins {
        match PackageTree::load_verified(
            cas.cache_root(),
            origin,
            &package.integrity,
            package.tree_sha256.as_deref(),
        ) {
            Ok(Some(_)) => return Ok(()),
            Ok(None) => {}
            Err(error) => last_error = Some(error.to_string()),
        }
    }
    if let Some(error) = last_error {
        return Err(JsrInstallError::Integrity(format!(
            "package `{pin}` failed offline CAS verification: {error}"
        )));
    }
    Err(JsrInstallError::Integrity(format!(
        "package `{pin}` is pinned in vael.lock but missing from the offline CAS cache"
    )))
}

fn origin_from_tarball(tarball_url: &str) -> Option<String> {
    let url = url::Url::parse(tarball_url).ok()?;
    match url.origin() {
        url::Origin::Tuple(..) => Some(url.origin().ascii_serialization()),
        _ => None,
    }
}

/// Builds an npm root request whose formatted specifier key matches `pin`.
///
/// Returns `None` when no specifier points at the pin, or when parsing the key
/// would not round-trip to the same lookup the npm resolver performs.
fn npm_request_for_pin(lockfile: &Lockfile, pin: &str) -> Option<NpmRootRequest> {
    let spec_key = lockfile
        .specifiers
        .iter()
        .find(|(_, target)| target.as_str() == pin)
        .map(|(key, _)| key.clone())?;
    let (name_raw, constraint_raw) = split_npm_spec_key(&spec_key)?;
    let name = PackageName::parse(name_raw).ok()?;
    let constraint = NpmConstraint::parse(constraint_raw).ok()?;
    if format!("{name}@{constraint}") != spec_key {
        return None;
    }
    Some(NpmRootRequest {
        name,
        constraint,
        optional: false,
    })
}

fn split_npm_spec_key(spec_key: &str) -> Option<(&str, &str)> {
    if let Some(rest) = spec_key.strip_prefix('@') {
        let (name, constraint) = rest.split_once('@')?;
        let name_end = name.len().checked_add(1)?;
        Some((spec_key.get(..name_end)?, constraint))
    } else {
        spec_key.split_once('@')
    }
}

fn install_package<J: JsrRegistry + ?Sized>(
    state: &mut WalkState<'_, J>,
    package: &PackageId,
    selected: &Selected,
) -> Result<String, JsrInstallError> {
    let pkg_key = format!("{package}@{}", selected.version);
    if state.built.contains_key(&pkg_key) {
        return Ok(pkg_key);
    }
    if state.in_progress.contains(&pkg_key) {
        return Ok(pkg_key);
    }
    ensure_graph_room(state)?;
    state.in_progress.insert(pkg_key.clone());
    let package_version = PackageVersion {
        package: package.clone(),
        version: selected.version.clone(),
    };
    let bytes = {
        let registry = state.registry.ok_or_else(|| {
            JsrInstallError::Other("jsr: resolution requires a registry client".to_owned())
        })?;
        registry
            .version_metadata(&package_version)
            .map_err(|error| map_fetch("version metadata", &package_version.to_string(), error))?
    };
    let version_meta_sha256 = sha256_hex(&bytes);
    let text = std::str::from_utf8(&bytes).map_err(|_| {
        JsrInstallError::Other(format!(
            "version metadata for `{package_version}` is not valid UTF-8"
        ))
    })?;
    let metadata = VersionMetadata::parse(text, package_version.clone())
        .map_err(|error| JsrInstallError::Other(error.to_string()))?;
    let graph = metadata.module_graph2().ok_or_else(|| {
        JsrInstallError::Other(format!(
            "JSR package `{package_version}` has no moduleGraph2; refusing to install"
        ))
    })?;
    let exports = metadata.exports().cloned().ok_or_else(|| {
        JsrInstallError::Other(format!("JSR package `{package_version}` has no exports"))
    })?;
    let walked = walk_exports(
        state,
        package,
        &selected.version,
        &metadata,
        graph,
        &exports,
    )?;
    let mut files = BTreeMap::new();
    for path in &walked.reachable {
        let body = {
            let registry = state.registry.ok_or_else(|| {
                JsrInstallError::Other("jsr: resolution requires a registry client".to_owned())
            })?;
            registry
                .file(&package_version, path)
                .map_err(|error| map_fetch("file", path, error))?
        };
        metadata
            .verify_file(path, &body)
            .map_err(|error| JsrInstallError::Integrity(error.to_string()))?;
        let stored = state.cas.write_verified(&body).map_err(|error| {
            JsrInstallError::Integrity(format!("cannot store `{path}`: {error}"))
        })?;
        let expected = metadata
            .file_sha256_hex(path)
            .map_err(|error| JsrInstallError::Integrity(error.to_string()))?;
        if stored.sha256 != expected || stored.size != body.len() as u64 {
            return Err(JsrInstallError::Integrity(format!(
                "`{path}` CAS digest does not match the JSR manifest"
            )));
        }
        files.insert(
            path.clone(),
            LockedFile {
                size: stored.size,
                sha256: stored.sha256,
            },
        );
    }
    state.built.insert(
        pkg_key.clone(),
        BuiltPackage {
            version: selected.version.to_string(),
            meta_sha256: selected.meta_sha256.clone(),
            version_meta_sha256,
            exports,
            files,
            jsr_deps: walked.jsr_deps,
        },
    );
    state.npm_links.extend(walked.npm_links);
    for (spec_key, child_key) in walked.specifiers {
        state.specifiers.entry(spec_key).or_insert(child_key);
    }
    state.in_progress.remove(&pkg_key);
    Ok(pkg_key)
}

struct Walked {
    reachable: BTreeSet<String>,
    jsr_deps: BTreeMap<String, String>,
    npm_links: Vec<PendingNpmLink>,
    specifiers: Vec<(String, String)>,
}

fn walk_exports<J: JsrRegistry + ?Sized>(
    state: &mut WalkState<'_, J>,
    package: &PackageId,
    version: &Version,
    metadata: &VersionMetadata,
    graph: &BTreeMap<String, ModuleGraphNode>,
    exports: &BTreeMap<String, String>,
) -> Result<Walked, JsrInstallError> {
    let mut queue = VecDeque::new();
    let mut seen = BTreeSet::new();
    let mut walked = Walked {
        reachable: BTreeSet::new(),
        jsr_deps: BTreeMap::new(),
        npm_links: Vec::new(),
        specifiers: Vec::new(),
    };
    for target in exports.values() {
        let path = export_to_manifest(target)?;
        metadata
            .file_size(&path)
            .map_err(|error| JsrInstallError::Other(error.to_string()))?;
        enqueue_file(package, version, path, &mut queue, &mut seen)?;
    }
    while let Some(current) = queue.pop_front() {
        walked.reachable.insert(current.clone());
        let Some(node) = graph.get(&current) else {
            return Err(JsrInstallError::Other(format!(
                "moduleGraph2 has no node for reachable file `{current}`"
            )));
        };
        for edge in &node.dependencies {
            if edge.dependency_type != "static" {
                continue;
            }
            let Some(specifier) = edge.specifier.as_deref() else {
                continue;
            };
            classify_edge(
                state,
                package,
                version,
                metadata,
                &current,
                specifier,
                &mut EdgeWalk {
                    queue: &mut queue,
                    seen: &mut seen,
                    walked: &mut walked,
                },
            )?;
        }
    }
    Ok(walked)
}

fn enqueue_file(
    package: &PackageId,
    version: &Version,
    path: String,
    queue: &mut VecDeque<String>,
    seen: &mut BTreeSet<String>,
) -> Result<(), JsrInstallError> {
    if seen.len() >= jsr::MAX_MANIFEST_ENTRIES && !seen.contains(&path) {
        return Err(JsrInstallError::Other(format!(
            "JSR package `{package}@{version}` exceeds the {}-file manifest limit",
            jsr::MAX_MANIFEST_ENTRIES
        )));
    }
    if seen.insert(path.clone()) {
        queue.push_back(path);
    }
    Ok(())
}

struct EdgeWalk<'a> {
    queue: &'a mut VecDeque<String>,
    seen: &'a mut BTreeSet<String>,
    walked: &'a mut Walked,
}

fn classify_edge<J: JsrRegistry + ?Sized>(
    state: &mut WalkState<'_, J>,
    package: &PackageId,
    version: &Version,
    metadata: &VersionMetadata,
    current: &str,
    specifier: &str,
    edges: &mut EdgeWalk<'_>,
) -> Result<(), JsrInstallError> {
    if specifier.starts_with("node:") {
        return Ok(());
    }
    if is_relative(specifier) {
        let path = jsr::resolve_relative_manifest_path(current, specifier)
            .map_err(JsrInstallError::Other)?;
        metadata.file_size(&path).map_err(|_| {
            JsrInstallError::Other(format!(
                "relative import `{specifier}` from `{current}` is not in the manifest"
            ))
        })?;
        enqueue_file(package, version, path, edges.queue, edges.seen)?;
        return Ok(());
    }
    if let Some(rest) = specifier.strip_prefix("jsr:") {
        return enqueue_jsr(state, package, version, rest, edges.walked);
    }
    if specifier.starts_with("npm:") {
        return enqueue_npm(state, package, version, specifier, edges.walked);
    }
    Err(JsrInstallError::Other(format!(
        "moduleGraph2 edge `{specifier}` is not an installable package dependency"
    )))
}

fn is_relative(specifier: &str) -> bool {
    specifier.starts_with("./")
        || specifier.starts_with("../")
        || specifier == "."
        || specifier == ".."
        || specifier.starts_with('/')
}

fn enqueue_jsr<J: JsrRegistry + ?Sized>(
    state: &mut WalkState<'_, J>,
    parent: &PackageId,
    parent_version: &Version,
    rest: &str,
    walked: &mut Walked,
) -> Result<(), JsrInstallError> {
    let spec = Specifier::parse(&format!("jsr:{rest}"))
        .map_err(|error| JsrInstallError::Other(format!("invalid jsr: edge: {error}")))?;
    let Some(range) = spec.constraint.raw.clone() else {
        return Err(JsrInstallError::Other(format!(
            "jsr: edge `jsr:{rest}` has no version constraint"
        )));
    };
    let selected = select_package(state, &spec.package, Some(&range))?;
    let child_key = install_package(state, &spec.package, &selected)?;
    let name = spec.package.to_string();
    match walked.jsr_deps.get(&name) {
        Some(existing) if existing != &child_key => {
            return Err(JsrInstallError::Other(format!(
                "JSR package `{parent}@{parent_version}` depends on `{name}` twice with different pins"
            )));
        }
        Some(_) => {}
        None => {
            walked.jsr_deps.insert(name, child_key.clone());
        }
    }
    walked
        .specifiers
        .push((format!("{}@{range}", spec.package), child_key));
    Ok(())
}

fn enqueue_npm<J: JsrRegistry + ?Sized>(
    state: &mut WalkState<'_, J>,
    parent: &PackageId,
    parent_version: &Version,
    specifier: &str,
    walked: &mut Walked,
) -> Result<(), JsrInstallError> {
    let spec = NpmSpecifier::parse(specifier).map_err(|_| {
        JsrInstallError::Other(format!(
            "npm: edge `{specifier}` is not a package specifier with a version"
        ))
    })?;
    let Some(token) = spec.constraint_str() else {
        return Err(JsrInstallError::Other(format!(
            "npm: edge `{specifier}` has no version constraint"
        )));
    };
    let name = PackageName::parse(spec.name().as_str())
        .map_err(|error| JsrInstallError::Other(error.to_string()))?;
    let constraint =
        NpmConstraint::parse(token).map_err(|error| JsrInstallError::Other(error.to_string()))?;
    let spec_key = format!("{name}@{constraint}");
    if !state.seen_npm.contains(&spec_key) {
        ensure_graph_room(state)?;
        state.seen_npm.insert(spec_key.clone());
        state.npm_requests.push(NpmRootRequest {
            name,
            constraint,
            optional: false,
        });
    }
    walked.npm_links.push(PendingNpmLink {
        jsr_package_key: format!("{parent}@{parent_version}"),
        npm_name: spec.name().to_string(),
        spec_key,
    });
    Ok(())
}

fn commit_built<J: JsrRegistry + ?Sized>(
    state: &mut WalkState<'_, J>,
) -> Result<(), JsrInstallError> {
    for (key, package) in &state.built {
        state.lockfile.jsr.packages.insert(
            key.clone(),
            LockedJsrPackage {
                version: package.version.clone(),
                meta_sha256: package.meta_sha256.clone(),
                version_meta_sha256: package.version_meta_sha256.clone(),
                exports: package.exports.clone(),
                files: package.files.clone(),
                dependencies: LockedEcosystemDependencies {
                    jsr: package.jsr_deps.clone(),
                    npm: BTreeMap::new(),
                },
            },
        );
    }
    for (spec_key, pkg_key) in &state.specifiers {
        state
            .lockfile
            .jsr
            .specifiers
            .insert(spec_key.clone(), pkg_key.clone());
    }
    Ok(())
}

fn export_to_manifest(target: &str) -> Result<String, JsrInstallError> {
    let Some(rest) = target.strip_prefix("./") else {
        return Err(JsrInstallError::Other(format!(
            "export target `{target}` is not a relative path"
        )));
    };
    Ok(format!("/{rest}"))
}

fn caret_or_exact(version: &Version) -> String {
    if version.major >= 1 && version.pre.is_empty() {
        format!("^{version}")
    } else {
        version.to_string()
    }
}

/// Counts distinct JSR and npm packages resolved by this install, not stale pins.
fn ensure_graph_room<J: JsrRegistry + ?Sized>(
    state: &WalkState<'_, J>,
) -> Result<(), JsrInstallError> {
    let count = state
        .built
        .len()
        .saturating_add(state.in_progress.len())
        .saturating_add(state.seen_npm.len());
    if count >= state.limit {
        return Err(JsrInstallError::Other(format!(
            "the install graph already has {} packages, the limit",
            state.limit
        )));
    }
    Ok(())
}

fn map_fetch(action: &str, subject: &str, error: JsrFetchError) -> JsrInstallError {
    match error {
        JsrFetchError::NotFound => {
            JsrInstallError::Other(format!("the {action} for `{subject}` was not found"))
        }
        JsrFetchError::Unavailable(reason) => JsrInstallError::Other(format!(
            "cannot fetch the {action} for `{subject}`: {reason}"
        )),
    }
}
