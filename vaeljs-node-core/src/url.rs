//! `file:` URL to filesystem path conversions backing `node:url`.
//!
//! Enforces strict scheme, host, NUL, and percent-encoded separator checks so
//! `file:` URLs cannot smuggle remote hosts on POSIX or path separators via
//! encoded separators. The check is dialect-aware: POSIX rejects `%2f`
//! (encoded `/`) but permits `%5c` (a literal backslash filename character),
//! while Windows rejects both; `%00` is rejected in both dialects.

use std::path::{Path, PathBuf};

use url::Url;
use vaeljs_builtins::web_url::WebUrlError;
pub use vaeljs_builtins::web_url::{MAX_URL_BYTES, ParsedUrl, UrlComponent};

use crate::error::NodeCoreError;

fn map_web_url_error(err: WebUrlError) -> NodeCoreError {
    match err {
        WebUrlError::InputTooLarge { limit, actual } => NodeCoreError::InputTooLarge {
            limit,
            actual: Some(actual),
        },
        WebUrlError::InvalidUrl { reason } => NodeCoreError::InvalidUrl { reason },
    }
}

/// Parses `input` (optionally resolved against `base`) into a [`ParsedUrl`].
pub fn parse_url(input: &str, base: Option<&str>) -> Result<ParsedUrl, NodeCoreError> {
    vaeljs_builtins::web_url::parse_url(input, base).map_err(map_web_url_error)
}

/// Updates one component on `href` and returns the re-serialized [`ParsedUrl`].
pub fn update_url(
    href: &str,
    component: UrlComponent,
    value: &str,
) -> Result<ParsedUrl, NodeCoreError> {
    vaeljs_builtins::web_url::update_url(href, component, value).map_err(map_web_url_error)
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
    // Drive-qualified Windows spellings (`C:/__vael_npm__/…`) match the
    // same virtual root as the POSIX spelling.
    let bytes = forward.as_bytes();
    let unrooted = if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        &forward[2..]
    } else {
        forward.as_str()
    };
    if let Some(tail) = unrooted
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
/// * percent-encoded path separators for the requested dialect (`%2f` in
///   both dialects, `%5c` in Windows mode only; POSIX permits `%5c`)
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
    file_url_to_path_with_windows(url_str, None)
}

/// Converts a `file:` URL string into a local [`PathBuf`], optionally forcing
/// the Windows (`Some(true)`) or POSIX (`Some(false)`) interpretation
/// regardless of the host platform, matching Node's
/// `fileURLToPath(url, { windows })` option. `None` uses the native platform.
pub fn file_url_to_path_with_windows(
    url_str: &str,
    windows: Option<bool>,
) -> Result<PathBuf, NodeCoreError> {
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
        reason: "Invalid URL",
    })?;

    if parsed.scheme() == "npm" {
        return npm_url_to_virtual_path(url_str);
    }
    if parsed.scheme() != "file" {
        return Err(NodeCoreError::InvalidUrlScheme {
            reason: "The URL must be of scheme file",
        });
    }

    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(NodeCoreError::InvalidUrl {
            reason: "Invalid URL",
        });
    }

    let windows_mode = windows.unwrap_or(cfg!(windows));
    if contains_disallowed_percent_escape(parsed.path(), windows_mode) {
        return Err(NodeCoreError::InvalidFileUrlPath {
            reason: "File URL path must not include encoded / or \\ characters",
        });
    }

    let path = if windows_mode {
        windows_file_url_to_path(&parsed)?
    } else {
        posix_file_url_to_path(&parsed)?
    };

    if path.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(NodeCoreError::InvalidFileUrlPath {
            reason: "File URL path must not include encoded \\0 characters",
        });
    }

    Ok(path)
}

/// Raw-byte variant of [`file_url_to_path_with_windows`] backing
/// `fileURLToPathBuffer(url, options)`: percent-decoding is byte-oriented
/// (no UTF-8 validity requirement), so non-UTF-8 POSIX filenames such as
/// `file:///tmp/%FF` round-trip as raw `0xFF` bytes. Validation (scheme,
/// host, NUL, dialect-aware encoded-separator rules) is identical.
pub fn file_url_to_path_bytes_with_windows(
    url_str: &str,
    windows: Option<bool>,
) -> Result<Vec<u8>, NodeCoreError> {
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
        reason: "Invalid URL",
    })?;
    if parsed.scheme() == "npm" {
        return Ok(npm_url_to_virtual_path(url_str)?
            .as_os_str()
            .as_encoded_bytes()
            .to_vec());
    }
    if parsed.scheme() != "file" {
        return Err(NodeCoreError::InvalidUrlScheme {
            reason: "The URL must be of scheme file",
        });
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(NodeCoreError::InvalidUrl {
            reason: "Invalid URL",
        });
    }
    let windows_mode = windows.unwrap_or(cfg!(windows));
    if contains_disallowed_percent_escape(parsed.path(), windows_mode) {
        return Err(NodeCoreError::InvalidFileUrlPath {
            reason: "File URL path must not include encoded / or \\ characters",
        });
    }
    if windows_mode {
        windows_file_url_to_path_bytes(&parsed)
    } else {
        if let Some(host) = parsed.host_str()
            && !host.is_empty()
            && !host.eq_ignore_ascii_case("localhost")
        {
            return Err(NodeCoreError::InvalidFileUrlHost {
                reason: "File URL host must be \"localhost\" or empty on POSIX",
            });
        }
        // Buffer variant: malformed percent sequences survive literally
        // (`%zz`, `%2`, trailing `%`), matching Node's
        // `fileURLToPathBuffer`. The disallowed-escape scan above still
        // rejects well-formed `%00` / `%2f` (and Windows `%5c`), and the
        // NUL check below rejects decoded NULs.
        let bytes = percent_decode_bytes_lenient(parsed.path().as_bytes());
        if bytes.first() != Some(&b'/') || bytes.contains(&0) {
            return Err(NodeCoreError::InvalidFileUrlPath {
                reason: "File URL path must be absolute",
            });
        }
        Ok(bytes)
    }
}

