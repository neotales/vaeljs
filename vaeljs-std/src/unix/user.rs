//! POSIX user, group, and file mode creation mask (`umask`) inspection and
//! configuration (`vael:unix/user`).

use super::UnixError;

/// Key accepted by [`get_passwd`] and [`get_group`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookupKey<'a> {
    /// Numeric UID or GID.
    Id(u32),
    /// Account or group name.
    Name(&'a str),
}

/// Decoded POSIX `passwd` database record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswdEntry {
    /// Account login name.
    pub name: String,
    /// Numeric user ID.
    pub uid: u32,
    /// Numeric primary group ID.
    pub gid: u32,
    /// GECOS / display info when present.
    pub gecos: Option<String>,
    /// Home directory path.
    pub dir: String,
    /// Login shell path.
    pub shell: String,
}

/// Decoded POSIX `group` database record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupEntry {
    /// Group name.
    pub name: String,
    /// Numeric group ID.
    pub gid: u32,
    /// Supplementary member usernames listed in `gr_mem`.
    pub members: Vec<String>,
}

/// Returns `true` when POSIX user/group primitives are available on this host.
#[must_use]
pub const fn is_available() -> bool {
    cfg!(unix)
}

/// Returns the real user ID (`getuid`) of the calling process.
///
/// # Errors
///
/// Returns [`UnixError::UnsupportedPlatform`] on non-Unix targets.
pub fn uid() -> Result<u32, UnixError> {
    #[cfg(unix)]
    {
        Ok(unix_impl::uid())
    }
    #[cfg(not(unix))]
    {
        Err(UnixError::UnsupportedPlatform)
    }
}

/// Returns the effective user ID (`geteuid`) of the calling process.
///
/// # Errors
///
/// Returns [`UnixError::UnsupportedPlatform`] on non-Unix targets.
pub fn euid() -> Result<u32, UnixError> {
    #[cfg(unix)]
    {
        Ok(unix_impl::euid())
    }
    #[cfg(not(unix))]
    {
        Err(UnixError::UnsupportedPlatform)
    }
}

/// Returns the real group ID (`getgid`) of the calling process.
///
/// # Errors
///
/// Returns [`UnixError::UnsupportedPlatform`] on non-Unix targets.
pub fn gid() -> Result<u32, UnixError> {
    #[cfg(unix)]
    {
        Ok(unix_impl::gid())
    }
    #[cfg(not(unix))]
    {
        Err(UnixError::UnsupportedPlatform)
    }
}

/// Returns the effective group ID (`getegid`) of the calling process.
///
/// # Errors
///
/// Returns [`UnixError::UnsupportedPlatform`] on non-Unix targets.
pub fn egid() -> Result<u32, UnixError> {
    #[cfg(unix)]
    {
        Ok(unix_impl::egid())
    }
    #[cfg(not(unix))]
    {
        Err(UnixError::UnsupportedPlatform)
    }
}

/// Returns the supplementary group IDs (`getgroups`) of the calling process.
///
/// # Errors
///
/// Returns [`UnixError::UnsupportedPlatform`] on non-Unix targets or
/// [`UnixError::System`] / [`UnixError::LimitExceeded`] on OS failure.
pub fn groups() -> Result<Vec<u32>, UnixError> {
    #[cfg(unix)]
    {
        unix_impl::groups()
    }
    #[cfg(not(unix))]
    {
        Err(UnixError::UnsupportedPlatform)
    }
}

/// Looks up a POSIX `passwd` record via reentrant `getpwuid_r` / `getpwnam_r`.
///
/// Returns `Ok(None)` when no matching user exists.
///
/// # Errors
///
/// Returns [`UnixError::InvalidInput`] if a name is empty or contains NUL bytes,
/// [`UnixError::LimitExceeded`] if the libc buffer exceeds safety bounds,
/// [`UnixError::UnsupportedPlatform`] on non-Unix targets, or [`UnixError`] on
/// OS failure.
pub fn get_passwd(uid_or_name: LookupKey<'_>) -> Result<Option<PasswdEntry>, UnixError> {
    #[cfg(unix)]
    {
        unix_impl::get_passwd(uid_or_name)
    }
    #[cfg(not(unix))]
    {
        let _ = uid_or_name;
        Err(UnixError::UnsupportedPlatform)
    }
}

