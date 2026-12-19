//! Strict `npm:` specifier parsing, package name validation, and canonical
//! peer-context-isolated virtual URL helpers.
//!
//! Runtime JavaScript and TypeScript imports use `npm:[@scope/]name[@constraint][/subpath]`.
//! Resolved packages never materialize as `node_modules` directories; instead,
//! each resolved module receives an internal virtual URL of the form:
//!
//! ```text
//! npm://<registry_host>/<name>/<version>/<ctx>/<pkg_rel_path>
//! npm://<registry_host>/@<scope>/<name>/<version>/<ctx>/<pkg_rel_path>
//! ```

use std::fmt;

use url::Url;

use crate::semver::VersionConstraint;

/// Maximum bytes accepted in one `npm:` specifier.
pub const MAX_SPECIFIER_BYTES: usize = 2 * 1024;
/// Maximum bytes in a validated npm package name (including `@scope/`).
pub const MAX_PACKAGE_NAME_BYTES: usize = 214;
/// Maximum bytes in one version or range constraint.
pub const MAX_CONSTRAINT_BYTES: usize = 256;
/// Maximum bytes in one subpath.
pub const MAX_SUBPATH_BYTES: usize = 1024;

/// Failure returned when parsing or validating an `npm:` specifier, package
/// name, bare package specifier, or virtual `npm://` URL.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SpecifierError {
    /// The input was empty or exceeded a structural length bound.
    #[error("invalid npm specifier: {reason}")]
    InvalidFormat { reason: String },

    /// The package name violated npm naming rules.
    #[error("invalid npm package name: {reason}")]
    InvalidPackageName { reason: String },

    /// The version constraint after `@` was empty or invalid.
    #[error("invalid npm version constraint `{constraint}`: {reason}")]
    InvalidConstraint { constraint: String, reason: String },

    /// The subpath contained traversal, forbidden characters, or `node_modules`.
    #[error("invalid npm subpath `{subpath}`: {reason}")]
    InvalidSubpath { subpath: String, reason: String },

    /// The virtual `npm://` URL was malformed or failed structural checks.
    #[error("invalid virtual npm URL: {reason}")]
    InvalidVirtualUrl { reason: String },
}

/// A validated npm package name (`name` or `@scope/name`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PackageName {
    raw: String,
    slash_index: Option<usize>,
}

impl PackageName {
    /// Parses and validates an npm package name.
    ///
    /// Accepts ASCII letters, digits, `-`, `_`, and `.`, starting
    /// with an ASCII letter or digit, up to [`MAX_PACKAGE_NAME_BYTES`].
    /// Uppercase ASCII is legacy-only and unscoped-only in practice
    /// (packages such as `JSONStream` were published before npm required
    /// lowercase names) and is preserved exactly for unscoped names: the
    /// name occupies a case-sensitive URL path segment in canonical
    /// `npm://` URLs and in registry paths, never the case-insensitive
    /// host. Scoped names must have the form `@scope/name` with a
    /// strictly lowercase scope (and lowercase scoped name).
    pub fn parse(raw: &str) -> Result<Self, SpecifierError> {
        if raw.is_empty() {
            return Err(SpecifierError::InvalidPackageName {
                reason: "package name is empty".to_owned(),
            });
        }
        if raw.len() > MAX_PACKAGE_NAME_BYTES {
            return Err(SpecifierError::InvalidPackageName {
                reason: format!("package name exceeds {MAX_PACKAGE_NAME_BYTES} bytes"),
            });
        }

        if let Some(after_at) = raw.strip_prefix('@') {
            let Some((scope, name)) = after_at.split_once('/') else {
                return Err(SpecifierError::InvalidPackageName {
                    reason: "scoped package name must be `@scope/name`".to_owned(),
                });
            };
            if name.contains('/') {
                return Err(SpecifierError::InvalidPackageName {
                    reason: "scoped package name may contain only one `/`".to_owned(),
                });
            }
            validate_name_part(scope, "scope", false)?;
            validate_name_part(name, "name", false)?;
            return Ok(Self {
                raw: raw.to_owned(),
                slash_index: Some(1 + scope.len()),
            });
        }

        if raw.contains('/') || raw.contains('@') {
            return Err(SpecifierError::InvalidPackageName {
                reason: "unscoped package name may not contain `/` or `@`".to_owned(),
            });
        }
        validate_name_part(raw, "name", true)?;
        Ok(Self {
            raw: raw.to_owned(),
            slash_index: None,
        })
    }

    /// Returns the full package name (including `@scope/` when scoped).
    pub fn as_str(&self) -> &str {
        &self.raw
    }

    /// Returns the scope without leading `@`, if this is a scoped package.
    pub fn scope(&self) -> Option<&str> {
        self.slash_index.map(|idx| &self.raw[1..idx])
    }

    /// Returns the unscoped package name segment.
    pub fn unscoped_name(&self) -> &str {
        match self.slash_index {
            Some(idx) => &self.raw[idx + 1..],
            None => &self.raw,
        }
    }

    /// Returns `true` if this package is scoped (`@scope/name`).
    pub fn is_scoped(&self) -> bool {
        self.slash_index.is_some()
    }
}

