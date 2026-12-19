//! Typed selectors, canonical path normalization, and lexical matching.
//!
//! All parsing here is pure and zero-dependency. Host adapters remain
//! responsible for OS identity checks; this module validates spelling,
//! normalizes components, and matches selectors without filesystem I/O.

use std::fmt;
use std::hash::{Hash, Hasher};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;

use super::types::{
    EntryKind, Image, MAX_GLOB_SCALARS, MAX_SELECTOR_BYTES, Namespace, NetVerb, PermissionDetail,
    PermissionDomain, PermissionError, PermissionEvent, Phase, RunVerb, SysResource, SysVerb, Verb,
};

/// Host platform case/comparison mode for env names and lexical validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Platform {
    /// Unix-like case-sensitive environment store.
    Unix,
    /// Windows case-insensitive ASCII ordinal environment store.
    Windows,
}

impl Platform {
    /// Returns the platform of the current compilation target.
    #[must_use]
    pub const fn host() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else {
            Self::Unix
        }
    }

    /// Returns the host path flavor expected on this platform.
    #[must_use]
    pub const fn path_flavor(self) -> PathFlavor {
        match self {
            Self::Unix => PathFlavor::Unix,
            Self::Windows => PathFlavor::Windows,
        }
    }
}

fn reject_syntax_text(raw: &str, error: PermissionError) -> Result<(), PermissionError> {
    if raw.is_empty() || raw.contains('\0') || raw.chars().any(char::is_control) {
        return Err(error);
    }
    Ok(())
}

fn contains_parent_segment(raw: &str) -> bool {
    raw.split(['/', '\\']).any(|segment| segment == "..")
}

fn validate_selector_text(spec: &str) -> Result<(), PermissionError> {
    if spec.len() > MAX_SELECTOR_BYTES {
        return Err(PermissionError::LimitExceeded);
    }
    reject_syntax_text(spec, PermissionError::InvalidTarget)
}

fn split_selector_kind(spec: &str) -> Result<(&str, &str), PermissionError> {
    validate_selector_text(spec)?;
    let Some((kind, payload)) = spec.split_once(':') else {
        return Err(PermissionError::InvalidTarget);
    };
    if kind.is_empty() || payload.is_empty() {
        return Err(PermissionError::InvalidTarget);
    }
    if !kind
        .bytes()
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return Err(PermissionError::InvalidTarget);
    }
    Ok((kind, payload))
}

/// Host path flavor used by a canonical path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PathFlavor {
    /// POSIX absolute path starting with `/`.
    Unix,
    /// Windows drive-absolute path with a canonical drive letter and `/`.
    Windows,
}

/// A lexically normalized absolute host path.
///
/// Relative selector paths are resolved once against the supplied trusted base.
/// The representation is component-based: `out` never matches `output`.
#[derive(Clone, Debug)]
pub struct CanonicalPath {
    flavor: PathFlavor,
    drive: Option<char>,
    components: Vec<String>,
    text: String,
}

fn path_component_eq(flavor: PathFlavor, left: &str, right: &str) -> bool {
    match flavor {
        PathFlavor::Unix => left == right,
        PathFlavor::Windows => left.eq_ignore_ascii_case(right),
    }
}

impl PartialEq for CanonicalPath {
    fn eq(&self, other: &Self) -> bool {
        self.flavor == other.flavor
            && self.drive == other.drive
            && self.components.len() == other.components.len()
            && self
                .components
                .iter()
                .zip(&other.components)
                .all(|(left, right)| path_component_eq(self.flavor, left, right))
    }
}

impl Eq for CanonicalPath {}

impl Hash for CanonicalPath {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.flavor.hash(state);
        self.drive.hash(state);
        match self.flavor {
            PathFlavor::Unix => self.components.hash(state),
            PathFlavor::Windows => {
                self.components.len().hash(state);
                for component in &self.components {
                    component.to_ascii_lowercase().hash(state);
                }
            }
        }
    }
}

impl CanonicalPath {
    /// Parses an absolute host path, normalizing separators, `.` and `..`.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidTarget`] for relative paths,
    /// unapproved UNC/device paths, drive-relative paths, invalid components,
    /// NUL/control characters, or traversal above the root.
    pub fn parse_absolute(raw: &str) -> Result<Self, PermissionError> {
        Self::parse_host_path(raw, None, true, false)
    }

    /// Parses a trusted host base path (for example the canonicalized
    /// process working directory). Unlike guest-supplied selectors, a
    /// trusted base may legitimately contain non-ASCII Windows components
    /// (a temp dir named e.g. `napi café …`): the OS produced this path,
    /// and ASCII case folding in component comparison leaves non-ASCII
    /// components compared exactly, so accepting them opens no matching
    /// ambiguity. Every other Windows component rule (8.3 aliases,
    /// reserved names, trailing dot/space, embedded `:`) still applies,
    /// and guest selectors parsed through [`Self::parse_absolute`] keep
    /// rejecting non-ASCII components.
    fn parse_absolute_trusted_base(raw: &str) -> Result<Self, PermissionError> {
        Self::parse_host_path(raw, None, true, true)
    }

    /// Resolves a selector or event path relative to an absolute `base`.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidBase`] when `base` is not absolute,
    /// or [`PermissionError::InvalidTarget`] for malformed input.
    pub fn resolve(raw: &str, base: &Path) -> Result<Self, PermissionError> {
        let base = validate_base(base)?;
        Self::parse_host_path(raw, Some(&base), false, false).map_err(|error| {
            if error == PermissionError::InvalidBase {
                PermissionError::InvalidTarget
            } else {
                error
            }
        })
    }

    fn parse_host_path(
        raw: &str,
        base: Option<&Self>,
        require_absolute: bool,
        allow_non_ascii_windows_components: bool,
    ) -> Result<Self, PermissionError> {
        reject_syntax_text(raw, PermissionError::InvalidTarget)?;
        let expected_flavor = base.map(|base| base.flavor);

        let bytes = raw.as_bytes();
        // Windows drive syntax takes priority over Unix byte interpretation.
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            if expected_flavor.is_some_and(|flavor| flavor != PathFlavor::Windows) {
                // A drive-rooted path cannot be anchored to a Unix base; it
                // would parse to a Windows-flavor selector that never matches
                // Unix host events and would make deny rules inert.
                return Err(PermissionError::InvalidTarget);
            }
            if bytes.len() < 3 || !matches!(bytes[2], b'\\' | b'/') {
                return Err(PermissionError::InvalidTarget);
            }
            let drive = (bytes[0] as char).to_ascii_uppercase();
            let rest = &raw[3..];
            let components = collect_components(
                rest,
                PathFlavor::Windows,
                &[],
                b"/\\",
                true,
                allow_non_ascii_windows_components,
            )?;
            return Ok(Self::from_parts(
                PathFlavor::Windows,
                Some(drive),
                components,
            ));
        }

        if raw.starts_with("\\\\") {
            // Unapproved UNC, verbatim, or device namespace.
            return Err(PermissionError::InvalidTarget);
        }
        if raw.starts_with('\\') {
            // Drive-implicit rooted Windows path.
            return Err(PermissionError::InvalidTarget);
        }

        if let Some(rest) = raw.strip_prefix('/') {
            if expected_flavor.is_some_and(|flavor| flavor != PathFlavor::Unix) {
                // On Windows a slash-rooted path has no drive letter and cannot
                // match drive-qualified Windows events; reject it so a deny
                // selector cannot silently become inert.
                return Err(PermissionError::InvalidTarget);
            }
            if rest.starts_with('/') {
                return Err(PermissionError::InvalidTarget);
            }
            let components = collect_components(rest, PathFlavor::Unix, &[], b"/", true, false)?;
            return Ok(Self::from_parts(PathFlavor::Unix, None, components));
        }

        if require_absolute {
            return Err(PermissionError::InvalidTarget);
        }
        let base = base.ok_or(PermissionError::InvalidBase)?;
        let separators: &[u8] = match base.flavor {
            PathFlavor::Unix => b"/",
            PathFlavor::Windows => b"/\\",
        };
        if base.flavor == PathFlavor::Windows && raw.contains(':') {
            return Err(PermissionError::InvalidTarget);
        }
        let components =
            collect_components(raw, base.flavor, &base.components, separators, true, false)?;
        Ok(Self::from_parts(base.flavor, base.drive, components))
    }

    fn from_parts(flavor: PathFlavor, drive: Option<char>, components: Vec<String>) -> Self {
        let text = match flavor {
            PathFlavor::Unix => {
                if components.is_empty() {
                    "/".to_owned()
                } else {
                    format!("/{}", components.join("/"))
                }
            }
            PathFlavor::Windows => {
                let drive = drive.unwrap_or('C');
                if components.is_empty() {
                    format!("{drive}:/")
                } else {
                    format!("{drive}:/{}", components.join("/"))
                }
            }
        };
        Self {
            flavor,
            drive,
            components,
            text,
        }
    }

    /// Returns the host path flavor.
    #[must_use]
    pub const fn flavor(&self) -> PathFlavor {
        self.flavor
    }

    /// Returns the uppercase drive letter for Windows paths.
    #[must_use]
    pub const fn drive(&self) -> Option<char> {
        self.drive
    }

    /// Returns the normalized path components.
    #[must_use]
    pub fn components(&self) -> &[String] {
        &self.components
    }

    /// Returns the canonical text form (forward slashes on Windows).
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Returns whether `self` equals `root` or lies inside it by components.
    #[must_use]
    pub fn is_descendant_or_equal(&self, root: &Self) -> bool {
        self.flavor == root.flavor
            && self.drive == root.drive
            && self.components.len() >= root.components.len()
            && self
                .components
                .iter()
                .zip(&root.components)
                .all(|(left, right)| path_component_eq(self.flavor, left, right))
    }
}

impl fmt::Display for CanonicalPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

