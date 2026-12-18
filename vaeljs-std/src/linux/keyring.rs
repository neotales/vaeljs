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
///
/// Note: keys created by this module use the kernel `"user"` key
/// type, whose payload is capped at [`MAX_USER_KEY_BYTES`] (32 767 bytes)
/// by the kernel regardless of the destination keyring, so the effective
/// write limit is the smaller value.
pub const MAX_SECRET_BYTES: usize = 1024 * 1024;

/// Maximum payload accepted by the kernel `"user"` key type (32 767 bytes).
///
/// Payloads larger than this are rejected with
/// [`LinuxError::LimitExceeded`] before the `add_key` syscall, matching the
/// kernel boundary instead of surfacing a raw `EINVAL`.
pub const MAX_USER_KEY_BYTES: usize = 32_767;

/// Maximum key entries returned by [`list_keys`].
pub const MAX_KEYRING_KEYS: usize = 4096;

/// Target Linux kernel keyring scope.
///
/// Scope guarantees:
///
/// | Scope | Lifetime | Sharing | Typical availability |
/// | --- | --- | --- | --- |
/// | [`KeyringScope::Process`] | Dies with the process | Thread group only | Always |
/// | [`KeyringScope::Session`] | Dies with the session | Processes in the same session | Only when a session keyring was installed (e.g. by `pam_keyinit`); absent in many containers/systemd units, where session operations fail with [`LinuxError::Unavailable`] |
/// | [`KeyringScope::User`] | Persists until explicitly removed or reboot | All processes of the same UID | Always (kernel permitting) |
///
/// All three scopes support save/get/remove/timeout symmetrically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyringScope {
    /// Session keyring (`KEY_SPEC_SESSION_KEYRING`). Only present when a
    /// session keyring was installed (see enum-level availability notes).
    Session,
    /// User keyring (`KEY_SPEC_USER_KEYRING`). Shared by all processes of
    /// the UID and outlives them; keys are staged in a fresh temporary
    /// process keyring plus `KEYCTL_SETPERM`/`KEYCTL_LINK` so they stay
    /// readable/deletable, with possessor+owner-only permissions.
    User,
    /// Process keyring (`KEY_SPEC_PROCESS_KEYRING`). Dies with the process.
    Process,
}

/// Kernel key permission mask granting view/read/write/search/link/setattr
/// to the possessor and to the owning user only (`KEY_POS_ALL | KEY_USR_ALL`
/// = `0x3f00_0000 | 0x003f_0000` in `include/linux/key.h`).
///
/// Group (`0x0000_ff00`) and other (`0x0000_00ff`) classes get zero bits:
/// user-scope keys created by this module are never shared with any other
/// UID/GID.
pub const KEY_PERM_USER_OWNER: u32 = 0x3f3f_0000;

/// Sentinel prefix for the v2 kernel key description namespace.
///
/// The prefix starts with `\x1f` (unit separator), a control
/// character [`validate_identifier`] rejects in both `service` and
/// `account`. A legacy `"{service}:{account}"` description can
/// therefore NEVER carry this prefix — unlike any printable prefix,
/// which some `(service, account)` pair would reproduce as a legacy
/// description (split at the first `:`) — so v2 descriptions can
/// never collide with a legacy key.
pub const KEY_DESCRIPTION_PREFIX: &str = "\u{1f}vael:v2:";

/// Encodes `(service, account)` as an unambiguous kernel key description
/// (`"\x1fvael:v2:<service_len>:<service>:<account>"`, where
/// `service_len` is the byte length of `service`).
///
/// Length-prefixing means distinct pairs such as `("a:b", "c")` and
/// `("a", "b:c")` never collide, unlike a plain `"{service}:{account}"`
/// join, and the [`KEY_DESCRIPTION_PREFIX`] sentinel (which contains
/// a control character legacy identifiers cannot contain) means a
/// v2 description can never equal any legacy description either.
#[must_use]
pub fn encode_key_description(service: &str, account: &str) -> String {
    format!(
        "{KEY_DESCRIPTION_PREFIX}{}:{service}:{account}",
        service.len()
    )
}

