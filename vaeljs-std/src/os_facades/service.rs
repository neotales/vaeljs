//! Cross-platform OS service management facade (`vael:os/service`).

use std::io;

use thiserror::Error;

/// Service scope (`System` vs `User`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ServiceScope {
    /// System-wide service manager (`systemd --system`, `launchd system`, `rc.d`).
    System,
    /// Per-user service manager (`systemd --user`, `launchd gui/<uid>`).
    User,
}

/// Normalized service lifecycle state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ServiceState {
    /// Service is running / active.
    Active,
    /// Service is stopped / inactive.
    Inactive,
    /// Service failed or exited abnormally.
    Failed,
    /// Service is starting.
    Activating,
    /// Service is stopping.
    Deactivating,
    /// State could not be mapped cleanly.
    Unknown,
}

/// Normalized service status summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceInfo {
    /// Service / unit / label name.
    pub name: String,
    /// Optional human-readable description.
    pub description: Option<String>,
    /// Normalized lifecycle state.
    pub state: ServiceState,
    /// Whether the service is enabled at boot/login when known.
    pub enabled: Option<bool>,
    /// Main process PID when running and known.
    pub pid: Option<u32>,
}

/// Machine-readable error codes for [`ServiceError`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ServiceErrorCode {
    /// Service management is unsupported on this platform or scope.
    UnsupportedPlatform,
    /// Service manager is installed/compiled but inactive on this host.
    Unavailable,
    /// Caller supplied an invalid service name.
    InvalidInput,
    /// Service was not found.
    NotFound,
    /// Permission denied by the OS service manager.
    PermissionDenied,
    /// Command or output exceeded safety limits.
    LimitExceeded,
    /// Service manager subprocess failed.
    CommandFailed,
    /// Service manager subprocess timed out.
    Timeout,
    /// Too many synchronous service helpers are already running.
    Busy,
    /// Underlying system error.
    System,
}

impl ServiceErrorCode {
    /// Returns the stable `VAEL_*` error code string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnsupportedPlatform => "VAEL_UNSUPPORTED_PLATFORM",
            Self::Unavailable => "VAEL_SERVICE_UNAVAILABLE",
            Self::InvalidInput => "VAEL_SERVICE_INVALID_INPUT",
            Self::NotFound => "VAEL_SERVICE_NOT_FOUND",
            Self::PermissionDenied => "VAEL_SERVICE_PERMISSION_DENIED",
            Self::LimitExceeded => "VAEL_SERVICE_LIMIT_EXCEEDED",
            Self::CommandFailed => "VAEL_SERVICE_COMMAND_FAILED",
            Self::Timeout => "VAEL_SERVICE_TIMEOUT",
            Self::Busy => "VAEL_SERVICE_BUSY",
            Self::System => "VAEL_SERVICE_SYSTEM",
        }
    }
}

