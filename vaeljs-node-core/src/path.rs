//! Cross-platform lexical path manipulation matching `node:path`.
//!
//! Provides both POSIX (`/` separator, `:` delimiter) and Win32 (`\` separator,
//! `;` delimiter, drive letters, UNC shares, and device namespaces) dialects
//! explicitly via [`Style`], plus [`Style::native`] for the host build target.
//!
//! Every operation enforces generous single-path
//! ([`MAX_SINGLE_PATH_BYTES`]) and aggregate
//! ([`MAX_AGGREGATE_PATH_BYTES`]) byte bounds so lexical manipulation stays
//! bounded without rejecting inputs Node accepts (including NUL bytes,
//! which are a filesystem-layer concern, not a lexical one).

use crate::error::NodeCoreError;

/// Maximum byte length allowed for a single path or suffix input (`4 MiB`).
pub const MAX_SINGLE_PATH_BYTES: usize = 4 * 1024 * 1024;

/// Maximum aggregate byte length allowed across multi-part inputs (`16 MiB`).
pub const MAX_AGGREGATE_PATH_BYTES: usize = 16 * 1024 * 1024;

/// Path syntax dialect (`Posix` or `Win32`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Style {
    /// POSIX slash-separated paths (`node:path/posix`).
    Posix,
    /// Windows backslash/slash and drive/UNC paths (`node:path/win32`).
    Win32,
}

impl Style {
    /// Returns the path dialect of the current compilation target.
    ///
    /// # Example
    ///
    /// ```
    /// use vaeljs_node_core::path::Style;
    ///
    /// if cfg!(windows) {
    ///     assert_eq!(Style::native(), Style::Win32);
    /// } else {
    ///     assert_eq!(Style::native(), Style::Posix);
    /// }
    /// ```
    #[must_use]
    pub const fn native() -> Self {
        if cfg!(windows) {
            Self::Win32
        } else {
            Self::Posix
        }
    }
}

/// Decomposed path components returned by [`parse`] and accepted by [`format()`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ParsedPath {
    /// Root prefix (such as `"/"`, `"C:\\"`, or `"\\\\server\\share\\"`).
    pub root: String,
    /// Directory portion excluding the trailing file name.
    pub dir: String,
    /// Final component including extension (for example `"file.txt"`).
    pub base: String,
    /// File extension including the leading dot (for example `".txt"`).
    pub ext: String,
    /// File name without extension (for example `"file"`).
    pub name: String,
}

/// Returns the platform path segment separator (`"/"` or `"\\"`).
///
/// # Example
///
/// ```
/// use vaeljs_node_core::path::{Style, sep};
///
/// assert_eq!(sep(Style::Posix), "/");
/// assert_eq!(sep(Style::Win32), "\\");
/// ```
#[must_use]
pub const fn sep(style: Style) -> &'static str {
    match style {
        Style::Posix => "/",
        Style::Win32 => "\\",
    }
}

/// Returns the platform `PATH` environment variable delimiter (`":"` or `";"`).
///
/// # Example
///
/// ```
/// use vaeljs_node_core::path::{Style, delimiter};
///
/// assert_eq!(delimiter(Style::Posix), ":");
/// assert_eq!(delimiter(Style::Win32), ";");
/// ```
#[must_use]
pub const fn delimiter(style: Style) -> &'static str {
    match style {
        Style::Posix => ":",
        Style::Win32 => ";",
    }
}

/// Joins all path segments with the dialect separator and normalizes the result.
///
/// Empty segments are ignored; if all segments are empty (or `parts` is empty),
/// returns `"."`.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::path::{Style, join};
///
/// assert_eq!(join(Style::Posix, &["/foo", "bar", "baz/asdf", ".."]).unwrap(), "/foo/bar/baz");
/// assert_eq!(join(Style::Win32, &["C:\\foo", "bar", "..", "baz"]).unwrap(), "C:\\foo\\baz");
/// assert_eq!(join(Style::Posix, &[]).unwrap(), ".");
/// ```
pub fn join(style: Style, parts: &[&str]) -> Result<String, NodeCoreError> {
    validate_parts(parts)?;
    match style {
        Style::Posix => Ok(join_posix(parts)),
        Style::Win32 => Ok(join_win32(parts)),
    }
}

/// Resolves a sequence of paths or path segments into an absolute path using `cwd`
/// as the fallback base when no segment in `parts` provides an absolute root.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::path::{Style, resolve};
///
/// assert_eq!(
///     resolve(Style::Posix, "/home/dev", &["src", "lib.rs"]).unwrap(),
///     "/home/dev/src/lib.rs"
/// );
/// assert_eq!(
///     resolve(Style::Posix, "/home/dev", &["a", "/etc", "hosts"]).unwrap(),
///     "/etc/hosts"
/// );
/// assert_eq!(
///     resolve(Style::Win32, "C:\\work", &["sub", "..\\out"]).unwrap(),
///     "C:\\work\\out"
/// );
/// ```
pub fn resolve(style: Style, cwd: &str, parts: &[&str]) -> Result<String, NodeCoreError> {
    validate_single(cwd)?;
    validate_parts_with_extra(cwd.len(), parts)?;
    match style {
        Style::Posix => resolve_posix(parts, || {
            if cwd.is_empty() {
                // An empty cwd (Node's `process.cwd()` failure mode)
                // resolves relative to no base.
                return Ok(String::new());
            }
            if is_posix_sep(cwd.as_bytes()[0]) {
                return Ok(cwd.to_owned());
            }
            // A Windows-style absolute cwd (`C:\work`) converts to POSIX
            // form (`/work`), as Node's `posixCwd` does on Windows hosts.
            let converted: String = cwd
                .chars()
                .map(|ch| if ch == '\\' { '/' } else { ch })
                .collect();
            let bytes = converted.as_bytes();
            if bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && bytes[2] == b'/'
            {
                return Ok(converted[2..].to_owned());
            }
            Err(NodeCoreError::InvalidPath {
                reason: "POSIX resolve requires an absolute cwd",
            })
        }),
        Style::Win32 => resolve_win32(
            parts,
            || {
                if cwd.is_empty() {
                    return Ok("\\".to_owned());
                }
                Ok(cwd.to_owned())
            },
            |key| std::env::var(key).ok(),
        ),
    }
}

/// Resolves like [`resolve`], but Win32 per-drive working directories
/// (`"=C:"` environment entries) are read through `env_lookup` instead of
/// the host process environment. Engine hosts pass a lookup backed by
/// their runtime/worker environment overlay (`process.env` writes), never
/// raw process environment access inside the resolver.
pub fn resolve_with_env_lookup(
    style: Style,
    cwd: &str,
    parts: &[&str],
    env_lookup: &mut dyn FnMut(&str) -> Option<String>,
) -> Result<String, NodeCoreError> {
    if style == Style::Posix {
        return resolve(style, cwd, parts);
    }
    validate_single(cwd)?;
    validate_parts_with_extra(cwd.len(), parts)?;
    resolve_win32(
        parts,
        || {
            if cwd.is_empty() {
                return Ok("\\".to_owned());
            }
            Ok(cwd.to_owned())
        },
        env_lookup,
    )
}

/// Normalizes `path`, resolving `'.'` and `'..'` segments and collapsing repeated separators.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::path::{Style, normalize};
///
/// assert_eq!(normalize(Style::Posix, "/foo/bar//baz/asdf/..").unwrap(), "/foo/bar/baz");
/// assert_eq!(normalize(Style::Win32, "C:\\temp\\\\foo\\..\\bar\\").unwrap(), "C:\\temp\\bar\\");
/// ```
pub fn normalize(style: Style, path: &str) -> Result<String, NodeCoreError> {
    validate_single(path)?;
    match style {
        Style::Posix => Ok(normalize_posix(path)),
        Style::Win32 => Ok(normalize_win32(path)),
    }
}

/// Computes the relative path from `from` to `to` in `style`.
///
/// If both `from` and `to` resolve to the same location, returns `""`.
/// Non-absolute endpoints are resolved against the current working
/// directory (in the host dialect, converted to the requested dialect the
/// same way Node's cross-platform `resolve` does), so the non-native
/// namespace works on any host.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::path::{Style, relative};
///
/// assert_eq!(
///     relative(Style::Posix, "/data/orandea/test/aaa", "/data/orandea/impl/bbb").unwrap(),
///     "../../impl/bbb"
/// );
/// assert_eq!(
///     relative(Style::Win32, "C:\\orandea\\test\\aaa", "C:\\orandea\\impl\\bbb").unwrap(),
///     "..\\..\\impl\\bbb"
/// );
/// ```
pub fn relative(style: Style, from: &str, to: &str) -> Result<String, NodeCoreError> {
    relative_with_cwd(style, from, to, None)
}

/// Computes the relative path from `from` to `to`, resolving non-absolute
/// endpoints against `cwd` when provided (the JS facade passes
/// `process.cwd()`, matching Node's use of the mutable `process.cwd`
/// property); `None` falls back to the host process cwd.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::path::{relative_with_cwd, Style};
///
/// assert_eq!(
///     relative_with_cwd(Style::Posix, "a", "b", Some("/work")).unwrap(),
///     "../b"
/// );
/// ```
pub fn relative_with_cwd(
    style: Style,
    from: &str,
    to: &str,
    cwd: Option<&str>,
) -> Result<String, NodeCoreError> {
    relative_with_cwd_and_env(style, from, to, cwd, &mut |key| std::env::var(key).ok())
}

/// Computes the relative path from `from` to `to`, resolving non-absolute
/// endpoints against `cwd` when provided, and reading Win32 per-drive
/// working directories (`"=C:"` entries) through `env_lookup` (the
/// runtime/worker environment overlay supplied by engine hosts).
///
/// Validates `cwd` against [`MAX_SINGLE_PATH_BYTES`] and the aggregate
/// `(from, to, cwd)` against [`MAX_AGGREGATE_PATH_BYTES`] before any
/// resolution work.
pub fn relative_with_cwd_and_env(
    style: Style,
    from: &str,
    to: &str,
    cwd: Option<&str>,
    env_lookup: &mut dyn FnMut(&str) -> Option<String>,
) -> Result<String, NodeCoreError> {
    validate_pair(from, to)?;
    if let Some(cwd) = cwd {
        validate_single(cwd)?;
        let total = from
            .len()
            .saturating_add(to.len())
            .saturating_add(cwd.len());
        if total > MAX_AGGREGATE_PATH_BYTES {
            return Err(NodeCoreError::InputTooLarge {
                limit: MAX_AGGREGATE_PATH_BYTES,
                actual: Some(total),
            });
        }
    }
    match style {
        Style::Posix => relative_posix(from, to, cwd),
        Style::Win32 => relative_win32(from, to, cwd, env_lookup),
    }
}

/// Returns the directory name of `path`, similar to Unix `dirname`.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::path::{Style, dirname};
///
/// assert_eq!(dirname(Style::Posix, "/foo/bar/baz.js").unwrap(), "/foo/bar");
/// assert_eq!(dirname(Style::Win32, "C:\\foo\\bar").unwrap(), "C:\\foo");
/// ```
pub fn dirname(style: Style, path: &str) -> Result<String, NodeCoreError> {
    validate_single(path)?;
    match style {
        Style::Posix => Ok(dirname_posix(path)),
        Style::Win32 => Ok(dirname_win32(path)),
    }
}

/// Returns the last portion of `path`, optionally stripping a matching `suffix`.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::path::{Style, basename};
///
/// assert_eq!(basename(Style::Posix, "/foo/bar/baz.html", None).unwrap(), "baz.html");
/// assert_eq!(basename(Style::Posix, "/foo/bar/baz.html", Some(".html")).unwrap(), "baz");
/// assert_eq!(basename(Style::Win32, "C:\\foo\\bar.txt", Some(".txt")).unwrap(), "bar");
/// ```
pub fn basename(style: Style, path: &str, suffix: Option<&str>) -> Result<String, NodeCoreError> {
    let suffix = suffix.unwrap_or("");
    validate_pair(path, suffix)?;
    match style {
        Style::Posix => Ok(basename_posix(path, suffix)),
        Style::Win32 => Ok(basename_win32(path, suffix)),
    }
}

/// Returns the extension of `path`, from the last `.` to the end of the final component.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::path::{Style, extname};
///
/// assert_eq!(extname(Style::Posix, "index.html").unwrap(), ".html");
/// assert_eq!(extname(Style::Posix, ".bashrc").unwrap(), "");
/// assert_eq!(extname(Style::Win32, "C:\\dir\\archive.tar.gz").unwrap(), ".gz");
/// ```
pub fn extname(style: Style, path: &str) -> Result<String, NodeCoreError> {
    validate_single(path)?;
    match style {
        Style::Posix => Ok(extname_posix(path)),
        Style::Win32 => Ok(extname_win32(path)),
    }
}

/// Parses `path` into its [`ParsedPath`] components (`root`, `dir`, `base`, `ext`, `name`).
///
/// # Example
///
/// ```
/// use vaeljs_node_core::path::{ParsedPath, Style, parse};
///
/// let parsed = parse(Style::Posix, "/home/user/dir/file.txt").unwrap();
/// assert_eq!(
///     parsed,
///     ParsedPath {
///         root: "/".to_owned(),
///         dir: "/home/user/dir".to_owned(),
///         base: "file.txt".to_owned(),
///         ext: ".txt".to_owned(),
///         name: "file".to_owned(),
///     }
/// );
/// ```
pub fn parse(style: Style, path: &str) -> Result<ParsedPath, NodeCoreError> {
    validate_single(path)?;
    match style {
        Style::Posix => Ok(parse_posix(path)),
        Style::Win32 => Ok(parse_win32(path)),
    }
}

