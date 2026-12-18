//! Windows Task Scheduler management core (`vael:win32/scheduler`).
//!
//! Provides strict task-name validation, pure-Rust Windows Task Scheduler 1.2
//! XML builder and parser (`build_task_xml`, `parse_task_xml`), and fail-closed
//! argv-only `schtasks.exe` execution on Windows (zero shell invocation, zero
//! `unsafe` code).

use super::Win32Error;

/// Maximum task path/name length in characters.
pub const MAX_TASK_NAME_LEN: usize = 260;
/// Maximum XML definition size (`1 MiB`).
pub const MAX_TASK_XML_BYTES: usize = 1024 * 1024;
/// Maximum scheduled tasks parsed in a single [`list`] call.
pub const MAX_LISTED_TASKS: usize = 16_384;

const TASK_NS: &str = "http://schemas.microsoft.com/windows/2004/02/mit/task";
const TASK_DISALLOWED_CHARS: &[char] = &['"', '*', '?', '<', '>', '|', ':'];

/// Trigger schedule for [`RegisterTaskOptions`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskTrigger {
    /// One-time execution at `start_boundary` (ISO-8601 `YYYY-MM-DDTHH:MM:SS`).
    Once {
        /// ISO-8601 start timestamp.
        start_boundary: String,
    },
    /// Daily execution every `interval_days` starting at `start_boundary`.
    Daily {
        /// ISO-8601 start timestamp.
        start_boundary: String,
        /// Days between runs (`>= 1`).
        interval_days: u32,
    },
    /// Weekly execution every `weeks_interval` starting at `start_boundary`.
    Weekly {
        /// ISO-8601 start timestamp.
        start_boundary: String,
        /// Weeks between runs (`>= 1`).
        weeks_interval: u32,
    },
    /// Run at user logon (optionally scoped to `user_id`).
    AtLogon {
        /// Optional Windows user account or SID.
        user_id: Option<String>,
    },
    /// Run at system startup.
    AtStartup,
}

/// Options for registering a scheduled task via [`register`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisterTaskOptions {
    /// Task path/name (for example `"\\MyApp\\SyncJob"` or `"SyncJob"`).
    pub name: String,
    /// Executable command path to run.
    pub command: String,
    /// Optional command-line arguments.
    pub arguments: Option<String>,
    /// Optional working directory.
    pub working_dir: Option<String>,
    /// Optional task description.
    pub description: Option<String>,
    /// Optional task author metadata.
    pub author: Option<String>,
    /// Optional principal user ID (defaults to current interactive/system principal).
    pub user_id: Option<String>,
    /// Run with highest available privileges (`HighestAvailable` vs `LeastPrivilege`).
    pub run_level_highest: bool,
    /// Whether the task starts enabled (`true` by default).
    pub enabled: bool,
    /// Schedule trigger definition.
    pub trigger: TaskTrigger,
}

/// Summary row returned by [`list`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledTaskSummary {
    /// Canonical task path (`"\\Folder\\Task"`).
    pub name: String,
    /// Next scheduled run time string, when reported.
    pub next_run_time: Option<String>,
    /// Task status string (`"Ready"`, `"Running"`, `"Disabled"`, etc.).
    pub status: Option<String>,
}

/// Detailed scheduled task definition returned by [`get`] and [`parse_task_xml`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledTaskInfo {
    /// Canonical task path (`"\\Folder\\Task"`).
    pub name: String,
    /// First `<Exec><Command>` action, if present.
    pub command: Option<String>,
    /// First `<Exec><Arguments>` value, if present.
    pub arguments: Option<String>,
    /// First `<Exec><WorkingDirectory>` value, if present.
    pub working_dir: Option<String>,
    /// `<RegistrationInfo><Description>` value, if present.
    pub description: Option<String>,
    /// `<RegistrationInfo><Author>` value, if present.
    pub author: Option<String>,
    /// `<Principals><Principal><UserId>` value, if present.
    pub user_id: Option<String>,
    /// `<Settings><Enabled>` flag (`true` if omitted per Task Scheduler schema default).
    pub enabled: bool,
    /// Whether `<RunLevel>` is `HighestAvailable`.
    pub run_level_highest: bool,
    /// Raw XML definition string.
    pub raw_xml: String,
}

/// Returns `true` when running on Windows where Task Scheduler management is
/// available.
#[must_use]
pub const fn is_available() -> bool {
    cfg!(target_os = "windows")
}

/// Validates and normalizes a Windows Task Scheduler task path/name.
///
/// Rejects empty names, names exceeding [`MAX_TASK_NAME_LEN`], NUL/control
/// characters, `..` traversal segments, leading `-` (flag-injection guard),
/// empty segments, and disallowed filename characters. Normalizes `/` to `\`
/// and ensures a single leading `\` (`"\\Folder\\Task"`).
///
/// # Errors
///
/// Returns [`Win32Error::InvalidArgument`] if validation fails.
pub fn validate_task_name(name: &str) -> Result<String, Win32Error> {
    if name.is_empty() || name.chars().count() > MAX_TASK_NAME_LEN {
        return Err(Win32Error::InvalidArgument(format!(
            "task name must be 1..={MAX_TASK_NAME_LEN} characters"
        )));
    }
    if name
        .chars()
        .any(|c| c == '\0' || c.is_control() || TASK_DISALLOWED_CHARS.contains(&c))
    {
        return Err(Win32Error::InvalidArgument(
            "task name contains NUL, control, or disallowed characters".to_owned(),
        ));
    }
    if name.starts_with('-') || name.starts_with('/') {
        return Err(Win32Error::InvalidArgument(
            "task name must not start with '-' or '/'".to_owned(),
        ));
    }
    let normalized = name.replace('/', "\\");
    let trimmed = normalized.trim_start_matches('\\');
    if trimmed.is_empty() || trimmed.ends_with('\\') {
        return Err(Win32Error::InvalidArgument(
            "task name must contain a non-empty leaf task name".to_owned(),
        ));
    }
    for seg in trimmed.split('\\') {
        if seg.is_empty() || seg == "." || seg == ".." || seg.trim() != seg {
            return Err(Win32Error::InvalidArgument(
                "task name contains invalid path segment".to_owned(),
            ));
        }
    }
    Ok(format!("\\{trimmed}"))
}

fn validate_plain_field(label: &str, value: &str) -> Result<(), Win32Error> {
    if value
        .chars()
        .any(|c| c == '\0' || (c.is_control() && c != '\n' && c != '\r' && c != '\t'))
    {
        return Err(Win32Error::InvalidArgument(format!(
            "{label} contains NUL or disallowed control characters"
        )));
    }
    Ok(())
}

fn validate_iso_boundary(boundary: &str) -> Result<(), Win32Error> {
    if boundary.is_empty()
        || boundary.len() > 64
        || !boundary
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | ':' | '.' | '+'))
    {
        return Err(Win32Error::InvalidArgument(
            "start_boundary must be a valid ISO-8601 timestamp".to_owned(),
        ));
    }
    Ok(())
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

