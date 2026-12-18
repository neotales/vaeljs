//! Cross-platform OS user, group, and elevation inspection (`vael:os/user`).
//!
//! * **Unix:** Thread-safe reentrant `getpwuid_r`, `getpwnam_r`, `getgrgid_r`,
//!   `getgrnam_r`, `getgroups`, `getgrouplist`, `getuid`, `getgid`, and `geteuid`
//!   with bounded `ERANGE` retry loops capped at 1 MiB.
//! * **Windows:** Process token (`TokenUser`, `TokenGroups`, `TokenPrimaryGroup`,
//!   `TokenElevation`), `LookupAccountSidW`, `LookupAccountNameW`,
//!   `ConvertStringSidToSidW`, and `ConvertSidToStringSidW` with RAII handle
//!   and `LocalFree` guards.

/// Maximum buffer size for reentrant `passwd` / `group` / token queries (`1 MiB`).
#[cfg(any(unix, target_os = "windows"))]
const MAX_USER_BUFFER_BYTES: usize = 1024 * 1024;

/// Maximum group entries returned in a single query.
#[cfg(any(unix, target_os = "windows"))]
const MAX_GROUP_COUNT: usize = 65_536;

/// Error returned by OS user/group/elevation probes.
#[derive(Debug, thiserror::Error)]
pub enum UserError {
    /// Input contained invalid characters (such as an interior NUL byte).
    #[error("invalid user/group query: {0}")]
    InvalidInput(&'static str),
    /// An OS metadata buffer or group count exceeded safety bounds.
    #[error("OS user/group buffer limit exceeded")]
    LimitExceeded,
    /// Underlying operating system API failure.
    #[error("OS user/group lookup failed: {0}")]
    System(#[from] std::io::Error),
    /// Platform does not support OS user/group introspection.
    #[error("OS user/group lookup is not supported on this platform")]
    Unsupported,
}

/// Lookup key accepted by [`lookup`] and [`lookup_group`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookupKey<'a> {
    /// Account name, `"DOMAIN\\name"`, or Windows SID string (`"S-1-..."`).
    Name(&'a str),
    /// Numeric POSIX UID or GID.
    Id(u32),
}

/// Normalized operating system group record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsGroup {
    /// Group name (or numeric/SID fallback if unmapped).
    pub name: String,
    /// Numeric POSIX GID, or `None` on Windows.
    pub gid: Option<u32>,
    /// Windows SID string (`"S-1-..."`), or `None` on Unix.
    pub sid: Option<String>,
    /// Windows account domain, or `None` on Unix.
    pub domain: Option<String>,
}

/// Normalized operating system user record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsUser {
    /// Login/account username.
    pub username: String,
    /// Numeric POSIX UID, or `None` on Windows.
    pub uid: Option<u32>,
    /// Numeric POSIX primary GID, or `None` on Windows.
    pub gid: Option<u32>,
    /// Windows user SID string (`"S-1-..."`), or `None` on Unix.
    pub sid: Option<String>,
    /// Windows account domain, or `None` on Unix.
    pub domain: Option<String>,
    /// Display / GECOS full name when available.
    pub full_name: Option<String>,
    /// User home directory path when available.
    pub home_dir: Option<String>,
    /// Login shell path on Unix when available, or `None` on Windows.
    pub shell: Option<String>,
    /// Primary group metadata when available.
    pub primary_group: Option<OsGroup>,
}

/// Returns the current effective process user.
///
/// # Errors
///
/// Returns [`UserError`] if the underlying OS user lookup fails or the platform
/// is unsupported.
pub fn current() -> Result<OsUser, UserError> {
    #[cfg(unix)]
    {
        unix_impl::current()
    }
    #[cfg(target_os = "windows")]
    {
        win_impl::current()
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        Err(UserError::Unsupported)
    }
}

/// Looks up a user by username, numeric UID (Unix), or SID / `DOMAIN\user` (Windows).
///
/// Returns `Ok(None)` if no matching user account exists.
///
/// # Errors
///
/// Returns [`UserError`] if `key` contains an interior NUL byte or an OS error occurs.
pub fn lookup(key: LookupKey<'_>) -> Result<Option<OsUser>, UserError> {
    #[cfg(unix)]
    {
        unix_impl::lookup(key)
    }
    #[cfg(target_os = "windows")]
    {
        win_impl::lookup(key)
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        let _ = key;
        Err(UserError::Unsupported)
    }
}

/// Looks up a group by group name, numeric GID (Unix), or SID / `DOMAIN\group` (Windows).
///
/// Returns `Ok(None)` if no matching group exists.
///
/// # Errors
///
/// Returns [`UserError`] if `key` contains an interior NUL byte or an OS error occurs.
pub fn lookup_group(key: LookupKey<'_>) -> Result<Option<OsGroup>, UserError> {
    #[cfg(unix)]
    {
        unix_impl::lookup_group(key)
    }
    #[cfg(target_os = "windows")]
    {
        win_impl::lookup_group(key)
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        let _ = key;
        Err(UserError::Unsupported)
    }
}