fn windows_file_url_to_path_bytes(parsed: &Url) -> Result<Vec<u8>, NodeCoreError> {
    let host = parsed.host_str().unwrap_or_default();
    let segments = parsed
        .path_segments()
        .ok_or(NodeCoreError::InvalidFileUrlPath {
            reason: "File URL path must be absolute",
        })?;
    let mut decoded: Vec<Vec<u8>> = Vec::new();
    for segment in segments {
        decoded.push(percent_decode_bytes_lenient(segment.as_bytes()));
    }
    let mut out: Vec<u8> = Vec::new();
    if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
        out.extend_from_slice(b"\\\\");
        out.extend_from_slice(host.as_bytes());
        for segment in &decoded {
            out.push(b'\\');
            out.extend_from_slice(segment);
        }
        if out.contains(&0) {
            return Err(NodeCoreError::InvalidFileUrlPath {
                reason: "File URL path must not include encoded \\0 characters",
            });
        }
        return Ok(out);
    }
    let first = decoded.first().ok_or(NodeCoreError::InvalidFileUrlPath {
        reason: "File URL path must be absolute",
    })?;
    if first.len() >= 2 && first[0].is_ascii_alphabetic() && first[1] == b':' {
        for (idx, segment) in decoded.iter().enumerate() {
            if idx > 0 {
                out.push(b'\\');
            }
            out.extend_from_slice(segment);
        }
        if out.contains(&0) {
            return Err(NodeCoreError::InvalidFileUrlPath {
                reason: "File URL path must not include encoded \\0 characters",
            });
        }
        return Ok(out);
    }
    Err(NodeCoreError::InvalidFileUrlPath {
        reason: "File URL path must be absolute",
    })
}

fn posix_file_url_to_path(parsed: &Url) -> Result<PathBuf, NodeCoreError> {
    if let Some(host) = parsed.host_str()
        && !host.is_empty()
        && !host.eq_ignore_ascii_case("localhost")
    {
        return Err(NodeCoreError::InvalidFileUrlHost {
            reason: "File URL host must be \"localhost\" or empty on POSIX",
        });
    }

    // Strict string API on BOTH Unix and Windows hosts: strict percent
    // decoding plus strict UTF-8 validation (never `Url::to_file_path` on
    // Unix, which silently accepts `%zz` literally and `%FF` as a raw
    // non-UTF-8 byte, and never lenient/lossy decoding on Windows). The
    // byte variant (`file_url_to_path_bytes_with_windows`) keeps its
    // lenient buffer semantics. Decoding `parsed.path()` directly also
    // preserves a bare drive segment verbatim (`/C:` stays `/C:`, while
    // a real trailing slash in `/C:/` is kept) in every host dialect.
    let path = PathBuf::from(percent_decode_file_path(parsed.path())?);

    // Absoluteness is judged in the requested POSIX dialect (a leading
    // `/`), never with the host-native `Path::is_absolute` — on a Windows
    // host `/tmp/x` is not host-absolute but is a valid POSIX result.
    let encoded = path.as_os_str().as_encoded_bytes();
    if encoded.first() != Some(&b'/') {
        return Err(NodeCoreError::InvalidFileUrlPath {
            reason: "File URL path must be absolute",
        });
    }
    Ok(path)
}

fn decoded_path_segments(parsed: &Url) -> Result<Vec<String>, NodeCoreError> {
    let segments = parsed
        .path_segments()
        .ok_or(NodeCoreError::InvalidFileUrlPath {
            reason: "File URL path must be absolute",
        })?;
    let mut out = Vec::new();
    for segment in segments {
        out.push(percent_decode_file_path(segment)?);
    }
    Ok(out)
}

fn windows_file_url_to_path(parsed: &Url) -> Result<PathBuf, NodeCoreError> {
    let host = parsed.host_str().unwrap_or_default();
    let segments = decoded_path_segments(parsed)?;
    if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
        let mut result = format!("\\\\{host}");
        for segment in &segments {
            result.push('\\');
            result.push_str(segment);
        }
        return Ok(PathBuf::from(result));
    }
    let first = segments.first().ok_or(NodeCoreError::InvalidFileUrlPath {
        reason: "File URL path must be absolute",
    })?;
    let first_bytes = first.as_bytes();
    if first_bytes.len() >= 2 && first_bytes[0].is_ascii_alphabetic() && first_bytes[1] == b':' {
        return Ok(PathBuf::from(segments.join("\\")));
    }
    Err(NodeCoreError::InvalidFileUrlPath {
        reason: "File URL path must be absolute",
    })
}

