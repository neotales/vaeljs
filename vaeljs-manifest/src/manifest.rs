//! Validated `vael.jsonc` manifest types.
//!
//! The manifest is a project file. It is not an npm `package.json`, a Deno
//! `deno.json` verbatim, or a publishing contract. This module validates the
//! fields listed on [`Manifest`] and rejects every other key.
//!
//! Parsing is pure except for [`Manifest::from_path`], which reads the one path
//! it is given. Bounded upward discovery lives in [`crate::discover_manifest`],
//! workspace expansion in [`crate::Workspace`], and import resolution in
//! [`crate::ImportResolver`]. Nothing here applies `include` or `exclude`,
//! installs an import map into a runtime, or fetches a package.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::path::Path;

use semver::Version;
use serde_json::Value;
use vaeljs_module_policy::module_format;
use vaeljs_module_policy::permissions::{
    Effect, MAX_RULES_PER_LAYER, ManifestPermissionLayer, PermissionDomain, PermissionError,
    PermissionLayer, PermissionRule, Verb,
};

use crate::Error;
use crate::jsonc;
use crate::specifier::NormalizedSpecifier;
use crate::specifier::SpecifierKind;
use crate::specifier::Support;
use crate::specifier::is_windows_drive_path;
use crate::specifier::normalize_prefix_specifier;
use crate::specifier::normalize_specifier;

/// The preferred manifest file name searched for by
/// [`crate::discover_manifest`] and [`crate::Workspace::load`].
///
/// In a directory that also contains [`MANIFEST_JSON_FILE_NAME`], this file
/// wins. A `vael.json` in a nearer directory still wins over a `vael.jsonc`
/// in a parent.
pub const MANIFEST_FILE_NAME: &str = "vael.jsonc";

/// JSON manifest file name accepted beside [`MANIFEST_FILE_NAME`].
///
/// Discovery and workspace member lookup check [`MANIFEST_FILE_NAME`] first,
/// then this name, in each directory. `vjs add` creates [`MANIFEST_FILE_NAME`]
/// when neither file exists. An existing `vael.json` is edited in place and
/// must stay valid JSON (no comments inserted).
pub const MANIFEST_JSON_FILE_NAME: &str = "vael.json";

/// Manifest filenames in lookup order: JSONC, then JSON.
pub const MANIFEST_FILE_NAMES: [&str; 2] = [MANIFEST_FILE_NAME, MANIFEST_JSON_FILE_NAME];

/// Maximum manifest bytes accepted by [`Manifest::parse`].
pub const MAX_MANIFEST_BYTES: usize = jsonc::MAX_JSONC_BYTES;

const MAX_DESCRIPTION_BYTES: usize = 4096;
const MAX_AUTHORS: usize = 64;
const MAX_AUTHOR_BYTES: usize = 256;
const MAX_EXPORT_ENTRIES: usize = 1024;
const MAX_EXPORT_KEY_BYTES: usize = 512;
const MAX_EXPORT_TARGET_BYTES: usize = 1024;
const MAX_PATTERNS: usize = 256;
const MAX_PATTERN_BYTES: usize = 1024;
const MAX_IMPORTS: usize = 1024;
const MAX_IMPORT_KEY_BYTES: usize = 1024;

/// Fields a future version of this project may use, rejected with a reason so a
/// user does not mistake a reserved name for working configuration.
const RESERVED_FIELDS: &[(&str, &str)] = &[
    (
        "node",
        "the Node compatibility transform is planned but not implemented",
    ),
    ("nodeModulesDir", "a node_modules layout is not implemented"),
    (
        "type",
        "CommonJS and package type selection are not implemented; exports are always ECMAScript modules",
    ),
    (
        "main",
        "use `exports`; a `main` fallback is not implemented",
    ),
    (
        "workspace",
        "use `workspaces`; Deno's singular key is not accepted by this foundation",
    ),
    (
        "importMap",
        "use `imports`; import-map application is not implemented",
    ),
    ("compilerOptions", "compiler options are not implemented"),
    ("lint", "lint configuration is not implemented"),
    ("fmt", "format configuration is not implemented"),
    ("lock", "lockfile configuration is not implemented"),
];

/// A validated `vael.jsonc` manifest.
///
/// Only `name` is required. Every other field is omitted or empty when absent.
/// `version` is an exact SemVer version, not a range. `exports` targets must be
/// `./`-relative and end in `.ts`, `.mts`, `.vts`, `.js`, `.mjs`, or `.vjs`; `.tsx`, `.jsx`,
/// `.cts`, `.cjs`, declarations, JSON, and Wasm targets are rejected.
///
/// `include`, `exclude`, and `workspaces` accept relative patterns containing
/// `*`, `**`, `?`, `[`, `]`, `{`, or `}`. `include` and `exclude` are
/// syntax-checked metadata only, while `workspaces` is expanded by
/// [`crate::Workspace::load`] (with `{...}` brace patterns rejected explicitly
/// at expansion time). A pattern may not be absolute, may not contain `..`, and
/// may not start with `!`.
///
/// `imports` is a map from a specifier key to a normalized target. npm, JSR,
/// and Node targets report [`Support::Unsupported`]. Local, HTTPS, and GitHub
/// targets report [`Support::NormalizedOnly`]; [`crate::ImportResolver`]
/// resolves them purely without installing an import map into a runtime, and
/// the V8 runtime loads a GitHub coordinate only as a direct specifier with
/// remote loading enabled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    /// The scoped package name, such as `@scope/name`.
    pub name: PackageName,
    /// An exact SemVer version, when the manifest declares one.
    pub version: Option<Version>,
    /// A human-readable summary.
    pub description: Option<String>,
    /// Author names or contact strings, in declaration order.
    pub authors: Vec<String>,
    /// Public entrypoints, when the manifest declares any.
    pub exports: Option<Exports>,
    /// Files or patterns a package would include. Not interpreted here.
    pub include: Vec<Pattern>,
    /// Files or patterns a package would exclude. Not interpreted here.
    pub exclude: Vec<Pattern>,
    /// Normalized import-map entries resolved by [`crate::ImportResolver`].
    /// Not installed into a runtime.
    pub imports: ImportMap,
    /// Optional runtime compatibility settings.
    pub compat: crate::Compat,
    /// Workspace member directory globs, expanded by [`crate::Workspace::load`].
    pub workspaces: Vec<Pattern>,
    /// Optional non-secret database and migration metadata.
    pub db: Option<DbConfig>,
    /// Task definitions. Empty when `tasks` is omitted. Not executed here.
    pub tasks: crate::TaskMap,
    /// Optional strict runtime permission allow rules/ceiling and deny vetoes.
    ///
    /// Omitted `allow` means no explicit allow block (no ceiling in ceiling
    /// mode and no grants in active-local mode); `"allow": []` is an explicit
    /// empty cap that denies everything. Omitted `deny` means no explicit
    /// vetoes. The empty object is identity. How `allow` is applied is chosen
    /// by `vaeljs_module_policy::permissions::ManifestPermissionMode`:
    /// manifest allows are only an intersection ceiling by default, or grants
    /// for local project runs in active-local mode. Denies always override.
    pub permissions: ManifestPermissions,
}

