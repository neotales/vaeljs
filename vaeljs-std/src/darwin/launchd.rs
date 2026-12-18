//! macOS `launchd` LaunchAgent / LaunchDaemon management and plist generation
//! (`vael:darwin/launchd`).
//!
//! Invokes `/bin/launchctl` strictly via argv-only `Command::new`, validates
//! labels and paths fail-closed, and renders `launchd` property lists using
//! [`crate::darwin::plist`].

use std::collections::BTreeMap;
use std::path::Path;

use super::DarwinError;
use super::plist::{MAX_PLIST_BYTES, PlistError, PlistValue, to_xml, validate_plist_string};

/// Maximum cumulative bytes across every string field rendered into a
/// launchd plist by [`render_plist`] (label, program arguments,
/// environment keys/values, paths, user/group), enforced before any
/// field is copied into the rendered document.
pub const MAX_LAUNCHD_PLIST_BYTES: usize = MAX_PLIST_BYTES;

/// Maximum accepted launchd label length in bytes.
pub const MAX_LABEL_BYTES: usize = 256;

/// Maximum `launchctl` stdout/stderr bytes read (`8 MiB`).
#[cfg(target_os = "macos")]
const MAX_COMMAND_OUTPUT_BYTES: usize = 8 * 1024 * 1024;

/// Default timeout for `launchctl` commands (`30` seconds).
#[cfg(target_os = "macos")]
const COMMAND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Target `launchd` service domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Domain {
    /// System-wide domain (`system`).
    System,
    /// User GUI login session domain (`gui/<uid>`).
    Gui(u32),
    /// Per-user background domain (`user/<uid>`).
    User(u32),
}

impl Domain {
    /// Formats the `launchctl` domain target string (e.g. `"system"`, `"gui/501"`).
    #[must_use]
    pub fn as_target(self) -> String {
        match self {
            Self::System => "system".to_owned(),
            Self::Gui(uid) => format!("gui/{uid}"),
            Self::User(uid) => format!("user/{uid}"),
        }
    }
}

/// Summary row parsed from `launchctl list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchdJob {
    /// Running process ID, or `None` if `launchctl` printed `"-"` (not running).
    pub pid: Option<u32>,
    /// Last exit status code reported by `launchd`.
    pub status: i32,
    /// Job reverse-DNS label.
    pub label: String,
}

/// Detailed service status parsed from `launchctl print <domain>/<label>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchdStatus {
    /// Service label or target.
    pub label: String,
    /// Current state (e.g. `"running"`, `"waiting"`, `"spawn scheduled"`).
    pub state: String,
    /// Active PID when running.
    pub pid: Option<u32>,
    /// Last exit code when reported.
    pub last_exit_code: Option<i32>,
    /// Executable program path when reported.
    pub program: Option<String>,
    /// Plist file path when reported.
    pub path: Option<String>,
    /// Parsed top-level `key = value` attributes.
    pub properties: BTreeMap<String, String>,
}

/// Specification for generating a `launchd` XML property list via
/// [`render_plist`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchdPlistSpec {
    /// Reverse-DNS job label (e.g. `"com.example.worker"`).
    pub label: String,
    /// Non-empty executable + arguments vector (`ProgramArguments`).
    pub program_arguments: Vec<String>,
    /// Optional working directory (`WorkingDirectory`).
    pub working_directory: Option<String>,
    /// Optional environment variables (`EnvironmentVariables`).
    pub environment_variables: BTreeMap<String, String>,
    /// Whether `launchd` starts the job immediately upon load (`RunAtLoad`).
    pub run_at_load: Option<bool>,
    /// Whether `launchd` restarts the job if it exits (`KeepAlive`).
    pub keep_alive: Option<bool>,
    /// Optional stdout log file path (`StandardOutPath`).
    pub standard_out_path: Option<String>,
    /// Optional stderr log file path (`StandardErrorPath`).
    pub standard_error_path: Option<String>,
    /// Optional user account (`UserName`).
    pub user_name: Option<String>,
    /// Optional group name (`GroupName`).
    pub group_name: Option<String>,
}

/// Validates a `launchd` label (`[A-Za-z0-9._\-]+`, never starting with `'-'`
/// or `'.'`, no `".."`).
///
/// # Errors
///
/// Returns [`DarwinError::InvalidInput`] if validation fails.
pub fn validate_label(label: &str) -> Result<(), DarwinError> {
    if label.is_empty() {
        return Err(DarwinError::InvalidInput("launchd label must not be empty"));
    }
    if label.len() > MAX_LABEL_BYTES {
        return Err(DarwinError::InvalidInput(
            "launchd label exceeds max length",
        ));
    }
    if label.starts_with('-') || label.starts_with('.') {
        return Err(DarwinError::InvalidInput(
            "launchd label must not start with '-' or '.'",
        ));
    }
    if label.contains("..") {
        return Err(DarwinError::InvalidInput(
            "launchd label must not contain '..'",
        ));
    }
    if !label
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(DarwinError::InvalidInput(
            "launchd label contains disallowed characters",
        ));
    }
    Ok(())
}

/// Validates a plist path before passing it to `launchctl`.
///
/// # Errors
///
/// Returns [`DarwinError::InvalidInput`] if empty, leading `'-'`, or
/// containing NUL or ASCII control characters.
pub fn validate_plist_path(path: &Path) -> Result<&str, DarwinError> {
    let raw = path
        .to_str()
        .ok_or(DarwinError::InvalidInput("plist path must be valid UTF-8"))?;
    if raw.is_empty() {
        return Err(DarwinError::InvalidInput("plist path must not be empty"));
    }
    if raw.starts_with('-') {
        return Err(DarwinError::InvalidInput(
            "plist path must not start with '-'",
        ));
    }
    if raw.bytes().any(|b| b == 0 || b < 0x20 || b == 0x7f) {
        return Err(DarwinError::InvalidInput(
            "plist path contains NUL or control characters",
        ));
    }
    Ok(raw)
}

