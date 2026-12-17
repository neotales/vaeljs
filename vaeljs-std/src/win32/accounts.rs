//! Windows local user & group management core (`vael:win32/accounts`).
//!
//! Wraps `NetAPI32.dll` (`NetUserEnum`, `NetUserGetInfo`, `NetUserAdd`,
//! `NetUserDel`, `NetUserSetInfo`, `NetLocalGroupEnum`, `NetLocalGroupGetInfo`,
//! `NetLocalGroupAdd`, `NetLocalGroupDel`, `NetLocalGroupGetMembers`,
//! `NetLocalGroupAddMembers`, `NetLocalGroupDelMembers`, `NetApiBufferFree`)
//! with strict account/group name validation, [`Zeroizing`] password handling,
//! and RAII `NetApiBufferFree` buffer guards.

use zeroize::Zeroizing;

use super::Win32Error;

/// Maximum local users, groups, or members collected in a single enumeration.
pub const MAX_ENUMERATED_ACCOUNTS: usize = 65_536;
/// Maximum account/group name length in characters.
pub const MAX_ACCOUNT_NAME_LEN: usize = 256;

/// Characters disallowed by Windows SAM account & local group names.
const SAM_DISALLOWED_CHARS: &[char] = &[
    '"', '/', '\\', '[', ']', ':', ';', '|', '=', ',', '+', '*', '?', '<', '>',
];

/// Local Windows user account record returned by [`list_users`] / [`get_user`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalUserInfo {
    /// SAM account username.
    pub name: String,
    /// User's full display name, if set.
    pub full_name: Option<String>,
    /// Account description/comment, if set.
    pub comment: Option<String>,
    /// Home directory path, if set.
    pub home_dir: Option<String>,
    /// Whether the account is disabled (`UF_ACCOUNTDISABLE`).
    pub disabled: bool,
    /// Whether the user cannot change their password (`UF_PASSWD_CANT_CHANGE`).
    pub password_cant_change: bool,
    /// Whether the password never expires (`UF_DONT_EXPIRE_PASSWD`).
    pub dont_expire_password: bool,
    /// Whether the account is currently locked out (`UF_LOCKOUT`).
    pub lockout: bool,
    /// Password age in seconds.
    pub password_age_secs: u32,
    /// Privilege level (`0` = Guest, `1` = User, `2` = Administrator).
    pub privilege: u32,
}

/// Options for creating a local Windows user via [`create_user`].
#[derive(Clone)]
pub struct CreateUserOptions {
    /// SAM username (1..=256 characters, no SAM-disallowed characters).
    pub name: String,
    /// Initial password wrapped in [`Zeroizing`].
    pub password: Zeroizing<String>,
    /// Optional full display name.
    pub full_name: Option<String>,
    /// Optional comment/description.
    pub comment: Option<String>,
    /// Optional home directory path.
    pub home_dir: Option<String>,
    /// Create account in disabled state.
    pub disabled: bool,
    /// Set `UF_DONT_EXPIRE_PASSWD`.
    pub dont_expire_password: bool,
}

impl std::fmt::Debug for CreateUserOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreateUserOptions")
            .field("name", &self.name)
            .field("password", &"<redacted>")
            .field("full_name", &self.full_name)
            .field("comment", &self.comment)
            .field("home_dir", &self.home_dir)
            .field("disabled", &self.disabled)
            .field("dont_expire_password", &self.dont_expire_password)
            .finish()
    }
}

/// Options for updating an existing local Windows user via [`update_user`].
#[derive(Clone, Default)]
pub struct UpdateUserOptions {
    /// New password wrapped in [`Zeroizing`], if changing password.
    pub password: Option<Zeroizing<String>>,
    /// New account comment, if updating.
    pub comment: Option<String>,
    /// New home directory, if updating.
    pub home_dir: Option<String>,
    /// Enable (`Some(false)`) or disable (`Some(true)`) the account.
    pub disabled: Option<bool>,
}

