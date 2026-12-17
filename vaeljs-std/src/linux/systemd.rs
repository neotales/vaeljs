//! Pure-Rust systemd `sd_notify` datagram client and fail-closed argv-only
//! `systemctl` unit manager (`vael:linux/systemd`).

use std::collections::BTreeMap;

use super::LinuxError;

/// Maximum accepted systemd unit name length in bytes.
pub const MAX_UNIT_NAME_BYTES: usize = 256;

/// Maximum `sd_notify` datagram payload size (`64 KiB`).
pub const MAX_NOTIFY_BYTES: usize = 64 * 1024;

/// Maximum entries returned by `systemctl list-units` parsing.
pub const MAX_UNIT_ENTRIES: usize = 16_384;

/// Maximum properties retained by `systemctl show` parsing.
pub const MAX_SHOW_PROPERTIES: usize = 4096;

/// Default timeout for `systemctl` commands (`30` seconds).
pub const DEFAULT_COMMAND_TIMEOUT_MS: u64 = 30_000;

/// Per-call options for `systemctl` invocations.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SystemctlOptions {
    /// Deadline in milliseconds. `None` uses
    /// [`DEFAULT_COMMAND_TIMEOUT_MS`]; `Some(0)` disables the deadline
    /// for the `systemctl` child itself (pipe draining after child
    /// exit remains bounded by a short grace).
    ///
    /// Note: on expiry the `systemctl` client process is killed, which
    /// does **not** cancel a job already queued in PID 1; lifecycle verbs
    /// such as `start` may still complete in the manager.
    pub timeout_ms: Option<u64>,
}

impl SystemctlOptions {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn timeout_duration(self) -> Option<std::time::Duration> {
        match self.timeout_ms {
            None => Some(std::time::Duration::from_millis(DEFAULT_COMMAND_TIMEOUT_MS)),
            Some(0) => None,
            Some(ms) => Some(std::time::Duration::from_millis(ms)),
        }
    }
}

/// Maximum `systemctl` stdout/stderr bytes read (`8 MiB`).
#[cfg(target_os = "linux")]
const MAX_COMMAND_OUTPUT_BYTES: usize = 8 * 1024 * 1024;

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

