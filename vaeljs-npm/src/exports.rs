//! Package `"exports"`, `"imports"` (`#...`), self-reference, restricted
//! `"main"` fallback, and nearest-`package.json` ESM classification.
//!
//! `--no-npm-cjs` conditions stay `["vael", "import", "default"]` and ignore
//! `"node"`. Confined CJS treats `"node"` as an active condition. Priority is
//! JSON key insertion order from `package.json`, not the order of the condition
//! array. The WinterTC runtime condition `"vael"` is honored in every mode
//! (`EsmOnly`, `EsmWithCjs`, `CjsRequire`, `CjsRequireEsm`).

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use indexmap::IndexMap;
use vaeljs_module_policy::{ModuleFormat, NpmLoadKind, PackageType, package_module_format};

use crate::cas::{CasError, CasStore, read_bounded_regular_file};
use crate::package_json::{
    CasPackageJsonError, ExportsField, MAX_PACKAGE_JSON_BYTES, PackageJson, PackageJsonError,
    read_package_json_from_cas,
};
use crate::specifier::{
    PackageName, SpecifierError, collapse_consecutive_slashes, split_bare_package_specifier,
    strip_dot_slash_prefix, validate_subpath,
};

#[path = "cjs_mode.rs"]
mod cjs_mode;
use crate::tarball::{PackageTree, TreeFileEntry};
pub(crate) use cjs_mode::RootExportOutcome;

/// Default cumulative byte budget for non-cached `package.json` metadata reads
/// during one CJS re-export discovery pass (4 MiB).
pub const MAX_CJS_DISCOVERY_METADATA_BYTES: usize = 4 * 1024 * 1024;

/// Cumulative byte budget for non-cached `package.json` metadata reads
/// during CJS re-export discovery.
///
/// Repeated probes that hit the resolved graph's verified metadata cache do not
/// re-open CAS blobs and do not debit this budget.
#[derive(Debug)]
pub struct CjsDiscoveryBudget {
    max_bytes: usize,
    used_bytes: AtomicUsize,
}

impl Default for CjsDiscoveryBudget {
    fn default() -> Self {
        Self::new(MAX_CJS_DISCOVERY_METADATA_BYTES)
    }
}

impl CjsDiscoveryBudget {
    /// Creates a discovery metadata byte budget capped at `max_bytes`.
    #[must_use]
    pub fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            used_bytes: AtomicUsize::new(0),
        }
    }

    /// Returns the configured byte limit.
    #[must_use]
    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    /// Returns the number of non-cached metadata bytes debited so far.
    #[must_use]
    pub fn used_bytes(&self) -> usize {
        self.used_bytes.load(Ordering::Relaxed)
    }

    /// Returns the remaining unspent metadata byte budget.
    #[must_use]
    pub fn remaining_bytes(&self) -> usize {
        self.max_bytes.saturating_sub(self.used_bytes())
    }

    pub(crate) fn try_debit(&self, bytes: u64) -> bool {
        let Ok(add) = usize::try_from(bytes) else {
            return false;
        };
        let mut cur = self.used_bytes.load(Ordering::Relaxed);
        loop {
            let Some(next) = cur.checked_add(add) else {
                return false;
            };
            if next > self.max_bytes {
                return false;
            }
            match self.used_bytes.compare_exchange_weak(
                cur,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return true,
                Err(observed) => cur = observed,
            }
        }
    }
}

const MAX_PACKAGE_META_CACHE_ENTRIES: usize = 4_096;

type PackageMetaCacheMap = HashMap<(String, u64), Arc<PackageJson>>;

#[derive(Clone)]
pub(crate) struct PackageMetaCache {
    entries: Arc<Mutex<PackageMetaCacheMap>>,
    entry_limit: usize,
}

impl Default for PackageMetaCache {
    fn default() -> Self {
        Self::with_entry_limit(MAX_PACKAGE_META_CACHE_ENTRIES)
    }
}

impl PackageMetaCache {
    pub(crate) fn with_entry_limit(entry_limit: usize) -> Self {
        Self {
            entries: Arc::default(),
            entry_limit,
        }
    }
}

impl std::fmt::Debug for PackageMetaCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PackageMetaCache").finish_non_exhaustive()
    }
}

pub(crate) fn load_package_json_cached(
    cas: &CasStore,
    pkg_name: &str,
    rel_path: &str,
    entry: &TreeFileEntry,
    cache: Option<&PackageMetaCache>,
    budget: Option<&CjsDiscoveryBudget>,
) -> Result<Arc<PackageJson>, ExportsError> {
    // Reject oversized manifests BEFORE touching CAS, cache, or budget.
    if entry.size > MAX_PACKAGE_JSON_BYTES as u64 {
        return Err(ExportsError::InvalidConfig {
            package: pkg_name.to_owned(),
            reason: format!(
                "invalid `{rel_path}`: {}",
                PackageJsonError::TooLarge {
                    size: usize::try_from(entry.size).unwrap_or(usize::MAX),
                }
            ),
        });
    }
    let key = (entry.sha256.clone(), entry.size);
    if let Some(cache) = cache
        && let Ok(guard) = cache.entries.lock()
        && let Some(parsed) = guard.get(&key)
    {
        return Ok(Arc::clone(parsed));
    }
    if let Some(budget) = budget
        && !budget.try_debit(entry.size)
    {
        return Err(ExportsError::InvalidConfig {
            package: pkg_name.to_owned(),
            reason: format!(
                "CJS discovery metadata budget ({}-byte limit) exceeded reading `{rel_path}`",
                budget.max_bytes()
            ),
        });
    }
    let parsed =
        read_package_json_from_cas(cas, &entry.sha256, entry.size).map_err(|err| match err {
            CasPackageJsonError::Cas(cas_err) => ExportsError::Cas(cas_err),
            CasPackageJsonError::PackageJson(pkg_err) => ExportsError::InvalidConfig {
                package: pkg_name.to_owned(),
                reason: format!("invalid `{rel_path}`: {pkg_err}"),
            },
        })?;
    let arc = Arc::new(parsed);
    if let Some(cache) = cache
        && let Ok(mut guard) = cache.entries.lock()
        && guard.len() < cache.entry_limit
    {
        guard.insert(key, Arc::clone(&arc));
    }
    Ok(arc)
}

/// Export/import conditions for [`ResolveMode::EsmOnly`] (`--no-npm-cjs`).
///
/// The WinterTC runtime condition `"vael"` is a first-class member, followed by
/// the bundler-safe `"import"` and `"default"`. Does not include `"node"`.
/// Confined CJS import uses [`NODE_IMPORT_CONDITIONS`] instead, and retries
/// [`REQUIRE_CONDITIONS`] only when that set misses. [`ResolveMode::CjsRequire`]
/// never consults `"import"`.
pub const ACTIVE_CONDITIONS: &[&str] = &["vael", "import", "default"];

/// Node's import condition set plus `"vael"`, used by
/// [`ResolveMode::EsmWithCjs`].
///
/// This slice is an active-condition membership set, not a priority order.
/// Manifest JSON key order decides which matching key wins, matching Node.js
/// `PACKAGE_TARGET_RESOLVE` (the first key that is `"default"` or in this set).
/// Array order does not. `"require"` is not a member, so `"import"` still beats
/// `"require"`, and a nested `"node": { "import", "require" }` object resolves
/// `"import"`. A package such as rxjs (`"node"` then `"default"`, no
/// `"import"`) selects the Node entry only because `"node"` is the first key
/// that is in this set. [`ResolveMode::EsmOnly`] does not use this set.
pub const NODE_IMPORT_CONDITIONS: &[&str] = &["vael", "node", "import", "default"];

/// Conditions used by [`ResolveMode::CjsRequire`], and as the miss-only
/// fallback of [`ResolveMode::EsmWithCjs`]. Never includes `"import"`.
///
/// `"vael"` stays active so a package that ships a native CJS entry can target
/// it without `"node"`. `"node"` matches Node's `require()` condition set, so a
/// `"node"` key that appears before `"default"` wins, and a nested
/// `"node"."require"` target is visible on the fallback pass.
pub const REQUIRE_CONDITIONS: &[&str] = &["vael", "node", "require", "default"];

/// Which condition set and extension probe a package-file resolution uses.
///
/// [`ResolveMode::EsmOnly`] is the historical ESM path (`--no-npm-cjs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolveMode {
    /// ESM `import` / `export ... from` with CJS disabled.
    ///
    /// Conditions are [`ACTIVE_CONDITIONS`]. Files are classified with
    /// [`package_module_format`]. No extension probe.
    EsmOnly,
    /// ESM `import` / `export ... from` with confined CJS enabled.
    ///
    /// Tries [`NODE_IMPORT_CONDITIONS`] first. Only if that misses (no condition
    /// matched — an explicit `null` does not fall through) retries
    /// [`REQUIRE_CONDITIONS`]. When `"exports"` is absent, `"main"` wins over
    /// the bundler `"module"` field. Legacy paths are extension-probed inside
    /// the package tree. Relative `import "./foo"` stays exact. The result may
    /// be [`NpmLoadKind::Esm`], [`NpmLoadKind::CommonJs`], [`NpmLoadKind::Json`],
    /// or [`NpmLoadKind::Asset`].
    EsmWithCjs,
    /// CJS `require()`.
    ///
    /// Conditions are [`REQUIRE_CONDITIONS`] only. Relative, subpath, and
    /// legacy `main` targets are extension-probed inside the package tree.
    /// An ESM target fails with [`ExportsError::RequireEsm`].
    CjsRequire,
    /// Require conditions and probing, returning ESM candidate files to the host.
    ///
    /// Same conditions and probing as [`ResolveMode::CjsRequire`], but an ESM
    /// target is returned as [`NpmLoadKind::Esm`] instead of
    /// [`ExportsError::RequireEsm`]. This classifies a single file; it does not
    /// certify that the module's transitive graph can be evaluated
    /// synchronously. The runtime host must pre-scan the static ESM graph,
    /// reject transitive top-level await (`ERR_REQUIRE_ASYNC_MODULE`), and
    /// enforce the confined file cap before it evaluates anything. Treat the
    /// result as a candidate, not a safe synchronous graph.
    CjsRequireEsm,
}