impl fmt::Display for PackageName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.raw)
    }
}

/// A parsed runtime `npm:[@scope/]name[@constraint][/subpath]` specifier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NpmSpecifier {
    name: PackageName,
    constraint: Option<String>,
    subpath: Option<String>,
}

impl NpmSpecifier {
    /// Parses and validates an `npm:` import specifier.
    ///
    /// Rejects `npm://...` authority URLs, whitespace, control characters,
    /// `%`, `\`, `?`, empty `@` constraints, credentials, invalid package
    /// names, and subpath traversal or `node_modules` segments. A literal
    /// `#` is accepted only as a standalone subpath segment (the `es5-ext`
    /// ecosystem's `#` directory); any other `#` use is rejected by the
    /// name, constraint, or subpath validation below.
    pub fn parse(raw: &str) -> Result<Self, SpecifierError> {
        if raw.is_empty() {
            return Err(SpecifierError::InvalidFormat {
                reason: "specifier is empty".to_owned(),
            });
        }
        if raw.len() > MAX_SPECIFIER_BYTES {
            return Err(SpecifierError::InvalidFormat {
                reason: format!("specifier exceeds {MAX_SPECIFIER_BYTES}-byte limit"),
            });
        }
        if raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(SpecifierError::InvalidFormat {
                reason: "specifier contains whitespace or control characters".to_owned(),
            });
        }
        if raw.contains('%') || raw.contains('\\') || raw.contains('?') {
            return Err(SpecifierError::InvalidFormat {
                reason: "specifier contains forbidden character (`%`, `\\`, or `?`)".to_owned(),
            });
        }
        let Some(rest) = raw.strip_prefix("npm:") else {
            return Err(SpecifierError::InvalidFormat {
                reason: "specifier must start with `npm:`".to_owned(),
            });
        };
        if rest.starts_with("//") {
            return Err(SpecifierError::InvalidFormat {
                reason: "direct `npm://` URLs are not accepted as `npm:` specifiers".to_owned(),
            });
        }
        if rest.is_empty() {
            return Err(SpecifierError::InvalidFormat {
                reason: "specifier has no package name after `npm:`".to_owned(),
            });
        }

        let name_str = extract_name_prefix(rest)?;
        let name = PackageName::parse(name_str)?;
        let after_name = &rest[name_str.len()..];

        let (constraint, subpath) = if after_name.is_empty() {
            (None, None)
        } else if let Some(after_at) = after_name.strip_prefix('@') {
            let (constraint_raw, subpath_raw) = match after_at.split_once('/') {
                Some((c, s)) => (c, Some(s)),
                None => (after_at, None),
            };
            validate_constraint_token(constraint_raw)?;
            let subpath = subpath_raw.map(validate_subpath).transpose()?;
            (Some(constraint_raw.to_owned()), subpath)
        } else if let Some(subpath_raw) = after_name.strip_prefix('/') {
            let subpath = validate_subpath(subpath_raw)?;
            (None, Some(subpath))
        } else {
            return Err(SpecifierError::InvalidFormat {
                reason: "unexpected trailing characters after package name".to_owned(),
            });
        };

        Ok(Self {
            name,
            constraint,
            subpath,
        })
    }

    /// Returns the validated npm package name.
    pub fn name(&self) -> &PackageName {
        &self.name
    }

    /// Returns the explicit constraint string if present after `@`.
    pub fn constraint_str(&self) -> Option<&str> {
        self.constraint.as_deref()
    }

    /// Returns the explicit constraint or `"latest"` when omitted.
    pub fn effective_constraint_str(&self) -> &str {
        self.constraint.as_deref().unwrap_or("latest")
    }

    /// Parses the effective constraint (`"latest"` if omitted) into [`VersionConstraint`].
    pub fn constraint(&self) -> Result<VersionConstraint, SpecifierError> {
        let raw = self.effective_constraint_str();
        VersionConstraint::parse(raw).map_err(|err| SpecifierError::InvalidConstraint {
            constraint: raw.to_owned(),
            reason: err.to_string(),
        })
    }

    /// Returns the normalized subpath without a leading `/`, if any.
    pub fn subpath(&self) -> Option<&str> {
        self.subpath.as_deref()
    }

    /// Returns the canonical string form of this specifier.
    pub fn canonical(&self) -> String {
        match (&self.constraint, &self.subpath) {
            (Some(c), Some(s)) => format!("npm:{}@{c}/{s}", self.name),
            (Some(c), None) => format!("npm:{}@{c}", self.name),
            (None, Some(s)) => format!("npm:{}/{s}", self.name),
            (None, None) => format!("npm:{}", self.name),
        }
    }
}

impl fmt::Display for NpmSpecifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.canonical())
    }
}