/// Validates a systemd unit name (`[A-Za-z0-9:_@.\-]+` plus valid
/// `\xHH` escape sequences such as `\x2d` produced by `systemd-escape`,
/// never starting with `'-'` or `'.'`, no `".."` outside escapes).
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
    // A leading valid `\xHH` escape (e.g. `\x2dfoo.service`, the
    // `systemd-escape` encoding of a leading `-`) is allowed; malformed
    // escapes are rejected by the scan below.
    let bytes = name.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            // Only valid `\xHH` escapes (systemd-escape output) are allowed;
            // a trailing or malformed backslash is rejected.
            let valid_escape = i + 3 < bytes.len()
                && bytes[i + 1] == b'x'
                && bytes[i + 2].is_ascii_hexdigit()
                && bytes[i + 3].is_ascii_hexdigit()
                && !(bytes[i + 2] == b'0' && bytes[i + 3] == b'0');
            if !valid_escape {
                return Err(LinuxError::InvalidInput(
                    "unit name contains disallowed characters",
                ));
            }
            i += 4;
            continue;
        }
        if !(b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'@' | b'.' | b'-')) {
            return Err(LinuxError::InvalidInput(
                "unit name contains disallowed characters",
            ));
        }
        // Reject literal ".." path traversal segments (dots produced by
        // `\x2e` escapes are data, not separators, and stay allowed).
        if b == b'.' && i + 1 < bytes.len() && bytes[i + 1] == b'.' {
            return Err(LinuxError::InvalidInput("unit name must not contain '..'"));
        }
        i += 1;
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
///
/// At most [`MAX_SHOW_PROPERTIES`] properties are retained in the
/// `properties` map across *all* properties (typed keys included).
/// Once the cap is reached, later keys are ignored CONSISTENTLY:
/// neither the `properties` map nor any typed struct field is
/// updated by an unstored or duplicate key, so typed fields can
/// never disagree with the retained `properties` map.
#[must_use]
pub fn parse_systemctl_show(text: &str) -> UnitStatus {
    const TYPED_KEYS: [&str; 8] = [
        "Id",
        "LoadState",
        "ActiveState",
        "SubState",
        "UnitFileState",
        "Description",
        "MainPID",
        "Result",
    ];
    let mut props = BTreeMap::new();
    let mut typed = BTreeMap::new();
    for line in text.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.is_empty() {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            // The cap applies to the retained map as a whole, typed
            // keys included. Once the cap is reached every further
            // line is ignored everywhere — new keys are not stored,
            // and duplicate keys (typed or not) do not overwrite
            // either representation — so `properties` and the typed
            // fields always agree on the retained snapshot.
            if props.len() >= MAX_SHOW_PROPERTIES {
                continue;
            }
            if TYPED_KEYS.contains(&k) {
                typed.insert(k.to_owned(), v.to_owned());
            }
            props.insert(k.to_owned(), v.to_owned());
        }
    }
    let get = |k: &str| {
        typed
            .get(k)
            .or_else(|| props.get(k))
            .cloned()
            .unwrap_or_default()
    };
    let get_opt = |k: &str| {
        typed
            .get(k)
            .or_else(|| props.get(k))
            .map(String::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    };
    let main_pid = typed
        .get("MainPID")
        .or_else(|| props.get("MainPID"))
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
///
/// Parsing stops at [`MAX_UNIT_ENTRIES`] entries; callers needing an
/// error on truncation should compare against the raw line count.
#[must_use]
pub fn parse_systemctl_list(text: &str) -> Vec<UnitSummary> {
    let mut out = Vec::new();
    for line in text.lines() {
        if out.len() >= MAX_UNIT_ENTRIES {
            break;
        }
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
#[forbid(unsafe_code)]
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
            // Bounded write: a full receiver queue must never stall sync
            // callers or blocking workers indefinitely.
            sock.set_write_timeout(Some(std::time::Duration::from_secs(2)))
                .map_err(crate::linux::map_io_error)?;
            let map_send_err = |err: std::io::Error| {
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) {
                    LinuxError::Timeout("sd_notify send timed out")
                } else {
                    crate::linux::map_io_error(err)
                }
            };
            if let Some(abstract_name) = socket_addr.strip_prefix('@') {
                if abstract_name.is_empty() {
                    return Err(LinuxError::InvalidInput(
                        "abstract NOTIFY_SOCKET name must not be empty",
                    ));
                }
                let addr = SocketAddr::from_abstract_name(abstract_name.as_bytes())
                    .map_err(|_| LinuxError::InvalidInput("invalid abstract socket name"))?;
                sock.send_to_addr(state.as_bytes(), &addr)
                    .map_err(map_send_err)?;
                Ok(())
            } else if socket_addr.starts_with('/') {
                // `sockaddr_un.sun_path` on Linux is 108 bytes including the trailing NUL.
                if socket_addr.len() >= 108 {
                    return Err(LinuxError::InvalidInput(
                        "NOTIFY_SOCKET filesystem path exceeds sun_path limit",
                    ));
                }
                sock.send_to(state.as_bytes(), Path::new(socket_addr))
                    .map_err(map_send_err)?;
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

    /// Validates an `sd_notify` state payload: one or more
    /// `KEY=VALUE` lines (`KEY` matches `[A-Z][A-Z0-9_]*`) separated by
    /// `\n`, with no other control characters. This prevents untrusted
    /// text interpolated into a `STATUS=...` value from forging extra
    /// keys such as `READY=1` or `MAINPID=...`.
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError::InvalidInput`] if validation fails.
    pub fn validate_notify_state(state: &str) -> Result<(), LinuxError> {
        if state.is_empty() || state.len() > MAX_NOTIFY_BYTES {
            return Err(LinuxError::InvalidInput(
                "sd_notify state must be non-empty and <= 64 KiB",
            ));
        }
        for line in state.split('\n') {
            if line.is_empty() {
                return Err(LinuxError::InvalidInput(
                    "sd_notify state contains an empty line",
                ));
            }
            if line
                .bytes()
                .any(|b| b == 0 || (b < 0x20 && b != b'\t') || b == 0x7f)
            {
                return Err(LinuxError::InvalidInput(
                    "sd_notify state contains control characters",
                ));
            }
            let Some((key, _value)) = line.split_once('=') else {
                return Err(LinuxError::InvalidInput(
                    "sd_notify state lines must be KEY=VALUE",
                ));
            };
            let mut key_bytes = key.bytes();
            let valid_key = matches!(key_bytes.next(), Some(b'A'..=b'Z'))
                && key_bytes.all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
            if !valid_key {
                return Err(LinuxError::InvalidInput(
                    "sd_notify state keys must match [A-Z][A-Z0-9_]*",
                ));
            }
        }
        Ok(())
    }

    /// Sends a single-line validated `sd_notify` `state` payload to
    /// `$NOTIFY_SOCKET`.
    ///
    /// The payload must be exactly one `KEY=VALUE` assignment (see
    /// [`validate_notify_state`]); embedded newlines are rejected so
    /// interpolated text cannot forge extra keys. Use [`notify_raw`]
    /// to send a fully caller-controlled multi-line payload.
    ///
    /// Returns `Ok(false)` when `$NOTIFY_SOCKET` is unset or empty, or
    /// `Ok(true)` when the datagram was transmitted.
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError::UnsupportedPlatform`] on non-Linux targets, or
    /// [`LinuxError`] if `state` or `$NOTIFY_SOCKET` is invalid or sending fails.
    pub fn notify(state: &str) -> Result<bool, LinuxError> {
        // Single assignment only: a newline here would let interpolated
        // text smuggle additional `KEY=VALUE` lines (forged `READY=1`,
        // `WATCHDOG=1`, `MAINPID=...`). Multi-line payloads must use
        // the explicit `notify_raw` escape hatch.
        if state.contains('\n') || state.contains('\r') {
            return Err(LinuxError::InvalidInput(
                "sd_notify state for notify() must be a single KEY=VALUE line; use notify_raw for multi-line payloads",
            ));
        }
        validate_notify_state(state)?;
        notify_validated(state)
    }

    /// Sends a raw `sd_notify` payload without `KEY=VALUE` validation.
    /// Only NUL/length checks apply. Prefer [`notify`] unless the caller
    /// intentionally needs arbitrary multi-line state.
    ///
    /// # Errors
    ///
    /// See [`notify`].
    pub fn notify_raw(state: &str) -> Result<bool, LinuxError> {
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
        notify_validated(state)
    }

    fn notify_validated(state: &str) -> Result<bool, LinuxError> {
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
#[forbid(unsafe_code)]
pub mod units {
    use super::{LinuxError, Scope, SystemctlOptions, UnitStatus, UnitSummary, validate_unit_name};

    /// Lists units in `scope` via `systemctl list-units`.
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError::UnsupportedPlatform`] on non-Linux targets or
    /// [`LinuxError`] on command failure.
    pub fn list(scope: Scope) -> Result<Vec<UnitSummary>, LinuxError> {
        list_with_options(scope, SystemctlOptions::default())
    }

    /// Lists units with per-call options (see [`SystemctlOptions`]).
    ///
    /// # Errors
    ///
    /// Same as [`list`].
    pub fn list_with_options(
        scope: Scope,
        options: SystemctlOptions,
    ) -> Result<Vec<UnitSummary>, LinuxError> {
        #[cfg(target_os = "linux")]
        {
            super::linux_impl::list(scope, options.timeout_duration())
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (scope, options);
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
        status_with_options(scope, unit, SystemctlOptions::default())
    }

    /// Returns detailed properties with per-call options.
    ///
    /// # Errors
    ///
    /// Same as [`status`].
    pub fn status_with_options(
        scope: Scope,
        unit: &str,
        options: SystemctlOptions,
    ) -> Result<UnitStatus, LinuxError> {
        validate_unit_name(unit)?;
        #[cfg(target_os = "linux")]
        {
            super::linux_impl::status(scope, unit, options.timeout_duration())
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (scope, options);
            Err(LinuxError::UnsupportedPlatform)
        }
    }

    /// Checks whether `unit` is currently active (`systemctl is-active --quiet`).
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError`] on invalid `unit` name or execution failure.
    pub fn is_active(scope: Scope, unit: &str) -> Result<bool, LinuxError> {
        is_active_with_options(scope, unit, SystemctlOptions::default())
    }

    /// Checks active state with per-call options. Bus/auth failures are
    /// errors, not `Ok(false)`; only documented exit code 3 is inactive.
    ///
    /// # Errors
    ///
    /// Same as [`is_active`].
    pub fn is_active_with_options(
        scope: Scope,
        unit: &str,
        options: SystemctlOptions,
    ) -> Result<bool, LinuxError> {
        validate_unit_name(unit)?;
        #[cfg(target_os = "linux")]
        {
            super::linux_impl::is_active(scope, unit, options.timeout_duration())
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (scope, options);
            Err(LinuxError::UnsupportedPlatform)
        }
    }

    /// Checks whether `unit` is enabled (`systemctl is-enabled --quiet`).
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError`] on invalid `unit` name or execution failure.
    pub fn is_enabled(scope: Scope, unit: &str) -> Result<bool, LinuxError> {
        is_enabled_with_options(scope, unit, SystemctlOptions::default())
    }

    /// Checks enabled state with per-call options. Bus/auth failures are
    /// errors, not `Ok(false)`.
    ///
    /// # Errors
    ///
    /// Same as [`is_enabled`].
    pub fn is_enabled_with_options(
        scope: Scope,
        unit: &str,
        options: SystemctlOptions,
    ) -> Result<bool, LinuxError> {
        validate_unit_name(unit)?;
        #[cfg(target_os = "linux")]
        {
            super::linux_impl::is_enabled(scope, unit, options.timeout_duration())
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (scope, options);
            Err(LinuxError::UnsupportedPlatform)
        }
    }

    /// Starts `unit` (`systemctl start`).
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError`] on invalid `unit` name or command failure.
    pub fn start(scope: Scope, unit: &str) -> Result<(), LinuxError> {
        start_with_options(scope, unit, SystemctlOptions::default())
    }

    /// Starts `unit` with per-call options. On timeout the `systemctl`
    /// client is killed but the queued manager job is not cancelled.
    ///
    /// # Errors
    ///
    /// Same as [`start`].
    pub fn start_with_options(
        scope: Scope,
        unit: &str,
        options: SystemctlOptions,
    ) -> Result<(), LinuxError> {
        validate_unit_name(unit)?;
        #[cfg(target_os = "linux")]
        {
            super::linux_impl::unit_verb(scope, "start", unit, options.timeout_duration())
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (scope, options);
            Err(LinuxError::UnsupportedPlatform)
        }
    }

    /// Stops `unit` (`systemctl stop`).
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError`] on invalid `unit` name or command failure.
    pub fn stop(scope: Scope, unit: &str) -> Result<(), LinuxError> {
        stop_with_options(scope, unit, SystemctlOptions::default())
    }

    /// Stops `unit` with per-call options. On timeout the `systemctl`
    /// client is killed but the queued manager job is not cancelled.
    ///
    /// # Errors
    ///
    /// Same as [`stop`].
    pub fn stop_with_options(
        scope: Scope,
        unit: &str,
        options: SystemctlOptions,
    ) -> Result<(), LinuxError> {
        validate_unit_name(unit)?;
        #[cfg(target_os = "linux")]
        {
            super::linux_impl::unit_verb(scope, "stop", unit, options.timeout_duration())
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (scope, options);
            Err(LinuxError::UnsupportedPlatform)
        }
    }

    /// Restarts `unit` (`systemctl restart`).
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError`] on invalid `unit` name or command failure.
    pub fn restart(scope: Scope, unit: &str) -> Result<(), LinuxError> {
        restart_with_options(scope, unit, SystemctlOptions::default())
    }

    /// Restarts `unit` with per-call options. On timeout the `systemctl`
    /// client is killed but the queued manager job is not cancelled.
    ///
    /// # Errors
    ///
    /// Same as [`restart`].
    pub fn restart_with_options(
        scope: Scope,
        unit: &str,
        options: SystemctlOptions,
    ) -> Result<(), LinuxError> {
        validate_unit_name(unit)?;
        #[cfg(target_os = "linux")]
        {
            super::linux_impl::unit_verb(scope, "restart", unit, options.timeout_duration())
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (scope, options);
            Err(LinuxError::UnsupportedPlatform)
        }
    }

    /// Reloads `unit` (`systemctl reload`).
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError`] on invalid `unit` name or command failure.
    pub fn reload(scope: Scope, unit: &str) -> Result<(), LinuxError> {
        reload_with_options(scope, unit, SystemctlOptions::default())
    }

    /// Reloads `unit` with per-call options. On timeout the `systemctl`
    /// client is killed but the queued manager job is not cancelled.
    ///
    /// # Errors
    ///
    /// Same as [`reload`].
    pub fn reload_with_options(
        scope: Scope,
        unit: &str,
        options: SystemctlOptions,
    ) -> Result<(), LinuxError> {
        validate_unit_name(unit)?;
        #[cfg(target_os = "linux")]
        {
            super::linux_impl::unit_verb(scope, "reload", unit, options.timeout_duration())
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (scope, options);
            Err(LinuxError::UnsupportedPlatform)
        }
    }

    /// Enables `unit` (`systemctl enable`).
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError`] on invalid `unit` name or command failure.
    pub fn enable(scope: Scope, unit: &str) -> Result<(), LinuxError> {
        enable_with_options(scope, unit, SystemctlOptions::default())
    }

    /// Enables `unit` with per-call options. On timeout the `systemctl`
    /// client is killed but the queued manager job is not cancelled.
    ///
    /// # Errors
    ///
    /// Same as [`enable`].
    pub fn enable_with_options(
        scope: Scope,
        unit: &str,
        options: SystemctlOptions,
    ) -> Result<(), LinuxError> {
        validate_unit_name(unit)?;
        #[cfg(target_os = "linux")]
        {
            super::linux_impl::unit_verb(scope, "enable", unit, options.timeout_duration())
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (scope, options);
            Err(LinuxError::UnsupportedPlatform)
        }
    }

    /// Disables `unit` (`systemctl disable`).
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError`] on invalid `unit` name or command failure.
    pub fn disable(scope: Scope, unit: &str) -> Result<(), LinuxError> {
        disable_with_options(scope, unit, SystemctlOptions::default())
    }

    /// Disables `unit` with per-call options. On timeout the `systemctl`
    /// client is killed but the queued manager job is not cancelled.
    ///
    /// # Errors
    ///
    /// Same as [`disable`].
    pub fn disable_with_options(
        scope: Scope,
        unit: &str,
        options: SystemctlOptions,
    ) -> Result<(), LinuxError> {
        validate_unit_name(unit)?;
        #[cfg(target_os = "linux")]
        {
            super::linux_impl::unit_verb(scope, "disable", unit, options.timeout_duration())
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (scope, options);
            Err(LinuxError::UnsupportedPlatform)
        }
    }

    /// Reloads the systemd manager configuration (`systemctl daemon-reload`).
    ///
    /// # Errors
    ///
    /// Returns [`LinuxError`] on command failure.
    pub fn daemon_reload(scope: Scope) -> Result<(), LinuxError> {
        daemon_reload_with_options(scope, SystemctlOptions::default())
    }

    /// Reloads manager configuration with per-call options.
    ///
    /// # Errors
    ///
    /// Same as [`daemon_reload`].
    pub fn daemon_reload_with_options(
        scope: Scope,
        options: SystemctlOptions,
    ) -> Result<(), LinuxError> {
        #[cfg(target_os = "linux")]
        {
            super::linux_impl::daemon_reload(scope, options.timeout_duration())
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (scope, options);
            Err(LinuxError::UnsupportedPlatform)
        }
    }
}

pub use sd_notify::{
    notify, notify_raw, notify_with_socket, ready, reloading, status as notify_status, stopping,
    validate_notify_state, watchdog, watchdog_usec,
};
pub use units::{
    daemon_reload, daemon_reload_with_options, disable, disable_with_options, enable,
    enable_with_options, is_active, is_active_with_options, is_enabled, is_enabled_with_options,
    list, list_with_options, reload, reload_with_options, restart, restart_with_options, start,
    start_with_options, status as unit_status, status_with_options, stop, stop_with_options,
};

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
mod linux_impl {
    use std::io::Read as _;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::time::Instant;

    use super::{
        MAX_COMMAND_OUTPUT_BYTES, Scope, UnitStatus, UnitSummary, parse_systemctl_list,
        parse_systemctl_show,
    };
    use crate::linux::LinuxError;

    fn is_executable_file(p: &Path) -> bool {
        use std::os::unix::fs::PermissionsExt as _;
        p.is_file()
            && std::fs::metadata(p)
                .map(|m| m.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
    }

    /// Fixed trusted `systemctl` locations. Mutable environment
    /// overrides are deliberately never consulted: a caller able to
    /// write them could otherwise redirect privileged unit management
    /// at an arbitrary binary.
    const TRUSTED_SYSTEMCTL_PATHS: [&str; 5] = [
        "/usr/bin/systemctl",
        "/bin/systemctl",
        "/run/current-system/sw/bin/systemctl",
        "/usr/sbin/systemctl",
        "/sbin/systemctl",
    ];

    fn find_systemctl() -> Option<PathBuf> {
        for candidate in TRUSTED_SYSTEMCTL_PATHS {
            let p = Path::new(candidate);
            // Every candidate is an absolute path in a fixed system
            // directory; additionally require a regular executable file.
            if p.is_absolute() && is_executable_file(p) {
                return Some(p.to_path_buf());
            }
        }
        None
    }

    /// Classifies `systemctl` stderr for bus/auth failures that must not
    /// be reported as a benign "inactive"/"disabled" answer.
    fn systemctl_stderr_error(stderr: &str) -> Option<LinuxError> {
        let lower = stderr.to_ascii_lowercase();
        if lower.contains("access denied")
            || lower.contains("permission denied")
            || lower.contains("interactive authentication")
            || lower.contains("authentication required")
            || lower.contains("not authorized")
            || lower.contains("polkit")
        {
            return Some(LinuxError::PermissionDenied(
                "systemctl authentication denied",
            ));
        }
        if lower.contains("failed to connect to bus")
            || lower.contains("system has not been booted")
            || lower.contains("could not connect")
            || lower.contains("transport endpoint is not connected")
            || lower.contains("connection refused")
            || lower.contains("no such file or directory") && lower.contains("bus")
        {
            return Some(LinuxError::Unavailable("systemd manager is unreachable"));
        }
        None
    }

    /// Returns `true` when `value` is a safe `XDG_RUNTIME_DIR` to
    /// forward to a user-manager `systemctl`: a non-empty absolute
    /// path with no `..` segment, NUL, or control characters.
    fn is_safe_xdg_runtime_dir(value: &str) -> bool {
        !value.is_empty()
            && value.starts_with('/')
            && !value.bytes().any(|b| b == 0 || b.is_ascii_control())
            && !value.split('/').any(|segment| segment == "..")
    }

    /// Returns `Some(value)` only when `value` is a single-transport
    /// `unix:path=<absolute path>` session-bus address safe to
    /// forward. `unixexec:`/`autolaunch:`/`tcp:` transports, address
    /// lists (`,`/`;`), `..` segments, percent-escapes (`%`, which a
    /// downstream decoder could turn into `..` or a NUL truncating
    /// the path — rejected outright rather than decoded), and
    /// control/NUL bytes are all rejected (fail-open default:
    /// systemd falls back to `$XDG_RUNTIME_DIR/bus` when the
    /// variable is omitted).
    fn validated_session_bus_address(value: &str) -> Option<&str> {
        let path = value.strip_prefix("unix:path=")?;
        if path.is_empty()
            || !path.starts_with('/')
            || path.contains(';')
            || path.contains(',')
            || path.contains('%')
            || path.bytes().any(|b| b == 0 || b.is_ascii_control())
            || path.split('/').any(|segment| segment == "..")
        {
            return None;
        }
        Some(value)
    }

    /// Classifies `systemctl is-enabled` output (state word captured
    /// without `--quiet`) into the boolean enabled answer. Documented
    /// state words and exit codes are mapped strictly: unrecognized
    /// output (including bus failures surfacing as exit 1 with no
    /// state word) is an error, never a benign `Ok(false)`.
    fn classify_is_enabled(
        exit_code: Option<i32>,
        stdout: &str,
        stderr: &str,
    ) -> Result<bool, LinuxError> {
        if let Some(err) = systemctl_stderr_error(stderr) {
            return Err(err);
        }
        let state = stdout
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        match state.as_str() {
            "enabled" | "enabled-runtime" | "alias" => {
                return match exit_code {
                    Some(0) => Ok(true),
                    _ => Err(LinuxError::CommandFailed {
                        context: "systemctl is-enabled",
                        exit_code,
                    }),
                };
            }
            "disabled" | "static" | "indirect" | "generated" | "transient" | "masked"
            | "masked-runtime" => {
                return match exit_code {
                    Some(0) | Some(1) => Ok(false),
                    _ => Err(LinuxError::CommandFailed {
                        context: "systemctl is-enabled",
                        exit_code,
                    }),
                };
            }
            "not-found" => return Err(LinuxError::NotFound),
            _ => {}
        }
        if exit_code == Some(4) {
            return Err(LinuxError::NotFound);
        }
        let lower_err = stderr.to_ascii_lowercase();
        if lower_err.contains("not found") || lower_err.contains("no such file") {
            return Err(LinuxError::NotFound);
        }
        Err(LinuxError::CommandFailed {
            context: "systemctl is-enabled",
            exit_code,
        })
    }

    pub(super) fn is_available() -> bool {
        Path::new("/run/systemd/system").is_dir() && find_systemctl().is_some()
    }

    /// Grace for draining pipes after the direct child exits when the
    /// caller disabled the overall deadline (`timeoutMs: Some(0)`), so a
    /// descendant holding a pipe open cannot stall the caller forever.
    const POST_EXIT_DRAIN_GRACE: std::time::Duration = std::time::Duration::from_secs(2);
    const REAP_GRACE: std::time::Duration = std::time::Duration::from_millis(500);
    const READ_CHUNK_BYTES: usize = 8192;

    #[allow(unsafe_code)]
    fn set_nonblocking(fd: std::os::fd::RawFd) -> std::io::Result<()> {
        // SAFETY: `fd` is an open pipe descriptor owned by the child handle.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: same live descriptor; `flags | O_NONBLOCK` is valid flags.
        let rc = unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) };
        if rc < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    /// Kills the child's whole process group (`process_group(0)` at
    /// spawn makes the child id the group id).
    #[allow(unsafe_code)]
    fn kill_process_group(child: &std::process::Child) {
        // SAFETY: `child.id()` is the process-group id established by
        // `process_group(0)`; `killpg` only signals that group.
        unsafe {
            libc::killpg(child.id() as libc::pid_t, libc::SIGKILL);
        }
    }

    /// Whether a `try_wait()` error proves the child was already
    /// reaped and its handle may be discarded: ONLY `ECHILD`
    /// (already reaped / no longer owned). `EINTR` and every other
    /// (retryable) error RETAIN the child so a zombie is never
    /// leaked by discarding the handle on a transient failure.
    fn try_wait_error_discards(err: &std::io::Error) -> bool {
        err.raw_os_error() == Some(libc::ECHILD)
    }

    /// `true` while `child` must be retained (still running, or a
    /// retryable `try_wait()` error); `false` only for an exited
    /// child or an `ECHILD`-discardable error.
    fn child_still_unreaped(child: &mut std::process::Child) -> bool {
        match child.try_wait() {
            Ok(Some(_)) => false,
            Ok(None) => true,
            Err(err) if try_wait_error_discards(&err) => false,
            Err(_) => true,
        }
    }

    /// Distinct outcome of a bounded synchronous reap attempt, so
    /// an `ECHILD` loss of ownership is never mistaken for a
    /// still-running child that must be queued for the reaper.
    enum ReapOutcome {
        /// The child exited and was reaped within the grace; the
        /// payload is its exit status.
        Reaped(std::process::ExitStatus),
        /// `try_wait()` failed with `ECHILD`: the child was already
        /// reaped elsewhere, ownership is lost, and the handle must
        /// be discarded WITHOUT enqueueing a non-waitable child.
        LostOwnershipEchild,
        /// The grace expired (or only retryable `try_wait()` errors
        /// occurred): the child is still owned by this process and
        /// must be handed to the background reaper, never dropped.
        StillAlive(std::process::Child),
    }

    fn reap_bounded(mut child: std::process::Child, grace: std::time::Duration) -> ReapOutcome {
        let deadline = Instant::now() + grace;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return ReapOutcome::Reaped(status),
                Ok(None) => {
                    if Instant::now() >= deadline {
                        return ReapOutcome::StillAlive(child);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                Err(err) if try_wait_error_discards(&err) => {
                    return ReapOutcome::LostOwnershipEchild;
                }
                Err(_) => {
                    // Retryable (e.g. `EINTR`): RETAIN the child —
                    // keep polling until the grace deadline, then
                    // return `StillAlive` so the caller queues it
                    // for the background reaper instead of dropping
                    // it.
                    if Instant::now() >= deadline {
                        return ReapOutcome::StillAlive(child);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
            }
        }
    }

    /// Queue of SIGKILLed children that outlived the bounded
    /// synchronous reap grace, drained by ONE persistent dedicated
    /// background reaper thread. The caller thread NEVER falls back
    /// to unbounded `Child::wait()` after a deadline: ownership
    /// moves into this queue and only the reaper thread `try_wait`s
    /// it to completion — an unreaped `Child` is NEVER dropped.
    /// Admission is gated BEFORE spawn (see
    /// `acquire_reaper_admission`): an atomic RAII
    /// [`ReaperAdmissionGuard`] reservation is taken under the
    /// queue mutex, so `queue.len() + reserved_in_flight` NEVER
    /// exceeds [`MAX_REAPER_QUEUE`] — concurrent callers cannot
    /// oversubscribe the queue. Every in-flight spawned command
    /// holds one reservation; on timeout the guard converts
    /// directly into the queued entry under the same mutex
    /// (`reserved_in_flight -= 1; queue.push_back(child)`), and on
    /// clean exit its `Drop` releases the reservation. Enqueue
    /// NEVER drops a child or blocks on `oldest.wait()`.
    const MAX_REAPER_QUEUE: usize = 64;

    /// Reaper queue state behind ONE mutex: the queued unreaped
    /// children, the RAII in-flight reservations
    /// (`reserved_in_flight`), and whether the persistent reaper
    /// thread is running. Keeping the reservation count inside
    /// this mutex makes admission + conversion atomic.
    struct ReapQueueState {
        queue: std::collections::VecDeque<std::process::Child>,
        reserved_in_flight: usize,
        reaper_running: bool,
        /// Test-only shutdown flag, guarded by this state's mutex
        /// (the same mutex the condvar waits on) so `shutdown_and_join`
        /// cannot set it between the worker's check and its
        /// `condvar.wait(state)` — no lost wakeup.
        #[cfg(test)]
        shutdown: bool,
    }

    /// RAII reaper-admission reservation: incremented atomically
    /// under the queue mutex at acquisition, released on `Drop`
    /// (clean exit), or converted into a queued entry on timeout
    /// via [`ReaperAdmissionGuard::into_queued_child`].
    struct ReaperAdmissionGuard {
        controller: ReaperController,
        active: bool,
    }

    impl ReaperAdmissionGuard {
        /// Converts this reservation directly into a queued entry
        /// under the SAME queue mutex (`reserved_in_flight -= 1;
        /// queue.push_back(child)`), strictly preserving
        /// `queue.len() + reserved_in_flight <= MAX_REAPER_QUEUE`
        /// at every instant. Exited queued children are swept
        /// first (only `ECHILD` discards a handle).
        fn into_queued_child(mut self, child: std::process::Child) {
            let needs_spawn = {
                let mut state = self
                    .controller
                    .reap_queue()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state.queue.retain_mut(child_still_unreaped);
                state.reserved_in_flight = state.reserved_in_flight.saturating_sub(1);
                self.active = false;
                state.queue.push_back(child);
                !state.reaper_running
            };
            self.controller.inner.condvar.notify_all();
            if needs_spawn {
                self.controller.ensure_reaper_thread();
            }
        }
    }

    impl Drop for ReaperAdmissionGuard {
        fn drop(&mut self) {
            if !self.active {
                return;
            }
            self.active = false;
            let needs_spawn = {
                let mut state = self
                    .controller
                    .reap_queue()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state.reserved_in_flight = state.reserved_in_flight.saturating_sub(1);
                !state.reaper_running && !state.queue.is_empty()
            };
            // Retry spawning the reaper on every guard drop while
            // queued children remain (e.g. after a transient
            // spawn failure left `reaper_running == false`).
            if needs_spawn {
                self.controller.ensure_reaper_thread();
            }
        }
    }

    /// Owns ALL reaper state: the queue mutex, the condvar signaled
    /// when a child is enqueued (the reaper thread blocks on it with
    /// ZERO wakeups/sec while the queue is empty), and the spawn
    /// lock serializing reaper-thread spawn attempts so the single
    /// persistent reaper starts exactly once. Production code uses
    /// the process-wide `REAPER` instance; the spawn-failure unit
    /// test constructs a fresh `ReaperController::new()` so it never
    /// depends on whether an earlier test in the same process
    /// already started the global reaper thread. The inner state is
    /// behind an `Arc` so the (never-exiting) reaper thread and
    /// every [`ReaperAdmissionGuard`] can own a clone.
    #[derive(Clone)]
    struct ReaperController {
        inner: std::sync::Arc<ReaperControllerInner>,
    }

    struct ReaperControllerInner {
        queue: std::sync::Mutex<ReapQueueState>,
        /// Signaled when a child is enqueued.
        condvar: std::sync::Condvar,
        /// Serializes reaper-thread spawn attempts.
        spawn_lock: std::sync::Mutex<()>,
        #[cfg(test)]
        force_spawn_failure: std::sync::atomic::AtomicBool,
        /// Test-only join handle for the worker thread, so tests can
        /// join it instead of leaving a detached thread behind.
        #[cfg(test)]
        worker_handle: std::sync::Mutex<Option<std::thread::JoinHandle<()>>>,
    }

    impl ReaperController {
        fn new() -> Self {
            Self {
                inner: std::sync::Arc::new(ReaperControllerInner {
                    queue: std::sync::Mutex::new(ReapQueueState {
                        queue: std::collections::VecDeque::new(),
                        reserved_in_flight: 0,
                        reaper_running: false,
                        #[cfg(test)]
                        shutdown: false,
                    }),
                    condvar: std::sync::Condvar::new(),
                    spawn_lock: std::sync::Mutex::new(()),
                    #[cfg(test)]
                    force_spawn_failure: std::sync::atomic::AtomicBool::new(false),
                    #[cfg(test)]
                    worker_handle: std::sync::Mutex::new(None),
                }),
            }
        }

        fn reap_queue(&self) -> &std::sync::Mutex<ReapQueueState> {
            &self.inner.queue
        }

        /// Arms a one-shot forced spawn failure on THIS controller
        /// (consumed by the next spawn attempt on it).
        #[cfg(test)]
        fn set_force_reaper_spawn_failure(&self) {
            self.inner
                .force_spawn_failure
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }

        /// Number of still-unreaped children currently queued.
        #[cfg(test)]
        fn reaper_queue_len(&self) -> usize {
            self.reap_queue()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .queue
                .len()
        }

        /// Number of in-flight admission reservations currently held.
        #[cfg(test)]
        fn reaper_reserved_in_flight(&self) -> usize {
            self.reap_queue()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .reserved_in_flight
        }

        /// Test-only clean shutdown for an isolated controller:
        /// sets the shutdown flag under the queue mutex (the same
        /// mutex the condvar waits on), wakes the worker via the
        /// condvar, and joins it. Setting the flag under that mutex
        /// means the worker either observes `shutdown` before it
        /// waits, or is already blocked in `condvar.wait` and is
        /// woken by the `notify_all` — no lost wakeup. Callers must
        /// drain/kill any remaining test children first — the worker
        /// only exits once its queue is empty, so it never drops an
        /// unreaped `Child`. Idempotent and a no-op when no worker
        /// was ever spawned.
        #[cfg(test)]
        fn shutdown_and_join(&self) {
            {
                let mut state = self
                    .reap_queue()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state.shutdown = true;
                self.inner.condvar.notify_all();
            }
            let handle = self
                .inner
                .worker_handle
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take();
            if let Some(handle) = handle {
                let _ = handle.join();
            }
            let mut state = self
                .reap_queue()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.reaper_running = false;
        }
    }

    /// Process-wide production reaper controller.
    static REAPER: std::sync::OnceLock<ReaperController> = std::sync::OnceLock::new();

    fn reaper() -> &'static ReaperController {
        REAPER.get_or_init(ReaperController::new)
    }

    /// Attempts to spawn the single persistent reaper thread under
    /// this controller's spawn lock, returning `true` iff live
    /// when this returns. With `force_even_if_queue_empty == false`
    /// the spawn is LAZY: an empty queue returns `false` without
    /// attempting a spawn. With `true` (admission) the thread is
    /// spawned even for an empty queue, so a successful admission
    /// guarantees a live condvar-waiting reaper owner exists BEFORE
    /// any child is spawned. `reaper_running` is set ONLY after
    /// `thread::Builder::spawn` succeeds, while the spawn lock is
    /// still held: concurrent acquirers either observe the flag
    /// after a real spawn, or block on the spawn lock and then
    /// re-check the flag — never an optimistic `true` for a thread
    /// that does not exist yet.
    impl ReaperController {
        fn ensure_reaper_thread_inner(&self, force_even_if_queue_empty: bool) -> bool {
            let _spawn_guard = self
                .inner
                .spawn_lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            {
                let state = self
                    .reap_queue()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if state.reaper_running {
                    return true;
                }
                #[cfg(test)]
                if state.shutdown {
                    return false;
                }
                if !force_even_if_queue_empty && state.queue.is_empty() {
                    return false;
                }
            }
            #[cfg(test)]
            let forced_failure = self
                .inner
                .force_spawn_failure
                .swap(false, std::sync::atomic::Ordering::SeqCst);
            #[cfg(not(test))]
            let forced_failure = false;
            let spawned = if forced_failure {
                Err(std::io::Error::other("forced reaper spawn failure"))
            } else {
                std::thread::Builder::new()
                    .name("vael-systemd-reaper".to_owned())
                    .spawn({
                        let thread_controller = self.clone();
                        move || {
                            let controller = thread_controller;
                            loop {
                                let mut state = controller
                                    .reap_queue()
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                                // Test-only shutdown: checked while
                                // holding the queue mutex, right
                                // before the condvar wait below, and
                                // `shutdown_and_join` sets the flag
                                // under that same mutex — so the flag
                                // cannot flip between this check and
                                // the wait (no lost wakeup). Exit only
                                // once the queue is empty, so no queued
                                // child is ever dropped unreaped.
                                #[cfg(test)]
                                if state.shutdown && state.queue.is_empty() {
                                    state.reaper_running = false;
                                    break;
                                }
                                #[cfg(test)]
                                let wait_when_empty = state.queue.is_empty() && !state.shutdown;
                                #[cfg(not(test))]
                                let wait_when_empty = state.queue.is_empty();
                                if wait_when_empty {
                                    // Idle: block cleanly with ZERO wakeups/sec
                                    // until an enqueue signals the condvar.
                                    let _guard = controller
                                        .inner
                                        .condvar
                                        .wait(state)
                                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                                    continue;
                                }
                                // Retain on still-running and on retryable
                                // `try_wait` errors; discard only exited or
                                // `ECHILD` handles (see `child_still_unreaped`).
                                state.queue.retain_mut(child_still_unreaped);
                                if state.queue.is_empty() {
                                    drop(state);
                                    continue;
                                }
                                // Still-running (D-state) children: bounded
                                // 20ms condvar wait, then sweep again. Enqueues
                                // notify and wake this early.
                                let (guard, _) = controller
                                    .inner
                                    .condvar
                                    .wait_timeout(state, std::time::Duration::from_millis(20))
                                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                                drop(guard);
                            }
                        }
                    })
            };
            match spawned {
                Ok(handle) => {
                    // Test-only: keep the handle so tests can join
                    // the worker on shutdown (zero production cost —
                    // the handle is dropped/detached in production).
                    #[cfg(test)]
                    {
                        *self
                            .inner
                            .worker_handle
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(handle);
                    }
                    #[cfg(not(test))]
                    {
                        // Detach: dropping the handle leaves the
                        // production thread running.
                        drop(handle);
                    }
                    // Thread creation succeeded: only NOW publish
                    // `reaper_running = true` (still under the spawn
                    // lock), so any observer of the flag is guaranteed
                    // a live thread. In production the detached thread
                    // blocks on `condvar` while the queue is empty and
                    // never exits.
                    let mut state = self
                        .reap_queue()
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    state.reaper_running = true;
                    true
                }
                Err(_) => {
                    // Thread creation failed (resource exhaustion): do
                    // NOT leave `reaper_running = true`. Reset it under
                    // the queue mutex, run one brief local non-blocking
                    // `try_wait` sweep (reaping already-exited children
                    // right away), and let every subsequent guard drop /
                    // admission check retry the spawn while the queue is
                    // non-empty. Queued children stay queued (never
                    // dropped, never waited on the caller).
                    {
                        let mut state = self
                            .reap_queue()
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        state.reaper_running = false;
                    }
                    let _ = self.drain_reap_queue_sync();
                    false
                }
            }
        }

        /// Lazily ensures the reaper thread is running when the queue
        /// is non-empty (used on enqueue / guard drop, where a child
        /// is already queued). Admission uses
        /// `ensure_reaper_thread_for_admission` instead, which spawns
        /// even for an empty queue BEFORE any child exists.
        fn ensure_reaper_thread(&self) {
            let _ = self.ensure_reaper_thread_inner(false);
        }

        /// Ensures the single persistent condvar-waiting reaper thread
        /// is ALREADY live, spawning it even when the queue is empty.
        /// Returns `true` iff the thread is live on return; `false`
        /// iff `thread::Builder::spawn` failed, in which case no
        /// admission is granted and the caller must not spawn a child.
        fn ensure_reaper_thread_for_admission(&self) -> bool {
            self.ensure_reaper_thread_inner(true)
        }

        /// One synchronous non-blocking drain pass over the reaper queue:
        /// `try_wait`s every queued handle and drops only the exited
        /// ones. Called whenever a new child arrives so previously-queued
        /// unreaped children are retried even if the dedicated reaper
        /// thread could not be spawned (thread-spawn failure retains
        /// every handle in the queue — a still-running `Child` is NEVER
        /// dropped unreaped).
        fn drain_reap_queue_sync(&self) -> bool {
            // Bounded locked scan: the queue cap (`MAX_REAPER_QUEUE`)
            // bounds both the number of handles scanned and the lock
            // hold time at O(1) for a fixed cap. Returns whether any
            // still-running children remain queued.
            let mut state = self
                .reap_queue()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            // Retain on retryable `try_wait` errors (`EINTR` etc.);
            // discard only exited or `ECHILD` handles.
            state.queue.retain_mut(child_still_unreaped);
            !state.queue.is_empty()
        }
    }

    /// Enqueues a killed-but-unreaped `child` by CONVERTING the
    /// caller's [`ReaperAdmissionGuard`] reservation into the
    /// queued entry under the queue mutex — a `Child` is never
    /// dropped unreaped (zero zombies) and the caller never
    /// blocks on `oldest.wait()`. The pre-spawn reservation
    /// guarantees a slot, bounding
    /// `queue.len() + reserved_in_flight <= MAX_REAPER_QUEUE`.
    /// The reaper thread is already live by admission time; this
    /// signals its condvar so it wakes to drain the new entry.
    fn enqueue_reaper_child(child: std::process::Child, admission: ReaperAdmissionGuard) {
        admission.into_queued_child(child);
    }

    /// Admission gate run BEFORE spawning any child: eager-reap
    /// exited orphans, then atomically (under the queue mutex)
    /// fail closed if `queue.len() + reserved_in_flight` is at
    /// capacity, otherwise increment `reserved_in_flight`. Before
    /// returning `Ok`, if the reaper thread is not already live it
    /// is spawned RIGHT HERE — even when the queue is empty — so
    /// the single condvar-waiting reaper thread (which blocks with
    /// zero CPU/wakeups while idle and never exits) is ALREADY
    /// live before `cmd.spawn()` can run. If that spawn fails,
    /// admission fails closed: the reservation is rolled back and
    /// NO child is ever spawned by the caller. Concurrent callers
    /// can NEVER exceed [`MAX_REAPER_QUEUE`] reservations + queued
    /// children, and no child is spawned without a reservation
    /// and a live reaper owner.
    impl ReaperController {
        fn acquire_reaper_admission(&self) -> Result<ReaperAdmissionGuard, LinuxError> {
            self.eager_reaper_sweep();
            let needs_spawn = {
                let mut state = self
                    .reap_queue()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if state.queue.len() + state.reserved_in_flight >= MAX_REAPER_QUEUE {
                    return Err(LinuxError::Unavailable("reaper queue at capacity"));
                }
                state.reserved_in_flight += 1;
                !state.reaper_running
            };
            if needs_spawn && !self.ensure_reaper_thread_for_admission() {
                // Fail closed WITHOUT spawning any child: roll the
                // reservation back under the queue mutex. Any
                // pre-queued child stays queued (never dropped
                // unreaped) for the next admission retry, which
                // re-ensures the reaper thread.
                let mut state = self
                    .reap_queue()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state.reserved_in_flight = state.reserved_in_flight.saturating_sub(1);
                return Err(LinuxError::Unavailable("reaper thread spawn failed"));
            }
            Ok(ReaperAdmissionGuard {
                controller: self.clone(),
                active: true,
            })
        }

        /// Eager reaper sweep invoked at the start of admission: one
        /// bounded synchronous `try_wait` sweep over every queued
        /// entry (so exited children are reaped even if the reaper
        /// thread never spawned). This sweep deliberately does NOT
        /// spawn the reaper thread itself: admission makes its single
        /// guaranteed spawn attempt after taking the reservation (see
        /// `ensure_reaper_thread_for_admission`), so a failed spawn
        /// fails admission cleanly instead of being masked by a
        /// second, immediate retry inside the same call.
        fn eager_reaper_sweep(&self) {
            let _ = self.drain_reap_queue_sync();
        }
    }

    /// Admission on the process-wide controller (production path).
    fn acquire_reaper_admission() -> Result<ReaperAdmissionGuard, LinuxError> {
        reaper().acquire_reaper_admission()
    }

    /// Reaps `child` within `grace`; if it has not exited by then,
    /// hands ownership to the single persistent background reaper
    /// thread instead of dropping the `Child` unreaped into a
    /// zombie. Never calls unbounded `wait()` on the caller thread.
    fn reap_bounded_or_background(
        child: std::process::Child,
        grace: std::time::Duration,
        admission: ReaperAdmissionGuard,
    ) -> Option<std::process::ExitStatus> {
        match reap_bounded(child, grace) {
            ReapOutcome::Reaped(status) => {
                // Clean reap: `admission` drops here, releasing
                // its reservation (`reserved_in_flight -= 1`).
                Some(status)
            }
            ReapOutcome::LostOwnershipEchild => {
                // Ownership already lost (`ECHILD`): drop
                // `admission` cleanly WITHOUT enqueueing a
                // non-waitable handle into the reaper queue.
                None
            }
            ReapOutcome::StillAlive(child) => {
                // Timeout: CONVERT the reservation directly into
                // the queued entry under the same queue mutex
                // (never dropped, never waited on the caller).
                // The reaper thread is already live (guaranteed
                // by admission before spawn); if it somehow died,
                // enqueue retries its spawn.
                enqueue_reaper_child(child, admission);
                None
            }
        }
    }

    struct CmdOutput {
        exit_code: Option<i32>,
        stdout: String,
        stderr: String,
    }

    fn run_systemctl_with_timeout(
        scope: Scope,
        args: &[&str],
        context: &'static str,
        timeout: Option<std::time::Duration>,
    ) -> Result<CmdOutput, LinuxError> {
        // Admission gate BEFORE spawning: atomic RAII reservation
        // (eager reap sweep, then `queue.len() + reserved_in_flight`
        // checked and incremented under the queue mutex) so an
        // unreaped `Child` can never be dropped for lack of a
        // slot. Held for the whole command: dropped cleanly on
        // exit, converted into the queued entry on timeout.
        let admission = acquire_reaper_admission()?;
        let bin = find_systemctl().ok_or(LinuxError::Unavailable("systemctl binary not found"))?;
        let mut cmd = Command::new(bin);
        match scope {
            Scope::System => cmd.arg("--system"),
            Scope::User => cmd.arg("--user"),
        };
        // Minimal allowlisted environment: never inherit the caller's
        // (JS-mutable) environment beyond the session-bus variables a
        // user manager needs.
        cmd.env_clear();
        cmd.env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin");
        cmd.env("LC_ALL", "C");
        cmd.env("SYSTEMD_PAGER", "cat");
        cmd.env("SYSTEMD_COLORS", "0");
        if scope == Scope::User {
            // `XDG_RUNTIME_DIR` is forwarded only when it is a safe
            // absolute path. `DBUS_SESSION_BUS_ADDRESS` is forwarded
            // only for a strictly validated single
            // `unix:path=<absolute>` transport: arbitrary values
            // (e.g. `unixexec:`) would make D-Bus execute commands.
            // Non-conforming values are dropped, letting systemd
            // default to `$XDG_RUNTIME_DIR/bus`.
            if let Ok(value) = std::env::var("XDG_RUNTIME_DIR")
                && is_safe_xdg_runtime_dir(&value)
            {
                cmd.env("XDG_RUNTIME_DIR", value);
            }
            if let Ok(value) = std::env::var("DBUS_SESSION_BUS_ADDRESS")
                && let Some(valid) = validated_session_bus_address(&value)
            {
                cmd.env("DBUS_SESSION_BUS_ADDRESS", valid);
            }
        }
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        {
            use std::os::unix::process::CommandExt as _;
            cmd.process_group(0);
        }

        let mut child = cmd.spawn().map_err(crate::linux::map_io_error)?;
        let mut stdout_pipe = child.stdout.take();
        let mut stderr_pipe = child.stderr.take();
        use std::os::fd::AsRawFd as _;
        if let Some(pipe) = &stdout_pipe
            && let Err(err) = set_nonblocking(pipe.as_raw_fd())
        {
            kill_process_group(&child);
            let _ = reap_bounded_or_background(child, REAP_GRACE, admission);
            return Err(crate::linux::map_io_error(err));
        }
        if let Some(pipe) = &stderr_pipe
            && let Err(err) = set_nonblocking(pipe.as_raw_fd())
        {
            kill_process_group(&child);
            let _ = reap_bounded_or_background(child, REAP_GRACE, admission);
            return Err(crate::linux::map_io_error(err));
        }

        let deadline = timeout.map(|t| Instant::now() + t);
        let mut stdout_buf: Vec<u8> = Vec::new();
        let mut stderr_buf: Vec<u8> = Vec::new();
        let mut stdout_eof = stdout_pipe.is_none();
        let mut stderr_eof = stderr_pipe.is_none();
        let mut status: Option<std::process::ExitStatus> = None;
        let mut exited_at: Option<Instant> = None;
        // Set the instant `try_wait` reaps the child; afterwards the
        // PID (and its process-group id) may be recycled, so
        // `killpg(-pid, SIGKILL)` must never be issued again.
        let mut reaped = false;

        // Single-threaded bounded poll loop: no detached reader threads,
        // the deadline is enforced on both the child wait and the pipe
        // drain, and timeout/cancel kills the whole process group.
        loop {
            // Deadline is checked at the top of every iteration so a
            // command that finished late can never take a success
            // branch below.
            if let Some(d) = deadline
                && Instant::now() >= d
            {
                if !reaped {
                    kill_process_group(&child);
                }
                let _ = reap_bounded_or_background(child, REAP_GRACE, admission);
                return Err(LinuxError::Timeout(context));
            }
            // Drain available bytes without blocking.
            let drain = |pipe: &mut Option<std::process::ChildStdout>,
                         buf: &mut Vec<u8>,
                         eof: &mut bool|
             -> Result<(), LinuxError> {
                let Some(reader) = pipe.as_mut() else {
                    *eof = true;
                    return Ok(());
                };
                let mut chunk = [0_u8; READ_CHUNK_BYTES];
                loop {
                    // Recheck the deadline on EVERY read iteration:
                    // continuous output must surface Timeout at the
                    // deadline, never drain until the output cap.
                    if let Some(d) = deadline
                        && Instant::now() >= d
                    {
                        return Err(LinuxError::Timeout(context));
                    }
                    match reader.read(&mut chunk) {
                        Ok(0) => {
                            *eof = true;
                            return Ok(());
                        }
                        Ok(n) => {
                            if buf.len() + n > MAX_COMMAND_OUTPUT_BYTES {
                                return Err(LinuxError::LimitExceeded(
                                    "systemctl output exceeded 8 MiB limit",
                                ));
                            }
                            buf.extend_from_slice(&chunk[..n]);
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            return Ok(());
                        }
                        Err(err) => return Err(crate::linux::map_io_error(err)),
                    }
                }
            };
            let drain_err = |pipe: &mut Option<std::process::ChildStderr>,
                             buf: &mut Vec<u8>,
                             eof: &mut bool|
             -> Result<(), LinuxError> {
                let Some(reader) = pipe.as_mut() else {
                    *eof = true;
                    return Ok(());
                };
                let mut chunk = [0_u8; READ_CHUNK_BYTES];
                loop {
                    // Recheck the deadline on EVERY read iteration:
                    // continuous output must surface Timeout at the
                    // deadline, never drain until the output cap.
                    if let Some(d) = deadline
                        && Instant::now() >= d
                    {
                        return Err(LinuxError::Timeout(context));
                    }
                    match reader.read(&mut chunk) {
                        Ok(0) => {
                            *eof = true;
                            return Ok(());
                        }
                        Ok(n) => {
                            if buf.len() + n > MAX_COMMAND_OUTPUT_BYTES {
                                return Err(LinuxError::LimitExceeded(
                                    "systemctl output exceeded 8 MiB limit",
                                ));
                            }
                            buf.extend_from_slice(&chunk[..n]);
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            return Ok(());
                        }
                        Err(err) => return Err(crate::linux::map_io_error(err)),
                    }
                }
            };
            if let Err(err) = drain(&mut stdout_pipe, &mut stdout_buf, &mut stdout_eof)
                .and_then(|()| drain_err(&mut stderr_pipe, &mut stderr_buf, &mut stderr_eof))
            {
                if !reaped {
                    kill_process_group(&child);
                }
                let _ = reap_bounded_or_background(child, REAP_GRACE, admission);
                return Err(err);
            }

            if status.is_none() {
                match child.try_wait() {
                    Ok(Some(exit)) => {
                        reaped = true;
                        exited_at = Some(Instant::now());
                        status = Some(exit);
                    }
                    Ok(None) => {}
                    Err(err) if err.raw_os_error() == Some(libc::ECHILD) => {
                        // The child was already reaped elsewhere: its
                        // PID/PGID may have been recycled, so NEVER
                        // `killpg`. Return immediately; `admission`
                        // (and the already-reaped `child` handle) drop
                        // cleanly on return.
                        return Err(crate::linux::map_io_error(err));
                    }
                    Err(err) => {
                        if !reaped {
                            kill_process_group(&child);
                        }
                        let _ = reap_bounded_or_background(child, REAP_GRACE, admission);
                        return Err(crate::linux::map_io_error(err));
                    }
                }
            }

            if status.is_some() && stdout_eof && stderr_eof {
                // Never return late success: a command that completed
                // at/past the deadline is a timeout, not a result.
                if let Some(d) = deadline
                    && Instant::now() >= d
                {
                    let _ = reap_bounded_or_background(child, REAP_GRACE, admission);
                    return Err(LinuxError::Timeout(context));
                }
                break;
            }

            let now = Instant::now();
            let effective_deadline = match (deadline, exited_at) {
                (Some(d), _) => Some(d),
                (None, Some(exited)) => Some(exited + POST_EXIT_DRAIN_GRACE),
                (None, None) => None,
            };
            if let Some(d) = effective_deadline
                && now >= d
            {
                // Killing the `systemctl` client does not cancel a job
                // already queued in PID 1; the unit may still converge.
                // Callers must re-check unit state.
                if !reaped {
                    kill_process_group(&child);
                }
                let _ = reap_bounded_or_background(child, REAP_GRACE, admission);
                return Err(LinuxError::Timeout(context));
            }

            let poll_timeout_ms: i32 = match effective_deadline {
                Some(d) => i32::try_from(
                    d.saturating_duration_since(now)
                        .min(std::time::Duration::from_millis(10))
                        .as_millis()
                        .max(1),
                )
                .unwrap_or(1),
                None => 10,
            };
            let mut fds = [
                libc::pollfd {
                    fd: if stdout_eof {
                        -1
                    } else {
                        stdout_pipe.as_ref().map_or(-1, |p| p.as_raw_fd())
                    },
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: if stderr_eof {
                        -1
                    } else {
                        stderr_pipe.as_ref().map_or(-1, |p| p.as_raw_fd())
                    },
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            #[allow(unsafe_code)]
            let rc =
                unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, poll_timeout_ms) };
            if rc < 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() != std::io::ErrorKind::Interrupted {
                    if !reaped {
                        kill_process_group(&child);
                    }
                    let _ = reap_bounded_or_background(child, REAP_GRACE, admission);
                    return Err(crate::linux::map_io_error(err));
                }
            }
        }

        // Final deadline guard before the success return.
        if let Some(d) = deadline
            && Instant::now() >= d
        {
            let _ = reap_bounded_or_background(child, REAP_GRACE, admission);
            return Err(LinuxError::Timeout(context));
        }

        let status = status.expect("loop breaks only with an exit status");
        Ok(CmdOutput {
            exit_code: status.code(),
            stdout: String::from_utf8_lossy(&stdout_buf).into_owned(),
            stderr: String::from_utf8_lossy(&stderr_buf).into_owned(),
        })
    }

    pub(super) fn list(
        scope: Scope,
        timeout: Option<std::time::Duration>,
    ) -> Result<Vec<UnitSummary>, LinuxError> {
        let out = run_systemctl_with_timeout(
            scope,
            &[
                "list-units",
                "--all",
                "--no-pager",
                "--plain",
                "--no-legend",
            ],
            "systemctl list-units",
            timeout,
        )?;
        if out.exit_code != Some(0) {
            return Err(LinuxError::CommandFailed {
                context: "systemctl list-units",
                exit_code: out.exit_code,
            });
        }
        let parsed = parse_systemctl_list(&out.stdout);
        if parsed.len() >= super::MAX_UNIT_ENTRIES
            && out.stdout.lines().filter(|l| !l.trim().is_empty()).count() > super::MAX_UNIT_ENTRIES
        {
            return Err(LinuxError::LimitExceeded(
                "systemctl list-units exceeded max unit entries",
            ));
        }
        Ok(parsed)
    }

    pub(super) fn status(
        scope: Scope,
        unit: &str,
        timeout: Option<std::time::Duration>,
    ) -> Result<UnitStatus, LinuxError> {
        let out = run_systemctl_with_timeout(
            scope,
            &["show", "--no-pager", "--", unit],
            "systemctl show",
            timeout,
        )?;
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

    pub(super) fn is_active(
        scope: Scope,
        unit: &str,
        timeout: Option<std::time::Duration>,
    ) -> Result<bool, LinuxError> {
        let out = run_systemctl_with_timeout(
            scope,
            &["is-active", "--quiet", "--", unit],
            "systemctl is-active",
            timeout,
        )?;
        // Bus/auth failures must not masquerade as "inactive".
        if let Some(err) = systemctl_stderr_error(&out.stderr) {
            return Err(err);
        }
        match out.exit_code {
            Some(0) => Ok(true),
            // Documented `is-active` codes: 3 = inactive, 4 = unknown unit.
            Some(3) => Ok(false),
            Some(4) => Err(LinuxError::NotFound),
            _ => Err(LinuxError::CommandFailed {
                context: "systemctl is-active",
                exit_code: out.exit_code,
            }),
        }
    }

    pub(super) fn is_enabled(
        scope: Scope,
        unit: &str,
        timeout: Option<std::time::Duration>,
    ) -> Result<bool, LinuxError> {
        // No `--quiet`: the documented state word on stdout is
        // inspected so bus/auth failures (exit 1 with no state word)
        // surface as errors instead of a benign "disabled".
        let out = run_systemctl_with_timeout(
            scope,
            &["is-enabled", "--", unit],
            "systemctl is-enabled",
            timeout,
        )?;
        classify_is_enabled(out.exit_code, &out.stdout, &out.stderr)
    }

    pub(super) fn unit_verb(
        scope: Scope,
        verb: &'static str,
        unit: &str,
        timeout: Option<std::time::Duration>,
    ) -> Result<(), LinuxError> {
        let out = run_systemctl_with_timeout(
            scope,
            &[verb, "--no-ask-password", "--", unit],
            "systemctl unit action",
            timeout,
        )?;
        if out.exit_code == Some(0) {
            Ok(())
        } else {
            if let Some(err) = systemctl_stderr_error(&out.stderr) {
                return Err(err);
            }
            let lower_err = out.stderr.to_ascii_lowercase();
            if lower_err.contains("not found") || lower_err.contains("not loaded") {
                return Err(LinuxError::NotFound);
            }
            Err(LinuxError::CommandFailed {
                context: "systemctl unit action",
                exit_code: out.exit_code,
            })
        }
    }

    pub(super) fn daemon_reload(
        scope: Scope,
        timeout: Option<std::time::Duration>,
    ) -> Result<(), LinuxError> {
        let out = run_systemctl_with_timeout(
            scope,
            &["daemon-reload", "--no-ask-password"],
            "systemctl daemon-reload",
            timeout,
        )?;
        if out.exit_code == Some(0) {
            Ok(())
        } else {
            // Same stderr classifier as every other verb: permission
            // denial surfaces as VAEL_LINUX_PERMISSION_DENIED, not a
            // generic command failure.
            if let Some(err) = systemctl_stderr_error(&out.stderr) {
                return Err(err);
            }
            Err(LinuxError::CommandFailed {
                context: "systemctl daemon-reload",
                exit_code: out.exit_code,
            })
        }
    }

    #[cfg(test)]
    mod tests {
        use super::{
            MAX_REAPER_QUEUE, ReaperController, classify_is_enabled, enqueue_reaper_child,
            is_safe_xdg_runtime_dir, kill_process_group, try_wait_error_discards,
            validated_session_bus_address,
        };
        use crate::linux::LinuxError;

        /// SIGKILLs a test child as a process group and reaps it
        /// deterministically: `wait()` is retried on `Interrupted`
        /// and stops only on `Ok(_)` or `ECHILD` (already reaped,
        /// ownership gone), so a killed test child is never dropped
        /// unreaped on normal return or panic unwind.
        fn kill_and_reap_test_child(mut child: std::process::Child) {
            kill_process_group(&child);
            loop {
                match child.wait() {
                    Ok(_) => break,
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(err) if try_wait_error_discards(&err) => break,
                    Err(_) => {}
                }
            }
        }

        /// RAII cleanup for a spawned test `Child`: on drop (including
        /// unwinding from a panicking assertion between spawn and
        /// enqueue/cleanup) the child is killed as a process group
        /// and reaped, so no test child is left running or unreaped.
        /// `into_child` disarms the guard when ownership of the child
        /// is transferred (e.g. into the reaper queue).
        struct ChildCleanup(Option<std::process::Child>);

        impl ChildCleanup {
            fn new(child: std::process::Child) -> Self {
                Self(Some(child))
            }

            fn into_child(mut self) -> std::process::Child {
                self.0.take().expect("ChildCleanup child already taken")
            }
        }

        impl Drop for ChildCleanup {
            fn drop(&mut self) {
                if let Some(child) = self.0.take() {
                    kill_and_reap_test_child(child);
                }
            }
        }

        /// RAII guard for an isolated test `ReaperController`: on drop
        /// (including unwinding) it drains any still-queued children
        /// (kill + reap, so the shutdown join below cannot block on
        /// the worker waiting for a running queued child) and then
        /// calls `shutdown_and_join`. Declared right after the
        /// controller so reservation guards and child handles
        /// declared later drop BEFORE it, and the worker is joined
        /// even if an assertion panics mid-test. Tolerates the
        /// double call after a test's own explicit
        /// `shutdown_and_join`: the queue lock is taken via
        /// `into_inner` (poison-tolerant) and `shutdown_and_join` is
        /// idempotent.
        struct ReaperTestGuard<'a>(&'a ReaperController);

        impl Drop for ReaperTestGuard<'_> {
            fn drop(&mut self) {
                let queued: Vec<_> = {
                    let mut state = self
                        .0
                        .reap_queue()
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    state.queue.drain(..).collect()
                };
                for child in queued {
                    kill_and_reap_test_child(child);
                }
                self.0.shutdown_and_join();
            }
        }

        #[test]
        fn reaper_admission_fails_closed_at_capacity_before_spawn() {
            // R11-02: with the reaper queue at capacity, admission
            // fails closed BEFORE any child is spawned — and
            // enqueueing (for already-spawned in-flight children)
            // never drops an unreaped Child.
            use std::os::unix::process::CommandExt as _;

            // R15: a FRESH controller isolates this test from the
            // process-wide `REAPER` singleton, so parallel test runs
            // never contend on shared queue/reservation state. The
            // admission gate asserted here is the same gate
            // `run_systemctl_with_timeout` runs before spawning.
            let controller = ReaperController::new();
            let _reaper_guard = ReaperTestGuard(&controller);

            let mut fillers = Vec::new();
            for _ in 0..MAX_REAPER_QUEUE {
                let mut cmd = std::process::Command::new("sleep");
                cmd.arg("30")
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .process_group(0);
                fillers.push(ChildCleanup::new(cmd.spawn().expect("spawn filler sleep")));
            }
            for child in fillers {
                let admission = controller
                    .acquire_reaper_admission()
                    .expect("filler admission reservation");
                enqueue_reaper_child(child.into_child(), admission);
            }
            let admission = controller.acquire_reaper_admission();
            // Cleanup BEFORE asserting (kill + reap every filler so
            // no zombie/orphan or queue entry survives the test),
            // then join this controller's reaper worker.
            let queued: Vec<_> = {
                let mut state = controller.reap_queue().lock().expect("reap queue lock");
                state.queue.drain(..).collect()
            };
            for child in queued {
                kill_and_reap_test_child(child);
            }
            assert!(matches!(
                admission,
                Err(LinuxError::Unavailable("reaper queue at capacity"))
            ));
            controller.shutdown_and_join();
        }

        #[test]
        fn reaper_admission_reservation_never_exceeds_capacity() {
            // R12: concurrent RAII reservations are counted
            // atomically inside the queue mutex —
            // `queue.len() + reserved_in_flight` can never exceed
            // `MAX_REAPER_QUEUE`, a clean drop frees exactly one
            // slot, and converting a guard into a queued entry
            // preserves the bound.
            use std::os::unix::process::CommandExt as _;

            // R15: fresh controller (see capacity test above) so
            // parallel runs never share reservation state.
            let controller = ReaperController::new();
            let _reaper_guard = ReaperTestGuard(&controller);

            let mut guards = Vec::new();
            for _ in 0..MAX_REAPER_QUEUE {
                guards.push(
                    controller
                        .acquire_reaper_admission()
                        .expect("reserve admission"),
                );
            }
            assert_eq!(controller.reaper_reserved_in_flight(), MAX_REAPER_QUEUE);
            assert!(matches!(
                controller.acquire_reaper_admission(),
                Err(LinuxError::Unavailable("reaper queue at capacity"))
            ));
            drop(guards.pop());
            assert_eq!(controller.reaper_reserved_in_flight(), MAX_REAPER_QUEUE - 1);
            let guard = controller
                .acquire_reaper_admission()
                .expect("reserve freed slot");
            assert_eq!(controller.reaper_reserved_in_flight(), MAX_REAPER_QUEUE);
            let mut cmd = std::process::Command::new("sleep");
            cmd.arg("30")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .process_group(0);
            let child = ChildCleanup::new(cmd.spawn().expect("spawn sleep"));
            guard.into_queued_child(child.into_child());
            assert_eq!(controller.reaper_queue_len(), 1);
            assert_eq!(controller.reaper_reserved_in_flight(), MAX_REAPER_QUEUE - 1);
            assert_eq!(
                controller.reaper_queue_len() + controller.reaper_reserved_in_flight(),
                MAX_REAPER_QUEUE
            );
            assert!(matches!(
                controller.acquire_reaper_admission(),
                Err(LinuxError::Unavailable("reaper queue at capacity"))
            ));
            // Cleanup BEFORE asserting (drop guards — clean
            // release — then kill + reap the queued child), then
            // join this controller's reaper worker.
            drop(guards);
            let queued: Vec<_> = {
                let mut state = controller.reap_queue().lock().expect("reap queue lock");
                state.queue.drain(..).collect()
            };
            for child in queued {
                kill_and_reap_test_child(child);
            }
            assert_eq!(controller.reaper_reserved_in_flight(), 0);
            controller.shutdown_and_join();
        }

        #[test]
        fn try_wait_error_discards_only_echild() {
            // R12: only `ECHILD` proves a child already reaped.
            // `EINTR` and any other error must RETAIN the child.
            assert!(try_wait_error_discards(&std::io::Error::from_raw_os_error(
                libc::ECHILD
            )));
            assert!(!try_wait_error_discards(
                &std::io::Error::from_raw_os_error(libc::EINTR)
            ));
            assert!(!try_wait_error_discards(
                &std::io::Error::from_raw_os_error(libc::EAGAIN)
            ));
            assert!(!try_wait_error_discards(&std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "x"
            )));
        }

        #[test]
        fn reaper_spawn_failure_retains_child_and_next_admission_retries() {
            // R13: `acquire_reaper_admission()` must spawn the
            // single condvar-waiting reaper thread BEFORE returning
            // `Ok` (before any `cmd.spawn()`), even with an empty
            // queue. A failed thread spawn must fail admission
            // cleanly — no reservation leaked, no child spawned or
            // left unreaped — and a pre-queued child injected before
            // a failed spawn must be retained (never dropped) until
            // the next admission retries and re-ensures the reaper.
            use std::os::unix::process::CommandExt as _;

            // R14: a FRESH controller isolates this test from any
            // global reaper thread an earlier test in the same
            // process may already have started.
            let controller = ReaperController::new();
            let _reaper_guard = ReaperTestGuard(&controller);

            // Phase 1: empty queue + forced spawn failure.
            controller.set_force_reaper_spawn_failure();
            let admission = controller.acquire_reaper_admission();
            assert!(
                matches!(
                    admission,
                    Err(LinuxError::Unavailable("reaper thread spawn failed"))
                ),
                "forced spawn failure must fail admission closed"
            );
            assert_eq!(
                controller.reaper_reserved_in_flight(),
                0,
                "failed admission must roll its reservation back"
            );
            assert_eq!(controller.reaper_queue_len(), 0, "no child may be queued");
            {
                let state = controller.reap_queue().lock().expect("reap queue lock");
                assert!(
                    !state.reaper_running,
                    "failed spawn must not leave reaper_running set"
                );
            }
            // Phase 2: inject a pre-queued child (as if queued by an
            // earlier spawn before the reaper failed), then force
            // another spawn failure inside admission.
            let mut cmd = std::process::Command::new("sleep");
            cmd.arg("30")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .process_group(0);
            let prequeued = ChildCleanup::new(cmd.spawn().expect("spawn pre-queued sleep"));
            {
                let mut state = controller.reap_queue().lock().expect("reap queue lock");
                state.queue.push_back(prequeued.into_child());
            }
            controller.set_force_reaper_spawn_failure();
            let admission = controller.acquire_reaper_admission();
            assert!(
                matches!(
                    admission,
                    Err(LinuxError::Unavailable("reaper thread spawn failed"))
                ),
                "forced spawn failure with pre-queued child must fail closed"
            );
            assert_eq!(
                controller.reaper_reserved_in_flight(),
                0,
                "failed admission must roll its reservation back"
            );
            {
                let state = controller.reap_queue().lock().expect("reap queue lock");
                assert!(
                    !state.reaper_running,
                    "failed spawn must reset reaper_running"
                );
                assert_eq!(
                    state.queue.len(),
                    1,
                    "pre-queued child must be retained, never dropped unreaped"
                );
            }
            // Next admission retries the spawn and re-ensures the
            // reaper before returning `Ok`.
            let retry_guard = controller
                .acquire_reaper_admission()
                .expect("retry admission");
            {
                let state = controller.reap_queue().lock().expect("reap queue lock");
                assert!(state.reaper_running, "retry must start the reaper");
                assert_eq!(state.queue.len(), 1);
            }
            drop(retry_guard);
            let queued: Vec<_> = {
                let mut state = controller.reap_queue().lock().expect("reap queue lock");
                state.queue.drain(..).collect()
            };
            for child in queued {
                kill_and_reap_test_child(child);
            }
            // R15: join this isolated controller's reaper worker
            // (queue already drained above) — no detached thread.
            controller.shutdown_and_join();
        }

        #[test]
        fn session_bus_address_forwarding_rejects_dangerous_transports() {
            // Arbitrary transports must NEVER be forwarded.
            for bad in [
                "unixexec:path=/bin/sh",
                "unixexec:/bin/sh -c id",
                "autolaunch:",
                "tcp:host=127.0.0.1,port=1234",
                "unix:path=/run/user/1000/bus;unixexec:path=/bin/sh",
                "unix:path=/run/user/1000/bus,guid=abc",
                "unix:path=relative/bus",
                "unix:path=/run/../etc/bus",
                "unix:path=/run/user/1000/%2e%2e/bus",
                "unix:path=/run/user/1000/bus%00evil",
                "unix:path=/run/user/1000/%2e%2e%2fbus",
                "unix:path=/run/user/\u{1}/bus",
                "unix:path=",
                "",
            ] {
                assert_eq!(validated_session_bus_address(bad), None, "{bad:?}");
            }
            assert_eq!(
                validated_session_bus_address("unix:path=/run/user/1000/bus"),
                Some("unix:path=/run/user/1000/bus")
            );
        }

        #[test]
        fn xdg_runtime_dir_validation_requires_safe_absolute_path() {
            assert!(is_safe_xdg_runtime_dir("/run/user/1000"));
            for bad in [
                "",
                "relative/dir",
                "/run/../etc",
                "/run/user/\n1000",
                "/x\0y",
            ] {
                assert!(!is_safe_xdg_runtime_dir(bad), "{bad:?}");
            }
        }

        #[test]
        fn is_enabled_classifier_maps_documented_state_words() {
            for (word, expected) in [
                ("enabled", true),
                ("enabled-runtime", true),
                ("alias", true),
                ("disabled", false),
                ("static", false),
                ("indirect", false),
                ("generated", false),
                ("transient", false),
                ("masked", false),
                ("masked-runtime", false),
            ] {
                let code = if expected { 0 } else { 1 };
                assert_eq!(
                    classify_is_enabled(Some(code), &format!("{word}\n"), "")
                        .expect("documented state word must classify"),
                    expected,
                    "{word}"
                );
            }
            assert!(matches!(
                classify_is_enabled(Some(1), "not-found\n", ""),
                Err(LinuxError::NotFound)
            ));
            assert!(matches!(
                classify_is_enabled(Some(4), "", ""),
                Err(LinuxError::NotFound)
            ));
            // Exit 1 with no recognized state word (e.g. missing user
            // bus) is an error, never Ok(false).
            assert!(matches!(
                classify_is_enabled(
                    Some(1),
                    "",
                    "Failed to connect to bus: No such file or directory"
                ),
                Err(LinuxError::Unavailable(_))
            ));
            assert!(matches!(
                classify_is_enabled(Some(1), "bogus-state\n", ""),
                Err(LinuxError::CommandFailed { .. })
            ));
            assert!(matches!(
                classify_is_enabled(Some(0), "", ""),
                Err(LinuxError::CommandFailed { .. })
            ));
            assert!(matches!(
                classify_is_enabled(None, "", ""),
                Err(LinuxError::CommandFailed { .. })
            ));
        }
    }
}