/// Formats a [`ParsedPath`] back into a path string according to `style`.
///
/// Follows Node.js precedence rules: `dir` takes precedence over `root`, and
/// `base` takes precedence over `name` + `ext`.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::path::{ParsedPath, Style, format};
///
/// let p = ParsedPath {
///     root: "/".to_owned(),
///     dir: "/home/user".to_owned(),
///     base: String::new(),
///     ext: ".rs".to_owned(),
///     name: "main".to_owned(),
/// };
/// assert_eq!(format(Style::Posix, &p).unwrap(), "/home/user/main.rs");
/// ```
pub fn format(style: Style, parsed: &ParsedPath) -> Result<String, NodeCoreError> {
    let fields = [
        parsed.root.as_str(),
        parsed.dir.as_str(),
        parsed.base.as_str(),
        parsed.ext.as_str(),
        parsed.name.as_str(),
    ];
    validate_parts(&fields)?;

    let dir = if !parsed.dir.is_empty() {
        parsed.dir.as_str()
    } else {
        parsed.root.as_str()
    };

    let combined_base;
    let base = if !parsed.base.is_empty() {
        parsed.base.as_str()
    } else {
        combined_base = format!("{}{}", parsed.name, parsed.ext);
        combined_base.as_str()
    };

    if dir.is_empty() {
        return Ok(base.to_owned());
    }
    if dir == parsed.root {
        return Ok(format!("{dir}{base}"));
    }
    Ok(format!("{dir}{}{base}", sep(style)))
}

/// Returns `true` if `path` is absolute in the given `style`.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::path::{Style, is_absolute};
///
/// assert!(is_absolute(Style::Posix, "/foo/bar").unwrap());
/// assert!(!is_absolute(Style::Posix, "foo/bar").unwrap());
/// assert!(is_absolute(Style::Win32, "C:\\foo").unwrap());
/// assert!(!is_absolute(Style::Win32, "C:foo").unwrap());
/// ```
pub fn is_absolute(style: Style, path: &str) -> Result<bool, NodeCoreError> {
    validate_single(path)?;
    Ok(match style {
        Style::Posix => !path.is_empty() && is_posix_sep(path.as_bytes()[0]),
        Style::Win32 => is_absolute_win32(path),
    })
}

/// Converts `path` into an equivalent Windows namespace-prefixed path when
/// applicable (`node:path`'s `toNamespacedPath`).
///
/// * Under [`Style::Posix`], returns `path` unchanged.
/// * Under [`Style::Win32`]: the path is first resolved with Win32
///   `resolve` semantics (so relative and drive-relative inputs resolve
///   against the current working directory and `.`/`..`/trailing
///   separators are normalized), then drive-rooted results gain a
///   `\\?\` prefix and non-device UNC results gain a `\\?\UNC\` prefix.
///   Already-namespaced results are returned as resolved.
pub fn to_namespaced_path(style: Style, path: &str) -> Result<String, NodeCoreError> {
    to_namespaced_path_with_cwd_and_env(style, path, None, &mut |key| std::env::var(key).ok())
}

/// Like [`to_namespaced_path`], but resolves relative inputs against the
/// supplied `cwd` (the JS facade passes `process.cwd()`, matching Node)
/// and reads Win32 per-drive entries through `env_lookup`.
pub fn to_namespaced_path_with_cwd_and_env(
    style: Style,
    path: &str,
    cwd: Option<&str>,
    env_lookup: &mut dyn FnMut(&str) -> Option<String>,
) -> Result<String, NodeCoreError> {
    validate_single(path)?;
    if style == Style::Posix || path.is_empty() {
        return Ok(path.to_owned());
    }

    let resolved = resolve_win32(
        &[path],
        || {
            Ok(match cwd {
                Some(cwd) => cwd.to_owned(),
                None => native_cwd_string().unwrap_or_else(|_| "\\".to_owned()),
            })
        },
        env_lookup,
    )?;

    let resolved_chars: Vec<char> = resolved.chars().collect();
    if resolved_chars.len() <= 2 {
        return Ok(path.to_owned());
    }
    if resolved_chars[0] == '\\' {
        if resolved_chars[1] == '\\' && resolved_chars[2] != '?' && resolved_chars[2] != '.' {
            return Ok(format!("\\\\?\\UNC\\{}", &resolved[2..]));
        }
        return Ok(resolved);
    }
    if resolved_chars.len() >= 3
        && resolved_chars[0].is_ascii_alphabetic()
        && resolved_chars[1] == ':'
        && resolved_chars[2] == '\\'
    {
        return Ok(format!("\\\\?\\{resolved}"));
    }
    Ok(resolved)
}

/// Matches `path` against glob `pattern` using Node.js `path.matchesGlob`
/// semantics (NPATH-07): empty and `.` segments are collapsed (with `..`
/// resolved lexically), a leading root marker must match, a pattern
/// trailing slash requires a path trailing slash, dot-leading path
/// segments are only matched by dot-allowing pattern segments, and
/// extglob groups (`!(...)`, `?(...)`, `+(...)`, `@(...)`, `*(...)`) are
/// supported alongside `*`, `**`, `?`, character classes, and bounded
/// brace expansion. Matching is step-budgeted and character classes are
/// O(1) for ASCII, preventing quadratic class scans (NPATH-20).
pub fn matches_glob(style: Style, path: &str, pattern: &str) -> Result<bool, NodeCoreError> {
    validate_pair(path, pattern)?;

    let (norm_path, norm_pattern, allow_escape) = match style {
        Style::Posix => (path.to_owned(), pattern.to_owned(), true),
        Style::Win32 => (path.replace('\\', "/"), pattern.replace('\\', "/"), false),
    };

    let expanded = expand_glob_braces(&norm_pattern, allow_escape)?;
    let path_info = split_glob_path(&norm_path);
    let path_chars: Vec<Vec<u32>> = path_info
        .segments
        .iter()
        .map(|seg| decode_sentinel_units_str(seg))
        .collect();
    let mut steps = 0usize;

    for pat in &expanded {
        step_glob(&mut steps)?;
        let pat_info = tokenize_glob_pattern(pat, allow_escape, &mut steps)?;
        if pat_info.root != path_info.root {
            continue;
        }
        if match_glob_segments(&pat_info.segs, &path_chars, &mut steps)?
            && !(pat_info.trailing_slash && !path_info.trailing_slash)
        {
            return Ok(true);
        }
    }

    Ok(false)
}

struct GlobPathInfo {
    root: bool,
    trailing_slash: bool,
    segments: Vec<String>,
}

fn split_glob_path(norm_path: &str) -> GlobPathInfo {
    let root = norm_path.starts_with('/');
    let trailing_slash = norm_path.len() > 1 && norm_path.ends_with('/');
    let raw: Vec<&str> = norm_path.split('/').collect();
    GlobPathInfo {
        root,
        trailing_slash,
        segments: normalize_glob_segments(&raw),
    }
}

/// Collapses empty segments, drops non-leading `.` segments (keeping a
/// leading `./`), and resolves `..` against the previous segment.
fn normalize_glob_segments(raw: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (index, seg) in raw.iter().enumerate() {
        if seg.is_empty() {
            continue;
        }
        if *seg == "." {
            if out.is_empty() && index == 0 {
                out.push(".".to_owned());
            }
            continue;
        }
        if *seg == ".." {
            let poppable = matches!(out.last(), Some(last) if last != "." && last != "..");
            if poppable {
                out.pop();
            } else {
                out.push("..".to_owned());
            }
            continue;
        }
        out.push((*seg).to_owned());
    }
    out
}

fn validate_single(value: &str) -> Result<(), NodeCoreError> {
    if value.len() > MAX_SINGLE_PATH_BYTES {
        return Err(NodeCoreError::InputTooLarge {
            limit: MAX_SINGLE_PATH_BYTES,
            actual: Some(value.len()),
        });
    }
    Ok(())
}

fn validate_pair(a: &str, b: &str) -> Result<(), NodeCoreError> {
    validate_single(a)?;
    validate_single(b)?;
    let total = a.len().saturating_add(b.len());
    if total > MAX_AGGREGATE_PATH_BYTES {
        return Err(NodeCoreError::InputTooLarge {
            limit: MAX_AGGREGATE_PATH_BYTES,
            actual: Some(total),
        });
    }
    Ok(())
}

fn validate_parts(parts: &[&str]) -> Result<(), NodeCoreError> {
    validate_parts_with_extra(0, parts)
}

fn validate_parts_with_extra(initial: usize, parts: &[&str]) -> Result<(), NodeCoreError> {
    let mut total = initial;
    for &part in parts {
        validate_single(part)?;
        total = total.saturating_add(part.len());
        if total > MAX_AGGREGATE_PATH_BYTES {
            return Err(NodeCoreError::InputTooLarge {
                limit: MAX_AGGREGATE_PATH_BYTES,
                actual: Some(total),
            });
        }
    }
    Ok(())
}

#[inline]
const fn is_posix_sep(byte: u8) -> bool {
    byte == b'/'
}

#[inline]
const fn is_win32_sep(byte: u8) -> bool {
    byte == b'/' || byte == b'\\'
}

#[inline]
const fn is_device_root(byte: u8) -> bool {
    byte.is_ascii_alphabetic()
}

fn normalize_string(
    path: &str,
    allow_above_root: bool,
    separator: char,
    is_sep: fn(u8) -> bool,
) -> String {
    let bytes = path.as_bytes();
    let len = bytes.len();
    let mut result = String::new();
    let mut last_segment_len: usize = 0;
    let mut last_slash: isize = -1;
    let mut dots: i32 = 0;
    let mut code: u8 = 0;

    for i in 0..=len {
        if i < len {
            code = bytes[i];
        } else if is_sep(code) {
            break;
        } else {
            code = b'/';
        }

        if is_sep(code) {
            let i_isize = i as isize;
            if last_slash == i_isize - 1 || dots == 1 {
                // Empty segment or `.`: skip.
            } else if dots == 2 {
                if result.len() < 2 || last_segment_len != 2 || !result.ends_with("..") {
                    if result.len() > 2 {
                        if let Some(last_sep_idx) = result.rfind(separator) {
                            result.truncate(last_sep_idx);
                            last_segment_len = result
                                .rfind(separator)
                                .map_or(result.len(), |idx| result.len() - 1 - idx);
                        } else {
                            result.clear();
                            last_segment_len = 0;
                        }
                        last_slash = i_isize;
                        dots = 0;
                        continue;
                    }
                    if result.len() == 2 || result.len() == 1 {
                        result.clear();
                        last_segment_len = 0;
                        last_slash = i_isize;
                        dots = 0;
                        continue;
                    }
                }
                if allow_above_root {
                    if !result.is_empty() {
                        result.push(separator);
                    }
                    result.push_str("..");
                    last_segment_len = 2;
                }
            } else {
                let start = (last_slash + 1) as usize;
                let segment = &path[start..i];
                if !result.is_empty() {
                    result.push(separator);
                }
                result.push_str(segment);
                last_segment_len = i - start;
            }
            last_slash = i_isize;
            dots = 0;
        } else if code == b'.' && dots != -1 {
            dots += 1;
        } else {
            dots = -1;
        }
    }

    result
}

fn basename_common(
    path: &str,
    suffix: &str,
    is_sep: fn(u8) -> bool,
    has_drive_prefix: bool,
) -> String {
    // Port of Node's `basename`: explicit suffix matching walks both
    // strings from the end, `suffix === path` yields `""`, and a
    // separator-only path is returned whole when a suffix is given
    // (NPATH-12). Operates on bytes; separator bytes are ASCII and a
    // successful suffix match is always char-boundary aligned.
    let bytes = path.as_bytes();
    let suffix_bytes = suffix.as_bytes();
    let mut start = 0usize;
    if has_drive_prefix && bytes.len() >= 2 && is_device_root(bytes[0]) && bytes[1] == b':' {
        start = 2;
    }

    if !suffix_bytes.is_empty() && suffix_bytes.len() <= bytes.len() {
        if suffix == path {
            return String::new();
        }
        let mut ext_idx: Option<usize> = Some(suffix_bytes.len() - 1);
        let mut first_non_slash_end: Option<usize> = None;
        let mut end: Option<usize> = None;
        let mut matched_slash = true;
        let mut i = bytes.len();
        while i > start {
            i -= 1;
            let code = bytes[i];
            if is_sep(code) {
                if !matched_slash {
                    start = i + 1;
                    break;
                }
            } else {
                if first_non_slash_end.is_none() {
                    matched_slash = false;
                    first_non_slash_end = Some(i + 1);
                }
                if let Some(idx) = ext_idx {
                    if code == suffix_bytes[idx] {
                        if idx == 0 {
                            ext_idx = None;
                            end = Some(i);
                        } else {
                            ext_idx = Some(idx - 1);
                        }
                    } else {
                        ext_idx = None;
                        end = first_non_slash_end;
                    }
                }
            }
        }
        let end = if Some(start) == end {
            first_non_slash_end
        } else if end.is_none() {
            Some(bytes.len())
        } else {
            end
        };
        return match end {
            Some(end) => path[start..end].to_owned(),
            None => String::new(),
        };
    }

    let mut end: Option<usize> = None;
    let mut matched_slash = true;
    let mut i = bytes.len();
    while i > start {
        i -= 1;
        if is_sep(bytes[i]) {
            if !matched_slash {
                start = i + 1;
                break;
            }
        } else if end.is_none() {
            matched_slash = false;
            end = Some(i + 1);
        }
    }
    match end {
        Some(end) => path[start..end].to_owned(),
        None => String::new(),
    }
}

fn extname_common(path: &str, is_sep: fn(u8) -> bool, start: usize) -> String {
    let bytes = path.as_bytes();
    let mut start_dot: Option<usize> = None;
    let mut start_part = start;
    let mut end: Option<usize> = None;
    let mut matched_slash = true;
    let mut pre_dot_state: i8 = 0;

    let mut i = bytes.len();
    while i > start {
        i -= 1;
        let code = bytes[i];
        if is_sep(code) {
            if !matched_slash {
                start_part = i + 1;
                break;
            }
            continue;
        }
        if end.is_none() {
            matched_slash = false;
            end = Some(i + 1);
        }
        if code == b'.' {
            if start_dot.is_none() {
                start_dot = Some(i);
            } else if pre_dot_state != 1 {
                pre_dot_state = 1;
            }
        } else if start_dot.is_some() {
            pre_dot_state = -1;
        }
    }

    let (Some(sd), Some(e)) = (start_dot, end) else {
        return String::new();
    };
    if pre_dot_state == 0 || (pre_dot_state == 1 && sd == e - 1 && sd == start_part + 1) {
        return String::new();
    }
    path[sd..e].to_owned()
}