/// Strict `permissions` block from a manifest.
///
/// Relative filesystem/addon selectors are validated lexically here and keep
/// their original spelling in [`ManifestPermissionRule::target`] so callers can
/// later re-resolve them against the manifest's declaring directory.
///
/// The `allow` field preserves the distinction between an omitted block
/// (`None`: no ceiling and no grants) and an explicit empty array (`Some([])`:
/// an explicit cap that denies everything). The launcher's
/// `ManifestPermissionMode` decides whether non-empty manifest `allow` rules
/// are an intersection ceiling (default `CeilingOnly`) or grants for local
/// project runs (`ActiveLocal`). Manifest `deny` rules always veto matching
/// effects.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ManifestPermissions {
    /// Allow rules forming a maximum ceiling or active-local grants, or
    /// `None` when omitted. `Some(Vec::new())` is an explicit empty cap.
    pub allow: Option<Vec<ManifestPermissionRule>>,
    /// Deny rules vetoing matching effects.
    pub deny: Vec<ManifestPermissionRule>,
}

impl ManifestPermissions {
    /// Returns whether this block is identity (no allow ceiling/grants and no denies).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.allow.is_none() && self.deny.is_empty()
    }

    /// Resolves this block into separate allow and deny layers anchored at
    /// `base`, preserving omitted `allow` (`None`) versus explicit
    /// `"allow": []` (`Some` closed layer).
    ///
    /// # Errors
    ///
    /// Returns the underlying rule validation or layer bound error.
    pub fn resolve(&self, base: &Path) -> Result<ManifestPermissionLayer, PermissionError> {
        let allow = match &self.allow {
            Some(rules) => {
                let mut layer = PermissionLayer::closed();
                for rule in rules {
                    layer.insert_rule(rule.to_rule(Effect::Allow, base)?)?;
                }
                Some(layer)
            }
            None => None,
        };
        let mut deny = PermissionLayer::closed();
        for rule in &self.deny {
            deny.insert_rule(rule.to_rule(Effect::Deny, base)?)?;
        }
        Ok(ManifestPermissionLayer::new(allow, deny))
    }
}

/// One validated permission rule entry from a manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestPermissionRule {
    /// Permission domain.
    pub domain: PermissionDomain,
    /// Expanded verbs (environment `read` includes `list`).
    pub verbs: Vec<Verb>,
    /// Kind-tagged selector target exactly as written, if any.
    pub target: Option<String>,
}

impl ManifestPermissionRule {
    /// Resolves this entry into a policy rule anchored at `base`.
    ///
    /// # Errors
    ///
    /// Returns the underlying rule validation error.
    pub fn to_rule(
        &self,
        effect: Effect,
        base: &Path,
    ) -> Result<PermissionRule, vaeljs_module_policy::permissions::PermissionError> {
        PermissionRule::parse(
            effect,
            self.domain,
            &self.verbs,
            self.target.as_deref(),
            base,
        )
    }
}

impl Manifest {
    /// Parses and validates one manifest.
    ///
    /// The input is JSONC: comments and one trailing comma per object or array
    /// are accepted, and duplicate keys are rejected. Unknown fields are
    /// rejected, including the reserved names in the module documentation.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Jsonc`] or [`Error::DuplicateKey`] for malformed input,
    /// [`Error::MissingField`] when `name` is absent, and
    /// [`Error::InvalidField`], [`Error::UnsupportedField`], or
    /// [`Error::UnknownField`] for schema failures. A target that names an
    /// unsupported transport such as `http:` returns
    /// [`Error::UnsupportedTransport`].
    pub fn parse(text: &str) -> Result<Self, Error> {
        Self::parse_with_options(text, false)
    }

    /// Parses and validates one manifest, optionally skipping
    /// `permissions` validation entirely (for `--only-explicit`,
    /// `--no-config`, and remote runs, where an invalid selector or
    /// verb inside `permissions` must not fail startup while unrelated
    /// config keys still load).
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::parse`], except that errors
    /// originating solely from the `permissions` block are suppressed
    /// when `skip_permissions` is true.
    pub fn parse_with_options(text: &str, skip_permissions: bool) -> Result<Self, Error> {
        if text.len() > MAX_MANIFEST_BYTES {
            return Err(Error::ManifestTooLarge {
                limit: MAX_MANIFEST_BYTES,
            });
        }
        let (value, positions) = jsonc::parse_with_top_level_positions(text)?;
        let Value::Object(object) = value else {
            return Err(invalid_field(
                "manifest",
                "the top-level value must be an object",
            ));
        };

        let mut name = None;
        let mut version = None;
        let mut description = None;
        let mut authors = Vec::new();
        let mut exports = None;
        let mut include = Vec::new();
        let mut exclude = Vec::new();
        let mut imports = ImportMap::default();
        let mut compat = crate::Compat::default();
        let mut workspaces = Vec::new();
        let mut db = None;
        let mut tasks = crate::TaskMap::default();
        let mut permissions = ManifestPermissions::default();

        for (key, value) in &object {
            match key.as_str() {
                "name" => name = Some(PackageName::parse(string(value, "name")?)?),
                "version" => version = Some(parse_version(value)?),
                "description" => description = Some(parse_description(value)?),
                "authors" => authors = parse_authors(value)?,
                "exports" => exports = Some(parse_exports(value)?),
                "include" => include = parse_patterns(value, "include")?,
                "exclude" => exclude = parse_patterns(value, "exclude")?,
                "imports" => imports = parse_imports(value)?,
                "compat" => compat = crate::Compat::parse(value)?,
                "workspaces" => workspaces = parse_patterns(value, "workspaces")?,
                "db" => db = Some(parse_db(value)?),
                "tasks" => tasks = crate::tasks::parse_tasks(value)?,
                "permissions" => {
                    if !skip_permissions {
                        permissions = parse_permissions(value)?;
                    }
                }
                other => {
                    let position = positions
                        .get(other)
                        .copied()
                        .unwrap_or(jsonc::SourcePosition::START);
                    return Err(unknown_field(other, position));
                }
            }
        }

        let name = name.ok_or(Error::MissingField { field: "name" })?;
        Ok(Self {
            name,
            version,
            description,
            authors,
            exports,
            include,
            exclude,
            imports,
            compat,
            workspaces,
            db,
            tasks,
            permissions,
        })
    }

    /// Reads and validates a manifest from a caller-supplied path.
    ///
    /// This does not search parent directories and does not default to
    /// [`MANIFEST_FILE_NAME`]. Uses `O_NOFOLLOW` on Unix (and reparse-point
    /// checks on Windows) to reject symlinks and non-regular files. The read
    /// is bounded: at most `MAX_MANIFEST_BYTES + 1` bytes are read, so an
    /// oversized file is rejected without loading it whole. The path is not
    /// included in an error message.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] when the file cannot be read or is a symlink /
    /// non-regular file, or any error from [`Self::parse`], including
    /// [`Error::ManifestTooLarge`].
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self, Error> {
        Self::from_path_with_options(path, false)
    }

    /// Reads a manifest from a caller-supplied path, optionally skipping
    /// `permissions` validation (see [`Self::parse_with_options`]).
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::from_path`].
    pub fn from_path_with_options(
        path: impl AsRef<Path>,
        skip_permissions: bool,
    ) -> Result<Self, Error> {
        let file = open_regular_nofollow(path.as_ref()).map_err(|source| Error::Io { source })?;
        let mut bytes = Vec::new();
        let mut limited = file.take(MAX_MANIFEST_BYTES as u64 + 1);
        limited
            .read_to_end(&mut bytes)
            .map_err(|source| Error::Io { source })?;
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(Error::ManifestTooLarge {
                limit: MAX_MANIFEST_BYTES,
            });
        }
        let text = String::from_utf8(bytes).map_err(|_| Error::Io {
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "the manifest is not valid UTF-8",
            ),
        })?;
        Self::parse_with_options(&text, skip_permissions)
    }
}