/// Errors returned by `vaeljs_std::os_facades::service`.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ServiceError {
    /// Platform or scope is unsupported.
    #[error("service management is not supported on this platform")]
    UnsupportedPlatform,
    /// Service manager is unavailable on this host.
    #[error("service manager unavailable: {0}")]
    Unavailable(&'static str),
    /// Invalid service identifier.
    #[error("invalid service name: {0}")]
    InvalidInput(&'static str),
    /// Service not found.
    #[error("service not found")]
    NotFound,
    /// Permission denied.
    #[error("service permission denied: {0}")]
    PermissionDenied(&'static str),
    /// Output exceeded bounds.
    #[error("service output limit exceeded")]
    LimitExceeded,
    /// Service command failed.
    #[error("service command failed (exit code: {0:?})")]
    CommandFailed(Option<i32>),
    /// Command timed out.
    #[error("service command timed out")]
    Timeout,
    /// Synchronous helper limit reached. The backend was not contacted.
    #[error("too many synchronous service operations are already running")]
    Busy,
    /// System I/O error.
    #[error("service system error: {0}")]
    System(#[from] io::Error),
}

impl ServiceError {
    /// Returns the stable [`ServiceErrorCode`] for this error.
    #[must_use]
    pub const fn code(&self) -> ServiceErrorCode {
        match self {
            Self::UnsupportedPlatform => ServiceErrorCode::UnsupportedPlatform,
            Self::Unavailable(_) => ServiceErrorCode::Unavailable,
            Self::InvalidInput(_) => ServiceErrorCode::InvalidInput,
            Self::NotFound => ServiceErrorCode::NotFound,
            Self::PermissionDenied(_) => ServiceErrorCode::PermissionDenied,
            Self::LimitExceeded => ServiceErrorCode::LimitExceeded,
            Self::CommandFailed(_) => ServiceErrorCode::CommandFailed,
            Self::Timeout => ServiceErrorCode::Timeout,
            Self::Busy => ServiceErrorCode::Busy,
            Self::System(_) => ServiceErrorCode::System,
        }
    }
}

/// Validates a cross-platform service identifier.
///
/// # Errors
///
/// Returns [`ServiceError::InvalidInput`] if empty, oversized, starting with
/// `'-'` or `'.'`, containing `".."`, or containing disallowed characters.
pub fn validate_service_name(name: &str) -> Result<(), ServiceError> {
    if name.is_empty() || name.len() > 256 {
        return Err(ServiceError::InvalidInput(
            "service name must be 1..=256 bytes",
        ));
    }
    if name.starts_with('-') || name.starts_with('.') || name.contains("..") {
        return Err(ServiceError::InvalidInput(
            "service name contains leading '-' / '.' or '..'",
        ));
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'@' | b':'))
    {
        return Err(ServiceError::InvalidInput(
            "service name contains disallowed characters",
        ));
    }
    Ok(())
}

/// Returns `true` when an OS service backend is compiled and available on this
/// host.
#[must_use]
pub fn is_available() -> bool {
    #[cfg(all(target_os = "linux", feature = "linux"))]
    {
        crate::linux::systemd::is_available()
    }
    #[cfg(all(target_os = "macos", feature = "darwin"))]
    {
        crate::darwin::launchd::is_available()
    }
    #[cfg(all(target_os = "freebsd", feature = "freebsd"))]
    {
        crate::freebsd::rc::is_available()
    }
    #[cfg(all(target_os = "windows", feature = "win32"))]
    {
        crate::win32::service::is_available()
    }
    #[cfg(not(any(
        all(target_os = "linux", feature = "linux"),
        all(target_os = "macos", feature = "darwin"),
        all(target_os = "freebsd", feature = "freebsd"),
        all(target_os = "windows", feature = "win32"),
    )))]
    {
        false
    }
}

/// Conservative timeout for synchronous service operations (`2_000` ms).
pub const SYNC_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(2_000);

/// Maximum concurrent synchronous service helper threads.
pub const MAX_SYNC_SERVICE_HELPERS: usize = 16;

static SYNC_SERVICE_HELPERS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

struct SyncHelperGuard;

impl SyncHelperGuard {
    fn try_acquire() -> Result<Self, ServiceError> {
        let mut current = SYNC_SERVICE_HELPERS.load(std::sync::atomic::Ordering::Acquire);
        loop {
            if current >= MAX_SYNC_SERVICE_HELPERS {
                return Err(ServiceError::Busy);
            }
            match SYNC_SERVICE_HELPERS.compare_exchange_weak(
                current,
                current + 1,
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
            ) {
                Ok(_) => return Ok(Self),
                Err(actual) => current = actual,
            }
        }
    }
}