fn xml_unescape(input: &str) -> String {
    input
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Builds a Windows Task Scheduler 1.2 XML document from [`RegisterTaskOptions`].
///
/// # Errors
///
/// Returns [`Win32Error::InvalidArgument`] if any field fails validation.
pub fn build_task_xml(opts: &RegisterTaskOptions) -> Result<String, Win32Error> {
    let _ = validate_task_name(&opts.name)?;
    if opts.command.is_empty() {
        return Err(Win32Error::InvalidArgument(
            "command must not be empty".to_owned(),
        ));
    }
    validate_plain_field("command", &opts.command)?;
    if let Some(ref a) = opts.arguments {
        validate_plain_field("arguments", a)?;
    }
    if let Some(ref wd) = opts.working_dir {
        validate_plain_field("working_dir", wd)?;
    }
    if let Some(ref desc) = opts.description {
        validate_plain_field("description", desc)?;
    }
    if let Some(ref author) = opts.author {
        validate_plain_field("author", author)?;
    }
    if let Some(ref uid) = opts.user_id {
        validate_plain_field("user_id", uid)?;
    }

    let trigger_xml = match &opts.trigger {
        TaskTrigger::Once { start_boundary } => {
            validate_iso_boundary(start_boundary)?;
            format!(
                "    <TimeTrigger>\n      <StartBoundary>{}</StartBoundary>\n      <Enabled>true</Enabled>\n    </TimeTrigger>\n",
                xml_escape(start_boundary)
            )
        }
        TaskTrigger::Daily {
            start_boundary,
            interval_days,
        } => {
            validate_iso_boundary(start_boundary)?;
            if *interval_days == 0 {
                return Err(Win32Error::InvalidArgument(
                    "interval_days must be >= 1".to_owned(),
                ));
            }
            format!(
                "    <CalendarTrigger>\n      <StartBoundary>{}</StartBoundary>\n      <Enabled>true</Enabled>\n      <ScheduleByDay>\n        <DaysInterval>{interval_days}</DaysInterval>\n      </ScheduleByDay>\n    </CalendarTrigger>\n",
                xml_escape(start_boundary)
            )
        }
        TaskTrigger::Weekly {
            start_boundary,
            weeks_interval,
        } => {
            validate_iso_boundary(start_boundary)?;
            if *weeks_interval == 0 {
                return Err(Win32Error::InvalidArgument(
                    "weeks_interval must be >= 1".to_owned(),
                ));
            }
            format!(
                "    <CalendarTrigger>\n      <StartBoundary>{}</StartBoundary>\n      <Enabled>true</Enabled>\n      <ScheduleByWeek>\n        <WeeksInterval>{weeks_interval}</WeeksInterval>\n      </ScheduleByWeek>\n    </CalendarTrigger>\n",
                xml_escape(start_boundary)
            )
        }
        TaskTrigger::AtLogon { user_id } => {
            let mut block = String::from("    <LogonTrigger>\n      <Enabled>true</Enabled>\n");
            if let Some(uid) = user_id {
                validate_plain_field("trigger.user_id", uid)?;
                block.push_str(&format!("      <UserId>{}</UserId>\n", xml_escape(uid)));
            }
            block.push_str("    </LogonTrigger>\n");
            block
        }
        TaskTrigger::AtStartup => {
            String::from("    <BootTrigger>\n      <Enabled>true</Enabled>\n    </BootTrigger>\n")
        }
    };

    let mut reg_info = String::new();
    if let Some(ref author) = opts.author {
        reg_info.push_str(&format!("    <Author>{}</Author>\n", xml_escape(author)));
    }
    if let Some(ref desc) = opts.description {
        reg_info.push_str(&format!(
            "    <Description>{}</Description>\n",
            xml_escape(desc)
        ));
    }

    let mut principal = String::from("    <Principal id=\"Author\">\n");
    if let Some(ref uid) = opts.user_id {
        principal.push_str(&format!("      <UserId>{}</UserId>\n", xml_escape(uid)));
    }
    principal.push_str(if opts.run_level_highest {
        "      <RunLevel>HighestAvailable</RunLevel>\n"
    } else {
        "      <RunLevel>LeastPrivilege</RunLevel>\n"
    });
    principal.push_str("    </Principal>\n");

    let mut exec_xml = format!("      <Command>{}</Command>\n", xml_escape(&opts.command));
    if let Some(ref args) = opts.arguments {
        exec_xml.push_str(&format!(
            "      <Arguments>{}</Arguments>\n",
            xml_escape(args)
        ));
    }
    if let Some(ref wd) = opts.working_dir {
        exec_xml.push_str(&format!(
            "      <WorkingDirectory>{}</WorkingDirectory>\n",
            xml_escape(wd)
        ));
    }

    let enabled_str = if opts.enabled { "true" } else { "false" };
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\n\
<Task version=\"1.2\" xmlns=\"{TASK_NS}\">\n\
  <RegistrationInfo>\n\
{reg_info}\
  </RegistrationInfo>\n\
  <Triggers>\n\
{trigger_xml}\
  </Triggers>\n\
  <Principals>\n\
{principal}\
  </Principals>\n\
  <Settings>\n\
    <Enabled>{enabled_str}</Enabled>\n\
  </Settings>\n\
  <Actions Context=\"Author\">\n\
    <Exec>\n\
{exec_xml}\
    </Exec>\n\
  </Actions>\n\
</Task>\n"
    ))
}

fn extract_tag_raw<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open_exact = format!("<{tag}>");
    let open_prefix = format!("<{tag} ");
    let close = format!("</{tag}>");
    let start_idx = xml
        .find(&open_exact)
        .map(|i| i + open_exact.len())
        .or_else(|| {
            let tag_pos = xml.find(&open_prefix)?;
            let gt_rel = xml[tag_pos..].find('>')?;
            Some(tag_pos + gt_rel + 1)
        })?;
    let end_rel = xml[start_idx..].find(&close)?;
    Some(&xml[start_idx..start_idx + end_rel])
}

fn extract_tag_text(xml: &str, tag: &str) -> Option<String> {
    extract_tag_raw(xml, tag).map(|raw| xml_unescape(raw.trim()))
}