/// Reads UTF-8 from a regular file, rejecting symlinks and files over `limit`.
///
/// Uses the same `O_NOFOLLOW` and reparse-point checks as [`Manifest::from_path`].
/// The path is not included in the error, and the error does not describe a
/// manifest, so a caller reading `package.json` can map it without rewriting a
/// manifest message. `limit` is saturated: `usize::MAX` does not wrap the read
/// cap to zero.
///
/// # Errors
///
/// Returns [`std::io::ErrorKind::InvalidInput`] when the path is a symlink or
/// not a regular file, [`std::io::ErrorKind::InvalidData`] when the bytes are
/// not UTF-8, [`std::io::ErrorKind::FileTooLarge`] when the file exceeds
/// `limit`, and other I/O kinds when the file cannot be read.
pub fn read_regular_utf8(path: impl AsRef<Path>, limit: usize) -> std::io::Result<String> {
    let file = open_regular_nofollow_labeled(path.as_ref(), "path")?;
    let mut bytes = Vec::new();
    let mut limited = file.take((limit as u64).saturating_add(1));
    limited.read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::FileTooLarge,
            format!("the file is over the {limit}-byte limit"),
        ));
    }
    String::from_utf8(bytes).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "the file is not valid UTF-8",
        )
    })
}

#[cfg(unix)]
const fn o_nofollow_flag() -> i32 {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        0x0100
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(
            target_arch = "aarch64",
            target_arch = "arm",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "m68k"
        )
    ))]
    {
        0x8000
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(
            target_arch = "x86",
            target_arch = "x86_64",
            target_arch = "riscv64",
            target_arch = "s390x"
        )
    ))]
    {
        0x20000
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        all(
            any(target_os = "linux", target_os = "android"),
            any(
                target_arch = "aarch64",
                target_arch = "arm",
                target_arch = "powerpc",
                target_arch = "powerpc64",
                target_arch = "m68k",
                target_arch = "x86",
                target_arch = "x86_64",
                target_arch = "riscv64",
                target_arch = "s390x"
            )
        )
    )))]
    {
        0
    }
}

fn is_symlink_or_reparse(meta: &std::fs::Metadata) -> bool {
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

fn open_regular_nofollow(path: &Path) -> std::io::Result<File> {
    open_regular_nofollow_labeled(path, "manifest path")
}

fn open_regular_nofollow_labeled(path: &Path, label: &str) -> std::io::Result<File> {
    let pre_meta = std::fs::symlink_metadata(path)?;
    if is_symlink_or_reparse(&pre_meta) || !pre_meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("{label} is not a regular file"),
        ));
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let flags = o_nofollow_flag();
        if flags != 0 {
            opts.custom_flags(flags);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = opts.open(path)?;
    let post_meta = file.metadata()?;
    if is_symlink_or_reparse(&post_meta) || !post_meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("{label} is not a regular file"),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (pre_meta.dev(), pre_meta.ino()) != (post_meta.dev(), post_meta.ino()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("{label} changed concurrently"),
            ));
        }
    }
    Ok(file)
}

/// A scoped package name.
///
/// The accepted form is `@scope/name`. Both parts are 1 to 213 bytes, use only
/// lowercase ASCII letters, digits, `-`, `_`, and `.`, and start with a letter
/// or digit. The complete spelling is at most 214 bytes. This is deliberately
/// narrower than npm's historical name rules and is not a registry identity.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PackageName {
    full: String,
    scope: String,
    name: String,
}

impl PackageName {
    /// Parses a scoped package name.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidField`] with field `name` when the spelling is
    /// not `@scope/name` or a part is outside the documented character set.
    pub fn parse(raw: &str) -> Result<Self, Error> {
        Self::parse_in(raw, "name")
    }

    fn parse_in(raw: &str, field: &'static str) -> Result<Self, Error> {
        if raw.len() > 214 {
            return Err(invalid_field(field, "the package name is over 214 bytes"));
        }
        let Some(rest) = raw.strip_prefix('@') else {
            return Err(invalid_field(
                field,
                "the package name must be scoped, as `@scope/name`",
            ));
        };
        let Some((scope, name)) = rest.split_once('/') else {
            return Err(invalid_field(
                field,
                "the package name must include both a scope and a name",
            ));
        };
        if name.contains('/') {
            return Err(invalid_field(
                field,
                "the package name must contain exactly one `/`",
            ));
        }
        validate_package_part(scope, field, "scope")?;
        validate_package_part(name, field, "name")?;
        Ok(Self {
            full: raw.to_owned(),
            scope: scope.to_owned(),
            name: name.to_owned(),
        })
    }

    /// Returns the scope without its leading `@`.
    pub fn scope(&self) -> &str {
        &self.scope
    }