fn normalize_posix(path: &str) -> String {
    if path.is_empty() {
        return ".".to_owned();
    }
    let bytes = path.as_bytes();
    let absolute = is_posix_sep(bytes[0]);
    let trailing = is_posix_sep(bytes[bytes.len() - 1]);

    let mut tail = normalize_string(path, !absolute, '/', is_posix_sep);
    if tail.is_empty() && !absolute {
        tail.push('.');
    }
    if !tail.is_empty() && trailing {
        tail.push('/');
    }

    if absolute { format!("/{tail}") } else { tail }
}

fn join_posix(parts: &[&str]) -> String {
    let non_empty: Vec<&str> = parts.iter().copied().filter(|s| !s.is_empty()).collect();
    if non_empty.is_empty() {
        return ".".to_owned();
    }
    normalize_posix(&non_empty.join("/"))
}

fn basename_posix(path: &str, suffix: &str) -> String {
    basename_common(path, suffix, is_posix_sep, false)
}

fn dirname_posix(path: &str) -> String {
    if path.is_empty() {
        return ".".to_owned();
    }
    let bytes = path.as_bytes();
    let mut end: Option<usize> = None;
    let mut matched_non_sep = false;

    for i in (1..bytes.len()).rev() {
        if is_posix_sep(bytes[i]) {
            if matched_non_sep {
                end = Some(i);
                break;
            }
        } else {
            matched_non_sep = true;
        }
    }

    let absolute = is_posix_sep(bytes[0]);
    let Some(end) = end else {
        return if absolute {
            "/".to_owned()
        } else {
            ".".to_owned()
        };
    };

    if absolute && end == 1 {
        return "//".to_owned();
    }
    // Node returns the slice verbatim, preserving repeated separators
    // immediately before the final component (NPATH-06).
    path[..end].to_owned()
}

fn extname_posix(path: &str) -> String {
    extname_common(path, is_posix_sep, 0)
}

fn parse_posix(path: &str) -> ParsedPath {
    let mut result = ParsedPath::default();
    if path.is_empty() {
        return result;
    }

    let bytes = path.as_bytes();
    let absolute = is_posix_sep(bytes[0]);
    let start = if absolute {
        result.root = "/".to_owned();
        1
    } else {
        0
    };

    let mut start_dot: Option<usize> = None;
    let mut start_part = 0;
    let mut end: Option<usize> = None;
    let mut matched_slash = true;
    let mut pre_dot_state: i8 = 0;

    let mut i = bytes.len();
    while i > start {
        i -= 1;
        let code = bytes[i];
        if is_posix_sep(code) {
            if !matched_slash {
                start_part = i + 1;
                break;
            }
            continue;
        }
        if end.is_none() {
            matched_slash = false;
            end = Some(i + 1);
        }
        if code == b'.' {
            if start_dot.is_none() {
                start_dot = Some(i);
            } else if pre_dot_state != 1 {
                pre_dot_state = 1;
            }
        } else if start_dot.is_some() {
            pre_dot_state = -1;
        }
    }

    if let Some(e) = end {
        let component_start = if start_part == 0 && absolute {
            1
        } else {
            start_part
        };
        // Node's condition uses raw `start_part + 1` even though slicing
        // uses the absolute-adjusted start (NPATH-17).
        let has_ext = start_dot.is_some_and(|sd| {
            pre_dot_state != 0 && !(pre_dot_state == 1 && sd == e - 1 && sd == start_part + 1)
        });
        if has_ext {
            let sd = start_dot.unwrap_or(e);
            result.name = path[component_start..sd].to_owned();
            result.base = path[component_start..e].to_owned();
            result.ext = path[sd..e].to_owned();
        } else {
            result.base = path[component_start..e].to_owned();
            result.name = result.base.clone();
        }
    }

    if start_part > 0 {
        result.dir = path[..start_part - 1].to_owned();
    } else if absolute {
        result.dir = "/".to_owned();
    }

    result
}

fn is_windows_reserved_name(path: &str, colon_index: Option<usize>) -> bool {
    let device_part: &str = match colon_index {
        Some(colon) => &path[..colon.min(path.len())],
        None => {
            // Node passes -1 to slice, dropping the last code unit.
            if path.is_empty() {
                ""
            } else {
                let mut end = path.len() - 1;
                while end > 0 && !path.is_char_boundary(end) {
                    end -= 1;
                }
                &path[..end]
            }
        }
    };
    let upper = device_part.to_uppercase();
    matches!(
        upper.as_str(),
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
            | "COM\u{b9}"
            | "COM\u{b2}"
            | "COM\u{b3}"
            | "LPT\u{b9}"
            | "LPT\u{b2}"
            | "LPT\u{b3}"
    )
}

fn normalize_win32(path: &str) -> String {
    let bytes = path.as_bytes();
    let len = bytes.len();
    if len == 0 {
        return ".".to_owned();
    }

    let mut root_end = 0;
    let mut device: Option<String> = None;
    // A reserved device name captured from a `\\?\`/`\\.\` namespace with
    // no separator after its colon (`\\?\COM1:foo`) keeps the tail glued
    // to the colon instead of fabricating a `\`.
    let mut device_sep = true;
    let mut absolute = false;
    let code = bytes[0];

    if len > 1 {
        if is_win32_sep(code) {
            absolute = true;
            if is_win32_sep(bytes[1]) {
                let mut j = 2;
                let mut last = j;
                while j < len && !is_win32_sep(bytes[j]) {
                    j += 1;
                }
                if j < len && j != last {
                    let first_part = &path[last..j];
                    last = j;
                    while j < len && is_win32_sep(bytes[j]) {
                        j += 1;
                    }
                    if j < len && j != last {
                        last = j;
                        while j < len && !is_win32_sep(bytes[j]) {
                            j += 1;
                        }
                        if j == len || j != last {
                            if first_part == "." || first_part == "?" {
                                // Device namespace (`\\?\...`, `\\.\...`):
                                // the device is only the first component
                                // and the rest is a normal tail (NPATH-08).
                                device = Some(format!("\\\\{first_part}"));
                                root_end = 4.min(len);
                                if let Some(colon_index) = path.find(':')
                                    && colon_index >= root_end
                                {
                                    let possible_device = &path[root_end..=colon_index];
                                    if is_windows_reserved_name(
                                        possible_device,
                                        Some(possible_device.len() - 1),
                                    ) {
                                        // Preserve the requested namespace
                                        // (`\\.\COM1:` stays `\\.\`, never
                                        // rewritten to `\\?\`).
                                        device =
                                            Some(format!("\\\\{first_part}\\{possible_device}"));
                                        root_end += possible_device.len();
                                        device_sep = colon_index + 1 >= len
                                            || is_win32_sep(bytes[colon_index + 1]);
                                    }
                                }
                            } else if j == len {
                                // UNC root only: return it with a trailing
                                // separator, as Node does.
                                return format!("\\\\{first_part}\\{}\\", &path[last..]);
                            } else {
                                device = Some(format!("\\\\{first_part}\\{}", &path[last..j]));
                                root_end = j;
                            }
                        }
                    }
                }
            } else {
                root_end = 1;
            }
        } else if is_device_root(code) && bytes[1] == b':' {
            device = Some(path[..2].to_owned());
            root_end = 2;
            if len > 2 && is_win32_sep(bytes[2]) {
                absolute = true;
                root_end = 3;
            }
        } else if let Some(colon_index) = path.find(':')
            && colon_index > 0
            && is_windows_reserved_name(path, Some(colon_index))
        {
            device = Some(path[..=colon_index].to_owned());
            root_end = colon_index + 1;
        }
    } else if is_win32_sep(code) {
        return "\\".to_owned();
    }

    let mut tail = if root_end < len {
        normalize_string(&path[root_end..], !absolute, '\\', is_win32_sep)
    } else {
        String::new()
    };

    if tail.is_empty() && !absolute {
        tail.push('.');
    }
    if !tail.is_empty() && is_win32_sep(bytes[len - 1]) {
        tail.push('\\');
    }
    if !absolute && device.is_none() && path.contains(':') {
        // CVE-2024-36139 parity: a relative input must never normalize into a
        // drive-rooted/absolute path.
        let tail_bytes = tail.as_bytes();
        if tail_bytes.len() >= 2 && is_device_root(tail_bytes[0]) && tail_bytes[1] == b':' {
            return format!(".\\{tail}");
        }
        let mut idx = 0usize;
        while idx < bytes.len() {
            if bytes[idx] == b':' && (idx == len - 1 || is_win32_sep(bytes[idx + 1])) {
                return format!(".\\{tail}");
            }
            idx += 1;
        }
    }

    // Reserved-name check on the original input (device-rooted spellings)
    // and on the normalized tail (`a\..\CON:foo` normalizes to a bare
    // reserved tail and must gain the `.\\` guard).
    if is_windows_reserved_name(path, path.find(':'))
        || (device.is_none() && !absolute && is_windows_reserved_name(&tail, tail.find(':')))
    {
        return format!(".\\{}{tail}", device.as_deref().unwrap_or_default());
    }

    match device {
        None => {
            if absolute {
                if tail.is_empty() {
                    "\\".to_owned()
                } else {
                    format!("\\{tail}")
                }
            } else {
                tail
            }
        }
        Some(dev) => {
            if absolute {
                if tail.is_empty() {
                    if device_sep { format!("{dev}\\") } else { dev }
                } else if device_sep {
                    format!("{dev}\\{tail}")
                } else {
                    format!("{dev}{tail}")
                }
            } else {
                format!("{dev}{tail}")
            }
        }
    }
}

fn join_win32(parts: &[&str]) -> String {
    let non_empty: Vec<&str> = parts.iter().copied().filter(|s| !s.is_empty()).collect();
    if non_empty.is_empty() {
        return ".".to_owned();
    }

    let mut needs_replace = true;
    let mut slash_count = 0;
    let first = non_empty[0].as_bytes();
    if is_win32_sep(first[0]) {
        slash_count += 1;
        if first.len() > 1 && is_win32_sep(first[1]) {
            slash_count += 1;
            if first.len() > 2 {
                if is_win32_sep(first[2]) {
                    slash_count += 1;
                } else {
                    needs_replace = false;
                }
            }
        }
    }

    let mut joined = non_empty.join("\\");
    if needs_replace {
        let joined_bytes = joined.as_bytes();
        while slash_count < joined_bytes.len() && is_win32_sep(joined_bytes[slash_count]) {
            slash_count += 1;
        }
        if slash_count >= 2 {
            joined = format!("\\{}", &joined[slash_count..]);
        }
    }

    // Skip normalization when a reserved device name is present, as Node
    // does (NPATH-02); only forward slashes are folded to backslashes.
    {
        let joined_bytes = joined.as_bytes();
        let mut parts: Vec<&str> = Vec::new();
        let mut part_start = 0usize;
        let mut i = 0usize;
        while i < joined_bytes.len() {
            if is_win32_sep(joined_bytes[i]) {
                if i > part_start {
                    parts.push(&joined[part_start..i]);
                }
                while i + 1 < joined_bytes.len() && is_win32_sep(joined_bytes[i + 1]) {
                    i += 1;
                }
                part_start = i + 1;
            }
            i += 1;
        }
        if part_start < joined_bytes.len() {
            parts.push(&joined[part_start..]);
        }
        if parts.iter().any(|part| {
            part.find(':')
                .is_some_and(|colon| is_windows_reserved_name(part, Some(colon)))
        }) {
            return joined.replace('/', "\\");
        }
    }

    normalize_win32(&joined)
}

fn basename_win32(path: &str, suffix: &str) -> String {
    basename_common(path, suffix, is_win32_sep, true)
}

fn dirname_win32(path: &str) -> String {
    let bytes = path.as_bytes();
    let len = bytes.len();
    if len == 0 {
        return ".".to_owned();
    }

    let mut root_end: Option<usize> = None;
    let mut offset = 0;
    let code = bytes[0];

    if len > 1 {
        if is_win32_sep(code) {
            root_end = Some(1);
            offset = 1;
            if is_win32_sep(bytes[1]) {
                let mut j = 2;
                let mut last = j;
                while j < len && !is_win32_sep(bytes[j]) {
                    j += 1;
                }
                if j < len && j != last {
                    last = j;
                    while j < len && is_win32_sep(bytes[j]) {
                        j += 1;
                    }
                    if j < len && j != last {
                        last = j;
                        while j < len && !is_win32_sep(bytes[j]) {
                            j += 1;
                        }
                        if j == len {
                            return path.to_owned();
                        }
                        if j != last {
                            root_end = Some(j + 1);
                            offset = j + 1;
                        }
                    }
                }
            }
        } else if is_device_root(code) && bytes[1] == b':' {
            root_end = Some(2);
            offset = 2;
            if len > 2 && is_win32_sep(bytes[2]) {
                root_end = Some(3);
                offset = 3;
            }
        }
    } else if is_win32_sep(code) {
        return path.to_owned();
    }

    let mut end: Option<usize> = None;
    let mut matched_slash = true;
    let mut i = len;
    while i > offset {
        i -= 1;
        if is_win32_sep(bytes[i]) {
            if !matched_slash {
                end = Some(i);
                break;
            }
        } else {
            matched_slash = false;
        }
    }

    let Some(end) = end else {
        return match root_end {
            None => ".".to_owned(),
            Some(re) => path[..re].to_owned(),
        };
    };

    path[..end].to_owned()
}

fn extname_win32(path: &str) -> String {
    let bytes = path.as_bytes();
    let start = if bytes.len() >= 2 && bytes[1] == b':' && is_device_root(bytes[0]) {
        2
    } else {
        0
    };
    extname_common(path, is_win32_sep, start)
}

fn is_absolute_win32(path: &str) -> bool {
    let bytes = path.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let code = bytes[0];
    if is_win32_sep(code) {
        return true;
    }
    is_device_root(code) && bytes.len() > 2 && bytes[1] == b':' && is_win32_sep(bytes[2])
}