/// Parses `launchctl list` tabular output (`PID\tStatus\tLabel`).
#[must_use]
pub fn parse_launchctl_list(text: &str) -> Vec<LaunchdJob> {
    let mut jobs = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(pid_tok) = parts.next() else {
            continue;
        };
        let Some(status_tok) = parts.next() else {
            continue;
        };
        let Some(label_tok) = parts.next() else {
            continue;
        };
        // Skip header line `"PID Status Label"`.
        if pid_tok == "PID" && status_tok == "Status" {
            continue;
        }
        let pid = if pid_tok == "-" {
            None
        } else {
            pid_tok.parse::<u32>().ok()
        };
        let Ok(status) = status_tok.parse::<i32>() else {
            continue;
        };
        jobs.push(LaunchdJob {
            pid,
            status,
            label: label_tok.to_owned(),
        });
    }
    jobs
}

/// Parses the `services = { ... }` section of `launchctl print <domain>`
/// output into [`LaunchdJob`] records.
#[must_use]
pub fn parse_launchctl_domain_services(text: &str) -> Vec<LaunchdJob> {
    let mut jobs = Vec::new();
    let mut in_services = false;
    let mut brace_depth = 0usize;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !in_services {
            if let Some((lhs, rhs)) = trimmed.split_once('=')
                && lhs.trim() == "services"
                && rhs.trim() == "{"
            {
                in_services = true;
                brace_depth = 1;
            }
            continue;
        }

        if trimmed == "}" {
            brace_depth = brace_depth.saturating_sub(1);
            if brace_depth == 0 {
                in_services = false;
            }
            continue;
        }
        if is_launchctl_block_header(trimmed) {
            brace_depth += 1;
            continue;
        }
        if brace_depth != 1 {
            continue;
        }

        let mut parts = trimmed.split_whitespace();
        let Some(pid_tok) = parts.next() else {
            continue;
        };
        let Some(status_tok) = parts.next() else {
            continue;
        };
        let Some(label_tok) = parts.next() else {
            continue;
        };

        let pid = if pid_tok == "-" || pid_tok == "0" {
            None
        } else if let Ok(p) = pid_tok.parse::<u32>() {
            (p > 0).then_some(p)
        } else {
            continue;
        };

        let status = if status_tok == "-" {
            0
        } else if let Ok(code) = status_tok.parse::<i32>() {
            code
        } else {
            continue;
        };

        jobs.push(LaunchdJob {
            pid,
            status,
            label: label_tok.to_owned(),
        });
    }

    jobs
}

/// Returns `true` for a `key = {` line whose right-hand side is
/// exactly `{`: a genuine `launchctl print` block header opening a
/// nested dictionary. A `{` appearing inside a scalar/quoted value
/// (for example `path = /foo/{bar}`, `path = /foo/{`, or
/// `val = "{"`) never opens a block and must not corrupt depth
/// tracking.
fn is_launchctl_block_header(trimmed: &str) -> bool {
    match trimmed.split_once('=') {
        Some((lhs, rhs)) => !lhs.trim().is_empty() && rhs.trim() == "{",
        None => false,
    }
}

/// Returns `true` for a `key =` line with an empty right-hand side,
/// after which a standalone `{` line is the genuine opener of that
/// key's nested dictionary block.
fn is_launchctl_empty_rhs_key(trimmed: &str) -> bool {
    match trimmed.split_once('=') {
        Some((lhs, rhs)) => !lhs.trim().is_empty() && rhs.trim().is_empty(),
        None => false,
    }
}

/// Returns `true` when `phrase` occurs in `haystack` (already
/// ASCII-lowercased) at a diagnostic-syntax anchor: start of the
/// whole text or of a line, or immediately after `": "`, `"("`, or
/// `", "`. The byte after the match (if any) must not be an
/// identifier/path/quote character (`[A-Za-z0-9_/'"\\.\-]`). This
/// keeps tight phrases such as `"permission denied"` from matching
/// arbitrary unrelated substrings embedded inside larger words,
/// underscore-delimited identifiers (`my_permission denied_file`),
/// or quoted paths (`"/var/log/permission denied.log"`), none of
/// which are diagnostics.
#[allow(dead_code)] // used by `macos_impl` on macOS and by tests elsewhere
fn stderr_phrase_at_boundary(haystack: &str, phrase: &str) -> bool {
    // Quote-aware spans: a phrase occurring inside `"..."` or
    // `'...'` (e.g. a quoted path containing the words) is data,
    // never a diagnostic anchor. Single quotes open only at a
    // delimiter boundary so apostrophes in words do not toggle
    // the span state.
    let bytes = haystack.as_bytes();
    let mut in_quotes: Vec<bool> = vec![false; bytes.len().max(1)];
    {
        let mut quote: Option<u8> = None;
        let mut escaped = false;
        for (i, &b) in bytes.iter().enumerate() {
            if escaped {
                in_quotes[i] = quote.is_some();
                escaped = false;
                continue;
            }
            match quote {
                Some(q) => {
                    in_quotes[i] = true;
                    if q == b'"' && b == b'\\' {
                        escaped = true;
                    } else if b == q {
                        quote = None;
                    }
                }
                None => {
                    let opens_single = b == b'\''
                        && (i == 0
                            || matches!(bytes[i - 1], b'\n' | b' ' | b'\t' | b'(' | b':' | b','));
                    if b == b'"' || opens_single {
                        quote = Some(b);
                        in_quotes[i] = true;
                    }
                }
            }
        }
    }
    haystack.match_indices(phrase).any(|(idx, _)| {
        if in_quotes.get(idx).copied().unwrap_or(false) {
            return false;
        }
        let before_ok = idx == 0
            || haystack[..idx].ends_with('\n')
            || haystack[..idx].ends_with(": ")
            || haystack[..idx].ends_with('(')
            || haystack[..idx].ends_with(", ");
        let after_idx = idx + phrase.len();
        let after_ok = after_idx >= haystack.len() || {
            let b = bytes[after_idx];
            if b == b'.' {
                // Sentence-final period ("... permission denied.")
                // is a genuine diagnostic ending; a period glued
                // to more identifier/path text is not.
                after_idx + 1 >= haystack.len()
                    || matches!(bytes[after_idx + 1], b'\n' | b' ' | b'\t' | b'\r')
            } else {
                !b.is_ascii_alphanumeric()
                    && !matches!(b, b'_' | b'/' | b'\'' | b'"' | b'\\' | b'-')
            }
        };
        before_ok && after_ok
    })
}

