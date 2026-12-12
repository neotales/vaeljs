//! `file:` URL to filesystem path conversions backing `node:url`.
//!
//! Enforces strict scheme, host, NUL, and percent-encoded separator checks so
//! `file:` URLs cannot smuggle remote hosts on POSIX or path separators via
//! `%2f`/`%5c`.

use std::path::{Path, PathBuf};

use url::Url;

use crate::error::NodeCoreError;

/// Maximum input byte length accepted by [`file_url_to_path`],
/// [`path_to_file_url`], [`parse_url`], and [`update_url`] (`64 KiB`).
pub const MAX_URL_BYTES: usize = 64 * 1024;

/// Parsed WHATWG URL components backing `node:url`'s `URL` class.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedUrl {
    /// Complete serialized URL (`url.href`).
    pub href: String,
    /// Serialized origin (`url.origin`).
    pub origin: String,
    /// Scheme including trailing colon (`"https:"`).
    pub protocol: String,
    /// Percent-encoded username (`url.username`).
    pub username: String,
    /// Percent-encoded password (`url.password`).
    pub password: String,
    /// Host and optional port (`"example.com:8080"` or `"example.com"`).
    pub host: String,
    /// Hostname without port (`"example.com"`).
    pub hostname: String,
    /// Decimal port string or `""`.
    pub port: String,
    /// Path component (`"/a/b"`).
    pub pathname: String,
    /// Query string including leading `"?"`, or `""`.
    pub search: String,
    /// Fragment including leading `"#"`, or `""`.
    pub hash: String,
}

/// Mutable URL component selector for [`update_url`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UrlComponent {
    /// Full URL string (`href`).
    Href,
    /// Scheme (`protocol`).
    Protocol,
    /// Username (`username`).
    Username,
    /// Password (`password`).
    Password,
    /// Host and optional port (`host`).
    Host,
    /// Hostname without port (`hostname`).
    Hostname,
    /// Port (`port`).
    Port,
    /// Path (`pathname`).
    Pathname,
    /// Query (`search`).
    Search,
    /// Fragment (`hash`).
    Hash,
}

impl UrlComponent {
    /// Parses a JS property name into a [`UrlComponent`].
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "href" => Some(Self::Href),
            "protocol" => Some(Self::Protocol),
            "username" => Some(Self::Username),
            "password" => Some(Self::Password),
            "host" => Some(Self::Host),
            "hostname" => Some(Self::Hostname),
            "port" => Some(Self::Port),
            "pathname" => Some(Self::Pathname),
            "search" => Some(Self::Search),
            "hash" => Some(Self::Hash),
            _ => None,
        }
    }
}

fn to_parsed_url(parsed: &Url) -> ParsedUrl {
    let hostname = parsed.host_str().unwrap_or("").to_owned();
    let port = parsed.port().map(|p| p.to_string()).unwrap_or_default();
    let host = if port.is_empty() {
        hostname.clone()
    } else {
        format!("{hostname}:{port}")
    };
    let search = match parsed.query() {
        Some(q) if !q.is_empty() => format!("?{q}"),
        _ => String::new(),
    };
    let hash = match parsed.fragment() {
        Some(f) if !f.is_empty() => format!("#{f}"),
        _ => String::new(),
    };
    ParsedUrl {
        href: parsed.as_str().to_owned(),
        origin: parsed.origin().ascii_serialization(),
        protocol: format!("{}:", parsed.scheme()),
        username: parsed.username().to_owned(),
        password: parsed.password().unwrap_or("").to_owned(),
        host,
        hostname,
        port,
        pathname: parsed.path().to_owned(),
        search,
        hash,
    }
}

fn validate_url_input(value: &str) -> Result<(), NodeCoreError> {
    if value.len() > MAX_URL_BYTES {
        return Err(NodeCoreError::InputTooLarge {
            limit: MAX_URL_BYTES,
            actual: Some(value.len()),
        });
    }
    if value.as_bytes().contains(&0) {
        return Err(NodeCoreError::InvalidUrl {
            reason: "URL input must not contain a NUL byte",
        });
    }
    Ok(())
}

/// Parses `input` (optionally resolved against `base`) into a [`ParsedUrl`].
pub fn parse_url(input: &str, base: Option<&str>) -> Result<ParsedUrl, NodeCoreError> {
    validate_url_input(input)?;
    let parsed = if let Some(base_str) = base {
        validate_url_input(base_str)?;
        let base_url = Url::parse(base_str).map_err(|_| NodeCoreError::InvalidUrl {
            reason: "invalid base URL",
        })?;
        base_url
            .join(input)
            .map_err(|_| NodeCoreError::InvalidUrl {
                reason: "invalid URL",
            })?
    } else {
        Url::parse(input).map_err(|_| NodeCoreError::InvalidUrl {
            reason: "invalid URL",
        })?
    };
    Ok(to_parsed_url(&parsed))
}

