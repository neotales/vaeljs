//! GitHub package ingest, engines gate, and offline `github-pkg://` helpers.
//!
//! [`GithubArchiveIngestor`] is a separate extractor. It does not call
//! [`crate::TarballIngestor`] and cannot skip that ingestor's SRI check.
//! Lifecycle scripts are never executed.

use std::collections::{BTreeMap, BTreeSet};

use sha2::{Digest, Sha256};
use vaeljs_manifest::{ExportKey, ExportTarget, GithubPackageSpecifier, Manifest};
use vaeljs_module_policy::{PackageType, package_module_format};
use vaeljs_remote::{GithubArchive, GithubError, RemoteClient, fetch_github_package};

use crate::cas::{CasStore, sha256_hex};
use crate::lockfile::{LockedEcosystemDependencies, LockedFile, LockedGithubPackage, Lockfile};
use crate::package_json::{ExportsField, PackageJson};
use crate::semver::{NpmVersion, VersionConstraint};
use crate::specifier::NpmSpecifier;
use crate::tarball::{NpmLimits, TarballError, extract_archive_files};

const NOT_A_PACKAGE: &str = "\
github:{owner}/{repo} is not a VaelJS package.
The repo root has neither vael.jsonc with exports nor package.json engines.vaeljs / engines.vjs.
Arbitrary Node repositories are not installed.
Add a root vael.jsonc, or add \"engines\": { \"vaeljs\": \">=0.0.0-alpha.11\" }.
npm, pnpm, and yarn do not fail an install because of an unrecognized engines key.";

/// One fetched public GitHub archive, before the engines gate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchedGithubPackage {
    /// 40-character lowercase commit SHA.
    pub commit: String,
    /// Ref the user typed, when they typed one.
    pub requested_ref: Option<String>,
    /// Compressed archive bytes.
    pub compressed: Vec<u8>,
    /// Lowercase SHA-256 of `compressed`.
    pub archive_sha256: String,
}

/// A GitHub package that passed the gate and was published into the CAS.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedGithubPackage {
    /// Import-map key from the repo name, when one is usable.
    pub import_name: Option<String>,
    /// Lockfile package object. `dependencies.npm` targets are filled by the caller
    /// after npm resolution.
    pub locked: LockedGithubPackage,
    /// `npm:` dependencies declared by reachable files or by root
    /// `package.json` `dependencies`, as bind name + spec token.
    ///
    /// An `npm:` alias keeps the object key as the bind name and the raw
    /// `npm:real@range` value as the spec. Install looks the pin up under the
    /// fetched package, not the alias key.
    pub npm_dependencies: Vec<(String, String)>,
    /// Lifecycle hook names declared by `package.json`. Names only, never bodies.
    pub ignored_scripts: Vec<String>,
}

/// Fetches a public GitHub package. No git binary, SSH, or credentials.
pub trait GithubPackageClient {
    /// Resolves `requested_ref` and downloads the archive for `owner/repo`.
    fn fetch_package(
        &self,
        owner: &str,
        repo: &str,
        requested_ref: Option<&str>,
    ) -> Result<FetchedGithubPackage, String>;
}

/// Production client. Every request goes through [`RemoteClient`].
#[derive(Clone)]
pub struct RemoteGithubClient {
    client: RemoteClient,
    max_compressed_bytes: usize,
}

impl RemoteGithubClient {
    /// Builds a client that uses `client` and the default archive byte cap.
    pub fn with_client(client: &RemoteClient) -> Self {
        Self {
            client: client.clone(),
            max_compressed_bytes: NpmLimits::default().max_tarball_compressed_bytes,
        }
    }
}

impl GithubPackageClient for RemoteGithubClient {
    fn fetch_package(
        &self,
        owner: &str,
        repo: &str,
        requested_ref: Option<&str>,
    ) -> Result<FetchedGithubPackage, String> {
        let archive = fetch_github_package(
            &self.client,
            owner,
            repo,
            requested_ref,
            self.max_compressed_bytes,
        )
        .map_err(display_github_error)?;
        fetched_from_archive(archive)
    }
}

fn fetched_from_archive(archive: GithubArchive) -> Result<FetchedGithubPackage, String> {
    let actual = sha256_hex(&archive.compressed);
    if actual != archive.archive_sha256 {
        return Err("GitHub archive SHA-256 did not match the downloaded bytes".to_owned());
    }
    Ok(FetchedGithubPackage {
        commit: archive.commit,
        requested_ref: archive.requested_ref,
        compressed: archive.compressed,
        archive_sha256: archive.archive_sha256,
    })
}

fn display_github_error(error: GithubError) -> String {
    error.to_string()
}

/// In-memory GitHub archive extractor. It does not accept an integrity-skip flag.
#[derive(Clone, Debug)]
pub struct GithubArchiveIngestor {
    limits: NpmLimits,
}

impl GithubArchiveIngestor {
    /// Creates an ingestor bounded by `limits`.
    pub fn new(limits: NpmLimits) -> Self {
        Self { limits }
    }

