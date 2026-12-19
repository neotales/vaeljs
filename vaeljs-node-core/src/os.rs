//! Operating system metadata following `node:os` conventions.
//!
//! Uses only safe Rust standard library APIs (`#![forbid(unsafe_code)]`) and
//! compiles cleanly across Linux, macOS, and Windows.

use std::num::NonZeroUsize;
use std::path::PathBuf;

use crate::error::NodeCoreError;

/// Returns the Node.js platform identifier (`"linux"`, `"darwin"`, `"win32"`, etc.).
///
/// Maps Rust's [`std::env::consts::OS`] vocabulary to Node.js `os.platform()`
/// names (`"macos"` -> `"darwin"`, `"windows"` -> `"win32"`).
///
/// # Example
///
/// ```
/// use vaeljs_node_core::os::platform;
///
/// let p = platform();
/// assert!(!p.is_empty());
/// assert_ne!(p, "macos");
/// assert_ne!(p, "windows");
/// ```
#[must_use]
pub const fn platform() -> &'static str {
    map_platform(std::env::consts::OS)
}

#[must_use]
const fn map_platform(rust_os: &'static str) -> &'static str {
    match rust_os.as_bytes() {
        b"linux" => "linux",
        b"macos" => "darwin",
        b"windows" => "win32",
        b"freebsd" => "freebsd",
        b"openbsd" => "openbsd",
        b"netbsd" => "netbsd",
        b"android" => "android",
        b"solaris" | b"illumos" | b"sunos" => "sunos",
        b"aix" => "aix",
        _ => rust_os,
    }
}

/// Returns the Node.js CPU architecture identifier (`"x64"`, `"arm64"`, `"ia32"`, etc.).
///
/// Maps Rust's [`std::env::consts::ARCH`] vocabulary to Node.js `os.arch()`
/// names (`"x86_64"` -> `"x64"`, `"aarch64"` -> `"arm64"`, `"x86"` -> `"ia32"`).
///
/// # Example
///
/// ```
/// use vaeljs_node_core::os::arch;
///
/// let a = arch();
/// assert!(!a.is_empty());
/// assert_ne!(a, "x86_64");
/// assert_ne!(a, "aarch64");
/// ```
#[must_use]
pub const fn arch() -> &'static str {
    map_arch(std::env::consts::ARCH)
}

#[must_use]
const fn map_arch(rust_arch: &'static str) -> &'static str {
    match rust_arch.as_bytes() {
        b"x86_64" => "x64",
        b"aarch64" => "arm64",
        b"x86" => "ia32",
        b"arm" => "arm",
        b"loongarch64" => "loong64",
        b"mips" => "mips",
        b"mipsel" => "mipsel",
        b"powerpc" => "ppc",
        b"powerpc64" => "ppc64",
        b"riscv64" => "riscv64",
        b"s390x" => "s390x",
        _ => rust_arch,
    }
}

/// Returns the platform end-of-line marker (`"\r\n"` on Windows, `"\n"` on Unix).
///
/// # Example
///
/// ```
/// use vaeljs_node_core::os::eol;
///
/// if cfg!(windows) {
///     assert_eq!(eol(), "\r\n");
/// } else {
///     assert_eq!(eol(), "\n");
/// }
/// ```
#[must_use]
pub const fn eol() -> &'static str {
    if cfg!(windows) { "\r\n" } else { "\n" }
}