/// Lenient percent-decoding: a `%` not followed by two hex digits is
/// copied literally (Node's `fileURLToPathBuffer` behavior). The strict
/// string variant (`percent_decode_bytes_strict`) is unchanged.
fn percent_decode_bytes_lenient(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' && i + 2 < raw.len() {
            let hi = (raw[i + 1] as char).to_digit(16);
            let lo = (raw[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push(((hi << 4) | lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(raw[i]);
        i += 1;
    }
    out
}

/// Converts a local [`Path`] into a canonical `file:` URL string.
///
/// Empty and relative paths are resolved against the current working
/// directory, `.`/`..` segments are normalized lexically, and a trailing
/// path separator is preserved. Rejects paths containing NUL bytes and paths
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
    let trailing_separator = bytes
        .last()
        .is_some_and(|byte| *byte == b'/' || (cfg!(windows) && *byte == b'\\'));

    // Node resolves relative and empty paths against the current working
    // directory (NURL-11/12) and normalizes `.`/`..` segments lexically.
    let owned_absolute: PathBuf = if bytes.is_empty() {
        std::env::current_dir().map_err(|_| NodeCoreError::InvalidPath {
            reason: "current working directory is unavailable",
        })?
    } else if path.is_absolute() {
        path.to_owned()
    } else {
        std::path::absolute(path).map_err(|_| NodeCoreError::InvalidPath {
            reason: "path could not be made absolute",
        })?
    };
    let normalized = normalize_path_components(&owned_absolute);

    #[cfg(any(unix, windows))]
    {
        let url = Url::from_file_path(&normalized).map_err(|()| NodeCoreError::InvalidPath {
            reason: "path could not be represented as a file URL",
        })?;
        let mut url_string: String = url.into();
        if trailing_separator && !url_string.ends_with('/') {
            url_string.push('/');
        }
        Ok(url_string)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let raw = normalized
            .to_str()
            .ok_or_else(|| NodeCoreError::InvalidPath {
                reason: "path must be valid UTF-8 on this platform",
            })?;
        let mut out = String::from("file://");
        for byte in raw.bytes() {
            if byte.is_ascii_alphanumeric()
                || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/' | b':')
            {
                out.push(char::from(byte));
            } else {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
        if trailing_separator && !out.ends_with('/') {
            out.push('/');
        }
        Ok(out)
    }
}

/// Converts a path string into a `file:` URL string, optionally forcing
/// the Windows (`Some(true)`) or POSIX (`Some(false)`) interpretation
/// regardless of host, matching Node's `pathToFileURL(path, { windows })`.
/// `None` uses the native platform. In Windows mode backslashes are
/// separators (`C:\x` → `file:///C:/x`); in POSIX mode a backslash is a
/// literal filename character (`/tmp/a\b` → `file:///tmp/a%5Cb`). The
/// conversion is purely lexical on the requested dialect's separators:
/// relative and empty paths resolve against the current directory and
/// `.`/`..` segments normalize without touching host path APIs.
pub fn path_to_file_url_with_windows(
    path: &str,
    windows: Option<bool>,
) -> Result<String, NodeCoreError> {
    if path.len() > MAX_URL_BYTES {
        return Err(NodeCoreError::InputTooLarge {
            limit: MAX_URL_BYTES,
            actual: Some(path.len()),
        });
    }
    if path.as_bytes().contains(&0) {
        return Err(NodeCoreError::InvalidPath {
            reason: "path must not contain a NUL byte",
        });
    }
    let windows_mode = windows.unwrap_or(cfg!(windows));
    let trailing_separator = if windows_mode {
        path.ends_with('/') || path.ends_with('\\')
    } else {
        path.ends_with('/')
    };

    let cwd_string = std::env::current_dir()
        .map(|dir| dir.to_string_lossy().into_owned())
        .unwrap_or_default();
    let cwd_forward = cwd_string.replace('\\', "/");

    let mut absolute: String = if windows_mode {
        let converted = path.replace('\\', "/");
        let bytes = converted.as_bytes();
        let drive_absolute = bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'/';
        let drive_relative = bytes.len() >= 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && !drive_absolute;
        if drive_absolute {
            converted
        } else if drive_relative {
            format!(
                "{}/{}",
                &converted[..2],
                converted[2..].trim_start_matches('/')
            )
        } else if converted.starts_with('/') {
            converted
        } else if cwd_forward.is_empty() {
            format!("/{converted}")
        } else {
            format!("{}/{converted}", cwd_forward.trim_end_matches('/'))
        }
    } else if path.starts_with('/') {
        path.to_owned()
    } else if cwd_forward.is_empty() {
        format!("/{path}")
    } else {
        format!("{}/{path}", cwd_forward.trim_end_matches('/'))
    };

    // Lexical `.`/`..` normalization on `/` segments only. A leading
    // drive segment (`C:`) and the server/share pair of a UNC path are
    // protected from `..` pops.
    let protected = if windows_mode
        && absolute.len() >= 2
        && absolute.as_bytes()[0].is_ascii_alphabetic()
        && absolute.as_bytes()[1] == b':'
    {
        1
    } else if windows_mode && absolute.starts_with("//") {
        2
    } else {
        0
    };
    let unc = windows_mode && absolute.starts_with("//");
    let mut segments: Vec<&str> = Vec::new();
    for segment in absolute.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if segments.len() > protected {
                    segments.pop();
                }
            }
            other => segments.push(other),
        }
    }
    absolute = if unc {
        format!("//{}", segments.join("/"))
    } else if protected == 1 {
        // Keep the drive segment attached to the root (`C:/…`).
        if segments.len() <= 1 {
            format!("{}/", segments.first().copied().unwrap_or(""))
        } else {
            format!("{}/{}", segments[0], segments[1..].join("/"))
        }
    } else {
        format!("/{}", segments.join("/"))
    };

    // `file://` + `/path` for local paths (including drive paths, which
    // become `file:///C:/…`); `file:` + `//host/…` for UNC paths.
    let encode_target: String = if !unc && !absolute.starts_with('/') {
        format!("/{absolute}")
    } else {
        absolute.clone()
    };
    let mut out = String::from(if unc { "file:" } else { "file://" });
    let hex = b"0123456789ABCDEF";
    for &byte in encode_target.as_bytes() {
        let encode = byte <= 0x20
            || byte >= 0x7f
            || matches!(
                byte,
                b'"' | b'#' | b'<' | b'>' | b'?' | b'`' | b'{' | b'}' | b'%'
            )
            || (!windows_mode && byte == b'\\');
        if encode {
            out.push('%');
            out.push(char::from(hex[usize::from(byte >> 4)]));
            out.push(char::from(hex[usize::from(byte & 0x0f)]));
        } else {
            out.push(char::from(byte));
        }
    }
    if trailing_separator && !out.ends_with('/') {
        out.push('/');
    }
    if out.len() > MAX_URL_BYTES {
        return Err(NodeCoreError::InputTooLarge {
            limit: MAX_URL_BYTES,
            actual: Some(out.len()),
        });
    }
    Ok(out)
}

fn normalize_path_components(path: &Path) -> PathBuf {
    use std::path::Component;

    let mut root = PathBuf::new();
    let mut normals: Vec<std::ffi::OsString> = Vec::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => root.push(prefix.as_os_str()),
            Component::RootDir => root.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                // At an absolute root (including a UNC share root, which is
                // part of the prefix) `..` stays at the root.
                let _ = normals.pop();
            }
            Component::Normal(segment) => normals.push(segment.to_owned()),
        }
    }
    for segment in normals {
        root.push(segment);
    }
    root
}