impl Drop for SyncHelperGuard {
    fn drop(&mut self) {
        SYNC_SERVICE_HELPERS.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

std::thread_local! {
    static SYNC_DEADLINE: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

/// Remaining milliseconds of the current synchronous helper deadline, if any.
#[cfg_attr(not(all(target_os = "windows", feature = "win32")), allow(dead_code))]
pub(crate) fn remaining_sync_timeout_ms(default_ms: u32) -> u32 {
    SYNC_DEADLINE.with(|slot| {
        let Some(deadline) = slot.get() else {
            return default_ms;
        };
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        u32::try_from(left.as_millis())
            .unwrap_or(u32::MAX)
            .min(default_ms)
    })
}

/// Runs `work` on a helper thread and returns [`ServiceError::Timeout`] if it
/// does not finish within [`SYNC_TIMEOUT`].
///
/// A timeout stops waiting and leaves the backend service state indeterminate:
/// the helper may still be applying the requested transition. At most
/// [`MAX_SYNC_SERVICE_HELPERS`] helpers run at once; further sync callers
/// receive [`ServiceError::Busy`] immediately and do not occupy another thread.
///
/// Async callers should keep calling the service functions directly so they
/// retain the longer backend command timeout.
pub fn run_sync<T, F>(work: F) -> Result<T, ServiceError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, ServiceError> + Send + 'static,
{
    let slot = SyncHelperGuard::try_acquire()?;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let deadline = std::time::Instant::now() + SYNC_TIMEOUT;
    if let Err(err) = std::thread::Builder::new()
        .name("vael-service-sync".to_owned())
        .spawn(move || {
            let _slot = slot;
            SYNC_DEADLINE.with(|cell| cell.set(Some(deadline)));
            let result = work();
            SYNC_DEADLINE.with(|cell| cell.set(None));
            let _ = tx.send(result);
        })
    {
        return Err(ServiceError::System(err));
    }
    match rx.recv_timeout(SYNC_TIMEOUT) {
        Ok(res) => res,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err(ServiceError::Timeout),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err(ServiceError::System(
            std::io::Error::other("service sync worker disconnected"),
        )),
    }
}

/// Lists services visible in `scope`.
///
/// # Errors
///
/// Returns [`ServiceError::UnsupportedPlatform`] if unsupported or
/// [`ServiceError`] on backend failure.
pub fn list(scope: ServiceScope) -> Result<Vec<ServiceInfo>, ServiceError> {
    #[cfg(all(target_os = "linux", feature = "linux"))]
    {
        linux_backend::list(scope)
    }
    #[cfg(all(target_os = "macos", feature = "darwin"))]
    {
        darwin_backend::list(scope)
    }
    #[cfg(all(target_os = "freebsd", feature = "freebsd"))]
    {
        freebsd_backend::list(scope)
    }
    #[cfg(all(target_os = "windows", feature = "win32"))]
    {
        win32_backend::list(scope)
    }
    #[cfg(not(any(
        all(target_os = "linux", feature = "linux"),
        all(target_os = "macos", feature = "darwin"),
        all(target_os = "freebsd", feature = "freebsd"),
        all(target_os = "windows", feature = "win32"),
    )))]
    {
        let _ = scope;
        Err(ServiceError::UnsupportedPlatform)
    }
}

/// Returns detailed status for `name` in `scope`.
///
/// # Errors
///
/// Returns [`ServiceError`] on invalid name, unsupported platform, or backend
/// failure.
pub fn status(scope: ServiceScope, name: &str) -> Result<ServiceInfo, ServiceError> {
    validate_service_name(name)?;
    #[cfg(all(target_os = "linux", feature = "linux"))]
    {
        linux_backend::status(scope, name)
    }
    #[cfg(all(target_os = "macos", feature = "darwin"))]
    {
        darwin_backend::status(scope, name)
    }
    #[cfg(all(target_os = "freebsd", feature = "freebsd"))]
    {
        freebsd_backend::status(scope, name)
    }
    #[cfg(all(target_os = "windows", feature = "win32"))]
    {
        win32_backend::status(scope, name)
    }
    #[cfg(not(any(
        all(target_os = "linux", feature = "linux"),
        all(target_os = "macos", feature = "darwin"),
        all(target_os = "freebsd", feature = "freebsd"),
        all(target_os = "windows", feature = "win32"),
    )))]
    {
        let _ = scope;
        Err(ServiceError::UnsupportedPlatform)
    }
}

/// Returns `true` if `name` is currently running / active.
///
/// # Errors
///
/// Returns [`ServiceError`] on invalid name, unsupported platform, or backend
/// failure.
pub fn is_active(scope: ServiceScope, name: &str) -> Result<bool, ServiceError> {
    validate_service_name(name)?;
    #[cfg(all(target_os = "linux", feature = "linux"))]
    {
        crate::linux::systemd::is_active(linux_backend::map_scope(scope), name)
            .map_err(linux_backend::map_err)
    }
    #[cfg(all(target_os = "macos", feature = "darwin"))]
    {
        let info = darwin_backend::status(scope, name)?;
        Ok(info.state == ServiceState::Active)
    }
    #[cfg(all(target_os = "freebsd", feature = "freebsd"))]
    {
        let info = freebsd_backend::status(scope, name)?;
        Ok(info.state == ServiceState::Active)
    }
    #[cfg(all(target_os = "windows", feature = "win32"))]
    {
        let info = win32_backend::status(scope, name)?;
        Ok(info.state == ServiceState::Active)
    }
    #[cfg(not(any(
        all(target_os = "linux", feature = "linux"),
        all(target_os = "macos", feature = "darwin"),
        all(target_os = "freebsd", feature = "freebsd"),
        all(target_os = "windows", feature = "win32"),
    )))]
    {
        let _ = scope;
        Err(ServiceError::UnsupportedPlatform)
    }
}

