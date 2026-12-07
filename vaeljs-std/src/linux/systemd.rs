//! Pure-Rust systemd `sd_notify` datagram client and fail-closed argv-only
//! `systemctl` unit manager (`vael:linux/systemd`).

use std::collections::BTreeMap;

use super::LinuxError;

/// Maximum accepted systemd unit name length in bytes.
pub const MAX_UNIT_NAME_BYTES: usize = 256;

/// Maximum `sd_notify` datagram payload size (`64 KiB`).
pub const MAX_NOTIFY_BYTES: usize = 64 * 1024;

/// Maximum `systemctl` stdout/stderr bytes read (`8 MiB`).
#[cfg(target_os = "linux")]
const MAX_COMMAND_OUTPUT_BYTES: usize = 8 * 1024 * 1024;

/// Default timeout for `systemctl` commands (`30` seconds).
#[cfg(target_os = "linux")]
const COMMAND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Target systemd manager scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    /// System manager (`--system`).
    System,
    /// User session manager (`--user`).
    User,
}

/// Summary row parsed from `systemctl list-units --plain --no-legend --all`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitSummary {
    /// Unit name (e.g. `"sshd.service"`).
    pub unit: String,
    /// Load state (e.g. `"loaded"`, `"not-found"`, `"masked"`).
    pub load: String,
    /// Active state (e.g. `"active"`, `"inactive"`, `"failed"`).
    pub active: String,
    /// Sub-state (e.g. `"running"`, `"dead"`, `"exited"`).
    pub sub: String,
    /// Unit description text.
    pub description: String,
}

/// Detailed unit status parsed from `systemctl show`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitStatus {
    /// Unit identifier (`Id`).
    pub id: String,
    /// Load state (`LoadState`).
    pub load_state: String,
    /// Active state (`ActiveState`).
    pub active_state: String,
    /// Sub-state (`SubState`).
    pub sub_state: String,
    /// Unit file enablement state (`UnitFileState`) when present.
    pub unit_file_state: Option<String>,
    /// Unit description (`Description`).
    pub description: String,
    /// Main process PID (`MainPID`) when > 0.
    pub main_pid: Option<u32>,
    /// Last unit result (`Result`) when present.
    pub result: Option<String>,
    /// All parsed `Key=Value` properties from `systemctl show`.
    pub properties: BTreeMap<String, String>,
}

/// Validates a systemd unit name (`[A-Za-z0-9:_@.\-]+`, never starting with
/// `'-'` or `'.'`, no `".."`).
///
/// # Errors
///
/// Returns [`LinuxError::InvalidInput`] if validation fails.
pub fn validate_unit_name(name: &str) -> Result<(), LinuxError> {
    if name.is_empty() {
        return Err(LinuxError::InvalidInput("unit name must not be empty"));
    }
    if name.len() > MAX_UNIT_NAME_BYTES {
        return Err(LinuxError::InvalidInput("unit name exceeds max length"));
    }
    if name.starts_with('-') || name.starts_with('.') {
        return Err(LinuxError::InvalidInput(
            "unit name must not start with '-' or '.'",
        ));
    }
    if name.contains("..") {
        return Err(LinuxError::InvalidInput("unit name must not contain '..'"));
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'@' | b'.' | b'-'))
    {
        return Err(LinuxError::InvalidInput(
            "unit name contains disallowed characters",
        ));
    }
    Ok(())
}

/// Parses `WATCHDOG_USEC` and optional `WATCHDOG_PID` environment values for
/// the given `current_pid`.
#[must_use]
pub fn parse_watchdog_usec(
    watchdog_usec: Option<&str>,
    watchdog_pid: Option<&str>,
    current_pid: u32,
) -> Option<u64> {
    if let Some(pid_raw) = watchdog_pid {
        let trimmed = pid_raw.trim();
        if !trimmed.is_empty() {
            let expected_pid = trimmed.parse::<u32>().ok()?;
            if expected_pid != current_pid {
                return None;
            }
        }
    }
    let usec = watchdog_usec?.trim().parse::<u64>().ok()?;
    (usec > 0).then_some(usec)
}

/// Parses `systemctl show` `Key=Value` output into [`UnitStatus`].
#[must_use]
pub fn parse_systemctl_show(text: &str) -> UnitStatus {
    let mut props = BTreeMap::new();
    for line in text.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.is_empty() {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            props.insert(k.to_owned(), v.to_owned());
        }
    }
    let get = |k: &str| props.get(k).cloned().unwrap_or_default();
    let get_opt = |k: &str| {
        props
            .get(k)
            .map(String::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    };
    let main_pid = props
        .get("MainPID")
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|&pid| pid > 0);

    UnitStatus {
        id: get("Id"),
        load_state: get("LoadState"),
        active_state: get("ActiveState"),
        sub_state: get("SubState"),
        unit_file_state: get_opt("UnitFileState"),
        description: get("Description"),
        main_pid,
        result: get_opt("Result"),
        properties: props,
    }
}

