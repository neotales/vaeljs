//! Windows Credential Manager core (`vael:win32/cred`).
//!
//! Wraps `CredReadW`, `CredWriteW`, `CredDeleteW`, `CredEnumerateW`, and
//! `CredFree` from `advapi32.dll`, matching the `@neotales/win-cred` target
//! naming convention (`"{service}/{account}"` with explicit `target_name`
//! override). Secret blobs are stored in [`zeroize::Zeroizing<Vec<u8>>`] and
//! are never echoed in error messages.

use zeroize::Zeroizing;

use super::Win32Error;

/// Maximum credential target name length in UTF-16 code units (`CRED_MAX_GENERIC_TARGET_NAME_LENGTH`).
pub const MAX_TARGET_NAME_UNITS: usize = 32_767;
/// Maximum credential secret blob size in bytes (`CRED_MAX_CREDENTIAL_BLOB_SIZE`).
pub const MAX_CREDENTIAL_BLOB_BYTES: usize = 2560;
/// Maximum number of credentials returned by [`list_secrets`] / [`list_accounts`].
pub const MAX_ENUMERATED_CREDENTIALS: usize = 4096;

/// Credential persistence scope in Windows Credential Manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Persistence {
    /// Persists only for the current logon session (`CRED_PERSIST_SESSION`).
    Session,
    /// Persists across logons on the local machine (`CRED_PERSIST_LOCAL_MACHINE`).
    #[default]
    LocalMachine,
    /// Persists across machines via roaming profile (`CRED_PERSIST_ENTERPRISE`).
    Enterprise,
    /// Unrecognized persistence value reported by the OS, preserved
    /// verbatim so it is never silently misreported as local-machine.
    Unknown(u32),
}

impl Persistence {
    /// Returns the lowercase string name (`"session"`, `"local-machine"`,
    /// `"enterprise"`, or `"unknown(<raw>)"` for unrecognized values).
    #[must_use]
    pub fn as_str(self) -> String {
        match self {
            Self::Session => "session".to_owned(),
            Self::LocalMachine => "local-machine".to_owned(),
            Self::Enterprise => "enterprise".to_owned(),
            Self::Unknown(raw) => format!("unknown({raw})"),
        }
    }

    #[cfg(target_os = "windows")]
    const fn to_win32(self) -> u32 {
        match self {
            Self::Session => windows_sys::Win32::Security::Credentials::CRED_PERSIST_SESSION,
            Self::LocalMachine => {
                windows_sys::Win32::Security::Credentials::CRED_PERSIST_LOCAL_MACHINE
            }
            Self::Enterprise => windows_sys::Win32::Security::Credentials::CRED_PERSIST_ENTERPRISE,
            Self::Unknown(raw) => raw,
        }
    }

    #[cfg(target_os = "windows")]
    const fn from_win32(raw: u32) -> Self {
        match raw {
            windows_sys::Win32::Security::Credentials::CRED_PERSIST_SESSION => Self::Session,
            windows_sys::Win32::Security::Credentials::CRED_PERSIST_ENTERPRISE => Self::Enterprise,
            windows_sys::Win32::Security::Credentials::CRED_PERSIST_LOCAL_MACHINE => {
                Self::LocalMachine
            }
            other => Self::Unknown(other),
        }
    }
}

/// Target selector for reading or removing a generic credential.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CredQuery {
    /// Explicit Credential Manager target name (overrides `service`/`account` when set).
    pub target_name: Option<String>,
    /// Logical service name (combined with `account` as `"{service}/{account}"`).
    pub service: Option<String>,
    /// Logical account name (combined with `service` as `"{service}/{account}"`).
    pub account: Option<String>,
}

/// Options for saving a generic credential via [`save_secret`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SaveSecretOptions {
    /// Explicit Credential Manager target name (overrides `service`/`account` when set).
    pub target_name: Option<String>,
    /// Logical service name (combined with `account` as `"{service}/{account}"`).
    pub service: Option<String>,
    /// Logical account name (combined with `service` as `"{service}/{account}"`).
    pub account: Option<String>,
    /// Optional `UserName` metadata field stored on the credential (defaults to `account`).
    pub user_name: Option<String>,
    /// Optional human-readable comment stored on the credential.
    pub comment: Option<String>,
    /// Persistence scope (`LocalMachine` by default).
    pub persistence: Persistence,
}