/// Returns `true` if `name` is enabled for automatic startup.
///
/// # Errors
///
/// Returns [`ServiceError`] on invalid name, unsupported platform, or backend
/// failure.
pub fn is_enabled(scope: ServiceScope, name: &str) -> Result<bool, ServiceError> {
    validate_service_name(name)?;
    #[cfg(all(target_os = "linux", feature = "linux"))]
    {
        crate::linux::systemd::is_enabled(linux_backend::map_scope(scope), name)
            .map_err(linux_backend::map_err)
    }
    #[cfg(all(target_os = "freebsd", feature = "freebsd"))]
    {
        freebsd_backend::is_enabled(scope, name)
    }
    #[cfg(all(target_os = "windows", feature = "win32"))]
    {
        win32_backend::is_enabled(scope, name)
    }
    #[cfg(not(any(
        all(target_os = "linux", feature = "linux"),
        all(target_os = "freebsd", feature = "freebsd"),
        all(target_os = "windows", feature = "win32"),
    )))]
    {
        let _ = scope;
        Err(ServiceError::UnsupportedPlatform)
    }
}

/// Starts service `name`.
///
/// # Errors
///
/// Returns [`ServiceError`] on invalid name, unsupported platform, or backend
/// failure.
pub fn start(scope: ServiceScope, name: &str) -> Result<(), ServiceError> {
    validate_service_name(name)?;
    #[cfg(all(target_os = "linux", feature = "linux"))]
    {
        crate::linux::systemd::start(linux_backend::map_scope(scope), name)
            .map_err(linux_backend::map_err)
    }
    #[cfg(all(target_os = "macos", feature = "darwin"))]
    {
        crate::darwin::launchd::kickstart(darwin_backend::map_scope(scope), name, false)
            .map_err(darwin_backend::map_err)
    }
    #[cfg(all(target_os = "freebsd", feature = "freebsd"))]
    {
        freebsd_backend::ensure_system(scope)?;
        crate::freebsd::rc::start(name).map_err(freebsd_backend::map_err)
    }
    #[cfg(all(target_os = "windows", feature = "win32"))]
    {
        win32_backend::ensure_system(scope)?;
        crate::win32::service::start(name, &[]).map_err(win32_backend::map_err)
    }
    #[cfg(not(any(
        all(target_os = "linux", feature = "linux"),
        all(target_os = "macos", feature = "darwin"),
        all(target_os = "freebsd", feature = "freebsd"),
        all(target_os = "windows", feature = "win32"),
    )))]
    {
        let _ = scope;
        Err(ServiceError::UnsupportedPlatform)
    }
}

/// Stops service `name`.
///
/// # Errors
///
/// Returns [`ServiceError`] on invalid name, unsupported platform, or backend
/// failure.
pub fn stop(scope: ServiceScope, name: &str) -> Result<(), ServiceError> {
    validate_service_name(name)?;
    #[cfg(all(target_os = "linux", feature = "linux"))]
    {
        crate::linux::systemd::stop(linux_backend::map_scope(scope), name)
            .map_err(linux_backend::map_err)
    }
    #[cfg(all(target_os = "macos", feature = "darwin"))]
    {
        crate::darwin::launchd::bootout(darwin_backend::map_scope(scope), name)
            .map_err(darwin_backend::map_err)
    }
    #[cfg(all(target_os = "freebsd", feature = "freebsd"))]
    {
        freebsd_backend::ensure_system(scope)?;
        crate::freebsd::rc::stop(name).map_err(freebsd_backend::map_err)
    }
    #[cfg(all(target_os = "windows", feature = "win32"))]
    {
        win32_backend::ensure_system(scope)?;
        crate::win32::service::stop(name)
            .map(|_| ())
            .map_err(win32_backend::map_err)
    }
    #[cfg(not(any(
        all(target_os = "linux", feature = "linux"),
        all(target_os = "macos", feature = "darwin"),
        all(target_os = "freebsd", feature = "freebsd"),
        all(target_os = "windows", feature = "win32"),
    )))]
    {
        let _ = scope;
        Err(ServiceError::UnsupportedPlatform)
    }
}

