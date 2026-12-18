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

/// Maximum records retained by [`parse_rcvar`]. Charged BEFORE each
/// record's strings are allocated, so a 4 MiB input cannot expand
/// into a million records / JS objects.
pub const MAX_RCVAR_RECORDS: usize = 4096;

/// Maximum command stdout/stderr bytes read (`4 MiB`).
#[cfg(target_os = "freebsd")]
const MAX_COMMAND_OUTPUT_BYTES: usize = 4 * 1024 * 1024;

/// Default timeout for `service`/`sysrc` invocations (`30` seconds).
pub const DEFAULT_COMMAND_TIMEOUT_MS: u64 = 30_000;

/// Maximum `timeoutMs` accepted by rc verbs (`24` hours). Positive
/// values above this clamp to the ceiling identically everywhere.
pub const MAX_TIMEOUT_MS: u64 = 86_400_000;

/// Per-call options for `rc` action verbs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RcOptions {
    /// Deadline in milliseconds. `None` uses
    /// [`DEFAULT_COMMAND_TIMEOUT_MS`]; `Some(0)` applies the bounded
    /// maximum ceiling of 24 hours (it does not disable the deadline).
    ///
    /// On expiry the child process group is SIGKILLed; the service may
    /// be left in an indeterminate state and callers should re-check
    /// [`status`] afterwards.
    pub timeout_ms: Option<u64>,
}

impl RcOptions {
    // Used by the FreeBSD-only impl; dead on other targets.
    #[cfg_attr(not(target_os = "freebsd"), allow(dead_code))]
    fn timeout_duration(self) -> std::time::Duration {
        // 24-hour ceiling (`MAX_TIMEOUT_MS`): `Some(0)` and any
        // positive value above the ceiling clamp to exactly 24h,
        // identically in std, .d.ts, V8, and Lite.
        match self.timeout_ms {
            None => std::time::Duration::from_millis(DEFAULT_COMMAND_TIMEOUT_MS),
            Some(0) => std::time::Duration::from_millis(MAX_TIMEOUT_MS),
            Some(ms) => std::time::Duration::from_millis(ms.min(MAX_TIMEOUT_MS)),
        }
    }
}

/// Status returned by [`status`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RcServiceStatus {
    /// Service name.
    pub service: String,
    /// `true` if `service <name> status` exited `0`. Note a broken
    /// `status` verb or config error also exits non-zero; distinguish
    /// that from a cleanly stopped service via [`Self::exit_code`].
    pub running: bool,
    /// Exit code of the `service <name> status` invocation when it
    /// exited normally (`None` when terminated by a signal).
    pub exit_code: Option<i32>,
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
        exit_code: Some(exit_code),
        pid,
        output: combined,
    }
}

/// Parses `service <name> rcvar` output into [`RcVarEntry`] records.
///
/// # Errors
///
/// Returns [`FreeBsdError::LimitExceeded`] when the record count
/// would exceed [`MAX_RCVAR_RECORDS`] (charged before each record
/// is allocated).
pub fn parse_rcvar(text: &str) -> Result<Vec<RcVarEntry>, FreeBsdError> {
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
            // Charge the record BEFORE allocating its strings.
            if entries.len() >= MAX_RCVAR_RECORDS {
                return Err(FreeBsdError::LimitExceeded("rcvar records exceed limit"));
            }
            let val = v.trim().trim_matches('"').trim_matches('\'').to_owned();
            entries.push(RcVarEntry {
                name: name.to_owned(),
                value: val,
                default_value: None,
            });
        }
    }
    Ok(entries)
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

/// Checks whether `service` is currently running (`status().running`).
///
/// # Errors
///
/// Returns [`FreeBsdError`] on invalid service name, unsupported
/// platform, or execution failure (including `NotFound`).
pub fn is_active(service: &str) -> Result<bool, FreeBsdError> {
    Ok(status(service)?.running)
}

/// Checks whether `service` is enabled in `rc.conf` (any `*_enable`
/// rcvar equals `"YES"`).
///
/// # Errors
///
/// Returns [`FreeBsdError`] on invalid service name, unsupported
/// platform, or execution failure.
pub fn is_enabled(service: &str) -> Result<bool, FreeBsdError> {
    let vars = rcvar(service)?;
    Ok(vars
        .iter()
        .any(|v| v.name.ends_with("_enable") && v.value == "YES"))
}