/// Returns the legacy `"{service}:{account}"` description for a pair,
/// but only when it is unambiguous: neither component may contain
/// `:` (otherwise the legacy join could be the description of a
/// different pair). Legacy fallback lookups and migration cleanup
/// search this description only when it returns `Some`.
#[must_use]
pub fn legacy_key_description(service: &str, account: &str) -> Option<String> {
    if service.contains(':') || account.contains(':') {
        return None;
    }
    Some(format!("{service}:{account}"))
}

/// Parses a [`encode_key_description`] description back into
/// `(service, account)`, falling back to the legacy `"{service}:{account}"`
/// form (split at the LAST `:`) for keys written before length-prefixing.
/// Only the `\x1fvael:v2:` sentinel form uses length-prefixing; every
/// other (printable) description is legacy and splits at the last
/// colon, so `a:b:c` parses as `("a:b", "c")` and `vael:1:a:b` as
/// `("vael:1:a", "b")`.
fn parse_key_description(description: &str) -> Option<(String, String)> {
    if let Some(rest) = description.strip_prefix(KEY_DESCRIPTION_PREFIX) {
        let (len_str, after_len) = rest.split_once(':')?;
        if len_str.is_empty() || !len_str.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let service_len: usize = len_str.parse().ok()?;
        let service = after_len.get(..service_len)?;
        let account = after_len.get(service_len..)?.strip_prefix(':')?;
        if !service.is_empty() && !account.is_empty() {
            return Some((service.to_owned(), account.to_owned()));
        }
        return None;
    }
    // Descriptions led by the sentinel control character that do not
    // parse as v2 are never legacy keys (legacy identifiers contain
    // no control characters).
    if description.starts_with('\u{1f}') {
        return None;
    }
    // Legacy descriptions split at the LAST colon (matching the
    // pre-v2 base behavior): `a:b:c` -> (`a:b`, `c`) and a printable
    // `vael:1:a:b` -> (`vael:1:a`, `b`). There is deliberately NO
    // printable `vael:<len>:...` pre-release decode branch: only the
    // `\x1fvael:v2:` sentinel above uses the length-prefixed form.
    let (svc, acct) = description.rsplit_once(':')?;
    if svc.is_empty() || acct.is_empty() {
        return None;
    }
    Some((svc.to_owned(), acct.to_owned()))
}