fn collect_components(
    raw: &str,
    flavor: PathFlavor,
    initial: &[String],
    separators: &[u8],
    reject_root_escape: bool,
    allow_non_ascii_windows_components: bool,
) -> Result<Vec<String>, PermissionError> {
    let mut components = initial.to_vec();
    if raw.is_empty() {
        return Ok(components);
    }
    let mut parts: Vec<&str> = raw
        .split(|ch| separators.iter().any(|sep| *sep as char == ch))
        .collect();
    while matches!(parts.last().copied(), Some("")) {
        parts.pop();
    }
    if parts.iter().any(|part| part.is_empty()) {
        return Err(PermissionError::InvalidTarget);
    }
    for part in parts {
        if part == "." {
            continue;
        }
        if part == ".." {
            if components.is_empty() {
                if reject_root_escape {
                    return Err(PermissionError::InvalidTarget);
                }
                continue;
            }
            components.pop();
            continue;
        }
        if flavor == PathFlavor::Windows {
            validate_windows_component(part, allow_non_ascii_windows_components)?;
        }
        components.push(part.to_owned());
    }
    Ok(components)
}

fn validate_windows_component(
    component: &str,
    allow_non_ascii: bool,
) -> Result<(), PermissionError> {
    if !allow_non_ascii && !component.is_ascii() {
        // Non-ASCII Windows names have ambiguous Unicode case mappings, so
        // reject guest-supplied ones instead of partially matching.
        // Trusted host bases (see `CanonicalPath::parse_absolute_trusted_base`)
        // skip only this check; every rule below still applies to them.
        return Err(PermissionError::InvalidTarget);
    }
    if component.contains(':') {
        // Alternate data streams and drive prefixes are never accepted inside
        // a normalized component.
        return Err(PermissionError::InvalidTarget);
    }
    if component.ends_with('.') || component.ends_with(' ') {
        return Err(PermissionError::InvalidTarget);
    }
    let upper = component.to_ascii_uppercase();
    let base = upper.split('.').next().unwrap_or("").trim_end_matches(' ');
    let reserved = matches!(
        base,
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if reserved {
        return Err(PermissionError::InvalidTarget);
    }
    // Reject ambiguous DOS 8.3 short-name aliases such as `FOO~1`.
    if let Some((_, rest)) = component.split_once('~')
        && rest
            .chars()
            .next()
            .is_some_and(|character| character.is_ascii_digit())
    {
        return Err(PermissionError::InvalidTarget);
    }
    Ok(())
}

/// Strips a Windows verbatim (`\\?\`) prefix from a host path string:
/// `\\?\UNC\server\share\rest` becomes `\\server\share\rest` and a plain
/// `\\?\C:\rest` becomes `C:\rest`. The `/`-separated spellings (`//?/`)
/// are normalized the same way. Any other input is returned unchanged.
///
/// This is applied only to trusted host `base` paths (see
/// [`validate_base`]): Windows `std::fs::canonicalize` yields verbatim
/// spellings, while guest-supplied selectors keep rejecting them in
/// [`CanonicalPath::parse_absolute`]. Pure lexical transform, platform
/// independent so it can be unit-tested everywhere.
///
/// The non-UNC verbatim prefixes are stripped only when the remainder is
/// drive-absolute (`[A-Za-z]:\` or `[A-Za-z]:/`), so spellings such as
/// `//?//etc`, `\\?\/etc`, `//?//`, or `\\?\/` are left untouched instead
/// of being turned into Unix `/etc` or `/` paths; [`validate_base`] then
/// rejects them as invalid bases.
fn strip_windows_verbatim_prefix_str(text: &str) -> String {
    for (verbatim, unc) in [(r"\\?\UNC\", r"\\"), ("//?/UNC/", "//")] {
        if let Some(rest) = text.strip_prefix(verbatim) {
            return format!("{unc}{rest}");
        }
    }
    for verbatim in [r"\\?\", "//?/"] {
        if let Some(rest) = text.strip_prefix(verbatim) {
            let bytes = rest.as_bytes();
            let is_drive_absolute = bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && matches!(bytes[2], b'\\' | b'/');
            if is_drive_absolute {
                return rest.to_owned();
            }
        }
    }
    text.to_owned()
}

pub(crate) fn validate_base(base: &Path) -> Result<CanonicalPath, PermissionError> {
    let Some(raw) = base.to_str() else {
        return Err(PermissionError::InvalidBase);
    };
    if raw.is_empty() || raw.contains('\0') || raw.chars().any(char::is_control) {
        return Err(PermissionError::InvalidBase);
    }
    // Canonicalized host bases on Windows carry a `\\?\` verbatim prefix
    // (`\\?\C:\...`, or `\\?\UNC\server\share\...` for network roots).
    // Strip it here -- the single funnel every permission base passes
    // through -- so ordinary drive bases validate, while UNC bases still
    // fail in `parse_absolute` (UNC selectors stay unsupported).
    let stripped = strip_windows_verbatim_prefix_str(raw);
    CanonicalPath::parse_absolute_trusted_base(&stripped).map_err(|_| PermissionError::InvalidBase)
}

/// A lexically normalized absolute virtual filesystem path.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CanonicalVfsPath {
    components: Vec<String>,
    text: String,
}

impl CanonicalVfsPath {
    /// Parses an absolute `/` VFS path.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidTarget`] for relative paths,
    /// backslashes, NUL/control characters, empty interior components, or
    /// traversal above `/`.
    pub fn parse_absolute(raw: &str) -> Result<Self, PermissionError> {
        reject_syntax_text(raw, PermissionError::InvalidTarget)?;
        if !raw.starts_with('/') || raw.starts_with("//") || raw.contains('\\') {
            return Err(PermissionError::InvalidTarget);
        }
        let components = collect_components(&raw[1..], PathFlavor::Unix, &[], b"/", true, false)?;
        let text = if components.is_empty() {
            "/".to_owned()
        } else {
            format!("/{}", components.join("/"))
        };
        Ok(Self { components, text })
    }

    /// Returns the normalized components.
    #[must_use]
    pub fn components(&self) -> &[String] {
        &self.components
    }

    /// Returns the canonical text form.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Returns whether `self` equals `root` or lies inside it by components.
    #[must_use]
    pub fn is_descendant_or_equal(&self, root: &Self) -> bool {
        self.components.len() >= root.components.len()
            && self.components[..root.components.len()] == root.components[..]
    }
}

impl fmt::Display for CanonicalVfsPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// A normalized canonical npm virtual package file ID.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CanonicalNpmPath {
    components: Vec<String>,
    text: String,
}

impl CanonicalNpmPath {
    /// Parses a canonical npm virtual file ID.
    ///
    /// # Errors
    ///
    /// Rejects leading/trailing `/`, empty, `.`, or `..` components,
    /// backslashes, and NUL/control characters.
    pub fn parse(raw: &str) -> Result<Self, PermissionError> {
        reject_syntax_text(raw, PermissionError::InvalidTarget)?;
        if raw.starts_with('/') || raw.ends_with('/') || raw.contains('\\') {
            return Err(PermissionError::InvalidTarget);
        }
        let components: Vec<&str> = raw.split('/').collect();
        if components
            .iter()
            .any(|part| part.is_empty() || *part == "." || *part == "..")
        {
            return Err(PermissionError::InvalidTarget);
        }
        let components: Vec<String> = components.into_iter().map(str::to_owned).collect();
        let text = components.join("/");
        Ok(Self { components, text })
    }

    /// Returns the normalized components.
    #[must_use]
    pub fn components(&self) -> &[String] {
        &self.components
    }

    /// Returns the canonical ID text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Returns whether `self` equals `root` or is a package subtree member.
    #[must_use]
    pub fn is_descendant_or_equal(&self, root: &Self) -> bool {
        self.components.len() >= root.components.len()
            && self.components[..root.components.len()] == root.components[..]
    }
}

impl fmt::Display for CanonicalNpmPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// Environment selector variants.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum EnvSelector {
    /// Exact normalized variable name (literal `*` is allowed in a key).
    Key(String),
    /// Anchored glob with `*` (zero or more scalars) and `?` (one scalar).
    Glob(String),
}

impl EnvSelector {
    /// Parses an env selector for the host platform.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidTarget`] for malformed kind/payload
    /// or [`PermissionError::LimitExceeded`] for an overlong glob/selector.
    pub fn parse(spec: &str) -> Result<Self, PermissionError> {
        Self::parse_for_platform(spec, Platform::host())
    }

    /// Parses an env selector for an explicit platform.
    ///
    /// On [`Platform::Windows`], non-ASCII scoped keys and patterns are
    /// rejected rather than partially matched.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidTarget`] or
    /// [`PermissionError::LimitExceeded`].
    pub fn parse_for_platform(spec: &str, platform: Platform) -> Result<Self, PermissionError> {
        let (kind, payload) = split_selector_kind(spec)?;
        match kind {
            "key" => {
                validate_env_key(payload)?;
                if platform == Platform::Windows && !payload.is_ascii() {
                    return Err(PermissionError::InvalidTarget);
                }
                Ok(Self::Key(payload.to_owned()))
            }
            "glob" => {
                validate_glob(payload)?;
                if platform == Platform::Windows && !payload.is_ascii() {
                    return Err(PermissionError::InvalidTarget);
                }
                Ok(Self::Glob(payload.to_owned()))
            }
            _ => Err(PermissionError::InvalidTarget),
        }
    }

    /// Returns the raw payload (key or glob pattern).
    #[must_use]
    pub fn payload(&self) -> &str {
        match self {
            Self::Key(value) | Self::Glob(value) => value,
        }
    }

    /// Matches an environment variable name on the host platform.
    #[must_use]
    pub fn matches(&self, name: &str) -> bool {
        self.matches_on(name, Platform::host()).unwrap_or(false)
    }

    /// Matches an environment variable name on an explicit platform.
    ///
    /// # Errors
    ///
    /// On Windows, non-ASCII selector or candidate names are rejected as an
    /// ambiguous comparison rather than partially matched.
    pub fn matches_on(&self, name: &str, platform: Platform) -> Result<bool, PermissionError> {
        if platform == Platform::Windows && !name.is_ascii() {
            return Err(PermissionError::InvalidTarget);
        }
        match self {
            Self::Key(key) => Ok(match platform {
                Platform::Unix => key == name,
                Platform::Windows => key.eq_ignore_ascii_case(name),
            }),
            Self::Glob(pattern) => Ok(glob_match_scalars(
                pattern,
                name,
                platform == Platform::Windows,
            )),
        }
    }
}