/// Metadata for an enumerated generic credential (secret bytes omitted).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredEntry {
    /// Full Windows Credential Manager `TargetName`.
    pub target_name: String,
    /// Parsed `service` segment when `target_name` follows `"{service}/{account}"`.
    pub service: Option<String>,
    /// Parsed `account` segment when `target_name` follows `"{service}/{account}"`.
    pub account: Option<String>,
    /// Optional `UserName` metadata field.
    pub user_name: Option<String>,
    /// Optional `Comment` metadata field.
    pub comment: Option<String>,
    /// Persistence scope.
    pub persistence: Persistence,
    /// Last modification timestamp in Unix epoch milliseconds, if available.
    pub last_written_unix_ms: Option<u64>,
}

/// Retrieved generic credential including its scrubbed secret bytes.
#[derive(Clone)]
pub struct CredSecret {
    /// Full Windows Credential Manager `TargetName`.
    pub target_name: String,
    /// Parsed `service` segment when `target_name` follows `"{service}/{account}"`.
    pub service: Option<String>,
    /// Parsed `account` segment when `target_name` follows `"{service}/{account}"`.
    pub account: Option<String>,
    /// Optional `UserName` metadata field.
    pub user_name: Option<String>,
    /// Optional `Comment` metadata field.
    pub comment: Option<String>,
    /// Persistence scope.
    pub persistence: Persistence,
    /// Secret payload wrapped in [`Zeroizing`].
    pub secret: Zeroizing<Vec<u8>>,
    /// Last modification timestamp in Unix epoch milliseconds, if available.
    pub last_written_unix_ms: Option<u64>,
}

impl std::fmt::Debug for CredSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CredSecret")
            .field("target_name", &self.target_name)
            .field("service", &self.service)
            .field("account", &self.account)
            .field("user_name", &self.user_name)
            .field("comment", &self.comment)
            .field("persistence", &self.persistence)
            .field("secret", &"<redacted>")
            .field("last_written_unix_ms", &self.last_written_unix_ms)
            .finish()
    }
}

/// Returns `true` when running on Windows where Credential Manager APIs are available.
#[must_use]
pub const fn is_available() -> bool {
    cfg!(target_os = "windows")
}

fn validate_no_control_or_nul(label: &str, value: &str) -> Result<(), Win32Error> {
    if value.is_empty() {
        return Err(Win32Error::InvalidArgument(format!(
            "{label} must not be empty"
        )));
    }
    if value.chars().any(|c| c == '\0' || c.is_control()) {
        return Err(Win32Error::InvalidArgument(format!(
            "{label} must not contain NUL or control characters"
        )));
    }
    Ok(())
}

/// Validates and formats a Credential Manager `TargetName` from either an
/// explicit `target_name` override or a `(service, account)` pair
/// (`"{service}/{account}"`).
///
/// # Errors
///
/// Returns [`Win32Error::InvalidArgument`] if the inputs are missing, empty,
/// contain NUL/control characters, contain `/` or wildcards in `service`, or
/// exceed [`MAX_TARGET_NAME_UNITS`].
pub fn format_target_name(
    service: Option<&str>,
    account: Option<&str>,
    target_name: Option<&str>,
) -> Result<String, Win32Error> {
    let resolved = if let Some(explicit) = target_name {
        validate_no_control_or_nul("target_name", explicit)?;
        explicit.to_owned()
    } else {
        let svc = service.ok_or_else(|| {
            Win32Error::InvalidArgument("either target_name or service+account is required".into())
        })?;
        let acct = account.ok_or_else(|| {
            Win32Error::InvalidArgument("either target_name or service+account is required".into())
        })?;
        validate_no_control_or_nul("service", svc)?;
        validate_no_control_or_nul("account", acct)?;
        if svc.contains('/') || svc.contains('\\') || svc.contains('*') || svc.contains('?') {
            return Err(Win32Error::InvalidArgument(
                "service must not contain '/', '\\', '*', or '?'".to_owned(),
            ));
        }
        format!("{svc}/{acct}")
    };

    if resolved.encode_utf16().count() > MAX_TARGET_NAME_UNITS {
        return Err(Win32Error::InvalidArgument(
            "target_name exceeds 32767 UTF-16 code units".to_owned(),
        ));
    }
    Ok(resolved)
}

/// Splits a Credential Manager `TargetName` formatted as `"{service}/{account}"`.
#[must_use]
pub fn split_target_name(target: &str) -> (Option<String>, Option<String>) {
    if let Some((svc, acct)) = target.split_once('/')
        && !svc.is_empty()
        && !acct.is_empty()
    {
        return (Some(svc.to_owned()), Some(acct.to_owned()));
    }
    (None, None)
}

