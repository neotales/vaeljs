//! Linux kernel `keyctl` keyring secret storage (`vael:linux/keyring`).
//!
//! Invokes Linux kernel syscalls (`SYS_add_key`, `SYS_keyctl`) directly via
//! `libc::syscall` with zero external C library linkage, bounded payload
//! buffers, and [`zeroize::Zeroizing`] secret scrubbing.

use zeroize::Zeroizing;

use super::LinuxError;

/// Maximum accepted `service` or `account` identifier length in bytes.
pub const MAX_IDENTIFIER_BYTES: usize = 1024;

/// Maximum kernel keyring payload read/write size (`1 MiB`).
pub const MAX_SECRET_BYTES: usize = 1024 * 1024;

/// Maximum key entries returned by [`list_keys`].
pub const MAX_KEYRING_KEYS: usize = 4096;

/// Target Linux kernel keyring scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyringScope {
    /// Session keyring (`KEY_SPEC_SESSION_KEYRING`).
    Session,
    /// User keyring (`KEY_SPEC_USER_KEYRING`).
    User,
    /// Process keyring (`KEY_SPEC_PROCESS_KEYRING`).
    Process,
}

/// Metadata entry returned by [`list_keys`] (never contains secret payload).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyEntry {
    /// Kernel key serial number.
    pub id: i32,
    /// Kernel key type (typically `"user"`).
    pub key_type: String,
    /// Owning UID.
    pub uid: u32,
    /// Owning GID.
    pub gid: u32,
    /// Kernel key permission bitmask.
    pub permissions: u32,
    /// Full kernel key description string.
    pub description: String,
    /// Parsed `service` when description follows `"{service}:{account}"`.
    pub service: Option<String>,
    /// Parsed `account` when description follows `"{service}:{account}"`.
    pub account: Option<String>,
}

/// Validates a `service` or `account` identifier for kernel keyring keys.
///
/// # Errors
///
/// Returns [`LinuxError::InvalidInput`] if empty, oversized, or containing NUL
/// or control characters.
pub fn validate_identifier(value: &str) -> Result<(), LinuxError> {
    if value.is_empty() {
        return Err(LinuxError::InvalidInput("identifier must not be empty"));
    }
    if value.len() > MAX_IDENTIFIER_BYTES {
        return Err(LinuxError::InvalidInput("identifier exceeds max length"));
    }
    if value.bytes().any(|b| b == 0 || b < 0x20 || b == 0x7f) {
        return Err(LinuxError::InvalidInput(
            "identifier contains NUL or control characters",
        ));
    }
    Ok(())
}

/// Parses a kernel `KEYCTL_DESCRIBE` string (`"type;uid;gid;perm;description"`).
///
/// # Errors
///
/// Returns [`LinuxError::InvalidFormat`] if the string does not have 5 `;`-delimited fields.
pub fn parse_keyctl_describe(id: i32, text: &str) -> Result<KeyEntry, LinuxError> {
    let trimmed = text.trim_end_matches('\0');
    let mut parts = trimmed.splitn(5, ';');
    let key_type = parts
        .next()
        .ok_or(LinuxError::InvalidFormat("missing keyctl type"))?
        .to_owned();
    let uid = parts
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .ok_or(LinuxError::InvalidFormat("invalid keyctl uid"))?;
    let gid = parts
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .ok_or(LinuxError::InvalidFormat("invalid keyctl gid"))?;
    let perm_str = parts
        .next()
        .ok_or(LinuxError::InvalidFormat("missing keyctl permissions"))?;
    let permissions = u32::from_str_radix(perm_str.trim_start_matches("0x"), 16)
        .map_err(|_| LinuxError::InvalidFormat("invalid keyctl permissions"))?;
    let description = parts
        .next()
        .ok_or(LinuxError::InvalidFormat("missing keyctl description"))?
        .to_owned();

    let (service, account) = if let Some((svc, acct)) = description.rsplit_once(':')
        && !svc.is_empty()
        && !acct.is_empty()
    {
        (Some(svc.to_owned()), Some(acct.to_owned()))
    } else {
        (None, None)
    };

    Ok(KeyEntry {
        id,
        key_type,
        uid,
        gid,
        permissions,
        description,
        service,
        account,
    })
}