/// Single XML-aware lexical pass stripping `<!-- ... -->` comments
/// AND neutralizing `<![CDATA[ ... ]]>` sections, so neither
/// commented-out nor CDATA-quoted tags can ever be matched as real
/// `<Command>` / `<UserId>` / `<Principals>` elements during
/// extraction. The scanner tracks whether it is currently inside
/// an open tag `<...>` (honoring quoted attribute values `"..."`
/// and `'...'`):
///
/// * Inside an open tag, ANY raw `<` is malformed XML — including
///   inside quoted attribute values, where XML 1.0 §2.3 forbids a
///   literal `<` (`<Tag attr="a<b">`, `attr="a<!--b"`) — immediately
///   rejected with `"malformed XML tag"`. This is XML-1.0-exact:
///   `<Com<!-- -->mand>` and `<Command<!-- -->foo>` are never
///   spliced or tolerated.
/// * Outside tags (element content), comments and processing
///   instructions are skipped cleanly WITHOUT inserting a space,
///   preserving exact text (`<Command>a<!-- c -->b</Command>`
///   yields `"ab"`). Whichever opener comes FIRST wins: a `<!--`
///   inside CDATA is literal CDATA text, a `<![CDATA[` inside a
///   comment/PI is text, never an opener.
/// * CDATA content (outside tags) is XML-ESCAPED in place: tags
///   inside it become inert text (`&lt;Command&gt;...`) that tag
///   extraction cannot match, while a CDATA section inside a real
///   element (e.g. `<Command><![CDATA[C:\app\svc.exe]]></Command>`)
///   still yields its literal text through the unescape step.
///
/// An unclosed comment, CDATA section or PI is malformed XML and
/// rejected.
///
/// # Errors
///
/// Returns [`Win32Error::InvalidArgument`] (`"malformed XML tag"`)
/// on a comment/PI/CDATA opener inside an open tag, or on an
/// unclosed comment/CDATA/PI section.
fn strip_xml_comments_and_cdata(xml: &str) -> Result<String, Win32Error> {
    // Single linear pass over the bytes: every terminator search
    // jumps the cursor strictly forward, so the whole pass is
    // O(n) with zero quadratic rescanning.
    let bytes = xml.as_bytes();
    let mut out = String::with_capacity(xml.len());
    let mut last_copied = 0usize;
    let mut i = 0usize;
    let mut in_tag = false;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let rest = &bytes[i..];
            if in_tag {
                // XML 1.0 §2.3: raw `<` is forbidden inside quoted
                // attribute values too — ANY `<` while in_tag (in or
                // out of quotes) is a malformed tag.
                return Err(Win32Error::InvalidArgument("malformed XML tag".to_owned()));
            }
            if rest.starts_with(b"<!--") {
                // Comment in element content: skip WITHOUT a space
                // (exact text preserved: `a<!-- c -->b` -> `ab`).
                out.push_str(&xml[last_copied..i]);
                let Some(end_rel) = xml[i + 4..].find("-->") else {
                    return Err(Win32Error::InvalidArgument(
                        "invalid Task Scheduler XML: unclosed XML comment".to_owned(),
                    ));
                };
                i += 4 + end_rel + 3;
                last_copied = i;
            } else if rest.starts_with(b"<![CDATA[") {
                // CDATA: content XML-escaped in place (inert text).
                out.push_str(&xml[last_copied..i]);
                let Some(end_rel) = xml[i + 9..].find("]]>") else {
                    return Err(Win32Error::InvalidArgument(
                        "invalid Task Scheduler XML: unclosed CDATA section".to_owned(),
                    ));
                };
                let content_end = i + 9 + end_rel;
                out.push_str(&xml_escape(&xml[i + 9..content_end]));
                i = content_end + 3;
                last_copied = i;
            } else if rest.starts_with(b"<?") {
                // PI / XML declaration in element content: skip
                // WITHOUT a space; a literal `<!--` or `<![CDATA[`
                // inside is PI text, never an opener.
                out.push_str(&xml[last_copied..i]);
                let Some(end_rel) = xml[i + 2..].find("?>") else {
                    return Err(Win32Error::InvalidArgument(
                        "invalid Task Scheduler XML: unclosed processing instruction".to_owned(),
                    ));
                };
                i += 2 + end_rel + 2;
                last_copied = i;
            } else {
                // Ordinary tag open.
                in_tag = true;
                quote = None;
                i += 1;
            }
        } else if in_tag {
            match quote {
                Some(q) if bytes[i] == q => quote = None,
                Some(_) => {}
                None if bytes[i] == b'"' || bytes[i] == b'\'' => quote = Some(bytes[i]),
                None if bytes[i] == b'>' => in_tag = false,
                None => {}
            }
            i += 1;
        } else {
            i += 1;
        }
    }
    out.push_str(&xml[last_copied..]);
    Ok(out)
}

/// Parses a Windows Task Scheduler XML definition into [`ScheduledTaskInfo`].
///
/// # Errors
///
/// Returns [`Win32Error::InvalidArgument`] if `xml` exceeds
/// [`MAX_TASK_XML_BYTES`], contains an unclosed XML comment/CDATA section, or
/// does not contain a `<Task` root element.
pub fn parse_task_xml(name: &str, xml: &str) -> Result<ScheduledTaskInfo, Win32Error> {
    let canonical_name = validate_task_name(name)?;
    if xml.len() > MAX_TASK_XML_BYTES {
        return Err(Win32Error::LimitExceeded(
            "task XML exceeds 1 MiB limit".to_owned(),
        ));
    }
    // Strip XML comments and neutralize CDATA sections BEFORE
    // extracting any tags (single lexical pass): a
    // commented-out or CDATA-quoted `<Principals>`/`<UserId>`/
    // `<Command>` must never override the real values.
    let stripped = strip_xml_comments_and_cdata(xml)?;
    let raw_xml_owned = xml.to_owned();
    let xml = stripped.as_str();
    if !xml.contains("<Task") {
        return Err(Win32Error::InvalidArgument(
            "invalid Task Scheduler XML: missing <Task> element".to_owned(),
        ));
    }
    let settings_block = extract_tag_raw(xml, "Settings");
    let enabled = settings_block
        .and_then(|s| extract_tag_text(s, "Enabled"))
        .is_none_or(|v| !v.eq_ignore_ascii_case("false"));
    let principals_block = extract_tag_raw(xml, "Principals");
    let run_level_highest = principals_block
        .and_then(|p| extract_tag_text(p, "RunLevel"))
        .is_some_and(|v| v.eq_ignore_ascii_case("HighestAvailable"));
    let user_id = principals_block.and_then(|p| extract_tag_text(p, "UserId"));

    Ok(ScheduledTaskInfo {
        name: canonical_name,
        command: extract_tag_text(xml, "Command"),
        arguments: extract_tag_text(xml, "Arguments"),
        working_dir: extract_tag_text(xml, "WorkingDirectory"),
        description: extract_tag_text(xml, "Description"),
        author: extract_tag_text(xml, "Author"),
        user_id,
        enabled,
        run_level_highest,
        raw_xml: raw_xml_owned,
    })
}

/// Parses `schtasks.exe /Query /FO CSV /NH` output lines into [`ScheduledTaskSummary`].
#[must_use]
pub fn parse_schtasks_csv(csv: &str) -> Vec<ScheduledTaskSummary> {
    let mut out = Vec::new();
    for raw_line in csv.lines() {
        if out.len() >= MAX_LISTED_TASKS {
            break;
        }
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let fields = parse_csv_row(line);
        if fields.is_empty() {
            continue;
        }
        let name = fields[0].trim();
        if name.is_empty() || name.eq_ignore_ascii_case("TaskName") {
            continue;
        }
        let next_run_time = fields
            .get(1)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let status = fields
            .get(2)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        out.push(ScheduledTaskSummary {
            name: name.to_owned(),
            next_run_time,
            status,
        });
    }
    out
}

fn parse_csv_row(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                if in_quotes && chars.peek() == Some(&'"') {
                    cur.push('"');
                    let _ = chars.next();
                } else {
                    in_quotes = !in_quotes;
                }
            }
            ',' if !in_quotes => {
                fields.push(std::mem::take(&mut cur));
            }
            other => cur.push(other),
        }
    }
    fields.push(cur);
    fields
}

