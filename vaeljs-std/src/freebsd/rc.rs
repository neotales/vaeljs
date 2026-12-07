//! FreeBSD `rc.d` (`service(8)`) and `sysrc(8)` service management
//! (`vael:freebsd/rc`).
//!
//! Invokes `/usr/sbin/service` and `/usr/sbin/sysrc` strictly via argv-only
//! `Command::new` with a strict `[A-Za-z0-9_\-]+` service-name allowlist.

use super::FreeBsdError;

/// Maximum accepted FreeBSD `rc.d` service name length in bytes.
pub const MAX_SERVICE_NAME_BYTES: usize = 128;

/// Maximum accepted `rcvar` key length in bytes.
pub const MAX_RCVAR_KEY_BYTES: usize = 128;

/// Maximum accepted `rcvar` value length in bytes.
pub const MAX_RCVAR_VALUE_BYTES: usize = 1024;

/// Maximum command stdout/stderr bytes read (`4 MiB`).
#[cfg(target_os = "freebsd")]
const MAX_COMMAND_OUTPUT_BYTES: usize = 4 * 1024 * 1024;

/// Status returned by [`status`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RcServiceStatus {
    /// Service name.
    pub service: String,
    /// `true` if `service <name> status` exited `0`.
    pub running: bool,
    /// Parsed PID when reported (`"is running as pid <N>."`).
    pub pid: Option<u32>,
    /// Combined command output.
    pub output: String,
}

/// Entry parsed from `service <name> rcvar`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RcVarEntry {
    /// Variable name (e.g. `"sshd_enable"`).
    pub name: String,
    /// Configured value (e.g. `"YES"`, `"NO"`).
    pub value: String,
    /// Default value reported in `# (default: "...")` comment when present.
    pub default_value: Option<String>,
}

/// Validates a FreeBSD `rc.d` service name (`[A-Za-z0-9_\-]+`, never starting
/// with `'-'`).
///
/// # Errors
///
/// Returns [`FreeBsdError::InvalidInput`] if validation fails.
pub fn validate_service_name(name: &str) -> Result<(), FreeBsdError> {
    if name.is_empty() {
        return Err(FreeBsdError::InvalidInput("service name must not be empty"));
    }
    if name.len() > MAX_SERVICE_NAME_BYTES {
        return Err(FreeBsdError::InvalidInput(
            "service name exceeds max length",
        ));
    }
    if name.starts_with('-') {
        return Err(FreeBsdError::InvalidInput(
            "service name must not start with '-'",
        ));
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(FreeBsdError::InvalidInput(
            "service name contains disallowed characters",
        ));
    }
    Ok(())
}

/// Validates a FreeBSD `rc.conf` / `sysrc` variable key (`[A-Za-z0-9_]+`).
///
/// # Errors
///
/// Returns [`FreeBsdError::InvalidInput`] if validation fails.
pub fn validate_rcvar_key(key: &str) -> Result<(), FreeBsdError> {
    if key.is_empty() {
        return Err(FreeBsdError::InvalidInput("rcvar key must not be empty"));
    }
    if key.len() > MAX_RCVAR_KEY_BYTES {
        return Err(FreeBsdError::InvalidInput("rcvar key exceeds max length"));
    }
    if !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Err(FreeBsdError::InvalidInput(
            "rcvar key must contain only ASCII alphanumerics and '_'",
        ));
    }
    Ok(())
}

/// Validates a `sysrc` value (no NUL or ASCII control characters).
///
/// # Errors
///
/// Returns [`FreeBsdError::InvalidInput`] if validation fails.
pub fn validate_rcvar_value(value: &str) -> Result<(), FreeBsdError> {
    if value.len() > MAX_RCVAR_VALUE_BYTES {
        return Err(FreeBsdError::InvalidInput("rcvar value exceeds max length"));
    }
    if value.bytes().any(|b| b == 0 || b < 0x20 || b == 0x7f) {
        return Err(FreeBsdError::InvalidInput(
            "rcvar value contains NUL or control characters",
        ));
    }
    Ok(())
}

