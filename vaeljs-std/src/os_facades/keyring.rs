//! Cross-platform OS keyring / secret storage facade (`vael:os/keyring`).

use std::io;

use thiserror::Error;
use zeroize::Zeroizing;

/// Keyring backend selection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum KeyringBackend {
    /// Automatically choose the platform default (`libsecret` -> Linux kernel
    /// keyring fallback on Linux; Keychain Services on macOS).
    #[default]
    Auto,
    /// Linux freedesktop.org Secret Service (`vael:linux/libsecret`).
    Libsecret,
    /// Linux kernel session keyring (`vael:linux/keyring`).
    LinuxKernel,
    /// macOS Keychain Services (`vael:darwin/keychain`).
    DarwinKeychain,
    /// Windows Credential Manager (`vael:win32/cred`).
    Win32Cred,
}

impl KeyringBackend {
    /// Returns the canonical lowercase backend identifier string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Libsecret => "libsecret",
            Self::LinuxKernel => "linux-kernel",
            Self::DarwinKeychain => "darwin-keychain",
            Self::Win32Cred => "win32-cred",
        }
    }
}

/// Returns the active default [`KeyringBackend`] for this host, or
/// [`KeyringBackend::Auto`] when no host backend is available.
#[must_use]
pub fn backend() -> KeyringBackend {
    #[cfg(all(target_os = "linux", feature = "linux"))]
    {
        if linux_secret_service_available() {
            KeyringBackend::Libsecret
        } else if crate::linux::keyring::is_available() {
            KeyringBackend::LinuxKernel
        } else {
            KeyringBackend::Auto
        }
    }
    #[cfg(all(target_os = "macos", feature = "darwin"))]
    {
        if crate::darwin::keychain::is_available() {
            KeyringBackend::DarwinKeychain
        } else {
            KeyringBackend::Auto
        }
    }
    #[cfg(all(target_os = "windows", feature = "win32"))]
    {
        if crate::win32::cred::is_available() {
            KeyringBackend::Win32Cred
        } else {
            KeyringBackend::Auto
        }
    }
    #[cfg(not(any(
        all(target_os = "linux", feature = "linux"),
        all(target_os = "macos", feature = "darwin"),
        all(target_os = "windows", feature = "win32"),
    )))]
    {
        KeyringBackend::Auto
    }
}

/// Optional attributes passed to [`save_secret`], [`get_secret`], and
/// [`list_secrets`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyringOptions {
    /// Explicit backend override (defaults to [`KeyringBackend::Auto`]).
    pub backend: KeyringBackend,
    /// Optional human-readable label.
    pub label: Option<String>,
    /// Optional item comment (macOS Keychain).
    pub comment: Option<String>,
    /// Optional Keychain access group (macOS Keychain).
    pub access_group: Option<String>,
}

/// Metadata entry returned by [`list_secrets`] (never contains secret bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyringEntry {
    /// Service name.
    pub service: String,
    /// Account name.
    pub account: String,
    /// Optional label.
    pub label: Option<String>,
}

/// Machine-readable error codes for [`KeyringError`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum KeyringErrorCode {
    /// Keyring is unsupported on this platform.
    UnsupportedPlatform,
    /// Keyring backend is unavailable on this host (e.g. headless Linux without D-Bus).
    Unavailable,
    /// Invalid `service`, `account`, or option value.
    InvalidInput,
    /// Secret payload exceeded safety size limits.
    LimitExceeded,
    /// OS keyring denied permission or requires interaction.
    PermissionDenied,
    /// Stored secret is not valid UTF-8.
    InvalidFormat,
    /// Underlying OS keyring error.
    System,
}

impl KeyringErrorCode {
    /// Returns the stable `VAEL_*` error code string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnsupportedPlatform => "VAEL_UNSUPPORTED_PLATFORM",
            Self::Unavailable => "VAEL_KEYRING_UNAVAILABLE",
            Self::InvalidInput => "VAEL_KEYRING_INVALID_INPUT",
            Self::LimitExceeded => "VAEL_KEYRING_LIMIT_EXCEEDED",
            Self::PermissionDenied => "VAEL_KEYRING_PERMISSION_DENIED",
            Self::InvalidFormat => "VAEL_KEYRING_INVALID_FORMAT",
            Self::System => "VAEL_KEYRING_SYSTEM",
        }
    }
}

