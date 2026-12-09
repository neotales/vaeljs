//! Deterministic `vael.lock` v1 and v2 lockfile parsing, atomic persistence,
//! and integrity verification.
//!
//! npm pins stay at the top level (`specifiers`, `packages`) so a v1 document
//! is a v2 document with the sibling sections absent. Version 2 may add `jsr`
//! and `github`. A v1 reader rejects those keys; this reader accepts versions
//! 1 and 2 and rejects every other version and every unknown field.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use serde::de::{self, Deserializer, MapAccess, Visitor};
use serde::{Deserialize, Serialize};

use crate::cas::{CasError, read_bounded_regular_file, validate_sha256_hex};
use crate::resolver::ResolvedNpmGraph;
use crate::semver::NpmVersion;
use crate::tarball::parse_sha512_sri;

/// Canonical lockfile filename.
pub const LOCKFILE_NAME: &str = "vael.lock";

/// `vael.lock` schema version 1. npm fields only; `jsr` and `github` are unknown.
pub const LOCKFILE_VERSION_V1: u32 = 1;

/// `vael.lock` schema version 2. npm fields plus optional `jsr` and `github`.
pub const LOCKFILE_VERSION_V2: u32 = 2;

/// Default schema version for a newly constructed, not-yet-rewritten lockfile.
///
/// `add` and `install` set [`LOCKFILE_VERSION_V2`] before they write. A runtime
/// persist of an untouched v1 file keeps this value.
pub const LOCKFILE_VERSION: u32 = LOCKFILE_VERSION_V1;

/// Maximum byte size accepted when reading or parsing `vael.lock` (16 MiB).
pub const MAX_LOCKFILE_BYTES: usize = 16 * 1024 * 1024;

static LOCK_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Failure returned when reading, parsing, writing, or verifying `vael.lock`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum LockfileError {
    /// Lockfile exceeded [`MAX_LOCKFILE_BYTES`].
    #[error("vael.lock exceeds {MAX_LOCKFILE_BYTES}-byte limit ({size} bytes)")]
    TooLarge { size: usize },

    /// JSON syntax, type, duplicate-key, or required-field validation failed.
    #[error("invalid vael.lock: {reason}")]
    InvalidJson { reason: String },

    /// Lockfile `"version"` was not 1 or 2.
    #[error("unsupported vael.lock version {version} (expected 1 or 2)")]
    UnsupportedVersion { version: u32 },

    /// Referenced package key was absent from `packages`.
    #[error("package `{pkg_key}` not found in vael.lock")]
    PackageNotFound { pkg_key: String },

    /// Stored or supplied integrity digest had an unsupported or malformed format.
    #[error("invalid integrity digest for `{pkg_key}` in vael.lock: {reason}")]
    InvalidIntegrity { pkg_key: String, reason: String },

    /// Actual digest did not match the digest pinned in `vael.lock`.
    #[error("integrity mismatch for `{pkg_key}`: expected {expected}, got {actual}")]
    IntegrityMismatch {
        pkg_key: String,
        expected: String,
        actual: String,
    },

    /// Underlying filesystem operation failed.
    #[error("vael.lock {operation} failed: {reason}")]
    Io {
        operation: &'static str,
        reason: String,
    },
}

/// One pinned package entry inside [`Lockfile::packages`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LockedPackage {
    /// Exact resolved SemVer version string.
    pub version: String,
    /// Verified integrity digest (`sha512-...` SRI or SHA-256 hex/SRI).
    pub integrity: String,
    /// Optional SHA-256 hex digest of the canonical `.tree` manifest in CAS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree_sha256: Option<String>,
    /// Tarball download URL recorded from the registry packument.
    #[serde(default)]
    pub tarball_url: String,
    /// Resolved dependency map (`dep_name -> target_pkg_key`).
    #[serde(default)]
    pub dependencies: BTreeMap<String, String>,
}

impl<'de> Deserialize<'de> for LockedPackage {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct PkgVisitor;

        impl<'de> Visitor<'de> for PkgVisitor {
            type Value = LockedPackage;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a locked package object in vael.lock")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut seen = BTreeSet::new();
                let mut version: Option<String> = None;
                let mut integrity: Option<String> = None;
                let mut tree_sha256: Option<Option<String>> = None;
                let mut tarball_url: Option<String> = None;
                let mut dependencies: Option<BTreeMap<String, String>> = None;

                while let Some(key) = map.next_key::<String>()? {
                    if !seen.insert(key.clone()) {
                        return Err(de::Error::custom(format!(
                            "duplicate key `{key}` in locked package"
                        )));
                    }
                    match key.as_str() {
                        "version" => version = Some(map.next_value()?),
                        "integrity" => integrity = Some(map.next_value()?),
                        "treeSha256" => tree_sha256 = Some(map.next_value()?),
                        "tarballUrl" => tarball_url = Some(map.next_value()?),
                        "dependencies" => {
                            dependencies = Some(map.next_value::<NoDupStringMap>()?.0);
                        }
                        other => {
                            return Err(de::Error::custom(format!(
                                "unknown field `{other}` in locked package"
                            )));
                        }
                    }
                }

                Ok(LockedPackage {
                    version: version.ok_or_else(|| de::Error::missing_field("version"))?,
                    integrity: integrity.ok_or_else(|| de::Error::missing_field("integrity"))?,
                    tree_sha256: tree_sha256.flatten(),
                    tarball_url: tarball_url.unwrap_or_default(),
                    dependencies: dependencies.unwrap_or_default(),
                })
            }
        }

        deserializer.deserialize_map(PkgVisitor)
    }
}

/// One file pinned by size and SHA-256 inside a JSR or GitHub package.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LockedFile {
    /// Uncompressed byte length.
    pub size: u64,
    /// Lowercase SHA-256 hex digest of the file bytes.
    pub sha256: String,
}

impl<'de> Deserialize<'de> for LockedFile {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct FileVisitor;

        impl<'de> Visitor<'de> for FileVisitor {
            type Value = LockedFile;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a locked file object with size and sha256")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut seen = BTreeSet::new();
                let mut size = None;
                let mut sha256 = None;
                while let Some(key) = map.next_key::<String>()? {
                    if !seen.insert(key.clone()) {
                        return Err(de::Error::custom(format!("duplicate key `{key}`")));
                    }
                    match key.as_str() {
                        "size" => size = Some(map.next_value()?),
                        "sha256" => sha256 = Some(map.next_value()?),
                        other => {
                            return Err(de::Error::custom(format!(
                                "unknown field `{other}` in locked file"
                            )));
                        }
                    }
                }
                Ok(LockedFile {
                    size: size.ok_or_else(|| de::Error::missing_field("size"))?,
                    sha256: sha256.ok_or_else(|| de::Error::missing_field("sha256"))?,
                })
            }
        }

        deserializer.deserialize_map(FileVisitor)
    }
}

/// Transitive JSR and npm edges of one locked JSR or GitHub package.
///
/// npm targets are keys in the top-level `packages` map, not nested copies.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct LockedEcosystemDependencies {
    /// JSR package name -> JSR package key.
    #[serde(default)]
    pub jsr: BTreeMap<String, String>,
    /// npm package name -> npm package key.
    #[serde(default)]
    pub npm: BTreeMap<String, String>,
}