/// Starts `service` (`service <name> start`).
///
/// # Errors
///
/// Returns [`FreeBsdError`] on invalid service name, unsupported platform, or
/// command failure.
pub fn start(service: &str) -> Result<(), FreeBsdError> {
    start_with_options(service, RcOptions::default())
}

/// Starts `service` with per-call options (timeout).
/// On timeout the child is SIGKILLed and the service state is
/// uncertain; re-check with [`status`].
///
/// # Errors
///
/// Same as [`start`].
pub fn start_with_options(service: &str, options: RcOptions) -> Result<(), FreeBsdError> {
    validate_service_name(service)?;
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::service_verb(service, "start", options.timeout_duration())
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        let _ = options;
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
    stop_with_options(service, RcOptions::default())
}

/// Stops `service` with per-call options (timeout).
/// On timeout the child is SIGKILLed and the service state is
/// uncertain; re-check with [`status`].
///
/// # Errors
///
/// Same as [`stop`].
pub fn stop_with_options(service: &str, options: RcOptions) -> Result<(), FreeBsdError> {
    validate_service_name(service)?;
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::service_verb(service, "stop", options.timeout_duration())
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        let _ = options;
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
    restart_with_options(service, RcOptions::default())
}

/// Restarts `service` with per-call options (timeout).
/// On timeout the child is SIGKILLed and the service state is
/// uncertain; re-check with [`status`].
///
/// # Errors
///
/// Same as [`restart`].
pub fn restart_with_options(service: &str, options: RcOptions) -> Result<(), FreeBsdError> {
    validate_service_name(service)?;
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::service_verb(service, "restart", options.timeout_duration())
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        let _ = options;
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
    reload_with_options(service, RcOptions::default())
}

/// Reloads `service` with per-call options (timeout).
/// On timeout the child is SIGKILLed and the service state is
/// uncertain; re-check with [`status`].
///
/// # Errors
///
/// Same as [`reload`].
pub fn reload_with_options(service: &str, options: RcOptions) -> Result<(), FreeBsdError> {
    validate_service_name(service)?;
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::service_verb(service, "reload", options.timeout_duration())
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        let _ = options;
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
    enable_with_options(service, RcOptions::default())
}

/// Enables `service` with per-call options (timeout).
/// On timeout the child is SIGKILLed and the service state is
/// uncertain; re-check with [`status`].
///
/// # Errors
///
/// Same as [`enable`].
pub fn enable_with_options(service: &str, options: RcOptions) -> Result<(), FreeBsdError> {
    validate_service_name(service)?;
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::service_verb(service, "enable", options.timeout_duration())
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        let _ = options;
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
    disable_with_options(service, RcOptions::default())
}

/// Disables `service` with per-call options (timeout).
/// On timeout the child is SIGKILLed and the service state is
/// uncertain; re-check with [`status`].
///
/// # Errors
///
/// Same as [`disable`].
pub fn disable_with_options(service: &str, options: RcOptions) -> Result<(), FreeBsdError> {
    validate_service_name(service)?;
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::service_verb(service, "disable", options.timeout_duration())
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        let _ = options;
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

/// Lists available `rc.d` services bounded by an absolute
/// `deadline` computed by the caller before admission.
///
/// # Errors
///
/// Same as [`list`], plus [`FreeBsdError::Timeout`] on deadline expiry.
pub fn list_with_deadline(deadline: std::time::Instant) -> Result<Vec<String>, FreeBsdError> {
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::list_with_deadline(deadline)
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        let _ = deadline;
        Err(FreeBsdError::UnsupportedPlatform)
    }
}

/// Queries `service` status bounded by an absolute `deadline`.
///
/// # Errors
///
/// Same as [`status`], plus [`FreeBsdError::Timeout`] on deadline expiry.
pub fn status_with_deadline(
    service: &str,
    deadline: std::time::Instant,
) -> Result<RcServiceStatus, FreeBsdError> {
    validate_service_name(service)?;
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::status_with_deadline(service, deadline)
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        let _ = deadline;
        Err(FreeBsdError::UnsupportedPlatform)
    }
}