/// Returns the current user's home directory path.
///
/// On POSIX, an explicitly set `HOME` is returned verbatim (even when
/// empty, matching Node.js); when `HOME` is unset the effective user's
/// passwd entry is consulted, and `""` is returned when no home directory
/// can be determined. On Windows, checks `USERPROFILE`, then
/// `HOMEDRIVE` + `HOMEPATH`, then `HOME`, then the user record.
///
/// # Example
///
/// ```no_run
/// use vaeljs_node_core::os::homedir;
///
/// let home = homedir().expect("home directory should be set");
/// assert!(!home.as_os_str().is_empty());
/// ```
pub fn homedir() -> Result<PathBuf, NodeCoreError> {
    #[cfg(windows)]
    {
        if let Some(dir) = non_empty_env_os("USERPROFILE") {
            return Ok(PathBuf::from(dir));
        }
        if let (Some(drive), Some(path)) =
            (non_empty_env_os("HOMEDRIVE"), non_empty_env_os("HOMEPATH"))
        {
            let mut combined = drive;
            combined.push(path);
            return Ok(PathBuf::from(combined));
        }
        if let Some(dir) = non_empty_env_os("HOME") {
            return Ok(PathBuf::from(dir));
        }
        if let Ok(user) = vaeljs_std::os::current_user()
            && let Some(dir) = user.home_dir.filter(|dir| !dir.is_empty())
        {
            return Ok(PathBuf::from(dir));
        }
        Ok(PathBuf::new())
    }

    #[cfg(not(windows))]
    {
        if let Some(dir) = std::env::var_os("HOME") {
            return Ok(PathBuf::from(dir));
        }
        #[cfg(unix)]
        {
            let uid = vaeljs_std::unix::user::euid().unwrap_or(0);
            if let Ok(Some(entry)) =
                vaeljs_std::unix::user::get_passwd(vaeljs_std::unix::user::LookupKey::Id(uid))
                && !entry.dir.is_empty()
            {
                return Ok(PathBuf::from(entry.dir));
            }
        }
        Ok(PathBuf::new())
    }
}

/// [`homedir`] resolved against an explicit environment lookup (an
/// isolate's env store) instead of the host process environment.
///
/// Scrubbing `process.env.HOME` (or a worker `env: {}` snapshot without
/// `HOME`) is respected: when the lookup has no home entry the result is
/// empty rather than falling back to the host passwd record.
#[must_use]
pub fn homedir_with_lookup(lookup: impl Fn(&str) -> Option<PathBuf>) -> PathBuf {
    #[cfg(windows)]
    {
        let non_empty = |name: &str| lookup(name).filter(|v| !v.as_os_str().is_empty());
        if let Some(dir) = non_empty("USERPROFILE") {
            return dir;
        }
        if let (Some(drive), Some(path)) = (non_empty("HOMEDRIVE"), non_empty("HOMEPATH")) {
            let mut combined = drive;
            combined.push(path);
            return combined;
        }
        if let Some(dir) = non_empty("HOME") {
            return dir;
        }
        PathBuf::new()
    }
    #[cfg(not(windows))]
    {
        lookup("HOME").unwrap_or_default()
    }
}

/// [`tmpdir`] resolved against an explicit environment lookup (an isolate's
/// env store) instead of the host process environment.
#[must_use]
pub fn tmpdir_with_lookup(lookup: impl Fn(&str) -> Option<PathBuf>) -> PathBuf {
    #[cfg(windows)]
    let names = ["TMP", "TEMP", "USERPROFILE"];
    #[cfg(not(windows))]
    let names = ["TMPDIR", "TMP", "TEMP"];
    for name in names {
        if let Some(dir) = lookup(name).filter(|v| !v.as_os_str().is_empty()) {
            return strip_one_trailing_separator(dir);
        }
    }
    #[cfg(all(not(windows), unix))]
    {
        strip_one_trailing_separator(PathBuf::from("/tmp"))
    }
    #[cfg(windows)]
    {
        // Scrubbed-env fallback (SEC-L1): derive `<SystemRoot>\Temp` from
        // the lookup itself so host TMP/USERPROFILE never leak via
        // `std::env::temp_dir()` (GetTempPathW).
        for name in ["SystemRoot", "windir"] {
            if let Some(root) = lookup(name).filter(|v| !v.as_os_str().is_empty()) {
                return strip_one_trailing_separator(root.join("Temp"));
            }
        }
        strip_one_trailing_separator(PathBuf::from(r"C:\Windows\Temp"))
    }
    #[cfg(not(any(windows, all(not(windows), unix))))]
    {
        strip_one_trailing_separator(std::env::temp_dir())
    }
}