impl std::fmt::Debug for UpdateUserOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpdateUserOptions")
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("comment", &self.comment)
            .field("home_dir", &self.home_dir)
            .field("disabled", &self.disabled)
            .finish()
    }
}

/// Local Windows group record returned by [`list_groups`] / [`get_group`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalGroupInfo {
    /// Local group name.
    pub name: String,
    /// Optional group comment/description.
    pub comment: Option<String>,
}

/// Local group member descriptor (`DOMAIN\Name`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalGroupMember {
    /// Qualified account name (`"MACHINE\\Alice"` or `"DOMAIN\\User"`).
    pub domain_and_name: String,
}

/// Returns `true` when running on Windows where `NetAPI32` local account APIs
/// are available.
#[must_use]
pub const fn is_available() -> bool {
    cfg!(target_os = "windows")
}

/// Validates a Windows SAM username or local group name.
///
/// Rejects empty strings, names longer than [`MAX_ACCOUNT_NAME_LEN`], leading/trailing
/// whitespace, NUL/control characters, and Windows SAM-disallowed characters
/// (`" / \ [ ] : ; | = , + * ? < >`).
///
/// # Errors
///
/// Returns [`Win32Error::InvalidArgument`] if invalid.
pub fn validate_account_name(name: &str) -> Result<(), Win32Error> {
    if name.is_empty() || name.chars().count() > MAX_ACCOUNT_NAME_LEN {
        return Err(Win32Error::InvalidArgument(format!(
            "account name must be 1..={MAX_ACCOUNT_NAME_LEN} characters"
        )));
    }
    if name.trim() != name || name == "." || name == ".." {
        return Err(Win32Error::InvalidArgument(
            "account name has invalid whitespace or dot syntax".to_owned(),
        ));
    }
    if name
        .chars()
        .any(|c| c == '\0' || c.is_control() || SAM_DISALLOWED_CHARS.contains(&c))
    {
        return Err(Win32Error::InvalidArgument(
            "account name contains disallowed characters".to_owned(),
        ));
    }
    Ok(())
}

/// Validates a qualified member specifier (`"Alice"` or `"DOMAIN\\Alice"`).
///
/// # Errors
///
/// Returns [`Win32Error::InvalidArgument`] if empty, contains NUL/control
/// characters, or has invalid `DOMAIN\name` structure.
pub fn validate_member_name(member: &str) -> Result<(), Win32Error> {
    if member.is_empty() || member.chars().count() > MAX_ACCOUNT_NAME_LEN {
        return Err(Win32Error::InvalidArgument(
            "member name length out of range".to_owned(),
        ));
    }
    if member.chars().any(|c| c == '\0' || c.is_control()) {
        return Err(Win32Error::InvalidArgument(
            "member name must not contain NUL or control characters".to_owned(),
        ));
    }
    if let Some((domain, account)) = member.split_once('\\') {
        if domain.is_empty() || account.is_empty() || account.contains('\\') {
            return Err(Win32Error::InvalidArgument(
                "qualified member name must have non-empty DOMAIN\\account".to_owned(),
            ));
        }
        validate_account_name(account)?;
    } else {
        validate_account_name(member)?;
    }
    Ok(())
}