/// Parses `service -l` output into a list of service names.
#[must_use]
pub fn parse_service_list(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(ToOwned::to_owned)
        .collect()
}

/// Parses `service <name> status` output and exit code into [`RcServiceStatus`].
#[must_use]
pub fn parse_service_status(
    service: &str,
    exit_code: i32,
    stdout: &str,
    stderr: &str,
) -> RcServiceStatus {
    let combined = if stderr.trim().is_empty() {
        stdout.trim().to_owned()
    } else if stdout.trim().is_empty() {
        stderr.trim().to_owned()
    } else {
        format!("{}\n{}", stdout.trim(), stderr.trim())
    };
    let pid = combined.split("as pid ").nth(1).and_then(|rest| {
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        digits.parse::<u32>().ok()
    });
    RcServiceStatus {
        service: service.to_owned(),
        running: exit_code == 0,
        pid,
        output: combined,
    }
}

/// Parses `service <name> rcvar` output into [`RcVarEntry`] records.
#[must_use]
pub fn parse_rcvar(text: &str) -> Vec<RcVarEntry> {
    let mut entries: Vec<RcVarEntry> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(comment) = trimmed.strip_prefix('#') {
            if let Some(idx) = comment.find("(default:")
                && let Some(last) = entries.last_mut()
            {
                let rest = comment[idx + "(default:".len()..].trim();
                let unquoted = rest
                    .trim_end_matches(')')
                    .trim()
                    .trim_matches('"')
                    .trim_matches('\'');
                last.default_value = Some(unquoted.to_owned());
            }
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let name = k.trim();
            if name.is_empty() {
                continue;
            }
            let val = v.trim().trim_matches('"').trim_matches('\'').to_owned();
            entries.push(RcVarEntry {
                name: name.to_owned(),
                value: val,
                default_value: None,
            });
        }
    }
    entries
}

/// Returns `true` when FreeBSD `rc.d` (`service` / `sysrc`) is available on
/// this host.
#[must_use]
pub const fn is_available() -> bool {
    cfg!(target_os = "freebsd")
}

/// Lists available `rc.d` services (`service -l`).
///
/// # Errors
///
/// Returns [`FreeBsdError::UnsupportedPlatform`] on non-FreeBSD targets or
/// [`FreeBsdError`] on command failure.
pub fn list() -> Result<Vec<String>, FreeBsdError> {
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::list()
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        Err(FreeBsdError::UnsupportedPlatform)
    }
}

/// Queries the runtime status of `service` (`service <name> status`).
///
/// # Errors
///
/// Returns [`FreeBsdError`] on invalid service name, unsupported platform, or
/// execution failure.
pub fn status(service: &str) -> Result<RcServiceStatus, FreeBsdError> {
    validate_service_name(service)?;
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::status(service)
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        Err(FreeBsdError::UnsupportedPlatform)
    }
}

/// Starts `service` (`service <name> start`).
///
/// # Errors
///
/// Returns [`FreeBsdError`] on invalid service name, unsupported platform, or
/// command failure.
pub fn start(service: &str) -> Result<(), FreeBsdError> {
    validate_service_name(service)?;
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::service_verb(service, "start")
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        Err(FreeBsdError::UnsupportedPlatform)
    }
}

/// Stops `service` (`service <name> stop`).
///
/// # Errors
///
/// Returns [`FreeBsdError`] on invalid service name, unsupported platform, or
/// command failure.
pub fn stop(service: &str) -> Result<(), FreeBsdError> {
    validate_service_name(service)?;
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::service_verb(service, "stop")
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        Err(FreeBsdError::UnsupportedPlatform)
    }
}

/// Restarts `service` (`service <name> restart`).
///
/// # Errors
///
/// Returns [`FreeBsdError`] on invalid service name, unsupported platform, or
/// command failure.
pub fn restart(service: &str) -> Result<(), FreeBsdError> {
    validate_service_name(service)?;
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::service_verb(service, "restart")
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        Err(FreeBsdError::UnsupportedPlatform)
    }
}