fn non_empty_env_os(name: &str) -> Option<std::ffi::OsString> {
    let val = std::env::var_os(name)?;
    if val.is_empty() { None } else { Some(val) }
}

/// Returns the operating system's default directory for temporary files.
///
/// Follows libuv's `uv_os_tmpdir` precedence (`TMPDIR`, then `TMP`, then
/// `TEMP` on POSIX; `TMP`, `TEMP`, `USERPROFILE` on Windows; empty values
/// are skipped) and removes a single trailing separator, matching Node.js.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::os::tmpdir;
///
/// assert!(!tmpdir().as_os_str().is_empty());
/// ```
#[must_use]
pub fn tmpdir() -> PathBuf {
    #[cfg(windows)]
    let names = ["TMP", "TEMP", "USERPROFILE"];
    #[cfg(not(windows))]
    let names = ["TMPDIR", "TMP", "TEMP"];
    for name in names {
        if let Some(dir) = non_empty_env_os(name) {
            return strip_one_trailing_separator(PathBuf::from(dir));
        }
    }
    strip_one_trailing_separator(std::env::temp_dir())
}

/// Removes exactly one trailing path separator (libuv behaviour), keeping
/// a lone root separator intact.
fn strip_one_trailing_separator(path: PathBuf) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
        let bytes = path.as_os_str().as_bytes();
        if bytes.len() > 1 && bytes[bytes.len() - 1] == b'/' {
            return PathBuf::from(std::ffi::OsString::from_vec(
                bytes[..bytes.len() - 1].to_vec(),
            ));
        }
        path
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt as _;
        let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        if wide.len() > 3
            && (wide[wide.len() - 1] == u16::from(b'\\') || wide[wide.len() - 1] == u16::from(b'/'))
        {
            let trimmed: String = String::from_utf16_lossy(&wide[..wide.len() - 1]);
            return PathBuf::from(trimmed);
        }
        path
    }
    #[cfg(not(any(unix, windows)))]
    {
        path
    }
}

/// Returns the host name of the operating system.
///
/// Uses the kernel hostname query (`gethostname(2)` on Unix,
/// `GetComputerNameExW` on Windows) via `vaeljs-std`; on Linux the bounded
/// `/proc/sys/kernel/hostname` and `/etc/hostname` files are fallbacks.
/// The spoofable `HOSTNAME`/`COMPUTERNAME` environment variables are never
/// consulted, and no helper program is spawned.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::os::hostname;
///
/// let name = hostname().expect("hostname should be available");
/// assert!(!name.trim().is_empty());
/// ```
pub fn hostname() -> Result<String, NodeCoreError> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Ok(name) = vaeljs_std::os::sysinfo::hostname()
            && !name.trim().is_empty()
        {
            return Ok(name.trim().to_owned());
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(name) = read_bounded_trimmed_file("/proc/sys/kernel/hostname", 256) {
            return Ok(name);
        }
        if let Some(name) = read_bounded_trimmed_file("/etc/hostname", 256) {
            return Ok(name);
        }
    }
    Err(NodeCoreError::Unavailable {
        reason: "system hostname could not be determined",
    })
}

/// Returns the estimated number of logical CPU cores available to the process.
///
/// Uses [`std::thread::available_parallelism`], falling back to `1` if the
/// host cannot report parallelism.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::os::cpus_count;
///
/// assert!(cpus_count() >= 1);
/// ```
#[must_use]
pub fn cpus_count() -> usize {
    available_parallelism()
}

/// Returns the estimated default amount of parallelism a program should use,
/// matching Node.js `os.availableParallelism()`.
#[must_use]
pub fn available_parallelism() -> usize {
    std::thread::available_parallelism()
        .map(NonZeroUsize::get)
        .unwrap_or(1)
}

