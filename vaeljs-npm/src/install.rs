//! `add` and `install` for `npm:` and `jsr:` packages.
//!
//! The orchestrator resolves, verifies, and publishes into the existing CAS,
//! then writes `vael.lock` version 2 and, for `add` only, the manifest. It does
//! not execute lifecycle scripts, create `node_modules`, or construct an HTTP
//! client. Callers pass an [`NpmRegistry`] and, for `jsr:`, a [`JsrRegistry`],
//! including in-memory mocks. `github:` stays unimplemented.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use vaeljs_manifest::{
    Manifest, NormalizedSpecifier, PackageName as ManifestPackageName, discover_manifest,
    edit_string_member,
};
use vaeljs_remote::jsr::{PackageId as JsrPackageId, Specifier as JsrSpecifier};

use crate::cas::{CasStore, read_bounded_regular_file, sha256_hex};
use crate::jsr_install::{
    JsrInstallError, JsrRegistry, JsrRequest, link_npm_dependencies, resolve_jsr_graph,
};
use crate::lockfile::{
    LOCKFILE_NAME, LOCKFILE_VERSION_V1, LOCKFILE_VERSION_V2, Lockfile, MAX_LOCKFILE_BYTES,
};
use crate::package_json::{MAX_PACKAGE_JSON_BYTES, PackageJson, TargetPlatform};
use crate::resolver::{
    NpmGraphResolver, NpmRegistry, NpmRootRequest, ResolvedNpmGraph, ResolverError,
    resolve_requests_with_lockfile,
};
use crate::semver::{NpmVersion, VersionConstraint};
use crate::specifier::{NpmSpecifier, PackageName};
use crate::tarball::NpmLimits;

const MANIFEST_FILE: &str = "vael.jsonc";
const PACKAGE_JSON: &str = "package.json";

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
pub struct AddOptions {
    /// Directory the command was run from.
    pub cwd: PathBuf,
    /// Explicit `--config` path. Must be named `vael.jsonc` or `package.json`.
    pub config: Option<PathBuf>,
    /// Import-map key override. Valid only for `vael.jsonc`.
    pub name: Option<String>,
    /// Package name used only when creating `vael.jsonc`.
    pub package_name: Option<String>,
    /// Write `package.json` `devDependencies` instead of `dependencies`.
    pub dev: bool,
    /// Resolve only from `vael.lock` and the CAS.
    pub offline: bool,
    /// Package specifiers, in order.
    pub specifiers: Vec<String>,
    /// CAS root (`$XDG_CACHE_HOME/vaeljs/packages`).
    pub cache_root: PathBuf,
}