fn percent_decode_bytes_strict(raw: &str) -> Result<Vec<u8>, NodeCoreError> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            // Strict: every `%` must be followed by two hex digits,
            // including at end of input (`%`, `%2`) — malformed escapes
            // are rejected, never copied literally. The lenient buffer
            // variant uses `percent_decode_bytes_lenient` instead.
            if i + 2 >= bytes.len() {
                return Err(NodeCoreError::InvalidFileUrlPath {
                    reason: "File URL path contains an invalid percent escape",
                });
            }
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            let Some(hi) = hi else {
                return Err(NodeCoreError::InvalidFileUrlPath {
                    reason: "File URL path contains an invalid percent escape",
                });
            };
            let Some(lo) = lo else {
                return Err(NodeCoreError::InvalidFileUrlPath {
                    reason: "File URL path contains an invalid percent escape",
                });
            };
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Ok(out)
}

fn percent_decode_file_path(raw: &str) -> Result<String, NodeCoreError> {
    String::from_utf8(percent_decode_bytes_strict(raw)?).map_err(|_| {
        NodeCoreError::InvalidFileUrlPath {
            reason: "File URL path is not valid UTF-8",
        }
    })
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
    // Preserve a non-default registry port in the virtual path so the
    // reverse mapping (`confined_npm_filename`) round-trips the URL.
    let port_suffix = parsed
        .port()
        .map_or_else(String::new, |port| format!(":{port}"));
    let path = parsed.path().trim_start_matches('/');
    let joined = PathBuf::from(format!(
        "{VAEL_NPM_VIRTUAL_ROOT}/{host}{port_suffix}/{path}"
    ));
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
    // A rooted path without a Windows prefix is not absolute on Windows;
    // render it absolute through the current drive (NURL-20).
    #[cfg(windows)]
    let joined = std::path::absolute(&joined).unwrap_or(joined);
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

/// Strips an optional Windows drive prefix (`C:`) and leading slashes so
/// a drive-qualified Windows spelling of the virtual root
/// (`C:\__vael_npm__\…`, produced by `npm_url_to_virtual_path` on
/// Windows) matches the same confined root as the POSIX spelling.
fn strip_virtual_root(forward: &str) -> Option<&str> {
    let bytes = forward.as_bytes();
    let rest = if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        &forward[2..]
    } else {
        forward
    };
    // A confined virtual path is rooted: the (optional drive-stripped)
    // remainder must start with `/`. Unrooted relative spellings
    // (`__vael_npm__/…`) and drive-relative spellings
    // (`C:__vael_npm__/…`) are ordinary relative paths, not npm input.
    let rest = rest.strip_prefix('/')?.trim_start_matches('/');
    let name = &VAEL_NPM_VIRTUAL_ROOT[1..];
    let tail = rest.strip_prefix(name)?;
    if tail.is_empty() || tail.starts_with('/') {
        Some(tail)
    } else {
        None
    }
}