/// Returns one descriptor per logical CPU on the host (matching Node.js `os.cpus()`).
///
/// The count comes from host enumeration (`/proc/cpuinfo` + `/proc/stat`
/// on Linux, `sysctl` on macOS/FreeBSD, processor data on Windows), never
/// from CPU affinity, and cumulative per-core times are included where the
/// platform reports them. Falls back to affinity-sized `unknown` records
/// only when enumeration is unavailable.
#[must_use]
pub fn cpu_infos() -> Vec<vaeljs_std::os::sysinfo::CpuInfo> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Ok(mut infos) = vaeljs_std::os::sysinfo::cpus()
            && !infos.is_empty()
        {
            infos.truncate(4096);
            infos.sort_by_key(|info| info.logical_index);
            return infos;
        }
    }
    let count = available_parallelism().min(4096);
    (0..count)
        .map(|i| vaeljs_std::os::sysinfo::CpuInfo::zero_times("unknown".to_owned(), 0.0, i as u32))
        .collect()
}

/// Returns the platform null device path (`"/dev/null"` on Unix, `"\\\\.\\nul"` on Windows),
/// matching Node.js `os.devNull`.
#[must_use]
pub const fn dev_null() -> &'static str {
    if cfg!(windows) {
        "\\\\.\\nul"
    } else {
        "/dev/null"
    }
}

/// Returns the operating system kernel release string (matching Node.js `os.release()`).
///
/// On Linux reads the bounded `/proc/sys/kernel/osrelease` file first;
/// elsewhere (and as a fallback everywhere) uses `uname(2)` /
/// `RtlGetVersion` via `vaeljs-std`. No helper program is spawned.
#[must_use]
pub fn release() -> String {
    #[cfg(target_os = "linux")]
    {
        if let Some(rel) = read_bounded_trimmed_file("/proc/sys/kernel/osrelease", 256) {
            return rel;
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Ok(rel) = vaeljs_std::os::sysinfo::kernel_release() {
            let trimmed = rel.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
    }
    String::new()
}

/// Returns the operating system kernel version string (matching Node.js `os.version()`).
///
/// Uses the `uname` version field on Unix and the release string on
/// Windows; falls back to [`release`] when unavailable.
#[must_use]
pub fn version() -> String {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Ok(ver) = vaeljs_std::os::sysinfo::kernel_version() {
            let trimmed = ver.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
    }
    release()
}

/// Returns total physical memory in bytes (matching Node.js `os.totalmem()`),
/// or `0` when the value cannot be determined.
#[must_use]
pub fn totalmem() -> u64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Ok(memory) = vaeljs_std::os::sysinfo::memory() {
            return memory.total_bytes;
        }
    }
    0
}

/// Returns free physical memory in bytes (matching Node.js `os.freemem()`),
/// or `0` when the value cannot be determined.
#[must_use]
pub fn freemem() -> u64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Ok(memory) = vaeljs_std::os::sysinfo::memory() {
            return memory.free_bytes;
        }
    }
    0
}

/// Returns system uptime in seconds (matching Node.js `os.uptime()`),
/// or `0` when the value cannot be determined.
#[must_use]
pub fn uptime() -> f64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Ok(secs) = vaeljs_std::os::sysinfo::uptime() {
            return secs;
        }
    }
    0.0
}

/// Returns the 1-, 5-, and 15-minute load averages (matching Node.js
/// `os.loadavg()`), or `[0.0, 0.0, 0.0]` when unavailable.
#[must_use]
pub fn loadavg() -> [f64; 3] {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Ok(avg) = vaeljs_std::os::sysinfo::loadavg() {
            return avg;
        }
    }
    [0.0, 0.0, 0.0]
}