/// Parses `launchctl print <domain>/<label>` output into [`LaunchdStatus`].
#[must_use]
pub fn parse_launchctl_print(label: &str, text: &str) -> LaunchdStatus {
    let mut props = BTreeMap::new();
    // Track brace depth so only top-level service properties (depth 1,
    // inside the outermost dictionary) are collected; nested keys such
    // as those inside `environment = { ... }` are ignored. Flat output
    // without any braces is collected at depth 0 for compatibility.
    //
    // A standalone `{` line opens a block ONLY when it is the first
    // content line (the untitled top dictionary) or immediately
    // follows a `key =` line with an empty right-hand side. A
    // standalone `{` anywhere else — as a bare argument inside a
    // scalar `arguments = { ... }` section, or as a stray scalar in
    // flat output — is data, not structure, and must not skew depth
    // (which would silently drop every following top-level key).
    // `key = {` headers always open; values merely containing `{`
    // (including quoted `"{"`) never do.
    let mut scan_seen_content = false;
    let mut scan_awaiting_block = false;
    let mut has_braces = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if is_launchctl_block_header(trimmed)
            || (trimmed == "{" && (!scan_seen_content || scan_awaiting_block))
        {
            has_braces = true;
            scan_seen_content = true;
            scan_awaiting_block = false;
        } else if trimmed == "}" {
            scan_seen_content = true;
            scan_awaiting_block = false;
        } else {
            scan_awaiting_block = is_launchctl_empty_rhs_key(trimmed);
            scan_seen_content = true;
        }
    }
    // Block stack of `(header indent, opener indent, is_scalar_list,
    // saw_scalar_at_or_below_opener)` frames. A closing `}` pops the
    // stack when its own indentation matches the header indent, or
    // the standalone opener indent ONLY when that is safe
    // (split-line `arguments =` blocks may close aligned to either
    // line): an opener-aligned `}` must NOT close the block when
    // `opener_indent > header_indent` and scalar items have been
    // seen at `<= opener_indent` — there a literal `}` at the opener
    // indent is a scalar argument, not the closer. So a bare `}`
    // argument line inside a scalar-list section is data, never
    // structure, and cannot corrupt the depth of the keys that
    // follow it. Inside a scalar-list block (`arguments`), lines
    // are scalar VALUES: a line such as `weird = {` or a bare `{`
    // there is a program argument, never a nested block header, so
    // it must not push a phantom frame that would swallow the
    // top-level `pid`/`state` fields after the section.
    let mut block_frames: Vec<(usize, usize, bool, bool)> = Vec::new();
    let mut seen_content = false;
    let mut awaiting_block = false;
    // Split-line `arguments =` + following standalone `{`: the
    // scalar-list flag must survive the newline before `{`.
    let mut awaiting_arguments = false;
    // Indentation of the HEADER line (`arguments =` / `key =`) whose
    // block the following standalone `{` opens. The frame tracks
    // THIS indent — not the `{` line's — so a header-aligned closing
    // `}` (`arguments =` at depth N, `{` possibly elsewhere, `}` at
    // depth N) cleanly closes the block and never swallows the
    // following `pid`/`state` fields.
    let mut awaiting_header_indent = 0usize;
    // Collected up front so the split-opener `}` rule below can do
    // a clean next-non-empty-line lookahead without rescanning.
    let lines: Vec<&str> = text.lines().collect();
    for (idx, line) in lines.iter().copied().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        if is_launchctl_block_header(trimmed) {
            let in_scalar_list = block_frames.last().is_some_and(|frame| frame.2);
            if in_scalar_list {
                // Scalar data line inside a scalar-list block.
                if let Some(frame) = block_frames.last_mut()
                    && indent <= frame.1
                {
                    frame.3 = true;
                }
            } else {
                let key = trimmed.split_once('=').map_or("", |(lhs, _)| lhs.trim());
                block_frames.push((indent, indent, key == "arguments", false));
            }
            seen_content = true;
            awaiting_block = false;
            awaiting_arguments = false;
            continue;
        }
        if trimmed == "{" {
            let in_scalar_list = block_frames.last().is_some_and(|frame| frame.2);
            if in_scalar_list
                && let Some(frame) = block_frames.last_mut()
                && indent <= frame.1
            {
                frame.3 = true;
            }
            if !in_scalar_list && (!seen_content || awaiting_block) {
                // Split-line blocks record BOTH the HEADER line's
                // indent (see `awaiting_header_indent`) and this
                // standalone `{` line's indent: the closing `}` may
                // align to either one (see the `}` pop rule below).
                let header_indent = if awaiting_block {
                    awaiting_header_indent
                } else {
                    indent
                };
                block_frames.push((header_indent, indent, awaiting_arguments, false));
            }
            // Otherwise: scalar data line (see above) — depth is
            // deliberately left unchanged so following keys are
            // collected at the correct depth.
            seen_content = true;
            awaiting_block = false;
            awaiting_arguments = false;
            continue;
        }
        if trimmed == "}" {
            // Close on the header indent always. An opener-aligned
            // `}` in a SPLIT-opener scalar block
            // (`opener_indent > header_indent`, `is_scalar`) is
            // ambiguous: it may be the real closer OR a literal `}`
            // scalar item (even the FIRST item). Disambiguate with
            // a STRICT next-non-empty-line lookahead: it closes iff
            // the next non-empty line is EOF OR has
            // `indent <= header_indent` — an assignment-shaped
            // scalar argument indented strictly between
            // `header_indent` and `opener_indent` is still scalar
            // data and must NOT close the block early. All other
            // frames keep the previous rule (opener-aligned close
            // allowed when `opener <= header` or no scalar seen at
            // or below opener).
            let is_split_scalar_opener = block_frames
                .last()
                .is_some_and(|frame| frame.2 && frame.1 > frame.0 && indent == frame.1);
            let split_scalar_opener_closes = is_split_scalar_opener
                && block_frames.last().is_some_and(|frame| {
                    let header_indent = frame.0;
                    lines[idx + 1..]
                        .iter()
                        .find_map(|next| {
                            let next_trimmed = next.trim();
                            if next_trimmed.is_empty() {
                                None
                            } else {
                                Some((next.len() - next.trim_start().len(), next_trimmed))
                            }
                        })
                        .is_none_or(|(next_indent, _next_trimmed)| next_indent <= header_indent)
                });
            let should_pop = split_scalar_opener_closes
                || (!is_split_scalar_opener
                    && block_frames.last().is_some_and(|frame| {
                        indent == frame.0 || (indent == frame.1 && (frame.1 <= frame.0 || !frame.3))
                    }));
            if should_pop {
                block_frames.pop();
            } else if let Some(frame) = block_frames.last_mut()
                && frame.2
                && indent <= frame.1
            {
                // Literal `}` scalar data (split-opener lookahead
                // said another scalar follows): record it like any
                // other scalar item so depth stays unchanged.
                frame.3 = true;
            }
            seen_content = true;
            awaiting_block = false;
            awaiting_arguments = false;
            continue;
        }
        awaiting_block = is_launchctl_empty_rhs_key(trimmed);
        if awaiting_block {
            awaiting_header_indent = indent;
        }
        awaiting_arguments = awaiting_block
            && trimmed
                .split_once('=')
                .is_some_and(|(lhs, _)| lhs.trim() == "arguments");
        seen_content = true;
        // Record scalar items inside a scalar-list block (for the
        // split-opener `}` collision rule above).
        if let Some(frame) = block_frames.last_mut()
            && frame.2
            && indent <= frame.1
        {
            frame.3 = true;
        }
        if has_braces && block_frames.len() != 1 {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if !key.is_empty() {
                props
                    .entry(key.to_owned())
                    .or_insert_with(|| val.to_owned());
            }
        }
    }

    let state = props
        .get("state")
        .cloned()
        .unwrap_or_else(|| "unknown".to_owned());
    let pid = props.get("pid").and_then(|v| v.parse::<u32>().ok());
    let last_exit_code = props
        .get("last exit code")
        .and_then(|v| v.parse::<i32>().ok());
    let program = props.get("program").cloned();
    let path = props.get("path").cloned();

    LaunchdStatus {
        label: label.to_owned(),
        state,
        pid,
        last_exit_code,
        program,
        path,
        properties: props,
    }
}