/// Restarts service `name`.
///
/// # Errors
///
/// Returns [`ServiceError`] on invalid name, unsupported platform, or backend
/// failure.
pub fn restart(scope: ServiceScope, name: &str) -> Result<(), ServiceError> {
    validate_service_name(name)?;
    #[cfg(all(target_os = "linux", feature = "linux"))]
    {
        crate::linux::systemd::restart(linux_backend::map_scope(scope), name)
            .map_err(linux_backend::map_err)
    }
    #[cfg(all(target_os = "macos", feature = "darwin"))]
    {
        crate::darwin::launchd::kickstart(darwin_backend::map_scope(scope), name, true)
            .map_err(darwin_backend::map_err)
    }
    #[cfg(all(target_os = "freebsd", feature = "freebsd"))]
    {
        freebsd_backend::ensure_system(scope)?;
        crate::freebsd::rc::restart(name).map_err(freebsd_backend::map_err)
    }
    #[cfg(all(target_os = "windows", feature = "win32"))]
    {
        win32_backend::ensure_system(scope)?;
        let timeout_ms = remaining_sync_timeout_ms(30_000);
        if timeout_ms == 0 {
            return Err(ServiceError::Timeout);
        }
        crate::win32::service::restart(name, timeout_ms)
            .map(|_| ())
            .map_err(win32_backend::map_err)
    }
    #[cfg(not(any(
        all(target_os = "linux", feature = "linux"),
        all(target_os = "macos", feature = "darwin"),
        all(target_os = "freebsd", feature = "freebsd"),
        all(target_os = "windows", feature = "win32"),
    )))]
    {
        let _ = scope;
        Err(ServiceError::UnsupportedPlatform)
    }
}

/// Reloads service `name` configuration.
///
/// # Errors
///
/// Returns [`ServiceError`] on invalid name, unsupported platform, or backend
/// failure.
pub fn reload(scope: ServiceScope, name: &str) -> Result<(), ServiceError> {
    validate_service_name(name)?;
    #[cfg(all(target_os = "linux", feature = "linux"))]
    {
        crate::linux::systemd::reload(linux_backend::map_scope(scope), name)
            .map_err(linux_backend::map_err)
    }
    #[cfg(all(target_os = "freebsd", feature = "freebsd"))]
    {
        freebsd_backend::ensure_system(scope)?;
        crate::freebsd::rc::reload(name).map_err(freebsd_backend::map_err)
    }
    #[cfg(not(any(
        all(target_os = "linux", feature = "linux"),
        all(target_os = "freebsd", feature = "freebsd"),
    )))]
    {
        let _ = scope;
        Err(ServiceError::UnsupportedPlatform)
    }
}

/// Enables service `name` to start automatically.
///
/// # Errors
///
/// Returns [`ServiceError`] on invalid name, unsupported platform, or backend
/// failure.
pub fn enable(scope: ServiceScope, name: &str) -> Result<(), ServiceError> {
    validate_service_name(name)?;
    #[cfg(all(target_os = "linux", feature = "linux"))]
    {
        crate::linux::systemd::enable(linux_backend::map_scope(scope), name)
            .map_err(linux_backend::map_err)
    }
    #[cfg(all(target_os = "macos", feature = "darwin"))]
    {
        crate::darwin::launchd::enable(darwin_backend::map_scope(scope), name)
            .map_err(darwin_backend::map_err)
    }
    #[cfg(all(target_os = "freebsd", feature = "freebsd"))]
    {
        freebsd_backend::ensure_system(scope)?;
        crate::freebsd::rc::enable(name).map_err(freebsd_backend::map_err)
    }
    #[cfg(all(target_os = "windows", feature = "win32"))]
    {
        win32_backend::ensure_system(scope)?;
        crate::win32::service::set_start_type(name, crate::win32::service::ServiceStartType::Auto)
            .map_err(win32_backend::map_err)
    }
    #[cfg(not(any(
        all(target_os = "linux", feature = "linux"),
        all(target_os = "macos", feature = "darwin"),
        all(target_os = "freebsd", feature = "freebsd"),
        all(target_os = "windows", feature = "win32"),
    )))]
    {
        let _ = scope;
        Err(ServiceError::UnsupportedPlatform)
    }
}