/// Splits a bare package specifier (`pkg`, `pkg/sub`, `@scope/pkg`, `@scope/pkg/sub`)
/// into its validated [`PackageName`] and optional normalized subpath.
///
/// A trailing slash on the package name (`process/`, `punycode/`, `@scope/pkg/`)
/// is the package root, matching Node. `//`, `..`, empty names, and invalid
/// subpaths are still rejected.
pub fn split_bare_package_specifier(
    raw: &str,
) -> Result<(PackageName, Option<String>), SpecifierError> {
    if raw.is_empty() {
        return Err(SpecifierError::InvalidFormat {
            reason: "bare specifier is empty".to_owned(),
        });
    }
    if raw.len() > MAX_SPECIFIER_BYTES {
        return Err(SpecifierError::InvalidFormat {
            reason: format!("bare specifier exceeds {MAX_SPECIFIER_BYTES}-byte limit"),
        });
    }
    if raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(SpecifierError::InvalidFormat {
            reason: "bare specifier contains whitespace or control characters".to_owned(),
        });
    }
    if raw.contains('%') || raw.contains('\\') || raw.contains('?') || raw.contains(':') {
        return Err(SpecifierError::InvalidFormat {
            reason: "bare specifier contains forbidden characters".to_owned(),
        });
    }
    // A leading `#` is a package.json `"imports"` specifier, never a bare
    // package name. An inner standalone `#` segment (validated below as part
    // of the subpath) is a literal directory name in packages such as
    // `es5-ext/string/#/contains`.
    if raw.starts_with('#') {
        return Err(SpecifierError::InvalidFormat {
            reason:
                "bare specifier may not start with `#` (package imports are not bare specifiers)"
                    .to_owned(),
        });
    }
    if raw.starts_with('/') || raw.starts_with("./") || raw.starts_with("../") {
        return Err(SpecifierError::InvalidFormat {
            reason: "path specifiers are not bare package specifiers".to_owned(),
        });
    }

    let name_str = if let Some(after_at) = raw.strip_prefix('@') {
        let Some((scope, rest)) = after_at.split_once('/') else {
            return Err(SpecifierError::InvalidPackageName {
                reason: "scoped bare specifier must have `@scope/name`".to_owned(),
            });
        };
        let pkg_end = rest.find('/').unwrap_or(rest.len());
        let total = 1 + scope.len() + 1 + pkg_end;
        &raw[..total]
    } else {
        let pkg_end = raw.find('/').unwrap_or(raw.len());
        &raw[..pkg_end]
    };

    let name = PackageName::parse(name_str)?;
    let remainder = &raw[name_str.len()..];
    let subpath = if remainder.is_empty() || remainder == "/" {
        // `pkg/` is the package root entry, same as `pkg`.
        None
    } else if let Some(sub) = remainder.strip_prefix('/') {
        Some(validate_subpath(sub)?)
    } else {
        return Err(SpecifierError::InvalidFormat {
            reason: "malformed bare package specifier".to_owned(),
        });
    };
    Ok((name, subpath))
}

/// Decomposed components of a canonical virtual `npm://` module URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedVirtualUrl {
    /// Registry host (`registry.npmjs.org`).
    pub registry_host: String,
    /// Validated package name (`name` or `@scope/name`).
    pub name: PackageName,
    /// Resolved SemVer package version string.
    pub version: String,
    /// Peer-context token (`"0"` or `"p<32-hex>"`).
    pub ctx: String,
    /// Normalized package-relative file path without a leading `/`.
    pub rel_path: String,
}

impl ParsedVirtualUrl {
    /// Returns `true` if `other` belongs to the exact same resolved package instance
    /// `(registry_host, name, version, ctx)`.
    pub fn same_instance(&self, other: &Self) -> bool {
        self.registry_host == other.registry_host
            && self.name == other.name
            && self.version == other.version
            && self.ctx == other.ctx
    }

    /// Rebuilds the canonical `npm://` [`Url`] for this instance and path.
    pub fn to_url(&self) -> Result<Url, SpecifierError> {
        build_virtual_url(
            &self.registry_host,
            &self.name,
            &self.version,
            &self.ctx,
            &self.rel_path,
        )
    }
}

/// Constructs a canonical virtual URL:
/// `npm://<registry_host>/<pkg>/<version>/<ctx>/<rel_path>`.
pub fn build_virtual_url(
    registry_host: &str,
    name: &PackageName,
    version: &str,
    ctx: &str,
    rel_path: &str,
) -> Result<Url, SpecifierError> {
    if registry_host.is_empty()
        || registry_host.contains('/')
        || registry_host.contains('@')
        || registry_host
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(SpecifierError::InvalidVirtualUrl {
            reason: "invalid registry host".to_owned(),
        });
    }
    validate_ctx_token(ctx)?;
    if version.is_empty()
        || version.contains('/')
        || version.contains('\\')
        || version.contains('?')
        || version.contains('#')
        || version.contains('%')
    {
        return Err(SpecifierError::InvalidVirtualUrl {
            reason: "invalid version segment".to_owned(),
        });
    }
    let clean_rel = validate_subpath(rel_path)?;
    let mut url = Url::parse(&format!("npm://{registry_host}/")).map_err(|_| {
        SpecifierError::InvalidVirtualUrl {
            reason: "failed to parse registry base URL".to_owned(),
        }
    })?;
    {
        let mut segs = url
            .path_segments_mut()
            .map_err(|_| SpecifierError::InvalidVirtualUrl {
                reason: "virtual URL cannot be a base".to_owned(),
            })?;
        segs.pop_if_empty();
        if let Some(scope) = name.scope() {
            segs.push(&format!("@{scope}"));
            segs.push(name.unscoped_name());
        } else {
            segs.push(name.unscoped_name());
        }
        segs.push(version);
        segs.push(ctx);
        for segment in clean_rel.split('/') {
            // A literal `#` segment must never reach the URL unencoded: a
            // raw `#` would start a fragment and silently truncate the
            // path. `path_segments_mut().push("#")` percent-encodes it to
            // the canonical `%23` form (pushing the literal string `"%23"`
            // would double-encode to `%2523`), decoded back to `#` only
            // for the package-relative lookup in `parse_virtual_url`.
            segs.push(segment);
        }
    }
    Ok(url)
}