/// Errors returned by `vaeljs_std::os_facades::keyring`.
///
/// Error messages never echo caller secrets or sensitive input strings.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum KeyringError {
    /// Platform is unsupported.
    #[error("keyring is not supported on this platform")]
    UnsupportedPlatform,
    /// Keyring backend is unavailable on this host.
    #[error("keyring backend unavailable: {0}")]
    Unavailable(&'static str),
    /// Invalid identifier or argument.
    #[error("invalid keyring argument: {0}")]
    InvalidInput(&'static str),
    /// Payload or listing exceeded safety limits.
    #[error("keyring safety limit exceeded: {0}")]
    LimitExceeded(&'static str),
    /// Permission denied or user interaction required.
    #[error("keyring access denied: {0}")]
    PermissionDenied(&'static str),
    /// Invalid UTF-8 secret string.
    #[error("invalid keyring secret format: {0}")]
    InvalidFormat(&'static str),
    /// Underlying OS failure.
    #[error("keyring system error: {0}")]
    System(#[from] io::Error),
}

impl KeyringError {
    /// Returns the stable [`KeyringErrorCode`] for this error.
    #[must_use]
    pub const fn code(&self) -> KeyringErrorCode {
        match self {
            Self::UnsupportedPlatform => KeyringErrorCode::UnsupportedPlatform,
            Self::Unavailable(_) => KeyringErrorCode::Unavailable,
            Self::InvalidInput(_) => KeyringErrorCode::InvalidInput,
            Self::LimitExceeded(_) => KeyringErrorCode::LimitExceeded,
            Self::PermissionDenied(_) => KeyringErrorCode::PermissionDenied,
            Self::InvalidFormat(_) => KeyringErrorCode::InvalidFormat,
            Self::System(_) => KeyringErrorCode::System,
        }
    }
}

fn validate_identifier(value: &str) -> Result<(), KeyringError> {
    if value.is_empty() || value.len() > 1024 {
        return Err(KeyringError::InvalidInput(
            "identifier must be 1..=1024 bytes",
        ));
    }
    if value.bytes().any(|b| b == 0 || b < 0x20 || b == 0x7f) {
        return Err(KeyringError::InvalidInput(
            "identifier contains NUL or control characters",
        ));
    }
    Ok(())
}

/// One process-wide lock so cold `is_available` and Linux auto-selection share
/// a single blocking Secret Service probe.
#[cfg(all(target_os = "linux", feature = "linux"))]
pub(super) static LINUX_KEYRING_PROBE: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(all(target_os = "linux", feature = "linux"))]
fn linux_secret_service_available() -> bool {
    use std::time::{Duration, Instant};
    struct Cache {
        value: bool,
        at: Instant,
    }
    static CACHED: std::sync::Mutex<Option<Cache>> = std::sync::Mutex::new(None);
    if let Ok(guard) = CACHED.lock()
        && let Some(cached) = guard.as_ref()
        && Instant::now().saturating_duration_since(cached.at) < Duration::from_secs(5)
    {
        return cached.value;
    }
    // Live Secret Service round trip (not the cheap library-presence
    // check): an unavailable/hung daemon must fall back cleanly to
    // the Linux kernel keyring instead of being selected and then
    // failing every operation.
    let value = crate::linux::libsecret::probe();
    let at = Instant::now();
    if let Ok(mut guard) = CACHED.lock() {
        *guard = Some(Cache { value, at });
    }
    value
}

fn probe_available() -> bool {
    #[cfg(all(target_os = "linux", feature = "linux"))]
    {
        linux_secret_service_available() || crate::linux::keyring::is_available()
    }
    #[cfg(all(target_os = "macos", feature = "darwin"))]
    {
        crate::darwin::keychain::is_available()
    }
    #[cfg(all(target_os = "windows", feature = "win32"))]
    {
        crate::win32::cred::is_available()
    }
    #[cfg(not(any(
        all(target_os = "linux", feature = "linux"),
        all(target_os = "macos", feature = "darwin"),
        all(target_os = "windows", feature = "win32"),
    )))]
    {
        false
    }
}