/// Returns the primary and supplementary groups for the current user (`None`)
/// or the specified `username` (`Some(name)`).
///
/// Returns an empty list if `username` does not exist.
///
/// **Platform note (Windows):** On Windows, group enumeration inspects the
/// current process access token (`TokenGroups`) and therefore only returns
/// groups when `username` is `None` or matches the current token user (by
/// account name, `DOMAIN\username`, or SID). Queries for any other account
/// return an empty list (`[]`); full local group enumeration lives in
/// `vael:win32/accounts`.
///
/// # Errors
///
/// Returns [`UserError`] if `username` contains an interior NUL byte or an OS error occurs.
pub fn groups(username: Option<&str>) -> Result<Vec<OsGroup>, UserError> {
    #[cfg(unix)]
    {
        unix_impl::groups(username)
    }
    #[cfg(target_os = "windows")]
    {
        win_impl::groups(username)
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        let _ = username;
        Err(UserError::Unsupported)
    }
}

/// Returns `true` if the current process is running with elevated privileges
/// (`geteuid() == 0` on Unix, `TokenElevation` on Windows).
///
/// # Errors
///
/// Returns [`UserError`] if querying the Windows process token fails or the
/// platform is unsupported.
pub fn is_elevated() -> Result<bool, UserError> {
    #[cfg(unix)]
    {
        Ok(unix_impl::is_elevated())
    }
    #[cfg(target_os = "windows")]
    {
        win_impl::is_elevated()
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        Err(UserError::Unsupported)
    }
}

#[cfg(any(target_os = "windows", test))]
fn is_sid_string(s: &str) -> bool {
    s.as_bytes()
        .get(..4)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"s-1-"))
}

#[cfg(unix)]
#[allow(unsafe_code)]
mod unix_impl {
    use std::collections::HashSet;
    use std::ffi::{CStr, CString, c_char};
    use std::io;
    use std::mem::MaybeUninit;
    use std::ptr;

    use super::{LookupKey, MAX_GROUP_COUNT, MAX_USER_BUFFER_BYTES, OsGroup, OsUser, UserError};

    fn initial_buf_len(sysconf_name: libc::c_int) -> usize {
        // SAFETY: `sysconf` is safe to call with standard `_SC_*` constants.
        let val = unsafe { libc::sysconf(sysconf_name) };
        if val > 0 {
            (val as usize).clamp(1024, 16 * 1024)
        } else {
            4096
        }
    }

    unsafe fn cstr_opt(ptr: *const c_char) -> Option<String> {
        if ptr.is_null() {
            return None;
        }
        // SAFETY: Caller guarantees `ptr` points to a valid NUL-terminated string.
        let s = unsafe { CStr::from_ptr(ptr) }.to_string_lossy();
        if s.is_empty() {
            None
        } else {
            Some(s.into_owned())
        }
    }

    fn parse_gecos_full_name(raw: Option<String>) -> Option<String> {
        let s = raw?;
        let first = s.split(',').next().unwrap_or("").trim();
        if first.is_empty() {
            None
        } else {
            Some(first.to_owned())
        }
    }

    unsafe fn passwd_to_os_user(pwd: &libc::passwd) -> Result<OsUser, UserError> {
        let username = unsafe { cstr_opt(pwd.pw_name) }.unwrap_or_default();
        let full_name = parse_gecos_full_name(unsafe { cstr_opt(pwd.pw_gecos) });
        let home_dir = unsafe { cstr_opt(pwd.pw_dir) };
        let shell = unsafe { cstr_opt(pwd.pw_shell) };
        let uid = pwd.pw_uid;
        let gid = pwd.pw_gid;
        // The primary-group record is advisory metadata (NOS-08): a broken
        // or slow NSS group backend must not fail a successful passwd lookup.
        let primary_group = lookup_group_by_gid(pwd.pw_gid).ok().flatten();
        Ok(OsUser {
            username,
            uid: Some(uid),
            gid: Some(gid),
            sid: None,
            domain: None,
            full_name,
            home_dir,
            shell,
            primary_group,
        })
    }

    unsafe fn group_to_os_group(grp: &libc::group) -> OsGroup {
        let gid = grp.gr_gid;
        let name = unsafe { cstr_opt(grp.gr_name) }.unwrap_or_else(|| gid.to_string());
        OsGroup {
            name,
            gid: Some(gid),
            sid: None,
            domain: None,
        }
    }

    fn to_cstring(s: &str) -> Result<CString, UserError> {
        CString::new(s).map_err(|_| UserError::InvalidInput("name must not contain NUL bytes"))
    }

    fn lookup_user_by_uid(uid: libc::uid_t) -> Result<Option<OsUser>, UserError> {
        let mut buf_len = initial_buf_len(libc::_SC_GETPW_R_SIZE_MAX);
        loop {
            let mut buf = vec![0u8; buf_len];
            let mut pwd = MaybeUninit::<libc::passwd>::uninit();
            let mut result: *mut libc::passwd = ptr::null_mut();
            // SAFETY: `pwd`, `buf`, and `result` are valid writable buffers of `buf_len` bytes.
            let rc = unsafe {
                libc::getpwuid_r(
                    uid,
                    pwd.as_mut_ptr(),
                    buf.as_mut_ptr().cast::<c_char>(),
                    buf.len(),
                    &raw mut result,
                )
            };
            if rc == 0 {
                if result.is_null() {
                    return Ok(None);
                }
                // SAFETY: `getpwuid_r` initialized `pwd` with string pointers into `buf`.
                let pwd_ref = unsafe { pwd.assume_init_ref() };
                return unsafe { passwd_to_os_user(pwd_ref) }.map(Some);
            }
            if rc == libc::ERANGE {
                buf_len = buf_len.saturating_mul(2);
                if buf_len > MAX_USER_BUFFER_BYTES {
                    return Err(UserError::LimitExceeded);
                }
                continue;
            }
            if rc == libc::ENOENT {
                return Ok(None);
            }
            return Err(UserError::System(io::Error::from_raw_os_error(rc)));
        }
    }

