//! Packument parsing, `NpmRegistry` trait, peer-context-isolated
//! `NpmGraphResolver`, verified module loader, and `ProjectPackageResolver`
//! for bare imports from `package.json` without `node_modules`.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use url::Url;
use vaeljs_module_policy::{ModuleFormat, NpmLoadKind, PackageType, package_module_format};

use crate::cas::{CasError, CasStore, read_bounded_regular_file, sha256_hex};
use crate::exports::{
    CjsDiscoveryBudget, ExportsError, ExportsResolver, NpmImportTarget, PackageMetaCache,
    ResolveMode, ResolvedNpmTarget, RootExportOutcome, nearest_project_package_type,
};
use crate::lockfile::{LockedPackage, Lockfile, LockfileError};
use crate::npmrc::{NpmrcConfig, NpmrcError};
use crate::package_json::{
    CasPackageJsonError, MAX_PACKAGE_JSON_BYTES, PackageJson, PackageJsonError, PeerDependencyMeta,
    ScriptAudit, TargetPlatform, read_package_json_from_cas,
};
use crate::semver::{NpmRange, NpmVersion, SemverError, VersionConstraint};
use crate::specifier::{
    NpmSpecifier, PackageName, ParsedVirtualUrl, SpecifierError, build_virtual_url,
    collapse_consecutive_slashes, encode_hash_segments, has_windows_drive_prefix,
    hash_only_as_standalone_segment, parse_virtual_url, split_bare_package_specifier,
    validate_subpath,
};
use crate::tarball::{NpmLimits, PackageTree, TarballError, TarballIngestor, parse_sha512_sri};

/// Internal module-map discriminator for a JSON package-root CommonJS facade.
/// Canonical npm file URLs never have queries; direct file imports retain their
/// own identity and still require JSON import attributes.
pub const JSON_ROOT_FACADE_QUERY: &str = "vael-npm-json-root";

/// Default public npm registry origin.
pub const DEFAULT_REGISTRY_ORIGIN: &str = "https://registry.npmjs.org";

/// npm abbreviated packument media type. Sent only on packument GETs.
const NPM_ABBREVIATED_PACKUMENT_ACCEPT: &str = "application/vnd.npm.install-v1+json";

/// Maximum directory depth walked upward when discovering a project `package.json`.
pub const MAX_DISCOVERY_DEPTH: usize = 64;

/// Failure returned by registry, graph resolution, module loading, or project
/// `package.json` bare-import resolution.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ResolverError {
    /// Specifier parsing or virtual URL validation failed.
    #[error("{0}")]
    Specifier(#[from] SpecifierError),

    /// SemVer constraint or version parsing failed.
    #[error("{0}")]
    Semver(#[from] SemverError),

    /// `package.json` parsing or validation failed.
    #[error("{0}")]
    PackageJson(#[from] PackageJsonError),

    /// `exports`, `#imports`, or strict ESM classification failed.
    #[error("{0}")]
    Exports(#[from] ExportsError),

    /// Tarball verification, extraction, or `.tree` error.
    #[error("{0}")]
    Tarball(#[from] TarballError),

    /// CAS verification or I/O error.
    #[error("{0}")]
    Cas(#[from] CasError),

    /// Registry fetch failed (network, HTTP status, or malformed packument).
    #[error("registry error for `{package}`: {reason}")]
    Registry { package: String, reason: String },

    /// No published version satisfied the requested SemVer range or dist-tag.
    #[error("no version of `{package}` matches `{constraint}`")]
    NoMatchingVersion { package: String, constraint: String },

    /// Required dependency did not support the target OS/CPU/libc.
    #[error("package `{package}@{version}` does not support target platform ({os}/{cpu})")]
    UnsupportedPlatform {
        package: String,
        version: String,
        os: String,
        cpu: String,
    },

    /// Required peer dependency was absent from the importing context.
    #[error("package `{package}@{version}` requires peer `{peer}@{range}`, which is missing")]
    MissingPeerDependency {
        package: String,
        version: String,
        peer: String,
        range: String,
    },

    /// Available peer version did not satisfy the package's `peerDependencies` range.
    #[error(
        "package `{package}@{version}` requires peer `{peer}@{range}`, found incompatible `{found_version}`"
    )]
    PeerDependencyMismatch {
        package: String,
        version: String,
        peer: String,
        range: String,
        found_version: String,
    },

    /// Resolved package tarball `package.json` `"name"` did not match the requested package.
    #[error("tarball package.json name mismatch: expected `{expected}`, got `{actual:?}`")]
    PackageIdentityMismatch {
        expected: String,
        actual: Option<String>,
    },

    /// Resolved package tarball `package.json` `"version"` did not match the expected version.
    #[error(
        "tarball package.json version mismatch for `{package}`: expected `{expected}`, got `{actual}`"
    )]
    PackageVersionMismatch {
        package: String,
        expected: String,
        actual: String,
    },

    /// Graph exceeded [`NpmLimits::max_graph_packages`].
    #[error("npm dependency graph exceeded {limit}-package limit")]
    GraphLimitExceeded { limit: usize },

    /// Resolution exceeded the cumulative graph work-step budget
    /// (`16 * max_graph_packages`).
    #[error("npm dependency resolution exceeded {limit}-step work budget")]
    WorkBudgetExceeded { limit: usize },

    /// Referrer tried to import an undeclared bare package or disallowed scheme.
    #[error("disallowed import `{specifier}` from `{referrer}`: {reason}")]
    DisallowedImport {
        referrer: String,
        specifier: String,
        reason: String,
    },

    /// A resolved package instance or file was not found in [`ResolvedNpmGraph`].
    #[error("unresolved npm graph target: {reason}")]
    UnresolvedTarget { reason: String },

    /// Project `package.json` discovery or read error.
    #[error("project package.json error: {reason}")]
    ProjectManifest { reason: String },

    /// Lockfile parse, read, write, or integrity verification error.
    #[error("{0}")]
    Lockfile(#[from] LockfileError),

    /// `.npmrc` configuration or registry authentication error.
    #[error("{0}")]
    Npmrc(#[from] NpmrcError),

    /// Resolution refused because `--frozen-lockfile` requires an existing lockfile entry.
    #[error("frozen lockfile violation: {reason}")]
    FrozenLockfile { reason: String },

    /// Resolution refused because offline/non-remote mode cannot fetch missing packages.
    #[error("offline npm resolution failed: {reason}")]
    Offline { reason: String },

    /// Two reachable graphs bind one instance to different artifacts or edges.
    #[error("conflicting locked and fresh npm bindings for `{instance}`")]
    ConflictingInstance { instance: String },
}

impl From<CasPackageJsonError> for ResolverError {
    fn from(err: CasPackageJsonError) -> Self {
        match err {
            CasPackageJsonError::Cas(e) => Self::Cas(e),
            CasPackageJsonError::PackageJson(e) => Self::PackageJson(e),
        }
    }
}

/// Distribution metadata for one version inside an npm packument.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct PackumentDist {
    /// Tarball download URL.
    pub tarball: String,
    /// Subresource integrity digest (must include `sha512-...`).
    pub integrity: Option<String>,
    /// Legacy SHA-1 hex digest (never sufficient by itself).
    pub shasum: Option<String>,
}

/// One version entry inside an abbreviated or full npm packument.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackumentVersion {
    /// Package version string.
    pub version: String,
    /// Distribution tarball URL and integrity.
    pub dist: PackumentDist,
    /// Regular dependencies.
    #[serde(default)]
    pub dependencies: BTreeMap<String, String>,
    /// Optional dependencies.
    #[serde(default)]
    pub optional_dependencies: BTreeMap<String, String>,
    /// Peer dependencies.
    #[serde(default)]
    pub peer_dependencies: BTreeMap<String, String>,
    /// Optionality metadata for peer dependencies.
    #[serde(default)]
    pub peer_dependencies_meta: BTreeMap<String, PeerDependencyMeta>,
    /// Supported OS list.
    #[serde(default)]
    pub os: Option<Vec<String>>,
    /// Supported CPU list.
    #[serde(default)]
    pub cpu: Option<Vec<String>>,
    /// Supported libc list.
    #[serde(default)]
    pub libc: Option<Vec<String>>,
}

/// Parsed abbreviated npm packument (`application/vnd.npm.install-v1+json`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Packument {
    /// Package name.
    pub name: String,
    /// Dist-tags map (`"latest" -> "1.2.3"`).
    #[serde(rename = "dist-tags", default)]
    pub dist_tags: BTreeMap<String, String>,
    /// Map of version string -> version metadata.
    #[serde(default)]
    pub versions: BTreeMap<String, PackumentVersion>,
}

impl Packument {
    /// Parses a packument JSON payload bounded by `max_bytes`.
    pub fn parse_bytes(bytes: &[u8], max_bytes: usize) -> Result<Self, ResolverError> {
        if bytes.len() > max_bytes {
            return Err(ResolverError::Registry {
                package: "<packument>".to_owned(),
                reason: format!("packument exceeds {max_bytes}-byte limit"),
            });
        }
        serde_json::from_slice(bytes).map_err(|err| ResolverError::Registry {
            package: "<packument>".to_owned(),
            reason: format!("invalid packument JSON: {err}"),
        })
    }

    /// Selects the matching version for `constraint` from this packument.
    pub fn select_version<'a>(
        &'a self,
        package: &PackageName,
        constraint: &VersionConstraint,
    ) -> Result<(&'a PackumentVersion, NpmVersion), ResolverError> {
        match constraint {
            VersionConstraint::DistTag(tag) => {
                let ver_str =
                    self.dist_tags
                        .get(tag)
                        .ok_or_else(|| ResolverError::NoMatchingVersion {
                            package: package.to_string(),
                            constraint: tag.clone(),
                        })?;
                let meta =
                    self.versions
                        .get(ver_str)
                        .ok_or_else(|| ResolverError::NoMatchingVersion {
                            package: package.to_string(),
                            constraint: tag.clone(),
                        })?;
                // A dist-tag pointing at a legacy non-SemVer version entry
                // (for example a published version literally named
                // `insiders`) is simply not selectable; unrelated tags and
                // versions in the same packument stay usable. Surface this
                // as a cacheable no-match instead of a SemVer parse error
                // for the whole package.
                let parsed = NpmVersion::parse(&meta.version).map_err(|_| {
                    ResolverError::NoMatchingVersion {
                        package: package.to_string(),
                        constraint: tag.clone(),
                    }
                })?;
                Ok((meta, parsed))
            }
            VersionConstraint::Range(range) => {
                let mut best: Option<(&PackumentVersion, NpmVersion)> = None;
                for meta in self.versions.values() {
                    let Ok(parsed) = NpmVersion::parse(&meta.version) else {
                        continue;
                    };
                    if range.matches(&parsed) {
                        let replace = match &best {
                            None => true,
                            Some((_, cur)) => &parsed > cur,
                        };
                        if replace {
                            best = Some((meta, parsed));
                        }
                    }
                }
                // Dist-tag clauses in a mixed range (`>=3.0.0 ||
                // insiders`) resolve exclusively through this
                // packument's `dist-tags` map: exact lookup in
                // `versions`, skipped when the tag is absent or the
                // target entry is non-SemVer. No prerelease-text or
                // `latest`-equals-any-stable guessing.
                for tag in range.dist_tag_clauses() {
                    let Some(ver_str) = self.dist_tags.get(tag) else {
                        continue;
                    };
                    let Some(meta) = self.versions.get(ver_str) else {
                        continue;
                    };
                    let Ok(parsed) = NpmVersion::parse(&meta.version) else {
                        continue;
                    };
                    let replace = match &best {
                        None => true,
                        Some((_, cur)) => &parsed > cur,
                    };
                    if replace {
                        best = Some((meta, parsed));
                    }
                }
                best.ok_or_else(|| ResolverError::NoMatchingVersion {
                    package: package.to_string(),
                    constraint: range.to_string(),
                })
            }
        }
    }
}

/// Source endpoint provenance for a fetched [`Packument`].
///
/// Controls how [`NpmGraphResolver`] caches the returned [`Packument`]:
/// only [`Self::Full`] is eligible for the package-wide cache (`/<pkg>`), while
/// [`Self::SingleVersion`] and [`Self::Unknown`] stay scoped to the single
/// constraint that requested them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackumentProvenance {
    /// Complete packument returned by the package endpoint (`/<pkg>`), safe
    /// to reuse across all version constraints for that package in one
    /// resolution.
    Full,
    /// Single-version fallback response (`/<pkg>/<version_or_tag>`), cached
    /// only for the requesting constraint and marking the full endpoint as
    /// oversized for the remainder of the resolution.
    SingleVersion,
    /// Provenance is unknown (for example, from a legacy
    /// [`NpmRegistry::fetch_packument_for_constraint`] override that may return
    /// a constraint-scoped single-version packument). Cached only for the
    /// requesting constraint; never promoted to the full-package cache and
    /// never treated as evidence that `/<pkg>` is oversized.
    Unknown,
}

/// Engine-neutral registry backend used by [`NpmGraphResolver`].
///
/// Implementations may read from an offline cache, a test mock, or (when the
/// `network` feature is enabled) [`RemoteNpmRegistry`].
pub trait NpmRegistry {
    /// Returns the registry origin URL (e.g. `"https://registry.npmjs.org"`).
    fn registry_origin(&self) -> &str;

    /// Returns the registry origin URL (without trailing `/`) used for
    /// `package_name`. Defaults to [`Self::registry_origin`].
    fn registry_origin_for_package(&self, _package_name: &PackageName) -> &str {
        self.registry_origin()
    }

    /// Fetches the abbreviated packument for `package_name`.
    fn fetch_packument(&self, package_name: &PackageName) -> Result<Packument, ResolverError>;

    /// Fetches packument metadata for `package_name` scoped to `constraint`.
    ///
    /// Defaults to [`Self::fetch_packument`]. Legacy registry implementations
    /// overriding only this method may return a single-version fallback
    /// packument without dist-tags; callers using this method receive
    /// [`PackumentProvenance::Unknown`] from the default
    /// [`Self::fetch_packument_for_constraint_with_provenance`] implementation so
    /// partial responses stay constraint-scoped and never poison the
    /// full-package cache.
    fn fetch_packument_for_constraint(
        &self,
        package_name: &PackageName,
        _constraint: &VersionConstraint,
    ) -> Result<Packument, ResolverError> {
        self.fetch_packument(package_name)
    }

    /// Fetches packument metadata for `package_name` scoped to `constraint` and
    /// reports explicit endpoint provenance (`Full`, `SingleVersion`, or
    /// `Unknown`).
    ///
    /// Only [`PackumentProvenance::Full`] responses are reused across other
    /// constraints for the same package; [`PackumentProvenance::SingleVersion`]
    /// and [`PackumentProvenance::Unknown`] remain constraint-scoped.
    ///
    /// The default implementation delegates to
    /// [`Self::fetch_packument_for_constraint`] and conservatively tags the
    /// result as [`PackumentProvenance::Unknown`] so legacy implementations
    /// returning single-version fallbacks cannot poison the full-package cache.
    /// Implementations that guarantee full packuments (such as
    /// [`RemoteNpmRegistry`] when hitting `/<pkg>`) should override this
    /// method (and/or [`Self::fetch_packument_for_constraint_observed`]) to
    /// return [`PackumentProvenance::Full`].
    ///
    /// When `full_known_oversized` is `true`, implementations that already saw
    /// the full packument exceed the size cap skip hitting `/<pkg>` again.
    fn fetch_packument_for_constraint_with_provenance(
        &self,
        package_name: &PackageName,
        constraint: &VersionConstraint,
        _full_known_oversized: bool,
    ) -> Result<(Packument, PackumentProvenance), ResolverError> {
        self.fetch_packument_for_constraint(package_name, constraint)
            .map(|pack| (pack, PackumentProvenance::Unknown))
    }

    /// Like [`Self::fetch_packument_for_constraint_with_provenance`], and
    /// sets `*full_oversized = true` as soon as the full `/<pkg>` endpoint
    /// fails due to size limits (even when no single-version fallback exists or
    /// the fallback fails).
    ///
    /// Defaults to delegating to
    /// [`Self::fetch_packument_for_constraint_with_provenance`] so backends
    /// overriding either legacy or provenance methods continue working
    /// unchanged.
    fn fetch_packument_for_constraint_observed(
        &self,
        package_name: &PackageName,
        constraint: &VersionConstraint,
        full_known_oversized: bool,
        full_oversized: &mut bool,
    ) -> Result<(Packument, PackumentProvenance), ResolverError> {
        let _ = full_oversized;
        self.fetch_packument_for_constraint_with_provenance(
            package_name,
            constraint,
            full_known_oversized,
        )
    }

    /// Fetches raw `.tgz` bytes for `tarball_url` (expected to match `integrity`).
    fn fetch_tarball(&self, tarball_url: &str, integrity: &str) -> Result<Vec<u8>, ResolverError>;
}

/// Registry origin routing from `.npmrc`, without HTTP transport or auth use.
///
/// Pass this to installers in offline/frozen mode when the cache was populated
/// from a custom default registry or scoped registries.
pub struct OfflineNpmRegistry(NpmrcConfig);

impl OfflineNpmRegistry {
    /// Retains canonical registry routes without constructing a network client.
    pub fn new(npmrc: NpmrcConfig) -> Self {
        Self(npmrc)
    }
}

impl NpmRegistry for OfflineNpmRegistry {
    fn registry_origin(&self) -> &str {
        self.0.default_registry_origin()
    }

    fn registry_origin_for_package(&self, package: &PackageName) -> &str {
        self.0.registry_origin_for_package(package.as_str())
    }

    fn fetch_packument(&self, _: &PackageName) -> Result<Packument, ResolverError> {
        Err(ResolverError::Offline {
            reason: "registry routing has no network transport".to_owned(),
        })
    }

    fn fetch_tarball(&self, _: &str, _: &str) -> Result<Vec<u8>, ResolverError> {
        Err(ResolverError::Offline {
            reason: "registry routing has no network transport".to_owned(),
        })
    }
}

/// [`NpmRegistry`] implementation backed by [`vaeljs_remote::RemoteClient`]
/// and optional `.npmrc` scoped registry / authentication rules.
///
/// Available via [`RemoteNpmRegistry::with_client`] in all builds, and via
/// `RemoteNpmRegistry::new` when the `network` feature is enabled.
#[derive(Clone)]
pub struct RemoteNpmRegistry {
    origin: String,
    origin_overridden: bool,
    client: vaeljs_remote::RemoteClient,
    limits: NpmLimits,
    npmrc: NpmrcConfig,
}

impl RemoteNpmRegistry {
    /// Creates a live registry client against `https://registry.npmjs.org`.
    #[cfg(feature = "network")]
    pub fn new(options: vaeljs_remote::RemoteOptions) -> Self {
        Self::with_client(
            DEFAULT_REGISTRY_ORIGIN,
            vaeljs_remote::RemoteClient::new(options),
        )
    }

    /// Creates a registry client backed by a caller-provided [`vaeljs_remote::RemoteClient`].
    pub fn with_client(origin: impl Into<String>, client: vaeljs_remote::RemoteClient) -> Self {
        let trimmed = origin.into().trim_end_matches('/').to_owned();
        let origin_overridden = trimmed != DEFAULT_REGISTRY_ORIGIN;
        Self {
            origin: trimmed,
            origin_overridden,
            client: client.for_npm_registry(),
            limits: NpmLimits::default(),
            npmrc: NpmrcConfig::default(),
        }
    }

    /// Creates a registry client configured with `.npmrc` routing and
    /// HTTPS-only authentication rules.
    ///
    /// When `origin_overridden` is `false` and `npmrc` specifies `registry=...`,
    /// the `.npmrc` default registry replaces `origin`.
    pub fn with_client_and_npmrc(
        origin: impl Into<String>,
        client: vaeljs_remote::RemoteClient,
        npmrc: NpmrcConfig,
        origin_overridden: bool,
    ) -> Self {
        let trimmed = origin.into().trim_end_matches('/').to_owned();
        let effective_origin = if !origin_overridden && npmrc.has_explicit_default_registry() {
            npmrc.default_registry_origin().to_owned()
        } else {
            trimmed
        };
        Self {
            origin: effective_origin,
            origin_overridden,
            client: client.for_npm_registry(),
            limits: NpmLimits::default(),
            npmrc,
        }
    }

    /// Applies `.npmrc` scoped registry routing and HTTPS-only auth rules.
    pub fn with_npmrc(mut self, npmrc: NpmrcConfig) -> Self {
        if !self.origin_overridden && npmrc.has_explicit_default_registry() {
            self.origin = npmrc.default_registry_origin().to_owned();
        }
        self.npmrc = npmrc;
        self
    }

    /// Returns the attached [`NpmrcConfig`].
    pub fn npmrc(&self) -> &NpmrcConfig {
        &self.npmrc
    }

    /// Overrides resource limits used when parsing packuments.
    pub fn with_limits(mut self, limits: NpmLimits) -> Self {
        self.limits = limits;
        self
    }

    fn base_registry_url_for_package(
        &self,
        package_name: &PackageName,
    ) -> Result<Url, ResolverError> {
        if let Some(scoped) = self
            .npmrc
            .scoped_registry_for_package(package_name.as_str())
        {
            return Ok(scoped.clone());
        }
        if !self.origin_overridden && self.npmrc.has_explicit_default_registry() {
            return Ok(self.npmrc.default_registry().clone());
        }
        let base = format!("{}/", self.origin.trim_end_matches('/'));
        Url::parse(&base).map_err(|err| ResolverError::Registry {
            package: package_name.to_string(),
            reason: err.to_string(),
        })
    }
}

impl RemoteNpmRegistry {
    fn fetch_packument_endpoint_bytes(
        &self,
        package_name: &PackageName,
        relative_path: &str,
    ) -> Result<Vec<u8>, PackumentFetchFailure> {
        let base_url = self
            .base_registry_url_for_package(package_name)
            .map_err(PackumentFetchFailure::Other)?;
        let url = base_url.join(relative_path).map_err(|err| {
            PackumentFetchFailure::Other(ResolverError::Registry {
                package: package_name.to_string(),
                reason: err.to_string(),
            })
        })?;
        let matched = self
            .npmrc
            .auth_with_scope_for_url(&url)
            .map_err(|err| PackumentFetchFailure::Other(err.into()))?;
        let auth_header = matched.map(|(auth, _)| auth.authorization_header_value());
        let matched_prefix = matched.map(|(_, prefix)| prefix);
        let accept = Some(NPM_ABBREVIATED_PACKUMENT_ACCEPT);
        let authorization = auth_header.as_deref().map(|header| header.as_str());
        let fetched =
            fetch_packument_response(&self.client, &url, authorization, matched_prefix, accept);
        // Older registries reject the abbreviated media type with 406. Retry
        // once without `Accept` so a full packument can still be parsed.
        let fetched = match fetched {
            Err(vaeljs_remote::RemoteError::HttpStatus { status: 406, .. }) => {
                fetch_packument_response(&self.client, &url, authorization, matched_prefix, None)
            }
            other => other,
        };
        let fetched = match fetched {
            Ok(fetched) => fetched,
            Err(vaeljs_remote::RemoteError::HttpStatus { status: 404, .. }) => {
                return Err(PackumentFetchFailure::HttpNotFound(
                    ResolverError::Registry {
                        package: package_name.to_string(),
                        reason: "registry returned HTTP 404".to_owned(),
                    },
                ));
            }
            Err(err) => {
                let is_size_limit = matches!(
                    err,
                    vaeljs_remote::RemoteError::DeclaredLengthExceeded { .. }
                        | vaeljs_remote::RemoteError::BodyLimitExceeded { .. }
                );
                let mapped = ResolverError::Registry {
                    package: package_name.to_string(),
                    reason: err.to_string(),
                };
                return Err(if is_size_limit {
                    PackumentFetchFailure::SizeExceeded(mapped)
                } else {
                    PackumentFetchFailure::Other(mapped)
                });
            }
        };
        if let Some(content_type) = fetched.content_type.as_deref()
            && let Some(reported) = unexpected_packument_content_type(content_type)
        {
            return Err(PackumentFetchFailure::Other(ResolverError::Registry {
                package: package_name.to_string(),
                reason: format!("unexpected packument content-type `{reported}`"),
            }));
        }
        if fetched.body.len() > self.limits.max_packument_bytes {
            return Err(PackumentFetchFailure::SizeExceeded(
                ResolverError::Registry {
                    package: package_name.to_string(),
                    reason: format!(
                        "packument exceeds {}-byte limit",
                        self.limits.max_packument_bytes
                    ),
                },
            ));
        }
        Ok(fetched.body)
    }

    fn fetch_packument_raw(
        &self,
        package_name: &PackageName,
    ) -> Result<Packument, PackumentFetchFailure> {
        let encoded_name = encode_registry_package_name(package_name);
        let body = self.fetch_packument_endpoint_bytes(package_name, &encoded_name)?;
        Packument::parse_bytes(&body, self.limits.max_packument_bytes)
            .map_err(PackumentFetchFailure::Other)
    }

    fn fetch_single_version_packument(
        &self,
        package_name: &PackageName,
        constraint: &VersionConstraint,
        version_or_tag: &str,
    ) -> Result<Packument, ResolverError> {
        let encoded_name = encode_registry_package_name(package_name);
        let encoded_ver = encode_registry_path_segment(version_or_tag);
        let body = match self
            .fetch_packument_endpoint_bytes(package_name, &format!("{encoded_name}/{encoded_ver}"))
        {
            Ok(body) => body,
            Err(PackumentFetchFailure::HttpNotFound(_)) => {
                return Err(ResolverError::NoMatchingVersion {
                    package: package_name.to_string(),
                    constraint: constraint.to_string(),
                });
            }
            Err(PackumentFetchFailure::SizeExceeded(err) | PackumentFetchFailure::Other(err)) => {
                return Err(err);
            }
        };
        let meta: PackumentVersion =
            serde_json::from_slice(&body).map_err(|err| ResolverError::Registry {
                package: package_name.to_string(),
                reason: format!("invalid packument version JSON: {err}"),
            })?;
        let parsed_ver =
            NpmVersion::parse(&meta.version).map_err(|_| ResolverError::NoMatchingVersion {
                package: package_name.to_string(),
                constraint: constraint.to_string(),
            })?;
        if let VersionConstraint::Range(range) = constraint
            && !range.matches(&parsed_ver)
        {
            return Err(ResolverError::NoMatchingVersion {
                package: package_name.to_string(),
                constraint: constraint.to_string(),
            });
        }
        let mut dist_tags = BTreeMap::new();
        if let VersionConstraint::DistTag(tag) = constraint {
            dist_tags.insert(tag.clone(), meta.version.clone());
        }
        let mut versions = BTreeMap::new();
        versions.insert(meta.version.clone(), meta);
        Ok(Packument {
            name: package_name.as_str().to_owned(),
            dist_tags,
            versions,
        })
    }
}

enum PackumentFetchFailure {
    SizeExceeded(ResolverError),
    HttpNotFound(ResolverError),
    Other(ResolverError),
}

fn encode_registry_path_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02x}"));
        }
    }
    out
}

fn encode_registry_package_name(package_name: &PackageName) -> String {
    if let Some(scope) = package_name.scope() {
        format!("@{scope}%2f{}", package_name.unscoped_name())
    } else {
        package_name.as_str().to_owned()
    }
}

impl NpmRegistry for RemoteNpmRegistry {
    fn registry_origin(&self) -> &str {
        &self.origin
    }

    fn registry_origin_for_package(&self, package_name: &PackageName) -> &str {
        if let Some(scoped) = self
            .npmrc
            .scoped_registry_origin_for_package(package_name.as_str())
        {
            return scoped;
        }
        if !self.origin_overridden && self.npmrc.has_explicit_default_registry() {
            return self.npmrc.default_registry_origin();
        }
        &self.origin
    }

    fn fetch_packument(&self, package_name: &PackageName) -> Result<Packument, ResolverError> {
        match self.fetch_packument_raw(package_name) {
            Ok(pack) => Ok(pack),
            Err(
                PackumentFetchFailure::SizeExceeded(err)
                | PackumentFetchFailure::HttpNotFound(err)
                | PackumentFetchFailure::Other(err),
            ) => Err(err),
        }
    }

    fn fetch_packument_for_constraint(
        &self,
        package_name: &PackageName,
        constraint: &VersionConstraint,
    ) -> Result<Packument, ResolverError> {
        self.fetch_packument_for_constraint_with_provenance(package_name, constraint, false)
            .map(|(pack, _)| pack)
    }

    fn fetch_packument_for_constraint_with_provenance(
        &self,
        package_name: &PackageName,
        constraint: &VersionConstraint,
        full_known_oversized: bool,
    ) -> Result<(Packument, PackumentProvenance), ResolverError> {
        let mut ignored = false;
        self.fetch_packument_for_constraint_observed(
            package_name,
            constraint,
            full_known_oversized,
            &mut ignored,
        )
    }

    fn fetch_packument_for_constraint_observed(
        &self,
        package_name: &PackageName,
        constraint: &VersionConstraint,
        full_known_oversized: bool,
        full_oversized: &mut bool,
    ) -> Result<(Packument, PackumentProvenance), ResolverError> {
        if full_known_oversized {
            if let Some(ver_seg) = constraint.single_version_path_segment() {
                return self
                    .fetch_single_version_packument(package_name, constraint, &ver_seg)
                    .map(|pack| (pack, PackumentProvenance::SingleVersion));
            }
            return Err(ResolverError::Registry {
                package: package_name.to_string(),
                reason: format!(
                    "packument exceeds {}-byte limit",
                    self.limits.max_packument_bytes
                ),
            });
        }
        match self.fetch_packument_raw(package_name) {
            Ok(pack) => Ok((pack, PackumentProvenance::Full)),
            Err(PackumentFetchFailure::SizeExceeded(err)) => {
                *full_oversized = true;
                if let Some(ver_seg) = constraint.single_version_path_segment() {
                    self.fetch_single_version_packument(package_name, constraint, &ver_seg)
                        .map(|pack| (pack, PackumentProvenance::SingleVersion))
                } else {
                    Err(err)
                }
            }
            Err(PackumentFetchFailure::HttpNotFound(err) | PackumentFetchFailure::Other(err)) => {
                Err(err)
            }
        }
    }

    fn fetch_tarball(&self, tarball_url: &str, _integrity: &str) -> Result<Vec<u8>, ResolverError> {
        let url = Url::parse(tarball_url).map_err(|err| ResolverError::Registry {
            package: redact_tarball_url_str(tarball_url),
            reason: err.to_string(),
        })?;
        let display = vaeljs_remote::display_url(&url);
        let matched = self.npmrc.auth_with_scope_for_url(&url)?;
        let auth_header = matched.map(|(auth, _)| auth.authorization_header_value());
        let matched_prefix = matched.map(|(_, prefix)| prefix);
        let fetched = match (auth_header.as_deref(), matched_prefix) {
            (Some(header), Some(prefix)) => {
                self.client
                    .fetch_with_scoped_authorization(&url, Some(header.as_str()), &|next| {
                        NpmrcConfig::path_prefix_matches(prefix, next)
                    })
            }
            _ => self.client.fetch_with_authorization(&url, None),
        }
        .map_err(|err| ResolverError::Registry {
            package: display,
            reason: err.to_string(),
        })?;
        Ok(fetched.body)
    }
}

fn fetch_packument_response(
    client: &vaeljs_remote::RemoteClient,
    url: &Url,
    authorization: Option<&str>,
    scope_prefix: Option<&str>,
    accept: Option<&str>,
) -> Result<vaeljs_remote::FetchedModule, vaeljs_remote::RemoteError> {
    match (authorization, scope_prefix) {
        (Some(header), Some(prefix)) => client.fetch_with_scoped_accept(
            url,
            Some(header),
            &|next| NpmrcConfig::path_prefix_matches(prefix, next),
            accept,
        ),
        _ => client.fetch_with_accept(url, None, accept),
    }
}