/// Disables automatic startup for service `name`.
///
/// # Errors
///
/// Returns [`ServiceError`] on invalid name, unsupported platform, or backend
/// failure.
pub fn disable(scope: ServiceScope, name: &str) -> Result<(), ServiceError> {
    validate_service_name(name)?;
    #[cfg(all(target_os = "linux", feature = "linux"))]
    {
        crate::linux::systemd::disable(linux_backend::map_scope(scope), name)
            .map_err(linux_backend::map_err)
    }
    #[cfg(all(target_os = "macos", feature = "darwin"))]
    {
        crate::darwin::launchd::disable(darwin_backend::map_scope(scope), name)
            .map_err(darwin_backend::map_err)
    }
    #[cfg(all(target_os = "freebsd", feature = "freebsd"))]
    {
        freebsd_backend::ensure_system(scope)?;
        crate::freebsd::rc::disable(name).map_err(freebsd_backend::map_err)
    }
    #[cfg(all(target_os = "windows", feature = "win32"))]
    {
        win32_backend::ensure_system(scope)?;
        crate::win32::service::set_start_type(
            name,
            crate::win32::service::ServiceStartType::Disabled,
        )
        .map_err(win32_backend::map_err)
    }
    #[cfg(not(any(
        all(target_os = "linux", feature = "linux"),
        all(target_os = "macos", feature = "darwin"),
        all(target_os = "freebsd", feature = "freebsd"),
        all(target_os = "windows", feature = "win32"),
    )))]
    {
        let _ = scope;
        Err(ServiceError::UnsupportedPlatform)
    }
}

#[cfg(all(target_os = "linux", feature = "linux"))]
mod linux_backend {
    use super::{ServiceError, ServiceInfo, ServiceScope, ServiceState};
    use crate::linux::{LinuxError, systemd};

    pub(super) const fn map_scope(scope: ServiceScope) -> systemd::Scope {
        match scope {
            ServiceScope::System => systemd::Scope::System,
            ServiceScope::User => systemd::Scope::User,
        }
    }

    pub(super) fn map_state(active: &str) -> ServiceState {
        match active {
            "active" => ServiceState::Active,
            "inactive" => ServiceState::Inactive,
            "failed" => ServiceState::Failed,
            "activating" => ServiceState::Activating,
            "deactivating" => ServiceState::Deactivating,
            _ => ServiceState::Unknown,
        }
    }

    pub(super) fn map_err(err: LinuxError) -> ServiceError {
        match err {
            LinuxError::UnsupportedPlatform => ServiceError::UnsupportedPlatform,
            LinuxError::Unavailable(m) => ServiceError::Unavailable(m),
            LinuxError::InvalidInput(m) => ServiceError::InvalidInput(m),
            LinuxError::NotFound => ServiceError::NotFound,
            LinuxError::PermissionDenied(m) => ServiceError::PermissionDenied(m),
            LinuxError::LimitExceeded(_) => ServiceError::LimitExceeded,
            LinuxError::CommandFailed { exit_code, .. } => ServiceError::CommandFailed(exit_code),
            LinuxError::Timeout(_) => ServiceError::Timeout,
            LinuxError::InvalidFormat(_) => ServiceError::CommandFailed(None),
            LinuxError::System(io) => ServiceError::System(io),
        }
    }

    pub(super) fn list(scope: ServiceScope) -> Result<Vec<ServiceInfo>, ServiceError> {
        let units = systemd::list(map_scope(scope)).map_err(map_err)?;
        Ok(units
            .into_iter()
            .map(|u| ServiceInfo {
                name: u.unit,
                description: (!u.description.is_empty()).then_some(u.description),
                state: map_state(&u.active),
                enabled: None,
                pid: None,
            })
            .collect())
    }

    pub(super) fn status(scope: ServiceScope, name: &str) -> Result<ServiceInfo, ServiceError> {
        let st = systemd::unit_status(map_scope(scope), name).map_err(map_err)?;
        let enabled = st.unit_file_state.as_deref().map(|s| s == "enabled");
        Ok(ServiceInfo {
            name: if st.id.is_empty() {
                name.to_owned()
            } else {
                st.id
            },
            description: (!st.description.is_empty()).then_some(st.description),
            state: map_state(&st.active_state),
            enabled,
            pid: st.main_pid,
        })
    }
}