/// Parses and validates a canonical virtual `npm://` URL.
pub fn parse_virtual_url(url: &Url) -> Result<ParsedVirtualUrl, SpecifierError> {
    if url.scheme() != "npm" {
        return Err(SpecifierError::InvalidVirtualUrl {
            reason: format!("expected `npm:` scheme, got `{}`", url.scheme()),
        });
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(SpecifierError::InvalidVirtualUrl {
            reason: "virtual npm URL must not contain credentials".to_owned(),
        });
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(SpecifierError::InvalidVirtualUrl {
            reason: "virtual npm URL must not contain query or fragment".to_owned(),
        });
    }
    let Some(host) = url.host_str() else {
        return Err(SpecifierError::InvalidVirtualUrl {
            reason: "virtual npm URL missing registry host".to_owned(),
        });
    };
    let segments: Vec<&str> = url
        .path_segments()
        .ok_or_else(|| SpecifierError::InvalidVirtualUrl {
            reason: "virtual npm URL has no path segments".to_owned(),
        })?
        .collect();
    if segments.is_empty() {
        return Err(SpecifierError::InvalidVirtualUrl {
            reason: "virtual npm URL missing package segments".to_owned(),
        });
    }
    let (name, idx) = if segments[0].starts_with('@') {
        if segments.len() < 5 {
            return Err(SpecifierError::InvalidVirtualUrl {
                reason: "scoped virtual npm URL missing version, ctx, or file path".to_owned(),
            });
        }
        let full = format!("{}/{}", segments[0], segments[1]);
        (PackageName::parse(&full)?, 2)
    } else {
        if segments.len() < 4 {
            return Err(SpecifierError::InvalidVirtualUrl {
                reason: "virtual npm URL missing version, ctx, or file path".to_owned(),
            });
        }
        (PackageName::parse(segments[0])?, 1)
    };
    let version = segments[idx];
    if version.is_empty()
        || version == "."
        || version == ".."
        || version.contains('%')
        || version.contains('#')
    {
        return Err(SpecifierError::InvalidVirtualUrl {
            reason: "virtual npm URL has an invalid version segment".to_owned(),
        });
    }
    let ctx = segments[idx + 1];
    validate_ctx_token(ctx)?;
    // Package-relative segments only: any empty segment — a trailing
    // `/` or an interior `//` — is rejected instead of silently
    // skipped, so a crafted virtual URL cannot alias a canonical one.
    // (Relative specifiers carrying `.//` are slash-collapsed before
    // the URL join upstream, never handed here raw.) The one permitted
    // percent-encoding, `%23`, decodes back to a literal `#` directory
    // segment. Every other `%` escape (`%2f`, `%5c`, `%2e`, ...) is
    // rejected before segment validation, so no encoded traversal or
    // separator can be smuggled through the canonical URL form.
    let mut rel_segments: Vec<String> = Vec::with_capacity(segments.len() - (idx + 2));
    for segment in &segments[idx + 2..] {
        if segment.is_empty() {
            return Err(SpecifierError::InvalidVirtualUrl {
                reason: "virtual npm URL path contains an empty segment".to_owned(),
            });
        }
        rel_segments.push(decode_hash_segment(segment)?);
    }
    let rel_raw = rel_segments.join("/");
    let rel_path = validate_subpath(&rel_raw)?;
    Ok(ParsedVirtualUrl {
        registry_host: host.to_owned(),
        name,
        version: version.to_owned(),
        ctx: ctx.to_owned(),
        rel_path,
    })
}