/// Reloads `service` (`service <name> reload`).
///
/// # Errors
///
/// Returns [`FreeBsdError`] on invalid service name, unsupported platform, or
/// command failure.
pub fn reload(service: &str) -> Result<(), FreeBsdError> {
    validate_service_name(service)?;
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::service_verb(service, "reload")
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        Err(FreeBsdError::UnsupportedPlatform)
    }
}

/// Enables `service` in `rc.conf` (`service <name> enable`).
///
/// # Errors
///
/// Returns [`FreeBsdError`] on invalid service name, unsupported platform, or
/// command failure.
pub fn enable(service: &str) -> Result<(), FreeBsdError> {
    validate_service_name(service)?;
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::service_verb(service, "enable")
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        Err(FreeBsdError::UnsupportedPlatform)
    }
}

/// Disables `service` in `rc.conf` (`service <name> disable`).
///
/// # Errors
///
/// Returns [`FreeBsdError`] on invalid service name, unsupported platform, or
/// command failure.
pub fn disable(service: &str) -> Result<(), FreeBsdError> {
    validate_service_name(service)?;
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::service_verb(service, "disable")
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        Err(FreeBsdError::UnsupportedPlatform)
    }
}

/// Queries `rc.conf` variables controlling `service` (`service <name> rcvar`).
///
/// # Errors
///
/// Returns [`FreeBsdError`] on invalid service name, unsupported platform, or
/// command failure.
pub fn rcvar(service: &str) -> Result<Vec<RcVarEntry>, FreeBsdError> {
    validate_service_name(service)?;
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::rcvar(service)
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        Err(FreeBsdError::UnsupportedPlatform)
    }
}

/// Reads an `rc.conf` variable via `sysrc -n <key>`.
///
/// # Errors
///
/// Returns [`FreeBsdError`] on invalid key, unsupported platform, or command
/// failure.
pub fn get_sysrc(key: &str) -> Result<Option<String>, FreeBsdError> {
    validate_rcvar_key(key)?;
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::get_sysrc(key)
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        Err(FreeBsdError::UnsupportedPlatform)
    }
}

/// Sets an `rc.conf` variable via `sysrc <key>=<value>`.
///
/// # Errors
///
/// Returns [`FreeBsdError`] on invalid key/value, unsupported platform, or
/// command failure.
pub fn set_sysrc(key: &str, value: &str) -> Result<(), FreeBsdError> {
    validate_rcvar_key(key)?;
    validate_rcvar_value(value)?;
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::set_sysrc(key, value)
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        Err(FreeBsdError::UnsupportedPlatform)
    }
}

#[cfg(target_os = "freebsd")]
mod freebsd_impl {
    use std::io::Read as _;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use super::{
        MAX_COMMAND_OUTPUT_BYTES, RcServiceStatus, RcVarEntry, parse_rcvar, parse_service_list,
        parse_service_status,
    };
    use crate::freebsd::FreeBsdError;

    const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