/// Checks whether `service` is running, bounded by `deadline`.
///
/// # Errors
///
/// Same as [`is_active`], plus [`FreeBsdError::Timeout`] on deadline expiry.
pub fn is_active_with_deadline(
    service: &str,
    deadline: std::time::Instant,
) -> Result<bool, FreeBsdError> {
    Ok(status_with_deadline(service, deadline)?.running)
}

/// Checks whether `service` is enabled, bounded by `deadline`.
///
/// # Errors
///
/// Same as [`is_enabled`], plus [`FreeBsdError::Timeout`] on deadline expiry.
pub fn is_enabled_with_deadline(
    service: &str,
    deadline: std::time::Instant,
) -> Result<bool, FreeBsdError> {
    let vars = rcvar_with_deadline(service, deadline)?;
    Ok(vars
        .iter()
        .any(|v| v.name.ends_with("_enable") && v.value == "YES"))
}

/// Queries `rcvar` variables bounded by an absolute `deadline`.
///
/// # Errors
///
/// Same as [`rcvar`], plus [`FreeBsdError::Timeout`] on deadline expiry.
pub fn rcvar_with_deadline(
    service: &str,
    deadline: std::time::Instant,
) -> Result<Vec<RcVarEntry>, FreeBsdError> {
    validate_service_name(service)?;
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::rcvar_with_deadline(service, deadline)
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        let _ = deadline;
        Err(FreeBsdError::UnsupportedPlatform)
    }
}

/// Reads an `rc.conf` variable bounded by an absolute `deadline`.
///
/// # Errors
///
/// Same as [`get_sysrc`], plus [`FreeBsdError::Timeout`] on deadline expiry.
pub fn get_sysrc_with_deadline(
    key: &str,
    deadline: std::time::Instant,
) -> Result<Option<String>, FreeBsdError> {
    validate_rcvar_key(key)?;
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::get_sysrc_with_deadline(key, deadline)
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        let _ = deadline;
        Err(FreeBsdError::UnsupportedPlatform)
    }
}

/// Sets an `rc.conf` variable bounded by an absolute `deadline`.
///
/// # Errors
///
/// Same as [`set_sysrc`], plus [`FreeBsdError::Timeout`] on deadline expiry.
pub fn set_sysrc_with_deadline(
    key: &str,
    value: &str,
    deadline: std::time::Instant,
) -> Result<(), FreeBsdError> {
    validate_rcvar_key(key)?;
    validate_rcvar_value(value)?;
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::set_sysrc_with_deadline(key, value, deadline)
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        let _ = deadline;
        Err(FreeBsdError::UnsupportedPlatform)
    }
}

macro_rules! rc_verb_with_deadline {
    ($name:ident, $verb:literal, $plain:ident) => {
        /// Runs this verb bounded by an absolute `deadline` computed
        /// by the caller before admission; no duration is recomputed
        /// from the remaining time inside the worker.
        ///
        /// # Errors
        ///
        #[doc = concat!("Same as [`", stringify!($plain), "`], plus [`FreeBsdError::Timeout`] on")]
        /// deadline expiry.
        pub fn $name(service: &str, deadline: std::time::Instant) -> Result<(), FreeBsdError> {
            validate_service_name(service)?;
            #[cfg(target_os = "freebsd")]
            {
                freebsd_impl::service_verb_with_deadline(service, $verb, deadline)
            }
            #[cfg(not(target_os = "freebsd"))]
            {
                let _ = deadline;
                Err(FreeBsdError::UnsupportedPlatform)
            }
        }
    };
}

rc_verb_with_deadline!(start_with_deadline, "start", start);
rc_verb_with_deadline!(stop_with_deadline, "stop", stop);
rc_verb_with_deadline!(restart_with_deadline, "restart", restart);
rc_verb_with_deadline!(reload_with_deadline, "reload", reload);
rc_verb_with_deadline!(enable_with_deadline, "enable", enable);
rc_verb_with_deadline!(disable_with_deadline, "disable", disable);