/// Returns the legacy `"{service}:{account}"` literal ONLY for
/// colon-free pairs. The pre-v2 format allowed `:` in both fields,
/// so ANY pair with `service.contains(':') || account.contains(':')`
/// is inherently ambiguous against another pair (`("a:b", "c")` vs
/// `("a", "b:c")` both join to `"a:b:c"`): such a pair must NEVER
/// read, migrate, or delete another account's legacy key, so it
/// uses ONLY the unambiguous v2 encoding. The `rsplit_once(':')`
/// round-trip is kept as a second belt-and-braces check.
#[allow(dead_code)] // used only by the `linux` impl + tests
fn legacy_literal_description(service: &str, account: &str) -> Option<String> {
    if service.contains(':') || account.contains(':') {
        return None;
    }
    let literal = format!("{service}:{account}");
    if parse_key_description(&literal) == Some((service.to_owned(), account.to_owned())) {
        Some(literal)
    } else {
        None
    }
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
    /// Parsed `service` when the description follows the length-prefixed
    /// [`encode_key_description`] form (legacy `"{service}:{account}"`
    /// descriptions are also parsed).
    pub service: Option<String>,
    /// Parsed `account` (see [`KeyEntry::service`]).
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

    let (service, account) = match parse_key_description(&description) {
        Some((svc, acct)) => (Some(svc), Some(acct)),
        None => (None, None),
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
/// An empty payload is rejected with [`LinuxError::InvalidInput`] (the
/// kernel `"user"` key type rejects zero-length payloads with `EINVAL`);
/// use [`remove_secret`] to delete a key instead.
///
/// # Errors
///
/// Returns [`LinuxError`] on invalid input, oversized payload
/// ([`MAX_USER_KEY_BYTES`]), or kernel failure.
pub fn save_secret(
    scope: KeyringScope,
    service: &str,
    account: &str,
    secret: &[u8],
) -> Result<(), LinuxError> {
    validate_identifier(service)?;
    validate_identifier(account)?;
    if secret.is_empty() {
        return Err(LinuxError::InvalidInput("secret payload must not be empty"));
    }
    if secret.len() > MAX_SECRET_BYTES {
        return Err(LinuxError::LimitExceeded("secret payload exceeds 1 MiB"));
    }
    if secret.len() > MAX_USER_KEY_BYTES {
        return Err(LinuxError::LimitExceeded(
            "kernel user key payload exceeds 32767 bytes",
        ));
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
        KEY_PERM_USER_OWNER, KeyEntry, KeyringScope, MAX_KEYRING_KEYS, MAX_SECRET_BYTES,
        encode_key_description, legacy_literal_description, parse_keyctl_describe,
    };
    use crate::linux::LinuxError;

    const KEY_SPEC_PROCESS_KEYRING: i32 = -2;
    const KEY_SPEC_SESSION_KEYRING: i32 = -3;
    const KEY_SPEC_USER_KEYRING: i32 = -4;

    const KEYCTL_GET_KEYRING_ID: c_int = 0;
    const KEYCTL_REVOKE: c_int = 3;
    const KEYCTL_SETPERM: c_int = 5;
    const KEYCTL_DESCRIBE: c_int = 6;
    const KEYCTL_LINK: c_int = 8;
    const KEYCTL_UNLINK: c_int = 9;
    const KEYCTL_READ: c_int = 11;
    const KEYCTL_SET_TIMEOUT: c_int = 15;

    /// Permission mask granting view|read|write|search|link|setattr only
    /// to the possessor and the owning user (`KEY_POS_ALL | KEY_USR_ALL` =
    /// `0x3f3f_0000`). Group and other classes deliberately get zero bits
    /// so user-scope keys are never shared.
    const KEY_PERM_OWNER_ONLY: c_ulong = KEY_PERM_USER_OWNER as c_ulong;

    const MAX_DESCRIBE_BYTES: usize = 8192;

    const fn scope_serial(scope: KeyringScope) -> i32 {
        match scope {
            KeyringScope::Session => KEY_SPEC_SESSION_KEYRING,
            KeyringScope::User => KEY_SPEC_USER_KEYRING,
            KeyringScope::Process => KEY_SPEC_PROCESS_KEYRING,
        }
    }

    fn key_description(service: &str, account: &str) -> Result<CString, LinuxError> {
        CString::new(encode_key_description(service, account))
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
            Some(libc::ENOSYS) | Some(libc::EOPNOTSUPP) => {
                LinuxError::Unavailable("kernel keyctl syscall unavailable")
            }
            Some(libc::EINVAL) => {
                LinuxError::InvalidInput("kernel keyring rejected invalid argument")
            }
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

    /// Searches ONLY the direct children of `keyring_id` for an exact
    /// description match (bounded like [`list_keys`]): enumerates the
    /// keyring's own key ids and compares each child's `KEYCTL_DESCRIBE`
    /// description bytes. Never descends into linked sub-keyrings, so
    /// a user-scope key staged (transiently) under a keyring linked
    /// into the process keyring can never be read, timed out, or
    /// removed through the process scope.
    fn search_direct_child(keyring_id: i32, desc: &[u8]) -> Result<Option<i32>, LinuxError> {
        let size_long = keyctl(KEYCTL_READ, keyring_id as c_long as c_ulong, 0, 0, 0)
            .map_err(map_syscall_err)?;
        let size = usize::try_from(size_long)
            .map_err(|_| LinuxError::InvalidFormat("negative keyring size"))?;
        if size == 0 {
            return Ok(None);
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
        let mut desc_buf = vec![0u8; MAX_DESCRIBE_BYTES];
        for &id in &ids[..actual_count] {
            let Ok(desc_len_long) = keyctl(
                KEYCTL_DESCRIBE,
                id as c_long as c_ulong,
                desc_buf.as_mut_ptr() as usize as c_ulong,
                desc_buf.len() as c_ulong,
                0,
            ) else {
                continue;
            };
            let Ok(desc_len) = usize::try_from(desc_len_long) else {
                continue;
            };
            let bounded = desc_len.min(desc_buf.len());
            let text = &desc_buf[..bounded];
            // `KEYCTL_DESCRIBE` format: `type;uid;gid;perm;description`.
            // Compare raw bytes after the fourth `;` — descriptions
            // are exact byte strings, never lossy-decoded here.
            let mut semis = 0usize;
            let mut found_at = None;
            for (idx, &b) in text.iter().enumerate() {
                if b == b';' {
                    semis += 1;
                    if semis == 4 {
                        found_at = Some(idx + 1);
                        break;
                    }
                }
            }
            // Verify the key TYPE is `user` (the `KEYCTL_SEARCH`
            // `"user"` filter) so process-scope lookup/remove/timeout
            // can never select a non-`user` key (e.g. a keyring or
            // asymmetric key) that merely shares the description.
            if !text.starts_with(b"user;") {
                continue;
            }
            if let Some(start) = found_at {
                // `KEYCTL_DESCRIBE` may include a trailing NUL in
                // its reported length; compare without it.
                let mut end = text.len();
                while end > start && text[end - 1] == 0 {
                    end -= 1;
                }
                if &text[start..end] == desc {
                    return Ok(Some(id));
                }
            }
        }
        Ok(None)
    }

    /// Finds the key for `(service, account)` in `scope`'s keyring:
    /// first the v2 sentinel description, then — only when the
    /// legacy `"{service}:{account}"` literal parses back to this
    /// exact pair under `rsplit_once(':')` — that legacy description.
    /// ALL scopes search
    /// DIRECT CHILDREN ONLY ([`search_direct_child`]): `get`,
    /// `set_timeout`, and `remove` must agree on one search scope, or
    /// removing a direct-child v2 key could leave a nested-keyring
    /// legacy key that a recursive lookup would then resurrect.
    fn find_key(
        _scope: KeyringScope,
        keyring_id: i32,
        service: &str,
        account: &str,
    ) -> Result<Option<i32>, LinuxError> {
        let search = |desc: &CString| -> Result<Option<i32>, LinuxError> {
            search_direct_child(keyring_id, desc.as_bytes())
        };
        let desc = key_description(service, account)?;
        if let Some(id) = search(&desc)? {
            return Ok(Some(id));
        }
        // Legacy recovery: ONLY for colon-free pairs (see
        // `legacy_literal_description`): a colon-bearing pair such
        // as `("a:b", "c")` or `("a", "b:c")` never claims the
        // ambiguous literal `"a:b:c"` (it may belong to either
        // pair) here, in migration, or in removal — only the v2
        // sentinel description is used for such pairs.
        if let Some(legacy) = legacy_literal_description(service, account) {
            let legacy_desc = CString::new(legacy)
                .map_err(|_| LinuxError::InvalidInput("key description contains NUL"))?;
            if let Some(id) = search(&legacy_desc)? {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }

    /// Best-effort removal of the legacy `"{service}:{account}"` key
    /// after a successful v2 save (migration): a re-save writes the
    /// new sentinel key and cleans up the pre-existing legacy key so
    /// the secret exists under exactly one description.
    fn remove_legacy_key(_scope: KeyringScope, keyring_id: i32, service: &str, account: &str) {
        let Some(legacy) = legacy_literal_description(service, account) else {
            return;
        };
        let Ok(legacy_desc) = CString::new(legacy) else {
            return;
        };
        // DIRECT children of the target keyring ONLY (never a
        // recursive search): a legacy key staged in a nested
        // linked keyring must never be unlinked/revoked through
        // this keyring. And the key is revoked ONLY when unlinking
        // it from THIS exact keyring succeeded.
        if let Ok(Some(key_id)) = search_direct_child(keyring_id, legacy_desc.as_bytes())
            && keyctl(
                KEYCTL_UNLINK,
                key_id as c_long as c_ulong,
                keyring_id as c_long as c_ulong,
                0,
                0,
            )
            .is_ok()
        {
            let _ = keyctl(KEYCTL_REVOKE, key_id as c_long as c_ulong, 0, 0, 0);
        }
    }

    pub(super) fn is_available() -> bool {
        // Probe the process keyring first (always present when keyctl
        // works), then session/user. `ENOKEY` means keyrings are supported
        // but that particular keyring has not been created yet, which
        // still counts as available; `ENOSYS`/`EINVAL` do not.
        for spec in [
            KEY_SPEC_PROCESS_KEYRING,
            KEY_SPEC_SESSION_KEYRING,
            KEY_SPEC_USER_KEYRING,
        ] {
            match keyctl(KEYCTL_GET_KEYRING_ID, spec as c_long as c_ulong, 0, 0, 0) {
                Ok(_) => return true,
                Err(err) if matches!(err.raw_os_error(), Some(libc::ENOKEY)) => return true,
                Err(_) => {}
            }
        }
        false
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
        let Some(key_id) = find_key(scope, keyring_id, service, account)? else {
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

    /// Creates a `"user"` key in `keyring_id` and returns its serial.
    fn add_key(keyring_id: i32, desc: &CString, secret: &[u8]) -> Result<i32, LinuxError> {
        add_key_typed(c"user".as_ptr(), Some(desc.as_ptr()), secret, keyring_id)
    }

    /// `add_key(2)` with explicit type/description pointers. A `None`
    /// description is reserved for anonymous keys; user-scope staging
    /// below always passes a unique non-empty staging description.
    fn add_key_typed(
        key_type: *const c_char,
        desc: Option<*const c_char>,
        secret: &[u8],
        keyring_id: i32,
    ) -> Result<i32, LinuxError> {
        let payload_ptr = if secret.is_empty() {
            ptr::null()
        } else {
            secret.as_ptr().cast::<c_void>()
        };
        // SAFETY: `key_type`/`desc` (when present) are NUL-terminated or
        // NULL for an anonymous keyring; `payload_ptr` is valid for
        // `secret.len()`.
        let rc = unsafe {
            libc::syscall(
                libc::SYS_add_key,
                key_type,
                desc.unwrap_or(ptr::null()),
                payload_ptr,
                secret.len(),
                c_long::from(keyring_id),
            )
        };
        if rc < 0 {
            Err(map_syscall_err(io::Error::last_os_error()))
        } else {
            i32::try_from(rc).map_err(|_| LinuxError::InvalidFormat("invalid key serial"))
        }
    }

    pub(super) fn save_secret(
        scope: KeyringScope,
        service: &str,
        account: &str,
        secret: &[u8],
    ) -> Result<(), LinuxError> {
        let desc = key_description(service, account)?;
        if scope == KeyringScope::User {
            // A key added directly to the user keyring is not in the
            // caller's possession, so the kernel applies the default
            // user-class permissions (view only) and the key becomes
            // unreadable/undeletable through this API. Instead, stage
            // the key in a fresh temporary keyring under
            // `KEY_SPEC_PROCESS_KEYRING` with a unique non-empty
            // description (where we possess it) — never in the session
            // keyring, whose existing same-description key must not be
            // updated or unlinked — grant possessor+owner-only
            // permissions with `KEYCTL_SETPERM`, link it into the user
            // keyring, unlink it from the staging keyring, then revoke
            // and unlink the staging keyring itself (revoke first,
            // while the process-keyring link still grants possession).
            let user_id = ensure_keyring_id(KeyringScope::User, true)?;
            static STAGE_COUNTER: std::sync::atomic::AtomicU64 =
                std::sync::atomic::AtomicU64::new(0);
            let stage_n = STAGE_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let stage_desc = CString::new(format!(
                "\u{1f}vael:stage-keyring-{}-{stage_n}",
                std::process::id()
            ))
            .map_err(|_| LinuxError::InvalidInput("staging keyring description contains NUL"))?;
            // NOTE on the staging window: a kernel key has exactly
            // one immutable description, so the staged key must be
            // created under the final v2 description inside the
            // staging keyring for the `KEYCTL_LINK` into the user
            // keyring to be findable there. The window is closed on
            // the reader side instead: process-scope lookups use
            // DIRECT-child search (`search_direct_child`), which
            // never descends into the staging keyring linked into
            // the process keyring, so a concurrent process-scope
            // get/set_timeout/remove can never reach the staged key.
            // The staging keyring's own description additionally
            // carries the `\x1f` sentinel so it can never collide
            // with a user-accessible key description.
            let staging_id = match add_key_typed(
                c"keyring".as_ptr(),
                Some(stage_desc.as_ptr()),
                &[],
                KEY_SPEC_PROCESS_KEYRING,
            ) {
                Ok(id) => id,
                Err(LinuxError::NotFound) => {
                    return Err(LinuxError::Unavailable(
                        "no process keyring available to create user key",
                    ));
                }
                Err(err) => return Err(err),
            };
            let serial = match add_key(staging_id, &desc, secret) {
                Ok(serial) => serial,
                Err(err) => {
                    // Revoke BEFORE unlink: while still linked into
                    // the process keyring we possess the staging
                    // keyring, so the revoke is authorized; unlinking
                    // first could strand it unrevoked.
                    let _ = keyctl(KEYCTL_REVOKE, staging_id as c_long as c_ulong, 0, 0, 0);
                    let _ = keyctl(
                        KEYCTL_UNLINK,
                        staging_id as c_long as c_ulong,
                        KEY_SPEC_PROCESS_KEYRING as c_long as c_ulong,
                        0,
                        0,
                    );
                    return Err(err);
                }
            };
            let cleanup = |result: Result<(), LinuxError>| -> Result<(), LinuxError> {
                if result.is_err() {
                    // Best-effort: do not leave an orphan key or the
                    // staging keyring behind.
                    let _ = keyctl(
                        KEYCTL_UNLINK,
                        serial as c_long as c_ulong,
                        staging_id as c_long as c_ulong,
                        0,
                        0,
                    );
                    let _ = keyctl(KEYCTL_REVOKE, serial as c_long as c_ulong, 0, 0, 0);
                }
                // Revoke BEFORE unlink (see the add-failure path):
                // possession via the process-keyring link authorizes
                // the revoke; unlinking first could strand it.
                let _ = keyctl(KEYCTL_REVOKE, staging_id as c_long as c_ulong, 0, 0, 0);
                let _ = keyctl(
                    KEYCTL_UNLINK,
                    staging_id as c_long as c_ulong,
                    KEY_SPEC_PROCESS_KEYRING as c_long as c_ulong,
                    0,
                    0,
                );
                result
            };
            cleanup((|| {
                keyctl(
                    KEYCTL_SETPERM,
                    serial as c_long as c_ulong,
                    KEY_PERM_OWNER_ONLY,
                    0,
                    0,
                )
                .map_err(map_syscall_err)?;
                keyctl(
                    KEYCTL_LINK,
                    serial as c_long as c_ulong,
                    user_id as c_long as c_ulong,
                    0,
                    0,
                )
                .map_err(map_syscall_err)?;
                keyctl(
                    KEYCTL_UNLINK,
                    serial as c_long as c_ulong,
                    staging_id as c_long as c_ulong,
                    0,
                    0,
                )
                .map_err(map_syscall_err)?;
                Ok(())
            })())?;
            // Migration: a successful v2 save cleans up any
            // pre-existing legacy key for this pair.
            remove_legacy_key(KeyringScope::User, user_id, service, account);
            return Ok(());
        }
        let keyring_id = match ensure_keyring_id(scope, true) {
            Ok(id) => id,
            Err(LinuxError::NotFound) if scope == KeyringScope::Session => {
                return Err(LinuxError::Unavailable("no session keyring"));
            }
            Err(err) => return Err(err),
        };
        add_key(keyring_id, &desc, secret)?;
        remove_legacy_key(scope, keyring_id, service, account);
        Ok(())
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
        // Remove BOTH the v2 sentinel key AND any matching legacy
        // key (they can coexist when a legacy key was written after
        // migration), so a lookup after `removeSecret` returned
        // `true` can never resurrect an old legacy secret. Both keys
        // are DIRECT children of this keyring only (see below), and
        // each is revoked only when its unlink from this keyring
        // succeeded.
        // Direct-child search ONLY, for every scope — the same scope
        // `find_key`/`get`/`set_timeout` use. A recursive search here
        // could `KEYCTL_UNLINK` a nested-keyring key from the wrong
        // parent (or fail), while a recursive `get` could resurrect a
        // legacy secret nested in a linked keyring after the direct
        // v2 key was removed.
        let v2_desc = key_description(service, account)?;
        let v2_id = search_direct_child(keyring_id, v2_desc.as_bytes())?;
        // Only claim a legacy literal for a colon-free pair — a
        // colon-bearing pair's literal is ambiguous against another
        // pair (see `legacy_literal_description`).
        let legacy_id = match legacy_literal_description(service, account) {
            Some(legacy_literal) => search_direct_child(keyring_id, legacy_literal.as_bytes())?,
            None => None,
        };
        let mut removed_any = false;
        let mut first_error: Option<LinuxError> = None;
        for key_id in [v2_id, legacy_id].into_iter().flatten() {
            match keyctl(
                KEYCTL_UNLINK,
                key_id as c_long as c_ulong,
                keyring_id as c_long as c_ulong,
                0,
                0,
            ) {
                Ok(_) => {
                    // Best-effort revoke so stale references cannot
                    // read old secret material.
                    let _ = keyctl(KEYCTL_REVOKE, key_id as c_long as c_ulong, 0, 0, 0);
                    removed_any = true;
                }
                Err(err) => {
                    first_error.get_or_insert_with(|| map_syscall_err(err));
                }
            }
        }
        // NEVER suppress an unlink failure after partial success: if
        // any found key could not be unlinked, the caller must see
        // an error (the key may still be readable), even when another
        // key was removed successfully.
        if let Some(err) = first_error {
            return Err(err);
        }
        Ok(removed_any)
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
        let key_id = find_key(scope, keyring_id, service, account)?.ok_or(LinuxError::NotFound)?;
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

    #[cfg(test)]
    mod live_tests {
        use super::*;
        use crate::linux::keyring::{get_secret, save_secret, set_timeout};

        #[test]
        fn legacy_process_key_read_timeout_migrate_and_remove() {
            if !is_available() {
                return;
            }
            let svc = format!("vael-legacy-test-{}", std::process::id());
            let acct = "tester";
            let process_id = match ensure_keyring_id(KeyringScope::Process, true) {
                Ok(id) => id,
                Err(_) => return,
            };
            let legacy = CString::new(format!("{svc}:{acct}")).expect("legacy desc");
            // Seed a pre-existing legacy "{service}:{account}" key.
            let legacy_id = match add_key(process_id, &legacy, b"legacy-value") {
                Ok(id) => id,
                Err(_) => return,
            };
            // Legacy fallback: readable and timeout-able via the
            // public API even before migration.
            let fetched = get_secret(KeyringScope::Process, &svc, acct)
                .expect("get legacy")
                .expect("legacy present");
            assert_eq!(fetched.as_slice(), b"legacy-value");
            set_timeout(KeyringScope::Process, &svc, acct, 60).expect("set_timeout legacy");

            // Re-saving writes the v2 sentinel key and cleans up the
            // legacy key.
            save_secret(KeyringScope::Process, &svc, acct, b"v2-value").expect("save migrates");
            assert!(
                search_direct_child(process_id, legacy.as_bytes())
                    .expect("legacy search")
                    .is_none(),
                "legacy key must be cleaned up after migration"
            );
            let migrated = get_secret(KeyringScope::Process, &svc, acct)
                .expect("get migrated")
                .expect("migrated present");
            assert_eq!(migrated.as_slice(), b"v2-value");

            // A colon-bearing pair never falls back to a legacy key.
            assert!(super::super::legacy_key_description("a:b", "c").is_none());
            assert_eq!(
                super::super::legacy_key_description(&svc, acct).as_deref(),
                Some(format!("{svc}:{acct}").as_str())
            );

            // Cleanup (also revokes the seeded id defensively).
            let _ = keyctl(
                KEYCTL_UNLINK,
                legacy_id as c_long as c_ulong,
                process_id as c_long as c_ulong,
                0,
                0,
            );
            let _ = super::super::remove_secret(KeyringScope::Process, &svc, acct);
        }

        #[test]
        fn user_scope_key_invisible_to_process_scope() {
            if !is_available() {
                return;
            }
            let svc = format!("vael-scope-test-{}", std::process::id());
            let acct = "tester";
            if save_secret(KeyringScope::User, &svc, acct, b"user-value").is_err() {
                return;
            }
            // The user key must not be readable through process scope
            // (direct-child search never reaches it), and a
            // process-scope timeout must miss it too.
            assert!(
                get_secret(KeyringScope::Process, &svc, acct)
                    .expect("process get")
                    .is_none(),
                "user-scope key leaked into process scope"
            );
            assert!(matches!(
                set_timeout(KeyringScope::Process, &svc, acct, 60),
                Err(LinuxError::NotFound)
            ));
            let _ = super::super::remove_secret(KeyringScope::User, &svc, acct);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        KEY_DESCRIPTION_PREFIX, encode_key_description, legacy_key_description,
        legacy_literal_description, parse_keyctl_describe,
    };

    #[test]
    fn v2_encoding_never_collides_with_legacy_or_other_pairs() {
        // The sentinel contains \x1f, which validated identifiers
        // can never contain, so no legacy description can carry it.
        assert!(KEY_DESCRIPTION_PREFIX.contains('\u{1f}'));
        let pairs = [
            ("a:b", "c"),
            ("a", "b:c"),
            ("vael", "1:a:b"),
            ("vael", "8:vael-app:alice"),
            ("svc", "acct"),
            ("a:b:c", "d:e"),
        ];
        let encoded: Vec<String> = pairs
            .iter()
            .map(|(s, a)| encode_key_description(s, a))
            .collect();
        for (i, enc) in encoded.iter().enumerate() {
            assert!(enc.starts_with(KEY_DESCRIPTION_PREFIX), "{enc:?}");
            // Never equal to ANY pair's legacy description.
            for (s, a) in pairs {
                assert_ne!(enc.as_str(), format!("{s}:{a}"), "collision for {s}:{a}");
            }
            // Distinct pairs encode distinctly.
            for (j, other) in encoded.iter().enumerate() {
                if i != j {
                    assert_ne!(enc, other);
                }
            }
            // Round-trips through the describe parser.
            let desc = format!("user;1000;1000;3f3f0000;{enc}");
            let parsed = parse_keyctl_describe(7, &desc).expect("parse v2");
            assert_eq!(parsed.service.as_deref(), Some(pairs[i].0));
            assert_eq!(parsed.account.as_deref(), Some(pairs[i].1));
        }
        // Legacy eligibility: only colon-free pairs.
        assert_eq!(
            legacy_key_description("svc", "acct").as_deref(),
            Some("svc:acct")
        );
        assert_eq!(legacy_key_description("a:b", "c"), None);
        assert_eq!(legacy_key_description("a", "b:c"), None);
        // A sentinel-led malformed description never parses as legacy.
        let bad = parse_keyctl_describe(9, "user;1000;1000;3f3f0000;\u{1f}vael:v2:99:a:b")
            .expect("parses describe");
        assert_eq!(bad.service, None);
        // Legacy descriptions split at the LAST colon; a printable
        // `vael:<len>:...` description is legacy, never length-prefixed.
        let legacy = parse_keyctl_describe(10, "user;1000;1000;3f3f0000;a:b:c").expect("legacy");
        assert_eq!(legacy.service.as_deref(), Some("a:b"));
        assert_eq!(legacy.account.as_deref(), Some("c"));
        let printable =
            parse_keyctl_describe(11, "user;1000;1000;3f3f0000;vael:1:a:b").expect("printable");
        assert_eq!(printable.service.as_deref(), Some("vael:1:a"));
        assert_eq!(printable.account.as_deref(), Some("b"));
    }

    #[test]
    fn legacy_literal_matches_only_when_rsplit_round_trips() {
        // ONLY colon-free pairs have an unambiguous legacy literal.
        // ANY colon-bearing pair is ambiguous: `("a:b", "c")` and
        // `("a", "b:c")` BOTH join to `"a:b:c"`, so neither may ever
        // claim that literal in lookup/timeout/migration/removal —
        // they use ONLY the unambiguous v2 encoding.
        assert_eq!(
            legacy_literal_description("svc", "acct").as_deref(),
            Some("svc:acct")
        );
        assert_eq!(legacy_literal_description("a:b", "c"), None);
        assert_eq!(legacy_literal_description("a", "b:c"), None);
        assert_eq!(legacy_literal_description("a:b", "c:d"), None);
        // The colliding pair can never cross-read: neither side of
        // the ambiguity yields a legacy description at all, while
        // both still encode to distinct v2 descriptions.
        assert_ne!(
            encode_key_description("a:b", "c"),
            encode_key_description("a", "b:c")
        );
        assert_eq!(legacy_key_description("a:b", "c"), None);
        assert_eq!(legacy_key_description("a", "b:c"), None);
        assert_eq!(
            legacy_key_description("svc", "acct").as_deref(),
            Some("svc:acct")
        );
    }
}