    /// Extracts `compressed`, stripping the single top-level directory.
    ///
    /// Symlinks, hardlinks, traversal, absolute paths, duplicate paths, and
    /// native binaries are rejected. Nested `node_modules` members are omitted
    /// and never published. No lifecycle script is read as a command.
    pub fn extract(&self, compressed: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, TarballError> {
        extract_archive_files(compressed, &self.limits)
    }
}

/// Gates an extracted repo and publishes reachable files into `cas`.
pub fn prepare_github_package(
    cas: &CasStore,
    owner: &str,
    repo: &str,
    fetched: &FetchedGithubPackage,
    limits: &NpmLimits,
) -> Result<PreparedGithubPackage, String> {
    if !is_sha40(&fetched.commit) {
        return Err("GitHub commit SHA is not 40 lowercase hex characters".to_owned());
    }
    let actual = sha256_hex(&fetched.compressed);
    if actual != fetched.archive_sha256 || !is_sha256(&actual) {
        return Err("GitHub archive SHA-256 did not match the downloaded bytes".to_owned());
    }
    let files = GithubArchiveIngestor::new(*limits)
        .extract(&fetched.compressed)
        .map_err(|err| err.to_string())?;
    let gated = gate_extracted(owner, repo, &files)?;
    let reachable = walk_reachable(&files, &gated.roots, limits)?;
    let mut published = BTreeMap::new();
    for path in reachable.files {
        let bytes = files
            .get(&path)
            .ok_or_else(|| format!("reachable file `{path}` is not in the archive"))?;
        if bytes.len() > limits.max_file_bytes {
            return Err(format!(
                "file `{path}` exceeds the {}-byte limit",
                limits.max_file_bytes
            ));
        }
        let digest = cas.write_verified(bytes).map_err(|err| err.to_string())?;
        published.insert(
            path,
            LockedFile {
                size: digest.size,
                sha256: digest.sha256,
            },
        );
    }
    for manifest in ["vael.jsonc", "package.json"] {
        if files.contains_key(manifest) && !published.contains_key(manifest) {
            let bytes = &files[manifest];
            let digest = cas.write_verified(bytes).map_err(|err| err.to_string())?;
            published.insert(
                manifest.to_owned(),
                LockedFile {
                    size: digest.size,
                    sha256: digest.sha256,
                },
            );
        }
    }
    Ok(PreparedGithubPackage {
        import_name: gated.import_name,
        locked: LockedGithubPackage {
            commit: fetched.commit.clone(),
            requested_ref: fetched.requested_ref.clone(),
            archive_sha256: fetched.archive_sha256.clone(),
            exports: gated.exports,
            files: published,
            dependencies: LockedEcosystemDependencies::default(),
        },
        npm_dependencies: manifest_npm_dependencies(&files, reachable.npm),
        ignored_scripts: ignored_scripts_in(files.get("package.json").map(Vec::as_slice)),
    })
}

/// Lifecycle hook names in `package.json` bytes. Empty when the file is absent
/// or not a package.json this parser accepts. Bodies are never returned.
fn ignored_scripts_in(bytes: Option<&[u8]>) -> Vec<String> {
    let Some(bytes) = bytes else {
        return Vec::new();
    };
    PackageJson::parse_bytes(bytes)
        .map(|pkg| pkg.ignored_lifecycle_scripts())
        .unwrap_or_default()
}

struct GatedRepo {
    import_name: Option<String>,
    exports: BTreeMap<String, String>,
    roots: Vec<String>,
}

fn gate_extracted(
    owner: &str,
    repo: &str,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<GatedRepo, String> {
    let cli = cli_version()?;
    let package_json = files.get("package.json");
    let engines = match package_json {
        Some(bytes) => read_engines(bytes)?,
        None => Engines::default(),
    };
    if let Some(bytes) = files.get("vael.jsonc") {
        let text =
            std::str::from_utf8(bytes).map_err(|_| "vael.jsonc is not valid UTF-8".to_owned())?;
        let manifest = Manifest::parse(text).map_err(|err| err.to_string())?;
        let Some(exports) = &manifest.exports else {
            return Err(format!(
                "github:{owner}/{repo} has vael.jsonc but no exports; it is not an installable package"
            ));
        };
        check_engines(owner, repo, &engines, &cli)?;
        let (map, roots) = exports_from_manifest(exports)?;
        return Ok(GatedRepo {
            import_name: Some(manifest.name.as_str().to_owned()),
            exports: map,
            roots,
        });
    }
    let Some(bytes) = package_json else {
        return Err(not_a_package(owner, repo));
    };
    if !engines.has_vael_key() {
        return Err(not_a_package(owner, repo));
    }
    check_engines(owner, repo, &engines, &cli)?;
    let pkg = PackageJson::parse_bytes(bytes).map_err(|err| err.to_string())?;
    let (map, entry) = package_json_entry(owner, repo, &pkg)?;
    let format = package_module_format(
        std::path::Path::new(&entry),
        npm_type_to_policy(pkg.package_type),
    )
    .map_err(|reason| format!("github:{owner}/{repo} entrypoint is not ESM: {reason}"))?;
    let _ = format;
    let name = pkg.name.filter(|name| import_key_ok(name));
    Ok(GatedRepo {
        import_name: name,
        exports: map,
        roots: vec![strip_dot_slash(&entry)],
    })
}

/// Adds root `package.json` `dependencies` that the import scan did not already
/// record. Alias specs stay `(bind name, raw npm: spec)` so install can look
/// the pin up under the fetched package.
fn manifest_npm_dependencies(
    files: &BTreeMap<String, Vec<u8>>,
    mut npm: Vec<(String, String)>,
) -> Vec<(String, String)> {
    let Some(bytes) = files.get("package.json") else {
        return npm;
    };
    let Ok(pkg) = PackageJson::parse_bytes(bytes) else {
        return npm;
    };
    let mut seen: BTreeSet<String> = npm
        .iter()
        .map(|(name, range)| format!("{name}\0{range}"))
        .collect();
    for (name, range) in &pkg.dependencies {
        if seen.insert(format!("{name}\0{range}")) {
            npm.push((name.clone(), range.clone()));
        }
    }
    npm
}

fn not_a_package(owner: &str, repo: &str) -> String {
    NOT_A_PACKAGE
        .replace("{owner}", owner)
        .replace("{repo}", repo)
}

fn exports_from_manifest(
    exports: &vaeljs_manifest::Exports,
) -> Result<(BTreeMap<String, String>, Vec<String>), String> {
    let mut map = BTreeMap::new();
    let mut roots = Vec::new();
    match exports {
        vaeljs_manifest::Exports::Single(target) => {
            map.insert(".".to_owned(), target.as_str().to_owned());
            roots.push(strip_dot_slash(target.as_str()));
        }
        vaeljs_manifest::Exports::Map(entries) => {
            if entries.is_empty() {
                return Err("vael.jsonc exports map is empty".to_owned());
            }
            for (key, target) in entries {
                map.insert(key.as_str().to_owned(), target.as_str().to_owned());
                roots.push(strip_dot_slash(target.as_str()));
            }
        }
    }
    Ok((map, roots))
}

fn package_json_entry(
    owner: &str,
    repo: &str,
    pkg: &PackageJson,
) -> Result<(BTreeMap<String, String>, String), String> {
    if let Some(exports) = &pkg.exports {
        let mut map = BTreeMap::new();
        let mut dot = None;
        collect_package_exports(exports, &mut map, &mut dot)?;
        let entry = dot.ok_or_else(|| {
            format!("github:{owner}/{repo} package.json exports has no `.` target")
        })?;
        return Ok((map, entry));
    }
    let main = pkg
        .main
        .as_deref()
        .ok_or_else(|| format!("github:{owner}/{repo} package.json has no exports and no main"))?;
    let target = if main.starts_with("./") {
        main.to_owned()
    } else if main.starts_with('/') || main.contains("..") {
        return Err(format!(
            "github:{owner}/{repo} main is not a relative module"
        ));
    } else {
        format!("./{main}")
    };
    ExportTarget::parse(&target).map_err(|err| err.to_string())?;
    let mut map = BTreeMap::new();
    map.insert(".".to_owned(), target.clone());
    Ok((map, target))
}

fn reject_export_wildcard(key: &str, target: Option<&str>) -> Result<(), String> {
    if key.contains('*') || target.is_some_and(|value| value.contains('*')) {
        return Err("package.json exports wildcards are not supported".to_owned());
    }
    Ok(())
}

/// Conditions honored when installing a GitHub package from `package.json`.
///
/// `"vael"` is the WinterTC runtime condition and wins whenever it appears in
/// the manifest (subject to JSON key order), then `"import"` and `"default"`.
/// `"node"`, `"bun"`, `"deno"`, `"types"`, and other keys are never selected
/// and are never mistaken for subpath exports.
const GITHUB_EXPORT_CONDITIONS: &[&str] = &["vael", "import", "default"];

/// Result of walking a `package.json` export target under
/// [`GITHUB_EXPORT_CONDITIONS`].
enum SelectedExport<'a> {
    Target(&'a str),
    /// An active condition resolved to `null`; it must not fall through.
    Blocked,
    /// No active condition matched.
    NoMatch,
}

fn select_export_target(field: &ExportsField) -> Result<SelectedExport<'_>, String> {
    match field {
        ExportsField::String(target) => Ok(SelectedExport::Target(target)),
        ExportsField::Null => Ok(SelectedExport::Blocked),
        ExportsField::Array(items) => {
            for item in items {
                match select_export_target(item)? {
                    // Match `exports.rs`: an invalid string target falls through
                    // to the next array item instead of failing the whole list.
                    SelectedExport::Target(target)
                        if target.starts_with("./") && !target.contains('*') =>
                    {
                        return Ok(SelectedExport::Target(target));
                    }
                    SelectedExport::Target(_)
                    | SelectedExport::Blocked
                    | SelectedExport::NoMatch => {}
                }
            }
            Ok(SelectedExport::NoMatch)
        }
        ExportsField::Object(entries) => {
            if entries.keys().any(|key| key.starts_with('.')) {
                return Err("package.json exports condition object mixes subpath keys".to_owned());
            }
            // Preserve exact JSON manifest key insertion order.
            for (condition, value) in entries {
                if !GITHUB_EXPORT_CONDITIONS.contains(&condition.as_str()) {
                    continue;
                }
                match select_export_target(value)? {
                    SelectedExport::Target(target) => return Ok(SelectedExport::Target(target)),
                    SelectedExport::Blocked => return Ok(SelectedExport::Blocked),
                    SelectedExport::NoMatch => {}
                }
            }
            Ok(SelectedExport::NoMatch)
        }
    }
}

/// Collects `package.json` `"exports"` into a subpath map plus the root entry.
///
/// The top-level shape is dispatched exactly once: either a subpath map (every
/// key starts with `.`) or a single implicit `"."` target (string, array, or
/// condition object). Subpath expansion never re-enters itself, so nested maps
/// such as `{".": {"./nested": "./a.js"}}` are rejected rather than flattening
/// their keys into the install map.
fn collect_package_exports(
    field: &ExportsField,
    map: &mut BTreeMap<String, String>,
    dot: &mut Option<String>,
) -> Result<(), String> {
    if let ExportsField::Object(entries) = field {
        let has_dot_keys = entries.keys().any(|sub| sub.starts_with('.'));
        let has_condition_keys = entries.keys().any(|sub| !sub.starts_with('.'));
        if has_dot_keys && has_condition_keys {
            return Err(
                "package.json exports cannot mix subpath keys and condition keys".to_owned(),
            );
        }
        if has_dot_keys {
            if entries.keys().any(|sub| sub.contains('*')) {
                return Err("package.json exports wildcards are not supported".to_owned());
            }
            for (sub, value) in entries {
                collect_subpath_export(sub, value, map, dot)?;
            }
            return Ok(());
        }
    }
    collect_subpath_export(".", field, map, dot)
}

/// Resolves one subpath entry with [`select_export_target`] only.
///
/// A blocked or unmatched root `"."` stays fatal, while blocked or unmatched
/// non-root subpaths (for example `"./internal": null`) are skipped so they do
/// not abort the install.
fn collect_subpath_export(
    key: &str,
    field: &ExportsField,
    map: &mut BTreeMap<String, String>,
    dot: &mut Option<String>,
) -> Result<(), String> {
    reject_export_wildcard(key, None)?;
    let is_root = key == ".";
    let target = match select_export_target(field)? {
        SelectedExport::Target(target) => target,
        SelectedExport::Blocked if is_root => {
            return Err("package.json export exclusion is not installable".to_owned());
        }
        SelectedExport::Blocked => return Ok(()),
        SelectedExport::NoMatch if is_root => {
            return Err(
                "package.json export has no `vael`, `import`, or `default` condition".to_owned(),
            );
        }
        SelectedExport::NoMatch => return Ok(()),
    };
    reject_export_wildcard(key, Some(target))?;
    if !target.starts_with("./") {
        return Err("package.json export target must start with `./`".to_owned());
    }
    if is_root {
        *dot = Some(target.to_owned());
    }
    map.insert(key.to_owned(), target.to_owned());
    Ok(())
}

fn npm_type_to_policy(package_type: PackageType) -> PackageType {
    package_type
}

#[derive(Clone, Debug, Default)]
struct Engines {
    vaeljs: Option<EngineValue>,
    vjs: Option<EngineValue>,
}

impl Engines {
    fn has_vael_key(&self) -> bool {
        self.vaeljs.is_some() || self.vjs.is_some()
    }
}

#[derive(Clone, Debug)]
enum EngineValue {
    String(String),
    Other,
}

fn read_engines(bytes: &[u8]) -> Result<Engines, String> {
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| "package.json is not valid JSON".to_owned())?;
    let Some(engines) = value.get("engines") else {
        return Ok(Engines::default());
    };
    let Some(object) = engines.as_object() else {
        return Err("package.json engines is not an object".to_owned());
    };
    Ok(Engines {
        vaeljs: object.get("vaeljs").map(engine_value),
        vjs: object.get("vjs").map(engine_value),
    })
}