/// Arguments for [`install_project`].
pub struct InstallOptions {
    /// Directory the command was run from.
    pub cwd: PathBuf,
    /// Explicit `--config` path.
    pub config: Option<PathBuf>,
    /// Refuse missing pins and do not write `vael.lock`.
    pub frozen_lockfile: bool,
    /// Do not use the network and do not write `vael.lock`.
    pub offline: bool,
    /// CAS root.
    pub cache_root: PathBuf,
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
/// [`add_packages_with_jsr`] to install them. `github:` fails before either
/// file is replaced.
pub fn add_packages<R: NpmRegistry + ?Sized>(
    options: &AddOptions,
    registry: Option<&R>,
) -> Result<InstallReport, InstallFailure> {
    add_packages_with_jsr(options, registry, None)
}

/// Adds `npm:` and `jsr:` packages and writes `vael.lock` version 2 before the
/// manifest.
///
/// Fetch and CAS ingest finish before the project advisory lock is taken. After
/// the lock, `vael.lock` and the manifest are re-read and compared with the
/// pre-fetch bytes; a concurrent write aborts before either file is replaced.
/// `github:` fails before either file is replaced. A failure of any specifier
/// leaves both files unchanged. Lifecycle scripts are audited and never
/// executed. `registry` and `jsr` may be `None` when `options.offline` is set.
pub fn add_packages_with_jsr<R: NpmRegistry + ?Sized>(
    options: &AddOptions,
    registry: Option<&R>,
    jsr: Option<&dyn JsrRegistry>,
) -> Result<InstallReport, InstallFailure> {
    if options.specifiers.is_empty() {
        return Err(usage("`add` requires at least one package specifier"));
    }
    let parsed = parse_add_specifiers(&options.specifiers)?;
    let target = select_add_target(options)?;
    reject_unimplemented(&parsed, &target)?;
    reject_target_flags(options, &target)?;

    let project_dir = target_dir(&target)?;
    let cas = CasStore::new(&options.cache_root);
    let resolved = resolve_npm_adds(&parsed, &target, options, registry, &cas)?;
    reject_key_collisions(&resolved)?;
    reject_existing_keys(&target, &resolved, options.dev)?;

    // Fetch and publish CAS objects before the advisory lock. The snapshots are
    // the bytes a concurrent writer must not have changed by the time we write.
    let lock_path = project_dir.join(LOCKFILE_NAME);
    let (mut lockfile, lock_bytes) = read_lock_snapshot(&lock_path)?;
    let graph = resolve_graph(&resolved, options.offline, registry, &cas, &mut lockfile)?;
    let jsr_added = resolve_add_jsr(&parsed, options, jsr, &cas, &mut lockfile, registry)?;
    reject_jsr_collisions(&resolved, &jsr_added)?;
    reject_existing_jsr_keys(&target, &jsr_added)?;
    let _lock = acquire_project_lock(&options.cache_root, &project_dir)?;
    ensure_unchanged(&lock_path, lock_bytes.as_deref())?;
    ensure_unchanged(manifest_path(&target), manifest_snapshot(&target))?;
    lockfile.version = LOCKFILE_VERSION_V2;
    let warnings = audit_warnings(&graph);
    let stdout = added_lines(&resolved, &jsr_added, &target);
    let lock_json = lockfile
        .to_json_pretty()
        .map_err(|err| InstallFailure::Runtime(err.to_string()))?;
    if lock_json.as_bytes() != lock_bytes.as_deref().unwrap_or(&[]) {
        write_if_unchanged(&lock_path, lock_bytes.as_deref(), &lock_json)?;
    }
    write_manifest(&target, &resolved, &jsr_added, options.dev)?;
    Ok(InstallReport {
        stdout,
        stderr: warnings,
    })
}

/// Installs the npm dependencies already declared by the manifest.
///
/// `jsr:` imports fail because this entry point has no JSR registry. Use
/// [`install_project_with_jsr`]. `github:` imports fail before `vael.lock` is
/// replaced.
pub fn install_project<R: NpmRegistry + ?Sized>(
    options: &InstallOptions,
    registry: Option<&R>,
) -> Result<InstallReport, InstallFailure> {
    install_project_with_jsr(options, registry, None)
}

/// Installs npm and JSR dependencies already declared by the manifest.
///
/// The manifest is never written. `github:` imports fail before `vael.lock` is
/// replaced. Fetch and CAS ingest finish before the project advisory lock is
/// taken; a concurrent lockfile or manifest write aborts before `vael.lock` is
/// replaced. `--frozen-lockfile` and `--offline` do not write the lockfile. A
/// v1 lockfile plus a `jsr:` import fails a frozen install. A non-frozen
/// install upgrades the file to version 2.
pub fn install_project_with_jsr<R: NpmRegistry + ?Sized>(
    options: &InstallOptions,
    registry: Option<&R>,
    jsr: Option<&dyn JsrRegistry>,
) -> Result<InstallReport, InstallFailure> {
    let loaded = load_install_inputs(options)?;
    if loaded.requests.is_empty() && loaded.jsr.is_empty() {
        return Err(usage(
            "nothing to install; run vjs add or create vael.jsonc",
        ));
    }
    let cas = CasStore::new(&options.cache_root);
    let lock_path = loaded.project_dir.join(LOCKFILE_NAME);
    let (mut lockfile, lock_bytes) = read_lock_snapshot(&lock_path)?;
    let frozen = options.frozen_lockfile;
    let offline = options.offline || frozen;
    if frozen && !loaded.jsr.is_empty() && lockfile.version == LOCKFILE_VERSION_V1 {
        return Err(InstallFailure::Runtime(
            "frozen lockfile violation: jsr: import is not pinned in vael.lock".to_owned(),
        ));
    }
    let registry = if offline { None } else { registry };
    let jsr = if offline { None } else { jsr };
    let (modified, warnings) = if loaded.requests.is_empty() {
        (false, String::new())
    } else {
        let (graph, npm_modified) = resolve_requests_with_lockfile(
            &loaded.requests,
            &mut lockfile,
            &cas,
            registry,
            registry_origin_of(registry),
            frozen,
            offline,
            NpmLimits::default(),
            &TargetPlatform::current(),
        )
        .map_err(|err| map_resolve_error(err, frozen))?;
        (npm_modified, audit_warnings(&graph))
    };
    let jsr_modified = resolve_install_jsr(
        &loaded.jsr,
        jsr,
        &cas,
        &mut lockfile,
        registry,
        offline,
        frozen,
    )
    .map_err(|err| map_jsr_error(err, frozen))?;
    let _lock = acquire_project_lock(&options.cache_root, &loaded.project_dir)?;
    if !frozen && !options.offline {
        ensure_unchanged(&lock_path, lock_bytes.as_deref())?;
        if let Some(text) = &loaded.vael_text {
            ensure_unchanged(
                &loaded.project_dir.join(MANIFEST_FILE),
                Some(text.as_bytes()),
            )?;
        }
        if let Some(text) = &loaded.package_text {
            ensure_unchanged(
                &loaded.project_dir.join(PACKAGE_JSON),
                Some(text.as_bytes()),
            )?;
        }
        let version_upgrade = lockfile.version != LOCKFILE_VERSION_V2;
        lockfile.version = LOCKFILE_VERSION_V2;
        if modified || jsr_modified || version_upgrade {
            let json = lockfile
                .to_json_pretty()
                .map_err(|err| InstallFailure::Runtime(err.to_string()))?;
            write_if_unchanged(&lock_path, lock_bytes.as_deref(), &json)?;
        }
    }
    Ok(InstallReport {
        stdout: String::new(),
        stderr: warnings,
    })
}

struct InstallInputs {
    project_dir: PathBuf,
    requests: Vec<NpmRootRequest>,
    jsr: Vec<JsrRequest>,
    /// `vael.jsonc` bytes read before fetch, when that file exists.
    vael_text: Option<String>,
    /// `package.json` bytes read before fetch, when that file exists.
    package_text: Option<String>,
}

fn load_install_inputs(options: &InstallOptions) -> Result<InstallInputs, InstallFailure> {
    let (project_dir, vael_text, package_text) = locate_install_files(options)?;
    let mut vael_requests: Vec<(String, String, String)> = Vec::new();
    let mut jsr_requests = Vec::new();
    if let Some(text) = &vael_text {
        let manifest = Manifest::parse(text).map_err(|err| usage(err.to_string()))?;
        if manifest
            .imports
            .iter()
            .any(|(_, spec)| matches!(spec, NormalizedSpecifier::Gh(_)))
        {
            return Err(usage("`github:` install is not implemented"));
        }
        for (key, spec) in manifest.imports.iter() {
            match spec {
                NormalizedSpecifier::Npm(npm) => {
                    vael_requests.push((
                        key.to_owned(),
                        npm.name().to_owned(),
                        npm.version().to_owned(),
                    ));
                }
                NormalizedSpecifier::Jsr(jsr) => {
                    let parsed = JsrSpecifier::parse(&jsr.canonical())
                        .map_err(|err| usage(err.to_string()))?;
                    let explicit = parsed.constraint.raw.clone().ok_or_else(|| {
                        usage(format!(
                            "import key `{key}` maps to a jsr: specifier with no version"
                        ))
                    })?;
                    jsr_requests.push((key.to_owned(), jsr.canonical(), parsed.package, explicit));
                }
                NormalizedSpecifier::Gh(_) => {
                    return Err(usage("`github:` install is not implemented"));
                }
                _ => {}
            }
        }
    }
    let mut package_requests: Vec<(String, String, bool)> = Vec::new();
    if let Some(text) = &package_text {
        let pkg = PackageJson::parse_str(text).map_err(|err| usage(err.to_string()))?;
        push_package_deps(&mut package_requests, &pkg.dependencies, false)?;
        push_package_deps(&mut package_requests, &pkg.dev_dependencies, false)?;
        push_package_deps(&mut package_requests, &pkg.optional_dependencies, true)?;
    }
    for (key, vael_name, vael_range) in &vael_requests {
        if let Some((_, pkg_range, _)) = package_requests.iter().find(|(name, _, _)| name == key) {
            let same = vael_name == key && vael_range == pkg_range;
            if !same {
                return Err(usage(format!(
                    "import key `{key}` maps to `npm:{vael_name}@{vael_range}` in vael.jsonc and `{pkg_range}` in package.json"
                )));
            }
        }
    }
    for (key, canonical, _, _) in &jsr_requests {
        if let Some((_, pkg_range, _)) = package_requests.iter().find(|(name, _, _)| name == key) {
            return Err(usage(format!(
                "import key `{key}` maps to `{canonical}` in vael.jsonc and `{pkg_range}` in package.json"
            )));
        }
    }
    let mut requests = Vec::new();
    let mut seen = BTreeMap::<String, String>::new();
    for (key, name, range) in &vael_requests {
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
        let package = PackageName::parse(name).map_err(|err| usage(err.to_string()))?;
        let constraint = VersionConstraint::parse(range).map_err(|err| usage(err.to_string()))?;
        let id = format!("{package}@{constraint}");
        if seen.contains_key(&id) {
            continue;
        }
        seen.insert(id, range.clone());
        requests.push(NpmRootRequest {
            name: package,
            constraint,
            optional: *optional,
        });
    }
    let jsr = jsr_requests
        .into_iter()
        .map(|(_, _, package, explicit)| JsrRequest {
            package,
            explicit: Some(explicit),
        })
        .collect();
    Ok(InstallInputs {
        project_dir,
        requests,
        jsr,
        vael_text,
        package_text,
    })
}

fn push_package_deps(
    out: &mut Vec<(String, String, bool)>,
    deps: &BTreeMap<String, String>,
    optional: bool,
) -> Result<(), InstallFailure> {
    for (name, range) in deps {
        if let Some((existing, _, _)) = out.iter().find(|(n, _, _)| n == name) {
            let _ = existing;
            if out.iter().any(|(n, r, _)| n == name && r != range) {
                return Err(usage(format!(
                    "package.json key `{name}` was requested twice with different targets"
                )));
            }
            continue;
        }
        out.push((name.clone(), range.clone(), optional));
    }
    Ok(())
}

fn locate_install_files(
    options: &InstallOptions,
) -> Result<(PathBuf, Option<String>, Option<String>), InstallFailure> {
    if let Some(config) = &options.config {
        let kind = file_kind(config)?;
        let text = read_text(config, kind == ManifestKind::Vael)?;
        let dir = parent_dir(config)?;
        let (vael, package) = match kind {
            ManifestKind::Vael => {
                let sibling = dir.join(PACKAGE_JSON);
                let package = if sibling.is_file() {
                    Some(read_text(&sibling, false)?)
                } else {
                    None
                };
                (Some(text), package)
            }
            ManifestKind::PackageJson => {
                let sibling = dir.join(MANIFEST_FILE);
                let vael = if sibling.is_file() {
                    Some(read_text(&sibling, true)?)
                } else {
                    None
                };
                (vael, Some(text))
            }
        };
        return Ok((dir, vael, package));
    }
    if let Some(found) =
        discover_manifest(&options.cwd, None).map_err(|err| usage(err.to_string()))?
    {
        let dir = found.dir.clone();
        let text = read_text(&found.path, true)?;
        let sibling = dir.join(PACKAGE_JSON);
        let package = if sibling.is_file() {
            Some(read_text(&sibling, false)?)
        } else {
            None
        };
        return Ok((dir, Some(text), package));
    }
    let package_path = options.cwd.join(PACKAGE_JSON);
    if package_path.is_file() {
        let text = read_text(&package_path, false)?;
        return Ok((options.cwd.clone(), None, Some(text)));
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
        Some(MANIFEST_FILE) => Ok(ManifestKind::Vael),
        Some(PACKAGE_JSON) => Ok(ManifestKind::PackageJson),
        _ => Err(usage("`--config` must name vael.jsonc or package.json")),
    }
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
    NotImplemented {
        scheme: &'static str,
    },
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
        return Ok(AddKind::NotImplemented { scheme: "github:" });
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
    for item in parsed {
        match &item.kind {
            AddKind::Jsr { .. } | AddKind::NotImplemented { .. }
                if matches!(target, ManifestTarget::PackageJson { .. }) =>
            {
                return Err(usage(
                    "jsr: and github: dependencies require vael.jsonc imports.\nThis directory has package.json and no vael.jsonc.\nvjs add will not create vael.jsonc beside package.json, and will not write\njsr: or github: into package.json. Create vael.jsonc, then re-run add.",
                ));
            }
            AddKind::NotImplemented { scheme } => {
                return Err(usage(format!("`{scheme}` add is not implemented")));
            }
            _ => {}
        }
    }
    Ok(())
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
        path: options.cwd.join(MANIFEST_FILE),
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

fn parent_dir(path: &Path) -> Result<PathBuf, InstallFailure> {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .ok_or_else(|| InstallFailure::Runtime("manifest path has no parent directory".to_owned()))
}

fn resolve_npm_adds<R: NpmRegistry + ?Sized>(
    parsed: &[ParsedAdd],
    target: &ManifestTarget,
    options: &AddOptions,
    registry: Option<&R>,
    cas: &CasStore,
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
        if options.offline {
            let Some(token) = explicit else {
                return Err(InstallFailure::Runtime(format!(
                    "offline npm resolution failed: specifier `{name}` is not in vael.lock and --offline disables network fetches"
                )));
            };
            let constraint = VersionConstraint::parse(token)
                .map_err(|err| InstallFailure::Runtime(err.to_string()))?;
            let resolved = offline_resolved_version(name, &constraint, &target_dir(target)?, cas)?;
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
    project_dir: &Path,
    _cas: &CasStore,
) -> Result<String, InstallFailure> {
    let lock_path = project_dir.join(LOCKFILE_NAME);
    let lockfile = if lock_path.is_file() {
        Lockfile::read_from_path(&lock_path)
            .map_err(|err| InstallFailure::Runtime(err.to_string()))?
    } else {
        return Err(InstallFailure::Runtime(format!(
            "offline npm resolution failed: specifier `{name}@{constraint}` is not in vael.lock and --offline disables network fetches"
        )));
    };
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

fn resolve_graph<R: NpmRegistry + ?Sized>(
    adds: &[NpmAdd],
    offline: bool,
    registry: Option<&R>,
    cas: &CasStore,
    lockfile: &mut Lockfile,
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
    if offline {
        let (graph, _) = resolve_requests_with_lockfile(
            &requests,
            lockfile,
            cas,
            None::<&R>,
            registry_origin_of(registry),
            false,
            true,
            NpmLimits::default(),
            &TargetPlatform::current(),
        )
        .map_err(|err| InstallFailure::Runtime(err.to_string()))?;
        rewrite_omitted_specifiers(lockfile, adds);
        return Ok(graph);
    }
    let registry = registry.ok_or_else(|| {
        InstallFailure::Runtime(
            "offline npm resolution failed: remote loading is disabled".to_owned(),
        )
    })?;
    let resolver = NpmGraphResolver::new(registry, cas.clone());
    let graph = resolver
        .resolve_requests(&requests)
        .map_err(|err| InstallFailure::Runtime(err.to_string()))?;
    lockfile.record_graph(&graph);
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

fn reject_key_collisions(adds: &[NpmAdd]) -> Result<(), InstallFailure> {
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
    Ok(())
}

fn reject_existing_keys(
    target: &ManifestTarget,
    adds: &[NpmAdd],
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
    dev: bool,
) -> Result<(), InstallFailure> {
    match target {
        ManifestTarget::CreateVael { path, name } => {
            let body = render_created_manifest(name, adds, jsr);
            Manifest::parse(&body).map_err(|err| usage(err.to_string()))?;
            write_if_unchanged(path, None, &body)
        }
        ManifestTarget::Vael { path, text } => {
            let mut current = text.clone();
            for add in adds {
                current = edit_string_member(
                    &current,
                    &["imports"],
                    &add.import_key,
                    &add.stored_value,
                    true,
                )
                .map_err(|err| usage(err.to_string()))?;
            }
            for add in jsr {
                current = edit_string_member(
                    &current,
                    &["imports"],
                    &add.import_key,
                    &add.stored_value,
                    true,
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
    let mut out = lines.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

fn audit_warnings(graph: &ResolvedNpmGraph) -> String {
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

fn resolve_install_jsr<R: NpmRegistry + ?Sized>(
    requests: &[JsrRequest],
    jsr: Option<&dyn JsrRegistry>,
    cas: &CasStore,
    lockfile: &mut Lockfile,
    npm: Option<&R>,
    offline: bool,
    frozen: bool,
) -> Result<bool, JsrInstallError> {
    if requests.is_empty() {
        return Ok(false);
    }
    let before = lockfile
        .to_json_pretty()
        .map_err(|err| JsrInstallError::Other(err.to_string()))?;
    let output = resolve_jsr_graph(requests, lockfile, cas, jsr, offline)?;
    if !output.npm_requests.is_empty() {
        resolve_npm_requests(&output.npm_requests, offline, npm, cas, lockfile, frozen)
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
) -> Result<(), InstallFailure> {
    if requests.is_empty() {
        return Ok(());
    }
    let registry = if offline { None } else { registry };
    resolve_requests_with_lockfile(
        requests,
        lockfile,
        cas,
        registry,
        registry_origin_of(registry),
        frozen,
        offline,
        NpmLimits::default(),
        &TargetPlatform::current(),
    )
    .map_err(|err| map_resolve_error(err, frozen))?;
    Ok(())
}

fn reject_jsr_collisions(
    npm: &[NpmAdd],
    jsr: &[crate::jsr_install::ResolvedJsrAdd],
) -> Result<(), InstallFailure> {
    let mut seen: BTreeMap<&str, &str> = BTreeMap::new();
    for add in npm {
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
    if fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(InstallFailure::Usage(
            "refusing to read a symlink manifest".to_owned(),
        ));
    }
    let bytes = read_bounded_regular_file(path, None, limit)
        .map_err(|_| InstallFailure::Usage("could not read the manifest".to_owned()))?;
    String::from_utf8(bytes)
        .map_err(|_| InstallFailure::Usage("the manifest is not valid UTF-8".to_owned()))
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