fn is_non_file_special_scheme(scheme: &str) -> bool {
    matches!(scheme, "http" | "https" | "ws" | "wss" | "ftp")
}

fn can_clear_host(parsed: &Url) -> bool {
    parsed.port().is_none()
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && !is_non_file_special_scheme(parsed.scheme())
}

fn clear_host(parsed: &mut Url) -> bool {
    if !can_clear_host(parsed) {
        return false;
    }
    if parsed.scheme() == "file" {
        parsed.set_host(None).is_ok()
    } else {
        parsed.set_host(Some("")).is_ok()
    }
}

/// Updates one component on `href` and returns the re-serialized [`ParsedUrl`].
pub fn update_url(
    href: &str,
    component: UrlComponent,
    value: &str,
) -> Result<ParsedUrl, NodeCoreError> {
    validate_url_input(href)?;
    validate_url_input(value)?;
    if component == UrlComponent::Href {
        return parse_url(value, None);
    }
    let mut parsed = Url::parse(href).map_err(|_| NodeCoreError::InvalidUrl {
        reason: "invalid URL",
    })?;
    match component {
        UrlComponent::Href => unreachable!(),
        UrlComponent::Protocol => {
            let scheme = value.strip_suffix(':').unwrap_or(value);
            let _ = parsed.set_scheme(scheme);
        }
        UrlComponent::Username => {
            let _ = parsed.set_username(value);
        }
        UrlComponent::Password => {
            let pw = if value.is_empty() { None } else { Some(value) };
            let _ = parsed.set_password(pw);
        }
        UrlComponent::Host => {
            if let Some(colon) = value.rfind(':')
                && !value[colon + 1..].contains(']')
            {
                let host_part = &value[..colon];
                let port_part = &value[colon + 1..];
                if host_part.is_empty() {
                    if clear_host(&mut parsed) {
                        if port_part.is_empty() {
                            let _ = parsed.set_port(None);
                        } else if let Ok(p) = port_part.parse::<u16>() {
                            let _ = parsed.set_port(Some(p));
                        }
                    }
                } else if parsed.set_host(Some(host_part)).is_ok() {
                    if port_part.is_empty() {
                        let _ = parsed.set_port(None);
                    } else if let Ok(p) = port_part.parse::<u16>() {
                        let _ = parsed.set_port(Some(p));
                    }
                }
            } else if value.is_empty() {
                if clear_host(&mut parsed) {
                    let _ = parsed.set_port(None);
                }
            } else {
                let _ = parsed.set_host(Some(value));
                let _ = parsed.set_port(None);
            }
        }
        UrlComponent::Hostname => {
            if value.is_empty() {
                clear_host(&mut parsed);
            } else {
                let _ = parsed.set_host(Some(value));
            }
        }
        UrlComponent::Port => {
            if value.is_empty() {
                let _ = parsed.set_port(None);
            } else if let Ok(p) = value.parse::<u16>() {
                let _ = parsed.set_port(Some(p));
            }
        }
        UrlComponent::Pathname => {
            parsed.set_path(value);
        }
        UrlComponent::Search => {
            let stripped = value.strip_prefix('?').unwrap_or(value);
            if stripped.is_empty() {
                parsed.set_query(None);
            } else {
                parsed.set_query(Some(stripped));
            }
        }
        UrlComponent::Hash => {
            let stripped = value.strip_prefix('#').unwrap_or(value);
            if stripped.is_empty() {
                parsed.set_fragment(None);
            } else {
                parsed.set_fragment(Some(stripped));
            }
        }
    }
    Ok(to_parsed_url(&parsed))
}

fn normalize_domain_authority(domain: &str) -> Result<Option<String>, NodeCoreError> {
    if domain.len() > MAX_URL_BYTES {
        return Err(NodeCoreError::InputTooLarge {
            limit: MAX_URL_BYTES,
            actual: Some(domain.len()),
        });
    }
    let mut cleaned = String::with_capacity(domain.len());
    for ch in domain.chars() {
        if matches!(ch, '\t' | '\n' | '\r') {
            continue;
        }
        if matches!(ch, '/' | '?' | '#' | '\\') {
            break;
        }
        if ch == '\0' {
            return Ok(None);
        }
        cleaned.push(ch);
    }
    if cleaned.is_empty() || cleaned.contains('@') {
        return Ok(None);
    }
    if cleaned.starts_with('[') {
        if !cleaned.ends_with(']') {
            return Ok(None);
        }
    } else if cleaned.contains(':') {
        return Ok(None);
    }
    Ok(Some(cleaned))
}