    fn lookup_user_by_name(name: &str) -> Result<Option<OsUser>, UserError> {
        let c_name = to_cstring(name)?;
        if name.is_empty() {
            return Ok(None);
        }
        let mut buf_len = initial_buf_len(libc::_SC_GETPW_R_SIZE_MAX);
        loop {
            let mut buf = vec![0u8; buf_len];
            let mut pwd = MaybeUninit::<libc::passwd>::uninit();
            let mut result: *mut libc::passwd = ptr::null_mut();
            // SAFETY: `c_name` is NUL-terminated; `pwd`, `buf`, `result` are valid writable memory.
            let rc = unsafe {
                libc::getpwnam_r(
                    c_name.as_ptr(),
                    pwd.as_mut_ptr(),
                    buf.as_mut_ptr().cast::<c_char>(),
                    buf.len(),
                    &raw mut result,
                )
            };
            if rc == 0 {
                if result.is_null() {
                    return Ok(None);
                }
                // SAFETY: `getpwnam_r` initialized `pwd` with string pointers into `buf`.
                let pwd_ref = unsafe { pwd.assume_init_ref() };
                return unsafe { passwd_to_os_user(pwd_ref) }.map(Some);
            }
            if rc == libc::ERANGE {
                buf_len = buf_len.saturating_mul(2);
                if buf_len > MAX_USER_BUFFER_BYTES {
                    return Err(UserError::LimitExceeded);
                }
                continue;
            }
            if rc == libc::ENOENT {
                return Ok(None);
            }
            return Err(UserError::System(io::Error::from_raw_os_error(rc)));
        }
    }

    fn lookup_group_by_gid(gid: libc::gid_t) -> Result<Option<OsGroup>, UserError> {
        let mut buf_len = initial_buf_len(libc::_SC_GETGR_R_SIZE_MAX);
        loop {
            let mut buf = vec![0u8; buf_len];
            let mut grp = MaybeUninit::<libc::group>::uninit();
            let mut result: *mut libc::group = ptr::null_mut();
            // SAFETY: `grp`, `buf`, `result` are valid writable buffers for `getgrgid_r`.
            let rc = unsafe {
                libc::getgrgid_r(
                    gid,
                    grp.as_mut_ptr(),
                    buf.as_mut_ptr().cast::<c_char>(),
                    buf.len(),
                    &raw mut result,
                )
            };
            if rc == 0 {
                if result.is_null() {
                    return Ok(None);
                }
                // SAFETY: `getgrgid_r` initialized `grp` with string pointers into `buf`.
                let grp_ref = unsafe { grp.assume_init_ref() };
                return Ok(Some(unsafe { group_to_os_group(grp_ref) }));
            }
            if rc == libc::ERANGE {
                buf_len = buf_len.saturating_mul(2);
                if buf_len > MAX_USER_BUFFER_BYTES {
                    return Err(UserError::LimitExceeded);
                }
                continue;
            }
            if rc == libc::ENOENT {
                return Ok(None);
            }
            return Err(UserError::System(io::Error::from_raw_os_error(rc)));
        }
    }

    fn lookup_group_by_name(name: &str) -> Result<Option<OsGroup>, UserError> {
        let c_name = to_cstring(name)?;
        if name.is_empty() {
            return Ok(None);
        }
        let mut buf_len = initial_buf_len(libc::_SC_GETGR_R_SIZE_MAX);
        loop {
            let mut buf = vec![0u8; buf_len];
            let mut grp = MaybeUninit::<libc::group>::uninit();
            let mut result: *mut libc::group = ptr::null_mut();
            // SAFETY: `c_name` is NUL-terminated; `grp`, `buf`, `result` are valid writable memory.
            let rc = unsafe {
                libc::getgrnam_r(
                    c_name.as_ptr(),
                    grp.as_mut_ptr(),
                    buf.as_mut_ptr().cast::<c_char>(),
                    buf.len(),
                    &raw mut result,
                )
            };
            if rc == 0 {
                if result.is_null() {
                    return Ok(None);
                }
                // SAFETY: `getgrnam_r` initialized `grp` with string pointers into `buf`.
                let grp_ref = unsafe { grp.assume_init_ref() };
                return Ok(Some(unsafe { group_to_os_group(grp_ref) }));
            }
            if rc == libc::ERANGE {
                buf_len = buf_len.saturating_mul(2);
                if buf_len > MAX_USER_BUFFER_BYTES {
                    return Err(UserError::LimitExceeded);
                }
                continue;
            }
            if rc == libc::ENOENT {
                return Ok(None);
            }
            return Err(UserError::System(io::Error::from_raw_os_error(rc)));
        }
    }