    /// Returns the package name without the scope.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the complete `@scope/name` spelling.
    pub fn as_str(&self) -> &str {
        &self.full
    }
}

impl fmt::Display for PackageName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.full)
    }
}

fn validate_package_part(part: &str, field: &'static str, subject: &str) -> Result<(), Error> {
    if part.is_empty() {
        return Err(invalid_field(field, format!("the {subject} is empty")));
    }
    if part.len() > 213 {
        return Err(invalid_field(
            field,
            format!("the {subject} is over 213 bytes"),
        ));
    }
    if part == "." || part == ".." {
        return Err(invalid_field(
            field,
            format!("the {subject} cannot be `.` or `..`"),
        ));
    }
    if !part.bytes().all(|byte| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_' | b'.')
    }) {
        return Err(invalid_field(
            field,
            format!("the {subject} may contain only lowercase letters, digits, `-`, `_`, and `.`"),
        ));
    }
    if !part
        .bytes()
        .next()
        .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    {
        return Err(invalid_field(
            field,
            format!("the {subject} must start with a letter or digit"),
        ));
    }
    Ok(())
}

/// One public export entrypoint, either a single root target or a keyed map.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Exports {
    /// A single target for the package root.
    Single(ExportTarget),
    /// A map from `.` or `./subpath` keys to targets.
    Map(BTreeMap<ExportKey, ExportTarget>),
}

/// A validated export key: `.` or a `./`-relative subpath.
///
/// Wildcard keys are not implemented. The key is not a filesystem path; it is
/// the name an importer writes after the package name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ExportKey(String);

impl ExportKey {
    /// Parses a `.` or `./subpath` export key.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidField`] with field `exports` for a key that is
    /// absolute, contains `.` or `..` segments, or uses a wildcard.
    pub fn parse(raw: &str) -> Result<Self, Error> {
        if raw == "." {
            return Ok(Self(raw.to_owned()));
        }
        let Some(path) = raw.strip_prefix("./") else {
            return Err(invalid_field(
                "exports",
                "an export key must be `.` or start with `./`",
            ));
        };
        if path.is_empty() {
            return Err(invalid_field("exports", "an export key names no subpath"));
        }
        if raw.len() > MAX_EXPORT_KEY_BYTES {
            return Err(invalid_field(
                "exports",
                format!("an export key is over the {MAX_EXPORT_KEY_BYTES}-byte limit"),
            ));
        }
        if raw.contains('*') || raw.contains('?') {
            return Err(Error::UnsupportedField {
                field: "exports",
                reason: "wildcard export keys are not implemented",
            });
        }

        validate_safe_segments(path, "exports", "an export key")?;
        Ok(Self(raw.to_owned()))
    }

    /// Returns the key exactly as written.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ExportKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// A validated export target: a `./`-relative TypeScript or JavaScript module.
///
/// The target must end in `.ts`, `.mts`, `.vts`, `.js`, `.mjs`, or `.vjs`.
/// Conditional objects, null exclusions, wildcard targets, CommonJS, JSX/TSX,
/// declarations, JSON, and Wasm are not accepted.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ExportTarget(String);

impl ExportTarget {
    /// Parses an export target.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidField`] with field `exports` when the target is
    /// not a `./`-relative module with an accepted extension.
    pub fn parse(raw: &str) -> Result<Self, Error> {
        let Some(path) = raw.strip_prefix("./") else {
            return Err(invalid_field(
                "exports",
                "an export target must start with `./`",
            ));
        };
        if path.is_empty() {
            return Err(invalid_field("exports", "an export target names no file"));
        }
        if is_windows_drive_path(path) {
            return Err(invalid_field(
                "exports",
                "an export target may not begin with a Windows drive prefix",
            ));
        }
        if raw.len() > MAX_EXPORT_TARGET_BYTES {
            return Err(invalid_field(
                "exports",
                format!("an export target is over the {MAX_EXPORT_TARGET_BYTES}-byte limit"),
            ));
        }
        if path.contains('*') || path.contains('?') {
            return Err(Error::UnsupportedField {
                field: "exports",
                reason: "wildcard export targets are not implemented",
            });
        }
        validate_safe_segments(path, "exports", "an export target")?;
        match module_format(Path::new(raw)) {
            Ok(_) => {
                let extension = Path::new(raw)
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .map(|extension| extension.to_ascii_lowercase());
                if !matches!(
                    extension.as_deref(),
                    Some("js" | "mjs" | "vjs" | "ts" | "mts" | "vts")
                ) {
                    return Err(invalid_field(
                        "exports",
                        "an export target must end in .ts, .mts, .vts, .js, .mjs, or .vjs",
                    ));
                }
            }
            Err(reason) => return Err(invalid_field("exports", reason)),
        }
        Ok(Self(raw.to_owned()))
    }

    /// Returns the target exactly as written.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ExportTarget {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// A validated relative glob pattern used by `include`, `exclude`, or
/// `workspaces`.
///
/// This crate checks the spelling only. It does not expand or match globs.
/// Patterns are 1 to 1024 bytes, are relative, and contain no empty, `.`, or
/// `..` segment and no backslash. A leading `!` is rejected because negation is
/// not implemented.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pattern(String);

impl Pattern {
    /// Parses a relative pattern.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidField`] with field `pattern` for an absolute or
    /// escaping pattern, or one that starts with `!`.
    pub fn parse(raw: &str) -> Result<Self, Error> {
        Self::parse_in(raw, "pattern")
    }

    fn parse_in(raw: &str, field: &'static str) -> Result<Self, Error> {
        if raw.is_empty() {
            return Err(invalid_field(field, "a pattern is empty"));
        }
        if raw.len() > MAX_PATTERN_BYTES {
            return Err(invalid_field(
                field,
                format!("a pattern is over the {MAX_PATTERN_BYTES}-byte limit"),
            ));
        }
        if raw.trim() != raw {
            return Err(invalid_field(
                field,
                "a pattern may not start or end with whitespace",
            ));
        }
        if raw.chars().any(char::is_control) {
            return Err(invalid_field(
                field,
                "a pattern contains a control character",
            ));
        }
        if raw.starts_with('!') {
            return Err(Error::UnsupportedField {
                field,
                reason: "negated glob patterns are not implemented",
            });
        }
        if raw.starts_with('/')
            || raw.starts_with('\\')
            || is_windows_drive_path(raw)
            || raw.contains('\\')
        {
            return Err(invalid_field(
                field,
                "a pattern must be relative and use `/` as its separator",
            ));
        }
        for segment in raw.split('/') {
            if segment.is_empty() || segment == "." || segment == ".." {
                return Err(invalid_field(
                    field,
                    "a pattern has an empty, `.`, or `..` segment",
                ));
            }
        }
        Ok(Self(raw.to_owned()))
    }