impl<'de> Deserialize<'de> for LockedEcosystemDependencies {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct DepVisitor;

        impl<'de> Visitor<'de> for DepVisitor {
            type Value = LockedEcosystemDependencies;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a dependencies object with jsr and npm maps")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut seen = BTreeSet::new();
                let mut jsr = None;
                let mut npm = None;
                while let Some(key) = map.next_key::<String>()? {
                    if !seen.insert(key.clone()) {
                        return Err(de::Error::custom(format!("duplicate key `{key}`")));
                    }
                    match key.as_str() {
                        "jsr" => jsr = Some(map.next_value::<NoDupStringMap>()?.0),
                        "npm" => npm = Some(map.next_value::<NoDupStringMap>()?.0),
                        other => {
                            return Err(de::Error::custom(format!(
                                "unknown field `{other}` in dependencies"
                            )));
                        }
                    }
                }
                Ok(LockedEcosystemDependencies {
                    jsr: jsr.unwrap_or_default(),
                    npm: npm.unwrap_or_default(),
                })
            }
        }

        deserializer.deserialize_map(DepVisitor)
    }
}

/// One pinned JSR package. Integrity is per-file SHA-256, not tarball SRI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LockedJsrPackage {
    /// Exact resolved version.
    pub version: String,
    /// SHA-256 hex of the package `meta.json` bytes.
    pub meta_sha256: String,
    /// SHA-256 hex of the `<version>_meta.json` bytes.
    pub version_meta_sha256: String,
    /// Export map (`"."` -> `"./mod.ts"`).
    #[serde(default)]
    pub exports: BTreeMap<String, String>,
    /// Reachable files, keyed by manifest path.
    #[serde(default)]
    pub files: BTreeMap<String, LockedFile>,
    /// Transitive package keys.
    #[serde(default)]
    pub dependencies: LockedEcosystemDependencies,
}

impl<'de> Deserialize<'de> for LockedJsrPackage {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct PkgVisitor;

        impl<'de> Visitor<'de> for PkgVisitor {
            type Value = LockedJsrPackage;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a locked JSR package object")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut seen = BTreeSet::new();
                let mut version = None;
                let mut meta_sha256 = None;
                let mut version_meta_sha256 = None;
                let mut exports = None;
                let mut files = None;
                let mut dependencies = None;
                while let Some(key) = map.next_key::<String>()? {
                    if !seen.insert(key.clone()) {
                        return Err(de::Error::custom(format!(
                            "duplicate key `{key}` in locked JSR package"
                        )));
                    }
                    match key.as_str() {
                        "version" => version = Some(map.next_value()?),
                        "metaSha256" => meta_sha256 = Some(map.next_value()?),
                        "versionMetaSha256" => version_meta_sha256 = Some(map.next_value()?),
                        "exports" => exports = Some(map.next_value::<NoDupStringMap>()?.0),
                        "files" => files = Some(map.next_value::<NoDupFilesMap>()?.0),
                        "dependencies" => dependencies = Some(map.next_value()?),
                        other => {
                            return Err(de::Error::custom(format!(
                                "unknown field `{other}` in locked JSR package"
                            )));
                        }
                    }
                }
                Ok(LockedJsrPackage {
                    version: version.ok_or_else(|| de::Error::missing_field("version"))?,
                    meta_sha256: meta_sha256
                        .ok_or_else(|| de::Error::missing_field("metaSha256"))?,
                    version_meta_sha256: version_meta_sha256
                        .ok_or_else(|| de::Error::missing_field("versionMetaSha256"))?,
                    exports: exports.unwrap_or_default(),
                    files: files.unwrap_or_default(),
                    dependencies: dependencies.unwrap_or_default(),
                })
            }
        }

        deserializer.deserialize_map(PkgVisitor)
    }
}

/// Optional `jsr` sibling of a version-2 lockfile.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct LockedJsrSection {
    /// Requested specifier -> JSR package key.
    #[serde(default)]
    pub specifiers: BTreeMap<String, String>,
    /// JSR package key -> pinned package.
    #[serde(default)]
    pub packages: BTreeMap<String, LockedJsrPackage>,
}

impl LockedJsrSection {
    /// Returns true when both maps are empty and the section should be omitted.
    pub fn is_empty(&self) -> bool {
        self.specifiers.is_empty() && self.packages.is_empty()
    }
}

impl<'de> Deserialize<'de> for LockedJsrSection {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct SectionVisitor;

        impl<'de> Visitor<'de> for SectionVisitor {
            type Value = LockedJsrSection;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a jsr lockfile section")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut seen = BTreeSet::new();
                let mut specifiers = None;
                let mut packages = None;
                while let Some(key) = map.next_key::<String>()? {
                    if !seen.insert(key.clone()) {
                        return Err(de::Error::custom(format!(
                            "duplicate key `{key}` in jsr section"
                        )));
                    }
                    match key.as_str() {
                        "specifiers" => specifiers = Some(map.next_value::<NoDupStringMap>()?.0),
                        "packages" => packages = Some(map.next_value::<NoDupJsrPackagesMap>()?.0),
                        other => {
                            return Err(de::Error::custom(format!(
                                "unknown field `{other}` in jsr section"
                            )));
                        }
                    }
                }
                Ok(LockedJsrSection {
                    specifiers: specifiers.unwrap_or_default(),
                    packages: packages.unwrap_or_default(),
                })
            }
        }

        deserializer.deserialize_map(SectionVisitor)
    }
}

/// One pinned GitHub package. The pin is a 40-character commit SHA.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LockedGithubPackage {
    /// 40-character lowercase commit SHA. Must match the package key.
    pub commit: String,
    /// Ref the user typed. Omitted when the request had no `@ref`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_ref: Option<String>,
    /// SHA-256 hex of the compressed archive bytes.
    pub archive_sha256: String,
    /// Export map.
    #[serde(default)]
    pub exports: BTreeMap<String, String>,
    /// Pinned files, keyed by relative path.
    #[serde(default)]
    pub files: BTreeMap<String, LockedFile>,
    /// Transitive package keys.
    #[serde(default)]
    pub dependencies: LockedEcosystemDependencies,
}

impl<'de> Deserialize<'de> for LockedGithubPackage {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct PkgVisitor;

        impl<'de> Visitor<'de> for PkgVisitor {
            type Value = LockedGithubPackage;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a locked GitHub package object")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut seen = BTreeSet::new();
                let mut commit = None;
                let mut requested_ref = None;
                let mut archive_sha256 = None;
                let mut exports = None;
                let mut files = None;
                let mut dependencies = None;
                while let Some(key) = map.next_key::<String>()? {
                    if !seen.insert(key.clone()) {
                        return Err(de::Error::custom(format!(
                            "duplicate key `{key}` in locked GitHub package"
                        )));
                    }
                    match key.as_str() {
                        "commit" => commit = Some(map.next_value()?),
                        "requestedRef" => requested_ref = Some(map.next_value()?),
                        "archiveSha256" => archive_sha256 = Some(map.next_value()?),
                        "exports" => exports = Some(map.next_value::<NoDupStringMap>()?.0),
                        "files" => files = Some(map.next_value::<NoDupFilesMap>()?.0),
                        "dependencies" => dependencies = Some(map.next_value()?),
                        other => {
                            return Err(de::Error::custom(format!(
                                "unknown field `{other}` in locked GitHub package"
                            )));
                        }
                    }
                }
                Ok(LockedGithubPackage {
                    commit: commit.ok_or_else(|| de::Error::missing_field("commit"))?,
                    requested_ref,
                    archive_sha256: archive_sha256
                        .ok_or_else(|| de::Error::missing_field("archiveSha256"))?,
                    exports: exports.unwrap_or_default(),
                    files: files.unwrap_or_default(),
                    dependencies: dependencies.unwrap_or_default(),
                })
            }
        }

        deserializer.deserialize_map(PkgVisitor)
    }
}