/// Validates a service prefix filter and formats a `CredEnumerateW` wildcard
/// (`"{service}/*"`).
///
/// # Errors
///
/// Returns [`Win32Error::InvalidArgument`] if `service` is empty or contains
/// NUL, control characters, slashes, or wildcards.
pub fn format_service_filter(service: Option<&str>) -> Result<Option<String>, Win32Error> {
    let Some(svc) = service else {
        return Ok(None);
    };
    validate_no_control_or_nul("service", svc)?;
    if svc.contains('/') || svc.contains('\\') || svc.contains('*') || svc.contains('?') {
        return Err(Win32Error::InvalidArgument(
            "service filter must not contain '/', '\\', '*', or '?'".to_owned(),
        ));
    }
    Ok(Some(format!("{svc}/*")))
}

/// Decodes a UTF-8 credential blob into a [`Zeroizing<String>`] without
/// echoing any secret bytes in error messages.
///
/// # Errors
///
/// Returns [`Win32Error::InvalidArgument`] if the bytes are not valid UTF-8.
pub fn decode_secret_utf8(bytes: &[u8]) -> Result<Zeroizing<String>, Win32Error> {
    let s = std::str::from_utf8(bytes)
        .map_err(|_| Win32Error::InvalidArgument("credential blob is not valid UTF-8".into()))?;
    Ok(Zeroizing::new(s.to_owned()))
}