/// Returns a log-safe content-type when a packument body is not JSON.
///
/// Absent `Content-Type` is accepted. `application/json`, `*+json`, and the
/// abbreviated npm media type are accepted, including parameters such as
/// `charset`. Anything else is named in the error after control characters
/// are replaced, so a hostile header cannot break the log line.
fn unexpected_packument_content_type(content_type: &str) -> Option<String> {
    let media = content_type
        .split(';')
        .next()
        .unwrap_or(content_type)
        .trim();
    let normalized = media.to_ascii_lowercase();
    if normalized == NPM_ABBREVIATED_PACKUMENT_ACCEPT
        || normalized == "application/json"
        || normalized.ends_with("+json")
    {
        return None;
    }
    let mut reported = String::new();
    for ch in content_type.chars().take(128) {
        if ch.is_control() {
            reported.push(' ');
        } else {
            reported.push(ch);
        }
    }
    Some(reported)
}

fn redact_tarball_url_str(raw: &str) -> String {
    match Url::parse(raw) {
        Ok(url) => vaeljs_remote::display_url(&url),
        Err(_) => "<invalid tarball URL>".to_owned(),
    }
}

/// One root package dependency request passed to [`NpmGraphResolver::resolve_requests`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NpmRootRequest {
    /// Target package name.
    pub name: PackageName,
    /// SemVer range or dist-tag constraint.
    pub constraint: VersionConstraint,
    /// Whether omission is allowed on platform incompatibility.
    pub optional: bool,
}

impl NpmRootRequest {
    /// Builds a required root request from a parsed [`NpmSpecifier`].
    pub fn from_specifier(spec: &NpmSpecifier) -> Result<Self, ResolverError> {
        Ok(Self {
            name: spec.name().clone(),
            constraint: spec.constraint()?,
            optional: false,
        })
    }
}

/// One resolved, peer-context-isolated npm package instance in [`ResolvedNpmGraph`].
#[derive(Clone, Debug)]
pub struct ResolvedNpmPackage {
    /// Canonical instance identifier `<name>@<version>~<ctx>`.
    pub instance_id: String,
    /// Registry host (`registry.npmjs.org`).
    pub registry_host: String,
    /// Registry origin (`https://registry.npmjs.org`).
    pub registry_origin: String,
    /// Validated package name.
    pub name: PackageName,
    /// Selected SemVer version.
    pub version: String,
    /// Peer-context token (`"0"` or `"p<32-hex>"`).
    pub ctx: String,
    /// Tarball download URL.
    pub tarball_url: String,
    /// Verified tarball `sha512-...` SRI string.
    pub integrity: String,
    /// Canonical `.tree` manifest SHA-256 hex digest.
    pub tree_sha256: String,
    /// Verified `.tree` file manifest.
    pub tree: PackageTree,
    /// Verified root `package.json`.
    pub package_json: PackageJson,
    /// Resolved `dependencies` (`dep_name -> instance_id`).
    pub dependencies: BTreeMap<PackageName, String>,
    /// Resolved `optionalDependencies` (`dep_name -> Some(instance_id)` or `None` if omitted).
    pub optional_dependencies: BTreeMap<PackageName, Option<String>>,
    /// Bound `peerDependencies` (`peer_name -> Some(instance_id)` or `None` if optional omitted).
    pub peer_dependencies: BTreeMap<PackageName, Option<String>>,
    /// Lifecycle script and native binary audit metadata (scripts are never executed).
    pub script_audit: ScriptAudit,
}

impl ResolvedNpmPackage {
    /// Looks up the target `instance_id` for a declared dependency, optional dependency, or peer.
    pub fn resolve_declared_dep(&self, name: &PackageName) -> Option<&str> {
        if let Some(id) = self.dependencies.get(name) {
            return Some(id.as_str());
        }
        if let Some(Some(id)) = self.optional_dependencies.get(name) {
            return Some(id.as_str());
        }
        if let Some(Some(id)) = self.peer_dependencies.get(name) {
            return Some(id.as_str());
        }
        None
    }

    /// Builds the canonical virtual `npm://` [`Url`] for `rel_path` inside this instance.
    pub fn virtual_url(&self, rel_path: &str) -> Result<Url, ResolverError> {
        Ok(build_virtual_url(
            &self.registry_host,
            &self.name,
            &self.version,
            &self.ctx,
            rel_path,
        )?)
    }
}

/// Verified module source bytes and ESM classification returned by
/// [`ResolvedNpmGraph::load_module_verified`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedNpmModule {
    /// Canonical virtual `npm://` URL.
    pub url: Url,
    /// Exact verified UTF-8/raw file bytes from [`CasStore`].
    pub bytes: Vec<u8>,
    /// Classified format (`JavaScript` or `TypeScript`).
    pub format: ModuleFormat,
    /// Nearest `package.json` `"type"`.
    pub package_type: PackageType,
}

/// Verified `npm://` file plus the load kind the engine loader should use.
///
/// Phase 2B: call [`NpmResolvedFile::allows_esm_syntax_promotion`] before
/// `looks_like_esm_syntax`. That is true only for CommonJS `.js`, never `.cjs`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NpmResolvedFile {
    /// Canonical virtual `npm://` URL.
    pub url: Url,
    /// Normalized package-relative path.
    pub rel_path: String,
    /// CAS SHA-256 of the file bytes.
    pub sha256: String,
    /// Exact byte length recorded in the package tree.
    pub size: u64,
    /// ESM, CommonJS, or JSON.
    pub load_kind: NpmLoadKind,
    /// Nearest `package.json` `"type"`.
    pub package_type: PackageType,
    /// True when the extension is `.cjs`. Loaders must not syntax-promote these.
    pub is_cjs_extension: bool,
}

impl NpmResolvedFile {
    /// Whether Phase 2B may run `looks_like_esm_syntax` on this file.
    #[must_use]
    pub fn allows_esm_syntax_promotion(&self) -> bool {
        matches!(self.load_kind, NpmLoadKind::CommonJs) && !self.is_cjs_extension
    }
}

/// Outcome of [`ResolvedNpmGraph::resolve_from_npm_referrer_with_cjs`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NpmResolveOutcome {
    /// Resolved to a file inside the npm graph.
    NpmModule(NpmResolvedFile),
    /// Canonical `vael:*` built-in. Never intercepted.
    VaelBuiltin(String),
    /// Canonical `node:*` built-in. The loader checks whether it is shipped.
    NodeBuiltin(String),
}

/// Outcome of [`ResolvedNpmGraph::resolve_cjs_specifier`].
///
/// Bare Node built-ins (`"fs"`, `"fs/promises"`) are not known here:
/// `vaeljs-npm` does not depend on `vaeljs-node-core`. Phase 2B must call
/// [`ResolvedNpmGraph::resolve_cjs_specifier_with_builtins`] with
/// `vaeljs_node_core::canonical::is_known_bare_node_module`, or check that
/// predicate before calling [`ResolvedNpmGraph::resolve_cjs_specifier`].
/// `node:`-prefixed specifiers are returned as [`NpmCjsTarget::NodeBuiltin`]
/// without a shipped-module check; the host throws `ERR_UNSUPPORTED` for
/// unshipped names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NpmCjsTarget {
    /// Confined package file.
    File(NpmResolvedFile),
    /// Canonical `node:` specifier. `id` always starts with `node:`.
    NodeBuiltin(String),
}

/// Outcome of resolving an import specifier from inside an `npm://` referrer module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NpmReferrerResolution {
    /// Resolved to another virtual `npm://` module inside the graph.
    NpmUrl(Url),
    /// A canonical `vael:*` built-in specifier (never intercepted by npm).
    VaelBuiltin(String),
    /// A canonical `node:*` built-in specifier (handled only if `node-compat` is enabled).
    NodeBuiltin(String),
}

/// Resolved, peer-context-isolated npm package graph backed by [`CasStore`].
#[derive(Clone, Debug)]
pub struct ResolvedNpmGraph {
    registry_origin: String,
    registry_host: String,
    cas: CasStore,
    /// Verified parsed `package.json` metadata cache keyed by CAS `(sha256, size)`.
    meta_cache: PackageMetaCache,
    /// Maps root request `(name, constraint_str)` -> resolved `instance_id` (or `None` if omitted optional root).
    roots: BTreeMap<(PackageName, String), Option<String>>,
    /// All canonical package instances keyed by `instance_id` (`name@version~ctx`).
    instances: BTreeMap<String, ResolvedNpmPackage>,
    /// Quick lookup `(registry_host, name, version, ctx)` -> `instance_id`.
    by_url_identity: BTreeMap<(String, PackageName, String, String), String>,
}

#[cfg(feature = "test-support")]
pub(crate) mod test_support {
    use super::{PackageMetaCache, ResolvedNpmGraph};

    /// Discards cached package metadata and installs an empty 64-entry cache for saturation tests.
    #[must_use]
    pub fn with_small_package_meta_cache(mut graph: ResolvedNpmGraph) -> ResolvedNpmGraph {
        graph.meta_cache = PackageMetaCache::with_entry_limit(64);
        graph
    }
}

impl ResolvedNpmGraph {
    /// Creates an empty [`ResolvedNpmGraph`] for `registry_origin` and `cas`.
    pub fn new(registry_origin: impl Into<String>, cas: CasStore) -> Result<Self, ResolverError> {
        let origin = registry_origin.into().trim_end_matches('/').to_owned();
        let origin_url = Url::parse(&origin).map_err(|err| ResolverError::Registry {
            package: "<registry>".to_owned(),
            reason: err.to_string(),
        })?;
        let registry_host = origin_url
            .host_str()
            .ok_or_else(|| ResolverError::Registry {
                package: "<registry>".to_owned(),
                reason: "registry origin has no host".to_owned(),
            })?
            .to_owned();
        Ok(Self {
            registry_origin: origin,
            registry_host,
            cas,
            meta_cache: PackageMetaCache::default(),
            roots: BTreeMap::new(),
            instances: BTreeMap::new(),
            by_url_identity: BTreeMap::new(),
        })
    }

    /// Returns the registry origin URL used for this graph.
    pub fn registry_origin(&self) -> &str {
        &self.registry_origin
    }

    /// Returns the registry host used in virtual `npm://` URLs.
    pub fn registry_host(&self) -> &str {
        &self.registry_host
    }

    /// Returns the [`CasStore`] backing this resolved graph.
    #[must_use]
    pub fn cas(&self) -> &CasStore {
        &self.cas
    }

    /// Returns all root request mappings `(name, constraint_str) -> Option<instance_id>`.
    pub fn roots(&self) -> &BTreeMap<(PackageName, String), Option<String>> {
        &self.roots
    }

    /// Returns all canonical resolved package instances keyed by `instance_id`.
    pub fn instances(&self) -> &BTreeMap<String, ResolvedNpmPackage> {
        &self.instances
    }

    /// Merges all roots and package instances from `other` into `self`,
    /// preserving any already-resolved instances.
    pub fn merge(&mut self, other: Self) {
        for (k, v) in other.roots {
            self.roots.entry(k).or_insert(v);
        }
        for (k, v) in other.by_url_identity {
            self.by_url_identity.entry(k).or_insert(v);
        }
        for (k, v) in other.instances {
            self.instances.entry(k).or_insert(v);
        }
    }

    /// Returns the collected [`ScriptAudit`] records across all resolved instances.
    pub fn script_audits(&self) -> Vec<&ScriptAudit> {
        self.instances.values().map(|p| &p.script_audit).collect()
    }

    /// Looks up the root `instance_id` resolved for `(name, constraint_str)`.
    pub fn root_instance_id(&self, name: &PackageName, constraint_str: &str) -> Option<&str> {
        self.roots
            .get(&(name.clone(), constraint_str.to_owned()))
            .and_then(|opt| opt.as_deref())
    }

    /// Resolves a root [`NpmSpecifier`] to its canonical virtual `npm://` [`Url`],
    /// validating `exports` / `main` and strict ESM classification.
    pub fn resolve_root_specifier(&self, spec: &NpmSpecifier) -> Result<Url, ResolverError> {
        let constraint = spec.effective_constraint_str();
        let instance_id = self
            .root_instance_id(spec.name(), constraint)
            .ok_or_else(|| ResolverError::UnresolvedTarget {
                reason: format!("root `{}` not present in resolved graph", spec.canonical()),
            })?;
        self.resolve_instance_entry(instance_id, spec.subpath())
    }

    /// [`Self::resolve_root_specifier`] when `allow_cjs` is false.
    ///
    /// When `allow_cjs` is true, the entry is resolved with
    /// [`ResolveMode::EsmWithCjs`] so a CommonJS or JSON entry can be returned
    /// as a virtual URL. The historical ESM method is unchanged.
    pub fn resolve_root_specifier_with_cjs(
        &self,
        spec: &NpmSpecifier,
        allow_cjs: bool,
    ) -> Result<Url, ResolverError> {
        if !allow_cjs {
            return self.resolve_root_specifier(spec);
        }
        let constraint = spec.effective_constraint_str();
        let instance_id = self
            .root_instance_id(spec.name(), constraint)
            .ok_or_else(|| ResolverError::UnresolvedTarget {
                reason: format!("root `{}` not present in resolved graph", spec.canonical()),
            })?;
        self.resolve_instance_entry_with_cjs(instance_id, spec.subpath(), true)
    }

    /// Marks an ESM package-root import that resolves to CommonJS-package JSON.
    /// The caller must have resolved a package root (not a file or subpath).
    pub fn esm_json_root_facade(&self, mut url: Url) -> Url {
        if url.path().ends_with(".json")
            && parse_virtual_url(&url)
                .ok()
                .and_then(|identity| self.package_for_identity(&identity).ok())
                .is_some_and(|pkg| pkg.package_json.package_type != PackageType::Module)
        {
            url.set_query(Some(JSON_ROOT_FACADE_QUERY));
        }
        url
    }

    /// Like [`Self::esm_json_root_facade`], but only for a bare package root.
    pub fn esm_json_root_facade_for_bare(&self, specifier: &str, url: Url) -> Url {
        if split_bare_package_specifier(specifier).is_ok_and(|(_, subpath)| subpath.is_none()) {
            self.esm_json_root_facade(url)
        } else {
            url
        }
    }

    /// [`Self::resolve_instance_entry`] when `allow_cjs` is false.
    ///
    /// When `allow_cjs` is true, uses [`ResolveMode::EsmWithCjs`].
    pub fn resolve_instance_entry_with_cjs(
        &self,
        instance_id: &str,
        subpath: Option<&str>,
        allow_cjs: bool,
    ) -> Result<Url, ResolverError> {
        if !allow_cjs {
            return self.resolve_instance_entry(instance_id, subpath);
        }
        Ok(self
            .resolve_instance_file(instance_id, subpath, ResolveMode::EsmWithCjs, None)?
            .url)
    }

    /// Returns whether `specifier`'s package name is declared by the referrer's
    /// `dependencies`, `optionalDependencies`, or `peerDependencies`.
    ///
    /// A declared name wins over a bare Node builtin alias even when the
    /// dependency was not resolved to an instance. Non-bare specifiers return
    /// `Ok(false)`.
    pub fn referrer_declares_package(
        &self,
        referrer: &Url,
        specifier: &str,
    ) -> Result<bool, ResolverError> {
        let parsed = parse_virtual_url(referrer)?;
        let pkg = self.package_for_identity(&parsed)?;
        let Ok((name, _)) = split_bare_package_specifier(specifier) else {
            return Ok(false);
        };
        let key = name.as_str();
        Ok(pkg.package_json.dependencies.contains_key(key)
            || pkg.package_json.optional_dependencies.contains_key(key)
            || pkg.package_json.peer_dependencies.contains_key(key))
    }

    /// Returns whether `url` names a package instance in this graph.
    #[must_use]
    pub fn contains_instance_url(&self, url: &Url) -> bool {
        let Ok(parsed) = parse_virtual_url(url) else {
            return false;
        };
        self.by_url_identity.contains_key(&(
            parsed.registry_host,
            parsed.name,
            parsed.version,
            parsed.ctx,
        ))
    }

    /// Returns whether `caller` may `createRequire(filename)`.
    ///
    /// Both URLs must parse as the same package instance and the caller must
    /// be a tree file. The target must be a tree file or a synthetic
    /// `__create_require__` anchor for a directory containing tree files.
    #[must_use]
    pub fn caller_owns_instance_file(&self, caller: &Url, filename: &Url) -> bool {
        let Ok(caller_parsed) = parse_virtual_url(caller) else {
            return false;
        };
        let Ok(file_parsed) = parse_virtual_url(filename) else {
            return false;
        };
        if !caller_parsed.same_instance(&file_parsed) {
            return false;
        }
        let Ok(pkg) = self.package_for_identity(&file_parsed) else {
            return false;
        };
        if pkg.tree.get_file(&caller_parsed.rel_path).is_none() {
            return false;
        }
        if pkg.tree.get_file(&file_parsed.rel_path).is_some() {
            return true;
        }
        let Some(dir) = file_parsed.rel_path.strip_suffix("__create_require__") else {
            return false;
        };
        (dir.is_empty() || dir.ends_with('/'))
            && pkg.tree.files.keys().any(|path| path.starts_with(dir))
    }

    /// Classifies an already-resolved `npm://` URL, including CommonJS and JSON.
    ///
    /// This does not use [`package_module_format`].
    /// `--no-npm-cjs` callers keep [`Self::load_module_verified`].
    pub fn classify_url(&self, url: &Url) -> Result<NpmResolvedFile, ResolverError> {
        let parsed = parse_virtual_url(url)?;
        let pkg = self.package_for_identity(&parsed)?;
        let _verified_tree = PackageTree::load_verified(
            self.cas.cache_root(),
            &pkg.registry_origin,
            &pkg.integrity,
            Some(&pkg.tree_sha256),
        )?
        .ok_or_else(|| ResolverError::UnresolvedTarget {
            reason: format!("missing .tree manifest for `{}`", pkg.instance_id),
        })?;
        let target = ExportsResolver::classify_npm_path_cached(
            &pkg.tree,
            &self.cas,
            pkg.name.as_str(),
            &parsed.rel_path,
            ResolveMode::EsmWithCjs,
            false,
            Some(&self.meta_cache),
            None,
        )?;
        file_from_target(pkg, target)
    }

    /// Reads verified CAS bytes for `url` without requiring an ESM classification.
    pub fn read_url_bytes(&self, url: &Url) -> Result<Vec<u8>, ResolverError> {
        let file = self.classify_url(url)?;
        Ok(self.cas.read_verified(&file.sha256, file.size)?)
    }

    /// Reads verified CAS bytes for an already-classified [`NpmResolvedFile`]
    /// without re-running `package.json` classification or re-reading `.tree`.
    ///
    /// Verifies that `file.url` belongs to an instance in this graph, matches
    /// `file.rel_path`, is not an excluded native binary, and matches the
    /// pinned `(sha256, size)` in that instance's verified [`PackageTree`], then
    /// performs a single bounded verified CAS read capped at
    /// `min(cas.max_file_bytes(), max_bytes)`.
    pub fn read_resolved_file_bytes(
        &self,
        file: &NpmResolvedFile,
        max_bytes: usize,
    ) -> Result<Vec<u8>, ResolverError> {
        let parsed = parse_virtual_url(&file.url)?;
        let pkg = self.package_for_identity(&parsed)?;
        if parsed.rel_path != file.rel_path {
            return Err(ResolverError::UnresolvedTarget {
                reason: format!(
                    "resolved file path `{}` does not match URL `{}`",
                    file.rel_path, file.url
                ),
            });
        }
        if pkg.tree.is_skipped_native(&file.rel_path) {
            return Err(ExportsError::ExcludedNativeBinary {
                package: pkg.name.to_string(),
                target: file.rel_path.clone(),
            }
            .into());
        }
        let entry =
            pkg.tree
                .get_file(&file.rel_path)
                .ok_or_else(|| ExportsError::MissingTargetFile {
                    package: pkg.name.to_string(),
                    target: file.rel_path.clone(),
                })?;
        if entry.sha256 != file.sha256 || entry.size != file.size {
            return Err(ResolverError::UnresolvedTarget {
                reason: format!(
                    "resolved file `{}` does not match pinned tree entry",
                    file.url
                ),
            });
        }
        Ok(self
            .cas
            .read_verified_bounded(&entry.sha256, entry.size, max_bytes)?)
    }

    /// Resolves a package `instance_id` and optional `subpath` to a virtual `npm://` URL.
    pub fn resolve_instance_entry(
        &self,
        instance_id: &str,
        subpath: Option<&str>,
    ) -> Result<Url, ResolverError> {
        let pkg =
            self.instances
                .get(instance_id)
                .ok_or_else(|| ResolverError::UnresolvedTarget {
                    reason: format!("unknown package instance `{instance_id}`"),
                })?;
        let file = ExportsResolver::resolve_package_entry_cached(
            &pkg.tree,
            &self.cas,
            &pkg.package_json,
            pkg.name.as_str(),
            subpath,
            Some(&self.meta_cache),
        )?;
        pkg.virtual_url(&file.rel_path)
    }

    /// Resolves an import `specifier` issued from an existing `npm://` `referrer` URL.
    ///
    /// Enforces strict graph boundaries:
    /// - `./...` / `../...` relative paths constrained inside `<pkg>/<version>/<ctx>/`
    /// - `#...` internal/declared imports via `"imports"`
    /// - Self-reference (when `"exports"` is present) or declared dependencies/peers
    /// - Same-instance `npm://...` URLs (supports `new URL("./sub.mjs", import.meta.url).href`)
    /// - `vael:*` and `node:*` returned unintercepted as built-ins
    /// - Refuses `file:`, `http:`, `https:`, `gh:`, `github:`, `jsr:`, `data:`, `blob:`,
    ///   cross-instance `npm://`, and undeclared bare/npm specifiers.
    pub fn resolve_from_npm_referrer(
        &self,
        referrer: &Url,
        specifier: &str,
    ) -> Result<NpmReferrerResolution, ResolverError> {
        if has_scheme_prefix_ci(specifier, "vael:") {
            return Ok(NpmReferrerResolution::VaelBuiltin(specifier.to_owned()));
        }
        if has_scheme_prefix_ci(specifier, "node:") {
            return Ok(NpmReferrerResolution::NodeBuiltin(specifier.to_owned()));
        }

        let parsed_ref = parse_virtual_url(referrer)?;
        let ref_instance_id = self
            .by_url_identity
            .get(&(
                parsed_ref.registry_host.clone(),
                parsed_ref.name.clone(),
                parsed_ref.version.clone(),
                parsed_ref.ctx.clone(),
            ))
            .ok_or_else(|| ResolverError::UnresolvedTarget {
                reason: format!("referrer `{referrer}` is not in resolved graph"),
            })?;
        let ref_pkg = &self.instances[ref_instance_id];

        // Relative import inside the same package instance.
        if specifier.starts_with("./") || specifier.starts_with("../") {
            // Same pre-join guard as `resolve_cjs_relative`: reject
            // `%`/`?`/control/non-standalone-`#` before `Url::join`
            // can decode `%2e%2e` or `%23` into path structure.
            if specifier.contains(['%', '?'])
                || specifier.chars().any(char::is_control)
                || !hash_only_as_standalone_segment(specifier)
            {
                return Err(ResolverError::DisallowedImport {
                    referrer: referrer.to_string(),
                    specifier: specifier.to_owned(),
                    reason: "relative import contains forbidden character (`%`, `?`, control, or non-standalone `#`)"
                        .to_owned(),
                });
            }
            let joined = referrer
                .join(&normalize_relative_for_url_join(specifier))
                .map_err(|err| ResolverError::DisallowedImport {
                    referrer: referrer.to_string(),
                    specifier: specifier.to_owned(),
                    reason: err.to_string(),
                })?;
            let parsed_target =
                parse_virtual_url(&joined).map_err(|err| ResolverError::DisallowedImport {
                    referrer: referrer.to_string(),
                    specifier: specifier.to_owned(),
                    reason: err.to_string(),
                })?;
            if !parsed_ref.same_instance(&parsed_target) {
                return Err(ResolverError::DisallowedImport {
                    referrer: referrer.to_string(),
                    specifier: specifier.to_owned(),
                    reason: "relative import escaped package root".to_owned(),
                });
            }
            if let Some(url) = attribute_asset_url(ref_pkg, &parsed_target.rel_path)? {
                return Ok(NpmReferrerResolution::NpmUrl(url));
            }
            let file = ExportsResolver::classify_file_cached(
                &ref_pkg.tree,
                &self.cas,
                ref_pkg.name.as_str(),
                &parsed_target.rel_path,
                Some(&self.meta_cache),
            )?;
            return Ok(NpmReferrerResolution::NpmUrl(
                ref_pkg.virtual_url(&file.rel_path)?,
            ));
        }

        // Same-instance `npm://` URL (e.g. `import(new URL("./sub.mjs", import.meta.url).href)`).
        if specifier.starts_with("npm://") {
            let target_url =
                Url::parse(specifier).map_err(|err| ResolverError::DisallowedImport {
                    referrer: referrer.to_string(),
                    specifier: specifier.to_owned(),
                    reason: err.to_string(),
                })?;
            let parsed_target = parse_virtual_url(&target_url)?;
            if !parsed_ref.same_instance(&parsed_target) {
                return Err(ResolverError::DisallowedImport {
                    referrer: referrer.to_string(),
                    specifier: specifier.to_owned(),
                    reason: "cross-package `npm://` URL imports are forbidden".to_owned(),
                });
            }
            if let Some(url) = attribute_asset_url(ref_pkg, &parsed_target.rel_path)? {
                return Ok(NpmReferrerResolution::NpmUrl(url));
            }
            let file = ExportsResolver::classify_file_cached(
                &ref_pkg.tree,
                &self.cas,
                ref_pkg.name.as_str(),
                &parsed_target.rel_path,
                Some(&self.meta_cache),
            )?;
            return Ok(NpmReferrerResolution::NpmUrl(
                ref_pkg.virtual_url(&file.rel_path)?,
            ));
        }

        // `#...` subpath import against this package's `"imports"`.
        if specifier.starts_with('#') {
            let resolved = ExportsResolver::resolve_package_import_cached(
                &ref_pkg.tree,
                &self.cas,
                &ref_pkg.package_json,
                ref_pkg.name.as_str(),
                specifier,
                Some(&self.meta_cache),
            )?;
            match resolved {
                crate::exports::PackageImportTarget::InternalFile(file) => {
                    return Ok(NpmReferrerResolution::NpmUrl(
                        ref_pkg.virtual_url(&file.rel_path)?,
                    ));
                }
                crate::exports::PackageImportTarget::ExternalPackage { name, subpath } => {
                    let target_id = ref_pkg.resolve_declared_dep(&name).ok_or_else(|| {
                        ResolverError::DisallowedImport {
                            referrer: referrer.to_string(),
                            specifier: specifier.to_owned(),
                            reason: format!(
                                "external `#imports` target `{name}` was omitted or unresolved"
                            ),
                        }
                    })?;
                    let url = self.resolve_instance_entry(target_id, subpath.as_deref())?;
                    return Ok(NpmReferrerResolution::NpmUrl(url));
                }
            }
        }

        // Reject all disallowed schemes and filesystem paths inside npm modules.
        if specifier.starts_with('/') || specifier.contains(':') || specifier.contains('\\') {
            return Err(ResolverError::DisallowedImport {
                referrer: referrer.to_string(),
                specifier: specifier.to_owned(),
                reason: "scheme or absolute path is not allowed inside npm: packages".to_owned(),
            });
        }

        // Bare specifier: self-reference or declared dependency/optional/peer.
        let (dep_name, subpath) = split_bare_package_specifier(specifier)?;
        if dep_name == ref_pkg.name && ref_pkg.package_json.exports.is_some() {
            let url = self.resolve_instance_entry(ref_instance_id, subpath.as_deref())?;
            return Ok(NpmReferrerResolution::NpmUrl(url));
        }

        let target_id = ref_pkg.resolve_declared_dep(&dep_name).ok_or_else(|| {
            ResolverError::DisallowedImport {
                referrer: referrer.to_string(),
                specifier: specifier.to_owned(),
                reason: format!(
                    "package `{dep_name}` is not declared in dependencies, optionalDependencies, or peerDependencies of `{}`",
                    ref_pkg.name
                ),
            }
        })?;
        let url = self.resolve_instance_entry(target_id, subpath.as_deref())?;
        Ok(NpmReferrerResolution::NpmUrl(url))
    }

    /// Resolves `specifier` from an `npm://` referrer.
    ///
    /// `allow_cjs == false` is [`Self::resolve_from_npm_referrer`] plus file
    /// metadata (`--no-npm-cjs`). Attribute assets (`.json`, `.txt`, `.wasm`,
    /// and the other names
    /// [`is_import_attribute_asset`](vaeljs_module_policy::import_attr::is_import_attribute_asset)
    /// accepts) resolve as [`NpmLoadKind::Asset`] instead of being rejected as
    /// non-ESM or labelled executable JavaScript. `allow_cjs == true` uses
    /// [`ResolveMode::EsmWithCjs`]: `node`/`import`/`default`, then
    /// `node`/`require`/`default` only on a condition miss, `"main"` over
    /// bundler `"module"`, legacy-`main` extension probe, and
    /// [`npm_load_kind`](vaeljs_module_policy::npm_load_kind). Relative
    /// `import "./foo"` stays exact.
    pub fn resolve_from_npm_referrer_with_cjs(
        &self,
        referrer: &Url,
        specifier: &str,
        allow_cjs: bool,
    ) -> Result<NpmResolveOutcome, ResolverError> {
        if !allow_cjs {
            return match self.resolve_from_npm_referrer(referrer, specifier)? {
                NpmReferrerResolution::NpmUrl(url) => Ok(NpmResolveOutcome::NpmModule(
                    self.file_for_referrer_outcome(&url)?,
                )),
                NpmReferrerResolution::VaelBuiltin(spec) => {
                    Ok(NpmResolveOutcome::VaelBuiltin(spec))
                }
                NpmReferrerResolution::NodeBuiltin(spec) => {
                    Ok(NpmResolveOutcome::NodeBuiltin(spec))
                }
            };
        }
        self.resolve_npm_referrer_allowing_cjs(referrer, specifier)
    }

    /// Confined `require()` from `parent`, which must be an `npm://` URL in
    /// this graph.
    ///
    /// Does not treat bare names as Node built-ins. See
    /// [`Self::resolve_cjs_specifier_with_builtins`].
    ///
    /// An [`NpmLoadKind::Esm`] file is a **candidate** for synchronous
    /// evaluation, not a certified safe graph. This method classifies the
    /// resolved file with require conditions; it does not scan transitive
    /// static ESM edges, does not reject a graph with top-level await, and does
    /// not apply the runtime's confined file cap. The host must perform that
    /// pre-execution validation (and throw `ERR_REQUIRE_ASYNC_MODULE` for TLA)
    /// before evaluating the module or any of its dependencies.
    pub fn resolve_cjs_specifier(
        &self,
        parent: &Url,
        specifier: &str,
    ) -> Result<NpmCjsTarget, ResolverError> {
        self.resolve_cjs_specifier_with_builtins(parent, specifier, |_| false)
    }

    /// [`Self::resolve_cjs_specifier`], plus a caller-supplied bare-builtin
    /// predicate.
    ///
    /// **Precedence.** On `CjsRequire` (this method), a bare Node built-in name
    /// wins over a declared package dependency of the same name. That matches
    /// Node and spec §4.2: `require("fs")` is `node:fs` even when `fs` is also
    /// listed in `dependencies`. On `npm://` ESM `import` (see
    /// [`Self::resolve_from_npm_referrer`] and
    /// [`Self::resolve_from_npm_referrer_with_cjs`]), declared package
    /// dependencies win over bare Node names. `import "fs"` loads the declared
    /// `fs` package; only an explicit `node:fs` specifier is a built-in. That
    /// matches the npm package graph, not Node's CJS require algorithm.
    ///
    /// Phase 2B passes `vaeljs_node_core::canonical::is_known_bare_node_module`.
    /// A `true` result becomes `node:<specifier>`. The predicate is not
    /// consulted for `node:`-prefixed specifiers; those are returned as-is
    /// with a canonical `node:` scheme. Unshipped names throw in the host,
    /// not here. The predicate is not consulted by the ESM import path.
    pub fn resolve_cjs_specifier_with_builtins(
        &self,
        parent: &Url,
        specifier: &str,
        is_bare_node_builtin: impl Fn(&str) -> bool,
    ) -> Result<NpmCjsTarget, ResolverError> {
        self.resolve_cjs_specifier_impl(parent, specifier, is_bare_node_builtin, None)
    }

