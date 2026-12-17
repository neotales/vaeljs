//! Windows Service Control Manager (SCM) core (`vael:win32/service`).
//!
//! Wraps `advapi32.dll` (`OpenSCManagerW`, `OpenServiceW`, `CreateServiceW`,
//! `DeleteService`, `StartServiceW`, `ControlService`, `QueryServiceStatusEx`,
//! `QueryServiceConfigW`, `ChangeServiceConfigW`, `EnumServicesStatusExW`,
//! `CloseServiceHandle`) with RAII `ScHandleGuard` handle management.

use std::time::Duration;

use zeroize::Zeroizing;

use super::Win32Error;

/// Maximum service name length in characters.
pub const MAX_SERVICE_NAME_LEN: usize = 256;
/// Maximum services returned in a single [`list`] call.
pub const MAX_ENUMERATED_SERVICES: usize = 65_536;
/// Maximum timeout allowed in [`wait_for_state`] (`300_000 ms` = 5 minutes).
pub const MAX_WAIT_TIMEOUT_MS: u32 = 300_000;

/// Maximum concurrent synchronous service operations.
pub const MAX_SYNC_SERVICE_HELPERS: usize = 16;

static SYNC_SERVICE_HELPERS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

std::thread_local! {
    static SYNC_SERVICE_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct SyncServiceGuard {
    owns_slot: bool,
}

impl SyncServiceGuard {
    fn enter() -> Result<Self, Win32Error> {
        let depth = SYNC_SERVICE_DEPTH.with(std::cell::Cell::get);
        if depth > 0 {
            SYNC_SERVICE_DEPTH.with(|cell| cell.set(depth + 1));
            return Ok(Self { owns_slot: false });
        }
        let mut current = SYNC_SERVICE_HELPERS.load(std::sync::atomic::Ordering::Acquire);
        loop {
            if current >= MAX_SYNC_SERVICE_HELPERS {
                return Err(Win32Error::LimitExceeded(
                    "too many concurrent service operations".to_owned(),
                ));
            }
            match SYNC_SERVICE_HELPERS.compare_exchange_weak(
                current,
                current + 1,
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
            ) {
                Ok(_) => {
                    SYNC_SERVICE_DEPTH.with(|cell| cell.set(1));
                    return Ok(Self { owns_slot: true });
                }
                Err(actual) => current = actual,
            }
        }
    }
}

impl Drop for SyncServiceGuard {
    fn drop(&mut self) {
        let depth = SYNC_SERVICE_DEPTH.with(std::cell::Cell::get);
        SYNC_SERVICE_DEPTH.with(|cell| cell.set(depth.saturating_sub(1)));
        if self.owns_slot {
            SYNC_SERVICE_HELPERS.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        }
    }
}

/// Current execution state of a Windows service (`SERVICE_STATUS_CURRENT_STATE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceState {
    /// `SERVICE_STOPPED` (`1`).
    Stopped,
    /// `SERVICE_START_PENDING` (`2`).
    StartPending,
    /// `SERVICE_STOP_PENDING` (`3`).
    StopPending,
    /// `SERVICE_RUNNING` (`4`).
    Running,
    /// `SERVICE_CONTINUE_PENDING` (`5`).
    ContinuePending,
    /// `SERVICE_PAUSE_PENDING` (`6`).
    PausePending,
    /// `SERVICE_PAUSED` (`7`).
    Paused,
    /// Unrecognized state code.
    Unknown(u32),
}

impl ServiceState {
    /// Maps a raw Win32 `dwCurrentState` value to [`ServiceState`].
    #[must_use]
    pub const fn from_win32(raw: u32) -> Self {
        match raw {
            1 => Self::Stopped,
            2 => Self::StartPending,
            3 => Self::StopPending,
            4 => Self::Running,
            5 => Self::ContinuePending,
            6 => Self::PausePending,
            7 => Self::Paused,
            other => Self::Unknown(other),
        }
    }

    /// Returns the lowercase canonical state string (`"running"`, `"stopped"`, etc.).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::StartPending => "start-pending",
            Self::StopPending => "stop-pending",
            Self::Running => "running",
            Self::ContinuePending => "continue-pending",
            Self::PausePending => "pause-pending",
            Self::Paused => "paused",
            Self::Unknown(_) => "unknown",
        }
    }
}

/// Service startup mode (`SERVICE_*_START`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceStartType {
    /// `SERVICE_BOOT_START` (`0`).
    Boot,
    /// `SERVICE_SYSTEM_START` (`1`).
    System,
    /// `SERVICE_AUTO_START` (`2`).
    Auto,
    /// `SERVICE_DEMAND_START` (`3`).
    Demand,
    /// `SERVICE_DISABLED` (`4`).
    Disabled,
    /// Unrecognized start type code.
    Unknown(u32),
}

impl ServiceStartType {
    /// Maps a raw Win32 `dwStartType` value to [`ServiceStartType`].
    #[must_use]
    pub const fn from_win32(raw: u32) -> Self {
        match raw {
            0 => Self::Boot,
            1 => Self::System,
            2 => Self::Auto,
            3 => Self::Demand,
            4 => Self::Disabled,
            other => Self::Unknown(other),
        }
    }

    /// Converts to the Win32 `SERVICE_*_START` integer value.
    #[must_use]
    pub const fn to_win32(self) -> u32 {
        match self {
            Self::Boot => 0,
            Self::System => 1,
            Self::Auto => 2,
            Self::Demand => 3,
            Self::Disabled => 4,
            Self::Unknown(v) => v,
        }
    }

    /// Returns the lowercase canonical start-type string (`"auto"`, `"demand"`, `"disabled"`, etc.).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Boot => "boot",
            Self::System => "system",
            Self::Auto => "auto",
            Self::Demand => "demand",
            Self::Disabled => "disabled",
            Self::Unknown(_) => "unknown",
        }
    }
}

/// Runtime status of a Windows service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceStatus {
    /// Service key name.
    pub name: String,
    /// Human-readable display name, when available.
    pub display_name: Option<String>,
    /// Current state (`Running`, `Stopped`, ...).
    pub state: ServiceState,
    /// Raw Win32 `dwServiceType` bitmask.
    pub service_type: u32,
    /// Raw Win32 `dwControlsAccepted` bitmask.
    pub controls_accepted: u32,
    /// Win32 exit code.
    pub win32_exit_code: u32,
    /// Service-specific exit code.
    pub service_exit_code: u32,
    /// Pending progress checkpoint.
    pub check_point: u32,
    /// Estimated wait hint in milliseconds.
    pub wait_hint_ms: u32,
    /// Process ID when running, if reported by SCM.
    pub pid: Option<u32>,
}

/// Configuration metadata of a registered Windows service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceConfig {
    /// Service key name.
    pub name: String,
    /// Human-readable display name.
    pub display_name: String,
    /// Executable path + arguments (`lpBinaryPathName`).
    pub binary_path: String,
    /// Startup mode.
    pub start_type: ServiceStartType,
    /// Error control severity (`dwErrorControl`).
    pub error_control: u32,
    /// Raw Win32 `dwServiceType` bitmask.
    pub service_type: u32,
    /// Load ordering group, if set.
    pub load_order_group: Option<String>,
    /// Logon account name (`lpServiceStartName`), if set.
    pub account: Option<String>,
}