/// Maps a priority-query OS error: Windows `OpenProcess` on a nonexistent
/// pid surfaces `ERROR_INVALID_PARAMETER` (87), which libuv/Node report as
/// ESRCH, so it becomes [`NodeCoreError::NotFound`] carrying the ESRCH
/// errno (`3`) the JS layer translates to `ERR_SYSTEM_ERROR`.
fn map_priority_system_error(context: &'static str, source: std::io::Error) -> NodeCoreError {
    #[cfg(windows)]
    if source.raw_os_error() == Some(87) {
        return NodeCoreError::NotFound {
            source: std::io::Error::from_raw_os_error(3),
        };
    }
    NodeCoreError::Io { context, source }
}

/// Returns the scheduling priority of `pid` (`0` = current process),
/// matching Node.js `os.getPriority()`.
///
/// # Errors
///
/// Returns [`NodeCoreError::Io`] carrying the OS error (for example
/// `ESRCH` for an unknown pid) when the query fails.
pub fn get_priority(pid: i32) -> Result<i32, NodeCoreError> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        vaeljs_std::os::sysinfo::get_priority(pid).map_err(|err| match err {
            vaeljs_std::os::sysinfo::SysInfoError::System(source) => {
                map_priority_system_error("get process priority", source)
            }
            vaeljs_std::os::sysinfo::SysInfoError::Unsupported => NodeCoreError::Unavailable {
                reason: "os.getPriority is not supported on this platform",
            },
            other => NodeCoreError::Io {
                context: "get process priority",
                source: std::io::Error::other(other.to_string()),
            },
        })
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = pid;
        Err(NodeCoreError::Unavailable {
            reason: "os.getPriority is not supported on this platform",
        })
    }
}

/// Sets the scheduling priority of `pid` (`0` = current process),
/// matching Node.js `os.setPriority()`.
///
/// # Errors
///
/// Returns [`NodeCoreError::Io`] carrying the OS error when the call fails.
pub fn set_priority(pid: i32, priority: i32) -> Result<(), NodeCoreError> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        vaeljs_std::os::sysinfo::set_priority(pid, priority).map_err(|err| match err {
            vaeljs_std::os::sysinfo::SysInfoError::System(source) => {
                map_priority_system_error("set process priority", source)
            }
            vaeljs_std::os::sysinfo::SysInfoError::Unsupported => NodeCoreError::Unavailable {
                reason: "os.setPriority is not supported on this platform",
            },
            other => NodeCoreError::Io {
                context: "set process priority",
                source: std::io::Error::other(other.to_string()),
            },
        })
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (pid, priority);
        Err(NodeCoreError::Unavailable {
            reason: "os.setPriority is not supported on this platform",
        })
    }
}

#[cfg(target_os = "linux")]
fn read_bounded_trimmed_file(path: &str, max_bytes: u64) -> Option<String> {
    use std::io::Read as _;
    let file = std::fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(max_bytes).read_to_end(&mut buf).ok()?;
    let text = String::from_utf8(buf).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

/// Returns the CPU endianness as `"LE"` or `"BE"`, matching `node:os`.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::os::endianness;
///
/// assert!(matches!(endianness(), "LE" | "BE"));
/// ```
#[must_use]
pub const fn endianness() -> &'static str {
    if cfg!(target_endian = "big") {
        "BE"
    } else {
        "LE"
    }
}

/// Returns the Node.js OS type string (`"Linux"`, `"Darwin"`, `"Windows_NT"`, etc.).
///
/// # Example
///
/// ```
/// use vaeljs_node_core::os::os_type;
///
/// assert!(!os_type().is_empty());
/// ```
#[must_use]
pub const fn os_type() -> &'static str {
    map_os_type(std::env::consts::OS)
}

#[must_use]
const fn map_os_type(rust_os: &'static str) -> &'static str {
    match rust_os.as_bytes() {
        b"linux" => "Linux",
        b"macos" => "Darwin",
        b"windows" => "Windows_NT",
        b"freebsd" => "FreeBSD",
        b"openbsd" => "OpenBSD",
        b"netbsd" => "NetBSD",
        b"solaris" | b"illumos" | b"sunos" => "SunOS",
        b"aix" => "AIX",
        _ => rust_os,
    }
}

/// Returns the machine type string (`"x86_64"`, `"arm64"`, etc.), matching `os.machine()`.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::os::machine;
///
/// assert!(!machine().is_empty());
/// ```
#[must_use]
pub const fn machine() -> &'static str {
    map_machine(std::env::consts::ARCH, cfg!(target_endian = "little"))
}

