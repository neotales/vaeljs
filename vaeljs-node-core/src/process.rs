//! Current process state helpers backing `node:process`.
//!
//! All operations avoid `unsafe` code and handle non-UTF-8 environment variables
//! gracefully without panicking.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Instant, SystemTime};

use crate::error::{NodeCoreError, map_io_error};

static HRTIME_EPOCH: OnceLock<(Instant, SystemTime)> = OnceLock::new();

fn hrtime_epoch() -> (Instant, SystemTime) {
    *HRTIME_EPOCH.get_or_init(|| (Instant::now(), SystemTime::now()))
}

fn map_unix_error(context: &'static str, err: vaeljs_std::unix::UnixError) -> NodeCoreError {
    use vaeljs_std::unix::UnixError;
    match err {
        UnixError::UnsupportedPlatform => NodeCoreError::Unavailable {
            reason: "process identity query is not supported on this platform",
        },
        UnixError::InvalidInput(_) => NodeCoreError::InvalidInput {
            reason: "process identity query argument was rejected",
        },
        UnixError::NotFound => NodeCoreError::Unavailable {
            reason: "process identity query returned no result",
        },
        UnixError::PermissionDenied(source) => NodeCoreError::PermissionDenied { source },
        UnixError::LimitExceeded => NodeCoreError::Unavailable {
            reason: "process identity query exceeded safety limits",
        },
        UnixError::System(source) => NodeCoreError::Io { context, source },
        _ => NodeCoreError::Unavailable {
            reason: "process identity query failed",
        },
    }
}

/// Returns the current working directory of the process.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::process::cwd;
///
/// let dir = cwd().unwrap();
/// assert!(dir.is_absolute());
/// ```
pub fn cwd() -> Result<PathBuf, NodeCoreError> {
    std::env::current_dir().map_err(|err| map_io_error("get current working directory", err))
}

/// Changes the current working directory of the process.
///
/// Rejects empty paths and paths containing NUL bytes before delegating to
/// [`std::env::set_current_dir`].
///
/// # Example
///
/// ```
/// use vaeljs_node_core::process::{chdir, cwd};
///
/// let original = cwd().unwrap();
/// chdir(&original).unwrap();
/// assert_eq!(cwd().unwrap(), original);
/// ```
pub fn chdir(path: impl AsRef<Path>) -> Result<(), NodeCoreError> {
    let path = path.as_ref();
    let os = path.as_os_str();
    if os.is_empty() {
        return Err(NodeCoreError::InvalidPath {
            reason: "directory path must not be empty",
        });
    }
    if os.as_encoded_bytes().contains(&0) {
        return Err(NodeCoreError::InvalidPath {
            reason: "directory path must not contain a NUL byte",
        });
    }
    std::env::set_current_dir(path).map_err(|err| map_io_error("change working directory", err))
}

/// Returns a deterministic snapshot of environment `(key, value)` pairs.
///
/// Uses [`std::env::vars_os`]. Keys that are not valid UTF-8 are skipped;
/// values are decoded lossily (U+FFFD replacement), matching Node.js.
/// Empty keys, keys containing `=` or NUL (including Windows drive
/// pseudo-entries), and values containing NUL are skipped. Entries are
/// then sorted by key and value.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::process::env_entries;
///
/// let entries = env_entries();
/// assert!(entries.windows(2).all(|w| w[0].0 <= w[1].0));
/// ```
#[must_use]
pub fn env_entries() -> Vec<(String, String)> {
    normalize_env_entries(std::env::vars_os())
}