/// Options for creating a new Windows service via [`create`].
#[derive(Clone)]
pub struct CreateServiceOptions {
    /// Service key name (1..=256 chars, no `/` or `\`).
    pub name: String,
    /// Optional human-readable display name (defaults to `name`).
    pub display_name: Option<String>,
    /// Full command line / executable path for the service binary.
    pub binary_path: String,
    /// Startup mode (`Demand` recommended for manual start, `Auto` for boot start).
    pub start_type: ServiceStartType,
    /// Optional service logon account (for example `"LocalSystem"` or `".\\svc"`).
    pub account: Option<String>,
    /// Optional account password wrapped in [`Zeroizing`].
    pub password: Option<Zeroizing<String>>,
}

impl std::fmt::Debug for CreateServiceOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreateServiceOptions")
            .field("name", &self.name)
            .field("display_name", &self.display_name)
            .field("binary_path", &self.binary_path)
            .field("start_type", &self.start_type)
            .field("account", &self.account)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// Returns `true` when running on Windows where Service Control Manager APIs
/// are available.
#[must_use]
pub const fn is_available() -> bool {
    cfg!(target_os = "windows")
}

/// Validates a Windows service name (`1..=256` chars, no `/`, `\`, NUL, or control chars).
///
/// # Errors
///
/// Returns [`Win32Error::InvalidArgument`] if invalid.
pub fn validate_service_name(name: &str) -> Result<(), Win32Error> {
    if name.is_empty() || name.chars().count() > MAX_SERVICE_NAME_LEN {
        return Err(Win32Error::InvalidArgument(format!(
            "service name must be 1..={MAX_SERVICE_NAME_LEN} characters"
        )));
    }
    if name.trim() != name {
        return Err(Win32Error::InvalidArgument(
            "service name must not have leading or trailing whitespace".to_owned(),
        ));
    }
    if name
        .chars()
        .any(|c| c == '\0' || c == '/' || c == '\\' || c.is_control())
    {
        return Err(Win32Error::InvalidArgument(
            "service name contains disallowed characters".to_owned(),
        ));
    }
    Ok(())
}