#[must_use]
const fn map_machine(rust_arch: &'static str, little_endian: bool) -> &'static str {
    match rust_arch.as_bytes() {
        b"x86_64" => "x86_64",
        b"aarch64" => "arm64",
        b"x86" => "i686",
        b"arm" => "arm",
        b"powerpc64" => {
            if little_endian {
                "ppc64le"
            } else {
                "ppc64"
            }
        }
        b"riscv64" => "riscv64",
        b"s390x" => "s390x",
        b"loongarch64" => "loongarch64",
        b"mips" => "mips",
        b"mips64" => "mips64",
        _ => rust_arch,
    }
}

/// Widens a POSIX id to the numeric field of [`UserInfo`].
///
/// `None` (Windows, or a platform with no POSIX id) becomes `-1`. A present
/// `u32` is converted with [`i64::from`] so ids above [`i32::MAX`] stay exact
/// instead of saturating at `i32::MAX`.
fn posix_id_to_js(id: Option<u32>) -> i64 {
    id.map_or(-1, i64::from)
}

/// Current user record returned by [`user_info`], matching `os.userInfo()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserInfo {
    /// Numeric user id, or `-1` when the platform has no POSIX uid.
    ///
    /// Unix ids are the full `u32` widened to `i64`, including values above
    /// `i32::MAX`.
    pub uid: i64,
    /// Numeric primary group id, or `-1` when the platform has no POSIX gid.
    ///
    /// Unix ids are the full `u32` widened to `i64`, including values above
    /// `i32::MAX`.
    pub gid: i64,
    /// Login or account name.
    pub username: String,
    /// Home directory path.
    pub homedir: String,
    /// Login shell path, or `None` when the platform does not provide one.
    pub shell: Option<String>,
}

/// One address on a network interface, matching a `os.networkInterfaces()` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkInterface {
    /// Interface name such as `"lo"` or `"eth0"`.
    pub name: String,
    /// Formatted IP address.
    pub address: String,
    /// Formatted subnet mask.
    pub netmask: String,
    /// `"IPv4"` or `"IPv6"`.
    pub family: &'static str,
    /// Lowercase colon-separated MAC address.
    pub mac: String,
    /// `true` for loopback interfaces.
    pub internal: bool,
    /// CIDR notation when a prefix is known.
    pub cidr: Option<String>,
    /// IPv6 scope id, or `None` for IPv4.
    pub scope_id: Option<u32>,
}

/// Returns the current user, matching Node.js `os.userInfo()`.
///
/// On `wasm32` this returns [`NodeCoreError::Unavailable`]. Callers map that to
/// `ERR_UNSUPPORTED`. The implementation delegates to `vaeljs-std`'s safe
/// `vael:os/user` helper and does not use `unsafe`.
///
/// # Errors
///
/// Returns [`NodeCoreError::Unavailable`] when the platform cannot identify the
/// current user or this target is `wasm32`.
pub fn user_info() -> Result<UserInfo, NodeCoreError> {
    #[cfg(any(target_arch = "wasm32", not(any(unix, target_os = "windows"))))]
    {
        Err(NodeCoreError::Unavailable {
            reason: "os.userInfo is not supported on this platform",
        })
    }
    #[cfg(all(not(target_arch = "wasm32"), any(unix, target_os = "windows")))]
    {
        // Fast path on Unix: a single passwd lookup (Node never resolves
        // the primary group), so a broken NSS group backend cannot fail
        // or slow down `os.userInfo()` (NOS-08).
        #[cfg(unix)]
        if let Some(info) = unix_user_info_fast_path() {
            return Ok(info);
        }
        let user = vaeljs_std::os::current_user().map_err(|_| NodeCoreError::Unavailable {
            reason: "current user information is unavailable",
        })?;
        let homedir = match user.home_dir.filter(|dir| !dir.is_empty()) {
            Some(dir) => dir,
            None => homedir()
                .ok()
                .and_then(|path| path.into_os_string().into_string().ok())
                .filter(|dir| !dir.is_empty())
                .ok_or(NodeCoreError::Unavailable {
                    reason: "current user home directory is unavailable",
                })?,
        };
        if user.username.is_empty() {
            return Err(NodeCoreError::Unavailable {
                reason: "current user name is unavailable",
            });
        }
        Ok(UserInfo {
            uid: posix_id_to_js(user.uid),
            gid: posix_id_to_js(user.gid),
            username: user.username,
            homedir,
            shell: user.shell.filter(|shell| !shell.is_empty()),
        })
    }
}