/// Returns `true` when at least one OS keyring backend is available on this
/// host.
///
/// The probe is cached for the process lifetime so repeated `isAvailable()`
/// calls do not repeat a blocking Secret Service / D-Bus round-trip.
#[must_use]
pub fn is_available() -> bool {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    struct Cache {
        value: bool,
        at: Instant,
    }
    static CACHED: Mutex<Option<Cache>> = Mutex::new(None);
    #[cfg(all(target_os = "linux", feature = "linux"))]
    let _probe = LINUX_KEYRING_PROBE
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    #[cfg(not(all(target_os = "linux", feature = "linux")))]
    let _probe = {
        static PROBE: Mutex<()> = Mutex::new(());
        PROBE.lock().unwrap_or_else(|err| err.into_inner())
    };
    if let Ok(guard) = CACHED.lock()
        && let Some(cached) = guard.as_ref()
        && Instant::now().saturating_duration_since(cached.at) < Duration::from_secs(5)
    {
        return cached.value;
    }
    let value = probe_available();
    let at = Instant::now();
    if let Ok(mut guard) = CACHED.lock() {
        *guard = Some(Cache { value, at });
    }
    value
}

/// Retrieves secret bytes for `(service, account)`.
///
/// # Errors
///
/// Returns [`KeyringError`] on invalid input, unsupported platform,
/// unavailable backend, or OS failure.
pub fn get_secret(
    service: &str,
    account: &str,
    options: Option<&KeyringOptions>,
) -> Result<Option<Zeroizing<Vec<u8>>>, KeyringError> {
    validate_identifier(service)?;
    validate_identifier(account)?;

    #[cfg(all(target_os = "linux", feature = "linux"))]
    {
        linux_backend::get_secret(service, account, options)
    }
    #[cfg(all(target_os = "macos", feature = "darwin"))]
    {
        darwin_backend::get_secret(service, account, options)
    }
    #[cfg(all(target_os = "windows", feature = "win32"))]
    {
        win32_backend::get_secret(service, account, options)
    }
    #[cfg(not(any(
        all(target_os = "linux", feature = "linux"),
        all(target_os = "macos", feature = "darwin"),
        all(target_os = "windows", feature = "win32"),
    )))]
    {
        let _ = options;
        Err(KeyringError::UnsupportedPlatform)
    }
}

/// Retrieves a UTF-8 secret string for `(service, account)`.
///
/// # Errors
///
/// Returns [`KeyringError::InvalidFormat`] if not valid UTF-8, or any error
/// from [`get_secret`].
pub fn get_secret_string(
    service: &str,
    account: &str,
    options: Option<&KeyringOptions>,
) -> Result<Option<Zeroizing<String>>, KeyringError> {
    let Some(bytes) = get_secret(service, account, options)? else {
        return Ok(None);
    };
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| KeyringError::InvalidFormat("secret payload is not valid UTF-8"))?;
    Ok(Some(Zeroizing::new(text.to_owned())))
}

/// Saves or updates secret bytes for `(service, account)`.
///
/// # Errors
///
/// Returns [`KeyringError`] on invalid input, oversized payload, unsupported
/// platform, or OS failure.
pub fn save_secret(
    service: &str,
    account: &str,
    secret: &[u8],
    options: Option<&KeyringOptions>,
) -> Result<(), KeyringError> {
    validate_identifier(service)?;
    validate_identifier(account)?;
    if secret.len() > 1024 * 1024 {
        return Err(KeyringError::LimitExceeded("secret payload exceeds 1 MiB"));
    }

    #[cfg(all(target_os = "linux", feature = "linux"))]
    {
        linux_backend::save_secret(service, account, secret, options)
    }
    #[cfg(all(target_os = "macos", feature = "darwin"))]
    {
        darwin_backend::save_secret(service, account, secret, options)
    }
    #[cfg(all(target_os = "windows", feature = "win32"))]
    {
        win32_backend::save_secret(service, account, secret, options)
    }
    #[cfg(not(any(
        all(target_os = "linux", feature = "linux"),
        all(target_os = "macos", feature = "darwin"),
        all(target_os = "windows", feature = "win32"),
    )))]
    {
        let _ = (secret, options);
        Err(KeyringError::UnsupportedPlatform)
    }
}

