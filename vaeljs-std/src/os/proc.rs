//! Cross-platform read-only process inspection (`vael:os/proc`).
//!
//! * **Linux:** Bounded `/proc` reads with pure, unit-testable parsers for
//!   `/proc/<pid>/stat`, `/proc/<pid>/status`, and `/proc/<pid>/cmdline`.
//! * **macOS:** `proc_listallpids`, `proc_pidinfo(PROC_PIDTBSDINFO)`,
//!   `proc_pidpath`, and `sysctl(KERN_PROCARGS2)`.
//! * **FreeBSD:** `sysctl(CTL_KERN / KERN_PROC / KERN_PROC_PROC | KERN_PROC_PID)`,
//!   `KERN_PROC_PATHNAME`, and `KERN_PROC_ARGS`.
//! * **Windows:** `CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)`,
//!   `Process32FirstW` / `Process32NextW`, `OpenProcess`,
//!   `QueryFullProcessImageNameW`, and `GetExitCodeProcess` with RAII
//!   `CloseHandle` guards.

/// Maximum number of processes returned by [`list`].
pub const MAX_PROCESS_COUNT: usize = 65_536;

/// Maximum bytes read from a single `/proc/<pid>/stat` or `status` file (`64 KiB`).
#[cfg(any(target_os = "linux", test))]
const MAX_PROC_FILE_BYTES: usize = 64 * 1024;

/// Maximum bytes read from `cmdline` / `KERN_PROCARGS2` (`64 KiB`).
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd", test))]
const MAX_CMDLINE_BYTES: usize = 64 * 1024;

/// Maximum number of arguments parsed from a process `cmdline`.
const MAX_CMDLINE_ARGS: usize = 4_096;

/// Error returned by process inspection queries.
#[derive(Debug, thiserror::Error)]
pub enum ProcError {
    /// Caller supplied an invalid string input (e.g. interior NUL byte).
    #[error("{0}")]
    InvalidInput(&'static str),
    /// PID was zero or outside the platform's valid range.
    #[error("{0}")]
    OutOfRange(&'static str),
    /// Underlying operating system API failure.
    #[error("process query failed: {0}")]
    System(#[from] std::io::Error),
    /// Platform does not support process inspection.
    #[error("process inspection is not supported on this platform")]
    Unsupported,
}

/// Snapshot metadata for a single operating system process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessInfo {
    /// Process ID (`>= 1`).
    pub pid: u32,
    /// Parent process ID, or `None` when unavailable (e.g. PID 1 / kernel task).
    pub ppid: Option<u32>,
    /// Process short/executable name.
    pub name: String,
    /// Full executable path when available and readable.
    pub exe: Option<String>,
    /// Command-line argument vector (empty when unavailable).
    pub cmdline: Vec<String>,
    /// Numeric POSIX user ID, or `None` on Windows / when unavailable.
    pub uid: Option<u32>,
}

/// Returns process metadata for the current process.
///
/// # Errors
///
/// Returns [`ProcError`] if inspecting the current process fails or the
/// platform is unsupported.
pub fn current() -> Result<ProcessInfo, ProcError> {
    let pid = std::process::id();
    platform::current(pid)
}

/// Returns metadata for all visible running processes, bounded at
/// [`MAX_PROCESS_COUNT`] (`65_536`).
///
/// # Errors
///
/// Returns [`ProcError`] if process enumeration fails or the platform is
/// unsupported.
pub fn list() -> Result<Vec<ProcessInfo>, ProcError> {
    platform::list()
}

/// Looks up metadata for process `pid`, returning `Ok(None)` if no such process
/// exists.
///
/// # Errors
///
/// Returns [`ProcError::OutOfRange`] if `pid == 0` or exceeds the platform PID
/// limit, or [`ProcError::System`] on unexpected OS failure.
pub fn get(pid: u32) -> Result<Option<ProcessInfo>, ProcError> {
    if pid == 0 {
        return Err(ProcError::OutOfRange("pid must be a positive integer"));
    }
    platform::get(pid)
}

/// Returns all visible processes whose `name` matches `name`.
///
/// # Errors
///
/// Returns [`ProcError::InvalidInput`] if `name` contains an interior NUL byte,
/// or [`ProcError::System`] if enumeration fails.
pub fn find_by_name(name: &str, case_sensitive: bool) -> Result<Vec<ProcessInfo>, ProcError> {
    if name.as_bytes().contains(&0) {
        return Err(ProcError::InvalidInput(
            "process name must not contain NUL bytes",
        ));
    }
    if name.is_empty() {
        return Ok(Vec::new());
    }
    let all = list()?;
    if case_sensitive {
        Ok(all.into_iter().filter(|p| p.name == name).collect())
    } else {
        let needle = name.to_lowercase();
        Ok(all
            .into_iter()
            .filter(|p| p.name.to_lowercase() == needle)
            .collect())
    }
}

/// Returns `true` if process `pid` is currently running.
///
/// # Errors
///
/// Returns [`ProcError::OutOfRange`] if `pid == 0` or exceeds the platform PID
/// limit, or [`ProcError::System`] on unexpected OS failure.
pub fn is_running(pid: u32) -> Result<bool, ProcError> {
    if pid == 0 {
        return Err(ProcError::OutOfRange("pid must be a positive integer"));
    }
    platform::is_running(pid)
}

/// Parses Linux `/proc/<pid>/stat` into `(comm, ppid)`.
///
/// Handles process names containing spaces and parentheses by locating the
/// first `'('` and last `')'`.
#[must_use]
pub fn parse_proc_stat(content: &str) -> Option<(String, Option<u32>)> {
    let open = content.find('(')?;
    let close = content.rfind(')')?;
    if close <= open {
        return None;
    }
    let name = content[open + 1..close].to_owned();
    let after = content.get(close + 1..)?;
    let mut parts = after.split_whitespace();
    let _state = parts.next()?;
    let ppid_raw = parts.next()?.parse::<u32>().ok()?;
    let ppid = if ppid_raw == 0 { None } else { Some(ppid_raw) };
    Some((name, ppid))
}

/// Parses the real UID from Linux `/proc/<pid>/status`.
#[must_use]
pub fn parse_proc_status_uid(content: &str) -> Option<u32> {
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            let first = rest.split_whitespace().next()?;
            return first.parse::<u32>().ok();
        }
    }
    None
}