/// Converts an internationalized domain name to its ASCII (Punycode / UTS #46)
/// representation matching Node.js `url.domainToASCII`.
///
/// Returns an empty string when `domain` is empty or cannot be parsed as a valid
/// WHATWG URL host (never fails on malformed domain syntax). Rejects inputs larger
/// than [`MAX_URL_BYTES`].
pub fn domain_to_ascii(domain: &str) -> Result<String, NodeCoreError> {
    let Some(authority) = normalize_domain_authority(domain)? else {
        return Ok(String::new());
    };
    let candidate = format!("http://{authority}");
    let Ok(parsed) = Url::parse(&candidate) else {
        return Ok(String::new());
    };
    if !parsed.username().is_empty() || parsed.password().is_some() || parsed.port().is_some() {
        return Ok(String::new());
    }
    Ok(parsed.host_str().unwrap_or_default().to_owned())
}

/// Converts an ASCII or Punycode domain name to its Unicode (UTS #46)
/// representation matching Node.js `url.domainToUnicode`.
///
/// Returns an empty string when `domain` is empty or cannot be parsed as a valid
/// WHATWG URL host. Rejects inputs larger than [`MAX_URL_BYTES`].
pub fn domain_to_unicode(domain: &str) -> Result<String, NodeCoreError> {
    let ascii = domain_to_ascii(domain)?;
    if ascii.is_empty() || ascii.starts_with('[') {
        return Ok(ascii);
    }
    let (unicode, res) = idna::domain_to_unicode(&ascii);
    if res.is_ok() { Ok(unicode) } else { Ok(ascii) }
}

/// POSIX prefix of the virtual path [`file_url_to_path`] returns for a confined
/// `npm://` package URL. Not a real filesystem root. `createRequire` maps it
/// back to the canonical `npm://` URL.
pub const VAEL_NPM_VIRTUAL_ROOT: &str = "/__vael_npm__";

/// Returns the unparsed package tail for a virtual filesystem path.
/// A reserved spelling that is not canonical enough to resolve returns an
/// empty tail, not `None`: the caller must not pass it through to the OS.
pub fn npm_fs_path(path: &str) -> Option<String> {
    let forward = path.replace('\\', "/");
    if let Some(tail) = forward
        .strip_prefix('/')
        .map(|rest| rest.trim_start_matches('/'))
        .and_then(|rest| rest.strip_prefix(&VAEL_NPM_VIRTUAL_ROOT[1..]))
        .filter(|tail| tail.is_empty() || tail.starts_with('/'))
    {
        return Some(tail.trim_start_matches('/').to_owned());
    }
    // Reserve native aliases too, including cwd-relative paths and Windows
    // drive-qualified paths. Never interpret these as package identities or
    // consult the host filesystem beyond obtaining the working directory.
    let path = Path::new(path);
    let absolute;
    let path = if path.has_root() {
        path
    } else {
        absolute = std::path::absolute(path).ok()?;
        &absolute
    };
    use std::path::Component::{Normal, ParentDir};
    let mut depth = 0usize;
    for component in path.components() {
        match component {
            ParentDir => depth = depth.saturating_sub(1),
            Normal(name) => {
                if depth == 0 {
                    let root = &VAEL_NPM_VIRTUAL_ROOT[1..];
                    if name == root
                        || (cfg!(windows)
                            && name
                                .to_string_lossy()
                                .trim_end_matches(['.', ' '])
                                .eq_ignore_ascii_case(root))
                    {
                        return Some(String::new());
                    }
                }
                depth += 1;
            }
            _ => {}
        }
    }
    None
}