/// Returns `true` when the Linux kernel `keyctl` syscall is available and
/// permitted in the current environment.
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

/// Reads secret bytes for `(service, account)` from `scope`, or `Ok(None)` if
/// absent.
///
/// # Errors
///
/// Returns [`LinuxError::UnsupportedPlatform`] on non-Linux targets,
/// [`LinuxError::InvalidInput`] for invalid identifiers,
/// [`LinuxError::PermissionDenied`] if blocked by seccomp/LSM, or
/// [`LinuxError`] on kernel failure.
pub fn get_secret(
    scope: KeyringScope,
    service: &str,
    account: &str,
) -> Result<Option<Zeroizing<Vec<u8>>>, LinuxError> {
    validate_identifier(service)?;
    validate_identifier(account)?;

    #[cfg(target_os = "linux")]
    {
        linux_impl::get_secret(scope, service, account)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = scope;
        Err(LinuxError::UnsupportedPlatform)
    }
}

/// Reads a UTF-8 secret string for `(service, account)` from `scope`.
///
/// # Errors
///
/// Returns [`LinuxError::InvalidFormat`] if the payload is not valid UTF-8, or
/// any error from [`get_secret`].
pub fn get_secret_string(
    scope: KeyringScope,
    service: &str,
    account: &str,
) -> Result<Option<Zeroizing<String>>, LinuxError> {
    let Some(bytes) = get_secret(scope, service, account)? else {
        return Ok(None);
    };
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| LinuxError::InvalidFormat("keyring payload is not valid UTF-8"))?;
    Ok(Some(Zeroizing::new(text.to_owned())))
}

/// Stores or updates secret bytes for `(service, account)` in `scope`.
///
/// # Errors
///
/// Returns [`LinuxError`] on invalid input, oversized payload, or kernel failure.
pub fn save_secret(
    scope: KeyringScope,
    service: &str,
    account: &str,
    secret: &[u8],
) -> Result<(), LinuxError> {
    validate_identifier(service)?;
    validate_identifier(account)?;
    if secret.len() > MAX_SECRET_BYTES {
        return Err(LinuxError::LimitExceeded("secret payload exceeds 1 MiB"));
    }

    #[cfg(target_os = "linux")]
    {
        linux_impl::save_secret(scope, service, account, secret)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (scope, secret);
        Err(LinuxError::UnsupportedPlatform)
    }
}

/// Unlinks and revokes the key for `(service, account)` in `scope`.
///
/// Returns `Ok(true)` if a matching key existed and was removed, `Ok(false)` if
/// absent.
///
/// # Errors
///
/// Returns [`LinuxError`] on invalid input or kernel failure.
pub fn remove_secret(
    scope: KeyringScope,
    service: &str,
    account: &str,
) -> Result<bool, LinuxError> {
    validate_identifier(service)?;
    validate_identifier(account)?;

    #[cfg(target_os = "linux")]
    {
        linux_impl::remove_secret(scope, service, account)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = scope;
        Err(LinuxError::UnsupportedPlatform)
    }
}

/// Lists all keys currently linked in `scope` (bounded by [`MAX_KEYRING_KEYS`]).
///
/// # Errors
///
/// Returns [`LinuxError`] on kernel failure or if keyring entries exceed
/// [`MAX_KEYRING_KEYS`].
pub fn list_keys(scope: KeyringScope) -> Result<Vec<KeyEntry>, LinuxError> {
    #[cfg(target_os = "linux")]
    {
        linux_impl::list_keys(scope)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = scope;
        Err(LinuxError::UnsupportedPlatform)
    }
}