    /// Returns the pattern exactly as written.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Pattern {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// A validated import map.
///
/// Keys are preserved exactly. Exact-key values are normalized by
/// [`normalize_specifier`], while trailing-`/` prefix keys require trailing-`/`
/// targets. Iteration is sorted by key.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportMap {
    entries: BTreeMap<String, NormalizedSpecifier>,
}

impl ImportMap {
    /// Returns the target for a key, or `None` when the key is absent.
    pub fn get(&self, key: &str) -> Option<&NormalizedSpecifier> {
        self.entries.get(key)
    }

    /// Iterates entries in ascending key order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &NormalizedSpecifier)> {
        self.entries
            .iter()
            .map(|(key, specifier)| (key.as_str(), specifier))
    }

    /// Returns the number of mappings.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns whether the map has no mappings.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns the first entry, in key order, that is not loadable.
    ///
    /// This uses [`Support::is_supported`], so it includes
    /// [`Support::NormalizedOnly`] entries as well as
    /// [`Support::Unsupported`] ones. Because `is_supported` is false for every
    /// kind today, a non-empty map always returns its first entry. A caller
    /// that intends to install this map must reject that entry; this crate
    /// never installs it.
    pub fn first_not_loadable(&self) -> Option<(&str, Support)> {
        self.entries.iter().find_map(|(key, specifier)| {
            let support = specifier.support();
            if support.is_supported() {
                None
            } else {
                Some((key.as_str(), support))
            }
        })
    }
}

fn parse_version(value: &Value) -> Result<Version, Error> {
    let raw = string(value, "version")?;
    Version::parse(raw).map_err(|_| {
        invalid_field(
            "version",
            "the version must be an exact SemVer version such as `1.2.3`",
        )
    })
}

fn parse_description(value: &Value) -> Result<String, Error> {
    let raw = string(value, "description")?;
    if raw.len() > MAX_DESCRIPTION_BYTES {
        return Err(invalid_field(
            "description",
            format!("the description is over the {MAX_DESCRIPTION_BYTES}-byte limit"),
        ));
    }
    if raw
        .chars()
        .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
    {
        return Err(invalid_field(
            "description",
            "the description contains a control character",
        ));
    }
    Ok(raw.to_owned())
}

fn parse_authors(value: &Value) -> Result<Vec<String>, Error> {
    let items = array(value, "authors")?;
    if items.len() > MAX_AUTHORS {
        return Err(invalid_field(
            "authors",
            format!("there are more than {MAX_AUTHORS} authors"),
        ));
    }
    let mut authors = Vec::with_capacity(items.len());
    for item in items {
        let raw = string(item, "authors")?;
        if raw.is_empty() || raw.trim() != raw {
            return Err(invalid_field(
                "authors",
                "an author must be non-empty and may not start or end with whitespace",
            ));
        }
        if raw.len() > MAX_AUTHOR_BYTES {
            return Err(invalid_field(
                "authors",
                format!("an author is over the {MAX_AUTHOR_BYTES}-byte limit"),
            ));
        }
        if raw
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
        {
            return Err(invalid_field(
                "authors",
                "an author contains a control character",
            ));
        }
        authors.push(raw.to_owned());
    }
    Ok(authors)
}

fn parse_exports(value: &Value) -> Result<Exports, Error> {
    match value {
        Value::String(target) => Ok(Exports::Single(ExportTarget::parse(target)?)),
        Value::Object(object) => {
            if object.is_empty() {
                return Err(invalid_field("exports", "the export map is empty"));
            }
            if object.len() > MAX_EXPORT_ENTRIES {
                return Err(invalid_field(
                    "exports",
                    format!("there are more than {MAX_EXPORT_ENTRIES} export entries"),
                ));
            }
            let mut entries = BTreeMap::new();
            for (key, value) in object {
                let key = ExportKey::parse(key)?;
                let target = match value {
                    Value::String(target) => ExportTarget::parse(target)?,
                    Value::Object(_) => {
                        return Err(Error::UnsupportedField {
                            field: "exports",
                            reason: "conditional export objects are not implemented",
                        });
                    }
                    Value::Null => {
                        return Err(Error::UnsupportedField {
                            field: "exports",
                            reason: "null export exclusions are not implemented",
                        });
                    }
                    _ => {
                        return Err(invalid_field(
                            "exports",
                            "an export target must be a string",
                        ));
                    }
                };
                entries.insert(key, target);
            }
            Ok(Exports::Map(entries))
        }
        _ => Err(invalid_field(
            "exports",
            "exports must be a string or an object of string targets",
        )),
    }
}

fn parse_patterns(value: &Value, field: &'static str) -> Result<Vec<Pattern>, Error> {
    let items = array(value, field)?;
    if items.len() > MAX_PATTERNS {
        return Err(invalid_field(
            field,
            format!("there are more than {MAX_PATTERNS} patterns"),
        ));
    }
    let mut patterns = Vec::with_capacity(items.len());
    for item in items {
        let raw = string(item, field)?;
        patterns.push(Pattern::parse_in(raw, field)?);
    }
    Ok(patterns)
}

fn permission_invalid(error: vaeljs_module_policy::permissions::PermissionError) -> Error {
    invalid_field("permissions", error.message())
}

fn parse_permissions(value: &Value) -> Result<ManifestPermissions, Error> {
    let Value::Object(object) = value else {
        return Err(invalid_field(
            "permissions",
            format!("`permissions` must be an object, not {}", kind_name(value)),
        ));
    };
    let mut permissions = ManifestPermissions::default();
    let mut layer = PermissionLayer::closed();
    let mut total_rules = 0usize;
    for (key, value) in object {
        match key.as_str() {
            "allow" => {
                let items = array(value, "permissions")?;
                let rules =
                    parse_permission_rules(items, Effect::Allow, &mut layer, &mut total_rules)?;
                permissions.allow = Some(rules);
            }
            "deny" => {
                let items = array(value, "permissions")?;
                let rules =
                    parse_permission_rules(items, Effect::Deny, &mut layer, &mut total_rules)?;
                permissions.deny = rules;
            }
            _ => {
                return Err(invalid_field(
                    "permissions",
                    "`permissions` contains an unknown field",
                ));
            }
        }
    }
    Ok(permissions)
}

fn parse_permission_rules(
    items: &[Value],
    effect: Effect,
    layer: &mut PermissionLayer,
    total_rules: &mut usize,
) -> Result<Vec<ManifestPermissionRule>, Error> {
    let new_total = total_rules.saturating_add(items.len());
    if new_total > MAX_RULES_PER_LAYER {
        return Err(permission_invalid(PermissionError::LimitExceeded));
    }
    *total_rules = new_total;
    let mut rules = Vec::with_capacity(items.len());
    for item in items {
        let Value::Object(object) = item else {
            return Err(invalid_field(
                "permissions",
                format!(
                    "a permission rule must be an object, not {}",
                    kind_name(item)
                ),
            ));
        };
        let mut domain_raw: Option<&str> = None;
        let mut verbs_raw: Option<Vec<&str>> = None;
        let mut target: Option<String> = None;
        for (key, value) in object {
            match key.as_str() {
                "domain" => {
                    let raw = string(value, "permissions")?;
                    domain_raw = Some(raw);
                }
                "verbs" => {
                    let items = array(value, "permissions")?;
                    if items.is_empty() {
                        return Err(invalid_field(
                            "permissions",
                            "`verbs` must be a nonempty array when present",
                        ));
                    }
                    let mut parsed = Vec::with_capacity(items.len());
                    for verb in items {
                        parsed.push(string(verb, "permissions")?);
                    }
                    verbs_raw = Some(parsed);
                }
                "target" => {
                    let raw = string(value, "permissions")?;
                    target = Some(raw.to_owned());
                }
                _ => {
                    return Err(invalid_field(
                        "permissions",
                        "a permission rule contains an unknown field",
                    ));
                }
            }
        }
        let Some(domain_raw) = domain_raw else {
            return Err(invalid_field(
                "permissions",
                "a permission rule requires `domain`",
            ));
        };
        let domain = PermissionDomain::parse(domain_raw).map_err(permission_invalid)?;
        if effect == Effect::Allow && domain == PermissionDomain::Native {
            return Err(invalid_field(
                "permissions",
                "the manifest may deny native permissions but may not grant them",
            ));
        }
        let verbs: Vec<Verb> = match verbs_raw {
            Some(raw_list) => {
                let mut verbs = Vec::with_capacity(raw_list.len());
                for raw in raw_list {
                    verbs.push(domain.parse_verb(raw).map_err(permission_invalid)?);
                }
                verbs
            }
            None => domain.verbs().to_vec(),
        };
        // Validation is host-independent: accept a target spelling that is
        // valid against either placeholder base, then re-resolve it against
        // the real base when the manifest block is resolved.
        let rule = PermissionRule::parse(effect, domain, &verbs, target.as_deref(), Path::new("/"))
            .or_else(|_| {
                PermissionRule::parse(effect, domain, &verbs, target.as_deref(), Path::new(r"C:\"))
            })
            .map_err(permission_invalid)?;
        let expanded_verbs: Vec<Verb> = match rule.verbs() {
            Some(set) => set.iter().collect(),
            None => verbs,
        };
        layer.insert_rule(rule).map_err(permission_invalid)?;
        rules.push(ManifestPermissionRule {
            domain,
            verbs: expanded_verbs,
            target,
        });
    }
    Ok(rules)
}

fn parse_imports(value: &Value) -> Result<ImportMap, Error> {
    let object = match value {
        Value::Object(object) => object,
        _ => return Err(invalid_field("imports", "imports must be an object")),
    };
    if object.len() > MAX_IMPORTS {
        return Err(invalid_field(
            "imports",
            format!("there are more than {MAX_IMPORTS} import entries"),
        ));
    }
    let mut entries = BTreeMap::new();
    for (key, value) in object {
        validate_import_key(key)?;
        let raw = string(value, "imports")?;
        let specifier = if key.ends_with('/') {
            normalize_prefix_specifier(raw)?
        } else {
            normalize_specifier(raw)?
        };
        if matches!(specifier.kind(), SpecifierKind::Bare) {
            return Err(invalid_field(
                "imports",
                "an import-map target must be a relative path, URL, or package specifier",
            ));
        }
        entries.insert(key.clone(), specifier);
    }
    Ok(ImportMap { entries })
}

fn validate_import_key(key: &str) -> Result<(), Error> {
    if key.is_empty() {
        return Err(invalid_field("imports", "an import-map key is empty"));
    }
    if key.len() > MAX_IMPORT_KEY_BYTES {
        return Err(invalid_field(
            "imports",
            format!("an import-map key is over the {MAX_IMPORT_KEY_BYTES}-byte limit"),
        ));
    }
    if key.chars().any(char::is_control) {
        return Err(invalid_field(
            "imports",
            "an import-map key contains a control character",
        ));
    }
    if key.chars().any(char::is_whitespace) {
        return Err(invalid_field(
            "imports",
            "an import-map key contains whitespace",
        ));
    }
    if key.contains('\\') {
        return Err(invalid_field(
            "imports",
            "an import-map key may not contain `\\`",
        ));
    }
    Ok(())
}

fn validate_safe_segments(path: &str, field: &'static str, subject: &str) -> Result<(), Error> {
    if path.contains('\\') || path.contains('%') || path.contains('?') || path.contains('#') {
        return Err(invalid_field(
            field,
            format!("{subject} contains `\\`, `%`, `?`, or `#`"),
        ));
    }
    for segment in path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(invalid_field(
                field,
                format!("{subject} has an empty, `.`, or `..` segment"),
            ));
        }
        if !segment.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'.' | b'_'
                        | b'-'
                        | b'~'
                        | b'!'
                        | b'$'
                        | b'&'
                        | b'\''
                        | b'('
                        | b')'
                        | b'*'
                        | b'+'
                        | b','
                        | b';'
                        | b'='
                        | b':'
                        | b'@'
                )
        }) {
            return Err(invalid_field(
                field,
                format!("{subject} contains a character outside the safe path set"),
            ));
        }
    }
    Ok(())
}