/// Optional `github` sibling of a version-2 lockfile.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct LockedGithubSection {
    /// Requested `owner/repo[@ref]` -> `owner/repo@<40 sha>` package key.
    #[serde(default)]
    pub specifiers: BTreeMap<String, String>,
    /// GitHub package key -> pinned package.
    #[serde(default)]
    pub packages: BTreeMap<String, LockedGithubPackage>,
}

impl LockedGithubSection {
    /// Returns true when both maps are empty and the section should be omitted.
    pub fn is_empty(&self) -> bool {
        self.specifiers.is_empty() && self.packages.is_empty()
    }
}

impl<'de> Deserialize<'de> for LockedGithubSection {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct SectionVisitor;

        impl<'de> Visitor<'de> for SectionVisitor {
            type Value = LockedGithubSection;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a github lockfile section")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut seen = BTreeSet::new();
                let mut specifiers = None;
                let mut packages = None;
                while let Some(key) = map.next_key::<String>()? {
                    if !seen.insert(key.clone()) {
                        return Err(de::Error::custom(format!(
                            "duplicate key `{key}` in github section"
                        )));
                    }
                    match key.as_str() {
                        "specifiers" => specifiers = Some(map.next_value::<NoDupStringMap>()?.0),
                        "packages" => {
                            packages = Some(map.next_value::<NoDupGithubPackagesMap>()?.0);
                        }
                        other => {
                            return Err(de::Error::custom(format!(
                                "unknown field `{other}` in github section"
                            )));
                        }
                    }
                }
                Ok(LockedGithubSection {
                    specifiers: specifiers.unwrap_or_default(),
                    packages: packages.unwrap_or_default(),
                })
            }
        }

        deserializer.deserialize_map(SectionVisitor)
    }
}

fn section_is_empty_jsr(section: &LockedJsrSection) -> bool {
    section.is_empty()
}

fn section_is_empty_github(section: &LockedGithubSection) -> bool {
    section.is_empty()
}

/// Deterministic `vael.lock` v1 or v2 lockfile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Lockfile {
    /// Schema version. `1` or `2`. Writers emit the value stored here.
    pub version: u32,
    /// Map of `"<name>@<constraint>"` -> `"<name>@<version>"` package key.
    pub specifiers: BTreeMap<String, String>,
    /// Map of package key (`"<name>@<version>"`) -> pinned npm package metadata.
    pub packages: BTreeMap<String, LockedPackage>,
    /// JSR pins. Omitted on write when empty. Absent on v1.
    #[serde(default, skip_serializing_if = "section_is_empty_jsr")]
    pub jsr: LockedJsrSection,
    /// GitHub package pins. Omitted on write when empty. Absent on v1.
    #[serde(default, skip_serializing_if = "section_is_empty_github")]
    pub github: LockedGithubSection,
}

impl Default for Lockfile {
    fn default() -> Self {
        Self::new()
    }
}

impl Lockfile {
    /// Creates an empty `vael.lock` v1 lockfile.
    pub fn new() -> Self {
        Self {
            version: LOCKFILE_VERSION,
            specifiers: BTreeMap::new(),
            packages: BTreeMap::new(),
            jsr: LockedJsrSection::default(),
            github: LockedGithubSection::default(),
        }
    }

    /// Parses and validates a `vael.lock` v1 or v2 JSON document.
    ///
    /// Rejects payloads over [`MAX_LOCKFILE_BYTES`], duplicate JSON keys,
    /// versions other than 1 or 2, and packages with empty `version` or
    /// `integrity`. Version 1 rejects `jsr`, `github`, and every other unknown
    /// field. Version 2 accepts those two siblings and still rejects unknown
    /// fields inside them.
    pub fn parse(json: &str) -> Result<Self, LockfileError> {
        if json.len() > MAX_LOCKFILE_BYTES {
            return Err(LockfileError::TooLarge { size: json.len() });
        }
        let raw: RawLockfile =
            serde_json::from_str(json).map_err(|err| LockfileError::InvalidJson {
                reason: err.to_string(),
            })?;
        let Some(version) = raw.version else {
            return Err(LockfileError::InvalidJson {
                reason: "missing required `version` field".to_owned(),
            });
        };
        if version != LOCKFILE_VERSION_V1 && version != LOCKFILE_VERSION_V2 {
            return Err(LockfileError::UnsupportedVersion { version });
        }
        if version == LOCKFILE_VERSION_V1 && raw.saw_jsr {
            return Err(LockfileError::InvalidJson {
                reason: "unknown field `jsr` in vael.lock".to_owned(),
            });
        }
        if version == LOCKFILE_VERSION_V1 && raw.saw_github {
            return Err(LockfileError::InvalidJson {
                reason: "unknown field `github` in vael.lock".to_owned(),
            });
        }
        for (spec_key, pkg_key) in &raw.specifiers {
            if spec_key.trim().is_empty() || pkg_key.trim().is_empty() {
                return Err(LockfileError::InvalidJson {
                    reason: "specifiers entries must have non-empty keys and targets".to_owned(),
                });
            }
        }
        for (pkg_key, pkg) in &raw.packages {
            if pkg_key.trim().is_empty() {
                return Err(LockfileError::InvalidJson {
                    reason: "packages keys must be non-empty".to_owned(),
                });
            }
            if pkg.version.trim().is_empty() {
                return Err(LockfileError::InvalidJson {
                    reason: format!("package `{pkg_key}` has an empty version"),
                });
            }
            NpmVersion::parse(&pkg.version).map_err(|err| LockfileError::InvalidJson {
                reason: format!(
                    "package `{pkg_key}` has invalid SemVer version `{}`: {err}",
                    pkg.version
                ),
            })?;
            if pkg.integrity.trim().is_empty() {
                return Err(LockfileError::InvalidJson {
                    reason: format!("package `{pkg_key}` has an empty integrity"),
                });
            }
            if let Some(tree_hash) = &pkg.tree_sha256 {
                validate_sha256_hex(tree_hash).map_err(|err| LockfileError::InvalidIntegrity {
                    pkg_key: pkg_key.clone(),
                    reason: err.to_string(),
                })?;
            }
            for (dep_name, dep_key) in &pkg.dependencies {
                if dep_name.trim().is_empty() || dep_key.trim().is_empty() {
                    return Err(LockfileError::InvalidJson {
                        reason: format!(
                            "package `{pkg_key}` contains an empty dependency key or target"
                        ),
                    });
                }
            }
        }
        let jsr = raw.jsr.unwrap_or_default();
        let github = raw.github.unwrap_or_default();
        if version == LOCKFILE_VERSION_V2 {
            validate_jsr_section(&jsr)?;
            validate_github_section(&github)?;
        }

        Ok(Self {
            version,
            specifiers: raw.specifiers,
            packages: raw.packages,
            jsr,
            github,
        })
    }