/// Renders a validated [`LaunchdPlistSpec`] into an XML property list byte
/// buffer using [`crate::darwin::plist::to_xml`].
///
/// Works on all platforms (pure Rust).
///
/// # Errors
///
/// Returns [`DarwinError::InvalidInput`] if `spec.label` is invalid or
/// `program_arguments` is empty.
pub fn render_plist(spec: &LaunchdPlistSpec) -> Result<Vec<u8>, DarwinError> {
    validate_label(&spec.label)?;
    if spec.program_arguments.is_empty() {
        return Err(DarwinError::InvalidInput(
            "program_arguments must contain at least one element",
        ));
    }
    // Every string rendered into the XML plist must be free of
    // XML-1.0-forbidden control characters (they cannot be escaped).
    fn check_xml_string(value: &str) -> Result<(), DarwinError> {
        validate_plist_string(value).map_err(|_| {
            DarwinError::InvalidInput(
                "launchd plist string contains XML-forbidden control character",
            )
        })
    }
    // Cumulative aggregate cap across ALL rendered strings, charged
    // during validation before any field is copied into the document.
    let mut aggregate: usize = 0;
    fn charge_aggregate(aggregate: &mut usize, additional: usize) -> Result<(), DarwinError> {
        *aggregate = aggregate.saturating_add(additional);
        if *aggregate > MAX_LAUNCHD_PLIST_BYTES {
            return Err(DarwinError::LimitExceeded(
                "launchd plist aggregate bytes exceed limit",
            ));
        }
        Ok(())
    }
    charge_aggregate(&mut aggregate, spec.label.len())?;
    check_xml_string(&spec.label)?;
    for arg in &spec.program_arguments {
        charge_aggregate(&mut aggregate, arg.len())?;
        check_xml_string(arg)?;
    }
    if let Some(ref wd) = spec.working_directory {
        charge_aggregate(&mut aggregate, wd.len())?;
        check_xml_string(wd)?;
    }
    for (k, v) in &spec.environment_variables {
        charge_aggregate(&mut aggregate, k.len())?;
        check_xml_string(k)?;
        charge_aggregate(&mut aggregate, v.len())?;
        check_xml_string(v)?;
    }
    if let Some(ref p) = spec.standard_out_path {
        charge_aggregate(&mut aggregate, p.len())?;
        check_xml_string(p)?;
    }
    if let Some(ref p) = spec.standard_error_path {
        charge_aggregate(&mut aggregate, p.len())?;
        check_xml_string(p)?;
    }
    if let Some(ref u) = spec.user_name {
        charge_aggregate(&mut aggregate, u.len())?;
        check_xml_string(u)?;
    }
    if let Some(ref g) = spec.group_name {
        charge_aggregate(&mut aggregate, g.len())?;
        check_xml_string(g)?;
    }

    let mut dict = BTreeMap::new();
    dict.insert("Label".to_owned(), PlistValue::String(spec.label.clone()));
    dict.insert(
        "ProgramArguments".to_owned(),
        PlistValue::Array(
            spec.program_arguments
                .iter()
                .cloned()
                .map(PlistValue::String)
                .collect(),
        ),
    );
    if let Some(ref wd) = spec.working_directory {
        dict.insert(
            "WorkingDirectory".to_owned(),
            PlistValue::String(wd.clone()),
        );
    }
    if !spec.environment_variables.is_empty() {
        let env_map = spec
            .environment_variables
            .iter()
            .map(|(k, v)| (k.clone(), PlistValue::String(v.clone())))
            .collect();
        dict.insert("EnvironmentVariables".to_owned(), PlistValue::Dict(env_map));
    }
    if let Some(run_at_load) = spec.run_at_load {
        dict.insert("RunAtLoad".to_owned(), PlistValue::Boolean(run_at_load));
    }
    if let Some(keep_alive) = spec.keep_alive {
        dict.insert("KeepAlive".to_owned(), PlistValue::Boolean(keep_alive));
    }
    if let Some(ref stdout_path) = spec.standard_out_path {
        dict.insert(
            "StandardOutPath".to_owned(),
            PlistValue::String(stdout_path.clone()),
        );
    }
    if let Some(ref stderr_path) = spec.standard_error_path {
        dict.insert(
            "StandardErrorPath".to_owned(),
            PlistValue::String(stderr_path.clone()),
        );
    }
    if let Some(ref user) = spec.user_name {
        dict.insert("UserName".to_owned(), PlistValue::String(user.clone()));
    }
    if let Some(ref group) = spec.group_name {
        dict.insert("GroupName".to_owned(), PlistValue::String(group.clone()));
    }

    let xml = to_xml(&PlistValue::Dict(dict)).map_err(|err| match err {
        PlistError::LimitExceeded(msg) => DarwinError::LimitExceeded(msg),
        _ => DarwinError::InvalidFormat("failed to serialize launchd plist"),
    })?;
    Ok(xml.into_bytes())
}