fn string<'a>(value: &'a Value, field: &'static str) -> Result<&'a str, Error> {
    value.as_str().ok_or_else(|| {
        invalid_field(
            field,
            format!("`{field}` must be a string, not {}", kind_name(value)),
        )
    })
}

fn array<'a>(value: &'a Value, field: &'static str) -> Result<&'a [Value], Error> {
    value.as_array().map(Vec::as_slice).ok_or_else(|| {
        invalid_field(
            field,
            format!("`{field}` must be an array, not {}", kind_name(value)),
        )
    })
}

fn kind_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

fn invalid_field(field: &'static str, reason: impl Into<String>) -> Error {
    Error::InvalidField {
        field,
        reason: reason.into(),
    }
}

fn unknown_field(field: &str, position: jsonc::SourcePosition) -> Error {
    for &(reserved, reason) in RESERVED_FIELDS {
        if reserved == field {
            return Error::UnsupportedField {
                field: reserved,
                reason,
            };
        }
    }
    Error::UnknownField {
        line: position.line,
        column: position.column,
    }
}

/// Supported database drivers declared in `vael.jsonc`'s `db` block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbDriver {
    /// SQLite.
    Sqlite,
    /// PostgreSQL.
    Postgres,
    /// MySQL.
    MySql,
    /// MariaDB.
    MariaDb,
    /// Microsoft SQL Server.
    Mssql,
}