/// Parses NUL-delimited `/proc/<pid>/cmdline` (or FreeBSD `KERN_PROC_ARGS`)
/// bytes into argument strings.
#[must_use]
pub fn parse_proc_cmdline(bytes: &[u8]) -> Vec<String> {
    if bytes.is_empty() {
        return Vec::new();
    }
    let trimmed = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    if trimmed.is_empty() {
        return Vec::new();
    }
    trimmed
        .split(|&b| b == 0)
        .take(MAX_CMDLINE_ARGS)
        .map(|part| String::from_utf8_lossy(part).into_owned())
        .collect()
}

/// Parses macOS `sysctl(KERN_PROCARGS2)` payload into command-line arguments.
#[must_use]
pub fn parse_macos_procargs2(bytes: &[u8]) -> Vec<String> {
    if bytes.len() < 4 {
        return Vec::new();
    }
    let argc = i32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    if argc <= 0 {
        return Vec::new();
    }
    let count = (argc as usize).min(MAX_CMDLINE_ARGS);
    let mut pos = 4usize;
    // Skip exec_path.
    while pos < bytes.len() && bytes[pos] != 0 {
        pos += 1;
    }
    // Skip trailing NUL padding after exec_path.
    while pos < bytes.len() && bytes[pos] == 0 {
        pos += 1;
    }
    let mut args = Vec::with_capacity(count);
    while args.len() < count && pos < bytes.len() {
        let start = pos;
        while pos < bytes.len() && bytes[pos] != 0 {
            pos += 1;
        }
        args.push(String::from_utf8_lossy(&bytes[start..pos]).into_owned());
        pos += 1;
    }
    args
}

#[cfg(unix)]
#[allow(dead_code)]
fn last_os_error_or(fallback: &str) -> std::io::Error {
    let err = std::io::Error::last_os_error();
    if err.raw_os_error() == Some(0) {
        std::io::Error::other(fallback)
    } else {
        err
    }
}