    /// Serializes this lockfile as deterministic pretty-printed JSON with a
    /// trailing newline.
    pub fn to_json_pretty(&self) -> Result<String, LockfileError> {
        let mut out = serde_json::to_string_pretty(self).map_err(|err| LockfileError::Io {
            operation: "serialize",
            reason: err.to_string(),
        })?;
        out.push('\n');
        Ok(out)
    }

    /// Reads and parses `vael.lock` from `path`, enforcing [`MAX_LOCKFILE_BYTES`]
    /// and rejecting symlinks (`O_NOFOLLOW` on Unix) and non-regular files.
    pub fn read_from_path(path: &Path) -> Result<Self, LockfileError> {
        let bytes =
            read_bounded_regular_file(path, None, MAX_LOCKFILE_BYTES).map_err(|err| match err {
                CasError::TooLarge { size, .. } => LockfileError::TooLarge {
                    size: size as usize,
                },
                CasError::NotRegularFile => LockfileError::Io {
                    operation: "read",
                    reason: "vael.lock is not a regular file".to_owned(),
                },
                other => LockfileError::Io {
                    operation: "read",
                    reason: other.to_string(),
                },
            })?;
        let text = String::from_utf8(bytes).map_err(|err| LockfileError::InvalidJson {
            reason: format!("vael.lock is not valid UTF-8: {err}"),
        })?;
        Self::parse(&text)
    }

    /// Writes this lockfile atomically to `path` via a same-directory temporary
    /// file, `sync_data`, and rename.
    pub fn write_atomic(&self, path: &Path) -> Result<(), LockfileError> {
        let content = self.to_json_pretty()?;
        let parent = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        fs::create_dir_all(parent).map_err(|err| LockfileError::Io {
            operation: "create parent directory",
            reason: err.to_string(),
        })?;

        let seq = LOCK_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let tmp_path = parent.join(format!(".vael.lock.{pid}.{seq}.tmp"));

        let write_res = (|| -> Result<(), LockfileError> {
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o644);
            }
            let mut file = opts.open(&tmp_path).map_err(|err| LockfileError::Io {
                operation: "create temp file",
                reason: err.to_string(),
            })?;
            file.write_all(content.as_bytes())
                .map_err(|err| LockfileError::Io {
                    operation: "write temp file",
                    reason: err.to_string(),
                })?;
            file.sync_data().map_err(|err| LockfileError::Io {
                operation: "sync temp file",
                reason: err.to_string(),
            })?;
            drop(file);
            fs::rename(&tmp_path, path).map_err(|err| LockfileError::Io {
                operation: "rename temp file",
                reason: err.to_string(),
            })?;
            Ok(())
        })();

        if write_res.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
        write_res
    }

    /// Verifies that `actual_digest` matches the pinned `integrity` for `pkg_key`.
    ///
    /// Supports both SHA-256 digests (`<64-hex>`, `sha256-<64-hex>`, or
    /// `sha256-<base64>`) and `sha512-<base64>` SRI digests, failing closed on
    /// missing packages, weak/malformed digests, or mismatches.
    pub fn verify_integrity(
        &self,
        pkg_key: &str,
        actual_digest: &str,
    ) -> Result<(), LockfileError> {
        let pkg = self
            .packages
            .get(pkg_key)
            .ok_or_else(|| LockfileError::PackageNotFound {
                pkg_key: pkg_key.to_owned(),
            })?;
        verify_digest_match(pkg_key, &pkg.integrity, actual_digest)
    }

    /// Records all roots and package instances from `graph` into this lockfile.
    ///
    /// Returns `true` if any specifier or package entry was added or changed.
    pub fn record_graph(&mut self, graph: &ResolvedNpmGraph) -> bool {
        let mut changed = false;

        // Assign deterministic lockfile keys for every instance in `graph`.
        // Non-peer-contextualized instances (`ctx == "0"`) use `<name>@<version>`,
        // while peer-contextualized instances (`ctx != "0"`) always preserve
        // `<name>@<version>~<ctx>` so incremental calls never collide.
        let mut instance_keys: BTreeMap<&str, String> = BTreeMap::new();
        for (instance_id, pkg) in graph.instances() {
            let key = if pkg.ctx == "0" {
                format!("{}@{}", pkg.name, pkg.version)
            } else {
                instance_id.clone()
            };
            instance_keys.insert(instance_id.as_str(), key);
        }

        for ((name, constraint), opt_instance_id) in graph.roots() {
            let Some(instance_id) = opt_instance_id else {
                continue;
            };
            let Some(pkg_key) = instance_keys.get(instance_id.as_str()) else {
                continue;
            };
            let spec_key = format!("{name}@{constraint}");
            if self.specifiers.get(&spec_key) != Some(pkg_key) {
                self.specifiers.insert(spec_key, pkg_key.clone());
                changed = true;
            }
        }

        for (instance_id, pkg) in graph.instances() {
            let pkg_key = instance_keys[instance_id.as_str()].clone();
            let mut deps = BTreeMap::new();
            for (dep_name, dep_instance_id) in &pkg.dependencies {
                if let Some(target_key) = instance_keys.get(dep_instance_id.as_str()) {
                    deps.insert(dep_name.to_string(), target_key.clone());
                }
            }
            for (dep_name, opt_dep) in &pkg.optional_dependencies {
                if let Some(dep_instance_id) = opt_dep
                    && let Some(target_key) = instance_keys.get(dep_instance_id.as_str())
                {
                    deps.entry(dep_name.to_string())
                        .or_insert_with(|| target_key.clone());
                }
            }
            for (peer_name, opt_peer) in &pkg.peer_dependencies {
                if let Some(peer_instance_id) = opt_peer
                    && let Some(target_key) = instance_keys.get(peer_instance_id.as_str())
                {
                    deps.entry(peer_name.to_string())
                        .or_insert_with(|| target_key.clone());
                }
            }

            let entry = LockedPackage {
                version: pkg.version.clone(),
                integrity: pkg.integrity.clone(),
                tree_sha256: Some(pkg.tree_sha256.clone()),
                tarball_url: pkg.tarball_url.clone(),
                dependencies: deps,
            };
            if self.packages.get(&pkg_key) != Some(&entry) {
                self.packages.insert(pkg_key, entry);
                changed = true;
            }
        }

        changed
    }
}

fn verify_digest_match(
    pkg_key: &str,
    expected_raw: &str,
    actual_raw: &str,
) -> Result<(), LockfileError> {
    let expected = expected_raw.trim();
    let actual = actual_raw.trim();

    if let Some(expected_sha256) = parse_sha256_digest(expected) {
        let Some(actual_sha256) = parse_sha256_digest(actual) else {
            return Err(LockfileError::IntegrityMismatch {
                pkg_key: pkg_key.to_owned(),
                expected: expected.to_owned(),
                actual: actual.to_owned(),
            });
        };
        if expected_sha256 != actual_sha256 {
            return Err(LockfileError::IntegrityMismatch {
                pkg_key: pkg_key.to_owned(),
                expected: expected.to_owned(),
                actual: actual.to_owned(),
            });
        }
        return Ok(());
    }

    if expected
        .split_whitespace()
        .any(|token| token.starts_with("sha512-"))
    {
        let expected_sha512 =
            parse_sha512_sri(expected).map_err(|err| LockfileError::InvalidIntegrity {
                pkg_key: pkg_key.to_owned(),
                reason: err.to_string(),
            })?;
        let Ok(actual_sha512) = parse_sha512_sri(actual) else {
            return Err(LockfileError::IntegrityMismatch {
                pkg_key: pkg_key.to_owned(),
                expected: expected.to_owned(),
                actual: actual.to_owned(),
            });
        };
        if expected_sha512 != actual_sha512 {
            return Err(LockfileError::IntegrityMismatch {
                pkg_key: pkg_key.to_owned(),
                expected: expected.to_owned(),
                actual: actual.to_owned(),
            });
        }
        return Ok(());
    }

    Err(LockfileError::InvalidIntegrity {
        pkg_key: pkg_key.to_owned(),
        reason: format!("unsupported or malformed integrity `{expected}`"),
    })
}