fn validate_env_key(key: &str) -> Result<(), PermissionError> {
    if key.is_empty()
        || key.len() > MAX_SELECTOR_BYTES
        || key.contains('=')
        || key.contains('\0')
        || key.chars().any(char::is_control)
    {
        return Err(PermissionError::InvalidTarget);
    }
    Ok(())
}

fn validate_glob(pattern: &str) -> Result<(), PermissionError> {
    if pattern.is_empty()
        || pattern.contains('=')
        || pattern.contains('\0')
        || pattern.chars().any(char::is_control)
    {
        return Err(PermissionError::InvalidTarget);
    }
    if pattern.chars().count() > MAX_GLOB_SCALARS {
        return Err(PermissionError::LimitExceeded);
    }
    Ok(())
}

/// Non-backtracking linear glob matcher supporting only `*` and `?`.
///
/// `*` matches zero or more Unicode scalars; `?` matches exactly one scalar.
/// All other characters are literals. Windows comparison is ASCII
/// case-insensitive and is only called with ASCII inputs.
fn glob_match_scalars(pattern: &str, text: &str, ascii_case_insensitive: bool) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let eq = |left: char, right: char| {
        if ascii_case_insensitive {
            left.eq_ignore_ascii_case(&right)
        } else {
            left == right
        }
    };
    let mut pi = 0usize;
    let mut ti = 0usize;
    let mut star: Option<usize> = None;
    let mut star_text = 0usize;
    while ti < text.len() {
        if pi < pattern.len()
            && (pattern[pi] == '?' || (pattern[pi] != '*' && eq(pattern[pi], text[ti])))
        {
            pi += 1;
            ti += 1;
        } else if pi < pattern.len() && pattern[pi] == '*' {
            star = Some(pi);
            pi += 1;
            star_text = ti;
        } else if let Some(star_index) = star {
            pi = star_index + 1;
            star_text += 1;
            ti = star_text;
        } else {
            return false;
        }
    }
    while pi < pattern.len() && pattern[pi] == '*' {
        pi += 1;
    }
    pi == pattern.len()
}

impl fmt::Display for EnvSelector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Key(key) => write!(f, "key:{key}"),
            Self::Glob(pattern) => write!(f, "glob:{pattern}"),
        }
    }
}

/// Filesystem selector variants. Namespace is encoded by the variant so a
/// host selector can never match a VFS or npm target.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FsSelector {
    /// Exact host filesystem path.
    Path(CanonicalPath),
    /// Host directory root plus descendants by component.
    Tree(CanonicalPath),
    /// Exact absolute VFS path.
    VPath(CanonicalVfsPath),
    /// VFS directory root plus descendants by component.
    VTree(CanonicalVfsPath),
    /// Exact canonical npm virtual package file ID.
    Npm(CanonicalNpmPath),
    /// Canonical npm package subtree.
    NpmTree(CanonicalNpmPath),
}

impl FsSelector {
    /// Parses a filesystem selector relative to `base`.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidBase`] or
    /// [`PermissionError::InvalidTarget`].
    pub fn parse(spec: &str, base: &Path) -> Result<Self, PermissionError> {
        validate_base(base)?;
        let (kind, payload) = split_selector_kind(spec)?;
        match kind {
            "path" => Ok(Self::Path(CanonicalPath::resolve(payload, base)?)),
            "tree" => Ok(Self::Tree(CanonicalPath::resolve(payload, base)?)),
            "vpath" => Ok(Self::VPath(CanonicalVfsPath::parse_absolute(payload)?)),
            "vtree" => Ok(Self::VTree(CanonicalVfsPath::parse_absolute(payload)?)),
            "npm" => Ok(Self::Npm(CanonicalNpmPath::parse(payload)?)),
            "npm-tree" => Ok(Self::NpmTree(CanonicalNpmPath::parse(payload)?)),
            _ => Err(PermissionError::InvalidTarget),
        }
    }
}

impl fmt::Display for FsSelector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Path(path) => write!(f, "path:{path}"),
            Self::Tree(path) => write!(f, "tree:{path}"),
            Self::VPath(path) => write!(f, "vpath:{path}"),
            Self::VTree(path) => write!(f, "vtree:{path}"),
            Self::Npm(path) => write!(f, "npm:{path}"),
            Self::NpmTree(path) => write!(f, "npm-tree:{path}"),
        }
    }
}

/// A validated DNS name, wildcard one-label suffix, or IP literal.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum HostPattern {
    /// Exact normalized lowercase ASCII DNS name.
    Exact(String),
    /// Leading `*.` wildcard suffix: matches exactly one extra nonempty label.
    Wildcard(String),
    /// Exact IPv4 or IPv6 address.
    Ip(IpAddr),
}

impl HostPattern {
    /// Returns the canonical pattern payload (without selector kind).
    #[must_use]
    pub fn display_name(&self) -> String {
        match self {
            Self::Exact(name) => name.clone(),
            Self::Wildcard(suffix) => format!("*.{suffix}"),
            Self::Ip(ip) => ip.to_string(),
        }
    }

    /// Returns the canonical host-selector payload (bracketing IPv6).
    #[must_use]
    pub fn display_host(&self) -> String {
        match self {
            Self::Ip(IpAddr::V6(ip)) => format!("[{ip}]"),
            other => other.display_name(),
        }
    }

    /// Returns whether this pattern matches a normalized DNS name.
    #[must_use]
    pub fn matches_name(&self, candidate: &str) -> bool {
        let candidate = candidate.trim_end_matches('.').to_ascii_lowercase();
        match self {
            Self::Exact(name) => candidate == *name,
            Self::Wildcard(suffix) => {
                if candidate == *suffix {
                    return false;
                }
                let Some(prefix) = candidate.strip_suffix(suffix) else {
                    return false;
                };
                let Some(prefix) = prefix.strip_suffix('.') else {
                    return false;
                };
                !prefix.is_empty() && !prefix.contains('.')
            }
            Self::Ip(_) => false,
        }
    }

    /// Returns whether this pattern matches an IP address.
    #[must_use]
    pub fn matches_ip(&self, candidate: IpAddr) -> bool {
        match self {
            Self::Ip(ip) => normalize_ip_for_match(*ip) == normalize_ip_for_match(candidate),
            Self::Exact(_) | Self::Wildcard(_) => false,
        }
    }
}

impl fmt::Display for HostPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display_name())
    }
}

/// Network selector variants.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum NetSelector {
    /// DNS question owner (or reverse-question IP).
    Name(HostPattern),
    /// Logical endpoint host/IP with optional port.
    Host {
        /// Normalized host pattern.
        host: HostPattern,
        /// Optional port.
        port: Option<u16>,
    },
    /// Canonical CIDR network, without port.
    Cidr {
        /// Masked network address.
        network: IpAddr,
        /// Prefix length.
        prefix: u8,
    },
    /// Exact absolute local socket path or canonical pipe.
    Ipc(String),
}

impl NetSelector {
    /// Parses a network selector (port 0 rejected without verb context).
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidTarget`].
    pub fn parse(spec: &str) -> Result<Self, PermissionError> {
        Self::parse_with(spec, false)
    }

    /// Parses a network selector for a concrete verb set.
    ///
    /// Port `0` is accepted only when every verb is `listen` or `accept`, and
    /// selector kinds are checked against every verb.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidTarget`] or
    /// [`PermissionError::InvalidCombination`].
    pub fn parse_for_verbs(spec: &str, verbs: &[Verb]) -> Result<Self, PermissionError> {
        let allow_ephemeral = !verbs.is_empty()
            && verbs
                .iter()
                .all(|verb| matches!(verb, Verb::Net(NetVerb::Listen | NetVerb::Accept)));
        let selector = Self::parse_with(spec, allow_ephemeral)?;
        Selector::Net(selector.clone()).validate_for_verbs(verbs)?;
        Ok(selector)
    }

    /// Parses a network selector, optionally allowing port `0` for explicit
    /// ephemeral listen/accept grants.
    fn parse_with(spec: &str, allow_ephemeral: bool) -> Result<Self, PermissionError> {
        let (kind, payload) = split_selector_kind(spec)?;
        match kind {
            "name" => Ok(Self::Name(parse_name_pattern(payload)?)),
            "host" => {
                let (host, port) = parse_host_and_port(payload, allow_ephemeral)?;
                Ok(Self::Host { host, port })
            }
            "cidr" => {
                let (network, prefix) = parse_cidr(payload)?;
                Ok(Self::Cidr { network, prefix })
            }
            "ipc" => Ok(Self::Ipc(parse_ipc_path(payload)?)),
            _ => Err(PermissionError::InvalidTarget),
        }
    }
}

fn parse_name_pattern(payload: &str) -> Result<HostPattern, PermissionError> {
    reject_syntax_text(payload, PermissionError::InvalidTarget)?;
    if payload.starts_with('[') || payload.ends_with(']') {
        let Some(inner) = payload
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        else {
            return Err(PermissionError::InvalidTarget);
        };
        if inner.contains('%') {
            return Err(PermissionError::InvalidTarget);
        }
        let ip: Ipv6Addr = inner.parse().map_err(|_| PermissionError::InvalidTarget)?;
        return Ok(HostPattern::Ip(IpAddr::V6(ip)));
    }
    parse_host_pattern(payload, true, true)
}