#[cfg(unix)]
#[allow(dead_code, unsafe_code)]
fn unix_is_running(pid: u32) -> Result<bool, ProcError> {
    let raw_pid = libc::pid_t::try_from(pid)
        .map_err(|_| ProcError::OutOfRange("pid exceeds platform pid_t range"))?;
    // SAFETY: `kill(pid, 0)` performs only an existence/permission check.
    if unsafe { libc::kill(raw_pid, 0) } == 0 {
        return Ok(true);
    }
    let err = std::io::Error::last_os_error();
    match err.raw_os_error() {
        Some(libc::EPERM) => Ok(true),
        Some(libc::ESRCH) => Ok(false),
        _ => Err(ProcError::System(err)),
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::io::Read as _;

    use super::{
        MAX_CMDLINE_BYTES, MAX_PROC_FILE_BYTES, MAX_PROCESS_COUNT, ProcError, ProcessInfo,
        last_os_error_or, parse_proc_cmdline, parse_proc_stat, parse_proc_status_uid,
        unix_is_running,
    };

    fn read_bounded_bytes(path: &str, max_bytes: usize) -> Option<Vec<u8>> {
        let file = std::fs::File::open(path).ok()?;
        let mut buf = Vec::new();
        file.take(max_bytes as u64).read_to_end(&mut buf).ok()?;
        Some(buf)
    }

    fn read_pid_info(pid: u32) -> Option<ProcessInfo> {
        let stat_bytes = read_bounded_bytes(&format!("/proc/{pid}/stat"), MAX_PROC_FILE_BYTES)?;
        let stat_text = String::from_utf8_lossy(&stat_bytes);
        let (name, ppid) = parse_proc_stat(&stat_text)?;

        let uid = read_bounded_bytes(&format!("/proc/{pid}/status"), MAX_PROC_FILE_BYTES)
            .and_then(|b| parse_proc_status_uid(&String::from_utf8_lossy(&b)));

        let exe = std::fs::read_link(format!("/proc/{pid}/exe"))
            .ok()
            .map(|p| p.to_string_lossy().into_owned());

        let cmdline = read_bounded_bytes(&format!("/proc/{pid}/cmdline"), MAX_CMDLINE_BYTES)
            .map(|b| parse_proc_cmdline(&b))
            .unwrap_or_default();

        Some(ProcessInfo {
            pid,
            ppid,
            name,
            exe,
            cmdline,
            uid,
        })
    }

    pub(super) fn current(pid: u32) -> Result<ProcessInfo, ProcError> {
        read_pid_info(pid)
            .ok_or_else(|| ProcError::System(last_os_error_or("failed to read current process")))
    }

    pub(super) fn list() -> Result<Vec<ProcessInfo>, ProcError> {
        let entries = std::fs::read_dir("/proc")?;
        let mut out = Vec::new();
        for entry in entries {
            if out.len() >= MAX_PROCESS_COUNT {
                break;
            }
            let Ok(entry) = entry else {
                continue;
            };
            let file_name = entry.file_name();
            let Some(name_str) = file_name.to_str() else {
                continue;
            };
            let Ok(pid) = name_str.parse::<u32>() else {
                continue;
            };
            if pid == 0 {
                continue;
            }
            if let Some(info) = read_pid_info(pid) {
                out.push(info);
            }
        }
        Ok(out)
    }

    pub(super) fn get(pid: u32) -> Result<Option<ProcessInfo>, ProcError> {
        let _ = libc::pid_t::try_from(pid)
            .map_err(|_| ProcError::OutOfRange("pid exceeds platform pid_t range"))?;
        Ok(read_pid_info(pid))
    }

    pub(super) fn is_running(pid: u32) -> Result<bool, ProcError> {
        unix_is_running(pid)
    }
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod platform {
    use std::mem::{MaybeUninit, size_of};
    use std::ptr;

    use super::{
        MAX_CMDLINE_BYTES, MAX_PROCESS_COUNT, ProcError, ProcessInfo, last_os_error_or,
        parse_macos_procargs2, unix_is_running,
    };

    fn c_char_array_to_string(buf: &[libc::c_char]) -> String {
        let bytes: Vec<u8> = buf
            .iter()
            .take_while(|&&c| c != 0)
            .map(|&c| c as u8)
            .collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn read_macos_cmdline(pid: libc::pid_t) -> Vec<String> {
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
        let mut len: usize = 0;
        // SAFETY: probe buffer size for `KERN_PROCARGS2`.
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                3,
                ptr::null_mut(),
                &raw mut len,
                ptr::null_mut(),
                0,
            )
        } != 0
            || len == 0
        {
            return Vec::new();
        }
        let capped = len.min(MAX_CMDLINE_BYTES);
        let mut buf = vec![0u8; capped];
        let mut actual = buf.len();
        // SAFETY: `buf` has capacity `actual`.
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                3,
                buf.as_mut_ptr().cast(),
                &raw mut actual,
                ptr::null_mut(),
                0,
            )
        } != 0
        {
            return Vec::new();
        }
        buf.truncate(actual);
        parse_macos_procargs2(&buf)
    }

    fn read_pid_info(pid: libc::pid_t) -> Option<ProcessInfo> {
        let mut bsd: libc::proc_bsdinfo = unsafe { MaybeUninit::zeroed().assume_init() };
        let expected_size = size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: `bsd` is valid `proc_bsdinfo`.
        let got = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                (&raw mut bsd).cast(),
                expected_size,
            )
        };
        if got != expected_size {
            return None;
        }
        let name = {
            let long_name = c_char_array_to_string(&bsd.pbi_name);
            if !long_name.is_empty() {
                long_name
            } else {
                c_char_array_to_string(&bsd.pbi_comm)
            }
        };
        let mut path_buf = [0u8; 4096];
        // SAFETY: `path_buf` has capacity `4096`.
        let path_len =
            unsafe { libc::proc_pidpath(pid, path_buf.as_mut_ptr().cast(), path_buf.len() as u32) };
        let exe = if path_len > 0 {
            let slice = &path_buf[..(path_len as usize).min(path_buf.len())];
            Some(String::from_utf8_lossy(slice).into_owned())
        } else {
            None
        };
        let cmdline = read_macos_cmdline(pid);
        let ppid = if bsd.pbi_ppid == 0 {
            None
        } else {
            Some(bsd.pbi_ppid)
        };
        Some(ProcessInfo {
            pid: bsd.pbi_pid,
            ppid,
            name,
            exe,
            cmdline,
            uid: Some(bsd.pbi_uid),
        })
    }

    pub(super) fn current(pid: u32) -> Result<ProcessInfo, ProcError> {
        let raw_pid = libc::pid_t::try_from(pid)
            .map_err(|_| ProcError::OutOfRange("pid exceeds platform pid_t range"))?;
        read_pid_info(raw_pid)
            .ok_or_else(|| ProcError::System(last_os_error_or("failed to read current process")))
    }

    pub(super) fn list() -> Result<Vec<ProcessInfo>, ProcError> {
        // SAFETY: probe process count.
        let est = unsafe { libc::proc_listallpids(ptr::null_mut(), 0) };
        if est <= 0 {
            return Err(ProcError::System(std::io::Error::last_os_error()));
        }
        let capacity = (est as usize).saturating_add(64).min(MAX_PROCESS_COUNT);
        let mut pids = vec![0 as libc::pid_t; capacity];
        let byte_cap = (pids.len() * size_of::<libc::pid_t>()) as libc::c_int;
        // SAFETY: `pids` is writable for `byte_cap` bytes.
        let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), byte_cap) };
        if count < 0 {
            return Err(ProcError::System(std::io::Error::last_os_error()));
        }
        let n = (count as usize).min(pids.len());
        let mut out = Vec::with_capacity(n);
        for &pid in &pids[..n] {
            if out.len() >= MAX_PROCESS_COUNT {
                break;
            }
            if pid <= 0 {
                continue;
            }
            if let Some(info) = read_pid_info(pid) {
                out.push(info);
            }
        }
        Ok(out)
    }

    pub(super) fn get(pid: u32) -> Result<Option<ProcessInfo>, ProcError> {
        let raw_pid = libc::pid_t::try_from(pid)
            .map_err(|_| ProcError::OutOfRange("pid exceeds platform pid_t range"))?;
        Ok(read_pid_info(raw_pid))
    }

    pub(super) fn is_running(pid: u32) -> Result<bool, ProcError> {
        unix_is_running(pid)
    }
}