/// Validates a relative path inside a package (`rel_path`), rejecting empty
/// segments, `.`, `..`, backslashes, `%`, `?`, control chars, and
/// `node_modules` segments. A segment that is exactly `#` is a literal
/// directory name (the `es5-ext` ecosystem, e.g. `string/#/contains`); any
/// other segment containing `#` is rejected, so a leading `#foo` can never
/// be confused with a package.json `"imports"` specifier here.
pub(crate) fn validate_subpath(raw: &str) -> Result<String, SpecifierError> {
    if raw.is_empty() {
        return Err(SpecifierError::InvalidSubpath {
            subpath: raw.to_owned(),
            reason: "subpath is empty".to_owned(),
        });
    }
    if raw.len() > MAX_SUBPATH_BYTES {
        return Err(SpecifierError::InvalidSubpath {
            subpath: raw.to_owned(),
            reason: format!("subpath exceeds {MAX_SUBPATH_BYTES}-byte limit"),
        });
    }
    if raw.contains('\\') || raw.contains('%') || raw.contains('?') {
        return Err(SpecifierError::InvalidSubpath {
            subpath: raw.to_owned(),
            reason: "subpath contains forbidden character (`\\`, `%`, or `?`)".to_owned(),
        });
    }
    if raw.split('/').any(|seg| seg.contains('#') && seg != "#") {
        return Err(SpecifierError::InvalidSubpath {
            subpath: raw.to_owned(),
            reason: "subpath `#` is only allowed as a standalone path segment".to_owned(),
        });
    }
    if raw.chars().any(|c| c.is_control() || c == '\0') {
        return Err(SpecifierError::InvalidSubpath {
            subpath: raw.to_owned(),
            reason: "subpath contains control characters".to_owned(),
        });
    }
    if has_windows_drive_prefix(raw) {
        return Err(SpecifierError::InvalidSubpath {
            subpath: raw.to_owned(),
            reason: "subpath may not contain a Windows drive prefix".to_owned(),
        });
    }
    for segment in raw.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(SpecifierError::InvalidSubpath {
                subpath: raw.to_owned(),
                reason: "subpath contains empty, `.`, or `..` segment".to_owned(),
            });
        }
        if has_windows_drive_prefix(segment) {
            return Err(SpecifierError::InvalidSubpath {
                subpath: raw.to_owned(),
                reason: "subpath may not contain a Windows drive prefix".to_owned(),
            });
        }
        if segment.eq_ignore_ascii_case("node_modules") {
            return Err(SpecifierError::InvalidSubpath {
                subpath: raw.to_owned(),
                reason: "`node_modules` path segments are forbidden".to_owned(),
            });
        }
    }
    Ok(raw.to_owned())
}

/// Decodes one canonical virtual-URL path segment, accepting only the
/// `%23` encoding of a literal `#` segment. Any other percent escape is
/// rejected, so `%2f`/`%5c`/`%2e`-style smuggling cannot reach segment
/// validation through a crafted `npm://` URL.
fn decode_hash_segment(segment: &str) -> Result<String, SpecifierError> {
    let bytes = segment.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if bytes.get(i + 1..i + 3) != Some(b"23") {
                return Err(SpecifierError::InvalidVirtualUrl {
                    reason: "virtual npm URL path segment contains a forbidden percent-encoding"
                        .to_owned(),
                });
            }
            out.push(b'#');
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| SpecifierError::InvalidVirtualUrl {
        reason: "virtual npm URL path segment is not valid UTF-8".to_owned(),
    })
}

/// Collapses every run of consecutive `/` into a single `/`.
///
/// Node/POSIX path resolution treats `.//index.js` exactly like
/// `./index.js`. This normalization is applied to package-internal
/// relative specifiers and export targets *before* segment validation;
/// it never removes `.`/`..` segments, so traversal checks afterwards
/// still see (and reject) every `..` that escapes the package.
pub(crate) fn collapse_consecutive_slashes(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_slash = false;
    for ch in raw.chars() {
        if ch == '/' {
            if prev_slash {
                continue;
            }
            prev_slash = true;
        } else {
            prev_slash = false;
        }
        out.push(ch);
    }
    out
}

/// Strips a leading `./` (and any extra slashes from a `.//` prefix) from a
/// package.json target, returning `None` when the target does not start
/// with `./`. `.//index.js` therefore yields `index.js`, while an absolute
/// `/index.js` target yields `None` and stays rejected by callers.
pub(crate) fn strip_dot_slash_prefix(raw: &str) -> Option<&str> {
    let rest = raw.strip_prefix("./")?;
    Some(rest.trim_start_matches('/'))
}

/// Returns `true` when every `#` in `raw` is a standalone `/`-separated
/// segment (exactly `#`). Fragment-like uses (`foo#bar`, `#foo` as an inner
/// segment) return `false`.
pub(crate) fn hash_only_as_standalone_segment(raw: &str) -> bool {
    raw.split('/').all(|seg| !seg.contains('#') || seg == "#")
}

/// Percent-encodes standalone `#` segments of a relative specifier for a
/// URL join: a raw `#` would otherwise start a URL fragment and silently
/// truncate the path. The resulting `%23` is decoded back to `#` by
/// [`parse_virtual_url`] for the package-relative lookup. Non-standalone
/// `#` uses are left untouched so the join/parse still rejects them as a
/// fragment.
pub(crate) fn encode_hash_segments(raw: &str) -> String {
    if !raw.contains('#') {
        return raw.to_owned();
    }
    let mut out = String::with_capacity(raw.len());
    for (idx, seg) in raw.split('/').enumerate() {
        if idx > 0 {
            out.push('/');
        }
        if seg == "#" {
            out.push_str("%23");
        } else {
            out.push_str(seg);
        }
    }
    out
}