fn engine_value(value: &serde_json::Value) -> EngineValue {
    match value.as_str() {
        Some(text) => EngineValue::String(text.to_owned()),
        None => EngineValue::Other,
    }
}

fn check_engines(
    owner: &str,
    repo: &str,
    engines: &Engines,
    cli: &NpmVersion,
) -> Result<(), String> {
    check_one(owner, repo, "vaeljs", engines.vaeljs.as_ref(), cli)?;
    check_one(owner, repo, "vjs", engines.vjs.as_ref(), cli)?;
    Ok(())
}

fn check_one(
    owner: &str,
    repo: &str,
    key: &str,
    value: Option<&EngineValue>,
    cli: &NpmVersion,
) -> Result<(), String> {
    let Some(value) = value else {
        return Ok(());
    };
    let EngineValue::String(range) = value else {
        return Err(format!(
            "github:{owner}/{repo} engines.{key} is not a string"
        ));
    };
    if range == "*" || range.is_empty() {
        return Ok(());
    }
    let Ok(constraint) = VersionConstraint::parse(range) else {
        return Err(format!(
            "github:{owner}/{repo} engines.{key} `{range}` is not a version range"
        ));
    };
    let VersionConstraint::Range(parsed) = constraint else {
        return Err(format!(
            "github:{owner}/{repo} engines.{key} `{range}` is not a version range"
        ));
    };
    if parsed.matches(cli) {
        return Ok(());
    }
    Err(format!(
        "github:{owner}/{repo} requires engines.{key} `{range}` but this CLI is {}",
        env!("CARGO_PKG_VERSION")
    ))
}

fn cli_version() -> Result<NpmVersion, String> {
    NpmVersion::parse(env!("CARGO_PKG_VERSION"))
        .map_err(|_| "the running CLI version is not valid SemVer".to_owned())
}

struct Reachable {
    files: BTreeSet<String>,
    npm: Vec<(String, String)>,
}

fn walk_reachable(
    files: &BTreeMap<String, Vec<u8>>,
    roots: &[String],
    limits: &NpmLimits,
) -> Result<Reachable, String> {
    let mut pending = roots.to_vec();
    let mut seen = BTreeSet::new();
    let mut npm = Vec::new();
    let mut npm_seen = BTreeSet::new();
    while let Some(path) = pending.pop() {
        if !seen.insert(path.clone()) {
            continue;
        }
        if seen.len() > limits.max_tarball_files {
            return Err(format!(
                "GitHub package graph exceeds the {}-file limit",
                limits.max_tarball_files
            ));
        }
        let bytes = files
            .get(&path)
            .ok_or_else(|| format!("export target `{path}` is not in the GitHub archive"))?;
        if bytes.len() > limits.max_file_bytes {
            return Err(format!("file `{path}` exceeds the file byte limit"));
        }
        let text = match std::str::from_utf8(bytes) {
            Ok(text) => text,
            Err(_) => continue,
        };
        for specifier in scan_static_specifiers(text)? {
            if specifier.starts_with("node:") {
                continue;
            }
            if specifier.starts_with("./") || specifier.starts_with("../") {
                let next = join_relative(&path, &specifier)?;
                if !files.contains_key(&next) {
                    return Err(format!(
                        "relative import `{specifier}` from `{path}` is not in the archive"
                    ));
                }
                pending.push(next);
                continue;
            }
            if let Some(rest) = specifier.strip_prefix("npm:") {
                let spec = NpmSpecifier::parse(&specifier).map_err(|err| err.to_string())?;
                let range = spec.constraint_str().ok_or_else(|| {
                    format!("npm:{rest} in a GitHub package must include a version")
                })?;
                let name = spec.name().to_string();
                if npm_seen.insert(format!("{name}@{range}")) {
                    npm.push((name, range.to_owned()));
                }
                continue;
            }
            return Err(format!(
                "GitHub package import `{specifier}` is not a relative file or an npm: dependency"
            ));
        }
    }
    Ok(Reachable { files: seen, npm })
}

/// Returns static `import` / `export ... from` string specifiers.
///
/// Dynamic `import()` is not followed. Comments and string contents are not
/// treated as statements. The scan is a single forward pass: the cursor never
/// moves backward, and the number of bytes visited cannot exceed the file
/// length or the archive file cap. Either overrun fails closed.
pub fn scan_static_specifiers(source: &str) -> Result<Vec<String>, String> {
    let bytes = source.as_bytes();
    let budget = NpmLimits::default().max_file_bytes;
    if bytes.len() > budget {
        return Err("static import scan exceeded the byte budget".to_owned());
    }
    let mut index = 0;
    let mut visited = 0usize;
    let mut found = Vec::new();
    while index < bytes.len() {
        let start = index;
        let next = match bytes[index] {
            b'/' if index + 1 < bytes.len() && bytes[index + 1] == b'/' => {
                skip_line_comment(bytes, index)
            }
            b'/' if index + 1 < bytes.len() && bytes[index + 1] == b'*' => {
                skip_block_comment(bytes, index)?
            }
            b'\'' | b'"' => skip_quoted(bytes, index)?,
            b'`' => skip_template(bytes, index)?,
            byte if is_ident_start(byte) && !prev_ident(bytes, index) => {
                let (word, after_word) = read_ident(bytes, index);
                if word == "import" || word == "export" {
                    let (specifier, after) = read_static_specifier(bytes, after_word, word)?;
                    if let Some(specifier) = specifier {
                        if found.len() >= NpmLimits::default().max_tarball_files {
                            return Err("too many static module specifiers".to_owned());
                        }
                        found.push(specifier);
                    }
                    // Always continue from the furthest byte this statement
                    // walk reached. Restarting at `after_word` would rescan the
                    // tail once per `import` / `export` keyword.
                    after
                } else {
                    after_word
                }
            }
            _ => index + 1,
        };
        advance_scan(&mut visited, start, next, bytes.len(), budget)?;
        index = next;
    }
    Ok(found)
}