/// Deletes the stored secret for `(service, account)`.
///
/// # Errors
///
/// Returns [`KeyringError`] on invalid input, unsupported platform, or OS
/// failure.
pub fn remove_secret(
    service: &str,
    account: &str,
    options: Option<&KeyringOptions>,
) -> Result<bool, KeyringError> {
    validate_identifier(service)?;
    validate_identifier(account)?;

    #[cfg(all(target_os = "linux", feature = "linux"))]
    {
        linux_backend::remove_secret(service, account, options)
    }
    #[cfg(all(target_os = "macos", feature = "darwin"))]
    {
        darwin_backend::remove_secret(service, account, options)
    }
    #[cfg(all(target_os = "windows", feature = "win32"))]
    {
        win32_backend::remove_secret(service, account, options)
    }
    #[cfg(not(any(
        all(target_os = "linux", feature = "linux"),
        all(target_os = "macos", feature = "darwin"),
        all(target_os = "windows", feature = "win32"),
    )))]
    {
        let _ = options;
        Err(KeyringError::UnsupportedPlatform)
    }
}

/// Lists secret metadata entries, optionally filtered by `service`.
///
/// # Errors
///
/// Returns [`KeyringError`] on invalid input, unsupported platform, or OS
/// failure.
pub fn list_secrets(
    service: Option<&str>,
    options: Option<&KeyringOptions>,
) -> Result<Vec<KeyringEntry>, KeyringError> {
    if let Some(svc) = service {
        validate_identifier(svc)?;
    }

    #[cfg(all(target_os = "linux", feature = "linux"))]
    {
        linux_backend::list_secrets(service, options)
    }
    #[cfg(all(target_os = "macos", feature = "darwin"))]
    {
        darwin_backend::list_secrets(service, options)
    }
    #[cfg(all(target_os = "windows", feature = "win32"))]
    {
        win32_backend::list_secrets(service, options)
    }
    #[cfg(not(any(
        all(target_os = "linux", feature = "linux"),
        all(target_os = "macos", feature = "darwin"),
        all(target_os = "windows", feature = "win32"),
    )))]
    {
        let _ = options;
        Err(KeyringError::UnsupportedPlatform)
    }
}

/// Lists distinct account names stored under `service`.
///
/// # Errors
///
/// Returns [`KeyringError`] on invalid input, unsupported platform, or OS
/// failure.
pub fn list_accounts(
    service: &str,
    options: Option<&KeyringOptions>,
) -> Result<Vec<String>, KeyringError> {
    validate_identifier(service)?;
    let entries = list_secrets(Some(service), options)?;
    let mut accounts = Vec::new();
    for entry in entries {
        if !entry.account.is_empty() && !accounts.contains(&entry.account) {
            accounts.push(entry.account);
        }
    }
    Ok(accounts)
}

#[cfg(all(target_os = "linux", feature = "linux"))]
mod linux_backend {
    use zeroize::Zeroizing;

    use super::{KeyringBackend, KeyringEntry, KeyringError, KeyringOptions};
    use crate::linux::{LinuxError, keyring as kctl, libsecret};

    fn resolve_backend(options: Option<&KeyringOptions>) -> Result<KeyringBackend, KeyringError> {
        let req = options.map_or(KeyringBackend::Auto, |o| o.backend);
        match req {
            KeyringBackend::Auto => {
                use std::sync::Mutex;
                use std::time::{Duration, Instant};
                struct Cache {
                    value: Option<KeyringBackend>,
                    at: Instant,
                }
                static CACHED: Mutex<Option<Cache>> = Mutex::new(None);
                if let Ok(guard) = CACHED.lock()
                    && let Some(cached) = guard.as_ref()
                    && Instant::now().saturating_duration_since(cached.at) < Duration::from_secs(5)
                {
                    return cached.value.ok_or(KeyringError::Unavailable(
                        "no Linux keyring backend (libsecret or keyctl) is available",
                    ));
                }
                let _probe = super::LINUX_KEYRING_PROBE
                    .lock()
                    .unwrap_or_else(|err| err.into_inner());
                if let Ok(guard) = CACHED.lock()
                    && let Some(cached) = guard.as_ref()
                    && Instant::now().saturating_duration_since(cached.at) < Duration::from_secs(5)
                {
                    return cached.value.ok_or(KeyringError::Unavailable(
                        "no Linux keyring backend (libsecret or keyctl) is available",
                    ));
                }
                let value = if super::linux_secret_service_available() {
                    Some(KeyringBackend::Libsecret)
                } else if kctl::is_available() {
                    Some(KeyringBackend::LinuxKernel)
                } else {
                    None
                };
                let at = Instant::now();
                if let Ok(mut guard) = CACHED.lock() {
                    *guard = Some(Cache { value, at });
                }
                value.ok_or(KeyringError::Unavailable(
                    "no Linux keyring backend (libsecret or keyctl) is available",
                ))
            }
            KeyringBackend::Libsecret => Ok(KeyringBackend::Libsecret),
            KeyringBackend::LinuxKernel => Ok(KeyringBackend::LinuxKernel),
            KeyringBackend::DarwinKeychain | KeyringBackend::Win32Cred => {
                Err(KeyringError::UnsupportedPlatform)
            }
        }
    }