pub(crate) fn has_windows_drive_prefix(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn extract_name_prefix(rest: &str) -> Result<&str, SpecifierError> {
    if let Some(after_at) = rest.strip_prefix('@') {
        let Some((scope, remainder)) = after_at.split_once('/') else {
            return Err(SpecifierError::InvalidPackageName {
                reason: "scoped package name must be `@scope/name`".to_owned(),
            });
        };
        let boundary = remainder.find(['@', '/']).unwrap_or(remainder.len());
        let total = 1 + scope.len() + 1 + boundary;
        return Ok(&rest[..total]);
    }
    let boundary = rest.find(['@', '/']).unwrap_or(rest.len());
    Ok(&rest[..boundary])
}

fn validate_name_part(part: &str, kind: &str, allow_uppercase: bool) -> Result<(), SpecifierError> {
    if part.is_empty() {
        return Err(SpecifierError::InvalidPackageName {
            reason: format!("package {kind} is empty"),
        });
    }
    if part == "." || part == ".." {
        return Err(SpecifierError::InvalidPackageName {
            reason: format!("package {kind} cannot be `.` or `..`"),
        });
    }
    if !part
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(SpecifierError::InvalidPackageName {
            reason: format!(
                "package {kind} `{part}` may only contain ASCII letters, digits, `-`, `_`, and `.`"
            ),
        });
    }
    if !part
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_alphanumeric())
    {
        return Err(SpecifierError::InvalidPackageName {
            reason: format!("package {kind} `{part}` must start with a letter or digit"),
        });
    }
    // Scoped names keep a strictly lowercase `@scope` (and scoped name);
    // legacy uppercase is accepted only in unscoped package names.
    if !allow_uppercase && part.bytes().any(|b| b.is_ascii_uppercase()) {
        return Err(SpecifierError::InvalidPackageName {
            reason: format!("package {kind} must be lowercase"),
        });
    }
    Ok(())
}

fn validate_constraint_token(raw: &str) -> Result<(), SpecifierError> {
    if raw.is_empty() {
        return Err(SpecifierError::InvalidConstraint {
            constraint: raw.to_owned(),
            reason: "constraint after `@` is empty".to_owned(),
        });
    }
    if raw.len() > MAX_CONSTRAINT_BYTES {
        return Err(SpecifierError::InvalidConstraint {
            constraint: raw.to_owned(),
            reason: format!("constraint exceeds {MAX_CONSTRAINT_BYTES}-byte limit"),
        });
    }
    if raw.contains('@') {
        return Err(SpecifierError::InvalidConstraint {
            constraint: raw.to_owned(),
            reason: "constraint may not contain `@`".to_owned(),
        });
    }
    VersionConstraint::parse(raw).map_err(|err| SpecifierError::InvalidConstraint {
        constraint: raw.to_owned(),
        reason: err.to_string(),
    })?;
    Ok(())
}