/// A package file resolved for either the ESM or confined-CJS loader.
///
/// `sha256` and `size` come from the in-memory [`crate::tarball::PackageTree`].
/// The graph layer turns `rel_path` into an `npm://` URL. `is_cjs_extension`
/// is true only for `.cjs`, so Phase 2B applies `looks_like_esm_syntax` only
/// when `load_kind` is [`NpmLoadKind::CommonJs`] and this flag is false (a
/// `.js` file). Never run that check on `.cjs`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedNpmTarget {
    /// Normalized package-relative path (no leading `./` or `/`).
    pub rel_path: String,
    /// How the loader should treat the file.
    pub load_kind: NpmLoadKind,
    /// Nearest `package.json` `"type"` governing this file.
    pub package_type: PackageType,
    /// True when the extension is `.cjs` (case-insensitive).
    pub is_cjs_extension: bool,
    /// CAS SHA-256 of the file bytes.
    pub sha256: String,
    /// Exact byte length recorded in the package tree.
    pub size: u64,
}

impl ResolvedNpmTarget {
    /// Whether Phase 2B may promote this CommonJS `.js` file to ESM after
    /// `looks_like_esm_syntax`. Never true for `.cjs`.
    #[must_use]
    pub fn allows_esm_syntax_promotion(&self) -> bool {
        matches!(self.load_kind, NpmLoadKind::CommonJs) && !self.is_cjs_extension
    }
}

/// Failure returned when resolving `exports`, `#imports`, `main`, or module format.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ExportsError {
    /// The requested subpath is not exported by the package's `"exports"` map.
    #[error("package `{package}` does not export subpath `{subpath}`")]
    PackagePathNotExported { package: String, subpath: String },

    /// The `#...` import specifier is not defined in `"imports"`.
    #[error("package `{package}` does not define import `{specifier}`")]
    PackageImportNotDefined { package: String, specifier: String },

    /// The `"exports"` or `"imports"` object has an invalid shape (such as mixed `.` and condition keys).
    #[error("invalid exports/imports configuration in `{package}`: {reason}")]
    InvalidConfig { package: String, reason: String },

    /// A resolved target string violated safety or normalization rules.
    #[error("invalid target `{target}` in `{package}`: {reason}")]
    InvalidTarget {
        package: String,
        target: String,
        reason: String,
    },

    /// The resolved target file does not exist in the package `.tree`.
    #[error("missing target file `{target}` in package `{package}`")]
    MissingTargetFile { package: String, target: String },

    /// The target resolved to an excluded native binary (`.node`, `.dll`, `.so`, `.dylib`).
    #[error("native binary `{target}` in package `{package}` is not supported")]
    ExcludedNativeBinary { package: String, target: String },

    /// The target file failed `vaeljs_module_policy::package_module_format` (e.g. CJS `.js` or `.cjs`).
    #[error("unsupported module `{path}` in package `{package}`: {reason}")]
    UnsupportedModuleFormat {
        package: String,
        path: String,
        reason: String,
    },

    /// Underlying CAS error when reading a nested `package.json`.
    #[error("CAS error while classifying package: {0}")]
    Cas(#[from] CasError),

    /// Invalid nested `package.json` encountered during nearest-type lookup.
    #[error("invalid nested package.json: {0}")]
    PackageJson(#[from] PackageJsonError),

    /// Strict [`ResolveMode::CjsRequire`] found an ECMAScript file.
    /// Hosts that support `require(esm)` use [`ResolveMode::CjsRequireEsm`]
    /// instead, retaining the resolved package instance URL on success.
    /// The message always contains `ERR_REQUIRE_ESM`.
    #[error("cannot require() ECMAScript module `{path}` in package `{package}`: ERR_REQUIRE_ESM")]
    RequireEsm {
        /// Package that contained the ESM file.
        package: String,
        /// Package-relative path that was ESM.
        path: String,
    },
}

/// Resolved internal file inside a package `.tree`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedPackageFile {
    /// Normalized package-relative path (no leading `./` or `/`).
    pub rel_path: String,
    /// Classified module format (`JavaScript` or `TypeScript`).
    pub format: ModuleFormat,
    /// Nearest `package.json` `"type"` governing this file.
    pub package_type: PackageType,
}

/// Resolution result for a `#...` package import.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackageImportTarget {
    /// Resolved to an internal file inside the same package.
    InternalFile(ResolvedPackageFile),
    /// Resolved to a declared external dependency (`pkg` or `pkg/sub`).
    ExternalPackage {
        /// External package name.
        name: PackageName,
        /// Optional exported subpath.
        subpath: Option<String>,
    },
}

/// Engine-neutral resolver for npm `exports`, `#imports`, `main`, and nearest
/// `package.json` ESM classification.
pub struct ExportsResolver;

impl ExportsResolver {
    /// Resolves a package entrypoint (`subpath = None`) or subpath (`subpath = Some("sub")`)
    /// against `pkg_json` and `tree`, verifying file existence and strict ESM classification.
    pub fn resolve_package_entry(
        tree: &PackageTree,
        cas: &CasStore,
        pkg_json: &PackageJson,
        pkg_name: &str,
        subpath: Option<&str>,
    ) -> Result<ResolvedPackageFile, ExportsError> {
        Self::resolve_package_entry_cached(tree, cas, pkg_json, pkg_name, subpath, None)
    }

    pub(crate) fn resolve_package_entry_cached(
        tree: &PackageTree,
        cas: &CasStore,
        pkg_json: &PackageJson,
        pkg_name: &str,
        subpath: Option<&str>,
        cache: Option<&PackageMetaCache>,
    ) -> Result<ResolvedPackageFile, ExportsError> {
        let rel_path = match &pkg_json.exports {
            Some(exports) => resolve_exports_field(exports, pkg_name, subpath)?,
            None => resolve_legacy_fallback(tree, pkg_json, pkg_name, subpath)?,
        };
        classify_tree_file_cached(tree, cas, pkg_name, &rel_path, cache)
    }

    /// Resolves an `"exports"` field to a normalized package-relative target
    /// path without inspecting a `.tree` archive (useful for project `package.json`
    /// self-references).
    pub fn resolve_exports_target(
        exports: &ExportsField,
        pkg_name: &str,
        subpath: Option<&str>,
    ) -> Result<String, ExportsError> {
        resolve_exports_field(exports, pkg_name, subpath)
    }

    /// Resolves a `#...` import specifier against a package's `pkg_json.imports`
    /// and verified `.tree`, classifying internal files via
    /// [`vaeljs_module_policy::package_module_format`].
    ///
    /// External targets (`"dep"` or `"dep/sub"`) are only allowed if `dep` is
    /// declared in `dependencies`, `optionalDependencies`, or `peerDependencies`.
    pub fn resolve_package_import(
        tree: &PackageTree,
        cas: &CasStore,
        pkg_json: &PackageJson,
        pkg_name: &str,
        specifier: &str,
    ) -> Result<PackageImportTarget, ExportsError> {
        Self::resolve_package_import_cached(tree, cas, pkg_json, pkg_name, specifier, None)
    }

    pub(crate) fn resolve_package_import_cached(
        tree: &PackageTree,
        cas: &CasStore,
        pkg_json: &PackageJson,
        pkg_name: &str,
        specifier: &str,
        cache: Option<&PackageMetaCache>,
    ) -> Result<PackageImportTarget, ExportsError> {
        resolve_import_impl(
            Some((tree, cas, cache)),
            None,
            pkg_json,
            pkg_name,
            specifier,
            false,
        )
    }

    /// Resolves a `#...` import specifier against a project `package.json`,
    /// classifying local `./...` targets via
    /// [`vaeljs_module_policy::package_module_format`].
    ///
    /// External targets (`"dep"` or `"dep/sub"`) must be declared in the
    /// project `package.json`'s `dependencies`, `devDependencies`, or
    /// `optionalDependencies`.
    pub fn resolve_project_import(
        pkg_json: &PackageJson,
        project_root: &Path,
        pkg_name: &str,
        specifier: &str,
    ) -> Result<PackageImportTarget, ExportsError> {
        resolve_import_impl(
            None,
            Some(project_root),
            pkg_json,
            pkg_name,
            specifier,
            true,
        )
    }