/// Reads a generic credential from Windows Credential Manager.
///
/// Returns `Ok(None)` if no matching credential exists.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on validation/API errors.
pub fn get_secret(query: &CredQuery) -> Result<Option<CredSecret>, Win32Error> {
    let target = format_target_name(
        query.service.as_deref(),
        query.account.as_deref(),
        query.target_name.as_deref(),
    )?;
    #[cfg(target_os = "windows")]
    {
        win_impl::get_secret(&target)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = target;
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Reads a generic credential as a scrubbed UTF-8 string.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts,
/// [`Win32Error::InvalidArgument`] if the stored blob is not valid UTF-8, or
/// [`Win32Error`] on API errors.
pub fn get_secret_string(query: &CredQuery) -> Result<Option<Zeroizing<String>>, Win32Error> {
    let Some(cred) = get_secret(query)? else {
        return Ok(None);
    };
    decode_secret_utf8(&cred.secret).map(Some)
}

/// Creates or updates a generic credential in Windows Credential Manager.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts,
/// [`Win32Error::InvalidArgument`] if the target/secret fails validation or
/// exceeds [`MAX_CREDENTIAL_BLOB_BYTES`], or [`Win32Error`] on API failure.
pub fn save_secret(opts: &SaveSecretOptions, secret: &[u8]) -> Result<(), Win32Error> {
    let target = format_target_name(
        opts.service.as_deref(),
        opts.account.as_deref(),
        opts.target_name.as_deref(),
    )?;
    if secret.len() > MAX_CREDENTIAL_BLOB_BYTES {
        return Err(Win32Error::InvalidArgument(format!(
            "credential blob exceeds {MAX_CREDENTIAL_BLOB_BYTES} bytes"
        )));
    }
    if let Some(ref user) = opts.user_name {
        validate_no_control_or_nul("user_name", user)?;
    }
    if let Some(ref comment) = opts.comment
        && comment.chars().any(|c| c == '\0' || c.is_control())
    {
        return Err(Win32Error::InvalidArgument(
            "comment must not contain NUL or control characters".to_owned(),
        ));
    }

    #[cfg(target_os = "windows")]
    {
        win_impl::save_secret(&target, opts, secret)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (target, opts, secret);
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Deletes a generic credential from Windows Credential Manager.
///
/// Returns `Ok(true)` if removed, `Ok(false)` if it did not exist.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on validation/API errors.
pub fn remove_secret(query: &CredQuery) -> Result<bool, Win32Error> {
    let target = format_target_name(
        query.service.as_deref(),
        query.account.as_deref(),
        query.target_name.as_deref(),
    )?;
    #[cfg(target_os = "windows")]
    {
        win_impl::remove_secret(&target)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = target;
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Enumerates generic credentials (metadata only, secrets excluded).
///
/// When `service_prefix` is `Some(svc)`, filters by `"{svc}/*"`.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on validation/API errors.
pub fn list_secrets(service_prefix: Option<&str>) -> Result<Vec<CredEntry>, Win32Error> {
    let filter = format_service_filter(service_prefix)?;
    #[cfg(target_os = "windows")]
    {
        win_impl::list_secrets(filter.as_deref())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = filter;
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Lists account names registered under `service` (`"{service}/{account}"`).
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on validation/API errors.
pub fn list_accounts(service: &str) -> Result<Vec<String>, Win32Error> {
    let entries = list_secrets(Some(service))?;
    let mut accounts = Vec::new();
    for entry in entries {
        if entry.service.as_deref() == Some(service)
            && let Some(acct) = entry.account
        {
            accounts.push(acct);
        }
    }
    Ok(accounts)
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod win_impl {
    use core::ffi::c_void;
    use std::ptr;

    use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
    use windows_sys::Win32::Security::Credentials::{
        CRED_ENUMERATE_ALL_CREDENTIALS, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW,
        CredEnumerateW, CredFree, CredReadW, CredWriteW,
    };
    use zeroize::Zeroizing;

    use super::{
        CredEntry, CredSecret, MAX_CREDENTIAL_BLOB_BYTES, MAX_ENUMERATED_CREDENTIALS,
        MAX_TARGET_NAME_UNITS, Persistence, SaveSecretOptions, split_target_name,
    };
    use crate::win32::{
        Win32Error, filetime_to_unix_ms, from_wide_ptr, opt_from_wide_ptr, to_wide_nul,
    };

    struct CredFreeGuard(*const c_void);

    impl Drop for CredFreeGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: Pointer was allocated by `CredReadW` / `CredEnumerateW`.
                unsafe { CredFree(self.0) };
            }
        }
    }

    pub(super) fn get_secret(target: &str) -> Result<Option<CredSecret>, Win32Error> {
        let wide_target = to_wide_nul(target)?;
        let mut raw_cred: *mut CREDENTIALW = ptr::null_mut();
        // SAFETY: `wide_target` is NUL-terminated UTF-16; `raw_cred` receives an
        // allocated `CREDENTIALW` freed by `CredFreeGuard`.
        let ok = unsafe {
            CredReadW(
                wide_target.as_ptr(),
                CRED_TYPE_GENERIC,
                0,
                &raw mut raw_cred,
            )
        };
        if ok == 0 {
            // SAFETY: Immediate `GetLastError` after failed Win32 call.
            let err = unsafe { GetLastError() };
            if err == ERROR_NOT_FOUND {
                return Ok(None);
            }
            return Err(Win32Error::from_win32(err));
        }
        let _guard = CredFreeGuard(raw_cred.cast());
        if raw_cred.is_null() {
            return Ok(None);
        }
        // SAFETY: `raw_cred` is non-null and valid until `_guard` drops.
        let cred = unsafe { &*raw_cred };
        let target_name = unsafe { from_wide_ptr(cred.TargetName, MAX_TARGET_NAME_UNITS) };
        let (service, account) = split_target_name(&target_name);
        let user_name = unsafe { opt_from_wide_ptr(cred.UserName, 1024) };
        let comment = unsafe { opt_from_wide_ptr(cred.Comment, 1024) };
        let blob_len = usize::try_from(cred.CredentialBlobSize).unwrap_or(0);
        // Bound before allocating: a hostile/corrupt blob size must not
        // drive a multi-gigabyte zero-fill (write path caps at 2560).
        if blob_len > MAX_CREDENTIAL_BLOB_BYTES {
            return Err(Win32Error::LimitExceeded(format!(
                "credential blob exceeds {MAX_CREDENTIAL_BLOB_BYTES} bytes"
            )));
        }
        let mut secret = Zeroizing::new(vec![0u8; blob_len]);
        if blob_len > 0 && !cred.CredentialBlob.is_null() {
            // SAFETY: `CredentialBlob` is valid for `CredentialBlobSize` bytes.
            let src = unsafe { std::slice::from_raw_parts(cred.CredentialBlob, blob_len) };
            secret.copy_from_slice(src);
        }
        let last_written_unix_ms = filetime_to_unix_ms(
            cred.LastWritten.dwLowDateTime,
            cred.LastWritten.dwHighDateTime,
        );
        Ok(Some(CredSecret {
            target_name,
            service,
            account,
            user_name,
            comment,
            persistence: Persistence::from_win32(cred.Persist),
            secret,
            last_written_unix_ms,
        }))
    }

    pub(super) fn save_secret(
        target: &str,
        opts: &SaveSecretOptions,
        secret: &[u8],
    ) -> Result<(), Win32Error> {
        let mut wide_target = to_wide_nul(target)?;
        let effective_user = opts.user_name.as_deref().or(opts.account.as_deref());
        let mut wide_user = effective_user.map(to_wide_nul).transpose()?;
        let mut wide_comment = opts.comment.as_deref().map(to_wide_nul).transpose()?;
        let mut blob = Zeroizing::new(secret.to_vec());
        let blob_len = u32::try_from(blob.len())
            .map_err(|_| Win32Error::InvalidArgument("secret exceeds u32 length".into()))?;

        let cred = CREDENTIALW {
            Flags: 0,
            Type: CRED_TYPE_GENERIC,
            TargetName: wide_target.as_mut_ptr(),
            Comment: wide_comment
                .as_mut()
                .map_or(ptr::null_mut(), Vec::as_mut_ptr),
            LastWritten: Default::default(),
            CredentialBlobSize: blob_len,
            CredentialBlob: if blob.is_empty() {
                ptr::null_mut()
            } else {
                blob.as_mut_ptr()
            },
            Persist: opts.persistence.to_win32(),
            AttributeCount: 0,
            Attributes: ptr::null_mut(),
            TargetAlias: ptr::null_mut(),
            UserName: wide_user.as_mut().map_or(ptr::null_mut(), Vec::as_mut_ptr),
        };

        // SAFETY: All pointers in `cred` point to live buffers for the duration
        // of `CredWriteW`.
        let ok = unsafe { CredWriteW(&raw const cred, 0) };
        if ok == 0 {
            // SAFETY: Immediate `GetLastError` after failed Win32 call.
            return Err(Win32Error::from_win32(unsafe { GetLastError() }));
        }
        Ok(())
    }

    pub(super) fn remove_secret(target: &str) -> Result<bool, Win32Error> {
        let wide_target = to_wide_nul(target)?;
        // SAFETY: `wide_target` is NUL-terminated UTF-16.
        let ok = unsafe { CredDeleteW(wide_target.as_ptr(), CRED_TYPE_GENERIC, 0) };
        if ok == 0 {
            // SAFETY: Immediate `GetLastError`.
            let err = unsafe { GetLastError() };
            if err == ERROR_NOT_FOUND {
                return Ok(false);
            }
            return Err(Win32Error::from_win32(err));
        }
        Ok(true)
    }

    pub(super) fn list_secrets(filter: Option<&str>) -> Result<Vec<CredEntry>, Win32Error> {
        let wide_filter = filter.map(to_wide_nul).transpose()?;
        let (filter_ptr, flags) = match wide_filter.as_ref() {
            Some(w) => (w.as_ptr(), 0u32),
            None => (ptr::null(), CRED_ENUMERATE_ALL_CREDENTIALS),
        };
        let mut count: u32 = 0;
        let mut creds: *mut *mut CREDENTIALW = ptr::null_mut();
        // SAFETY: `filter_ptr` is either NULL or NUL-terminated UTF-16; `creds`
        // is freed by `CredFreeGuard`.
        let ok = unsafe { CredEnumerateW(filter_ptr, flags, &raw mut count, &raw mut creds) };
        if ok == 0 {
            // SAFETY: Immediate `GetLastError`.
            let err = unsafe { GetLastError() };
            if err == ERROR_NOT_FOUND {
                return Ok(Vec::new());
            }
            return Err(Win32Error::from_win32(err));
        }
        let _guard = CredFreeGuard(creds.cast());
        if creds.is_null() || count == 0 {
            return Ok(Vec::new());
        }
        let total = usize::try_from(count)
            .unwrap_or(0)
            .min(MAX_ENUMERATED_CREDENTIALS);
        let mut out = Vec::with_capacity(total);
        for i in 0..total {
            // SAFETY: `i < count` within the array returned by `CredEnumerateW`.
            let ptr = unsafe { *creds.add(i) };
            if ptr.is_null() {
                continue;
            }
            // SAFETY: `ptr` is valid until `_guard` drops.
            let cred = unsafe { &*ptr };
            if cred.Type != CRED_TYPE_GENERIC {
                continue;
            }
            let target_name = unsafe { from_wide_ptr(cred.TargetName, MAX_TARGET_NAME_UNITS) };
            let (service, account) = split_target_name(&target_name);
            let user_name = unsafe { opt_from_wide_ptr(cred.UserName, 1024) };
            let comment = unsafe { opt_from_wide_ptr(cred.Comment, 1024) };
            let last_written_unix_ms = filetime_to_unix_ms(
                cred.LastWritten.dwLowDateTime,
                cred.LastWritten.dwHighDateTime,
            );
            out.push(CredEntry {
                target_name,
                service,
                account,
                user_name,
                comment,
                persistence: Persistence::from_win32(cred.Persist),
                last_written_unix_ms,
            });
        }
        Ok(out)
    }
}