#[cfg(target_os = "freebsd")]
#[allow(unsafe_code)]
mod platform {
    use std::mem::size_of;
    use std::ptr;

    use super::{
        MAX_CMDLINE_BYTES, MAX_PROCESS_COUNT, ProcError, ProcessInfo, last_os_error_or,
        parse_proc_cmdline, unix_is_running,
    };

    fn c_char_array_to_string(buf: &[libc::c_char]) -> String {
        let bytes: Vec<u8> = buf
            .iter()
            .take_while(|&&c| c != 0)
            .map(|&c| c as u8)
            .collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn read_freebsd_exe(pid: libc::pid_t) -> Option<String> {
        let mut mib = [
            libc::CTL_KERN,
            libc::KERN_PROC,
            libc::KERN_PROC_PATHNAME,
            pid,
        ];
        let mut buf = [0u8; 4096];
        let mut len = buf.len();
        // SAFETY: `buf` is valid for `len` bytes.
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                4,
                buf.as_mut_ptr().cast(),
                &raw mut len,
                ptr::null_mut(),
                0,
            )
        } != 0
            || len == 0
        {
            return None;
        }
        let slice = &buf[..len.min(buf.len())];
        let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
        let text = String::from_utf8_lossy(&slice[..end]).into_owned();
        if text.is_empty() { None } else { Some(text) }
    }

    fn read_freebsd_cmdline(pid: libc::pid_t) -> Vec<String> {
        let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_ARGS, pid];
        let mut len: usize = 0;
        // SAFETY: probe buffer size for `KERN_PROC_ARGS`.
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                4,
                ptr::null_mut(),
                &raw mut len,
                ptr::null_mut(),
                0,
            )
        } != 0
            || len == 0
        {
            return Vec::new();
        }
        let capped = len.min(MAX_CMDLINE_BYTES);
        let mut buf = vec![0u8; capped];
        let mut actual = buf.len();
        // SAFETY: `buf` has capacity `actual`.
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                4,
                buf.as_mut_ptr().cast(),
                &raw mut actual,
                ptr::null_mut(),
                0,
            )
        } != 0
        {
            return Vec::new();
        }
        parse_proc_cmdline(&buf[..actual.min(buf.len())])
    }

    fn kinfo_to_process_info(kp: &libc::kinfo_proc) -> Option<ProcessInfo> {
        if kp.ki_pid <= 0 {
            return None;
        }
        let pid = kp.ki_pid as u32;
        let ppid = if kp.ki_ppid <= 0 {
            None
        } else {
            Some(kp.ki_ppid as u32)
        };
        let name = c_char_array_to_string(&kp.ki_comm);
        let exe = read_freebsd_exe(kp.ki_pid);
        let cmdline = read_freebsd_cmdline(kp.ki_pid);
        Some(ProcessInfo {
            pid,
            ppid,
            name,
            exe,
            cmdline,
            uid: Some(kp.ki_uid),
        })
    }

    fn sysctl_kinfo_procs(mib: &mut [libc::c_int]) -> Result<Vec<ProcessInfo>, ProcError> {
        let mut byte_len: usize = 0;
        // SAFETY: probe `sysctl` byte length.
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as libc::c_uint,
                ptr::null_mut(),
                &raw mut byte_len,
                ptr::null_mut(),
                0,
            )
        } != 0
        {
            return Err(ProcError::System(std::io::Error::last_os_error()));
        }
        if byte_len == 0 {
            return Ok(Vec::new());
        }
        let struct_size = size_of::<libc::kinfo_proc>();
        let max_bytes = MAX_PROCESS_COUNT.saturating_mul(struct_size);
        let alloc_bytes = byte_len.saturating_add(struct_size * 16).min(max_bytes);
        let mut buf = vec![0u8; alloc_bytes];
        let mut actual = buf.len();
        // SAFETY: `buf` is valid for `actual` bytes.
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as libc::c_uint,
                buf.as_mut_ptr().cast(),
                &raw mut actual,
                ptr::null_mut(),
                0,
            )
        } != 0
        {
            return Err(ProcError::System(std::io::Error::last_os_error()));
        }
        let count = (actual.min(buf.len()) / struct_size).min(MAX_PROCESS_COUNT);
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let offset = i * struct_size;
            // SAFETY: `offset + struct_size <= actual <= buf.len()`.
            let kp =
                unsafe { ptr::read_unaligned(buf.as_ptr().add(offset).cast::<libc::kinfo_proc>()) };
            if kp.ki_structsize != struct_size as libc::c_int {
                continue;
            }
            if let Some(info) = kinfo_to_process_info(&kp) {
                out.push(info);
            }
        }
        Ok(out)
    }

    pub(super) fn current(pid: u32) -> Result<ProcessInfo, ProcError> {
        get(pid)?.ok_or_else(|| ProcError::System(last_os_error_or("current process not found")))
    }

    pub(super) fn list() -> Result<Vec<ProcessInfo>, ProcError> {
        let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PROC];
        sysctl_kinfo_procs(&mut mib)
    }

    pub(super) fn get(pid: u32) -> Result<Option<ProcessInfo>, ProcError> {
        let raw_pid = libc::pid_t::try_from(pid)
            .map_err(|_| ProcError::OutOfRange("pid exceeds platform pid_t range"))?;
        let mut mib = [
            libc::CTL_KERN,
            libc::KERN_PROC,
            libc::KERN_PROC_PID,
            raw_pid,
        ];
        let list = match sysctl_kinfo_procs(&mut mib) {
            Ok(v) => v,
            Err(ProcError::System(err)) if err.raw_os_error() == Some(libc::ESRCH) => {
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        Ok(list.into_iter().next())
    }

    pub(super) fn is_running(pid: u32) -> Result<bool, ProcError> {
        unix_is_running(pid)
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod platform {
    use std::mem::size_of;

    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, HANDLE, INVALID_HANDLE_VALUE, STILL_ACTIVE,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };

    use super::{MAX_PROCESS_COUNT, ProcError, ProcessInfo};

    struct HandleGuard(HANDLE);

    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                // SAFETY: `self.0` is a valid Win32 handle.
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    fn utf16_nul_to_string(buf: &[u16]) -> String {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }

    fn query_exe_path(pid: u32) -> Option<String> {
        // SAFETY: `OpenProcess` with `PROCESS_QUERY_LIMITED_INFORMATION`.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return None;
        }
        let _guard = HandleGuard(handle);
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        // SAFETY: `buf` has capacity `len` u16 units.
        if unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &raw mut len) } == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(
            &buf[..(len as usize).min(buf.len())],
        ))
    }

    pub(super) fn list() -> Result<Vec<ProcessInfo>, ProcError> {
        // SAFETY: `CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)` takes a snapshot.
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return Err(ProcError::System(std::io::Error::last_os_error()));
        }
        let _guard = HandleGuard(snap);

        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        // SAFETY: `entry.dwSize` is initialized.
        if unsafe { Process32FirstW(snap, &raw mut entry) } == 0 {
            return Ok(Vec::new());
        }

        let current_pid = std::process::id();
        let mut out = Vec::new();
        loop {
            if out.len() >= MAX_PROCESS_COUNT {
                break;
            }
            let pid = entry.th32ProcessID;
            if pid != 0 {
                let ppid = if entry.th32ParentProcessID == 0 {
                    None
                } else {
                    Some(entry.th32ParentProcessID)
                };
                let name = utf16_nul_to_string(&entry.szExeFile);
                let exe = query_exe_path(pid);
                let cmdline = if pid == current_pid {
                    std::env::args().collect()
                } else {
                    Vec::new()
                };
                out.push(ProcessInfo {
                    pid,
                    ppid,
                    name,
                    exe,
                    cmdline,
                    uid: None,
                });
            }
            // SAFETY: continue iterating snapshot.
            if unsafe { Process32NextW(snap, &raw mut entry) } == 0 {
                break;
            }
        }
        Ok(out)
    }

    pub(super) fn get(pid: u32) -> Result<Option<ProcessInfo>, ProcError> {
        Ok(list()?.into_iter().find(|p| p.pid == pid))
    }

    pub(super) fn current(pid: u32) -> Result<ProcessInfo, ProcError> {
        if let Some(info) = get(pid)? {
            return Ok(info);
        }
        let exe = std::env::current_exe()
            .ok()
            .map(|p| p.to_string_lossy().into_owned());
        let name = std::env::current_exe()
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "current".to_owned());
        Ok(ProcessInfo {
            pid,
            ppid: None,
            name,
            exe,
            cmdline: std::env::args().collect(),
            uid: None,
        })
    }

    pub(super) fn is_running(pid: u32) -> Result<bool, ProcError> {
        // SAFETY: `OpenProcess` with `PROCESS_QUERY_LIMITED_INFORMATION`.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) {
                return Ok(true);
            }
            return Ok(false);
        }
        let _guard = HandleGuard(handle);
        let mut exit_code: u32 = 0;
        // SAFETY: `handle` is valid and `exit_code` is writable.
        if unsafe { GetExitCodeProcess(handle, &raw mut exit_code) } == 0 {
            return Err(ProcError::System(std::io::Error::last_os_error()));
        }
        Ok(exit_code == STILL_ACTIVE as u32)
    }
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "freebsd",
    target_os = "windows"
)))]
mod platform {
    use super::{ProcError, ProcessInfo};