impl DbDriver {
    /// Returns the canonical lowercase driver name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sqlite => "sqlite",
            Self::Postgres => "postgres",
            Self::MySql => "mysql",
            Self::MariaDb => "mariadb",
            Self::Mssql => "mssql",
        }
    }
}

/// Transport security mode declared in `vael.jsonc`'s `db` block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbTlsMode {
    /// Verify certificate chain and server hostname.
    VerifyFull,
    /// Encrypt without verifying certificate chain or hostname.
    Insecure,
    /// Plaintext TCP without TLS.
    Plaintext,
}

/// Optional non-secret database and migration metadata declared under `"db"` in `vael.jsonc`.
///
/// Plaintext passwords (`"password"`) and DSN URLs (`"url"` or `://user:pass@`)
/// are strictly forbidden and rejected with [`Error::SecretInManifest`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DbConfig {
    /// Target database driver.
    pub driver: Option<DbDriver>,
    /// Database hostname or IP address.
    pub host: Option<String>,
    /// Database TCP port (`1..=65535`).
    pub port: Option<u16>,
    /// Database name or SQLite path.
    pub database: Option<String>,
    /// Database user name.
    pub user: Option<String>,
    /// Name of the environment variable holding the password (never the password itself).
    pub password_env: Option<String>,
    /// Whether TLS is enabled.
    pub tls: Option<bool>,
    /// Explicit TLS mode (`verifyFull`, `insecure`, or `plaintext`).
    pub tls_mode: Option<DbTlsMode>,
    /// Optional PEM CA bundle path for `verifyFull` TLS.
    pub ca_file: Option<String>,
    /// Migrations directory path (typically `./migrations`).
    pub migrations_dir: Option<String>,
    /// Migration ledger table name (defaults to `_vael_migrations`).
    pub table: Option<String>,
    /// Migration schema name (`public` / `dbo`).
    pub schema: Option<String>,
    /// Logical module identity in multi-module ledgers.
    pub module: Option<String>,
    /// Application objects checked during first module registration.
    pub managed_objects: Vec<String>,
    /// Lock wait timeout in milliseconds (`1..=i32::MAX`).
    pub lock_timeout_ms: Option<u64>,
    /// Version marked as the baseline migration (`1..=i64::MAX`).
    pub baseline_version: Option<u64>,
    /// Identifier placeholder bindings (`{{key}} -> sql_ident`).
    pub bindings: BTreeMap<String, String>,
}

const MAX_DB_TEXT_BYTES: usize = 1024;
const MAX_DB_MANAGED_OBJECTS: usize = 1024;
const MAX_DB_BINDINGS: usize = 256;

fn contains_url_credentials(value: &str) -> bool {
    if let Some(scheme_sep) = value.find("://") {
        let scheme = &value[..scheme_sep];
        if !scheme.is_empty()
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        {
            let rest = &value[scheme_sep + 3..];
            let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            if rest[..authority_end].contains('@') {
                return true;
            }
        }
    }

    for (idx, _) in value.match_indices('@') {
        let before = &value[..idx];
        let seg = before
            .rsplit(|c: char| c.is_whitespace() || c == '/' || c == '\\')
            .next()
            .unwrap_or(before);
        if let Some((user, pass)) = seg.split_once(':')
            && !user.is_empty()
            && !pass.is_empty()
        {
            return true;
        }
    }
    false
}

fn db_text_field(value: &Value, field: &'static str, max_len: usize) -> Result<String, Error> {
    let s = value.as_str().ok_or_else(|| {
        invalid_field(
            "db",
            format!("`db.{field}` must be a string, not {}", kind_name(value)),
        )
    })?;
    if s.is_empty() || s.len() > max_len {
        return Err(invalid_field(
            "db",
            format!("`db.{field}` must be between 1 and {max_len} bytes"),
        ));
    }
    if s.contains('\0') || s.chars().any(char::is_control) {
        return Err(invalid_field(
            "db",
            format!("`db.{field}` must not contain NUL or control characters"),
        ));
    }
    if contains_url_credentials(s) {
        return Err(Error::SecretInManifest { field });
    }
    Ok(s.to_owned())
}

fn valid_db_ident(s: &str, max_len: usize) -> bool {
    !s.is_empty()
        && s.len() <= max_len
        && s.is_ascii()
        && s.bytes()
            .enumerate()
            .all(|(i, b)| b == b'_' || b.is_ascii_lowercase() || (i > 0 && b.is_ascii_digit()))
}

