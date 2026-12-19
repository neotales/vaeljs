//! Confined CommonJS resolution inside a [`PackageTree`].
//!
//! Extension probes are string suffixes on a path that already passed
//! `validate_subpath`, looked up with [`PackageTree::get_file`]. This module
//! never calls `std::fs`.
//!
//! [`ResolveMode::CjsRequireEsm`] classifies one file. An ESM classification is
//! only a candidate: the runtime host must still scan the static graph for
//! top-level await and enforce its file cap before evaluating it synchronously.

use std::collections::BTreeSet;
use std::path::Path;

use vaeljs_module_policy::{NpmLoadKind, npm_load_kind};

use super::{
    ACTIVE_CONDITIONS, CjsDiscoveryBudget, ExportsError, ExportsField, NODE_IMPORT_CONDITIONS,
    NpmImportTarget, PackageJson, PackageMetaCache, REQUIRE_CONDITIONS, ResolveMode,
    ResolvedNpmTarget, TargetOutcome, load_package_json_cached, normalize_target_rel,
    resolve_map_lookup_outcome, resolve_target_outcome,
};
use crate::cas::CasStore;
use crate::specifier::{
    collapse_consecutive_slashes, has_windows_drive_prefix, split_bare_package_specifier,
    strip_dot_slash_prefix, validate_subpath,
};
use crate::tarball::PackageTree;

const MAX_PROBE_DEPTH: u8 = 8;

enum ExportHit {
    Found(CjsTarget),
    /// A matching condition was explicitly `null`. Do not fall back.
    Blocked,
    /// No active condition matched.
    Miss,
}

struct CjsTarget {
    path: String,
    /// Trailing-slash or package-root target. Probe `<dir>/index.*`.
    directory: bool,
}