/// Unix fast path for [`user_info`]: one `getpwuid_r` lookup for the
/// effective user, with no group resolution.
#[cfg(unix)]
fn unix_user_info_fast_path() -> Option<UserInfo> {
    let uid = vaeljs_std::unix::user::euid().ok()?;
    let entry =
        vaeljs_std::unix::user::get_passwd(vaeljs_std::unix::user::LookupKey::Id(uid)).ok()??;
    if entry.name.is_empty() {
        return None;
    }
    let homedir = if entry.dir.is_empty() {
        homedir()
            .ok()
            .and_then(|path| path.into_os_string().into_string().ok())
            .filter(|dir| !dir.is_empty())?
    } else {
        entry.dir
    };
    Some(UserInfo {
        uid: posix_id_to_js(Some(entry.uid)),
        gid: posix_id_to_js(Some(entry.gid)),
        username: entry.name,
        homedir,
        shell: if entry.shell.is_empty() {
            None
        } else {
            Some(entry.shell)
        },
    })
}

/// Returns network interface addresses, matching Node.js `os.networkInterfaces()`.
///
/// On `wasm32` this returns [`NodeCoreError::Unavailable`]. The implementation
/// delegates to `vaeljs-std`'s safe `vael:os/sysinfo` helper and does not use
/// `unsafe` in this crate.
///
/// # Errors
///
/// Returns [`NodeCoreError::Unavailable`] when interface enumeration fails or
/// this target is `wasm32`.
pub fn network_interfaces() -> Result<Vec<NetworkInterface>, NodeCoreError> {
    let grouped = network_interfaces_grouped()?;
    let mut out = Vec::new();
    for (_, infos) in grouped {
        out.extend(infos);
    }
    Ok(out)
}