fn parse_db(value: &Value) -> Result<DbConfig, Error> {
    let Value::Object(object) = value else {
        return Err(invalid_field(
            "db",
            format!("`db` must be an object, not {}", kind_name(value)),
        ));
    };

    let mut cfg = DbConfig::default();

    for (key, val) in object {
        match key.as_str() {
            "password" => return Err(Error::SecretInManifest { field: "password" }),
            "url" => return Err(Error::SecretInManifest { field: "url" }),
            "driver" => {
                let raw = db_text_field(val, "driver", 32)?;
                cfg.driver = Some(match raw.as_str() {
                    "sqlite" => DbDriver::Sqlite,
                    "postgres" => DbDriver::Postgres,
                    "mysql" => DbDriver::MySql,
                    "mariadb" => DbDriver::MariaDb,
                    "mssql" => DbDriver::Mssql,
                    _ => {
                        return Err(invalid_field(
                            "db",
                            "`db.driver` must be sqlite, postgres, mysql, mariadb, or mssql",
                        ));
                    }
                });
            }
            "host" => cfg.host = Some(db_text_field(val, "host", MAX_DB_TEXT_BYTES)?),
            "port" => {
                let n = val.as_u64().ok_or_else(|| {
                    invalid_field("db", "`db.port` must be an integer in 1..=65535")
                })?;
                let port = u16::try_from(n)
                    .ok()
                    .filter(|&p| p > 0)
                    .ok_or_else(|| invalid_field("db", "`db.port` must be in 1..=65535"))?;
                cfg.port = Some(port);
            }
            "database" => cfg.database = Some(db_text_field(val, "database", MAX_DB_TEXT_BYTES)?),
            "user" => cfg.user = Some(db_text_field(val, "user", 255)?),
            "passwordEnv" => {
                let env_name = db_text_field(val, "passwordEnv", 255)?;
                let mut bytes = env_name.bytes();
                let valid = bytes
                    .next()
                    .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
                    && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_');
                if !valid {
                    return Err(invalid_field(
                        "db",
                        "`db.passwordEnv` must be a valid environment variable name",
                    ));
                }
                cfg.password_env = Some(env_name);
            }
            "tls" => {
                let b = val
                    .as_bool()
                    .ok_or_else(|| invalid_field("db", "`db.tls` must be a boolean"))?;
                cfg.tls = Some(b);
            }
            "tlsMode" => {
                let raw = db_text_field(val, "tlsMode", 32)?;
                cfg.tls_mode = Some(match raw.as_str() {
                    "verifyFull" | "verify_full" => DbTlsMode::VerifyFull,
                    "insecure" => DbTlsMode::Insecure,
                    "plaintext" => DbTlsMode::Plaintext,
                    _ => {
                        return Err(invalid_field(
                            "db",
                            "`db.tlsMode` must be verifyFull, insecure, or plaintext",
                        ));
                    }
                });
            }
            "caFile" => cfg.ca_file = Some(db_text_field(val, "caFile", MAX_DB_TEXT_BYTES)?),
            "migrationsDir" => {
                cfg.migrations_dir = Some(db_text_field(val, "migrationsDir", MAX_DB_TEXT_BYTES)?);
            }
            "table" => {
                let table = db_text_field(val, "table", 55)?;
                if !valid_db_ident(&table, 55) {
                    return Err(invalid_field(
                        "db",
                        "`db.table` must match [a-z_][a-z0-9_]* (<= 55 bytes)",
                    ));
                }
                cfg.table = Some(table);
            }
            "schema" => {
                let schema = db_text_field(val, "schema", 63)?;
                if !valid_db_ident(&schema, 63) {
                    return Err(invalid_field(
                        "db",
                        "`db.schema` must match [a-z_][a-z0-9_]* (<= 63 bytes)",
                    ));
                }
                cfg.schema = Some(schema);
            }
            "module" => {
                let module = db_text_field(val, "module", 255)?;
                cfg.module = Some(module);
            }
            "managedObjects" => {
                let items = val.as_array().ok_or_else(|| {
                    invalid_field("db", "`db.managedObjects` must be an array of strings")
                })?;
                if items.len() > MAX_DB_MANAGED_OBJECTS {
                    return Err(invalid_field(
                        "db",
                        "`db.managedObjects` exceeds 1,024 entries",
                    ));
                }
                let mut objs = Vec::with_capacity(items.len());
                for item in items {
                    let s = db_text_field(item, "managedObjects", 255)?;
                    if s.split('.').count() > 2 || s.split('.').any(str::is_empty) {
                        return Err(invalid_field(
                            "db",
                            "`db.managedObjects` entries must be `table` or `schema.table`",
                        ));
                    }
                    objs.push(s);
                }
                cfg.managed_objects = objs;
            }
            "lockTimeoutMs" => {
                let ms = val.as_u64().ok_or_else(|| {
                    invalid_field("db", "`db.lockTimeoutMs` must be an unsigned integer")
                })?;
                if ms == 0 || ms > i32::MAX as u64 {
                    return Err(invalid_field(
                        "db",
                        "`db.lockTimeoutMs` must be between 1 and i32::MAX",
                    ));
                }
                cfg.lock_timeout_ms = Some(ms);
            }
            "baselineVersion" => {
                let v = val.as_u64().ok_or_else(|| {
                    invalid_field("db", "`db.baselineVersion` must be an unsigned integer")
                })?;
                if v == 0 || v > i64::MAX as u64 {
                    return Err(invalid_field(
                        "db",
                        "`db.baselineVersion` must be between 1 and i64::MAX",
                    ));
                }
                cfg.baseline_version = Some(v);
            }
            "bindings" => {
                let map = val.as_object().ok_or_else(|| {
                    invalid_field(
                        "db",
                        "`db.bindings` must be an object mapping keys to identifiers",
                    )
                })?;
                if map.len() > MAX_DB_BINDINGS {
                    return Err(invalid_field("db", "`db.bindings` exceeds 256 entries"));
                }
                let mut bindings = BTreeMap::new();
                let mut seen_targets = BTreeSet::new();
                for (bk, bv) in map {
                    if bk.is_empty()
                        || bk.len() > 128
                        || !bk.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    {
                        return Err(invalid_field(
                            "db",
                            "`db.bindings` keys must be non-empty ASCII [A-Za-z0-9_]",
                        ));
                    }
                    let target = db_text_field(bv, "bindings", 63)?;
                    if !valid_db_ident(&target, 63) {
                        return Err(invalid_field(
                            "db",
                            "`db.bindings` values must match [a-z_][a-z0-9_]* (<= 63 bytes)",
                        ));
                    }
                    if !seen_targets.insert(target.clone()) {
                        return Err(invalid_field(
                            "db",
                            "`db.bindings` must not map two keys to the same identifier",
                        ));
                    }
                    bindings.insert(bk.clone(), target);
                }
                cfg.bindings = bindings;
            }
            _ => {
                return Err(invalid_field("db", "`db` contains an unknown field"));
            }
        }
    }

    match (cfg.tls, cfg.tls_mode) {
        (Some(false), Some(DbTlsMode::VerifyFull | DbTlsMode::Insecure))
        | (Some(true), Some(DbTlsMode::Plaintext)) => {
            return Err(invalid_field("db", "`db.tls` and `db.tlsMode` conflict"));
        }
        _ => {}
    }

    if cfg.ca_file.is_some()
        && (cfg.tls == Some(false)
            || matches!(
                cfg.tls_mode,
                Some(DbTlsMode::Insecure | DbTlsMode::Plaintext)
            ))
    {
        return Err(invalid_field(
            "db",
            "`db.caFile` requires `verifyFull` TLS mode",
        ));
    }

    Ok(cfg)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn from_path_rejects_symlink_manifest() {
        let temp = tempfile::tempdir().expect("tempdir");
        let real = temp.path().join("real.jsonc");
        let link = temp.path().join("vael.jsonc");
        std::fs::write(&real, r#"{"name":"@acme/app"}"#).expect("write real");
        std::os::unix::fs::symlink(&real, &link).expect("symlink");

        let err = Manifest::from_path(&link).expect_err("symlinked manifest must fail closed");
        assert!(matches!(err, Error::Io { .. }), "{err}");
    }
}