/// Converts a `file:` URL string into a local [`PathBuf`].
///
/// A canonical confined `npm://` package URL is the one exception: it becomes
/// the virtual POSIX path [`npm_url_to_virtual_path`] so `fileURLToPath(import.meta.url)`
/// inside an `npm:` module has a deterministic directory. `http:`, `https:`,
/// `ftp:`, `vael:`, and every other scheme still fail.
///
/// Rejects:
/// * empty strings, strings exceeding [`MAX_URL_BYTES`], or strings with NUL (`\0` / `%00`)
/// * non-`file:` URLs, other than a canonical `npm://` package URL
/// * non-local hosts on POSIX (anything other than empty or `"localhost"`)
/// * percent-encoded path separators (`%2f`, `%2F`, `%5c`, `%5C`) in the URL path
///
/// # Example
///
/// ```
/// use std::path::Path;
/// use vaeljs_node_core::url::{file_url_to_path, path_to_file_url};
///
/// if cfg!(windows) {
///     let p = file_url_to_path("file:///C:/hello%20world.txt").unwrap();
///     assert_eq!(p, Path::new("C:\\hello world.txt"));
/// } else {
///     let p = file_url_to_path("file:///tmp/hello%20world.txt").unwrap();
///     assert_eq!(p, Path::new("/tmp/hello world.txt"));
///     assert_eq!(path_to_file_url(&p).unwrap(), "file:///tmp/hello%20world.txt");
/// }
/// ```
pub fn file_url_to_path(url_str: &str) -> Result<PathBuf, NodeCoreError> {
    if url_str.is_empty() {
        return Err(NodeCoreError::InvalidUrl {
            reason: "file URL must not be empty",
        });
    }
    if url_str.len() > MAX_URL_BYTES {
        return Err(NodeCoreError::InputTooLarge {
            limit: MAX_URL_BYTES,
            actual: Some(url_str.len()),
        });
    }
    if url_str.as_bytes().contains(&0) {
        return Err(NodeCoreError::InvalidUrl {
            reason: "file URL must not contain a NUL byte",
        });
    }

    let parsed = Url::parse(url_str).map_err(|_| NodeCoreError::InvalidUrl {
        reason: "malformed URL",
    })?;

    if parsed.scheme() == "npm" {
        return npm_url_to_virtual_path(url_str);
    }
    if parsed.scheme() != "file" {
        return Err(NodeCoreError::InvalidUrl {
            reason: "URL scheme must be 'file:' (ERR_INVALID_URL_SCHEME)",
        });
    }

    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(NodeCoreError::InvalidUrl {
            reason: "file URL must not contain userinfo credentials",
        });
    }

    let raw_path = parsed.path();
    if contains_disallowed_percent_escape(raw_path) {
        return Err(NodeCoreError::InvalidUrl {
            reason: "file URL path must not contain encoded NUL or path separators",
        });
    }
    if is_bare_drive_url_path(raw_path) {
        return Err(NodeCoreError::InvalidUrl {
            reason: "file URL with a Windows drive letter must include a path separator after ':'",
        });
    }

    #[cfg(not(windows))]
    {
        if let Some(host) = parsed.host_str()
            && !host.is_empty()
            && !host.eq_ignore_ascii_case("localhost")
        {
            return Err(NodeCoreError::InvalidUrl {
                reason: "file URL host must be empty or localhost on POSIX",
            });
        }
    }

    let path = parsed
        .to_file_path()
        .map_err(|()| NodeCoreError::InvalidUrl {
            reason: "file URL could not be converted to a local filesystem path",
        })?;

    if !path.is_absolute() {
        return Err(NodeCoreError::InvalidUrl {
            reason: "file URL must resolve to an absolute local path",
        });
    }
    if path.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(NodeCoreError::InvalidUrl {
            reason: "decoded file path must not contain a NUL byte",
        });
    }

    Ok(path)
}

/// Converts an absolute local [`Path`] into a canonical `file:` URL string.
///
/// Rejects empty paths, relative paths, paths containing NUL bytes, and paths
/// exceeding [`MAX_URL_BYTES`].
///
/// # Example
///
/// ```
/// use std::path::Path;
/// use vaeljs_node_core::url::path_to_file_url;
///
/// if cfg!(windows) {
///     assert_eq!(path_to_file_url(Path::new("C:\\a b\\c.txt")).unwrap(), "file:///C:/a%20b/c.txt");
/// } else {
///     assert_eq!(path_to_file_url(Path::new("/a b/c.txt")).unwrap(), "file:///a%20b/c.txt");
/// }
/// ```
pub fn path_to_file_url(path: impl AsRef<Path>) -> Result<String, NodeCoreError> {
    let path = path.as_ref();
    let bytes = path.as_os_str().as_encoded_bytes();
    if bytes.is_empty() {
        return Err(NodeCoreError::InvalidPath {
            reason: "path must not be empty",
        });
    }
    if bytes.len() > MAX_URL_BYTES {
        return Err(NodeCoreError::InputTooLarge {
            limit: MAX_URL_BYTES,
            actual: Some(bytes.len()),
        });
    }
    if bytes.contains(&0) {
        return Err(NodeCoreError::InvalidPath {
            reason: "path must not contain a NUL byte",
        });
    }
    if !path.is_absolute() {
        return Err(NodeCoreError::InvalidPath {
            reason: "path_to_file_url requires an absolute path",
        });
    }

    let url = Url::from_file_path(path).map_err(|()| NodeCoreError::InvalidPath {
        reason: "path could not be represented as a file URL",
    })?;
    Ok(url.into())
}

/// Virtual POSIX path for a canonical `npm://` package URL.
///
/// `npm://registry.npmjs.org/pkg/1.0.0/0/lib/index.js` becomes
/// `/__vael_npm__/registry.npmjs.org/pkg/1.0.0/0/lib/index.js`. Scoped names
/// keep the `@scope` segment. The host must be a registry hostname or IP, with
/// an optional port. `.`, `..`, control characters, and a path that still
/// contains `..` or `.` after the join are rejected.
pub fn npm_url_to_virtual_path(url_str: &str) -> Result<PathBuf, NodeCoreError> {
    let canonical = canonical_npm_url(url_str)?;
    let parsed = Url::parse(&canonical).map_err(|_| NodeCoreError::InvalidUrl {
        reason: "malformed npm URL",
    })?;
    let host = parsed.host_str().ok_or(NodeCoreError::InvalidUrl {
        reason: "npm URL is missing a registry host",
    })?;
    let path = parsed.path().trim_start_matches('/');
    let joined = PathBuf::from(format!("{VAEL_NPM_VIRTUAL_ROOT}/{host}/{path}"));
    if joined.components().any(|component| {
        matches!(
            component,
            std::path::Component::ParentDir | std::path::Component::CurDir
        )
    }) {
        return Err(NodeCoreError::InvalidUrl {
            reason: "npm URL path escapes the confined virtual root",
        });
    }
    Ok(joined)
}

