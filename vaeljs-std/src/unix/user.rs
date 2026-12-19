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

/// Per-process resource usage snapshot (`getrusage(RUSAGE_SELF)`).
///
/// `max_rss` is in Node.js units: kilobytes on Linux, bytes on macOS and
/// FreeBSD (matching `ru_maxrss` and Node's `process.resourceUsage()`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResourceUsage {
    /// User CPU time in microseconds.
    pub user_cpu_time_us: u64,
    /// System CPU time in microseconds.
    pub system_cpu_time_us: u64,
    /// Maximum resident set size (Node units, see type docs).
    pub max_rss: u64,
    /// Shared memory size (`ru_ixrss`).
    pub shared_memory_size: u64,
    /// Unshared data size (`ru_idrss`).
    pub unshared_data_size: u64,
    /// Unshared stack size (`ru_isrss`).
    pub unshared_stack_size: u64,
    /// Minor page faults (`ru_minflt`).
    pub minor_page_faults: u64,
    /// Major page faults (`ru_majflt`).
    pub major_page_faults: u64,
    /// Times a process was swapped out (`ru_nswap`).
    pub swapped_out: u64,
    /// Block input operations (`ru_inblock`).
    pub fs_read: u64,
    /// Block output operations (`ru_oublock`).
    pub fs_write: u64,
    /// IPC messages sent (`ru_msgsnd`).
    pub ipc_sent: u64,
    /// IPC messages received (`ru_msgrcv`).
    pub ipc_received: u64,
    /// Signals received (`ru_nsignals`).
    pub signals_count: u64,
    /// Voluntary context switches (`ru_nvcsw`, `0` where unavailable).
    pub voluntary_context_switches: u64,
    /// Involuntary context switches (`ru_nivsw`, `0` where unavailable).
    pub involuntary_context_switches: u64,
}

/// Returns the system page size in bytes (`sysconf(_SC_PAGESIZE)`),
/// falling back to `4096` when the query fails.
#[must_use]
pub fn page_size() -> u64 {
    #[cfg(unix)]
    {
        unix_impl::page_size()
    }
    #[cfg(not(unix))]
    {
        4096
    }
}

/// Returns the parent process ID (`getppid`).
///
/// # Errors
///
/// Returns [`UnixError::UnsupportedPlatform`] on non-Unix targets.
pub fn ppid() -> Result<u32, UnixError> {
    #[cfg(unix)]
    {
        Ok(unix_impl::ppid())
    }
    #[cfg(not(unix))]
    {
        Err(UnixError::UnsupportedPlatform)
    }
}

/// Returns this process's resource usage (`getrusage(RUSAGE_SELF)`).
///
/// # Errors
///
/// Returns [`UnixError::UnsupportedPlatform`] on non-Unix targets or
/// [`UnixError::System`] when the OS query fails.
pub fn resource_usage() -> Result<ResourceUsage, UnixError> {
    #[cfg(unix)]
    {
        unix_impl::resource_usage()
    }
    #[cfg(not(unix))]
    {
        Err(UnixError::UnsupportedPlatform)
    }
}

/// Returns this process's CPU usage in microseconds (`(user, system)`).
///
/// # Errors
///
/// Returns [`UnixError::UnsupportedPlatform`] on non-Unix targets or
/// [`UnixError::System`] when the OS query fails.
pub fn cpu_usage() -> Result<(u64, u64), UnixError> {
    let usage = resource_usage()?;
    Ok((usage.user_cpu_time_us, usage.system_cpu_time_us))
}

/// Sets the real user ID (`setuid`). Callers must hold the necessary privilege.
///
/// # Errors
///
/// Returns [`UnixError::UnsupportedPlatform`] on non-Unix targets or
/// [`UnixError::PermissionDenied`] / [`UnixError::System`] on OS failure.
pub fn setuid(uid: u32) -> Result<(), UnixError> {
    credential_call(Scw::SetUid(uid))
}

/// Sets the effective user ID (`seteuid`).
///
/// # Errors
///
/// See [`setuid`].
pub fn seteuid(uid: u32) -> Result<(), UnixError> {
    credential_call(Scw::SetEUid(uid))
}

/// Sets the real group ID (`setgid`).
///
/// # Errors
///
/// See [`setuid`].
pub fn setgid(gid: u32) -> Result<(), UnixError> {
    credential_call(Scw::SetGid(gid))
}

/// Sets the effective group ID (`setegid`).
///
/// # Errors
///
/// See [`setuid`].
pub fn setegid(gid: u32) -> Result<(), UnixError> {
    credential_call(Scw::SetEGid(gid))
}

/// Sets the supplementary group IDs (`setgroups`).
///
/// # Errors
///
/// See [`setuid`].
pub fn setgroups(groups: &[u32]) -> Result<(), UnixError> {
    credential_call(Scw::SetGroups(groups.to_vec()))
}

