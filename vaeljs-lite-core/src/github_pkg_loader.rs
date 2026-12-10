//! Offline loader for package-form `github:` imports.
//!
//! The loader mints `github-pkg://` URLs. User source that imports that scheme
//! is rejected. File-form `gh:` / `github:` stays on the raw GitHub path and is
//! not aliased here. A missing pin is fetched only when the caller passes a
//! remote client and fetch is allowed.

use std::path::{Path, PathBuf};

use url::Url;
use vaeljs_module_policy::{ModuleFormat, PackageType, package_module_format};
use vaeljs_npm::GithubPackageSpecifier;
use vaeljs_npm::{
    CasStore, GithubPkgImport, Lockfile, classify_github_pkg_import, parse_github_pkg_url,
    read_locked_github_file, resolve_github_package_for_runtime, resolve_locked_github_import,
};
use vaeljs_remote::RemoteClient;

const LOCKFILE_NAME: &str = "vael.lock";
const MAX_WALK: usize = 64;

/// Resolves a locked package-form import to a `github-pkg://` URL.
///
/// When `allow_fetch` is set, a missing pin is fetched through
/// [`vaeljs_npm::RemoteGithubClient`], stored in the CAS, and persisted as a v2
/// lockfile. Frozen, offline, and remote-off callers pass `allow_fetch: false`.
pub(crate) fn resolve_package(
    package: &GithubPackageSpecifier,
    subpath: Option<&str>,
    manifest_root: Option<&Path>,
    referrer: &str,
    cache_root: Option<&Path>,
    client: Option<&RemoteClient>,
    allow_fetch: bool,
) -> Result<Url, String> {
    if allow_fetch {
        let cache_root =
            cache_root.ok_or_else(|| "no CAS cache directory is configured".to_owned())?;
        let lock_path = lockfile_write_path(manifest_root, referrer)?.ok_or_else(|| {
            "github package is not in vael.lock; run vjs install or pass --allow-remote".to_owned()
        })?;
        let cas = CasStore::new(cache_root);
        let raw =
            resolve_github_package_for_runtime(client, &cas, &lock_path, package, subpath, true)?;
        return Url::parse(&raw).map_err(|err| err.to_string());
    }
    let lockfile = read_project_lockfile(manifest_root, referrer)?;
    let raw = resolve_locked_github_import(&lockfile, package, subpath)?;
    Url::parse(&raw).map_err(|err| err.to_string())
}

/// Classifies an import issued by a locked `github-pkg://` module.
pub(crate) fn classify_import(
    specifier: &str,
    referrer: &str,
    manifest_root: Option<&Path>,
) -> Result<GithubPkgImport, String> {
    let lockfile = read_project_lockfile(manifest_root, referrer)?;
    classify_github_pkg_import(&lockfile, referrer, specifier)
}

fn lockfile_write_path(
    manifest_root: Option<&Path>,
    referrer: &str,
) -> Result<Option<PathBuf>, String> {
    if let Some(root) = manifest_root {
        if let Some(workspace) = workspace_root(root)? {
            return Ok(Some(workspace.join(LOCKFILE_NAME)));
        }
        return Ok(Some(root.join(LOCKFILE_NAME)));
    }
    if let Some(start) = referrer_dir(referrer)
        && let Some(workspace) = workspace_root(&start)?
    {
        return Ok(Some(workspace.join(LOCKFILE_NAME)));
    }
    find_lockfile(None, referrer)
}

/// Reads one locked file without an ECMAScript classification.
pub(crate) fn read_verified_bytes(
    url: &Url,
    cache_root: &Path,
    manifest_root: Option<&Path>,
) -> Result<Vec<u8>, String> {
    let lockfile = read_project_lockfile(manifest_root, url.as_str())?;
    let cas = CasStore::new(cache_root);
    read_locked_github_file(&cas, &lockfile, url.as_str())
}

/// Loads and verifies one locked file. Remote fetching is not available here.
pub(crate) fn load_verified(
    url: &Url,
    cache_root: &Path,
    manifest_root: Option<&Path>,
) -> Result<(Vec<u8>, ModuleFormat), String> {
    let lockfile = read_project_lockfile(manifest_root, url.as_str())?;
    let cas = CasStore::new(cache_root);
    let bytes = read_locked_github_file(&cas, &lockfile, url.as_str())?;
    let parsed = parse_github_pkg_url(url.as_str())?;
    let format = package_module_format(Path::new(&parsed.path), PackageType::Module)?;
    Ok((bytes, format))
}