    /// Like [`Self::resolve_cjs_specifier_with_builtins`], charging any
    /// non-cached nested `package.json` CAS reads against `budget`.
    ///
    /// Cached manifest hits (such as repeated alias probes of the same manifest
    /// blob) neither re-open CAS files nor debit `budget`.
    pub fn resolve_cjs_specifier_with_budget(
        &self,
        parent: &Url,
        specifier: &str,
        is_bare_node_builtin: impl Fn(&str) -> bool,
        budget: &CjsDiscoveryBudget,
    ) -> Result<NpmCjsTarget, ResolverError> {
        self.resolve_cjs_specifier_impl(parent, specifier, is_bare_node_builtin, Some(budget))
    }

    fn resolve_cjs_specifier_impl(
        &self,
        parent: &Url,
        specifier: &str,
        is_bare_node_builtin: impl Fn(&str) -> bool,
        budget: Option<&CjsDiscoveryBudget>,
    ) -> Result<NpmCjsTarget, ResolverError> {
        if let Some(reason) = cjs_specifier_refusal(specifier) {
            return Err(ResolverError::DisallowedImport {
                referrer: parent.to_string(),
                specifier: specifier.to_owned(),
                reason: reason.to_owned(),
            });
        }
        if has_scheme_prefix_ci(specifier, "node:") {
            let Some(id) = canonical_node_specifier(specifier) else {
                return Err(ResolverError::DisallowedImport {
                    referrer: parent.to_string(),
                    specifier: specifier.to_owned(),
                    reason: "invalid node: specifier".to_owned(),
                });
            };
            return Ok(NpmCjsTarget::NodeBuiltin(id));
        }
        if is_refused_cjs_scheme(specifier) {
            return Err(ResolverError::DisallowedImport {
                referrer: parent.to_string(),
                specifier: specifier.to_owned(),
                reason: "scheme is not allowed from confined require()".to_owned(),
            });
        }

        let parsed_ref =
            parse_virtual_url(parent).map_err(|err| ResolverError::DisallowedImport {
                referrer: parent.to_string(),
                specifier: specifier.to_owned(),
                reason: err.to_string(),
            })?;
        let ref_pkg = self.package_for_identity(&parsed_ref)?;

        if has_scheme_prefix_ci(specifier, "npm://") {
            return self.resolve_cjs_virtual_url(parent, &parsed_ref, ref_pkg, specifier, budget);
        }
        // `require(".")` is the package entry (exports `"."` / `main`), matching
        // the confined-CJS contract used by dual-package probes. Root-normalizing
        // relative specifiers (`require("./")` at package root, `require("..")`
        // from depth 1, `require("../..")` from depth 2) also resolve the
        // package entry via `resolve_cjs_package_root`, falling back to legacy
        // `main`/index probing only on condition miss (never on explicit `null`
        // denial). Nested directory specifiers such as `require("./sub/")`
        // probe that subdirectory's `package.json` / `index.*`. A URL join of
        // `./` produces an empty segment that `validate_subpath` rejects.
        if specifier == "." {
            return Ok(NpmCjsTarget::File(self.resolve_instance_file(
                &ref_pkg.instance_id,
                None,
                ResolveMode::CjsRequireEsm,
                budget,
            )?));
        }
        if is_cjs_directory_specifier(specifier)
            || specifier.starts_with("./")
            || specifier.starts_with("../")
        {
            return self.resolve_cjs_relative(parent, &parsed_ref, ref_pkg, specifier, budget);
        }
        if specifier.starts_with('#') {
            return self.resolve_cjs_hash_import(parent, ref_pkg, specifier, budget);
        }
        if is_bare_node_builtin(specifier) {
            return Ok(NpmCjsTarget::NodeBuiltin(format!("node:{specifier}")));
        }
        self.resolve_cjs_bare(parent, ref_pkg, specifier, budget)
    }

    /// Reads and content-verifies a resolved virtual `npm://` URL directly from
    /// [`CasStore`], returning owned bytes and strict ESM classification.
    pub fn load_module_verified(&self, url: &Url) -> Result<LoadedNpmModule, ResolverError> {
        let parsed = parse_virtual_url(url)?;
        let instance_id = self
            .by_url_identity
            .get(&(
                parsed.registry_host,
                parsed.name,
                parsed.version,
                parsed.ctx,
            ))
            .ok_or_else(|| ResolverError::UnresolvedTarget {
                reason: format!("module URL `{url}` does not belong to resolved graph"),
            })?;
        let pkg = &self.instances[instance_id];

        // Verify .tree on disk matches expected tree_sha256 before trusting file metadata.
        let _verified_tree = PackageTree::load_verified(
            self.cas.cache_root(),
            &pkg.registry_origin,
            &pkg.integrity,
            Some(&pkg.tree_sha256),
        )?
        .ok_or_else(|| ResolverError::UnresolvedTarget {
            reason: format!("missing .tree manifest for `{instance_id}`"),
        })?;

        let classified = ExportsResolver::classify_file_cached(
            &pkg.tree,
            &self.cas,
            pkg.name.as_str(),
            &parsed.rel_path,
            Some(&self.meta_cache),
        )?;
        let entry =
            pkg.tree
                .get_file(&parsed.rel_path)
                .ok_or_else(|| ExportsError::MissingTargetFile {
                    package: pkg.name.to_string(),
                    target: parsed.rel_path.clone(),
                })?;
        let bytes = self.cas.read_verified(&entry.sha256, entry.size)?;
        let canonical_url = pkg.virtual_url(&classified.rel_path)?;
        Ok(LoadedNpmModule {
            url: canonical_url,
            bytes,
            format: classified.format,
            package_type: classified.package_type,
        })
    }

    /// Reads verified CAS bytes for `url` without an ESM classification.
    ///
    /// Used for `with { type: "json" | "text" | "bytes" }`. The tree manifest
    /// and file digest are still verified. Native binaries stay excluded.
    pub fn read_pinned_bytes(&self, url: &Url) -> Result<Vec<u8>, ResolverError> {
        read_pinned_bytes_impl(self, url)
    }

    fn resolve_npm_referrer_allowing_cjs(
        &self,
        referrer: &Url,
        specifier: &str,
    ) -> Result<NpmResolveOutcome, ResolverError> {
        if has_scheme_prefix_ci(specifier, "vael:") {
            return Ok(NpmResolveOutcome::VaelBuiltin(specifier.to_owned()));
        }
        if has_scheme_prefix_ci(specifier, "node:") {
            return Ok(NpmResolveOutcome::NodeBuiltin(specifier.to_owned()));
        }
        let parsed_ref = parse_virtual_url(referrer)?;
        let ref_pkg = self.package_for_identity(&parsed_ref)?;

        if specifier.starts_with("./") || specifier.starts_with("../") {
            // Same pre-join guard as `resolve_cjs_relative`: reject
            // `%`/`?`/control/non-standalone-`#` before `Url::join`
            // can decode `%2e%2e` or `%23` into path structure.
            if specifier.contains(['%', '?'])
                || specifier.chars().any(char::is_control)
                || !hash_only_as_standalone_segment(specifier)
            {
                return Err(ResolverError::DisallowedImport {
                    referrer: referrer.to_string(),
                    specifier: specifier.to_owned(),
                    reason: "relative import contains forbidden character (`%`, `?`, control, or non-standalone `#`)"
                        .to_owned(),
                });
            }
            let joined = referrer
                .join(&normalize_relative_for_url_join(specifier))
                .map_err(|err| ResolverError::DisallowedImport {
                    referrer: referrer.to_string(),
                    specifier: specifier.to_owned(),
                    reason: err.to_string(),
                })?;
            let parsed_target =
                parse_virtual_url(&joined).map_err(|err| ResolverError::DisallowedImport {
                    referrer: referrer.to_string(),
                    specifier: specifier.to_owned(),
                    reason: err.to_string(),
                })?;
            if !parsed_ref.same_instance(&parsed_target) {
                return Err(ResolverError::DisallowedImport {
                    referrer: referrer.to_string(),
                    specifier: specifier.to_owned(),
                    reason: "relative import escaped package root".to_owned(),
                });
            }
            if let Some(file) = attribute_asset_file(ref_pkg, &parsed_target.rel_path)? {
                return Ok(NpmResolveOutcome::NpmModule(file));
            }
            let target = ExportsResolver::classify_npm_path_cached(
                &ref_pkg.tree,
                &self.cas,
                ref_pkg.name.as_str(),
                &parsed_target.rel_path,
                ResolveMode::EsmWithCjs,
                false,
                Some(&self.meta_cache),
                None,
            )?;
            return Ok(NpmResolveOutcome::NpmModule(file_from_target(
                ref_pkg, target,
            )?));
        }

        if specifier.starts_with("npm://") {
            let target_url =
                Url::parse(specifier).map_err(|err| ResolverError::DisallowedImport {
                    referrer: referrer.to_string(),
                    specifier: specifier.to_owned(),
                    reason: err.to_string(),
                })?;
            let parsed_target = parse_virtual_url(&target_url)?;
            if !parsed_ref.same_instance(&parsed_target) {
                return Err(ResolverError::DisallowedImport {
                    referrer: referrer.to_string(),
                    specifier: specifier.to_owned(),
                    reason: "cross-package `npm://` URL imports are forbidden".to_owned(),
                });
            }
            if let Some(file) = attribute_asset_file(ref_pkg, &parsed_target.rel_path)? {
                return Ok(NpmResolveOutcome::NpmModule(file));
            }
            let target = ExportsResolver::classify_npm_path_cached(
                &ref_pkg.tree,
                &self.cas,
                ref_pkg.name.as_str(),
                &parsed_target.rel_path,
                ResolveMode::EsmWithCjs,
                false,
                Some(&self.meta_cache),
                None,
            )?;
            return Ok(NpmResolveOutcome::NpmModule(file_from_target(
                ref_pkg, target,
            )?));
        }

        if specifier.starts_with('#') {
            return self.resolve_hash_import(referrer, ref_pkg, specifier, ResolveMode::EsmWithCjs);
        }

        if specifier.starts_with('/') || specifier.contains(':') || specifier.contains('\\') {
            return Err(ResolverError::DisallowedImport {
                referrer: referrer.to_string(),
                specifier: specifier.to_owned(),
                reason: "scheme or absolute path is not allowed inside npm: packages".to_owned(),
            });
        }

        let (dep_name, subpath) = split_bare_package_specifier(specifier)?;
        if dep_name == ref_pkg.name && ref_pkg.package_json.exports.is_some() {
            let file = self.resolve_instance_file(
                &ref_pkg.instance_id,
                subpath.as_deref(),
                ResolveMode::EsmWithCjs,
                None,
            )?;
            return Ok(NpmResolveOutcome::NpmModule(file));
        }
        let target_id = ref_pkg.resolve_declared_dep(&dep_name).ok_or_else(|| {
            ResolverError::DisallowedImport {
                referrer: referrer.to_string(),
                specifier: specifier.to_owned(),
                reason: format!(
                    "package `{dep_name}` is not declared in dependencies, optionalDependencies, or peerDependencies of `{}`",
                    ref_pkg.name
                ),
            }
        })?;
        Ok(NpmResolveOutcome::NpmModule(self.resolve_instance_file(
            target_id,
            subpath.as_deref(),
            ResolveMode::EsmWithCjs,
            None,
        )?))
    }

    fn resolve_cjs_virtual_url(
        &self,
        parent: &Url,
        parsed_ref: &ParsedVirtualUrl,
        ref_pkg: &ResolvedNpmPackage,
        specifier: &str,
        budget: Option<&CjsDiscoveryBudget>,
    ) -> Result<NpmCjsTarget, ResolverError> {
        let target_url = Url::parse(specifier).map_err(|err| ResolverError::DisallowedImport {
            referrer: parent.to_string(),
            specifier: specifier.to_owned(),
            reason: err.to_string(),
        })?;
        let parsed_target =
            parse_virtual_url(&target_url).map_err(|err| ResolverError::DisallowedImport {
                referrer: parent.to_string(),
                specifier: specifier.to_owned(),
                reason: err.to_string(),
            })?;
        if !parsed_ref.same_instance(&parsed_target) {
            return Err(ResolverError::DisallowedImport {
                referrer: parent.to_string(),
                specifier: specifier.to_owned(),
                reason: "cross-package `npm://` URL imports are forbidden".to_owned(),
            });
        }
        let target = ExportsResolver::classify_npm_path_cached(
            &ref_pkg.tree,
            &self.cas,
            ref_pkg.name.as_str(),
            &parsed_target.rel_path,
            ResolveMode::CjsRequireEsm,
            true,
            Some(&self.meta_cache),
            budget,
        )?;
        Ok(NpmCjsTarget::File(file_from_target(ref_pkg, target)?))
    }

    fn resolve_cjs_relative(
        &self,
        parent: &Url,
        parsed_ref: &ParsedVirtualUrl,
        ref_pkg: &ResolvedNpmPackage,
        specifier: &str,
        budget: Option<&CjsDiscoveryBudget>,
    ) -> Result<NpmCjsTarget, ResolverError> {
        if specifier.contains(['%', '?'])
            || specifier.chars().any(char::is_control)
            || !hash_only_as_standalone_segment(specifier)
        {
            return Err(ResolverError::DisallowedImport {
                referrer: parent.to_string(),
                specifier: specifier.to_owned(),
                reason: "relative import contains forbidden character (`%`, `?`, control, or non-standalone `#`)"
                    .to_owned(),
            });
        }
        let parent_dir = match parsed_ref.rel_path.rsplit_once('/') {
            Some((dir, _)) => dir,
            None => "",
        };
        let rel = join_cjs_directory(parent_dir, specifier).map_err(|reason| {
            ResolverError::DisallowedImport {
                referrer: parent.to_string(),
                specifier: specifier.to_owned(),
                reason,
            }
        })?;
        if rel.is_empty() {
            return self.resolve_cjs_package_root(ref_pkg, budget);
        }
        let clean = validate_subpath(&rel).map_err(|err| ResolverError::DisallowedImport {
            referrer: parent.to_string(),
            specifier: specifier.to_owned(),
            reason: err.to_string(),
        })?;
        let target = ExportsResolver::classify_npm_path_cached(
            &ref_pkg.tree,
            &self.cas,
            ref_pkg.name.as_str(),
            &clean,
            ResolveMode::CjsRequireEsm,
            true,
            Some(&self.meta_cache),
            budget,
        )?;
        Ok(NpmCjsTarget::File(file_from_target(ref_pkg, target)?))
    }

    /// Resolves a relative CJS specifier that normalized to the package root
    /// (such as `require("../..")` or `require("..")` from a nested file) to `.`
    /// (`exports["."]` / `main` / `index.*`), preserving explicit conditional
    /// `null` denial without falling back to legacy `main` or `index.*`.
    fn resolve_cjs_package_root(
        &self,
        ref_pkg: &ResolvedNpmPackage,
        budget: Option<&CjsDiscoveryBudget>,
    ) -> Result<NpmCjsTarget, ResolverError> {
        match ExportsResolver::resolve_package_root_outcome_cached(
            &ref_pkg.tree,
            &self.cas,
            &ref_pkg.package_json,
            ref_pkg.name.as_str(),
            ResolveMode::CjsRequireEsm,
            Some(&self.meta_cache),
            budget,
        )? {
            RootExportOutcome::Found(target) => {
                Ok(NpmCjsTarget::File(file_from_target(ref_pkg, target)?))
            }
            RootExportOutcome::Blocked(err) => Err(err.into()),
            RootExportOutcome::Miss => {
                let target = ExportsResolver::classify_npm_path_cached(
                    &ref_pkg.tree,
                    &self.cas,
                    ref_pkg.name.as_str(),
                    "",
                    ResolveMode::CjsRequireEsm,
                    true,
                    Some(&self.meta_cache),
                    budget,
                )?;
                Ok(NpmCjsTarget::File(file_from_target(ref_pkg, target)?))
            }
        }
    }

    fn resolve_cjs_hash_import(
        &self,
        parent: &Url,
        ref_pkg: &ResolvedNpmPackage,
        specifier: &str,
        budget: Option<&CjsDiscoveryBudget>,
    ) -> Result<NpmCjsTarget, ResolverError> {
        match self.hash_import_target(
            parent,
            ref_pkg,
            specifier,
            ResolveMode::CjsRequireEsm,
            budget,
        )? {
            HashImport::File(file) => Ok(NpmCjsTarget::File(file)),
            HashImport::External(file) => Ok(NpmCjsTarget::File(file)),
        }
    }

    fn resolve_cjs_bare(
        &self,
        parent: &Url,
        ref_pkg: &ResolvedNpmPackage,
        specifier: &str,
        budget: Option<&CjsDiscoveryBudget>,
    ) -> Result<NpmCjsTarget, ResolverError> {
        let (dep_name, subpath) = split_bare_package_specifier(specifier).map_err(|err| {
            ResolverError::DisallowedImport {
                referrer: parent.to_string(),
                specifier: specifier.to_owned(),
                reason: err.to_string(),
            }
        })?;
        if dep_name == ref_pkg.name && ref_pkg.package_json.exports.is_some() {
            return Ok(NpmCjsTarget::File(self.resolve_instance_file(
                &ref_pkg.instance_id,
                subpath.as_deref(),
                ResolveMode::CjsRequireEsm,
                budget,
            )?));
        }
        let target_id = ref_pkg.resolve_declared_dep(&dep_name).ok_or_else(|| {
            ResolverError::DisallowedImport {
                referrer: parent.to_string(),
                specifier: specifier.to_owned(),
                reason: format!(
                    "package `{dep_name}` is not declared in dependencies, optionalDependencies, or peerDependencies of `{}`",
                    ref_pkg.name
                ),
            }
        })?;
        Ok(NpmCjsTarget::File(self.resolve_instance_file(
            target_id,
            subpath.as_deref(),
            ResolveMode::CjsRequireEsm,
            budget,
        )?))
    }

    fn resolve_hash_import(
        &self,
        referrer: &Url,
        ref_pkg: &ResolvedNpmPackage,
        specifier: &str,
        mode: ResolveMode,
    ) -> Result<NpmResolveOutcome, ResolverError> {
        match self.hash_import_target(referrer, ref_pkg, specifier, mode, None)? {
            HashImport::File(file) | HashImport::External(file) => {
                Ok(NpmResolveOutcome::NpmModule(file))
            }
        }
    }

    fn hash_import_target(
        &self,
        referrer: &Url,
        ref_pkg: &ResolvedNpmPackage,
        specifier: &str,
        mode: ResolveMode,
        budget: Option<&CjsDiscoveryBudget>,
    ) -> Result<HashImport, ResolverError> {
        let resolved = ExportsResolver::resolve_package_import_target_cached(
            &ref_pkg.tree,
            &self.cas,
            &ref_pkg.package_json,
            ref_pkg.name.as_str(),
            specifier,
            mode,
            Some(&self.meta_cache),
            budget,
        )?;
        match resolved {
            NpmImportTarget::Internal(target) => {
                Ok(HashImport::File(file_from_target(ref_pkg, target)?))
            }
            NpmImportTarget::External { name, subpath } => {
                let target_id = ref_pkg.resolve_declared_dep(&name).ok_or_else(|| {
                    ResolverError::DisallowedImport {
                        referrer: referrer.to_string(),
                        specifier: specifier.to_owned(),
                        reason: format!(
                            "external `#imports` target `{name}` was omitted or unresolved"
                        ),
                    }
                })?;
                Ok(HashImport::External(self.resolve_instance_file(
                    target_id,
                    subpath.as_deref(),
                    mode,
                    budget,
                )?))
            }
        }
    }

    fn resolve_instance_file(
        &self,
        instance_id: &str,
        subpath: Option<&str>,
        mode: ResolveMode,
        budget: Option<&CjsDiscoveryBudget>,
    ) -> Result<NpmResolvedFile, ResolverError> {
        let pkg =
            self.instances
                .get(instance_id)
                .ok_or_else(|| ResolverError::UnresolvedTarget {
                    reason: format!("unknown package instance `{instance_id}`"),
                })?;
        let target = ExportsResolver::resolve_package_target_cached(
            &pkg.tree,
            &self.cas,
            &pkg.package_json,
            pkg.name.as_str(),
            subpath,
            mode,
            Some(&self.meta_cache),
            budget,
        )?;
        file_from_target(pkg, target)
    }

    pub(crate) fn package_for_identity(
        &self,
        parsed: &ParsedVirtualUrl,
    ) -> Result<&ResolvedNpmPackage, ResolverError> {
        let instance_id = self
            .by_url_identity
            .get(&(
                parsed.registry_host.clone(),
                parsed.name.clone(),
                parsed.version.clone(),
                parsed.ctx.clone(),
            ))
            .ok_or_else(|| ResolverError::UnresolvedTarget {
                reason: format!(
                    "referrer `npm://{}/{}/{}/{}/{}` is not in resolved graph",
                    parsed.registry_host, parsed.name, parsed.version, parsed.ctx, parsed.rel_path
                ),
            })?;
        Ok(&self.instances[instance_id])
    }

    #[cfg(test)]
    fn insert_test_instance(&mut self, pkg: ResolvedNpmPackage) {
        self.by_url_identity.insert(
            (
                pkg.registry_host.clone(),
                pkg.name.clone(),
                pkg.version.clone(),
                pkg.ctx.clone(),
            ),
            pkg.instance_id.clone(),
        );
        self.instances.insert(pkg.instance_id.clone(), pkg);
    }

    fn file_for_url(&self, url: &Url) -> Result<NpmResolvedFile, ResolverError> {
        let parsed = parse_virtual_url(url)?;
        let pkg = self.package_for_identity(&parsed)?;
        let target = ExportsResolver::classify_npm_path_cached(
            &pkg.tree,
            &self.cas,
            pkg.name.as_str(),
            &parsed.rel_path,
            ResolveMode::EsmOnly,
            false,
            Some(&self.meta_cache),
            None,
        )?;
        file_from_target(pkg, target)
    }

    /// Like [`Self::file_for_url`], but an import-attribute asset is
    /// [`NpmLoadKind::Asset`] rather than an ESM classification failure.
    fn file_for_referrer_outcome(&self, url: &Url) -> Result<NpmResolvedFile, ResolverError> {
        let parsed = parse_virtual_url(url)?;
        let pkg = self.package_for_identity(&parsed)?;
        if let Some(file) = attribute_asset_file(pkg, &parsed.rel_path)? {
            return Ok(file);
        }
        self.file_for_url(url)
    }
}

enum HashImport {
    File(NpmResolvedFile),
    External(NpmResolvedFile),
}

/// Reads verified CAS bytes for an `npm://` URL without requiring an ESM
/// classification.
///
/// The package tree is re-verified and the file is read with `O_NOFOLLOW`,
/// exact size, and SHA-256. Native binaries stay excluded. Callers that want
/// an executable module still use [`ResolvedNpmGraph::load_module_verified`].
fn read_pinned_bytes_impl(graph: &ResolvedNpmGraph, url: &Url) -> Result<Vec<u8>, ResolverError> {
    let parsed = parse_virtual_url(url)?;
    let pkg = graph.package_for_identity(&parsed)?;
    let _verified_tree = PackageTree::load_verified(
        graph.cas.cache_root(),
        &pkg.registry_origin,
        &pkg.integrity,
        Some(&pkg.tree_sha256),
    )?
    .ok_or_else(|| ResolverError::UnresolvedTarget {
        reason: format!("missing .tree manifest for `{}`", pkg.instance_id),
    })?;
    if pkg.tree.is_skipped_native(&parsed.rel_path) {
        return Err(ExportsError::ExcludedNativeBinary {
            package: pkg.name.to_string(),
            target: parsed.rel_path,
        }
        .into());
    }
    let entry =
        pkg.tree
            .get_file(&parsed.rel_path)
            .ok_or_else(|| ExportsError::MissingTargetFile {
                package: pkg.name.to_string(),
                target: parsed.rel_path.clone(),
            })?;
    Ok(graph.cas.read_verified(&entry.sha256, entry.size)?)
}

fn attribute_asset_url(
    pkg: &ResolvedNpmPackage,
    rel_path: &str,
) -> Result<Option<Url>, ResolverError> {
    match ExportsResolver::existing_attribute_asset(&pkg.tree, pkg.name.as_str(), rel_path)? {
        Some(path) => Ok(Some(pkg.virtual_url(&path)?)),
        None => Ok(None),
    }
}

fn attribute_asset_file(
    pkg: &ResolvedNpmPackage,
    rel_path: &str,
) -> Result<Option<NpmResolvedFile>, ResolverError> {
    let Some(path) =
        ExportsResolver::existing_attribute_asset(&pkg.tree, pkg.name.as_str(), rel_path)?
    else {
        return Ok(None);
    };
    let entry = pkg
        .tree
        .get_file(&path)
        .ok_or_else(|| ExportsError::MissingTargetFile {
            package: pkg.name.to_string(),
            target: path.clone(),
        })?;
    // The engine loader re-reads the CAS and applies the requested attribute.
    // Asset is not executable. An untyped import fails closed in
    // `source_for_kind` and in the ESM classifier; `with { type }` reads the
    // verified bytes without consulting this kind.
    let load_kind = NpmLoadKind::Asset;
    Ok(Some(NpmResolvedFile {
        url: pkg.virtual_url(&path)?,
        rel_path: path,
        sha256: entry.sha256.clone(),
        size: entry.size,
        load_kind,
        package_type: PackageType::Unspecified,
        is_cjs_extension: false,
    }))
}

/// Normalizes a package-internal relative specifier for a `Url::join`
/// against an `npm://` referrer: consecutive slashes collapse (`.//x` is
/// `./x` in Node/POSIX) and standalone `#` directory segments are
/// percent-encoded so they cannot start a URL fragment. Traversal
/// segments are preserved for the join + same-instance + subpath checks
/// that follow, which still reject any escape from the package root.
fn normalize_relative_for_url_join(specifier: &str) -> String {
    encode_hash_segments(&collapse_consecutive_slashes(specifier))
}

fn file_from_target(
    pkg: &ResolvedNpmPackage,
    target: ResolvedNpmTarget,
) -> Result<NpmResolvedFile, ResolverError> {
    Ok(NpmResolvedFile {
        url: pkg.virtual_url(&target.rel_path)?,
        rel_path: target.rel_path,
        sha256: target.sha256,
        size: target.size,
        load_kind: target.load_kind,
        package_type: target.package_type,
        is_cjs_extension: target.is_cjs_extension,
    })
}

fn is_cjs_directory_specifier(specifier: &str) -> bool {
    specifier == ".."
        || ((specifier.starts_with("./") || specifier.starts_with("../"))
            && specifier.ends_with('/'))
}

/// Joins `specifier` onto the directory of the requiring file.
///
/// `..` that leaves the package root is rejected. `.` segments and a trailing
/// slash collapse. The result may be empty, which probes the package root.
fn join_cjs_directory(parent_dir: &str, specifier: &str) -> Result<String, String> {
    let mut parts: Vec<&str> = if parent_dir.is_empty() {
        Vec::new()
    } else {
        parent_dir
            .split('/')
            .filter(|seg| !seg.is_empty())
            .collect()
    };
    let body = specifier.trim_end_matches('/');
    for segment in body.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            if parts.pop().is_none() {
                return Err("relative import escaped package root".to_owned());
            }
            continue;
        }
        if segment.eq_ignore_ascii_case("node_modules")
            || segment.contains('\\')
            || segment.contains('\0')
            || has_windows_drive_prefix(segment)
        {
            return Err("relative directory import is not allowed".to_owned());
        }
        parts.push(segment);
    }
    Ok(parts.join("/"))
}

fn cjs_specifier_refusal(specifier: &str) -> Option<&'static str> {
    if specifier.is_empty() {
        return Some("empty specifier is not allowed from confined require()");
    }
    if specifier.contains('\0') {
        return Some("NUL byte is not allowed from confined require()");
    }
    if specifier.contains('\\') {
        return Some("backslash is not allowed from confined require()");
    }
    if specifier.starts_with("//") {
        return Some("UNC path is not allowed from confined require()");
    }
    if specifier.starts_with('/') || has_windows_drive_prefix(specifier) {
        return Some("absolute path is not allowed from confined require()");
    }
    None
}

fn canonical_node_specifier(specifier: &str) -> Option<String> {
    if !has_scheme_prefix_ci(specifier, "node:") {
        return None;
    }
    let rest = &specifier["node:".len()..];
    if rest.is_empty() || rest.contains('\0') || rest.contains('\\') {
        return None;
    }
    Some(format!("node:{rest}"))
}

fn is_refused_cjs_scheme(specifier: &str) -> bool {
    if has_scheme_prefix_ci(specifier, "npm://") {
        return false;
    }
    // `node:` is handled before this check. Every other scheme, including
    // `file:`, `http:`, `https:`, `gh:`, `github:`, `jsr:`, `data:`, `blob:`,
    // `vael:`, and `vael-*`, is refused. A colon in a bare package name is
    // already illegal, so this does not reject a valid dependency.
    specifier.contains(':')
}

/// Engine-neutral peer-context-isolated npm dependency graph resolver.
///
/// By default ([`NpmGraphResolver::with_auto_install_peers`]) required
/// `peerDependencies` that no declared root or ancestor provides are
/// auto-installed (npm 7+ / Bun ergonomics): the peer is synthesized as a
/// non-root instance in the shared root peer scope, so every sibling binds
/// the same singleton and user code cannot bare-import it unless the
/// project manifest declares it. Optional peers are never auto-installed,
/// an incompatible version already present in a peer scope still fails
/// with [`ResolverError::PeerDependencyMismatch`], and mutual peer cycles
/// (root `A` peer-depends on `B`, `B` peer-depends on `A`) fail cleanly
/// with [`ResolverError::MissingPeerDependency`] instead of looping.
/// Set `auto_install_peers` to `false` (`--no-peer`) for the strict
/// behaviour where an undeclared missing required peer is an error;
/// peers present in [`NpmGraphResolver::declared_peer_pins`] are still
/// synthesized from their declared/locked pins.
pub struct NpmGraphResolver<'a, R: NpmRegistry + ?Sized> {
    registry: &'a R,
    ingestor: TarballIngestor,
    limits: NpmLimits,
    platform: TargetPlatform,
    authenticate_cached_trees: bool,
    auto_install_peers: bool,
    auto_peer_pins: BTreeMap<PackageName, VersionConstraint>,
    declared_peer_pins: BTreeMap<PackageName, VersionConstraint>,
}

impl<'a, R: NpmRegistry + ?Sized> NpmGraphResolver<'a, R> {
    /// Creates a resolver backed by `registry` and `cas` using default limits
    /// and [`TargetPlatform::current`].
    pub fn new(registry: &'a R, cas: CasStore) -> Self {
        let limits = NpmLimits::default();
        Self {
            registry,
            ingestor: TarballIngestor::new(cas, limits),
            limits,
            platform: TargetPlatform::current(),
            authenticate_cached_trees: false,
            auto_install_peers: true,
            auto_peer_pins: BTreeMap::new(),
            declared_peer_pins: BTreeMap::new(),
        }
    }

    /// Enables or disables auto-installation of missing required
    /// `peerDependencies` (default `true`). When `false`, an undeclared
    /// missing required peer fails with
    /// [`ResolverError::MissingPeerDependency`]; peers in
    /// [`Self::declared_peer_pins`] are still synthesized on demand.
    pub fn with_auto_install_peers(mut self, enabled: bool) -> Self {
        self.auto_install_peers = enabled;
        self
    }

    /// Returns whether missing required peers are auto-installed.
    #[must_use]
    pub fn auto_install_peers(&self) -> bool {
        self.auto_install_peers
    }

    /// Pins the constraint used when auto-installing a peer fetched
    /// under `name`, overriding the dependent's declared peer range.
    /// Pins are keyed strictly by fetch name, never by a peer's
    /// caller-private alias bind name. Lockfile resolution uses this for
    /// already-locked sibling roots and project resolution for
    /// manifest-declared dependencies, so an explicit declaration always
    /// beats the synthesized range. An incompatible pin still fails
    /// closed with [`ResolverError::PeerDependencyMismatch`].
    pub fn with_auto_peer_pins(mut self, pins: BTreeMap<PackageName, VersionConstraint>) -> Self {
        self.auto_peer_pins = pins;
        self
    }

