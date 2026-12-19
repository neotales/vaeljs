#![forbid(unsafe_code)]
//! Engine-independent `npm:` package resolution, verification, and virtual
//! graph core for `vaeljs`.
//!
//! This crate has zero JavaScript engine dependencies (`deno_core`, `deno_ast`,
//! `v8`, and `rquickjs` are absent) and is offline by default (`default = []`).
//! Enabling the optional `network` feature activates `RemoteNpmRegistry::new`
//! via `vaeljs-remote/network`.
//!
//! # Key Guarantees
//!
//! - **Zero `node_modules`:** Resolved modules receive peer-context-isolated
//!   virtual `npm://<registry_host>/<pkg>/<version>/<ctx>/<rel_path>` URLs.
//! - **Content-verified CAS execution:** Extracted files live in immutable
//!   `cas/sha256/<aa>/<bb>/<digest>` (`0444`) and are verified on every read
//!   with `O_NOFOLLOW` + exact byte length + SHA-256 before returning bytes.
//! - **Zero auto-install scripts:** Lifecycle hooks (`preinstall`, `install`,
//!   `postinstall`, etc.) are audited into [`ScriptAudit`] and never executed;
//!   native `.node`/`.dll`/`.so`/`.dylib` binaries are excluded from CAS.
//! - **ESM by default:** [`exports::ACTIVE_CONDITIONS`] stay `["vael", "import",
//!   "default"]` in manifest key order (`--no-npm-cjs` does not consult
//!   `"node"`). Confined CJS import uses [`exports::NODE_IMPORT_CONDITIONS`]
//!   (`["vael", "node", "import", "default"]`) and prefers `"main"` over the
//!   bundler `"module"` field. The WinterTC runtime condition `"vael"` is active
//!   in every [`ResolveMode`].
//!   [`ResolveMode::EsmOnly`] still classifies every file with
//!   [`vaeljs_module_policy::package_module_format`]. Confined CommonJS is a
//!   separate [`ResolveMode`] and never reads the host filesystem. On
//!   `CjsRequire`, bare Node built-in names take precedence over a declared
//!   dependency of the same name (Node and spec §4.2). On `npm://` ESM `import`,
//!   declared package dependencies take precedence over bare Node names.
//!
//! # Example
//!
//! ```
//! use vaeljs_npm::{NpmSpecifier, PackageJson, VersionConstraint};
//!
//! let spec = NpmSpecifier::parse("npm:@scope/pkg@^1.2.3/sub.mjs").unwrap();
//! assert_eq!(spec.name().as_str(), "@scope/pkg");
//! assert_eq!(spec.subpath(), Some("sub.mjs"));
//! assert!(matches!(spec.constraint().unwrap(), VersionConstraint::Range(_)));
//!
//! let pkg = PackageJson::parse_str(r#"{"name":"demo","type":"module","exports":"./index.js"}"#).unwrap();
//! assert!(pkg.ignored_lifecycle_scripts().is_empty());
//! ```

pub mod cas;
pub mod exports;
pub mod github_install;
pub mod install;
pub mod jsr_install;
pub mod jsr_lock;
mod lifecycle;
pub mod lockfile;
pub mod npmrc;
pub mod package_json;
pub mod resolver;
pub mod semver;
pub mod specifier;
pub mod tarball;
pub mod virtual_fs;
pub(crate) mod workspace_install;

/// Fixtures for workspace tests; not part of the supported resolver API.
#[cfg(feature = "test-support")]
pub mod test_support {
    pub use crate::resolver::test_support::with_small_package_meta_cache;
}

pub use semver as npm_semver;