/// Maps a `createRequire` filename back to a canonical `npm://` URL.
///
/// Accepts an `npm://` URL or a virtual path below [`VAEL_NPM_VIRTUAL_ROOT`].
/// A virtual path is normalized for platform separators before the directory
/// check, so `dir + path.sep` also anchors a `createRequire` (the native
/// separator may be `\`).
///
/// Returns `Ok(None)` for input that is not npm input at all (`file:` URLs and
/// real filesystem paths), so the caller can fall back to its local check.
/// Returns `Err` when the input *is* npm input — it starts with `npm://` or a
/// component-delimited virtual root — but is malformed, or when it contains a
/// control character. Callers must fail closed on `Err`; they must not re-parse
/// the raw text, because that would accept a spelling this helper rejected.
#[must_use = "an npm filename that looks like npm input but fails to map must be refused"]
pub fn confined_npm_filename(filename: &str) -> Result<Option<String>, NodeCoreError> {
    // Reject control characters before trimming: `trim()` would silently accept
    // a value whose control prefix/suffix is not part of the path.
    if filename.chars().any(char::is_control) {
        return Err(NodeCoreError::InvalidUrl {
            reason: "confined npm filename contains a control character",
        });
    }
    let trimmed = filename.trim();
    if trimmed.starts_with("npm://") {
        return canonical_npm_url(trimmed).map(Some);
    }
    // Virtual paths arrive through the platform path layer, so normalize both
    // separators before deciding whether the last component is a directory.
    // Raw `npm://` URLs above keep strict, separator-free URL syntax.
    let forward = trimmed.replace('\\', "/");
    if !is_confined_virtual_path(&forward) {
        return Ok(None);
    }
    let candidate = if forward.ends_with('/') {
        format!("{forward}__create_require__")
    } else {
        forward
    };
    virtual_path_to_npm_url(&candidate).map(Some)
}

/// Returns whether `path` is [`VAEL_NPM_VIRTUAL_ROOT`] or a path below it.
///
/// The prefix must end at a component boundary: `/__vael_npm__evil` is not a
/// confined virtual path. `path` is expected to use `/` separators.
fn is_confined_virtual_path(path: &str) -> bool {
    path == VAEL_NPM_VIRTUAL_ROOT
        || path
            .strip_prefix(VAEL_NPM_VIRTUAL_ROOT)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn virtual_path_to_npm_url(path: &str) -> Result<String, NodeCoreError> {
    let forward = path.replace('\\', "/");
    let rest = forward
        .strip_prefix(VAEL_NPM_VIRTUAL_ROOT)
        .filter(|rest| rest.is_empty() || rest.starts_with('/'))
        .ok_or(NodeCoreError::InvalidUrl {
            reason: "path is not a confined npm virtual path",
        })?;
    // Normalize the virtual filesystem spelling before building a URL. The
    // path layer can produce `..` for a directory anchor (`src/../`), and URL
    // parsing would otherwise collapse it invisibly. Popping past the virtual
    // root is an escape, not a filename.
    let mut components: Vec<&str> = Vec::new();
    for component in rest.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                if components.pop().is_none() {
                    return Err(NodeCoreError::InvalidUrl {
                        reason: "confined npm virtual path escapes its root",
                    });
                }
            }
            other => components.push(other),
        }
    }
    if components.is_empty() {
        return Err(NodeCoreError::InvalidUrl {
            reason: "confined npm virtual path is missing a package",
        });
    }
    canonical_npm_url(&format!("npm://{}", components.join("/")))
}