    /// Declares peer pins for packages the project already declares, keyed
    /// strictly by fetch name. A missing required peer present here is
    /// synthesized on demand from its declared/locked pin even when
    /// auto-installation is disabled (`--no-peer`), because the project
    /// explicitly declares that peer; it is bound as a peer instance
    /// (`is_auto_peer`) without entering `graph.roots`. Use
    /// [`declared_lockfile_pins`] to seed these from manifest declarations
    /// and `vael.lock` specifiers (exact locked version when pinned,
    /// otherwise the manifest range).
    pub fn with_declared_peer_pins(
        mut self,
        pins: BTreeMap<PackageName, VersionConstraint>,
    ) -> Self {
        self.declared_peer_pins = pins;
        self
    }

    /// Returns the declared-peer pins.
    #[must_use]
    pub fn declared_peer_pins(&self) -> &BTreeMap<PackageName, VersionConstraint> {
        &self.declared_peer_pins
    }

    /// Overrides resource limits.
    pub fn with_limits(mut self, limits: NpmLimits) -> Self {
        self.ingestor = TarballIngestor::new(self.ingestor.cas().clone(), limits);
        self.limits = limits;
        self
    }

    /// Overrides the target platform used for `os`/`cpu`/`libc` checks.
    pub fn with_platform(mut self, platform: TargetPlatform) -> Self {
        self.platform = platform;
        self
    }

    pub(crate) fn with_authenticated_cached_trees(mut self, enabled: bool) -> Self {
        self.authenticate_cached_trees = enabled;
        self
    }

    /// Resolves a list of `npm:` specifiers with mutual sibling peer visibility.
    pub fn resolve_specifiers(
        &self,
        specifiers: &[NpmSpecifier],
    ) -> Result<ResolvedNpmGraph, ResolverError> {
        let requests: Vec<NpmRootRequest> = specifiers
            .iter()
            .map(NpmRootRequest::from_specifier)
            .collect::<Result<_, _>>()?;
        self.resolve_requests(&requests)
    }

    /// Resolves a list of [`NpmRootRequest`]s with mutual sibling peer visibility.
    pub fn resolve_requests(
        &self,
        requests: &[NpmRootRequest],
    ) -> Result<ResolvedNpmGraph, ResolverError> {
        let origin = self
            .registry
            .registry_origin()
            .trim_end_matches('/')
            .to_owned();
        let origin_url = Url::parse(&origin).map_err(|err| ResolverError::Registry {
            package: "<registry>".to_owned(),
            reason: err.to_string(),
        })?;
        let registry_host = origin_url
            .host_str()
            .ok_or_else(|| ResolverError::Registry {
                package: "<registry>".to_owned(),
                reason: "registry origin has no host".to_owned(),
            })?
            .to_owned();

        let mut state = ResolutionState {
            resolver: self,
            packuments: BTreeMap::new(),
            single_packuments: BTreeMap::new(),
            oversized_full_packuments: BTreeSet::new(),
            artifacts: BTreeMap::new(),
            nodes: Vec::new(),
            active_stack: Vec::new(),
            completed_by_art: BTreeMap::new(),
            resolution_steps: 0,
            max_resolution_steps: self.limits.max_graph_packages.saturating_mul(16),
        };

        // Step 1: Select and load root artifacts upfront so sibling roots can see
        // each other regardless of import order (e.g. `react-dom` before `react`).
        struct PreparedRoot {
            request: NpmRootRequest,
            artifact_key: Option<String>,
            required_peers: BTreeSet<PackageName>,
            optional_peers: BTreeSet<PackageName>,
            /// Alias binding name for a synthesized auto-peer root.
            /// `None` for declared roots and for peers whose binding
            /// name equals the fetched package name.
            bind_name: Option<PackageName>,
            /// Synthesized auto-peer roots are resolved into the shared
            /// root peer scope but never recorded in `roots`.
            is_auto_peer: bool,
        }
        impl HasPeerNames for PreparedRoot {
            fn pkg_name(&self) -> &PackageName {
                &self.request.name
            }
            fn required_peers(&self) -> &BTreeSet<PackageName> {
                &self.required_peers
            }
            fn optional_peers(&self) -> &BTreeSet<PackageName> {
                &self.optional_peers
            }
            fn is_present(&self) -> bool {
                self.artifact_key.is_some()
            }
        }
        let mut prepared = Vec::with_capacity(requests.len());

        for req in requests {
            state.charge_step(1)?;
            // Packument `os` / `cpu` / `libc` is checked before `load_artifact`
            // so a foreign root never fetches a tarball or charges the graph
            // budget. Optional roots omit select and download failures the same
            // way `prepare_child` does. Required roots stay fail-closed, and
            // they fail before the download.
            let meta = match state.select_version(&req.name, &req.constraint) {
                Ok((meta, _)) => meta,
                Err(err) => {
                    if req.optional {
                        prepared.push(PreparedRoot {
                            request: req.clone(),
                            artifact_key: None,
                            required_peers: BTreeSet::new(),
                            optional_peers: BTreeSet::new(),
                            bind_name: None,
                            is_auto_peer: false,
                        });
                        continue;
                    }
                    return Err(err);
                }
            };
            if !self.platform.matches(
                meta.os.as_deref(),
                meta.cpu.as_deref(),
                meta.libc.as_deref(),
            ) {
                if req.optional {
                    prepared.push(PreparedRoot {
                        request: req.clone(),
                        artifact_key: None,
                        required_peers: BTreeSet::new(),
                        optional_peers: BTreeSet::new(),
                        bind_name: None,
                        is_auto_peer: false,
                    });
                    continue;
                }
                return Err(ResolverError::UnsupportedPlatform {
                    package: req.name.to_string(),
                    version: meta.version,
                    os: self.platform.os.clone(),
                    cpu: self.platform.cpu.clone(),
                });
            }
            let art = match state.load_artifact(&req.name, &meta) {
                Ok(art) => art,
                Err(err) => {
                    if req.optional {
                        prepared.push(PreparedRoot {
                            request: req.clone(),
                            artifact_key: None,
                            required_peers: BTreeSet::new(),
                            optional_peers: BTreeSet::new(),
                            bind_name: None,
                            is_auto_peer: false,
                        });
                        continue;
                    }
                    return Err(err);
                }
            };
            if !self.platform.matches(
                art.package_json.os.as_deref(),
                art.package_json.cpu.as_deref(),
                art.package_json.libc.as_deref(),
            ) {
                if req.optional {
                    prepared.push(PreparedRoot {
                        request: req.clone(),
                        artifact_key: None,
                        required_peers: BTreeSet::new(),
                        optional_peers: BTreeSet::new(),
                        bind_name: None,
                        is_auto_peer: false,
                    });
                    continue;
                }
                return Err(ResolverError::UnsupportedPlatform {
                    package: req.name.to_string(),
                    version: meta.version.clone(),
                    os: self.platform.os.clone(),
                    cpu: self.platform.cpu.clone(),
                });
            }
            let art_key = format!("{}@{}", req.name, meta.version);
            let (required_peers, optional_peers) = collect_peer_names(
                &state.artifacts[&art_key].package_json,
                &mut state.resolution_steps,
                state.max_resolution_steps,
            )?;
            prepared.push(PreparedRoot {
                request: req.clone(),
                artifact_key: Some(art_key),
                required_peers,
                optional_peers,
                bind_name: None,
                is_auto_peer: false,
            });
        }

        // Topologically order roots by direct peer dependencies (so e.g. `react`
        // precedes `react-dom`, which precedes `@radix-ui/react-primitive`, and
        // `eslint` precedes `@eslint-community/eslint-utils`), and lazily defer
        // roots whose transitive dependencies need another unresolved root as a peer
        // using an indexed lookup and explicit work stack (no recursion).
        let root_order = topo_order_children(&prepared, &mut state)?;
        let mut roots_by_name: HashMap<PackageName, Vec<usize>> =
            HashMap::with_capacity(prepared.len());
        for (j, item) in prepared.iter().enumerate() {
            if item.artifact_key.is_some() {
                roots_by_name
                    .entry(item.request.name.clone())
                    .or_default()
                    .push(j);
            }
        }
        let mut root_peer_scope: BTreeMap<PackageName, usize> = BTreeMap::new();
        let mut root_node_ids: Vec<Option<usize>> = vec![None; prepared.len()];
        let mut visiting_roots = vec![false; prepared.len()];
        // Refcount of visiting roots by provided name (fetch name plus any
        // private alias bind name). Kept in step with every
        // `visiting_roots[idx]` transition so the visiting-provider check
        // below is O(1) instead of an O(K) scan over all roots.
        let mut visiting_names: HashMap<PackageName, usize> = HashMap::new();
        let mut done_roots = vec![false; prepared.len()];

        struct RootFrame {
            idx: usize,
            deferred_roots: BTreeSet<usize>,
        }
        let mut work_stack: Vec<RootFrame> = Vec::new();
        // `(bind, fetch, constraint)` keys already synthesized as
        // auto-peers. Prevents re-synthesis loops on peer cycles where
        // the same missing peer keeps bubbling up.
        let mut auto_peer_attempts: BTreeSet<(PackageName, PackageName, String)> = BTreeSet::new();

        for start_idx in root_order {
            if done_roots[start_idx] {
                continue;
            }
            if prepared[start_idx].artifact_key.is_none() {
                done_roots[start_idx] = true;
                continue;
            }
            if !visiting_roots[start_idx] {
                visiting_roots[start_idx] = true;
                visiting_name_inc(
                    &mut visiting_names,
                    &prepared[start_idx].request.name,
                    prepared[start_idx].bind_name.as_ref(),
                );
            }
            work_stack.push(RootFrame {
                idx: start_idx,
                deferred_roots: BTreeSet::new(),
            });

            while let Some(top) = work_stack.last_mut() {
                let idx = top.idx;
                if done_roots[idx] {
                    if visiting_roots[idx] {
                        visiting_roots[idx] = false;
                        visiting_name_dec(
                            &mut visiting_names,
                            &prepared[idx].request.name,
                            prepared[idx].bind_name.as_ref(),
                        );
                    }
                    work_stack.pop();
                    continue;
                }
                let Some(art_key) = prepared[idx].artifact_key.as_deref() else {
                    done_roots[idx] = true;
                    if visiting_roots[idx] {
                        visiting_roots[idx] = false;
                        visiting_name_dec(
                            &mut visiting_names,
                            &prepared[idx].request.name,
                            prepared[idx].bind_name.as_ref(),
                        );
                    }
                    work_stack.pop();
                    continue;
                };
                state.charge_step(1)?;
                let checkpoint = state.nodes.len();
                match state.resolve_artifact_node(
                    &prepared[idx].request.name,
                    art_key,
                    &root_peer_scope,
                ) {
                    Ok(node_id) => {
                        root_node_ids[idx] = Some(node_id);
                        // Key the shared scope strictly by fetch name. A
                        // synthesized alias auto-peer's caller-private
                        // `bind_name` must never enter the global scope:
                        // the requester still binds it via the
                        // `peer_scope.get(&fetch_name)` fallback, while an
                        // unrelated sibling peering on the real `<bind_name>`
                        // package is not poisoned into binding (or dropping)
                        // this alias instance.
                        root_peer_scope
                            .entry(prepared[idx].request.name.clone())
                            .or_insert(node_id);
                        done_roots[idx] = true;
                        if visiting_roots[idx] {
                            visiting_roots[idx] = false;
                            visiting_name_dec(
                                &mut visiting_names,
                                &prepared[idx].request.name,
                                prepared[idx].bind_name.as_ref(),
                            );
                        }
                        work_stack.pop();
                    }
                    Err(NodeResolveErr::MissingPeer(info)) => {
                        let MissingPeerInfo {
                            err,
                            bind_name,
                            fetch_name,
                            constraint: peer_range,
                        } = *info;
                        state.truncate_to(checkpoint);
                        state.charge_step(1)?;
                        // Prefer a root matching the visible binding name, falling
                        // back to the real fetch name only when no alias root exists.
                        // Declared roots always take precedence over
                        // auto-installation, so deferral runs first.
                        let find_eligible = |target: &PackageName| -> Option<usize> {
                            roots_by_name.get(target).and_then(|indices| {
                                indices
                                    .iter()
                                    .copied()
                                    .find(|&j| !done_roots[j] && !visiting_roots[j])
                            })
                        };
                        let candidate = find_eligible(&bind_name).or_else(|| {
                            (fetch_name != bind_name)
                                .then(|| find_eligible(&fetch_name))
                                .flatten()
                        });
                        if let Some(peer_idx) = candidate {
                            if top.deferred_roots.insert(peer_idx) {
                                if !visiting_roots[peer_idx] {
                                    visiting_roots[peer_idx] = true;
                                    visiting_name_inc(
                                        &mut visiting_names,
                                        &prepared[peer_idx].request.name,
                                        prepared[peer_idx].bind_name.as_ref(),
                                    );
                                }
                                work_stack.push(RootFrame {
                                    idx: peer_idx,
                                    deferred_roots: BTreeSet::new(),
                                });
                                continue;
                            }
                            return Err(err);
                        }
                        // Declared peers are checked FIRST, by fetch name:
                        // the project explicitly declares them, so they are
                        // synthesized on demand from their declared/locked
                        // pin even under `--no-peer`. Only an undeclared peer
                        // is subject to the auto-install gate.
                        let declared_pin = self.declared_peer_pins.get(&fetch_name).cloned();
                        if declared_pin.is_none() && !self.auto_install_peers {
                            return Err(err);
                        }
                        // A peer provided by a root currently on the work
                        // stack is a peer cycle (e.g. `A` peer-depends on
                        // auto-installed `B`, and `B` peer-depends on
                        // visiting `A`): that root has no node yet, so the
                        // cycle cannot be bound. Fail cleanly with the
                        // missing-peer error instead of synthesizing a
                        // duplicate or looping.
                        let visiting_provider = visiting_names.contains_key(&bind_name)
                            || visiting_names.contains_key(&fetch_name);
                        if visiting_provider {
                            return Err(err);
                        }
                        // A declared pin beats everything; otherwise an
                        // auto-peer pin (locked sibling root) beats the
                        // dependent's range. Pins are keyed strictly by
                        // fetch name, never by the caller-private bind name.
                        let constraint = declared_pin
                            .or_else(|| self.auto_peer_pins.get(&fetch_name).cloned())
                            .unwrap_or(peer_range);
                        let attempt_key = (
                            bind_name.clone(),
                            fetch_name.clone(),
                            constraint.to_string(),
                        );
                        if !auto_peer_attempts.insert(attempt_key) {
                            return Err(err);
                        }
                        state.charge_step(1)?;
                        // Charge the graph budget before any version
                        // selection or download for a synthesized peer, so
                        // a long peer chain fails closed having fetched at
                        // most `limit` packages.
                        if prepared.len() >= self.limits.max_graph_packages
                            || state.artifacts.len() >= self.limits.max_graph_packages
                            || state.nodes.len() >= self.limits.max_graph_packages
                        {
                            return Err(ResolverError::GraphLimitExceeded {
                                limit: self.limits.max_graph_packages,
                            });
                        }
                        // Synthesize the auto-peer like a required root:
                        // platform checks fail closed before any download.
                        let meta = match state.select_version(&fetch_name, &constraint) {
                            Ok((meta, _)) => meta,
                            Err(select_err) => return Err(select_err),
                        };
                        if !self.platform.matches(
                            meta.os.as_deref(),
                            meta.cpu.as_deref(),
                            meta.libc.as_deref(),
                        ) {
                            return Err(ResolverError::UnsupportedPlatform {
                                package: fetch_name.to_string(),
                                version: meta.version,
                                os: self.platform.os.clone(),
                                cpu: self.platform.cpu.clone(),
                            });
                        }
                        let art_package_json = {
                            let art = state.load_artifact(&fetch_name, &meta)?;
                            art.package_json.clone()
                        };
                        if !self.platform.matches(
                            art_package_json.os.as_deref(),
                            art_package_json.cpu.as_deref(),
                            art_package_json.libc.as_deref(),
                        ) {
                            return Err(ResolverError::UnsupportedPlatform {
                                package: fetch_name.to_string(),
                                version: meta.version.clone(),
                                os: self.platform.os.clone(),
                                cpu: self.platform.cpu.clone(),
                            });
                        }
                        let auto_art_key = format!("{}@{}", fetch_name, meta.version);
                        let (required_peers, optional_peers) = collect_peer_names(
                            &art_package_json,
                            &mut state.resolution_steps,
                            state.max_resolution_steps,
                        )?;
                        prepared.push(PreparedRoot {
                            request: NpmRootRequest {
                                name: fetch_name.clone(),
                                constraint,
                                optional: false,
                            },
                            artifact_key: Some(auto_art_key),
                            required_peers,
                            optional_peers,
                            bind_name: (bind_name != fetch_name).then_some(bind_name.clone()),
                            is_auto_peer: true,
                        });
                        let auto_idx = prepared.len() - 1;
                        // Index the synthesized peer strictly by fetch
                        // name. Indexing it under `bind_name` would let an
                        // unrelated sibling defer to this alias instance
                        // as if it provided the real package.
                        roots_by_name
                            .entry(fetch_name.clone())
                            .or_default()
                            .push(auto_idx);
                        root_node_ids.push(None);
                        visiting_roots.push(true);
                        visiting_name_inc(
                            &mut visiting_names,
                            &prepared[auto_idx].request.name,
                            prepared[auto_idx].bind_name.as_ref(),
                        );
                        done_roots.push(false);
                        top.deferred_roots.insert(auto_idx);
                        work_stack.push(RootFrame {
                            idx: auto_idx,
                            deferred_roots: BTreeSet::new(),
                        });
                        continue;
                    }
                    Err(NodeResolveErr::Fatal(err)) => {
                        state.truncate_to(checkpoint);
                        return Err(err);
                    }
                }
            }
        }

        // Step 2: Change-driven, budgeted fixed-point computation of transitive peer bindings and `<ctx>`.
        compute_contexts(&mut state)?;

        // Step 3: Canonical deduplication by `<name>@<version>~<ctx>`.
        let mut instances = BTreeMap::new();
        let mut node_to_instance = Vec::with_capacity(state.nodes.len());
        for node in &state.nodes {
            node_to_instance.push(format!("{}@{}~{}", node.name, node.version, node.ctx));
        }

        let mut by_url_identity = BTreeMap::new();
        for (idx, node) in state.nodes.iter().enumerate() {
            let instance_id = node_to_instance[idx].clone();
            if instances.contains_key(&instance_id) {
                continue;
            }
            let mut deps = BTreeMap::new();
            for (d_name, d_node) in &node.dependencies {
                deps.insert(d_name.clone(), node_to_instance[*d_node].clone());
            }
            let mut opt_deps = BTreeMap::new();
            for (d_name, d_opt) in &node.optional_dependencies {
                opt_deps.insert(
                    d_name.clone(),
                    d_opt.map(|nid| node_to_instance[nid].clone()),
                );
            }
            let mut peer_deps = BTreeMap::new();
            for (p_name, p_opt) in &node.direct_peers {
                peer_deps.insert(
                    p_name.clone(),
                    p_opt.map(|nid| node_to_instance[nid].clone()),
                );
            }

            let pkg = ResolvedNpmPackage {
                instance_id: instance_id.clone(),
                registry_host: node.registry_host.clone(),
                registry_origin: node.registry_origin.clone(),
                name: node.name.clone(),
                version: node.version.clone(),
                ctx: node.ctx.clone(),
                tarball_url: node.tarball_url.clone(),
                integrity: node.integrity.clone(),
                tree_sha256: node.tree.tree_sha256.clone(),
                tree: node.tree.clone(),
                package_json: node.package_json.clone(),
                dependencies: deps,
                optional_dependencies: opt_deps,
                peer_dependencies: peer_deps,
                script_audit: node.script_audit.clone(),
            };
            by_url_identity.insert(
                (
                    node.registry_host.clone(),
                    node.name.clone(),
                    node.version.clone(),
                    node.ctx.clone(),
                ),
                instance_id.clone(),
            );
            instances.insert(instance_id, pkg);
        }

        let mut roots = BTreeMap::new();
        for (idx, item) in prepared.iter().enumerate() {
            // Auto-installed peers live in `instances` and are bound via
            // `peer_dependencies`, but never in `roots`: user code cannot
            // bare-import an undeclared auto-installed peer.
            if item.is_auto_peer {
                continue;
            }
            let key = (
                item.request.name.clone(),
                item.request.constraint.to_string(),
            );
            let mapped = root_node_ids[idx].map(|nid| node_to_instance[nid].clone());
            roots.insert(key, mapped);
        }

        Ok(ResolvedNpmGraph {
            registry_origin: origin,
            registry_host,
            cas: self.ingestor.cas().clone(),
            meta_cache: PackageMetaCache::default(),
            roots,
            instances,
            by_url_identity,
        })
    }
}

#[derive(Clone)]
struct ChildPrep {
    bind_name: PackageName,
    fetch_name: PackageName,
    art_key: Option<String>,
    is_optional: bool,
    required_peers: BTreeSet<PackageName>,
    optional_peers: BTreeSet<PackageName>,
}

impl HasPeerNames for ChildPrep {
    fn pkg_name(&self) -> &PackageName {
        &self.bind_name
    }
    fn required_peers(&self) -> &BTreeSet<PackageName> {
        &self.required_peers
    }
    fn optional_peers(&self) -> &BTreeSet<PackageName> {
        &self.optional_peers
    }
    fn is_present(&self) -> bool {
        self.art_key.is_some()
    }
}

struct LoadedArtifact {
    registry_origin: String,
    registry_host: String,
    version: String,
    tarball_url: String,
    integrity: String,
    tree: PackageTree,
    package_json: PackageJson,
    script_audit: ScriptAudit,
}

struct WorkingNode {
    registry_origin: String,
    registry_host: String,
    name: PackageName,
    version: String,
    tarball_url: String,
    integrity: String,
    tree: PackageTree,
    package_json: PackageJson,
    script_audit: ScriptAudit,
    dependencies: BTreeMap<PackageName, usize>,
    optional_dependencies: BTreeMap<PackageName, Option<usize>>,
    direct_peers: BTreeMap<PackageName, Option<usize>>,
    transitive_peers: BTreeSet<(PackageName, Option<usize>)>,
    ctx: String,
}

/// Increment the visiting-root refcount for a root's fetch name and its
/// private alias bind name (when distinct from the fetch name).
fn visiting_name_inc(
    visiting_names: &mut HashMap<PackageName, usize>,
    fetch_name: &PackageName,
    bind_name: Option<&PackageName>,
) {
    *visiting_names.entry(fetch_name.clone()).or_default() += 1;
    if let Some(bind_name) = bind_name
        && bind_name != fetch_name
    {
        *visiting_names.entry(bind_name.clone()).or_default() += 1;
    }
}

/// Decrement the visiting-root refcount added by [`visiting_name_inc`],
/// removing names whose refcount reaches zero.
fn visiting_name_dec(
    visiting_names: &mut HashMap<PackageName, usize>,
    fetch_name: &PackageName,
    bind_name: Option<&PackageName>,
) {
    let mut names = vec![fetch_name.clone()];
    if let Some(bind_name) = bind_name
        && bind_name != fetch_name
    {
        names.push(bind_name.clone());
    }
    for name in names {
        match visiting_names.get_mut(&name) {
            Some(count) if *count > 1 => *count -= 1,
            Some(_) => {
                visiting_names.remove(&name);
            }
            None => {}
        }
    }
}

struct MissingPeerInfo {
    err: ResolverError,
    bind_name: PackageName,
    fetch_name: PackageName,
    /// Declared peer range as a constraint, used to synthesize an
    /// auto-installed peer when no declared root provides it.
    constraint: VersionConstraint,
}

enum NodeResolveErr {
    Fatal(ResolverError),
    MissingPeer(Box<MissingPeerInfo>),
}

impl From<ResolverError> for NodeResolveErr {
    fn from(err: ResolverError) -> Self {
        Self::Fatal(err)
    }
}

impl From<SemverError> for NodeResolveErr {
    fn from(err: SemverError) -> Self {
        Self::Fatal(err.into())
    }
}

struct MemoEntry {
    name: PackageName,
    node_id: usize,
    external_peers: Vec<(PackageName, Option<usize>)>,
}

struct NodeOutcome {
    node_id: usize,
    min_cycle_depth: usize,
    external_peers: BTreeMap<PackageName, Option<usize>>,
}

struct StackFrame {
    name: PackageName,
    version: String,
    direct_peers: BTreeMap<PackageName, Option<usize>>,
    node_id: usize,
}

enum ConstraintSelectionCache {
    Matched(Box<PackumentVersion>, NpmVersion),
    NoMatch,
}

fn charge_step_counter(
    steps: &mut usize,
    max_steps: usize,
    cost: usize,
) -> Result<(), ResolverError> {
    *steps = steps.saturating_add(cost);
    if *steps > max_steps {
        return Err(ResolverError::WorkBudgetExceeded { limit: max_steps });
    }
    Ok(())
}

/// Collects required and optional peer dependency names for `package_json`,
/// charging the work budget before inspecting/parsing each peer entry.
fn collect_peer_names(
    package_json: &PackageJson,
    steps: &mut usize,
    max_steps: usize,
) -> Result<(BTreeSet<PackageName>, BTreeSet<PackageName>), ResolverError> {
    let mut required_peers = BTreeSet::new();
    let mut optional_peers = BTreeSet::new();
    for (name, range) in &package_json.peer_dependencies {
        charge_step_counter(steps, max_steps, 1)?;
        let is_opt = package_json
            .peer_dependencies_meta
            .get(name)
            .is_some_and(|m| m.optional);
        let peer_spec = parse_peer_dependency_spec(name, range)?;
        if is_opt {
            optional_peers.insert(peer_spec.bind_name);
            optional_peers.insert(peer_spec.fetch_name);
        } else {
            required_peers.insert(peer_spec.bind_name);
            required_peers.insert(peer_spec.fetch_name);
        }
    }
    for name in &required_peers {
        optional_peers.remove(name);
    }
    Ok((required_peers, optional_peers))
}

struct ResolutionState<'a, R: NpmRegistry + ?Sized> {
    resolver: &'a NpmGraphResolver<'a, R>,
    packuments: BTreeMap<PackageName, Packument>,
    single_packuments: BTreeMap<(PackageName, String), ConstraintSelectionCache>,
    oversized_full_packuments: BTreeSet<PackageName>,
    artifacts: BTreeMap<String, LoadedArtifact>,
    nodes: Vec<WorkingNode>,
    active_stack: Vec<StackFrame>,
    completed_by_art: BTreeMap<String, Vec<MemoEntry>>,
    resolution_steps: usize,
    max_resolution_steps: usize,
}

impl<'a, R: NpmRegistry + ?Sized> ResolutionState<'a, R> {
    fn charge_step(&mut self, cost: usize) -> Result<(), ResolverError> {
        charge_step_counter(&mut self.resolution_steps, self.max_resolution_steps, cost)
    }

    fn cache_constraint_selection(
        cache: &mut BTreeMap<(PackageName, String), ConstraintSelectionCache>,
        constraint_key: (PackageName, String),
        select_res: &Result<(PackumentVersion, NpmVersion), ResolverError>,
    ) {
        match select_res {
            Ok((meta, parsed)) => {
                cache.insert(
                    constraint_key,
                    ConstraintSelectionCache::Matched(Box::new(meta.clone()), parsed.clone()),
                );
            }
            Err(ResolverError::NoMatchingVersion { .. }) => {
                cache.insert(constraint_key, ConstraintSelectionCache::NoMatch);
            }
            Err(_) => {}
        }
    }

    fn truncate_to(&mut self, checkpoint_nodes: usize) {
        self.nodes.truncate(checkpoint_nodes);
        self.active_stack.clear();
        for entries in self.completed_by_art.values_mut() {
            entries.retain(|entry| entry.node_id < checkpoint_nodes);
        }
    }

    fn select_version(
        &mut self,
        name: &PackageName,
        constraint: &VersionConstraint,
    ) -> Result<(PackumentVersion, NpmVersion), ResolverError> {
        if let Some(pack) = self.packuments.get(name) {
            let (meta, parsed) = pack.select_version(name, constraint)?;
            return Ok((meta.clone(), parsed));
        }
        let constraint_key = (name.clone(), constraint.to_string());
        if let Some(cached) = self.single_packuments.get(&constraint_key) {
            return match cached {
                ConstraintSelectionCache::Matched(meta, parsed) => {
                    Ok((meta.as_ref().clone(), parsed.clone()))
                }
                ConstraintSelectionCache::NoMatch => Err(ResolverError::NoMatchingVersion {
                    package: name.to_string(),
                    constraint: constraint.to_string(),
                }),
            };
        }
        let full_known_oversized = self.oversized_full_packuments.contains(name);
        let mut observed_full_oversized = false;
        let fetch_res = self
            .resolver
            .registry
            .fetch_packument_for_constraint_observed(
                name,
                constraint,
                full_known_oversized,
                &mut observed_full_oversized,
            );
        if observed_full_oversized {
            self.oversized_full_packuments.insert(name.clone());
        }
        let (pack, provenance) = fetch_res?;
        let select_res = pack
            .select_version(name, constraint)
            .map(|(meta, parsed)| (meta.clone(), parsed));
        match provenance {
            PackumentProvenance::Full => {
                self.packuments.insert(name.clone(), pack);
            }
            PackumentProvenance::SingleVersion => {
                self.oversized_full_packuments.insert(name.clone());
                Self::cache_constraint_selection(
                    &mut self.single_packuments,
                    constraint_key,
                    &select_res,
                );
            }
            PackumentProvenance::Unknown => {
                Self::cache_constraint_selection(
                    &mut self.single_packuments,
                    constraint_key,
                    &select_res,
                );
            }
        }
        select_res
    }

    /// Peer validation for one already-resolved peer version.
    ///
    /// Comparator clauses match on their own (`>=3.0.0` in
    /// `>=3.0.0 || insiders`). Dist-tag clauses resolve only via the
    /// peer packument's actual `dist-tags` map — through
    /// [`ResolutionState::select_version`] with a `DistTag` constraint,
    /// which reads `packument.dist_tags[tag]` exactly (cached full
    /// packument when present, otherwise one registry fetch cached by
    /// `select_version`). `latest` therefore matches only the peer
    /// packument's `dist-tags["latest"]` version, never an arbitrary
    /// stable version. When resolution fails (offline cache miss,
    /// absent tag), the dist-tag clause simply does not match; callers
    /// omit optional peers cleanly on a non-match.
    fn peer_matches(
        &mut self,
        fetch_name: &PackageName,
        range: &NpmRange,
        version: &NpmVersion,
    ) -> bool {
        if range.matches(version) {
            return true;
        }
        if !range.has_dist_tag_clause() {
            return false;
        }
        // Fast path: a cached full packument resolves every tag
        // without a fetch (also covers the common root-peer case).
        if let Some(pack) = self.packuments.get(fetch_name)
            && range.matches_with_dist_tags(version, &pack.dist_tags)
        {
            return true;
        }
        for tag in range.dist_tag_clauses() {
            let constraint = VersionConstraint::DistTag(tag.to_owned());
            if let Ok((_, parsed)) = self.select_version(fetch_name, &constraint)
                && &parsed == version
            {
                return true;
            }
        }
        false
    }

    /// Selects and, when required, downloads one child dependency.
    ///
    /// Optional dependencies whose packument `os` / `cpu` / `libc` does not
    /// match the host are omitted before `load_artifact`, so a foreign
    /// platform tarball is never fetched and never charges the graph budget.
    /// A later download or ingest failure of an optional dependency is also an
    /// omission. Required dependencies stay fail-closed.
    fn prepare_child(
        &mut self,
        key: &str,
        spec: &str,
        is_optional: bool,
    ) -> Result<ChildPrep, ResolverError> {
        let parsed = parse_dependency_spec(key, spec)?;
        let bind_name = parsed.bind_name.clone();
        let fetch_name = parsed.fetch_name.clone();
        let omitted = ChildPrep {
            bind_name: bind_name.clone(),
            fetch_name: fetch_name.clone(),
            art_key: None,
            is_optional: true,
            required_peers: BTreeSet::new(),
            optional_peers: BTreeSet::new(),
        };
        let meta = match self.select_version(&parsed.fetch_name, &parsed.constraint) {
            Ok((meta, _)) => meta,
            Err(err) => {
                if is_optional {
                    return Ok(omitted.clone());
                }
                return Err(err);
            }
        };
        let platform = self.resolver.platform.clone();
        if !platform.matches(
            meta.os.as_deref(),
            meta.cpu.as_deref(),
            meta.libc.as_deref(),
        ) {
            if is_optional {
                return Ok(omitted.clone());
            }
            return Err(ResolverError::UnsupportedPlatform {
                package: parsed.fetch_name.to_string(),
                version: meta.version,
                os: platform.os,
                cpu: platform.cpu,
            });
        }
        let art = match self.load_artifact(&parsed.fetch_name, &meta) {
            Ok(art) => art,
            Err(err) => {
                if is_optional {
                    return Ok(omitted.clone());
                }
                return Err(err);
            }
        };
        if !platform.matches(
            art.package_json.os.as_deref(),
            art.package_json.cpu.as_deref(),
            art.package_json.libc.as_deref(),
        ) {
            if is_optional {
                return Ok(omitted.clone());
            }
            return Err(ResolverError::UnsupportedPlatform {
                package: parsed.fetch_name.to_string(),
                version: meta.version.clone(),
                os: platform.os,
                cpu: platform.cpu,
            });
        }
        let art_key = format!("{}@{}", parsed.fetch_name, meta.version);
        let (required_peers, optional_peers) = collect_peer_names(
            &self.artifacts[&art_key].package_json,
            &mut self.resolution_steps,
            self.max_resolution_steps,
        )?;
        Ok(ChildPrep {
            bind_name: parsed.bind_name,
            fetch_name: parsed.fetch_name,
            art_key: Some(art_key),
            is_optional,
            required_peers,
            optional_peers,
        })
    }