fn parse_sha256_digest(input: &str) -> Option<[u8; 32]> {
    if let Some(rest) = input.strip_prefix("sha256-") {
        if let Some(hex_bytes) = decode_hex_32(rest) {
            return Some(hex_bytes);
        }
        let decoded = BASE64_STANDARD.decode(rest).ok()?;
        let arr: [u8; 32] = decoded.try_into().ok()?;
        return Some(arr);
    }
    decode_hex_32(input)
}

fn decode_hex_32(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 32];
    for (idx, chunk) in hex.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        let s = std::str::from_utf8(chunk).ok()?;
        out[idx] = u8::from_str_radix(s, 16).ok()?;
    }
    Some(out)
}

#[derive(Default)]
struct RawLockfile {
    version: Option<u32>,
    specifiers: BTreeMap<String, String>,
    packages: BTreeMap<String, LockedPackage>,
    jsr: Option<LockedJsrSection>,
    github: Option<LockedGithubSection>,
    saw_jsr: bool,
    saw_github: bool,
}

impl<'de> Deserialize<'de> for RawLockfile {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct LockVisitor;

        impl<'de> Visitor<'de> for LockVisitor {
            type Value = RawLockfile;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a vael.lock JSON object")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut seen = BTreeSet::new();
                let mut out = RawLockfile::default();
                while let Some(key) = map.next_key::<String>()? {
                    if !seen.insert(key.clone()) {
                        return Err(de::Error::custom(format!(
                            "duplicate key `{key}` in vael.lock"
                        )));
                    }
                    match key.as_str() {
                        "version" => out.version = Some(map.next_value()?),
                        "specifiers" => {
                            out.specifiers = map.next_value::<NoDupStringMap>()?.0;
                        }
                        "packages" => {
                            out.packages = map.next_value::<NoDupPackagesMap>()?.0;
                        }
                        "jsr" => {
                            out.saw_jsr = true;
                            out.jsr = Some(map.next_value()?);
                        }
                        "github" => {
                            out.saw_github = true;
                            out.github = Some(map.next_value()?);
                        }
                        other => {
                            return Err(de::Error::custom(format!(
                                "unknown field `{other}` in vael.lock"
                            )));
                        }
                    }
                }
                Ok(out)
            }
        }

        deserializer.deserialize_map(LockVisitor)
    }
}

struct NoDupStringMap(BTreeMap<String, String>);

impl<'de> Deserialize<'de> for NoDupStringMap {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = NoDupStringMap;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a string map")
            }
            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut out = BTreeMap::new();
                while let Some(k) = map.next_key::<String>()? {
                    if out.contains_key(&k) {
                        return Err(de::Error::custom(format!("duplicate key `{k}`")));
                    }
                    let v = map.next_value()?;
                    out.insert(k, v);
                }
                Ok(NoDupStringMap(out))
            }
        }
        deserializer.deserialize_map(V)
    }
}

struct NoDupPackagesMap(BTreeMap<String, LockedPackage>);

impl<'de> Deserialize<'de> for NoDupPackagesMap {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = NoDupPackagesMap;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a packages map")
            }
            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut out = BTreeMap::new();
                while let Some(k) = map.next_key::<String>()? {
                    if out.contains_key(&k) {
                        return Err(de::Error::custom(format!(
                            "duplicate package key `{k}` in vael.lock"
                        )));
                    }
                    let v = map.next_value()?;
                    out.insert(k, v);
                }
                Ok(NoDupPackagesMap(out))
            }
        }
        deserializer.deserialize_map(V)
    }
}

struct NoDupFilesMap(BTreeMap<String, LockedFile>);

impl<'de> Deserialize<'de> for NoDupFilesMap {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = NoDupFilesMap;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a files map")
            }
            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut out = BTreeMap::new();
                while let Some(k) = map.next_key::<String>()? {
                    if out.contains_key(&k) {
                        return Err(de::Error::custom(format!("duplicate key `{k}`")));
                    }
                    out.insert(k, map.next_value()?);
                }
                Ok(NoDupFilesMap(out))
            }
        }
        deserializer.deserialize_map(V)
    }
}

struct NoDupJsrPackagesMap(BTreeMap<String, LockedJsrPackage>);

impl<'de> Deserialize<'de> for NoDupJsrPackagesMap {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = NoDupJsrPackagesMap;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a jsr packages map")
            }
            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut out = BTreeMap::new();
                while let Some(k) = map.next_key::<String>()? {
                    if out.contains_key(&k) {
                        return Err(de::Error::custom(format!(
                            "duplicate package key `{k}` in jsr section"
                        )));
                    }
                    out.insert(k, map.next_value()?);
                }
                Ok(NoDupJsrPackagesMap(out))
            }
        }
        deserializer.deserialize_map(V)
    }
}

struct NoDupGithubPackagesMap(BTreeMap<String, LockedGithubPackage>);

impl<'de> Deserialize<'de> for NoDupGithubPackagesMap {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = NoDupGithubPackagesMap;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a github packages map")
            }
            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut out = BTreeMap::new();
                while let Some(k) = map.next_key::<String>()? {
                    if out.contains_key(&k) {
                        return Err(de::Error::custom(format!(
                            "duplicate package key `{k}` in github section"
                        )));
                    }
                    out.insert(k, map.next_value()?);
                }
                Ok(NoDupGithubPackagesMap(out))
            }
        }
        deserializer.deserialize_map(V)
    }
}

fn validate_jsr_section(section: &LockedJsrSection) -> Result<(), LockfileError> {
    for (spec_key, pkg_key) in &section.specifiers {
        if spec_key.trim().is_empty() || pkg_key.trim().is_empty() {
            return Err(LockfileError::InvalidJson {
                reason: "jsr specifiers entries must have non-empty keys and targets".to_owned(),
            });
        }
    }
    for (pkg_key, pkg) in &section.packages {
        if pkg_key.trim().is_empty() {
            return Err(LockfileError::InvalidJson {
                reason: "jsr package keys must be non-empty".to_owned(),
            });
        }
        if pkg.version.trim().is_empty() {
            return Err(LockfileError::InvalidJson {
                reason: format!("jsr package `{pkg_key}` has an empty version"),
            });
        }
        NpmVersion::parse(&pkg.version).map_err(|err| LockfileError::InvalidJson {
            reason: format!(
                "jsr package `{pkg_key}` has invalid SemVer version `{}`: {err}",
                pkg.version
            ),
        })?;
        require_sha256(&pkg.meta_sha256, "metaSha256", pkg_key)?;
        require_sha256(&pkg.version_meta_sha256, "versionMetaSha256", pkg_key)?;
        validate_file_map(&pkg.files, pkg_key)?;
        validate_ecosystem_deps(&pkg.dependencies, pkg_key)?;
    }
    Ok(())
}