/// Parses `systemctl list-units --all --no-pager --plain --no-legend` output.
#[must_use]
pub fn parse_systemctl_list(text: &str) -> Vec<UnitSummary> {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(unit) = parts.next() else {
            continue;
        };
        let Some(load) = parts.next() else {
            continue;
        };
        let Some(active) = parts.next() else {
            continue;
        };
        let Some(sub) = parts.next() else {
            continue;
        };
        let description = parts.collect::<Vec<_>>().join(" ");
        out.push(UnitSummary {
            unit: unit.to_owned(),
            load: load.to_owned(),
            active: active.to_owned(),
            sub: sub.to_owned(),
            description,
        });
    }
    out
}

/// Pure-Rust `sd_notify` datagram helpers over `$NOTIFY_SOCKET`.
pub mod sd_notify {
    use super::{LinuxError, MAX_NOTIFY_BYTES};

    /// Sends a raw `sd_notify` state string (e.g. `"READY=1\nSTATUS=Listening"`)
    /// to an explicit `socket_addr` (filesystem `/...` path or abstract `@...`
    /// Linux socket).
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError::UnsupportedPlatform`] on non-Linux targets,
    /// [`LinuxError::InvalidInput`] for invalid socket address or payload, or
    /// [`LinuxError::System`] on socket send failure.
    pub fn notify_with_socket(socket_addr: &str, state: &str) -> Result<(), LinuxError> {
        if state.is_empty() || state.len() > MAX_NOTIFY_BYTES {
            return Err(LinuxError::InvalidInput(
                "sd_notify state must be non-empty and <= 64 KiB",
            ));
        }
        if state.bytes().any(|b| b == 0) {
            return Err(LinuxError::InvalidInput(
                "sd_notify state must not contain NUL bytes",
            ));
        }
        if socket_addr.is_empty() || socket_addr.bytes().any(|b| b == 0) {
            return Err(LinuxError::InvalidInput("invalid NOTIFY_SOCKET address"));
        }

        #[cfg(target_os = "linux")]
        {
            use std::os::linux::net::SocketAddrExt as _;
            use std::os::unix::net::{SocketAddr, UnixDatagram};
            use std::path::Path;

            let sock = UnixDatagram::unbound().map_err(crate::linux::map_io_error)?;
            if let Some(abstract_name) = socket_addr.strip_prefix('@') {
                if abstract_name.is_empty() {
                    return Err(LinuxError::InvalidInput(
                        "abstract NOTIFY_SOCKET name must not be empty",
                    ));
                }
                let addr = SocketAddr::from_abstract_name(abstract_name.as_bytes())
                    .map_err(|_| LinuxError::InvalidInput("invalid abstract socket name"))?;
                sock.send_to_addr(state.as_bytes(), &addr)
                    .map_err(crate::linux::map_io_error)?;
                Ok(())
            } else if socket_addr.starts_with('/') {
                // `sockaddr_un.sun_path` on Linux is 108 bytes including the trailing NUL.
                if socket_addr.len() >= 108 {
                    return Err(LinuxError::InvalidInput(
                        "NOTIFY_SOCKET filesystem path exceeds sun_path limit",
                    ));
                }
                sock.send_to(state.as_bytes(), Path::new(socket_addr))
                    .map_err(crate::linux::map_io_error)?;
                Ok(())
            } else {
                Err(LinuxError::InvalidInput(
                    "NOTIFY_SOCKET must start with '/' or '@'",
                ))
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = socket_addr;
            Err(LinuxError::UnsupportedPlatform)
        }
    }

    /// Sends an `sd_notify` `state` payload to `$NOTIFY_SOCKET`.
    ///
    /// Returns `Ok(false)` when `$NOTIFY_SOCKET` is unset or empty, or
    /// `Ok(true)` when the datagram was transmitted.
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError::UnsupportedPlatform`] on non-Linux targets, or
    /// [`LinuxError`] if `state` or `$NOTIFY_SOCKET` is invalid or sending fails.
    pub fn notify(state: &str) -> Result<bool, LinuxError> {
        #[cfg(not(target_os = "linux"))]
        {
            let _ = state;
            Err(LinuxError::UnsupportedPlatform)
        }
        #[cfg(target_os = "linux")]
        {
            let Ok(addr) = std::env::var("NOTIFY_SOCKET") else {
                return Ok(false);
            };
            if addr.is_empty() {
                return Ok(false);
            }
            notify_with_socket(&addr, state)?;
            Ok(true)
        }
    }

    /// Sends `"READY=1"` to `$NOTIFY_SOCKET`.
    ///
    /// # Errors
    ///
    /// See [`notify`].
    pub fn ready() -> Result<bool, LinuxError> {
        notify("READY=1")
    }

    /// Sends `"RELOADING=1"` to `$NOTIFY_SOCKET`.
    ///
    /// # Errors
    ///
    /// See [`notify`].
    pub fn reloading() -> Result<bool, LinuxError> {
        notify("RELOADING=1")
    }

    /// Sends `"STOPPING=1"` to `$NOTIFY_SOCKET`.
    ///
    /// # Errors
    ///
    /// See [`notify`].
    pub fn stopping() -> Result<bool, LinuxError> {
        notify("STOPPING=1")
    }

    /// Sends `"STATUS=<msg>"` to `$NOTIFY_SOCKET`.
    ///
    /// # Errors
    ///
    /// Rejects newlines or NUL bytes in `msg`, and propagates [`notify`] errors.
    pub fn status(msg: &str) -> Result<bool, LinuxError> {
        if msg.bytes().any(|b| b == 0 || b == b'\n' || b == b'\r') {
            return Err(LinuxError::InvalidInput(
                "sd_notify status must be single-line without NUL",
            ));
        }
        notify(&format!("STATUS={msg}"))
    }

    /// Sends `"WATCHDOG=1"` to `$NOTIFY_SOCKET`.
    ///
    /// # Errors
    ///
    /// See [`notify`].
    pub fn watchdog() -> Result<bool, LinuxError> {
        notify("WATCHDOG=1")
    }

    /// Reads the systemd watchdog interval in microseconds from
    /// `$WATCHDOG_USEC` (verifying `$WATCHDOG_PID` if set).
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError::UnsupportedPlatform`] on non-Linux targets.
    pub fn watchdog_usec() -> Result<Option<u64>, LinuxError> {
        #[cfg(target_os = "linux")]
        {
            let usec = std::env::var("WATCHDOG_USEC").ok();
            let pid = std::env::var("WATCHDOG_PID").ok();
            Ok(super::parse_watchdog_usec(
                usec.as_deref(),
                pid.as_deref(),
                std::process::id(),
            ))
        }
        #[cfg(not(target_os = "linux"))]
        {
            Err(LinuxError::UnsupportedPlatform)
        }
    }
}

/// Returns `true` when systemd (`systemctl` + `/run/systemd/system`) is
/// available on this Linux host.
#[must_use]
pub fn is_available() -> bool {
    #[cfg(target_os = "linux")]
    {
        linux_impl::is_available()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Fail-closed argv-only `systemctl` unit management helpers.
pub mod units {
    use super::{LinuxError, Scope, UnitStatus, UnitSummary, validate_unit_name};

    /// Lists units in `scope` via `systemctl list-units`.
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError::UnsupportedPlatform`] on non-Linux targets or
    /// [`LinuxError`] on command failure.
    pub fn list(scope: Scope) -> Result<Vec<UnitSummary>, LinuxError> {
        #[cfg(target_os = "linux")]
        {
            super::linux_impl::list(scope)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = scope;
            Err(LinuxError::UnsupportedPlatform)
        }
    }

    /// Returns detailed properties for `unit` via `systemctl show`.
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError::InvalidInput`] on invalid `unit` name or
    /// [`LinuxError`] on command failure.
    pub fn status(scope: Scope, unit: &str) -> Result<UnitStatus, LinuxError> {
        validate_unit_name(unit)?;
        #[cfg(target_os = "linux")]
        {
            super::linux_impl::status(scope, unit)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = scope;
            Err(LinuxError::UnsupportedPlatform)
        }
    }

    /// Checks whether `unit` is currently active (`systemctl is-active --quiet`).
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError`] on invalid `unit` name or execution failure.
    pub fn is_active(scope: Scope, unit: &str) -> Result<bool, LinuxError> {
        validate_unit_name(unit)?;
        #[cfg(target_os = "linux")]
        {
            super::linux_impl::is_active(scope, unit)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = scope;
            Err(LinuxError::UnsupportedPlatform)
        }
    }

    /// Checks whether `unit` is enabled (`systemctl is-enabled --quiet`).
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError`] on invalid `unit` name or execution failure.
    pub fn is_enabled(scope: Scope, unit: &str) -> Result<bool, LinuxError> {
        validate_unit_name(unit)?;
        #[cfg(target_os = "linux")]
        {
            super::linux_impl::is_enabled(scope, unit)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = scope;
            Err(LinuxError::UnsupportedPlatform)
        }
    }

    /// Starts `unit` (`systemctl start`).
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError`] on invalid `unit` name or command failure.
    pub fn start(scope: Scope, unit: &str) -> Result<(), LinuxError> {
        validate_unit_name(unit)?;
        #[cfg(target_os = "linux")]
        {
            super::linux_impl::unit_verb(scope, "start", unit)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = scope;
            Err(LinuxError::UnsupportedPlatform)
        }
    }

    /// Stops `unit` (`systemctl stop`).
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError`] on invalid `unit` name or command failure.
    pub fn stop(scope: Scope, unit: &str) -> Result<(), LinuxError> {
        validate_unit_name(unit)?;
        #[cfg(target_os = "linux")]
        {
            super::linux_impl::unit_verb(scope, "stop", unit)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = scope;
            Err(LinuxError::UnsupportedPlatform)
        }
    }

    /// Restarts `unit` (`systemctl restart`).
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError`] on invalid `unit` name or command failure.
    pub fn restart(scope: Scope, unit: &str) -> Result<(), LinuxError> {
        validate_unit_name(unit)?;
        #[cfg(target_os = "linux")]
        {
            super::linux_impl::unit_verb(scope, "restart", unit)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = scope;
            Err(LinuxError::UnsupportedPlatform)
        }
    }

    /// Reloads `unit` (`systemctl reload`).
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError`] on invalid `unit` name or command failure.
    pub fn reload(scope: Scope, unit: &str) -> Result<(), LinuxError> {
        validate_unit_name(unit)?;
        #[cfg(target_os = "linux")]
        {
            super::linux_impl::unit_verb(scope, "reload", unit)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = scope;
            Err(LinuxError::UnsupportedPlatform)
        }
    }

    /// Enables `unit` (`systemctl enable`).
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError`] on invalid `unit` name or command failure.
    pub fn enable(scope: Scope, unit: &str) -> Result<(), LinuxError> {
        validate_unit_name(unit)?;
        #[cfg(target_os = "linux")]
        {
            super::linux_impl::unit_verb(scope, "enable", unit)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = scope;
            Err(LinuxError::UnsupportedPlatform)
        }
    }

    /// Disables `unit` (`systemctl disable`).
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError`] on invalid `unit` name or command failure.
    pub fn disable(scope: Scope, unit: &str) -> Result<(), LinuxError> {
        validate_unit_name(unit)?;
        #[cfg(target_os = "linux")]
        {
            super::linux_impl::unit_verb(scope, "disable", unit)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = scope;
            Err(LinuxError::UnsupportedPlatform)
        }
    }

    /// Reloads the systemd manager configuration (`systemctl daemon-reload`).
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError`] on command failure.
    pub fn daemon_reload(scope: Scope) -> Result<(), LinuxError> {
        #[cfg(target_os = "linux")]
        {
            super::linux_impl::daemon_reload(scope)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = scope;
            Err(LinuxError::UnsupportedPlatform)
        }
    }
}