    fn map_err(err: LinuxError) -> KeyringError {
        match err {
            LinuxError::UnsupportedPlatform => KeyringError::UnsupportedPlatform,
            LinuxError::Unavailable(m) => KeyringError::Unavailable(m),
            LinuxError::InvalidInput(m) => KeyringError::InvalidInput(m),
            LinuxError::NotFound => KeyringError::Unavailable("keyring entry not found"),
            LinuxError::PermissionDenied(m) => KeyringError::PermissionDenied(m),
            LinuxError::LimitExceeded(m) => KeyringError::LimitExceeded(m),
            LinuxError::InvalidFormat(m) => KeyringError::InvalidFormat(m),
            LinuxError::CommandFailed { .. } | LinuxError::Timeout(_) => {
                KeyringError::Unavailable("keyring backend operation failed")
            }
            LinuxError::System(io) => KeyringError::System(io),
        }
    }

    pub(super) fn get_secret(
        service: &str,
        account: &str,
        options: Option<&KeyringOptions>,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, KeyringError> {
        match resolve_backend(options)? {
            KeyringBackend::Libsecret => libsecret::get_secret(service, account).map_err(map_err),
            KeyringBackend::LinuxKernel => {
                kctl::get_secret(kctl::KeyringScope::Session, service, account).map_err(map_err)
            }
            KeyringBackend::Auto | KeyringBackend::DarwinKeychain | KeyringBackend::Win32Cred => {
                unreachable!()
            }
        }
    }

    pub(super) fn save_secret(
        service: &str,
        account: &str,
        secret: &[u8],
        options: Option<&KeyringOptions>,
    ) -> Result<(), KeyringError> {
        match resolve_backend(options)? {
            KeyringBackend::Libsecret => {
                let ls_opts = options.map(|o| libsecret::SecretOptions {
                    label: o.label.clone(),
                    collection: None,
                    timeout_ms: None,
                });
                libsecret::save_secret(service, account, secret, ls_opts.as_ref()).map_err(map_err)
            }
            KeyringBackend::LinuxKernel => {
                kctl::save_secret(kctl::KeyringScope::Session, service, account, secret)
                    .map_err(map_err)
            }
            KeyringBackend::Auto | KeyringBackend::DarwinKeychain | KeyringBackend::Win32Cred => {
                unreachable!()
            }
        }
    }

    pub(super) fn remove_secret(
        service: &str,
        account: &str,
        options: Option<&KeyringOptions>,
    ) -> Result<bool, KeyringError> {
        match resolve_backend(options)? {
            KeyringBackend::Libsecret => {
                libsecret::remove_secret(service, account).map_err(map_err)
            }
            KeyringBackend::LinuxKernel => {
                kctl::remove_secret(kctl::KeyringScope::Session, service, account).map_err(map_err)
            }
            KeyringBackend::Auto | KeyringBackend::DarwinKeychain | KeyringBackend::Win32Cred => {
                unreachable!()
            }
        }
    }

    pub(super) fn list_secrets(
        service: Option<&str>,
        options: Option<&KeyringOptions>,
    ) -> Result<Vec<KeyringEntry>, KeyringError> {
        match resolve_backend(options)? {
            KeyringBackend::Libsecret => {
                let items = libsecret::list_secrets(service).map_err(map_err)?;
                Ok(items
                    .into_iter()
                    .map(|i| KeyringEntry {
                        service: i.service,
                        account: i.account,
                        label: i.label,
                    })
                    .collect())
            }
            KeyringBackend::LinuxKernel => {
                let keys = kctl::list_keys(kctl::KeyringScope::Session).map_err(map_err)?;
                Ok(keys
                    .into_iter()
                    .filter_map(|k| {
                        let svc = k.service?;
                        let acct = k.account?;
                        if let Some(filter) = service
                            && svc != filter
                        {
                            return None;
                        }
                        Some(KeyringEntry {
                            service: svc,
                            account: acct,
                            label: None,
                        })
                    })
                    .collect())
            }
            KeyringBackend::Auto | KeyringBackend::DarwinKeychain | KeyringBackend::Win32Cred => {
                unreachable!()
            }
        }
    }
}

#[cfg(all(target_os = "macos", feature = "darwin"))]
mod darwin_backend {
    use zeroize::Zeroizing;