fn canonical_npm_url(url_str: &str) -> Result<String, NodeCoreError> {
    if url_str.is_empty()
        || url_str.len() > MAX_URL_BYTES
        || url_str.chars().any(|ch| ch == '\0' || ch.is_control())
    {
        return Err(NodeCoreError::InvalidUrl {
            reason: "npm URL is empty, too long, or contains a control character",
        });
    }
    // The WHATWG parser resolves `.` / `..` and their percent-encoded spellings
    // before `path_segments` is available, so a literal segment check after
    // parsing cannot see them. Reject the raw spelling first: a URL whose
    // segments collapse is not the same instance/path the text claims.
    if url_str
        .split('/')
        .any(|segment| segment == "." || segment == "..")
        || url_str.as_bytes().windows(3).any(|window| {
            window[0] == b'%'
                && window[1].eq_ignore_ascii_case(&b'2')
                && window[2].eq_ignore_ascii_case(&b'e')
        })
    {
        return Err(NodeCoreError::InvalidUrl {
            reason: "npm URL path contains a dot segment",
        });
    }
    let parsed = Url::parse(url_str).map_err(|_| NodeCoreError::InvalidUrl {
        reason: "malformed npm URL",
    })?;
    validate_npm_package_url(&parsed)?;
    Ok(parsed.to_string())
}

/// Structural check for a confined `npm://` package URL. No npm-crate dependency.
fn validate_npm_package_url(url: &Url) -> Result<(), NodeCoreError> {
    if url.scheme() != "npm" {
        return Err(NodeCoreError::InvalidUrl {
            reason: "URL scheme must be 'file:' (ERR_INVALID_URL_SCHEME)",
        });
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(NodeCoreError::InvalidUrl {
            reason: "npm URL must not contain credentials",
        });
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(NodeCoreError::InvalidUrl {
            reason: "npm URL must not contain a query or fragment",
        });
    }
    validate_npm_registry_host(url)?;
    let segments: Vec<&str> = url
        .path_segments()
        .ok_or(NodeCoreError::InvalidUrl {
            reason: "npm URL has no path",
        })?
        .filter(|segment| !segment.is_empty())
        .collect();
    let file_start = if segments.first().is_some_and(|seg| seg.starts_with('@')) {
        4
    } else {
        3
    };
    if segments.len() <= file_start {
        return Err(NodeCoreError::InvalidUrl {
            reason: "npm URL is not a canonical package file URL",
        });
    }
    let ctx = segments[file_start - 1];
    if !is_ctx_token(ctx) {
        return Err(NodeCoreError::InvalidUrl {
            reason: "npm URL has an invalid package context",
        });
    }
    for segment in &segments {
        if *segment == "."
            || *segment == ".."
            || segment
                .chars()
                .any(|ch| ch.is_control() || ch.is_whitespace())
            || segment.contains('%')
            || segment.contains('\\')
            || segment.contains('/')
            || segment.eq_ignore_ascii_case("node_modules")
        {
            return Err(NodeCoreError::InvalidUrl {
                reason: "npm URL path is not canonical",
            });
        }
    }
    Ok(())
}

fn validate_npm_registry_host(url: &Url) -> Result<(), NodeCoreError> {
    let host = url.host_str().ok_or(NodeCoreError::InvalidUrl {
        reason: "npm URL is missing a registry host",
    })?;
    if host.is_empty()
        || host == "."
        || host == ".."
        || host.chars().any(|ch| {
            ch.is_control()
                || ch.is_whitespace()
                || matches!(ch, '/' | '\\' | '%' | '\0' | '@' | '?' | '#' | '[' | ']')
        })
    {
        return Err(NodeCoreError::InvalidUrl {
            reason: "npm URL host is not a registry hostname",
        });
    }
    match url.host() {
        Some(url::Host::Ipv4(_)) | Some(url::Host::Ipv6(_)) => Ok(()),
        Some(url::Host::Domain(domain)) if is_registry_hostname(domain) => Ok(()),
        _ => Err(NodeCoreError::InvalidUrl {
            reason: "npm URL host is not a registry hostname",
        }),
    }
}

/// LDH hostname: labels of ASCII letters, digits, and hyphens, no empty label.
fn is_registry_hostname(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 || host.starts_with('.') || host.ends_with('.') {
        return false;
    }
    host.split('.').all(|label| {
        let bytes = label.as_bytes();
        !bytes.is_empty()
            && bytes.len() <= 63
            && !bytes.first().is_some_and(|byte| *byte == b'-')
            && !bytes.last().is_some_and(|byte| *byte == b'-')
            && bytes
                .iter()
                .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
    })
}