fn validate_ctx_token(ctx: &str) -> Result<(), SpecifierError> {
    if ctx == "0" {
        return Ok(());
    }
    if let Some(hex) = ctx.strip_prefix('p')
        && hex.len() == 32
        && hex
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return Ok(());
    }
    Err(SpecifierError::InvalidVirtualUrl {
        reason: format!("invalid peer-context token `{ctx}`"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Unit test category: parser & boundary checks for NpmSpecifier and virtual URLs.
    #[test]
    fn parses_unscoped_scoped_ranges_and_subpaths() {
        let s1 = NpmSpecifier::parse("npm:lodash").unwrap();
        assert_eq!(s1.name().as_str(), "lodash");
        assert_eq!(s1.constraint_str(), None);
        assert_eq!(s1.effective_constraint_str(), "latest");
        assert_eq!(s1.subpath(), None);
        assert_eq!(s1.canonical(), "npm:lodash");

        let s2 = NpmSpecifier::parse("npm:@scope/pkg@^1.2.3/sub/file.mjs").unwrap();
        assert_eq!(s2.name().as_str(), "@scope/pkg");
        assert_eq!(s2.name().scope(), Some("scope"));
        assert_eq!(s2.name().unscoped_name(), "pkg");
        assert_eq!(s2.constraint_str(), Some("^1.2.3"));
        assert_eq!(s2.subpath(), Some("sub/file.mjs"));

        let s3 = NpmSpecifier::parse("npm:@scope/pkg/sub.mjs").unwrap();
        assert_eq!(s3.name().as_str(), "@scope/pkg");
        assert_eq!(s3.constraint_str(), None);
        assert_eq!(s3.subpath(), Some("sub.mjs"));

        let s4 = NpmSpecifier::parse("npm:pkg@>=1.2.0,<2.0.0").unwrap();
        assert_eq!(s4.constraint_str(), Some(">=1.2.0,<2.0.0"));
        assert!(s4.constraint().is_ok());
    }

    #[test]
    fn bare_trailing_slash_is_the_package_root() {
        let (name, sub) = split_bare_package_specifier("process/").unwrap();
        assert_eq!(name.as_str(), "process");
        assert_eq!(sub, None);
        let (name, sub) = split_bare_package_specifier("punycode/").unwrap();
        assert_eq!(name.as_str(), "punycode");
        assert_eq!(sub, None);
        let (name, sub) = split_bare_package_specifier("@scope/pkg/").unwrap();
        assert_eq!(name.as_str(), "@scope/pkg");
        assert_eq!(sub, None);
        for bad in [
            "//",
            "process//",
            "process/..",
            "process/foo/",
            "",
            "../x",
            "@scope/",
        ] {
            assert!(
                split_bare_package_specifier(bad).is_err(),
                "expected `{bad}` to be rejected"
            );
        }
    }

    // Unit test category: parser & boundary checks rejecting unsafe inputs.
    #[test]
    fn rejects_invalid_specifiers_and_traversal() {
        for bad in [
            "",
            "lodash",
            "npm:",
            "npm://registry.npmjs.org/lodash/4.17.21/0/lodash.js",
            "npm:user:pass@lodash",
            "npm:lodash@",
            "npm:lodash@1.0.0/",
            "npm:lodash@1.0.0/../secret.js",
            "npm:lodash@1.0.0/./index.js",
            "npm:lodash@1.0.0/node_modules/evil.js",
            "npm:lodash@1.0.0?token=1",
            "npm:lodash@1.0.0#frag",
            "npm:lodash@1.0.0%2e%2e/a.js",
            "npm:lodash@1.0.0\\a.js",
            "npm:_leading_underscore",
            "npm:@scope",
            "npm:@scope/",
            "npm:lodash@1.2.3.4",
        ] {
            assert!(
                NpmSpecifier::parse(bad).is_err(),
                "expected `{bad}` to be rejected"
            );
        }
    }

    // Unit test category: parser round-trip for canonical virtual npm:// URLs.
    #[test]
    fn round_trips_virtual_urls() {
        let pkg = PackageName::parse("@scope/plug").unwrap();
        let url = build_virtual_url(
            "registry.npmjs.org",
            &pkg,
            "2.1.0",
            "p8f3a1c9b2e4d7a109c4e1b2f3a0d8e12",
            "dist/index.mjs",
        )
        .unwrap();
        assert_eq!(
            url.as_str(),
            "npm://registry.npmjs.org/@scope/plug/2.1.0/p8f3a1c9b2e4d7a109c4e1b2f3a0d8e12/dist/index.mjs"
        );
        let parsed = parse_virtual_url(&url).unwrap();
        assert_eq!(parsed.registry_host, "registry.npmjs.org");
        assert_eq!(parsed.name.as_str(), "@scope/plug");
        assert_eq!(parsed.version, "2.1.0");
        assert_eq!(parsed.ctx, "p8f3a1c9b2e4d7a109c4e1b2f3a0d8e12");
        assert_eq!(parsed.rel_path, "dist/index.mjs");
    }

    // Empty package-relative segments (trailing `/`, interior `//`) in a
    // virtual URL fail closed instead of being silently skipped/aliased.
    #[test]
    fn parse_virtual_url_rejects_empty_path_segments() {
        for bad_url in [
            "npm://registry.npmjs.org/demo/1.0.0/0/index.js/",
            "npm://registry.npmjs.org/demo/1.0.0/0//index.js",
            "npm://registry.npmjs.org/demo/1.0.0/0/dir//index.js",
            "npm://registry.npmjs.org/@scope/demo/1.0.0/0/index.js/",
            "npm://registry.npmjs.org/@scope/demo/1.0.0/0//index.js",
        ] {
            let url = Url::parse(bad_url).unwrap();
            assert!(
                parse_virtual_url(&url).is_err(),
                "expected `{bad_url}` rejected"
            );
        }
        // The canonical form without empty segments still parses.
        let url = Url::parse("npm://registry.npmjs.org/demo/1.0.0/0/index.js").unwrap();
        assert_eq!(parse_virtual_url(&url).unwrap().rel_path, "index.js");
    }

    // Legacy uppercase names (published before npm mandated lowercase) are
    // preserved case-exactly through specifier, bare, and virtual-URL forms.
    #[test]
    fn legacy_uppercase_package_names_round_trip_case_exactly() {
        let name = PackageName::parse("JSONStream").unwrap();
        assert_eq!(name.as_str(), "JSONStream");
        assert_eq!(name.unscoped_name(), "JSONStream");
        assert_eq!(
            NpmSpecifier::parse("npm:JSONStream@1.3.5/stream.js")
                .unwrap()
                .name()
                .as_str(),
            "JSONStream"
        );
        let (bare, sub) = split_bare_package_specifier("JSONStream/stream.js").unwrap();
        assert_eq!(bare.as_str(), "JSONStream");
        assert_eq!(sub.as_deref(), Some("stream.js"));
        let url = build_virtual_url("registry.npmjs.org", &name, "1.3.5", "0", "index.js").unwrap();
        assert_eq!(
            url.as_str(),
            "npm://registry.npmjs.org/JSONStream/1.3.5/0/index.js"
        );
        assert_eq!(parse_virtual_url(&url).unwrap().name.as_str(), "JSONStream");

        // Legacy uppercase is unscoped-only: `@scope` stays strictly
        // lowercase (as does the scoped name part), while the unscoped
        // legacy name above keeps parsing and resolving.
        assert_eq!(
            PackageName::parse("@scope/pkg").unwrap().scope(),
            Some("scope")
        );
        for bad in ["@UPPER/pkg", "@Scope/pkg", "@scope/PKG", "@UPPER/PKG"] {
            assert!(
                PackageName::parse(bad).is_err(),
                "expected scoped `{bad}` to be rejected"
            );
            assert!(
                parse_virtual_url(
                    &Url::parse(&format!("npm://registry.npmjs.org/{bad}/1.0.0/0/index.js"))
                        .unwrap()
                )
                .is_err(),
                "expected virtual URL for `{bad}` to be rejected"
            );
        }
        assert!(NpmSpecifier::parse("npm:@UPPER/pkg@1.0.0/index.js").is_err());
        assert!(split_bare_package_specifier("@UPPER/pkg/sub.js").is_err());

        for bad in [
            "",
            "_JSONStream",
            ".JSONStream",
            "..",
            "JSON Stream",
            "JSON/Stream",
            "JSON\\Stream",
            "JSONStream ",
            "J\u{00e9}ONStream",
            "JSON%53tream",
            "JSONStre\u{00e0}m",
        ] {
            assert!(
                PackageName::parse(bad).is_err(),
                "expected `{bad}` to be rejected"
            );
        }
    }

    // A standalone `#` segment is a literal directory name. It is carried
    // in canonical URLs only as `%23` and decoded back for tree lookup;
    // every other `#`/`%` encoding stays rejected.
    #[test]
    fn hash_segments_round_trip_as_percent_encoded_url_segments() {
        let (name, sub) = split_bare_package_specifier("es5-ext/string/#/contains").unwrap();
        assert_eq!(name.as_str(), "es5-ext");
        assert_eq!(sub.as_deref(), Some("string/#/contains"));
        let spec = NpmSpecifier::parse("npm:es5-ext@0.10.64/string/#/contains").unwrap();
        assert_eq!(spec.subpath(), Some("string/#/contains"));

        assert_eq!(
            validate_subpath("string/#/contains.js").unwrap(),
            "string/#/contains.js"
        );
        assert_eq!(
            validate_subpath("array/#/index.js").unwrap(),
            "array/#/index.js"
        );
        for bad in [
            "string/foo#bar",
            "string/#foo",
            "#foo/index.js",
            "a/%23",
            "a/#/../b",
        ] {
            assert!(validate_subpath(bad).is_err(), "expected `{bad}` rejected");
        }
        for bad in ["#internal", "es5-ext/#foo", "es5-ext/string/foo#bar"] {
            assert!(
                split_bare_package_specifier(bad).is_err(),
                "expected bare `{bad}` rejected"
            );
        }

        let pkg = PackageName::parse("es5-ext").unwrap();
        let url = build_virtual_url(
            "registry.npmjs.org",
            &pkg,
            "0.10.64",
            "0",
            "string/#/contains.js",
        )
        .unwrap();
        assert_eq!(
            url.as_str(),
            "npm://registry.npmjs.org/es5-ext/0.10.64/0/string/%23/contains.js"
        );
        assert!(url.fragment().is_none());
        let parsed = parse_virtual_url(&url).unwrap();
        assert_eq!(parsed.rel_path, "string/#/contains.js");

        for bad_url in [
            "npm://registry.npmjs.org/es5-ext/0.10.64/0/string/%2fcontains.js",
            "npm://registry.npmjs.org/es5-ext/0.10.64/0/string/%5ccontains.js",
            "npm://registry.npmjs.org/es5-ext/0.10.64/0/%2e%2e/secret.js",
            "npm://registry.npmjs.org/es5-ext/0.10.64/0/string/foo%23bar.js",
            "npm://registry.npmjs.org/es5-ext/0.10.64/0/string/%23foo.js",
            "npm://registry.npmjs.org/es5-ext/0.10%2e64/0/string/%23/contains.js",
            "npm://registry.npmjs.org/es5-ext/0.10.64/0/string/#/contains.js",
            "npm://registry.npmjs.org/es5-ext/0.10.64/0/string/%2523/contains.js",
        ] {
            let url = Url::parse(bad_url).unwrap();
            assert!(
                parse_virtual_url(&url).is_err(),
                "expected `{bad_url}` rejected"
            );
        }
    }

    #[test]
    fn collapse_consecutive_slashes_and_dot_slash_prefix() {
        assert_eq!(collapse_consecutive_slashes(".//index.js"), "./index.js");
        assert_eq!(collapse_consecutive_slashes("a///b//c"), "a/b/c");
        assert_eq!(collapse_consecutive_slashes("../..//x"), "../../x");
        assert_eq!(strip_dot_slash_prefix("./index.js"), Some("index.js"));
        assert_eq!(strip_dot_slash_prefix(".//index.js"), Some("index.js"));
        assert_eq!(strip_dot_slash_prefix(".///../x"), Some("../x"));
        assert_eq!(strip_dot_slash_prefix("/index.js"), None);
        assert_eq!(strip_dot_slash_prefix("index.js"), None);
        assert!(hash_only_as_standalone_segment("a/#/b"));
        assert!(!hash_only_as_standalone_segment("a/foo#bar"));
        assert!(!hash_only_as_standalone_segment("#foo/bar"));
        assert_eq!(
            encode_hash_segments("../../string/#/pad"),
            "../../string/%23/pad"
        );
    }
}