    use super::{KeyringBackend, KeyringEntry, KeyringError, KeyringOptions};
    use crate::darwin::{DarwinError, keychain};

    fn check_backend(options: Option<&KeyringOptions>) -> Result<(), KeyringError> {
        let req = options.map_or(KeyringBackend::Auto, |o| o.backend);
        match req {
            KeyringBackend::Auto | KeyringBackend::DarwinKeychain => Ok(()),
            KeyringBackend::Libsecret | KeyringBackend::LinuxKernel | KeyringBackend::Win32Cred => {
                Err(KeyringError::UnsupportedPlatform)
            }
        }
    }

    fn to_kc_opts(options: Option<&KeyringOptions>) -> Option<keychain::KeychainOptions> {
        options.map(|o| keychain::KeychainOptions {
            label: o.label.clone(),
            comment: o.comment.clone(),
            access_group: o.access_group.clone(),
            // `KeyringOptions` carries no accessibility class; `None`
            // keeps the legacy keychain behaviour (no Data Protection
            // keychain selection) exactly as before `accessible` existed.
            accessible: None,
        })
    }

    fn map_err(err: DarwinError) -> KeyringError {
        match err {
            DarwinError::UnsupportedPlatform => KeyringError::UnsupportedPlatform,
            DarwinError::InvalidInput(m) => KeyringError::InvalidInput(m),
            DarwinError::NotFound => KeyringError::Unavailable("keychain item not found"),
            DarwinError::PermissionDenied(m) => KeyringError::PermissionDenied(m),
            DarwinError::InteractionRequired => {
                KeyringError::PermissionDenied("keychain user interaction required")
            }
            DarwinError::LimitExceeded(m) => KeyringError::LimitExceeded(m),
            DarwinError::InvalidFormat(m) => KeyringError::InvalidFormat(m),
            DarwinError::CommandFailed { .. } | DarwinError::Timeout(_) => {
                KeyringError::Unavailable("keychain operation failed")
            }
            DarwinError::System(io) => KeyringError::System(io),
        }
    }

    pub(super) fn get_secret(
        service: &str,
        account: &str,
        options: Option<&KeyringOptions>,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, KeyringError> {
        check_backend(options)?;
        let kc_opts = to_kc_opts(options);
        keychain::get_secret(service, account, kc_opts.as_ref()).map_err(map_err)
    }

    pub(super) fn save_secret(
        service: &str,
        account: &str,
        secret: &[u8],
        options: Option<&KeyringOptions>,
    ) -> Result<(), KeyringError> {
        check_backend(options)?;
        let kc_opts = to_kc_opts(options);
        keychain::save_secret(service, account, secret, kc_opts.as_ref()).map_err(map_err)
    }

    pub(super) fn remove_secret(
        service: &str,
        account: &str,
        options: Option<&KeyringOptions>,
    ) -> Result<bool, KeyringError> {
        check_backend(options)?;
        let kc_opts = to_kc_opts(options);
        keychain::remove_secret(service, account, kc_opts.as_ref()).map_err(map_err)
    }

    pub(super) fn list_secrets(
        service: Option<&str>,
        options: Option<&KeyringOptions>,
    ) -> Result<Vec<KeyringEntry>, KeyringError> {
        check_backend(options)?;
        let kc_opts = to_kc_opts(options);
        let items = keychain::list_secrets(service, kc_opts.as_ref()).map_err(map_err)?;
        Ok(items
            .into_iter()
            .map(|i| KeyringEntry {
                service: i.service,
                account: i.account,
                label: i.label,
            })
            .collect())
    }
}

#[cfg(all(target_os = "windows", feature = "win32"))]
mod win32_backend {
    use std::io;