/// Looks up a POSIX `group` record via reentrant `getgrgid_r` / `getgrnam_r`.
///
/// Returns `Ok(None)` when no matching group exists.
///
/// # Errors
///
/// Returns [`UnixError::InvalidInput`] if a name is empty or contains NUL bytes,
/// [`UnixError::LimitExceeded`] if the buffer or group member list exceeds
/// safety bounds, [`UnixError::UnsupportedPlatform`] on non-Unix targets, or
/// [`UnixError`] on OS failure.
pub fn get_group(gid_or_name: LookupKey<'_>) -> Result<Option<GroupEntry>, UnixError> {
    #[cfg(unix)]
    {
        unix_impl::get_group(gid_or_name)
    }
    #[cfg(not(unix))]
    {
        let _ = gid_or_name;
        Err(UnixError::UnsupportedPlatform)
    }
}

/// Reads or updates the process file mode creation mask (`umask`).
///
/// When `mask` is `None`, reads and immediately restores the current mask under
/// an internal mutex without widening permissions during the probe. When `mask`
/// is `Some(m)`, validates `m <= 0o777` and returns the previous mask.
///
/// # Errors
///
/// Returns [`UnixError::InvalidInput`] if `mask` sets bits outside `0o777`, or
/// [`UnixError::UnsupportedPlatform`] on non-Unix targets.
pub fn umask(mask: Option<u32>) -> Result<u32, UnixError> {
    umask_for_role(false, mask)
}

/// Reads or updates the process file mode creation mask for a trusted host role.
/// This entry point is also available without the optional filesystem feature.
///
/// # Errors
///
/// Returns [`UnixError::PermissionDenied`] for a worker requesting a mutation.
/// For other errors, see [`umask`].
pub fn umask_for_role(is_worker: bool, mask: Option<u32>) -> Result<u32, UnixError> {
    if is_worker && mask.is_some() {
        return Err(UnixError::PermissionDenied(
            std::io::ErrorKind::PermissionDenied.into(),
        ));
    }
    if let Some(m) = mask
        && (m & !0o777) != 0
    {
        return Err(UnixError::InvalidInput(
            "umask must only contain permission bits (0o000..=0o777)",
        ));
    }

    #[cfg(unix)]
    {
        unix_impl::umask(is_worker, mask)
    }
    #[cfg(not(unix))]
    {
        Err(UnixError::UnsupportedPlatform)
    }
}

#[cfg(unix)]
#[allow(unsafe_code)]
mod unix_impl {
    use std::ffi::{CStr, CString, c_char};
    use std::io;
    use std::mem::MaybeUninit;
    use std::ptr;
    #[cfg(not(feature = "fs"))]
    use std::sync::Mutex;
    use std::sync::{Condvar, Mutex as NssMutex, OnceLock};

    use super::{GroupEntry, LookupKey, PasswdEntry, UnixError};

    const MAX_BUFFER_BYTES: usize = 1024 * 1024;
    const MAX_GROUP_COUNT: usize = 65_536;
    const MAX_GROUP_MEMBERS: usize = 65_536;
    const NSS_PERMITS: usize = 16;

    struct NssPermit;

    impl Drop for NssPermit {
        fn drop(&mut self) {
            let (lock, cv) = nss_gate();
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            *guard += 1;
            cv.notify_one();
        }
    }