fn parse_host_and_port(
    payload: &str,
    allow_ephemeral: bool,
) -> Result<(HostPattern, Option<u16>), PermissionError> {
    reject_syntax_text(payload, PermissionError::InvalidTarget)?;
    if payload.starts_with('[') {
        let Some(end) = payload.find(']') else {
            return Err(PermissionError::InvalidTarget);
        };
        let inner = &payload[1..end];
        if inner.is_empty() || inner.contains('%') || inner.contains('[') {
            return Err(PermissionError::InvalidTarget);
        }
        let ip: Ipv6Addr = inner.parse().map_err(|_| PermissionError::InvalidTarget)?;
        let rest = &payload[end + 1..];
        let port = if rest.is_empty() {
            None
        } else {
            let Some(port_text) = rest.strip_prefix(':') else {
                return Err(PermissionError::InvalidTarget);
            };
            Some(parse_port(port_text, allow_ephemeral)?)
        };
        return Ok((HostPattern::Ip(IpAddr::V6(ip)), port));
    }
    let colon_count = payload.bytes().filter(|byte| *byte == b':').count();
    match colon_count {
        0 => {
            let host = parse_host_pattern(payload, true, false)?;
            Ok((host, None))
        }
        1 => {
            let (host_text, port_text) = payload
                .split_once(':')
                .ok_or(PermissionError::InvalidTarget)?;
            let host = parse_host_pattern(host_text, true, false)?;
            let port = parse_port(port_text, allow_ephemeral)?;
            Ok((host, Some(port)))
        }
        _ => Err(PermissionError::InvalidTarget),
    }
}

fn parse_port(raw: &str, allow_zero: bool) -> Result<u16, PermissionError> {
    if raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(PermissionError::InvalidTarget);
    }
    if raw.len() > 1 && raw.starts_with('0') {
        return Err(PermissionError::InvalidTarget);
    }
    let value: u32 = raw.parse().map_err(|_| PermissionError::InvalidTarget)?;
    if value > u32::from(u16::MAX) {
        return Err(PermissionError::InvalidTarget);
    }
    if value == 0 && !allow_zero {
        return Err(PermissionError::InvalidTarget);
    }
    Ok(value as u16)
}

fn parse_host_pattern(
    raw: &str,
    allow_wildcard: bool,
    allow_unbracketed_ipv6: bool,
) -> Result<HostPattern, PermissionError> {
    reject_syntax_text(raw, PermissionError::InvalidTarget)?;
    if raw.contains('%') {
        // Reject zone identifiers.
        return Err(PermissionError::InvalidTarget);
    }
    if raw.contains('*') {
        if !allow_wildcard {
            return Err(PermissionError::InvalidTarget);
        }
        let Some(suffix) = raw.strip_prefix("*.") else {
            return Err(PermissionError::InvalidTarget);
        };
        if suffix.contains('*') {
            return Err(PermissionError::InvalidTarget);
        }
        let normalized = normalize_dns_name(suffix)?;
        return Ok(HostPattern::Wildcard(normalized));
    }
    if raw.contains(':') && !allow_unbracketed_ipv6 {
        return Err(PermissionError::InvalidTarget);
    }
    if raw.bytes().any(|byte| !byte.is_ascii()) {
        return Err(PermissionError::InvalidTarget);
    }
    if let Ok(ip) = raw.parse::<IpAddr>() {
        return Ok(HostPattern::Ip(ip));
    }
    if raw
        .bytes()
        .all(|byte| byte.is_ascii_digit() || byte == b'.')
    {
        // A numeric-looking name that did not parse as IPv4 is ambiguous.
        return Err(PermissionError::InvalidTarget);
    }
    if raw.contains(':') {
        return Err(PermissionError::InvalidTarget);
    }
    Ok(HostPattern::Exact(normalize_dns_name(raw)?))
}

fn normalize_dns_name(raw: &str) -> Result<String, PermissionError> {
    reject_syntax_text(raw, PermissionError::InvalidTarget)?;
    if !raw.is_ascii() {
        return Err(PermissionError::InvalidTarget);
    }
    let mut name = raw.as_bytes();
    if name.last() == Some(&b'.') {
        name = &name[..name.len() - 1];
    }
    if name.is_empty() || name.last() == Some(&b'.') {
        return Err(PermissionError::InvalidTarget);
    }
    if name.len() > 253 {
        return Err(PermissionError::InvalidTarget);
    }
    let mut labels = Vec::new();
    for label in name.split(|byte| *byte == b'.') {
        if label.is_empty() || label.len() > 63 {
            return Err(PermissionError::InvalidTarget);
        }
        if label.first() == Some(&b'-') || label.last() == Some(&b'-') {
            return Err(PermissionError::InvalidTarget);
        }
        if !label
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
        {
            return Err(PermissionError::InvalidTarget);
        }
        labels.push(String::from_utf8(label.to_ascii_lowercase()).expect("ASCII"));
    }
    if labels
        .last()
        .is_some_and(|label| label.bytes().all(|byte| byte.is_ascii_digit()))
    {
        // Reject malformed/ambiguous numeric final labels.
        return Err(PermissionError::InvalidTarget);
    }
    Ok(labels.join("."))
}

fn parse_cidr(payload: &str) -> Result<(IpAddr, u8), PermissionError> {
    reject_syntax_text(payload, PermissionError::InvalidTarget)?;
    if payload.contains('%')
        || payload.contains('[')
        || payload.contains(']')
        || payload.chars().any(char::is_whitespace)
    {
        return Err(PermissionError::InvalidTarget);
    }
    let Some((addr_text, prefix_text)) = payload.split_once('/') else {
        return Err(PermissionError::InvalidTarget);
    };
    if prefix_text.contains('/') {
        return Err(PermissionError::InvalidTarget);
    }
    let addr: IpAddr = addr_text
        .parse()
        .map_err(|_| PermissionError::InvalidTarget)?;
    let max_prefix = if addr.is_ipv4() { 32 } else { 128 };
    if prefix_text.is_empty() || !prefix_text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(PermissionError::InvalidTarget);
    }
    if prefix_text.len() > 1 && prefix_text.starts_with('0') {
        return Err(PermissionError::InvalidTarget);
    }
    let prefix: u8 = prefix_text
        .parse()
        .map_err(|_| PermissionError::InvalidTarget)?;
    if prefix > max_prefix {
        return Err(PermissionError::InvalidTarget);
    }
    let (addr, prefix) = match addr {
        IpAddr::V6(v6) if v6.to_ipv4_mapped().is_some() && prefix >= 96 => {
            let v4 = v6.to_ipv4_mapped().expect("checked");
            (IpAddr::V4(v4), prefix - 96)
        }
        other => (other, prefix),
    };
    Ok((mask_address(addr, prefix), prefix))
}

fn mask_address(addr: IpAddr, prefix: u8) -> IpAddr {
    match addr {
        IpAddr::V4(v4) => {
            let bits = u32::from(v4);
            let mask = if prefix == 0 {
                0
            } else {
                u32::MAX << (32 - u32::from(prefix))
            };
            IpAddr::V4(Ipv4Addr::from(bits & mask))
        }
        IpAddr::V6(v6) => {
            let bits = u128::from(v6);
            let mask = if prefix == 0 {
                0
            } else {
                u128::MAX << (128 - u32::from(prefix))
            };
            IpAddr::V6(Ipv6Addr::from(bits & mask))
        }
    }
}

pub(crate) fn normalize_ip_for_match(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(v6),
        },
        other => other,
    }
}

fn v4_cidr_contains(network: Ipv4Addr, prefix: u8, candidate: Ipv4Addr) -> bool {
    let net = u32::from(network);
    let addr = u32::from(candidate);
    let mask = if prefix == 0 {
        0
    } else if prefix >= 32 {
        u32::MAX
    } else {
        u32::MAX << (32 - u32::from(prefix))
    };
    (net & mask) == (addr & mask)
}

fn v6_cidr_contains(network: Ipv6Addr, prefix: u8, candidate: Ipv6Addr) -> bool {
    let net = u128::from(network);
    let addr = u128::from(candidate);
    let mask = if prefix == 0 {
        0
    } else if prefix >= 128 {
        u128::MAX
    } else {
        u128::MAX << (128 - u32::from(prefix))
    };
    (net & mask) == (addr & mask)
}

pub(crate) fn cidr_contains(network: IpAddr, prefix: u8, candidate: IpAddr) -> bool {
    match network {
        IpAddr::V4(net) => match candidate {
            IpAddr::V4(addr) => v4_cidr_contains(net, prefix, addr),
            IpAddr::V6(addr) => addr
                .to_ipv4_mapped()
                .is_some_and(|mapped| v4_cidr_contains(net, prefix, mapped)),
        },
        IpAddr::V6(net) => {
            // Check IPv4 candidates through their IPv4-mapped IPv6 form so
            // broad IPv6 denies such as `::/0` and `::ffff:0:0/80` also match
            // IPv4 traffic consistently.
            let candidate_v6 = match candidate {
                IpAddr::V6(addr) => Some(addr),
                IpAddr::V4(addr) => Some(addr.to_ipv6_mapped()),
            };
            candidate_v6.is_some_and(|addr| v6_cidr_contains(net, prefix, addr))
        }
    }
}

const WINDOWS_PIPE_PREFIX: &str = r"\\.\pipe\";

fn is_windows_pipe(path: &str) -> bool {
    path.len() >= WINDOWS_PIPE_PREFIX.len()
        && path.as_bytes()[..WINDOWS_PIPE_PREFIX.len()]
            .eq_ignore_ascii_case(WINDOWS_PIPE_PREFIX.as_bytes())
}

fn ipc_paths_match(left: &str, right: &str) -> bool {
    if is_windows_pipe(left) && is_windows_pipe(right) {
        left.eq_ignore_ascii_case(right)
    } else {
        left == right
    }
}

fn parse_ipc_path(raw: &str) -> Result<String, PermissionError> {
    reject_syntax_text(raw, PermissionError::InvalidTarget)?;
    if is_windows_pipe(raw) {
        let name = &raw[WINDOWS_PIPE_PREFIX.len()..];
        if name.is_empty()
            || !name.is_ascii()
            || name == "."
            || name == ".."
            || name.contains('\\')
            || name.contains('/')
        {
            return Err(PermissionError::InvalidTarget);
        }
        return Ok(format!("{WINDOWS_PIPE_PREFIX}{name}"));
    }
    if raw.starts_with('/') {
        let path = CanonicalPath::parse_absolute(raw)?;
        if path.flavor() != PathFlavor::Unix {
            return Err(PermissionError::InvalidTarget);
        }
        return Ok(path.as_str().to_owned());
    }
    Err(PermissionError::InvalidTarget)
}