/// Lists all registered Win32 services (`SERVICE_WIN32`, any state).
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on SCM error.
pub fn list() -> Result<Vec<ServiceStatus>, Win32Error> {
    let _slot = SyncServiceGuard::enter()?;
    #[cfg(target_os = "windows")]
    {
        win_impl::list()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Queries the current status of service `name`.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on validation/SCM error.
pub fn status(name: &str) -> Result<ServiceStatus, Win32Error> {
    let _slot = SyncServiceGuard::enter()?;
    validate_service_name(name)?;
    #[cfg(target_os = "windows")]
    {
        win_impl::status(name)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = name;
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Queries the registered configuration of service `name`.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on validation/SCM error.
pub fn config(name: &str) -> Result<ServiceConfig, Win32Error> {
    let _slot = SyncServiceGuard::enter()?;
    validate_service_name(name)?;
    #[cfg(target_os = "windows")]
    {
        win_impl::config(name)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = name;
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Starts service `name` with optional string arguments.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on validation/SCM error.
pub fn start(name: &str, args: &[&str]) -> Result<(), Win32Error> {
    let _slot = SyncServiceGuard::enter()?;
    validate_service_name(name)?;
    for arg in args {
        if arg.contains('\0') {
            return Err(Win32Error::InvalidArgument(
                "service start argument must not contain NUL bytes".to_owned(),
            ));
        }
    }
    #[cfg(target_os = "windows")]
    {
        win_impl::start(name, args)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (name, args);
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Sends `SERVICE_CONTROL_STOP` to service `name` and returns the resulting
/// [`ServiceStatus`].
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on validation/SCM error.
pub fn stop(name: &str) -> Result<ServiceStatus, Win32Error> {
    let _slot = SyncServiceGuard::enter()?;
    validate_service_name(name)?;
    #[cfg(target_os = "windows")]
    {
        win_impl::stop(name)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = name;
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Starts service `name`, aborting with [`Win32Error::Timeout`] if
/// `deadline` passes or `cancel` is set at ANY point up to and
/// including immediately before `StartServiceW` is invoked (checked
/// after the SCM/service handles have been acquired, closing the
/// race between a pre-dispatch check and the actual mutation).
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts,
/// [`Win32Error::Timeout`] on deadline/cancellation, or
/// [`Win32Error`] on validation/SCM error.
pub fn start_bounded(
    name: &str,
    args: &[&str],
    deadline: std::time::Instant,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<(), Win32Error> {
    let _slot = SyncServiceGuard::enter()?;
    validate_service_name(name)?;
    for arg in args {
        if arg.contains('\0') {
            return Err(Win32Error::InvalidArgument(
                "service start argument must not contain NUL bytes".to_owned(),
            ));
        }
    }
    #[cfg(target_os = "windows")]
    {
        win_impl::start_bounded(name, args, Some((deadline, cancel)))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (name, args, deadline, cancel);
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Stops service `name`, aborting with [`Win32Error::Timeout`] if
/// `deadline` passes or `cancel` is set at any point up to and
/// including immediately before `ControlService(SERVICE_CONTROL_STOP)`
/// is invoked (checked after the SCM/service handles have been
/// acquired).
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts,
/// [`Win32Error::Timeout`] on deadline/cancellation, or
/// [`Win32Error`] on validation/SCM error.
pub fn stop_bounded(
    name: &str,
    deadline: std::time::Instant,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<ServiceStatus, Win32Error> {
    let _slot = SyncServiceGuard::enter()?;
    validate_service_name(name)?;
    #[cfg(target_os = "windows")]
    {
        win_impl::stop_bounded(name, Some((deadline, cancel)))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (name, deadline, cancel);
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Stops service `name` (if not already stopped), waits for `Stopped`, starts
/// it again, and waits for `Running`.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on validation/SCM/timeout error.
pub fn restart(name: &str, timeout_ms: u32) -> Result<ServiceStatus, Win32Error> {
    validate_service_name(name)?;
    let _slot = SyncServiceGuard::enter()?;
    let clamped = timeout_ms.min(MAX_WAIT_TIMEOUT_MS);
    if !is_available() {
        return Err(Win32Error::UnsupportedPlatform);
    }
    let deadline = std::time::Instant::now() + Duration::from_millis(u64::from(clamped));
    if std::time::Instant::now() >= deadline {
        return Err(Win32Error::Timeout);
    }
    let cur = status(name)?;
    if std::time::Instant::now() >= deadline {
        return Err(Win32Error::Timeout);
    }
    // Deadline-bounded mutations: `start_bounded`/`stop_bounded`
    // re-check deadline+cancel after acquiring SCM/service handles,
    // immediately before `StartServiceW`/`ControlService`. The sync
    // path has no external cancel source, so a never-set flag is
    // passed and the deadline is the effective bound.
    let never_cancelled = std::sync::atomic::AtomicBool::new(false);
    if cur.state != ServiceState::Stopped {
        stop_bounded(name, deadline, &never_cancelled)?;
        wait_until(name, ServiceState::Stopped, deadline)?;
    }
    if std::time::Instant::now() >= deadline {
        return Err(Win32Error::Timeout);
    }
    start_bounded(name, &[], deadline, &never_cancelled)?;
    wait_until(name, ServiceState::Running, deadline)
}

/// Builds the `lpBinaryPathName` forwarded to the SCM from a
/// user-supplied binary path that may embed its own trailing
/// arguments (there is no separate args field). The executable
/// prefix — everything up to the first `.exe` boundary followed by
/// whitespace or end-of-string — is quoted IFF it contains
/// whitespace, so an unquoted service path can never be hijacked by
/// prefix parsing (CWE-428, e.g. `C:\Program` vs
/// `C:\Program Files\svc.exe`), while documented command-line forms
/// keep working verbatim:
///
/// * `C:\bin\svc.exe --flag` -> unchanged (clean `.exe` prefix)
/// * `C:\Program Files\App\svc.exe` -> `"C:\Program Files\App\svc.exe"`
/// * `C:\Program Files\App\svc.exe --flag` ->
///   `"C:\Program Files\App\svc.exe" --flag` (only the exe is quoted)
/// * `"C:\Program Files\App\svc.exe" --flag` -> unchanged
///
/// Already-quoted paths are kept verbatim (arguments after the
/// closing quote are preserved); embedded double quotes anywhere
/// else are rejected. A whitespace-bearing path with NO `.exe`
/// boundary cannot be split into executable+arguments safely, so
/// the whole string is quoted (secure CWE-428 default).
///
/// # Errors
///
/// Returns [`Win32Error::InvalidArgument`] on empty/NUL/control-
/// character paths, embedded quotes, an unterminated quoted path or
/// unbalanced argument quotes, a non-absolute executable path
/// (relative, drive-relative, or containing `.`/`..` segments), or
/// an ambiguous unquoted spaced path followed by another executable
/// argument (quote the executable path instead). The unquoted
/// split uses the FIRST executable-extension boundary.
/// True iff `path` is an absolute Windows path: drive-absolute
/// (`X:\...` or `X:/...`), UNC (`\\server\share\...`, including
/// `\\?\...` device paths), never drive-relative (`C:foo.exe`) or
/// merely rooted (`\foo.exe`).
fn is_absolute_windows_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    let drive_absolute = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/');
    let unc = path.starts_with("\\\\") || path.starts_with("//");
    drive_absolute || unc
}

/// Validates an extracted executable path: absolute Windows path
/// with no `.` or `..` traversal segments and (for UNC) a non-empty
/// server+share.
fn validate_absolute_binary_exe(exe: &str) -> Result<(), Win32Error> {
    let invalid = |msg: &str| Win32Error::InvalidArgument(msg.to_owned());
    if exe.is_empty() || !is_absolute_windows_path(exe) {
        return Err(invalid(
            "binary_path executable must be an absolute Windows path",
        ));
    }
    if exe.starts_with("\\\\") || exe.starts_with("//") {
        // Extended UNC (`\\?\UNC\server\share\...`): strip the
        // prefix FIRST — never count `\\?\` or `UNC` as
        // server/share. Plain UNC (`\\server\share\...` or
        // `//server/share/...`): strip the leading separator pair.
        // Either way require at least THREE non-empty components
        // (server, share, executable path component).
        let bytes = exe.as_bytes();
        // Extended device paths (`\\?\C:\...`) are NOT UNC and skip
        // the UNC component count (they have their own >= 2 check);
        // every UNC form — plain or `\\?\UNC\` — applies the >= 3
        // check UNCONDITIONALLY, even when the remainder is empty
        // (bare `\\`, `\\?\UNC\`): an empty remainder has zero
        // components, never server+share+executable.
        let (rest, is_device_path) =
            if bytes.len() >= 8 && bytes[..8].eq_ignore_ascii_case(b"\\\\?\\UNC\\") {
                (&exe[8..], false)
            } else if bytes.len() >= 4 && bytes[..4].eq_ignore_ascii_case(b"\\\\?\\") {
                // Extended device path (`\\?\C:\...`): not UNC — require
                // a drive/device + executable component after `\\?\`.
                let device = &exe[4..];
                let segments: Vec<&str> = device
                    .split(['\\', '/'])
                    .filter(|segment| !segment.is_empty())
                    .collect();
                if segments.len() < 2 {
                    return Err(invalid(
                        "binary_path device executable must include a device and executable path",
                    ));
                }
                ("", true)
            } else {
                (&exe[2..], false)
            };
        if !is_device_path {
            let segments: Vec<&str> = rest
                .split(['\\', '/'])
                .filter(|segment| !segment.is_empty())
                .collect();
            if segments.len() < 3 {
                return Err(invalid(
                    "binary_path UNC executable must include server, share, and executable path",
                ));
            }
        }
    }
    if exe
        .split(['\\', '/'])
        .any(|segment| segment == "." || segment == "..")
    {
        return Err(invalid(
            "binary_path executable must not contain '.' or '..' segments",
        ));
    }
    Ok(())
}

/// Validates balanced double quotes in trailing arguments (a quote
/// preceded by an even number of backslashes toggles in-quote state).
fn validate_balanced_argument_quotes(args: &str) -> Result<(), Win32Error> {
    let mut in_quotes = false;
    let mut backslashes = 0usize;
    for c in args.chars() {
        if c == '\\' {
            backslashes += 1;
            continue;
        }
        if c == '"' && backslashes.is_multiple_of(2) {
            in_quotes = !in_quotes;
        }
        backslashes = 0;
    }
    if in_quotes {
        return Err(Win32Error::InvalidArgument(
            "binary_path arguments contain unbalanced double quotes".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn build_binary_path_name(binary_path: &str) -> Result<String, Win32Error> {
    if binary_path.is_empty() || binary_path.contains('\0') {
        return Err(Win32Error::InvalidArgument(
            "binary_path must be non-empty without NUL bytes".to_owned(),
        ));
    }
    // Reject ANY ASCII control character anywhere (including \r, \n,
    // \t): a service binary path is a single command line, and
    // embedded controls could smuggle a second command/argument.
    if binary_path.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(Win32Error::InvalidArgument(
            "binary_path must not contain ASCII control characters".to_owned(),
        ));
    }
    if let Some(rest) = binary_path.strip_prefix('"') {
        let Some(close_rel) = rest.find('"') else {
            return Err(Win32Error::InvalidArgument(
                "binary_path has an unterminated quoted executable path".to_owned(),
            ));
        };
        if close_rel == 0 {
            return Err(Win32Error::InvalidArgument(
                "binary_path quoted executable path must not be empty".to_owned(),
            ));
        }
        let exe = &rest[..close_rel];
        validate_absolute_binary_exe(exe)?;
        let after = &rest[close_rel + 1..];
        if !after.is_empty() && !after.starts_with(|c: char| c.is_whitespace()) {
            return Err(Win32Error::InvalidArgument(
                "binary_path quoted executable path must be followed by whitespace or end"
                    .to_owned(),
            ));
        }
        // EXACT SAME argument quote validation as the unquoted branch.
        validate_balanced_argument_quotes(after)?;
        return Ok(binary_path.to_owned());
    }
    // Unquoted executable: collect EVERY candidate executable
    // boundary — a case-insensitive `.exe` / `.com` / `.bat` /
    // `.cmd` / `.scr` followed by end-of-string or ASCII whitespace.
    let lower = binary_path.to_ascii_lowercase();
    let mut boundaries: Vec<usize> = Vec::new();
    for ext in [".exe", ".com", ".bat", ".cmd", ".scr"] {
        let mut search_from = 0usize;
        while let Some(rel) = lower[search_from..].find(ext) {
            let end = search_from + rel + ext.len();
            if end == binary_path.len()
                || binary_path[end..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_whitespace())
            {
                boundaries.push(end);
            }
            search_from = end;
        }
    }
    boundaries.sort_unstable();
    boundaries.dedup();
    if boundaries.is_empty() {
        // No executable-extension boundary: any embedded quote is
        // inside the (whole-string) executable candidate and is
        // rejected; a whitespace-bearing path is quoted whole
        // (secure CWE-428 default), a clean path passes through.
        if binary_path.contains('"') {
            return Err(Win32Error::InvalidArgument(
                "binary_path must not contain embedded double quotes".to_owned(),
            ));
        }
        validate_absolute_binary_exe(binary_path)?;
        if !binary_path.contains(|c: char| c.is_whitespace()) {
            return Ok(binary_path.to_owned());
        }
        return Ok(format!("\"{binary_path}\""));
    }
    // Choose the executable boundary: STRICTLY the FIRST valid
    // executable-extension boundary wins — never absorb a later
    // positional argument (not even a relative path like
    // `subdir\helper.exe` in `C:\bin\svc.exe subdir\helper.exe`)
    // into the executable. If whitespace appears inside the first
    // executable prefix AND another boundary appears later before
    // any flag token, the split is ambiguous (spaced unquoted
    // path + positional `.exe` arg): reject and ask the caller to
    // quote the executable path. A flag token is `-...` or a
    // single `/<non-slash>`; a forward-slash UNC path
    // (`//server/share/helper.exe`) is NOT a flag.
    fn is_flag_token(trimmed: &str) -> bool {
        trimmed.starts_with('-') || (trimmed.starts_with('/') && !trimmed.starts_with("//"))
    }
    // EARLIEST (minimum byte index) boundary across ALL extensions
    // wins — never let an extension listed earlier (`.exe`) at a
    // LATER position beat an earlier `.bat`/`.com`/`.cmd`/`.scr`
    // boundary (e.g. `svc.bat helper.exe` splits after `svc.bat`).
    let first = *boundaries
        .iter()
        .min()
        .expect("boundaries non-empty checked above");
    let first_exe = &binary_path[..first];
    // Extension kind ending at a boundary, for the mixed-extension
    // disambiguation below.
    let ext_kind_at = |end: usize| -> &'static str {
        for ext in [".exe", ".com", ".bat", ".cmd", ".scr"] {
            if lower[..end].ends_with(ext) {
                return ext;
            }
        }
        ""
    };
    let first_kind = ext_kind_at(first);
    let later_different_ext = boundaries
        .iter()
        .any(|&b| b > first && !ext_kind_at(b).is_empty() && ext_kind_at(b) != first_kind);
    let selected = first;
    if boundaries.len() > 1 {
        let between = &binary_path[first..boundaries[1]];
        let trimmed = between.trim_start_matches(|c: char| c.is_ascii_whitespace());
        let next_is_flag = is_flag_token(trimmed);
        if first_exe.contains(|c: char| c.is_whitespace()) && !next_is_flag {
            return Err(Win32Error::InvalidArgument(
                "binary_path is ambiguous: quote the executable path when it \
                 contains spaces and is followed by another executable argument"
                    .to_owned(),
            ));
        }
    }
    let (exe, rest) = binary_path.split_at(selected);
    validate_absolute_binary_exe(exe)?;
    // Only quotes INSIDE the executable prefix itself are embedded
    // quotes; balanced quotes in the trailing arguments are fine.
    if exe.contains('"') {
        return Err(Win32Error::InvalidArgument(
            "binary_path must not contain embedded double quotes".to_owned(),
        ));
    }
    validate_balanced_argument_quotes(rest)?;
    if exe.contains(|c: char| c.is_whitespace()) {
        return Ok(format!("\"{exe}\"{rest}"));
    }
    // Mixed executable extensions (`svc.exe helper.bat`): the
    // earliest boundary split is made explicit by quoting the
    // executable, so a later executable-typed argument can never
    // be absorbed into (or mistaken for) the executable prefix.
    if later_different_ext {
        return Ok(format!("\"{exe}\"{rest}"));
    }
    // Clean executable prefix: keep the command line as-is,
    // preserving trailing arguments (including quoted ones) verbatim.
    Ok(binary_path.to_owned())
}

/// Registers a new Win32 service via `CreateServiceW`.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on validation/SCM error.
pub fn create(opts: &CreateServiceOptions) -> Result<(), Win32Error> {
    let _slot = SyncServiceGuard::enter()?;
    validate_service_name(&opts.name)?;
    if opts.binary_path.is_empty() || opts.binary_path.contains('\0') {
        return Err(Win32Error::InvalidArgument(
            "binary_path must be non-empty without NUL bytes".to_owned(),
        ));
    }
    // Validate (and, on Windows, quote) the SCM binary path:
    // embedded quotes are rejected on every platform.
    let _ = build_binary_path_name(&opts.binary_path)?;
    if let Some(ref dn) = opts.display_name
        && dn.contains('\0')
    {
        return Err(Win32Error::InvalidArgument(
            "display_name must not contain NUL bytes".to_owned(),
        ));
    }
    if let Some(ref acct) = opts.account
        && acct.contains('\0')
    {
        return Err(Win32Error::InvalidArgument(
            "account must not contain NUL bytes".to_owned(),
        ));
    }
    if let Some(ref pw) = opts.password
        && pw.contains('\0')
    {
        return Err(Win32Error::InvalidArgument(
            "password must not contain NUL bytes".to_owned(),
        ));
    }
    #[cfg(target_os = "windows")]
    {
        win_impl::create(opts)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = opts;
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Marks service `name` for deletion via `DeleteService`.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on validation/SCM error.
pub fn delete(name: &str) -> Result<(), Win32Error> {
    let _slot = SyncServiceGuard::enter()?;
    validate_service_name(name)?;
    #[cfg(target_os = "windows")]
    {
        win_impl::delete(name)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = name;
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Updates the startup mode (`dwStartType`) of service `name` via
/// `ChangeServiceConfigW`.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on validation/SCM error.
pub fn set_start_type(name: &str, start_type: ServiceStartType) -> Result<(), Win32Error> {
    let _slot = SyncServiceGuard::enter()?;
    validate_service_name(name)?;
    #[cfg(target_os = "windows")]
    {
        win_impl::set_start_type(name, start_type)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (name, start_type);
        Err(Win32Error::UnsupportedPlatform)
    }
}

fn wait_until(
    name: &str,
    target_state: ServiceState,
    deadline: std::time::Instant,
) -> Result<ServiceStatus, Win32Error> {
    loop {
        // Never dispatch a status poll after the deadline.
        if std::time::Instant::now() >= deadline {
            return Err(Win32Error::Timeout);
        }
        let st = status(name)?;
        // Deadline re-checked AFTER the poll returns: a target state
        // observed strictly after expiry is a Timeout, never a
        // success — the in-flight SCM call may have crossed the
        // deadline while it was running.
        if std::time::Instant::now() >= deadline {
            return Err(Win32Error::Timeout);
        }
        if st.state == target_state {
            return Ok(st);
        }
        let now = std::time::Instant::now();
        if now >= deadline {
            return Err(Win32Error::Timeout);
        }
        let sleep_ms = st.wait_hint_ms.clamp(50, 500);
        let remaining = deadline.saturating_duration_since(now);
        std::thread::sleep(remaining.min(Duration::from_millis(u64::from(sleep_ms))));
    }
}

/// Polls service `name` until it reaches `target_state` or `timeout_ms` elapses.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts,
/// [`Win32Error::Timeout`] if `timeout_ms` expires, or [`Win32Error`] on SCM error.
pub fn wait_for_state(
    name: &str,
    target_state: ServiceState,
    timeout_ms: u32,
) -> Result<ServiceStatus, Win32Error> {
    let _slot = SyncServiceGuard::enter()?;
    validate_service_name(name)?;
    if !is_available() {
        return Err(Win32Error::UnsupportedPlatform);
    }
    let deadline = std::time::Instant::now()
        + Duration::from_millis(u64::from(timeout_ms.min(MAX_WAIT_TIMEOUT_MS)));
    loop {
        if std::time::Instant::now() >= deadline {
            return Err(Win32Error::Timeout);
        }
        let st = status(name)?;
        // Deadline re-checked AFTER the poll returns (see
        // `wait_until`): a target observed strictly after expiry is
        // a Timeout, never a success.
        if std::time::Instant::now() >= deadline {
            return Err(Win32Error::Timeout);
        }
        if st.state == target_state {
            return Ok(st);
        }
        let now = std::time::Instant::now();
        if now >= deadline {
            return Err(Win32Error::Timeout);
        }
        let sleep_ms = st.wait_hint_ms.clamp(50, 500);
        let remaining = deadline.saturating_duration_since(now);
        std::thread::sleep(remaining.min(Duration::from_millis(u64::from(sleep_ms))));
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod win_impl {
    use std::ptr;

    use windows_sys::Win32::Foundation::{
        ERROR_INSUFFICIENT_BUFFER, ERROR_MORE_DATA, GetLastError,
    };
    use windows_sys::Win32::Storage::FileSystem::DELETE;
    use windows_sys::Win32::System::Services::{
        ChangeServiceConfigW, CloseServiceHandle, ControlService, CreateServiceW, DeleteService,
        ENUM_SERVICE_STATUS_PROCESSW, EnumServicesStatusExW, OpenSCManagerW, OpenServiceW,
        QUERY_SERVICE_CONFIGW, QueryServiceConfigW, QueryServiceStatusEx, SC_ENUM_PROCESS_INFO,
        SC_HANDLE, SC_MANAGER_CONNECT, SC_MANAGER_CREATE_SERVICE, SC_MANAGER_ENUMERATE_SERVICE,
        SC_STATUS_PROCESS_INFO, SERVICE_ALL_ACCESS, SERVICE_CHANGE_CONFIG, SERVICE_CONTROL_STOP,
        SERVICE_ERROR_NORMAL, SERVICE_NO_CHANGE, SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS,
        SERVICE_START, SERVICE_STATE_ALL, SERVICE_STATUS, SERVICE_STATUS_PROCESS, SERVICE_STOP,
        SERVICE_WIN32, SERVICE_WIN32_OWN_PROCESS, StartServiceW,
    };

    use super::{
        CreateServiceOptions, MAX_ENUMERATED_SERVICES, ServiceConfig, ServiceStartType,
        ServiceState, ServiceStatus,
    };
    use crate::win32::{
        Win32Error, from_wide_ptr, opt_from_wide_ptr, to_wide_nul, to_wide_nul_zeroizing,
    };

    struct ScHandleGuard(SC_HANDLE);

    impl Drop for ScHandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: Valid `SC_HANDLE` returned by `OpenSCManagerW` / `OpenServiceW` / `CreateServiceW`.
                unsafe { CloseServiceHandle(self.0) };
            }
        }
    }

    fn open_scm(access: u32) -> Result<ScHandleGuard, Win32Error> {
        // SAFETY: NULL machine/database opens local ServicesActive SCM.
        let handle = unsafe { OpenSCManagerW(ptr::null(), ptr::null(), access) };
        if handle.is_null() {
            // SAFETY: Immediate `GetLastError`.
            return Err(Win32Error::from_win32(unsafe { GetLastError() }));
        }
        Ok(ScHandleGuard(handle))
    }

    fn open_service(
        scm: &ScHandleGuard,
        name: &str,
        access: u32,
    ) -> Result<ScHandleGuard, Win32Error> {
        let wide_name = to_wide_nul(name)?;
        // SAFETY: `scm.0` is a valid SCM handle and `wide_name` is NUL-terminated UTF-16.
        let handle = unsafe { OpenServiceW(scm.0, wide_name.as_ptr(), access) };
        if handle.is_null() {
            // SAFETY: Immediate `GetLastError`.
            return Err(Win32Error::from_win32(unsafe { GetLastError() }));
        }
        Ok(ScHandleGuard(handle))
    }

    fn status_from_process(
        name: String,
        display_name: Option<String>,
        ssp: &SERVICE_STATUS_PROCESS,
    ) -> ServiceStatus {
        ServiceStatus {
            name,
            display_name,
            state: ServiceState::from_win32(ssp.dwCurrentState),
            service_type: ssp.dwServiceType,
            controls_accepted: ssp.dwControlsAccepted,
            win32_exit_code: ssp.dwWin32ExitCode,
            service_exit_code: ssp.dwServiceSpecificExitCode,
            check_point: ssp.dwCheckPoint,
            wait_hint_ms: ssp.dwWaitHint,
            pid: (ssp.dwProcessId != 0).then_some(ssp.dwProcessId),
        }
    }

    pub(super) fn list() -> Result<Vec<ServiceStatus>, Win32Error> {
        let scm = open_scm(SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE)?;
        let mut out = Vec::new();
        let mut resume_handle: u32 = 0;
        let mut buf = vec![0u8; 64 * 1024];

        for _ in 0..256 {
            let mut bytes_needed: u32 = 0;
            let mut returned: u32 = 0;
            // SAFETY: `buf` is writable for `buf.len()` bytes.
            let ok = unsafe {
                EnumServicesStatusExW(
                    scm.0,
                    SC_ENUM_PROCESS_INFO,
                    SERVICE_WIN32,
                    SERVICE_STATE_ALL,
                    buf.as_mut_ptr(),
                    u32::try_from(buf.len()).unwrap_or(u32::MAX),
                    &raw mut bytes_needed,
                    &raw mut returned,
                    &raw mut resume_handle,
                    ptr::null(),
                )
            };
            let err = if ok == 0 {
                // SAFETY: Immediate `GetLastError`.
                unsafe { GetLastError() }
            } else {
                0
            };
            if ok == 0 && err != ERROR_MORE_DATA {
                return Err(Win32Error::from_win32(err));
            }
            let count = usize::try_from(returned).unwrap_or(0);
            let elem_size = std::mem::size_of::<ENUM_SERVICE_STATUS_PROCESSW>();
            let max_fit = buf.len() / elem_size;
            let safe_count = count.min(max_fit);
            let arr = buf.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>();
            for i in 0..safe_count {
                if out.len() >= MAX_ENUMERATED_SERVICES {
                    return Err(Win32Error::LimitExceeded(format!(
                        "service enumeration exceeds {MAX_ENUMERATED_SERVICES} entries"
                    )));
                }
                // SAFETY: `i < safe_count` within initialized buffer.
                let entry = unsafe { ptr::read_unaligned(arr.add(i)) };
                let name = unsafe { from_wide_ptr(entry.lpServiceName, 512) };
                let display_name = unsafe { opt_from_wide_ptr(entry.lpDisplayName, 1024) };
                out.push(status_from_process(
                    name,
                    display_name,
                    &entry.ServiceStatusProcess,
                ));
            }
            if ok != 0 {
                break;
            }
            if bytes_needed as usize > buf.len() {
                let next_cap = (bytes_needed as usize).min(16 * 1024 * 1024);
                if next_cap > buf.len() {
                    buf.resize(next_cap, 0);
                }
            }
        }
        Ok(out)
    }

    /// Best-effort display name lookup (`QueryServiceConfigW` has the
    /// display name; `QueryServiceStatusEx` does not). Failures yield
    /// `None` rather than failing the status read.
    fn query_display_name(svc: SC_HANDLE) -> Option<String> {
        let mut needed: u32 = 0;
        // SAFETY: Probing required buffer size.
        let ok0 = unsafe { QueryServiceConfigW(svc, ptr::null_mut(), 0, &raw mut needed) };
        if ok0 == 0 {
            // SAFETY: Immediate `GetLastError`.
            let err = unsafe { GetLastError() };
            if err != ERROR_INSUFFICIENT_BUFFER {
                return None;
            }
        }
        let alloc_len = usize::try_from(needed)
            .unwrap_or(0)
            .max(std::mem::size_of::<QUERY_SERVICE_CONFIGW>())
            .min(1024 * 1024);
        let mut buf = vec![0u8; alloc_len];
        // SAFETY: `buf` is sized to `needed` bytes.
        let ok = unsafe {
            QueryServiceConfigW(
                svc,
                buf.as_mut_ptr().cast(),
                u32::try_from(buf.len()).unwrap_or(0),
                &raw mut needed,
            )
        };
        if ok == 0 {
            return None;
        }
        // SAFETY: `buf` has at least `size_of::<QUERY_SERVICE_CONFIGW>()` bytes.
        let cfg = unsafe { ptr::read_unaligned(buf.as_ptr().cast::<QUERY_SERVICE_CONFIGW>()) };
        let name = unsafe { from_wide_ptr(cfg.lpDisplayName, 1024) };
        (!name.is_empty()).then_some(name)
    }

    pub(super) fn status(name: &str) -> Result<ServiceStatus, Win32Error> {
        let scm = open_scm(SC_MANAGER_CONNECT)?;
        // Open with ONLY SERVICE_QUERY_STATUS first so status/polling
        // works for callers lacking SERVICE_QUERY_CONFIG; the display
        // name is then a separate best-effort open (None if denied).
        let svc = open_service(&scm, name, SERVICE_QUERY_STATUS)?;
        let mut ssp = SERVICE_STATUS_PROCESS::default();
        let mut needed: u32 = 0;
        // SAFETY: `ssp` has exact size `size_of::<SERVICE_STATUS_PROCESS>()`.
        let ok = unsafe {
            QueryServiceStatusEx(
                svc.0,
                SC_STATUS_PROCESS_INFO,
                (&raw mut ssp).cast(),
                u32::try_from(std::mem::size_of::<SERVICE_STATUS_PROCESS>()).unwrap_or(0),
                &raw mut needed,
            )
        };
        if ok == 0 {
            // SAFETY: Immediate `GetLastError`.
            return Err(Win32Error::from_win32(unsafe { GetLastError() }));
        }
        let display_name = open_service(&scm, name, SERVICE_QUERY_CONFIG)
            .ok()
            .and_then(|cfg_svc| query_display_name(cfg_svc.0));
        Ok(status_from_process(name.to_owned(), display_name, &ssp))
    }

    pub(super) fn config(name: &str) -> Result<ServiceConfig, Win32Error> {
        let scm = open_scm(SC_MANAGER_CONNECT)?;
        let svc = open_service(&scm, name, SERVICE_QUERY_CONFIG)?;
        let mut needed: u32 = 0;
        // SAFETY: Probing required buffer size.
        let ok0 = unsafe { QueryServiceConfigW(svc.0, ptr::null_mut(), 0, &raw mut needed) };
        if ok0 == 0 {
            // SAFETY: Immediate `GetLastError`.
            let err = unsafe { GetLastError() };
            if err != ERROR_INSUFFICIENT_BUFFER {
                return Err(Win32Error::from_win32(err));
            }
        }
        let alloc_len = usize::try_from(needed)
            .unwrap_or(0)
            .max(std::mem::size_of::<QUERY_SERVICE_CONFIGW>())
            .min(1024 * 1024);
        let mut buf = vec![0u8; alloc_len];
        // SAFETY: `buf` is sized to `needed` bytes (>= `size_of::<QUERY_SERVICE_CONFIGW>()`).
        let ok = unsafe {
            QueryServiceConfigW(
                svc.0,
                buf.as_mut_ptr().cast(),
                u32::try_from(buf.len()).unwrap_or(0),
                &raw mut needed,
            )
        };
        if ok == 0 {
            // SAFETY: Immediate `GetLastError`.
            return Err(Win32Error::from_win32(unsafe { GetLastError() }));
        }
        // SAFETY: `buf` has at least `size_of::<QUERY_SERVICE_CONFIGW>()` bytes; read unaligned to avoid alignment UB.
        let cfg = unsafe { ptr::read_unaligned(buf.as_ptr().cast::<QUERY_SERVICE_CONFIGW>()) };
        let display_name = unsafe { from_wide_ptr(cfg.lpDisplayName, 1024) };
        let binary_path = unsafe { from_wide_ptr(cfg.lpBinaryPathName, 32_768) };
        let load_order_group = unsafe { opt_from_wide_ptr(cfg.lpLoadOrderGroup, 1024) };
        let account = unsafe { opt_from_wide_ptr(cfg.lpServiceStartName, 1024) };
        Ok(ServiceConfig {
            name: name.to_owned(),
            display_name,
            binary_path,
            start_type: ServiceStartType::from_win32(cfg.dwStartType),
            error_control: cfg.dwErrorControl,
            service_type: cfg.dwServiceType,
            load_order_group,
            account,
        })
    }

    pub(super) fn start(name: &str, args: &[&str]) -> Result<(), Win32Error> {
        start_bounded(name, args, None)
    }

    pub(super) fn start_bounded(
        name: &str,
        args: &[&str],
        bound: Option<(std::time::Instant, &std::sync::atomic::AtomicBool)>,
    ) -> Result<(), Win32Error> {
        let scm = open_scm(SC_MANAGER_CONNECT)?;
        let svc = open_service(&scm, name, SERVICE_START)?;
        let wide_args: Vec<Vec<u16>> = args
            .iter()
            .map(|a| to_wide_nul(a))
            .collect::<Result<_, _>>()?;
        let mut ptrs: Vec<*const u16> = wide_args.iter().map(|w| w.as_ptr()).collect();
        let argv_ptr = if ptrs.is_empty() {
            ptr::null()
        } else {
            ptrs.as_mut_ptr().cast_const()
        };
        // Deadline + cancellation re-checked AFTER the SCM/service
        // handles were acquired, immediately BEFORE `StartServiceW`:
        // a pre-dispatch check alone would leave a race window in
        // which an expired/cancelled bounded operation still mutates
        // the service.
        if let Some((deadline, cancel)) = bound
            && (cancel.load(std::sync::atomic::Ordering::Acquire)
                || std::time::Instant::now() >= deadline)
        {
            return Err(Win32Error::Timeout);
        }
        // SAFETY: `ptrs` points to live NUL-terminated UTF-16 vectors for the duration of `StartServiceW`.
        let ok = unsafe { StartServiceW(svc.0, u32::try_from(ptrs.len()).unwrap_or(0), argv_ptr) };
        if ok == 0 {
            // SAFETY: Immediate `GetLastError`.
            return Err(Win32Error::from_win32(unsafe { GetLastError() }));
        }
        Ok(())
    }

    pub(super) fn stop(name: &str) -> Result<ServiceStatus, Win32Error> {
        stop_bounded(name, None)
    }

    pub(super) fn stop_bounded(
        name: &str,
        bound: Option<(std::time::Instant, &std::sync::atomic::AtomicBool)>,
    ) -> Result<ServiceStatus, Win32Error> {
        let scm = open_scm(SC_MANAGER_CONNECT)?;
        let svc = open_service(&scm, name, SERVICE_STOP | SERVICE_QUERY_STATUS)?;
        // Deadline + cancellation re-checked AFTER the SCM/service
        // handles were acquired, immediately BEFORE
        // `ControlService(SERVICE_CONTROL_STOP)` (see `start_bounded`).
        if let Some((deadline, cancel)) = bound
            && (cancel.load(std::sync::atomic::Ordering::Acquire)
                || std::time::Instant::now() >= deadline)
        {
            return Err(Win32Error::Timeout);
        }
        let mut st = SERVICE_STATUS::default();
        // SAFETY: `st` is valid stack storage.
        let ok = unsafe { ControlService(svc.0, SERVICE_CONTROL_STOP, &raw mut st) };
        if ok == 0 {
            // SAFETY: Immediate `GetLastError`.
            return Err(Win32Error::from_win32(unsafe { GetLastError() }));
        }
        Ok(ServiceStatus {
            name: name.to_owned(),
            display_name: None,
            state: ServiceState::from_win32(st.dwCurrentState),
            service_type: st.dwServiceType,
            controls_accepted: st.dwControlsAccepted,
            win32_exit_code: st.dwWin32ExitCode,
            service_exit_code: st.dwServiceSpecificExitCode,
            check_point: st.dwCheckPoint,
            wait_hint_ms: st.dwWaitHint,
            pid: None,
        })
    }

    pub(super) fn create(opts: &CreateServiceOptions) -> Result<(), Win32Error> {
        let scm = open_scm(SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE)?;
        let wide_name = to_wide_nul(&opts.name)?;
        let wide_display = to_wide_nul(opts.display_name.as_deref().unwrap_or(&opts.name))?;
        let binary_path_name = super::build_binary_path_name(&opts.binary_path)?;
        let wide_bin = to_wide_nul(&binary_path_name)?;
        let wide_acct = opts.account.as_deref().map(to_wide_nul).transpose()?;
        let wide_pw = opts
            .password
            .as_deref()
            .map(|pw| to_wide_nul_zeroizing(pw.as_str()))
            .transpose()?;

        // SAFETY: All wide buffers remain alive across `CreateServiceW` and handle is closed by `ScHandleGuard`.
        let handle = unsafe {
            CreateServiceW(
                scm.0,
                wide_name.as_ptr(),
                wide_display.as_ptr(),
                SERVICE_ALL_ACCESS,
                SERVICE_WIN32_OWN_PROCESS,
                opts.start_type.to_win32(),
                SERVICE_ERROR_NORMAL,
                wide_bin.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null(),
                wide_acct.as_ref().map_or(ptr::null(), Vec::as_ptr),
                wide_pw.as_ref().map_or(ptr::null(), |z| z.as_ptr()),
            )
        };
        if handle.is_null() {
            // SAFETY: Immediate `GetLastError`.
            return Err(Win32Error::from_win32(unsafe { GetLastError() }));
        }
        let _svc = ScHandleGuard(handle);
        Ok(())
    }

    pub(super) fn delete(name: &str) -> Result<(), Win32Error> {
        let scm = open_scm(SC_MANAGER_CONNECT)?;
        let svc = open_service(&scm, name, DELETE)?;
        // SAFETY: `svc.0` is an open service handle with DELETE rights.
        let ok = unsafe { DeleteService(svc.0) };
        if ok == 0 {
            // SAFETY: Immediate `GetLastError`.
            return Err(Win32Error::from_win32(unsafe { GetLastError() }));
        }
        Ok(())
    }

    pub(super) fn set_start_type(
        name: &str,
        start_type: ServiceStartType,
    ) -> Result<(), Win32Error> {
        let scm = open_scm(SC_MANAGER_CONNECT)?;
        let svc = open_service(&scm, name, SERVICE_CHANGE_CONFIG)?;
        // SAFETY: Only `dwStartType` is changed; all other parameters are `SERVICE_NO_CHANGE` / NULL.
        let ok = unsafe {
            ChangeServiceConfigW(
                svc.0,
                SERVICE_NO_CHANGE,
                start_type.to_win32(),
                SERVICE_NO_CHANGE,
                ptr::null(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
            )
        };
        if ok == 0 {
            // SAFETY: Immediate `GetLastError`.
            return Err(Win32Error::from_win32(unsafe { GetLastError() }));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::build_binary_path_name;

    #[test]
    fn unquoted_path_with_spaces_is_quoted() {
        assert_eq!(
            build_binary_path_name(r"C:\Program Files\Vael\agent.exe").unwrap(),
            r#""C:\Program Files\Vael\agent.exe""#
        );
    }

    #[test]
    fn unquoted_path_without_spaces_is_unchanged() {
        assert_eq!(
            build_binary_path_name(r"C:\Vael\agent.exe").unwrap(),
            r"C:\Vael\agent.exe"
        );
    }

    #[test]
    fn already_quoted_path_is_unchanged_with_arguments() {
        let quoted = r#""C:\Program Files\Vael\agent.exe" --flag value"#;
        assert_eq!(build_binary_path_name(quoted).unwrap(), quoted);
    }

    #[test]
    fn binary_path_quoting_four_forms() {
        // 1. Clean exe prefix + embedded args: unchanged.
        assert_eq!(
            build_binary_path_name(r"C:\bin\svc.exe --flag").unwrap(),
            r"C:\bin\svc.exe --flag"
        );
        // 2. Spaced exe path, no args: whole exe quoted.
        assert_eq!(
            build_binary_path_name(r"C:\Program Files\App\svc.exe").unwrap(),
            r#""C:\Program Files\App\svc.exe""#
        );
        // 3. Spaced exe path + args: only the exe prefix quoted.
        assert_eq!(
            build_binary_path_name(r"C:\Program Files\App\svc.exe --flag").unwrap(),
            r#""C:\Program Files\App\svc.exe" --flag"#
        );
        // 4. Already quoted exe + args: unchanged.
        assert_eq!(
            build_binary_path_name(r#""C:\Program Files\App\svc.exe" --flag"#).unwrap(),
            r#""C:\Program Files\App\svc.exe" --flag"#
        );
    }

    #[test]
    fn embedded_quote_is_rejected() {
        assert!(build_binary_path_name(r#"C:\evil"path\agent.exe"#).is_err());
        assert!(build_binary_path_name(r#""C:\Program Files\agent.exe"#).is_err());
        assert!(build_binary_path_name("").is_err());
    }

    #[test]
    fn binary_path_quoting_six_forms() {
        // 1. Unquoted exe + quoted argument: preserved verbatim.
        assert_eq!(
            build_binary_path_name(r#"C:\bin\svc.exe --config "C:\Program Files\app.json""#)
                .unwrap(),
            r#"C:\bin\svc.exe --config "C:\Program Files\app.json""#
        );
        // 2. Spaced exe path, no args: quoted.
        assert_eq!(
            build_binary_path_name(r#"C:\Program Files\App\svc.exe"#).unwrap(),
            r#""C:\Program Files\App\svc.exe""#
        );
        // 3. Spaced exe + quoted argument: only the exe is quoted.
        assert_eq!(
            build_binary_path_name(r#"C:\Program Files\App\svc.exe --config "C:\My Dir\a.json""#)
                .unwrap(),
            r#""C:\Program Files\App\svc.exe" --config "C:\My Dir\a.json""#
        );
        // 4. `.exe` inside a directory name: extends through the LAST extension.
        // STRICTLY first boundary: the relative `Dir\svc.exe`
        // argument is never absorbed into the executable (the
        // executable is `C:\Tools.exe`).
        assert_eq!(
            build_binary_path_name(r#"C:\Tools.exe Dir\svc.exe --flag"#).unwrap(),
            r#"C:\Tools.exe Dir\svc.exe --flag"#
        );
        // 5. Already-quoted exe + flag: preserved verbatim.
        assert_eq!(
            build_binary_path_name(r#""C:\Program Files\App\svc.exe" --flag"#).unwrap(),
            r#""C:\Program Files\App\svc.exe" --flag"#
        );
        // 6. No `.exe`, spaces, no flags: whole string quoted.
        assert_eq!(
            build_binary_path_name(r#"C:\Program Files\App\svc"#).unwrap(),
            r#""C:\Program Files\App\svc""#
        );
    }

    #[test]
    fn binary_path_strictness_controls_absolute_traversal_and_first_boundary() {
        // FIRST boundary wins: the positional helper `.exe` is an
        // argument, never absorbed into the executable prefix.
        assert_eq!(
            build_binary_path_name(r"C:\bin\svc.exe C:\bin\helper.exe").unwrap(),
            r"C:\bin\svc.exe C:\bin\helper.exe"
        );
        // Pre-quoted form: unbalanced argument quotes rejected with
        // the same validation as the unquoted branch.
        assert!(build_binary_path_name(r#""C:\bin\svc.exe" "unterminated"#).is_err());
        // Relative and drive-relative executable paths rejected.
        assert!(build_binary_path_name("svc.exe").is_err());
        assert!(build_binary_path_name(r"C:svc.exe").is_err());
        assert!(build_binary_path_name(r"bin\svc.exe").is_err());
        assert!(build_binary_path_name(r"\bin\svc.exe").is_err());
        // Traversal segments rejected (unquoted and pre-quoted).
        assert!(build_binary_path_name(r"C:\bin\..\evil.exe").is_err());
        assert!(build_binary_path_name(r#""C:\bin\..\evil.exe" --flag"#).is_err());
        assert!(build_binary_path_name(r"C:\bin\.\svc.exe").is_err());
        // ANY ASCII control character rejected anywhere.
        for bad in [
            "C:\\bin\\svc.exe\r--flag",
            "C:\\bin\\svc.exe\n--flag",
            "C:\\bin\\svc.exe\t--flag",
            "C:\\bin\\svc\x7f.exe",
            "C:\\bin\\svc.exe --flag\u{1}",
        ] {
            assert!(
                build_binary_path_name(bad).is_err(),
                "{bad:?} must be rejected"
            );
        }
        // Spaced unquoted executable: only the exe prefix is quoted.
        assert_eq!(
            build_binary_path_name(r"C:\Program Files\My App\svc.exe --flag").unwrap(),
            r#""C:\Program Files\My App\svc.exe" --flag"#
        );
        // Spaced unquoted path + positional `.exe` arg is ambiguous:
        // reject, asking the caller to quote the executable path.
        assert!(build_binary_path_name(r"C:\Program Files\svc.exe C:\bin\helper.exe").is_err());
        // UNC and device paths are absolute and accepted.
        assert_eq!(
            build_binary_path_name(r"\\server\share\svc.exe --flag").unwrap(),
            r"\\server\share\svc.exe --flag"
        );
        assert_eq!(
            build_binary_path_name(r"\\?\C:\bin\svc.exe --flag").unwrap(),
            r"\\?\C:\bin\svc.exe --flag"
        );
        // Pre-quoted relative executable rejected.
        assert!(build_binary_path_name(r#""svc.exe" --flag"#).is_err());
        // R10: a relative-path positional `.exe` argument is never
        // absorbed into the executable — the FIRST boundary wins.
        assert_eq!(
            build_binary_path_name(r"C:\bin\svc.exe subdir\helper.exe").unwrap(),
            r"C:\bin\svc.exe subdir\helper.exe"
        );
        // R10: a forward-slash UNC path is NOT a CLI flag, so a
        // spaced executable followed by it is ambiguous (reject),
        // never silently treated as `//server/...` switch + exe.
        assert!(
            build_binary_path_name(r"C:\Program Files\svc.exe //server/share/helper.exe").is_err()
        );
        // R10: extended UNC validation strips `\\?\UNC\` FIRST —
        // `\\?\`/`UNC` never count as server/share.
        assert!(build_binary_path_name(r"\\?\UNC\server").is_err());
        assert!(build_binary_path_name(r"\\?\UNC\server\").is_err());
        assert!(build_binary_path_name(r"\\?\UNC\server\share").is_err());
        assert_eq!(
            build_binary_path_name(r"\\?\UNC\server\share\svc.exe --flag").unwrap(),
            r"\\?\UNC\server\share\svc.exe --flag"
        );
        // Plain UNC needs server + share + executable component.
        assert!(build_binary_path_name(r"\\server\share").is_err());
        assert!(build_binary_path_name(r"\\server").is_err());
    }

    #[test]
    fn empty_unc_remainder_rejected_unconditionally() {
        // R11-07: the >= 3 UNC component check applies even when
        // the remainder after the prefix is empty — bare `\\` and
        // `\\?\UNC\` have zero components, never server+share+exe.
        for bad in [r"\\", r"\\?\UNC\", r"\\?\UNC\server", r"\\?\UNC\server\"] {
            assert!(
                build_binary_path_name(bad).is_err(),
                "{bad:?} must be rejected (empty/short UNC remainder)"
            );
        }
        // Valid extended UNC still accepted, and the non-UNC device
        // form keeps its own (>= 2) rule rather than the UNC count.
        assert_eq!(
            build_binary_path_name(r"\\?\UNC\server\share\svc.exe --flag").unwrap(),
            r"\\?\UNC\server\share\svc.exe --flag"
        );
        assert_eq!(
            build_binary_path_name(r"\\?\C:\bin\svc.exe --flag").unwrap(),
            r"\\?\C:\bin\svc.exe --flag"
        );
    }

    #[test]
    fn earliest_extension_boundary_wins_across_extension_types() {
        // R11-07: the EARLIEST boundary wins; a following
        // executable argument of a different extension type makes
        // the split explicit by quoting the executable.
        assert_eq!(
            build_binary_path_name(r"C:\bin\svc.exe helper.bat").unwrap(),
            r#""C:\bin\svc.exe" helper.bat"#
        );
        assert_eq!(
            build_binary_path_name(r"C:\bin\svc.exe helper.com").unwrap(),
            r#""C:\bin\svc.exe" helper.com"#
        );
        // Earlier `.bat` beats a later `.exe` even though `.exe` is
        // first in the extension list.
        assert_eq!(
            build_binary_path_name(r"C:\bin\svc.bat helper.exe").unwrap(),
            r#""C:\bin\svc.bat" helper.exe"#
        );
    }
}