macro_rules! rc_verb_with_deadline_abort {
    ($name:ident, $verb:literal) => {
        /// Abort-aware variant of the corresponding
        /// `*_with_deadline` verb: `abort` (when set) cancels the
        /// admission wait and pre-spawn checks, yielding
        /// [`FreeBsdError::Aborted`] without spawning the child.
        ///
        /// # Errors
        ///
        /// Same as the `*_with_deadline` verb, plus
        /// [`FreeBsdError::Aborted`].
        pub fn $name(
            service: &str,
            deadline: std::time::Instant,
            abort: Option<&std::sync::atomic::AtomicBool>,
        ) -> Result<(), FreeBsdError> {
            validate_service_name(service)?;
            #[cfg(target_os = "freebsd")]
            {
                freebsd_impl::service_verb_with_deadline_abort(service, $verb, deadline, abort)
            }
            #[cfg(not(target_os = "freebsd"))]
            {
                let _ = (deadline, abort);
                Err(FreeBsdError::UnsupportedPlatform)
            }
        }
    };
}

rc_verb_with_deadline_abort!(start_with_deadline_abort, "start");
rc_verb_with_deadline_abort!(stop_with_deadline_abort, "stop");
rc_verb_with_deadline_abort!(restart_with_deadline_abort, "restart");
rc_verb_with_deadline_abort!(reload_with_deadline_abort, "reload");
rc_verb_with_deadline_abort!(enable_with_deadline_abort, "enable");
rc_verb_with_deadline_abort!(disable_with_deadline_abort, "disable");

#[cfg(target_os = "freebsd")]
mod freebsd_impl {
    use std::process::Command;

    use super::{
        MAX_COMMAND_OUTPUT_BYTES, RcServiceStatus, RcVarEntry, parse_rcvar, parse_service_list,
        parse_service_status,
    };
    use crate::freebsd::FreeBsdError;
    use crate::freebsd::process::{
        COMMAND_TIMEOUT, PostExitPolicy, run_command, run_command_with_deadline,
        run_command_with_deadline_abort,
    };

    fn run_bin(
        bin: &str,
        args: &[&str],
        context: &'static str,
        post_exit: PostExitPolicy,
    ) -> Result<(Option<i32>, String, String), FreeBsdError> {
        run_bin_with_timeout(bin, args, context, post_exit, COMMAND_TIMEOUT)
    }

    fn run_bin_with_timeout(
        bin: &str,
        args: &[&str],
        context: &'static str,
        post_exit: PostExitPolicy,
        timeout: std::time::Duration,
    ) -> Result<(Option<i32>, String, String), FreeBsdError> {
        let mut cmd = Command::new(bin);
        // Privileged helpers never inherit the JS-mutable environment.
        cmd.env_clear();
        cmd.env("PATH", "/sbin:/bin:/usr/sbin:/usr/bin");
        cmd.args(args);
        run_command(
            &mut cmd,
            MAX_COMMAND_OUTPUT_BYTES,
            "freebsd service output exceeded 4 MiB",
            timeout,
            context,
            post_exit,
        )
    }

    fn run_bin_with_deadline(
        bin: &str,
        args: &[&str],
        context: &'static str,
        post_exit: PostExitPolicy,
        deadline: std::time::Instant,
    ) -> Result<(Option<i32>, String, String), FreeBsdError> {
        run_bin_with_deadline_abort(bin, args, context, post_exit, deadline, None)
    }

    fn run_bin_with_deadline_abort(
        bin: &str,
        args: &[&str],
        context: &'static str,
        post_exit: PostExitPolicy,
        deadline: std::time::Instant,
        abort: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<(Option<i32>, String, String), FreeBsdError> {
        let mut cmd = Command::new(bin);
        cmd.env_clear();
        cmd.env("PATH", "/sbin:/bin:/usr/sbin:/usr/bin");
        cmd.args(args);
        run_command_with_deadline_abort(
            &mut cmd,
            MAX_COMMAND_OUTPUT_BYTES,
            "freebsd service output exceeded 4 MiB",
            deadline,
            context,
            post_exit,
            abort,
        )
    }

    /// Centralized stderr phrase classification (FREEBSD-15).
    ///
    /// `service`/`sysrc` expose no machine-readable error codes, so
    /// classification relies on English stderr phrases. Keep every
    /// known phrase here so tool wording changes are a one-place fix;
    /// unrecognized failures fall through to `CommandFailed` rather
    /// than being silently reclassified.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ServiceStderrClass {
        NotFound,
        PermissionDenied,
        UnknownVariable,
        Other,
    }