/// Initializes supplementary groups for `user` from its group database
/// entry with primary group `gid` (`initgroups`).
///
/// # Errors
///
/// Returns [`UnixError::InvalidInput`] for an empty or NUL-containing name,
/// [`UnixError::UnsupportedPlatform`] on non-Unix targets, or the OS error.
pub fn initgroups(user: &str, gid: u32) -> Result<(), UnixError> {
    if user.is_empty() || user.contains('\0') {
        return Err(UnixError::InvalidInput(
            "user name must not be empty or contain NUL",
        ));
    }
    credential_call(Scw::InitGroups(user.to_owned(), gid))
}

/// Resolves `name` in the passwd database and sets the real user ID.
///
/// # Errors
///
/// Returns [`UnixError::NotFound`] when no such user exists, or the
/// [`setuid`] errors.
pub fn setuid_by_name(name: &str) -> Result<(), UnixError> {
    let entry = get_passwd(LookupKey::Name(name))?.ok_or(UnixError::NotFound)?;
    setuid(entry.uid)
}

/// Resolves `name` in the group database and sets the real group ID.
///
/// # Errors
///
/// Returns [`UnixError::NotFound`] when no such group exists, or the
/// [`setgid`] errors.
pub fn setgid_by_name(name: &str) -> Result<(), UnixError> {
    let entry = get_group(LookupKey::Name(name))?.ok_or(UnixError::NotFound)?;
    setgid(entry.gid)
}

/// Internal credential-change request dispatched by the public wrappers.
#[cfg_attr(not(unix), allow(dead_code))]
enum Scw {
    SetUid(u32),
    SetEUid(u32),
    SetGid(u32),
    SetEGid(u32),
    SetGroups(Vec<u32>),
    InitGroups(String, u32),
}