fn parse_win32(path: &str) -> ParsedPath {
    let mut result = ParsedPath::default();
    let bytes = path.as_bytes();
    let len = bytes.len();
    if len == 0 {
        return result;
    }

    let mut root_end = 0;
    let code = bytes[0];

    if len > 1 {
        if is_win32_sep(code) {
            root_end = 1;
            if is_win32_sep(bytes[1]) {
                let mut j = 2;
                let mut last = j;
                while j < len && !is_win32_sep(bytes[j]) {
                    j += 1;
                }
                if j < len && j != last {
                    last = j;
                    while j < len && is_win32_sep(bytes[j]) {
                        j += 1;
                    }
                    if j < len && j != last {
                        last = j;
                        while j < len && !is_win32_sep(bytes[j]) {
                            j += 1;
                        }
                        if j == len {
                            root_end = j;
                        } else if j != last {
                            root_end = j + 1;
                        }
                    }
                }
            }
        } else if is_device_root(code) && bytes[1] == b':' {
            root_end = 2;
            if len > 2 {
                if is_win32_sep(bytes[2]) {
                    if len == 3 {
                        result.root = path.to_owned();
                        result.dir = path.to_owned();
                        return result;
                    }
                    root_end = 3;
                }
            } else {
                result.root = path.to_owned();
                result.dir = path.to_owned();
                return result;
            }
        }
    } else if is_win32_sep(code) {
        result.root = path.to_owned();
        result.dir = path.to_owned();
        return result;
    }

    if root_end > 0 {
        result.root = path[..root_end].to_owned();
    }

    let mut start_dot: Option<usize> = None;
    let mut start_part = root_end;
    let mut end: Option<usize> = None;
    let mut matched_slash = true;
    let mut pre_dot_state: i8 = 0;

    let mut i = len;
    while i > root_end {
        i -= 1;
        let b = bytes[i];
        if is_win32_sep(b) {
            if !matched_slash {
                start_part = i + 1;
                break;
            }
            continue;
        }
        if end.is_none() {
            matched_slash = false;
            end = Some(i + 1);
        }
        if b == b'.' {
            if start_dot.is_none() {
                start_dot = Some(i);
            } else if pre_dot_state != 1 {
                pre_dot_state = 1;
            }
        } else if start_dot.is_some() {
            pre_dot_state = -1;
        }
    }

    if let Some(e) = end {
        let has_ext = start_dot.is_some_and(|sd| {
            pre_dot_state != 0 && !(pre_dot_state == 1 && sd == e - 1 && sd == start_part + 1)
        });
        if has_ext {
            let sd = start_dot.unwrap_or(e);
            result.name = path[start_part..sd].to_owned();
            result.base = path[start_part..e].to_owned();
            result.ext = path[sd..e].to_owned();
        } else {
            result.base = path[start_part..e].to_owned();
            result.name = result.base.clone();
        }
    }

    if start_part > 0 && start_part != root_end {
        result.dir = path[..start_part - 1].to_owned();
    } else {
        result.dir = result.root.clone();
    }

    result
}

/// Node's `posixCwd`: on a Windows host the native cwd (`C:\work`) becomes
/// a POSIX absolute path (`/work`); on a POSIX host it is used unchanged.
fn posix_cwd_from_native(cwd: &str) -> String {
    if !cwd.is_empty() && is_posix_sep(cwd.as_bytes()[0]) {
        return cwd.to_owned();
    }
    let converted: String = cwd
        .chars()
        .map(|ch| if ch == '\\' { '/' } else { ch })
        .collect();
    match converted.find('/') {
        Some(index) => converted[index..].to_owned(),
        None => format!("/{converted}"),
    }
}

fn resolve_posix<F>(parts: &[&str], mut get_cwd: F) -> Result<String, NodeCoreError>
where
    F: FnMut() -> Result<String, NodeCoreError>,
{
    let mut tails: Vec<String> = Vec::new();
    let mut resolved_abs = false;
    for &part in parts.iter().rev() {
        if part.is_empty() {
            continue;
        }
        tails.push(part.to_owned());
        if is_posix_sep(part.as_bytes()[0]) {
            resolved_abs = true;
            break;
        }
    }
    if !resolved_abs {
        let cwd = get_cwd()?;
        resolved_abs = !cwd.is_empty() && is_posix_sep(cwd.as_bytes()[0]);
        if !cwd.is_empty() {
            tails.push(cwd);
        }
    }
    tails.reverse();
    let joined = tails.join("/");
    let normalized = if joined.is_empty() {
        String::new()
    } else {
        normalize_string(&joined, !resolved_abs, '/', is_posix_sep)
    };
    if resolved_abs {
        Ok(format!("/{normalized}"))
    } else if normalized.is_empty() {
        Ok(".".to_owned())
    } else {
        Ok(normalized)
    }
}

/// Node's Win32 `resolve` root matching: returns `(device, absolute, root_end)`.
/// Device-less rooted paths (`\foo`) are absolute with an empty device, and
/// `\\?\` / `\\.\` device namespaces keep only their first component as the
/// device (NPATH-04/08).
fn win32_resolve_root(path: &str) -> (String, bool, usize) {
    let bytes = path.as_bytes();
    let len = bytes.len();
    if len == 0 {
        return (String::new(), false, 0);
    }
    let code = bytes[0];
    if len == 1 {
        if is_win32_sep(code) {
            return (String::new(), true, 1);
        }
        return (String::new(), false, 0);
    }
    if is_win32_sep(code) {
        if is_win32_sep(bytes[1]) {
            let mut j = 2usize;
            let mut last = j;
            while j < len && !is_win32_sep(bytes[j]) {
                j += 1;
            }
            if j < len && j != last {
                let first_part = &path[last..j];
                last = j;
                while j < len && is_win32_sep(bytes[j]) {
                    j += 1;
                }
                if j < len && j != last {
                    last = j;
                    while j < len && !is_win32_sep(bytes[j]) {
                        j += 1;
                    }
                    if j == len || j != last {
                        if first_part != "." && first_part != "?" {
                            return (format!("\\\\{first_part}\\{}", &path[last..j]), true, j);
                        }
                        return (format!("\\\\{first_part}"), true, 4.min(len));
                    }
                }
            }
            return (String::new(), true, 0);
        }
        return (String::new(), true, 1);
    }
    if is_device_root(code) && bytes[1] == b':' {
        let absolute = len > 2 && is_win32_sep(bytes[2]);
        return (path[..2].to_owned(), absolute, if absolute { 3 } else { 2 });
    }
    (String::new(), false, 0)
}

fn resolve_win32<F, G>(
    parts: &[&str],
    mut get_cwd: F,
    mut get_env: G,
) -> Result<String, NodeCoreError>
where
    F: FnMut() -> Result<String, NodeCoreError>,
    G: FnMut(&str) -> Option<String>,
{
    // Port of Node's Win32 `resolve` loop (NPATH-04/05): right-to-left,
    // device-less absolute results are allowed, and a drive-relative tail
    // consults the per-drive cwd (`=C:` env entry) falling back to the
    // drive root when it does not point at the requested drive.
    let mut resolved_device = String::new();
    let mut tails: Vec<String> = Vec::new();
    let mut resolved_absolute = false;

    for idx in (-1..parts.len() as isize).rev() {
        let candidate: String = if idx >= 0 {
            let part = parts[idx as usize];
            if part.is_empty() {
                continue;
            }
            part.to_owned()
        } else if resolved_device.is_empty() {
            get_cwd()?
        } else {
            let env_path =
                get_env(&format!("={resolved_device}")).filter(|value| !value.is_empty());
            let mut path = env_path.unwrap_or_else(|| get_cwd().unwrap_or_default());
            let lower_prefix: String = path.chars().take(2).collect::<String>().to_lowercase();
            let third_is_backslash = path.chars().nth(2) == Some('\\');
            if path.is_empty()
                || (lower_prefix != resolved_device.to_lowercase() && third_is_backslash)
            {
                path = format!("{resolved_device}\\");
            }
            path
        };
        if candidate.is_empty() {
            continue;
        }
        let (device, is_absolute, root_end) = win32_resolve_root(&candidate);
        if !device.is_empty() {
            if !resolved_device.is_empty() {
                if device.to_lowercase() != resolved_device.to_lowercase() {
                    continue;
                }
            } else {
                resolved_device = device;
            }
        }
        if resolved_absolute {
            if !resolved_device.is_empty() {
                break;
            }
        } else {
            tails.push(candidate[root_end..].to_owned());
            resolved_absolute = is_absolute;
            if is_absolute && !resolved_device.is_empty() {
                break;
            }
        }
    }

    let mut tail_string = String::new();
    if !tails.is_empty() {
        tails.reverse();
        tail_string = tails.join("\\");
        tail_string.push('\\');
    }
    let tail = if tail_string.is_empty() {
        String::new()
    } else {
        normalize_string(&tail_string, !resolved_absolute, '\\', is_win32_sep)
    };
    if resolved_absolute {
        Ok(format!("{resolved_device}\\{tail}"))
    } else {
        let result = format!("{resolved_device}{tail}");
        Ok(if result.is_empty() {
            ".".to_owned()
        } else {
            result
        })
    }
}

fn relative_tail(from: &str, to: &str, separator: char, fold_case: bool) -> String {
    let sep_str = if separator == '/' { "/" } else { "\\" };
    let source: Vec<&str> = if from.is_empty() {
        Vec::new()
    } else {
        from.split(separator).collect()
    };
    let target: Vec<&str> = if to.is_empty() {
        Vec::new()
    } else {
        to.split(separator).collect()
    };

    let mut common = 0;
    while common < source.len() && common < target.len() {
        let same = if fold_case {
            source[common].eq_ignore_ascii_case(target[common])
        } else {
            source[common] == target[common]
        };
        if !same {
            break;
        }
        common += 1;
    }

    let mut out: Vec<&str> = Vec::with_capacity((source.len() - common) + (target.len() - common));
    out.resize(source.len() - common, "..");
    out.extend_from_slice(&target[common..]);

    let joined = out.join(sep_str);
    let bytes = joined.as_bytes();
    if fold_case && bytes.len() >= 2 && is_device_root(bytes[0]) && bytes[1] == b':' {
        format!(".\\{joined}")
    } else {
        joined
    }
}

fn native_cwd_string() -> Result<String, NodeCoreError> {
    let dir = std::env::current_dir().map_err(|_| NodeCoreError::Unavailable {
        reason: "current working directory is unavailable",
    })?;
    dir.into_os_string()
        .into_string()
        .map_err(|_| NodeCoreError::InvalidUtf8 {
            reason: "current working directory is not valid UTF-8",
        })
}

fn relative_posix(from: &str, to: &str, cwd: Option<&str>) -> Result<String, NodeCoreError> {
    if from == to {
        return Ok(String::new());
    }

    let mut cached_cwd: Option<String> = None;
    let mut read_cwd = || -> Result<String, NodeCoreError> {
        if let Some(ref c) = cached_cwd {
            return Ok(c.clone());
        }
        // Node's `posix.resolve`/`relative` use the host cwd converted to
        // POSIX form on Windows hosts (NPATH-04), never an error.
        let base = match cwd {
            Some("") => String::new(),
            Some(c) => posix_cwd_from_native(c),
            None => match native_cwd_string() {
                Ok(native) => {
                    if Style::native() == Style::Posix {
                        native
                    } else {
                        posix_cwd_from_native(&native)
                    }
                }
                Err(_) => "/".to_owned(),
            },
        };
        cached_cwd = Some(base.clone());
        Ok(base)
    };

    let source = resolve_posix(&[from], &mut read_cwd)?;
    let target = resolve_posix(&[to], &mut read_cwd)?;
    if source == target {
        return Ok(String::new());
    }
    // Resolved paths are rooted (`/…`) unless the cwd was empty, in which
    // case the result may be a bare relative path starting with a
    // multi-byte character — slicing `[1..]` would panic on the char
    // boundary, so strip the root prefix only when present.
    let source = source.strip_prefix('/').unwrap_or(source.as_str());
    let target = target.strip_prefix('/').unwrap_or(target.as_str());
    Ok(relative_tail(source, target, '/', false))
}

fn chars_slice(chars: &[char], start: usize, end: usize) -> String {
    // JS `slice` clamps out-of-range bounds; mirror that instead of
    // panicking when the Win32 relative algorithm computes crossed bounds
    // for device-less rooted paths.
    let start = start.min(chars.len());
    let end = end.min(chars.len()).max(start);
    chars[start..end].iter().collect()
}

/// Decodes the JS lone-surrogate sentinel encoding into logical units.
///
/// The JS facade encodes a lone surrogate `U+D800..U+DFFF` as
/// `\u{E000}0XXXX` (four hex digits) and a literal `U+E000` as
/// `\u{E000}\u{E000}` before crossing the host boundary. Glob matching
/// and the Win32 `relative` device-root shortcut must compare *logical*
/// code units, not encoded characters: an encoded lone surrogate is one
/// unit (`0xD800` etc.), a doubled `\u{E000}` is one unit (`0xE000`), a
/// lone `\u{E000}` (direct Rust callers) is also `0xE000`, and every
/// other character is its own scalar value (so ASCII syntax characters
/// keep their exact values). `?`, character classes, and ranges then
/// see the same units Node's JS implementation sees.
fn decode_sentinel_units(chars: &[char]) -> Vec<u32> {
    let mut out = Vec::with_capacity(chars.len());
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '\u{E000}' {
            if i + 1 < chars.len() && chars[i + 1] == '\u{E000}' {
                out.push(0xE000);
                i += 2;
                continue;
            }
            if i + 1 < chars.len() && chars[i + 1] == '0' && i + 5 < chars.len() {
                let mut code: u32 = 0;
                let mut ok = true;
                for k in 0..4 {
                    match chars[i + 2 + k].to_digit(16) {
                        Some(value) => code = code * 16 + value,
                        None => {
                            ok = false;
                            break;
                        }
                    }
                }
                if ok && (0xD800..=0xDFFF).contains(&code) {
                    out.push(code);
                    i += 6;
                    continue;
                }
            }
            out.push(0xE000);
            i += 1;
            continue;
        }
        out.push(chars[i] as u32);
        i += 1;
    }
    out
}

fn decode_sentinel_units_str(value: &str) -> Vec<u32> {
    let chars: Vec<char> = value.chars().collect();
    decode_sentinel_units(&chars)
}