    fn read_bounded<R: std::io::Read>(mut reader: R) -> Result<String, FreeBsdError> {
        let mut buf = Vec::new();
        (&mut reader)
            .take((MAX_COMMAND_OUTPUT_BYTES as u64) + 1)
            .read_to_end(&mut buf)?;
        if buf.len() > MAX_COMMAND_OUTPUT_BYTES {
            return Err(FreeBsdError::LimitExceeded(
                "freebsd service output exceeded 4 MiB",
            ));
        }
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    fn run_bin(
        bin: &str,
        args: &[&str],
        context: &'static str,
    ) -> Result<(Option<i32>, String, String), FreeBsdError> {
        let mut cmd = Command::new(bin);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn()?;
        let out_pipe = child.stdout.take();
        let err_pipe = child.stderr.take();
        let out_h = std::thread::spawn(move || match out_pipe {
            Some(r) => read_bounded(r),
            None => Ok(String::new()),
        });
        let err_h = std::thread::spawn(move || match err_pipe {
            Some(r) => read_bounded(r),
            None => Ok(String::new()),
        });
        let deadline = Instant::now() + COMMAND_TIMEOUT;
        let status = loop {
            match child.try_wait()? {
                Some(st) => break st,
                None => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(FreeBsdError::Timeout(context));
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        };
        let stdout = out_h
            .join()
            .map_err(|_| FreeBsdError::System(std::io::Error::other("stdout reader panicked")))??;
        let stderr = err_h
            .join()
            .map_err(|_| FreeBsdError::System(std::io::Error::other("stderr reader panicked")))??;
        Ok((status.code(), stdout, stderr))
    }

    pub(super) fn list() -> Result<Vec<String>, FreeBsdError> {
        let (code, stdout, _) = run_bin("/usr/sbin/service", &["-l"], "service -l")?;
        if code != Some(0) {
            return Err(FreeBsdError::CommandFailed {
                context: "service -l",
                exit_code: code,
            });
        }
        Ok(parse_service_list(&stdout))
    }

    pub(super) fn status(service: &str) -> Result<RcServiceStatus, FreeBsdError> {
        let (code, stdout, stderr) =
            run_bin("/usr/sbin/service", &[service, "status"], "service status")?;
        let lower_err = stderr.to_ascii_lowercase();
        if lower_err.contains("does not exist in") {
            return Err(FreeBsdError::NotFound);
        }
        Ok(parse_service_status(
            service,
            code.unwrap_or(-1),
            &stdout,
            &stderr,
        ))
    }

    pub(super) fn service_verb(service: &str, verb: &'static str) -> Result<(), FreeBsdError> {
        let (code, _, stderr) = run_bin("/usr/sbin/service", &[service, verb], "service action")?;
        if code == Some(0) {
            Ok(())
        } else {
            let lower = stderr.to_ascii_lowercase();
            if lower.contains("does not exist in") {
                return Err(FreeBsdError::NotFound);
            }
            if lower.contains("permission denied") {
                return Err(FreeBsdError::PermissionDenied("service action denied"));
            }
            Err(FreeBsdError::CommandFailed {
                context: "service action",
                exit_code: code,
            })
        }
    }

    pub(super) fn rcvar(service: &str) -> Result<Vec<RcVarEntry>, FreeBsdError> {
        let (code, stdout, stderr) =
            run_bin("/usr/sbin/service", &[service, "rcvar"], "service rcvar")?;
        if code != Some(0) {
            let lower = stderr.to_ascii_lowercase();
            if lower.contains("does not exist in") {
                return Err(FreeBsdError::NotFound);
            }
            return Err(FreeBsdError::CommandFailed {
                context: "service rcvar",
                exit_code: code,
            });
        }
        Ok(parse_rcvar(&stdout))
    }

    pub(super) fn get_sysrc(key: &str) -> Result<Option<String>, FreeBsdError> {
        let (code, stdout, stderr) = run_bin("/usr/sbin/sysrc", &["-n", key], "sysrc -n")?;
        if code == Some(0) {
            Ok(Some(stdout.trim().to_owned()))
        } else {
            let lower = stderr.to_ascii_lowercase();
            if lower.contains("unknown variable") {
                return Ok(None);
            }
            Err(FreeBsdError::CommandFailed {
                context: "sysrc -n",
                exit_code: code,
            })
        }
    }

    pub(super) fn set_sysrc(key: &str, value: &str) -> Result<(), FreeBsdError> {
        let assignment = format!("{key}={value}");
        let (code, _, stderr) = run_bin("/usr/sbin/sysrc", &[&assignment], "sysrc set")?;
        if code == Some(0) {
            Ok(())
        } else {
            let lower = stderr.to_ascii_lowercase();
            if lower.contains("permission denied") {
                return Err(FreeBsdError::PermissionDenied("sysrc permission denied"));
            }
            Err(FreeBsdError::CommandFailed {
                context: "sysrc set",
                exit_code: code,
            })
        }
    }
}