#[cfg(all(target_os = "macos", feature = "darwin"))]
mod darwin_backend {
    use super::{ServiceError, ServiceInfo, ServiceScope, ServiceState};
    use crate::darwin::{DarwinError, keychain, launchd};

    pub(super) fn map_scope(scope: ServiceScope) -> launchd::Domain {
        match scope {
            ServiceScope::System => launchd::Domain::System,
            ServiceScope::User => launchd::Domain::Gui(keychain::current_euid()),
        }
    }

    pub(super) fn map_err(err: DarwinError) -> ServiceError {
        match err {
            DarwinError::UnsupportedPlatform => ServiceError::UnsupportedPlatform,
            DarwinError::InvalidInput(m) => ServiceError::InvalidInput(m),
            DarwinError::NotFound => ServiceError::NotFound,
            DarwinError::PermissionDenied(m) => ServiceError::PermissionDenied(m),
            DarwinError::InteractionRequired => {
                ServiceError::PermissionDenied("macOS user interaction required")
            }
            DarwinError::LimitExceeded(_) => ServiceError::LimitExceeded,
            DarwinError::CommandFailed { exit_code, .. } => ServiceError::CommandFailed(exit_code),
            DarwinError::Timeout(_) => ServiceError::Timeout,
            DarwinError::InvalidFormat(_) => ServiceError::CommandFailed(None),
            DarwinError::System(io) => ServiceError::System(io),
        }
    }

    pub(super) fn list(scope: ServiceScope) -> Result<Vec<ServiceInfo>, ServiceError> {
        let jobs = launchd::list(Some(map_scope(scope))).map_err(map_err)?;
        Ok(jobs
            .into_iter()
            .map(|j| ServiceInfo {
                name: j.label,
                description: None,
                state: if j.pid.is_some() {
                    ServiceState::Active
                } else if j.status != 0 {
                    ServiceState::Failed
                } else {
                    ServiceState::Inactive
                },
                enabled: None,
                pid: j.pid,
            })
            .collect())
    }

    pub(super) fn status(scope: ServiceScope, name: &str) -> Result<ServiceInfo, ServiceError> {
        let st = launchd::status(map_scope(scope), name).map_err(map_err)?;
        let state = match st.state.as_str() {
            "running" => ServiceState::Active,
            "waiting" | "not running" => ServiceState::Inactive,
            _ => ServiceState::Unknown,
        };
        Ok(ServiceInfo {
            name: st.label,
            description: st.program,
            state,
            enabled: None,
            pid: st.pid,
        })
    }
}

#[cfg(all(target_os = "freebsd", feature = "freebsd"))]
mod freebsd_backend {
    use super::{ServiceError, ServiceInfo, ServiceScope, ServiceState};
    use crate::freebsd::{FreeBsdError, rc};

    pub(super) fn ensure_system(scope: ServiceScope) -> Result<(), ServiceError> {
        if scope == ServiceScope::User {
            Err(ServiceError::UnsupportedPlatform)
        } else {
            Ok(())
        }
    }

    pub(super) fn map_err(err: FreeBsdError) -> ServiceError {
        match err {
            FreeBsdError::UnsupportedPlatform => ServiceError::UnsupportedPlatform,
            FreeBsdError::InvalidInput(m) => ServiceError::InvalidInput(m),
            FreeBsdError::NotFound => ServiceError::NotFound,
            FreeBsdError::PermissionDenied(m) => ServiceError::PermissionDenied(m),
            FreeBsdError::LimitExceeded(_) => ServiceError::LimitExceeded,
            FreeBsdError::CommandFailed { exit_code, .. } => ServiceError::CommandFailed(exit_code),
            FreeBsdError::Timeout(_) => ServiceError::Timeout,
            FreeBsdError::InvalidFormat(_) => ServiceError::CommandFailed(None),
            FreeBsdError::System(io) => ServiceError::System(io),
        }
    }

    pub(super) fn list(scope: ServiceScope) -> Result<Vec<ServiceInfo>, ServiceError> {
        ensure_system(scope)?;
        let names = rc::list().map_err(map_err)?;
        Ok(names
            .into_iter()
            .map(|name| ServiceInfo {
                name,
                description: None,
                state: ServiceState::Unknown,
                enabled: None,
                pid: None,
            })
            .collect())
    }

