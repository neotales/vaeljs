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

/// Parses a Windows Task Scheduler XML definition into [`ScheduledTaskInfo`].
///
/// # Errors
///
/// Returns [`Win32Error::InvalidArgument`] if `xml` exceeds
/// [`MAX_TASK_XML_BYTES`] or does not contain a `<Task` root element.
pub fn parse_task_xml(name: &str, xml: &str) -> Result<ScheduledTaskInfo, Win32Error> {
    let canonical_name = validate_task_name(name)?;
    if xml.len() > MAX_TASK_XML_BYTES {
        return Err(Win32Error::LimitExceeded(
            "task XML exceeds 1 MiB limit".to_owned(),
        ));
    }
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
        raw_xml: xml.to_owned(),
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
mod win_impl {
    use std::fs::{self, OpenOptions};
    use std::io::{Read as _, Write};
    use std::path::PathBuf;
    use std::process::Command;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::{ScheduledTaskInfo, ScheduledTaskSummary, parse_schtasks_csv, parse_task_xml};
    use crate::win32::Win32Error;

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempXmlFile(PathBuf);

    impl Drop for TempXmlFile {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    const MAX_COMMAND_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
    const COMMAND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

    fn schtasks_path() -> Result<PathBuf, Win32Error> {
        let Some(root) = std::env::var_os("SystemRoot") else {
            return Err(Win32Error::System {
                code: 0,
                message: "SystemRoot environment variable is not set".to_owned(),
            });
        };
        let candidate = PathBuf::from(root).join("System32").join("schtasks.exe");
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

    fn write_temp_utf16_xml(xml: &str) -> Result<TempXmlFile, Win32Error> {
        let dir = std::env::temp_dir();
        let pid = std::process::id();
        for _ in 0..32 {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.subsec_nanos());
            let path = dir.join(format!("vael-task-{pid}-{nanos}-{seq}.xml"));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut f) => {
                    // Write UTF-16LE BOM + UTF-16LE units so `schtasks.exe /Create /XML`
                    // accepts both `encoding="UTF-16"` and Unicode text cleanly.
                    let mut payload = Vec::with_capacity(2 + xml.len() * 2);
                    payload.extend_from_slice(&[0xFF, 0xFE]);
                    for u in xml.encode_utf16() {
                        payload.extend_from_slice(&u.to_le_bytes());
                    }
                    f.write_all(&payload).map_err(|e| Win32Error::System {
                        code: e.raw_os_error().map_or(0, |c| c as u32),
                        message: e.to_string(),
                    })?;
                    return Ok(TempXmlFile(path));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(Win32Error::System {
                        code: e.raw_os_error().map_or(0, |c| c as u32),
                        message: e.to_string(),
                    });
                }
            }
        }
        Err(Win32Error::System {
            code: 0,
            message: "failed to allocate temporary task XML file".to_owned(),
        })
    }

    pub(super) fn list() -> Result<Vec<ScheduledTaskSummary>, Win32Error> {
        let out = run_schtasks(&["/Query", "/FO", "CSV", "/NH"])?;
        Ok(parse_schtasks_csv(&out))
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
        let tmp = write_temp_utf16_xml(xml)?;
        let path_str = tmp.0.to_str().ok_or_else(|| {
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
}