    /// Determines the nearest `package.json` `"type"` for `rel_path` inside `tree`
    /// by walking ancestor directories up to the package root.
    pub fn nearest_package_type(
        tree: &PackageTree,
        cas: &CasStore,
        pkg_name: &str,
        rel_path: &str,
    ) -> Result<PackageType, ExportsError> {
        Self::nearest_package_type_cached(tree, cas, pkg_name, rel_path, None, None)
    }

    pub(crate) fn nearest_package_type_cached(
        tree: &PackageTree,
        cas: &CasStore,
        pkg_name: &str,
        rel_path: &str,
        cache: Option<&PackageMetaCache>,
        budget: Option<&CjsDiscoveryBudget>,
    ) -> Result<PackageType, ExportsError> {
        let mut dir = match rel_path.rsplit_once('/') {
            Some((parent, _)) => parent,
            None => "",
        };

        loop {
            let candidate = if dir.is_empty() {
                "package.json".to_owned()
            } else {
                format!("{dir}/package.json")
            };
            if let Some(entry) = tree.get_file(&candidate) {
                let parsed =
                    load_package_json_cached(cas, pkg_name, &candidate, entry, cache, budget)?;
                return Ok(parsed.package_type);
            }
            if dir.is_empty() {
                break;
            }
            dir = match dir.rsplit_once('/') {
                Some((parent, _)) => parent,
                None => "",
            };
        }

        Ok(PackageType::Unspecified)
    }

    /// Validates that `rel_path` exists in `tree`, is not an excluded native
    /// binary, and passes [`vaeljs_module_policy::package_module_format`].
    pub fn classify_file(
        tree: &PackageTree,
        cas: &CasStore,
        pkg_name: &str,
        rel_path: &str,
    ) -> Result<ResolvedPackageFile, ExportsError> {
        Self::classify_file_cached(tree, cas, pkg_name, rel_path, None)
    }

    pub(crate) fn classify_file_cached(
        tree: &PackageTree,
        cas: &CasStore,
        pkg_name: &str,
        rel_path: &str,
        cache: Option<&PackageMetaCache>,
    ) -> Result<ResolvedPackageFile, ExportsError> {
        classify_tree_file_cached(tree, cas, pkg_name, rel_path, cache)
    }

    /// Returns `rel_path` when it is an import-attribute asset that exists in
    /// `tree` and is not a skipped native binary.
    ///
    /// `Ok(None)` means the path is not an attribute asset (an executable
    /// extension, a declaration file, a native addon, and the other names
    /// [`vaeljs_module_policy::import_attr::is_import_attribute_asset`]
    /// rejects). The caller keeps the ordinary ESM or CommonJS classifier so
    /// those errors stay at resolve time. A missing asset file is `Err`.
    /// `.wasm` is an asset; an untyped import of it still fails at
    /// classification.
    pub fn existing_attribute_asset(
        tree: &PackageTree,
        pkg_name: &str,
        rel_path: &str,
    ) -> Result<Option<String>, ExportsError> {
        if !vaeljs_module_policy::import_attr::is_import_attribute_asset(Path::new(rel_path)) {
            return Ok(None);
        }
        if tree.is_skipped_native(rel_path) {
            return Err(ExportsError::ExcludedNativeBinary {
                package: pkg_name.to_owned(),
                target: rel_path.to_owned(),
            });
        }
        if tree.get_file(rel_path).is_none() {
            return Err(ExportsError::MissingTargetFile {
                package: pkg_name.to_owned(),
                target: rel_path.to_owned(),
            });
        }
        Ok(Some(rel_path.to_owned()))
    }

