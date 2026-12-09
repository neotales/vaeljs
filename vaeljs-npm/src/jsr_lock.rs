//! Offline lookup of a pinned `jsr:` package in `vael.lock` and the CAS.
//!
//! Loaders call this when remote loading is off, and before a registry fetch
//! when a pin already verifies. Module identity stays the canonical
//! `https://jsr.io/...` URL. This module does not construct a remote client.

use std::path::{Path, PathBuf};

use url::Url;
use vaeljs_remote::jsr::{
    self, ModuleKey, PackageId, PackageVersion, SemVerVersion as Version, Specifier,
    canonical_url_for, parse_module_url,
};

use crate::cas::{CasError, CasStore};
use crate::lockfile::{LOCKFILE_NAME, LockedJsrPackage, Lockfile};
use crate::specifier::NpmSpecifier;

/// Diagnostic for a `jsr:` import that is not pinned while remote loading is off.
pub const MISSING_PIN_MESSAGE: &str = "not in vael.lock; run vjs install or pass --allow-remote";

/// A pinned JSR module resolved to its canonical registry URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockedJsrModule {
    /// `vael.lock` package key, `@scope/name@version`.
    pub package_key: String,
    /// Leading-`/` manifest path.
    pub path: String,
    /// Canonical `https://jsr.io/@scope/name/version/file` URL.
    pub canonical_url: String,
}

/// How a locked JSR module imported another specifier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LockedJsrImport {
    /// Another pinned JSR module.
    Jsr(LockedJsrModule),
    /// An npm package pin. The value is an exact `npm:` specifier.
    Npm(String),
    /// A `node:` built-in. Not a package.
    Node,
}

/// A locked JSR lookup failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum LockedJsrError {
    /// No matching pin.
    #[error("{MISSING_PIN_MESSAGE}")]
    MissingPin,
    /// CAS bytes do not match the pin. Do not accept them.
    #[error("{0}")]
    Integrity(String),
    /// The pin names a file the CAS does not have.
    #[error("{0}")]
    Absent(String),
    /// The specifier or lockfile entry is unusable.
    #[error("{0}")]
    Other(String),
}

/// Resolves a top-level `jsr:` specifier against `lockfile`.
///
/// An exact version uses the package map directly, so
/// `jsr:@scope/name@1.0.13` works even when the specifier map recorded a caret
/// range. A range uses `jsr.specifiers`.
pub fn resolve_locked_specifier(
    lockfile: &Lockfile,
    specifier: &str,
) -> Result<LockedJsrModule, LockedJsrError> {
    let spec =
        Specifier::parse(specifier).map_err(|error| LockedJsrError::Other(error.to_string()))?;
    let pkg_key = lookup_root_pin(lockfile, &spec)?;
    module_from_pin(lockfile, &pkg_key, &spec.export_key())
}

/// Resolves an import issued by an already pinned JSR module.
///
/// Relative specifiers stay inside that package's locked file map. `jsr:` and
/// `npm:` specifiers use the parent's `dependencies` pins. `node:` is ignored
/// as a package. Every other scheme fails closed.
pub fn resolve_locked_import(
    lockfile: &Lockfile,
    referrer_url: &str,
    specifier: &str,
) -> Result<LockedJsrImport, LockedJsrError> {
    if specifier.starts_with("node:") {
        return Ok(LockedJsrImport::Node);
    }
    if jsr::is_relative_reference(specifier) {
        let module = resolve_locked_relative(lockfile, referrer_url, specifier)?;
        return Ok(LockedJsrImport::Jsr(module));
    }
    if specifier.starts_with("jsr:") {
        let module = resolve_locked_dependency(lockfile, referrer_url, specifier)?;
        return Ok(LockedJsrImport::Jsr(module));
    }
    if specifier.starts_with("npm:") {
        let npm = locked_npm_specifier(lockfile, referrer_url, specifier)?;
        return Ok(LockedJsrImport::Npm(npm));
    }
    Err(LockedJsrError::Other(format!(
        "a locked JSR module cannot import `{specifier}`"
    )))
}