pub use cas::{CasDigest, CasError, CasStore, sha256_hex};
pub use exports::{
    ACTIVE_CONDITIONS, CjsDiscoveryBudget, ExportsError, ExportsResolver,
    MAX_CJS_DISCOVERY_METADATA_BYTES, NODE_IMPORT_CONDITIONS, NpmImportTarget, PackageImportTarget,
    REQUIRE_CONDITIONS, ResolveMode, ResolvedNpmTarget, ResolvedPackageFile,
};
pub use github_install::{
    FetchedGithubPackage, GithubArchiveIngestor, GithubPackageClient, GithubPkgImport,
    ParsedGithubPkgUrl, PreparedGithubPackage, RemoteGithubClient, classify_github_pkg_import,
    github_pkg_url, is_import_key, parse_github_pkg_url, prepare_github_package,
    read_locked_github_file, resolve_github_package_for_runtime, resolve_github_pkg_relative,
    resolve_locked_github_import, scan_static_specifiers,
};
pub use install::{
    AddOptions, InstallFailure, InstallOptions, InstallReport, add_packages,
    add_packages_with_clients, add_packages_with_clients_and_policy, add_packages_with_github,
    add_packages_with_jsr, install_project, install_project_with_clients,
    install_project_with_clients_and_policy, install_project_with_github, install_project_with_jsr,
};
pub use jsr_install::{
    JsrFetchError, JsrRegistry, JsrRequest, JsrResolveOutput, PendingNpmLink, RemoteJsrRegistry,
    ResolvedJsrAdd, link_npm_dependencies, resolve_jsr_graph,
};
pub use jsr_lock::{
    LockedJsrError, LockedJsrImport, LockedJsrModule, MISSING_PIN_MESSAGE, is_jsr_module_url,
    load_locked_url, read_lockfile_near, resolve_locked_import, resolve_locked_specifier,
};
pub use lifecycle::{LifecycleArgs, LifecyclePolicy};
pub use lockfile::{
    LOCKFILE_NAME, LOCKFILE_VERSION, LOCKFILE_VERSION_V1, LOCKFILE_VERSION_V2,
    LockedEcosystemDependencies, LockedFile, LockedGithubPackage, LockedGithubSection,
    LockedJsrPackage, LockedJsrSection, LockedPackage, Lockfile, LockfileError, MAX_LOCKFILE_BYTES,
};
pub use npmrc::{MAX_NPMRC_BYTES, NpmrcConfig, NpmrcError, RedactedSecret, RegistryAuth};
pub use package_json::{
    ExportsField, LIFECYCLE_SCRIPT_HOOKS, MAX_PACKAGE_JSON_BYTES, PackageJson, PackageJsonError,
    PeerDependencyMeta, ScriptAudit, TargetPlatform,
};
pub use resolver::{
    DEFAULT_REGISTRY_ORIGIN, DependencySpec, LoadedNpmModule, MAX_DISCOVERY_DEPTH, NpmCjsTarget,
    NpmGraphResolver, NpmReferrerResolution, NpmRegistry, NpmResolveOutcome, NpmResolvedFile,
    NpmRootRequest, OfflineNpmRegistry, Packument, PackumentDist, PackumentProvenance,
    PackumentVersion, ProjectPackageResolver, ProjectResolution, RemoteNpmRegistry,
    ResolvedNpmGraph, ResolvedNpmPackage, ResolverError, declared_lockfile_pins,
    load_locked_npm_package, parse_dependency_spec, resolve_requests_with_lockfile,
    resolve_requests_with_lockfile_and_npmrc,
    resolve_requests_with_lockfile_and_npmrc_and_peer_policy, unambiguous_lockfile_pins,
};
pub use semver::{
    MAX_COMPARATORS_PER_CLAUSE, MAX_CONSTRAINT_BYTES, MAX_OR_CLAUSES, NpmRange, NpmVersion,
    PrereleaseId, SemverError, VersionConstraint,
};
pub use specifier::{
    MAX_PACKAGE_NAME_BYTES, MAX_SPECIFIER_BYTES, MAX_SUBPATH_BYTES, NpmSpecifier, PackageName,
    ParsedVirtualUrl, SpecifierError, build_virtual_url, parse_virtual_url,
    split_bare_package_specifier,
};
pub use tarball::{NpmLimits, PackageTree, TarballError, TarballIngestor, TreeFileEntry};
pub use vaeljs_manifest::GithubPackageSpecifier;
pub use workspace_install::workspace_lock_dir;

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
#[allow(missing_docs)]
mod readme_doctests {}