/// Returns network interfaces grouped by name in host enumeration order,
/// matching Node.js `os.networkInterfaces()` key order (NOS-15).
///
/// # Errors
///
/// Returns [`NodeCoreError::Unavailable`] when interface enumeration fails or
/// this target is `wasm32`.
pub fn network_interfaces_grouped() -> Result<Vec<(String, Vec<NetworkInterface>)>, NodeCoreError> {
    #[cfg(any(target_arch = "wasm32", not(any(unix, target_os = "windows"))))]
    {
        Err(NodeCoreError::Unavailable {
            reason: "os.networkInterfaces is not supported on this platform",
        })
    }
    #[cfg(all(not(target_arch = "wasm32"), any(unix, target_os = "windows")))]
    {
        let groups = vaeljs_std::os::sysinfo::network_interfaces_ordered().map_err(|_| {
            NodeCoreError::Unavailable {
                reason: "network interface enumeration is unavailable",
            }
        })?;
        Ok(groups
            .into_iter()
            .map(|(name, infos)| {
                (
                    name.clone(),
                    infos
                        .into_iter()
                        .map(|info| NetworkInterface {
                            name: name.clone(),
                            address: info.address,
                            netmask: info.netmask,
                            family: info.family.as_str(),
                            mac: info.mac,
                            internal: info.internal,
                            cidr: info.cidr,
                            scope_id: info.scope_id,
                        })
                        .collect(),
                )
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_ids_above_i32_max_map_to_i64_without_saturation() {
        assert_eq!(posix_id_to_js(None), -1);
        assert_eq!(posix_id_to_js(Some(0)), 0);
        assert_eq!(posix_id_to_js(Some(i32::MAX as u32)), i64::from(i32::MAX));
        let above = u32::MAX - 1;
        assert!(above > i32::MAX as u32);
        assert_eq!(posix_id_to_js(Some(above)), i64::from(above));
        assert_ne!(posix_id_to_js(Some(above)), i64::from(i32::MAX));
        assert_eq!(posix_id_to_js(Some(u32::MAX)), i64::from(u32::MAX));
    }

    #[test]
    fn maps_node_platform_and_arch_conventions() {
        assert_eq!(map_platform("linux"), "linux");
        assert_eq!(map_platform("macos"), "darwin");
        assert_eq!(map_platform("windows"), "win32");

        assert_eq!(map_arch("x86_64"), "x64");
        assert_eq!(map_arch("aarch64"), "arm64");
        assert_eq!(map_arch("x86"), "ia32");

        assert_eq!(map_os_type("linux"), "Linux");
        assert_eq!(map_os_type("macos"), "Darwin");
        assert_eq!(map_os_type("windows"), "Windows_NT");

        assert_eq!(map_machine("x86_64", true), "x86_64");
        assert_eq!(map_machine("aarch64", true), "arm64");
        assert_eq!(map_machine("powerpc64", true), "ppc64le");
        assert_eq!(map_machine("powerpc64", false), "ppc64");
    }

    #[test]
    fn host_queries_return_sensible_values() {
        assert!(!platform().is_empty());
        assert!(!arch().is_empty());
        assert!(matches!(eol(), "\n" | "\r\n"));
        assert!(cpus_count() >= 1);
        assert!(matches!(endianness(), "LE" | "BE"));
        assert!(!os_type().is_empty());
        assert!(!machine().is_empty());
        assert!(!tmpdir().as_os_str().is_empty());
        assert!(!hostname().unwrap().is_empty());
        assert!(available_parallelism() >= 1);
        assert!(!release().is_empty());
        if cfg!(windows) {
            assert_eq!(dev_null(), "\\\\.\\nul");
        } else {
            assert_eq!(dev_null(), "/dev/null");
        }
    }

    #[test]
    fn tmpdir_strips_exactly_one_trailing_separator() {
        #[cfg(unix)]
        {
            assert_eq!(
                strip_one_trailing_separator(PathBuf::from("/tmp/foo//")),
                PathBuf::from("/tmp/foo/")
            );
            assert_eq!(
                strip_one_trailing_separator(PathBuf::from("/tmp/foo/")),
                PathBuf::from("/tmp/foo")
            );
            assert_eq!(
                strip_one_trailing_separator(PathBuf::from("/")),
                PathBuf::from("/")
            );
        }
    }

    #[test]
    fn memory_and_uptime_queries_are_sane_off_wasm() {
        if cfg!(target_arch = "wasm32") {
            return;
        }
        assert!(totalmem() > 0);
        assert!(freemem() > 0);
        assert!(uptime() >= 0.0);
        assert_eq!(loadavg().len(), 3);
        assert!(loadavg().iter().all(|v| *v >= 0.0));
        assert!(get_priority(0).is_ok());
    }

    #[test]
    fn user_info_and_network_interfaces_are_available_off_wasm() {
        if cfg!(any(
            target_arch = "wasm32",
            not(any(unix, target_os = "windows"))
        )) {
            assert!(user_info().is_err());
            assert!(network_interfaces().is_err());
            return;
        }
        let user = user_info().expect("user info");
        assert!(!user.username.is_empty());
        assert!(!user.homedir.is_empty());
        let ifaces = network_interfaces().expect("network interfaces");
        assert!(ifaces.iter().any(|iface| !iface.address.is_empty()));
    }
}
