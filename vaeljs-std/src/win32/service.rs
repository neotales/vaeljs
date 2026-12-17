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
    let cur = status(name)?;
    if cur.state != ServiceState::Stopped {
        stop(name)?;
        wait_until(name, ServiceState::Stopped, deadline)?;
    }
    if std::time::Instant::now() >= deadline {
        return Err(Win32Error::Timeout);
    }
    start(name, &[])?;
    wait_until(name, ServiceState::Running, deadline)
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
        let st = status(name)?;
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
        let st = status(name)?;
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
                    return Ok(out);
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

    pub(super) fn status(name: &str) -> Result<ServiceStatus, Win32Error> {
        let scm = open_scm(SC_MANAGER_CONNECT)?;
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
        Ok(status_from_process(name.to_owned(), None, &ssp))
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
        // SAFETY: `ptrs` points to live NUL-terminated UTF-16 vectors for the duration of `StartServiceW`.
        let ok = unsafe { StartServiceW(svc.0, u32::try_from(ptrs.len()).unwrap_or(0), argv_ptr) };
        if ok == 0 {
            // SAFETY: Immediate `GetLastError`.
            return Err(Win32Error::from_win32(unsafe { GetLastError() }));
        }
        Ok(())
    }

    pub(super) fn stop(name: &str) -> Result<ServiceStatus, Win32Error> {
        let scm = open_scm(SC_MANAGER_CONNECT)?;
        let svc = open_service(&scm, name, SERVICE_STOP | SERVICE_QUERY_STATUS)?;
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
        let wide_bin = to_wide_nul(&opts.binary_path)?;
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
        let svc = open_service(&scm, name, SERVICE_ALL_ACCESS)?;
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