    use zeroize::Zeroizing;

    use super::{KeyringBackend, KeyringEntry, KeyringError, KeyringOptions};
    use crate::win32::{Win32Error, cred};

    fn check_backend(options: Option<&KeyringOptions>) -> Result<(), KeyringError> {
        let req = options.map_or(KeyringBackend::Auto, |o| o.backend);
        match req {
            KeyringBackend::Auto | KeyringBackend::Win32Cred => Ok(()),
            KeyringBackend::Libsecret
            | KeyringBackend::LinuxKernel
            | KeyringBackend::DarwinKeychain => Err(KeyringError::UnsupportedPlatform),
        }
    }

    fn map_err(err: Win32Error) -> KeyringError {
        match err {
            Win32Error::UnsupportedPlatform => KeyringError::UnsupportedPlatform,
            Win32Error::AccessDenied => {
                KeyringError::PermissionDenied("windows credential manager denied access")
            }
            Win32Error::NotFound => KeyringError::Unavailable("credential not found"),
            Win32Error::InvalidArgument(_) => {
                KeyringError::InvalidInput("invalid windows credential argument")
            }
            Win32Error::LimitExceeded(_) => {
                KeyringError::LimitExceeded("windows credential limit exceeded")
            }
            Win32Error::AlreadyExists => KeyringError::System(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "credential already exists",
            )),
            Win32Error::Timeout => {
                KeyringError::Unavailable("windows credential operation timed out")
            }
            Win32Error::System { code, .. } => {
                KeyringError::System(io::Error::from_raw_os_error(code as i32))
            }
        }
    }

    pub(super) fn get_secret(
        service: &str,
        account: &str,
        options: Option<&KeyringOptions>,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, KeyringError> {
        check_backend(options)?;
        let query = cred::CredQuery {
            target_name: None,
            service: Some(service.to_owned()),
            account: Some(account.to_owned()),
        };
        let found = cred::get_secret(&query).map_err(map_err)?;
        Ok(found.map(|c| c.secret))
    }

    pub(super) fn save_secret(
        service: &str,
        account: &str,
        secret: &[u8],
        options: Option<&KeyringOptions>,
    ) -> Result<(), KeyringError> {
        check_backend(options)?;
        if secret.len() > cred::MAX_CREDENTIAL_BLOB_BYTES {
            return Err(KeyringError::LimitExceeded(
                "credential payload exceeds 2560-byte Win32 limit",
            ));
        }
        let opts = cred::SaveSecretOptions {
            target_name: None,
            service: Some(service.to_owned()),
            account: Some(account.to_owned()),
            user_name: Some(account.to_owned()),
            comment: options.and_then(|o| o.comment.clone().or_else(|| o.label.clone())),
            persistence: cred::Persistence::LocalMachine,
        };
        cred::save_secret(&opts, secret).map_err(map_err)
    }

    pub(super) fn remove_secret(
        service: &str,
        account: &str,
        options: Option<&KeyringOptions>,
    ) -> Result<bool, KeyringError> {
        check_backend(options)?;
        let query = cred::CredQuery {
            target_name: None,
            service: Some(service.to_owned()),
            account: Some(account.to_owned()),
        };
        cred::remove_secret(&query).map_err(map_err)
    }

    pub(super) fn list_secrets(
        service: Option<&str>,
        options: Option<&KeyringOptions>,
    ) -> Result<Vec<KeyringEntry>, KeyringError> {
        check_backend(options)?;
        let items = cred::list_secrets(service).map_err(map_err)?;
        Ok(items
            .into_iter()
            .filter_map(|i| {
                let svc = i.service?;
                let acct = i.account?;
                Some(KeyringEntry {
                    service: svc,
                    account: acct,
                    label: i.comment,
                })
            })
            .collect())
    }
}