    pub(super) fn current() -> Result<OsUser, UserError> {
        // SAFETY: `geteuid` and `getuid` are always safe to call.
        let euid = unsafe { libc::geteuid() };
        if let Some(user) = lookup_user_by_uid(euid)? {
            return Ok(user);
        }
        let uid = unsafe { libc::getuid() };
        if uid != euid
            && let Some(user) = lookup_user_by_uid(uid)?
        {
            return Ok(user);
        }
        let gid = unsafe { libc::getgid() };
        let primary_group = lookup_group_by_gid(gid)?;
        Ok(OsUser {
            username: euid.to_string(),
            uid: Some(euid),
            gid: Some(gid),
            sid: None,
            domain: None,
            full_name: None,
            home_dir: None,
            shell: None,
            primary_group,
        })
    }

    pub(super) fn lookup(key: LookupKey<'_>) -> Result<Option<OsUser>, UserError> {
        match key {
            LookupKey::Name(name) => lookup_user_by_name(name),
            LookupKey::Id(uid) => lookup_user_by_uid(uid as libc::uid_t),
        }
    }

    pub(super) fn lookup_group(key: LookupKey<'_>) -> Result<Option<OsGroup>, UserError> {
        match key {
            LookupKey::Name(name) => lookup_group_by_name(name),
            LookupKey::Id(gid) => lookup_group_by_gid(gid as libc::gid_t),
        }
    }

    fn resolve_gid_list(gids: &[libc::gid_t]) -> Result<Vec<OsGroup>, UserError> {
        let mut seen = HashSet::with_capacity(gids.len());
        let mut out = Vec::with_capacity(gids.len());
        for &gid in gids {
            if !seen.insert(gid) {
                continue;
            }
            let grp = lookup_group_by_gid(gid)?.unwrap_or_else(|| OsGroup {
                name: gid.to_string(),
                gid: Some(gid),
                sid: None,
                domain: None,
            });
            out.push(grp);
        }
        Ok(out)
    }

    pub(super) fn groups(username: Option<&str>) -> Result<Vec<OsGroup>, UserError> {
        if let Some(name) = username {
            let Some(user) = lookup_user_by_name(name)? else {
                return Ok(Vec::new());
            };
            let c_name = to_cstring(&user.username)?;
            let base_gid = user.gid.unwrap_or(0) as libc::gid_t;
            return groups_for_user(&c_name, base_gid);
        }

        // Current process: primary GID + supplementary GIDs via `getgroups`.
        // SAFETY: `getgid` is always safe.
        let primary_gid = unsafe { libc::getgid() };
        let mut gids = vec![primary_gid];

        let mut last_einval: Option<io::Error> = None;
        for _attempt in 0..4 {
            // SAFETY: Querying group count with `size = 0` and NULL pointer is POSIX-defined.
            let count = unsafe { libc::getgroups(0, ptr::null_mut()) };
            if count < 0 {
                return Err(UserError::System(io::Error::last_os_error()));
            }
            let count_usize = count as usize;
            if count_usize == 0 {
                last_einval = None;
                break;
            }
            if count_usize > MAX_GROUP_COUNT {
                return Err(UserError::LimitExceeded);
            }
            let mut buf = vec![0 as libc::gid_t; count_usize];
            // SAFETY: `buf` has length `count_usize` matching `count`.
            let actual = unsafe { libc::getgroups(count, buf.as_mut_ptr()) };
            if actual >= 0 {
                let actual_usize = (actual as usize).min(buf.len());
                gids.extend_from_slice(&buf[..actual_usize]);
                last_einval = None;
                break;
            }
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINVAL) {
                last_einval = Some(err);
                continue;
            }
            return Err(UserError::System(err));
        }

        if let Some(err) = last_einval {
            return Err(UserError::System(err));
        }