fn validate_github_section(section: &LockedGithubSection) -> Result<(), LockfileError> {
    for (spec_key, pkg_key) in &section.specifiers {
        if spec_key.trim().is_empty() || pkg_key.trim().is_empty() {
            return Err(LockfileError::InvalidJson {
                reason: "github specifiers entries must have non-empty keys and targets".to_owned(),
            });
        }
    }
    for (pkg_key, pkg) in &section.packages {
        if pkg_key.trim().is_empty() {
            return Err(LockfileError::InvalidJson {
                reason: "github package keys must be non-empty".to_owned(),
            });
        }
        if !is_lower_hex(&pkg.commit, 40) {
            return Err(LockfileError::InvalidIntegrity {
                pkg_key: pkg_key.clone(),
                reason: "commit must be 40 lowercase hex characters".to_owned(),
            });
        }
        let key_sha = pkg_key.rsplit_once('@').map(|(_, sha)| sha).unwrap_or("");
        if key_sha != pkg.commit {
            return Err(LockfileError::InvalidIntegrity {
                pkg_key: pkg_key.clone(),
                reason: "commit does not match the package key SHA".to_owned(),
            });
        }
        if pkg
            .requested_ref
            .as_deref()
            .is_some_and(|value| value.is_empty() || value.contains('/'))
        {
            return Err(LockfileError::InvalidJson {
                reason: format!("github package `{pkg_key}` has an invalid requestedRef"),
            });
        }
        require_sha256(&pkg.archive_sha256, "archiveSha256", pkg_key)?;
        validate_file_map(&pkg.files, pkg_key)?;
        validate_ecosystem_deps(&pkg.dependencies, pkg_key)?;
    }
    Ok(())
}

fn require_sha256(digest: &str, field: &str, pkg_key: &str) -> Result<(), LockfileError> {
    validate_sha256_hex(digest).map_err(|err| LockfileError::InvalidIntegrity {
        pkg_key: pkg_key.to_owned(),
        reason: format!("{field} is not 64 lowercase hex: {err}"),
    })
}

fn validate_file_map(
    files: &BTreeMap<String, LockedFile>,
    pkg_key: &str,
) -> Result<(), LockfileError> {
    for (path, file) in files {
        if path.is_empty() {
            return Err(LockfileError::InvalidJson {
                reason: format!("package `{pkg_key}` has an empty file path"),
            });
        }
        require_sha256(&file.sha256, "sha256", pkg_key)?;
    }
    Ok(())
}

fn validate_ecosystem_deps(
    deps: &LockedEcosystemDependencies,
    pkg_key: &str,
) -> Result<(), LockfileError> {
    for (name, target) in deps.jsr.iter().chain(deps.npm.iter()) {
        if name.trim().is_empty() || target.trim().is_empty() {
            return Err(LockfileError::InvalidJson {
                reason: format!("package `{pkg_key}` contains an empty dependency key or target"),
            });
        }
    }
    Ok(())
}