impl fmt::Display for NetSelector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Name(pattern) => write!(f, "name:{}", pattern.display_name()),
            Self::Host { host, port } => {
                write!(f, "host:{}", host.display_host())?;
                if let Some(port) = port {
                    write!(f, ":{port}")?;
                }
                Ok(())
            }
            Self::Cidr { network, prefix } => write!(f, "cidr:{network}/{prefix}"),
            Self::Ipc(path) => write!(f, "ipc:{path}"),
        }
    }
}

/// Run selector variants.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum RunSelector {
    /// Absolute resolved executable path.
    Bin(CanonicalPath),
    /// Positive process identifier.
    Pid(u32),
    /// Worker entry kind.
    Entry(EntryKind),
}

impl RunSelector {
    /// Parses a run selector relative to `base`.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidBase`] or
    /// [`PermissionError::InvalidTarget`].
    pub fn parse(spec: &str, base: &Path) -> Result<Self, PermissionError> {
        let base = validate_base(base)?;
        let (kind, payload) = split_selector_kind(spec)?;
        match kind {
            "bin" => {
                let path = CanonicalPath::parse_absolute(payload)?;
                if path.flavor() != base.flavor() {
                    return Err(PermissionError::InvalidTarget);
                }
                Ok(Self::Bin(path))
            }
            "pid" => Ok(Self::Pid(parse_positive_pid(payload)?)),
            "entry" => Ok(Self::Entry(EntryKind::parse(payload)?)),
            _ => Err(PermissionError::InvalidTarget),
        }
    }
}

fn parse_positive_pid(raw: &str) -> Result<u32, PermissionError> {
    reject_syntax_text(raw, PermissionError::InvalidTarget)?;
    if !raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(PermissionError::InvalidTarget);
    }
    if raw == "0" || (raw.len() > 1 && raw.starts_with('0')) {
        return Err(PermissionError::InvalidTarget);
    }
    raw.parse::<u32>()
        .map_err(|_| PermissionError::InvalidTarget)
        .and_then(|pid| {
            if pid == 0 {
                Err(PermissionError::InvalidTarget)
            } else {
                Ok(pid)
            }
        })
}

impl fmt::Display for RunSelector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bin(path) => write!(f, "bin:{path}"),
            Self::Pid(pid) => write!(f, "pid:{pid}"),
            Self::Entry(entry) => write!(f, "entry:{}", entry.as_str()),
        }
    }
}

/// FFI selector variants.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FfiSelector {
    /// Absolute library image path.
    Lib(CanonicalPath),
    /// Process-self or unscoped raw image.
    Image(Image),
}

impl FfiSelector {
    /// Parses an FFI selector relative to `base`.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidBase`] or
    /// [`PermissionError::InvalidTarget`].
    pub fn parse(spec: &str, base: &Path) -> Result<Self, PermissionError> {
        let base = validate_base(base)?;
        let (kind, payload) = split_selector_kind(spec)?;
        match kind {
            "lib" => {
                let path = CanonicalPath::parse_absolute(payload)?;
                if path.flavor() != base.flavor() {
                    return Err(PermissionError::InvalidTarget);
                }
                Ok(Self::Lib(path))
            }
            "image" => match payload {
                "self" => Ok(Self::Image(Image::SelfImage)),
                "raw" => Ok(Self::Image(Image::Raw)),
                _ => Err(PermissionError::InvalidTarget),
            },
            _ => Err(PermissionError::InvalidTarget),
        }
    }
}

impl fmt::Display for FfiSelector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Lib(path) => write!(f, "lib:{path}"),
            Self::Image(Image::SelfImage) => f.write_str("image:self"),
            Self::Image(Image::Raw) => f.write_str("image:raw"),
            Self::Image(Image::Library) => f.write_str("image:library"),
        }
    }
}

/// Native addon selector variants.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum NativeSelector {
    /// Local `.node` addon path.
    Addon(CanonicalPath),
}

impl NativeSelector {
    /// Parses a native selector relative to `base`.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidBase`] or
    /// [`PermissionError::InvalidTarget`].
    pub fn parse(spec: &str, base: &Path) -> Result<Self, PermissionError> {
        validate_base(base)?;
        let (kind, payload) = split_selector_kind(spec)?;
        if kind != "addon" {
            return Err(PermissionError::InvalidTarget);
        }
        let path = CanonicalPath::resolve(payload, base)?;
        validate_addon_path(&path)?;
        Ok(Self::Addon(path))
    }
}

fn validate_addon_path(path: &CanonicalPath) -> Result<(), PermissionError> {
    let last = path
        .components()
        .last()
        .ok_or(PermissionError::InvalidTarget)?;
    if !last.to_ascii_lowercase().ends_with(".node") || last.len() <= 5 {
        return Err(PermissionError::InvalidTarget);
    }
    Ok(())
}

impl fmt::Display for NativeSelector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Addon(path) => write!(f, "addon:{path}"),
        }
    }
}

/// System selector variants.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SysSelector {
    /// Registered resource class.
    Resource(SysResource),
    /// Canonical host module specifier and export name.
    Op {
        /// Registered host module specifier.
        specifier: String,
        /// Export name.
        export: String,
    },
}

impl SysSelector {
    /// Parses a system selector.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidTarget`] for unknown resources or a
    /// malformed `specifier#export` pair.
    pub fn parse(spec: &str) -> Result<Self, PermissionError> {
        let (kind, payload) = split_selector_kind(spec)?;
        match kind {
            "resource" => Ok(Self::Resource(SysResource::parse(payload)?)),
            "op" => {
                let Some((specifier, export)) = payload.rsplit_once('#') else {
                    return Err(PermissionError::InvalidTarget);
                };
                if specifier.is_empty() || export.is_empty() {
                    return Err(PermissionError::InvalidTarget);
                }
                crate::host::validate_host_specifier(specifier)
                    .map_err(|_| PermissionError::InvalidTarget)?;
                validate_host_export(specifier, export)?;
                Ok(Self::Op {
                    specifier: specifier.to_owned(),
                    export: export.to_owned(),
                })
            }
            _ => Err(PermissionError::InvalidTarget),
        }
    }
}

fn validate_host_export(specifier: &str, export: &str) -> Result<(), PermissionError> {
    if export.is_empty()
        || export.contains('#')
        || export.contains('\0')
        || export
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err(PermissionError::InvalidTarget);
    }
    crate::host::validate_host_op_name(specifier, export)
        .map_err(|_| PermissionError::InvalidTarget)
}

impl fmt::Display for SysSelector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Resource(resource) => write!(f, "resource:{}", resource.as_str()),
            Self::Op { specifier, export } => write!(f, "op:{specifier}#{export}"),
        }
    }
}

/// A parsed selector for one domain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selector {
    /// Environment selector.
    Env(EnvSelector),
    /// Filesystem selector.
    Fs(FsSelector),
    /// Network selector.
    Net(NetSelector),
    /// Run selector.
    Run(RunSelector),
    /// FFI selector.
    Ffi(FfiSelector),
    /// Native addon selector.
    Native(NativeSelector),
    /// System selector.
    Sys(SysSelector),
}

impl Selector {
    /// Parses a selector for `domain` relative to `base`.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidBase`], [`PermissionError::InvalidTarget`],
    /// or [`PermissionError::LimitExceeded`].
    pub fn parse(
        domain: PermissionDomain,
        spec: &str,
        base: &Path,
    ) -> Result<Self, PermissionError> {
        validate_base(base)?;
        validate_selector_text(spec)?;
        match domain {
            PermissionDomain::Fs => Ok(Self::Fs(FsSelector::parse(spec, base)?)),
            PermissionDomain::Env => Ok(Self::Env(EnvSelector::parse(spec)?)),
            PermissionDomain::Net => Ok(Self::Net(NetSelector::parse(spec)?)),
            PermissionDomain::Run => Ok(Self::Run(RunSelector::parse(spec, base)?)),
            PermissionDomain::Ffi => Ok(Self::Ffi(FfiSelector::parse(spec, base)?)),
            PermissionDomain::Native => Ok(Self::Native(NativeSelector::parse(spec, base)?)),
            PermissionDomain::Sys => Ok(Self::Sys(SysSelector::parse(spec)?)),
        }
    }

    /// Parses a selector for `domain` and validates it against every verb.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidBase`], [`PermissionError::InvalidTarget`],
    /// [`PermissionError::InvalidCombination`], or [`PermissionError::LimitExceeded`].
    pub fn parse_for_verbs(
        domain: PermissionDomain,
        spec: &str,
        base: &Path,
        verbs: &[Verb],
    ) -> Result<Self, PermissionError> {
        validate_base(base)?;
        validate_selector_text(spec)?;
        let selector = match domain {
            PermissionDomain::Fs => Self::Fs(FsSelector::parse(spec, base)?),
            PermissionDomain::Env => Self::Env(EnvSelector::parse(spec)?),
            PermissionDomain::Net => {
                let allow_ephemeral = !verbs.is_empty()
                    && verbs
                        .iter()
                        .all(|verb| matches!(verb, Verb::Net(NetVerb::Listen | NetVerb::Accept)));
                Self::Net(NetSelector::parse_with(spec, allow_ephemeral)?)
            }
            PermissionDomain::Run => Self::Run(RunSelector::parse(spec, base)?),
            PermissionDomain::Ffi => Self::Ffi(FfiSelector::parse(spec, base)?),
            PermissionDomain::Native => Self::Native(NativeSelector::parse(spec, base)?),
            PermissionDomain::Sys => Self::Sys(SysSelector::parse(spec)?),
        };
        selector.validate_for_verbs(verbs)?;
        Ok(selector)
    }

    /// Returns the domain of this selector.
    #[must_use]
    pub const fn domain(&self) -> PermissionDomain {
        match self {
            Self::Env(_) => PermissionDomain::Env,
            Self::Fs(_) => PermissionDomain::Fs,
            Self::Net(_) => PermissionDomain::Net,
            Self::Run(_) => PermissionDomain::Run,
            Self::Ffi(_) => PermissionDomain::Ffi,
            Self::Native(_) => PermissionDomain::Native,
            Self::Sys(_) => PermissionDomain::Sys,
        }
    }