/// Charges `next - start` against the scan budget. A backward cursor or a
/// visit count past the file length is a rescan and fails closed.
fn advance_scan(
    visited: &mut usize,
    start: usize,
    next: usize,
    file_len: usize,
    budget: usize,
) -> Result<(), String> {
    if next < start {
        return Err("static import scan exceeded the byte budget".to_owned());
    }
    *visited = visited.saturating_add(next - start);
    if *visited > file_len || *visited > budget {
        return Err("static import scan exceeded the byte budget".to_owned());
    }
    Ok(())
}

/// Walks one `import` / `export` statement and returns the specifier, if any,
/// plus the cursor to resume from. The returned cursor is never before `index`.
fn read_static_specifier(
    bytes: &[u8],
    mut index: usize,
    keyword: &str,
) -> Result<(Option<String>, usize), String> {
    let start = index;
    index = skip_trivia(bytes, index)?;
    if index < start {
        return Err("static import scan exceeded the byte budget".to_owned());
    }
    if keyword == "import" && index < bytes.len() && bytes[index] == b'(' {
        return Ok((None, index));
    }
    if keyword == "import" && matches!(bytes.get(index), Some(b'\'' | b'"')) {
        let (specifier, after) = read_string(bytes, index)?;
        return Ok((Some(specifier), after));
    }
    while index < bytes.len() {
        index = skip_trivia(bytes, index)?;
        if index >= bytes.len() || bytes[index] == b';' {
            break;
        }
        if is_ident_start(bytes[index]) && !prev_ident(bytes, index) {
            let (word, next) = read_ident(bytes, index);
            if word == "from" {
                index = skip_trivia(bytes, next)?;
                if matches!(bytes.get(index), Some(b'\'' | b'"')) {
                    let (specifier, after) = read_string(bytes, index)?;
                    return Ok((Some(specifier), after));
                }
                return Ok((None, index));
            }
            index = next;
            continue;
        }
        if bytes[index] == b'\'' || bytes[index] == b'"' || bytes[index] == b'`' {
            index = if bytes[index] == b'`' {
                skip_template(bytes, index)?
            } else {
                skip_quoted(bytes, index)?
            };
            continue;
        }
        index += 1;
    }
    Ok((None, index))
}

fn skip_trivia(bytes: &[u8], mut index: usize) -> Result<usize, String> {
    loop {
        if index >= bytes.len() {
            return Ok(index);
        }
        match bytes[index] {
            b' ' | b'\t' | b'\n' | b'\r' => index += 1,
            b'/' if index + 1 < bytes.len() && bytes[index + 1] == b'/' => {
                index = skip_line_comment(bytes, index);
            }
            b'/' if index + 1 < bytes.len() && bytes[index + 1] == b'*' => {
                index = skip_block_comment(bytes, index)?;
            }
            _ => return Ok(index),
        }
    }
}

fn skip_line_comment(bytes: &[u8], mut index: usize) -> usize {
    while index < bytes.len() && bytes[index] != b'\n' {
        index += 1;
    }
    index
}

fn skip_block_comment(bytes: &[u8], mut index: usize) -> Result<usize, String> {
    index += 2;
    while index + 1 < bytes.len() {
        if bytes[index] == b'*' && bytes[index + 1] == b'/' {
            return Ok(index + 2);
        }
        index += 1;
    }
    Err("unterminated block comment".to_owned())
}

fn skip_quoted(bytes: &[u8], index: usize) -> Result<usize, String> {
    let (_, after) = read_string(bytes, index)?;
    Ok(after)
}

fn read_string(bytes: &[u8], index: usize) -> Result<(String, usize), String> {
    let quote = bytes[index];
    let mut out = Vec::new();
    let mut cursor = index + 1;
    while cursor < bytes.len() {
        let byte = bytes[cursor];
        if byte == b'\\' {
            if cursor + 1 >= bytes.len() {
                return Err("unterminated string".to_owned());
            }
            out.push(bytes[cursor + 1]);
            cursor += 2;
            continue;
        }
        if byte == quote {
            let text = String::from_utf8(out)
                .map_err(|_| "module specifier is not valid UTF-8".to_owned())?;
            return Ok((text, cursor + 1));
        }
        if byte == b'\n' {
            return Err("unterminated string".to_owned());
        }
        out.push(byte);
        cursor += 1;
    }
    Err("unterminated string".to_owned())
}

fn skip_template(bytes: &[u8], mut index: usize) -> Result<usize, String> {
    index += 1;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            b'`' => return Ok(index + 1),
            _ => index += 1,
        }
    }
    Err("unterminated template".to_owned())
}

fn read_ident(bytes: &[u8], index: usize) -> (&str, usize) {
    let mut end = index + 1;
    while end < bytes.len() && is_ident_continue(bytes[end]) {
        end += 1;
    }
    (std::str::from_utf8(&bytes[index..end]).unwrap_or(""), end)
}

fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || byte == b'$'
}

fn is_ident_continue(byte: u8) -> bool {
    is_ident_start(byte) || byte.is_ascii_digit()
}

fn prev_ident(bytes: &[u8], index: usize) -> bool {
    index > 0 && is_ident_continue(bytes[index - 1])
}

fn join_relative(from_file: &str, specifier: &str) -> Result<String, String> {
    if specifier.contains('\\') || specifier.contains('\0') || specifier.contains(':') {
        return Err(format!(
            "relative import `{specifier}` is not a package path"
        ));
    }
    let parent = from_file.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");
    let mut stack: Vec<&str> = if parent.is_empty() {
        Vec::new()
    } else {
        parent.split('/').collect()
    };
    for segment in specifier.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            if stack.pop().is_none() {
                return Err(format!(
                    "relative import `{specifier}` escapes the GitHub package"
                ));
            }
            continue;
        }
        stack.push(segment);
    }
    if stack.is_empty() {
        return Err("relative import resolved to the package root".to_owned());
    }
    Ok(stack.join("/"))
}

fn strip_dot_slash(path: &str) -> String {
    path.strip_prefix("./").unwrap_or(path).to_owned()
}

fn import_key_ok(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 1024
        && !key.chars().any(|ch| ch.is_control() || ch.is_whitespace())
        && !key.contains('\\')
}

fn is_sha40(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

/// Builds `github-pkg://owner/repo/<sha>/<path>`.
pub fn github_pkg_url(owner: &str, repo: &str, sha: &str, path: &str) -> Result<String, String> {
    if !is_sha40(sha) || path.is_empty() || path.starts_with('/') || path.contains("..") {
        return Err("github-pkg URL is not a locked package path".to_owned());
    }
    let mut url = url::Url::parse(&format!("github-pkg://{owner}/"))
        .map_err(|_| "github-pkg URL is not a locked package path".to_owned())?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|_| "github-pkg URL is not a locked package path".to_owned())?;
        segments.pop_if_empty();
        segments.push(repo);
        segments.push(sha);
        for segment in path.split('/') {
            if segment.is_empty() || segment == "." || segment == ".." {
                return Err("github-pkg URL is not a locked package path".to_owned());
            }
            segments.push(segment);
        }
    }
    if url.query().is_some() || url.fragment().is_some() || !url.username().is_empty() {
        return Err("github-pkg URL is not a locked package path".to_owned());
    }
    Ok(url.to_string())
}