    fn classify_service_stderr(stderr: &str) -> ServiceStderrClass {
        let lower = stderr.to_ascii_lowercase();
        if lower.contains("does not exist in") {
            ServiceStderrClass::NotFound
        } else if lower.contains("permission denied") {
            ServiceStderrClass::PermissionDenied
        } else if lower.contains("unknown variable") {
            ServiceStderrClass::UnknownVariable
        } else {
            ServiceStderrClass::Other
        }
    }

    pub(super) fn list() -> Result<Vec<String>, FreeBsdError> {
        let (code, stdout, _) = run_bin(
            "/usr/sbin/service",
            &["-l"],
            "service -l",
            PostExitPolicy::FailOnLingeringPipes,
        )?;
        if code != Some(0) {
            return Err(FreeBsdError::CommandFailed {
                context: "service -l",
                exit_code: code,
            });
        }
        Ok(parse_service_list(&stdout))
    }

    pub(super) fn status(service: &str) -> Result<RcServiceStatus, FreeBsdError> {
        let (code, stdout, stderr) = run_bin(
            "/usr/sbin/service",
            &[service, "status"],
            "service status",
            PostExitPolicy::FailOnLingeringPipes,
        )?;
        if classify_service_stderr(&stderr) == ServiceStderrClass::NotFound {
            return Err(FreeBsdError::NotFound);
        }
        let mut parsed = parse_service_status(service, code.unwrap_or(-1), &stdout, &stderr);
        // Prefer the real exit code (including `None` for signals) over
        // the parser's `-1` sentinel so callers can distinguish a clean
        // stop from a failed probe.
        parsed.exit_code = code;
        Ok(parsed)
    }

    pub(super) fn list_with_deadline(
        deadline: std::time::Instant,
    ) -> Result<Vec<String>, FreeBsdError> {
        let (code, stdout, _) = run_bin_with_deadline(
            "/usr/sbin/service",
            &["-l"],
            "service -l",
            PostExitPolicy::FailOnLingeringPipes,
            deadline,
        )?;
        if code != Some(0) {
            return Err(FreeBsdError::CommandFailed {
                context: "service -l",
                exit_code: code,
            });
        }
        Ok(parse_service_list(&stdout))
    }

    pub(super) fn status_with_deadline(
        service: &str,
        deadline: std::time::Instant,
    ) -> Result<RcServiceStatus, FreeBsdError> {
        let (code, stdout, stderr) = run_bin_with_deadline(
            "/usr/sbin/service",
            &[service, "status"],
            "service status",
            PostExitPolicy::FailOnLingeringPipes,
            deadline,
        )?;
        if classify_service_stderr(&stderr) == ServiceStderrClass::NotFound {
            return Err(FreeBsdError::NotFound);
        }
        let mut parsed = parse_service_status(service, code.unwrap_or(-1), &stdout, &stderr);
        parsed.exit_code = code;
        Ok(parsed)
    }

    pub(super) fn service_verb(
        service: &str,
        verb: &'static str,
        timeout: std::time::Duration,
    ) -> Result<(), FreeBsdError> {
        service_verb_with_deadline(service, verb, std::time::Instant::now() + timeout)
    }

    pub(super) fn service_verb_with_deadline(
        service: &str,
        verb: &'static str,
        deadline: std::time::Instant,
    ) -> Result<(), FreeBsdError> {
        service_verb_with_deadline_abort(service, verb, deadline, None)
    }