        resolve_gid_list(&gids)
    }

    fn groups_for_user(c_name: &CString, base_gid: libc::gid_t) -> Result<Vec<OsGroup>, UserError> {
        let mut cap = 64usize;
        loop {
            #[cfg(target_vendor = "apple")]
            let mut raw_buf = vec![0 as libc::c_int; cap];
            #[cfg(not(target_vendor = "apple"))]
            let mut raw_buf = vec![0 as libc::gid_t; cap];

            let mut ngroups = cap as libc::c_int;
            // SAFETY: `c_name` is NUL-terminated; `raw_buf` has capacity `ngroups`.
            let rc = unsafe {
                #[cfg(target_vendor = "apple")]
                {
                    libc::getgrouplist(
                        c_name.as_ptr(),
                        base_gid as libc::c_int,
                        raw_buf.as_mut_ptr(),
                        &raw mut ngroups,
                    )
                }
                #[cfg(not(target_vendor = "apple"))]
                {
                    libc::getgrouplist(
                        c_name.as_ptr(),
                        base_gid,
                        raw_buf.as_mut_ptr(),
                        &raw mut ngroups,
                    )
                }
            };

            if rc == -1 {
                let needed = usize::try_from(ngroups).unwrap_or(cap.saturating_mul(2));
                cap = needed.max(cap.saturating_mul(2));
                if cap > MAX_GROUP_COUNT {
                    return Err(UserError::LimitExceeded);
                }
                continue;
            }

            let count = usize::try_from(ngroups).unwrap_or(0).min(raw_buf.len());
            let mut gids = Vec::with_capacity(count + 1);
            gids.push(base_gid);
            for &val in &raw_buf[..count] {
                #[cfg(target_vendor = "apple")]
                gids.push(val as libc::gid_t);
                #[cfg(not(target_vendor = "apple"))]
                gids.push(val);
            }
            return resolve_gid_list(&gids);
        }
    }

    pub(super) fn is_elevated() -> bool {
        // SAFETY: `geteuid` is always safe to call.
        unsafe { libc::geteuid() == 0 }
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod win_impl {
    use core::mem::{offset_of, size_of};
    use std::collections::HashSet;
    use std::ffi::c_void;
    use std::io;
    use std::ptr;

    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_INSUFFICIENT_BUFFER, ERROR_NONE_MAPPED, GetLastError, HANDLE, HLOCAL,
        INVALID_HANDLE_VALUE, LocalFree,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSidToSidW,
    };
    use windows_sys::Win32::Security::{
        GetTokenInformation, IsValidSid, LookupAccountNameW, LookupAccountSidW, PSID,
        SID_AND_ATTRIBUTES, SID_NAME_USE, SidTypeAlias as SID_TYPE_ALIAS,
        SidTypeGroup as SID_TYPE_GROUP, SidTypeUser as SID_TYPE_USER,
        SidTypeWellKnownGroup as SID_TYPE_WELL_KNOWN_GROUP, TOKEN_ELEVATION, TOKEN_GROUPS,
        TOKEN_INFORMATION_CLASS, TOKEN_PRIMARY_GROUP, TOKEN_QUERY, TOKEN_USER, TokenElevation,
        TokenGroups, TokenPrimaryGroup, TokenUser,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    use super::{
        LookupKey, MAX_GROUP_COUNT, MAX_USER_BUFFER_BYTES, OsGroup, OsUser, UserError,
        is_sid_string,
    };

    const MAX_ACCOUNT_CHARS: usize = 1024;
    const MAX_SID_BYTES: usize = 1024;

    struct HandleGuard(HANDLE);

    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                // SAFETY: `self.0` was opened via `OpenProcessToken`.
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    struct LocalFreeGuard(*mut c_void);

    impl Drop for LocalFreeGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` was allocated by `ConvertSidToStringSidW` or `ConvertStringSidToSidW`.
                unsafe {
                    LocalFree(self.0 as HLOCAL);
                }
            }
        }
    }

    fn str_to_wide_z(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn last_os_err() -> UserError {
        // SAFETY: `GetLastError` reads the calling thread's error code.
        let code = unsafe { GetLastError() };
        UserError::System(io::Error::from_raw_os_error(
            i32::try_from(code).unwrap_or(i32::MAX),
        ))
    }

    fn open_current_token() -> Result<HandleGuard, UserError> {
        let mut token: HANDLE = ptr::null_mut();
        // SAFETY: `GetCurrentProcess()` returns a pseudo-handle; `token` is wrapped in `HandleGuard`.
        let ok = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) };
        if ok == 0 || token.is_null() {
            return Err(last_os_err());
        }
        Ok(HandleGuard(token))
    }

    fn get_token_info_aligned(
        token: HANDLE,
        class: TOKEN_INFORMATION_CLASS,
    ) -> Result<(Vec<u64>, usize), UserError> {
        let mut needed: u32 = 0;
        // SAFETY: First call queries required buffer length in `needed`.
        let _ = unsafe { GetTokenInformation(token, class, ptr::null_mut(), 0, &raw mut needed) };
        // SAFETY: Reads thread-local error code.
        let err = unsafe { GetLastError() };
        if err != ERROR_INSUFFICIENT_BUFFER && needed == 0 {
            return Err(UserError::System(io::Error::from_raw_os_error(
                i32::try_from(err).unwrap_or(i32::MAX),
            )));
        }
        let needed_usize = needed as usize;
        if needed_usize == 0 || needed_usize > MAX_USER_BUFFER_BYTES {
            return Err(UserError::LimitExceeded);
        }
        let words = needed_usize.div_ceil(size_of::<u64>());
        let mut buf = vec![0u64; words];
        let mut returned: u32 = 0;
        // SAFETY: `buf` is 8-byte aligned and has at least `needed_usize` bytes.
        let ok = unsafe {
            GetTokenInformation(
                token,
                class,
                buf.as_mut_ptr().cast::<c_void>(),
                needed,
                &raw mut returned,
            )
        };
        if ok == 0 {
            return Err(last_os_err());
        }
        let returned_usize = returned as usize;
        if returned_usize > buf.len() * size_of::<u64>() {
            return Err(UserError::LimitExceeded);
        }
        Ok((buf, returned_usize))
    }

    unsafe fn sid_to_string(sid: PSID) -> Result<String, UserError> {
        if sid.is_null() || unsafe { IsValidSid(sid) } == 0 {
            return Err(UserError::InvalidInput("invalid Windows SID"));
        }
        let mut wide_ptr: *mut u16 = ptr::null_mut();
        // SAFETY: `sid` was validated by `IsValidSid`; `wide_ptr` is freed via `LocalFreeGuard`.
        let ok = unsafe { ConvertSidToStringSidW(sid, &raw mut wide_ptr) };
        if ok == 0 || wide_ptr.is_null() {
            return Err(last_os_err());
        }
        let _guard = LocalFreeGuard(wide_ptr.cast());
        let mut len = 0usize;
        // SAFETY: `wide_ptr` is NUL-terminated and valid while `_guard` is alive.
        unsafe {
            while *wide_ptr.add(len) != 0 {
                len += 1;
                if len > MAX_ACCOUNT_CHARS {
                    return Err(UserError::LimitExceeded);
                }
            }
            let slice = std::slice::from_raw_parts(wide_ptr, len);
            Ok(String::from_utf16_lossy(slice))
        }
    }

    unsafe fn lookup_account_sid(
        sid: PSID,
    ) -> Result<(String, Option<String>, SID_NAME_USE), UserError> {
        let mut name_len: u32 = 0;
        let mut dom_len: u32 = 0;
        let mut use_kind: SID_NAME_USE = 0;
        // SAFETY: Queries required buffer lengths for name and domain.
        let _ = unsafe {
            LookupAccountSidW(
                ptr::null(),
                sid,
                ptr::null_mut(),
                &raw mut name_len,
                ptr::null_mut(),
                &raw mut dom_len,
                &raw mut use_kind,
            )
        };
        // SAFETY: Reads error code from failed sizing call.
        let err = unsafe { GetLastError() };
        if err == ERROR_NONE_MAPPED {
            let sid_str = unsafe { sid_to_string(sid) }?;
            return Ok((sid_str, None, 0));
        }
        if err != ERROR_INSUFFICIENT_BUFFER {
            return Err(UserError::System(io::Error::from_raw_os_error(
                i32::try_from(err).unwrap_or(i32::MAX),
            )));
        }
        if (name_len as usize) > MAX_ACCOUNT_CHARS || (dom_len as usize) > MAX_ACCOUNT_CHARS {
            return Err(UserError::LimitExceeded);
        }
        name_len = name_len.max(1);
        dom_len = dom_len.max(1);
        let mut name_buf = vec![0u16; name_len as usize];
        let mut dom_buf = vec![0u16; dom_len as usize];
        // SAFETY: Both buffers are sized to `name_len` and `dom_len` UTF-16 code units.
        let ok = unsafe {
            LookupAccountSidW(
                ptr::null(),
                sid,
                name_buf.as_mut_ptr(),
                &raw mut name_len,
                dom_buf.as_mut_ptr(),
                &raw mut dom_len,
                &raw mut use_kind,
            )
        };
        if ok == 0 {
            return Err(last_os_err());
        }
        let name_slice = &name_buf[..(name_len as usize).min(name_buf.len())];
        let name_slice = name_slice.split(|&u| u == 0).next().unwrap_or(&[]);
        let dom_slice = &dom_buf[..(dom_len as usize).min(dom_buf.len())];
        let dom_slice = dom_slice.split(|&u| u == 0).next().unwrap_or(&[]);
        let name = String::from_utf16_lossy(name_slice);
        let dom = String::from_utf16_lossy(dom_slice);
        Ok((name, (!dom.is_empty()).then_some(dom), use_kind))
    }

    unsafe fn group_from_sid(sid: PSID) -> Result<OsGroup, UserError> {
        let sid_str = unsafe { sid_to_string(sid) }?;
        let (name, domain, _) = unsafe { lookup_account_sid(sid) }?;
        Ok(OsGroup {
            name,
            gid: None,
            sid: Some(sid_str),
            domain,
        })
    }

    pub(super) fn current() -> Result<OsUser, UserError> {
        let token = open_current_token()?;
        let (user_buf, user_len) = get_token_info_aligned(token.0, TokenUser)?;
        if user_len < size_of::<TOKEN_USER>() {
            return Err(UserError::InvalidInput("truncated TOKEN_USER buffer"));
        }
        // SAFETY: `user_buf` is 8-byte aligned and `user_len >= size_of::<TOKEN_USER>()`.
        let token_user = unsafe { &*user_buf.as_ptr().cast::<TOKEN_USER>() };
        let sid_str = unsafe { sid_to_string(token_user.User.Sid) }?;
        let (username, domain, _) = unsafe { lookup_account_sid(token_user.User.Sid) }?;

        let primary_group = get_token_info_aligned(token.0, TokenPrimaryGroup)
            .ok()
            .and_then(|(pg_buf, pg_len)| {
                if pg_len < size_of::<TOKEN_PRIMARY_GROUP>() {
                    return None;
                }
                // SAFETY: `pg_buf` is 8-byte aligned and `pg_len >= size_of::<TOKEN_PRIMARY_GROUP>()`.
                let pg = unsafe { &*pg_buf.as_ptr().cast::<TOKEN_PRIMARY_GROUP>() };
                unsafe { group_from_sid(pg.PrimaryGroup) }.ok()
            });

        let home_dir = crate::os::dirs::home_dir().map(|p| p.to_string_lossy().into_owned());

        Ok(OsUser {
            username,
            uid: None,
            gid: None,
            sid: Some(sid_str),
            domain,
            full_name: None,
            home_dir,
            shell: None,
            primary_group,
        })
    }

    struct Account {
        name: String,
        sid: String,
        domain: Option<String>,
        kind: SID_NAME_USE,
    }

    fn lookup_account_by_name(name: &str) -> Result<Option<Account>, UserError> {
        if name.contains('\0') {
            return Err(UserError::InvalidInput("name must not contain NUL bytes"));
        }
        if name.is_empty() {
            return Ok(None);
        }
        let wide_name = str_to_wide_z(name);
        let mut sid_len: u32 = 0;
        let mut dom_len: u32 = 0;
        let mut use_kind: SID_NAME_USE = 0;
        // SAFETY: Sizing call for `LookupAccountNameW`.
        let _ = unsafe {
            LookupAccountNameW(
                ptr::null(),
                wide_name.as_ptr(),
                ptr::null_mut(),
                &raw mut sid_len,
                ptr::null_mut(),
                &raw mut dom_len,
                &raw mut use_kind,
            )
        };
        // SAFETY: Reads thread-local error code.
        let err = unsafe { GetLastError() };
        if err == ERROR_NONE_MAPPED {
            return Ok(None);
        }
        if err != ERROR_INSUFFICIENT_BUFFER {
            return Err(UserError::System(io::Error::from_raw_os_error(
                i32::try_from(err).unwrap_or(i32::MAX),
            )));
        }
        if (sid_len as usize) > MAX_SID_BYTES || (dom_len as usize) > MAX_ACCOUNT_CHARS {
            return Err(UserError::LimitExceeded);
        }
        sid_len = sid_len.max(1);
        dom_len = dom_len.max(1);
        let mut sid_buf = vec![0u64; (sid_len as usize).div_ceil(size_of::<u64>()).max(1)];
        let mut dom_buf = vec![0u16; dom_len as usize];
        // SAFETY: `sid_buf` is 8-byte aligned and sized to `sid_len`; `dom_buf` has `dom_len` u16s.
        let ok = unsafe {
            LookupAccountNameW(
                ptr::null(),
                wide_name.as_ptr(),
                sid_buf.as_mut_ptr().cast::<c_void>(),
                &raw mut sid_len,
                dom_buf.as_mut_ptr(),
                &raw mut dom_len,
                &raw mut use_kind,
            )
        };
        if ok == 0 {
            return Err(last_os_err());
        }
        let psid = sid_buf.as_mut_ptr().cast::<c_void>();
        let sid_str = unsafe { sid_to_string(psid) }?;
        let dom_slice = &dom_buf[..(dom_len as usize).min(dom_buf.len())];
        let dom_slice = dom_slice.split(|&u| u == 0).next().unwrap_or(&[]);
        let dom = String::from_utf16_lossy(dom_slice);
        // Canonical account name via `LookupAccountSidW` so short name is normalized.
        let (canonical_name, canonical_dom, _) = unsafe { lookup_account_sid(psid) }?;
        let domain = canonical_dom.or_else(|| (!dom.is_empty()).then_some(dom));
        Ok(Some(Account {
            name: canonical_name,
            sid: sid_str,
            domain,
            kind: use_kind,
        }))
    }

    fn lookup_account_by_sid_str(sid_text: &str) -> Result<Option<Account>, UserError> {
        if sid_text.contains('\0') {
            return Err(UserError::InvalidInput("SID must not contain NUL bytes"));
        }
        let wide_sid = str_to_wide_z(sid_text);
        let mut psid: PSID = ptr::null_mut();
        // SAFETY: `wide_sid` is NUL-terminated; `psid` is freed by `LocalFreeGuard`.
        let ok = unsafe { ConvertStringSidToSidW(wide_sid.as_ptr(), &raw mut psid) };
        if ok == 0 || psid.is_null() {
            return Ok(None);
        }
        let _guard = LocalFreeGuard(psid);
        let sid_str = unsafe { sid_to_string(psid) }?;
        let (name, domain, use_kind) = unsafe { lookup_account_sid(psid) }?;
        Ok(Some(Account {
            name,
            sid: sid_str,
            domain,
            kind: use_kind,
        }))
    }

    pub(super) fn lookup(key: LookupKey<'_>) -> Result<Option<OsUser>, UserError> {
        let LookupKey::Name(name) = key else {
            return Ok(None);
        };
        let found = if is_sid_string(name) {
            lookup_account_by_sid_str(name)?
        } else {
            lookup_account_by_name(name)?
        };
        let Some(account) = found else {
            return Ok(None);
        };
        // Direct `==` (not `matches!` patterns): the `SID_TYPE_*` values are
        // Win32 SDK constants (`SID_NAME_USE`), and pattern use trips
        // `non_upper_case_globals` on some toolchains.
        // Well-known groups are groups only. Classifying them as users made
        // `lookup` and `lookupGroup` both succeed for the same SID.
        let is_user = account.kind == SID_TYPE_USER;
        if !is_user {
            return Ok(None);
        }

        // Enrich with current user's home/primaryGroup if this resolves to current user.
        if let Ok(cur) = current()
            && cur.sid.as_deref() == Some(account.sid.as_str())
        {
            return Ok(Some(cur));
        }

        Ok(Some(OsUser {
            username: account.name,
            uid: None,
            gid: None,
            sid: Some(account.sid),
            domain: account.domain,
            full_name: None,
            home_dir: None,
            shell: None,
            primary_group: None,
        }))
    }

    pub(super) fn lookup_group(key: LookupKey<'_>) -> Result<Option<OsGroup>, UserError> {
        let LookupKey::Name(name) = key else {
            return Ok(None);
        };
        let found = if is_sid_string(name) {
            lookup_account_by_sid_str(name)?
        } else {
            lookup_account_by_name(name)?
        };
        let Some(account) = found else {
            return Ok(None);
        };
        // Direct `==` (not `matches!` patterns) for the Win32 SDK
        // `SID_NAME_USE` constants; see `is_user` above.
        let is_group = account.kind == SID_TYPE_GROUP
            || account.kind == SID_TYPE_ALIAS
            || account.kind == SID_TYPE_WELL_KNOWN_GROUP;
        if !is_group {
            return Ok(None);
        }
        Ok(Some(OsGroup {
            name: account.name,
            gid: None,
            sid: Some(account.sid),
            domain: account.domain,
        }))
    }

    pub(super) fn groups(username: Option<&str>) -> Result<Vec<OsGroup>, UserError> {
        let cur = current()?;
        if let Some(name) = username {
            if name.contains('\0') {
                return Err(UserError::InvalidInput("name must not contain NUL bytes"));
            }
            let cur_qualified = cur
                .domain
                .as_deref()
                .map(|d| format!("{d}\\{}", cur.username));
            let matches_current = name.eq_ignore_ascii_case(&cur.username)
                || cur_qualified
                    .as_deref()
                    .is_some_and(|q| name.eq_ignore_ascii_case(q))
                || cur
                    .sid
                    .as_deref()
                    .is_some_and(|s| name.eq_ignore_ascii_case(s));
            if !matches_current {
                return Ok(Vec::new());
            }
        }

        let token = open_current_token()?;
        let mut seen = HashSet::new();
        let mut out = Vec::new();

        if let Some(pg) = cur.primary_group {
            if let Some(ref sid) = pg.sid {
                seen.insert(sid.clone());
            }
            out.push(pg);
        }

        let (groups_buf, returned) = get_token_info_aligned(token.0, TokenGroups)?;
        if returned < size_of::<u32>() {
            return Err(UserError::InvalidInput("truncated TOKEN_GROUPS buffer"));
        }
        // SAFETY: `groups_buf` is 8-byte aligned and `returned >= size_of::<u32>()`.
        // `GroupCount` is the leading `u32` of `TOKEN_GROUPS`.
        let count = unsafe { groups_buf.as_ptr().cast::<u32>().read() } as usize;
        if count > MAX_GROUP_COUNT {
            return Err(UserError::LimitExceeded);
        }
        let groups_offset = offset_of!(TOKEN_GROUPS, Groups);
        let entries_bytes = count
            .checked_mul(size_of::<SID_AND_ATTRIBUTES>())
            .ok_or(UserError::LimitExceeded)?;
        let needed_bytes = groups_offset
            .checked_add(entries_bytes)
            .ok_or(UserError::LimitExceeded)?;
        if needed_bytes > returned {
            return Err(UserError::InvalidInput("truncated TOKEN_GROUPS entries"));
        }
        if count > 0 {
            // SAFETY: `groups_offset + count * size_of::<SID_AND_ATTRIBUTES>() <= returned`
            // and `groups_buf` is 8-byte aligned, satisfying `SID_AND_ATTRIBUTES` alignment.
            // Deriving the pointer directly from `groups_buf.as_ptr()` avoids creating `&TOKEN_GROUPS`
            // whose 1-element `Groups` field would narrow provenance.
            let entries_ptr = unsafe {
                groups_buf
                    .as_ptr()
                    .cast::<u8>()
                    .add(groups_offset)
                    .cast::<SID_AND_ATTRIBUTES>()
            };
            let entries = unsafe { std::slice::from_raw_parts(entries_ptr, count) };
            for entry in entries {
                if let Ok(grp) = unsafe { group_from_sid(entry.Sid) } {
                    let key = grp.sid.clone().unwrap_or_else(|| grp.name.clone());
                    if seen.insert(key) {
                        out.push(grp);
                    }
                }
            }
        }

        Ok(out)
    }

    pub(super) fn is_elevated() -> Result<bool, UserError> {
        let token = open_current_token()?;
        let (buf, len) = get_token_info_aligned(token.0, TokenElevation)?;
        if len < size_of::<TOKEN_ELEVATION>() {
            return Err(UserError::InvalidInput("truncated TOKEN_ELEVATION buffer"));
        }
        // SAFETY: `buf` is 8-byte aligned and `len >= size_of::<TOKEN_ELEVATION>()`.
        let elevation = unsafe { &*buf.as_ptr().cast::<TOKEN_ELEVATION>() };
        Ok(elevation.TokenIsElevated != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::is_sid_string;

    #[test]
    fn is_sid_string_handles_multibyte_utf8_without_panic() {
        assert!(is_sid_string("S-1-5-18"));
        assert!(is_sid_string("s-1-5-32-544"));
        assert!(is_sid_string("S-1-"));
        assert!(!is_sid_string(""));
        assert!(!is_sid_string("S-1"));
        assert!(!is_sid_string("S-2-0-0"));
        assert!(!is_sid_string("alice"));
        // Byte index 4 falls inside multi-byte UTF-8 sequences: must never panic.
        assert!(!is_sid_string("abcü"));
        assert!(!is_sid_string("a🦀"));
        assert!(!is_sid_string("ü"));
        assert!(!is_sid_string("🦀"));
        assert!(!is_sid_string("ab🦀cd"));
        assert!(!is_sid_string("S-1🦀"));
        assert!(!is_sid_string("s-1🦀"));
    }
}