/// Parsed `github-pkg://owner/repo/<sha>/<path>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedGithubPkgUrl {
    /// Repository owner.
    pub owner: String,
    /// Repository name.
    pub repo: String,
    /// 40-character commit SHA.
    pub commit: String,
    /// Package-relative path.
    pub path: String,
}

/// Parses a loader-minted `github-pkg://` URL. User imports are rejected by the loader.
pub fn parse_github_pkg_url(raw: &str) -> Result<ParsedGithubPkgUrl, String> {
    let url = url::Url::parse(raw).map_err(|_| "github-pkg URL is malformed".to_owned())?;
    if url.scheme() != "github-pkg"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("github-pkg URL is malformed".to_owned());
    }
    let owner = url
        .host_str()
        .ok_or_else(|| "github-pkg URL is malformed".to_owned())?;
    let mut segments = url
        .path_segments()
        .ok_or_else(|| "github-pkg URL is malformed".to_owned())?
        .filter(|segment| !segment.is_empty());
    let repo = segments
        .next()
        .ok_or_else(|| "github-pkg URL is malformed".to_owned())?;
    let commit = segments
        .next()
        .ok_or_else(|| "github-pkg URL is malformed".to_owned())?;
    if !is_sha40(commit) {
        return Err("github-pkg URL commit is not a 40-character SHA".to_owned());
    }
    let path = segments.collect::<Vec<_>>().join("/");
    if path.is_empty()
        || path
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return Err("github-pkg URL path is not locked".to_owned());
    }
    Ok(ParsedGithubPkgUrl {
        owner: owner.to_owned(),
        repo: repo.to_owned(),
        commit: commit.to_owned(),
        path,
    })
}

/// Resolves a package-form specifier and optional import-key subpath to a `github-pkg://` URL.
pub fn resolve_locked_github_import(
    lockfile: &Lockfile,
    package: &GithubPackageSpecifier,
    subpath: Option<&str>,
) -> Result<String, String> {
    let locked = locked_package(lockfile, package)?;
    let export_key = match subpath {
        None => ".".to_owned(),
        Some(sub) => {
            if sub.is_empty() || sub.contains("..") || sub.starts_with('/') {
                return Err("GitHub package subpath is not exported".to_owned());
            }
            let key = format!("./{sub}");
            ExportKey::parse(&key)
                .map_err(|_| "GitHub package subpath is not exported".to_owned())?;
            key
        }
    };
    resolve_export(package, locked, &export_key)
}

fn resolve_export(
    package: &GithubPackageSpecifier,
    locked: &LockedGithubPackage,
    export_key: &str,
) -> Result<String, String> {
    let target = locked
        .exports
        .get(export_key)
        .ok_or_else(|| format!("GitHub package does not export `{export_key}`"))?;
    let path = strip_dot_slash(target);
    if !locked.files.contains_key(&path) {
        return Err(format!("locked GitHub file `{path}` is not pinned"));
    }
    github_pkg_url(package.owner(), package.repo(), &locked.commit, &path)
}

fn locked_package<'a>(
    lockfile: &'a Lockfile,
    package: &GithubPackageSpecifier,
) -> Result<&'a LockedGithubPackage, String> {
    let spec_key = package.lock_key();
    let pkg_key = lockfile.github.specifiers.get(&spec_key).ok_or_else(|| {
        format!(
            "github:{} is not in vael.lock; run vjs install or pass --allow-remote",
            package.canonical().trim_start_matches("github:")
        )
    })?;
    lockfile
        .github
        .packages
        .get(pkg_key)
        .ok_or_else(|| format!("github package `{pkg_key}` is not in vael.lock"))
}

/// An import issued from inside a locked `github-pkg://` module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GithubPkgImport {
    /// A relative path that stays inside the package. Value is a `github-pkg://` URL.
    Relative(String),
    /// A canonical `node:` specifier for the node-compat builtin path.
    Node(String),
    /// A pinned npm package key plus an optional export subpath.
    Npm {
        /// Top-level `packages` key, such as `left-pad@1.0.0`.
        package_key: String,
        /// Export subpath without a leading `./`, when the import named one.
        subpath: Option<String>,
    },
}

/// Classifies an import from a locked `github-pkg://` module.
///
/// `node:` is returned for the existing node-compat path. `npm:` is accepted
/// only when that package name is pinned in the referring package's
/// `dependencies.npm` and the import's version constraint matches the locked
/// npm package. `file:`, `https:`, `http:`, `github-pkg:`, `gh:`, `github:`,
/// and every other scheme are rejected.
pub fn classify_github_pkg_import(
    lockfile: &Lockfile,
    referrer: &str,
    specifier: &str,
) -> Result<GithubPkgImport, String> {
    if is_user_written_github_pkg(specifier) {
        return Err("a GitHub package import cannot leave the locked package".to_owned());
    }
    if let Some(node) = specifier.strip_prefix("node:") {
        if node.is_empty() || node.contains(':') {
            return Err("a GitHub package import cannot leave the locked package".to_owned());
        }
        return Ok(GithubPkgImport::Node(specifier.to_owned()));
    }
    if specifier.starts_with("npm:") && !specifier.starts_with("npm://") {
        return classify_pinned_npm(lockfile, referrer, specifier);
    }
    if specifier_leaves_github_package(specifier) {
        return Err("a GitHub package import cannot leave the locked package".to_owned());
    }
    let raw = resolve_github_pkg_relative(lockfile, referrer, specifier)?;
    Ok(GithubPkgImport::Relative(raw))
}

fn is_user_written_github_pkg(specifier: &str) -> bool {
    specifier
        .get(..11)
        .is_some_and(|head| head.eq_ignore_ascii_case("github-pkg:"))
}

fn specifier_leaves_github_package(specifier: &str) -> bool {
    specifier.contains(':')
        || specifier.starts_with('/')
        || specifier.starts_with("file:")
        || specifier.starts_with("https:")
        || specifier.starts_with("http:")
        || specifier.starts_with("github-pkg:")
        || specifier.starts_with("gh:")
        || specifier.starts_with("github:")
}

fn classify_pinned_npm(
    lockfile: &Lockfile,
    referrer: &str,
    specifier: &str,
) -> Result<GithubPkgImport, String> {
    let spec = NpmSpecifier::parse(specifier)
        .map_err(|_| "a GitHub package import cannot leave the locked package".to_owned())?;
    let parsed = parse_github_pkg_url(referrer)?;
    let pkg_key = format!("{}/{}@{}", parsed.owner, parsed.repo, parsed.commit);
    let locked = lockfile
        .github
        .packages
        .get(&pkg_key)
        .ok_or_else(|| format!("github package `{pkg_key}` is not in vael.lock"))?;
    let pinned = locked
        .dependencies
        .npm
        .get(spec.name().as_str())
        .ok_or_else(|| "a GitHub package import cannot leave the locked package".to_owned())?;
    let npm_pkg = lockfile
        .packages
        .get(pinned)
        .ok_or_else(|| format!("npm package `{pinned}` is not in vael.lock"))?;
    if let Some(token) = spec.constraint_str() {
        let constraint = VersionConstraint::parse(token)
            .map_err(|_| "a GitHub package import cannot leave the locked package".to_owned())?;
        let VersionConstraint::Range(range) = constraint else {
            return Err("a GitHub package import cannot leave the locked package".to_owned());
        };
        let version = NpmVersion::parse(&npm_pkg.version)
            .map_err(|_| "a GitHub package import cannot leave the locked package".to_owned())?;
        if !range.matches(&version) {
            return Err("a GitHub package import cannot leave the locked package".to_owned());
        }
    }
    Ok(GithubPkgImport::Npm {
        package_key: pinned.clone(),
        subpath: spec.subpath().map(str::to_owned),
    })
}