fn is_lower_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_is_deterministic_regardless_of_insertion_order() {
        let mut lock_a = Lockfile::new();
        lock_a
            .specifiers
            .insert("zeta@^2.0.0".to_owned(), "zeta@2.1.0".to_owned());
        lock_a
            .specifiers
            .insert("alpha@^1.0.0".to_owned(), "alpha@1.2.3".to_owned());
        lock_a.packages.insert(
            "zeta@2.1.0".to_owned(),
            LockedPackage {
                version: "2.1.0".to_owned(),
                integrity: format!("sha256-{}", "b".repeat(64)),
                tree_sha256: None,
                tarball_url: "https://registry.npmjs.org/zeta/-/zeta-2.1.0.tgz".to_owned(),
                dependencies: BTreeMap::from([("alpha".to_owned(), "alpha@1.2.3".to_owned())]),
            },
        );
        lock_a.packages.insert(
            "alpha@1.2.3".to_owned(),
            LockedPackage {
                version: "1.2.3".to_owned(),
                integrity: format!("sha256-{}", "a".repeat(64)),
                tree_sha256: Some("c".repeat(64)),
                tarball_url: "https://registry.npmjs.org/alpha/-/alpha-1.2.3.tgz".to_owned(),
                dependencies: BTreeMap::new(),
            },
        );

        let mut lock_b = Lockfile::new();
        lock_b
            .specifiers
            .insert("alpha@^1.0.0".to_owned(), "alpha@1.2.3".to_owned());
        lock_b
            .specifiers
            .insert("zeta@^2.0.0".to_owned(), "zeta@2.1.0".to_owned());
        lock_b.packages.insert(
            "alpha@1.2.3".to_owned(),
            LockedPackage {
                version: "1.2.3".to_owned(),
                integrity: format!("sha256-{}", "a".repeat(64)),
                tree_sha256: Some("c".repeat(64)),
                tarball_url: "https://registry.npmjs.org/alpha/-/alpha-1.2.3.tgz".to_owned(),
                dependencies: BTreeMap::new(),
            },
        );
        lock_b.packages.insert(
            "zeta@2.1.0".to_owned(),
            LockedPackage {
                version: "2.1.0".to_owned(),
                integrity: format!("sha256-{}", "b".repeat(64)),
                tree_sha256: None,
                tarball_url: "https://registry.npmjs.org/zeta/-/zeta-2.1.0.tgz".to_owned(),
                dependencies: BTreeMap::from([("alpha".to_owned(), "alpha@1.2.3".to_owned())]),
            },
        );

        let json_a = lock_a.to_json_pretty().unwrap();
        let json_b = lock_b.to_json_pretty().unwrap();
        assert_eq!(json_a, json_b);

        let parsed = Lockfile::parse(&json_a).unwrap();
        assert_eq!(parsed, lock_a);
        assert_eq!(parsed.to_json_pretty().unwrap(), json_a);

        // Keys must appear sorted (`alpha` before `zeta`).
        let alpha_pos = json_a.find("\"alpha@^1.0.0\"").unwrap();
        let zeta_pos = json_a.find("\"zeta@^2.0.0\"").unwrap();
        assert!(alpha_pos < zeta_pos);
    }

    #[test]
    fn rejects_corrupt_unknown_version_duplicate_keys_and_empty_fields() {
        assert!(matches!(
            Lockfile::parse("{not json"),
            Err(LockfileError::InvalidJson { .. })
        ));
        assert!(matches!(
            Lockfile::parse(r#"{"specifiers":{},"packages":{}}"#),
            Err(LockfileError::InvalidJson { .. })
        ));
        assert!(matches!(
            Lockfile::parse(r#"{"version":0,"specifiers":{},"packages":{}}"#),
            Err(LockfileError::UnsupportedVersion { version: 0 })
        ));
        assert!(
            Lockfile::parse(r#"{"version":2,"specifiers":{},"packages":{}}"#).is_ok(),
            "version 2 with empty siblings is a valid lockfile"
        );
        assert!(matches!(
            Lockfile::parse(r#"{"version":3,"specifiers":{},"packages":{}}"#),
            Err(LockfileError::UnsupportedVersion { version: 3 })
        ));
        assert!(matches!(
            Lockfile::parse(
                r#"{"version":1,"specifiers":{},"packages":{},"jsr":{"specifiers":{},"packages":{}}}"#
            ),
            Err(LockfileError::InvalidJson { .. })
        ));
        assert!(matches!(
            Lockfile::parse(
                r#"{"version":1,"specifiers":{},"packages":{},"github":{"specifiers":{},"packages":{}}}"#
            ),
            Err(LockfileError::InvalidJson { .. })
        ));
        assert!(matches!(
            Lockfile::parse(r#"{"version":1,"unknown":true}"#),
            Err(LockfileError::InvalidJson { .. })
        ));
        assert!(matches!(
            Lockfile::parse(r#"{"version":1,"specifiers":{"a":"a@1","a":"a@2"},"packages":{}}"#),
            Err(LockfileError::InvalidJson { .. })
        ));
        assert!(matches!(
            Lockfile::parse(
                r#"{"version":1,"specifiers":{},"packages":{"a@1":{"version":"","integrity":"sha256-aaaa"}}}"#
            ),
            Err(LockfileError::InvalidJson { .. })
        ));
        assert!(matches!(
            Lockfile::parse(
                r#"{"version":1,"specifiers":{},"packages":{"a@1":{"version":"1.0.0","integrity":""}}}"#
            ),
            Err(LockfileError::InvalidJson { .. })
        ));
        // Duplicate key inside LockedPackage.
        assert!(matches!(
            Lockfile::parse(
                r#"{"version":1,"specifiers":{},"packages":{"a@1":{"version":"1.0.0","version":"2.0.0","integrity":"sha256-aaaa"}}}"#
            ),
            Err(LockfileError::InvalidJson { .. })
        ));
        // Duplicate key inside LockedPackage.dependencies.
        assert!(matches!(
            Lockfile::parse(
                r#"{"version":1,"specifiers":{},"packages":{"a@1":{"version":"1.0.0","integrity":"sha256-aaaa","dependencies":{"b":"b@1","b":"b@2"}}}}"#
            ),
            Err(LockfileError::InvalidJson { .. })
        ));
        // Unknown field inside LockedPackage.
        assert!(matches!(
            Lockfile::parse(
                r#"{"version":1,"specifiers":{},"packages":{"a@1":{"version":"1.0.0","integrity":"sha256-aaaa","extra":1}}}"#
            ),
            Err(LockfileError::InvalidJson { .. })
        ));
        // Invalid SemVer inside LockedPackage.
        assert!(matches!(
            Lockfile::parse(
                r#"{"version":1,"specifiers":{},"packages":{"a@bad":{"version":"not-semver","integrity":"sha256-aaaa"}}}"#
            ),
            Err(LockfileError::InvalidJson { .. })
        ));
    }

    #[test]
    fn atomic_read_and_write_enforce_bounds_and_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(LOCKFILE_NAME);

        let mut lock = Lockfile::new();
        lock.specifiers
            .insert("lodash@^4.17.21".to_owned(), "lodash@4.17.21".to_owned());
        lock.packages.insert(
            "lodash@4.17.21".to_owned(),
            LockedPackage {
                version: "4.17.21".to_owned(),
                integrity: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                    .to_owned(),
                tree_sha256: None,
                tarball_url: "https://registry.npmjs.org/lodash/-/lodash-4.17.21.tgz".to_owned(),
                dependencies: BTreeMap::new(),
            },
        );

        lock.write_atomic(&path).unwrap();
        let loaded = Lockfile::read_from_path(&path).unwrap();
        assert_eq!(loaded, lock);

        // No leftover temp files in directory.
        let entries: Vec<_> = fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["vael.lock"]);

        // Oversized lockfile fails closed before JSON parsing.
        let big_path = tmp.path().join("big.lock");
        let f = fs::File::create(&big_path).unwrap();
        f.set_len((MAX_LOCKFILE_BYTES as u64) + 1).unwrap();
        assert!(matches!(
            Lockfile::read_from_path(&big_path),
            Err(LockfileError::TooLarge { .. })
        ));
    }

    #[test]
    fn verify_integrity_fails_closed_on_mismatch_missing_or_weak_digest() {
        let hex_digest = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let b64_digest = BASE64_STANDARD.encode([
            0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x01, 0x23, 0x45, 0x67, 0x89, 0xab,
            0xcd, 0xef, 0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x01, 0x23, 0x45, 0x67,
            0x89, 0xab, 0xcd, 0xef,
        ]);
        let sha512_sri = format!("sha512-{}", BASE64_STANDARD.encode([0x5a; 64]));

        let mut lock = Lockfile::new();
        lock.packages.insert(
            "hex@1.0.0".to_owned(),
            LockedPackage {
                version: "1.0.0".to_owned(),
                integrity: hex_digest.to_owned(),
                tree_sha256: None,
                tarball_url: String::new(),
                dependencies: BTreeMap::new(),
            },
        );
        lock.packages.insert(
            "sri256@1.0.0".to_owned(),
            LockedPackage {
                version: "1.0.0".to_owned(),
                integrity: format!("sha256-{b64_digest}"),
                tree_sha256: None,
                tarball_url: String::new(),
                dependencies: BTreeMap::new(),
            },
        );
        lock.packages.insert(
            "sri512@1.0.0".to_owned(),
            LockedPackage {
                version: "1.0.0".to_owned(),
                integrity: sha512_sri.clone(),
                tree_sha256: None,
                tarball_url: String::new(),
                dependencies: BTreeMap::new(),
            },
        );
        lock.packages.insert(
            "weak@1.0.0".to_owned(),
            LockedPackage {
                version: "1.0.0".to_owned(),
                integrity: "sha1-deadbeef".to_owned(),
                tree_sha256: None,
                tarball_url: String::new(),
                dependencies: BTreeMap::new(),
            },
        );

        assert!(lock.verify_integrity("hex@1.0.0", hex_digest).is_ok());
        assert!(
            lock.verify_integrity("hex@1.0.0", &format!("sha256-{b64_digest}"))
                .is_ok()
        );
        assert!(lock.verify_integrity("sri256@1.0.0", hex_digest).is_ok());
        assert!(lock.verify_integrity("sri512@1.0.0", &sha512_sri).is_ok());

        // Wrong digest fails closed.
        let wrong_hex = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
        assert!(matches!(
            lock.verify_integrity("hex@1.0.0", wrong_hex),
            Err(LockfileError::IntegrityMismatch { .. })
        ));
        assert!(matches!(
            lock.verify_integrity("sri256@1.0.0", wrong_hex),
            Err(LockfileError::IntegrityMismatch { .. })
        ));
        assert!(matches!(
            lock.verify_integrity(
                "sri512@1.0.0",
                &format!("sha512-{}", BASE64_STANDARD.encode([0x00; 64]))
            ),
            Err(LockfileError::IntegrityMismatch { .. })
        ));

        // Multi-token SRI parity (`sha256-ignored sha512-...`).
        lock.packages.insert(
            "multi@1.0.0".to_owned(),
            LockedPackage {
                version: "1.0.0".to_owned(),
                integrity: format!("sha256-{b64_digest} {sha512_sri}"),
                tree_sha256: None,
                tarball_url: String::new(),
                dependencies: BTreeMap::new(),
            },
        );
        assert!(lock.verify_integrity("multi@1.0.0", &sha512_sri).is_ok());
        assert!(matches!(
            lock.verify_integrity(
                "multi@1.0.0",
                &format!("sha512-{}", BASE64_STANDARD.encode([0x00; 64]))
            ),
            Err(LockfileError::IntegrityMismatch { .. })
        ));

        // Missing package & weak integrity fail closed.
        assert!(matches!(
            lock.verify_integrity("missing@1.0.0", hex_digest),
            Err(LockfileError::PackageNotFound { .. })
        ));
        assert!(matches!(
            lock.verify_integrity("weak@1.0.0", "sha1-deadbeef"),
            Err(LockfileError::InvalidIntegrity { .. })
        ));
    }

    fn sample_sha() -> String {
        "ab".repeat(32)
    }

    fn sample_commit() -> String {
        "0123456789abcdef0123456789abcdef01234567".to_owned()
    }

    fn sample_v2() -> Lockfile {
        let commit = sample_commit();
        let mut lock = Lockfile::new();
        lock.version = LOCKFILE_VERSION_V2;
        lock.specifiers
            .insert("lodash@^4.17.21".to_owned(), "lodash@4.17.21".to_owned());
        lock.packages.insert(
            "lodash@4.17.21".to_owned(),
            LockedPackage {
                version: "4.17.21".to_owned(),
                integrity: format!("sha256-{}", sample_sha()),
                tree_sha256: Some(sample_sha()),
                tarball_url: "https://registry.npmjs.org/lodash/-/lodash-4.17.21.tgz".to_owned(),
                dependencies: BTreeMap::new(),
            },
        );
        lock.jsr.specifiers.insert(
            "@std/assert@^1.0.0".to_owned(),
            "@std/assert@1.0.13".to_owned(),
        );
        lock.jsr.packages.insert(
            "@std/assert@1.0.13".to_owned(),
            LockedJsrPackage {
                version: "1.0.13".to_owned(),
                meta_sha256: sample_sha(),
                version_meta_sha256: "cd".repeat(32),
                exports: BTreeMap::from([(".".to_owned(), "./mod.ts".to_owned())]),
                files: BTreeMap::from([(
                    "/mod.ts".to_owned(),
                    LockedFile {
                        size: 1459,
                        sha256: "ef".repeat(32),
                    },
                )]),
                dependencies: LockedEcosystemDependencies {
                    jsr: BTreeMap::from([(
                        "@std/internal".to_owned(),
                        "@std/internal@1.0.6".to_owned(),
                    )]),
                    npm: BTreeMap::new(),
                },
            },
        );
        lock.github.specifiers.insert(
            "owner/repo@v1.2.3".to_owned(),
            format!("owner/repo@{commit}"),
        );
        lock.github.packages.insert(
            format!("owner/repo@{commit}"),
            LockedGithubPackage {
                commit,
                requested_ref: Some("v1.2.3".to_owned()),
                archive_sha256: sample_sha(),
                exports: BTreeMap::from([(".".to_owned(), "./mod.ts".to_owned())]),
                files: BTreeMap::from([(
                    "mod.ts".to_owned(),
                    LockedFile {
                        size: 100,
                        sha256: "11".repeat(32),
                    },
                )]),
                dependencies: LockedEcosystemDependencies::default(),
            },
        );
        lock
    }

    #[test]
    fn v1_round_trip_stays_v1_and_omits_empty_siblings() {
        let lock = Lockfile::new();
        let json = lock.to_json_pretty().unwrap();
        assert!(json.contains("\"version\": 1"));
        assert!(!json.contains("\"jsr\""));
        assert!(!json.contains("\"github\""));
        let parsed = Lockfile::parse(&json).unwrap();
        assert_eq!(parsed.version, LOCKFILE_VERSION_V1);
        assert!(parsed.jsr.is_empty());
        assert!(parsed.github.is_empty());
        assert_eq!(parsed.to_json_pretty().unwrap(), json);
    }

    #[test]
    fn v2_with_jsr_and_github_round_trips() {
        let lock = sample_v2();
        let json = lock.to_json_pretty().unwrap();
        assert!(json.contains("\"version\": 2"));
        assert!(json.contains("\"jsr\""));
        assert!(json.contains("\"github\""));
        assert!(json.find("\"packages\"").unwrap() < json.find("\"jsr\"").unwrap());
        assert!(json.find("\"jsr\"").unwrap() < json.find("\"github\"").unwrap());
        let parsed = Lockfile::parse(&json).unwrap();
        assert_eq!(parsed, lock);
        assert_eq!(parsed.to_json_pretty().unwrap(), json);
    }

    #[test]
    fn v2_rejects_unknown_field_duplicate_key_and_bad_sha() {
        let commit = sample_commit();
        assert!(matches!(
            Lockfile::parse(r#"{"version":2,"specifiers":{},"packages":{},"extra":1}"#),
            Err(LockfileError::InvalidJson { .. })
        ));
        assert!(matches!(
            Lockfile::parse(
                r#"{"version":2,"jsr":{"specifiers":{},"packages":{},"nope":1},"specifiers":{},"packages":{}}"#
            ),
            Err(LockfileError::InvalidJson { .. })
        ));
        let dup = format!(
            r#"{{"version":2,"specifiers":{{}},"packages":{{}},"github":{{"specifiers":{{}},"packages":{{"owner/repo@{commit}":{{"commit":"{commit}","commit":"{commit}","archiveSha256":"{}"}}}}}}}}"#,
            sample_sha()
        );
        assert!(matches!(
            Lockfile::parse(&dup),
            Err(LockfileError::InvalidJson { .. })
        ));
        let bad_sha = format!(
            r#"{{"version":2,"specifiers":{{}},"packages":{{}},"jsr":{{"specifiers":{{}},"packages":{{"@std/assert@1.0.13":{{"version":"1.0.13","metaSha256":"DEAD","versionMetaSha256":"{}"}}}}}}}}"#,
            sample_sha()
        );
        assert!(matches!(
            Lockfile::parse(&bad_sha),
            Err(LockfileError::InvalidIntegrity { .. })
        ));
        let bad_commit = format!(
            r#"{{"version":2,"specifiers":{{}},"packages":{{}},"github":{{"specifiers":{{}},"packages":{{"owner/repo@{commit}":{{"commit":"{}","archiveSha256":"{}"}}}}}}}}"#,
            "a".repeat(40),
            sample_sha()
        );
        assert!(matches!(
            Lockfile::parse(&bad_commit),
            Err(LockfileError::InvalidIntegrity { .. })
        ));
    }

    #[test]
    fn record_graph_on_v2_preserves_jsr_github_and_version() {
        let mut lock = sample_v2();
        let before_jsr = lock.jsr.clone();
        let before_github = lock.github.clone();
        let tmp = tempfile::tempdir().unwrap();
        let graph = crate::resolver::ResolvedNpmGraph::new(
            "https://registry.npmjs.org",
            crate::cas::CasStore::new(tmp.path()),
        )
        .unwrap();
        assert!(!lock.record_graph(&graph));
        assert_eq!(lock.version, LOCKFILE_VERSION_V2);
        assert_eq!(lock.jsr, before_jsr);
        assert_eq!(lock.github, before_github);
    }
}