    fn load_artifact(
        &mut self,
        name: &PackageName,
        meta: &PackumentVersion,
    ) -> Result<&LoadedArtifact, ResolverError> {
        let art_key = format!("{name}@{}", meta.version);
        if self.artifacts.contains_key(&art_key) {
            return Ok(&self.artifacts[&art_key]);
        }

        let pkg_origin = self
            .resolver
            .registry
            .registry_origin_for_package(name)
            .trim_end_matches('/')
            .to_owned();
        let pkg_origin_url = Url::parse(&pkg_origin).map_err(|err| ResolverError::Registry {
            package: name.to_string(),
            reason: err.to_string(),
        })?;
        let pkg_host = pkg_origin_url
            .host_str()
            .ok_or_else(|| ResolverError::Registry {
                package: name.to_string(),
                reason: "registry origin has no host".to_owned(),
            })?
            .to_owned();

        let integrity = meta
            .dist
            .integrity
            .as_deref()
            .ok_or(TarballError::MissingIntegrity)?;
        // Validate SRI algorithm before touching cache or network (rejects sha1-only).
        let _ = parse_sha512_sri(integrity)?;

        let cas = self.resolver.ingestor.cas();
        let tree = if let Some(cached_tree) =
            PackageTree::load_verified(cas.cache_root(), &pkg_origin, integrity, None)?
        {
            if self.resolver.authenticate_cached_trees {
                self.resolver
                    .ingestor
                    .reingest_cached(&pkg_origin, integrity)?
            } else {
                cached_tree
            }
        } else {
            let tgz = self
                .resolver
                .registry
                .fetch_tarball(&meta.dist.tarball, integrity)?;
            self.resolver
                .ingestor
                .ingest(&pkg_origin, integrity, &tgz)?
        };

        let pkg_entry = tree
            .get_file("package.json")
            .ok_or(TarballError::MissingPackageJson)?;
        let package_json = read_package_json_from_cas(cas, &pkg_entry.sha256, pkg_entry.size)?;

        if package_json.name.as_deref() != Some(name.as_str()) {
            return Err(ResolverError::PackageIdentityMismatch {
                expected: name.to_string(),
                actual: package_json.name.clone(),
            });
        }
        if package_json.version.as_deref() != Some(meta.version.as_str()) {
            return Err(ResolverError::PackageVersionMismatch {
                package: name.to_string(),
                expected: meta.version.clone(),
                actual: package_json
                    .version
                    .clone()
                    .unwrap_or_else(|| "<missing>".to_owned()),
            });
        }

        let script_audit = package_json.build_script_audit(
            name.as_str(),
            &meta.version,
            tree.has_binding_gyp,
            tree.skipped_native.clone(),
        );

        self.artifacts.insert(
            art_key.clone(),
            LoadedArtifact {
                registry_origin: pkg_origin,
                registry_host: pkg_host,
                version: meta.version.clone(),
                tarball_url: meta.dist.tarball.clone(),
                integrity: tree.integrity.clone(),
                tree,
                package_json,
                script_audit,
            },
        );
        Ok(&self.artifacts[&art_key])
    }

    fn resolve_artifact_node(
        &mut self,
        name: &PackageName,
        art_key: &str,
        peer_scope: &BTreeMap<PackageName, usize>,
    ) -> Result<usize, NodeResolveErr> {
        Ok(self
            .resolve_artifact_node_inner(name, art_key, peer_scope)?
            .node_id)
    }

    fn resolve_artifact_node_inner(
        &mut self,
        name: &PackageName,
        art_key: &str,
        peer_scope: &BTreeMap<PackageName, usize>,
    ) -> Result<NodeOutcome, NodeResolveErr> {
        self.charge_step(1)?;
        // Reuse an already-completed node whenever every external peer observed
        // across its entire resolved subgraph matches the caller's `peer_scope`.
        // This collapses diamond DAGs (e.g. `es-abstract`) from exponential
        // path expansion to one node per unique `(name, version, peer_bindings)`
        // while preserving strict peer-context isolation.
        if let Some(entries) = self.completed_by_art.get(art_key) {
            for entry in entries {
                charge_step_counter(&mut self.resolution_steps, self.max_resolution_steps, 1)?;
                if entry.name != *name {
                    continue;
                }
                let mut matches_all = true;
                for (peer, expected) in &entry.external_peers {
                    charge_step_counter(&mut self.resolution_steps, self.max_resolution_steps, 1)?;
                    if peer_scope.get(peer).copied() != *expected {
                        matches_all = false;
                        break;
                    }
                }
                if matches_all {
                    return Ok(NodeOutcome {
                        node_id: entry.node_id,
                        min_cycle_depth: usize::MAX,
                        external_peers: entry.external_peers.iter().cloned().collect(),
                    });
                }
            }
        }

        let art = &self.artifacts[art_key];
        let registry_origin = art.registry_origin.clone();
        let registry_host = art.registry_host.clone();
        let version = art.version.clone();
        let tarball_url = art.tarball_url.clone();
        let integrity = art.integrity.clone();
        let tree = art.tree.clone();
        let package_json = art.package_json.clone();
        let script_audit = art.script_audit.clone();

        // Bind direct peerDependencies from `peer_scope`.
        let mut direct_peers = BTreeMap::new();
        let mut own_external_peers = BTreeMap::new();
        for (peer_name_str, range_str) in &package_json.peer_dependencies {
            self.charge_step(1)?;
            let spec = parse_peer_dependency_spec(peer_name_str, range_str)?;
            let peer_name = spec.bind_name;
            let fetch_name = spec.fetch_name;
            let range = spec.range;
            let is_optional = package_json
                .peer_dependencies_meta
                .get(peer_name_str)
                .is_some_and(|m| m.optional);

            // Bindings are keyed by the visible dependency name, never the
            // fetched package name: distinct aliases may select different
            // versions. A real-name sibling remains a fallback for aliases.
            let matched_target = if let Some(&target_id) = peer_scope.get(&peer_name) {
                own_external_peers.insert(peer_name.clone(), Some(target_id));
                Some(target_id)
            } else {
                own_external_peers.insert(peer_name.clone(), None);
                if fetch_name != peer_name {
                    if let Some(&target_id) = peer_scope.get(&fetch_name) {
                        own_external_peers.insert(fetch_name.clone(), Some(target_id));
                        Some(target_id)
                    } else {
                        own_external_peers.insert(fetch_name.clone(), None);
                        None
                    }
                } else {
                    None
                }
            };

            if let Some(target_id) = matched_target {
                if self.nodes[target_id].name != fetch_name {
                    if is_optional {
                        direct_peers.insert(peer_name, None);
                        continue;
                    }
                    return Err(ResolverError::UnresolvedTarget {
                        reason: format!("peer `{peer_name}` resolves to a different package"),
                    }
                    .into());
                }
                let target_ver_str = self.nodes[target_id].version.clone();
                let target_ver = NpmVersion::parse(&target_ver_str)?;
                if !self.peer_matches(&fetch_name, &range, &target_ver) {
                    if is_optional {
                        direct_peers.insert(peer_name, None);
                        continue;
                    }
                    return Err(ResolverError::PeerDependencyMismatch {
                        package: name.to_string(),
                        version,
                        peer: peer_name.to_string(),
                        range: range_str.clone(),
                        found_version: target_ver_str.clone(),
                    }
                    .into());
                }
                direct_peers.insert(peer_name, Some(target_id));
            } else if is_optional {
                direct_peers.insert(peer_name, None);
            } else {
                let peer_str = peer_name.to_string();
                return Err(NodeResolveErr::MissingPeer(Box::new(MissingPeerInfo {
                    err: ResolverError::MissingPeerDependency {
                        package: name.to_string(),
                        version,
                        peer: peer_str,
                        range: range_str.clone(),
                    },
                    bind_name: peer_name,
                    fetch_name,
                    constraint: VersionConstraint::Range(range.clone()),
                })));
            }
        }

        // Cycle check on active resolution stack.
        if let Some((frame_idx, frame)) = self.active_stack.iter().enumerate().find(|(_, f)| {
            &f.name == name && f.version == version && f.direct_peers == direct_peers
        }) {
            return Ok(NodeOutcome {
                node_id: frame.node_id,
                min_cycle_depth: frame_idx,
                external_peers: own_external_peers,
            });
        }

        if self.nodes.len() >= self.resolver.limits.max_graph_packages {
            return Err(ResolverError::GraphLimitExceeded {
                limit: self.resolver.limits.max_graph_packages,
            }
            .into());
        }

        let node_id = self.nodes.len();
        let my_depth = self.active_stack.len();
        self.nodes.push(WorkingNode {
            registry_origin,
            registry_host,
            name: name.clone(),
            version: version.clone(),
            tarball_url,
            integrity,
            tree,
            package_json: package_json.clone(),
            script_audit,
            dependencies: BTreeMap::new(),
            optional_dependencies: BTreeMap::new(),
            direct_peers: direct_peers.clone(),
            transitive_peers: BTreeSet::new(),
            ctx: "0".to_owned(),
        });
        self.active_stack.push(StackFrame {
            name: name.clone(),
            version,
            direct_peers,
            node_id,
        });

        let body_result = (|| -> Result<NodeOutcome, NodeResolveErr> {
            // Pre-prepare all dependencies & optionalDependencies so siblings with peers
            // are ordered after siblings they peer-depend on regardless of alphabetical order.
            let mut children = Vec::new();
            let mut resolved_opt_deps = BTreeMap::new();

            // npm: a name in `optionalDependencies` overrides the same name in
            // `dependencies`. Resolve it once, as optional, using the optional range.
            for (dep_str, range_str) in &package_json.dependencies {
                if package_json.optional_dependencies.contains_key(dep_str) {
                    continue;
                }
                self.charge_step(1)?;
                children.push(self.prepare_child(dep_str, range_str, false)?);
            }

            for (dep_str, range_str) in &package_json.optional_dependencies {
                self.charge_step(1)?;
                let prep = self.prepare_child(dep_str, range_str, true)?;
                if prep.art_key.is_none() {
                    // Omit missing/incompatible optional dependencies immediately
                    // rather than passing dead entries through topological ordering.
                    resolved_opt_deps.insert(prep.bind_name, None);
                } else {
                    children.push(prep);
                }
            }

            // Order children so packages without peer dependencies (or not peering on siblings)
            // resolve before siblings that peer-depend on them.
            let child_order = topo_order_children(&children, self)?;
            let mut child_peer_scope = peer_scope.clone();
            child_peer_scope.insert(name.clone(), node_id);
            let mut locally_bound = BTreeSet::from([name.clone()]);

            let mut resolved_deps = BTreeMap::new();
            let mut min_cycle_depth = my_depth;
            let mut self_external_peers = own_external_peers;

            for idx in child_order {
                let child = &children[idx];
                match &child.art_key {
                    None => {
                        resolved_opt_deps.insert(child.bind_name.clone(), None);
                    }
                    Some(key) => {
                        let fetch_name = child.fetch_name.clone();
                        let bind_name = child.bind_name.clone();
                        let is_optional = child.is_optional;
                        let child_outcome =
                            self.resolve_artifact_node_inner(&fetch_name, key, &child_peer_scope)?;
                        min_cycle_depth = min_cycle_depth.min(child_outcome.min_cycle_depth);
                        for (p_name, _) in child_outcome.external_peers {
                            if !locally_bound.contains(&p_name) {
                                self_external_peers
                                    .insert(p_name.clone(), peer_scope.get(&p_name).copied());
                            }
                        }
                        child_peer_scope.insert(bind_name.clone(), child_outcome.node_id);
                        locally_bound.insert(bind_name.clone());
                        if is_optional {
                            resolved_opt_deps.insert(bind_name, Some(child_outcome.node_id));
                        } else {
                            resolved_deps.insert(bind_name, child_outcome.node_id);
                        }
                    }
                }
            }

            self.nodes[node_id].dependencies = resolved_deps;
            self.nodes[node_id].optional_dependencies = resolved_opt_deps;
            Ok(NodeOutcome {
                node_id,
                min_cycle_depth,
                external_peers: self_external_peers,
            })
        })();

        self.active_stack.pop();
        let outcome = body_result?;
        if outcome.min_cycle_depth >= my_depth {
            self.completed_by_art
                .entry(art_key.to_owned())
                .or_default()
                .push(MemoEntry {
                    name: name.clone(),
                    node_id: outcome.node_id,
                    external_peers: outcome
                        .external_peers
                        .iter()
                        .map(|(k, v)| (k.clone(), *v))
                        .collect(),
                });
        }
        Ok(outcome)
    }
}

/// Iterative Kahn's topological ordering in `O(N log N + E)` with deterministic
/// slice-index tie-breaking and source-SCC cycle breaking, bounded against `state`.
fn topo_order_children<T, R>(
    children: &[T],
    state: &mut ResolutionState<'_, R>,
) -> Result<Vec<usize>, ResolverError>
where
    T: HasPeerNames,
    R: NpmRegistry + ?Sized,
{
    #[derive(Clone, Copy)]
    struct TopoEdge {
        dependent: usize,
        optional: bool,
        removed: bool,
    }

    let n = children.len();
    if n == 0 {
        return Ok(Vec::new());
    }
    let mut providers: HashMap<&str, Vec<usize>> = HashMap::with_capacity(n);
    for (idx, item) in children.iter().enumerate() {
        if item.is_present() {
            providers
                .entry(item.pkg_name().as_str())
                .or_default()
                .push(idx);
        }
    }
    let mut dependents: Vec<Vec<TopoEdge>> = vec![Vec::new(); n];
    let mut indegree: Vec<usize> = vec![0; n];
    for (i, item) in children.iter().enumerate() {
        if !item.is_present() {
            continue;
        }
        let mut seen_providers: HashMap<usize, usize> = HashMap::new();
        for peer_name in item.required_peers() {
            if let Some(prov_indices) = providers.get(peer_name.as_str()) {
                for &j in prov_indices {
                    if j != i {
                        if let Some(&edge_idx) = seen_providers.get(&j) {
                            dependents[j][edge_idx].optional = false;
                        } else {
                            state.charge_step(1)?;
                            let edge_idx = dependents[j].len();
                            dependents[j].push(TopoEdge {
                                dependent: i,
                                optional: false,
                                removed: false,
                            });
                            seen_providers.insert(j, edge_idx);
                            indegree[i] += 1;
                        }
                    }
                }
            }
        }
        for peer_name in item.optional_peers() {
            if item.required_peers().contains(peer_name) {
                continue;
            }
            if let Some(prov_indices) = providers.get(peer_name.as_str()) {
                for &j in prov_indices {
                    if j != i && !seen_providers.contains_key(&j) {
                        state.charge_step(1)?;
                        let edge_idx = dependents[j].len();
                        dependents[j].push(TopoEdge {
                            dependent: i,
                            optional: true,
                            removed: false,
                        });
                        seen_providers.insert(j, edge_idx);
                        indegree[i] += 1;
                    }
                }
            }
        }
    }
    let mut ready = BTreeSet::new();
    for (i, &deg) in indegree.iter().enumerate() {
        if deg == 0 {
            ready.insert(i);
        }
    }
    let mut emitted = vec![false; n];
    let mut order = Vec::with_capacity(n);

    // Scratch buffers for iterative Tarjan SCC computation when `ready` is empty.
    let mut indices = vec![usize::MAX; n];
    let mut lowlink = vec![0usize; n];
    let mut on_stack = vec![false; n];
    let mut scc_of = vec![usize::MAX; n];
    let mut tarjan_stack = Vec::with_capacity(n);
    let mut dfs_stack: Vec<(usize, usize)> = Vec::with_capacity(n);

    while order.len() < n {
        while ready.is_empty() {
            // Compute SCCs on the remaining un-emitted subgraph via iterative Tarjan,
            // locate all source SCCs (zero incoming edges from other remaining SCCs),
            // and break a cycle inside each source SCC (preferring an optional peer edge).
            indices.fill(usize::MAX);
            on_stack.fill(false);
            scc_of.fill(usize::MAX);
            tarjan_stack.clear();
            dfs_stack.clear();
            let mut next_index = 0usize;
            let mut sccs: Vec<Vec<usize>> = Vec::new();

            for start in 0..n {
                if emitted[start] || indices[start] != usize::MAX {
                    continue;
                }
                state.charge_step(1)?;
                indices[start] = next_index;
                lowlink[start] = next_index;
                next_index += 1;
                on_stack[start] = true;
                tarjan_stack.push(start);
                dfs_stack.push((start, 0));

                while let Some((u, edge_cursor)) = dfs_stack.last_mut() {
                    let u = *u;
                    if *edge_cursor < dependents[u].len() {
                        let edge = dependents[u][*edge_cursor];
                        *edge_cursor += 1;
                        if edge.removed || emitted[edge.dependent] {
                            continue;
                        }
                        state.charge_step(1)?;
                        let w = edge.dependent;
                        if indices[w] == usize::MAX {
                            indices[w] = next_index;
                            lowlink[w] = next_index;
                            next_index += 1;
                            on_stack[w] = true;
                            tarjan_stack.push(w);
                            dfs_stack.push((w, 0));
                        } else if on_stack[w] {
                            lowlink[u] = lowlink[u].min(indices[w]);
                        }
                    } else {
                        dfs_stack.pop();
                        if let Some(&(parent, _)) = dfs_stack.last() {
                            lowlink[parent] = lowlink[parent].min(lowlink[u]);
                        }
                        if lowlink[u] == indices[u] {
                            let scc_id = sccs.len();
                            let mut comp = Vec::new();
                            while let Some(v) = tarjan_stack.pop() {
                                on_stack[v] = false;
                                scc_of[v] = scc_id;
                                comp.push(v);
                                if v == u {
                                    break;
                                }
                            }
                            comp.sort_unstable();
                            sccs.push(comp);
                        }
                    }
                }
            }

            let mut scc_has_incoming = vec![false; sccs.len()];
            for u in 0..n {
                if emitted[u] {
                    continue;
                }
                let su = scc_of[u];
                for edge in &dependents[u] {
                    if !edge.removed && !emitted[edge.dependent] {
                        let sv = scc_of[edge.dependent];
                        if su != sv {
                            scc_has_incoming[sv] = true;
                        }
                    }
                }
            }

            let mut source_sccs: Vec<usize> = (0..sccs.len())
                .filter(|&id| !scc_has_incoming[id])
                .collect();
            source_sccs.sort_by_key(|&id| sccs[id][0]);

            for scc_id in source_sccs {
                let comp = &sccs[scc_id];
                let mut best_opt: Option<(usize, usize, usize)> = None;
                for &u in comp {
                    for (edge_idx, edge) in dependents[u].iter().enumerate() {
                        if !edge.removed
                            && !emitted[edge.dependent]
                            && edge.optional
                            && scc_of[edge.dependent] == scc_id
                        {
                            let cand = (edge.dependent, u, edge_idx);
                            if best_opt.is_none_or(|cur| (cand.0, cand.1) < (cur.0, cur.1)) {
                                best_opt = Some(cand);
                            }
                        }
                    }
                }
                if let Some((v, u, edge_idx)) = best_opt {
                    dependents[u][edge_idx].removed = true;
                    indegree[v] -= 1;
                    if indegree[v] == 0 {
                        ready.insert(v);
                    }
                } else {
                    let v = comp[0];
                    for &u in comp {
                        for edge in &mut dependents[u] {
                            if !edge.removed && edge.dependent == v {
                                edge.removed = true;
                            }
                        }
                    }
                    indegree[v] = 0;
                    ready.insert(v);
                }
            }
        }

        let Some(u) = ready.pop_first() else {
            break;
        };
        if emitted[u] {
            continue;
        }
        emitted[u] = true;
        order.push(u);
        for edge in &dependents[u] {
            if !edge.removed && !emitted[edge.dependent] {
                indegree[edge.dependent] -= 1;
                if indegree[edge.dependent] == 0 {
                    ready.insert(edge.dependent);
                }
            }
        }
    }
    Ok(order)
}

trait HasPeerNames {
    fn pkg_name(&self) -> &PackageName;
    fn required_peers(&self) -> &BTreeSet<PackageName>;
    fn optional_peers(&self) -> &BTreeSet<PackageName>;
    fn is_present(&self) -> bool;
}

fn compute_node_ctx(i: usize, nodes: &[WorkingNode]) -> String {
    if nodes[i].transitive_peers.is_empty() {
        return "0".to_owned();
    }
    let mut entries = BTreeSet::new();
    for (p_name, p_target) in &nodes[i].transitive_peers {
        match p_target {
            Some(tid) => {
                let t = &nodes[*tid];
                entries.insert(format!("{p_name}={}@{}~{}", t.name, t.version, t.ctx));
            }
            None => {
                entries.insert(format!("{p_name}=<omitted>"));
            }
        }
    }
    let mut canonical = String::new();
    for entry in entries {
        canonical.push_str(&entry);
        canonical.push('\n');
    }
    let hash = sha256_hex(canonical.as_bytes());
    format!("p{}", &hash[..32])
}

fn compute_contexts<R: NpmRegistry + ?Sized>(
    state: &mut ResolutionState<'_, R>,
) -> Result<(), ResolverError> {
    let n = state.nodes.len();
    if n == 0 {
        return Ok(());
    }
    let mut owned_children: Vec<BTreeSet<usize>> = Vec::with_capacity(n);
    let mut reverse_dep_parents: Vec<Vec<usize>> = vec![Vec::new(); n];
    for i in 0..n {
        state.charge_step(1)?;
        let mut owned = BTreeSet::new();
        let dep_ids: Vec<usize> = state.nodes[i]
            .dependencies
            .values()
            .copied()
            .chain(
                state.nodes[i]
                    .optional_dependencies
                    .values()
                    .flatten()
                    .copied(),
            )
            .collect();
        for cid in dep_ids {
            if owned.insert(cid) {
                state.charge_step(1)?;
                reverse_dep_parents[cid].push(i);
            }
        }
        owned_children.push(owned);
        state.nodes[i].transitive_peers = state.nodes[i]
            .direct_peers
            .iter()
            .map(|(k, v)| (k.clone(), *v))
            .collect();
    }

    // Phase 1: Change-driven bottom-up delta propagation of transitive external peers.
    // Preserves every distinct `(peer_name, resolved_target_opt)` observation rather
    // than collapsing by peer name with first-wins, so an omitted optional peer in
    // one child never shadows a bound external peer in another child.
    let mut pending_delta: Vec<Vec<(PackageName, Option<usize>)>> = Vec::with_capacity(n);
    let mut queue = VecDeque::with_capacity(n);
    let mut in_queue = vec![false; n];
    for node in state.nodes.iter() {
        let delta: Vec<_> = node.transitive_peers.iter().cloned().collect();
        pending_delta.push(delta);
    }
    for i in (0..n).rev() {
        if !pending_delta[i].is_empty() {
            in_queue[i] = true;
            queue.push_back(i);
        }
    }

    while let Some(c) = queue.pop_front() {
        in_queue[c] = false;
        let delta = std::mem::take(&mut pending_delta[c]);
        if delta.is_empty() {
            continue;
        }
        state.charge_step(1)?;
        for &p in &reverse_dep_parents[c] {
            state.charge_step(1 + delta.len() / 16)?;
            let mut parent_grew = false;
            for (p_name, p_target) in &delta {
                let is_owned =
                    p_target.is_some_and(|tid| tid == p || owned_children[p].contains(&tid));
                if !is_owned
                    && state.nodes[p]
                        .transitive_peers
                        .insert((p_name.clone(), *p_target))
                {
                    pending_delta[p].push((p_name.clone(), *p_target));
                    parent_grew = true;
                }
            }
            if parent_grew && !in_queue[p] {
                in_queue[p] = true;
                queue.push_back(p);
            }
        }
    }

    // Phase 2: Topological + change-driven worklist computation of `ctx` hashes
    // along reverse peer edges (`Some(tid) -> user`).
    let mut reverse_peer_users: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut indegree = vec![0usize; n];
    for i in 0..n {
        let tids: Vec<usize> = {
            let mut seen_tids = BTreeSet::new();
            state.nodes[i]
                .transitive_peers
                .iter()
                .filter_map(|(_, p_target)| {
                    p_target.filter(|&tid| tid != i && seen_tids.insert(tid))
                })
                .collect()
        };
        for tid in tids {
            state.charge_step(1)?;
            reverse_peer_users[tid].push(i);
            indegree[i] += 1;
        }
    }

    let mut ready = BTreeSet::new();
    for (i, &deg) in indegree.iter().enumerate() {
        if deg == 0 {
            ready.insert(i);
        }
    }
    let mut topo_order = Vec::with_capacity(n);
    let mut in_topo = vec![false; n];
    while let Some(u) = ready.pop_first() {
        in_topo[u] = true;
        topo_order.push(u);
        for &v in &reverse_peer_users[u] {
            indegree[v] -= 1;
            if indegree[v] == 0 {
                ready.insert(v);
            }
        }
    }

    for &i in &topo_order {
        state.charge_step(1 + state.nodes[i].transitive_peers.len() / 16)?;
        state.nodes[i].ctx = compute_node_ctx(i, &state.nodes);
    }

    if topo_order.len() < n {
        let mut work = VecDeque::new();
        let mut queued = vec![false; n];
        let mut recomputes = vec![0usize; n];
        for (i, &done) in in_topo.iter().enumerate() {
            if !done {
                queued[i] = true;
                work.push_back(i);
            }
        }
        while let Some(i) = work.pop_front() {
            queued[i] = false;
            if recomputes[i] >= 3 {
                continue;
            }
            recomputes[i] += 1;
            state.charge_step(1 + state.nodes[i].transitive_peers.len() / 16)?;
            let new_ctx = compute_node_ctx(i, &state.nodes);
            if new_ctx != state.nodes[i].ctx {
                state.nodes[i].ctx = new_ctx;
                for &user in &reverse_peer_users[i] {
                    state.charge_step(1)?;
                    if recomputes[user] < 3 && !queued[user] {
                        queued[user] = true;
                        work.push_back(user);
                    }
                }
            }
        }
    }

    Ok(())
}

/// Resolution result for a specifier evaluated by [`ProjectPackageResolver`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectResolution {
    /// Specifier uses a built-in/explicit scheme (`vael:*`, `node:*`, `npm:*`, `https:`, etc.)
    /// or path (`./`, `../`, `/`) and must NOT be intercepted by project `package.json`.
    NotIntercepted,
    /// Resolved to a virtual `npm://` URL inside [`ResolvedNpmGraph`].
    NpmModule(Url),
    /// Resolved to a local file inside the project root (from `#imports` or self-reference).
    LocalFile {
        /// Absolute local path inside the project root.
        path: PathBuf,
        /// Classified module format (`JavaScript` or `TypeScript`).
        format: ModuleFormat,
    },
}

/// Project `package.json` bare-import and `#imports` resolver (without `node_modules`).
///
/// Maps `dependencies`, `optionalDependencies`, `#imports`, and package
/// self-reference into `npm:` graph roots or local project files while never
/// intercepting `vael:` or `node:` built-ins.
#[derive(Clone, Debug)]
pub struct ProjectPackageResolver {
    root_dir: PathBuf,
    package_json: PackageJson,
}

impl ProjectPackageResolver {
    /// Discovers the nearest `package.json` walking upward from `start_dir`
    /// (bounded by [`MAX_DISCOVERY_DEPTH`] and canonical symlink-loop detection).
    ///
    /// Fails closed on symlinked or non-regular `package.json` files.
    pub fn discover(start_dir: &Path) -> Result<Option<Self>, ResolverError> {
        let mut current =
            fs::canonicalize(start_dir).map_err(|err| ResolverError::ProjectManifest {
                reason: err.to_string(),
            })?;
        let mut visited = BTreeSet::new();
        for _ in 0..MAX_DISCOVERY_DEPTH {
            if let Ok(canon) = fs::canonicalize(&current)
                && !visited.insert(canon)
            {
                break;
            }
            let candidate = current.join("package.json");
            match fs::symlink_metadata(&candidate) {
                Ok(_) => {
                    let bytes = read_bounded_regular_file(&candidate, None, MAX_PACKAGE_JSON_BYTES)
                        .map_err(|err| match err {
                            CasError::TooLarge { size, .. } => {
                                ResolverError::PackageJson(PackageJsonError::TooLarge {
                                    size: size as usize,
                                })
                            }
                            other => ResolverError::ProjectManifest {
                                reason: other.to_string(),
                            },
                        })?;
                    let package_json = PackageJson::parse_bytes(&bytes)?;
                    return Ok(Some(Self {
                        root_dir: current,
                        package_json,
                    }));
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    return Err(ResolverError::ProjectManifest {
                        reason: err.to_string(),
                    });
                }
            }
            if !current.pop() {
                break;
            }
        }
        Ok(None)
    }

    /// Creates a resolver from an explicit `root_dir` and parsed [`PackageJson`].
    pub fn from_package_json(root_dir: PathBuf, package_json: PackageJson) -> Self {
        Self {
            root_dir,
            package_json,
        }
    }

    /// Returns the project directory containing `package.json`.
    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    /// Returns the parsed project [`PackageJson`].
    pub fn package_json(&self) -> &PackageJson {
        &self.package_json
    }

    /// Classifies a local file path inside the project using the project
    /// `package.json` `"type"` via [`vaeljs_module_policy::package_module_format`].
    pub fn classify_local_file(&self, path: &Path) -> Result<ModuleFormat, String> {
        package_module_format(path, self.package_json.package_type)
    }

    /// Converts declared `dependencies`, `optionalDependencies`, and
    /// `devDependencies` into [`NpmRootRequest`]s for preflight graph resolution.
    ///
    /// Lifecycle `scripts` are never executed.
    pub fn root_requests(&self) -> Result<Vec<NpmRootRequest>, ResolverError> {
        let mut requests = Vec::new();
        // A name listed in both maps is optional. npm copies
        // `optionalDependencies` into `dependencies`; the optional entry wins
        // and is not also enqueued as required.
        for (name_str, range_str) in &self.package_json.dependencies {
            if self
                .package_json
                .optional_dependencies
                .contains_key(name_str)
            {
                continue;
            }
            let spec = parse_dependency_spec(name_str, range_str)?;
            requests.push(NpmRootRequest {
                name: spec.fetch_name,
                constraint: spec.constraint,
                optional: false,
            });
        }
        for (name_str, range_str) in &self.package_json.optional_dependencies {
            let spec = parse_dependency_spec(name_str, range_str)?;
            requests.push(NpmRootRequest {
                name: spec.fetch_name,
                constraint: spec.constraint,
                optional: true,
            });
        }
        for (name_str, range_str) in &self.package_json.dev_dependencies {
            if self.package_json.dependencies.contains_key(name_str)
                || self
                    .package_json
                    .optional_dependencies
                    .contains_key(name_str)
            {
                continue;
            }
            let spec = parse_dependency_spec(name_str, range_str)?;
            requests.push(NpmRootRequest {
                name: spec.fetch_name,
                constraint: spec.constraint,
                optional: false,
            });
        }
        Ok(requests)
    }