    fn nss_gate() -> &'static (NssMutex<usize>, Condvar) {
        static GATE: OnceLock<(NssMutex<usize>, Condvar)> = OnceLock::new();
        GATE.get_or_init(|| (NssMutex::new(NSS_PERMITS), Condvar::new()))
    }

    fn nss_permit() -> NssPermit {
        let (lock, cv) = nss_gate();
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        while *guard == 0 {
            guard = cv.wait(guard).unwrap_or_else(|e| e.into_inner());
        }
        *guard -= 1;
        NssPermit
    }

    #[cfg(not(feature = "fs"))]
    static UMASK_LOCK: Mutex<()> = Mutex::new(());

    pub(super) fn uid() -> u32 {
        // SAFETY: `getuid` has no preconditions and cannot fail.
        unsafe { libc::getuid() }
    }

    pub(super) fn euid() -> u32 {
        // SAFETY: `geteuid` has no preconditions and cannot fail.
        unsafe { libc::geteuid() }
    }

    pub(super) fn gid() -> u32 {
        // SAFETY: `getgid` has no preconditions and cannot fail.
        unsafe { libc::getgid() }
    }

    pub(super) fn egid() -> u32 {
        // SAFETY: `getegid` has no preconditions and cannot fail.
        unsafe { libc::getegid() }
    }

    pub(super) fn groups() -> Result<Vec<u32>, UnixError> {
        let _permit = nss_permit();
        for _attempt in 0..4 {
            // SAFETY: Querying group count with `size = 0` and NULL pointer is POSIX-defined.
            let count = unsafe { libc::getgroups(0, ptr::null_mut()) };
            if count < 0 {
                return Err(UnixError::System(io::Error::last_os_error()));
            }
            let count_usize = count as usize;
            if count_usize == 0 {
                return Ok(Vec::new());
            }
            if count_usize > MAX_GROUP_COUNT {
                return Err(UnixError::LimitExceeded);
            }
            let mut buf = vec![0 as libc::gid_t; count_usize];
            // SAFETY: `buf` has length `count_usize` matching `count`.
            let actual = unsafe { libc::getgroups(count, buf.as_mut_ptr()) };
            if actual >= 0 {
                let actual_usize = (actual as usize).min(buf.len());
                buf.truncate(actual_usize);
                return Ok(buf);
            }
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINVAL) {
                continue;
            }
            return Err(UnixError::System(err));
        }
        Err(UnixError::System(io::Error::from_raw_os_error(
            libc::EINVAL,
        )))
    }

    fn initial_buf_len(sysconf_name: libc::c_int) -> usize {
        // SAFETY: `sysconf` is safe with standard `_SC_*` constants.
        let val = unsafe { libc::sysconf(sysconf_name) };
        if val > 0 {
            (val as usize).clamp(1024, 16 * 1024)
        } else {
            4096
        }
    }

    unsafe fn cstr_to_string(ptr: *const c_char) -> String {
        if ptr.is_null() {
            return String::new();
        }
        // SAFETY: Caller guarantees `ptr` points to a valid NUL-terminated string.
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }

    unsafe fn cstr_opt(ptr: *const c_char) -> Option<String> {
        if ptr.is_null() {
            return None;
        }
        let s = unsafe { cstr_to_string(ptr) };
        if s.is_empty() { None } else { Some(s) }
    }

    fn to_cstring(name: &str) -> Result<CString, UnixError> {
        if name.is_empty() {
            return Err(UnixError::InvalidInput("lookup name must not be empty"));
        }
        CString::new(name)
            .map_err(|_| UnixError::InvalidInput("lookup name must not contain NUL bytes"))
    }

    unsafe fn decode_passwd(pwd: &libc::passwd) -> PasswdEntry {
        PasswdEntry {
            name: unsafe { cstr_to_string(pwd.pw_name) },
            uid: pwd.pw_uid,
            gid: pwd.pw_gid,
            gecos: unsafe { cstr_opt(pwd.pw_gecos) },
            dir: unsafe { cstr_to_string(pwd.pw_dir) },
            shell: unsafe { cstr_to_string(pwd.pw_shell) },
        }
    }

    unsafe fn decode_group(grp: &libc::group) -> Result<GroupEntry, UnixError> {
        let mut members = Vec::new();
        if !grp.gr_mem.is_null() {
            for idx in 0..=MAX_GROUP_MEMBERS {
                // SAFETY: `gr_mem` is a NULL-terminated array of `c_char` pointers.
                let member_ptr = unsafe { *grp.gr_mem.add(idx) };
                if member_ptr.is_null() {
                    break;
                }
                if idx == MAX_GROUP_MEMBERS {
                    return Err(UnixError::LimitExceeded);
                }
                members.push(unsafe { cstr_to_string(member_ptr) });
            }
        }
        Ok(GroupEntry {
            name: unsafe { cstr_to_string(grp.gr_name) },
            gid: grp.gr_gid,
            members,
        })
    }

    pub(super) fn get_passwd(key: LookupKey<'_>) -> Result<Option<PasswdEntry>, UnixError> {
        let _permit = nss_permit();
        let c_name = match key {
            LookupKey::Name(name) => Some(to_cstring(name)?),
            LookupKey::Id(_) => None,
        };
        let mut buf_len = initial_buf_len(libc::_SC_GETPW_R_SIZE_MAX);
        loop {
            let mut buf = vec![0u8; buf_len];
            let mut pwd = MaybeUninit::<libc::passwd>::uninit();
            let mut result: *mut libc::passwd = ptr::null_mut();
            // SAFETY: `pwd`, `buf`, and `result` are valid writable buffers of `buf_len` bytes.
            let rc = unsafe {
                match (&c_name, key) {
                    (Some(name), _) => libc::getpwnam_r(
                        name.as_ptr(),
                        pwd.as_mut_ptr(),
                        buf.as_mut_ptr().cast::<c_char>(),
                        buf.len(),
                        &raw mut result,
                    ),
                    (None, LookupKey::Id(uid)) => libc::getpwuid_r(
                        uid as libc::uid_t,
                        pwd.as_mut_ptr(),
                        buf.as_mut_ptr().cast::<c_char>(),
                        buf.len(),
                        &raw mut result,
                    ),
                    (None, LookupKey::Name(_)) => unreachable!(),
                }
            };
            if rc == 0 {
                if result.is_null() {
                    return Ok(None);
                }
                // SAFETY: `getpw*_r` initialized `pwd` with string pointers into `buf`.
                let pwd_ref = unsafe { pwd.assume_init_ref() };
                return Ok(Some(unsafe { decode_passwd(pwd_ref) }));
            }
            if rc == libc::ERANGE {
                buf_len = buf_len.saturating_mul(2);
                if buf_len > MAX_BUFFER_BYTES {
                    return Err(UnixError::LimitExceeded);
                }
                continue;
            }
            if rc == libc::ENOENT {
                return Ok(None);
            }
            return Err(UnixError::System(io::Error::from_raw_os_error(rc)));
        }
    }

    pub(super) fn get_group(key: LookupKey<'_>) -> Result<Option<GroupEntry>, UnixError> {
        let _permit = nss_permit();
        let c_name = match key {
            LookupKey::Name(name) => Some(to_cstring(name)?),
            LookupKey::Id(_) => None,
        };
        let mut buf_len = initial_buf_len(libc::_SC_GETGR_R_SIZE_MAX);
        loop {
            let mut buf = vec![0u8; buf_len];
            let mut grp = MaybeUninit::<libc::group>::uninit();
            let mut result: *mut libc::group = ptr::null_mut();
            // SAFETY: `grp`, `buf`, and `result` are valid writable buffers of `buf_len` bytes.
            let rc = unsafe {
                match (&c_name, key) {
                    (Some(name), _) => libc::getgrnam_r(
                        name.as_ptr(),
                        grp.as_mut_ptr(),
                        buf.as_mut_ptr().cast::<c_char>(),
                        buf.len(),
                        &raw mut result,
                    ),
                    (None, LookupKey::Id(gid)) => libc::getgrgid_r(
                        gid as libc::gid_t,
                        grp.as_mut_ptr(),
                        buf.as_mut_ptr().cast::<c_char>(),
                        buf.len(),
                        &raw mut result,
                    ),
                    (None, LookupKey::Name(_)) => unreachable!(),
                }
            };
            if rc == 0 {
                if result.is_null() {
                    return Ok(None);
                }
                // SAFETY: `getgr*_r` initialized `grp` with string pointers into `buf`.
                let grp_ref = unsafe { grp.assume_init_ref() };
                return Ok(Some(unsafe { decode_group(grp_ref) }?));
            }
            if rc == libc::ERANGE {
                buf_len = buf_len.saturating_mul(2);
                if buf_len > MAX_BUFFER_BYTES {
                    return Err(UnixError::LimitExceeded);
                }
                continue;
            }
            if rc == libc::ENOENT {
                return Ok(None);
            }
            return Err(UnixError::System(io::Error::from_raw_os_error(rc)));
        }
    }

    #[allow(clippy::useless_conversion)]
    pub(super) fn umask(is_worker: bool, mask: Option<u32>) -> Result<u32, UnixError> {
        #[cfg(feature = "fs")]
        let _guard = crate::fs::creation_gate();
        #[cfg(not(feature = "fs"))]
        let _guard = UMASK_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match mask {
            Some(m) => {
                let raw = libc::mode_t::try_from(m)
                    .map_err(|_| UnixError::InvalidInput("umask out of range"))?;
                // SAFETY: `umask` is always safe and serialized by the mask gate.
                let prev = unsafe { libc::umask(raw) };
                Ok(u32::from(prev))
            }
            None => {
                if let Some(mask) = read_proc_umask() {
                    return Ok(mask);
                }
                #[cfg(target_os = "freebsd")]
                if let Some(mask) = read_sysctl_umask() {
                    return Ok(mask);
                }
                // Workers must not mutate the host umask. Without a read-only
                // probe, refuse rather than calling `umask(0777)`.
                if is_worker {
                    return Err(UnixError::PermissionDenied(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "workers cannot probe umask by mutating it",
                    )));
                }
                // SAFETY: `umask` is always safe and serialized by the mask gate.
                let prev = unsafe {
                    let cur = libc::umask(0o777);
                    libc::umask(cur);
                    cur
                };
                Ok(u32::from(prev))
            }
        }
    }

    #[cfg(target_os = "freebsd")]
    fn read_sysctl_umask() -> Option<u32> {
        // SAFETY: `getpid` is always safe. FreeBSD `sysctl_kern_proc_umask`
        // (`kern.proc.umask`) expects the target pid in `mib[3]` (`pget(pid, ...)`);
        // `0` denotes the current process, `-1` is rejected.
        let mut mib = [
            libc::CTL_KERN,
            libc::KERN_PROC,
            libc::KERN_PROC_UMASK,
            unsafe { libc::getpid() },
        ];
        let mut mask: u16 = 0;
        let mut len = std::mem::size_of::<u16>();
        let rc = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as u32,
                (&mut mask as *mut u16).cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc == 0 && len == std::mem::size_of::<u16>() {
            Some(u32::from(mask) & 0o777)
        } else {
            None
        }
    }

    fn read_proc_umask() -> Option<u32> {
        #[cfg(target_os = "linux")]
        {
            let text = std::fs::read_to_string("/proc/self/status").ok()?;
            for line in text.lines() {
                if let Some(rest) = line.strip_prefix("Umask:") {
                    return u32::from_str_radix(rest.trim(), 8).ok();
                }
            }
            None
        }
        #[cfg(not(target_os = "linux"))]
        {
            None
        }
    }
}