    /// Validates that host path selectors use the path flavor expected on
    /// `platform`.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidTarget`] when a host path selector's
    /// flavor does not match `platform`.
    pub fn validate_for_platform(&self, platform: Platform) -> Result<(), PermissionError> {
        let expected = platform.path_flavor();
        let flavor = match self {
            Self::Fs(FsSelector::Path(path) | FsSelector::Tree(path))
            | Self::Run(RunSelector::Bin(path))
            | Self::Ffi(FfiSelector::Lib(path))
            | Self::Native(NativeSelector::Addon(path)) => Some(path.flavor()),
            _ => None,
        };
        if flavor.is_some_and(|flavor| flavor != expected) {
            return Err(PermissionError::InvalidTarget);
        }
        Ok(())
    }

    /// Validates that this selector kind is legal for every verb in `verbs`.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidCombination`] when the selector kind
    /// and verb set are incompatible.
    pub fn validate_for_verbs(&self, verbs: &[Verb]) -> Result<(), PermissionError> {
        for verb in verbs {
            if verb.domain() != self.domain() {
                return Err(PermissionError::InvalidVerb);
            }
            let valid = match (self, verb) {
                (Self::Fs(_), Verb::Fs(_)) => true,
                (Self::Env(_), Verb::Env(_)) => true,
                (Self::Net(selector), Verb::Net(net_verb)) => match net_verb {
                    NetVerb::Dns => matches!(selector, NetSelector::Name(_)),
                    NetVerb::Ipc => matches!(selector, NetSelector::Ipc(_)),
                    NetVerb::Connect
                    | NetVerb::Listen
                    | NetVerb::Accept
                    | NetVerb::Send
                    | NetVerb::Receive => {
                        matches!(
                            selector,
                            NetSelector::Host { .. } | NetSelector::Cidr { .. }
                        )
                    }
                },
                (Self::Run(selector), Verb::Run(run_verb)) => match run_verb {
                    RunVerb::Spawn | RunVerb::Shell => matches!(selector, RunSelector::Bin(_)),
                    RunVerb::Kill => matches!(selector, RunSelector::Pid(_)),
                    RunVerb::Worker => matches!(selector, RunSelector::Entry(_)),
                },
                (Self::Ffi(selector), Verb::Ffi(ffi_verb)) => match ffi_verb {
                    super::types::FfiVerb::Callback | super::types::FfiVerb::Memory => {
                        matches!(selector, FfiSelector::Image(Image::Raw))
                    }
                    super::types::FfiVerb::Open
                    | super::types::FfiVerb::Symbol
                    | super::types::FfiVerb::Call => true,
                },
                (Self::Native(_), Verb::Native(super::types::NativeVerb::Load)) => true,
                (Self::Sys(selector), Verb::Sys(sys_verb)) => match sys_verb {
                    SysVerb::Host => matches!(selector, SysSelector::Op { .. }),
                    SysVerb::Vm => matches!(
                        selector,
                        SysSelector::Resource(SysResource::Context | SysResource::Eval)
                    ),
                    SysVerb::Stdin | SysVerb::Stdout | SysVerb::Stderr => {
                        matches!(selector, SysSelector::Resource(SysResource::Stdio))
                    }
                    SysVerb::Read | SysVerb::Write | SysVerb::Control => {
                        matches!(selector, SysSelector::Resource(_))
                    }
                },
                _ => false,
            };
            if !valid {
                return Err(PermissionError::InvalidCombination);
            }
            if let Self::Net(NetSelector::Host { port: Some(0), .. }) = self
                && !matches!(verb, Verb::Net(NetVerb::Listen | NetVerb::Accept))
            {
                return Err(PermissionError::InvalidCombination);
            }
        }
        Ok(())
    }
}

impl fmt::Display for Selector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Env(selector) => selector.fmt(f),
            Self::Fs(selector) => selector.fmt(f),
            Self::Net(selector) => selector.fmt(f),
            Self::Run(selector) => selector.fmt(f),
            Self::Ffi(selector) => selector.fmt(f),
            Self::Native(selector) => selector.fmt(f),
            Self::Sys(selector) => selector.fmt(f),
        }
    }
}