    /// Returns `(range_str, optional)` if `name` is declared in `dependencies`,
    /// `optionalDependencies`, or `devDependencies` of this project `package.json`.
    pub fn dependency_constraint(&self, name: &PackageName) -> Option<(&str, bool)> {
        // `optionalDependencies` overrides `dependencies` for the same name,
        // including the range the optional entry declares.
        if let Some(range) = self.package_json.optional_dependencies.get(name.as_str()) {
            return Some((range.as_str(), true));
        }
        if let Some(range) = self.package_json.dependencies.get(name.as_str()) {
            return Some((range.as_str(), false));
        }
        if let Some(range) = self.package_json.dev_dependencies.get(name.as_str()) {
            return Some((range.as_str(), false));
        }
        None
    }

    /// Resolves a bare or `#...` import specifier against the project's
    /// `package.json` and a pre-resolved [`ResolvedNpmGraph`].
    ///
    /// Never intercepts `vael:`, `node:`, `npm:`, `jsr:`, `gh:`, `https:`, `file:`,
    /// or relative/absolute paths (returning [`ProjectResolution::NotIntercepted`]).
    pub fn resolve_specifier(
        &self,
        specifier: &str,
        graph: &ResolvedNpmGraph,
    ) -> Result<ProjectResolution, ResolverError> {
        if has_scheme_prefix_ci(specifier, "vael:")
            || has_scheme_prefix_ci(specifier, "node:")
            || specifier.starts_with("./")
            || specifier.starts_with("../")
            || specifier.starts_with('/')
            || specifier.contains(':')
        {
            return Ok(ProjectResolution::NotIntercepted);
        }

        let proj_name = self.package_json.name.as_deref().unwrap_or("<project>");

        if specifier.starts_with('#') {
            let resolved = ExportsResolver::resolve_project_import(
                &self.package_json,
                &self.root_dir,
                proj_name,
                specifier,
            )?;
            match resolved {
                crate::exports::PackageImportTarget::InternalFile(file) => {
                    return self.resolve_local_rel(&file.rel_path);
                }
                crate::exports::PackageImportTarget::ExternalPackage { name, subpath } => {
                    return self.resolve_declared_npm(&name, subpath.as_deref(), graph);
                }
            }
        }

        let (pkg_name, subpath) = split_bare_package_specifier(specifier)?;
        if self.package_json.name.as_deref() == Some(pkg_name.as_str())
            && let Some(exports) = &self.package_json.exports
        {
            let rel =
                ExportsResolver::resolve_exports_target(exports, proj_name, subpath.as_deref())?;
            return self.resolve_local_rel(&rel);
        }

        self.resolve_declared_npm(&pkg_name, subpath.as_deref(), graph)
    }

    /// [`Self::resolve_specifier`] when `allow_cjs` is false.
    ///
    /// When `allow_cjs` is true, declared npm dependencies resolve with
    /// [`ResolveMode::EsmWithCjs`]. Local project files stay on
    /// [`package_module_format`].
    pub fn resolve_specifier_with_cjs(
        &self,
        specifier: &str,
        graph: &ResolvedNpmGraph,
        allow_cjs: bool,
    ) -> Result<ProjectResolution, ResolverError> {
        if !allow_cjs {
            return self.resolve_specifier(specifier, graph);
        }
        if has_scheme_prefix_ci(specifier, "vael:")
            || has_scheme_prefix_ci(specifier, "node:")
            || specifier.starts_with("./")
            || specifier.starts_with("../")
            || specifier.starts_with('/')
            || specifier.contains(':')
        {
            return Ok(ProjectResolution::NotIntercepted);
        }
        let proj_name = self.package_json.name.as_deref().unwrap_or("<project>");
        if specifier.starts_with('#') {
            let resolved = ExportsResolver::resolve_project_import(
                &self.package_json,
                &self.root_dir,
                proj_name,
                specifier,
            )?;
            return match resolved {
                crate::exports::PackageImportTarget::InternalFile(file) => {
                    self.resolve_local_rel(&file.rel_path)
                }
                crate::exports::PackageImportTarget::ExternalPackage { name, subpath } => {
                    self.resolve_declared_npm_with_cjs(&name, subpath.as_deref(), graph)
                }
            };
        }
        let (pkg_name, subpath) = split_bare_package_specifier(specifier)?;
        if self.package_json.name.as_deref() == Some(pkg_name.as_str())
            && self.package_json.exports.is_some()
        {
            return self.resolve_specifier(specifier, graph);
        }
        self.resolve_declared_npm_with_cjs(&pkg_name, subpath.as_deref(), graph)
    }

    /// Resolves local-only project targets (`#imports` internal files and
    /// package self-references) without consulting a [`ResolvedNpmGraph`] or
    /// requiring a [`CasStore`].
    ///
    /// Returns `Ok(Some(ProjectResolution::NotIntercepted))` for non-project
    /// schemes/paths, `Ok(Some(ProjectResolution::LocalFile { .. }))` for local
    /// `#imports` / self-references, and `Ok(None)` when the specifier targets
    /// an external npm dependency.
    pub fn resolve_local_specifier(
        &self,
        specifier: &str,
    ) -> Result<Option<ProjectResolution>, ResolverError> {
        if has_scheme_prefix_ci(specifier, "vael:")
            || has_scheme_prefix_ci(specifier, "node:")
            || specifier.starts_with("./")
            || specifier.starts_with("../")
            || specifier.starts_with('/')
            || specifier.contains(':')
        {
            return Ok(Some(ProjectResolution::NotIntercepted));
        }

        let proj_name = self.package_json.name.as_deref().unwrap_or("<project>");
        if specifier.starts_with('#') {
            let resolved = ExportsResolver::resolve_project_import(
                &self.package_json,
                &self.root_dir,
                proj_name,
                specifier,
            )?;
            return match resolved {
                crate::exports::PackageImportTarget::InternalFile(file) => {
                    self.resolve_local_rel(&file.rel_path).map(Some)
                }
                crate::exports::PackageImportTarget::ExternalPackage { .. } => Ok(None),
            };
        }

        let (pkg_name, subpath) = split_bare_package_specifier(specifier)?;
        if self.package_json.name.as_deref() == Some(pkg_name.as_str())
            && let Some(exports) = &self.package_json.exports
        {
            let rel =
                ExportsResolver::resolve_exports_target(exports, proj_name, subpath.as_deref())?;
            return self.resolve_local_rel(&rel).map(Some);
        }

        Ok(None)
    }

    fn resolve_local_rel(&self, rel_path: &str) -> Result<ProjectResolution, ResolverError> {
        use std::path::Component;

        let clean = validate_subpath(rel_path)?;
        if !Path::new(&clean)
            .components()
            .all(|comp| matches!(comp, Component::Normal(_)))
        {
            return Err(SpecifierError::InvalidSubpath {
                subpath: rel_path.to_owned(),
                reason: "local project subpath must consist strictly of normal path components"
                    .to_owned(),
            }
            .into());
        }
        let canon_root =
            fs::canonicalize(&self.root_dir).map_err(|err| ResolverError::ProjectManifest {
                reason: err.to_string(),
            })?;
        let full = canon_root.join(&clean);
        let canon_target =
            fs::canonicalize(&full).map_err(|err| ResolverError::ProjectManifest {
                reason: err.to_string(),
            })?;
        if !canon_target.starts_with(&canon_root) || canon_target == canon_root {
            return Err(ResolverError::DisallowedImport {
                referrer: self
                    .package_json
                    .name
                    .clone()
                    .unwrap_or_else(|| "<project>".to_owned()),
                specifier: clean,
                reason: "local project subpath escapes package root".to_owned(),
            });
        }
        let pkg_name = self.package_json.name.as_deref().unwrap_or("<project>");
        let nearest_type = nearest_project_package_type(
            &canon_root,
            &clean,
            pkg_name,
            self.package_json.package_type,
        )?;
        let format = package_module_format(&canon_target, nearest_type).map_err(|reason| {
            ExportsError::UnsupportedModuleFormat {
                package: pkg_name.to_owned(),
                path: clean,
                reason,
            }
        })?;
        Ok(ProjectResolution::LocalFile {
            path: canon_target,
            format,
        })
    }

    fn resolve_declared_npm(
        &self,
        name: &PackageName,
        subpath: Option<&str>,
        graph: &ResolvedNpmGraph,
    ) -> Result<ProjectResolution, ResolverError> {
        let range_str = self
            .package_json
            .dependencies
            .get(name.as_str())
            .or_else(|| self.package_json.optional_dependencies.get(name.as_str()))
            .or_else(|| self.package_json.dev_dependencies.get(name.as_str()))
            .ok_or_else(|| ResolverError::DisallowedImport {
                referrer: self
                    .package_json
                    .name
                    .clone()
                    .unwrap_or_else(|| "<project>".to_owned()),
                specifier: match subpath {
                    Some(s) => format!("{name}/{s}"),
                    None => name.to_string(),
                },
                reason: format!(
                    "package `{name}` is not declared in project package.json dependencies"
                ),
            })?;
        let spec = parse_dependency_spec(name.as_str(), range_str)?;
        let instance_id = graph
            .root_instance_id(&spec.fetch_name, &spec.constraint.to_string())
            .ok_or_else(|| ResolverError::UnresolvedTarget {
                reason: format!(
                    "project dependency `{}@{}` missing from graph",
                    spec.fetch_name, spec.constraint
                ),
            })?;
        let url = graph.resolve_instance_entry(instance_id, subpath)?;
        Ok(ProjectResolution::NpmModule(url))
    }

    fn resolve_declared_npm_with_cjs(
        &self,
        name: &PackageName,
        subpath: Option<&str>,
        graph: &ResolvedNpmGraph,
    ) -> Result<ProjectResolution, ResolverError> {
        let range_str = self
            .package_json
            .dependencies
            .get(name.as_str())
            .or_else(|| self.package_json.optional_dependencies.get(name.as_str()))
            .or_else(|| self.package_json.dev_dependencies.get(name.as_str()))
            .ok_or_else(|| ResolverError::DisallowedImport {
                referrer: self
                    .package_json
                    .name
                    .clone()
                    .unwrap_or_else(|| "<project>".to_owned()),
                specifier: match subpath {
                    Some(s) => format!("{name}/{s}"),
                    None => name.to_string(),
                },
                reason: format!(
                    "package `{name}` is not declared in project package.json dependencies"
                ),
            })?;
        let spec = parse_dependency_spec(name.as_str(), range_str)?;
        let instance_id = graph
            .root_instance_id(&spec.fetch_name, &spec.constraint.to_string())
            .ok_or_else(|| ResolverError::UnresolvedTarget {
                reason: format!(
                    "project dependency `{}@{}` missing from graph",
                    spec.fetch_name, spec.constraint
                ),
            })?;
        let url = graph.resolve_instance_entry_with_cjs(instance_id, subpath, true)?;
        Ok(ProjectResolution::NpmModule(url))
    }
}

/// Resolves `requests` against `lockfile` and `cas`. The registry can supply
/// origin routing offline, but its fetch methods are only used online.
///
/// Returns `(graph, lockfile_modified)`:
/// - In `frozen_lockfile` mode, any specifier or dependency missing from
///   `lockfile`, any mismatched range/version, or any integrity mismatch fails
///   closed without consulting `registry` for new versions.
/// - In `offline` mode (or when `registry` is `None`), missing `.tree`/CAS
///   entries or unlocked specifiers fail closed without network I/O.
#[allow(clippy::too_many_arguments)]
pub fn resolve_requests_with_lockfile<R: NpmRegistry + ?Sized>(
    requests: &[NpmRootRequest],
    lockfile: &mut Lockfile,
    cas: &CasStore,
    registry: Option<&R>,
    registry_origin: &str,
    frozen_lockfile: bool,
    offline: bool,
    limits: NpmLimits,
    platform: &TargetPlatform,
) -> Result<(ResolvedNpmGraph, bool), ResolverError> {
    resolve_requests_with_lockfile_and_npmrc(
        requests,
        lockfile,
        cas,
        registry,
        registry_origin,
        frozen_lockfile,
        offline,
        limits,
        platform,
        None,
        false,
    )
}

/// Resolves `requests` against `lockfile` and `cas` with optional `.npmrc`
/// scoped-registry origin routing for both live and offline/locked runs.
#[allow(clippy::too_many_arguments)]
pub fn resolve_requests_with_lockfile_and_npmrc<R: NpmRegistry + ?Sized>(
    requests: &[NpmRootRequest],
    lockfile: &mut Lockfile,
    cas: &CasStore,
    registry: Option<&R>,
    registry_origin: &str,
    frozen_lockfile: bool,
    offline: bool,
    limits: NpmLimits,
    platform: &TargetPlatform,
    npmrc: Option<&NpmrcConfig>,
    registry_origin_overridden: bool,
) -> Result<(ResolvedNpmGraph, bool), ResolverError> {
    resolve_lock_requests(
        requests,
        lockfile,
        cas,
        registry,
        LockRequestOptions {
            registry_origin,
            frozen_lockfile,
            offline,
            limits,
            platform,
            npmrc,
            registry_origin_overridden,
            audit: false,
            auto_install_peers: true,
            auto_peer_pins: BTreeMap::new(),
            declared_peer_pins: BTreeMap::new(),
        },
    )
}

/// Like [`resolve_requests_with_lockfile_and_npmrc`], with explicit peer
/// policy. When `auto_install_peers` is `true` (the CLI default), missing
/// required peers are auto-installed from their declared ranges, pinned
/// to `auto_peer_pins` where an entry exists for the peer's fetched
/// name; `false` (`--no-peer`) keeps the strict missing-peer error for
/// peers the project does not declare. A missing peer present in
/// `declared_peer_pins` (keyed by fetch name; see
/// [`declared_lockfile_pins`]) is synthesized from that pin even under
/// `--no-peer`, because the project explicitly declares it. Locked
/// resolutions never contact the network for a peer that the lockfile
/// already pins via the dependent's `dependencies` edges.
#[allow(clippy::too_many_arguments)]
pub fn resolve_requests_with_lockfile_and_npmrc_and_peer_policy<R: NpmRegistry + ?Sized>(
    requests: &[NpmRootRequest],
    lockfile: &mut Lockfile,
    cas: &CasStore,
    registry: Option<&R>,
    registry_origin: &str,
    frozen_lockfile: bool,
    offline: bool,
    limits: NpmLimits,
    platform: &TargetPlatform,
    npmrc: Option<&NpmrcConfig>,
    registry_origin_overridden: bool,
    auto_install_peers: bool,
    auto_peer_pins: &BTreeMap<PackageName, VersionConstraint>,
    declared_peer_pins: &BTreeMap<PackageName, VersionConstraint>,
) -> Result<(ResolvedNpmGraph, bool), ResolverError> {
    resolve_lock_requests(
        requests,
        lockfile,
        cas,
        registry,
        LockRequestOptions {
            registry_origin,
            frozen_lockfile,
            offline,
            limits,
            platform,
            npmrc,
            registry_origin_overridden,
            audit: false,
            auto_install_peers,
            auto_peer_pins: auto_peer_pins.clone(),
            declared_peer_pins: declared_peer_pins.clone(),
        },
    )
}

/// Seeds declared peer pins strictly from `declared_specs`, keyed by fetch
/// name.
///
/// Each declared spec is a `(bind_name, spec_str)` pair as written in a
/// manifest (`package.json` dependency value, or a `vael.jsonc` import's
/// package name plus its version token); it is parsed with
/// [`parse_dependency_spec`] so an `npm:real@range` alias pins its fetch
/// name, never the alias bind name. The lockfile specifier key is
/// `<fetch_name>@<constraint>` (the format `record_graph` writes; a legacy
/// `npm:<fetch_name>@<constraint>` key is also accepted). When that key is
/// pinned, the target package's exact locked version wins; otherwise the
/// manifest's declared constraint is the pin. Malformed declared specs are
/// skipped (authoritative manifest parsing elsewhere surfaces the error).
///
/// Pins are returned ONLY for packages present in `declared_specs`.
/// Undeclared `lockfile.specifiers` entries are never included here, so a
/// stale or unrelated lockfile specifier cannot satisfy a missing peer
/// under `--no-peer`; see [`unambiguous_lockfile_pins`] for the separate
/// fallback used only for auto-installed peers. Arbitrary transitive-only
/// `lockfile.packages` rows are never used as peer pins.
pub fn declared_lockfile_pins(
    lockfile: &Lockfile,
    declared_specs: &[(String, String)],
) -> BTreeMap<PackageName, VersionConstraint> {
    let mut pins: BTreeMap<PackageName, VersionConstraint> = BTreeMap::new();
    let mut exact_pinned = BTreeSet::new();
    for (bind_name, spec_str) in declared_specs {
        let Ok(spec) = parse_dependency_spec(bind_name, spec_str) else {
            continue;
        };
        if exact_pinned.contains(&spec.fetch_name) {
            continue;
        }
        let constraint_str = spec.constraint.to_string();
        let pkg_key = lockfile
            .specifiers
            .get(&format!("{}@{}", spec.fetch_name, constraint_str))
            .or_else(|| {
                lockfile
                    .specifiers
                    .get(&format!("npm:{}@{}", spec.fetch_name, constraint_str))
            });
        let exact = pkg_key
            .and_then(|key| lockfile.packages.get(key))
            .and_then(|locked| VersionConstraint::parse(&locked.version).ok());
        match exact {
            Some(exact) => {
                pins.insert(spec.fetch_name.clone(), exact);
                exact_pinned.insert(spec.fetch_name);
            }
            None => {
                pins.entry(spec.fetch_name).or_insert(spec.constraint);
            }
        }
    }
    pins
}

/// Fallback peer pins from `lockfile.specifiers` entries that map
/// unambiguously to a single exact version, keyed by fetch name.
///
/// A name pinned to multiple versions is omitted rather than picking an
/// arbitrary first entry. Arbitrary transitive-only `lockfile.packages`
/// rows are never used. This fallback is for auto-installed peers only:
/// callers must pass its result as `auto_peer_pins` (consulted only when
/// `auto_install_peers` is true), never as `declared_peer_pins`, so an
/// undeclared or stale lockfile specifier cannot bypass `--no-peer`.
pub fn unambiguous_lockfile_pins(lockfile: &Lockfile) -> BTreeMap<PackageName, VersionConstraint> {
    let mut versions_by_fetch: BTreeMap<PackageName, BTreeSet<String>> = BTreeMap::new();
    for (spec_key, pkg_key) in &lockfile.specifiers {
        let bare_key = spec_key.strip_prefix("npm:").unwrap_or(spec_key.as_str());
        let Some((name_str, _range)) = bare_key.rsplit_once('@') else {
            continue;
        };
        let Ok(name) = PackageName::parse(name_str) else {
            continue;
        };
        if let Some(locked) = lockfile.packages.get(pkg_key) {
            versions_by_fetch
                .entry(name)
                .or_default()
                .insert(locked.version.clone());
        }
    }
    let mut pins: BTreeMap<PackageName, VersionConstraint> = BTreeMap::new();
    for (name, versions) in versions_by_fetch {
        if versions.len() == 1
            && let Some(version) = versions.iter().next()
            && let Ok(exact) = VersionConstraint::parse(version)
        {
            pins.insert(name, exact);
        }
    }
    pins
}

/// Frozen-lockfile range check for one locked version.
///
/// Comparator clauses match on their own. Dist-tag clauses resolve
/// only via an actual packument obtained from `registry` (exact
/// `dist-tags` lookup through [`Packument::select_version`]); no
/// match is invented offline. When no packument metadata is present
/// (offline frozen reload), an unresolved dist-tag clause fails
/// closed — even for an optional peer/root — rather than accepting
/// an arbitrary locked version. Callers reject the frozen reload
/// (or omit the unresolved optional edge) instead.
fn frozen_range_matches<R: NpmRegistry + ?Sized>(
    range: &NpmRange,
    version: &NpmVersion,
    fetch_name: &PackageName,
    registry: Option<&R>,
) -> bool {
    if range.matches(version) {
        return true;
    }
    if !range.has_dist_tag_clause() {
        return false;
    }
    let mut saw_metadata = false;
    if let Some(reg) = registry {
        for tag in range.dist_tag_clauses() {
            let constraint = VersionConstraint::DistTag(tag.to_owned());
            if let Ok(pack) = reg.fetch_packument_for_constraint(fetch_name, &constraint) {
                saw_metadata = true;
                if let Ok((_, parsed)) = pack.select_version(fetch_name, &constraint)
                    && &parsed == version
                {
                    return true;
                }
            }
        }
    }
    if saw_metadata {
        return false;
    }
    // No packument metadata (e.g. offline frozen reload): fail closed
    // rather than letting an unresolved dist-tag match any version.
    false
}

pub(crate) struct LockRequestOptions<'a> {
    pub registry_origin: &'a str,
    pub frozen_lockfile: bool,
    pub offline: bool,
    pub limits: NpmLimits,
    pub platform: &'a TargetPlatform,
    pub npmrc: Option<&'a NpmrcConfig>,
    pub registry_origin_overridden: bool,
    pub audit: bool,
    pub auto_install_peers: bool,
    pub auto_peer_pins: BTreeMap<PackageName, VersionConstraint>,
    pub declared_peer_pins: BTreeMap<PackageName, VersionConstraint>,
}

pub(crate) fn resolve_lock_requests<R: NpmRegistry + ?Sized>(
    requests: &[NpmRootRequest],
    lockfile: &mut Lockfile,
    cas: &CasStore,
    registry: Option<&R>,
    options: LockRequestOptions<'_>,
) -> Result<(ResolvedNpmGraph, bool), ResolverError> {
    let LockRequestOptions {
        registry_origin,
        frozen_lockfile,
        offline,
        limits,
        platform,
        npmrc,
        registry_origin_overridden,
        audit,
        auto_install_peers,
        auto_peer_pins,
        declared_peer_pins,
    } = options;
    let origin = registry_origin.trim_end_matches('/').to_owned();
    let mut graph = ResolvedNpmGraph::new(&origin, cas.clone())?;
    let registry_host = graph.registry_host.clone();
    let ingestor = TarballIngestor::new(cas.clone(), limits);
    let mut lockfile_modified = false;
    let mut visited_keys: BTreeMap<(PackageName, String), String> = BTreeMap::new();

    let mut locked_siblings: Vec<(PackageName, NpmVersion)> = Vec::new();
    let mut unlocked_reqs: Vec<NpmRootRequest> = Vec::new();

    for req in requests {
        let spec_key = format!("{}@{}", req.name, req.constraint);
        if let Some(pkg_key) = lockfile.specifiers.get(&spec_key).cloned() {
            let locked =
                lockfile
                    .packages
                    .get(&pkg_key)
                    .ok_or_else(|| LockfileError::PackageNotFound {
                        pkg_key: pkg_key.clone(),
                    })?;
            let parsed_ver = NpmVersion::parse(&locked.version)?;
            if let VersionConstraint::Range(range) = &req.constraint
                && !frozen_range_matches(
                    range,
                    &parsed_ver,
                    &req.name,
                    if offline { None } else { registry },
                )
            {
                return Err(ResolverError::FrozenLockfile {
                    reason: format!("locked version `{pkg_key}` does not satisfy `{spec_key}`"),
                });
            }

            let mut ctx = LockedContext {
                lockfile,
                cas,
                ingestor: &ingestor,
                routing: registry,
                transport: if offline { None } else { registry },
                registry_origin: &origin,
                registry_host: &registry_host,
                npmrc,
                registry_origin_overridden,
                offline,
                limits,
                platform,
                visited_keys: &mut visited_keys,
                graph: &mut graph,
            };
            let instance_id = load_locked_package(&req.name, &pkg_key, req.optional, &mut ctx)?;
            if instance_id.is_some() {
                locked_siblings.push((req.name.clone(), parsed_ver));
            }
            graph
                .roots
                .insert((req.name.clone(), req.constraint.to_string()), instance_id);
        } else {
            if frozen_lockfile {
                return Err(ResolverError::FrozenLockfile {
                    reason: format!("specifier `{spec_key}` is not pinned in vael.lock"),
                });
            }
            if offline {
                return Err(ResolverError::Offline {
                    reason: format!(
                        "specifier `{spec_key}` is not in vael.lock and --offline disables network fetches"
                    ),
                });
            }
            if registry.is_none() {
                return Err(ResolverError::Offline {
                    reason: format!(
                        "specifier `{spec_key}` is not in vael.lock / offline CAS cache and remote loading is disabled (--allow-remote required)"
                    ),
                });
            }
            unlocked_reqs.push(req.clone());
        }
    }

    if !unlocked_reqs.is_empty() {
        let reg = registry.ok_or_else(|| ResolverError::Offline {
            reason: "remote loading is disabled (--allow-remote required)".to_owned(),
        })?;
        // Snapshot every locked row reachable from an existing root: a
        // fresh instance landing on one of those package keys must be
        // the same artifact (version + integrity + tree); otherwise
        // `record_graph` would silently overwrite the locked row. The
        // traversal is cycle-safe (iterative DFS with a `visited` set,
        // bounded by `lockfile.packages.len()` pinned rows) and starts
        // from `lockfile.specifiers` values plus the npm dependency
        // targets of every locked JSR/GitHub package, walking across
        // `locked.dependencies` values so transitive rows are protected
        // too. Unreferenced orphan rows remain updatable by
        // `record_graph`, as a legitimate lock update may supersede one.
        let mut pinned_rows: BTreeMap<String, LockedPackage> = BTreeMap::new();
        let mut visited: BTreeSet<String> = BTreeSet::new();
        let mut stack: Vec<String> = Vec::new();
        stack.extend(lockfile.specifiers.values().cloned());
        stack.extend(
            lockfile
                .jsr
                .packages
                .values()
                .flat_map(|pkg| pkg.dependencies.npm.values().cloned()),
        );
        stack.extend(
            lockfile
                .github
                .packages
                .values()
                .flat_map(|pkg| pkg.dependencies.npm.values().cloned()),
        );
        while let Some(pkg_key) = stack.pop() {
            if pinned_rows.len() >= lockfile.packages.len() {
                break;
            }
            if !visited.insert(pkg_key.clone()) {
                continue;
            }
            if let Some(locked) = lockfile.packages.get(&pkg_key) {
                stack.extend(locked.dependencies.values().cloned());
                pinned_rows.insert(pkg_key, locked.clone());
            }
        }
        // Locked sibling roots are existing declarations: pin any
        // auto-installed peer to their exact locked version so the
        // fresh resolution binds the locked instance's version instead
        // of silently selecting a newer satisfying release. They are
        // also declared peers for this batch, so a `--no-peer` fresh
        // resolution synthesizes them on demand instead of failing;
        // the synthetic-root retry below remains as a fallback.
        let mut effective_auto_peer_pins = auto_peer_pins;
        let mut effective_declared_peer_pins = declared_peer_pins;
        for (sibling_name, sibling_version) in &locked_siblings {
            if let Ok(exact) = VersionConstraint::parse(&sibling_version.to_string()) {
                effective_auto_peer_pins.insert(sibling_name.clone(), exact.clone());
                effective_declared_peer_pins.insert(sibling_name.clone(), exact);
            }
        }
        let resolver = NpmGraphResolver::new(reg, cas.clone())
            .with_limits(limits)
            .with_platform(platform.clone())
            .with_authenticated_cached_trees(audit)
            .with_auto_install_peers(auto_install_peers)
            .with_auto_peer_pins(effective_auto_peer_pins)
            .with_declared_peer_pins(effective_declared_peer_pins);

        let mut combined_reqs = unlocked_reqs.clone();
        let mut synthetic_roots: Vec<(PackageName, String)> = Vec::new();
        let mut sub_graph = loop {
            match resolver.resolve_requests(&combined_reqs) {
                Ok(g) => break g,
                Err(ResolverError::MissingPeerDependency {
                    package,
                    version,
                    peer,
                    range,
                }) => {
                    if let Some((_, ver)) = locked_siblings
                        .iter()
                        .find(|(name, _)| name.as_str() == peer.as_str())
                    {
                        let peer_name = PackageName::parse(&peer)?;
                        let constraint = VersionConstraint::parse(&ver.to_string())?;
                        let root_key = (peer_name.clone(), constraint.to_string());
                        if !synthetic_roots.contains(&root_key) {
                            synthetic_roots.push(root_key);
                            combined_reqs.push(NpmRootRequest {
                                name: peer_name,
                                constraint,
                                optional: false,
                            });
                            continue;
                        }
                    }
                    return Err(ResolverError::MissingPeerDependency {
                        package,
                        version,
                        peer,
                        range,
                    });
                }
                Err(err) => return Err(err),
            }
        };
        for root_key in &synthetic_roots {
            sub_graph.roots.remove(root_key);
        }
        // A fresh instance on a transitively reachable locked package key must be
        // the locked artifact; a same-version tarball the registry now
        // serves differently is a conflicting instance, not a silent
        // integrity/tree overwrite. (Same integrity implies the same
        // tarball and tree, so binding differences alone do not conflict.)
        for (id, fresh) in &sub_graph.instances {
            let pkg_key = if fresh.ctx == "0" {
                format!("{}@{}", fresh.name, fresh.version)
            } else {
                id.clone()
            };
            if let Some(locked) = pinned_rows.get(&pkg_key)
                && (locked.version != fresh.version
                    || locked.integrity != fresh.integrity
                    || locked
                        .tree_sha256
                        .as_deref()
                        .is_some_and(|tree| tree != fresh.tree_sha256))
            {
                return Err(ResolverError::ConflictingInstance {
                    instance: id.clone(),
                });
            }
        }
        // `record_graph` replaces rows while `merge` keeps existing
        // instances. They must agree before either operation runs. This
        // check is unconditional: with `audit == false` an unlocked root
        // must still never overwrite a locked sibling's integrity or
        // edges in `vael.lock` while keeping the old instance in memory.
        for (id, fresh) in &sub_graph.instances {
            if let Some(pinned) = graph.instances.get(id)
                && (pinned.name != fresh.name
                    || pinned.version != fresh.version
                    || pinned.registry_origin != fresh.registry_origin
                    || pinned.integrity != fresh.integrity
                    || pinned.tree_sha256 != fresh.tree_sha256
                    || pinned.tarball_url != fresh.tarball_url
                    || pinned.dependencies != fresh.dependencies
                    // Lockfiles omit unselected optional and peer edges.
                    || pinned.optional_dependencies.iter().filter(|(_, target)| target.is_some())
                        .ne(fresh.optional_dependencies.iter().filter(|(_, target)| target.is_some()))
                    || pinned.peer_dependencies.iter().filter(|(_, target)| target.is_some())
                        .ne(fresh.peer_dependencies.iter().filter(|(_, target)| target.is_some())))
            {
                return Err(ResolverError::ConflictingInstance {
                    instance: id.clone(),
                });
            }
        }
        if lockfile.record_graph(&sub_graph) {
            lockfile_modified = true;
        }
        graph.merge(sub_graph);
    }

    Ok((graph, lockfile_modified))
}

struct LockedContext<'a, R: NpmRegistry + ?Sized> {
    lockfile: &'a Lockfile,
    cas: &'a CasStore,
    ingestor: &'a TarballIngestor,
    routing: Option<&'a R>,
    transport: Option<&'a R>,
    registry_origin: &'a str,
    registry_host: &'a str,
    npmrc: Option<&'a NpmrcConfig>,
    registry_origin_overridden: bool,
    offline: bool,
    limits: NpmLimits,
    platform: &'a TargetPlatform,
    visited_keys: &'a mut BTreeMap<(PackageName, String), String>,
    graph: &'a mut ResolvedNpmGraph,
}

fn locked_package_origin_and_host<R: NpmRegistry + ?Sized>(
    expected_name: &PackageName,
    ctx: &LockedContext<'_, R>,
) -> Result<(String, String), ResolverError> {
    let pkg_origin = if let Some(reg) = ctx.routing {
        reg.registry_origin_for_package(expected_name)
            .trim_end_matches('/')
            .to_owned()
    } else if let Some(cfg) = ctx.npmrc {
        if !ctx.registry_origin_overridden {
            cfg.registry_origin_for_package(expected_name.as_str())
                .to_owned()
        } else {
            cfg.scoped_registry_origin_for_package(expected_name.as_str())
                .unwrap_or(ctx.registry_origin)
                .to_owned()
        }
    } else {
        ctx.registry_origin.to_owned()
    };

    if pkg_origin == ctx.registry_origin {
        return Ok((pkg_origin, ctx.registry_host.to_owned()));
    }
    let origin_url = Url::parse(&pkg_origin).map_err(|err| ResolverError::Registry {
        package: expected_name.to_string(),
        reason: err.to_string(),
    })?;
    let host = origin_url
        .host_str()
        .ok_or_else(|| ResolverError::Registry {
            package: expected_name.to_string(),
            reason: "registry origin has no host".to_owned(),
        })?
        .to_owned();
    Ok((pkg_origin, host))
}