fn relative_win32(
    from: &str,
    to: &str,
    cwd: Option<&str>,
    env_lookup: &mut dyn FnMut(&str) -> Option<String>,
) -> Result<String, NodeCoreError> {
    if from == to {
        return Ok(String::new());
    }

    let mut cached_cwd: Option<String> = None;
    let mut read_cwd = || -> Result<String, NodeCoreError> {
        if let Some(ref c) = cached_cwd {
            return Ok(c.clone());
        }
        // Node resolves both endpoints against the host cwd verbatim
        // (a POSIX cwd yields device-less rooted Win32 paths), so mixed
        // relative/absolute endpoints resolve instead of erroring.
        let base = match cwd {
            Some(c) => c.to_owned(),
            None => native_cwd_string().unwrap_or_else(|_| "/".to_owned()),
        };
        cached_cwd = Some(base.clone());
        Ok(base)
    };

    let from_orig = resolve_win32(&[from], &mut read_cwd, &mut *env_lookup)?;
    let to_orig = resolve_win32(&[to], &mut read_cwd, &mut *env_lookup)?;
    if from_orig == to_orig {
        return Ok(String::new());
    }

    // Port of Node's Win32 `relative` character algorithm (NPATH-13),
    // operating on Unicode scalar values with full lowercasing.
    let from_lower: Vec<char> = from_orig.to_lowercase().chars().collect();
    let to_lower: Vec<char> = to_orig.to_lowercase().chars().collect();
    if from_lower == to_lower {
        return Ok(String::new());
    }
    let from_chars: Vec<char> = from_orig.chars().collect();
    let to_chars: Vec<char> = to_orig.chars().collect();

    if from_lower.len() != from_chars.len() || to_lower.len() != to_chars.len() {
        let mut from_split: Vec<&str> = from_orig.split('\\').collect();
        let mut to_split: Vec<&str> = to_orig.split('\\').collect();
        if from_split.last() == Some(&"") {
            from_split.pop();
        }
        if to_split.last() == Some(&"") {
            to_split.pop();
        }
        let length = from_split.len().min(to_split.len());
        let mut i = 0usize;
        while i < length && from_split[i].to_lowercase() == to_split[i].to_lowercase() {
            i += 1;
        }
        if i == 0 {
            return Ok(to_orig);
        }
        if i == length {
            if to_split.len() > length {
                return Ok(to_split[i..].join("\\"));
            }
            if from_split.len() > length {
                return Ok(format!("{}..", "..\\".repeat(from_split.len() - 1 - i)));
            }
            return Ok(String::new());
        }
        return Ok(format!(
            "{}{}",
            "..\\".repeat(from_split.len() - i),
            to_split[i..].join("\\")
        ));
    }

    let mut from_start = 0usize;
    while from_start < from_lower.len() && from_lower[from_start] == '\\' {
        from_start += 1;
    }
    let mut from_end = from_lower.len();
    while from_end > from_start + 1 && from_lower[from_end - 1] == '\\' {
        from_end -= 1;
    }
    let mut to_start = 0usize;
    while to_start < to_lower.len() && to_lower[to_start] == '\\' {
        to_start += 1;
    }
    let mut to_end = to_lower.len();
    while to_end > to_start + 1 && to_lower[to_end - 1] == '\\' {
        to_end -= 1;
    }
    let from_len = from_end - from_start;
    let to_len = to_end - to_start;
    let length = from_len.min(to_len);

    let mut last_common_sep: isize = -1;
    let mut i = 0usize;
    while i < length {
        let from_code = from_lower[from_start + i];
        if from_code != to_lower[to_start + i] {
            break;
        }
        if from_code == '\\' {
            last_common_sep = i as isize;
        }
        i += 1;
    }

    // The `i == 2` case is Node's drive-root special case (`C:…`).
    // For device-less rooted paths (`\abc`) it computes crossed slice
    // bounds; Node's JS `slice` clamps those to empty ranges (yielding
    // `""` / remainder like `"c"`), and `chars_slice` mirrors that
    // clamping instead of panicking — preserving Node-compatible
    // results for both drive-rooted and rooted inputs.
    if i != length {
        if last_common_sep == -1 {
            return Ok(to_orig);
        }
    } else {
        // Node's `i === 2` device-root shortcut counts *logical* code
        // units. A sentinel-encoded segment such as `"\u{E000}\u{E000}"`
        // (one logical `U+E000`) is two encoded chars, so the encoded
        // index reaching 2 must not fire the shortcut; conversely a
        // logical length of 2 reached through sentinel sequences (an
        // encoded index past 2) still must. Slicing stays in encoded
        // coordinates, which the JS facade decodes on return.
        let logical_common_len =
            decode_sentinel_units(&from_chars[from_start..from_start + i]).len();
        if to_len > length {
            if to_lower[to_start + i] == '\\' {
                return Ok(chars_slice(&to_chars, to_start + i + 1, to_end));
            }
            if logical_common_len == 2 {
                return Ok(chars_slice(&to_chars, to_start + i, to_end));
            }
        }
        if from_len > length {
            if from_lower[from_start + i] == '\\' {
                last_common_sep = i as isize;
            } else if logical_common_len == 2 {
                last_common_sep = i as isize + 1;
            }
        }
        if last_common_sep == -1 {
            last_common_sep = 0;
        }
    }

    let mut out = String::new();
    let mut j = from_start + last_common_sep as usize + 1;
    while j <= from_end {
        if j == from_end || from_lower[j] == '\\' {
            if out.is_empty() {
                out.push_str("..");
            } else {
                out.push_str("\\..");
            }
        }
        j += 1;
    }

    let mut to_slice_start = to_start + last_common_sep as usize;
    if !out.is_empty() {
        out.push_str(&chars_slice(&to_chars, to_slice_start, to_end));
        return Ok(out);
    }
    if to_slice_start < to_chars.len() && to_chars[to_slice_start] == '\\' {
        to_slice_start += 1;
    }
    Ok(chars_slice(&to_chars, to_slice_start, to_end))
}

const MAX_GLOB_BRACE_DEPTH: usize = 64;
const MAX_GLOB_BRACE_EXPANSIONS: usize = 4096;
const MAX_GLOB_EXPANDED_BYTES: usize = 1024 * 1024;
const MAX_GLOB_STEPS: usize = 500_000;

fn step_glob(steps: &mut usize) -> Result<(), NodeCoreError> {
    *steps = steps.saturating_add(1);
    if *steps > MAX_GLOB_STEPS {
        return Err(NodeCoreError::InputTooLarge {
            limit: MAX_GLOB_STEPS,
            actual: Some(*steps),
        });
    }
    Ok(())
}

fn expand_glob_braces(pattern: &str, allow_escape: bool) -> Result<Vec<String>, NodeCoreError> {
    let mut expanded_bytes = 0usize;
    expand_braces_inner(pattern, allow_escape, 0, &mut expanded_bytes)
}

fn expand_braces_inner(
    pattern: &str,
    allow_escape: bool,
    depth: usize,
    expanded_bytes: &mut usize,
) -> Result<Vec<String>, NodeCoreError> {
    if depth > MAX_GLOB_BRACE_DEPTH {
        return Err(NodeCoreError::InvalidInput {
            reason: "glob brace nesting exceeds maximum depth",
        });
    }

    let mut prefixes = vec![String::new()];
    let mut remaining = pattern;
    let mut saw_brace = false;

    while let Some((open, close, comma_offsets)) = find_brace_group(remaining, allow_escape) {
        saw_brace = true;
        let prefix = &remaining[..open];
        let mut expanded_parts = Vec::new();
        let mut part_start = open + 1;
        for comma_idx in comma_offsets.iter().copied().chain(std::iter::once(close)) {
            let part = &remaining[part_start..comma_idx];
            let sub = expand_braces_inner(part, allow_escape, depth + 1, expanded_bytes)?;
            // Cumulative expanded-byte budget shared across every nested
            // expansion: abort as soon as the running total crosses 1 MiB
            // instead of only noticing after building all copies.
            for piece in &sub {
                *expanded_bytes = expanded_bytes.saturating_add(piece.len());
                if *expanded_bytes > MAX_GLOB_EXPANDED_BYTES {
                    return Err(NodeCoreError::InputTooLarge {
                        limit: MAX_GLOB_EXPANDED_BYTES,
                        actual: Some(*expanded_bytes),
                    });
                }
            }
            if expanded_parts.len().saturating_add(sub.len()) > MAX_GLOB_BRACE_EXPANSIONS {
                return Err(NodeCoreError::InputTooLarge {
                    limit: MAX_GLOB_BRACE_EXPANSIONS,
                    actual: None,
                });
            }
            expanded_parts.extend(sub);
            part_start = comma_idx + 1;
        }

        let total = prefixes.len().saturating_mul(expanded_parts.len());
        if total > MAX_GLOB_BRACE_EXPANSIONS {
            return Err(NodeCoreError::InputTooLarge {
                limit: MAX_GLOB_BRACE_EXPANSIONS,
                actual: None,
            });
        }

        // Bound total expanded bytes as well as the expansion count, so a
        // large pattern cannot amplify into hundreds of full copies
        // (NPATH-21).
        let mut total_bytes = 0usize;
        for pre in &prefixes {
            for mid in &expanded_parts {
                total_bytes = total_bytes
                    .saturating_add(pre.len())
                    .saturating_add(prefix.len())
                    .saturating_add(mid.len());
                if total_bytes > MAX_GLOB_EXPANDED_BYTES {
                    return Err(NodeCoreError::InputTooLarge {
                        limit: MAX_GLOB_EXPANDED_BYTES,
                        actual: Some(total_bytes),
                    });
                }
            }
        }

        let mut next_prefixes = Vec::with_capacity(total);
        for pre in &prefixes {
            for mid in &expanded_parts {
                let mut combined = String::with_capacity(pre.len() + prefix.len() + mid.len());
                combined.push_str(pre);
                combined.push_str(prefix);
                combined.push_str(mid);
                next_prefixes.push(combined);
            }
        }
        prefixes = next_prefixes;
        remaining = &remaining[close + 1..];
    }

    if !remaining.is_empty() {
        if saw_brace {
            let total_bytes: usize = prefixes.iter().fold(0usize, |acc, pre| {
                acc.saturating_add(pre.len() + remaining.len())
            });
            if total_bytes > MAX_GLOB_EXPANDED_BYTES {
                return Err(NodeCoreError::InputTooLarge {
                    limit: MAX_GLOB_EXPANDED_BYTES,
                    actual: Some(total_bytes),
                });
            }
        }
        for pre in &mut prefixes {
            pre.push_str(remaining);
        }
    }
    Ok(prefixes)
}

type BraceGroup = (usize, usize, Vec<usize>);
type BraceFrame = (usize, Vec<usize>, Option<BraceGroup>);

/// Finds the leftmost valid `{a,b}` brace group in `pattern` in a single O(N) pass.
fn find_brace_group(pattern: &str, allow_escape: bool) -> Option<BraceGroup> {
    let bytes = pattern.as_bytes();
    let mut i = 0usize;
    let mut in_class = false;
    // Stack frames: (open_idx, top_level_commas, earliest_valid_descendant).
    let mut stack: Vec<BraceFrame> = Vec::new();

    while i < bytes.len() {
        let b = bytes[i];
        if allow_escape && b == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if b == b'[' && !in_class {
            in_class = true;
            i += 1;
            continue;
        }
        if b == b']' && in_class {
            in_class = false;
            i += 1;
            continue;
        }
        if !in_class {
            if b == b'{' {
                stack.push((i, Vec::new(), None));
            } else if b == b',' {
                if let Some(top) = stack.last_mut() {
                    top.1.push(i);
                }
            } else if b == b'}'
                && let Some((open_idx, commas, best_child)) = stack.pop()
            {
                let valid = if !commas.is_empty() {
                    Some((open_idx, i, commas))
                } else {
                    best_child
                };
                if stack.is_empty() {
                    if valid.is_some() {
                        return valid;
                    }
                } else if let Some(v) = valid {
                    stack
                        .last_mut()
                        .expect("non-empty stack")
                        .2
                        .get_or_insert(v);
                }
            }
        }
        i += 1;
    }

    for (_, _, best_child) in stack {
        if best_child.is_some() {
            return best_child;
        }
    }
    None
}

#[derive(Clone, Debug)]
enum ClassItem {
    Single(u32),
    Range(u32, u32),
}

#[derive(Clone, Debug)]
struct CharClass {
    negated: bool,
    ascii: [u64; 4],
    non_ascii: Vec<ClassItem>,
    only_dot: bool,
}