fn is_ctx_token(ctx: &str) -> bool {
    if ctx == "0" {
        return true;
    }
    let Some(hex) = ctx.strip_prefix('p') else {
        return false;
    };
    hex.len() == 32
        && hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

fn is_bare_drive_url_path(raw_path: &str) -> bool {
    let bytes = raw_path.as_bytes();
    if bytes.len() < 3 || bytes[0] != b'/' || !bytes[1].is_ascii_alphabetic() {
        return false;
    }
    if bytes[2] == b':' {
        return bytes.get(3).copied() != Some(b'/');
    }
    if bytes.len() >= 5
        && bytes[2] == b'%'
        && bytes[3] == b'3'
        && bytes[4].eq_ignore_ascii_case(&b'a')
    {
        return bytes.get(5).copied() != Some(b'/');
    }
    false
}

fn contains_disallowed_percent_escape(raw_path: &str) -> bool {
    let bytes = raw_path.as_bytes();
    let mut i = 0;
    while i + 2 < bytes.len() {
        if bytes[i] == b'%' {
            let hi = bytes[i + 1].to_ascii_lowercase();
            let lo = bytes[i + 2].to_ascii_lowercase();
            if matches!((hi, lo), (b'0', b'0') | (b'2', b'f') | (b'5', b'c')) {
                return true;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::NodeCoreErrorCode;

    #[test]
    fn npm_package_url_is_a_virtual_posix_path_and_other_schemes_stay_rejected() {
        let url = "npm://registry.npmjs.org/yargs/18.2.1/0/lib/platform-shims/esm.mjs";
        let path = file_url_to_path(url).unwrap();
        assert_eq!(
            path,
            PathBuf::from(
                "/__vael_npm__/registry.npmjs.org/yargs/18.2.1/0/lib/platform-shims/esm.mjs"
            )
        );
        assert_eq!(
            confined_npm_filename(path.to_str().unwrap())
                .unwrap()
                .as_deref(),
            Some(url)
        );
        assert_eq!(confined_npm_filename(url).unwrap().as_deref(), Some(url));
        assert_eq!(confined_npm_filename("file:///tmp/x.js").unwrap(), None);
        assert_eq!(confined_npm_filename("/tmp/x.js").unwrap(), None);
        assert_eq!(confined_npm_filename("/__vael_npm__evil/x").unwrap(), None);
        assert!(confined_npm_filename("/__vael_npm__/").is_err());
        assert!(
            confined_npm_filename("npm://registry.npmjs.org/pkg/1.0.0/0/../escape.js").is_err()
        );
        assert!(confined_npm_filename("npm://bad").is_err());
        assert!(confined_npm_filename("npm://registry.npmjs.org/pkg/1.0.0/0/ind\n ex.js").is_err());
        assert!(file_url_to_path("npm://registry.npmjs.org/pkg/1.0.0/0/../escape.js").is_err());
        assert!(file_url_to_path("npm://registry.npmjs.org:443/pkg/1.0.0/0/index.js").is_ok());
        for scheme in [
            "https://example.com/a",
            "http://example.com/a",
            "ftp://example.com/a",
            "vael:assert",
        ] {
            let err = file_url_to_path(scheme).unwrap_err();
            assert_eq!(err.code(), NodeCoreErrorCode::InvalidUrl, "{scheme}");
            assert!(
                err.to_string().contains("ERR_INVALID_URL_SCHEME"),
                "{scheme}: {err}"
            );
        }
    }

    #[test]
    fn npm_url_rejects_dot_hosts_and_control_characters() {
        for url in [
            "npm://../etc/passwd/0/shadow",
            "npm://../../etc/passwd/0/shadow",
            "npm://./pkg/1.0.0/0/index.js",
            "npm://registry.npmjs.org/pkg/1.0.0/0/ind\u{0001}ex.js",
            "npm://registry.npmjs.org/pkg/1.0.0/0/ind\u{001f}ex.js",
            "npm://registry.npmjs.org/pkg/1.0.0/0/ind\u{007f}ex.js",
            "npm://reg\u{0001}istry.npmjs.org/pkg/1.0.0/0/index.js",
            "npm://registry npmjs.org/pkg/1.0.0/0/index.js",
        ] {
            assert!(
                file_url_to_path(url).is_err(),
                "fileURLToPath accepted {url:?}"
            );
            assert!(
                confined_npm_filename(url).is_err(),
                "confined filename accepted {url:?}"
            );
        }
    }

    #[test]
    fn rejects_non_file_schemes_and_encoded_separators() {
        assert_eq!(
            file_url_to_path("https://example.com/a")
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::InvalidUrl
        );
        assert_eq!(
            file_url_to_path("file:///tmp/a%2fb").unwrap_err().code(),
            NodeCoreErrorCode::InvalidUrl
        );
        assert_eq!(
            file_url_to_path("file:///tmp/a%2Fb").unwrap_err().code(),
            NodeCoreErrorCode::InvalidUrl
        );
        assert_eq!(
            file_url_to_path("file:///tmp/a%5cb").unwrap_err().code(),
            NodeCoreErrorCode::InvalidUrl
        );
        assert_eq!(
            file_url_to_path("file:///tmp/a%00b").unwrap_err().code(),
            NodeCoreErrorCode::InvalidUrl
        );
        assert_eq!(
            file_url_to_path("file:///C:").unwrap_err().code(),
            NodeCoreErrorCode::InvalidUrl
        );
        assert_eq!(
            file_url_to_path("file:///c:rel").unwrap_err().code(),
            NodeCoreErrorCode::InvalidUrl
        );
        assert_eq!(
            file_url_to_path("file:///C%3A").unwrap_err().code(),
            NodeCoreErrorCode::InvalidUrl
        );
        assert_eq!(
            path_to_file_url("relative/file.txt").unwrap_err().code(),
            NodeCoreErrorCode::InvalidPath
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn posix_accepts_localhost_and_rejects_remote_host() {
        assert_eq!(
            file_url_to_path("file://localhost/tmp/test.txt").unwrap(),
            Path::new("/tmp/test.txt")
        );
        assert_eq!(
            file_url_to_path("file://remote.host/tmp/test.txt")
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::InvalidUrl
        );
    }

    #[test]
    fn empty_host_and_hostname_updates_ignore_ports_credentials_and_special_schemes() {
        let res = update_url("sc://test:12/", UrlComponent::Host, "").unwrap();
        assert_eq!(res.href, "sc://test:12/");

        let res_hn = update_url("sc://test:12/", UrlComponent::Hostname, "").unwrap();
        assert_eq!(res_hn.href, "sc://test:12/");

        let res_auth = update_url("sc://user@test/", UrlComponent::Host, "").unwrap();
        assert_eq!(res_auth.href, "sc://user@test/");

        let res_http = update_url("http://example.com/", UrlComponent::Host, "").unwrap();
        assert_eq!(res_http.href, "http://example.com/");

        let res_clear = update_url("sc://test/path", UrlComponent::Host, "").unwrap();
        assert_eq!(res_clear.href, "sc:///path");

        let res_file = update_url("file://hi/x", UrlComponent::Host, "").unwrap();
        assert_eq!(res_file.href, "file:///x");
    }

    #[test]
    fn domain_to_ascii_and_unicode_match_node_idna_behavior() {
        assert_eq!(domain_to_ascii("").unwrap(), "");
        assert_eq!(domain_to_unicode("").unwrap(), "");
        assert_eq!(
            domain_to_ascii("español.com").unwrap(),
            "xn--espaol-zwa.com"
        );
        assert_eq!(domain_to_unicode("español.com").unwrap(), "español.com");
        assert_eq!(
            domain_to_ascii("Bücher.example").unwrap(),
            "xn--bcher-kva.example"
        );
        assert_eq!(
            domain_to_unicode("Bücher.example").unwrap(),
            "bücher.example"
        );
        assert_eq!(
            domain_to_unicode("xn--bcher-kva.example").unwrap(),
            "bücher.example"
        );
        assert_eq!(domain_to_ascii("faß.de").unwrap(), "xn--fa-hia.de");
        assert_eq!(domain_to_unicode("faß.de").unwrap(), "faß.de");
        assert_eq!(domain_to_unicode("xn--zca.de").unwrap(), "ß.de");
        assert_eq!(domain_to_ascii("127.0.0.1").unwrap(), "127.0.0.1");
        assert_eq!(domain_to_ascii("123").unwrap(), "0.0.0.123");
        assert_eq!(domain_to_ascii("[2001:db8::1]").unwrap(), "[2001:db8::1]");
        assert_eq!(domain_to_unicode("[2001:db8::1]").unwrap(), "[2001:db8::1]");
        assert_eq!(domain_to_ascii("::1").unwrap(), "");
        assert_eq!(domain_to_ascii("[2001:db8::1]:80").unwrap(), "");
        assert_eq!(domain_to_ascii("bad domain!").unwrap(), "");
        assert_eq!(domain_to_unicode("bad domain!").unwrap(), "");
        assert_eq!(domain_to_ascii("a/b").unwrap(), "a");
        assert_eq!(domain_to_ascii("a/b\0").unwrap(), "a");
        assert_eq!(domain_to_unicode("a/b\0").unwrap(), "a");
        assert_eq!(domain_to_ascii("a?b\0").unwrap(), "a");
        assert_eq!(domain_to_unicode("a#b\0").unwrap(), "a");
        assert_eq!(domain_to_ascii("a\\b\0").unwrap(), "a");
        assert_eq!(
            domain_to_ascii("español.com/x\0").unwrap(),
            "xn--espaol-zwa.com"
        );
        assert_eq!(domain_to_unicode("español.com/x\0").unwrap(), "español.com");
        assert_eq!(domain_to_ascii("a\0b").unwrap(), "");
        assert_eq!(domain_to_unicode("a\0b").unwrap(), "");
        assert_eq!(domain_to_ascii("a\0/b").unwrap(), "");
        assert_eq!(domain_to_unicode("a\0/b").unwrap(), "");
        assert_eq!(domain_to_ascii("a:80").unwrap(), "");
        assert_eq!(domain_to_ascii("u@a.com").unwrap(), "");
        assert_eq!(domain_to_ascii("xn--").unwrap(), "");
        assert_eq!(domain_to_unicode("xn--").unwrap(), "");
        assert_eq!(domain_to_ascii("example.com.").unwrap(), "example.com.");
    }
}