/// Lists scheduled tasks on Windows (`schtasks.exe /Query /FO CSV /NH`).
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] if execution fails.
pub fn list() -> Result<Vec<ScheduledTaskSummary>, Win32Error> {
    #[cfg(target_os = "windows")]
    {
        win_impl::list()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Queries a scheduled task's XML definition (`schtasks.exe /Query /TN <name> /XML`).
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on validation/execution error.
pub fn get(name: &str) -> Result<ScheduledTaskInfo, Win32Error> {
    let canonical = validate_task_name(name)?;
    #[cfg(target_os = "windows")]
    {
        win_impl::get(&canonical)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = canonical;
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Registers (creates or replaces) a scheduled task from [`RegisterTaskOptions`].
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on validation/execution error.
pub fn register(opts: &RegisterTaskOptions, force: bool) -> Result<(), Win32Error> {
    let xml = build_task_xml(opts)?;
    register_xml(&opts.name, &xml, force)
}

/// Registers (creates or replaces) a scheduled task from raw Task Scheduler XML.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on validation/execution error.
pub fn register_xml(name: &str, xml: &str, force: bool) -> Result<(), Win32Error> {
    let canonical = validate_task_name(name)?;
    let _parsed = parse_task_xml(&canonical, xml)?;
    #[cfg(target_os = "windows")]
    {
        win_impl::register_xml(&canonical, xml, force)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (canonical, xml, force);
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Deletes a scheduled task (`schtasks.exe /Delete /TN <name> /F`).
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on validation/execution error.
pub fn delete(name: &str) -> Result<(), Win32Error> {
    let canonical = validate_task_name(name)?;
    #[cfg(target_os = "windows")]
    {
        win_impl::delete(&canonical)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = canonical;
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Triggers an immediate run of a scheduled task (`schtasks.exe /Run /TN <name>`).
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on validation/execution error.
pub fn run(name: &str) -> Result<(), Win32Error> {
    let canonical = validate_task_name(name)?;
    #[cfg(target_os = "windows")]
    {
        win_impl::run(&canonical)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = canonical;
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Stops a currently running scheduled task (`schtasks.exe /End /TN <name>`).
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on validation/execution error.
pub fn stop(name: &str) -> Result<(), Win32Error> {
    let canonical = validate_task_name(name)?;
    #[cfg(target_os = "windows")]
    {
        win_impl::stop(&canonical)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = canonical;
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Enables or disables a scheduled task (`schtasks.exe /Change /TN <name> /ENABLE|/DISABLE`).
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on validation/execution error.
pub fn set_enabled(name: &str, enabled: bool) -> Result<(), Win32Error> {
    let canonical = validate_task_name(name)?;
    #[cfg(target_os = "windows")]
    {
        win_impl::set_enabled(&canonical, enabled)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (canonical, enabled);
        Err(Win32Error::UnsupportedPlatform)
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod win_impl {
    use std::fs;
    use std::io::Read as _;
    use std::path::PathBuf;
    use std::process::Command;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::{ScheduledTaskInfo, ScheduledTaskSummary, parse_schtasks_csv, parse_task_xml};
    use crate::win32::Win32Error;

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

    /// Cleanup guard for the private staging directory and the staged
    /// XML file inside it. Armed immediately upon directory creation
    /// (and updated immediately upon file creation, before any write),
    /// so every failure path removes both.
    struct StagingGuard {
        dir: PathBuf,
        file: Option<PathBuf>,
    }

    impl Drop for StagingGuard {
        fn drop(&mut self) {
            if let Some(ref f) = self.file {
                let _ = fs::remove_file(f);
            }
            let _ = fs::remove_dir(&self.dir);
        }
    }

    /// A staged task XML file plus the SAME handle used to write and
    /// verify it, kept open while `schtasks.exe` reads the file. The
    /// handle shares `FILE_SHARE_READ` only (no write, no delete), so
    /// no concurrent process can modify, replace, or delete the file
    /// mid-read, and no close-then-reopen window exists.
    struct StagedXml {
        // Declaration order is drop order: the handle must close
        // before the guard unlinks the file (Windows refuses deleting
        // a file opened without FILE_SHARE_DELETE).
        _handle: std::fs::File,
        _guard: StagingGuard,
        file_path: PathBuf,
    }

    const MAX_COMMAND_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
    const COMMAND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

    fn schtasks_path() -> Result<PathBuf, Win32Error> {
        // Resolve via the OS system directory, never the mutable
        // `SystemRoot` environment variable (script-writable via
        // `vael:env`), which would let same-process code redirect
        // privileged Task Scheduler operations to an arbitrary binary.
        use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
        let mut buf = vec![0u16; 32_768];
        // SAFETY: `buf` is writable for `buf.len()` UTF-16 units.
        let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) };
        if len == 0 || len as usize >= buf.len() {
            return Err(Win32Error::System {
                code: 0,
                message: "GetSystemDirectoryW failed".to_owned(),
            });
        }
        buf.truncate(len as usize);
        let candidate = PathBuf::from(String::from_utf16_lossy(&buf)).join("schtasks.exe");
        if !candidate.is_file() {
            return Err(Win32Error::System {
                code: 0,
                message: "System32\\schtasks.exe not found".to_owned(),
            });
        }
        Ok(candidate)
    }

    fn read_bounded<R: std::io::Read>(mut reader: R) -> Result<Vec<u8>, Win32Error> {
        let mut buf = Vec::new();
        (&mut reader)
            .take((MAX_COMMAND_OUTPUT_BYTES as u64) + 1)
            .read_to_end(&mut buf)
            .map_err(|e| Win32Error::System {
                code: e.raw_os_error().map_or(0, |c| c as u32),
                message: e.to_string(),
            })?;
        if buf.len() > MAX_COMMAND_OUTPUT_BYTES {
            return Err(Win32Error::LimitExceeded(
                "schtasks.exe output exceeded 8 MiB limit".to_owned(),
            ));
        }
        Ok(buf)
    }

    fn run_schtasks(args: &[&str]) -> Result<String, Win32Error> {
        use std::process::Stdio;
        use std::time::Instant;

        let path = schtasks_path()?;
        let mut child = Command::new(path)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| Win32Error::System {
                code: e.raw_os_error().map_or(0, |c| c as u32),
                message: e.to_string(),
            })?;

        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();

        let out_handle = std::thread::spawn(move || match stdout_pipe {
            Some(r) => read_bounded(r),
            None => Ok(Vec::new()),
        });
        let err_handle = std::thread::spawn(move || match stderr_pipe {
            Some(r) => read_bounded(r),
            None => Ok(Vec::new()),
        });

        let deadline = Instant::now() + COMMAND_TIMEOUT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = out_handle.join();
                        let _ = err_handle.join();
                        return Err(Win32Error::Timeout);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_handle.join();
                    let _ = err_handle.join();
                    return Err(Win32Error::System {
                        code: e.raw_os_error().map_or(0, |c| c as u32),
                        message: e.to_string(),
                    });
                }
            }
        };

        let stdout_bytes = out_handle.join().map_err(|_| Win32Error::System {
            code: 0,
            message: "schtasks.exe stdout reader panicked".to_owned(),
        })??;
        let stderr_bytes = err_handle.join().map_err(|_| Win32Error::System {
            code: 0,
            message: "schtasks.exe stderr reader panicked".to_owned(),
        })??;

        if !status.success() {
            let stderr = decode_schtasks_output(&stderr_bytes).trim().to_owned();
            let stdout = decode_schtasks_output(&stdout_bytes).trim().to_owned();
            let detail = if !stderr.is_empty() { stderr } else { stdout };
            let lower = detail.to_ascii_lowercase();
            if lower.contains("access is denied") {
                return Err(Win32Error::AccessDenied);
            }
            if lower.contains("cannot find") || lower.contains("does not exist") {
                return Err(Win32Error::NotFound);
            }
            if lower.contains("already exists") {
                return Err(Win32Error::AlreadyExists);
            }
            return Err(Win32Error::System {
                code: status.code().map_or(1, |c| c as u32),
                message: if detail.is_empty() {
                    "schtasks.exe failed".to_owned()
                } else {
                    detail
                },
            });
        }
        Ok(decode_schtasks_output(&stdout_bytes))
    }

    fn decode_schtasks_output(bytes: &[u8]) -> String {
        // `schtasks.exe /Query /XML` emits UTF-16LE with BOM on some Windows locales.
        if bytes.starts_with(&[0xFF, 0xFE]) && bytes.len() >= 2 {
            let (chunks, _) = bytes[2..].as_chunks::<2>();
            let units: Vec<u16> = chunks.iter().map(|c| u16::from_le_bytes(*c)).collect();
            return String::from_utf16_lossy(&units);
        }
        String::from_utf8_lossy(bytes).into_owned()
    }

    /// RAII owner of an SDDL security descriptor (`LocalFree` on drop).
    struct DescriptorGuard(*mut std::ffi::c_void);

    impl Drop for DescriptorGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: descriptor allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
                unsafe {
                    windows_sys::Win32::Foundation::LocalFree(self.0);
                }
            }
        }
    }

    fn sys_err(message: &str) -> Win32Error {
        Win32Error::System {
            code: std::io::Error::last_os_error()
                .raw_os_error()
                .map_or(0, |c| c as u32),
            message: message.to_owned(),
        }
    }

    /// Builds an owner-only DACL descriptor (`D:P(A;;FA;;;OW)`),
    /// failing closed if it cannot be built.
    fn owner_only_descriptor() -> Result<DescriptorGuard, Win32Error> {
        use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;

        let mut sddl: Vec<u16> = "D:P(A;;FA;;;OW)".encode_utf16().collect();
        sddl.push(0);
        let mut descriptor: *mut std::ffi::c_void = std::ptr::null_mut();
        // SDDL_REVISION_1 = 1.
        // SAFETY: `sddl` is NUL-terminated; `descriptor` receives an
        // owned security descriptor (freed with `LocalFree` by the guard).
        let converted = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &raw mut descriptor,
                std::ptr::null_mut(),
            )
        };
        if converted == 0 || descriptor.is_null() {
            return Err(sys_err(
                "failed to build owner-only DACL for task XML staging",
            ));
        }
        Ok(DescriptorGuard(descriptor))
    }

    fn owner_only_attrs(
        descriptor: &DescriptorGuard,
    ) -> windows_sys::Win32::Security::SECURITY_ATTRIBUTES {
        windows_sys::Win32::Security::SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<windows_sys::Win32::Security::SECURITY_ATTRIBUTES>()
                as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: 0,
        }
    }

    fn wide_nul(path: &std::path::Path) -> Vec<u16> {
        let mut wide: Vec<u16> = path.to_string_lossy().encode_utf16().collect();
        wide.push(0);
        wide
    }

    fn verify_not_reparse_point(path: &std::path::Path) -> Result<(), Win32Error> {
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, GetFileAttributesW,
        };

        let wide = wide_nul(path);
        // SAFETY: `wide` is NUL-terminated UTF-16.
        let attrs = unsafe { GetFileAttributesW(wide.as_ptr()) };
        if attrs == u32::MAX {
            return Err(sys_err("failed to inspect staged task XML path"));
        }
        if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(Win32Error::System {
                code: 0,
                message: "staged task XML path is a reparse point; refusing to use it".to_owned(),
            });
        }
        Ok(())
    }

    /// Resolves the user's trusted LocalAppData directory via
    /// `SHGetKnownFolderPath(FOLDERID_LocalAppData, ...)`.
    ///
    /// The mutable `%LOCALAPPDATA%` / `%TEMP%` environment variables
    /// are deliberately NOT consulted: same-process script code can
    /// rewrite them (`vael:env`) and redirect staging into an
    /// attacker-controlled directory.
    fn local_app_data_dir() -> Result<PathBuf, Win32Error> {
        use std::os::windows::ffi::OsStringExt as _;

        use windows_sys::Win32::System::Com::CoTaskMemFree;
        use windows_sys::Win32::UI::Shell::{
            FOLDERID_LocalAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
        };
        use windows_sys::core::PWSTR;

        struct CoTaskMemGuard(PWSTR);

        impl Drop for CoTaskMemGuard {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    // SAFETY: allocated by `SHGetKnownFolderPath` via `CoTaskMemAlloc`.
                    unsafe { CoTaskMemFree(self.0.cast()) };
                }
            }
        }

        let mut raw: PWSTR = std::ptr::null_mut();
        let folder_id = FOLDERID_LocalAppData;
        // SAFETY: `folder_id` is a valid GUID; `raw` is a valid
        // out-pointer freed by `CoTaskMemGuard`.
        let hr = unsafe {
            SHGetKnownFolderPath(
                &raw const folder_id,
                KF_FLAG_DEFAULT as u32,
                std::ptr::null_mut(),
                &raw mut raw,
            )
        };
        let _guard = CoTaskMemGuard(raw);
        if hr < 0 || raw.is_null() {
            return Err(Win32Error::System {
                code: hr as u32,
                message: "SHGetKnownFolderPath(FOLDERID_LocalAppData) failed".to_owned(),
            });
        }
        let mut len = 0usize;
        // SAFETY: `SHGetKnownFolderPath` guarantees a NUL-terminated
        // UTF-16 string on success.
        while unsafe { *raw.add(len) } != 0 {
            len += 1;
        }
        if len == 0 {
            return Err(Win32Error::System {
                code: 0,
                message: "SHGetKnownFolderPath(FOLDERID_LocalAppData) returned empty path"
                    .to_owned(),
            });
        }
        // SAFETY: `raw` is valid for `len` `u16` elements before the NUL.
        let slice = unsafe { std::slice::from_raw_parts(raw, len) };
        Ok(PathBuf::from(std::ffi::OsString::from_wide(slice)))
    }

    /// Creates a fresh private staging subdirectory under the user's
    /// LocalAppData directory (resolved via
    /// `SHGetKnownFolderPath`, never the mutable `%LOCALAPPDATA%` /
    /// `%TEMP%` environment variables) with an explicit
    /// current-user-only DACL, and verifies it is not a reparse point.
    /// The cleanup guard is armed immediately upon creation.
    fn create_private_staging_dir() -> Result<StagingGuard, Win32Error> {
        use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;

        let base = local_app_data_dir()?;
        let descriptor = owner_only_descriptor()?;
        let attrs = owner_only_attrs(&descriptor);
        let pid = std::process::id();
        for _ in 0..32 {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.subsec_nanos());
            let dir = base.join(format!("vael-task-{pid}-{nanos}-{seq}"));
            let wide = wide_nul(&dir);
            // SAFETY: `wide` is NUL-terminated; `attrs` references the
            // live descriptor for the duration of the call.
            let ok = unsafe { CreateDirectoryW(wide.as_ptr(), &raw const attrs) };
            if ok == 0 {
                // Capture the OS error before anything can clobber it.
                let err = std::io::Error::last_os_error();
                let code = err.raw_os_error().map_or(0, |c| c as u32);
                // ERROR_FILE_EXISTS (80) / ERROR_ALREADY_EXISTS (183): retry.
                if code == 80 || code == 183 {
                    continue;
                }
                return Err(Win32Error::System {
                    code,
                    message: format!("failed to create private task staging directory: {err}"),
                });
            }
            let guard = StagingGuard {
                dir: dir.clone(),
                file: None,
            };
            if let Err(e) = verify_not_reparse_point(&dir) {
                return Err(e);
            }
            return Ok(guard);
        }
        Err(Win32Error::System {
            code: 0,
            message: "failed to allocate private task staging directory".to_owned(),
        })
    }

    /// Creates `path` with `CREATE_NEW` plus an owner-only DACL and
    /// `FILE_FLAG_OPEN_REPARSE_POINT` (so a pre-planted junction at
    /// `path` is opened as-is and then rejected by the caller's
    /// reparse-point check instead of being followed).
    fn create_owner_only_file(
        path: &std::path::Path,
        access: u32,
        share_mode: u32,
        create_new: bool,
    ) -> Result<std::fs::File, Win32Error> {
        use std::os::windows::io::FromRawHandle as _;

        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::Storage::FileSystem::{
            CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OPEN_REPARSE_POINT,
            OPEN_EXISTING,
        };

        let descriptor = owner_only_descriptor()?;
        let attrs = owner_only_attrs(&descriptor);
        let wide_path = wide_nul(path);
        // SAFETY: `wide_path` is NUL-terminated; `attrs` references the
        // live descriptor for the duration of the call.
        let handle = unsafe {
            CreateFileW(
                wide_path.as_ptr(),
                access,
                share_mode,
                &raw const attrs,
                if create_new {
                    CREATE_NEW
                } else {
                    OPEN_EXISTING
                },
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
                std::ptr::null_mut(),
            )
        };
        // Capture the OS error IMMEDIATELY, before the descriptor
        // guard's `LocalFree` (or anything else) can overwrite it.
        let failure = if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            Some(std::io::Error::last_os_error())
        } else {
            None
        };
        drop(descriptor);
        if let Some(err) = failure {
            return Err(Win32Error::System {
                code: u32::try_from(err.raw_os_error().unwrap_or(0)).unwrap_or(0),
                message: format!("failed to create staged task XML file: {err}"),
            });
        }
        // SAFETY: `handle` is a valid file handle owned by the caller now.
        Ok(unsafe { std::fs::File::from_raw_handle(handle as std::os::windows::io::RawHandle) })
    }

    /// Canonical NT final path (`\Device\...`) of an open handle via
    /// `GetFinalPathNameByHandleW`, growing the buffer up to 32K units.
    fn final_path_by_handle(file: &std::fs::File) -> Result<String, Win32Error> {
        use std::os::windows::io::AsRawHandle as _;

        use windows_sys::Win32::Storage::FileSystem::{
            FILE_NAME_NORMALIZED, GetFinalPathNameByHandleW, VOLUME_NAME_NT,
        };

        let flags = FILE_NAME_NORMALIZED | VOLUME_NAME_NT;
        let mut cap = 512u32;
        loop {
            if cap > 32_768 {
                return Err(Win32Error::LimitExceeded(
                    "staged task XML final path exceeds 32K units".to_owned(),
                ));
            }
            let mut buf = vec![0u16; cap as usize];
            // SAFETY: `file` is an open handle; `buf` is writable for
            // `cap` units and not retained by the call.
            let n = unsafe {
                GetFinalPathNameByHandleW(file.as_raw_handle().cast(), buf.as_mut_ptr(), cap, flags)
            };
            if n == 0 {
                return Err(sys_err(
                    "GetFinalPathNameByHandleW failed for staged task XML",
                ));
            }
            if n >= cap {
                cap = n;
                continue;
            }
            return String::from_utf16(&buf[..n as usize]).map_err(|_| Win32Error::System {
                code: 0,
                message: "staged task XML final path is not valid UTF-16".to_owned(),
            });
        }
    }

    /// Opens the staging directory (no-follow semantics) solely to
    /// obtain its canonical final path for handle verification.
    fn open_staging_dir_handle(dir: &std::path::Path) -> Result<std::fs::File, Win32Error> {
        use std::os::windows::io::{FromRawHandle as _, RawHandle};

        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::Storage::FileSystem::{
            CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        };

        let wide = wide_nul(dir);
        // SAFETY: `wide` is NUL-terminated; no security descriptor is
        // supplied, so the existing DACL of our own directory applies.
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            return Err(sys_err("failed to open staged task XML directory"));
        }
        // SAFETY: `handle` is a valid directory handle owned by the caller now.
        Ok(unsafe { std::fs::File::from_raw_handle(handle as RawHandle) })
    }

    /// Verifies the OPEN staged-file handle itself: its canonical
    /// `GetFinalPathNameByHandleW` path must be exactly
    /// `<staging-dir-final-path>\task.xml`, and
    /// `GetFileInformationByHandleEx(FileAttributeTagInfo)` must
    /// report zero reparse points (attributes and reparse tag).
    fn verify_staged_handle(
        file: &std::fs::File,
        staging_dir: &std::path::Path,
    ) -> Result<(), Win32Error> {
        use std::os::windows::io::AsRawHandle as _;

        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FileAttributeTagInfo,
            GetFileInformationByHandleEx,
        };

        let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
        // SAFETY: `file` is an open handle; `tag` is valid writable
        // storage of exactly the structure size for this class.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle().cast(),
                FileAttributeTagInfo,
                (&raw mut tag).cast(),
                u32::try_from(std::mem::size_of::<FILE_ATTRIBUTE_TAG_INFO>()).unwrap_or(u32::MAX),
            )
        };
        if ok == 0 {
            return Err(sys_err(
                "GetFileInformationByHandleEx(FileAttributeTagInfo) failed for staged task XML",
            ));
        }
        if tag.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 || tag.ReparseTag != 0 {
            return Err(Win32Error::System {
                code: 0,
                message: "staged task XML file is a reparse point; refusing to use it".to_owned(),
            });
        }

        let dir_handle = open_staging_dir_handle(staging_dir)?;
        let dir_final = final_path_by_handle(&dir_handle)?;
        let file_final = final_path_by_handle(file)?;
        let mut expected = dir_final.trim_end_matches('\\').to_owned();
        expected.push('\\');
        expected.push_str("task.xml");
        if file_final != expected {
            return Err(Win32Error::System {
                code: 0,
                message:
                    "staged task XML handle does not resolve inside the private staging directory"
                        .to_owned(),
            });
        }
        Ok(())
    }

    fn write_staged_utf16_xml(xml: &str) -> Result<StagedXml, Win32Error> {
        use std::io::{Seek as _, SeekFrom, Write as _};
        use std::os::windows::io::AsRawHandle as _;

        // Arm the cleanup guard immediately upon directory creation.
        let mut staging = create_private_staging_dir()?;
        let path = staging.dir.join("task.xml");
        // Open the staged file ONCE with GENERIC_READ | GENERIC_WRITE
        // and FILE_SHARE_READ only (no write, no delete sharing). This
        // SAME handle is written, flushed, verified, and then kept
        // open across the `schtasks.exe /Create /XML` call — there is
        // no close-then-reopen window in which the file could be
        // modified, replaced, or deleted while schtasks reads it.
        // GENERIC_READ = 0x8000_0000, GENERIC_WRITE = 0x4000_0000,
        // FILE_SHARE_READ = 0x0000_0001.
        let mut handle = create_owner_only_file(&path, 0xC000_0000, 0x0000_0001, true)?;
        // Arm file cleanup BEFORE writing any bytes, so a write
        // failure cannot leak the staged file (Low #13).
        staging.file = Some(path.clone());
        // Write UTF-16LE BOM + UTF-16LE units so `schtasks.exe /Create /XML`
        // accepts both `encoding="UTF-16"` and Unicode text cleanly.
        let mut payload = Vec::with_capacity(2 + xml.len() * 2);
        payload.extend_from_slice(&[0xFF, 0xFE]);
        for u in xml.encode_utf16() {
            payload.extend_from_slice(&u.to_le_bytes());
        }
        handle.write_all(&payload).map_err(|e| Win32Error::System {
            code: e.raw_os_error().map_or(0, |c| c as u32),
            message: e.to_string(),
        })?;
        // Flush to the file system so schtasks.exe (a separate
        // process opening the same file) observes the complete XML.
        // SAFETY: `handle` is a valid open file handle.
        let flushed = unsafe {
            windows_sys::Win32::Storage::FileSystem::FlushFileBuffers(handle.as_raw_handle().cast())
        };
        if flushed == 0 {
            return Err(sys_err("FlushFileBuffers failed for staged task XML"));
        }
        handle
            .seek(SeekFrom::Start(0))
            .map_err(|e| Win32Error::System {
                code: e.raw_os_error().map_or(0, |c| c as u32),
                message: e.to_string(),
            })?;
        verify_not_reparse_point(&staging.dir)?;
        verify_not_reparse_point(&path)?;
        // Verify the opened handle itself (canonical final path
        // inside the private staging dir + zero reparse points)
        // BEFORE handing the path to schtasks.exe.
        verify_staged_handle(&handle, &staging.dir)?;
        drop(payload);
        Ok(StagedXml {
            _guard: staging,
            _handle: handle,
            file_path: path,
        })
    }

    pub(super) fn list() -> Result<Vec<ScheduledTaskSummary>, Win32Error> {
        let out = run_schtasks(&["/Query", "/FO", "CSV", "/NH"])?;
        let parsed = parse_schtasks_csv(&out);
        let data_lines = out
            .lines()
            .filter(|l| {
                let trimmed = l.trim_start();
                !trimmed.is_empty() && !trimmed.starts_with("\"TaskName\"")
            })
            .count();
        if parsed.len() >= super::MAX_LISTED_TASKS && data_lines > super::MAX_LISTED_TASKS {
            return Err(Win32Error::LimitExceeded(format!(
                "scheduled task enumeration exceeds {} entries",
                super::MAX_LISTED_TASKS
            )));
        }
        Ok(parsed)
    }

    pub(super) fn get(canonical_name: &str) -> Result<ScheduledTaskInfo, Win32Error> {
        let xml = run_schtasks(&["/Query", "/TN", canonical_name, "/XML", "ONE"])?;
        parse_task_xml(canonical_name, &xml)
    }

    pub(super) fn register_xml(
        canonical_name: &str,
        xml: &str,
        force: bool,
    ) -> Result<(), Win32Error> {
        let tmp = write_staged_utf16_xml(xml)?;
        let path_str = tmp.file_path.to_str().ok_or_else(|| {
            Win32Error::InvalidArgument("temporary XML path is not valid UTF-8".to_owned())
        })?;
        let mut args = vec!["/Create", "/TN", canonical_name, "/XML", path_str];
        if force {
            args.push("/F");
        }
        let _ = run_schtasks(&args)?;
        Ok(())
    }

    pub(super) fn delete(canonical_name: &str) -> Result<(), Win32Error> {
        let _ = run_schtasks(&["/Delete", "/TN", canonical_name, "/F"])?;
        Ok(())
    }

    pub(super) fn run(canonical_name: &str) -> Result<(), Win32Error> {
        let _ = run_schtasks(&["/Run", "/TN", canonical_name])?;
        Ok(())
    }

    pub(super) fn stop(canonical_name: &str) -> Result<(), Win32Error> {
        let _ = run_schtasks(&["/End", "/TN", canonical_name])?;
        Ok(())
    }

    pub(super) fn set_enabled(canonical_name: &str, enabled: bool) -> Result<(), Win32Error> {
        let flag = if enabled { "/ENABLE" } else { "/DISABLE" };
        let _ = run_schtasks(&["/Change", "/TN", canonical_name, flag])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_task_xml_scopes_user_id_to_principals() {
        let with_both = RegisterTaskOptions {
            name: r"\Vael\LogonBoth".to_owned(),
            command: r"C:\Windows\System32\cmd.exe".to_owned(),
            arguments: None,
            working_dir: None,
            description: None,
            author: None,
            user_id: Some("SYSTEM".to_owned()),
            run_level_highest: true,
            enabled: true,
            trigger: TaskTrigger::AtLogon {
                user_id: Some(r"CONTOSO\trigger-user".to_owned()),
            },
        };
        let xml_both = build_task_xml(&with_both).expect("build xml with both userIds");
        let parsed_both =
            parse_task_xml(r"\Vael\LogonBoth", &xml_both).expect("parse xml with both userIds");
        assert_eq!(parsed_both.user_id.as_deref(), Some("SYSTEM"));
        assert!(parsed_both.run_level_highest);

        let trigger_only = RegisterTaskOptions {
            name: r"\Vael\LogonTriggerOnly".to_owned(),
            command: r"C:\Windows\System32\cmd.exe".to_owned(),
            arguments: None,
            working_dir: None,
            description: None,
            author: None,
            user_id: None,
            run_level_highest: false,
            enabled: true,
            trigger: TaskTrigger::AtLogon {
                user_id: Some(r"CONTOSO\trigger-user".to_owned()),
            },
        };
        let xml_trigger_only =
            build_task_xml(&trigger_only).expect("build xml with trigger userId only");
        let parsed_trigger_only = parse_task_xml(r"\Vael\LogonTriggerOnly", &xml_trigger_only)
            .expect("parse xml with trigger userId only");
        assert_eq!(parsed_trigger_only.user_id, None);
        assert!(!parsed_trigger_only.run_level_highest);
    }

    #[test]
    fn parse_task_xml_ignores_commented_out_tags() {
        // Commented-out values must never override the real ones.
        let xml = r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2">
  <!-- <Principals><UserId>COMMENTED</UserId></Principals> -->
  <Principals>
    <UserId>REALUSER</UserId>
  </Principals>
  <Actions Context="Author">
    <Exec>
      <!-- <Command>evil.exe</Command> -->
      <Command>real.exe</Command>
      <Arguments>--real</Arguments>
    </Exec>
  </Actions>
</Task>"#;
        let parsed = parse_task_xml(r"\Vael\Commented", xml).expect("parse commented xml");
        assert_eq!(parsed.user_id.as_deref(), Some("REALUSER"));
        assert_eq!(parsed.command.as_deref(), Some("real.exe"));
        assert_eq!(parsed.arguments.as_deref(), Some("--real"));
        // Unclosed comments are malformed and rejected.
        let bad = format!("{xml}\n<!-- never closed");
        assert!(parse_task_xml(r"\Vael\Commented", &bad).is_err());
    }

    #[test]
    fn parse_task_xml_ignores_cdata_quoted_tags() {
        // Tags inside CDATA must never be matched as real elements,
        // and a `<!--` sequence INSIDE CDATA is literal text, not a
        // comment opener (single lexical pass, first opener wins).
        let xml = r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2">
  <Principals>
    <![CDATA[<UserId>CDATAUSER</UserId> <!-- not a comment -->]]>
    <UserId>REALUSER</UserId>
  </Principals>
  <Actions Context="Author">
    <Exec>
      <![CDATA[<Command>evil.exe</Command>]]>
      <Command>real.exe</Command>
    </Exec>
  </Actions>
</Task>"#;
        let parsed = parse_task_xml(r"\Vael\Cdata", xml).expect("parse cdata xml");
        assert_eq!(parsed.user_id.as_deref(), Some("REALUSER"));
        assert_eq!(parsed.command.as_deref(), Some("real.exe"));
        // Unclosed CDATA is malformed and rejected.
        let bad = format!("{xml}\n<![CDATA[never closed");
        assert!(parse_task_xml(r"\Vael\Cdata", &bad).is_err());
        // A CDATA section inside a real element still yields its
        // literal text content.
        let inner = r#"<Task version="1.2"><Actions Context="Author"><Exec><Command><![CDATA[C:\bin\svc.exe]]></Command></Exec></Actions></Task>"#;
        let parsed_inner =
            parse_task_xml(r"\Vael\CdataInner", inner).expect("parse inner cdata xml");
        assert_eq!(parsed_inner.command.as_deref(), Some(r"C:\bin\svc.exe"));
    }

    #[test]
    fn parse_task_xml_pi_containing_comment_opener_is_skipped() {
        // A literal `<!--` (and a fake tag) inside a processing
        // instruction is PI text: the PI is skipped wholesale in the
        // single lexical pass, so the real elements win and the XML
        // does not fail as an unclosed comment.
        let xml = r#"<?xml version="1.0"?>
<?vael-pi <!-- <Command>evil.exe</Command> <Principals><UserId>PIUSER</UserId></Principals> <![CDATA[still pi ]]> ?>
<Task version="1.2">
  <Principals><UserId>REALUSER</UserId></Principals>
  <Actions Context="Author"><Exec><Command>real.exe</Command></Exec></Actions>
</Task>"#;
        let parsed = parse_task_xml(r"\Vael\Pi", xml).expect("parse PI xml");
        assert_eq!(parsed.user_id.as_deref(), Some("REALUSER"));
        assert_eq!(parsed.command.as_deref(), Some("real.exe"));
        // Unclosed PI is malformed and rejected.
        let bad = format!("{xml}\n<?vael-pi never closed");
        assert!(parse_task_xml(r"\Vael\Pi", &bad).is_err());
    }

    #[test]
    fn parse_task_xml_comment_or_pi_splice_never_forms_command_tag() {
        // A comment/PI inside an open tag (`<Com<!-- -->mand>`) is
        // malformed XML — strictly rejected, never spliced into a
        // real `<Command>` tag.
        for spliced in [
            "<Com<!-- -->mand>evil</Com<!-- -->mand>",
            "<Com<?pi?>mand>evil</Com<?pi?>mand>",
        ] {
            let xml = format!(
                r#"<?xml version="1.0"?><Task version="1.2"><Actions Context="Author"><Exec>{spliced}</Exec></Actions></Task>"#
            );
            assert!(
                parse_task_xml(r"\Vael\Splice", &xml).is_err(),
                "{spliced} must be rejected as a malformed XML tag"
            );
        }
    }

    #[test]
    fn parse_task_xml_comment_in_content_preserves_exact_text() {
        // Outside tags, a comment is skipped WITHOUT inserting a
        // space: `<Command>a<!-- c -->b</Command>` yields "ab".
        let xml = r#"<?xml version="1.0"?><Task version="1.2"><Actions Context="Author"><Exec><Command>a<!-- c -->b</Command></Exec></Actions></Task>"#;
        let parsed = parse_task_xml(r"\Vael\ExactText", xml).expect("parse exact-text xml");
        assert_eq!(parsed.command.as_deref(), Some("ab"));
        // A comment opener INSIDE an open tag is malformed XML
        // and strictly rejected (even after a valid tag name).
        let bad = r#"<?xml version="1.0"?><Task version="1.2"><Actions Context="Author"><Exec><Command<!-- -->foo>evil</Command></Exec></Actions></Task>"#;
        assert!(parse_task_xml(r"\Vael\ExactText", bad).is_err());
        // Raw `<` inside a QUOTED attribute value is forbidden by
        // XML 1.0 §2.3 — rejected, never treated as plain text.
        let quoted = r#"<?xml version="1.0"?><Task version="1.2"><Actions Context="Author"><Exec><Command data-note="<!--">real.exe</Command></Exec></Actions></Task>"#;
        assert!(
            parse_task_xml(r"\Vael\ExactText", quoted).is_err(),
            "raw < in quoted attribute value must be rejected"
        );
    }

    #[test]
    fn parse_task_xml_raw_lt_in_attribute_value_rejected() {
        // R11-08: `<Tag attr="a<b">` and `attr="a<!--b"` are both
        // malformed XML (raw `<` forbidden in attribute values).
        for snippet in [
            r#"<Tag attr="a<b">x</Tag>"#,
            r#"<Tag attr="a<!--b">x</Tag>"#,
            r#"<Tag attr='a<b'>x</Tag>"#,
        ] {
            let xml = format!(
                r#"<?xml version="1.0"?><Task version="1.2"><Actions Context="Author"><Exec><Command>real.exe</Command></Exec></Actions>{snippet}</Task>"#
            );
            let err = parse_task_xml(r"\Vael\RawLt", &xml)
                .expect_err("raw < inside attribute value must be rejected");
            assert!(
                err.to_string().contains("malformed XML tag"),
                "{snippet} must fail as malformed XML tag, got {err}"
            );
        }
    }

    #[test]
    fn parse_task_xml_many_comments_no_cdata_linear() {
        // Many comments and NO CDATA anywhere: the single-pass
        // scanner stays linear (the old dual-find loop rescanned
        // the tail for a CDATA opener after every comment).
        let mut xml = String::from(r#"<?xml version="1.0"?><Task version="1.2">"#);
        for i in 0..2048 {
            xml.push_str(&format!(
                "<!-- comment {i} <Command>evil{i}.exe</Command> -->"
            ));
        }
        xml.push_str(
            "<Actions Context=\"Author\"><Exec><Command>real.exe</Command></Exec></Actions></Task>",
        );
        let parsed = parse_task_xml(r"\Vael\ManyComments", &xml).expect("parse many comments");
        assert_eq!(parsed.command.as_deref(), Some("real.exe"));
    }
}