    pub(super) fn service_verb_with_deadline_abort(
        service: &str,
        verb: &'static str,
        deadline: std::time::Instant,
        abort: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<(), FreeBsdError> {
        let (code, _, stderr) = run_bin_with_deadline_abort(
            "/usr/sbin/service",
            &[service, verb],
            "service action",
            PostExitPolicy::CloseLingeringPipes,
            deadline,
            abort,
        )?;
        if code == Some(0) {
            Ok(())
        } else {
            match classify_service_stderr(&stderr) {
                ServiceStderrClass::NotFound => Err(FreeBsdError::NotFound),
                ServiceStderrClass::PermissionDenied => {
                    Err(FreeBsdError::PermissionDenied("service action denied"))
                }
                ServiceStderrClass::UnknownVariable | ServiceStderrClass::Other => {
                    Err(FreeBsdError::CommandFailed {
                        context: "service action",
                        exit_code: code,
                    })
                }
            }
        }
    }

    pub(super) fn rcvar(service: &str) -> Result<Vec<RcVarEntry>, FreeBsdError> {
        let (code, stdout, stderr) = run_bin(
            "/usr/sbin/service",
            &[service, "rcvar"],
            "service rcvar",
            PostExitPolicy::FailOnLingeringPipes,
        )?;
        if code != Some(0) {
            if classify_service_stderr(&stderr) == ServiceStderrClass::NotFound {
                return Err(FreeBsdError::NotFound);
            }
            return Err(FreeBsdError::CommandFailed {
                context: "service rcvar",
                exit_code: code,
            });
        }
        parse_rcvar(&stdout)
    }

    pub(super) fn get_sysrc(key: &str) -> Result<Option<String>, FreeBsdError> {
        let (code, stdout, stderr) = run_bin(
            "/usr/sbin/sysrc",
            &["-n", key],
            "sysrc -n",
            PostExitPolicy::FailOnLingeringPipes,
        )?;
        if code == Some(0) {
            Ok(Some(stdout.trim().to_owned()))
        } else {
            if classify_service_stderr(&stderr) == ServiceStderrClass::UnknownVariable {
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
        let (code, _, stderr) = run_bin(
            "/usr/sbin/sysrc",
            &[&assignment],
            "sysrc set",
            PostExitPolicy::FailOnLingeringPipes,
        )?;
        if code == Some(0) {
            Ok(())
        } else {
            if classify_service_stderr(&stderr) == ServiceStderrClass::PermissionDenied {
                return Err(FreeBsdError::PermissionDenied("sysrc permission denied"));
            }
            Err(FreeBsdError::CommandFailed {
                context: "sysrc set",
                exit_code: code,
            })
        }
    }

    pub(super) fn rcvar_with_deadline(
        service: &str,
        deadline: std::time::Instant,
    ) -> Result<Vec<RcVarEntry>, FreeBsdError> {
        let (code, stdout, stderr) = run_bin_with_deadline(
            "/usr/sbin/service",
            &[service, "rcvar"],
            "service rcvar",
            PostExitPolicy::FailOnLingeringPipes,
            deadline,
        )?;
        if code != Some(0) {
            if classify_service_stderr(&stderr) == ServiceStderrClass::NotFound {
                return Err(FreeBsdError::NotFound);
            }
            return Err(FreeBsdError::CommandFailed {
                context: "service rcvar",
                exit_code: code,
            });
        }
        parse_rcvar(&stdout)
    }

    pub(super) fn get_sysrc_with_deadline(
        key: &str,
        deadline: std::time::Instant,
    ) -> Result<Option<String>, FreeBsdError> {
        let (code, stdout, stderr) = run_bin_with_deadline(
            "/usr/sbin/sysrc",
            &["-n", key],
            "sysrc -n",
            PostExitPolicy::FailOnLingeringPipes,
            deadline,
        )?;
        if code == Some(0) {
            Ok(Some(stdout.trim().to_owned()))
        } else {
            if classify_service_stderr(&stderr) == ServiceStderrClass::UnknownVariable {
                return Ok(None);
            }
            Err(FreeBsdError::CommandFailed {
                context: "sysrc -n",
                exit_code: code,
            })
        }
    }

    pub(super) fn set_sysrc_with_deadline(
        key: &str,
        value: &str,
        deadline: std::time::Instant,
    ) -> Result<(), FreeBsdError> {
        let assignment = format!("{key}={value}");
        let (code, _, stderr) = run_bin_with_deadline(
            "/usr/sbin/sysrc",
            &[&assignment],
            "sysrc set",
            PostExitPolicy::FailOnLingeringPipes,
            deadline,
        )?;
        if code == Some(0) {
            Ok(())
        } else {
            if classify_service_stderr(&stderr) == ServiceStderrClass::PermissionDenied {
                return Err(FreeBsdError::PermissionDenied("sysrc permission denied"));
            }
            Err(FreeBsdError::CommandFailed {
                context: "sysrc set",
                exit_code: code,
            })
        }
    }
}