// ---------------------------------------------------------------------------
// Concrete event candidates and matching
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NetHost {
    Name(String),
    Ip(IpAddr),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FsCandidate {
    pub(crate) namespace: Namespace,
    pub(crate) host: Option<CanonicalPath>,
    pub(crate) virtual_path: Option<CanonicalVfsPath>,
    pub(crate) npm_path: Option<CanonicalNpmPath>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EnvCandidate {
    pub(crate) key: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NetCandidate {
    pub(crate) verb: NetVerb,
    pub(crate) host: Option<NetHost>,
    pub(crate) ip: Option<IpAddr>,
    pub(crate) port: Option<u16>,
    pub(crate) ipc_path: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RunCandidate {
    pub(crate) verb: RunVerb,
    pub(crate) executable: Option<CanonicalPath>,
    pub(crate) pid: Option<u32>,
    pub(crate) entry: Option<EntryKind>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FfiCandidate {
    pub(crate) verb: super::types::FfiVerb,
    pub(crate) image: Image,
    pub(crate) path: Option<CanonicalPath>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NativeCandidate {
    pub(crate) path: CanonicalPath,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SysCandidate {
    pub(crate) verb: SysVerb,
    pub(crate) resource: Option<SysResource>,
    pub(crate) module: Option<String>,
    pub(crate) export: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Candidate {
    Fs(FsCandidate),
    Env(EnvCandidate),
    Net(NetCandidate),
    Run(RunCandidate),
    Ffi(FfiCandidate),
    Native(NativeCandidate),
    Sys(SysCandidate),
}

impl Candidate {
    pub(crate) fn domain(&self) -> PermissionDomain {
        match self {
            Self::Fs(_) => PermissionDomain::Fs,
            Self::Env(_) => PermissionDomain::Env,
            Self::Net(_) => PermissionDomain::Net,
            Self::Run(_) => PermissionDomain::Run,
            Self::Ffi(_) => PermissionDomain::Ffi,
            Self::Native(_) => PermissionDomain::Native,
            Self::Sys(_) => PermissionDomain::Sys,
        }
    }
}

fn normalize_event_host(raw: &str) -> Result<NetHost, PermissionError> {
    reject_syntax_text(raw, PermissionError::InvalidEvent)?;
    if raw.starts_with('[') {
        let Some(inner) = raw
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        else {
            return Err(PermissionError::InvalidEvent);
        };
        if inner.contains('%') {
            return Err(PermissionError::InvalidEvent);
        }
        let ip: Ipv6Addr = inner.parse().map_err(|_| PermissionError::InvalidEvent)?;
        return Ok(NetHost::Ip(IpAddr::V6(ip)));
    }
    if raw.contains('%') {
        return Err(PermissionError::InvalidEvent);
    }
    if let Ok(ip) = raw.parse::<IpAddr>() {
        return Ok(NetHost::Ip(ip));
    }
    Ok(NetHost::Name(
        normalize_dns_name(raw).map_err(|_| PermissionError::InvalidEvent)?,
    ))
}

fn parse_host_event_path(raw: &str, platform: Platform) -> Result<CanonicalPath, PermissionError> {
    if contains_parent_segment(raw) {
        return Err(PermissionError::InvalidEvent);
    }
    let path = CanonicalPath::parse_absolute(raw).map_err(|_| PermissionError::InvalidEvent)?;
    if platform == Platform::Windows && path.flavor() != PathFlavor::Windows {
        // On Windows a slash-rooted host path cannot be matched against
        // Windows drive/tree denies; reject it rather than let it bypass them.
        return Err(PermissionError::InvalidEvent);
    }
    Ok(path)
}

fn resolve_event_ip(
    parsed_host: &Option<NetHost>,
    ip: Option<IpAddr>,
) -> Result<Option<IpAddr>, PermissionError> {
    let host_ip = parsed_host.as_ref().and_then(|host| match host {
        NetHost::Ip(ip) => Some(*ip),
        NetHost::Name(_) => None,
    });
    if let (Some(host_ip), Some(ip)) = (host_ip, ip)
        && normalize_ip_for_match(host_ip) != normalize_ip_for_match(ip)
    {
        return Err(PermissionError::InvalidEvent);
    }
    Ok(ip
        .map(normalize_ip_for_match)
        .or_else(|| host_ip.map(normalize_ip_for_match)))
}

pub(crate) fn candidate_from_event(
    event: &PermissionEvent,
    platform: Platform,
) -> Result<Candidate, PermissionError> {
    match &event.detail {
        PermissionDetail::Fs {
            namespace, path, ..
        } => {
            reject_syntax_text(path, PermissionError::InvalidEvent)?;
            match namespace {
                Namespace::Host => Ok(Candidate::Fs(FsCandidate {
                    namespace: *namespace,
                    host: Some(parse_host_event_path(path, platform)?),
                    virtual_path: None,
                    npm_path: None,
                })),
                Namespace::Virtual => Ok(Candidate::Fs(FsCandidate {
                    namespace: *namespace,
                    host: None,
                    virtual_path: Some(
                        CanonicalVfsPath::parse_absolute(path)
                            .map_err(|_| PermissionError::InvalidEvent)?,
                    ),
                    npm_path: None,
                })),
                Namespace::Npm => Ok(Candidate::Fs(FsCandidate {
                    namespace: *namespace,
                    host: None,
                    virtual_path: None,
                    npm_path: Some(
                        CanonicalNpmPath::parse(path).map_err(|_| PermissionError::InvalidEvent)?,
                    ),
                })),
            }
        }
        PermissionDetail::Env { key, .. } => {
            validate_env_key(key).map_err(|_| PermissionError::InvalidEvent)?;
            if platform == Platform::Windows && !key.is_ascii() {
                return Err(PermissionError::InvalidEvent);
            }
            Ok(Candidate::Env(EnvCandidate { key: key.clone() }))
        }
        PermissionDetail::Net {
            verb,
            host,
            port,
            ip,
            ipc_path,
            ..
        } => match verb {
            NetVerb::Ipc => {
                let path = ipc_path.as_deref().ok_or(PermissionError::InvalidEvent)?;
                let canonical = parse_ipc_path(path).map_err(|_| PermissionError::InvalidEvent)?;
                Ok(Candidate::Net(NetCandidate {
                    verb: *verb,
                    host: None,
                    ip: None,
                    port: None,
                    ipc_path: Some(canonical),
                }))
            }
            NetVerb::Dns => {
                let parsed_host = host.as_deref().map(normalize_event_host).transpose()?;
                let resolved_ip = resolve_event_ip(&parsed_host, *ip)?;
                if parsed_host.is_none() && resolved_ip.is_none() {
                    return Err(PermissionError::InvalidEvent);
                }
                Ok(Candidate::Net(NetCandidate {
                    verb: *verb,
                    host: parsed_host,
                    ip: resolved_ip,
                    port: None,
                    ipc_path: None,
                }))
            }
            NetVerb::Connect
            | NetVerb::Listen
            | NetVerb::Accept
            | NetVerb::Send
            | NetVerb::Receive => {
                let parsed_host = host.as_deref().map(normalize_event_host).transpose()?;
                let resolved_ip = resolve_event_ip(&parsed_host, *ip)?;
                if parsed_host.is_none() && resolved_ip.is_none() {
                    return Err(PermissionError::InvalidEvent);
                }
                if port.is_some_and(|port| port == 0)
                    && !(*verb == NetVerb::Listen && event.phase == Phase::Request)
                {
                    return Err(PermissionError::InvalidEvent);
                }
                if matches!(event.phase, Phase::Resolved | Phase::Use) {
                    if resolved_ip.is_none() {
                        return Err(PermissionError::InvalidEvent);
                    }
                    if !port.is_some_and(|port| port != 0) {
                        return Err(PermissionError::InvalidEvent);
                    }
                }
                Ok(Candidate::Net(NetCandidate {
                    verb: *verb,
                    host: parsed_host,
                    ip: resolved_ip,
                    port: *port,
                    ipc_path: None,
                }))
            }
        },
        PermissionDetail::Run {
            verb,
            executable,
            pid,
            entry,
            ..
        } => match verb {
            RunVerb::Spawn | RunVerb::Shell => {
                let executable = executable.as_deref().ok_or(PermissionError::InvalidEvent)?;
                let executable = parse_host_event_path(executable, platform)?;
                Ok(Candidate::Run(RunCandidate {
                    verb: *verb,
                    executable: Some(executable),
                    pid: None,
                    entry: None,
                }))
            }
            RunVerb::Kill => {
                let pid = pid
                    .filter(|pid| *pid > 0)
                    .ok_or(PermissionError::InvalidEvent)?;
                Ok(Candidate::Run(RunCandidate {
                    verb: *verb,
                    executable: None,
                    pid: Some(pid),
                    entry: None,
                }))
            }
            RunVerb::Worker => {
                let entry = entry.ok_or(PermissionError::InvalidEvent)?;
                Ok(Candidate::Run(RunCandidate {
                    verb: *verb,
                    executable: None,
                    pid: None,
                    entry: Some(entry),
                }))
            }
        },
        PermissionDetail::Ffi {
            verb, image, path, ..
        } => {
            if matches!(
                verb,
                super::types::FfiVerb::Callback | super::types::FfiVerb::Memory
            ) && *image != Image::Raw
            {
                return Err(PermissionError::InvalidEvent);
            }
            let canonical_path = match image {
                Image::Library => {
                    let path = path.as_deref().ok_or(PermissionError::InvalidEvent)?;
                    Some(parse_host_event_path(path, platform)?)
                }
                Image::SelfImage | Image::Raw => None,
            };
            Ok(Candidate::Ffi(FfiCandidate {
                verb: *verb,
                image: *image,
                path: canonical_path,
            }))
        }
        PermissionDetail::Native { path, .. } => {
            let path = parse_host_event_path(path, platform)?;
            validate_addon_path(&path).map_err(|_| PermissionError::InvalidEvent)?;
            Ok(Candidate::Native(NativeCandidate { path }))
        }
        PermissionDetail::Sys {
            verb,
            resource,
            module,
            export_name,
            ..
        } => match verb {
            SysVerb::Host => {
                let module = module
                    .as_deref()
                    .ok_or(PermissionError::InvalidEvent)?
                    .to_owned();
                let export = export_name
                    .as_deref()
                    .ok_or(PermissionError::InvalidEvent)?
                    .to_owned();
                crate::host::validate_host_specifier(&module)
                    .map_err(|_| PermissionError::InvalidEvent)?;
                validate_host_export(&module, &export)
                    .map_err(|_| PermissionError::InvalidEvent)?;
                Ok(Candidate::Sys(SysCandidate {
                    verb: *verb,
                    resource: None,
                    module: Some(module),
                    export: Some(export),
                }))
            }
            SysVerb::Vm | SysVerb::Stdin | SysVerb::Stdout | SysVerb::Stderr => {
                let resource =
                    SysResource::parse(resource).map_err(|_| PermissionError::InvalidEvent)?;
                let ok = match verb {
                    SysVerb::Vm => matches!(resource, SysResource::Context | SysResource::Eval),
                    _ => resource == SysResource::Stdio,
                };
                if !ok {
                    return Err(PermissionError::InvalidEvent);
                }
                Ok(Candidate::Sys(SysCandidate {
                    verb: *verb,
                    resource: Some(resource),
                    module: None,
                    export: None,
                }))
            }
            SysVerb::Read | SysVerb::Write | SysVerb::Control => {
                let resource =
                    SysResource::parse(resource).map_err(|_| PermissionError::InvalidEvent)?;
                Ok(Candidate::Sys(SysCandidate {
                    verb: *verb,
                    resource: Some(resource),
                    module: None,
                    export: None,
                }))
            }
        },
    }
}

impl Selector {
    /// Matches this selector against a concrete candidate.
    pub(crate) fn matches_candidate(&self, candidate: &Candidate, platform: Platform) -> bool {
        match (self, candidate) {
            (Self::Env(selector), Candidate::Env(candidate)) => selector
                .matches_on(&candidate.key, platform)
                .unwrap_or(false),
            (Self::Fs(selector), Candidate::Fs(candidate)) => match selector {
                FsSelector::Path(root) => {
                    candidate.namespace == Namespace::Host && candidate.host.as_ref() == Some(root)
                }
                FsSelector::Tree(root) => {
                    candidate.namespace == Namespace::Host
                        && candidate
                            .host
                            .as_ref()
                            .is_some_and(|path| path.is_descendant_or_equal(root))
                }
                FsSelector::VPath(root) => {
                    candidate.namespace == Namespace::Virtual
                        && candidate.virtual_path.as_ref() == Some(root)
                }
                FsSelector::VTree(root) => {
                    candidate.namespace == Namespace::Virtual
                        && candidate
                            .virtual_path
                            .as_ref()
                            .is_some_and(|path| path.is_descendant_or_equal(root))
                }
                FsSelector::Npm(root) => {
                    candidate.namespace == Namespace::Npm
                        && candidate.npm_path.as_ref() == Some(root)
                }
                FsSelector::NpmTree(root) => {
                    candidate.namespace == Namespace::Npm
                        && candidate
                            .npm_path
                            .as_ref()
                            .is_some_and(|path| path.is_descendant_or_equal(root))
                }
            },
            (Self::Net(selector), Candidate::Net(candidate)) => match selector {
                NetSelector::Name(pattern) => match candidate.host.as_ref() {
                    Some(NetHost::Name(name)) => pattern.matches_name(name),
                    Some(NetHost::Ip(ip)) => pattern.matches_ip(*ip),
                    None => candidate.ip.is_some_and(|ip| pattern.matches_ip(ip)),
                },
                NetSelector::Host { host, port } => {
                    if let Some(expected_port) = port
                        && candidate.port != Some(*expected_port)
                    {
                        return false;
                    }
                    match host {
                        HostPattern::Ip(expected) => {
                            let expected = normalize_ip_for_match(*expected);
                            candidate
                                .ip
                                .is_some_and(|ip| normalize_ip_for_match(ip) == expected)
                                || matches!(
                                    candidate.host.as_ref(),
                                    Some(NetHost::Ip(ip)) if normalize_ip_for_match(*ip) == expected
                                )
                        }
                        HostPattern::Exact(_) | HostPattern::Wildcard(_) => {
                            match candidate.host.as_ref() {
                                Some(NetHost::Name(name)) => host.matches_name(name),
                                _ => false,
                            }
                        }
                    }
                }
                NetSelector::Cidr { network, prefix } => {
                    let candidate_ip = candidate.ip.or(match candidate.host.as_ref() {
                        Some(NetHost::Ip(ip)) => Some(*ip),
                        _ => None,
                    });
                    candidate_ip.is_some_and(|ip| cidr_contains(*network, *prefix, ip))
                }
                NetSelector::Ipc(path) => candidate
                    .ipc_path
                    .as_deref()
                    .is_some_and(|candidate| ipc_paths_match(path, candidate)),
            },
            (Self::Run(selector), Candidate::Run(candidate)) => match selector {
                RunSelector::Bin(expected) => {
                    (candidate.verb == RunVerb::Spawn || candidate.verb == RunVerb::Shell)
                        && candidate.executable.as_ref() == Some(expected)
                }
                RunSelector::Pid(expected) => candidate.pid == Some(*expected),
                RunSelector::Entry(expected) => candidate.entry == Some(*expected),
            },
            (Self::Ffi(selector), Candidate::Ffi(candidate)) => match selector {
                FfiSelector::Lib(expected) => {
                    candidate.image == Image::Library && candidate.path.as_ref() == Some(expected)
                }
                FfiSelector::Image(Image::SelfImage) => candidate.image == Image::SelfImage,
                FfiSelector::Image(Image::Raw) => candidate.image == Image::Raw,
                FfiSelector::Image(Image::Library) => candidate.image == Image::Library,
            },
            (Self::Native(NativeSelector::Addon(expected)), Candidate::Native(candidate)) => {
                &candidate.path == expected
            }
            (Self::Sys(selector), Candidate::Sys(candidate)) => match selector {
                SysSelector::Resource(expected) => candidate.resource == Some(*expected),
                SysSelector::Op { specifier, export } => {
                    candidate.module.as_deref() == Some(specifier.as_str())
                        && candidate.export.as_deref() == Some(export.as_str())
                }
            },
            _ => false,
        }
    }
}

impl PermissionEvent {
    /// Derives the canonical concrete typed selector for this event.
    ///
    /// This is an audit/diagnostic projection, not an independent authority
    /// field. Malformed details still produce a best-effort stable prefix.
    #[must_use]
    pub fn target(&self) -> String {
        match &self.detail {
            PermissionDetail::Fs {
                namespace, path, ..
            } => match namespace {
                Namespace::Host => match CanonicalPath::parse_absolute(path) {
                    Ok(path) => format!("path:{path}"),
                    Err(_) => format!("path:{path}"),
                },
                Namespace::Virtual => match CanonicalVfsPath::parse_absolute(path) {
                    Ok(path) => format!("vpath:{path}"),
                    Err(_) => format!("vpath:{path}"),
                },
                Namespace::Npm => match CanonicalNpmPath::parse(path) {
                    Ok(path) => format!("npm:{path}"),
                    Err(_) => format!("npm:{path}"),
                },
            },
            PermissionDetail::Env { key, .. } => format!("key:{key}"),
            PermissionDetail::Net {
                verb,
                host,
                port,
                ip,
                ipc_path,
                ..
            } => match verb {
                NetVerb::Ipc => match ipc_path
                    .as_deref()
                    .and_then(|path| parse_ipc_path(path).ok())
                {
                    Some(path) => format!("ipc:{path}"),
                    None => "ipc:".to_owned(),
                },
                NetVerb::Dns => {
                    if let Some(host) = host.as_deref().and_then(|h| normalize_event_host(h).ok()) {
                        match host {
                            NetHost::Name(name) => format!("name:{name}"),
                            NetHost::Ip(ip) => format!("name:{ip}"),
                        }
                    } else if let Some(ip) = ip {
                        format!("name:{ip}")
                    } else {
                        "name:".to_owned()
                    }
                }
                _ => {
                    let host = host
                        .as_deref()
                        .and_then(|h| normalize_event_host(h).ok())
                        .map(|host| match host {
                            NetHost::Name(name) => name,
                            NetHost::Ip(IpAddr::V6(ip)) => format!("[{ip}]"),
                            NetHost::Ip(ip) => ip.to_string(),
                        })
                        .or_else(|| {
                            ip.map(|ip| match ip {
                                IpAddr::V6(ip) => format!("[{ip}]"),
                                other => other.to_string(),
                            })
                        })
                        .unwrap_or_default();
                    match port {
                        Some(port) => format!("host:{host}:{port}"),
                        None => format!("host:{host}"),
                    }
                }
            },
            PermissionDetail::Run {
                verb,
                executable,
                pid,
                entry,
                ..
            } => match verb {
                RunVerb::Spawn | RunVerb::Shell => match executable
                    .as_deref()
                    .and_then(|path| CanonicalPath::parse_absolute(path).ok())
                {
                    Some(path) => format!("bin:{path}"),
                    None => "bin:".to_owned(),
                },
                RunVerb::Kill => match pid {
                    Some(pid) => format!("pid:{pid}"),
                    None => "pid:".to_owned(),
                },
                RunVerb::Worker => match entry {
                    Some(entry) => format!("entry:{}", entry.as_str()),
                    None => "entry:".to_owned(),
                },
            },
            PermissionDetail::Ffi { image, path, .. } => match image {
                Image::Library => match path
                    .as_deref()
                    .and_then(|path| CanonicalPath::parse_absolute(path).ok())
                {
                    Some(path) => format!("lib:{path}"),
                    None => "lib:".to_owned(),
                },
                Image::SelfImage => "image:self".to_owned(),
                Image::Raw => "image:raw".to_owned(),
            },
            PermissionDetail::Native { path, .. } => match CanonicalPath::parse_absolute(path) {
                Ok(path) => format!("addon:{path}"),
                Err(_) => format!("addon:{path}"),
            },
            PermissionDetail::Sys {
                verb,
                resource,
                module,
                export_name,
                ..
            } => match verb {
                SysVerb::Host => format!(
                    "op:{}#{}",
                    module.as_deref().unwrap_or(""),
                    export_name.as_deref().unwrap_or("")
                ),
                _ => format!("resource:{resource}"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::types::{
        FileRole, Mode, Namespace, NetVerb, PermissionDetail, PermissionEvent,
    };

    fn event(detail: PermissionDetail) -> PermissionEvent {
        PermissionEvent {
            id: 1,
            step: 0,
            runtime_id: 1,
            origin: "test".to_owned(),
            operation: "test".to_owned(),
            mode: Mode::Sync,
            phase: Phase::Request,
            detail,
        }
    }

    #[test]
    fn windows_platform_rejects_unix_flavor_host_paths() {
        let event = event(PermissionDetail::Fs {
            verb: super::super::types::FsVerb::Read,
            namespace: Namespace::Host,
            path: "/secret/file.txt".to_owned(),
            role: FileRole::Single,
            follow: false,
            via_handle: false,
        });
        assert_eq!(
            candidate_from_event(&event, Platform::Windows),
            Err(PermissionError::InvalidEvent)
        );
        assert!(candidate_from_event(&event, Platform::Unix).is_ok());
    }

    #[test]
    fn validate_base_strips_windows_verbatim_prefix() {
        // `canonicalize` on Windows yields verbatim spellings; a drive
        // base must validate after stripping, on every host platform.
        assert_eq!(
            strip_windows_verbatim_prefix_str(r"\\?\C:\Users\dev\work"),
            r"C:\Users\dev\work"
        );
        assert_eq!(
            strip_windows_verbatim_prefix_str(r"\\?\UNC\server\share\dir"),
            r"\\server\share\dir"
        );
        assert_eq!(
            strip_windows_verbatim_prefix_str("//?/C:/Users/dev/work"),
            "C:/Users/dev/work"
        );
        assert_eq!(
            strip_windows_verbatim_prefix_str("//?/UNC/server/share/file"),
            "//server/share/file"
        );
        assert_eq!(
            validate_base(Path::new(r"\\?\C:\Users\dev\work"))
                .expect("verbatim drive base")
                .as_str(),
            "C:/Users/dev/work"
        );
        assert_eq!(
            validate_base(Path::new("//?/C:/Users/dev/work"))
                .expect("slash verbatim drive base")
                .as_str(),
            "C:/Users/dev/work"
        );
        // Stripping alone does not make a UNC base acceptable: UNC
        // selectors stay unsupported, so the base still fails closed.
        assert_eq!(
            validate_base(Path::new(r"\\?\UNC\server\share\dir")),
            Err(PermissionError::InvalidBase)
        );
        // Guest-supplied verbatim selectors are still rejected.
        assert_eq!(
            CanonicalPath::parse_absolute(r"\\?\C:\Users\dev\work"),
            Err(PermissionError::InvalidTarget)
        );
        // A trusted host base may carry non-ASCII Windows components (the
        // canonicalized cwd of a run started in e.g. a `napi café …` temp
        // dir): `validate_base` accepts it (with or without the verbatim
        // prefix), while guest-supplied selectors keep rejecting it, as
        // do 8.3 aliases in a trusted base.
        assert_eq!(
            validate_base(Path::new("C:\\Users\\dev\\napi café work"))
                .expect("non-ASCII trusted base")
                .as_str(),
            "C:/Users/dev/napi café work"
        );
        assert_eq!(
            validate_base(Path::new(r"\\?\C:\Users\dev\napi café work"))
                .expect("verbatim non-ASCII trusted base")
                .as_str(),
            "C:/Users/dev/napi café work"
        );
        assert_eq!(
            CanonicalPath::parse_absolute("C:\\Users\\dev\\napi café work"),
            Err(PermissionError::InvalidTarget)
        );
        assert_eq!(
            validate_base(Path::new(r"C:\Users\RUNNER~1\work")),
            Err(PermissionError::InvalidBase)
        );
    }

    #[test]
    fn platform_windows_matches_windows_paths_case_insensitively() {
        let event = event(PermissionDetail::Fs {
            verb: super::super::types::FsVerb::Read,
            namespace: Namespace::Host,
            path: r"C:\Secret\File.txt".to_owned(),
            role: FileRole::Single,
            follow: false,
            via_handle: false,
        });
        let candidate = candidate_from_event(&event, Platform::Windows).expect("candidate");
        let selector = FsSelector::parse(r"tree:C:\secret", Path::new(r"C:\")).expect("selector");
        assert!(Selector::Fs(selector).matches_candidate(&candidate, Platform::Windows));
    }

    #[test]
    fn env_event_key_length_is_capped() {
        let event = event(PermissionDetail::Env {
            verb: super::super::types::EnvVerb::Read,
            key: "A".repeat(MAX_SELECTOR_BYTES + 1),
            store: super::super::types::EnvStore::Process,
            purpose: super::super::types::EnvPurpose::Direct,
        });
        assert_eq!(
            candidate_from_event(&event, Platform::Unix),
            Err(PermissionError::InvalidEvent)
        );
    }

    #[test]
    fn net_use_requires_pinned_ip_and_nonzero_port() {
        let mut event = event(PermissionDetail::Net {
            verb: NetVerb::Connect,
            transport: super::super::types::Transport::Tcp,
            host: Some("example.com".to_owned()),
            port: Some(443),
            ip: None,
            peer_port: None,
            ipc_path: None,
            scheme: None,
            method: None,
            rrtype: None,
            hop: 0,
            attempt: 0,
        });
        event.phase = Phase::Use;
        assert_eq!(
            candidate_from_event(&event, Platform::Unix),
            Err(PermissionError::InvalidEvent)
        );
        if let PermissionDetail::Net { ip, .. } = &mut event.detail {
            *ip = Some(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10)));
        }
        assert!(candidate_from_event(&event, Platform::Unix).is_ok());
        if let PermissionDetail::Net { port, .. } = &mut event.detail {
            *port = Some(0);
        }
        assert_eq!(
            candidate_from_event(&event, Platform::Unix),
            Err(PermissionError::InvalidEvent)
        );
    }
}