    /// Resolves a package entry the same way as [`Self::resolve_package_entry`],
    /// but under `mode`.
    ///
    /// [`ResolveMode::EsmOnly`] calls [`Self::resolve_package_entry`] and only
    /// adds tree metadata, so `--no-npm-cjs` keeps the historical errors.
    pub fn resolve_package_target(
        tree: &PackageTree,
        cas: &CasStore,
        pkg_json: &PackageJson,
        pkg_name: &str,
        subpath: Option<&str>,
        mode: ResolveMode,
    ) -> Result<ResolvedNpmTarget, ExportsError> {
        Self::resolve_package_target_cached(
            tree, cas, pkg_json, pkg_name, subpath, mode, None, None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn resolve_package_target_cached(
        tree: &PackageTree,
        cas: &CasStore,
        pkg_json: &PackageJson,
        pkg_name: &str,
        subpath: Option<&str>,
        mode: ResolveMode,
        cache: Option<&PackageMetaCache>,
        budget: Option<&CjsDiscoveryBudget>,
    ) -> Result<ResolvedNpmTarget, ExportsError> {
        if mode == ResolveMode::EsmOnly {
            let file =
                Self::resolve_package_entry_cached(tree, cas, pkg_json, pkg_name, subpath, cache)?;
            return target_from_esm_file(tree, pkg_name, file);
        }
        cjs_mode::resolve_package_target(
            tree, cas, pkg_json, pkg_name, subpath, mode, cache, budget,
        )
    }

    /// Resolves a package root while preserving `Blocked` (explicit `null`)
    /// vs `Miss` (no matching condition or absent `"."` entry).
    pub(crate) fn resolve_package_root_outcome_cached(
        tree: &PackageTree,
        cas: &CasStore,
        pkg_json: &PackageJson,
        pkg_name: &str,
        mode: ResolveMode,
        cache: Option<&PackageMetaCache>,
        budget: Option<&CjsDiscoveryBudget>,
    ) -> Result<RootExportOutcome, ExportsError> {
        cjs_mode::resolve_package_root_outcome(tree, cas, pkg_json, pkg_name, mode, cache, budget)
    }

    /// Classifies `rel_path` inside `tree`.
    ///
    /// `probe` is ignored for [`ResolveMode::EsmOnly`] (always exact). For
    /// [`ResolveMode::EsmWithCjs`], callers pass `probe = false` for relative
    /// imports and `probe = true` only for a legacy `main` that was not an
    /// exact tree key. [`ResolveMode::CjsRequire`] probes relative, subpath,
    /// and legacy-main targets.
    pub fn classify_npm_path(
        tree: &PackageTree,
        cas: &CasStore,
        pkg_name: &str,
        rel_path: &str,
        mode: ResolveMode,
        probe: bool,
    ) -> Result<ResolvedNpmTarget, ExportsError> {
        Self::classify_npm_path_cached(tree, cas, pkg_name, rel_path, mode, probe, None, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn classify_npm_path_cached(
        tree: &PackageTree,
        cas: &CasStore,
        pkg_name: &str,
        rel_path: &str,
        mode: ResolveMode,
        probe: bool,
        cache: Option<&PackageMetaCache>,
        budget: Option<&CjsDiscoveryBudget>,
    ) -> Result<ResolvedNpmTarget, ExportsError> {
        if mode == ResolveMode::EsmOnly {
            let file = Self::classify_file_cached(tree, cas, pkg_name, rel_path, cache)?;
            return target_from_esm_file(tree, pkg_name, file);
        }
        cjs_mode::classify_npm_path(tree, cas, pkg_name, rel_path, mode, probe, cache, budget)
    }

    /// Resolves a `#...` import under `mode`.
    ///
    /// [`ResolveMode::EsmOnly`] is not used here; callers keep
    /// [`Self::resolve_package_import`] for the historical ESM path.
    pub fn resolve_package_import_target(
        tree: &PackageTree,
        cas: &CasStore,
        pkg_json: &PackageJson,
        pkg_name: &str,
        specifier: &str,
        mode: ResolveMode,
    ) -> Result<NpmImportTarget, ExportsError> {
        Self::resolve_package_import_target_cached(
            tree, cas, pkg_json, pkg_name, specifier, mode, None, None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn resolve_package_import_target_cached(
        tree: &PackageTree,
        cas: &CasStore,
        pkg_json: &PackageJson,
        pkg_name: &str,
        specifier: &str,
        mode: ResolveMode,
        cache: Option<&PackageMetaCache>,
        budget: Option<&CjsDiscoveryBudget>,
    ) -> Result<NpmImportTarget, ExportsError> {
        cjs_mode::resolve_package_import_target(
            tree, cas, pkg_json, pkg_name, specifier, mode, cache, budget,
        )
    }
}

/// `#imports` target classified for a confined CJS resolve mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NpmImportTarget {
    /// Internal file inside the same package tree.
    Internal(ResolvedNpmTarget),
    /// Declared external package (`dep` or `dep/sub`).
    External {
        /// External package name.
        name: PackageName,
        /// Optional exported subpath.
        subpath: Option<String>,
    },
}

fn resolve_import_impl(
    package_store: Option<(&PackageTree, &CasStore, Option<&PackageMetaCache>)>,
    project_root: Option<&Path>,
    pkg_json: &PackageJson,
    pkg_name: &str,
    specifier: &str,
    allow_dev_deps: bool,
) -> Result<PackageImportTarget, ExportsError> {
    if !specifier.starts_with('#') || specifier == "#" || specifier.starts_with("#/") {
        return Err(ExportsError::PackageImportNotDefined {
            package: pkg_name.to_owned(),
            specifier: specifier.to_owned(),
        });
    }
    let Some(imports_map) = &pkg_json.imports else {
        return Err(ExportsError::PackageImportNotDefined {
            package: pkg_name.to_owned(),
            specifier: specifier.to_owned(),
        });
    };
    if let Some(bad_key) = imports_map.keys().find(|k| !k.starts_with('#')) {
        return Err(ExportsError::InvalidConfig {
            package: pkg_name.to_owned(),
            reason: format!("invalid imports key `{bad_key}`: keys must start with `#`"),
        });
    }

    let target = resolve_map_lookup(imports_map, pkg_name, specifier, false)?.ok_or_else(|| {
        ExportsError::PackageImportNotDefined {
            package: pkg_name.to_owned(),
            specifier: specifier.to_owned(),
        }
    })?;

    if let Some(rel) = strip_dot_slash_prefix(&target) {
        let clean = normalize_target_rel(pkg_name, &target, rel)?;
        if let Some((tree, cas, cache)) = package_store {
            let resolved = classify_tree_file_cached(tree, cas, pkg_name, &clean, cache)?;
            return Ok(PackageImportTarget::InternalFile(resolved));
        }
        let (classify_path, package_type) = match project_root {
            Some(root) => {
                let pkg_type =
                    nearest_project_package_type(root, &clean, pkg_name, pkg_json.package_type)?;
                (root.join(&clean), pkg_type)
            }
            None => (Path::new(&clean).to_path_buf(), pkg_json.package_type),
        };
        let format = package_module_format(&classify_path, package_type).map_err(|reason| {
            ExportsError::UnsupportedModuleFormat {
                package: pkg_name.to_owned(),
                path: clean.clone(),
                reason,
            }
        })?;
        return Ok(PackageImportTarget::InternalFile(ResolvedPackageFile {
            rel_path: clean,
            format,
            package_type,
        }));
    }

    if target.starts_with('/') || target.starts_with("../") {
        return Err(ExportsError::InvalidTarget {
            package: pkg_name.to_owned(),
            target,
            reason: "import target may not use `/` or `../`".to_owned(),
        });
    }

    let (ext_name, ext_subpath) =
        split_bare_package_specifier(&target).map_err(|err: SpecifierError| {
            ExportsError::InvalidTarget {
                package: pkg_name.to_owned(),
                target: target.clone(),
                reason: err.to_string(),
            }
        })?;
    let is_declared = if allow_dev_deps {
        pkg_json.is_declared_project_dependency(ext_name.as_str())
    } else {
        pkg_json.is_declared_dependency(ext_name.as_str())
    };
    if !is_declared {
        return Err(ExportsError::InvalidTarget {
            package: pkg_name.to_owned(),
            target,
            reason: format!(
                "external `#imports` target `{}` is not declared in dependencies/optionalDependencies/peerDependencies",
                ext_name
            ),
        });
    }
    Ok(PackageImportTarget::ExternalPackage {
        name: ext_name,
        subpath: ext_subpath,
    })
}

pub(crate) fn nearest_project_package_type(
    project_root: &Path,
    clean_rel: &str,
    pkg_name: &str,
    root_package_type: PackageType,
) -> Result<PackageType, ExportsError> {
    let mut dir = match clean_rel.rsplit_once('/') {
        Some((parent, _)) => parent,
        None => "",
    };

    while !dir.is_empty() {
        let candidate = project_root.join(dir).join("package.json");
        match std::fs::symlink_metadata(&candidate) {
            Ok(_) => {
                let bytes = read_bounded_regular_file(&candidate, None, MAX_PACKAGE_JSON_BYTES)?;
                let parsed = PackageJson::parse_bytes(&bytes).map_err(|err| {
                    ExportsError::InvalidConfig {
                        package: pkg_name.to_owned(),
                        reason: format!("invalid `{dir}/package.json`: {err}"),
                    }
                })?;
                return Ok(parsed.package_type);
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(CasError::Io {
                    operation: "stat",
                    reason: err.to_string(),
                }
                .into());
            }
        }
        dir = match dir.rsplit_once('/') {
            Some((parent, _)) => parent,
            None => "",
        };
    }

    Ok(root_package_type)
}

fn classify_tree_file_cached(
    tree: &PackageTree,
    cas: &CasStore,
    pkg_name: &str,
    rel_path: &str,
    cache: Option<&PackageMetaCache>,
) -> Result<ResolvedPackageFile, ExportsError> {
    if tree.is_skipped_native(rel_path) {
        return Err(ExportsError::ExcludedNativeBinary {
            package: pkg_name.to_owned(),
            target: rel_path.to_owned(),
        });
    }
    if tree.get_file(rel_path).is_none() {
        return Err(ExportsError::MissingTargetFile {
            package: pkg_name.to_owned(),
            target: rel_path.to_owned(),
        });
    }
    let package_type =
        ExportsResolver::nearest_package_type_cached(tree, cas, pkg_name, rel_path, cache, None)?;
    let format = package_module_format(Path::new(rel_path), package_type).map_err(|reason| {
        ExportsError::UnsupportedModuleFormat {
            package: pkg_name.to_owned(),
            path: rel_path.to_owned(),
            reason,
        }
    })?;
    Ok(ResolvedPackageFile {
        rel_path: rel_path.to_owned(),
        format,
        package_type,
    })
}

fn resolve_exports_field(
    exports: &ExportsField,
    pkg_name: &str,
    subpath: Option<&str>,
) -> Result<String, ExportsError> {
    let match_key = match subpath {
        None => ".".to_owned(),
        Some(sub) => {
            let clean = validate_subpath(sub).map_err(|err| ExportsError::InvalidTarget {
                package: pkg_name.to_owned(),
                target: sub.to_owned(),
                reason: err.to_string(),
            })?;
            format!("./{clean}")
        }
    };

    match exports {
        ExportsField::Null => Err(ExportsError::PackagePathNotExported {
            package: pkg_name.to_owned(),
            subpath: match_key,
        }),
        ExportsField::String(_) | ExportsField::Array(_) => {
            if subpath.is_some() {
                return Err(ExportsError::PackagePathNotExported {
                    package: pkg_name.to_owned(),
                    subpath: match_key,
                });
            }
            let target = resolve_target(exports, pkg_name, None, true)?.ok_or_else(|| {
                ExportsError::PackagePathNotExported {
                    package: pkg_name.to_owned(),
                    subpath: ".".to_owned(),
                }
            })?;
            let rel =
                strip_dot_slash_prefix(&target).ok_or_else(|| ExportsError::InvalidTarget {
                    package: pkg_name.to_owned(),
                    target: target.clone(),
                    reason: "export target must start with `./`".to_owned(),
                })?;
            normalize_target_rel(pkg_name, &target, rel)
        }
        ExportsField::Object(map) => {
            if map.is_empty() {
                return Err(ExportsError::PackagePathNotExported {
                    package: pkg_name.to_owned(),
                    subpath: match_key,
                });
            }
            let has_dot_keys = map.keys().any(|k| k.starts_with('.'));
            let has_cond_keys = map.keys().any(|k| !k.starts_with('.'));
            if has_dot_keys && has_cond_keys {
                return Err(ExportsError::InvalidConfig {
                    package: pkg_name.to_owned(),
                    reason: "exports object cannot mix subpath keys and condition keys".to_owned(),
                });
            }

            let target = if has_dot_keys {
                resolve_map_lookup(map, pkg_name, &match_key, true)?
            } else if subpath.is_none() {
                resolve_target(exports, pkg_name, None, true)?
            } else {
                None
            };

            let target = target.ok_or_else(|| ExportsError::PackagePathNotExported {
                package: pkg_name.to_owned(),
                subpath: match_key,
            })?;
            let rel =
                strip_dot_slash_prefix(&target).ok_or_else(|| ExportsError::InvalidTarget {
                    package: pkg_name.to_owned(),
                    target: target.clone(),
                    reason: "export target must start with `./`".to_owned(),
                })?;
            normalize_target_rel(pkg_name, &target, rel)
        }
    }
}

fn resolve_map_lookup(
    map: &IndexMap<String, ExportsField>,
    pkg_name: &str,
    match_key: &str,
    require_dot_slash_target: bool,
) -> Result<Option<String>, ExportsError> {
    resolve_map_lookup_with(
        map,
        pkg_name,
        match_key,
        require_dot_slash_target,
        ACTIVE_CONDITIONS,
    )
}

fn resolve_map_lookup_with(
    map: &IndexMap<String, ExportsField>,
    pkg_name: &str,
    match_key: &str,
    require_dot_slash_target: bool,
    conditions: &[&str],
) -> Result<Option<String>, ExportsError> {
    match resolve_map_lookup_outcome(
        map,
        pkg_name,
        match_key,
        require_dot_slash_target,
        conditions,
    )? {
        TargetOutcome::Found(found) => Ok(Some(found)),
        TargetOutcome::ExplicitNull | TargetOutcome::NoMatch => Ok(None),
    }
}

fn resolve_map_lookup_outcome(
    map: &IndexMap<String, ExportsField>,
    pkg_name: &str,
    match_key: &str,
    require_dot_slash_target: bool,
    conditions: &[&str],
) -> Result<TargetOutcome, ExportsError> {
    if !match_key.contains('*')
        && let Some(exact) = map.get(match_key)
    {
        return resolve_target_outcome(exact, pkg_name, None, require_dot_slash_target, conditions);
    }

    let mut best: Option<(&str, &str, &ExportsField, &str)> = None;
    for (pattern_key, value) in map {
        if let Some((prefix, suffix)) = pattern_key.split_once('*') {
            if suffix.contains('*') {
                return Err(ExportsError::InvalidConfig {
                    package: pkg_name.to_owned(),
                    reason: format!("export pattern `{pattern_key}` contains multiple `*`"),
                });
            }
            if match_key.len() >= prefix.len() + suffix.len()
                && match_key.starts_with(prefix)
                && match_key.ends_with(suffix)
            {
                let submatch = &match_key[prefix.len()..match_key.len() - suffix.len()];
                let replace = match best {
                    None => true,
                    Some((best_prefix, best_suffix, _, _)) => {
                        prefix.len() > best_prefix.len()
                            || (prefix.len() == best_prefix.len()
                                && suffix.len() > best_suffix.len())
                    }
                };
                if replace {
                    best = Some((prefix, suffix, value, submatch));
                }
            }
        }
    }

    if let Some((_, _, target_field, submatch)) = best {
        if submatch.contains('\\')
            || submatch
                .split('/')
                .any(|seg| seg == "." || seg == ".." || seg.eq_ignore_ascii_case("node_modules"))
        {
            return Err(ExportsError::InvalidTarget {
                package: pkg_name.to_owned(),
                target: match_key.to_owned(),
                reason: "wildcard match contains traversal or `node_modules`".to_owned(),
            });
        }
        return resolve_target_outcome(
            target_field,
            pkg_name,
            Some(submatch),
            require_dot_slash_target,
            conditions,
        );
    }
    Ok(TargetOutcome::NoMatch)
}

enum TargetOutcome {
    Found(String),
    ExplicitNull,
    NoMatch,
}

fn resolve_target(
    target: &ExportsField,
    pkg_name: &str,
    pattern_match: Option<&str>,
    require_dot_slash: bool,
) -> Result<Option<String>, ExportsError> {
    match resolve_target_outcome(
        target,
        pkg_name,
        pattern_match,
        require_dot_slash,
        ACTIVE_CONDITIONS,
    )? {
        TargetOutcome::Found(s) => Ok(Some(s)),
        TargetOutcome::ExplicitNull | TargetOutcome::NoMatch => Ok(None),
    }
}

fn resolve_target_outcome(
    target: &ExportsField,
    pkg_name: &str,
    pattern_match: Option<&str>,
    require_dot_slash: bool,
    conditions: &[&str],
) -> Result<TargetOutcome, ExportsError> {
    match target {
        ExportsField::Null => Ok(TargetOutcome::ExplicitNull),
        ExportsField::String(raw) => {
            let expanded = match pattern_match {
                Some(sub) => raw.replace('*', sub),
                None => raw.clone(),
            };
            if require_dot_slash && !expanded.starts_with("./") {
                return Err(ExportsError::InvalidTarget {
                    package: pkg_name.to_owned(),
                    target: expanded,
                    reason: "export target must start with `./`".to_owned(),
                });
            }
            Ok(TargetOutcome::Found(expanded))
        }
        ExportsField::Array(items) => {
            for item in items {
                match resolve_target_outcome(
                    item,
                    pkg_name,
                    pattern_match,
                    require_dot_slash,
                    conditions,
                ) {
                    Ok(TargetOutcome::Found(found)) => return Ok(TargetOutcome::Found(found)),
                    Ok(TargetOutcome::ExplicitNull | TargetOutcome::NoMatch)
                    | Err(ExportsError::InvalidTarget { .. }) => continue,
                    Err(e) => return Err(e),
                }
            }
            Ok(TargetOutcome::NoMatch)
        }
        ExportsField::Object(conds) => {
            // Preserve exact JSON manifest key insertion order.
            for (cond, sub_target) in conds {
                if conditions.contains(&cond.as_str()) {
                    match resolve_target_outcome(
                        sub_target,
                        pkg_name,
                        pattern_match,
                        require_dot_slash,
                        conditions,
                    )? {
                        TargetOutcome::Found(found) => return Ok(TargetOutcome::Found(found)),
                        TargetOutcome::ExplicitNull => return Ok(TargetOutcome::ExplicitNull),
                        TargetOutcome::NoMatch => continue,
                    }
                }
            }
            Ok(TargetOutcome::NoMatch)
        }
    }
}

fn resolve_legacy_fallback(
    tree: &PackageTree,
    pkg_json: &PackageJson,
    pkg_name: &str,
    subpath: Option<&str>,
) -> Result<String, ExportsError> {
    if let Some(sub) = subpath {
        let clean = validate_subpath(sub).map_err(|err| ExportsError::InvalidTarget {
            package: pkg_name.to_owned(),
            target: sub.to_owned(),
            reason: err.to_string(),
        })?;
        return Ok(clean);
    }

    // `--no-npm-cjs` only. Node ignores `"module"`. Confined CJS prefers
    // `"main"` in `cjs_mode::resolve_legacy_for_mode`.
    if let Some(module_entry) = &pkg_json.module {
        let stripped = strip_dot_slash_prefix(module_entry).unwrap_or(module_entry.as_str());
        let clean = normalize_target_rel(pkg_name, module_entry, stripped)?;
        return Ok(clean);
    }

    if let Some(main) = &pkg_json.main {
        let stripped = strip_dot_slash_prefix(main).unwrap_or(main.as_str());
        let clean = normalize_target_rel(pkg_name, main, stripped)?;
        return Ok(clean);
    }

    if tree.get_file("index.mjs").is_some() {
        return Ok("index.mjs".to_owned());
    }
    if tree.get_file("index.js").is_some() {
        return Ok("index.js".to_owned());
    }
    Err(ExportsError::MissingTargetFile {
        package: pkg_name.to_owned(),
        target: "index.mjs / index.js".to_owned(),
    })
}

fn target_from_esm_file(
    tree: &PackageTree,
    pkg_name: &str,
    file: ResolvedPackageFile,
) -> Result<ResolvedNpmTarget, ExportsError> {
    let entry = tree
        .get_file(&file.rel_path)
        .ok_or_else(|| ExportsError::MissingTargetFile {
            package: pkg_name.to_owned(),
            target: file.rel_path.clone(),
        })?;
    Ok(ResolvedNpmTarget {
        is_cjs_extension: cjs_mode::is_cjs_extension(&file.rel_path),
        rel_path: file.rel_path,
        load_kind: NpmLoadKind::Esm(file.format),
        package_type: file.package_type,
        sha256: entry.sha256.clone(),
        size: entry.size,
    })
}

fn normalize_target_rel(
    pkg_name: &str,
    full_target: &str,
    rel: &str,
) -> Result<String, ExportsError> {
    // Consecutive slashes inside a package-internal target collapse
    // before validation (`.//index.js`, `./dist//index.js`); every other
    // segment check (traversal, `%`, `?`, non-standalone `#`, drive
    // prefixes, `node_modules`) still applies to the collapsed path.
    let collapsed = collapse_consecutive_slashes(rel);
    validate_subpath(&collapsed).map_err(|err| ExportsError::InvalidTarget {
        package: pkg_name.to_owned(),
        target: full_target.to_owned(),
        reason: err.to_string(),
    })
}

#[cfg(test)]
mod cjs_tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::cas::CasStore;
    use crate::tarball::{PackageTree, TreeFileEntry};

    // Pin the production resource bound independently of the small test cache.
    #[test]
    fn package_meta_cache_default_is_4096_entries() {
        assert_eq!(PackageMetaCache::default().entry_limit, 4096);
    }

    struct Store {
        _tmp: tempfile::TempDir,
        cas: CasStore,
        tree: PackageTree,
    }

    impl Store {
        fn new(files: &[(&str, &str)]) -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let cas = CasStore::new(tmp.path());
            let mut map = BTreeMap::new();
            for (path, body) in files {
                let digest = cas.write_verified(body.as_bytes()).unwrap();
                map.insert(
                    (*path).to_owned(),
                    TreeFileEntry {
                        sha256: digest.sha256,
                        size: digest.size,
                    },
                );
            }
            Self {
                _tmp: tmp,
                cas,
                tree: PackageTree {
                    version: 1,
                    integrity: "sha512-test".to_owned(),
                    files: map,
                    skipped_native: Vec::new(),
                    has_binding_gyp: false,
                    tree_sha256: String::new(),
                },
            }
        }
    }

    fn pkg(json: &str) -> PackageJson {
        PackageJson::parse_str(json).unwrap()
    }

    fn resolve(
        store: &Store,
        json: &PackageJson,
        subpath: Option<&str>,
        mode: ResolveMode,
    ) -> Result<ResolvedNpmTarget, ExportsError> {
        ExportsResolver::resolve_package_target(
            &store.tree,
            &store.cas,
            json,
            "demo",
            subpath,
            mode,
        )
    }

    #[test]
    fn cjs_directory_main_empty_main_and_export_target_probe_index() {
        let store = Store::new(&[
            ("package.json", r#"{"type":"commonjs"}"#),
            ("lib/index.js", "exports.lib = 1;\n"),
            ("index.js", "exports.root = 1;\n"),
        ]);
        let lib_main = pkg(r#"{"name":"optionator","main":"./lib/"}"#);
        assert_eq!(
            resolve(&store, &lib_main, None, ResolveMode::CjsRequire)
                .unwrap()
                .rel_path,
            "lib/index.js"
        );
        let bare_main = pkg(r#"{"name":"prelude-ls","main":"lib/"}"#);
        assert_eq!(
            resolve(&store, &bare_main, None, ResolveMode::CjsRequire)
                .unwrap()
                .rel_path,
            "lib/index.js"
        );
        let empty_main = pkg(r#"{"name":"csstype","main":""}"#);
        assert_eq!(
            resolve(&store, &empty_main, None, ResolveMode::CjsRequire)
                .unwrap()
                .rel_path,
            "index.js"
        );
        let export_dir = pkg(r#"{"name":"demo","exports":{".":"./lib/"}}"#);
        assert_eq!(
            resolve(&store, &export_dir, None, ResolveMode::CjsRequire)
                .unwrap()
                .rel_path,
            "lib/index.js"
        );
        let traversal = pkg(r#"{"name":"demo","main":"lib/../secret"}"#);
        assert!(resolve(&store, &traversal, None, ResolveMode::CjsRequire).is_err());
    }

    #[test]
    fn double_slash_and_hash_export_targets_normalize_inside_package() {
        let store = Store::new(&[
            ("package.json", r#"{"type":"commonjs"}"#),
            ("index.js", "exports.root = 1;\n"),
            ("string/#/contains.js", "exports.contains = 1;\n"),
        ]);
        let double_slash_main = pkg(r#"{"name":"demo","main":".//index.js"}"#);
        assert_eq!(
            resolve(&store, &double_slash_main, None, ResolveMode::CjsRequire)
                .unwrap()
                .rel_path,
            "index.js"
        );
        let double_slash_esm = pkg(r#"{"name":"demo","main":".//index.js"}"#);
        assert_eq!(
            resolve(&store, &double_slash_esm, None, ResolveMode::EsmWithCjs)
                .unwrap()
                .rel_path,
            "index.js"
        );
        let hash_export = pkg(
            r#"{"name":"demo","exports":{".":"./index.js","./string/#/contains":"./string/#/contains.js"}}"#,
        );
        assert_eq!(
            resolve(
                &store,
                &hash_export,
                Some("string/#/contains"),
                ResolveMode::CjsRequire
            )
            .unwrap()
            .rel_path,
            "string/#/contains.js"
        );
        let traversal = pkg(r#"{"name":"demo","main":".//../secret.js"}"#);
        assert!(resolve(&store, &traversal, None, ResolveMode::CjsRequire).is_err());
        let absolute = pkg(r#"{"name":"demo","main":"/index.js"}"#);
        assert!(resolve(&store, &absolute, None, ResolveMode::CjsRequire).is_err());
    }

    #[test]
    fn esm_only_still_rejects_cjs_and_extensionless_main() {
        let store = Store::new(&[
            ("package.json", r#"{"type":"commonjs"}"#),
            ("index.js", "module.exports = 1;\n"),
            ("index.cjs", "module.exports = 1;\n"),
        ]);
        let json = pkg(r#"{"name":"demo","main":"./index"}"#);
        assert!(matches!(
            resolve(&store, &json, None, ResolveMode::EsmOnly),
            Err(ExportsError::MissingTargetFile { .. })
        ));
        let exact = pkg(r#"{"name":"demo","main":"./index.cjs"}"#);
        assert!(matches!(
            resolve(&store, &exact, None, ResolveMode::EsmOnly),
            Err(ExportsError::UnsupportedModuleFormat { .. })
        ));
    }

    #[test]
    fn dual_package_and_require_only_fallback() {
        let store = Store::new(&[
            ("package.json", r#"{"type":"commonjs"}"#),
            ("esm/index.mjs", "export const esm = 1;\n"),
            ("cjs/index.cjs", "exports.cjs = 1;\n"),
            ("only.cjs", "exports.only = 1;\n"),
        ]);
        let dual = pkg(
            r#"{"name":"demo","exports":{".":{"import":"./esm/index.mjs","require":"./cjs/index.cjs"}}}"#,
        );
        let esm = resolve(&store, &dual, None, ResolveMode::EsmWithCjs).unwrap();
        assert_eq!(esm.rel_path, "esm/index.mjs");
        assert_eq!(
            esm.load_kind,
            vaeljs_module_policy::NpmLoadKind::Esm(ModuleFormat::JavaScript)
        );
        assert!(!esm.allows_esm_syntax_promotion());
        let cjs = resolve(&store, &dual, None, ResolveMode::CjsRequire).unwrap();
        assert_eq!(cjs.rel_path, "cjs/index.cjs");
        assert!(cjs.is_cjs_extension);
        assert!(!cjs.allows_esm_syntax_promotion());

        let require_only = pkg(r#"{"name":"demo","exports":{".":{"require":"./only.cjs"}}}"#);
        assert!(matches!(
            ExportsResolver::resolve_package_entry(
                &store.tree,
                &store.cas,
                &require_only,
                "demo",
                None
            ),
            Err(ExportsError::PackagePathNotExported { .. })
        ));
        let fallen = resolve(&store, &require_only, None, ResolveMode::EsmWithCjs).unwrap();
        assert_eq!(fallen.rel_path, "only.cjs");
        assert!(matches!(
            resolve(&store, &require_only, None, ResolveMode::CjsRequire),
            Ok(target) if target.rel_path == "only.cjs"
        ));
    }

    #[test]
    fn explicit_import_null_does_not_fall_back_to_require() {
        let store = Store::new(&[("index.cjs", "exports.x = 1;\n")]);
        let json = pkg(r#"{"exports":{".":{"import":null,"require":"./index.cjs"}}}"#);
        assert!(matches!(
            resolve(&store, &json, None, ResolveMode::EsmWithCjs),
            Err(ExportsError::PackagePathNotExported { .. })
        ));
        assert_eq!(
            resolve(&store, &json, None, ResolveMode::CjsRequire)
                .unwrap()
                .rel_path,
            "index.cjs"
        );
    }

    #[test]
    fn extensionless_main_is_probed_only_when_cjs_enabled() {
        let store = Store::new(&[
            ("package.json", r#"{"name":"ms"}"#),
            ("index.js", "module.exports = 1;\n"),
        ]);
        let json = pkg(r#"{"name":"ms","main":"./index"}"#);
        let esm = resolve(&store, &json, None, ResolveMode::EsmWithCjs).unwrap();
        assert_eq!(esm.rel_path, "index.js");
        assert!(esm.allows_esm_syntax_promotion());
        assert_eq!(esm.load_kind, vaeljs_module_policy::NpmLoadKind::CommonJs);
        assert_eq!(
            resolve(&store, &json, None, ResolveMode::CjsRequire)
                .unwrap()
                .rel_path,
            "index.js"
        );
    }

    #[test]
    fn require_of_esm_is_err_require_esm_and_node_is_rejected() {
        let mut store = Store::new(&[
            ("package.json", r#"{"type":"module"}"#),
            ("index.mjs", "export const x = 1;\n"),
            ("mod.js", "export const y = 1;\n"),
            ("addon.node", "not-a-real-addon"),
        ]);
        store.tree.skipped_native.push("addon.node".to_owned());
        let mjs = pkg(r#"{"name":"demo","exports":"./index.mjs"}"#);
        let err = resolve(&store, &mjs, None, ResolveMode::CjsRequire).unwrap_err();
        assert!(err.to_string().contains("ERR_REQUIRE_ESM"), "{err}");
        let typed = pkg(r#"{"name":"demo","exports":"./mod.js"}"#);
        let typed_err = resolve(&store, &typed, None, ResolveMode::CjsRequire).unwrap_err();
        assert!(
            typed_err.to_string().contains("ERR_REQUIRE_ESM"),
            "{typed_err}"
        );
        let native = pkg(r#"{"name":"demo","exports":"./addon.node"}"#);
        assert!(matches!(
            resolve(&store, &native, None, ResolveMode::CjsRequire),
            Err(ExportsError::ExcludedNativeBinary { .. })
        ));
        assert!(matches!(
            ExportsResolver::classify_npm_path(
                &store.tree,
                &store.cas,
                "demo",
                "missing.node",
                ResolveMode::CjsRequire,
                true
            ),
            Err(ExportsError::ExcludedNativeBinary { .. })
        ));
    }

    #[test]
    fn subdirectory_package_type_and_directory_main_probe() {
        let store = Store::new(&[
            ("package.json", r#"{"type":"commonjs"}"#),
            ("dist/esm/package.json", r#"{"type":"module"}"#),
            ("dist/esm/index.js", "export const esm = 1;\n"),
            ("dist/cjs/package.json", r#"{"type":"commonjs"}"#),
            ("dist/cjs/index.js", "exports.cjs = 1;\n"),
            ("lib/package.json", r#"{"main":"./entry"}"#),
            ("lib/entry.js", "exports.entry = 1;\n"),
        ]);
        let json = pkg(r#"{"name":"demo"}"#);
        let esm_err = ExportsResolver::classify_npm_path(
            &store.tree,
            &store.cas,
            "demo",
            "dist/esm/index.js",
            ResolveMode::CjsRequire,
            true,
        )
        .unwrap_err();
        assert!(esm_err.to_string().contains("ERR_REQUIRE_ESM"), "{esm_err}");
        let cjs = ExportsResolver::classify_npm_path(
            &store.tree,
            &store.cas,
            "demo",
            "dist/cjs/index.js",
            ResolveMode::CjsRequire,
            true,
        )
        .unwrap();
        assert_eq!(cjs.package_type, PackageType::CommonJs);
        assert!(cjs.allows_esm_syntax_promotion());
        let probed = ExportsResolver::classify_npm_path(
            &store.tree,
            &store.cas,
            "demo",
            "lib",
            ResolveMode::CjsRequire,
            true,
        )
        .unwrap();
        assert_eq!(probed.rel_path, "lib/entry.js");
        assert!(
            ExportsResolver::classify_npm_path(
                &store.tree,
                &store.cas,
                "demo",
                "lib",
                ResolveMode::EsmWithCjs,
                false
            )
            .is_err(),
            "EsmWithCjs relative import must not probe"
        );
        let _ = json;
    }

    #[test]
    fn json_load_kind_and_cjs_subpath_probe() {
        let store = Store::new(&[
            ("data.json", "{\"ok\":true}\n"),
            ("util.js", "exports.u = 1;\n"),
        ]);
        let json = pkg(r#"{"name":"demo","exports":"./data.json"}"#);
        let loaded = resolve(&store, &json, None, ResolveMode::EsmWithCjs).unwrap();
        assert_eq!(loaded.load_kind, vaeljs_module_policy::NpmLoadKind::Json);
        let no_exports = pkg(r#"{"name":"demo"}"#);
        let util = resolve(&store, &no_exports, Some("util"), ResolveMode::CjsRequire).unwrap();
        assert_eq!(util.rel_path, "util.js");
        let esm_util = resolve(&store, &no_exports, Some("util"), ResolveMode::EsmWithCjs).unwrap();
        assert_eq!(esm_util.rel_path, "util.js");
    }

    #[test]
    fn esm_with_cjs_legacy_subpath_probes_and_relative_stays_exact() {
        let store = Store::new(&[
            ("lib.js", "exports.lib = 1;\n"),
            ("other.cjs", "module.exports = { cjs: true };\n"),
            ("dir/package.json", r#"{"main":"./entry.js"}"#),
            ("dir/entry.js", "exports.entry = 1;\n"),
            ("idx/index.js", "exports.idx = 1;\n"),
            ("cjsdir/index.cjs", "module.exports = { cjsdir: true };\n"),
            ("exact.js", "exports.exact = 1;\n"),
        ]);
        let no_exports = pkg(r#"{"name":"demo"}"#);
        assert_eq!(
            resolve(&store, &no_exports, Some("lib"), ResolveMode::EsmWithCjs)
                .unwrap()
                .rel_path,
            "lib.js"
        );
        assert_eq!(
            resolve(&store, &no_exports, Some("other"), ResolveMode::EsmWithCjs)
                .unwrap()
                .rel_path,
            "other.cjs"
        );
        assert_eq!(
            resolve(&store, &no_exports, Some("dir"), ResolveMode::EsmWithCjs)
                .unwrap()
                .rel_path,
            "dir/entry.js"
        );
        assert_eq!(
            resolve(&store, &no_exports, Some("idx"), ResolveMode::EsmWithCjs)
                .unwrap()
                .rel_path,
            "idx/index.js"
        );
        assert_eq!(
            resolve(&store, &no_exports, Some("cjsdir"), ResolveMode::EsmWithCjs)
                .unwrap()
                .rel_path,
            "cjsdir/index.cjs"
        );
        assert!(
            ExportsResolver::classify_npm_path(
                &store.tree,
                &store.cas,
                "demo",
                "exact",
                ResolveMode::EsmWithCjs,
                false,
            )
            .is_err(),
            "relative import ./foo must stay exact and must not probe"
        );
    }

    #[test]
    fn cjs_enabled_prefers_main_over_bundler_module() {
        let store = Store::new(&[
            ("lib/commonjs/index.js", "exports.side = \"main\";\n"),
            ("lib/es/index.js", "export * from \"./types\";\n"),
            ("bundler.mjs", "export const side = \"module\";\n"),
            ("node-main.js", "exports.side = \"main\";\n"),
            ("only-module.mjs", "export const side = \"module-only\";\n"),
        ]);
        let css_what =
            pkg(r#"{"name":"css-what","main":"lib/commonjs/index.js","module":"lib/es/index.js"}"#);
        let imported = resolve(&store, &css_what, None, ResolveMode::EsmWithCjs).unwrap();
        assert_eq!(imported.rel_path, "lib/commonjs/index.js");
        assert_eq!(
            imported.load_kind,
            vaeljs_module_policy::NpmLoadKind::CommonJs
        );
        assert_eq!(
            resolve(&store, &css_what, None, ResolveMode::CjsRequire)
                .unwrap()
                .rel_path,
            "lib/commonjs/index.js"
        );

        let both = pkg(r#"{"name":"demo","module":"./bundler.mjs","main":"./node-main.js"}"#);
        assert_eq!(
            ExportsResolver::resolve_package_entry(&store.tree, &store.cas, &both, "demo", None)
                .unwrap()
                .rel_path,
            "bundler.mjs",
            "--no-npm-cjs still prefers the bundler module field"
        );
        assert_eq!(
            resolve(&store, &both, None, ResolveMode::EsmWithCjs)
                .unwrap()
                .rel_path,
            "node-main.js"
        );

        let module_only = pkg(r#"{"name":"demo","module":"./only-module.mjs"}"#);
        assert_eq!(
            resolve(&store, &module_only, None, ResolveMode::EsmWithCjs)
                .unwrap()
                .rel_path,
            "only-module.mjs"
        );
    }

    #[test]
    fn node_condition_selects_rxjs_and_keeps_import_over_require() {
        let store = Store::new(&[
            ("dist/cjs/index.js", "exports.rxjs = 1;\n"),
            ("dist/esm5/index.js", "export const Observable = 1;\n"),
            ("dist/cjs/index.mjs", "export const side = \"node\";\n"),
            ("dist/esm5/index.mjs", "export const side = \"default\";\n"),
            ("esm.mjs", "export const side = \"import\";\n"),
            ("cjs.js", "exports.side = \"require\";\n"),
            ("node-esm.mjs", "export const side = \"node-import\";\n"),
            ("node-cjs.js", "exports.side = \"node-require\";\n"),
            ("default.mjs", "export const side = \"default\";\n"),
        ]);
        let rxjs = pkg(
            r#"{"name":"rxjs","exports":{".":{"node":"./dist/cjs/index.js","es2015":"./dist/esm5/index.js","default":"./dist/esm5/index.js","require":"./dist/cjs/index.js"}}}"#,
        );
        let imported = resolve(&store, &rxjs, None, ResolveMode::EsmWithCjs).unwrap();
        assert_eq!(imported.rel_path, "dist/cjs/index.js");
        assert_eq!(
            imported.load_kind,
            vaeljs_module_policy::NpmLoadKind::CommonJs
        );
        assert_eq!(
            resolve(&store, &rxjs, None, ResolveMode::CjsRequire)
                .unwrap()
                .rel_path,
            "dist/cjs/index.js"
        );

        let rxjs_esm = pkg(
            r#"{"name":"rxjs","type":"module","exports":{".":{"node":"./dist/cjs/index.mjs","default":"./dist/esm5/index.mjs"}}}"#,
        );
        assert_eq!(
            ExportsResolver::resolve_package_entry(
                &store.tree,
                &store.cas,
                &rxjs_esm,
                "rxjs",
                None
            )
            .unwrap()
            .rel_path,
            "dist/esm5/index.mjs",
            "--no-npm-cjs must not consult node"
        );
        assert_eq!(
            resolve(&store, &rxjs_esm, None, ResolveMode::EsmWithCjs)
                .unwrap()
                .rel_path,
            "dist/cjs/index.mjs"
        );

        let dual = pkg(
            r#"{"name":"dual-pkg","exports":{".":{"import":"./esm.mjs","require":"./cjs.js"}}}"#,
        );
        assert_eq!(
            resolve(&store, &dual, None, ResolveMode::EsmWithCjs)
                .unwrap()
                .rel_path,
            "esm.mjs"
        );
        assert_eq!(
            resolve(&store, &dual, None, ResolveMode::CjsRequire)
                .unwrap()
                .rel_path,
            "cjs.js"
        );

        let nested = pkg(
            r#"{"name":"nested","exports":{".":{"node":{"import":"./node-esm.mjs","require":"./node-cjs.js"},"default":"./default.mjs"}}}"#,
        );
        assert_eq!(
            resolve(&store, &nested, None, ResolveMode::EsmWithCjs)
                .unwrap()
                .rel_path,
            "node-esm.mjs"
        );
        assert_eq!(
            resolve(&store, &nested, None, ResolveMode::CjsRequire)
                .unwrap()
                .rel_path,
            "node-cjs.js"
        );
        assert_eq!(
            ExportsResolver::resolve_package_entry(
                &store.tree,
                &store.cas,
                &nested,
                "nested",
                None
            )
            .unwrap()
            .rel_path,
            "default.mjs"
        );
    }

    #[test]
    fn esm_with_cjs_import_key_before_node_selects_import() {
        let store = Store::new(&[
            ("esm.mjs", "export const side = \"import\";\n"),
            ("cjs-only.cjs", "exports.side = \"node\";\n"),
        ]);
        let json = pkg(
            r#"{"name":"key-order","exports":{".":{"import":"./esm.mjs","node":"./cjs-only.cjs"}}}"#,
        );
        assert_eq!(
            resolve(&store, &json, None, ResolveMode::EsmWithCjs)
                .unwrap()
                .rel_path,
            "esm.mjs",
            "key order selects ./esm.mjs; condition-array order would select ./cjs-only.cjs"
        );
    }

    #[test]
    fn esm_with_cjs_node_key_before_import_selects_node() {
        let store = Store::new(&[
            ("esm.mjs", "export const side = \"import\";\n"),
            ("cjs-only.cjs", "exports.side = \"node\";\n"),
        ]);
        let json = pkg(
            r#"{"name":"key-order","exports":{".":{"node":"./cjs-only.cjs","import":"./esm.mjs"}}}"#,
        );
        assert_eq!(
            resolve(&store, &json, None, ResolveMode::EsmWithCjs)
                .unwrap()
                .rel_path,
            "cjs-only.cjs",
            "key order selects ./cjs-only.cjs when node is the first matching key"
        );
    }

    #[test]
    fn vael_condition_selects_native_target_in_export_modes() {
        let store = Store::new(&[
            ("package.json", r#"{"type":"module"}"#),
            ("types/vael.d.ts", "export declare const side: string;\n"),
            ("esm/vael.js", "export const side = \"vael\";\n"),
            ("esm/bun.js", "export const side = \"bun\";\n"),
            ("esm/deno.js", "export const side = \"deno\";\n"),
            ("esm/node.mjs", "export const side = \"node\";\n"),
            ("esm/import.mjs", "export const side = \"import\";\n"),
            ("esm/default.mjs", "export const side = \"default\";\n"),
        ]);
        let json = pkg(
            r#"{"name":"demo","exports":{".":{"vael":{"types":"./types/vael.d.ts","default":"./esm/vael.js"},"bun":"./esm/bun.js","deno":"./esm/deno.js","node":"./esm/node.mjs","import":"./esm/import.mjs","default":"./esm/default.mjs"}}}"#,
        );

        for mode in [ResolveMode::EsmOnly, ResolveMode::EsmWithCjs] {
            let target = resolve(&store, &json, None, mode).unwrap();
            assert_eq!(target.rel_path, "esm/vael.js", "{mode:?}");
            assert_eq!(
                target.load_kind,
                vaeljs_module_policy::NpmLoadKind::Esm(ModuleFormat::JavaScript),
                "{mode:?}"
            );
        }
        let esm_require = resolve(&store, &json, None, ResolveMode::CjsRequireEsm).unwrap();
        assert_eq!(esm_require.rel_path, "esm/vael.js");
        // Strict `require()` still selects the `vael` entry; it rejects that
        // entry's ESM format instead of falling through to a CJS condition.
        let err = resolve(&store, &json, None, ResolveMode::CjsRequire).unwrap_err();
        assert!(
            matches!(&err, ExportsError::RequireEsm { path, .. } if path == "esm/vael.js"),
            "{err}"
        );
    }

    #[test]
    fn nested_vael_import_and_require_select_by_mode() {
        let store = Store::new(&[
            ("package.json", r#"{"type":"module"}"#),
            ("esm/vael.mjs", "export const side = \"esm\";\n"),
            ("cjs/vael.cjs", "exports.side = \"cjs\";\n"),
            ("default.mjs", "export const side = \"default\";\n"),
        ]);
        let json = pkg(
            r#"{"name":"demo","exports":{".":{"vael":{"import":"./esm/vael.mjs","require":"./cjs/vael.cjs"},"default":"./default.mjs"}}}"#,
        );

        for mode in [ResolveMode::EsmOnly, ResolveMode::EsmWithCjs] {
            let target = resolve(&store, &json, None, mode).unwrap();
            assert_eq!(target.rel_path, "esm/vael.mjs", "{mode:?}");
            assert_eq!(
                target.load_kind,
                vaeljs_module_policy::NpmLoadKind::Esm(ModuleFormat::JavaScript),
                "{mode:?}"
            );
        }
        for mode in [ResolveMode::CjsRequire, ResolveMode::CjsRequireEsm] {
            let target = resolve(&store, &json, None, mode).unwrap();
            assert_eq!(target.rel_path, "cjs/vael.cjs", "{mode:?}");
            assert_eq!(
                target.load_kind,
                vaeljs_module_policy::NpmLoadKind::CommonJs,
                "{mode:?}"
            );
            assert!(target.is_cjs_extension);
        }
    }

    #[test]
    fn node_before_vael_keeps_vael_for_esm_only() {
        let store = Store::new(&[
            ("package.json", r#"{"type":"module"}"#),
            ("node.cjs", "exports.side = \"node\";\n"),
            ("esm/vael.js", "export const side = \"vael\";\n"),
            ("default.mjs", "export const side = \"default\";\n"),
        ]);
        let json = pkg(
            r#"{"name":"demo","exports":{".":{"node":"./node.cjs","vael":"./esm/vael.js","default":"./default.mjs"}}}"#,
        );

        assert_eq!(
            resolve(&store, &json, None, ResolveMode::EsmWithCjs)
                .unwrap()
                .rel_path,
            "node.cjs",
            "JSON key order lets `node` win when CJS is enabled"
        );
        assert_eq!(
            resolve(&store, &json, None, ResolveMode::EsmOnly)
                .unwrap()
                .rel_path,
            "esm/vael.js",
            "--no-npm-cjs ignores `node` but still honors `vael`"
        );
        assert_eq!(
            resolve(&store, &json, None, ResolveMode::CjsRequire)
                .unwrap()
                .rel_path,
            "node.cjs"
        );
        assert_eq!(
            resolve(&store, &json, None, ResolveMode::CjsRequireEsm)
                .unwrap()
                .rel_path,
            "node.cjs"
        );
    }

    #[test]
    fn explicit_vael_null_blocks_every_mode() {
        let store = Store::new(&[
            ("package.json", r#"{"type":"module"}"#),
            ("node.cjs", "exports.side = \"node\";\n"),
            ("import.mjs", "export const side = \"import\";\n"),
            ("default.mjs", "export const side = \"default\";\n"),
        ]);
        let json = pkg(
            r#"{"name":"demo","exports":{".":{"vael":null,"node":"./node.cjs","import":"./import.mjs","default":"./default.mjs"}}}"#,
        );

        for mode in [
            ResolveMode::EsmOnly,
            ResolveMode::EsmWithCjs,
            ResolveMode::CjsRequire,
            ResolveMode::CjsRequireEsm,
        ] {
            let err = resolve(&store, &json, None, mode).unwrap_err();
            assert!(
                matches!(&err, ExportsError::PackagePathNotExported { subpath, .. } if subpath == "."),
                "{mode:?}: {err}"
            );
        }
    }

    #[test]
    fn imports_map_vael_condition_resolves_first() {
        let store = Store::new(&[
            ("package.json", r#"{"type":"module"}"#),
            ("src/vael.js", "export const backend = \"vael\";\n"),
            ("src/node.js", "export const backend = \"node\";\n"),
            ("src/default.js", "export const backend = \"default\";\n"),
        ]);
        let json = pkg(
            r##"{"name":"demo","imports":{"#backend":{"vael":"./src/vael.js","node":"./src/node.js","default":"./src/default.js"}}}"##,
        );

        match ExportsResolver::resolve_package_import(
            &store.tree,
            &store.cas,
            &json,
            "demo",
            "#backend",
        )
        .unwrap()
        {
            PackageImportTarget::InternalFile(file) => {
                assert_eq!(file.rel_path, "src/vael.js");
                assert_eq!(file.format, ModuleFormat::JavaScript);
            }
            other => panic!("unexpected import target: {other:?}"),
        }

        for mode in [ResolveMode::EsmWithCjs, ResolveMode::CjsRequireEsm] {
            match ExportsResolver::resolve_package_import_target(
                &store.tree,
                &store.cas,
                &json,
                "demo",
                "#backend",
                mode,
            )
            .unwrap()
            {
                NpmImportTarget::Internal(target) => {
                    assert_eq!(target.rel_path, "src/vael.js", "{mode:?}");
                }
                other => panic!("unexpected import target: {other:?}"),
            }
        }
    }

    #[test]
    fn subpath_exports_honor_vael_condition() {
        let store = Store::new(&[
            ("package.json", r#"{"type":"module"}"#),
            ("esm/sub-vael.mjs", "export const side = \"sub-vael\";\n"),
            ("esm/sub-node.cjs", "exports.side = \"sub-node\";\n"),
            (
                "esm/sub-default.mjs",
                "export const side = \"sub-default\";\n",
            ),
        ]);
        let json = pkg(
            r#"{"name":"demo","exports":{"./sub":{"vael":"./esm/sub-vael.mjs","node":"./esm/sub-node.cjs","default":"./esm/sub-default.mjs"}}}"#,
        );

        for mode in [
            ResolveMode::EsmOnly,
            ResolveMode::EsmWithCjs,
            ResolveMode::CjsRequireEsm,
        ] {
            let target = resolve(&store, &json, Some("sub"), mode).unwrap();
            assert_eq!(target.rel_path, "esm/sub-vael.mjs", "{mode:?}");
        }
        let err = resolve(&store, &json, Some("sub"), ResolveMode::CjsRequire).unwrap_err();
        assert!(
            matches!(&err, ExportsError::RequireEsm { path, .. } if path == "esm/sub-vael.mjs"),
            "{err}"
        );
    }
}