    pub(super) fn current(_pid: u32) -> Result<ProcessInfo, ProcError> {
        Err(ProcError::Unsupported)
    }

    pub(super) fn list() -> Result<Vec<ProcessInfo>, ProcError> {
        Err(ProcError::Unsupported)
    }

    pub(super) fn get(_pid: u32) -> Result<Option<ProcessInfo>, ProcError> {
        Err(ProcError::Unsupported)
    }

    pub(super) fn is_running(_pid: u32) -> Result<bool, ProcError> {
        Err(ProcError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_stat_including_spaces_and_parens() {
        let normal = "1234 (bash) S 1000 1234 1234 0 -1 4194304 100 0 0 0";
        assert_eq!(
            parse_proc_stat(normal),
            Some(("bash".to_owned(), Some(1000)))
        );

        let tricky = "9999 (Web Content (isolated)) R 1 9999 9999 0 -1 0";
        assert_eq!(
            parse_proc_stat(tricky),
            Some(("Web Content (isolated)".to_owned(), Some(1)))
        );

        let init = "1 (systemd) S 0 1 1 0 -1 0";
        assert_eq!(parse_proc_stat(init), Some(("systemd".to_owned(), None)));

        assert_eq!(parse_proc_stat("malformed"), None);
    }

    #[test]
    fn parses_proc_status_uid_and_cmdline() {
        let status = "Name:\tvaeljs\nUmask:\t0022\nUid:\t1000\t1000\t1000\t1000\nGid:\t1000\n";
        assert_eq!(parse_proc_status_uid(status), Some(1000));
        assert_eq!(parse_proc_status_uid("Name:\tfoo\n"), None);

        let cmd = b"/usr/bin/vael\0run\0--flag\0";
        assert_eq!(
            parse_proc_cmdline(cmd),
            vec!["/usr/bin/vael", "run", "--flag"]
        );
        assert!(parse_proc_cmdline(b"").is_empty());
        assert!(parse_proc_cmdline(b"\0").is_empty());
    }

    #[test]
    fn parses_macos_procargs2_payload() {
        let mut payload = Vec::new();
        payload.extend_from_slice(&2i32.to_ne_bytes());
        payload.extend_from_slice(b"/usr/local/bin/vael\0\0\0");
        payload.extend_from_slice(b"vael\0--version\0ignored\0");
        assert_eq!(parse_macos_procargs2(&payload), vec!["vael", "--version"]);
        assert!(parse_macos_procargs2(&[0, 0]).is_empty());
    }

    #[test]
    fn validates_pid_and_name_inputs() {
        assert!(matches!(get(0), Err(ProcError::OutOfRange(_))));
        assert!(matches!(is_running(0), Err(ProcError::OutOfRange(_))));
        assert!(matches!(
            find_by_name("bad\0name", true),
            Err(ProcError::InvalidInput(_))
        ));
    }
}