fn read_project_lockfile(manifest_root: Option<&Path>, referrer: &str) -> Result<Lockfile, String> {
    let path = find_lockfile(manifest_root, referrer)?.ok_or_else(|| {
        "github package is not in vael.lock; run vjs install or pass --allow-remote".to_owned()
    })?;
    Lockfile::read_from_path(&path).map_err(|err| err.to_string())
}

/// Workspace root when `start` is inside a `vael.jsonc` workspace.
///
/// A load failure is not absence: callers must not walk past a broken workspace
/// into an ancestor lock.
fn workspace_root(start: &Path) -> Result<Option<PathBuf>, String> {
    vaeljs_npm::workspace_lock_dir(start).map_err(|err| err.to_string())
}

fn find_lockfile(manifest_root: Option<&Path>, referrer: &str) -> Result<Option<PathBuf>, String> {
    if let Some(root) = manifest_root {
        if let Some(workspace) = workspace_root(root)? {
            let candidate = workspace.join(LOCKFILE_NAME);
            // A missing root lock is absence, not a walk outside the workspace.
            return Ok(candidate.is_file().then_some(candidate));
        }
        let candidate = root.join(LOCKFILE_NAME);
        if candidate.is_file() {
            return Ok(Some(candidate));
        }
    }
    if let Some(start) = referrer_dir(referrer)
        && let Some(workspace) = workspace_root(&start)?
    {
        let candidate = workspace.join(LOCKFILE_NAME);
        return Ok(candidate.is_file().then_some(candidate));
    }
    let Some(start) = referrer_dir(referrer) else {
        return Ok(None);
    };
    let mut dir = start.as_path();
    for _ in 0..MAX_WALK {
        let candidate = dir.join(LOCKFILE_NAME);
        if candidate.is_file() {
            return Ok(Some(candidate));
        }
        let Some(parent) = dir.parent() else {
            break;
        };
        dir = parent;
    }
    Ok(None)
}

/// Directory of a local module referrer, if it names a filesystem path.
///
/// Accepts `file:` URLs and raw OS paths, including Windows drive and verbatim
/// paths. Non-file schemes (`https:`, `http:`, `npm:`, `github-pkg:`, `jsr:`,
/// `vael:`, `node:`) and an empty referrer are not filesystem locations.
fn referrer_dir(referrer: &str) -> Option<PathBuf> {
    crate::npm_loader::local_referrer_dir(referrer).ok()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::referrer_dir;

    #[test]
    fn referrer_dir_accepts_raw_paths_and_rejects_non_file_schemes() {
        assert_eq!(
            referrer_dir("/foo/bar.js").as_deref(),
            Some(Path::new("/foo"))
        );
        assert_eq!(referrer_dir("./bar.js").as_deref(), Some(Path::new(".")));
        assert!(referrer_dir(r"\\?\C:\Users\app\direct.js").is_some());
        assert!(referrer_dir(r"C:\Users\app\direct.js").is_some());
        assert!(referrer_dir("C:/Users/app/direct.js").is_some());
        for referrer in [
            "",
            "https://example.com/a.js",
            "http://example.com/a.js",
            "npm://registry.npmjs.org/pkg",
            "github-pkg://acme/widgets/mod.ts",
            "jsr:@std/assert",
            "jsr:@scope/pkg",
            "vael:fs",
            "node:fs",
        ] {
            assert!(referrer_dir(referrer).is_none(), "{referrer}");
        }
    }

    #[test]
    fn referrer_dir_maps_file_urls_this_os_can_open() {
        let referrer = "file:///tmp/app/direct.js";
        let url = url::Url::parse(referrer).unwrap();
        match url.to_file_path() {
            Ok(path) => assert_eq!(referrer_dir(referrer).as_deref(), path.parent()),
            Err(()) => assert!(referrer_dir(referrer).is_none()),
        }
    }

    #[cfg(windows)]
    #[test]
    fn referrer_dir_splits_windows_drive_and_verbatim_paths() {
        assert_eq!(
            referrer_dir(r"C:\Users\app\direct.js").as_deref(),
            Some(Path::new(r"C:\Users\app"))
        );
        assert_eq!(
            referrer_dir(r"\\?\C:\Users\app\direct.js").as_deref(),
            Some(Path::new(r"\\?\C:\Users\app"))
        );
    }
}