fn normalize_env_entries(
    iter: impl IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> Vec<(String, String)> {
    let mut entries: Vec<(String, String)> = iter
        .into_iter()
        .filter_map(|(k, v)| {
            let key = k.into_string().ok()?;
            let value = v.to_string_lossy().into_owned();
            Some((key, value))
        })
        .filter(|(k, v)| {
            !k.is_empty() && !k.contains('=') && !k.contains('\0') && !v.contains('\0')
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    entries
}

/// Looks up a single environment variable by `key`.
///
/// Rejects empty keys and keys containing `=` or NUL bytes with
/// [`NodeCoreError::InvalidInput`]. Returns `Ok(None)` if unset; values
/// are decoded lossily (U+FFFD replacement), matching Node.js.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::process::env_get;
///
/// let missing = env_get("VAELJS_NODE_CORE_DEFINITELY_UNSET_VAR_12345").unwrap();
/// assert_eq!(missing, None);
/// ```
pub fn env_get(key: &str) -> Result<Option<String>, NodeCoreError> {
    if key.is_empty() {
        return Err(NodeCoreError::InvalidInput {
            reason: "environment variable key must not be empty",
        });
    }
    if key.contains('\0') || key.contains('=') {
        return Err(NodeCoreError::InvalidInput {
            reason: "environment variable key must not contain '=' or NUL",
        });
    }
    match std::env::var_os(key) {
        None => Ok(None),
        Some(val) => Ok(Some(val.to_string_lossy().into_owned())),
    }
}

/// Returns whether the host provides POSIX user and group identity queries.
///
/// This is `true` only on Unix targets where `getuid`/`geteuid`/`getgid`/
/// `getegid`/`getgroups` are actually available. It is `false` on Windows and
/// on `wasm32`, so callers can omit the corresponding `process` properties
/// instead of exposing functions that return `undefined`.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::process::identity_available;
///
/// #[cfg(unix)]
/// assert!(identity_available());
/// ```
#[must_use]
pub fn identity_available() -> bool {
    vaeljs_std::unix::user::is_available()
}

/// Returns the real user ID of the current process on Unix.
///
/// Returns `None` on non-Unix targets (matching Node.js, where
/// `process.getuid` is unavailable on Windows).
///
/// # Example
///
/// ```
/// use vaeljs_node_core::process::uid;
///
/// #[cfg(unix)]
/// assert!(uid().is_some());
/// ```
#[must_use]
pub fn uid() -> Option<u32> {
    vaeljs_std::unix::user::uid().ok()
}

/// Returns the effective user ID of the current process on Unix.
///
/// Returns `None` on non-Unix targets.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::process::euid;
///
/// #[cfg(unix)]
/// assert!(euid().is_some());
/// ```
#[must_use]
pub fn euid() -> Option<u32> {
    vaeljs_std::unix::user::euid().ok()
}

/// Returns the real group ID of the current process on Unix.
///
/// Returns `None` on non-Unix targets.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::process::gid;
///
/// #[cfg(unix)]
/// assert!(gid().is_some());
/// ```
#[must_use]
pub fn gid() -> Option<u32> {
    vaeljs_std::unix::user::gid().ok()
}

/// Returns the effective group ID of the current process on Unix.
///
/// Returns `None` on non-Unix targets.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::process::egid;
///
/// #[cfg(unix)]
/// assert!(egid().is_some());
/// ```
#[must_use]
pub fn egid() -> Option<u32> {
    vaeljs_std::unix::user::egid().ok()
}

/// Returns the supplementary group IDs of the current process on Unix,
/// including the effective group ID (matching Node.js `process.getgroups()`).
///
/// # Errors
///
/// Returns a [`NodeCoreError`] when the OS group query fails, or
/// [`NodeCoreError::Unavailable`] on non-Unix targets.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::process::{egid, groups};
///
/// #[cfg(unix)]
/// {
///     let groups = groups().unwrap();
///     let egid = egid().unwrap();
///     assert!(groups.contains(&egid));
/// }
/// ```
pub fn groups() -> Result<Vec<u32>, NodeCoreError> {
    let mut groups = vaeljs_std::unix::user::groups()
        .map_err(|err| map_unix_error("query supplementary groups", err))?;
    let egid = vaeljs_std::unix::user::egid()
        .map_err(|err| map_unix_error("query effective group ID", err))?;
    if !groups.contains(&egid) {
        groups.push(egid);
    }
    Ok(groups)
}

/// Returns the operating-system process identifier of the current process.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::process::pid;
///
/// assert!(pid() > 0);
/// ```
#[must_use]
pub fn pid() -> u32 {
    std::process::id()
}

/// Returns the parent process identifier (`process.ppid`).
///
/// On Windows the parent is resolved through the process snapshot;
/// `0` is returned on platforms where it cannot be determined (matching
/// Node.js reporting `0` instead of throwing).
#[must_use]
pub fn ppid() -> u32 {
    #[cfg(unix)]
    {
        vaeljs_std::unix::user::ppid().unwrap_or(0)
    }
    #[cfg(windows)]
    {
        vaeljs_std::os::proc::current()
            .ok()
            .and_then(|info| info.ppid)
            .unwrap_or(0)
    }
    #[cfg(not(any(unix, windows)))]
    {
        0
    }
}

/// Reads or updates the process file mode creation mask (`process.umask`).
///
/// With `mask = None` reads the current mask; with `Some(mask)` sets it
/// (only permission bits, `mask & !0o777` is the caller's responsibility
/// to strip — values above `0o777` are rejected) and returns the previous
/// mask. Windows has no OS umask, so a process-wide virtual mask (default
/// `0`) is stored atomically, matching Node.js `process.umask()` semantics
/// there.
///
/// # Errors
///
/// Returns [`NodeCoreError::InvalidInput`] for masks with bits outside
/// `0o777`.
pub fn umask(mask: Option<u32>) -> Result<u32, NodeCoreError> {
    umask_for_role(false, mask)
}

/// Virtual Windows umask store (Windows has no OS file-mode mask). The
/// default is `0`, matching Node.js on Windows.
#[cfg(not(unix))]
static VIRTUAL_UMASK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Like [`umask`], but threads the caller's worker role through so a worker
/// read never transiently mutates the process umask on platforms without a
/// read-only probe (macOS).
///
/// # Errors
///
/// See [`umask`].
pub fn umask_for_role(is_worker: bool, mask: Option<u32>) -> Result<u32, NodeCoreError> {
    #[cfg(unix)]
    {
        vaeljs_std::unix::user::umask_for_role(is_worker, mask)
            .map_err(|err| map_unix_error("query umask", err))
    }
    #[cfg(not(unix))]
    {
        if is_worker && mask.is_some() {
            return Err(NodeCoreError::PermissionDenied {
                source: std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "workers cannot change the process umask",
                ),
            });
        }
        if let Some(m) = mask
            && (m & !0o777) != 0
        {
            return Err(NodeCoreError::InvalidInput {
                reason: "umask must only contain permission bits (0o000..=0o777)",
            });
        }
        match mask {
            Some(m) => Ok(VIRTUAL_UMASK.swap(m & 0o777, std::sync::atomic::Ordering::AcqRel)),
            None => Ok(VIRTUAL_UMASK.load(std::sync::atomic::Ordering::Acquire)),
        }
    }
}

/// Sends `signal` (a platform signal number) to `pid_or_pgid` (`process.kill`).
///
/// `pid` may be `0` (the caller's process group), a positive pid, or a
/// negative process-group id; `-1` broadcasts to every process the caller
/// may signal, matching Node.js/libuv semantics. Signal `0` probes for
/// process existence.
///
/// # Errors
///
/// Returns [`NodeCoreError::NotFound`] (`ESRCH`) for an unknown pid,
/// [`NodeCoreError::PermissionDenied`] (`EPERM`) when signaling is not
/// permitted, and [`NodeCoreError::Io`] for other OS failures.
pub fn kill(pid_or_pgid: i32, signal: i32) -> Result<(), NodeCoreError> {
    #[cfg(unix)]
    {
        let options = vaeljs_std::unix::signals::KillOptions {
            allow_broadcast: true,
            allow_process_group: true,
            allow_self_uncatchable: true,
        };
        vaeljs_std::unix::signals::kill_number(pid_or_pgid, signal, options).map_err(
            |err| match err {
                vaeljs_std::unix::UnixError::NotFound => NodeCoreError::NotFound {
                    source: std::io::Error::from_raw_os_error(3),
                },
                other => map_unix_error("send signal", other),
            },
        )
    }
    #[cfg(windows)]
    {
        kill_windows(pid_or_pgid, signal)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (pid_or_pgid, signal);
        Err(NodeCoreError::Unavailable {
            reason: "process.kill is not supported on this platform",
        })
    }
}

#[cfg(windows)]
fn kill_windows(pid_or_pgid: i32, signal: i32) -> Result<(), NodeCoreError> {
    use vaeljs_std::os::signals::{Signal, SignalSendTarget};
    if pid_or_pgid <= 0 {
        return Err(NodeCoreError::InvalidInput {
            reason: "pid must be a positive process identifier on Windows",
        });
    }
    let target = match signal {
        0 => SignalSendTarget::Number(0),
        2 => SignalSendTarget::Signal(Signal::SigInt),
        9 => SignalSendTarget::Signal(Signal::SigKill),
        15 => SignalSendTarget::Signal(Signal::SigTerm),
        21 => SignalSendTarget::Signal(Signal::SigBreak),
        _ => {
            return Err(NodeCoreError::InvalidInput {
                reason: "unknown signal",
            });
        }
    };
    vaeljs_std::os::signals::send(pid_or_pgid as u32, target).map_err(|err| match err {
        // Windows `OpenProcess` on a nonexistent pid fails with
        // `ERROR_INVALID_PARAMETER` (87); libuv/Node report that as ESRCH.
        vaeljs_std::os::signals::SignalError::System(source)
            if source.raw_os_error() == Some(87) =>
        {
            NodeCoreError::NotFound {
                source: std::io::Error::from_raw_os_error(3),
            }
        }
        vaeljs_std::os::signals::SignalError::System(source) => map_io_error("send signal", source),
        vaeljs_std::os::signals::SignalError::OutOfRange(reason) => NodeCoreError::Io {
            context: "send signal",
            source: std::io::Error::new(std::io::ErrorKind::InvalidInput, reason),
        },
        other => NodeCoreError::Io {
            context: "send signal",
            source: std::io::Error::other(other.to_string()),
        },
    })
}

/// Sets the real user ID (`process.setuid` numeric form).
///
/// # Errors
///
/// Returns the OS error (`EPERM` when the caller may not change ids).
pub fn setuid(uid: u32) -> Result<(), NodeCoreError> {
    #[cfg(unix)]
    {
        vaeljs_std::unix::user::setuid(uid).map_err(|err| map_unix_error("setuid", err))
    }
    #[cfg(not(unix))]
    {
        let _ = uid;
        Err(NodeCoreError::Unavailable {
            reason: "process.setuid is not available on this platform",
        })
    }
}

/// Sets the effective user ID (`process.seteuid`).
///
/// # Errors
///
/// See [`setuid`].
pub fn seteuid(uid: u32) -> Result<(), NodeCoreError> {
    #[cfg(unix)]
    {
        vaeljs_std::unix::user::seteuid(uid).map_err(|err| map_unix_error("seteuid", err))
    }
    #[cfg(not(unix))]
    {
        let _ = uid;
        Err(NodeCoreError::Unavailable {
            reason: "process.seteuid is not available on this platform",
        })
    }
}

/// Sets the real group ID (`process.setgid` numeric form).
///
/// # Errors
///
/// See [`setuid`].
pub fn setgid(gid: u32) -> Result<(), NodeCoreError> {
    #[cfg(unix)]
    {
        vaeljs_std::unix::user::setgid(gid).map_err(|err| map_unix_error("setgid", err))
    }
    #[cfg(not(unix))]
    {
        let _ = gid;
        Err(NodeCoreError::Unavailable {
            reason: "process.setgid is not available on this platform",
        })
    }
}

/// Sets the effective group ID (`process.setegid`).
///
/// # Errors
///
/// See [`setuid`].
pub fn setegid(gid: u32) -> Result<(), NodeCoreError> {
    #[cfg(unix)]
    {
        vaeljs_std::unix::user::setegid(gid).map_err(|err| map_unix_error("setegid", err))
    }
    #[cfg(not(unix))]
    {
        let _ = gid;
        Err(NodeCoreError::Unavailable {
            reason: "process.setegid is not available on this platform",
        })
    }
}

/// Sets the supplementary group IDs (`process.setgroups`).
///
/// # Errors
///
/// See [`setuid`].
pub fn setgroups(groups: &[u32]) -> Result<(), NodeCoreError> {
    #[cfg(unix)]
    {
        vaeljs_std::unix::user::setgroups(groups).map_err(|err| map_unix_error("setgroups", err))
    }
    #[cfg(not(unix))]
    {
        let _ = groups;
        Err(NodeCoreError::Unavailable {
            reason: "process.setgroups is not available on this platform",
        })
    }
}

/// Initializes supplementary groups for `user` (`process.initgroups`).
///
/// # Errors
///
/// See [`setuid`].
pub fn initgroups(user: &str, gid: u32) -> Result<(), NodeCoreError> {
    #[cfg(unix)]
    {
        vaeljs_std::unix::user::initgroups(user, gid)
            .map_err(|err| map_unix_error("initgroups", err))
    }
    #[cfg(not(unix))]
    {
        let _ = (user, gid);
        Err(NodeCoreError::Unavailable {
            reason: "process.initgroups is not available on this platform",
        })
    }
}

/// Sets the real user ID by account name (`process.setuid` string form).
///
/// # Errors
///
/// Returns [`NodeCoreError::NotFound`] when no such user exists.
pub fn setuid_by_name(name: &str) -> Result<(), NodeCoreError> {
    #[cfg(unix)]
    {
        vaeljs_std::unix::user::setuid_by_name(name).map_err(|err| map_unix_error("setuid", err))
    }
    #[cfg(not(unix))]
    {
        let _ = name;
        Err(NodeCoreError::Unavailable {
            reason: "process.setuid is not available on this platform",
        })
    }
}

/// Sets the real group ID by group name (`process.setgid` string form).
///
/// # Errors
///
/// Returns [`NodeCoreError::NotFound`] when no such group exists.
pub fn setgid_by_name(name: &str) -> Result<(), NodeCoreError> {
    #[cfg(unix)]
    {
        vaeljs_std::unix::user::setgid_by_name(name).map_err(|err| map_unix_error("setgid", err))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = name;
        Err(NodeCoreError::Unavailable {
            reason: "process.setgid is not available on this platform",
        })
    }
    #[cfg(windows)]
    {
        let _ = name;
        Err(NodeCoreError::Unavailable {
            reason: "process.setgid is not available on this platform",
        })
    }
}

/// Per-process resource usage, mirroring Node.js `process.resourceUsage()`.
///
/// `max_rss` is in Node.js units (kilobytes on Linux, bytes elsewhere).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProcessResourceUsage {
    /// User CPU time in microseconds.
    pub user_cpu_time_us: u64,
    /// System CPU time in microseconds.
    pub system_cpu_time_us: u64,
    /// Maximum resident set size (Node units).
    pub max_rss: u64,
    /// Shared memory size.
    pub shared_memory_size: u64,
    /// Unshared data size.
    pub unshared_data_size: u64,
    /// Unshared stack size.
    pub unshared_stack_size: u64,
    /// Minor page faults.
    pub minor_page_faults: u64,
    /// Major page faults.
    pub major_page_faults: u64,
    /// Swap-out count.
    pub swapped_out: u64,
    /// Block input operations.
    pub fs_read: u64,
    /// Block output operations.
    pub fs_write: u64,
    /// IPC messages sent.
    pub ipc_sent: u64,
    /// IPC messages received.
    pub ipc_received: u64,
    /// Signals received.
    pub signals_count: u64,
    /// Voluntary context switches.
    pub voluntary_context_switches: u64,
    /// Involuntary context switches.
    pub involuntary_context_switches: u64,
}

/// Returns this process's resource usage (`process.resourceUsage()`),
/// with zeroed fields on platforms that cannot report them.
#[must_use]
#[cfg_attr(target_os = "windows", allow(unreachable_code))]
pub fn resource_usage() -> ProcessResourceUsage {
    #[cfg(unix)]
    {
        if let Ok(usage) = vaeljs_std::unix::user::resource_usage() {
            return ProcessResourceUsage {
                user_cpu_time_us: usage.user_cpu_time_us,
                system_cpu_time_us: usage.system_cpu_time_us,
                max_rss: usage.max_rss,
                shared_memory_size: usage.shared_memory_size,
                unshared_data_size: usage.unshared_data_size,
                unshared_stack_size: usage.unshared_stack_size,
                minor_page_faults: usage.minor_page_faults,
                major_page_faults: usage.major_page_faults,
                swapped_out: usage.swapped_out,
                fs_read: usage.fs_read,
                fs_write: usage.fs_write,
                ipc_sent: usage.ipc_sent,
                ipc_received: usage.ipc_received,
                signals_count: usage.signals_count,
                voluntary_context_switches: usage.voluntary_context_switches,
                involuntary_context_switches: usage.involuntary_context_switches,
            };
        }
    }
    #[cfg(windows)]
    {
        let (user_us, system_us) = vaeljs_std::os::sysinfo::process_cpu_times().unwrap_or_default();
        let (_, peak) = vaeljs_std::os::sysinfo::process_memory_bytes().unwrap_or_default();
        return ProcessResourceUsage {
            user_cpu_time_us: user_us,
            system_cpu_time_us: system_us,
            max_rss: peak,
            ..ProcessResourceUsage::default()
        };
    }
    ProcessResourceUsage::default()
}

/// Returns the current thread's CPU times `(user_us, system_us)`
/// (`process.threadCpuUsage()`), or `(0, 0)` when unavailable.
#[must_use]
pub fn thread_cpu_times() -> (u64, u64) {
    vaeljs_std::os::sysinfo::thread_cpu_times().unwrap_or_default()
}

/// Returns the OS-imposed memory limit in bytes
/// (`process.constrainedMemory()`), or `u64::MAX` when unconstrained
/// (matching libuv's `uv_get_constrained_memory`, whose value surfaces in
/// JS as `18446744073709552000`).
///
/// On Linux the process's own cgroup subtree is resolved from
/// `/proc/self/cgroup` and walked up to the mount root (taken from
/// `/proc/self/mountinfo`, falling back to `/sys/fs/cgroup` and
/// `/sys/fs/cgroup/memory`), taking the minimum finite-positive
/// `memory.max` (v2) / `memory.limit_in_bytes` (v1) cap across ancestors;
/// on Unix the `RLIMIT_AS` soft limit is also consulted. The smallest
/// finite cap wins.
#[must_use]
#[cfg_attr(not(any(target_os = "linux", unix)), allow(unused_mut))]
pub fn constrained_memory() -> u64 {
    #[cfg_attr(not(any(target_os = "linux", unix)), allow(dead_code))]
    fn consider(limit: &mut Option<u64>, candidate: Option<u64>) {
        if let Some(value) = candidate.filter(|v| *v > 0) {
            *limit = Some(limit.map_or(value, |current| current.min(value)));
        }
    }
    let mut limit: Option<u64> = None;
    #[cfg(target_os = "linux")]
    {
        consider(&mut limit, read_cgroup_memory_max());
        consider(&mut limit, read_cgroup_v1_memory_limit());
    }
    #[cfg(unix)]
    {
        use vaeljs_std::unix::rlimit::{Resource, get as rlimit_get};
        if let Ok(rlimit) = rlimit_get(Resource::As) {
            consider(&mut limit, rlimit.soft);
        }
    }
    #[cfg(not(any(target_os = "linux", unix)))]
    let _ = &limit;
    limit.unwrap_or(u64::MAX)
}

#[cfg(target_os = "linux")]
fn read_bounded_text(path: &str, max_bytes: u64) -> Option<String> {
    use std::io::Read as _;
    let file = std::fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(max_bytes).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// Extracts the process's cgroup v2 (`0::/path`) and v1 `memory`
/// (`N:memory:/path`) relative paths from `/proc/self/cgroup` (bounded
/// read). Paths containing `..` segments are rejected.
#[cfg(target_os = "linux")]
fn cgroup_relative_paths() -> (Option<PathBuf>, Option<PathBuf>) {
    let mut v2: Option<PathBuf> = None;
    let mut v1: Option<PathBuf> = None;
    let Some(text) = read_bounded_text("/proc/self/cgroup", 4096) else {
        return (None, None);
    };
    for line in text.lines() {
        let mut fields = line.splitn(3, ':');
        let Some(id) = fields.next() else { continue };
        let Some(controllers) = fields.next() else {
            continue;
        };
        let Some(path) = fields.next() else { continue };
        let relative = PathBuf::from(path.trim_start_matches('/'));
        if relative
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            continue;
        }
        if id == "0" && controllers.is_empty() {
            v2 = Some(relative);
        } else if controllers.split(',').any(|c| c == "memory") {
            v1 = Some(relative);
        }
    }
    (v2, v1)
}

/// Decodes octal escapes (`\NNN`, three octal digits) in a mountinfo
/// path field in a single linear pass.
///
/// Linux `mangle_path()` escapes at least space (`\040`), tab (`\011`),
/// newline (`\012`) and backslash (`\134`), and may escape any other
/// byte as `\NNN`. Decoded bytes are accumulated and emitted as UTF-8
/// (lossy for byte sequences that are not valid UTF-8 once decoded), so
/// consecutive escapes forming one multi-byte character decode
/// correctly. Single-pass means `\134040` decodes to the literal
/// `\040`, not to a space. Incomplete/invalid escapes (fewer than
/// three octal digits, a non-octal digit, a trailing backslash, or a
/// value above `\377`) are preserved verbatim.
#[cfg(target_os = "linux")]
fn decode_mountinfo_path(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 3 < bytes.len() {
            let digits = [bytes[i + 1], bytes[i + 2], bytes[i + 3]];
            if digits.iter().all(|d| (b'0'..=b'7').contains(d)) {
                let value = u16::from(digits[0] - b'0') * 64
                    + u16::from(digits[1] - b'0') * 8
                    + u16::from(digits[2] - b'0');
                if value <= 0xff {
                    out.push(value as u8);
                    i += 4;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Returns `super_opts` (the comma-separated options after
/// ` - fs_type source `) contains the exact token `memory`.
#[cfg(target_os = "linux")]
fn super_opts_contains_memory(super_opts: &str) -> bool {
    super_opts.split(',').any(|token| token == "memory")
}

/// Resolves the process cgroup path under a mount whose hierarchy root is
/// `mount_root`: strips the `mount_root` prefix (component-wise) so the
/// suffix is relative to `mount_point`. Returns `None` when the process
/// cgroup lies outside `mount_root`, so that mount must be skipped.
#[cfg(target_os = "linux")]
fn resolve_relative_under_mount_root(proc_cg: &Path, mount_root: &str) -> Option<PathBuf> {
    let mount_root = decode_mountinfo_path(mount_root);
    if mount_root.is_empty() || mount_root == "/" {
        return Some(proc_cg.to_path_buf());
    }
    let root = Path::new(&mount_root);
    let absolute = Path::new("/").join(proc_cg);
    if absolute == root {
        return Some(PathBuf::new());
    }
    absolute.strip_prefix(root).ok().map(Path::to_path_buf)
}

/// Parses `/proc/self/mountinfo` text for the cgroup mount matching
/// `want_v2`, preserving field #4 (`root`, the mount root within the
/// hierarchy). For v2 the fstype must be `cgroup2`; for v1 it must be
/// `cgroup` with the exact `memory` token in `super_opts`. Returns
/// `(mount_point, relative)` where `relative` is `proc_cg` stripped of
/// the mount root, or `None` when no applicable mount is found (mounts
/// whose root does not contain `proc_cg` are skipped).
#[cfg(target_os = "linux")]
fn parse_cgroup_mountinfo(text: &str, want_v2: bool, proc_cg: &Path) -> Option<(PathBuf, PathBuf)> {
    for line in text.lines() {
        let Some((before, after)) = line.split_once(" - ") else {
            continue;
        };
        let mut before_fields = before.split_whitespace();
        // mountinfo: id parent major:minor root mountpoint options ...
        let _ = before_fields.next();
        let _ = before_fields.next();
        let _ = before_fields.next();
        let mount_root = before_fields.next().unwrap_or("/");
        let Some(mountpoint) = before_fields.next() else {
            continue;
        };
        let mut after_fields = after.split_whitespace();
        let fstype = after_fields.next().unwrap_or("");
        let _source = after_fields.next();
        let super_opts = after_fields.next().unwrap_or("");
        let matches = if want_v2 {
            fstype == "cgroup2"
        } else {
            fstype == "cgroup" && super_opts_contains_memory(super_opts)
        };
        if !matches {
            continue;
        }
        let Some(relative) = resolve_relative_under_mount_root(proc_cg, mount_root) else {
            continue;
        };
        return Some((PathBuf::from(decode_mountinfo_path(mountpoint)), relative));
    }
    None
}

/// Resolves `(mount_point, relative)` for the process cgroup from
/// `/proc/self/mountinfo` (bounded read), falling back to
/// `(fallback, proc_cg)` when no matching mount contains it.
#[cfg(target_os = "linux")]
fn cgroup_mount_and_relative(
    want_v2: bool,
    proc_cg: Option<&Path>,
    fallback: &str,
) -> (PathBuf, PathBuf) {
    let relative = proc_cg.unwrap_or(Path::new(""));
    if let Some(text) = read_bounded_text("/proc/self/mountinfo", 16384)
        && let Some(found) = parse_cgroup_mountinfo(&text, want_v2, relative)
    {
        return found;
    }
    (PathBuf::from(fallback), relative.to_path_buf())
}

/// Walks from `<root>/<relative>` up through ancestor directories to
/// `root` (bounded to 64 levels), returning the minimum finite positive
/// numeric cap in `filename` under any of them.
#[cfg(target_os = "linux")]
fn walk_cgroup_ancestor_limit(
    root: &Path,
    relative: &Path,
    filename: &str,
    v1: bool,
) -> Option<u64> {
    fn parse_limit(text: &str, v1: bool) -> Option<u64> {
        let text = text.trim();
        if text == "max" || text.is_empty() {
            return None;
        }
        let value: u64 = text.parse().ok()?;
        // cgroup v1 reports huge sentinel values (page-counter aligned
        // LONG_MAX) for "unlimited".
        if v1 && value >= (1u64 << 62) {
            return None;
        }
        Some(value).filter(|v| *v > 0)
    }
    let mut best: Option<u64> = None;
    let mut dir = root.join(relative);
    for _ in 0..64 {
        let Some(limit_path) = dir.join(filename).to_str().map(str::to_owned) else {
            break;
        };
        if let Some(text) = read_bounded_text(&limit_path, 64)
            && let Some(value) = parse_limit(&text, v1)
        {
            best = Some(best.map_or(value, |current: u64| current.min(value)));
        }
        if dir == root {
            break;
        }
        match dir.parent() {
            Some(parent) if parent.starts_with(root) => dir = parent.to_path_buf(),
            _ => break,
        }
    }
    best
}

#[cfg(target_os = "linux")]
fn read_cgroup_memory_max() -> Option<u64> {
    let (v2_path, _) = cgroup_relative_paths();
    let (root, relative) = cgroup_mount_and_relative(true, v2_path.as_deref(), "/sys/fs/cgroup");
    walk_cgroup_ancestor_limit(&root, &relative, "memory.max", false)
}

#[cfg(target_os = "linux")]
fn read_cgroup_v1_memory_limit() -> Option<u64> {
    let (_, v1_path) = cgroup_relative_paths();
    let (root, relative) =
        cgroup_mount_and_relative(false, v1_path.as_deref(), "/sys/fs/cgroup/memory");
    walk_cgroup_ancestor_limit(&root, &relative, "memory.limit_in_bytes", true)
}

/// Returns this process's resident set size in bytes (`memoryUsage().rss`),
/// or `0` when it cannot be determined.
#[must_use]
pub fn resident_bytes() -> u64 {
    #[cfg(target_os = "linux")]
    {
        if let Ok(text) = std::fs::read_to_string("/proc/self/statm") {
            let mut fields = text.split_whitespace();
            let _total = fields.next();
            if let Some(resident_pages) = fields.next().and_then(|f| f.parse::<u64>().ok()) {
                return resident_pages.saturating_mul(vaeljs_std::unix::user::page_size());
            }
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Ok((working_set, _)) = vaeljs_std::os::sysinfo::process_memory_bytes() {
            return working_set;
        }
    }
    0
}

/// Returns monotonic `(seconds, nanoseconds)` elapsed since the process
/// hrtime epoch, avoiding a decimal-string round-trip on the hot path.
#[must_use]
pub fn hrtime_parts() -> (u64, u64) {
    let nanos = hrtime_nanos();
    (
        u64::try_from(nanos / 1_000_000_000).unwrap_or(u64::MAX),
        u64::try_from(nanos % 1_000_000_000).unwrap_or(u64::MAX),
    )
}

/// Returns monotonic nanoseconds elapsed since an internal process epoch.
///
/// Backed by [`std::time::Instant`], suitable for high-resolution timing
/// (`process.hrtime.bigint()`).
///
/// # Example
///
/// ```
/// use vaeljs_node_core::process::hrtime_nanos;
///
/// let t1 = hrtime_nanos();
/// let t2 = hrtime_nanos();
/// assert!(t2 >= t1);
/// ```
#[must_use]
pub fn hrtime_nanos() -> u128 {
    let (epoch, _) = hrtime_epoch();
    epoch.elapsed().as_nanos()
}

/// Returns monotonic milliseconds elapsed since the process hrtime epoch.
///
/// This is the numeric counterpart of [`hrtime_nanos`] for hot timing paths
/// (`performance.now()`), avoiding a decimal-string round-trip per call.
/// Every runtime in the process (including worker threads) shares the same
/// epoch, so values are directly comparable across runtimes.
#[must_use]
pub fn hrtime_millis() -> f64 {
    hrtime_nanos() as f64 / 1_000_000.0
}

/// Returns the wall-clock time (milliseconds since the Unix epoch) at which
/// the process hrtime epoch was initialized.
///
/// All runtimes in the process observe the same value, which lets every
/// worker derive an identical `performance.timeOrigin`.
#[must_use]
pub fn hrtime_epoch_millis() -> f64 {
    let (_, wall) = hrtime_epoch();
    wall.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

/// Returns the absolute pathname of the executable that started the current process,
/// matching Node.js `process.execPath`.
pub fn exec_path() -> Result<String, NodeCoreError> {
    let exe =
        std::env::current_exe().map_err(|err| map_io_error("get current executable path", err))?;
    exe.into_os_string()
        .into_string()
        .map_err(|_| NodeCoreError::InvalidUtf8 {
            reason: "current executable path is not valid UTF-8",
        })
}

/// Writes all `bytes` to standard output and flushes the stream, returning the
/// number of bytes written.
pub fn write_stdout(bytes: &[u8]) -> Result<usize, NodeCoreError> {
    let mut out = std::io::stdout().lock();
    out.write_all(bytes)
        .and_then(|()| out.flush())
        .map_err(|err| map_io_error("write to stdout", err))?;
    Ok(bytes.len())
}

/// Writes all `bytes` to standard error and flushes the stream, returning the
/// number of bytes written.
pub fn write_stderr(bytes: &[u8]) -> Result<usize, NodeCoreError> {
    let mut err_stream = std::io::stderr().lock();
    err_stream
        .write_all(bytes)
        .and_then(|()| err_stream.flush())
        .map_err(|err| map_io_error("write to stderr", err))?;
    Ok(bytes.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::NodeCoreErrorCode;

    #[test]
    fn env_entries_filter_invalid_and_sort() {
        let input = [
            ("Z", "last"),
            ("=C:", "drive"),
            ("=D:", "drive"),
            ("", "empty"),
            ("A=B", "equals"),
            ("A\0B", "nul key"),
            ("BAD", "nul\0value"),
            ("A", "first"),
        ];
        let entries = normalize_env_entries(input.map(|(k, v)| (k.into(), v.into())));
        assert_eq!(
            entries,
            vec![("A".into(), "first".into()), ("Z".into(), "last".into())]
        );
    }

    #[test]
    fn env_get_validates_keys() {
        assert_eq!(
            env_get("").unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
        assert_eq!(
            env_get("A=B").unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
        assert_eq!(
            env_get("A\0B").unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
    }

    #[test]
    fn chdir_validates_empty_and_nul() {
        assert_eq!(
            chdir("").unwrap_err().code(),
            NodeCoreErrorCode::InvalidPath
        );
        assert_eq!(
            chdir("bad\0dir").unwrap_err().code(),
            NodeCoreErrorCode::InvalidPath
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cgroup_mountinfo_subtree_root_and_v1_super_opts() {
        // Subtree/container v2 mount: hierarchy root is /docker/abc123,
        // so the suffix under the mountpoint must be stripped of it.
        let v2 = "30 23 0:27 /docker/abc123 /sys/fs/cgroup rw,nosuid,nodev,noexec,relatime - cgroup2 cgroup rw,seal\n";
        let found = parse_cgroup_mountinfo(
            v2,
            true,
            Path::new("docker/abc123/user.slice/session.scope"),
        );
        assert_eq!(
            found,
            Some((
                PathBuf::from("/sys/fs/cgroup"),
                PathBuf::from("user.slice/session.scope")
            ))
        );
        // A process cgroup outside the mount root skips that mount.
        assert_eq!(
            parse_cgroup_mountinfo(v2, true, Path::new("init.scope")),
            None
        );
        // Root mount ("/") keeps the whole relative path.
        let root_mount = "30 23 0:27 / /sys/fs/cgroup rw - cgroup2 cgroup rw\n";
        assert_eq!(
            parse_cgroup_mountinfo(root_mount, true, Path::new("user.slice")),
            Some((PathBuf::from("/sys/fs/cgroup"), PathBuf::from("user.slice")))
        );
        // v1: memory is identified by the exact super_opts token, not by
        // the mountpoint basename; a "memory"-named mount without the
        // token must not match, and one with it must.
        assert!(super_opts_contains_memory("rw,memory,name=systemd"));
        assert!(!super_opts_contains_memory("rw,memoryfoo"));
        let v1_no_token = "31 23 0:28 / /sys/fs/cgroup/memory rw - cgroup cgroup rw,cpu,cpuacct\n";
        assert_eq!(
            parse_cgroup_mountinfo(v1_no_token, false, Path::new("")),
            None
        );
        let v1 = "32 23 0:29 /docker/abc123 /sys/fs/cgroup rw - cgroup cgroup rw,memory\n";
        assert_eq!(
            parse_cgroup_mountinfo(v1, false, Path::new("docker/abc123")),
            Some((PathBuf::from("/sys/fs/cgroup"), PathBuf::new()))
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn decode_mountinfo_path_octal_escapes_single_pass() {
        // Standard escapes, each decoded in one linear pass.
        assert_eq!(decode_mountinfo_path(r"/a\040b"), "/a b");
        assert_eq!(decode_mountinfo_path(r"/a\011b"), "/a\tb");
        assert_eq!(decode_mountinfo_path(r"/a\012b"), "/a\nb");
        assert_eq!(decode_mountinfo_path(r"/a\134b"), r"/a\b");
        // Single-pass: `\134` -> `\`, then `040` stays literal (not space).
        assert_eq!(decode_mountinfo_path(r"/a\134040b"), r"/a\040b");
        // Consecutive escapes forming one UTF-8 character (é = 0xC3 0xA9).
        assert_eq!(decode_mountinfo_path(r"/caf\303\251"), "/café");
        // Incomplete/invalid escapes are preserved verbatim.
        assert_eq!(decode_mountinfo_path(r"/a\04b"), r"/a\04b");
        assert_eq!(decode_mountinfo_path(r"/a\08b"), r"/a\08b");
        assert_eq!(decode_mountinfo_path(r"/a\400b"), r"/a\400b");
        assert_eq!(decode_mountinfo_path("/a\\"), "/a\\");
        assert_eq!(decode_mountinfo_path("/plain/path"), "/plain/path");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn mountinfo_octal_escapes_decoded_in_root_and_mountpoint() {
        // Every escape appears in BOTH field #4 (root) and field #5
        // (mountpoint); `\134040` must stay the literal `\040` in both.
        let escaped = r"a\040b\011c\012d\134e\134040f";
        let decoded = "a b\tc\nd\\e\\040f";
        let line =
            format!("30 23 0:27 /docker/{escaped} /sys/fs/{escaped} rw - cgroup2 cgroup rw\n");
        let found = parse_cgroup_mountinfo(
            &line,
            true,
            Path::new(&format!("docker/{decoded}/user.slice")),
        );
        assert_eq!(
            found,
            Some((
                PathBuf::from(format!("/sys/fs/{decoded}")),
                PathBuf::from("user.slice")
            ))
        );
    }

    #[test]
    fn exec_path_and_stdio_writers_succeed() {
        let exe = exec_path().unwrap();
        assert!(!exe.is_empty());
        assert_eq!(write_stdout(b"").unwrap(), 0);
        assert_eq!(write_stderr(b"").unwrap(), 0);
    }
}