/// Reads a canonical JSR module URL from the CAS, re-checking size and SHA-256.
pub fn load_locked_url(
    lockfile: &Lockfile,
    cas: &CasStore,
    url: &str,
) -> Result<Vec<u8>, LockedJsrError> {
    let parsed = Url::parse(url)
        .map_err(|_| LockedJsrError::Other("the module URL is not valid".to_owned()))?;
    let Some(module) = parse_module_url(&parsed).map_err(LockedJsrError::Other)? else {
        return Err(LockedJsrError::Other(
            "the module URL is not a canonical JSR module".to_owned(),
        ));
    };
    let pkg_key = format!("{}@{}", module.id.package, module.id.version);
    let package = lockfile
        .jsr
        .packages
        .get(&pkg_key)
        .ok_or(LockedJsrError::MissingPin)?;
    let file = package.files.get(&module.path).ok_or_else(|| {
        LockedJsrError::Other(format!(
            "`{}` is not in the locked file map for `{pkg_key}`",
            module.path
        ))
    })?;
    match cas.read_verified(&file.sha256, file.size) {
        Ok(bytes) => Ok(bytes),
        Err(CasError::NotFound { digest }) => Err(LockedJsrError::Absent(format!(
            "CAS object `sha256:{digest}` is not in the cache"
        ))),
        Err(CasError::IntegrityMismatch { expected, actual }) => Err(LockedJsrError::Integrity(
            format!("CAS SHA-256 integrity mismatch: expected {expected}, got {actual}"),
        )),
        Err(CasError::SizeMismatch { expected, actual }) => Err(LockedJsrError::Integrity(
            format!("CAS size mismatch: expected {expected} bytes, got {actual} bytes"),
        )),
        Err(error) => Err(LockedJsrError::Integrity(error.to_string())),
    }
}

/// Walks upward at most 64 directories for a regular `vael.lock`.
///
/// A symlink lockfile fails closed. Absence is `Ok(None)`.
pub fn read_lockfile_near(start: &Path) -> Result<Option<(PathBuf, Lockfile)>, String> {
    let mut current = start.to_path_buf();
    for _ in 0..64 {
        let candidate = current.join(LOCKFILE_NAME);
        match std::fs::symlink_metadata(&candidate) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err("refusing to read a symlinked vael.lock".to_owned());
            }
            Ok(_) => {
                let lockfile =
                    Lockfile::read_from_path(&candidate).map_err(|error| error.to_string())?;
                return Ok(Some((current, lockfile)));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
        if !current.pop() {
            break;
        }
    }
    Ok(None)
}

fn lookup_root_pin(lockfile: &Lockfile, spec: &Specifier) -> Result<String, LockedJsrError> {
    if let Some(exact) = &spec.constraint.exact {
        let key = format!("{}@{exact}", spec.package);
        if lockfile.jsr.packages.contains_key(&key) {
            return Ok(key);
        }
    }
    if let Some(raw) = &spec.constraint.raw {
        let spec_key = format!("{}@{raw}", spec.package);
        if let Some(key) = lockfile.jsr.specifiers.get(&spec_key) {
            return Ok(key.clone());
        }
    }
    Err(LockedJsrError::MissingPin)
}

fn module_from_pin(
    lockfile: &Lockfile,
    pkg_key: &str,
    export_key: &str,
) -> Result<LockedJsrModule, LockedJsrError> {
    let package = lockfile
        .jsr
        .packages
        .get(pkg_key)
        .ok_or(LockedJsrError::MissingPin)?;
    let path = export_path(package, export_key)?;
    let canonical_url = canonical_for(pkg_key, &path)?;
    Ok(LockedJsrModule {
        package_key: pkg_key.to_owned(),
        path,
        canonical_url,
    })
}