/// Sets the expiration timeout (in seconds, `0` to clear) on `(service, account)`.
///
/// # Errors
///
/// Returns [`LinuxError::NotFound`] if the key does not exist or [`LinuxError`]
/// on kernel failure.
pub fn set_timeout(
    scope: KeyringScope,
    service: &str,
    account: &str,
    timeout_secs: u32,
) -> Result<(), LinuxError> {
    validate_identifier(service)?;
    validate_identifier(account)?;

    #[cfg(target_os = "linux")]
    {
        linux_impl::set_timeout(scope, service, account, timeout_secs)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (scope, timeout_secs);
        Err(LinuxError::UnsupportedPlatform)
    }
}

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
mod linux_impl {
    use std::ffi::{CString, c_char, c_int, c_long, c_ulong, c_void};
    use std::io;
    use std::ptr;

    use zeroize::Zeroizing;

    use super::{
        KeyEntry, KeyringScope, MAX_KEYRING_KEYS, MAX_SECRET_BYTES, parse_keyctl_describe,
    };
    use crate::linux::LinuxError;

    const KEY_SPEC_PROCESS_KEYRING: i32 = -2;
    const KEY_SPEC_SESSION_KEYRING: i32 = -3;
    const KEY_SPEC_USER_KEYRING: i32 = -4;

    const KEYCTL_GET_KEYRING_ID: c_int = 0;
    const KEYCTL_REVOKE: c_int = 3;
    const KEYCTL_DESCRIBE: c_int = 6;
    const KEYCTL_UNLINK: c_int = 9;
    const KEYCTL_SEARCH: c_int = 10;
    const KEYCTL_READ: c_int = 11;
    const KEYCTL_SET_TIMEOUT: c_int = 15;

    const MAX_DESCRIBE_BYTES: usize = 8192;

    const fn scope_serial(scope: KeyringScope) -> i32 {
        match scope {
            KeyringScope::Session => KEY_SPEC_SESSION_KEYRING,
            KeyringScope::User => KEY_SPEC_USER_KEYRING,
            KeyringScope::Process => KEY_SPEC_PROCESS_KEYRING,
        }
    }

    fn key_description(service: &str, account: &str) -> Result<CString, LinuxError> {
        CString::new(format!("{service}:{account}"))
            .map_err(|_| LinuxError::InvalidInput("key description contains NUL"))
    }

    fn map_syscall_err(err: io::Error) -> LinuxError {
        match err.raw_os_error() {
            Some(libc::ENOKEY)
            | Some(libc::EKEYEXPIRED)
            | Some(libc::EKEYREVOKED)
            | Some(libc::ENOENT) => LinuxError::NotFound,
            Some(libc::EPERM) | Some(libc::EACCES) => {
                LinuxError::PermissionDenied("kernel keyring operation denied")
            }
            Some(libc::ENOSYS) => LinuxError::Unavailable("kernel keyctl syscall unavailable"),
            Some(libc::EDQUOT) => LinuxError::LimitExceeded("kernel keyring quota exceeded"),
            _ => LinuxError::System(err),
        }
    }