/// Returns `true` when `launchctl` is available on this macOS host.
#[must_use]
pub fn is_available() -> bool {
    #[cfg(target_os = "macos")]
    {
        Path::new("/bin/launchctl").is_file()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// Lists loaded jobs via `launchctl print <domain>` when `domain` is `Some`,
/// or `launchctl list` for the current session when `domain` is `None`.
///
/// # Errors
///
/// Returns [`DarwinError::UnsupportedPlatform`] on non-macOS targets or
/// [`DarwinError`] on command failure.
pub fn list(domain: Option<Domain>) -> Result<Vec<LaunchdJob>, DarwinError> {
    #[cfg(target_os = "macos")]
    {
        macos_impl::list(domain)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = domain;
        Err(DarwinError::UnsupportedPlatform)
    }
}

/// Queries detailed status for `label` in `domain` via `launchctl print`.
///
/// # Errors
///
/// Returns [`DarwinError`] on invalid label, unsupported platform, or
/// `launchctl` failure.
pub fn status(domain: Domain, label: &str) -> Result<LaunchdStatus, DarwinError> {
    validate_label(label)?;
    #[cfg(target_os = "macos")]
    {
        macos_impl::status(domain, label)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = domain;
        Err(DarwinError::UnsupportedPlatform)
    }
}

/// Bootstraps (loads) a service plist into `domain` (`launchctl bootstrap`).
///
/// # Errors
///
/// Returns [`DarwinError`] on invalid path, unsupported platform, or
/// `launchctl` failure.
pub fn bootstrap(domain: Domain, plist_path: &Path) -> Result<(), DarwinError> {
    let _ = validate_plist_path(plist_path)?;
    #[cfg(target_os = "macos")]
    {
        macos_impl::bootstrap(domain, plist_path)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = domain;
        Err(DarwinError::UnsupportedPlatform)
    }
}

/// Boots out (unloads) `label` from `domain` (`launchctl bootout`).
///
/// # Errors
///
/// Returns [`DarwinError`] on invalid label, unsupported platform, or
/// `launchctl` failure.
pub fn bootout(domain: Domain, label: &str) -> Result<(), DarwinError> {
    validate_label(label)?;
    #[cfg(target_os = "macos")]
    {
        macos_impl::service_target_action(domain, "bootout", label, false)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = domain;
        Err(DarwinError::UnsupportedPlatform)
    }
}

/// Kickstarts (starts or restarts) `label` in `domain` (`launchctl kickstart`).
///
/// # Errors
///
/// Returns [`DarwinError`] on invalid label, unsupported platform, or
/// `launchctl` failure.
pub fn kickstart(domain: Domain, label: &str, kill_existing: bool) -> Result<(), DarwinError> {
    validate_label(label)?;
    #[cfg(target_os = "macos")]
    {
        macos_impl::service_target_action(domain, "kickstart", label, kill_existing)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (domain, kill_existing);
        Err(DarwinError::UnsupportedPlatform)
    }
}

/// Enables `label` in `domain` (`launchctl enable`).
///
/// # Errors
///
/// Returns [`DarwinError`] on invalid label, unsupported platform, or
/// `launchctl` failure.
pub fn enable(domain: Domain, label: &str) -> Result<(), DarwinError> {
    validate_label(label)?;
    #[cfg(target_os = "macos")]
    {
        macos_impl::service_target_action(domain, "enable", label, false)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = domain;
        Err(DarwinError::UnsupportedPlatform)
    }
}

/// Disables `label` in `domain` (`launchctl disable`).
///
/// # Errors
///
/// Returns [`DarwinError`] on invalid label, unsupported platform, or
/// `launchctl` failure.
pub fn disable(domain: Domain, label: &str) -> Result<(), DarwinError> {
    validate_label(label)?;
    #[cfg(target_os = "macos")]
    {
        macos_impl::service_target_action(domain, "disable", label, false)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = domain;
        Err(DarwinError::UnsupportedPlatform)
    }
}

#[cfg(target_os = "macos")]
mod macos_impl {
    use std::io::Read as _;
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::time::Instant;

    use super::{
        COMMAND_TIMEOUT, Domain, LaunchdJob, LaunchdStatus, MAX_COMMAND_OUTPUT_BYTES,
        parse_launchctl_domain_services, parse_launchctl_list, parse_launchctl_print,
        stderr_phrase_at_boundary,
    };
    use crate::darwin::DarwinError;

    fn read_bounded<R: std::io::Read>(mut reader: R) -> Result<String, DarwinError> {
        let mut buf = Vec::new();
        (&mut reader)
            .take((MAX_COMMAND_OUTPUT_BYTES as u64) + 1)
            .read_to_end(&mut buf)?;
        if buf.len() > MAX_COMMAND_OUTPUT_BYTES {
            return Err(DarwinError::LimitExceeded(
                "launchctl output exceeded 8 MiB limit",
            ));
        }
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    struct CmdOutput {
        exit_code: Option<i32>,
        stdout: String,
        stderr: String,
    }

    fn run_launchctl(args: &[&str], context: &'static str) -> Result<CmdOutput, DarwinError> {
        let mut cmd = Command::new("/bin/launchctl");
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd.spawn()?;
        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();

        let out_handle = std::thread::spawn(move || match stdout_pipe {
            Some(r) => read_bounded(r),
            None => Ok(String::new()),
        });
        let err_handle = std::thread::spawn(move || match stderr_pipe {
            Some(r) => read_bounded(r),
            None => Ok(String::new()),
        });

        let deadline = Instant::now() + COMMAND_TIMEOUT;
        let status = loop {
            match child.try_wait()? {
                Some(status) => break status,
                None => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(DarwinError::Timeout(context));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
        };

        let stdout = out_handle
            .join()
            .map_err(|_| DarwinError::System(std::io::Error::other("stdout reader panicked")))??;
        let stderr = err_handle
            .join()
            .map_err(|_| DarwinError::System(std::io::Error::other("stderr reader panicked")))??;

        Ok(CmdOutput {
            exit_code: status.code(),
            stdout,
            stderr,
        })
    }

    /// Bounded, sanitized excerpt of `launchctl` stderr for error
    /// reporting: first 512 chars, control characters collapsed to
    /// spaces. Never contains argv or secrets beyond what the tool
    /// itself printed.
    fn sanitized_stderr_excerpt(stderr: &str) -> String {
        let mut out = String::new();
        let mut last_was_space = true;
        for ch in stderr.chars() {
            if out.len() >= 512 {
                break;
            }
            if ch.is_control() || ch.is_whitespace() {
                if !last_was_space {
                    out.push(' ');
                    last_was_space = true;
                }
            } else {
                out.push(ch);
                last_was_space = false;
            }
        }
        out.trim().to_owned()
    }

    fn map_cmd_err(context: &'static str, out: CmdOutput) -> DarwinError {
        let lower = out.stderr.to_ascii_lowercase();
        // Permission diagnostics take PRECEDENCE over not-found
        // phrases: launchctl can print both (e.g. a permission
        // failure wrapped in a "service not found" summary), and
        // the permission cause is the actionable one. Both classes
        // are matched only at diagnostic anchors (start of text or
        // line, or after `": "`, `"("`, `", "`) with a
        // non-identifier following byte, so neither class matches
        // text inside quoted paths or larger unrelated words (e.g.
        // a file named "permission denied.log" in quotes).
        if stderr_phrase_at_boundary(&lower, "permission denied")
            || stderr_phrase_at_boundary(&lower, "operation not permitted")
        {
            return DarwinError::PermissionDenied("launchctl operation not permitted");
        }
        if stderr_phrase_at_boundary(&lower, "could not find service")
            || stderr_phrase_at_boundary(&lower, "no such process")
            || stderr_phrase_at_boundary(&lower, "service not found")
            || stderr_phrase_at_boundary(&lower, "job not found")
        {
            return DarwinError::NotFound;
        }
        DarwinError::CommandFailed {
            context,
            exit_code: out.exit_code,
            stderr_excerpt: sanitized_stderr_excerpt(&out.stderr),
        }
    }

    pub(super) fn list(domain: Option<Domain>) -> Result<Vec<LaunchdJob>, DarwinError> {
        match domain {
            Some(dom) => {
                let target = dom.as_target();
                let out = run_launchctl(&["print", &target], "launchctl print")?;
                if out.exit_code != Some(0) {
                    return Err(map_cmd_err("launchctl print", out));
                }
                Ok(parse_launchctl_domain_services(&out.stdout))
            }
            None => {
                let out = run_launchctl(&["list"], "launchctl list")?;
                if out.exit_code != Some(0) {
                    return Err(map_cmd_err("launchctl list", out));
                }
                Ok(parse_launchctl_list(&out.stdout))
            }
        }
    }

    pub(super) fn status(domain: Domain, label: &str) -> Result<LaunchdStatus, DarwinError> {
        let target = format!("{}/{label}", domain.as_target());
        let out = run_launchctl(&["print", &target], "launchctl print")?;
        if out.exit_code != Some(0) {
            return Err(map_cmd_err("launchctl print", out));
        }
        Ok(parse_launchctl_print(label, &out.stdout))
    }

    pub(super) fn bootstrap(domain: Domain, plist_path: &Path) -> Result<(), DarwinError> {
        let dom = domain.as_target();
        let path_str = plist_path
            .to_str()
            .ok_or(DarwinError::InvalidInput("plist path must be valid UTF-8"))?;
        let out = run_launchctl(&["bootstrap", &dom, path_str], "launchctl bootstrap")?;
        if out.exit_code == Some(0) {
            Ok(())
        } else {
            Err(map_cmd_err("launchctl bootstrap", out))
        }
    }

    pub(super) fn service_target_action(
        domain: Domain,
        verb: &'static str,
        label: &str,
        kill_existing: bool,
    ) -> Result<(), DarwinError> {
        let target = format!("{}/{label}", domain.as_target());
        let out = if verb == "kickstart" && kill_existing {
            run_launchctl(&[verb, "-k", &target], "launchctl kickstart")?
        } else {
            run_launchctl(&[verb, &target], "launchctl action")?
        };
        if out.exit_code == Some(0) {
            Ok(())
        } else {
            Err(map_cmd_err("launchctl action", out))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_print_ignores_braces_inside_scalar_values() {
        let text = "service = {\n\
            state = running\n\
            path = /foo/{bar\n\
            pid = 4242\n\
            environment = {\n\
            SECRET = x\n\
            }\n\
            }\n";
        let status = parse_launchctl_print("com.example.x", text);
        assert_eq!(
            status.properties.get("path").map(String::as_str),
            Some("/foo/{bar")
        );
        assert_eq!(
            status.properties.get("pid").map(String::as_str),
            Some("4242")
        );
        assert_eq!(status.state, "running");
        assert!(!status.properties.contains_key("SECRET"));

        // Flat output where a scalar merely contains '{' stays flat.
        let flat = "state = running\npath = /foo/{bar\npid = 7\n";
        let flat_status = parse_launchctl_print("com.example.x", flat);
        assert_eq!(flat_status.pid, Some(7));
        assert_eq!(
            flat_status.properties.get("path").map(String::as_str),
            Some("/foo/{bar")
        );
    }

    #[test]
    fn parse_print_brace_only_and_quoted_brace_values_do_not_skew_depth() {
        // Quoted "{" is a scalar value, not a block opener.
        let text = "service = {\n\
            state = running\n\
            weird = \"{\"\n\
            pid = 4242\n\
            }\n";
        let status = parse_launchctl_print("com.example.x", text);
        assert_eq!(status.state, "running");
        assert_eq!(status.pid, Some(4242));
        assert_eq!(
            status.properties.get("weird").map(String::as_str),
            Some("\"{\"")
        );

        // Standalone "{" as a bare scalar argument inside a scalar
        // section must not skew depth for the keys that follow.
        let text = "service = {\n\
            arguments = {\n\
            prog\n\
            {\n\
            arg\n\
            }\n\
            state = running\n\
            pid = 99\n\
            }\n";
        let status = parse_launchctl_print("com.example.x", text);
        assert_eq!(status.state, "running");
        assert_eq!(status.pid, Some(99));

        // Standalone "{" following an empty-RHS key genuinely opens
        // that key's nested dictionary.
        let text = "service = {\n\
            environment =\n\
            {\n\
            SECRET = x\n\
            }\n\
            state = running\n\
            }\n";
        let status = parse_launchctl_print("com.example.x", text);
        assert_eq!(status.state, "running");
        assert!(!status.properties.contains_key("SECRET"));

        // Flat output with a stray standalone "{" scalar stays flat.
        let flat = "state = running\n{\npid = 7\n";
        let status = parse_launchctl_print("com.example.x", flat);
        assert_eq!(status.state, "running");
        assert_eq!(status.pid, Some(7));
    }

    #[test]
    fn stderr_permission_phrases_require_message_boundaries() {
        assert!(stderr_phrase_at_boundary(
            "launchctl: operation not permitted",
            "operation not permitted"
        ));
        assert!(stderr_phrase_at_boundary(
            "operation not permitted (os error 1)",
            "operation not permitted"
        ));
        assert!(stderr_phrase_at_boundary(
            "permission denied",
            "permission denied"
        ));
        assert!(stderr_phrase_at_boundary(
            "error: permission denied for service",
            "permission denied"
        ));
        // Embedded inside larger unrelated words: not boundaries.
        assert!(!stderr_phrase_at_boundary(
            "xoperation not permitted",
            "operation not permitted"
        ));
        assert!(!stderr_phrase_at_boundary(
            "permission deniedd.log",
            "permission denied"
        ));
        assert!(!stderr_phrase_at_boundary(
            "mypermission deniedness",
            "permission denied"
        ));
    }

    #[test]
    fn parse_print_bare_closing_brace_argument_does_not_corrupt_depth() {
        // A bare `}` argument line inside `arguments = { ... }`,
        // indented deeper than the `arguments` header, is scalar
        // data: it must not pop the block stack. The real top-level
        // fields after the section are still collected.
        let text = "service = {\n    state = running\n    arguments = {\n        prog\n        }\n        still-an-arg\n    }\n    pid = 4242\n}\n";
        let status = parse_launchctl_print("com.example.x", text);
        assert_eq!(status.state, "running");
        assert_eq!(status.pid, Some(4242));
        assert!(!status.properties.contains_key("still-an-arg"));
    }

    #[test]
    fn parse_print_split_line_arguments_header_aligned_close() {
        // Split-line block: `arguments =` header at indent 4, the
        // standalone `{` at indent 0, and the closing `}` aligned
        // with the HEADER (indent 4). The frame tracks the header
        // indent, so the block closes cleanly and the following
        // top-level `pid`/`state` fields are NOT swallowed as
        // scalar-list arguments.
        let text = "service = {\n    state = running\n    arguments =\n{\n        prog\n        --flag\n    }\n    pid = 4242\n}\n";
        let status = parse_launchctl_print("com.example.x", text);
        assert_eq!(status.state, "running");
        assert_eq!(status.pid, Some(4242));
    }

    #[test]
    fn parse_print_split_line_arguments_opener_aligned_close() {
        // Split-line block: `arguments =` header at indent 4, the
        // standalone `{` at indent 0, and the closing `}` aligned
        // with the OPENER (indent 0). Either indent closes the
        // block, so following `pid`/`state` fields are collected.
        let text = "service = {\n    state = running\n    arguments =\n{\n        prog\n        --flag\n}\n    pid = 4242\n}\n";
        let status = parse_launchctl_print("com.example.x", text);
        assert_eq!(status.state, "running");
        assert_eq!(status.pid, Some(4242));
    }

    #[test]
    fn parse_print_split_opener_literal_brace_scalar_does_not_close_early() {
        // Split opener DEEPER than the header: header indent 4,
        // opener indent 8, scalar items at indent 8. A literal `}`
        // argument at the opener indent (8) is DATA and must not
        // close the block; only the header-aligned `}` (4) closes
        // it, so the following top-level pid is still collected.
        let text = "service = {\n    state = running\n    arguments =\n        {\n        prog\n        }\n        still-an-arg\n    }\n    pid = 4242\n}\n";
        let status = parse_launchctl_print("com.example.x", text);
        assert_eq!(status.state, "running");
        assert_eq!(status.pid, Some(4242));
    }

    #[test]
    fn parse_print_split_opener_literal_brace_first_scalar_item() {
        // (a) A literal `}` as the FIRST scalar item inside a
        // split-opener scalar block (header 4, opener 8): the
        // next-non-empty-line lookahead sees another scalar item
        // at the opener indent, so it is data — it must not close
        // the block (the following `fake = nope` argument stays
        // an argument, and `pid` is still collected after the
        // real header-aligned closer).
        let text = "service = {\n    state = running\n    arguments =\n        {\n        }\n        fake = nope\n        still-an-arg\n    }\n    pid = 4242\n}\n";
        let status = parse_launchctl_print("com.example.x", text);
        assert_eq!(status.state, "running");
        assert_eq!(status.pid, Some(4242));
        assert!(!status.properties.contains_key("fake"));
    }

    #[test]
    fn parse_print_split_opener_real_closer_after_scalar_item() {
        // (b) A REAL opener-aligned `}` closer AFTER a scalar item
        // at that indentation (header 4, opener 8): the next
        // non-empty line is the sibling `pid` key at the header
        // indent, so the `}` closes the block and `pid` is
        // collected at top level (not swallowed as an argument).
        let text = "service = {\n    state = running\n    arguments =\n        {\n        prog\n        }\n    pid = 4242\n}\n";
        let status = parse_launchctl_print("com.example.x", text);
        assert_eq!(status.state, "running");
        assert_eq!(status.pid, Some(4242));
    }

    #[test]
    fn parse_print_split_opener_literal_brace_before_between_indent_assignment() {
        // Regression (R11-05): header indent 4, opener indent 8.
        // A literal `}` at indent 8 followed by an assignment-shaped
        // scalar argument at indent 6 (STRICTLY between header and
        // opener) must NOT close the block: only EOF or a next line
        // at `indent <= header_indent` closes. The old
        // `indent < opener` lookahead closed early, recorded `fake`
        // as a top-level key, and lost the real `pid` status key.
        let text = "service = {\n    state = running\n    arguments =\n        {\n        prog\n        }\n      fake = nope\n        still-an-arg\n    }\n    pid = 4242\n}\n";
        let status = parse_launchctl_print("com.example.x", text);
        assert_eq!(status.state, "running");
        assert_eq!(status.pid, Some(4242), "real status key must be preserved");
        assert!(
            !status.properties.contains_key("fake"),
            "between-indent scalar assignment must not become a top-level key: {:?}",
            status.properties
        );
    }

    #[test]
    fn parse_print_scalar_argument_brace_does_not_swallow_top_level() {
        // Inside `arguments = { ... }`, a scalar argument line that
        // looks like `weird = {` (and a bare `{`) is DATA, not a
        // nested block header: no phantom frame may be pushed, so
        // the top-level pid/state after the section are collected.
        let text = "service = {\n    state = running\n    arguments = {\n        prog\n        weird = {\n        {\n        data\n    }\n    pid = 4242\n}\n";
        let status = parse_launchctl_print("com.example.x", text);
        assert_eq!(status.state, "running");
        assert_eq!(status.pid, Some(4242));
        assert!(!status.properties.contains_key("weird"));
    }

    #[test]
    fn stderr_permission_phrases_reject_quoted_paths_and_identifiers() {
        // Quoted path containing the phrase: NOT adjacent to a
        // diagnostic anchor, and followed by `.log` — no match.
        assert!(!stderr_phrase_at_boundary(
            "failed to open \"/var/log/permission denied.log\"",
            "permission denied"
        ));
        // Underscore-delimited identifier containing the phrase.
        assert!(!stderr_phrase_at_boundary(
            "my_permission denied_file happened",
            "permission denied"
        ));
        assert!(!stderr_phrase_at_boundary(
            "x-operation not permitted-tool",
            "operation not permitted"
        ));
        // Anchored diagnostics still match.
        assert!(stderr_phrase_at_boundary(
            "launchctl: permission denied",
            "permission denied"
        ));
        assert!(stderr_phrase_at_boundary(
            "bootstrap failed (permission denied, os error 13)",
            "permission denied"
        ));
        assert!(stderr_phrase_at_boundary(
            "failed, operation not permitted",
            "operation not permitted"
        ));
        assert!(stderr_phrase_at_boundary(
            "first line\noperation not permitted",
            "operation not permitted"
        ));
    }

    #[test]
    fn render_plist_enforces_aggregate_cap_as_limit_exceeded() {
        let spec = LaunchdPlistSpec {
            label: "com.example.big".to_owned(),
            program_arguments: vec!["/bin/true".to_owned(), "x".repeat(MAX_LAUNCHD_PLIST_BYTES)],
            working_directory: None,
            environment_variables: BTreeMap::new(),
            run_at_load: None,
            keep_alive: None,
            standard_out_path: None,
            standard_error_path: None,
            user_name: None,
            group_name: None,
        };
        assert!(matches!(
            render_plist(&spec),
            Err(DarwinError::LimitExceeded(_))
        ));
    }
}