fn credential_call(request: Scw) -> Result<(), UnixError> {
    #[cfg(unix)]
    {
        unix_impl::credential_call(request)
    }
    #[cfg(not(unix))]
    {
        let _ = request;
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

/// Records an externally-changed process umask in the cached snapshot.
///
/// The `vael:fs` process-context path mutates the mask through rustix
/// rather than this module, so it calls this after a successful
/// set/read to keep `node:process.umask()` (which reads through here)
/// in sync. No-op on non-Unix targets.
#[cfg(all(unix, feature = "fs"))]
pub(crate) fn note_umask_cache(mask: u32) {
    unix_impl::store_cached_umask(mask);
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
    use std::sync::atomic::AtomicU32;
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

    /// Last observed process umask (`u32::MAX` = uninitialized). Updated on
    /// every main-thread read/write so worker reads on platforms without a
    /// read-only probe (macOS has no `/proc/self/status`) can return the
    /// snapshot instead of mutating the host mask or failing.
    static CACHED_UMASK: AtomicU32 = AtomicU32::new(u32::MAX);

    fn cached_umask() -> Option<u32> {
        let value = CACHED_UMASK.load(std::sync::atomic::Ordering::Acquire);
        if value == u32::MAX { None } else { Some(value) }
    }

    pub(super) fn store_cached_umask(mask: u32) {
        CACHED_UMASK.store(mask & 0o777, std::sync::atomic::Ordering::Release);
    }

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
                store_cached_umask(m);
                Ok(u32::from(prev))
            }
            None => {
                if let Some(mask) = read_proc_umask() {
                    store_cached_umask(mask);
                    return Ok(mask);
                }
                #[cfg(target_os = "freebsd")]
                if let Some(mask) = read_sysctl_umask() {
                    store_cached_umask(mask);
                    return Ok(mask);
                }
                // No read-only probe on this platform (e.g. macOS, which
                // has no `/proc/self/status`): only a WORKER thread on a
                // non-Linux Unix may fall back to the snapshot captured by
                // an earlier main-thread call (engine hosts prime it via a
                // main-thread `umask_for_role(false, None)` read before
                // spawning a worker). Workers must not mutate the host
                // umask, and without a read-only probe or a primed
                // snapshot they refuse rather than calling `umask(0777)`.
                // A main-thread read NEVER serves the stale cache: it
                // always probes the real POSIX mask below and refreshes
                // the snapshot with the freshly read value.
                if is_worker {
                    if !cfg!(target_os = "linux")
                        && let Some(mask) = cached_umask()
                    {
                        return Ok(mask);
                    }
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
                store_cached_umask(u32::from(prev));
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

    pub(super) fn page_size() -> u64 {
        // SAFETY: sysconf with a standard constant is always safe to call.
        let value = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        u64::try_from(value).ok().filter(|v| *v > 0).unwrap_or(4096)
    }

    pub(super) fn ppid() -> u32 {
        // SAFETY: `getppid` has no preconditions and cannot fail.
        unsafe { libc::getppid() as u32 }
    }

    pub(super) fn resource_usage() -> Result<super::ResourceUsage, UnixError> {
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        // SAFETY: `usage` is a valid writable rusage for getrusage.
        let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, &raw mut usage) };
        if rc != 0 {
            return Err(UnixError::System(io::Error::last_os_error()));
        }
        let to_us = |tv: libc::timeval| -> u64 {
            let secs = u64::try_from(tv.tv_sec).unwrap_or(0);
            let micros = u64::try_from(tv.tv_usec).unwrap_or(0);
            secs.saturating_mul(1_000_000).saturating_add(micros)
        };
        #[cfg(target_os = "linux")]
        let (voluntary, involuntary) = (
            u64::try_from(usage.ru_nvcsw).unwrap_or(0),
            u64::try_from(usage.ru_nivcsw).unwrap_or(0),
        );
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        let (voluntary, involuntary) = (
            u64::try_from(usage.ru_nvcsw).unwrap_or(0),
            u64::try_from(usage.ru_nivcsw).unwrap_or(0),
        );
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "freebsd")))]
        let (voluntary, involuntary) = (0u64, 0u64);
        Ok(super::ResourceUsage {
            user_cpu_time_us: to_us(usage.ru_utime),
            system_cpu_time_us: to_us(usage.ru_stime),
            max_rss: u64::try_from(usage.ru_maxrss).unwrap_or(0),
            shared_memory_size: u64::try_from(usage.ru_ixrss).unwrap_or(0),
            unshared_data_size: u64::try_from(usage.ru_idrss).unwrap_or(0),
            unshared_stack_size: u64::try_from(usage.ru_isrss).unwrap_or(0),
            minor_page_faults: u64::try_from(usage.ru_minflt).unwrap_or(0),
            major_page_faults: u64::try_from(usage.ru_majflt).unwrap_or(0),
            swapped_out: u64::try_from(usage.ru_nswap).unwrap_or(0),
            fs_read: u64::try_from(usage.ru_inblock).unwrap_or(0),
            fs_write: u64::try_from(usage.ru_oublock).unwrap_or(0),
            ipc_sent: u64::try_from(usage.ru_msgsnd).unwrap_or(0),
            ipc_received: u64::try_from(usage.ru_msgrcv).unwrap_or(0),
            signals_count: u64::try_from(usage.ru_nsignals).unwrap_or(0),
            voluntary_context_switches: voluntary,
            involuntary_context_switches: involuntary,
        })
    }

    pub(super) fn credential_call(request: super::Scw) -> Result<(), UnixError> {
        use super::Scw;
        let rc = match &request {
            Scw::SetUid(uid) => {
                // SAFETY: setuid takes a plain numeric id.
                unsafe { libc::setuid(*uid as libc::uid_t) }
            }
            Scw::SetEUid(uid) => {
                // SAFETY: seteuid takes a plain numeric id.
                unsafe { libc::seteuid(*uid as libc::uid_t) }
            }
            Scw::SetGid(gid) => {
                // SAFETY: setgid takes a plain numeric id.
                unsafe { libc::setgid(*gid as libc::gid_t) }
            }
            Scw::SetEGid(gid) => {
                // SAFETY: setegid takes a plain numeric id.
                unsafe { libc::setegid(*gid as libc::gid_t) }
            }
            Scw::SetGroups(groups) => {
                let _permit = nss_permit();
                let converted: Vec<libc::gid_t> =
                    groups.iter().map(|gid| *gid as libc::gid_t).collect();
                let ptr = if converted.is_empty() {
                    ptr::null()
                } else {
                    converted.as_ptr()
                };
                // SAFETY: `converted` outlives the call and has `count` ids.
                #[cfg(target_os = "linux")]
                unsafe {
                    libc::setgroups(converted.len(), ptr)
                }
                #[cfg(not(target_os = "linux"))]
                unsafe {
                    libc::setgroups(converted.len() as libc::c_int, ptr)
                }
            }
            Scw::InitGroups(user, gid) => {
                let c_user = to_cstring(user)?;
                let _permit = nss_permit();
                // SAFETY: `c_user` is NUL-terminated; gid is a plain group id.
                #[cfg(target_os = "macos")]
                let gid_arg = *gid as libc::c_int;
                #[cfg(not(target_os = "macos"))]
                let gid_arg = libc::gid_t::try_from(*gid)
                    .map_err(|_| UnixError::InvalidInput("gid out of range"))?;
                unsafe { libc::initgroups(c_user.as_ptr(), gid_arg) }
            }
        };
        if rc != 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::PermissionDenied {
                return Err(UnixError::PermissionDenied(err));
            }
            return Err(UnixError::System(err));
        }
        Ok(())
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