/// Enumerates local Windows user accounts via `NetUserEnum`.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows or [`Win32Error`]
/// on Win32 failure.
pub fn list_users() -> Result<Vec<LocalUserInfo>, Win32Error> {
    #[cfg(target_os = "windows")]
    {
        win_impl::list_users()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Fetches a single local Windows user via `NetUserGetInfo`, returning
/// `Ok(None)` if not found.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows or [`Win32Error`]
/// on validation/API error.
pub fn get_user(name: &str) -> Result<Option<LocalUserInfo>, Win32Error> {
    validate_account_name(name)?;
    #[cfg(target_os = "windows")]
    {
        win_impl::get_user(name)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = name;
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Creates a local Windows user via `NetUserAdd`.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows or [`Win32Error`]
/// on validation/API error.
pub fn create_user(opts: &CreateUserOptions) -> Result<(), Win32Error> {
    validate_account_name(&opts.name)?;
    if opts.password.contains('\0') {
        return Err(Win32Error::InvalidArgument(
            "password must not contain NUL bytes".to_owned(),
        ));
    }
    #[cfg(target_os = "windows")]
    {
        win_impl::create_user(opts)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = opts;
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Updates an existing local Windows user via `NetUserSetInfo`.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows or [`Win32Error`]
/// on validation/API error.
pub fn update_user(name: &str, opts: &UpdateUserOptions) -> Result<(), Win32Error> {
    validate_account_name(name)?;
    if let Some(ref pw) = opts.password
        && pw.contains('\0')
    {
        return Err(Win32Error::InvalidArgument(
            "password must not contain NUL bytes".to_owned(),
        ));
    }
    #[cfg(target_os = "windows")]
    {
        win_impl::update_user(name, opts)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (name, opts);
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Deletes a local Windows user via `NetUserDel`. Returns `Ok(false)` if not found.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows or [`Win32Error`]
/// on validation/API error.
pub fn delete_user(name: &str) -> Result<bool, Win32Error> {
    validate_account_name(name)?;
    #[cfg(target_os = "windows")]
    {
        win_impl::delete_user(name)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = name;
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Enumerates local Windows groups via `NetLocalGroupEnum`.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows or [`Win32Error`]
/// on API error.
pub fn list_groups() -> Result<Vec<LocalGroupInfo>, Win32Error> {
    #[cfg(target_os = "windows")]
    {
        win_impl::list_groups()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Fetches a single local Windows group via `NetLocalGroupGetInfo`, returning
/// `Ok(None)` if not found.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows or [`Win32Error`]
/// on validation/API error.
pub fn get_group(name: &str) -> Result<Option<LocalGroupInfo>, Win32Error> {
    validate_account_name(name)?;
    #[cfg(target_os = "windows")]
    {
        win_impl::get_group(name)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = name;
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Creates a local Windows group via `NetLocalGroupAdd`.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows or [`Win32Error`]
/// on validation/API error.
pub fn create_group(name: &str, comment: Option<&str>) -> Result<(), Win32Error> {
    validate_account_name(name)?;
    if let Some(c) = comment
        && c.contains('\0')
    {
        return Err(Win32Error::InvalidArgument(
            "comment must not contain NUL bytes".to_owned(),
        ));
    }
    #[cfg(target_os = "windows")]
    {
        win_impl::create_group(name, comment)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (name, comment);
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Deletes a local Windows group via `NetLocalGroupDel`. Returns `Ok(false)` if
/// not found.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows or [`Win32Error`]
/// on validation/API error.
pub fn delete_group(name: &str) -> Result<bool, Win32Error> {
    validate_account_name(name)?;
    #[cfg(target_os = "windows")]
    {
        win_impl::delete_group(name)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = name;
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Lists members of a local Windows group via `NetLocalGroupGetMembers`.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows or [`Win32Error`]
/// on validation/API error.
pub fn list_group_members(group: &str) -> Result<Vec<LocalGroupMember>, Win32Error> {
    validate_account_name(group)?;
    #[cfg(target_os = "windows")]
    {
        win_impl::list_group_members(group)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = group;
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Adds a user/account to a local Windows group via `NetLocalGroupAddMembers`.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows or [`Win32Error`]
/// on validation/API error.
pub fn add_group_member(group: &str, member: &str) -> Result<(), Win32Error> {
    validate_account_name(group)?;
    validate_member_name(member)?;
    #[cfg(target_os = "windows")]
    {
        win_impl::add_group_member(group, member)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (group, member);
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Removes a user/account from a local Windows group via
/// `NetLocalGroupDelMembers`.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows or [`Win32Error`]
/// on validation/API error.
pub fn remove_group_member(group: &str, member: &str) -> Result<(), Win32Error> {
    validate_account_name(group)?;
    validate_member_name(member)?;
    #[cfg(target_os = "windows")]
    {
        win_impl::remove_group_member(group, member)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (group, member);
        Err(Win32Error::UnsupportedPlatform)
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod win_impl {
    use std::ptr;

    use windows_sys::Win32::Foundation::ERROR_MORE_DATA;
    use windows_sys::Win32::NetworkManagement::NetManagement::{
        FILTER_NORMAL_ACCOUNT, LOCALGROUP_INFO_1, LOCALGROUP_MEMBERS_INFO_3, MAX_PREFERRED_LENGTH,
        NERR_GroupNotFound, NERR_Success, NERR_UserNotFound, NetApiBufferFree, NetLocalGroupAdd,
        NetLocalGroupAddMembers, NetLocalGroupDel, NetLocalGroupDelMembers, NetLocalGroupEnum,
        NetLocalGroupGetInfo, NetLocalGroupGetMembers, NetUserAdd, NetUserDel, NetUserEnum,
        NetUserGetInfo, NetUserSetInfo, UF_ACCOUNTDISABLE, UF_DONT_EXPIRE_PASSWD, UF_LOCKOUT,
        UF_NORMAL_ACCOUNT, UF_PASSWD_CANT_CHANGE, UF_SCRIPT, USER_INFO_1, USER_INFO_2,
        USER_INFO_1003, USER_INFO_1006, USER_INFO_1007, USER_INFO_1008, USER_PRIV_USER,
    };

    use super::{
        CreateUserOptions, LocalGroupInfo, LocalGroupMember, LocalUserInfo,
        MAX_ENUMERATED_ACCOUNTS, UpdateUserOptions,
    };
    use crate::win32::{
        Win32Error, from_wide_ptr, opt_from_wide_ptr, to_wide_nul, to_wide_nul_zeroizing,
    };

    struct NetBufferGuard(*mut u8);

    impl Drop for NetBufferGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: Buffer allocated by NetAPI32.
                unsafe { NetApiBufferFree(self.0.cast()) };
            }
        }
    }

    fn user_info_2_to_model(info: &USER_INFO_2) -> LocalUserInfo {
        // SAFETY: Strings in `USER_INFO_2` are NUL-terminated UTF-16 allocated by NetAPI32.
        let name = unsafe { from_wide_ptr(info.usri2_name, 512) };
        let full_name = unsafe { opt_from_wide_ptr(info.usri2_full_name, 1024) };
        let comment = unsafe { opt_from_wide_ptr(info.usri2_comment, 2048) };
        let home_dir = unsafe { opt_from_wide_ptr(info.usri2_home_dir, 4096) };
        LocalUserInfo {
            name,
            full_name,
            comment,
            home_dir,
            disabled: (info.usri2_flags & UF_ACCOUNTDISABLE) != 0,
            password_cant_change: (info.usri2_flags & UF_PASSWD_CANT_CHANGE) != 0,
            dont_expire_password: (info.usri2_flags & UF_DONT_EXPIRE_PASSWD) != 0,
            lockout: (info.usri2_flags & UF_LOCKOUT) != 0,
            password_age_secs: info.usri2_password_age,
            privilege: info.usri2_priv,
        }
    }

    pub(super) fn list_users() -> Result<Vec<LocalUserInfo>, Win32Error> {
        let mut out = Vec::new();
        let mut resume_handle: u32 = 0;
        for _ in 0..1024 {
            let mut buf: *mut u8 = ptr::null_mut();
            let mut entries_read: u32 = 0;
            let mut total_entries: u32 = 0;
            // SAFETY: Level 2 returns array of `USER_INFO_2` freed by `NetBufferGuard`.
            let status = unsafe {
                NetUserEnum(
                    ptr::null(),
                    2,
                    FILTER_NORMAL_ACCOUNT,
                    &raw mut buf,
                    MAX_PREFERRED_LENGTH,
                    &raw mut entries_read,
                    &raw mut total_entries,
                    &raw mut resume_handle,
                )
            };
            let _guard = NetBufferGuard(buf);
            if status != NERR_Success && status != ERROR_MORE_DATA {
                return Err(Win32Error::from_win32(status));
            }
            if !buf.is_null() && entries_read > 0 {
                let count = usize::try_from(entries_read).unwrap_or(0);
                let arr = buf.cast::<USER_INFO_2>();
                for i in 0..count {
                    if out.len() >= MAX_ENUMERATED_ACCOUNTS {
                        return Err(Win32Error::LimitExceeded(format!(
                            "account enumeration exceeds {MAX_ENUMERATED_ACCOUNTS} entries"
                        )));
                    }
                    // SAFETY: `i < entries_read` within NetAPI buffer.
                    let item = unsafe { ptr::read_unaligned(arr.add(i)) };
                    out.push(user_info_2_to_model(&item));
                }
            }
            if status == NERR_Success {
                break;
            }
        }
        Ok(out)
    }

    pub(super) fn get_user(name: &str) -> Result<Option<LocalUserInfo>, Win32Error> {
        let wide_name = to_wide_nul(name)?;
        let mut buf: *mut u8 = ptr::null_mut();
        // SAFETY: `wide_name` is NUL-terminated UTF-16; `buf` freed by `NetBufferGuard`.
        let status = unsafe { NetUserGetInfo(ptr::null(), wide_name.as_ptr(), 2, &raw mut buf) };
        let _guard = NetBufferGuard(buf);
        if status == NERR_UserNotFound {
            return Ok(None);
        }
        if status != NERR_Success {
            return Err(Win32Error::from_win32(status));
        }
        if buf.is_null() {
            return Ok(None);
        }
        // SAFETY: `buf` points to valid `USER_INFO_2`.
        let info = unsafe { ptr::read_unaligned(buf.cast::<USER_INFO_2>()) };
        Ok(Some(user_info_2_to_model(&info)))
    }

    pub(super) fn create_user(opts: &CreateUserOptions) -> Result<(), Win32Error> {
        let mut wide_name = to_wide_nul(&opts.name)?;
        let mut wide_pw = to_wide_nul_zeroizing(&opts.password)?;
        let mut wide_home = opts.home_dir.as_deref().map(to_wide_nul).transpose()?;
        let mut wide_comment = opts.comment.as_deref().map(to_wide_nul).transpose()?;
        let mut wide_full = opts.full_name.as_deref().map(to_wide_nul).transpose()?;

        let mut flags = UF_SCRIPT | UF_NORMAL_ACCOUNT;
        if opts.disabled {
            flags |= UF_ACCOUNTDISABLE;
        }
        if opts.dont_expire_password {
            flags |= UF_DONT_EXPIRE_PASSWD;
        }

        let info = USER_INFO_2 {
            usri2_name: wide_name.as_mut_ptr(),
            usri2_password: wide_pw.as_mut_ptr(),
            usri2_priv: USER_PRIV_USER,
            usri2_home_dir: wide_home.as_mut().map_or(ptr::null_mut(), Vec::as_mut_ptr),
            usri2_comment: wide_comment
                .as_mut()
                .map_or(ptr::null_mut(), Vec::as_mut_ptr),
            usri2_flags: flags,
            usri2_full_name: wide_full.as_mut().map_or(ptr::null_mut(), Vec::as_mut_ptr),
            usri2_acct_expires: u32::MAX, // TIMEQ_FOREVER
            usri2_max_storage: u32::MAX,  // USER_MAXSTORAGE_UNLIMITED
            ..Default::default()
        };
        let mut parm_err: u32 = 0;
        // SAFETY: All pointers in `info` remain valid during `NetUserAdd`.
        let status =
            unsafe { NetUserAdd(ptr::null(), 2, (&raw const info).cast(), &raw mut parm_err) };
        if status != NERR_Success {
            return Err(Win32Error::from_win32(status));
        }
        Ok(())
    }

    pub(super) fn update_user(name: &str, opts: &UpdateUserOptions) -> Result<(), Win32Error> {
        let wide_name = to_wide_nul(name)?;
        if let Some(ref pw) = opts.password {
            let mut wide_pw = to_wide_nul_zeroizing(pw)?;
            let info = USER_INFO_1003 {
                usri1003_password: wide_pw.as_mut_ptr(),
            };
            let mut parm_err: u32 = 0;
            // SAFETY: `wide_name` and `wide_pw` are valid NUL-terminated UTF-16.
            let status = unsafe {
                NetUserSetInfo(
                    ptr::null(),
                    wide_name.as_ptr(),
                    1003,
                    (&raw const info).cast(),
                    &raw mut parm_err,
                )
            };
            if status != NERR_Success {
                return Err(Win32Error::from_win32(status));
            }
        }
        if let Some(ref home) = opts.home_dir {
            let mut wide_home = to_wide_nul(home)?;
            let info = USER_INFO_1006 {
                usri1006_home_dir: wide_home.as_mut_ptr(),
            };
            let mut parm_err: u32 = 0;
            // SAFETY: `wide_home` is valid NUL-terminated UTF-16.
            let status = unsafe {
                NetUserSetInfo(
                    ptr::null(),
                    wide_name.as_ptr(),
                    1006,
                    (&raw const info).cast(),
                    &raw mut parm_err,
                )
            };
            if status != NERR_Success {
                return Err(Win32Error::from_win32(status));
            }
        }
        if let Some(ref comment) = opts.comment {
            let mut wide_comment = to_wide_nul(comment)?;
            let info = USER_INFO_1007 {
                usri1007_comment: wide_comment.as_mut_ptr(),
            };
            let mut parm_err: u32 = 0;
            // SAFETY: `wide_comment` is valid NUL-terminated UTF-16.
            let status = unsafe {
                NetUserSetInfo(
                    ptr::null(),
                    wide_name.as_ptr(),
                    1007,
                    (&raw const info).cast(),
                    &raw mut parm_err,
                )
            };
            if status != NERR_Success {
                return Err(Win32Error::from_win32(status));
            }
        }
        if let Some(disabled) = opts.disabled {
            let mut buf: *mut u8 = ptr::null_mut();
            // SAFETY: Level 1 read to preserve existing `usri1_flags`.
            let get_status =
                unsafe { NetUserGetInfo(ptr::null(), wide_name.as_ptr(), 1, &raw mut buf) };
            let _guard = NetBufferGuard(buf);
            if get_status != NERR_Success || buf.is_null() {
                return Err(Win32Error::from_win32(get_status));
            }
            // SAFETY: `buf` holds valid `USER_INFO_1`.
            let current = unsafe { ptr::read_unaligned(buf.cast::<USER_INFO_1>()) };
            let new_flags = if disabled {
                current.usri1_flags | UF_ACCOUNTDISABLE
            } else {
                current.usri1_flags & !UF_ACCOUNTDISABLE
            };
            let info = USER_INFO_1008 {
                usri1008_flags: new_flags,
            };
            let mut parm_err: u32 = 0;
            // SAFETY: `info` is valid `USER_INFO_1008`.
            let set_status = unsafe {
                NetUserSetInfo(
                    ptr::null(),
                    wide_name.as_ptr(),
                    1008,
                    (&raw const info).cast(),
                    &raw mut parm_err,
                )
            };
            if set_status != NERR_Success {
                return Err(Win32Error::from_win32(set_status));
            }
        }
        Ok(())
    }

    pub(super) fn delete_user(name: &str) -> Result<bool, Win32Error> {
        let wide_name = to_wide_nul(name)?;
        // SAFETY: `wide_name` is NUL-terminated UTF-16.
        let status = unsafe { NetUserDel(ptr::null(), wide_name.as_ptr()) };
        if status == NERR_UserNotFound {
            return Ok(false);
        }
        if status != NERR_Success {
            return Err(Win32Error::from_win32(status));
        }
        Ok(true)
    }

    pub(super) fn list_groups() -> Result<Vec<LocalGroupInfo>, Win32Error> {
        let mut out = Vec::new();
        let mut resume_handle: usize = 0;
        for _ in 0..1024 {
            let mut buf: *mut u8 = ptr::null_mut();
            let mut entries_read: u32 = 0;
            let mut total_entries: u32 = 0;
            // SAFETY: Level 1 returns array of `LOCALGROUP_INFO_1` freed by `NetBufferGuard`.
            let status = unsafe {
                NetLocalGroupEnum(
                    ptr::null(),
                    1,
                    &raw mut buf,
                    MAX_PREFERRED_LENGTH,
                    &raw mut entries_read,
                    &raw mut total_entries,
                    &raw mut resume_handle,
                )
            };
            let _guard = NetBufferGuard(buf);
            if status != NERR_Success && status != ERROR_MORE_DATA {
                return Err(Win32Error::from_win32(status));
            }
            if !buf.is_null() && entries_read > 0 {
                let count = usize::try_from(entries_read).unwrap_or(0);
                let arr = buf.cast::<LOCALGROUP_INFO_1>();
                for i in 0..count {
                    if out.len() >= MAX_ENUMERATED_ACCOUNTS {
                        return Err(Win32Error::LimitExceeded(format!(
                            "account enumeration exceeds {MAX_ENUMERATED_ACCOUNTS} entries"
                        )));
                    }
                    // SAFETY: `i < entries_read` within NetAPI buffer.
                    let item = unsafe { ptr::read_unaligned(arr.add(i)) };
                    let name = unsafe { from_wide_ptr(item.lgrpi1_name, 512) };
                    let comment = unsafe { opt_from_wide_ptr(item.lgrpi1_comment, 2048) };
                    out.push(LocalGroupInfo { name, comment });
                }
            }
            if status == NERR_Success {
                break;
            }
        }
        Ok(out)
    }

    pub(super) fn get_group(name: &str) -> Result<Option<LocalGroupInfo>, Win32Error> {
        let wide_name = to_wide_nul(name)?;
        let mut buf: *mut u8 = ptr::null_mut();
        // SAFETY: `wide_name` is NUL-terminated UTF-16.
        let status =
            unsafe { NetLocalGroupGetInfo(ptr::null(), wide_name.as_ptr(), 1, &raw mut buf) };
        let _guard = NetBufferGuard(buf);
        if status == NERR_GroupNotFound {
            return Ok(None);
        }
        if status != NERR_Success {
            return Err(Win32Error::from_win32(status));
        }
        if buf.is_null() {
            return Ok(None);
        }
        // SAFETY: `buf` points to valid `LOCALGROUP_INFO_1`.
        let item = unsafe { ptr::read_unaligned(buf.cast::<LOCALGROUP_INFO_1>()) };
        let gname = unsafe { from_wide_ptr(item.lgrpi1_name, 512) };
        let comment = unsafe { opt_from_wide_ptr(item.lgrpi1_comment, 2048) };
        Ok(Some(LocalGroupInfo {
            name: gname,
            comment,
        }))
    }

    pub(super) fn create_group(name: &str, comment: Option<&str>) -> Result<(), Win32Error> {
        let mut wide_name = to_wide_nul(name)?;
        let mut wide_comment = comment.map(to_wide_nul).transpose()?;
        let info = LOCALGROUP_INFO_1 {
            lgrpi1_name: wide_name.as_mut_ptr(),
            lgrpi1_comment: wide_comment
                .as_mut()
                .map_or(ptr::null_mut(), Vec::as_mut_ptr),
        };
        let mut parm_err: u32 = 0;
        // SAFETY: `info` pointers remain live during `NetLocalGroupAdd`.
        let status = unsafe {
            NetLocalGroupAdd(ptr::null(), 1, (&raw const info).cast(), &raw mut parm_err)
        };
        if status != NERR_Success {
            return Err(Win32Error::from_win32(status));
        }
        Ok(())
    }

    pub(super) fn delete_group(name: &str) -> Result<bool, Win32Error> {
        let wide_name = to_wide_nul(name)?;
        // SAFETY: `wide_name` is NUL-terminated UTF-16.
        let status = unsafe { NetLocalGroupDel(ptr::null(), wide_name.as_ptr()) };
        if status == NERR_GroupNotFound {
            return Ok(false);
        }
        if status != NERR_Success {
            return Err(Win32Error::from_win32(status));
        }
        Ok(true)
    }

    pub(super) fn list_group_members(group: &str) -> Result<Vec<LocalGroupMember>, Win32Error> {
        let wide_group = to_wide_nul(group)?;
        let mut out = Vec::new();
        let mut resume_handle: usize = 0;
        for _ in 0..1024 {
            let mut buf: *mut u8 = ptr::null_mut();
            let mut entries_read: u32 = 0;
            let mut total_entries: u32 = 0;
            // SAFETY: Level 3 returns array of `LOCALGROUP_MEMBERS_INFO_3`.
            let status = unsafe {
                NetLocalGroupGetMembers(
                    ptr::null(),
                    wide_group.as_ptr(),
                    3,
                    &raw mut buf,
                    MAX_PREFERRED_LENGTH,
                    &raw mut entries_read,
                    &raw mut total_entries,
                    &raw mut resume_handle,
                )
            };
            let _guard = NetBufferGuard(buf);
            if status != NERR_Success && status != ERROR_MORE_DATA {
                return Err(Win32Error::from_win32(status));
            }
            if !buf.is_null() && entries_read > 0 {
                let count = usize::try_from(entries_read).unwrap_or(0);
                let arr = buf.cast::<LOCALGROUP_MEMBERS_INFO_3>();
                for i in 0..count {
                    if out.len() >= MAX_ENUMERATED_ACCOUNTS {
                        return Err(Win32Error::LimitExceeded(format!(
                            "account enumeration exceeds {MAX_ENUMERATED_ACCOUNTS} entries"
                        )));
                    }
                    // SAFETY: `i < entries_read`.
                    let item = unsafe { ptr::read_unaligned(arr.add(i)) };
                    let domain_and_name = unsafe { from_wide_ptr(item.lgrmi3_domainandname, 1024) };
                    out.push(LocalGroupMember { domain_and_name });
                }
            }
            if status == NERR_Success {
                break;
            }
        }
        Ok(out)
    }

    pub(super) fn add_group_member(group: &str, member: &str) -> Result<(), Win32Error> {
        let wide_group = to_wide_nul(group)?;
        let mut wide_member = to_wide_nul(member)?;
        let info = LOCALGROUP_MEMBERS_INFO_3 {
            lgrmi3_domainandname: wide_member.as_mut_ptr(),
        };
        // SAFETY: `wide_group` and `info` are valid for 1 entry.
        let status = unsafe {
            NetLocalGroupAddMembers(
                ptr::null(),
                wide_group.as_ptr(),
                3,
                (&raw const info).cast(),
                1,
            )
        };
        if status != NERR_Success {
            return Err(Win32Error::from_win32(status));
        }
        Ok(())
    }

    pub(super) fn remove_group_member(group: &str, member: &str) -> Result<(), Win32Error> {
        let wide_group = to_wide_nul(group)?;
        let mut wide_member = to_wide_nul(member)?;
        let info = LOCALGROUP_MEMBERS_INFO_3 {
            lgrmi3_domainandname: wide_member.as_mut_ptr(),
        };
        // SAFETY: `wide_group` and `info` are valid for 1 entry.
        let status = unsafe {
            NetLocalGroupDelMembers(
                ptr::null(),
                wide_group.as_ptr(),
                3,
                (&raw const info).cast(),
                1,
            )
        };
        if status != NERR_Success {
            return Err(Win32Error::from_win32(status));
        }
        Ok(())
    }
}