    pub(super) fn status(scope: ServiceScope, name: &str) -> Result<ServiceInfo, ServiceError> {
        ensure_system(scope)?;
        let st = rc::status(name).map_err(map_err)?;
        Ok(ServiceInfo {
            name: st.service,
            description: None,
            state: if st.running {
                ServiceState::Active
            } else {
                ServiceState::Inactive
            },
            enabled: None,
            pid: st.pid,
        })
    }

    pub(super) fn is_enabled(scope: ServiceScope, name: &str) -> Result<bool, ServiceError> {
        ensure_system(scope)?;
        let vars = rc::rcvar(name).map_err(map_err)?;
        Ok(vars
            .iter()
            .any(|v| v.name.ends_with("_enable") && v.value.eq_ignore_ascii_case("yes")))
    }
}

#[cfg(all(target_os = "windows", feature = "win32"))]
mod win32_backend {
    use std::io;

    use super::{ServiceError, ServiceInfo, ServiceScope, ServiceState};
    use crate::win32::{Win32Error, service as win_svc};

    pub(super) fn ensure_system(scope: ServiceScope) -> Result<(), ServiceError> {
        if scope == ServiceScope::User {
            Err(ServiceError::UnsupportedPlatform)
        } else {
            Ok(())
        }
    }

    const fn map_state(state: win_svc::ServiceState) -> ServiceState {
        match state {
            win_svc::ServiceState::Running => ServiceState::Active,
            win_svc::ServiceState::Stopped => ServiceState::Inactive,
            win_svc::ServiceState::StartPending | win_svc::ServiceState::ContinuePending => {
                ServiceState::Activating
            }
            win_svc::ServiceState::StopPending | win_svc::ServiceState::PausePending => {
                ServiceState::Deactivating
            }
            win_svc::ServiceState::Paused | win_svc::ServiceState::Unknown(_) => {
                ServiceState::Unknown
            }
        }
    }

    pub(super) fn map_err(err: Win32Error) -> ServiceError {
        match err {
            Win32Error::UnsupportedPlatform => ServiceError::UnsupportedPlatform,
            Win32Error::AccessDenied => ServiceError::PermissionDenied("windows SCM access denied"),
            Win32Error::NotFound => ServiceError::NotFound,
            Win32Error::InvalidArgument(_) => {
                ServiceError::InvalidInput("invalid windows service argument")
            }
            Win32Error::LimitExceeded(_) => ServiceError::Busy,
            Win32Error::Timeout => ServiceError::Timeout,
            Win32Error::AlreadyExists => ServiceError::CommandFailed(None),
            Win32Error::System { code, .. } => {
                ServiceError::System(io::Error::from_raw_os_error(code as i32))
            }
        }
    }

    pub(super) fn list(scope: ServiceScope) -> Result<Vec<ServiceInfo>, ServiceError> {
        ensure_system(scope)?;
        let items = win_svc::list().map_err(map_err)?;
        Ok(items
            .into_iter()
            .map(|s| ServiceInfo {
                name: s.name,
                description: s.display_name,
                state: map_state(s.state),
                enabled: None,
                pid: s.pid,
            })
            .collect())
    }

    pub(super) fn status(scope: ServiceScope, name: &str) -> Result<ServiceInfo, ServiceError> {
        ensure_system(scope)?;
        let st = win_svc::status(name).map_err(map_err)?;
        let cfg = win_svc::config(name).ok();
        let enabled = cfg.as_ref().map(|c| {
            matches!(
                c.start_type,
                win_svc::ServiceStartType::Auto
                    | win_svc::ServiceStartType::Boot
                    | win_svc::ServiceStartType::System
            )
        });
        let description = cfg
            .and_then(|c| (!c.display_name.is_empty()).then_some(c.display_name))
            .or(st.display_name);
        Ok(ServiceInfo {
            name: st.name,
            description,
            state: map_state(st.state),
            enabled,
            pid: st.pid,
        })
    }

    pub(super) fn is_enabled(scope: ServiceScope, name: &str) -> Result<bool, ServiceError> {
        ensure_system(scope)?;
        let cfg = win_svc::config(name).map_err(map_err)?;
        Ok(matches!(
            cfg.start_type,
            win_svc::ServiceStartType::Auto
                | win_svc::ServiceStartType::Boot
                | win_svc::ServiceStartType::System
        ))
    }
}