/// Resolves a package-form GitHub import from `vael.lock`, fetching when allowed.
///
/// A present pin is returned from the lockfile and is not refetched. A missing
/// pin is fetched only when `allow_fetch` is set and `client` is present, via
/// [`RemoteGithubClient::with_client`], [`GithubArchiveIngestor`], and the
/// engines gate. The fetched files are stored in `cas` and the lockfile is
/// persisted as version 2. Remote-off, offline, and frozen callers pass
/// `allow_fetch: false` and fail closed without a network call.
pub fn resolve_github_package_for_runtime(
    client: Option<&RemoteClient>,
    cas: &CasStore,
    lock_path: &std::path::Path,
    package: &GithubPackageSpecifier,
    subpath: Option<&str>,
    allow_fetch: bool,
) -> Result<String, String> {
    let mut lockfile = if lock_path.is_file() {
        Lockfile::read_from_path(lock_path).map_err(|err| err.to_string())?
    } else if allow_fetch && client.is_some() {
        let mut fresh = Lockfile::new();
        fresh.version = crate::lockfile::LOCKFILE_VERSION_V2;
        fresh
    } else {
        return Err(missing_github_pin(package));
    };
    if lockfile.github.specifiers.contains_key(&package.lock_key()) {
        return resolve_locked_github_import(&lockfile, package, subpath);
    }
    if !allow_fetch {
        return Err(missing_github_pin(package));
    }
    let Some(remote) = client else {
        return Err(missing_github_pin(package));
    };
    let github = RemoteGithubClient::with_client(remote);
    let fetched = github.fetch_package(package.owner(), package.repo(), package.requested_ref())?;
    let prepared = prepare_github_package(
        cas,
        package.owner(),
        package.repo(),
        &fetched,
        &NpmLimits::default(),
    )?;
    let pkg_key = format!(
        "{}/{}@{}",
        package.owner(),
        package.repo(),
        prepared.locked.commit
    );
    lockfile.version = crate::lockfile::LOCKFILE_VERSION_V2;
    lockfile
        .github
        .specifiers
        .insert(package.lock_key(), pkg_key.clone());
    lockfile.github.packages.insert(pkg_key, prepared.locked);
    lockfile
        .write_atomic(lock_path)
        .map_err(|err| err.to_string())?;
    resolve_locked_github_import(&lockfile, package, subpath)
}

fn missing_github_pin(package: &GithubPackageSpecifier) -> String {
    format!(
        "github:{} is not in vael.lock; run vjs install or pass --allow-remote",
        package.canonical().trim_start_matches("github:")
    )
}

/// Resolves a relative import inside one locked `github-pkg://` module.
///
/// Scheme imports are rejected here. Callers that may see `node:` or a pinned
/// `npm:` import use [`classify_github_pkg_import`] first.
pub fn resolve_github_pkg_relative(
    lockfile: &Lockfile,
    referrer: &str,
    specifier: &str,
) -> Result<String, String> {
    if specifier_leaves_github_package(specifier) {
        return Err("a GitHub package import cannot leave the locked package".to_owned());
    }
    let parsed = parse_github_pkg_url(referrer)?;
    let pkg_key = format!("{}/{}@{}", parsed.owner, parsed.repo, parsed.commit);
    let locked = lockfile
        .github
        .packages
        .get(&pkg_key)
        .ok_or_else(|| format!("github package `{pkg_key}` is not in vael.lock"))?;
    if locked.commit != parsed.commit {
        return Err("locked GitHub commit does not match the module URL".to_owned());
    }
    let next = join_relative(&parsed.path, specifier)?;
    if !locked.files.contains_key(&next) {
        return Err(format!("`{specifier}` is not pinned in the GitHub package"));
    }
    github_pkg_url(&parsed.owner, &parsed.repo, &parsed.commit, &next)
}

/// Reads one locked file from the CAS and verifies size plus SHA-256.
pub fn read_locked_github_file(
    cas: &CasStore,
    lockfile: &Lockfile,
    url: &str,
) -> Result<Vec<u8>, String> {
    let parsed = parse_github_pkg_url(url)?;
    let pkg_key = format!("{}/{}@{}", parsed.owner, parsed.repo, parsed.commit);
    let locked = lockfile
        .github
        .packages
        .get(&pkg_key)
        .ok_or_else(|| format!("github package `{pkg_key}` is not in vael.lock"))?;
    let file = locked
        .files
        .get(&parsed.path)
        .ok_or_else(|| format!("`{}` is not pinned in the GitHub package", parsed.path))?;
    let bytes = cas
        .read_verified(&file.sha256, file.size)
        .map_err(|_| format!("CAS verification failed for `{}`", parsed.path))?;
    let actual = sha256_hex(&bytes);
    if actual != file.sha256 || bytes.len() as u64 != file.size {
        return Err(format!("CAS verification failed for `{}`", parsed.path));
    }
    Ok(bytes)
}