fn resolve_locked_relative(
    lockfile: &Lockfile,
    referrer_url: &str,
    specifier: &str,
) -> Result<LockedJsrModule, LockedJsrError> {
    let referrer = Url::parse(referrer_url)
        .map_err(|_| LockedJsrError::Other("the referrer is not a URL".to_owned()))?;
    let Some(module) = parse_module_url(&referrer).map_err(LockedJsrError::Other)? else {
        return Err(LockedJsrError::Other(
            "the referrer is not a JSR module URL".to_owned(),
        ));
    };
    let path = jsr::resolve_relative_manifest_path(&module.path, specifier)
        .map_err(LockedJsrError::Other)?;
    let pkg_key = format!("{}@{}", module.id.package, module.id.version);
    let package = lockfile
        .jsr
        .packages
        .get(&pkg_key)
        .ok_or(LockedJsrError::MissingPin)?;
    if !package.files.contains_key(&path) {
        return Err(LockedJsrError::Other(format!(
            "`{path}` is not in the locked file map for `{pkg_key}`"
        )));
    }
    let canonical_url = canonical_for(&pkg_key, &path)?;
    Ok(LockedJsrModule {
        package_key: pkg_key,
        path,
        canonical_url,
    })
}

fn resolve_locked_dependency(
    lockfile: &Lockfile,
    referrer_url: &str,
    specifier: &str,
) -> Result<LockedJsrModule, LockedJsrError> {
    let parent_key = package_key_from_url(referrer_url)?;
    let parent = lockfile
        .jsr
        .packages
        .get(&parent_key)
        .ok_or(LockedJsrError::MissingPin)?;
    let spec =
        Specifier::parse(specifier).map_err(|error| LockedJsrError::Other(error.to_string()))?;
    let name = spec.package.to_string();
    let pin = parent
        .dependencies
        .jsr
        .get(&name)
        .ok_or(LockedJsrError::MissingPin)?;
    let pinned = lockfile
        .jsr
        .packages
        .get(pin)
        .ok_or(LockedJsrError::MissingPin)?;
    if !range_matches(&spec, &pinned.version)? {
        return Err(LockedJsrError::Other(format!(
            "pinned `{pin}` does not satisfy `{specifier}`"
        )));
    }
    module_from_pin(lockfile, pin, &spec.export_key())
}

fn locked_npm_specifier(
    lockfile: &Lockfile,
    referrer_url: &str,
    specifier: &str,
) -> Result<String, LockedJsrError> {
    let parent_key = package_key_from_url(referrer_url)?;
    let parent = lockfile
        .jsr
        .packages
        .get(&parent_key)
        .ok_or(LockedJsrError::MissingPin)?;
    let spec = NpmSpecifier::parse(specifier).map_err(|error| {
        LockedJsrError::Other(format!("invalid npm: import from a JSR package: {error}"))
    })?;
    let name = spec.name().to_string();
    let pin = parent
        .dependencies
        .npm
        .get(&name)
        .ok_or(LockedJsrError::MissingPin)?;
    let version = pin
        .rsplit_once('@')
        .map(|(_, version)| version.split('~').next().unwrap_or(version))
        .ok_or_else(|| LockedJsrError::Other(format!("npm pin `{pin}` has no version")))?;
    let mut rewritten = format!("npm:{name}@{version}");
    if let Some(subpath) = spec.subpath() {
        rewritten.push('/');
        rewritten.push_str(subpath);
    }
    Ok(rewritten)
}

fn package_key_from_url(url: &str) -> Result<String, LockedJsrError> {
    let parsed = Url::parse(url)
        .map_err(|_| LockedJsrError::Other("the referrer is not a URL".to_owned()))?;
    let Some(module) = parse_module_url(&parsed).map_err(LockedJsrError::Other)? else {
        return Err(LockedJsrError::Other(
            "the referrer is not a JSR module URL".to_owned(),
        ));
    };
    Ok(format!("{}@{}", module.id.package, module.id.version))
}

fn range_matches(spec: &Specifier, pinned_version: &str) -> Result<bool, LockedJsrError> {
    let version = Version::parse(pinned_version).map_err(|_| {
        LockedJsrError::Other(format!(
            "pinned version `{pinned_version}` is not valid SemVer"
        ))
    })?;
    if let Some(exact) = &spec.constraint.exact {
        return Ok(exact == &version);
    }
    Ok(spec.constraint.req.matches(&version))
}

