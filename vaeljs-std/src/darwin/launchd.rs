//! macOS `launchd` LaunchAgent / LaunchDaemon management and plist generation
//! (`vael:darwin/launchd`).
//!
//! Invokes `/bin/launchctl` strictly via argv-only `Command::new`, validates
//! labels and paths fail-closed, and renders `launchd` property lists using
//! [`crate::darwin::plist`].

use std::collections::BTreeMap;
use std::path::Path;

use super::DarwinError;
use super::plist::{PlistValue, to_xml};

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
        if trimmed.ends_with('{') {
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

/// Parses `launchctl print <domain>/<label>` output into [`LaunchdStatus`].
#[must_use]
pub fn parse_launchctl_print(label: &str, text: &str) -> LaunchdStatus {
    let mut props = BTreeMap::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.ends_with('{') || trimmed == "}" {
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
    for arg in &spec.program_arguments {
        if arg.bytes().any(|b| b == 0) {
            return Err(DarwinError::InvalidInput(
                "program_arguments must not contain NUL bytes",
            ));
        }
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

    let xml = to_xml(&PlistValue::Dict(dict))
        .map_err(|_| DarwinError::InvalidFormat("failed to serialize launchd plist"))?;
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

    fn map_cmd_err(context: &'static str, out: CmdOutput) -> DarwinError {
        let lower = out.stderr.to_ascii_lowercase();
        if lower.contains("could not find service")
            || lower.contains("no such process")
            || lower.contains("not found")
        {
            return DarwinError::NotFound;
        }
        if lower.contains("operation not permitted") || lower.contains("privileged") {
            return DarwinError::PermissionDenied("launchctl operation not permitted");
        }
        DarwinError::CommandFailed {
            context,
            exit_code: out.exit_code,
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