impl CharClass {
    fn contains_ascii(&self, ch: u32) -> bool {
        let value = ch as usize;
        value < 128 && (self.ascii[value / 64] >> (value % 64)) & 1 == 1
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExtOp {
    Not,
    Optional,
    At,
    OneOrMore,
    ZeroOrMore,
}

#[derive(Clone, Debug)]
enum SegToken {
    Star,
    AnyChar,
    Literal(u32),
    CharClass(CharClass),
    ExtGlob {
        op: ExtOp,
        alternatives: Vec<Vec<SegToken>>,
    },
}

#[derive(Clone, Debug)]
enum PatSeg {
    GlobStar,
    Tokens(Vec<SegToken>),
}

struct GlobPatternInfo {
    root: bool,
    trailing_slash: bool,
    segs: Vec<PatSeg>,
}

/// Splits a pattern into segments on `/`, respecting character classes and
/// extglob parentheses depth.
///
/// Metered O(N): loop steps are charged to `steps`, and the closing `]`
/// for a class starting at any offset is answered in O(1) from a
/// precomputed next-unescaped-`]` table, so a pattern of millions of
/// unclosed `[` cannot trigger O(N²) rescanning.
fn split_glob_pattern_segments(
    pat: &str,
    allow_escape: bool,
    steps: &mut usize,
) -> Result<Vec<String>, NodeCoreError> {
    let chars: Vec<char> = pat.chars().collect();
    // `escaped[k]` marks characters skipped by a preceding `\` in a
    // left-to-right scan; `next_close[k]` is the first unescaped `]` at
    // or after `k` (or `usize::MAX`). Both are single O(N) passes.
    let mut escaped = vec![false; chars.len()];
    let mut k = 0usize;
    while k < chars.len() {
        if allow_escape && chars[k] == '\\' && k + 1 < chars.len() {
            escaped[k + 1] = true;
            k += 2;
        } else {
            k += 1;
        }
    }
    let mut next_close = vec![usize::MAX; chars.len() + 1];
    let mut seen: Option<usize> = None;
    for idx in (0..chars.len()).rev() {
        if chars[idx] == ']' && !escaped[idx] {
            seen = Some(idx);
        }
        next_close[idx] = seen.unwrap_or(usize::MAX);
    }
    let mut segments: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut paren_depth = 0usize;
    let mut i = 0usize;
    while i < chars.len() {
        step_glob(steps)?;
        let ch = chars[i];
        if allow_escape && ch == '\\' && i + 1 < chars.len() {
            current.push(ch);
            current.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if ch == '[' {
            // Copy a whole character class verbatim when it closes.
            let mut j = i + 1;
            if j < chars.len() && (chars[j] == '!' || chars[j] == '^') {
                j += 1;
            }
            if j < chars.len() && chars[j] == ']' {
                j += 1;
            }
            // Memoized lookup: no closing `]` after this offset is O(1).
            let close = if j < chars.len() {
                next_close[j]
            } else {
                usize::MAX
            };
            if close != usize::MAX {
                for ch2 in &chars[i..=close] {
                    current.push(*ch2);
                }
                i = close + 1;
                continue;
            }
            current.push(ch);
            i += 1;
            continue;
        }
        match ch {
            '(' => {
                paren_depth += 1;
                current.push(ch);
            }
            ')' => {
                paren_depth = paren_depth.saturating_sub(1);
                current.push(ch);
            }
            '/' if paren_depth == 0 => {
                segments.push(std::mem::take(&mut current));
            }
            _ => current.push(ch),
        }
        i += 1;
    }
    segments.push(current);
    Ok(segments)
}

fn tokenize_glob_pattern(
    pat: &str,
    allow_escape: bool,
    steps: &mut usize,
) -> Result<GlobPatternInfo, NodeCoreError> {
    let root = pat.starts_with('/');
    let trailing_slash = pat.len() > 1
        && pat.ends_with('/')
        && !(allow_escape && pat.as_bytes().get(pat.len() - 2) == Some(&b'\\'));
    let raw_owned = split_glob_pattern_segments(pat, allow_escape, steps)?;
    let raw_refs: Vec<&str> = raw_owned.iter().map(String::as_str).collect();
    let normalized = normalize_glob_segments(&raw_refs);
    let mut segs = Vec::new();
    for seg in &normalized {
        step_glob(steps)?;
        if seg == "**" {
            if !matches!(segs.last(), Some(PatSeg::GlobStar)) {
                segs.push(PatSeg::GlobStar);
            }
        } else {
            segs.push(PatSeg::Tokens(tokenize_segment(seg, allow_escape, steps)?));
        }
    }
    Ok(GlobPatternInfo {
        root,
        trailing_slash,
        segs,
    })
}

fn ext_op(ch: u32) -> Option<ExtOp> {
    match ch {
        0x21 => Some(ExtOp::Not),
        0x3f => Some(ExtOp::Optional),
        0x40 => Some(ExtOp::At),
        0x2b => Some(ExtOp::OneOrMore),
        0x2a => Some(ExtOp::ZeroOrMore),
        _ => None,
    }
}

fn parse_extglob(
    chars: &[u32],
    start: usize,
    allow_escape: bool,
    steps: &mut usize,
    depth: usize,
) -> Result<Option<(usize, SegToken)>, NodeCoreError> {
    if depth > 32 {
        return Ok(None);
    }
    let op = ext_op(chars[start]).expect("extglob operator");
    let mut alternatives: Vec<Vec<SegToken>> = Vec::new();
    let mut current_tokens: Vec<SegToken> = Vec::new();
    let mut i = start + 2;
    loop {
        if i >= chars.len() {
            return Ok(None);
        }
        step_glob(steps)?;
        let ch = chars[i];
        if allow_escape && ch == 0x5c && i + 1 < chars.len() {
            current_tokens.push(SegToken::Literal(chars[i + 1]));
            i += 2;
            continue;
        }
        if ch == 0x5b
            && let Some((next_idx, class)) = parse_char_class(chars, i + 1, allow_escape, steps)?
        {
            current_tokens.push(SegToken::CharClass(class));
            i = next_idx;
            continue;
        }
        if ext_op(ch).is_some()
            && i + 1 < chars.len()
            && chars[i + 1] == 0x28
            && let Some((next_idx, token)) =
                parse_extglob(chars, i, allow_escape, steps, depth + 1)?
        {
            current_tokens.push(token);
            i = next_idx;
            continue;
        }
        match ch {
            0x7c => {
                alternatives.push(std::mem::take(&mut current_tokens));
                i += 1;
            }
            0x29 => {
                alternatives.push(current_tokens);
                return Ok(Some((i + 1, SegToken::ExtGlob { op, alternatives })));
            }
            0x2a => {
                if !matches!(current_tokens.last(), Some(SegToken::Star)) {
                    current_tokens.push(SegToken::Star);
                }
                i += 1;
            }
            0x3f => {
                current_tokens.push(SegToken::AnyChar);
                i += 1;
            }
            _ => {
                current_tokens.push(SegToken::Literal(ch));
                i += 1;
            }
        }
    }
}

fn tokenize_segment(
    pat: &str,
    allow_escape: bool,
    steps: &mut usize,
) -> Result<Vec<SegToken>, NodeCoreError> {
    let chars: Vec<u32> = decode_sentinel_units_str(pat);
    let mut tokens = Vec::with_capacity(chars.len());
    let mut i = 0usize;

    while i < chars.len() {
        step_glob(steps)?;
        let ch = chars[i];
        if allow_escape && ch == 0x5c && i + 1 < chars.len() {
            tokens.push(SegToken::Literal(chars[i + 1]));
            i += 2;
            continue;
        }
        if ext_op(ch).is_some()
            && i + 1 < chars.len()
            && chars[i + 1] == 0x28
            && let Some((next_idx, token)) = parse_extglob(&chars, i, allow_escape, steps, 0)?
        {
            tokens.push(token);
            i = next_idx;
            continue;
        }
        match ch {
            0x2a => {
                if !matches!(tokens.last(), Some(SegToken::Star)) {
                    tokens.push(SegToken::Star);
                }
                i += 1;
            }
            0x3f => {
                tokens.push(SegToken::AnyChar);
                i += 1;
            }
            0x5b => {
                if let Some((next_idx, class)) =
                    parse_char_class(&chars, i + 1, allow_escape, steps)?
                {
                    tokens.push(SegToken::CharClass(class));
                    i = next_idx;
                } else {
                    tokens.push(SegToken::Literal(0x5b));
                    i += 1;
                }
            }
            _ => {
                tokens.push(SegToken::Literal(ch));
                i += 1;
            }
        }
    }

    Ok(tokens)
}

fn parse_char_class(
    chars: &[u32],
    start: usize,
    allow_escape: bool,
    steps: &mut usize,
) -> Result<Option<(usize, CharClass)>, NodeCoreError> {
    let mut i = start;
    if i >= chars.len() {
        return Ok(None);
    }
    let negated = if chars[i] == 0x21 || chars[i] == 0x5e {
        i += 1;
        true
    } else {
        false
    };

    let mut items = Vec::new();
    let mut first = true;
    while i < chars.len() {
        step_glob(steps)?;
        if chars[i] == 0x5d && !first {
            let class = build_char_class(items, negated, steps)?;
            return Ok(Some((i + 1, class)));
        }
        first = false;
        let ch = if allow_escape && chars[i] == 0x5c && i + 1 < chars.len() {
            let escaped = chars[i + 1];
            i += 2;
            escaped
        } else {
            let c = chars[i];
            i += 1;
            c
        };

        if i + 1 < chars.len() && chars[i] == 0x2d && chars[i + 1] != 0x5d {
            let end_ch = if allow_escape && chars[i + 1] == 0x5c && i + 2 < chars.len() {
                let escaped = chars[i + 2];
                i += 3;
                escaped
            } else {
                let c = chars[i + 1];
                i += 2;
                c
            };
            items.push(ClassItem::Range(ch, end_ch));
        } else {
            items.push(ClassItem::Single(ch));
        }
    }

    Ok(None)
}

fn build_char_class(
    items: Vec<ClassItem>,
    negated: bool,
    steps: &mut usize,
) -> Result<CharClass, NodeCoreError> {
    let only_dot = items.len() == 1 && matches!(items[0], ClassItem::Single(0x2e));
    let mut ascii = [0u64; 4];
    let mut non_ascii: Vec<ClassItem> = Vec::new();
    for item in items {
        match item {
            ClassItem::Single(c) if c < 128 => {
                let value = c as usize;
                ascii[value / 64] |= 1u64 << (value % 64);
            }
            ClassItem::Single(c) => non_ascii.push(ClassItem::Single(c)),
            ClassItem::Range(lo, hi) if lo <= hi => {
                if lo < 128 {
                    let end = hi.min(127);
                    let mut value = lo;
                    while value <= end {
                        step_glob(steps)?;
                        ascii[(value as usize) / 64] |= 1u64 << ((value as usize) % 64);
                        value += 1;
                    }
                }
                if hi >= 128 {
                    non_ascii.push(ClassItem::Range(lo.max(128), hi));
                }
            }
            ClassItem::Range(..) => {}
        }
    }
    Ok(CharClass {
        negated,
        ascii,
        non_ascii,
        only_dot,
    })
}

fn char_in_class(class: &CharClass, ch: u32, steps: &mut usize) -> Result<bool, NodeCoreError> {
    let matched = if ch < 128 {
        class.contains_ascii(ch)
    } else {
        let mut found = false;
        for item in &class.non_ascii {
            step_glob(steps)?;
            let hit = match *item {
                ClassItem::Single(c) => ch == c,
                ClassItem::Range(lo, hi) => lo <= hi && (lo..=hi).contains(&ch),
            };
            if hit {
                found = true;
                break;
            }
        }
        found
    };
    Ok(matched ^ class.negated)
}

fn first_token_dot_allowed(token: &SegToken) -> bool {
    match token {
        SegToken::Literal(0x2e) => true,
        SegToken::CharClass(class) => !class.negated && class.only_dot,
        SegToken::ExtGlob { op: ExtOp::Not, .. } => false,
        SegToken::ExtGlob { alternatives, .. } => alternatives
            .iter()
            .any(|alt| alt.first().is_some_and(first_token_dot_allowed)),
        _ => false,
    }
}

fn segment_dot_allowed(tokens: &[SegToken]) -> bool {
    tokens.first().is_some_and(first_token_dot_allowed)
}

type GlobMemo = std::collections::HashMap<(usize, usize, usize), Vec<usize>>;

fn ends_after_tokens(
    tokens: &[SegToken],
    chars: &[u32],
    ci: usize,
    steps: &mut usize,
    memo: &mut GlobMemo,
    depth: usize,
) -> Result<Vec<usize>, NodeCoreError> {
    step_glob(steps)?;
    let key = (tokens.as_ptr() as usize, tokens.len(), ci);
    if let Some(cached) = memo.get(&key) {
        return Ok(cached.clone());
    }
    let result = ends_after_tokens_uncached(tokens, chars, ci, steps, memo, depth)?;
    memo.insert(key, result.clone());
    Ok(result)
}

fn ends_after_tokens_uncached(
    tokens: &[SegToken],
    chars: &[u32],
    ci: usize,
    steps: &mut usize,
    memo: &mut GlobMemo,
    depth: usize,
) -> Result<Vec<usize>, NodeCoreError> {
    if tokens.is_empty() {
        return Ok(vec![ci]);
    }
    let (first, rest) = tokens.split_first().expect("non-empty tokens");
    let mut out: Vec<usize> = Vec::new();
    // O(1) dedup sidecar for `out`/`positions` (was linear `Vec::contains`,
    // which made wide extglob matches quadratic).
    let mut out_seen: std::collections::HashSet<usize> = std::collections::HashSet::new();
    match first {
        SegToken::Literal(c) => {
            if ci < chars.len() && chars[ci] == *c {
                out = ends_after_tokens(rest, chars, ci + 1, steps, memo, depth)?;
            }
        }
        SegToken::AnyChar => {
            if ci < chars.len() {
                out = ends_after_tokens(rest, chars, ci + 1, steps, memo, depth)?;
            }
        }
        SegToken::CharClass(class) => {
            if ci < chars.len() && char_in_class(class, chars[ci], steps)? {
                out = ends_after_tokens(rest, chars, ci + 1, steps, memo, depth)?;
            }
        }
        SegToken::Star => {
            let mut k = ci;
            loop {
                step_glob(steps)?;
                for end in ends_after_tokens(rest, chars, k, steps, memo, depth)? {
                    if out_seen.insert(end) {
                        out.push(end);
                    }
                }
                if k >= chars.len() {
                    break;
                }
                k += 1;
            }
        }
        SegToken::ExtGlob { op, alternatives } => {
            if depth > 32 {
                return Err(NodeCoreError::InputTooLarge {
                    limit: MAX_GLOB_STEPS,
                    actual: Some(*steps),
                });
            }
            let mut positions: Vec<usize> = Vec::new();
            let mut positions_seen: std::collections::HashSet<usize> =
                std::collections::HashSet::new();
            match op {
                ExtOp::At => {
                    for alt in alternatives {
                        for end in ends_after_tokens(alt, chars, ci, steps, memo, depth + 1)? {
                            if positions_seen.insert(end) {
                                positions.push(end);
                            }
                        }
                    }
                }
                ExtOp::Optional => {
                    positions.push(ci);
                    positions_seen.insert(ci);
                    for alt in alternatives {
                        for end in ends_after_tokens(alt, chars, ci, steps, memo, depth + 1)? {
                            if positions_seen.insert(end) {
                                positions.push(end);
                            }
                        }
                    }
                }
                ExtOp::OneOrMore | ExtOp::ZeroOrMore => {
                    if matches!(op, ExtOp::ZeroOrMore) {
                        positions.push(ci);
                        positions_seen.insert(ci);
                    }
                    let mut seen: std::collections::HashSet<usize> =
                        std::collections::HashSet::from([ci]);
                    let mut queue: Vec<usize> = vec![ci];
                    while let Some(pos) = queue.pop() {
                        step_glob(steps)?;
                        for alt in alternatives {
                            for end in ends_after_tokens(alt, chars, pos, steps, memo, depth + 1)? {
                                if positions_seen.insert(end) {
                                    positions.push(end);
                                }
                                if end != pos && seen.insert(end) {
                                    queue.push(end);
                                }
                            }
                        }
                    }
                }
                ExtOp::Not => {
                    let mut alt_ends: std::collections::HashSet<usize> =
                        std::collections::HashSet::new();
                    for alt in alternatives {
                        for end in ends_after_tokens(alt, chars, ci, steps, memo, depth + 1)? {
                            alt_ends.insert(end);
                        }
                    }
                    // Metered: a multi-megabyte input must hit the step
                    // limit fast instead of materializing every position.
                    for k in ci..=chars.len() {
                        step_glob(steps)?;
                        if !alt_ends.contains(&k) && positions_seen.insert(k) {
                            positions.push(k);
                        }
                    }
                }
            }
            for pos in positions {
                step_glob(steps)?;
                for end in ends_after_tokens(rest, chars, pos, steps, memo, depth)? {
                    if out_seen.insert(end) {
                        out.push(end);
                    }
                }
            }
        }
    }
    Ok(out)
}

fn match_segment_tokens(
    tokens: &[SegToken],
    chars: &[u32],
    steps: &mut usize,
) -> Result<bool, NodeCoreError> {
    step_glob(steps)?;
    if chars.first() == Some(&0x2e) && !segment_dot_allowed(tokens) {
        return Ok(false);
    }
    if chars == [0x2eu32] || chars == [0x2eu32, 0x2eu32] {
        let exact = tokens.len() == chars.len()
            && tokens
                .iter()
                .zip(chars.iter())
                .all(|(token, ch)| matches!(token, SegToken::Literal(lit) if lit == ch));
        if !exact {
            return Ok(false);
        }
    }
    if tokens
        .iter()
        .any(|token| matches!(token, SegToken::ExtGlob { .. }))
    {
        let mut memo = GlobMemo::new();
        let ends = ends_after_tokens(tokens, chars, 0, steps, &mut memo, 0)?;
        return Ok(ends.contains(&chars.len()));
    }

    let mut pi = 0usize;
    let mut ti = 0usize;
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;

    while ti < chars.len() {
        step_glob(steps)?;
        if pi < tokens.len() {
            let class_matches = if let SegToken::CharClass(class) = &tokens[pi] {
                char_in_class(class, chars[ti], steps)?
            } else {
                false
            };
            match &tokens[pi] {
                SegToken::Star => {
                    star_pi = Some(pi);
                    star_ti = ti;
                    pi += 1;
                    continue;
                }
                SegToken::AnyChar => {
                    pi += 1;
                    ti += 1;
                    continue;
                }
                SegToken::Literal(c) if *c == chars[ti] => {
                    pi += 1;
                    ti += 1;
                    continue;
                }
                SegToken::CharClass(_) if class_matches => {
                    pi += 1;
                    ti += 1;
                    continue;
                }
                _ => {}
            }
        }
        if let Some(sp) = star_pi {
            star_ti += 1;
            ti = star_ti;
            pi = sp + 1;
        } else {
            return Ok(false);
        }
    }

    while pi < tokens.len() && matches!(tokens[pi], SegToken::Star) {
        step_glob(steps)?;
        pi += 1;
    }

    Ok(pi == tokens.len())
}

fn match_glob_segments(
    pat_segs: &[PatSeg],
    path_chars: &[Vec<u32>],
    steps: &mut usize,
) -> Result<bool, NodeCoreError> {
    let mut pi = 0usize;
    let mut ti = 0usize;
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;

    loop {
        step_glob(steps)?;
        if pi < pat_segs.len() && matches!(pat_segs[pi], PatSeg::GlobStar) {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
            continue;
        }

        if pi == pat_segs.len() && ti == path_chars.len() {
            return Ok(true);
        }

        if pi < pat_segs.len()
            && ti < path_chars.len()
            && let PatSeg::Tokens(tokens) = &pat_segs[pi]
            && match_segment_tokens(tokens, &path_chars[ti], steps)?
        {
            pi += 1;
            ti += 1;
            continue;
        }

        if let Some(sp) = star_pi
            && star_ti < path_chars.len()
        {
            // `**` never consumes a dot-leading segment (dot rule).
            if path_chars[star_ti].first() == Some(&0x2e) {
                return Ok(false);
            }
            star_ti += 1;
            ti = star_ti;
            pi = sp + 1;
            continue;
        }

        return Ok(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::NodeCoreErrorCode;

    #[test]
    fn posix_edge_cases_match_node() {
        assert_eq!(join(Style::Posix, &["/a", "b", "../c"]).unwrap(), "/a/c");
        assert_eq!(join(Style::Posix, &["", ""]).unwrap(), ".");
        assert_eq!(normalize(Style::Posix, "/a/b/..///c/").unwrap(), "/a/c/");
        assert_eq!(normalize(Style::Posix, "../a/../b").unwrap(), "../b");
        assert_eq!(dirname(Style::Posix, "/a/b/").unwrap(), "/a");
        assert_eq!(dirname(Style::Posix, "//a").unwrap(), "//");
        assert_eq!(dirname(Style::Posix, "/").unwrap(), "/");
        assert_eq!(dirname(Style::Posix, "a").unwrap(), ".");
        assert_eq!(
            basename(Style::Posix, "/a/b.txt", Some(".txt")).unwrap(),
            "b"
        );
        assert_eq!(
            basename(Style::Posix, "/a/b.txt", Some("b.txt")).unwrap(),
            "b.txt"
        );
        assert_eq!(extname(Style::Posix, ".index.html").unwrap(), ".html");
        assert_eq!(extname(Style::Posix, "index.").unwrap(), ".");
        assert_eq!(extname(Style::Posix, "..").unwrap(), "");
        assert_eq!(extname(Style::Posix, "/..").unwrap(), "");
        assert_eq!(
            parse(Style::Posix, "/..").unwrap(),
            ParsedPath {
                root: "/".to_owned(),
                dir: "/".to_owned(),
                base: "..".to_owned(),
                ext: ".".to_owned(),
                name: ".".to_owned(),
            }
        );
        assert_eq!(
            parse(Style::Posix, "/../").unwrap(),
            ParsedPath {
                root: "/".to_owned(),
                dir: "/".to_owned(),
                base: "..".to_owned(),
                ext: ".".to_owned(),
                name: ".".to_owned(),
            }
        );
        assert_eq!(relative(Style::Posix, "/a/b", "/a/b").unwrap(), "");
    }

    #[test]
    fn win32_edge_cases_match_node() {
        assert_eq!(
            join(Style::Win32, &["C:\\a", "b", "..\\c"]).unwrap(),
            "C:\\a\\c"
        );
        assert_eq!(
            normalize(Style::Win32, "\\\\server\\share\\a\\..\\b").unwrap(),
            "\\\\server\\share\\b"
        );
        assert_eq!(
            basename(Style::Win32, "\\\\server\\share.dir", None).unwrap(),
            "share.dir"
        );
        assert_eq!(
            basename(Style::Win32, "\\\\server\\share", None).unwrap(),
            "share"
        );
        assert_eq!(
            extname(Style::Win32, "\\\\server\\share.dir").unwrap(),
            ".dir"
        );
        assert_eq!(
            dirname(Style::Win32, "\\\\server\\share\\").unwrap(),
            "\\\\server\\share\\"
        );
        assert_eq!(
            relative(Style::Win32, "C:\\a\\b", "D:\\a\\b").unwrap(),
            "D:\\a\\b"
        );
        assert_eq!(
            relative(Style::Win32, "foo\\bar", "foo\\baz").unwrap(),
            "..\\baz"
        );
        assert!(is_absolute(Style::Win32, "C:/foo").unwrap());
        assert!(!is_absolute(Style::Win32, "C:foo").unwrap());
    }

    #[test]
    fn win32_relative_colon_paths_never_become_rooted() {
        assert_eq!(
            normalize(Style::Win32, "test/../C:/Windows").unwrap(),
            ".\\C:\\Windows"
        );
        assert_eq!(
            normalize(Style::Win32, "a\\..\\C:\\Windows\\System32").unwrap(),
            ".\\C:\\Windows\\System32"
        );
        assert_eq!(
            join(Style::Win32, &["./upload", "/../C:/Windows"]).unwrap(),
            ".\\C:\\Windows"
        );
        assert_eq!(
            normalize(Style::Win32, "C:\\Windows").unwrap(),
            "C:\\Windows"
        );
        assert_eq!(normalize(Style::Win32, "a\\b").unwrap(), "a\\b");
    }

    #[test]
    fn win32_join_bare_drive_matches_node() {
        assert_eq!(join(Style::Win32, &["C:", "foo"]).unwrap(), "C:\\foo");
        assert_eq!(join(Style::Win32, &["C:", "\\foo"]).unwrap(), "C:\\foo");
        assert_eq!(
            join(Style::Win32, &["C:", "/foo/bar"]).unwrap(),
            "C:\\foo\\bar"
        );
        assert_eq!(join(Style::Win32, &["C:", ".."]).unwrap(), "C:\\");
        assert_eq!(join(Style::Win32, &["C:", ".", "foo"]).unwrap(), "C:\\foo");
        assert_eq!(join(Style::Win32, &["C:", ""]).unwrap(), "C:.");
        assert_eq!(normalize(Style::Win32, "C:foo").unwrap(), "C:foo");
    }

    #[test]
    fn enforces_size_bounds_and_accepts_nul_bytes() {
        // NUL is a filesystem-layer concern; lexical ops preserve it.
        assert_eq!(normalize(Style::Posix, "a\0b").unwrap(), "a\0b");
        assert_eq!(
            normalize(Style::Posix, &"a".repeat(70_000)).unwrap().len(),
            70_000
        );
        let huge = "a".repeat(MAX_SINGLE_PATH_BYTES + 1);
        assert_eq!(
            normalize(Style::Posix, &huge).unwrap_err().code(),
            NodeCoreErrorCode::InputTooLarge
        );
        let chunk = "a".repeat(MAX_SINGLE_PATH_BYTES);
        assert_eq!(
            join(Style::Posix, &[&chunk, &chunk, &chunk, &chunk, "x"])
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::InputTooLarge
        );
    }

    #[test]
    fn to_namespaced_path_handles_posix_and_win32() {
        assert_eq!(
            to_namespaced_path(Style::Posix, "/usr/local/bin").unwrap(),
            "/usr/local/bin"
        );
        assert_eq!(to_namespaced_path(Style::Win32, "").unwrap(), "");
        // Relative/drive-relative inputs resolve against the native cwd
        // (NPATH-09), so only the tail is asserted here.
        let resolved_relative = to_namespaced_path(Style::Win32, "foo\\bar").unwrap();
        assert!(
            resolved_relative.ends_with("\\foo\\bar"),
            "{resolved_relative}"
        );
        let resolved_drive_relative = to_namespaced_path(Style::Win32, "C:foo").unwrap();
        assert!(
            resolved_drive_relative.starts_with("\\\\?\\C:")
                && resolved_drive_relative.ends_with("\\foo"),
            "{resolved_drive_relative}"
        );
        // Rooted inputs resolve against the drive of the supplied cwd:
        // a POSIX cwd leaves them device-less, a Windows drive cwd
        // anchors them on that drive.
        let resolved_rooted = to_namespaced_path_with_cwd_and_env(
            Style::Win32,
            "\\foo\\bar",
            Some("/vael-posix-cwd"),
            &mut |_| None,
        )
        .unwrap();
        assert_eq!(resolved_rooted, "\\foo\\bar");
        let resolved_rooted_win = to_namespaced_path_with_cwd_and_env(
            Style::Win32,
            "\\foo\\bar",
            Some("D:\\vael-win-cwd"),
            &mut |_| None,
        )
        .unwrap();
        assert_eq!(resolved_rooted_win, "\\\\?\\D:\\foo\\bar");
        assert_eq!(
            to_namespaced_path(Style::Win32, "C:\\a\\b\\").unwrap(),
            "\\\\?\\C:\\a\\b"
        );
        assert_eq!(
            to_namespaced_path(Style::Win32, "\\\\?\\C:\\a\\..\\..\\b").unwrap(),
            "\\\\?\\b"
        );
        assert_eq!(
            to_namespaced_path(Style::Win32, "C:\\foo\\bar").unwrap(),
            "\\\\?\\C:\\foo\\bar"
        );
        assert_eq!(
            to_namespaced_path(Style::Win32, "C:/foo/bar").unwrap(),
            "\\\\?\\C:\\foo\\bar"
        );
        assert_eq!(
            to_namespaced_path(Style::Win32, "\\\\server\\share\\file.txt").unwrap(),
            "\\\\?\\UNC\\server\\share\\file.txt"
        );
        assert_eq!(
            to_namespaced_path(Style::Win32, "//server/share/file.txt").unwrap(),
            "\\\\?\\UNC\\server\\share\\file.txt"
        );
        assert_eq!(
            to_namespaced_path(Style::Win32, "\\\\?\\C:\\already").unwrap(),
            "\\\\?\\C:\\already"
        );
        assert_eq!(
            to_namespaced_path(Style::Win32, "\\\\.\\pipe\\name").unwrap(),
            "\\\\.\\pipe\\name"
        );
    }

    #[test]
    fn matches_glob_supports_wildcards_globstar_classes_braces_and_linear_time() {
        assert!(matches_glob(Style::Posix, "/src/a/b.ts", "/src/**/*.ts").unwrap());
        assert!(matches_glob(Style::Posix, "/src/b.ts", "/src/**/*.ts").unwrap());
        assert!(!matches_glob(Style::Posix, "/src/b.js", "/src/**/*.ts").unwrap());

        assert!(matches_glob(Style::Posix, "file1.js", "file?.{js,ts}").unwrap());
        assert!(matches_glob(Style::Posix, "fileA.ts", "file[A-Z].{js,ts}").unwrap());
        assert!(!matches_glob(Style::Posix, "file1.ts", "file[!0-9].{js,ts}").unwrap());
        assert!(matches_glob(Style::Posix, "filex.ts", "file[!0-9].{js,ts}").unwrap());

        assert!(matches_glob(Style::Win32, "C:\\src\\app\\index.ts", "C:/src/**/*.ts").unwrap());
        assert!(matches_glob(Style::Win32, "a\\b\\c.txt", "a/*/c.txt").unwrap());
        assert!(!matches_glob(Style::Win32, "a\\b\\d\\c.txt", "a/*/c.txt").unwrap());

        // Adversarial ReDoS pattern must finish immediately without exponential backtracking.
        let evil_pat = "*a".repeat(40) + "*b";
        let evil_input = "a".repeat(200) + "c";
        assert!(!matches_glob(Style::Posix, &evil_input, &evil_pat).unwrap());

        // 512 brace expansions are within budget and simply do not match
        // a one-character path (NPATH-07).
        let many_braces = "{a,b}".repeat(9);
        assert!(matches_glob(Style::Posix, "aaaaaaaaa", &many_braces).unwrap());
        assert!(!matches_glob(Style::Posix, "a", &many_braces).unwrap());

        // Regression: 64 KiB repeated `{,}` must reject iteratively without stack overflow.
        let max_empty_braces = "{,}".repeat(21_845);
        assert_eq!(
            matches_glob(Style::Posix, "a", &max_empty_braces)
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::InputTooLarge
        );

        // Regression: 64 KiB unclosed `{` must finish in linear O(N) time without rescanning.
        let unclosed_braces = "{".repeat(64 * 1024);
        assert!(!matches_glob(Style::Posix, "a", &unclosed_braces).unwrap());

        // Regression: empty-segment bracket backtracking stays bounded/metered.
        let bracket_globstar = "**/[a-z]/".repeat(16) + "x";
        assert!(!matches_glob(Style::Posix, &"/".repeat(64), &bracket_globstar).unwrap());
    }

    #[test]
    fn audit_batch_4a2_regressions() {
        // NPATH-02: Windows reserved device names.
        assert_eq!(normalize(Style::Win32, "CON").unwrap(), "CON");
        assert_eq!(normalize(Style::Win32, "CON:").unwrap(), ".\\CON:.");
        assert_eq!(normalize(Style::Win32, "a\\con:").unwrap(), ".\\a\\con:");
        assert_eq!(
            join(Style::Win32, &["a", "CON:", "..", "b"]).unwrap(),
            "a\\CON:\\..\\b"
        );
        assert_eq!(normalize(Style::Win32, "COM1:").unwrap(), ".\\COM1:.");

        // NPATH-08: device namespaces are not UNC shares.
        assert_eq!(normalize(Style::Win32, "\\\\?\\CON").unwrap(), "\\\\?\\CON");
        assert_eq!(normalize(Style::Win32, "\\\\.\\CON").unwrap(), "\\\\.\\CON");
        assert_eq!(
            normalize(Style::Win32, "\\\\?\\C:\\..\\..\\Windows").unwrap(),
            "\\\\?\\Windows"
        );
        assert_eq!(
            join(Style::Win32, &["\\\\?\\COM1:"]).unwrap(),
            "\\\\?\\COM1:"
        );

        // NPATH-06: dirname/parse preserve repeated separators.
        assert_eq!(dirname(Style::Posix, "/foo//bar").unwrap(), "/foo/");
        assert_eq!(
            dirname(Style::Win32, "C:\\foo\\\\bar").unwrap(),
            "C:\\foo\\"
        );
        assert_eq!(parse(Style::Posix, "/foo//bar").unwrap().dir, "/foo/");
        assert_eq!(
            parse(Style::Win32, "D:\\foo\\\\\\bar.baz").unwrap().dir,
            "D:\\foo\\\\"
        );

        // NPATH-12: basename suffix handling.
        assert_eq!(basename(Style::Posix, ".js", Some(".js")).unwrap(), "");
        assert_eq!(basename(Style::Posix, "a", Some("a")).unwrap(), "");
        assert_eq!(basename(Style::Posix, "/a/b", Some("/a/b")).unwrap(), "");
        assert_eq!(basename(Style::Posix, "/", Some(".")).unwrap(), "/");
        assert_eq!(basename(Style::Posix, "///", Some("x")).unwrap(), "///");

        // NPATH-04/05: cross-platform resolve with a POSIX host cwd and a
        // foreign-drive cwd. Drive-relative segments consult the `=C:` env
        // entry, which Windows shells always set (PowerShell maintains a
        // per-drive cwd), so resolve through a clean injected lookup to
        // keep the expectations identical on Linux and Windows.
        assert_eq!(
            resolve_with_env_lookup(Style::Win32, "/home/dev/work", &["a"], &mut |_| None).unwrap(),
            "\\home\\dev\\work\\a"
        );
        assert_eq!(
            resolve_with_env_lookup(Style::Win32, "/home/dev/work", &["/a"], &mut |_| None)
                .unwrap(),
            "\\a"
        );
        assert_eq!(
            resolve_with_env_lookup(Style::Win32, "/home/dev/work", &["C:foo"], &mut |_| None)
                .unwrap(),
            "C:\\home\\dev\\work\\foo"
        );
        assert_eq!(
            resolve_with_env_lookup(Style::Win32, "D:\\work", &["C:foo"], &mut |_| None).unwrap(),
            "C:\\foo"
        );
        assert_eq!(
            resolve_with_env_lookup(Style::Win32, "/home/dev/work", &[], &mut |_| None).unwrap(),
            "\\home\\dev\\work"
        );

        // NPATH-04/13: relative across dialects, UNC shares, Unicode casing.
        assert_eq!(relative(Style::Win32, "/a", "/a").unwrap(), "");
        assert_eq!(relative(Style::Win32, "\\a", "\\a").unwrap(), "");
        assert_eq!(relative(Style::Win32, "C:", "C:").unwrap(), "");
        assert_eq!(relative(Style::Win32, "D:\\a", "C:\\b").unwrap(), "C:\\b");
        assert_eq!(
            relative(Style::Win32, "\\\\foo\\baz-quux", "\\\\foo\\baz").unwrap(),
            "..\\baz"
        );
        assert_eq!(
            relative(Style::Win32, "\\\\foo\\baz", "\\\\foo\\baz-quux").unwrap(),
            "..\\baz-quux"
        );
        assert_eq!(
            relative(Style::Win32, "c:\\\u{212A}\\a", "c:\\k\\b").unwrap(),
            "..\\b"
        );
        assert_eq!(
            relative(
                Style::Win32,
                "c:\\\u{130}\\a\\i\u{307}",
                "c:\\\u{130}\\b\\\u{130}\\test.txt"
            )
            .unwrap(),
            "..\\..\\b\\\u{130}\\test.txt"
        );

        // NPATH-07: glob dotfiles, extglobs, empty segments, trailing slash.
        let glob = |path: &str, pattern: &str| matches_glob(Style::Posix, path, pattern).unwrap();
        assert!(!glob(".env", "*"));
        assert!(!glob(".a/b", "**/b"));
        assert!(glob("foo.js", "!(*.ts)"));
        assert!(glob("foo.js", "?(foo).js"));
        assert!(glob("foo.js", "+(foo|bar).js"));
        assert!(glob("foobar.js", "foo@(bar).js"));
        assert!(glob("a/b", "a//b"));
        assert!(glob("a/b/", "a/b"));
        assert!(!glob("a/b", "a/b/"));
        assert!(!glob("", "*"));
        assert!(glob("", ""));
        assert!(glob("f", "{a,{b,{c,{d,{e,f}}}}}"));
        assert!(glob(".env", ".*"));
        assert!(glob(".env", "[.]env"));

        // NPATH-20: a huge ASCII character class stays O(1) per character.
        let big_pattern = format!("*[{}z]", "b".repeat(4000));
        assert!(!glob(&"a".repeat(4000), &big_pattern));
    }

    #[test]
    fn round3_sentinel_glob_units_and_win32_relative() {
        // Encoded forms crossing the JS boundary: a lone surrogate is
        // `\u{E000}0XXXX`; a literal U+E000 doubles. Glob matching must
        // compare the logical units (0xD800 / 0xE000), never the encoded
        // characters (`0`, `D`, `8`, …) or the doubled sentinel itself.
        let lone_d800 = "\u{E000}0D800";
        let lone_dfff = "\u{E000}0DFFF";
        let literal_e000 = "\u{E000}\u{E000}";
        let glob = |path: &str, pattern: &str| matches_glob(Style::Posix, path, pattern).unwrap();
        assert!(glob(lone_d800, "?"));
        assert!(!glob(lone_d800, "*[0-9]*"));
        assert!(!glob(lone_d800, "*D800"));
        assert!(!glob(lone_d800, "[\u{E000}\u{E000}]*"));
        assert!(!glob("0", "[\u{E000}0D800]"));
        assert!(!glob("A", &format!("[{lone_d800}-{lone_dfff}]")));
        assert!(glob(literal_e000, "?"));
        assert!(!glob(literal_e000, "??"));
        // Positive controls: the logical units do match themselves.
        assert!(glob(lone_d800, &format!("[{lone_d800}]")));
        assert!(glob(lone_d800, &format!("[{lone_d800}-{lone_dfff}]")));
        assert!(glob(literal_e000, &format!("[{literal_e000}]")));
        assert!(glob("\u{E000}", "?"));

        // The encoded `\u{E000}\u{E000}` segment is one logical unit, so
        // Node's `i === 2` device-root shortcut must not fire for it:
        // the result is `..` plus the encoded remainder (the JS facade
        // decodes it to `..\u{E000}x`).
        assert_eq!(
            relative_with_cwd(
                Style::Win32,
                "/\u{E000}\u{E000}",
                "/\u{E000}\u{E000}x",
                Some("/vael-posix-cwd"),
            )
            .unwrap(),
            "..\u{E000}\u{E000}x"
        );
        assert_eq!(
            relative_with_cwd(
                Style::Win32,
                "/\u{E000}\u{E000}",
                "/\u{E000}\u{E000}x",
                Some("D:\\vael-win-cwd"),
            )
            .unwrap(),
            "..\\\u{E000}\u{E000}x"
        );
    }

    #[test]
    fn round2_relative_panics_and_glob_bounds() {
        // H-2: device-less rooted Win32 relative must never panic and
        // matches Node's clamped-slice results.
        assert_eq!(
            relative_with_cwd(Style::Win32, "/abc", "/ab", Some("/vael-posix-cwd")).unwrap(),
            ""
        );
        assert_eq!(
            relative_with_cwd(Style::Win32, "/ab", "/abc", Some("/vael-posix-cwd")).unwrap(),
            "c"
        );
        assert_eq!(
            relative_with_cwd(Style::Win32, "\\abc", "\\ab", Some("/vael-posix-cwd")).unwrap(),
            ""
        );
        assert_eq!(
            relative_with_cwd(Style::Win32, "\\ab", "\\abc", Some("/vael-posix-cwd")).unwrap(),
            "c"
        );
        assert_eq!(
            relative_with_cwd(Style::Win32, "/abc", "/ab", Some("D:\\vael-win-cwd")).unwrap(),
            "..\\ab"
        );
        assert_eq!(
            relative_with_cwd(Style::Win32, "/ab", "/abc", Some("D:\\vael-win-cwd")).unwrap(),
            "..\\abc"
        );
        assert_eq!(
            relative_with_cwd(Style::Win32, "\\abc", "\\ab", Some("D:\\vael-win-cwd")).unwrap(),
            "..\\ab"
        );
        assert_eq!(
            relative_with_cwd(Style::Win32, "\\ab", "\\abc", Some("D:\\vael-win-cwd")).unwrap(),
            "..\\abc"
        );
        assert_eq!(
            relative(Style::Win32, "C:\\abc", "C:\\ab").unwrap(),
            "..\\ab"
        );
        assert_eq!(
            relative(Style::Win32, "C:\\ab", "C:\\abc").unwrap(),
            "..\\abc"
        );

        // H-2: empty cwd with a multi-byte first character must not panic
        // on a UTF-8 boundary when stripping the root prefix.
        assert_eq!(
            relative_with_cwd(Style::Posix, "éx", "éy", Some("")).unwrap(),
            "../éy"
        );

        // H-3: cwd validation in relative_with_cwd.
        let huge_cwd = "a".repeat(MAX_SINGLE_PATH_BYTES + 1);
        assert_eq!(
            relative_with_cwd(Style::Posix, "a", "b", Some(&huge_cwd))
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::InputTooLarge
        );
        // Aggregate `(from, to, cwd)` validation runs even when
        // `from == to` would otherwise short-circuit.
        let chunk = "a".repeat(MAX_SINGLE_PATH_BYTES);
        assert_eq!(
            relative_with_cwd(Style::Posix, &chunk, &chunk, Some(&huge_cwd))
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::InputTooLarge
        );

        // H-1: unclosed `[` patterns terminate at the step budget fast.
        let brackets = "[".repeat(4_000_000);
        assert_eq!(
            matches_glob(Style::Posix, "a", &brackets)
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::InputTooLarge
        );
        // H-1: `!(+(a))` over a multi-megabyte input hits the step limit.
        let wide = "a".repeat(90_000) + &"b".repeat(3_910_000);
        assert_eq!(
            matches_glob(Style::Posix, &wide, "!(+(a))")
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::InputTooLarge
        );

        // M-2: cumulative brace-expansion byte budget (1 MiB).
        let amplified = format!("{{{}}}", "a,".repeat(2000)) + &"x".repeat(300);
        let amplified = amplified.repeat(200);
        assert_eq!(
            matches_glob(Style::Posix, "a", &amplified)
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::InputTooLarge
        );
    }

    #[test]
    fn round2_win32_env_overlay_and_device_namespaces() {
        // M-1: `=C:` per-drive cwd comes from the injected overlay lookup.
        let mut env = |key: &str| -> Option<String> {
            if key == "=C:" {
                Some("C:\\overlay".to_owned())
            } else {
                None
            }
        };
        assert_eq!(
            resolve_with_env_lookup(Style::Win32, "D:\\work", &["C:foo"], &mut env).unwrap(),
            "C:\\overlay\\foo"
        );
        assert_eq!(
            relative_with_cwd_and_env(
                Style::Win32,
                "C:foo",
                "C:\\overlay\\foo",
                Some("D:\\work"),
                &mut env,
            )
            .unwrap(),
            ""
        );

        // L-1: device namespace preservation and reserved-name handling.
        assert_eq!(
            normalize(Style::Win32, "\\\\.\\COM1:\\foo").unwrap(),
            "\\\\.\\COM1:\\foo"
        );
        assert_eq!(
            normalize(Style::Win32, "\\\\?\\COM1:foo").unwrap(),
            "\\\\?\\COM1:foo"
        );
        assert_eq!(
            normalize(Style::Win32, "\\\\?\\COM1:\\foo").unwrap(),
            "\\\\?\\COM1:\\foo"
        );
        assert_eq!(
            join(Style::Win32, &["a/CON:", "..", "b"]).unwrap(),
            "a\\CON:\\..\\b"
        );
        assert_eq!(
            normalize(Style::Win32, "a\\..\\CON:foo").unwrap(),
            ".\\CON:foo"
        );
    }
}