fn load_locked_package<R: NpmRegistry + ?Sized>(
    expected_name: &PackageName,
    pkg_key: &str,
    optional: bool,
    ctx: &mut LockedContext<'_, R>,
) -> Result<Option<String>, ResolverError> {
    let visit_key = (expected_name.clone(), pkg_key.to_owned());
    if let Some(existing_id) = ctx.visited_keys.get(&visit_key) {
        return Ok(Some(existing_id.clone()));
    }
    if ctx.graph.instances.len() >= ctx.limits.max_graph_packages {
        return Err(ResolverError::GraphLimitExceeded {
            limit: ctx.limits.max_graph_packages,
        });
    }

    let locked: &LockedPackage =
        ctx.lockfile
            .packages
            .get(pkg_key)
            .ok_or_else(|| LockfileError::PackageNotFound {
                pkg_key: pkg_key.to_owned(),
            })?;
    let _ = NpmVersion::parse(&locked.version)?;

    let pkg_ctx = extract_lock_ctx(expected_name, &locked.version, pkg_key)?;
    let instance_id = format!("{expected_name}@{}~{pkg_ctx}", locked.version);

    let (pkg_origin, pkg_host) = locked_package_origin_and_host(expected_name, ctx)?;
    if ctx.graph.instances.contains_key(&instance_id)
        || ctx.graph.by_url_identity.contains_key(&(
            pkg_host.clone(),
            expected_name.clone(),
            locked.version.clone(),
            pkg_ctx.clone(),
        ))
    {
        return Err(LockfileError::InvalidJson {
            reason: format!(
                "duplicate virtual package identity `{instance_id}` for lockfile key `{pkg_key}`"
            ),
        }
        .into());
    }

    // Load and verify `.tree` from CAS (or fetch tarball when permitted).
    let _ = parse_sha512_sri(&locked.integrity)?;
    let Some(expected_tree_sha256) = locked.tree_sha256.as_deref() else {
        return Err(ResolverError::FrozenLockfile {
            reason: format!("locked package `{pkg_key}` is missing required `treeSha256`"),
        });
    };
    let tree = match PackageTree::load_verified(
        ctx.cas.cache_root(),
        &pkg_origin,
        &locked.integrity,
        Some(expected_tree_sha256),
    )? {
        Some(cached) => cached,
        None => {
            if ctx.offline {
                return Err(ResolverError::Offline {
                    reason: format!(
                        "package `{pkg_key}` is pinned in vael.lock but missing from the offline CAS cache"
                    ),
                });
            }
            let Some(reg) = ctx.transport else {
                return Err(ResolverError::Offline {
                    reason: format!(
                        "package `{pkg_key}` is pinned in vael.lock but missing from the CAS cache and remote loading is disabled (--allow-remote required)"
                    ),
                });
            };
            let tarball_url = if !locked.tarball_url.is_empty() {
                locked.tarball_url.clone()
            } else {
                let constraint = VersionConstraint::parse(&locked.version)?;
                let packument = reg.fetch_packument_for_constraint(expected_name, &constraint)?;
                let meta = packument.versions.get(&locked.version).ok_or_else(|| {
                    ResolverError::NoMatchingVersion {
                        package: expected_name.to_string(),
                        constraint: locked.version.clone(),
                    }
                })?;
                if let Some(pack_integrity) = meta.dist.integrity.as_deref() {
                    ctx.lockfile.verify_integrity(pkg_key, pack_integrity)?;
                }
                meta.dist.tarball.clone()
            };
            let tgz = reg.fetch_tarball(&tarball_url, &locked.integrity)?;
            let tree = ctx.ingestor.ingest(&pkg_origin, &locked.integrity, &tgz)?;
            if expected_tree_sha256 != tree.tree_sha256 {
                return Err(CasError::IntegrityMismatch {
                    expected: expected_tree_sha256.to_owned(),
                    actual: tree.tree_sha256,
                }
                .into());
            }
            tree
        }
    };

    let pkg_entry = tree
        .get_file("package.json")
        .ok_or(TarballError::MissingPackageJson)?;
    let package_json = read_package_json_from_cas(ctx.cas, &pkg_entry.sha256, pkg_entry.size)?;

    if package_json.name.as_deref() != Some(expected_name.as_str()) {
        return Err(ResolverError::PackageIdentityMismatch {
            expected: expected_name.to_string(),
            actual: package_json.name.clone(),
        });
    }
    if package_json.version.as_deref() != Some(locked.version.as_str()) {
        return Err(ResolverError::PackageVersionMismatch {
            package: expected_name.to_string(),
            expected: locked.version.clone(),
            actual: package_json
                .version
                .clone()
                .unwrap_or_else(|| "<missing>".to_owned()),
        });
    }
    if !ctx.platform.matches(
        package_json.os.as_deref(),
        package_json.cpu.as_deref(),
        package_json.libc.as_deref(),
    ) {
        if optional {
            return Ok(None);
        }
        return Err(ResolverError::UnsupportedPlatform {
            package: expected_name.to_string(),
            version: locked.version.clone(),
            os: ctx.platform.os.clone(),
            cpu: ctx.platform.cpu.clone(),
        });
    }

    for dep_name in package_json.dependencies.keys() {
        // Dual-listed optionals are optional. A lockfile from another OS may
        // omit the edge; that is not a missing required dependency.
        if package_json.optional_dependencies.contains_key(dep_name) {
            continue;
        }
        if !locked.dependencies.contains_key(dep_name) {
            return Err(ResolverError::FrozenLockfile {
                reason: format!(
                    "locked package `{pkg_key}` is missing required dependency `{dep_name}`"
                ),
            });
        }
    }
    for peer_name in package_json.peer_dependencies.keys() {
        let is_optional_peer = package_json
            .peer_dependencies_meta
            .get(peer_name)
            .is_some_and(|m| m.optional);
        if !is_optional_peer && !locked.dependencies.contains_key(peer_name) {
            return Err(ResolverError::FrozenLockfile {
                reason: format!(
                    "locked package `{pkg_key}` is missing required peer dependency `{peer_name}`"
                ),
            });
        }
    }

    // Record visited before recursing so dependency cycles terminate cleanly.
    ctx.visited_keys.insert(visit_key, instance_id.clone());

    let mut deps = BTreeMap::new();
    let mut opt_deps = BTreeMap::new();
    let mut peer_deps = BTreeMap::new();

    for (dep_name_str, dep_pkg_key) in &locked.dependencies {
        if !package_json.is_declared_dependency(dep_name_str) {
            return Err(ResolverError::DisallowedImport {
                referrer: pkg_key.to_owned(),
                specifier: dep_name_str.to_owned(),
                reason: format!(
                    "locked dependency `{dep_name_str}` is not declared in dependencies, optionalDependencies, or peerDependencies of `{expected_name}`"
                ),
            });
        }
        // Optional range wins, matching `dependency_constraint` and install.
        // A dual-listed pin selected from `optionalDependencies` must satisfy
        // that range on frozen reload, not the `dependencies` range.
        let declared_range = package_json
            .optional_dependencies
            .get(dep_name_str)
            .or_else(|| package_json.dependencies.get(dep_name_str))
            .or_else(|| package_json.peer_dependencies.get(dep_name_str))
            .expect("checked by is_declared_dependency");
        // Optional wins when the name is in both maps, so a frozen reload
        // treats a dual-listed optional as optional if another OS omitted it.
        let is_opt = package_json
            .optional_dependencies
            .contains_key(dep_name_str);
        let is_peer = package_json.peer_dependencies.contains_key(dep_name_str)
            && !package_json.dependencies.contains_key(dep_name_str)
            && !is_opt;
        // A peer-only row must use the same range-only parser as a fresh
        // install. Otherwise a peer alias to a dist-tag passes frozen reload
        // although a clean install rejects the declaration, and an empty peer
        // range fails here after it succeeded on install.
        let declared_spec = if is_peer {
            let peer = parse_peer_dependency_spec(dep_name_str, declared_range)?;
            DependencySpec {
                bind_name: peer.bind_name,
                fetch_name: peer.fetch_name,
                constraint: VersionConstraint::Range(peer.range),
            }
        } else {
            parse_dependency_spec(dep_name_str, declared_range)?
        };
        let declared_constraint = declared_spec.constraint;
        let child_locked = ctx.lockfile.packages.get(dep_pkg_key).ok_or_else(|| {
            LockfileError::PackageNotFound {
                pkg_key: dep_pkg_key.clone(),
            }
        })?;
        let child_ver = NpmVersion::parse(&child_locked.version)?;
        // Frozen peer ranges: comparator clauses validate as usual;
        // dist-tag clauses resolve only via a present packument
        // (transport). An unresolved dist-tag (e.g. offline reload)
        // fails closed, even for an optional peer, rather than
        // accepting an arbitrary locked version.
        if let VersionConstraint::Range(range) = &declared_constraint
            && !frozen_range_matches(range, &child_ver, &declared_spec.fetch_name, ctx.transport)
        {
            return Err(ResolverError::FrozenLockfile {
                reason: format!(
                    "locked dependency `{dep_pkg_key}` of `{pkg_key}` does not satisfy `{dep_name_str}@{declared_range}`"
                ),
            });
        }

        let real_name = package_name_from_lock_key(dep_pkg_key)?;
        if real_name != declared_spec.fetch_name {
            return Err(ResolverError::FrozenLockfile {
                reason: format!(
                    "locked dependency `{dep_pkg_key}` of `{pkg_key}` does not match alias target `{}`",
                    declared_spec.fetch_name
                ),
            });
        }
        let bind_name = declared_spec.bind_name;
        let child_id = load_locked_package(&real_name, dep_pkg_key, is_opt, ctx)?;
        if is_opt {
            opt_deps.insert(bind_name, child_id);
        } else if is_peer {
            peer_deps.insert(bind_name, child_id);
        } else if let Some(id) = child_id {
            deps.insert(bind_name, id);
        }
    }

    let script_audit = package_json.build_script_audit(
        expected_name.as_str(),
        &locked.version,
        tree.has_binding_gyp,
        tree.skipped_native.clone(),
    );

    let resolved = ResolvedNpmPackage {
        instance_id: instance_id.clone(),
        registry_host: pkg_host.clone(),
        registry_origin: pkg_origin,
        name: expected_name.clone(),
        version: locked.version.clone(),
        ctx: pkg_ctx,
        tarball_url: locked.tarball_url.clone(),
        integrity: locked.integrity.clone(),
        tree_sha256: tree.tree_sha256.clone(),
        tree,
        package_json,
        dependencies: deps,
        optional_dependencies: opt_deps,
        peer_dependencies: peer_deps,
        script_audit,
    };

    ctx.graph.by_url_identity.insert(
        (
            pkg_host,
            resolved.name.clone(),
            resolved.version.clone(),
            resolved.ctx.clone(),
        ),
        instance_id.clone(),
    );
    ctx.graph.instances.insert(instance_id.clone(), resolved);

    Ok(Some(instance_id))
}

/// Loads one locked npm package key from `lockfile` and `cas` without network.
///
/// `pkg_key` is a top-level `packages` key (`name@version` or a peer-context
/// key). The returned graph contains the package so a later `npm://` load can
/// verify the same CAS bytes. `subpath` is an export subpath without a leading
/// `./`.
pub fn load_locked_npm_package(
    lockfile: &Lockfile,
    cas: &CasStore,
    pkg_key: &str,
    subpath: Option<&str>,
    registry_origin: &str,
) -> Result<(ResolvedNpmGraph, Url), ResolverError> {
    let name = package_name_from_lock_key(pkg_key)?;
    let mut graph = ResolvedNpmGraph::new(registry_origin, cas.clone())?;
    let limits = NpmLimits::default();
    let ingestor = TarballIngestor::new(cas.clone(), limits);
    let platform = TargetPlatform::current();
    let mut visited_keys = BTreeMap::new();
    let registry_host = graph.registry_host.clone();
    let registry: Option<&dyn NpmRegistry> = None;
    let mut ctx = LockedContext {
        lockfile,
        cas,
        ingestor: &ingestor,
        routing: registry,
        transport: None,
        registry_origin,
        registry_host: &registry_host,
        npmrc: None,
        registry_origin_overridden: false,
        offline: true,
        limits,
        platform: &platform,
        visited_keys: &mut visited_keys,
        graph: &mut graph,
    };
    let instance_id = load_locked_package(&name, pkg_key, false, &mut ctx)?.ok_or_else(|| {
        ResolverError::UnresolvedTarget {
            reason: format!("locked package `{pkg_key}` is not available offline"),
        }
    })?;
    let url = graph.resolve_instance_entry(&instance_id, subpath)?;
    Ok((graph, url))
}

/// A `package.json` dependency, including an `npm:` alias.
pub struct DependencySpec {
    /// Name used by `require` / `import` (the object key).
    pub bind_name: PackageName,
    /// Registry package to fetch. Equals `bind_name` unless this is an alias.
    pub fetch_name: PackageName,
    /// Version constraint for the fetched package.
    pub constraint: VersionConstraint,
}

/// Parses `key` + `spec` from `dependencies` or `optionalDependencies`.
///
/// `npm:react-is@^18.3.1` and `npm:@scope/bar@1.2.3` fetch the target package
/// and bind it under `key`. A malformed `npm:` spec fails closed.
pub fn parse_dependency_spec(key: &str, spec: &str) -> Result<DependencySpec, ResolverError> {
    let bind_name = PackageName::parse(key)?;
    if let Some(rest) = spec.strip_prefix("npm:") {
        let (fetch_name, constraint) = parse_npm_alias_target(rest, spec)?;
        return Ok(DependencySpec {
            bind_name,
            fetch_name,
            constraint,
        });
    }
    let constraint = VersionConstraint::parse(spec)?;
    Ok(DependencySpec {
        fetch_name: bind_name.clone(),
        bind_name,
        constraint,
    })
}

/// A parsed `peerDependencies` entry.
pub(crate) struct PeerDependencySpec {
    /// Name used by `require` / `import` (the object key).
    pub(crate) bind_name: PackageName,
    /// Registry package to fetch. Equals `bind_name` unless this is an alias.
    pub(crate) fetch_name: PackageName,
    /// Peer range. An empty spec is `*`.
    pub(crate) range: NpmRange,
}

/// Parses a `peerDependencies` entry.
///
/// A non-alias peer spec is a SemVer range that may also contain bare
/// dist-tag `||` alternatives (`>=3.0.0 || insiders`), including a lone
/// dist-tag such as an optional peer's `latest`: published packages use
/// those forms, and rejecting them fails the whole graph at range-parse
/// time even when the peer is absent or optional. At validation time a
/// dist-tag clause resolves only against the peer packument's actual
/// `dist-tags` map (`peer_matches` / `frozen_range_matches`);
/// [`NpmRange::matches`] alone never invents a dist-tag match. An
/// `npm:` alias peer
/// spec stays range-only (a dist-tag alias target is rejected). An empty
/// range is `*`, matching npm and [`NpmRange::parse`];
/// [`parse_dependency_spec`] rejects it. Install and frozen-reload
/// validation both go through this function so a peer alias that a clean
/// install rejects cannot slip through a lockfile reload.
pub(crate) fn parse_peer_dependency_spec(
    key: &str,
    spec: &str,
) -> Result<PeerDependencySpec, ResolverError> {
    let bind_name = PackageName::parse(key)?;
    if let Some(rest) = spec.strip_prefix("npm:") {
        let (fetch_name, constraint) = parse_npm_alias_target(rest, spec)?;
        let VersionConstraint::Range(range) = constraint else {
            return Err(SemverError::InvalidRange {
                range: spec.to_owned(),
                reason: "peer dependency must be a SemVer range, not a dist-tag".to_owned(),
            }
            .into());
        };
        return Ok(PeerDependencySpec {
            bind_name,
            fetch_name,
            range,
        });
    }
    let range = NpmRange::parse_allowing_dist_tag_clauses(spec)?;
    Ok(PeerDependencySpec {
        fetch_name: bind_name.clone(),
        bind_name,
        range,
    })
}

fn parse_npm_alias_target(
    rest: &str,
    original: &str,
) -> Result<(PackageName, VersionConstraint), ResolverError> {
    if rest.is_empty() || rest.starts_with('/') || rest.contains(['\\', '%', '?', '#']) {
        return Err(alias_error(original, "malformed npm: alias"));
    }
    let (name_str, range_str) = if let Some(after_scope) = rest.strip_prefix('@') {
        let Some((scope, remainder)) = after_scope.split_once('/') else {
            return Err(alias_error(
                original,
                "scoped alias must be `@scope/name@version`",
            ));
        };
        let Some((name, range)) = remainder.split_once('@') else {
            return Err(alias_error(original, "npm: alias is missing `@version`"));
        };
        if scope.is_empty() || name.is_empty() || name.contains('/') {
            return Err(alias_error(original, "malformed scoped npm: alias"));
        }
        let name_len = 1 + scope.len() + 1 + name.len();
        (&rest[..name_len], range)
    } else {
        let Some((name, range)) = rest.split_once('@') else {
            return Err(alias_error(original, "npm: alias is missing `@version`"));
        };
        if name.is_empty() || name.contains('/') {
            return Err(alias_error(original, "malformed npm: alias"));
        }
        (name, range)
    };
    if range_str.is_empty() || range_str.contains('/') {
        return Err(alias_error(
            original,
            "npm: alias range is empty or contains a subpath",
        ));
    }
    let fetch_name = PackageName::parse(name_str)?;
    let constraint = VersionConstraint::parse(range_str)?;
    Ok((fetch_name, constraint))
}

fn alias_error(spec: &str, reason: &str) -> ResolverError {
    ResolverError::Semver(SemverError::InvalidRange {
        range: spec.to_owned(),
        reason: reason.to_owned(),
    })
}

fn package_name_from_lock_key(pkg_key: &str) -> Result<PackageName, ResolverError> {
    let base = pkg_key
        .split_once('~')
        .map(|(head, _)| head)
        .unwrap_or(pkg_key);
    let name = base.rsplit_once('@').map(|(name, _)| name).ok_or_else(|| {
        ResolverError::UnresolvedTarget {
            reason: "invalid locked npm package key".to_owned(),
        }
    })?;
    PackageName::parse(name).map_err(|err| ResolverError::UnresolvedTarget {
        reason: err.to_string(),
    })
}

fn extract_lock_ctx(
    name: &PackageName,
    version: &str,
    pkg_key: &str,
) -> Result<String, ResolverError> {
    let base = format!("{name}@{version}");
    if pkg_key == base {
        return Ok("0".to_owned());
    }
    if let Some(rest) = pkg_key.strip_prefix(&base)
        && let Some(ctx) = rest.strip_prefix('~')
        && let Some(hex) = ctx.strip_prefix('p')
        && hex.len() == 32
        && hex
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return Ok(ctx.to_owned());
    }
    Err(LockfileError::InvalidJson {
        reason: format!("invalid lockfile package key `{pkg_key}` for `{base}`"),
    }
    .into())
}

fn has_scheme_prefix_ci(specifier: &str, prefix_lower: &str) -> bool {
    specifier
        .get(..prefix_lower.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix_lower))
}

#[cfg(test)]
mod cjs_graph_tests {
    use std::collections::BTreeMap;

    use url::Url;

    use super::*;
    use crate::package_json::PackageJson;
    use crate::specifier::PackageName;
    use crate::tarball::{PackageTree, TreeFileEntry};

    struct GraphFix {
        _tmp: tempfile::TempDir,
        graph: ResolvedNpmGraph,
    }

    impl GraphFix {
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let cas = CasStore::new(tmp.path());
            let graph = ResolvedNpmGraph::new("https://registry.npmjs.org", cas).unwrap();
            Self { _tmp: tmp, graph }
        }