/// Confirms a prepared archive hash matches the bytes. Used by redirect tests' sibling checks.
pub fn archive_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Returns true when `key` is an acceptable import-map key.
pub fn is_import_key(key: &str) -> bool {
    import_key_ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gzip_files(files: &[(&str, &str)]) -> Vec<u8> {
        use flate2::Compression;
        use flate2::write::GzEncoder;
        use std::io::Write;
        let mut tar = Vec::new();
        for (rel, body) in files {
            let name = format!("repo-sha/{rel}");
            let bytes = body.as_bytes();
            tar.extend_from_slice(&header(&name, bytes.len()));
            tar.extend_from_slice(bytes);
            let pad = (512 - (bytes.len() % 512)) % 512;
            tar.resize(tar.len() + pad, 0);
        }
        tar.resize(tar.len() + 1024, 0);
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(&tar).unwrap();
        gz.finish().unwrap()
    }

    fn header(name: &str, size: usize) -> [u8; 512] {
        let mut header = [0u8; 512];
        let name_bytes = name.as_bytes();
        header[..name_bytes.len().min(100)]
            .copy_from_slice(&name_bytes[..name_bytes.len().min(100)]);
        header[100..108].copy_from_slice(b"0000644\0");
        header[108..116].copy_from_slice(b"0000000\0");
        header[116..124].copy_from_slice(b"0000000\0");
        let size_str = format!("{size:011o}\0");
        header[124..136].copy_from_slice(size_str.as_bytes());
        header[136..148].copy_from_slice(b"00000000000\0");
        header[148..156].copy_from_slice(b"        ");
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        let sum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
        let csum = format!("{sum:06o}\0 ");
        header[148..156].copy_from_slice(csum.as_bytes());
        header
    }

    fn fetched(files: &[(&str, &str)]) -> FetchedGithubPackage {
        let compressed = gzip_files(files);
        FetchedGithubPackage {
            commit: "0123456789abcdef0123456789abcdef01234567".to_owned(),
            requested_ref: Some("v1".to_owned()),
            archive_sha256: sha256_hex(&compressed),
            compressed,
        }
    }

    fn prepare(files: &[(&str, &str)]) -> Result<PreparedGithubPackage, String> {
        let dir = tempfile::tempdir().unwrap();
        let cas = CasStore::new(dir.path());
        prepare_github_package(
            &cas,
            "acme",
            "widgets",
            &fetched(files),
            &NpmLimits::default(),
        )
    }

    #[test]
    fn vael_jsonc_with_exports_is_accepted() {
        let prepared = prepare(&[
            (
                "vael.jsonc",
                r#"{"name":"@acme/widgets","exports":"./mod.ts"}"#,
            ),
            ("mod.ts", "export const value = 1;\n"),
        ])
        .expect("native package");
        assert_eq!(prepared.import_name.as_deref(), Some("@acme/widgets"));
        assert_eq!(
            prepared.locked.exports.get(".").map(String::as_str),
            Some("./mod.ts")
        );
    }

    #[test]
    fn vael_jsonc_without_exports_is_rejected() {
        let err =
            prepare(&[("vael.jsonc", r#"{"name":"@acme/widgets","imports":{}}"#)]).unwrap_err();
        assert!(
            err.contains("has vael.jsonc but no exports; it is not an installable package"),
            "{err}"
        );
    }

    #[test]
    fn package_json_with_only_engines_node_is_rejected() {
        let err = prepare(&[(
            "package.json",
            r#"{"name":"widgets","type":"module","main":"./mod.js","engines":{"node":">=18"}}"#,
        )])
        .unwrap_err();
        assert!(err.contains("is not a VaelJS package"), "{err}");
        assert!(err.contains("engines.vaeljs"), "{err}");
    }

    #[test]
    fn engines_star_is_accepted() {
        prepare(&[
            (
                "package.json",
                r#"{"name":"widgets","type":"module","main":"./mod.js","engines":{"vaeljs":"*"}}"#,
            ),
            ("mod.js", "export const value = 1;\n"),
        ])
        .expect("star");
    }

    #[test]
    fn engines_vjs_prerelease_floor_is_accepted() {
        prepare(&[
            (
                "package.json",
                r#"{"name":"widgets","type":"module","main":"./mod.js","engines":{"vjs":">=0.0.0-alpha.11"}}"#,
            ),
            ("mod.js", "export const value = 1;\n"),
        ])
        .expect("vjs floor");
    }

    #[test]
    fn engines_vaeljs_one_is_rejected_against_prerelease_cli() {
        let err = prepare(&[
            (
                "package.json",
                r#"{"name":"widgets","type":"module","main":"./mod.js","engines":{"vaeljs":">=1.0.0"}}"#,
            ),
            ("mod.js", "export const value = 1;\n"),
        ])
        .unwrap_err();
        assert!(err.contains(">=1.0.0"), "{err}");
        assert!(err.contains(env!("CARGO_PKG_VERSION")), "{err}");
    }

    #[test]
    fn engines_ge_0_does_not_match_prerelease() {
        let err = prepare(&[
            (
                "package.json",
                r#"{"name":"widgets","type":"module","main":"./mod.js","engines":{"vaeljs":">=0.0.0"}}"#,
            ),
            ("mod.js", "export const value = 1;\n"),
        ])
        .unwrap_err();
        assert!(err.contains(">=0.0.0"), "{err}");
        assert!(err.contains(env!("CARGO_PKG_VERSION")), "{err}");
    }

    #[test]
    fn disagreeing_vaeljs_and_vjs_are_rejected() {
        let err = prepare(&[
            (
                "package.json",
                r#"{"name":"widgets","type":"module","main":"./mod.js","engines":{"vaeljs":"*","vjs":">=1.0.0"}}"#,
            ),
            ("mod.js", "export const value = 1;\n"),
        ])
        .unwrap_err();
        assert!(err.contains("engines.vjs"), "{err}");
    }

    #[test]
    fn vael_jsonc_plus_incompatible_engines_is_rejected() {
        let err = prepare(&[
            (
                "vael.jsonc",
                r#"{"name":"@acme/widgets","exports":"./mod.ts"}"#,
            ),
            (
                "package.json",
                r#"{"name":"widgets","engines":{"vaeljs":">=9.0.0"}}"#,
            ),
            ("mod.ts", "export const value = 1;\n"),
        ])
        .unwrap_err();
        assert!(err.contains(">=9.0.0"), "{err}");
    }

    #[test]
    fn cjs_main_is_rejected_even_with_star() {
        let err = prepare(&[
            (
                "package.json",
                r#"{"name":"widgets","main":"./mod.js","engines":{"vaeljs":"*"}}"#,
            ),
            ("mod.js", "module.exports = 1;\n"),
        ])
        .unwrap_err();
        assert!(err.contains("CommonJS") || err.contains("not ESM"), "{err}");
    }

    #[test]
    fn scanner_ignores_comments_and_dynamic_import() {
        let specs = scan_static_specifiers(
            r#"
            // import "nope.ts";
            import { a } from "./a.ts";
            export { b } from "./b.ts";
            const x = import("./dynamic.ts");
            const s = "import { z } from \"./string.ts\"";
            "#,
        )
        .unwrap();
        assert_eq!(specs, vec!["./a.ts".to_owned(), "./b.ts".to_owned()]);
    }

    #[test]
    fn repeated_import_keyword_scans_within_budget() {
        let unit = "import ";
        let mut payload = String::with_capacity(1024 * 1024);
        while payload.len() + unit.len() <= 1024 * 1024 {
            payload.push_str(unit);
        }
        while payload.len() < 1024 * 1024 {
            payload.push(' ');
        }
        assert_eq!(payload.len(), 1024 * 1024);
        let started = std::time::Instant::now();
        let found = scan_static_specifiers(&payload).expect("linear scan");
        let elapsed = started.elapsed();
        assert!(found.is_empty(), "{found:?}");
        assert!(
            elapsed.as_millis() < 50,
            "1 MiB import scan took {elapsed:?}"
        );
    }

    #[test]
    fn github_archive_rejects_native_binaries() {
        for name in ["addon.node", "libfoo.so"] {
            let err = GithubArchiveIngestor::new(NpmLimits::default())
                .extract(&gzip_files(&[
                    (
                        "vael.jsonc",
                        r#"{"name":"@acme/widgets","exports":"./mod.ts"}"#,
                    ),
                    ("mod.ts", "export const value = 1;\n"),
                    (name, "native"),
                ]))
                .expect_err(name);
            assert!(err.to_string().contains(name), "{name}: {err}");
        }
    }

    #[test]
    fn package_json_export_wildcards_are_rejected() {
        let err = prepare(&[
            (
                "package.json",
                r#"{"name":"widgets","type":"module","engines":{"vaeljs":"*"},"exports":{"./*":"./dist/*.js"}}"#,
            ),
            ("dist/mod.js", "export const value = 1;\n"),
        ])
        .unwrap_err();
        assert!(err.contains("wildcard"), "{err}");
    }

    #[test]
    fn package_json_vael_condition_wins_and_conditions_are_not_subpaths() {
        let prepared = prepare(&[
            (
                "package.json",
                r#"{"name":"widgets","type":"module","engines":{"vaeljs":"*"},"exports":{".":{"vael":{"types":"./types/vael.d.ts","default":"./esm/vael.js"},"bun":"./esm/bun.js","deno":"./esm/deno.js","node":"./esm/node.js","import":"./esm/import.js","default":"./esm/default.js"},"./sub":{"vael":"./esm/sub.js","node":"./esm/sub-node.js","default":"./esm/sub-default.js"}}}"#,
            ),
            ("esm/vael.js", "export const side = \"vael\";\n"),
            ("esm/sub.js", "export const side = \"sub-vael\";\n"),
        ])
        .expect("vael conditional exports are installable");
        assert_eq!(
            prepared.locked.exports.get(".").map(String::as_str),
            Some("./esm/vael.js")
        );
        assert_eq!(
            prepared.locked.exports.get("./sub").map(String::as_str),
            Some("./esm/sub.js")
        );
        for condition in ["vael", "bun", "deno", "node", "types", "import", "default"] {
            assert!(
                !prepared.locked.exports.contains_key(condition),
                "condition key `{condition}` must not become a subpath export"
            );
        }
        assert_eq!(prepared.locked.exports.len(), 2);
    }

    #[test]
    fn package_json_vael_condition_wins_after_earlier_node_key() {
        let prepared = prepare(&[
            (
                "package.json",
                r#"{"name":"widgets","type":"module","engines":{"vaeljs":"*"},"exports":{".":{"node":"./esm/node.js","vael":"./esm/vael.js","default":"./esm/default.js"}}}"#,
            ),
            ("esm/vael.js", "export const side = \"vael\";\n"),
        ])
        .expect("vael is always an install condition");
        assert_eq!(
            prepared.locked.exports.get(".").map(String::as_str),
            Some("./esm/vael.js"),
            "GitHub installs ignore `node`, so `vael` still wins"
        );
    }

    #[test]
    fn package_json_vael_null_fails_closed() {
        let err = prepare(&[
            (
                "package.json",
                r#"{"name":"widgets","type":"module","engines":{"vaeljs":"*"},"exports":{".":{"vael":null,"import":"./esm/vael.js","default":"./esm/default.js"}}}"#,
            ),
            ("esm/vael.js", "export const side = \"vael\";\n"),
            ("esm/default.js", "export const side = \"default\";\n"),
        ])
        .unwrap_err();
        assert!(err.contains("exclusion is not installable"), "{err}");
    }

    #[test]
    fn package_json_vael_subpath_alongside_conditional_dot_is_accepted() {
        let prepared = prepare(&[
            (
                "package.json",
                r#"{"name":"widgets","type":"module","engines":{"vaeljs":"*"},"exports":{".":{"vael":"./esm/vael.js","node":"./esm/node.js","default":"./esm/default.js"},"./vael":"./esm/vael.js"}}"#,
            ),
            ("esm/vael.js", "export const side = \"vael\";\n"),
        ])
        .expect("subpath map with a conditional root");
        assert_eq!(
            prepared.locked.exports.get(".").map(String::as_str),
            Some("./esm/vael.js")
        );
        assert_eq!(
            prepared.locked.exports.get("./vael").map(String::as_str),
            Some("./esm/vael.js")
        );
        assert_eq!(prepared.locked.exports.len(), 2);
    }

    #[test]
    fn package_json_nested_subpath_map_is_rejected() {
        for exports in [
            r#"{".":{"./nested":"./a.js"}}"#,
            r#"{"./sub":{".":"./evil.js"}}"#,
        ] {
            let manifest = format!(
                r#"{{"name":"widgets","type":"module","engines":{{"vaeljs":"*"}},"exports":{exports}}}"#
            );
            let err = prepare(&[
                ("package.json", &manifest),
                ("a.js", "export const value = 1;\n"),
                ("evil.js", "export const value = 1;\n"),
                ("esm/vael.js", "export const value = 1;\n"),
            ])
            .unwrap_err();
            assert!(
                err.contains("mixes subpath keys"),
                "nested subpath map `{exports}` must be rejected, got {err}"
            );
        }
    }

    #[test]
    fn package_json_blocked_or_unmatched_non_root_subpaths_are_skipped() {
        let prepared = prepare(&[
            (
                "package.json",
                r#"{"name":"widgets","type":"module","engines":{"vaeljs":"*"},"exports":{".":{"vael":"./esm/vael.js"},"./internal":null,"./cjs":{"require":"./cjs.cjs"}}}"#,
            ),
            ("esm/vael.js", "export const side = \"vael\";\n"),
        ])
        .expect("blocked non-root subpaths do not abort the install");
        assert_eq!(
            prepared.locked.exports.get(".").map(String::as_str),
            Some("./esm/vael.js")
        );
        assert!(!prepared.locked.exports.contains_key("./internal"));
        assert!(!prepared.locked.exports.contains_key("./cjs"));
        assert_eq!(prepared.locked.exports.len(), 1);
    }

    #[test]
    fn package_json_root_vael_null_stays_fatal_with_other_subpaths() {
        let err = prepare(&[
            (
                "package.json",
                r#"{"name":"widgets","type":"module","engines":{"vaeljs":"*"},"exports":{".":{"vael":null,"import":"./esm/import.js"},"./ok":"./esm/ok.js"}}"#,
            ),
            ("esm/import.js", "export const value = 1;\n"),
            ("esm/ok.js", "export const value = 1;\n"),
        ])
        .unwrap_err();
        assert!(err.contains("exclusion is not installable"), "{err}");
    }

    #[test]
    fn package_json_array_fallback_skips_non_dot_slash_targets() {
        let prepared = prepare(&[
            (
                "package.json",
                r#"{"name":"widgets","type":"module","engines":{"vaeljs":"*"},"exports":{".":["../escape.js","./esm/good.js"]}}"#,
            ),
            ("esm/good.js", "export const side = \"good\";\n"),
        ])
        .expect("invalid array entry falls through to the next target");
        assert_eq!(
            prepared.locked.exports.get(".").map(String::as_str),
            Some("./esm/good.js")
        );
    }

    #[test]
    fn package_json_without_vael_falls_back_to_import_then_default() {
        let prepared = prepare(&[
            (
                "package.json",
                r#"{"name":"widgets","type":"module","engines":{"vaeljs":"*"},"exports":{".":{"bun":"./esm/bun.js","deno":"./esm/deno.js","import":"./esm/import.js","default":"./esm/default.js"}}}"#,
            ),
            ("esm/import.js", "export const side = \"import\";\n"),
            ("esm/default.js", "export const side = \"default\";\n"),
        ])
        .expect("import fallback");
        assert_eq!(
            prepared.locked.exports.get(".").map(String::as_str),
            Some("./esm/import.js")
        );

        let prepared = prepare(&[
            (
                "package.json",
                r#"{"name":"widgets","type":"module","engines":{"vaeljs":"*"},"exports":{".":{"bun":"./esm/bun.js","default":"./esm/default.js"}}}"#,
            ),
            ("esm/default.js", "export const side = \"default\";\n"),
        ])
        .expect("default fallback");
        assert_eq!(
            prepared.locked.exports.get(".").map(String::as_str),
            Some("./esm/default.js")
        );
    }

    #[test]
    fn missing_pin_fetches_when_allowed_and_stays_closed_otherwise() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use vaeljs_remote::{RemoteOptions, RemoteRequest, RemoteResponse, RemoteTransport};

        const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

        struct Script {
            archive: Vec<u8>,
            calls: AtomicUsize,
        }

        impl RemoteTransport for Script {
            fn get(&self, request: &RemoteRequest<'_>) -> Result<RemoteResponse, String> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                let url = request.url.as_str();
                let (status, location, body) = if url.contains("/commits/v1") {
                    (200, None, format!(r#"{{"sha":"{SHA}"}}"#).into_bytes())
                } else if url.contains("/tarball/") && url.contains("api.github.com") {
                    (
                        302,
                        Some(format!(
                            "https://codeload.github.com/acme/widgets/{SHA}/legacy.tar.gz"
                        )),
                        Vec::new(),
                    )
                } else if url.starts_with("https://codeload.github.com/") && url.contains(SHA) {
                    (200, None, self.archive.clone())
                } else {
                    return Err(format!("unexpected {url}"));
                };
                Ok(RemoteResponse {
                    status,
                    location,
                    declared_length: None,
                    etag: None,
                    last_modified: None,
                    cache_control: None,
                    date: None,
                    age: None,
                    content_type: None,
                    body: Box::new(std::io::Cursor::new(body)),
                })
            }
        }

        let archive = gzip_files(&[
            (
                "vael.jsonc",
                r#"{"name":"@acme/widgets","exports":"./mod.ts"}"#,
            ),
            ("mod.ts", "export const value = 1;\n"),
        ]);
        let script = Arc::new(Script {
            archive,
            calls: AtomicUsize::new(0),
        });
        let remote =
            RemoteClient::with_transport(RemoteOptions::new().without_cache(), script.clone());
        let package = GithubPackageSpecifier::parse("github:acme/widgets@v1").unwrap();
        let root = tempfile::tempdir().unwrap();
        let cache = root.path().join("cache");
        let lock_path = root.path().join("vael.lock");
        let cas = CasStore::new(&cache);

        let closed = resolve_github_package_for_runtime(
            Some(&remote),
            &cas,
            &lock_path,
            &package,
            None,
            false,
        )
        .unwrap_err();
        assert!(closed.contains("not in vael.lock"), "{closed}");
        assert_eq!(script.calls.load(Ordering::SeqCst), 0);
        assert!(!lock_path.exists());

        let url = resolve_github_package_for_runtime(
            Some(&remote),
            &cas,
            &lock_path,
            &package,
            None,
            true,
        )
        .expect("fetch missing pin");
        assert!(url.contains(SHA), "{url}");
        assert!(script.calls.load(Ordering::SeqCst) > 0);
        let lock = Lockfile::read_from_path(&lock_path).unwrap();
        assert_eq!(lock.version, crate::lockfile::LOCKFILE_VERSION_V2);
        assert!(
            lock.github
                .packages
                .contains_key(&format!("acme/widgets@{SHA}"))
        );
        let calls_after = script.calls.load(Ordering::SeqCst);
        let again = resolve_github_package_for_runtime(
            Some(&remote),
            &cas,
            &lock_path,
            &package,
            None,
            true,
        )
        .unwrap();
        assert_eq!(again, url);
        assert_eq!(script.calls.load(Ordering::SeqCst), calls_after);
    }
}