    fn keyctl(
        cmd: c_int,
        arg2: c_ulong,
        arg3: c_ulong,
        arg4: c_ulong,
        arg5: c_ulong,
    ) -> Result<c_long, io::Error> {
        // SAFETY: `libc::syscall(SYS_keyctl, ...)` dispatches validated kernel keyctl command.
        let rc =
            unsafe { libc::syscall(libc::SYS_keyctl, c_long::from(cmd), arg2, arg3, arg4, arg5) };
        if rc < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(rc)
        }
    }

    fn ensure_keyring_id(scope: KeyringScope, create: bool) -> Result<i32, LinuxError> {
        let rc = keyctl(
            KEYCTL_GET_KEYRING_ID,
            scope_serial(scope) as c_long as c_ulong,
            c_ulong::from(u8::from(create)),
            0,
            0,
        )
        .map_err(map_syscall_err)?;
        i32::try_from(rc).map_err(|_| LinuxError::InvalidFormat("invalid keyring serial"))
    }

    fn search_key(keyring_id: i32, desc: &CString) -> Result<Option<i32>, LinuxError> {
        match keyctl(
            KEYCTL_SEARCH,
            keyring_id as c_long as c_ulong,
            c"user".as_ptr() as usize as c_ulong,
            desc.as_ptr() as usize as c_ulong,
            0,
        ) {
            Ok(serial) => i32::try_from(serial)
                .map(Some)
                .map_err(|_| LinuxError::InvalidFormat("invalid key serial")),
            Err(err)
                if matches!(
                    err.raw_os_error(),
                    Some(libc::ENOKEY)
                        | Some(libc::EKEYEXPIRED)
                        | Some(libc::EKEYREVOKED)
                        | Some(libc::ENOENT)
                ) =>
            {
                Ok(None)
            }
            Err(err) => Err(map_syscall_err(err)),
        }
    }

    pub(super) fn is_available() -> bool {
        match keyctl(
            KEYCTL_GET_KEYRING_ID,
            KEY_SPEC_SESSION_KEYRING as c_long as c_ulong,
            0,
            0,
            0,
        ) {
            Ok(_) => true,
            Err(err) => matches!(err.raw_os_error(), Some(libc::ENOKEY)),
        }
    }

    pub(super) fn get_secret(
        scope: KeyringScope,
        service: &str,
        account: &str,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, LinuxError> {
        let keyring_id = match ensure_keyring_id(scope, false) {
            Ok(id) => id,
            Err(LinuxError::NotFound) => return Ok(None),
            Err(err) => return Err(err),
        };
        let desc = key_description(service, account)?;
        let Some(key_id) = search_key(keyring_id, &desc)? else {
            return Ok(None);
        };

        // Query payload size first (`buflen = 0`).
        let size_long =
            keyctl(KEYCTL_READ, key_id as c_long as c_ulong, 0, 0, 0).map_err(map_syscall_err)?;
        let size = usize::try_from(size_long)
            .map_err(|_| LinuxError::InvalidFormat("negative key payload size"))?;
        if size > MAX_SECRET_BYTES {
            return Err(LinuxError::LimitExceeded("key payload exceeds 1 MiB"));
        }
        if size == 0 {
            return Ok(Some(Zeroizing::new(Vec::new())));
        }

        // Loop once in case payload grew between size probe and read.
        let mut cap = size;
        for _ in 0..3 {
            let mut buf = Zeroizing::new(vec![0u8; cap]);
            let read_long = keyctl(
                KEYCTL_READ,
                key_id as c_long as c_ulong,
                buf.as_mut_ptr() as usize as c_ulong,
                cap as c_ulong,
                0,
            )
            .map_err(map_syscall_err)?;
            let actual = usize::try_from(read_long)
                .map_err(|_| LinuxError::InvalidFormat("negative key read length"))?;
            if actual > MAX_SECRET_BYTES {
                return Err(LinuxError::LimitExceeded("key payload exceeds 1 MiB"));
            }
            if actual <= cap {
                buf.truncate(actual);
                return Ok(Some(buf));
            }
            cap = actual;
        }
        Err(LinuxError::LimitExceeded("key payload resized repeatedly"))
    }

    pub(super) fn save_secret(
        scope: KeyringScope,
        service: &str,
        account: &str,
        secret: &[u8],
    ) -> Result<(), LinuxError> {
        let keyring_id = ensure_keyring_id(scope, true)?;
        let desc = key_description(service, account)?;
        let payload_ptr = if secret.is_empty() {
            ptr::null()
        } else {
            secret.as_ptr().cast::<c_void>()
        };
        // SAFETY: `user` and `desc` are NUL-terminated; `payload_ptr` is valid for `secret.len()`.
        let rc = unsafe {
            libc::syscall(
                libc::SYS_add_key,
                c"user".as_ptr().cast::<c_char>(),
                desc.as_ptr(),
                payload_ptr,
                secret.len(),
                c_long::from(keyring_id),
            )
        };
        if rc < 0 {
            Err(map_syscall_err(io::Error::last_os_error()))
        } else {
            Ok(())
        }
    }

    pub(super) fn remove_secret(
        scope: KeyringScope,
        service: &str,
        account: &str,
    ) -> Result<bool, LinuxError> {
        let keyring_id = match ensure_keyring_id(scope, false) {
            Ok(id) => id,
            Err(LinuxError::NotFound) => return Ok(false),
            Err(err) => return Err(err),
        };
        let desc = key_description(service, account)?;
        let Some(key_id) = search_key(keyring_id, &desc)? else {
            return Ok(false);
        };
        keyctl(
            KEYCTL_UNLINK,
            key_id as c_long as c_ulong,
            keyring_id as c_long as c_ulong,
            0,
            0,
        )
        .map_err(map_syscall_err)?;
        // Best-effort revoke so stale references cannot read old secret material.
        let _ = keyctl(KEYCTL_REVOKE, key_id as c_long as c_ulong, 0, 0, 0);
        Ok(true)
    }

    pub(super) fn list_keys(scope: KeyringScope) -> Result<Vec<KeyEntry>, LinuxError> {
        let keyring_id = match ensure_keyring_id(scope, false) {
            Ok(id) => id,
            Err(LinuxError::NotFound) => return Ok(Vec::new()),
            Err(err) => return Err(err),
        };
        let size_long = keyctl(KEYCTL_READ, keyring_id as c_long as c_ulong, 0, 0, 0)
            .map_err(map_syscall_err)?;
        let size = usize::try_from(size_long)
            .map_err(|_| LinuxError::InvalidFormat("negative keyring size"))?;
        if size == 0 {
            return Ok(Vec::new());
        }
        let max_bytes = MAX_KEYRING_KEYS * std::mem::size_of::<i32>();
        if size > max_bytes {
            return Err(LinuxError::LimitExceeded("keyring exceeds max key count"));
        }

        let count = size.div_ceil(std::mem::size_of::<i32>());
        let mut ids = vec![0i32; count];
        let read_long = keyctl(
            KEYCTL_READ,
            keyring_id as c_long as c_ulong,
            ids.as_mut_ptr() as usize as c_ulong,
            (ids.len() * std::mem::size_of::<i32>()) as c_ulong,
            0,
        )
        .map_err(map_syscall_err)?;
        let actual_bytes = usize::try_from(read_long)
            .map_err(|_| LinuxError::InvalidFormat("negative keyring read length"))?;
        let actual_count = (actual_bytes / std::mem::size_of::<i32>()).min(ids.len());

        let mut entries = Vec::with_capacity(actual_count);
        let mut desc_buf = vec![0u8; MAX_DESCRIBE_BYTES];
        for &id in &ids[..actual_count] {
            let desc_len_res = keyctl(
                KEYCTL_DESCRIBE,
                id as c_long as c_ulong,
                desc_buf.as_mut_ptr() as usize as c_ulong,
                desc_buf.len() as c_ulong,
                0,
            );
            let Ok(desc_len_long) = desc_len_res else {
                continue;
            };
            let Ok(desc_len) = usize::try_from(desc_len_long) else {
                continue;
            };
            let bounded = desc_len.min(desc_buf.len());
            let text = String::from_utf8_lossy(&desc_buf[..bounded]);
            if let Ok(entry) = parse_keyctl_describe(id, &text) {
                entries.push(entry);
            }
        }
        Ok(entries)
    }

    pub(super) fn set_timeout(
        scope: KeyringScope,
        service: &str,
        account: &str,
        timeout_secs: u32,
    ) -> Result<(), LinuxError> {
        let keyring_id = ensure_keyring_id(scope, false)?;
        let desc = key_description(service, account)?;
        let key_id = search_key(keyring_id, &desc)?.ok_or(LinuxError::NotFound)?;
        keyctl(
            KEYCTL_SET_TIMEOUT,
            key_id as c_long as c_ulong,
            c_ulong::from(timeout_secs),
            0,
            0,
        )
        .map_err(map_syscall_err)?;
        Ok(())
    }
}