        fn add(&mut self, name: &str, json: &str, files: &[(&str, &str)], deps: &[(&str, &str)]) {
            let mut map = BTreeMap::new();
            for (path, body) in files {
                let digest = self.graph.cas.write_verified(body.as_bytes()).unwrap();
                map.insert(
                    (*path).to_owned(),
                    TreeFileEntry {
                        sha256: digest.sha256,
                        size: digest.size,
                    },
                );
            }
            let package_json = PackageJson::parse_str(json).unwrap();
            let pkg_name = PackageName::parse(name).unwrap();
            let mut dependencies = BTreeMap::new();
            for (dep, instance) in deps {
                dependencies.insert(PackageName::parse(dep).unwrap(), (*instance).to_owned());
            }
            let instance_id = format!("{name}@1.0.0~0");
            self.graph.insert_test_instance(ResolvedNpmPackage {
                instance_id: instance_id.clone(),
                registry_host: "registry.npmjs.org".to_owned(),
                registry_origin: "https://registry.npmjs.org".to_owned(),
                name: pkg_name,
                version: "1.0.0".to_owned(),
                ctx: "0".to_owned(),
                tarball_url: "https://example.invalid/pkg.tgz".to_owned(),
                integrity: "sha512-test".to_owned(),
                tree_sha256: String::new(),
                tree: PackageTree {
                    version: 1,
                    integrity: "sha512-test".to_owned(),
                    files: map,
                    skipped_native: Vec::new(),
                    has_binding_gyp: false,
                    tree_sha256: String::new(),
                },
                package_json: package_json.clone(),
                dependencies,
                optional_dependencies: BTreeMap::new(),
                peer_dependencies: BTreeMap::new(),
                script_audit: package_json.build_script_audit(name, "1.0.0", false, Vec::new()),
            });
        }
    }

    fn parent(rel: &str) -> Url {
        build_virtual_url(
            "registry.npmjs.org",
            &PackageName::parse("parent").unwrap(),
            "1.0.0",
            "0",
            rel,
        )
        .unwrap()
    }

    fn file_of(target: NpmCjsTarget) -> NpmResolvedFile {
        match target {
            NpmCjsTarget::File(file) => file,
            NpmCjsTarget::NodeBuiltin(id) => panic!("expected file, got builtin {id}"),
        }
    }

    #[test]
    fn directory_anchors_require_existing_owned_tree_paths() {
        let mut fix = GraphFix::new();
        fix.add(
            "parent",
            r#"{"name":"parent"}"#,
            &[("src/main.js", ""), ("src/sub/value.js", "")],
            &[],
        );
        let caller = parent("src/main.js");
        for path in [
            "__create_require__",
            "src/__create_require__",
            "src/sub/__create_require__",
        ] {
            assert!(fix.graph.caller_owns_instance_file(&caller, &parent(path)));
        }
        for path in [
            "missing/__create_require__",
            "src/subdir/__create_require__",
            "src/not__create_require__",
        ] {
            assert!(!fix.graph.caller_owns_instance_file(&caller, &parent(path)));
        }
        assert!(
            !fix.graph
                .caller_owns_instance_file(&parent("fake.js"), &parent("src/__create_require__"))
        );
        let other = build_virtual_url(
            "registry.npmjs.org",
            &PackageName::parse("other").unwrap(),
            "1.0.0",
            "0",
            "__create_require__",
        )
        .unwrap();
        assert!(!fix.graph.caller_owns_instance_file(&caller, &other));
    }

    #[test]
    fn npm_alias_accepts_prerelease_union() {
        let spec = parse_dependency_spec(
            "@typescript/native",
            "npm:typescript@>=7.1.0-dev.20261009.1 || >=7.1.0-beta <7.1.0-dev",
        )
        .unwrap();
        assert_eq!(spec.fetch_name.as_str(), "typescript");
        let VersionConstraint::Range(range) = spec.constraint else {
            panic!("expected range");
        };
        assert!(range.matches(&NpmVersion::parse("7.1.0-dev.20261009.1").unwrap()));
        assert!(range.matches(&NpmVersion::parse("7.1.0-beta").unwrap()));
        assert!(!range.matches(&NpmVersion::parse("7.1.0-alpha").unwrap()));
    }

    #[test]
    fn npm_alias_specs_accept_scoped_targets_and_reject_malformed() {
        let alias = parse_dependency_spec("react-is-18", "npm:react-is@^18.3.1").unwrap();
        assert_eq!(alias.bind_name.as_str(), "react-is-18");
        assert_eq!(alias.fetch_name.as_str(), "react-is");
        assert_eq!(alias.constraint.to_string(), "^18.3.1");
        let scoped = parse_dependency_spec("foo", "npm:@scope/bar@1.2.3").unwrap();
        assert_eq!(scoped.fetch_name.as_str(), "@scope/bar");
        assert_eq!(scoped.constraint.to_string(), "1.2.3");
        for bad in [
            "npm:",
            "npm:react-is",
            "npm:@scope/bar",
            "npm:react-is@",
            "npm:react-is@1.0.0/extra",
            "npm:_bad-name@1.0.0",
            "npm://evil@1.0.0",
        ] {
            assert!(
                parse_dependency_spec("foo", bad).is_err(),
                "expected `{bad}` to be rejected"
            );
        }
    }

    #[test]
    fn peer_specs_require_ranges_and_accept_empty_ranges() {
        // npm and NpmRange treat an empty peer value as `*`.
        let empty = parse_peer_dependency_spec("host", "").unwrap();
        assert_eq!(empty.bind_name.as_str(), "host");
        assert_eq!(empty.fetch_name.as_str(), "host");
        assert!(empty.range.matches(&NpmVersion::parse("0.0.1").unwrap()));
        assert!(empty.range.matches(&NpmVersion::parse("99.0.0").unwrap()));

        // Aliases keep the range-only rule: a dist-tag alias target is
        // rejected. A non-alias lone dist-tag (`latest`) and mixed
        // dist-tag unions (`>=3.0.0 || insiders`) are accepted, matching
        // published peer ranges.
        let alias = parse_peer_dependency_spec("alias", "npm:host@^1.2.0").unwrap();
        assert_eq!(alias.fetch_name.as_str(), "host");
        for bad in ["npm:host@latest", "npm:host@next"] {
            assert!(
                parse_peer_dependency_spec("host", bad).is_err(),
                "peer alias dist-tag `{bad}` must be rejected"
            );
        }
        // A lone `latest` peer range invents no match on its own: it
        // matches only the peer packument's `dist-tags["latest"]`
        // version (via `matches_with_dist_tags` / `peer_matches`).
        let latest = parse_peer_dependency_spec("host", "latest").unwrap();
        assert!(!latest.range.matches(&NpmVersion::parse("1.2.3").unwrap()));
        assert!(!latest.range.matches(&NpmVersion::parse("2.0.0").unwrap()));
        let latest_tags: BTreeMap<String, String> = [("latest".to_owned(), "2.0.0".to_owned())]
            .into_iter()
            .collect();
        assert!(
            latest
                .range
                .matches_with_dist_tags(&NpmVersion::parse("2.0.0").unwrap(), &latest_tags)
        );
        assert!(
            !latest
                .range
                .matches_with_dist_tags(&NpmVersion::parse("1.2.3").unwrap(), &latest_tags)
        );
        // Empty union clauses fail closed through the peer parser too.
        for bad in ["latest ||", "|| latest", ">=3.0.0 || insiders ||"] {
            assert!(
                parse_peer_dependency_spec("host", bad).is_err(),
                "peer spec `{bad}` must fail closed"
            );
        }
        let mixed =
            parse_peer_dependency_spec("tailwindcss", ">=3.0.0 || >=4.0.0 || insiders").unwrap();
        // Comparator clauses match cleanly on their own.
        assert!(mixed.range.matches(&NpmVersion::parse("3.4.0").unwrap()));
        assert!(!mixed.range.matches(&NpmVersion::parse("2.0.0").unwrap()));
        // `insiders` matches only via an actual `dist-tags` entry.
        assert!(
            !mixed
                .range
                .matches(&NpmVersion::parse("4.0.0-insiders.abc123").unwrap())
        );
        let insiders_tags: BTreeMap<String, String> =
            [("insiders".to_owned(), "4.0.0-insiders.abc123".to_owned())]
                .into_iter()
                .collect();
        assert!(mixed.range.matches_with_dist_tags(
            &NpmVersion::parse("4.0.0-insiders.abc123").unwrap(),
            &insiders_tags
        ));
        let insiders_elsewhere: BTreeMap<String, String> =
            [("insiders".to_owned(), "3.0.0".to_owned())]
                .into_iter()
                .collect();
        assert!(!mixed.range.matches_with_dist_tags(
            &NpmVersion::parse("4.0.0-insiders.abc123").unwrap(),
            &insiders_elsewhere
        ));
    }

    // Non-SemVer packument entries must not fail unrelated selections: a
    // range skips them, a usable dist-tag still resolves, and a dist-tag
    // pointing at a non-SemVer version is a clean no-match.
    #[test]
    fn packument_selection_ignores_non_semver_entries() {
        let dist = |tarball: &str| PackumentDist {
            tarball: tarball.to_owned(),
            integrity: Some("sha512-test".to_owned()),
            shasum: None,
        };
        let meta = |version: &str| PackumentVersion {
            version: version.to_owned(),
            dist: dist("https://example.invalid/pkg.tgz"),
            dependencies: BTreeMap::new(),
            optional_dependencies: BTreeMap::new(),
            peer_dependencies: BTreeMap::new(),
            peer_dependencies_meta: BTreeMap::new(),
            os: None,
            cpu: None,
            libc: None,
        };
        let mut versions = BTreeMap::new();
        versions.insert("1.0.0".to_owned(), meta("1.0.0"));
        versions.insert(
            "0.0.0-insiders.e3714a3".to_owned(),
            meta("0.0.0-insiders.e3714a3"),
        );
        versions.insert("insiders".to_owned(), meta("insiders"));
        let mut dist_tags = BTreeMap::new();
        dist_tags.insert("latest".to_owned(), "1.0.0".to_owned());
        dist_tags.insert("insiders".to_owned(), "0.0.0-insiders.e3714a3".to_owned());
        dist_tags.insert("legacy".to_owned(), "insiders".to_owned());
        let pack = Packument {
            name: "demo".to_owned(),
            dist_tags,
            versions,
        };
        let name = PackageName::parse("demo").unwrap();

        let (meta, parsed) = pack
            .select_version(&name, &VersionConstraint::parse("*").unwrap())
            .unwrap();
        assert_eq!(meta.version, "1.0.0");
        assert_eq!(parsed.to_string(), "1.0.0");

        let (meta, _) = pack
            .select_version(&name, &VersionConstraint::DistTag("insiders".to_owned()))
            .unwrap();
        assert_eq!(meta.version, "0.0.0-insiders.e3714a3");

        assert!(matches!(
            pack.select_version(&name, &VersionConstraint::DistTag("legacy".to_owned()),),
            Err(ResolverError::NoMatchingVersion { .. })
        ));
    }

    // Mixed ranges resolve dist-tag clauses strictly through
    // `packument.dist_tags`: `insiders` selects its tagged version
    // even when that is a stable release or a differently named
    // prerelease, and never a like-named prerelease by heuristic.
    // `latest` selects only `dist-tags["latest"]`, not any stable.
    #[test]
    fn packument_mixed_range_resolves_dist_tags_strictly() {
        let meta = |version: &str| PackumentVersion {
            version: version.to_owned(),
            dist: PackumentDist {
                tarball: "https://example.invalid/pkg.tgz".to_owned(),
                integrity: Some("sha512-test".to_owned()),
                shasum: None,
            },
            dependencies: BTreeMap::new(),
            optional_dependencies: BTreeMap::new(),
            peer_dependencies: BTreeMap::new(),
            peer_dependencies_meta: BTreeMap::new(),
            os: None,
            cpu: None,
            libc: None,
        };
        let mut versions = BTreeMap::new();
        for v in [
            "1.0.0",
            "2.0.0",
            "3.5.0",
            "4.0.0-insiders.1",
            "4.0.0-alpha.9",
        ] {
            versions.insert(v.to_owned(), meta(v));
        }
        let mut dist_tags = BTreeMap::new();
        dist_tags.insert("latest".to_owned(), "2.0.0".to_owned());
        // `insiders` points at a stable release here, not a prerelease.
        dist_tags.insert("insiders".to_owned(), "1.0.0".to_owned());
        // `beta` points at a differently named prerelease.
        dist_tags.insert("beta".to_owned(), "4.0.0-alpha.9".to_owned());
        let pack = Packument {
            name: "demo".to_owned(),
            dist_tags,
            versions,
        };
        let name = PackageName::parse("demo").unwrap();
        let select = |raw: &str| {
            let constraint = VersionConstraint::parse(raw).unwrap();
            pack.select_version(&name, &constraint)
                .map(|(m, _)| m.version.clone())
        };

        // Comparator clause wins when it selects the highest version.
        assert_eq!(select(">=3.0.0 || insiders").unwrap(), "3.5.0");
        // No comparator match: strictly the tagged version, even
        // though a like-named prerelease (4.0.0-insiders.1) exists.
        assert_eq!(select(">=99.0.0 || insiders").unwrap(), "1.0.0");
        assert_eq!(select(">=99.0.0 || beta").unwrap(), "4.0.0-alpha.9");
        // `latest` as a lone constraint is the DistTag path.
        assert_eq!(select("latest").unwrap(), "2.0.0");
        assert_eq!(select(">=99.0.0 || latest").unwrap(), "2.0.0");
        // Absent tag in a mixed range: no candidate from that clause.
        assert!(matches!(
            select(">=99.0.0 || missing-tag"),
            Err(ResolverError::NoMatchingVersion { .. })
        ));
    }

    // `--frozen-lockfile` (via `resolve_lock_requests`) rejects a
    // locked version that does not satisfy the requested range before
    // any CAS/network access.
    #[test]
    fn frozen_lockfile_rejects_mismatched_locked_version() {
        let tmp = tempfile::tempdir().unwrap();
        let cas = CasStore::new(tmp.path());
        let mut lockfile = Lockfile::new();
        lockfile
            .specifiers
            .insert("demo@>=2.0.0".to_owned(), "demo@1.0.0".to_owned());
        lockfile.packages.insert(
            "demo@1.0.0".to_owned(),
            LockedPackage {
                version: "1.0.0".to_owned(),
                integrity: "sha512-test".to_owned(),
                tree_sha256: Some("0".repeat(64)),
                tarball_url: String::new(),
                dependencies: BTreeMap::new(),
            },
        );
        let platform = TargetPlatform::current();
        let limits = crate::tarball::NpmLimits::default();
        let requests = vec![NpmRootRequest {
            name: PackageName::parse("demo").unwrap(),
            constraint: VersionConstraint::parse(">=2.0.0").unwrap(),
            optional: false,
        }];
        let err = resolve_lock_requests::<OfflineNpmRegistry>(
            &requests,
            &mut lockfile,
            &cas,
            None,
            LockRequestOptions {
                registry_origin: "https://registry.npmjs.org",
                frozen_lockfile: true,
                offline: true,
                limits,
                platform: &platform,
                npmrc: None,
                registry_origin_overridden: false,
                audit: false,
                auto_install_peers: true,
                auto_peer_pins: BTreeMap::new(),
                declared_peer_pins: BTreeMap::new(),
            },
        )
        .unwrap_err();
        assert!(
            matches!(err, ResolverError::FrozenLockfile { .. }),
            "expected frozen-lockfile rejection, got {err:?}"
        );
        // The strict dist-tag helper agrees: a mismatched comparator
        // range fails even with no dist-tag clause involved.
        let range = NpmRange::parse(">=2.0.0").unwrap();
        assert!(!frozen_range_matches(
            &range,
            &NpmVersion::parse("1.0.0").unwrap(),
            &PackageName::parse("demo").unwrap(),
            None::<&OfflineNpmRegistry>,
        ));
    }

    // Offline frozen reload must fail closed on an unresolved
    // dist-tag: an optional root whose mixed range (`>=99.0.0 ||
    // latest`) cannot be resolved without packument metadata is
    // rejected, not matched against an arbitrary locked version.
    #[test]
    fn frozen_dist_tag_fails_closed_offline_for_optional_root() {
        let name = PackageName::parse("demo").unwrap();
        let range = NpmRange::parse_allowing_dist_tag_clauses(">=99.0.0 || latest").unwrap();
        assert!(range.has_dist_tag_clause());
        // No registry metadata at all (offline): no version matches,
        // whatever the locked version happens to be.
        for version in ["0.0.1", "1.0.0", "98.0.0"] {
            assert!(
                !frozen_range_matches(
                    &range,
                    &NpmVersion::parse(version).unwrap(),
                    &name,
                    None::<&OfflineNpmRegistry>,
                ),
                "offline frozen dist-tag must not match `{version}`"
            );
        }

        // Integration: an optional locked root with that range is
        // rejected as a frozen-lockfile mismatch before any
        // CAS/network access, instead of loading the arbitrary
        // locked `1.0.0`.
        let tmp = tempfile::tempdir().unwrap();
        let cas = CasStore::new(tmp.path());
        let mut lockfile = Lockfile::new();
        lockfile.specifiers.insert(
            "demo@>=99.0.0 || latest".to_owned(),
            "demo@1.0.0".to_owned(),
        );
        lockfile.packages.insert(
            "demo@1.0.0".to_owned(),
            LockedPackage {
                version: "1.0.0".to_owned(),
                integrity: "sha512-test".to_owned(),
                tree_sha256: Some("0".repeat(64)),
                tarball_url: String::new(),
                dependencies: BTreeMap::new(),
            },
        );
        let platform = TargetPlatform::current();
        let limits = crate::tarball::NpmLimits::default();
        let requests = vec![NpmRootRequest {
            name,
            constraint: VersionConstraint::parse(">=99.0.0 || latest").unwrap(),
            optional: true,
        }];
        let err = resolve_lock_requests::<OfflineNpmRegistry>(
            &requests,
            &mut lockfile,
            &cas,
            None,
            LockRequestOptions {
                registry_origin: "https://registry.npmjs.org",
                frozen_lockfile: true,
                offline: true,
                limits,
                platform: &platform,
                npmrc: None,
                registry_origin_overridden: false,
                audit: false,
                auto_install_peers: true,
                auto_peer_pins: BTreeMap::new(),
                declared_peer_pins: BTreeMap::new(),
            },
        )
        .unwrap_err();
        assert!(
            matches!(err, ResolverError::FrozenLockfile { .. }),
            "expected frozen-lockfile rejection for unresolved dist-tag, got {err:?}"
        );
    }

    // Package-internal relative specifiers: `.//` collapses like Node/POSIX
    // and a standalone `#` segment is a literal directory, while escapes,
    // fragments, and percent-encodings stay rejected in both mode families.
    #[test]
    fn relative_hash_and_double_slash_specifiers_resolve_inside_package() {
        let mut fix = GraphFix::new();
        fix.add(
            "parent",
            r#"{"name":"parent","type":"commonjs"}"#,
            &[
                ("index.js", "module.exports = 1;\n"),
                ("string/#/contains.js", "module.exports = 2;\n"),
                (
                    "string/index.js",
                    "module.exports = require('./#/contains');\n",
                ),
                (
                    "array/index.js",
                    "module.exports = require('../string/#/contains');\n",
                ),
                (
                    "sub/reusable.js",
                    "module.exports = require('.//../string/#/contains');\n",
                ),
            ],
            &[],
        );

        let cjs = fix
            .graph
            .resolve_cjs_specifier(&parent("string/index.js"), "./#/contains")
            .unwrap();
        let file = file_of(cjs);
        assert_eq!(file.rel_path, "string/#/contains.js");
        assert!(
            file.url.as_str().contains("/string/%23/contains.js"),
            "{}",
            file.url
        );
        assert!(file.url.fragment().is_none());

        let cjs = fix
            .graph
            .resolve_cjs_specifier(&parent("sub/reusable.js"), ".//../string/#/contains")
            .unwrap();
        assert_eq!(file_of(cjs).rel_path, "string/#/contains.js");

        let esm = fix
            .graph
            .resolve_from_npm_referrer_with_cjs(
                &parent("sub/reusable.js"),
                ".//../string/#/contains.js",
                true,
            )
            .unwrap();
        let NpmResolveOutcome::NpmModule(esm_file) = esm else {
            panic!("expected npm module");
        };
        assert_eq!(esm_file.rel_path, "string/#/contains.js");
        assert!(
            esm_file.url.as_str().contains("/string/%23/contains.js"),
            "{}",
            esm_file.url
        );
        assert!(esm_file.url.fragment().is_none());

        for spec in ["./string/foo#bar", "./%23/contains", "./string/%2e%2e/x"] {
            assert!(
                fix.graph
                    .resolve_cjs_specifier(&parent("string/index.js"), spec)
                    .is_err(),
                "expected CJS `{spec}` rejected"
            );
        }
        for spec in [
            ".//../string/foo#bar",
            ".//../../../etc/passwd",
            "./string/%2e%2e/secret.js",
        ] {
            assert!(
                fix.graph
                    .resolve_from_npm_referrer(&parent("sub/reusable.js"), spec)
                    .is_err(),
                "expected ESM `{spec}` rejected"
            );
        }

        // ESM relative specifiers carrying `%` are rejected pre-join in
        // both ESM entry points (`%2e%2e` traversal and `%23` smuggled
        // `#` alike) — the same guard as `resolve_cjs_relative`, applied
        // BEFORE `referrer.join(...)`/hash re-encoding.
        for spec in ["./%2e%2e/index.js", "./string/%23/contains.js"] {
            for allow_cjs in [false, true] {
                let err = fix
                    .graph
                    .resolve_from_npm_referrer_with_cjs(&parent("string/index.js"), spec, allow_cjs)
                    .unwrap_err();
                assert!(
                    err.to_string().contains("forbidden character"),
                    "ESM allow_cjs={allow_cjs} `{spec}` must fail the pre-join guard, got {err}"
                );
            }
            assert!(
                fix.graph
                    .resolve_from_npm_referrer(&parent("string/index.js"), spec)
                    .is_err(),
                "expected strict ESM `{spec}` rejected"
            );
            assert!(
                fix.graph
                    .resolve_cjs_specifier(&parent("string/index.js"), spec)
                    .is_err(),
                "expected CJS `{spec}` rejected"
            );
        }
    }

    #[test]
    fn confined_require_probes_deps_and_virtual_dirname() {
        let mut fix = GraphFix::new();
        fix.add(
            "ms",
            r#"{"name":"ms","main":"./index"}"#,
            &[("index.js", "module.exports = 1;\n")],
            &[],
        );
        fix.add(
            "parent",
            r#"{"name":"parent","dependencies":{"ms":"1.0.0"}}"#,
            &[
                ("index.js", "module.exports = require('ms');\n"),
                ("lib/x.js", "exports.x = 1;\n"),
                ("lib/data.json", "{\"ok\":true}\n"),
            ],
            &[("ms", "ms@1.0.0~0")],
        );
        let referrer = parent("index.js");
        let ms = file_of(fix.graph.resolve_cjs_specifier(&referrer, "ms").unwrap());
        assert_eq!(ms.rel_path, "index.js");
        assert!(ms.url.as_str().contains("/ms/1.0.0/0/index.js"));
        assert!(ms.allows_esm_syntax_promotion());

        let joined = file_of(
            fix.graph
                .resolve_cjs_specifier(&referrer, "npm://registry.npmjs.org/parent/1.0.0/0/lib/x")
                .unwrap(),
        );
        assert_eq!(joined.rel_path, "lib/x.js");
        let json = file_of(
            fix.graph
                .resolve_cjs_specifier(&referrer, "./lib/data.json")
                .unwrap(),
        );
        assert_eq!(json.load_kind, NpmLoadKind::Json);

        fix.graph
            .instances
            .get_mut("parent@1.0.0~0")
            .unwrap()
            .tree
            .files
            .insert("lib/index.js".to_owned(), {
                let digest = fix.graph.cas.write_verified(b"exports.idx = 1;\n").unwrap();
                TreeFileEntry {
                    sha256: digest.sha256,
                    size: digest.size,
                }
            });
        let nested = parent("adapters/process.env.js");
        // The file itself is not in the tree; directory resolution uses its directory.
        fix.graph
            .instances
            .get_mut("parent@1.0.0~0")
            .unwrap()
            .tree
            .files
            .insert("adapters/process.env.js".to_owned(), {
                let digest = fix.graph.cas.write_verified(b"exports.env = 1;\n").unwrap();
                TreeFileEntry {
                    sha256: digest.sha256,
                    size: digest.size,
                }
            });
        fix.graph
            .instances
            .get_mut("parent@1.0.0~0")
            .unwrap()
            .tree
            .files
            .insert("adapters/index.js".to_owned(), {
                let digest = fix
                    .graph
                    .cas
                    .write_verified(b"exports.diag = 1;\n")
                    .unwrap();
                TreeFileEntry {
                    sha256: digest.sha256,
                    size: digest.size,
                }
            });
        let dot_slash = file_of(fix.graph.resolve_cjs_specifier(&nested, "./").unwrap());
        assert_eq!(dot_slash.rel_path, "adapters/index.js");
        let dot = file_of(fix.graph.resolve_cjs_specifier(&nested, ".").unwrap());
        assert_eq!(dot.rel_path, "index.js");
        let parent_index = file_of(fix.graph.resolve_cjs_specifier(&nested, "..").unwrap());
        assert_eq!(parent_index.rel_path, "index.js");
        assert!(
            fix.graph
                .resolve_cjs_specifier(&referrer, "../../escape")
                .is_err()
        );

        let builtin = fix
            .graph
            .resolve_cjs_specifier_with_builtins(&referrer, "fs", |name| name == "fs")
            .unwrap();
        assert!(matches!(builtin, NpmCjsTarget::NodeBuiltin(id) if id == "node:fs"));
        let prefixed = fix
            .graph
            .resolve_cjs_specifier(&referrer, "NODE:path")
            .unwrap();
        assert!(matches!(prefixed, NpmCjsTarget::NodeBuiltin(id) if id == "node:path"));
    }

    #[test]
    fn cjs_require_prefers_node_builtin_and_esm_import_prefers_declared_package() {
        let mut fix = GraphFix::new();
        fix.add(
            "fs",
            r#"{"name":"fs","main":"index.js"}"#,
            &[("index.js", "module.exports = { fromPackage: true };\n")],
            &[],
        );
        fix.add(
            "parent",
            r#"{"name":"parent","dependencies":{"fs":"1.0.0"}}"#,
            &[("index.js", "module.exports = 1;\n")],
            &[("fs", "fs@1.0.0~0")],
        );
        let referrer = parent("index.js");
        let required = fix
            .graph
            .resolve_cjs_specifier_with_builtins(&referrer, "fs", |name| name == "fs")
            .unwrap();
        assert!(
            matches!(required, NpmCjsTarget::NodeBuiltin(id) if id == "node:fs"),
            "CjsRequire must prefer the Node built-in over a declared package"
        );
        let imported = fix
            .graph
            .resolve_from_npm_referrer_with_cjs(&referrer, "fs", true)
            .unwrap();
        match imported {
            NpmResolveOutcome::NpmModule(file) => {
                assert!(
                    file.url.as_str().contains("/fs/1.0.0/"),
                    "ESM import must prefer the declared package, got {}",
                    file.url
                );
            }
            other => panic!("expected declared package, got {other:?}"),
        }
    }

    #[test]
    fn confined_require_refuses_escape_and_undeclared() {
        let mut fix = GraphFix::new();
        fix.add(
            "parent",
            r#"{"name":"parent","exports":"./index.js"}"#,
            &[
                ("index.js", "module.exports = 1;\n"),
                ("addon.node", "nope"),
            ],
            &[],
        );
        let referrer = parent("index.js");
        let cases = [
            ("", "empty"),
            ("a\0b", "NUL"),
            ("/etc/passwd", "absolute"),
            ("C:\\Windows\\system32", "backslash"),
            ("C:/Windows", "absolute"),
            ("//server/share", "UNC"),
            ("\\\\server\\share", "backslash"),
            ("file:///etc/passwd", "scheme"),
            ("FILE:///etc/passwd", "scheme"),
            ("http://example", "scheme"),
            ("https://example", "scheme"),
            ("gh:owner/repo", "scheme"),
            ("github:owner/repo", "scheme"),
            ("jsr:@scope/pkg", "scheme"),
            ("data:text/plain,hi", "scheme"),
            ("blob:https://example/id", "scheme"),
            ("vael:fs", "scheme"),
            ("vael-host-native:x", "scheme"),
            ("not-declared", "not declared"),
            ("./addon.node", "native"),
            (
                "npm://registry.npmjs.org/other/1.0.0/0/index.js",
                "cross-package",
            ),
            ("../../../../other/1.0.0/0/index.js", "escaped"),
        ];
        for (specifier, needle) in cases {
            let err = fix
                .graph
                .resolve_cjs_specifier(&referrer, specifier)
                .expect_err(specifier);
            let message = err.to_string().to_ascii_lowercase();
            assert!(
                message.contains(&needle.to_ascii_lowercase()),
                "{specifier} => {message}"
            );
        }
    }

    #[test]
    fn esm_with_cjs_does_not_probe_relative_imports() {
        let mut fix = GraphFix::new();
        fix.add(
            "parent",
            r#"{"name":"parent","type":"commonjs"}"#,
            &[
                ("package.json", r#"{"type":"commonjs"}"#),
                ("index.js", "module.exports = 1;\n"),
                ("foo.js", "exports.foo = 1;\n"),
            ],
            &[],
        );
        let referrer = parent("index.js");
        assert!(
            fix.graph
                .resolve_from_npm_referrer_with_cjs(&referrer, "./foo", true)
                .is_err()
        );
        let exact = fix
            .graph
            .resolve_from_npm_referrer_with_cjs(&referrer, "./foo.js", true)
            .unwrap();
        match exact {
            NpmResolveOutcome::NpmModule(file) => {
                assert_eq!(file.rel_path, "foo.js");
                assert!(file.allows_esm_syntax_promotion());
            }
            other => panic!("unexpected {other:?}"),
        }
        let strict = fix
            .graph
            .resolve_from_npm_referrer_with_cjs(&referrer, "./foo.js", false)
            .unwrap_err();
        assert!(
            strict.to_string().contains("CommonJS") || strict.to_string().contains("unsupported"),
            "{strict}"
        );
    }

    #[test]
    fn allow_cjs_false_resolves_attribute_assets_as_non_executable() {
        let mut fix = GraphFix::new();
        fix.add(
            "parent",
            r#"{"name":"parent","type":"module"}"#,
            &[
                ("index.js", "export const n = 1;\n"),
                ("boxes.json", "{\"n\":1}\n"),
                ("note.txt", "hi\n"),
                ("mod.wasm", "\0asm"),
                ("addon.node", "nope"),
            ],
            &[],
        );
        let referrer = parent("index.js");
        for (specifier, rel) in [
            ("./boxes.json", "boxes.json"),
            ("./note.txt", "note.txt"),
            ("./mod.wasm", "mod.wasm"),
        ] {
            for allow_cjs in [false, true] {
                let outcome = fix
                    .graph
                    .resolve_from_npm_referrer_with_cjs(&referrer, specifier, allow_cjs)
                    .unwrap_or_else(|err| panic!("{specifier} allow_cjs={allow_cjs}: {err}"));
                match outcome {
                    NpmResolveOutcome::NpmModule(file) => {
                        assert_eq!(file.rel_path, rel, "{specifier}");
                        assert_eq!(
                            file.load_kind,
                            NpmLoadKind::Asset,
                            "{specifier} allow_cjs={allow_cjs} must not be executable"
                        );
                    }
                    other => panic!("{specifier} => {other:?}"),
                }
            }
        }
        let node = fix
            .graph
            .resolve_from_npm_referrer_with_cjs(&referrer, "./addon.node", false)
            .expect_err("native addon");
        assert!(
            node.to_string().to_ascii_lowercase().contains("native"),
            "{node}"
        );
    }

    #[test]
    fn relative_dot_dot_resolves_to_package_root_and_rejects_escape() {
        let mut fix = GraphFix::new();
        fix.add(
            "protobufjs",
            r#"{"name":"protobufjs","main":"index.js"}"#,
            &[
                ("index.js", "exports.root = true;\n"),
                (
                    "ext/descriptor/index.js",
                    "module.exports = require('../..');\n",
                ),
                ("google/protobuf/descriptor.json", "{}\n"),
            ],
            &[],
        );
        fix.add(
            "exports-pkg",
            r#"{"name":"exports-pkg","exports":{".":{"require":"./dist/entry.cjs","default":"./dist/entry.cjs"}}}"#,
            &[
                ("dist/entry.cjs", "exports.ok = true;\n"),
                ("sub/deep/mod.cjs", "module.exports = require('../..');\n"),
            ],
            &[],
        );

        let proto_nested = build_virtual_url(
            "registry.npmjs.org",
            &PackageName::parse("protobufjs").unwrap(),
            "1.0.0",
            "0",
            "ext/descriptor/index.js",
        )
        .unwrap();
        for spec in ["../..", "../../", "../../."] {
            let target = file_of(
                fix.graph
                    .resolve_cjs_specifier(&proto_nested, spec)
                    .unwrap(),
            );
            assert_eq!(target.rel_path, "index.js", "{spec}");
        }
        let json_rel = file_of(
            fix.graph
                .resolve_cjs_specifier(&proto_nested, "../../google/protobuf/descriptor.json")
                .unwrap(),
        );
        assert_eq!(json_rel.rel_path, "google/protobuf/descriptor.json");

        for escape in ["../../..", "../../../etc/passwd", "../%2e%2e/etc/passwd"] {
            assert!(
                fix.graph
                    .resolve_cjs_specifier(&proto_nested, escape)
                    .is_err(),
                "expected `{escape}` to fail closed"
            );
        }

        let exports_nested = build_virtual_url(
            "registry.npmjs.org",
            &PackageName::parse("exports-pkg").unwrap(),
            "1.0.0",
            "0",
            "sub/deep/mod.cjs",
        )
        .unwrap();
        let entry = file_of(
            fix.graph
                .resolve_cjs_specifier(&exports_nested, "../..")
                .unwrap(),
        );
        assert_eq!(entry.rel_path, "dist/entry.cjs");
        assert!(
            fix.graph
                .resolve_cjs_specifier(&exports_nested, "../../../etc/passwd")
                .is_err()
        );
    }

    // Unit-test Case 3: exercises internal `resolve_cjs_specifier` directly on synthetic
    // `GraphFix` fixtures to verify `Blocked` vs `Miss` preservation on conditional `"."` roots.
    #[test]
    fn blocked_conditional_root_exports_never_fall_back_on_relative_dot_dot() {
        let mut fix = GraphFix::new();
        fix.add(
            "blocked-require",
            r#"{"name":"blocked-require","main":"index.js","exports":{".":{"require":null,"import":"./esm.mjs"}}}"#,
            &[
                ("index.js", "exports.legacy = true;\n"),
                ("esm.mjs", "export const esm = true;\n"),
                ("sub/deep/mod.cjs", "module.exports = require('../..');\n"),
            ],
            &[],
        );
        fix.add(
            "blocked-nested-require",
            r#"{"name":"blocked-nested-require","main":"index.js","exports":{".":{"node":{"require":null,"default":"./index.js"}}}}"#,
            &[
                ("index.js", "exports.legacy = true;\n"),
                ("sub/deep/mod.cjs", "module.exports = require('../..');\n"),
            ],
            &[],
        );
        fix.add(
            "blocked-shorthand",
            r#"{"name":"blocked-shorthand","main":"index.js","exports":{"require":null,"import":"./esm.mjs"}}"#,
            &[
                ("index.js", "exports.legacy = true;\n"),
                ("esm.mjs", "export const esm = true;\n"),
                ("sub/deep/mod.cjs", "module.exports = require('../..');\n"),
            ],
            &[],
        );
        fix.add(
            "miss-import-only",
            r#"{"name":"miss-import-only","main":"index.js","exports":{".":{"import":"./esm.mjs"}}}"#,
            &[
                ("index.js", "exports.legacy = true;\n"),
                ("esm.mjs", "export const esm = true;\n"),
                ("sub/deep/mod.cjs", "module.exports = require('../..');\n"),
            ],
            &[],
        );
        fix.add(
            "miss-absent-dot",
            r#"{"name":"miss-absent-dot","main":"index.js","exports":{"./sub":"./sub.js"}}"#,
            &[
                ("index.js", "exports.legacy = true;\n"),
                ("sub.js", "exports.sub = true;\n"),
                ("sub/deep/mod.cjs", "module.exports = require('../..');\n"),
            ],
            &[],
        );

        for blocked_pkg in [
            "blocked-require",
            "blocked-nested-require",
            "blocked-shorthand",
        ] {
            let referrer = build_virtual_url(
                "registry.npmjs.org",
                &PackageName::parse(blocked_pkg).unwrap(),
                "1.0.0",
                "0",
                "sub/deep/mod.cjs",
            )
            .unwrap();
            for spec in ["../..", "../../", "../../."] {
                let err = fix
                    .graph
                    .resolve_cjs_specifier(&referrer, spec)
                    .expect_err("explicit `require: null` must stay blocked");
                assert!(
                    matches!(
                        err,
                        ResolverError::Exports(ExportsError::PackagePathNotExported { .. })
                    ),
                    "{blocked_pkg} {spec} unexpected error: {err:?}"
                );
            }
        }

        for miss_pkg in ["miss-import-only", "miss-absent-dot"] {
            let referrer = build_virtual_url(
                "registry.npmjs.org",
                &PackageName::parse(miss_pkg).unwrap(),
                "1.0.0",
                "0",
                "sub/deep/mod.cjs",
            )
            .unwrap();
            let target = file_of(fix.graph.resolve_cjs_specifier(&referrer, "../..").unwrap());
            assert_eq!(target.rel_path, "index.js", "{miss_pkg}");
        }
    }

    // Unit-test Case 1 & 3: exercises private `ResolutionState` memo lookup charging and
    // `ConstraintSelectionCache` for `PackumentProvenance::Unknown`.
    #[test]
    fn memo_lookup_charges_before_cloning_and_unknown_provenance_caches_single_selection() {
        use std::cell::Cell;

        struct MultiVerLegacyRegistry {
            calls: Cell<usize>,
        }
        impl NpmRegistry for MultiVerLegacyRegistry {
            fn registry_origin(&self) -> &str {
                "https://registry.npmjs.org"
            }
            fn fetch_packument(
                &self,
                package_name: &PackageName,
            ) -> Result<Packument, ResolverError> {
                Err(ResolverError::Registry {
                    package: package_name.to_string(),
                    reason: "must not fetch full endpoint".to_owned(),
                })
            }
            fn fetch_packument_for_constraint(
                &self,
                package_name: &PackageName,
                _constraint: &VersionConstraint,
            ) -> Result<Packument, ResolverError> {
                self.calls.set(self.calls.get() + 1);
                let mut versions = BTreeMap::new();
                for v in ["1.0.0", "1.2.0", "2.0.0", "2.5.0"] {
                    versions.insert(
                        v.to_owned(),
                        PackumentVersion {
                            version: v.to_owned(),
                            dist: PackumentDist {
                                tarball: format!(
                                    "https://registry.npmjs.org/{package_name}/-/{package_name}-{v}.tgz"
                                ),
                                integrity: Some("sha512-dummy".to_owned()),
                                shasum: None,
                            },
                            dependencies: BTreeMap::new(),
                            optional_dependencies: BTreeMap::new(),
                            peer_dependencies: BTreeMap::new(),
                            peer_dependencies_meta: BTreeMap::new(),
                            os: None,
                            cpu: None,
                            libc: None,
                        },
                    );
                }
                Ok(Packument {
                    name: package_name.to_string(),
                    dist_tags: BTreeMap::new(),
                    versions,
                })
            }
            fn fetch_tarball(
                &self,
                _url: &str,
                _integrity: &str,
            ) -> Result<Vec<u8>, ResolverError> {
                unreachable!()
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let reg = MultiVerLegacyRegistry {
            calls: Cell::new(0),
        };
        let resolver = NpmGraphResolver::new(&reg, CasStore::new(tmp.path()));
        let mut state = ResolutionState {
            resolver: &resolver,
            packuments: BTreeMap::new(),
            single_packuments: BTreeMap::new(),
            oversized_full_packuments: BTreeSet::new(),
            artifacts: BTreeMap::new(),
            nodes: Vec::new(),
            active_stack: Vec::new(),
            completed_by_art: BTreeMap::new(),
            resolution_steps: 0,
            max_resolution_steps: 5,
        };

        // 1. Memo bucket with 4 candidates (each with 20 external peers) stops inside
        //    the first candidate at step 5 without touching later candidates or cloning.
        let pkg_name = PackageName::parse("shared").unwrap();
        let art_key = "shared@1.0.0";
        let big_peers: Vec<(PackageName, Option<usize>)> = (0..20)
            .map(|i| (PackageName::parse(&format!("peer-{i}")).unwrap(), Some(i)))
            .collect();
        state.completed_by_art.insert(
            art_key.to_owned(),
            (0..4)
                .map(|node_id| MemoEntry {
                    name: pkg_name.clone(),
                    node_id,
                    external_peers: big_peers.clone(),
                })
                .collect(),
        );
        let mut matching_scope = BTreeMap::new();
        for (p, id) in &big_peers {
            matching_scope.insert(p.clone(), id.unwrap());
        }
        let err = match state.resolve_artifact_node_inner(&pkg_name, art_key, &matching_scope) {
            Ok(_) => panic!("memo lookup must trip 5-step budget before inspecting all peers"),
            Err(err) => err,
        };
        assert!(matches!(
            err,
            NodeResolveErr::Fatal(ResolverError::WorkBudgetExceeded { limit: 5 })
        ));
        assert_eq!(state.resolution_steps, 6);

        // With sufficient budget, matching candidate succeeds cleanly.
        state.resolution_steps = 0;
        state.max_resolution_steps = 100;
        let outcome = match state.resolve_artifact_node_inner(&pkg_name, art_key, &matching_scope) {
            Ok(outcome) => outcome,
            Err(_) => panic!("memo lookup should succeed within 100-step budget"),
        };
        assert_eq!(outcome.node_id, 0);
        // 1 (entry fn) + 1 (candidate 0) + 20 (external peers) = 22 steps.
        assert_eq!(state.resolution_steps, 22);

        // 2. PackumentProvenance::Unknown caches only the matched single version or NoMatch,
        //    never promotes to `packuments`, and resolves distinct constraints accurately.
        let pkg = PackageName::parse("legacy-multi").unwrap();
        let c1 = VersionConstraint::parse("^1.0.0").unwrap();
        let c2 = VersionConstraint::parse("^2.0.0").unwrap();
        let c_miss = VersionConstraint::parse("^9.0.0").unwrap();

        let (m1, _) = state.select_version(&pkg, &c1).unwrap();
        assert_eq!(m1.version, "1.2.0");
        assert!(
            state.packuments.is_empty(),
            "Unknown must never promote to Full"
        );
        assert_eq!(reg.calls.get(), 1);

        // Repeated ^1.0.0 hits constraint-scoped cache without another registry call.
        let (m1_again, _) = state.select_version(&pkg, &c1).unwrap();
        assert_eq!(m1_again.version, "1.2.0");
        assert_eq!(reg.calls.get(), 1);

        // Distinct ^2.0.0 still queries registry because Unknown is not in `packuments`.
        let (m2, _) = state.select_version(&pkg, &c2).unwrap();
        assert_eq!(m2.version, "2.5.0");
        assert!(state.packuments.is_empty());
        assert_eq!(reg.calls.get(), 2);

        // Missing constraint caches NoMatch without storing multi-version Packument.
        let miss_err = state.select_version(&pkg, &c_miss).unwrap_err();
        assert!(matches!(miss_err, ResolverError::NoMatchingVersion { .. }));
        assert_eq!(reg.calls.get(), 3);
        let miss_again = state.select_version(&pkg, &c_miss).unwrap_err();
        assert!(matches!(
            miss_again,
            ResolverError::NoMatchingVersion { .. }
        ));
        assert_eq!(reg.calls.get(), 3);
        assert!(matches!(
            state.single_packuments.get(&(pkg.clone(), "^1.0.0".to_owned())),
            Some(ConstraintSelectionCache::Matched(m, _)) if m.version == "1.2.0"
        ));
        assert!(matches!(
            state.single_packuments.get(&(pkg, "^9.0.0".to_owned())),
            Some(ConstraintSelectionCache::NoMatch)
        ));
    }
}