/// Returns whether `path` is [`VAEL_NPM_VIRTUAL_ROOT`] or a path below it.
///
/// The prefix must end at a component boundary: `/__vael_npm__evil` is not a
/// confined virtual path. `path` is expected to use `/` separators.
fn is_confined_virtual_path(path: &str) -> bool {
    strip_virtual_root(path).is_some()
}

fn virtual_path_to_npm_url(path: &str) -> Result<String, NodeCoreError> {
    let forward_holder: String = if path.contains('\\') {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    };
    let forward: &str = &forward_holder;
    let rest = strip_virtual_root(forward).ok_or(NodeCoreError::InvalidUrl {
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
    for (index, segment) in segments.iter().enumerate() {
        // One narrow companion allowance: an exact standalone `"%23"`
        // segment (a literal `#` directory name, e.g.
        // `es5-ext/string/%23/contains`) in the subpath AFTER the
        // instance/context segment. Package name, version, and context
        // segments never get the allowance, and every other `%` —
        // `%2f`/`%5c`/`%2e`/`%25`, non-canonical case variants, or a
        // `%` inside a longer segment — stays rejected below.
        let allowed_hash_segment = index >= file_start && *segment == "%23";
        if *segment == "."
            || *segment == ".."
            || segment
                .chars()
                .any(|ch| ch.is_control() || ch.is_whitespace())
            || (segment.contains('%') && !allowed_hash_segment)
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

fn contains_disallowed_percent_escape(raw_path: &str, windows_mode: bool) -> bool {
    // Scan every `%` (never skip over a potential escape): an invalid `%`
    // is decoded literally by the URL parser, so a `%` inside the previous
    // three-byte window can still start a real `%2f`/`%5c`/`%00` escape
    // (NURL-05, e.g. `%4%2f`). Dialect rules (Node v26): POSIX rejects
    // encoded `/` (`%2f`) but permits encoded `\` (`%5c`, a literal
    // backslash in a filename); Windows rejects both; `%00` always fails.
    let bytes = raw_path.as_bytes();
    let mut i = 0;
    while i + 2 < bytes.len() {
        if bytes[i] == b'%' {
            let hi = bytes[i + 1].to_ascii_lowercase();
            let lo = bytes[i + 2].to_ascii_lowercase();
            if matches!((hi, lo), (b'0', b'0') | (b'2', b'f'))
                || (windows_mode && matches!((hi, lo), (b'5', b'c')))
            {
                return true;
            }
        }
        i += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::NodeCoreErrorCode;

    #[test]
    fn round3_unrooted_virtual_paths_are_not_confined_and_buffer_decode_is_lenient() {
        // `strip_virtual_root` requires a leading `/` (after an optional
        // drive prefix): unrooted relative and drive-relative spellings
        // of the virtual root are not confined npm paths.
        assert_eq!(
            confined_npm_filename("__vael_npm__/registry.npmjs.org/pkg/1.0.0/0/index.js").unwrap(),
            None
        );
        assert_eq!(
            confined_npm_filename("C:__vael_npm__/registry.npmjs.org/pkg/1.0.0/0/index.js")
                .unwrap(),
            None
        );
        assert!(!is_confined_virtual_path("__vael_npm__/x/y"));
        assert!(!is_confined_virtual_path("C:__vael_npm__/x/y"));
        assert!(is_confined_virtual_path("/__vael_npm__/x/y"));
        assert!(is_confined_virtual_path("C:/__vael_npm__/x/y"));

        // `fileURLToPathBuffer`: malformed percent sequences survive
        // literally, while well-formed disallowed escapes still fail.
        assert_eq!(
            file_url_to_path_bytes_with_windows("file:///tmp/%zz", Some(false)).unwrap(),
            b"/tmp/%zz".to_vec()
        );
        assert_eq!(
            file_url_to_path_bytes_with_windows("file:///tmp/%2", Some(false)).unwrap(),
            b"/tmp/%2".to_vec()
        );
        assert_eq!(
            file_url_to_path_bytes_with_windows("file:///tmp/%", Some(false)).unwrap(),
            b"/tmp/%".to_vec()
        );
        assert!(file_url_to_path_bytes_with_windows("file:///tmp/%2f", Some(false)).is_err());
        assert!(file_url_to_path_bytes_with_windows("file:///tmp/%00", Some(false)).is_err());
        assert!(file_url_to_path_bytes_with_windows("file:///C:/tmp/%5c", Some(true)).is_err());
        assert_eq!(
            file_url_to_path_bytes_with_windows("file:///C:/tmp/%zz", Some(true)).unwrap(),
            b"C:\\tmp\\%zz".to_vec()
        );
        // The strict string variant (`file_url_to_path_with_windows`)
        // is unchanged by the buffer-only leniency above.
    }

    #[test]
    fn strict_posix_file_url_to_path_rejects_malformed_escapes_and_invalid_utf8() {
        // Round 4 reviewer #1: on BOTH host platforms the strict string
        // API in POSIX mode (`{ windows: false }`) must reject malformed
        // percent escapes and invalid UTF-8, while the buffer variant
        // stays lenient for `%zz` / raw `%ff` bytes.
        for url in [
            "file:///tmp/%zz",
            "file:///tmp/%ff",
            "file:///tmp/%FF",
            "file:///tmp/%2",
            "file:///tmp/%",
        ] {
            assert_eq!(
                file_url_to_path_with_windows(url, Some(false))
                    .unwrap_err()
                    .code(),
                NodeCoreErrorCode::InvalidFileUrlPath,
                "{url}"
            );
        }
        // Windows strict mode rejects the same spellings (via the
        // segment decoder) — host platform must not matter.
        assert_eq!(
            file_url_to_path_with_windows("file:///C:/tmp/%zz", Some(true))
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::InvalidFileUrlPath
        );
        assert_eq!(
            file_url_to_path_with_windows("file:///C:/tmp/%ff", Some(true))
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::InvalidFileUrlPath
        );
        // Buffer variant: `%zz` survives literally and `%ff` round-trips
        // as a raw 0xFF byte, while well-formed disallowed escapes fail.
        assert_eq!(
            file_url_to_path_bytes_with_windows("file:///tmp/%zz", Some(false)).unwrap(),
            b"/tmp/%zz".to_vec()
        );
        assert_eq!(
            file_url_to_path_bytes_with_windows("file:///tmp/%ff", Some(false)).unwrap(),
            b"/tmp/\xff".to_vec()
        );
        assert!(file_url_to_path_bytes_with_windows("file:///tmp/%00", Some(false)).is_err());
        assert!(file_url_to_path_bytes_with_windows("file:///tmp/%2f", Some(false)).is_err());
        assert!(file_url_to_path_bytes_with_windows("file:///tmp/%2F", Some(false)).is_err());
        assert!(file_url_to_path_bytes_with_windows("file:///C:/tmp/%5c", Some(true)).is_err());
        assert!(file_url_to_path_bytes_with_windows("file:///C:/tmp/%5C", Some(true)).is_err());
        // POSIX permits `%5c` as a literal backslash filename character
        // in both variants.
        assert_eq!(
            file_url_to_path_with_windows("file:///tmp/a%5Cb", Some(false)).unwrap(),
            PathBuf::from("/tmp/a\\b")
        );
        assert_eq!(
            file_url_to_path_bytes_with_windows("file:///tmp/a%5Cb", Some(false)).unwrap(),
            b"/tmp/a\\b".to_vec()
        );
    }

    #[test]
    fn npm_package_url_is_a_virtual_posix_path_and_other_schemes_stay_rejected() {
        let url = "npm://registry.npmjs.org/yargs/18.2.1/0/lib/platform-shims/esm.mjs";
        let path = file_url_to_path(url).unwrap();
        #[cfg(not(windows))]
        assert_eq!(
            path,
            PathBuf::from(
                "/__vael_npm__/registry.npmjs.org/yargs/18.2.1/0/lib/platform-shims/esm.mjs"
            )
        );
        #[cfg(windows)]
        assert_eq!(
            path,
            std::path::absolute(Path::new(
                "/__vael_npm__/registry.npmjs.org/yargs/18.2.1/0/lib/platform-shims/esm.mjs"
            ))
            .unwrap()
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
            assert_eq!(
                err.code(),
                NodeCoreErrorCode::InvalidUrlScheme,
                "{scheme}: {err}"
            );
        }
    }

    #[test]
    fn npm_url_allows_standalone_percent23_only_in_file_subpath() {
        // Positive: an exact standalone `%23` segment after the context
        // segment names a literal `#` directory (es5-ext/string/#/contains).
        for url in [
            "npm://registry.npmjs.org/es5-ext/18.0.0/0/string/%23/contains.js",
            "npm://registry.npmjs.org/es5-ext/18.0.0/0/%23/index.js",
            "npm://registry.npmjs.org/@es5-ext/es5-ext/18.0.0/0/string/%23/contains.js",
            "npm://registry.npmjs.org/pkg/1.0.0/p0123456789abcdef0123456789abcdef/string/%23/contains.js",
        ] {
            let path = file_url_to_path(url)
                .unwrap_or_else(|err| panic!("standalone %23 subpath rejected {url:?}: {err}"));
            #[cfg(not(windows))]
            assert!(
                path.to_string_lossy().contains("/%23/"),
                "virtual path lost the %23 segment: {path:?}"
            );
            assert_eq!(
                confined_npm_filename(path.to_str().unwrap())
                    .unwrap()
                    .as_deref(),
                Some(url),
                "standalone %23 subpath did not round-trip {url:?}"
            );
            assert_eq!(confined_npm_filename(url).unwrap().as_deref(), Some(url));
        }
        // Negative: %23 in package name / version / context, %23 inside a
        // longer segment, and every other percent-escape (canonical or
        // not) in the subpath all stay rejected.
        for url in [
            "npm://registry.npmjs.org/%23/1.0.0/0/index.js",
            "npm://registry.npmjs.org/pkg/%23/0/index.js",
            "npm://registry.npmjs.org/pkg/1.0.0/%23/index.js",
            "npm://registry.npmjs.org/@%23/pkg/1.0.0/0/index.js",
            "npm://registry.npmjs.org/pkg/1.0.0/0/a%23b.js",
            "npm://registry.npmjs.org/pkg/1.0.0/0/%23a.js",
            "npm://registry.npmjs.org/pkg/1.0.0/0/a%23",
            "npm://registry.npmjs.org/pkg/1.0.0/0/%2523/index.js",
            "npm://registry.npmjs.org/pkg/1.0.0/0/%2f/index.js",
            "npm://registry.npmjs.org/pkg/1.0.0/0/%2F/index.js",
            "npm://registry.npmjs.org/pkg/1.0.0/0/%5c/index.js",
            "npm://registry.npmjs.org/pkg/1.0.0/0/%5C/index.js",
            "npm://registry.npmjs.org/pkg/1.0.0/0/%2e/index.js",
            "npm://registry.npmjs.org/pkg/1.0.0/0/%2E/index.js",
            "npm://registry.npmjs.org/pkg/1.0.0/0/%25/index.js",
            "npm://registry.npmjs.org/pkg/1.0.0/0/%zz/index.js",
        ] {
            assert!(
                file_url_to_path(url).is_err(),
                "non-canonical % segment accepted {url:?}"
            );
            assert!(
                confined_npm_filename(url).is_err(),
                "non-canonical % segment confined {url:?}"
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
            NodeCoreErrorCode::InvalidUrlScheme
        );
        for url in [
            "file:///tmp/a%2fb",
            "file:///tmp/a%2Fb",
            "file:///tmp/a%00b",
            // NURL-05: a `%` inside the previous escape window must not
            // hide a following encoded separator.
            "file:///tmp/a%4%2fb",
            "file:///tmp/a%%2fb",
        ] {
            assert_eq!(
                file_url_to_path(url).unwrap_err().code(),
                NodeCoreErrorCode::InvalidFileUrlPath,
                "{url}"
            );
        }
        // Dialect-aware separator rules: POSIX permits `%5C` (a literal
        // backslash in a filename) and rejects `%2F`; Windows rejects
        // both. On a Windows host the native default is Windows mode.
        if cfg!(windows) {
            assert_eq!(
                file_url_to_path("file:///tmp/a%5cb").unwrap_err().code(),
                NodeCoreErrorCode::InvalidFileUrlPath
            );
        } else {
            assert_eq!(
                file_url_to_path("file:///tmp/a%5cb").unwrap(),
                Path::new("/tmp/a\\b")
            );
        }
        assert_eq!(
            file_url_to_path_with_windows("file:///tmp/a%5cb", Some(false)).unwrap(),
            PathBuf::from("/tmp/a\\b")
        );
        assert_eq!(
            file_url_to_path_with_windows("file:///C:/a%5cb", Some(true))
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::InvalidFileUrlPath
        );
        assert_eq!(
            file_url_to_path_with_windows("file:///C:/a%2fb", Some(true))
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::InvalidFileUrlPath
        );
        // Bare drive-letter paths are ordinary POSIX names (NURL-13).
        #[cfg(not(windows))]
        {
            assert_eq!(file_url_to_path("file:///C:").unwrap(), Path::new("/C:"));
            assert_eq!(
                file_url_to_path("file:///c:rel").unwrap(),
                Path::new("/c:rel")
            );
            assert_eq!(file_url_to_path("file:///C%3A").unwrap(), Path::new("/C:"));
        }
        // Relative and empty paths resolve against the cwd (NURL-12).
        let relative_url = path_to_file_url("relative/file.txt").unwrap();
        assert!(
            relative_url.ends_with("/relative/file.txt"),
            "{relative_url}"
        );
        let empty_url = path_to_file_url("").unwrap();
        assert!(empty_url.starts_with("file:///"), "{empty_url}");
        assert!(path_to_file_url("a/../b.txt").unwrap().ends_with("/b.txt"));
    }

    #[test]
    fn windows_mode_file_url_to_path_matches_node() {
        let win = |url: &str| file_url_to_path_with_windows(url, Some(true));
        let posix = |url: &str| file_url_to_path_with_windows(url, Some(false));
        assert_eq!(win("file:///C:/x").unwrap(), PathBuf::from("C:\\x"));
        assert_eq!(win("file:///C:").unwrap(), PathBuf::from("C:"));
        assert_eq!(win("file:///c:rel").unwrap(), PathBuf::from("c:rel"));
        assert_eq!(
            win("file://server/share/x").unwrap(),
            PathBuf::from("\\\\server\\share\\x")
        );
        assert_eq!(
            win("file:///tmp/x").unwrap_err().code(),
            NodeCoreErrorCode::InvalidFileUrlPath
        );
        assert_eq!(posix("file:///C:/x").unwrap(), Path::new("/C:/x"));
        assert_eq!(
            posix("file://server/share/x").unwrap_err().code(),
            NodeCoreErrorCode::InvalidFileUrlHost
        );
    }

    #[test]
    fn path_to_file_url_preserves_trailing_separator() {
        #[cfg(not(windows))]
        assert_eq!(path_to_file_url("/tmp/dir/").unwrap(), "file:///tmp/dir/");
        #[cfg(not(windows))]
        assert_eq!(path_to_file_url("/tmp/dir").unwrap(), "file:///tmp/dir");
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
            NodeCoreErrorCode::InvalidFileUrlHost
        );
    }

    #[test]
    fn posix_bare_drive_trailing_slash_is_preserved() {
        #[cfg(not(windows))]
        {
            assert_eq!(file_url_to_path("file:///C:").unwrap(), Path::new("/C:"));
            assert_eq!(file_url_to_path("file:///C:/").unwrap(), Path::new("/C:/"));
            assert_eq!(
                file_url_to_path("file:///C:/x").unwrap(),
                Path::new("/C:/x")
            );
        }
        assert_eq!(
            file_url_to_path_with_windows("file:///C:/", Some(false)).unwrap(),
            PathBuf::from("/C:/")
        );
    }

    #[test]
    fn file_url_to_path_bytes_is_raw_byte_oriented() {
        assert_eq!(
            file_url_to_path_bytes_with_windows("file:///tmp/%FF", Some(false)).unwrap(),
            b"/tmp/\xff".to_vec()
        );
        assert_eq!(
            file_url_to_path_bytes_with_windows("file:///tmp/a%5Cb", Some(false)).unwrap(),
            b"/tmp/a\\b".to_vec()
        );
        assert_eq!(
            file_url_to_path_bytes_with_windows("file:///tmp/a%2Fb", Some(false))
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::InvalidFileUrlPath
        );
        assert_eq!(
            file_url_to_path_bytes_with_windows("file:///C:/a%5Cb", Some(true))
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::InvalidFileUrlPath
        );
        assert_eq!(
            file_url_to_path_bytes_with_windows("file:///C:/x", Some(true)).unwrap(),
            b"C:\\x".to_vec()
        );
    }

    #[test]
    fn path_to_file_url_with_windows_option_matches_node() {
        assert_eq!(
            path_to_file_url_with_windows("C:\\x", Some(true)).unwrap(),
            "file:///C:/x"
        );
        assert_eq!(
            path_to_file_url_with_windows("C:\\a b\\c.txt", Some(true)).unwrap(),
            "file:///C:/a%20b/c.txt"
        );
        assert_eq!(
            path_to_file_url_with_windows("/tmp/a\\b", Some(false)).unwrap(),
            "file:///tmp/a%5Cb"
        );
        assert_eq!(
            path_to_file_url_with_windows("/tmp/a b", Some(false)).unwrap(),
            "file:///tmp/a%20b"
        );
    }

    #[test]
    fn npm_virtual_path_round_trips_port_and_windows_form() {
        // Port preservation in both directions.
        let url = "npm://registry.npmjs.org:8443/pkg/1.0.0/0/index.js";
        let path = npm_url_to_virtual_path(url).unwrap();
        let path_str = path.to_str().unwrap();
        assert!(path_str.contains("registry.npmjs.org:8443"), "{path_str}");
        assert_eq!(
            confined_npm_filename(path_str).unwrap().as_deref(),
            Some(url)
        );
        // Windows-form spellings (drive-qualified, backslash separators)
        // round-trip even on a POSIX host.
        assert_eq!(
            confined_npm_filename("C:\\__vael_npm__\\registry.npmjs.org\\pkg\\1.0.0\\0\\index.js")
                .unwrap()
                .as_deref(),
            Some("npm://registry.npmjs.org/pkg/1.0.0/0/index.js")
        );
        assert_eq!(
            confined_npm_filename("C:/__vael_npm__/registry.npmjs.org:8443/pkg/1.0.0/0/index.js")
                .unwrap()
                .as_deref(),
            Some(url)
        );
        assert_eq!(
            npm_fs_path("C:\\__vael_npm__\\registry.npmjs.org\\pkg\\1.0.0\\0\\index.js").as_deref(),
            Some("registry.npmjs.org/pkg/1.0.0/0/index.js")
        );
    }

    #[test]
    fn delegated_parse_and_update_map_errors_and_preserve_edge_cases() {
        let res = update_url("sc://test:12/", UrlComponent::Host, "").unwrap();
        assert_eq!(res.href, "sc://test:12/");

        let res_file = update_url("file://hi/x", UrlComponent::Host, "").unwrap();
        assert_eq!(res_file.href, "file:///x");

        assert_eq!(
            parse_url("https://example.com/\0", None)
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::InvalidUrl
        );
        let too_long = format!("https://example.com/{}", "a".repeat(MAX_URL_BYTES));
        assert_eq!(
            parse_url(&too_long, None).unwrap_err().code(),
            NodeCoreErrorCode::InputTooLarge
        );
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