pub use sd_notify::{
    notify, notify_with_socket, ready, reloading, status as notify_status, stopping, watchdog,
    watchdog_usec,
};
pub use units::{
    daemon_reload, disable, enable, is_active, is_enabled, list, reload, restart, start,
    status as unit_status, stop,
};

#[cfg(target_os = "linux")]
mod linux_impl {
    use std::io::Read as _;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::time::Instant;

    use super::{
        COMMAND_TIMEOUT, MAX_COMMAND_OUTPUT_BYTES, Scope, UnitStatus, UnitSummary,
        parse_systemctl_list, parse_systemctl_show,
    };
    use crate::linux::LinuxError;

    fn find_systemctl() -> Option<PathBuf> {
        for candidate in ["/usr/bin/systemctl", "/bin/systemctl"] {
            let p = Path::new(candidate);
            if p.is_file() {
                return Some(p.to_path_buf());
            }
        }
        None
    }

    pub(super) fn is_available() -> bool {
        Path::new("/run/systemd/system").is_dir() && find_systemctl().is_some()
    }

    fn read_bounded<R: std::io::Read>(mut reader: R) -> Result<String, LinuxError> {
        let mut buf = Vec::new();
        let mut limited = (&mut reader).take((MAX_COMMAND_OUTPUT_BYTES as u64) + 1);
        limited
            .read_to_end(&mut buf)
            .map_err(crate::linux::map_io_error)?;
        if buf.len() > MAX_COMMAND_OUTPUT_BYTES {
            return Err(LinuxError::LimitExceeded(
                "systemctl output exceeded 8 MiB limit",
            ));
        }
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    struct CmdOutput {
        exit_code: Option<i32>,
        stdout: String,
        stderr: String,
    }

    fn run_systemctl(
        scope: Scope,
        args: &[&str],
        context: &'static str,
    ) -> Result<CmdOutput, LinuxError> {
        let bin = find_systemctl().ok_or(LinuxError::Unavailable("systemctl binary not found"))?;
        let mut cmd = Command::new(bin);
        match scope {
            Scope::System => cmd.arg("--system"),
            Scope::User => cmd.arg("--user"),
        };
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd.spawn().map_err(crate::linux::map_io_error)?;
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
            match child.try_wait().map_err(crate::linux::map_io_error)? {
                Some(status) => break status,
                None => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(LinuxError::Timeout(context));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
        };

        let stdout = out_handle
            .join()
            .map_err(|_| LinuxError::System(std::io::Error::other("stdout reader panicked")))??;
        let stderr = err_handle
            .join()
            .map_err(|_| LinuxError::System(std::io::Error::other("stderr reader panicked")))??;

        Ok(CmdOutput {
            exit_code: status.code(),
            stdout,
            stderr,
        })
    }

    pub(super) fn list(scope: Scope) -> Result<Vec<UnitSummary>, LinuxError> {
        let out = run_systemctl(
            scope,
            &[
                "list-units",
                "--all",
                "--no-pager",
                "--plain",
                "--no-legend",
            ],
            "systemctl list-units",
        )?;
        if out.exit_code != Some(0) {
            return Err(LinuxError::CommandFailed {
                context: "systemctl list-units",
                exit_code: out.exit_code,
            });
        }
        Ok(parse_systemctl_list(&out.stdout))
    }

    pub(super) fn status(scope: Scope, unit: &str) -> Result<UnitStatus, LinuxError> {
        let out = run_systemctl(scope, &["show", "--no-pager", "--", unit], "systemctl show")?;
        if out.exit_code != Some(0) {
            return Err(LinuxError::CommandFailed {
                context: "systemctl show",
                exit_code: out.exit_code,
            });
        }
        let parsed = parse_systemctl_show(&out.stdout);
        if parsed.load_state == "not-found" && parsed.active_state == "inactive" {
            return Err(LinuxError::NotFound);
        }
        Ok(parsed)
    }

    pub(super) fn is_active(scope: Scope, unit: &str) -> Result<bool, LinuxError> {
        let out = run_systemctl(
            scope,
            &["is-active", "--quiet", "--", unit],
            "systemctl is-active",
        )?;
        Ok(out.exit_code == Some(0))
    }

    pub(super) fn is_enabled(scope: Scope, unit: &str) -> Result<bool, LinuxError> {
        let out = run_systemctl(
            scope,
            &["is-enabled", "--quiet", "--", unit],
            "systemctl is-enabled",
        )?;
        if out.exit_code == Some(0) {
            return Ok(true);
        }
        let lower_err = out.stderr.to_ascii_lowercase();
        if lower_err.contains("not found") || lower_err.contains("no such file") {
            return Err(LinuxError::NotFound);
        }
        Ok(false)
    }

    pub(super) fn unit_verb(
        scope: Scope,
        verb: &'static str,
        unit: &str,
    ) -> Result<(), LinuxError> {
        let out = run_systemctl(
            scope,
            &[verb, "--no-ask-password", "--", unit],
            "systemctl unit action",
        )?;
        if out.exit_code == Some(0) {
            Ok(())
        } else {
            let lower_err = out.stderr.to_ascii_lowercase();
            if lower_err.contains("access denied")
                || lower_err.contains("interactive authentication")
            {
                return Err(LinuxError::PermissionDenied(
                    "systemctl authentication denied",
                ));
            }
            if lower_err.contains("not found") || lower_err.contains("not loaded") {
                return Err(LinuxError::NotFound);
            }
            Err(LinuxError::CommandFailed {
                context: "systemctl unit action",
                exit_code: out.exit_code,
            })
        }
    }

    pub(super) fn daemon_reload(scope: Scope) -> Result<(), LinuxError> {
        let out = run_systemctl(
            scope,
            &["daemon-reload", "--no-ask-password"],
            "systemctl daemon-reload",
        )?;
        if out.exit_code == Some(0) {
            Ok(())
        } else {
            Err(LinuxError::CommandFailed {
                context: "systemctl daemon-reload",
                exit_code: out.exit_code,
            })
        }
    }
}