pub(crate) enum RootExportOutcome {
    Found(ResolvedNpmTarget),
    Blocked(ExportsError),
    Miss,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_package_target(
    tree: &PackageTree,
    cas: &CasStore,
    pkg_json: &PackageJson,
    pkg_name: &str,
    subpath: Option<&str>,
    mode: ResolveMode,
    cache: Option<&PackageMetaCache>,
    budget: Option<&CjsDiscoveryBudget>,
) -> Result<ResolvedNpmTarget, ExportsError> {
    let rel_path = match &pkg_json.exports {
        Some(exports) => {
            let target = resolve_exports_for_mode(exports, pkg_name, subpath, mode)?;
            if target.directory {
                require_probed(tree, cas, pkg_name, &target.path, mode, cache, budget)?
            } else {
                target.path
            }
        }
        None => {
            resolve_legacy_for_mode(tree, cas, pkg_json, pkg_name, subpath, mode, cache, budget)?
        }
    };
    // Non-directory export targets stay exact. Directory and legacy targets
    // were probed above.
    classify_existing(tree, cas, pkg_name, &rel_path, mode, cache, budget)
}

pub(super) fn resolve_package_root_outcome(
    tree: &PackageTree,
    cas: &CasStore,
    pkg_json: &PackageJson,
    pkg_name: &str,
    mode: ResolveMode,
    cache: Option<&PackageMetaCache>,
    budget: Option<&CjsDiscoveryBudget>,
) -> Result<RootExportOutcome, ExportsError> {
    let Some(exports) = &pkg_json.exports else {
        let rel_path =
            resolve_legacy_for_mode(tree, cas, pkg_json, pkg_name, None, mode, cache, budget)?;
        return Ok(RootExportOutcome::Found(classify_existing(
            tree, cas, pkg_name, &rel_path, mode, cache, budget,
        )?));
    };
    let primary = primary_conditions(mode);
    let target = match lookup_exports(exports, pkg_name, None, primary)? {
        ExportHit::Found(path) => path,
        ExportHit::Blocked => return Ok(RootExportOutcome::Blocked(not_exported(pkg_name, None))),
        ExportHit::Miss => {
            if mode == ResolveMode::EsmWithCjs {
                match lookup_exports(exports, pkg_name, None, REQUIRE_CONDITIONS)? {
                    ExportHit::Found(path) => path,
                    ExportHit::Blocked => {
                        return Ok(RootExportOutcome::Blocked(not_exported(pkg_name, None)));
                    }
                    ExportHit::Miss => {
                        return Ok(RootExportOutcome::Miss);
                    }
                }
            } else {
                return Ok(RootExportOutcome::Miss);
            }
        }
    };
    let rel_path = if target.directory {
        require_probed(tree, cas, pkg_name, &target.path, mode, cache, budget)?
    } else {
        target.path
    };
    Ok(RootExportOutcome::Found(classify_existing(
        tree, cas, pkg_name, &rel_path, mode, cache, budget,
    )?))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn classify_npm_path(
    tree: &PackageTree,
    cas: &CasStore,
    pkg_name: &str,
    rel_path: &str,
    mode: ResolveMode,
    probe: bool,
    cache: Option<&PackageMetaCache>,
    budget: Option<&CjsDiscoveryBudget>,
) -> Result<ResolvedNpmTarget, ExportsError> {
    reject_native(pkg_name, rel_path, tree)?;
    let resolved = if probe {
        probe_path(
            tree,
            cas,
            pkg_name,
            rel_path,
            mode,
            0,
            &mut BTreeSet::new(),
            cache,
            budget,
        )?
        .ok_or_else(|| ExportsError::MissingTargetFile {
            package: pkg_name.to_owned(),
            target: rel_path.to_owned(),
        })?
    } else {
        rel_path.to_owned()
    };
    classify_existing(tree, cas, pkg_name, &resolved, mode, cache, budget)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_package_import_target(
    tree: &PackageTree,
    cas: &CasStore,
    pkg_json: &PackageJson,
    pkg_name: &str,
    specifier: &str,
    mode: ResolveMode,
    cache: Option<&PackageMetaCache>,
    budget: Option<&CjsDiscoveryBudget>,
) -> Result<NpmImportTarget, ExportsError> {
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
    if let Some(bad_key) = imports_map.keys().find(|key| !key.starts_with('#')) {
        return Err(ExportsError::InvalidConfig {
            package: pkg_name.to_owned(),
            reason: format!("invalid imports key `{bad_key}`: keys must start with `#`"),
        });
    }
    let primary = primary_conditions(mode);
    let target = match resolve_map_lookup_outcome(imports_map, pkg_name, specifier, false, primary)?
    {
        TargetOutcome::Found(found) => found,
        TargetOutcome::ExplicitNull => {
            return Err(ExportsError::PackageImportNotDefined {
                package: pkg_name.to_owned(),
                specifier: specifier.to_owned(),
            });
        }
        TargetOutcome::NoMatch if mode == ResolveMode::EsmWithCjs => {
            match resolve_map_lookup_outcome(
                imports_map,
                pkg_name,
                specifier,
                false,
                REQUIRE_CONDITIONS,
            )? {
                TargetOutcome::Found(found) => found,
                TargetOutcome::ExplicitNull | TargetOutcome::NoMatch => {
                    return Err(ExportsError::PackageImportNotDefined {
                        package: pkg_name.to_owned(),
                        specifier: specifier.to_owned(),
                    });
                }
            }
        }
        TargetOutcome::NoMatch => {
            return Err(ExportsError::PackageImportNotDefined {
                package: pkg_name.to_owned(),
                specifier: specifier.to_owned(),
            });
        }
    };

    if let Some(rel) = strip_dot_slash_prefix(&target) {
        let clean = normalize_target_rel(pkg_name, &target, rel)?;
        let probe = matches!(mode, ResolveMode::CjsRequire | ResolveMode::CjsRequireEsm);
        let resolved = classify_npm_path(tree, cas, pkg_name, &clean, mode, probe, cache, budget)?;
        return Ok(NpmImportTarget::Internal(resolved));
    }
    if target.starts_with('/') || target.starts_with("../") {
        return Err(ExportsError::InvalidTarget {
            package: pkg_name.to_owned(),
            target,
            reason: "import target may not use `/` or `../`".to_owned(),
        });
    }
    let (name, subpath) =
        split_bare_package_specifier(&target).map_err(|err| ExportsError::InvalidTarget {
            package: pkg_name.to_owned(),
            target: target.clone(),
            reason: err.to_string(),
        })?;
    if !pkg_json.is_declared_dependency(name.as_str()) {
        return Err(ExportsError::InvalidTarget {
            package: pkg_name.to_owned(),
            target,
            reason: format!(
                "external `#imports` target `{name}` is not declared in dependencies/optionalDependencies/peerDependencies"
            ),
        });
    }
    Ok(NpmImportTarget::External { name, subpath })
}

pub(super) fn is_cjs_extension(rel_path: &str) -> bool {
    Path::new(rel_path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cjs"))
}

fn resolve_exports_for_mode(
    exports: &ExportsField,
    pkg_name: &str,
    subpath: Option<&str>,
    mode: ResolveMode,
) -> Result<CjsTarget, ExportsError> {
    let primary = primary_conditions(mode);
    match lookup_exports(exports, pkg_name, subpath, primary)? {
        ExportHit::Found(path) => Ok(path),
        ExportHit::Blocked => Err(not_exported(pkg_name, subpath)),
        ExportHit::Miss => {
            if mode == ResolveMode::EsmWithCjs {
                match lookup_exports(exports, pkg_name, subpath, REQUIRE_CONDITIONS)? {
                    ExportHit::Found(path) => Ok(path),
                    ExportHit::Blocked | ExportHit::Miss => Err(not_exported(pkg_name, subpath)),
                }
            } else {
                Err(not_exported(pkg_name, subpath))
            }
        }
    }
}

fn primary_conditions(mode: ResolveMode) -> &'static [&'static str] {
    match mode {
        ResolveMode::CjsRequire | ResolveMode::CjsRequireEsm => REQUIRE_CONDITIONS,
        ResolveMode::EsmOnly => ACTIVE_CONDITIONS,
        ResolveMode::EsmWithCjs => NODE_IMPORT_CONDITIONS,
    }
}

fn not_exported(pkg_name: &str, subpath: Option<&str>) -> ExportsError {
    ExportsError::PackagePathNotExported {
        package: pkg_name.to_owned(),
        subpath: match subpath {
            None => ".".to_owned(),
            Some(sub) => format!("./{sub}"),
        },
    }
}

fn lookup_exports(
    exports: &ExportsField,
    pkg_name: &str,
    subpath: Option<&str>,
    conditions: &[&str],
) -> Result<ExportHit, ExportsError> {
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
        ExportsField::Null => Ok(ExportHit::Miss),
        ExportsField::String(_) | ExportsField::Array(_) => {
            if subpath.is_some() {
                return Ok(ExportHit::Miss);
            }
            outcome_to_hit(
                resolve_target_outcome(exports, pkg_name, None, true, conditions)?,
                pkg_name,
            )
        }
        ExportsField::Object(map) => {
            if map.is_empty() {
                return Ok(ExportHit::Miss);
            }
            let has_dot_keys = map.keys().any(|key| key.starts_with('.'));
            let has_cond_keys = map.keys().any(|key| !key.starts_with('.'));
            if has_dot_keys && has_cond_keys {
                return Err(ExportsError::InvalidConfig {
                    package: pkg_name.to_owned(),
                    reason: "exports object cannot mix subpath keys and condition keys".to_owned(),
                });
            }
            let outcome = if has_dot_keys {
                resolve_map_lookup_outcome(map, pkg_name, &match_key, true, conditions)?
            } else if subpath.is_none() {
                resolve_target_outcome(exports, pkg_name, None, true, conditions)?
            } else {
                TargetOutcome::NoMatch
            };
            outcome_to_hit(outcome, pkg_name)
        }
    }
}

fn outcome_to_hit(outcome: TargetOutcome, pkg_name: &str) -> Result<ExportHit, ExportsError> {
    match outcome {
        TargetOutcome::Found(target) => {
            if target.is_empty() {
                return Err(ExportsError::InvalidTarget {
                    package: pkg_name.to_owned(),
                    target,
                    reason: "export target is empty".to_owned(),
                });
            }
            let rel =
                strip_dot_slash_prefix(&target).ok_or_else(|| ExportsError::InvalidTarget {
                    package: pkg_name.to_owned(),
                    target: target.clone(),
                    reason: "export target must start with `./`".to_owned(),
                })?;
            let (path, directory) = normalize_cjs_rel(pkg_name, &target, rel)?;
            Ok(ExportHit::Found(CjsTarget { path, directory }))
        }
        TargetOutcome::ExplicitNull => Ok(ExportHit::Blocked),
        TargetOutcome::NoMatch => Ok(ExportHit::Miss),
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_legacy_for_mode(
    tree: &PackageTree,
    cas: &CasStore,
    pkg_json: &PackageJson,
    pkg_name: &str,
    subpath: Option<&str>,
    mode: ResolveMode,
    cache: Option<&PackageMetaCache>,
    budget: Option<&CjsDiscoveryBudget>,
) -> Result<String, ExportsError> {
    if let Some(sub) = subpath {
        let clean = validate_subpath(sub).map_err(|err| ExportsError::InvalidTarget {
            package: pkg_name.to_owned(),
            target: sub.to_owned(),
            reason: err.to_string(),
        })?;
        // Legacy package subpaths (no `"exports"`) probe on both `require` and
        // `EsmWithCjs` (`import "npm:pkg/lib"` -> `lib.js`, `lib.cjs`,
        // `lib/package.json`, `lib/index.js`, `lib/index.cjs`). Relative
        // `import "./foo"` stays exact: callers pass `probe = false` to
        // [`classify_npm_path`].
        return match mode {
            ResolveMode::CjsRequire | ResolveMode::CjsRequireEsm | ResolveMode::EsmWithCjs => {
                require_probed(tree, cas, pkg_name, &clean, mode, cache, budget)
            }
            ResolveMode::EsmOnly => Ok(clean),
        };
    }

    match mode {
        ResolveMode::CjsRequire | ResolveMode::CjsRequireEsm => {
            if let Some(main) = &pkg_json.main
                && let Some(clean) = legacy_rel(pkg_name, main)?
            {
                return require_probed(tree, cas, pkg_name, &clean, mode, cache, budget);
            }
            first_existing(
                tree,
                pkg_name,
                &["index.js", "index.mjs", "index.json", "index.cjs"],
            )
        }
        ResolveMode::EsmWithCjs => {
            // Node ignores the bundler `"module"` field. Prefer `"main"` when
            // it is present (css-what). `"module"` remains only when `"main"`
            // is absent, so a module-only package still has an entry. An empty
            // `main` (`csstype`) is absent and falls through to the index probe.
            if let Some(main) = &pkg_json.main
                && let Some(clean) = legacy_rel(pkg_name, main)?
            {
                return probe_legacy_entry(tree, cas, pkg_name, &clean, mode, cache, budget);
            }
            if let Some(module_entry) = &pkg_json.module
                && let Some(clean) = legacy_rel(pkg_name, module_entry)?
            {
                return probe_legacy_entry(tree, cas, pkg_name, &clean, mode, cache, budget);
            }
            if tree.get_file("index.mjs").is_some() {
                return Ok("index.mjs".to_owned());
            }
            if tree.get_file("index.js").is_some() {
                return Ok("index.js".to_owned());
            }
            if tree.get_file("index.json").is_some() {
                return Ok("index.json".to_owned());
            }
            if tree.get_file("index.cjs").is_some() {
                return Ok("index.cjs".to_owned());
            }
            Err(ExportsError::MissingTargetFile {
                package: pkg_name.to_owned(),
                target: "index.mjs / index.js".to_owned(),
            })
        }
        ResolveMode::EsmOnly => Err(ExportsError::MissingTargetFile {
            package: pkg_name.to_owned(),
            target: "index.mjs / index.js".to_owned(),
        }),
    }
}

/// Normalizes a legacy `main` / `module` target.
///
/// `None` means the field is absent for resolution (`""`, `"."`, `"./"`), so
/// the caller probes the package index. A trailing slash is stripped and the
/// directory is probed.
fn legacy_rel(pkg_name: &str, raw: &str) -> Result<Option<String>, ExportsError> {
    if raw.is_empty() || raw == "." || raw == "./" {
        return Ok(None);
    }
    let stripped = strip_dot_slash_prefix(raw).unwrap_or(raw);
    let (path, directory) = normalize_cjs_rel(pkg_name, raw, stripped)?;
    if directory && path.is_empty() {
        return Ok(None);
    }
    Ok(Some(path))
}

/// Collapses `.` segments, consecutive slashes, and a trailing slash.
/// Rejects `..`, `node_modules`, and absolute (leading-slash) targets. An
/// empty result is the package root.
fn normalize_cjs_rel(
    pkg_name: &str,
    full_target: &str,
    rel: &str,
) -> Result<(String, bool), ExportsError> {
    let collapsed = collapse_consecutive_slashes(rel);
    // Absolute check before trimming trailing slashes: `"/"` and
    // `"///"` collapse to a body of `""` after `trim_end_matches('/')`
    // and must fail closed as absolute paths, not alias the root.
    if collapsed.starts_with('/') {
        return Err(ExportsError::InvalidTarget {
            package: pkg_name.to_owned(),
            target: full_target.to_owned(),
            reason: "target may not be an absolute path".to_owned(),
        });
    }
    let directory = collapsed.is_empty() || collapsed.ends_with('/');
    let body = collapsed.trim_end_matches('/');
    if body.is_empty() {
        return Ok((String::new(), true));
    }
    let mut parts = Vec::new();
    for segment in body.split('/') {
        if segment.is_empty() {
            continue;
        }
        if segment == "." {
            continue;
        }
        if segment == ".." || segment.eq_ignore_ascii_case("node_modules") {
            return Err(ExportsError::InvalidTarget {
                package: pkg_name.to_owned(),
                target: full_target.to_owned(),
                reason: "target contains `..` or `node_modules`".to_owned(),
            });
        }
        parts.push(segment);
    }
    if parts.is_empty() {
        return Ok((String::new(), true));
    }
    let joined = parts.join("/");
    validate_subpath(&joined).map_err(|err| ExportsError::InvalidTarget {
        package: pkg_name.to_owned(),
        target: full_target.to_owned(),
        reason: err.to_string(),
    })?;
    Ok((joined, directory))
}

fn probe_legacy_entry(
    tree: &PackageTree,
    cas: &CasStore,
    pkg_name: &str,
    rel: &str,
    mode: ResolveMode,
    cache: Option<&PackageMetaCache>,
    budget: Option<&CjsDiscoveryBudget>,
) -> Result<String, ExportsError> {
    if tree.get_file(rel).is_some() {
        return Ok(rel.to_owned());
    }
    require_probed(tree, cas, pkg_name, rel, mode, cache, budget)
}

fn require_probed(
    tree: &PackageTree,
    cas: &CasStore,
    pkg_name: &str,
    rel: &str,
    mode: ResolveMode,
    cache: Option<&PackageMetaCache>,
    budget: Option<&CjsDiscoveryBudget>,
) -> Result<String, ExportsError> {
    reject_native(pkg_name, rel, tree)?;
    probe_path(
        tree,
        cas,
        pkg_name,
        rel,
        mode,
        0,
        &mut BTreeSet::new(),
        cache,
        budget,
    )?
    .ok_or_else(|| ExportsError::MissingTargetFile {
        package: pkg_name.to_owned(),
        target: rel.to_owned(),
    })
}

fn first_existing(
    tree: &PackageTree,
    pkg_name: &str,
    candidates: &[&str],
) -> Result<String, ExportsError> {
    for candidate in candidates {
        if tree.get_file(candidate).is_some() && !tree.is_skipped_native(candidate) {
            return Ok((*candidate).to_owned());
        }
    }
    Err(ExportsError::MissingTargetFile {
        package: pkg_name.to_owned(),
        target: candidates.join(" / "),
    })
}

#[allow(clippy::too_many_arguments)]
fn probe_path(
    tree: &PackageTree,
    cas: &CasStore,
    pkg_name: &str,
    rel: &str,
    mode: ResolveMode,
    depth: u8,
    seen_pkg_json: &mut BTreeSet<String>,
    cache: Option<&PackageMetaCache>,
    budget: Option<&CjsDiscoveryBudget>,
) -> Result<Option<String>, ExportsError> {
    if depth > MAX_PROBE_DEPTH {
        return Ok(None);
    }
    if is_node_extension(rel) || tree.is_skipped_native(rel) {
        return Err(ExportsError::ExcludedNativeBinary {
            package: pkg_name.to_owned(),
            target: rel.to_owned(),
        });
    }
    if !rel.is_empty() && tree.get_file(rel).is_some() {
        return Ok(Some(rel.to_owned()));
    }
    if !rel.is_empty() {
        for suffix in [".js", ".json", ".cjs"] {
            let candidate = format!("{rel}{suffix}");
            if tree.get_file(&candidate).is_some() && !tree.is_skipped_native(&candidate) {
                return Ok(Some(candidate));
            }
        }
    }

    let pkg_json_path = if rel.is_empty() {
        "package.json".to_owned()
    } else {
        format!("{rel}/package.json")
    };
    if seen_pkg_json.insert(pkg_json_path.clone())
        && let Some(entry) = tree.get_file(&pkg_json_path)
    {
        let parsed = load_package_json_cached(cas, pkg_name, &pkg_json_path, entry, cache, budget)?;
        if let Some(nested) = nested_entry(&parsed, mode) {
            let joined = join_package_rel(pkg_name, rel, nested)?;
            if let Some(found) = probe_path(
                tree,
                cas,
                pkg_name,
                &joined,
                mode,
                depth + 1,
                seen_pkg_json,
                cache,
                budget,
            )? {
                return Ok(Some(found));
            }
        }
    }

    let index_names = ["index.js", "index.mjs", "index.json", "index.cjs"];
    for name in index_names {
        let candidate = if rel.is_empty() {
            name.to_owned()
        } else {
            format!("{rel}/{name}")
        };
        if tree.get_file(&candidate).is_some() && !tree.is_skipped_native(&candidate) {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

fn nested_entry(pkg_json: &PackageJson, mode: ResolveMode) -> Option<&str> {
    match mode {
        ResolveMode::CjsRequire | ResolveMode::CjsRequireEsm => pkg_json.main.as_deref(),
        ResolveMode::EsmWithCjs => pkg_json.main.as_deref().or(pkg_json.module.as_deref()),
        ResolveMode::EsmOnly => None,
    }
}

fn join_package_rel(pkg_name: &str, base_dir: &str, raw: &str) -> Result<String, ExportsError> {
    if raw.is_empty()
        || raw.contains('\0')
        || raw.contains('\\')
        || raw.contains(':')
        || raw.starts_with('/')
        || has_windows_drive_prefix(raw)
    {
        return Err(ExportsError::InvalidTarget {
            package: pkg_name.to_owned(),
            target: raw.to_owned(),
            reason: "directory package.json entry must be a relative path inside the package"
                .to_owned(),
        });
    }
    let stripped = strip_dot_slash_prefix(raw).unwrap_or(raw);
    let mut parts: Vec<&str> = if base_dir.is_empty() {
        Vec::new()
    } else {
        base_dir.split('/').collect()
    };
    for segment in stripped.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            if parts.pop().is_none() {
                return Err(ExportsError::InvalidTarget {
                    package: pkg_name.to_owned(),
                    target: raw.to_owned(),
                    reason: "directory package.json entry escaped the package root".to_owned(),
                });
            }
            continue;
        }
        if segment.eq_ignore_ascii_case("node_modules") {
            return Err(ExportsError::InvalidTarget {
                package: pkg_name.to_owned(),
                target: raw.to_owned(),
                reason: "`node_modules` path segments are forbidden".to_owned(),
            });
        }
        parts.push(segment);
    }
    if parts.is_empty() {
        return Err(ExportsError::InvalidTarget {
            package: pkg_name.to_owned(),
            target: raw.to_owned(),
            reason: "directory package.json entry resolved to the package root".to_owned(),
        });
    }
    let joined = parts.join("/");
    validate_subpath(&joined).map_err(|err| ExportsError::InvalidTarget {
        package: pkg_name.to_owned(),
        target: raw.to_owned(),
        reason: err.to_string(),
    })
}

fn classify_existing(
    tree: &PackageTree,
    cas: &CasStore,
    pkg_name: &str,
    rel_path: &str,
    mode: ResolveMode,
    cache: Option<&PackageMetaCache>,
    budget: Option<&CjsDiscoveryBudget>,
) -> Result<ResolvedNpmTarget, ExportsError> {
    reject_native(pkg_name, rel_path, tree)?;
    let entry = tree
        .get_file(rel_path)
        .ok_or_else(|| ExportsError::MissingTargetFile {
            package: pkg_name.to_owned(),
            target: rel_path.to_owned(),
        })?;
    let package_type = super::ExportsResolver::nearest_package_type_cached(
        tree, cas, pkg_name, rel_path, cache, budget,
    )?;
    let load_kind = npm_load_kind(Path::new(rel_path), package_type).map_err(|reason| {
        ExportsError::UnsupportedModuleFormat {
            package: pkg_name.to_owned(),
            path: rel_path.to_owned(),
            reason,
        }
    })?;
    if mode == ResolveMode::CjsRequire && matches!(load_kind, NpmLoadKind::Esm(_)) {
        return Err(ExportsError::RequireEsm {
            package: pkg_name.to_owned(),
            path: rel_path.to_owned(),
        });
    }
    Ok(ResolvedNpmTarget {
        rel_path: rel_path.to_owned(),
        load_kind,
        package_type,
        is_cjs_extension: is_cjs_extension(rel_path),
        sha256: entry.sha256.clone(),
        size: entry.size,
    })
}

fn reject_native(pkg_name: &str, rel_path: &str, tree: &PackageTree) -> Result<(), ExportsError> {
    if is_node_extension(rel_path) || tree.is_skipped_native(rel_path) {
        return Err(ExportsError::ExcludedNativeBinary {
            package: pkg_name.to_owned(),
            target: rel_path.to_owned(),
        });
    }
    Ok(())
}

fn is_node_extension(rel_path: &str) -> bool {
    Path::new(rel_path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("node"))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Unit test category: boundary checks for CJS target normalization.
    // `"/"`/`"///"` are absolute paths and fail closed; they must not
    // trim down to the empty package-root result.
    #[test]
    fn normalize_cjs_rel_rejects_slash_only_absolute_targets() {
        for bad in ["/", "///", "/index.js", "//index.js"] {
            let err = normalize_cjs_rel("demo", bad, bad)
                .expect_err(&format!("`{bad}` must be rejected as absolute"));
            assert!(err.to_string().contains("absolute"), "`{bad}` => {err}");
        }
        // The empty/root and ordinary relative forms keep working.
        assert_eq!(
            normalize_cjs_rel("demo", "", "").unwrap(),
            (String::new(), true)
        );
        assert_eq!(
            normalize_cjs_rel("demo", "./index.js", "index.js").unwrap(),
            ("index.js".to_owned(), false)
        );
        assert_eq!(
            normalize_cjs_rel("demo", "dir/", "dir/").unwrap(),
            ("dir".to_owned(), true)
        );
        // Via the legacy `main`/`module` entry wrapper as well.
        assert!(legacy_rel("demo", "/").is_err());
        assert!(legacy_rel("demo", "///").is_err());
        assert_eq!(
            legacy_rel("demo", "./index.js").unwrap(),
            Some("index.js".to_owned())
        );
    }
}