fn export_path(package: &LockedJsrPackage, export_key: &str) -> Result<String, LockedJsrError> {
    let target = package.exports.get(export_key).ok_or_else(|| {
        LockedJsrError::Other(format!("the locked package has no export `{export_key}`"))
    })?;
    let Some(rest) = target.strip_prefix("./") else {
        return Err(LockedJsrError::Other(format!(
            "export `{export_key}` has invalid target `{target}`"
        )));
    };
    let path = format!("/{rest}");
    if !package.files.contains_key(&path) {
        return Err(LockedJsrError::Other(format!(
            "export `{export_key}` points to `{path}`, which is not pinned"
        )));
    }
    Ok(path)
}

fn canonical_for(pkg_key: &str, path: &str) -> Result<String, LockedJsrError> {
    let (package, version_text) = split_package_key(pkg_key)?;
    let version = Version::parse(version_text)
        .map_err(|_| LockedJsrError::Other(format!("`{version_text}` is not a valid version")))?;
    let url = canonical_url_for(&ModuleKey {
        id: PackageVersion { package, version },
        path: path.to_owned(),
    })
    .map_err(LockedJsrError::Other)?;
    Ok(url.to_string())
}

fn split_package_key(pkg_key: &str) -> Result<(PackageId, &str), LockedJsrError> {
    let Some(rest) = pkg_key.strip_prefix('@') else {
        return Err(LockedJsrError::Other(format!(
            "JSR package key `{pkg_key}` is not scoped"
        )));
    };
    let Some((scope, name_and_version)) = rest.split_once('/') else {
        return Err(LockedJsrError::Other(format!(
            "JSR package key `{pkg_key}` is not scoped"
        )));
    };
    let Some((name, version)) = name_and_version.rsplit_once('@') else {
        return Err(LockedJsrError::Other(format!(
            "JSR package key `{pkg_key}` has no version"
        )));
    };
    let package = PackageId::new(scope, name).map_err(LockedJsrError::Other)?;
    Ok((package, version))
}

/// Returns whether `url` is a canonical `jsr.io` module URL.
pub fn is_jsr_module_url(url: &str) -> bool {
    Url::parse(url)
        .ok()
        .and_then(|url| parse_module_url(&url).ok().flatten())
        .is_some()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{LockedJsrImport, resolve_locked_import};
    use crate::lockfile::{LockedEcosystemDependencies, LockedJsrPackage, Lockfile};
    use crate::specifier::NpmSpecifier;

    #[test]
    fn locked_npm_import_keeps_subpath() {
        let mut lockfile = Lockfile::new();
        let mut npm = BTreeMap::new();
        npm.insert("left-pad".to_owned(), "left-pad@1.0.0".to_owned());
        lockfile.jsr.packages.insert(
            "@std/assert@1.0.13".to_owned(),
            LockedJsrPackage {
                version: "1.0.13".to_owned(),
                meta_sha256: "a".repeat(64),
                version_meta_sha256: "b".repeat(64),
                exports: BTreeMap::new(),
                files: BTreeMap::new(),
                dependencies: LockedEcosystemDependencies {
                    jsr: BTreeMap::new(),
                    npm,
                },
            },
        );
        let resolved = resolve_locked_import(
            &lockfile,
            "https://jsr.io/@std/assert/1.0.13/mod.ts",
            "npm:left-pad@^1.0.0/subpath.js",
        )
        .expect("pinned npm import");
        let LockedJsrImport::Npm(specifier) = resolved else {
            panic!("expected an npm import, got {resolved:?}");
        };
        assert_eq!(specifier, "npm:left-pad@1.0.0/subpath.js");
        assert_ne!(specifier, "npm:left-pad@1.0.0");
        let parsed = NpmSpecifier::parse(&specifier).expect("rewritten specifier");
        assert_eq!(parsed.subpath(), Some("subpath.js"));
    }
}
