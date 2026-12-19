//! Cross-platform system information queries (`vael:os/sysinfo`).
//!
//! Provides hostname, uptime, CPU topology, physical/swap memory, filesystem
//! disk usage, load averages, and network interface enumeration across Linux,
//! macOS, FreeBSD, and Windows. Linux `/proc/meminfo`, `/proc/uptime`, and
//! `/proc/cpuinfo` parsing is implemented as pure, unit-testable functions.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, Ipv6Addr};

/// Maximum number of logical CPUs returned by [`cpus`].
#[cfg(any(unix, target_os = "windows"))]
const MAX_CPU_COUNT: usize = 4_096;

/// Maximum stored/synthesized CPU model string length, in bytes.
///
/// Bounds the allocation `parse_proc_cpuinfo` retains (and clones per CPU)
/// for `model name` / `Model` / `Hardware` / `Processor` and the ARM
/// identity fields, so a hostile or absurd `/proc/cpuinfo` cannot drive
/// quadratic copying of an unbounded line across thousands of blocks.
const MAX_CPU_MODEL_BYTES: usize = 256;

/// Returns `val` truncated to at most [`MAX_CPU_MODEL_BYTES`] bytes on a
/// UTF-8 char boundary.
fn bounded_cpu_string(val: &str) -> String {
    if val.len() <= MAX_CPU_MODEL_BYTES {
        return val.to_owned();
    }
    let mut end = MAX_CPU_MODEL_BYTES;
    while !val.is_char_boundary(end) {
        end -= 1;
    }
    val[..end].to_owned()
}

/// Maximum number of `ifaddrs` / `IP_ADAPTER_ADDRESSES_LH` nodes traversed.
#[cfg(any(unix, target_os = "windows"))]
const MAX_NET_INTERFACES: usize = 4_096;

/// Maximum number of unicast addresses per adapter on Windows.
#[cfg(target_os = "windows")]
const MAX_UNICAST_PER_ADAPTER: usize = 1_024;

/// Maximum buffer size for reading `/proc/cpuinfo` (`4 MiB`).
#[cfg(target_os = "linux")]
const MAX_CPUINFO_BYTES: usize = 4 * 1024 * 1024;

/// Maximum buffer size for reading `/proc/meminfo` (`64 KiB`).
#[cfg(target_os = "linux")]
const MAX_MEMINFO_BYTES: usize = 64 * 1024;

/// Maximum buffer size for reading `/proc/uptime` (`256` bytes).
#[cfg(target_os = "linux")]
const MAX_UPTIME_BYTES: usize = 256;

/// Error returned by system information queries.
#[derive(Debug, thiserror::Error)]
pub enum SysInfoError {
    /// Caller supplied an invalid argument (empty path or interior NUL byte).
    #[error("{0}")]
    InvalidInput(&'static str),
    /// Parsed `/proc` or OS data was malformed or unavailable.
    #[error("malformed or unavailable system info: {0}")]
    Parse(&'static str),
    /// Underlying operating system API failure.
    #[error("system info query failed: {0}")]
    System(#[from] std::io::Error),
    /// Platform does not support this system info query.
    #[error("system info is not supported on this platform")]
    Unsupported,
}

/// Logical CPU descriptor returned by [`cpus`].
#[derive(Debug, Clone, PartialEq)]
pub struct CpuInfo {
    /// Processor model string (or `"unknown"` if unavailable).
    pub model: String,
    /// Reported clock speed in megahertz (`0.0` if unavailable).
    pub speed_mhz: f64,
    /// Zero-based logical processor index.
    pub logical_index: u32,
    /// Cumulative milliseconds spent in user mode (`0` when unavailable).
    pub user_ms: u64,
    /// Cumulative milliseconds spent in nice mode (`0` when unavailable).
    pub nice_ms: u64,
    /// Cumulative milliseconds spent in system (kernel) mode (`0` when unavailable).
    pub sys_ms: u64,
    /// Cumulative milliseconds spent idle (`0` when unavailable).
    pub idle_ms: u64,
    /// Cumulative milliseconds spent servicing hardware interrupts (`0` when unavailable).
    pub irq_ms: u64,
}

impl CpuInfo {
    /// Builds a descriptor with zeroed cumulative times.
    #[must_use]
    pub const fn zero_times(model: String, speed_mhz: f64, logical_index: u32) -> Self {
        Self {
            model,
            speed_mhz,
            logical_index,
            user_ms: 0,
            nice_ms: 0,
            sys_ms: 0,
            idle_ms: 0,
            irq_ms: 0,
        }
    }
}

/// Physical and swap memory statistics in bytes returned by [`memory`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryInfo {
    /// Total installed physical RAM in bytes.
    pub total_bytes: u64,
    /// Completely free physical RAM in bytes.
    pub free_bytes: u64,
    /// RAM available for new allocations without swapping, in bytes.
    pub available_bytes: u64,
    /// Used physical RAM in bytes (`total_bytes.saturating_sub(available_bytes)`).
    pub used_bytes: u64,
    /// Total swap space (or pagefile backing beyond RAM) in bytes.
    pub swap_total_bytes: u64,
    /// Free swap space in bytes.
    pub swap_free_bytes: u64,
}

/// Filesystem capacity and free space statistics in bytes returned by [`disk_usage`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskUsage {
    /// Query path passed by the caller.
    pub path: String,
    /// Total filesystem capacity in bytes.
    pub total_bytes: u64,
    /// Total free space (including privileged blocks) in bytes.
    pub free_bytes: u64,
    /// Space available to unprivileged callers in bytes.
    pub available_bytes: u64,
    /// Used space in bytes (`total_bytes.saturating_sub(free_bytes)`).
    pub used_bytes: u64,
}

/// IP address family for a [`NetworkInterfaceInfo`] entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpFamily {
    /// IPv4 address (`"IPv4"`).
    IPv4,
    /// IPv6 address (`"IPv6"`).
    IPv6,
}

impl IpFamily {
    /// Returns `"IPv4"` or `"IPv6"`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::IPv4 => "IPv4",
            Self::IPv6 => "IPv6",
        }
    }
}

/// Network interface address entry returned by [`network_interfaces`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkInterfaceInfo {
    /// Formatted IP address string.
    pub address: String,
    /// Formatted subnet mask string.
    pub netmask: String,
    /// Address family (`IPv4` or `IPv6`).
    pub family: IpFamily,
    /// Lowercase colon-separated MAC address (or `"00:00:00:00:00:00"`).
    pub mac: String,
    /// `true` for loopback interfaces.
    pub internal: bool,
    /// CIDR notation (`"address/prefix"`), or `None` if mask/prefix is unavailable.
    pub cidr: Option<String>,
    /// IPv6 scope ID, or `None` for IPv4 entries.
    pub scope_id: Option<u32>,
}

/// Returns the operating system host name.
///
/// # Errors
///
/// Returns [`SysInfoError`] if the host name lookup fails or is unsupported.
pub fn hostname() -> Result<String, SysInfoError> {
    platform::hostname()
}

/// Returns system uptime in finite non-negative seconds.
///
/// # Errors
///
/// Returns [`SysInfoError`] if uptime cannot be determined or is unsupported.
pub fn uptime() -> Result<f64, SysInfoError> {
    let secs = platform::uptime()?;
    if !secs.is_finite() || secs < 0.0 {
        return Err(SysInfoError::Parse("invalid non-finite or negative uptime"));
    }
    Ok(secs)
}

/// Returns an entry for each logical CPU core on the host.
///
/// # Errors
///
/// Returns [`SysInfoError`] if CPU enumeration fails or is unsupported.
pub fn cpus() -> Result<Vec<CpuInfo>, SysInfoError> {
    platform::cpus()
}

/// Returns physical and swap memory statistics in bytes.
///
/// # Errors
///
/// Returns [`SysInfoError`] if memory statistics cannot be read or are
/// unsupported.
pub fn memory() -> Result<MemoryInfo, SysInfoError> {
    platform::memory()
}

/// Returns disk capacity and free space statistics for the filesystem
/// containing `path`.
///
/// # Errors
///
/// Returns [`SysInfoError::InvalidInput`] if `path` is empty or contains an
/// interior NUL byte, or [`SysInfoError::System`] if the OS call fails.
pub fn disk_usage(path: &str) -> Result<DiskUsage, SysInfoError> {
    if path.is_empty() {
        return Err(SysInfoError::InvalidInput(
            "path must be a non-empty string",
        ));
    }
    if path.as_bytes().contains(&0) {
        return Err(SysInfoError::InvalidInput(
            "path must not contain NUL bytes",
        ));
    }
    platform::disk_usage(path)
}

/// Returns the 1-, 5-, and 15-minute system load averages (`[0.0, 0.0, 0.0]` on
/// Windows).
///
/// # Errors
///
/// Returns [`SysInfoError`] if `getloadavg` fails or the platform is
/// unsupported.
pub fn loadavg() -> Result<[f64; 3], SysInfoError> {
    platform::loadavg()
}

/// Returns a map from network interface name to its IPv4/IPv6 addresses.
///
/// # Errors
///
/// Returns [`SysInfoError`] if network interface enumeration fails or is
/// unsupported.
pub fn network_interfaces() -> Result<BTreeMap<String, Vec<NetworkInterfaceInfo>>, SysInfoError> {
    platform::network_interfaces()
}

/// Returns network interfaces in host enumeration order (first-seen name order).
///
/// # Errors
///
/// Returns [`SysInfoError`] if enumeration fails or is unsupported.
pub fn network_interfaces_ordered() -> Result<Vec<(String, Vec<NetworkInterfaceInfo>)>, SysInfoError>
{
    platform::network_interfaces_ordered()
}

/// Returns the OS kernel release string (Node.js `os.release()`).
///
/// # Errors
///
/// Returns [`SysInfoError`] if the query fails or is unsupported.
pub fn kernel_release() -> Result<String, SysInfoError> {
    platform::kernel_release()
}

/// Returns the OS kernel version string (Node.js `os.version()`).
///
/// # Errors
///
/// Returns [`SysInfoError`] if the query fails or is unsupported.
pub fn kernel_version() -> Result<String, SysInfoError> {
    platform::kernel_version()
}

/// Returns the scheduling priority (`nice` value) of process `pid` (`0` = current).
///
/// # Errors
///
/// Returns [`SysInfoError::System`] with the OS error (for example `ESRCH`
/// for an unknown pid) when the query fails.
pub fn get_priority(pid: i32) -> Result<i32, SysInfoError> {
    if pid < 0 {
        return Err(SysInfoError::System(std::io::Error::from_raw_os_error(
            invalid_pid_errno(),
        )));
    }
    platform::get_priority(pid)
}

const fn invalid_pid_errno() -> i32 {
    #[cfg(windows)]
    {
        87 // ERROR_INVALID_PARAMETER
    }
    #[cfg(not(windows))]
    {
        22 // EINVAL
    }
}

/// Sets the scheduling priority (`nice` value, `-20..=19`) of process `pid` (`0` = current).
///
/// # Errors
///
/// Returns [`SysInfoError::System`] with the OS error when the call fails.
pub fn set_priority(pid: i32, priority: i32) -> Result<(), SysInfoError> {
    if pid < 0 {
        return Err(SysInfoError::System(std::io::Error::from_raw_os_error(
            invalid_pid_errno(),
        )));
    }
    platform::set_priority(pid, priority)
}

/// Returns this process's CPU times `(user_us, system_us)`.
///
/// # Errors
///
/// Returns [`SysInfoError`] if the query fails or is unsupported.
pub fn process_cpu_times() -> Result<(u64, u64), SysInfoError> {
    platform::process_cpu_times()
}

/// Returns the current thread's CPU times `(user_us, system_us)`
/// (`process.threadCpuUsage()`).
///
/// # Errors
///
/// Returns [`SysInfoError`] if the query fails or is unsupported.
pub fn thread_cpu_times() -> Result<(u64, u64), SysInfoError> {
    platform::thread_cpu_times()
}

/// Returns this process's `(working_set_bytes, peak_working_set_bytes)`.
///
/// # Errors
///
/// Returns [`SysInfoError`] if the query fails or is unsupported.
pub fn process_memory_bytes() -> Result<(u64, u64), SysInfoError> {
    platform::process_memory_bytes()
}

/// Parses Linux `/proc/uptime` text into uptime seconds.
///
/// # Errors
///
/// Returns [`SysInfoError::Parse`] if the input does not begin with a valid
/// finite non-negative floating-point number.
pub fn parse_proc_uptime(content: &str) -> Result<f64, SysInfoError> {
    let first = content
        .split_whitespace()
        .next()
        .ok_or(SysInfoError::Parse("empty /proc/uptime"))?;
    let val: f64 = first
        .parse()
        .map_err(|_| SysInfoError::Parse("invalid /proc/uptime number"))?;
    if !val.is_finite() || val < 0.0 {
        return Err(SysInfoError::Parse("negative or non-finite /proc/uptime"));
    }
    Ok(val)
}

/// Parses Linux `/proc/meminfo` text into [`MemoryInfo`].
///
/// # Errors
///
/// Returns [`SysInfoError::Parse`] if `MemTotal` is missing or values are
/// malformed.
pub fn parse_proc_meminfo(content: &str) -> Result<MemoryInfo, SysInfoError> {
    let mut mem_total: Option<u64> = None;
    let mut mem_free: Option<u64> = None;
    let mut mem_available: Option<u64> = None;
    let mut buffers: u64 = 0;
    let mut cached: u64 = 0;
    let mut swap_total: u64 = 0;
    let mut swap_free: u64 = 0;

    for line in content.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let Some(num_str) = rest.split_whitespace().next() else {
            continue;
        };
        let Ok(kb) = num_str.parse::<u64>() else {
            continue;
        };
        let bytes = kb.saturating_mul(1024);
        match key.trim() {
            "MemTotal" => mem_total = Some(bytes),
            "MemFree" => mem_free = Some(bytes),
            "MemAvailable" => mem_available = Some(bytes),
            "Buffers" => buffers = bytes,
            "Cached" => cached = bytes,
            "SwapTotal" => swap_total = bytes,
            "SwapFree" => swap_free = bytes,
            _ => {}
        }
    }

    let total_bytes = mem_total.ok_or(SysInfoError::Parse("missing MemTotal in /proc/meminfo"))?;
    let free_bytes = mem_free.unwrap_or(0).min(total_bytes);
    let available_bytes = mem_available
        .unwrap_or_else(|| free_bytes.saturating_add(buffers).saturating_add(cached))
        .min(total_bytes);
    let used_bytes = total_bytes.saturating_sub(available_bytes);
    let swap_free_bytes = swap_free.min(swap_total);

    Ok(MemoryInfo {
        total_bytes,
        free_bytes,
        available_bytes,
        used_bytes,
        swap_total_bytes: swap_total,
        swap_free_bytes,
    })
}

/// Synthesizes a descriptive CPU model string from ARM `/proc/cpuinfo`
/// identity fields (`CPU implementer`, `CPU part`, `CPU architecture`).
///
/// Linux AArch64 `/proc/cpuinfo` has no `model name` line; without a
/// synthesized string every CPU would report `"unknown"`, unlike
/// Node/libuv. Returns `None` when no ARM identity field is present
/// (the caller then falls back to `"unknown"`).
fn synthesized_arm_model(
    implementer: Option<&str>,
    part: Option<&str>,
    architecture: Option<&str>,
) -> Option<String> {
    let implementer = implementer.filter(|v| !v.is_empty());
    let part = part.filter(|v| !v.is_empty());
    let architecture = architecture.filter(|v| !v.is_empty());
    match (implementer, part, architecture) {
        (Some(impl_), Some(part), Some(arch)) => {
            Some(format!("ARMv{arch} (implementer {impl_}, part {part})"))
        }
        (Some(impl_), Some(part), None) => Some(format!("ARM (implementer {impl_}, part {part})")),
        (Some(impl_), None, Some(arch)) => Some(format!("ARMv{arch} (implementer {impl_})")),
        (Some(impl_), None, None) => Some(format!("ARM (implementer {impl_})")),
        (None, Some(part), Some(arch)) => Some(format!("ARMv{arch} (part {part})")),
        (None, Some(part), None) => Some(format!("ARM (part {part})")),
        (None, None, Some(arch)) => Some(format!("ARMv{arch}")),
        (None, None, None) => None,
    }
}

/// Parses Linux `/proc/cpuinfo` text into a list of [`CpuInfo`] descriptors.
///
/// The model string comes from `model name` (x86) when present, else the
/// global `Model`/`Hardware` lines (ARM boards, usually trailing at the
/// end of the file, so they are applied retroactively to every CPU),
/// else a string synthesized from `CPU implementer`/`CPU part`/
/// `CPU architecture` (Linux AArch64, which has no `model name`).
#[must_use]
pub fn parse_proc_cpuinfo(content: &str) -> Vec<CpuInfo> {
    // Local shadow of the crate-wide cap so this unconditional parser stays
    // bounded on every target: stop storing new blocks at the cap instead
    // of accumulating/cloning one unbounded model string per block.
    const MAX_CPU_COUNT: usize = 4_096;

    /// One raw per-processor block, resolved after the whole file is read
    /// so trailing global `Model`/`Hardware` lines apply everywhere.
    #[derive(Default)]
    struct RawCpu {
        index: Option<u32>,
        model: Option<String>,
        mhz: Option<f64>,
        implementer: Option<String>,
        part: Option<String>,
        architecture: Option<String>,
    }

    let mut raw: Vec<RawCpu> = Vec::new();
    let mut cur = RawCpu::default();
    let mut global_model: Option<String> = None;
    let mut global_implementer: Option<String> = None;
    let mut global_part: Option<String> = None;
    let mut global_architecture: Option<String> = None;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if cur.index.is_some() {
                if raw.len() < MAX_CPU_COUNT {
                    raw.push(std::mem::take(&mut cur));
                } else {
                    cur = RawCpu::default();
                }
            } else {
                cur = RawCpu::default();
            }
            continue;
        }
        let Some((raw_key, raw_val)) = trimmed.split_once(':') else {
            continue;
        };
        let key = raw_key.trim();
        let val = raw_val.trim();
        match key {
            "processor" => {
                if cur.index.is_some() {
                    if raw.len() < MAX_CPU_COUNT {
                        raw.push(std::mem::take(&mut cur));
                    } else {
                        cur = RawCpu::default();
                    }
                }
                if let Ok(idx) = val.parse::<u32>() {
                    cur.index = Some(idx);
                }
            }
            "model name" | "Model" | "Hardware" | "Processor" => {
                if !val.is_empty() {
                    if key == "model name" || cur.model.is_none() {
                        cur.model = Some(bounded_cpu_string(val));
                    }
                    if key == "Model" || key == "Hardware" {
                        global_model = Some(bounded_cpu_string(val));
                    } else if key == "Processor" && global_model.is_none() {
                        // 32-bit ARM emits one global `Processor` line
                        // (e.g. "ARMv7 Processor rev 4 (v7l)").
                        global_model = Some(bounded_cpu_string(val));
                    }
                }
            }
            "CPU implementer" => {
                if !val.is_empty() {
                    if global_implementer.is_none() {
                        global_implementer = Some(bounded_cpu_string(val));
                    }
                    cur.implementer = Some(bounded_cpu_string(val));
                }
            }
            "CPU part" => {
                if !val.is_empty() {
                    if global_part.is_none() {
                        global_part = Some(bounded_cpu_string(val));
                    }
                    cur.part = Some(bounded_cpu_string(val));
                }
            }
            "CPU architecture" => {
                if !val.is_empty() {
                    if global_architecture.is_none() {
                        global_architecture = Some(bounded_cpu_string(val));
                    }
                    cur.architecture = Some(bounded_cpu_string(val));
                }
            }
            "cpu MHz" => {
                if let Ok(mhz) = val.parse::<f64>()
                    && mhz.is_finite()
                    && mhz >= 0.0
                {
                    cur.mhz = Some(mhz);
                }
            }
            _ => {}
        }
    }
    if cur.index.is_some() && raw.len() < MAX_CPU_COUNT {
        raw.push(cur);
    }

    raw.into_iter()
        .take(MAX_CPU_COUNT)
        .map(|cpu| {
            let model = bounded_cpu_string(
                &cpu.model
                    .clone()
                    .or_else(|| global_model.clone())
                    .or_else(|| {
                        synthesized_arm_model(
                            cpu.implementer.as_deref().or(global_implementer.as_deref()),
                            cpu.part.as_deref().or(global_part.as_deref()),
                            cpu.architecture
                                .as_deref()
                                .or(global_architecture.as_deref()),
                        )
                    })
                    .unwrap_or_else(|| "unknown".to_owned()),
            );
            let speed_mhz = cpu
                .mhz
                .filter(|v| v.is_finite() && *v >= 0.0)
                .unwrap_or(0.0);
            CpuInfo::zero_times(model, speed_mhz, cpu.index.unwrap_or(0))
        })
        .collect()
}

/// One per-logical-CPU line from Linux `/proc/stat`, converted to milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuStatTimes {
    /// Zero-based logical processor index (`cpu0` -> `0`).
    pub logical_index: u32,
    /// Cumulative user-mode milliseconds.
    pub user_ms: u64,
    /// Cumulative nice-mode milliseconds.
    pub nice_ms: u64,
    /// Cumulative system-mode milliseconds.
    pub sys_ms: u64,
    /// Cumulative idle milliseconds (including iowait, matching libuv).
    pub idle_ms: u64,
    /// Cumulative hardware-interrupt milliseconds.
    pub irq_ms: u64,
}

/// Parses Linux `/proc/stat` per-CPU lines into millisecond times.
///
/// `ticks_per_second` is the kernel `USER_HZ` (typically `100`, from
/// `sysconf(_SC_CLK_TCK)`); values below `1` fall back to `100`. The
/// aggregate `cpu` line is skipped; iowait is folded into idle and
/// softirq into irq, matching libuv's `uv_cpu_info` accounting.
#[must_use]
pub fn parse_proc_stat_cpu_times(content: &str, ticks_per_second: u64) -> Vec<CpuStatTimes> {
    let hz = if ticks_per_second == 0 {
        100
    } else {
        ticks_per_second
    };
    let to_ms = |ticks: u64| ticks.saturating_mul(1000) / hz;
    let mut out = Vec::new();
    for line in content.lines() {
        let mut fields = line.split_whitespace();
        let Some(name) = fields.next() else {
            continue;
        };
        let Some(index_str) = name.strip_prefix("cpu") else {
            continue;
        };
        let Ok(index) = index_str.parse::<u32>() else {
            continue;
        };
        let mut ticks = [0u64; 8];
        for (slot, field) in ticks.iter_mut().zip(fields) {
            *slot = field.parse::<u64>().unwrap_or(0);
        }
        out.push(CpuStatTimes {
            logical_index: index,
            user_ms: to_ms(ticks[0]),
            nice_ms: to_ms(ticks[1]),
            sys_ms: to_ms(ticks[2]),
            idle_ms: to_ms(ticks[3].saturating_add(ticks[4])),
            irq_ms: to_ms(ticks[5].saturating_add(ticks[6])),
        });
        if out.len() >= 4096 {
            break;
        }
    }
    out
}

#[allow(dead_code)]
fn push_ordered_interface(
    out: &mut Vec<(String, Vec<NetworkInterfaceInfo>)>,
    name: String,
    info: NetworkInterfaceInfo,
) {
    match out.iter_mut().find(|(existing, _)| *existing == name) {
        Some((_, infos)) => infos.push(info),
        None => out.push((name, vec![info])),
    }
}

#[allow(dead_code)]
fn ordered_interfaces_to_map(
    ordered: Vec<(String, Vec<NetworkInterfaceInfo>)>,
) -> BTreeMap<String, Vec<NetworkInterfaceInfo>> {
    ordered.into_iter().collect()
}

#[allow(dead_code)]
fn ipv4_prefix_len(addr: Ipv4Addr) -> Option<u8> {
    let bits = u32::from(addr);
    let ones = bits.leading_ones();
    let expected = if ones == 0 {
        0
    } else if ones == 32 {
        u32::MAX
    } else {
        !0u32 << (32 - ones)
    };
    if bits == expected {
        Some(ones as u8)
    } else {
        None
    }
}

#[allow(dead_code)]
fn ipv6_prefix_len(addr: Ipv6Addr) -> Option<u8> {
    let bits = u128::from(addr);
    let ones = bits.leading_ones();
    let expected = if ones == 0 {
        0
    } else if ones == 128 {
        u128::MAX
    } else {
        !0u128 << (128 - ones)
    };
    if bits == expected {
        Some(ones as u8)
    } else {
        None
    }
}

#[allow(dead_code)]
fn format_mac(bytes: &[u8]) -> String {
    if bytes.len() == 6 {
        format!(
            "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5]
        )
    } else {
        "00:00:00:00:00:00".to_owned()
    }
}

#[cfg(unix)]
#[allow(unsafe_code)]
mod platform {
    use std::collections::{BTreeMap, HashMap};
    use std::ffi::CString;
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    use std::mem::offset_of;
    use std::mem::{MaybeUninit, size_of};
    use std::net::{Ipv4Addr, Ipv6Addr};
    use std::ptr;

    use super::{
        CpuInfo, DiskUsage, IpFamily, MAX_CPU_COUNT, MAX_NET_INTERFACES, MemoryInfo,
        NetworkInterfaceInfo, SysInfoError, format_mac, ipv4_prefix_len, ipv6_prefix_len,
    };

    struct IfAddrsGuard(*mut libc::ifaddrs);

    impl Drop for IfAddrsGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` was returned by `libc::getifaddrs`.
                unsafe { libc::freeifaddrs(self.0) };
            }
        }
    }

    pub(super) fn hostname() -> Result<String, SysInfoError> {
        let mut buf = [0u8; 256];
        // SAFETY: `buf` is a writable 256-byte buffer.
        if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } != 0 {
            return Err(SysInfoError::System(std::io::Error::last_os_error()));
        }
        buf[buf.len() - 1] = 0;
        let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        Ok(String::from_utf8_lossy(&buf[..len]).into_owned())
    }

    pub(super) fn disk_usage(path: &str) -> Result<DiskUsage, SysInfoError> {
        let c_path = CString::new(path)
            .map_err(|_| SysInfoError::InvalidInput("path must not contain NUL bytes"))?;
        let mut st: libc::statvfs = unsafe { MaybeUninit::zeroed().assume_init() };
        // SAFETY: `c_path` is NUL-terminated and `st` is valid `statvfs`.
        if unsafe { libc::statvfs(c_path.as_ptr(), &raw mut st) } != 0 {
            return Err(SysInfoError::System(std::io::Error::last_os_error()));
        }
        let block_size = if st.f_frsize > 0 {
            u128::from(st.f_frsize)
        } else {
            u128::from(st.f_bsize)
        };
        let total_bytes =
            u64::try_from(u128::from(st.f_blocks).saturating_mul(block_size)).unwrap_or(u64::MAX);
        let free_bytes =
            u64::try_from(u128::from(st.f_bfree).saturating_mul(block_size)).unwrap_or(u64::MAX);
        let available_bytes =
            u64::try_from(u128::from(st.f_bavail).saturating_mul(block_size)).unwrap_or(u64::MAX);
        let used_bytes = total_bytes.saturating_sub(free_bytes);
        Ok(DiskUsage {
            path: path.to_owned(),
            total_bytes,
            free_bytes,
            available_bytes,
            used_bytes,
        })
    }

    pub(super) fn loadavg() -> Result<[f64; 3], SysInfoError> {
        let mut buf = [0.0f64; 3];
        // SAFETY: `buf` has space for 3 `c_double`s.
        let n = unsafe { libc::getloadavg(buf.as_mut_ptr(), 3) };
        if n < 0 {
            return Err(SysInfoError::System(std::io::Error::last_os_error()));
        }
        for slot in &mut buf {
            if !slot.is_finite() || *slot < 0.0 {
                *slot = 0.0;
            }
        }
        Ok(buf)
    }

    fn uname_field(release: bool) -> Result<String, SysInfoError> {
        let mut uts: libc::utsname = unsafe { MaybeUninit::zeroed().assume_init() };
        // SAFETY: `uts` is a valid writable utsname for uname(2).
        if unsafe { libc::uname(&raw mut uts) } != 0 {
            return Err(SysInfoError::System(std::io::Error::last_os_error()));
        }
        // SAFETY: uname NUL-terminates every field on success.
        let field = if release {
            unsafe { std::ffi::CStr::from_ptr(uts.release.as_ptr()) }
        } else {
            unsafe { std::ffi::CStr::from_ptr(uts.version.as_ptr()) }
        };
        Ok(field.to_string_lossy().trim().to_owned())
    }

    pub(super) fn kernel_release() -> Result<String, SysInfoError> {
        uname_field(true)
    }

    pub(super) fn kernel_version() -> Result<String, SysInfoError> {
        match uname_field(false) {
            Ok(version) if !version.is_empty() => Ok(version),
            _ => kernel_release(),
        }
    }

    fn clear_errno() {
        #[cfg(target_os = "linux")]
        // SAFETY: errno location is a valid writable thread-local cell.
        unsafe {
            *libc::__errno_location() = 0;
        }
        #[cfg(target_os = "macos")]
        // SAFETY: `__error` returns the thread-local errno cell.
        unsafe {
            *libc::__error() = 0;
        }
        #[cfg(target_os = "freebsd")]
        // SAFETY: errno location is a valid writable thread-local cell.
        unsafe {
            *libc::__errno_location() = 0;
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "freebsd")))]
        {}
    }

    fn last_errno_error() -> std::io::Error {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error().is_some_and(|code| code != 0) {
            err
        } else {
            std::io::Error::from_raw_os_error(libc::EINVAL)
        }
    }

    pub(super) fn get_priority(pid: i32) -> Result<i32, SysInfoError> {
        if pid < 0 {
            return Err(SysInfoError::System(std::io::Error::from_raw_os_error(
                libc::EINVAL,
            )));
        }
        clear_errno();
        // SAFETY: getpriority with PRIO_PROCESS only reads process state.
        let value = unsafe { libc::getpriority(libc::PRIO_PROCESS, pid as libc::id_t) };
        if value == -1 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error().is_some_and(|code| code != 0) {
                return Err(SysInfoError::System(err));
            }
            // A genuine priority of -1 with a cleared errno is success.
            return Ok(-1);
        }
        Ok(value)
    }

    fn self_rusage() -> Result<libc::rusage, SysInfoError> {
        rusage(libc::RUSAGE_SELF)
    }

    fn rusage(who: i32) -> Result<libc::rusage, SysInfoError> {
        let mut usage: libc::rusage = unsafe { MaybeUninit::zeroed().assume_init() };
        // SAFETY: `usage` is a valid writable rusage for getrusage.
        if unsafe { libc::getrusage(who, &raw mut usage) } != 0 {
            return Err(SysInfoError::System(std::io::Error::last_os_error()));
        }
        Ok(usage)
    }

    fn rusage_cpu_times(usage: &libc::rusage) -> (u64, u64) {
        let to_us = |tv: libc::timeval| -> u64 {
            u64::try_from(tv.tv_sec)
                .unwrap_or(0)
                .saturating_mul(1_000_000)
                .saturating_add(u64::try_from(tv.tv_usec).unwrap_or(0))
        };
        (to_us(usage.ru_utime), to_us(usage.ru_stime))
    }

    #[cfg(target_os = "macos")]
    fn macos_thread_cpu_times() -> Result<(u64, u64), SysInfoError> {
        // `thread_info(THREAD_BASIC_INFO)` reports the calling thread's
        // user/system times (mach/thread_info.h): `struct thread_basic_info`
        // starts with `time_value_t user_time; time_value_t system_time;`,
        // i.e. int[0]/int[1] and int[2]/int[3] (seconds/microseconds).
        unsafe extern "system" {
            fn mach_thread_self() -> u32;
            fn thread_info(thread: u32, flavor: u32, info: *mut i32, info_count: *mut u32) -> i32;
        }
        const THREAD_BASIC_INFO: u32 = 3;
        // SAFETY: `mach_thread_self` returns a thread send right.
        let thread_port = unsafe { mach_thread_self() };
        let mut info = [0i32; 18];
        let mut count = info.len() as u32;
        // SAFETY: `info` is writable storage for the basic-info ints and
        // `count` is updated with the returned count on success.
        let rc = unsafe {
            thread_info(
                thread_port,
                THREAD_BASIC_INFO,
                info.as_mut_ptr(),
                &raw mut count,
            )
        };
        // SAFETY: release the thread send right obtained above, when valid.
        #[allow(deprecated)]
        unsafe {
            if thread_port != 0 {
                let _ = mach_port_deallocate(libc::mach_task_self(), thread_port);
            }
        }
        if rc != libc::KERN_SUCCESS {
            return Err(SysInfoError::System(std::io::Error::from_raw_os_error(rc)));
        }
        if count < 4 {
            return Err(SysInfoError::System(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "thread_info returned fewer than 4 ints",
            )));
        }
        let time_us = |secs: i32, usecs: i32| -> u64 {
            u64::try_from(secs)
                .unwrap_or(0)
                .saturating_mul(1_000_000)
                .saturating_add(u64::try_from(usecs).unwrap_or(0))
        };
        Ok((time_us(info[0], info[1]), time_us(info[2], info[3])))
    }

    #[cfg(target_os = "macos")]
    pub(super) fn thread_cpu_times() -> Result<(u64, u64), SysInfoError> {
        if let Ok(times) = macos_thread_cpu_times() {
            return Ok(times);
        }
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let who = libc::RUSAGE_THREAD;
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        let who = libc::RUSAGE_SELF;
        Ok(rusage_cpu_times(&rusage(who)?))
    }

    #[cfg(not(target_os = "macos"))]
    pub(super) fn thread_cpu_times() -> Result<(u64, u64), SysInfoError> {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let who = libc::RUSAGE_THREAD;
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        let who = libc::RUSAGE_SELF;
        Ok(rusage_cpu_times(&rusage(who)?))
    }

    pub(super) fn process_cpu_times() -> Result<(u64, u64), SysInfoError> {
        let usage = self_rusage()?;
        let to_us = |tv: libc::timeval| -> u64 {
            u64::try_from(tv.tv_sec)
                .unwrap_or(0)
                .saturating_mul(1_000_000)
                .saturating_add(u64::try_from(tv.tv_usec).unwrap_or(0))
        };
        Ok((to_us(usage.ru_utime), to_us(usage.ru_stime)))
    }

    pub(super) fn process_memory_bytes() -> Result<(u64, u64), SysInfoError> {
        let usage = self_rusage()?;
        #[cfg(target_os = "linux")]
        let bytes = u64::try_from(usage.ru_maxrss)
            .unwrap_or(0)
            .saturating_mul(1024);
        #[cfg(not(target_os = "linux"))]
        let bytes = u64::try_from(usage.ru_maxrss).unwrap_or(0);
        Ok((bytes, bytes))
    }

    pub(super) fn set_priority(pid: i32, priority: i32) -> Result<(), SysInfoError> {
        if pid < 0 {
            return Err(SysInfoError::System(std::io::Error::from_raw_os_error(
                libc::EINVAL,
            )));
        }
        clear_errno();
        // SAFETY: setpriority only writes the requested priority value.
        let rc = unsafe { libc::setpriority(libc::PRIO_PROCESS, pid as libc::id_t, priority) };
        if rc != 0 {
            return Err(SysInfoError::System(last_errno_error()));
        }
        Ok(())
    }

    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    unsafe fn read_bsd_sockaddr_header(sa: *const libc::sockaddr) -> Option<(i32, usize)> {
        if sa.is_null() {
            return None;
        }
        let raw = sa.cast::<u8>();
        // SAFETY: `sa` is non-null and `sa_len` lies at `offset_of!(libc::sockaddr, sa_len)`.
        let sa_len = usize::from(unsafe {
            ptr::read_unaligned(raw.add(offset_of!(libc::sockaddr, sa_len)))
        });
        if sa_len < offset_of!(libc::sockaddr, sa_family) + size_of::<libc::sa_family_t>() {
            return None;
        }
        // SAFETY: `sa_len >= offset_of!(libc::sockaddr, sa_family) + size_of::<libc::sa_family_t>()`,
        // so `sa_family` lies completely inside `[sa, sa + sa_len)`.
        let family = i32::from(unsafe {
            ptr::read_unaligned(
                raw.add(offset_of!(libc::sockaddr, sa_family))
                    .cast::<libc::sa_family_t>(),
            )
        });
        Some((family, sa_len))
    }

    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    unsafe fn read_bsd_netmask<const N: usize>(
        mask_ptr: *const libc::sockaddr,
        expected_family: i32,
        addr_offset: usize,
    ) -> [u8; N] {
        let mut out = [0u8; N];
        // SAFETY: caller guarantees `mask_ptr` is null or points to a BSD `sockaddr`.
        let Some((family, sa_len)) = (unsafe { read_bsd_sockaddr_header(mask_ptr) }) else {
            return out;
        };
        if sa_len <= addr_offset {
            return out;
        }
        if family != 0 && family != expected_family {
            return out;
        }
        let copy_len = (sa_len - addr_offset).min(N);
        // SAFETY: `addr_offset + copy_len <= sa_len` validated above.
        unsafe {
            ptr::copy_nonoverlapping(
                mask_ptr.cast::<u8>().add(addr_offset),
                out.as_mut_ptr(),
                copy_len,
            );
        }
        out
    }

    pub(super) fn network_interfaces()
    -> Result<BTreeMap<String, Vec<NetworkInterfaceInfo>>, SysInfoError> {
        Ok(super::ordered_interfaces_to_map(
            network_interfaces_ordered()?,
        ))
    }

    pub(super) fn network_interfaces_ordered()
    -> Result<Vec<(String, Vec<NetworkInterfaceInfo>)>, SysInfoError> {
        let mut head: *mut libc::ifaddrs = ptr::null_mut();
        // SAFETY: `getifaddrs` allocates a linked list freed by `IfAddrsGuard`.
        if unsafe { libc::getifaddrs(&raw mut head) } != 0 {
            return Err(SysInfoError::System(std::io::Error::last_os_error()));
        }
        let _guard = IfAddrsGuard(head);

        let mut macs: HashMap<String, String> = HashMap::new();
        let mut cur = head;
        let mut count = 0usize;
        while let Some(node) = ptr::NonNull::new(cur) {
            if count >= MAX_NET_INTERFACES {
                break;
            }
            count += 1;
            // SAFETY: `node` is a valid non-null node in the `ifaddrs` list.
            let ifa = unsafe { ptr::read_unaligned(node.as_ptr()) };
            cur = ifa.ifa_next;
            if ifa.ifa_name.is_null() || ifa.ifa_addr.is_null() {
                continue;
            }
            // SAFETY: `ifa_name` is a NUL-terminated C string.
            let name = unsafe { std::ffi::CStr::from_ptr(ifa.ifa_name) }
                .to_string_lossy()
                .into_owned();
            #[cfg(any(target_os = "macos", target_os = "freebsd"))]
            // SAFETY: `ifa_addr` is non-null and points to a BSD `sockaddr`.
            let Some((family, _sa_len)) = (unsafe { read_bsd_sockaddr_header(ifa.ifa_addr) })
            else {
                continue;
            };
            #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
            // SAFETY: `ifa_addr` points to a valid `sockaddr` header.
            let family = i32::from(unsafe { ptr::read_unaligned(ifa.ifa_addr) }.sa_family);

            #[cfg(target_os = "linux")]
            if family == libc::AF_PACKET {
                // SAFETY: `AF_PACKET` `ifa_addr` is a `sockaddr_ll`.
                let sll = unsafe { ptr::read_unaligned(ifa.ifa_addr.cast::<libc::sockaddr_ll>()) };
                if sll.sll_halen == 6 {
                    macs.insert(name, format_mac(&sll.sll_addr[..6]));
                }
            }

            #[cfg(any(target_os = "macos", target_os = "freebsd"))]
            if family == libc::AF_LINK {
                let sdl_ptr = ifa.ifa_addr.cast::<u8>();
                let data_off = offset_of!(libc::sockaddr_dl, sdl_data);
                // SAFETY: `sdl_len` is at offset 0 of `sockaddr_dl` (within the `sockaddr` header).
                let sdl_len = usize::from(unsafe {
                    ptr::read_unaligned(sdl_ptr.add(offset_of!(libc::sockaddr_dl, sdl_len)))
                });
                if sdl_len >= data_off {
                    // SAFETY: `sdl_len >= offset_of!(libc::sockaddr_dl, sdl_data)` ensures
                    // `sdl_nlen` and `sdl_alen` lie within `[sdl_ptr, sdl_ptr + sdl_len)`.
                    let nlen = usize::from(unsafe {
                        ptr::read_unaligned(sdl_ptr.add(offset_of!(libc::sockaddr_dl, sdl_nlen)))
                    });
                    let alen = usize::from(unsafe {
                        ptr::read_unaligned(sdl_ptr.add(offset_of!(libc::sockaddr_dl, sdl_alen)))
                    });
                    if alen == 6 && data_off + nlen + alen <= sdl_len {
                        // SAFETY: `data_off + nlen + alen <= sdl_len` validated above.
                        let addr_bytes =
                            unsafe { std::slice::from_raw_parts(sdl_ptr.add(data_off + nlen), 6) };
                        macs.insert(name, format_mac(addr_bytes));
                    }
                }
            }
        }

        let mut out: Vec<(String, Vec<NetworkInterfaceInfo>)> = Vec::new();
        cur = head;
        count = 0;
        while let Some(node) = ptr::NonNull::new(cur) {
            if count >= MAX_NET_INTERFACES {
                break;
            }
            count += 1;
            // SAFETY: `node` is a valid non-null node in the `ifaddrs` list.
            let ifa = unsafe { ptr::read_unaligned(node.as_ptr()) };
            cur = ifa.ifa_next;
            if ifa.ifa_name.is_null() || ifa.ifa_addr.is_null() {
                continue;
            }
            // SAFETY: `ifa_name` is a NUL-terminated C string.
            let name = unsafe { std::ffi::CStr::from_ptr(ifa.ifa_name) }
                .to_string_lossy()
                .into_owned();
            let internal = (ifa.ifa_flags & (libc::IFF_LOOPBACK as u32)) != 0;
            let mac = macs
                .get(&name)
                .cloned()
                .unwrap_or_else(|| "00:00:00:00:00:00".to_owned());

            #[cfg(any(target_os = "macos", target_os = "freebsd"))]
            // SAFETY: `ifa_addr` is non-null and points to a BSD `sockaddr`.
            let Some((family, sa_len)) = (unsafe { read_bsd_sockaddr_header(ifa.ifa_addr) }) else {
                continue;
            };
            #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
            // SAFETY: `ifa_addr` points to a valid `sockaddr` header.
            let family = i32::from(unsafe { ptr::read_unaligned(ifa.ifa_addr) }.sa_family);
            if family == libc::AF_INET {
                #[cfg(any(target_os = "macos", target_os = "freebsd"))]
                if sa_len < size_of::<libc::sockaddr_in>() {
                    continue;
                }
                // SAFETY: `AF_INET` `ifa_addr` is a `sockaddr_in` (and `sa_len` verified on BSD).
                let sin = unsafe { ptr::read_unaligned(ifa.ifa_addr.cast::<libc::sockaddr_in>()) };
                let addr = Ipv4Addr::from(sin.sin_addr.s_addr.to_ne_bytes());
                #[cfg(any(target_os = "macos", target_os = "freebsd"))]
                let netmask_addr = Ipv4Addr::from(unsafe {
                    read_bsd_netmask::<4>(
                        ifa.ifa_netmask,
                        libc::AF_INET,
                        offset_of!(libc::sockaddr_in, sin_addr),
                    )
                });
                #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
                let netmask_addr = if !ifa.ifa_netmask.is_null()
                    && i32::from(unsafe { ptr::read_unaligned(ifa.ifa_netmask) }.sa_family)
                        == libc::AF_INET
                {
                    let mask_sin =
                        unsafe { ptr::read_unaligned(ifa.ifa_netmask.cast::<libc::sockaddr_in>()) };
                    Ipv4Addr::from(mask_sin.sin_addr.s_addr.to_ne_bytes())
                } else {
                    Ipv4Addr::UNSPECIFIED
                };
                let cidr = ipv4_prefix_len(netmask_addr).map(|p| format!("{addr}/{p}"));
                super::push_ordered_interface(
                    &mut out,
                    name,
                    NetworkInterfaceInfo {
                        address: addr.to_string(),
                        netmask: netmask_addr.to_string(),
                        family: IpFamily::IPv4,
                        mac,
                        internal,
                        cidr,
                        scope_id: None,
                    },
                );
            } else if family == libc::AF_INET6 {
                #[cfg(any(target_os = "macos", target_os = "freebsd"))]
                if sa_len < size_of::<libc::sockaddr_in6>() {
                    continue;
                }
                // SAFETY: `AF_INET6` `ifa_addr` is a `sockaddr_in6` (and `sa_len` verified on BSD).
                let sin6 =
                    unsafe { ptr::read_unaligned(ifa.ifa_addr.cast::<libc::sockaddr_in6>()) };
                let addr = Ipv6Addr::from(sin6.sin6_addr.s6_addr);
                #[cfg(any(target_os = "macos", target_os = "freebsd"))]
                let netmask_addr = Ipv6Addr::from(unsafe {
                    read_bsd_netmask::<16>(
                        ifa.ifa_netmask,
                        libc::AF_INET6,
                        offset_of!(libc::sockaddr_in6, sin6_addr),
                    )
                });
                #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
                let netmask_addr = if !ifa.ifa_netmask.is_null()
                    && i32::from(unsafe { ptr::read_unaligned(ifa.ifa_netmask) }.sa_family)
                        == libc::AF_INET6
                {
                    let mask_sin6 = unsafe {
                        ptr::read_unaligned(ifa.ifa_netmask.cast::<libc::sockaddr_in6>())
                    };
                    Ipv6Addr::from(mask_sin6.sin6_addr.s6_addr)
                } else {
                    Ipv6Addr::UNSPECIFIED
                };
                let cidr = ipv6_prefix_len(netmask_addr).map(|p| format!("{addr}/{p}"));
                super::push_ordered_interface(
                    &mut out,
                    name,
                    NetworkInterfaceInfo {
                        address: addr.to_string(),
                        netmask: netmask_addr.to_string(),
                        family: IpFamily::IPv6,
                        mac,
                        internal,
                        cidr,
                        scope_id: Some(sin6.sin6_scope_id),
                    },
                );
            }
        }

        // Preserve Unused import warning suppression when neither linux nor bsd.
        let _ = size_of::<libc::sockaddr>();
        Ok(out)
    }

    #[cfg(target_os = "linux")]
    fn read_bounded(path: &str, max_bytes: usize) -> Result<String, SysInfoError> {
        use std::io::Read as _;
        let file = std::fs::File::open(path)?;
        let mut buf = Vec::new();
        file.take(max_bytes as u64).read_to_end(&mut buf)?;
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    #[cfg(target_os = "linux")]
    pub(super) fn uptime() -> Result<f64, SysInfoError> {
        let text = read_bounded("/proc/uptime", super::MAX_UPTIME_BYTES)?;
        super::parse_proc_uptime(&text)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn memory() -> Result<MemoryInfo, SysInfoError> {
        let text = read_bounded("/proc/meminfo", super::MAX_MEMINFO_BYTES)?;
        super::parse_proc_meminfo(&text)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn cpus() -> Result<Vec<CpuInfo>, SysInfoError> {
        let mut list = if let Ok(text) = read_bounded("/proc/cpuinfo", super::MAX_CPUINFO_BYTES) {
            super::parse_proc_cpuinfo(&text)
        } else {
            Vec::new()
        };

        // Per-core cumulative times from /proc/stat (kernel enumeration,
        // never affinity). Also the enumeration fallback when cpuinfo is
        // unreadable, so record count matches the host regardless of
        // taskset/cgroup affinity limits.
        let ticks_per_second = {
            // SAFETY: sysconf with a standard constant cannot fail badly.
            let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
            u64::try_from(hz).unwrap_or(100)
        };
        let stat_times = read_bounded("/proc/stat", 1024 * 1024)
            .map(|text| super::parse_proc_stat_cpu_times(&text, ticks_per_second))
            .unwrap_or_default();

        if list.is_empty() {
            if stat_times.is_empty() {
                let n = std::thread::available_parallelism()
                    .map(std::num::NonZeroUsize::get)
                    .unwrap_or(1)
                    .min(MAX_CPU_COUNT);
                for i in 0..n {
                    list.push(CpuInfo::zero_times("unknown".to_owned(), 0.0, i as u32));
                }
            } else {
                for times in &stat_times {
                    list.push(CpuInfo::zero_times(
                        "unknown".to_owned(),
                        0.0,
                        times.logical_index,
                    ));
                }
            }
        } else {
            list.truncate(MAX_CPU_COUNT);
            for cpu in &mut list {
                if cpu.speed_mhz == 0.0 {
                    let freq_path = format!(
                        "/sys/devices/system/cpu/cpu{}/cpufreq/scaling_cur_freq",
                        cpu.logical_index
                    );
                    let max_path = format!(
                        "/sys/devices/system/cpu/cpu{}/cpufreq/cpuinfo_max_freq",
                        cpu.logical_index
                    );
                    if let Some(khz) = read_bounded(&freq_path, 64)
                        .ok()
                        .or_else(|| read_bounded(&max_path, 64).ok())
                        .and_then(|s| s.trim().parse::<f64>().ok())
                        && khz.is_finite()
                        && khz > 0.0
                    {
                        cpu.speed_mhz = khz / 1000.0;
                    }
                }
            }
        }
        for cpu in &mut list {
            if let Some(times) = stat_times
                .iter()
                .find(|times| times.logical_index == cpu.logical_index)
            {
                cpu.user_ms = times.user_ms;
                cpu.nice_ms = times.nice_ms;
                cpu.sys_ms = times.sys_ms;
                cpu.idle_ms = times.idle_ms;
                cpu.irq_ms = times.irq_ms;
            }
        }
        Ok(list)
    }

    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    fn sysctl_byname_u64(name: &std::ffi::CStr) -> Option<u64> {
        let mut val: u64 = 0;
        let mut len = size_of::<u64>();
        // SAFETY: `sysctlbyname` writes up to `len` bytes into `val`.
        if unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                (&raw mut val).cast(),
                &raw mut len,
                ptr::null_mut(),
                0,
            )
        } == 0
        {
            if len == size_of::<u64>() {
                return Some(val);
            }
            if len == size_of::<u32>() {
                // SAFETY: only the lower 32 bits were written when `len == 4`.
                let val32 = unsafe { ptr::read_unaligned((&raw const val).cast::<u32>()) };
                return Some(u64::from(val32));
            }
        }
        None
    }

    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    fn sysctl_byname_string(name: &std::ffi::CStr) -> Option<String> {
        let mut buf = [0u8; 256];
        let mut len = buf.len();
        // SAFETY: `buf` is valid for `len` bytes.
        if unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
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
        let text = String::from_utf8_lossy(&slice[..end]).trim().to_owned();
        if text.is_empty() { None } else { Some(text) }
    }

    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    pub(super) fn uptime() -> Result<f64, SysInfoError> {
        let mut mib = [libc::CTL_KERN, libc::KERN_BOOTTIME];
        let mut boot: libc::timeval = unsafe { MaybeUninit::zeroed().assume_init() };
        let mut len = size_of::<libc::timeval>();
        // SAFETY: `mib` has length 2 and `boot` is a `timeval`.
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                2,
                (&raw mut boot).cast(),
                &raw mut len,
                ptr::null_mut(),
                0,
            )
        } != 0
            || len != size_of::<libc::timeval>()
        {
            return Err(SysInfoError::System(std::io::Error::last_os_error()));
        }
        let mut now: libc::timespec = unsafe { MaybeUninit::zeroed().assume_init() };
        // SAFETY: `CLOCK_REALTIME` fills `now`.
        if unsafe { libc::clock_gettime(libc::CLOCK_REALTIME, &raw mut now) } != 0 {
            return Err(SysInfoError::System(std::io::Error::last_os_error()));
        }
        let diff = (now.tv_sec as f64 - boot.tv_sec as f64)
            + (now.tv_nsec as f64 / 1_000_000_000.0 - boot.tv_usec as f64 / 1_000_000.0);
        Ok(if diff.is_finite() && diff >= 0.0 {
            diff
        } else {
            0.0
        })
    }

    #[cfg(target_os = "macos")]
    pub(super) fn cpus() -> Result<Vec<CpuInfo>, SysInfoError> {
        let count = sysctl_byname_u64(c"hw.logicalcpu")
            .or_else(|| sysctl_byname_u64(c"hw.ncpu"))
            .map(|n| n as usize)
            .unwrap_or_else(|| {
                std::thread::available_parallelism()
                    .map(std::num::NonZeroUsize::get)
                    .unwrap_or(1)
            })
            .clamp(1, MAX_CPU_COUNT);
        let model = sysctl_byname_string(c"machdep.cpu.brand_string")
            .unwrap_or_else(|| "unknown".to_owned());
        let speed_mhz = sysctl_byname_u64(c"hw.cpufrequency")
            .or_else(|| sysctl_byname_u64(c"hw.cpufrequency_max"))
            .map(|hz| (hz as f64) / 1_000_000.0)
            .unwrap_or(0.0);
        let times = macos_cpu_times(count);
        Ok((0..count)
            .enumerate()
            .map(|(idx, _)| {
                let mut cpu = CpuInfo::zero_times(model.clone(), speed_mhz, idx as u32);
                if let Some(&(user, nice, sys, idle)) = times.get(idx) {
                    cpu.user_ms = user;
                    cpu.nice_ms = nice;
                    cpu.sys_ms = sys;
                    cpu.idle_ms = idle;
                }
                cpu
            })
            .collect())
    }

    #[cfg(target_os = "macos")]
    fn macos_cpu_times(expected: usize) -> Vec<(u64, u64, u64, u64)> {
        // Per-CPU cumulative ticks via `host_processor_info` with
        // `PROCESSOR_CPU_LOAD_INFO` (libuv `uv_cpu_info` accounting):
        // cpu_ticks[USER], [SYSTEM], [IDLE], [NICE] per processor.
        unsafe extern "system" {
            fn host_processor_info(
                host: u32,
                flavor: u32,
                processor_count: *mut u32,
                processor_info: *mut *mut i32,
                processor_info_count: *mut u32,
            ) -> i32;
            fn vm_deallocate(task: u32, address: usize, size: usize) -> i32;
        }
        const PROCESSOR_CPU_LOAD_INFO: u32 = 2;
        const CPU_STATE_USER: usize = 0;
        const CPU_STATE_SYSTEM: usize = 1;
        const CPU_STATE_IDLE: usize = 2;
        const CPU_STATE_NICE: usize = 3;
        let host = MachHostPortGuard(unsafe { mach_host_self() });
        let mut processor_count: u32 = 0;
        let mut info: *mut i32 = ptr::null_mut();
        let mut info_count: u32 = 0;
        // SAFETY: all out-params are valid writable storage; the returned
        // buffer is released with vm_deallocate below.
        let kr = unsafe {
            host_processor_info(
                host.0,
                PROCESSOR_CPU_LOAD_INFO,
                &raw mut processor_count,
                &raw mut info,
                &raw mut info_count,
            )
        };
        if kr != libc::KERN_SUCCESS || info.is_null() {
            return Vec::new();
        }
        let ticks_total = info_count as usize;
        let total_bytes = ticks_total.saturating_mul(size_of::<i32>());
        if processor_count == 0 {
            // Still release the buffer host_processor_info allocated.
            #[allow(deprecated)]
            let task = unsafe { libc::mach_task_self() };
            // SAFETY: `info` was allocated by host_processor_info for
            // `total_bytes` bytes and is released exactly once here.
            unsafe {
                let _ = vm_deallocate(task, info as usize, total_bytes);
            }
            return Vec::new();
        }
        // SAFETY: on success `info` points to `ticks_total` i32 tick values
        // owned by the caller.
        let ticks: Vec<u32> =
            unsafe { std::slice::from_raw_parts(info.cast::<u32>(), ticks_total).to_vec() };
        #[allow(deprecated)]
        let task = unsafe { libc::mach_task_self() };
        // SAFETY: `info` was allocated by host_processor_info for
        // `total_bytes` bytes and is released exactly once here.
        unsafe {
            let _ = vm_deallocate(task, info as usize, total_bytes);
        }
        let hz = {
            // SAFETY: sysconf with a standard constant cannot fail badly.
            let raw = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
            u64::try_from(raw).ok().filter(|v| *v > 0).unwrap_or(100)
        };
        let to_ms = |ticks: u32| u64::from(ticks).saturating_mul(1000) / hz;
        let stride = ticks_total / processor_count as usize;
        if stride <= CPU_STATE_NICE {
            return Vec::new();
        }
        let count = (processor_count as usize).min(expected);
        (0..count)
            .map(|idx| {
                let base = idx * stride;
                let tick = |slot: usize| ticks.get(base + slot).copied().unwrap_or(0);
                (
                    to_ms(tick(CPU_STATE_USER)),
                    to_ms(tick(CPU_STATE_NICE)),
                    to_ms(tick(CPU_STATE_SYSTEM)),
                    to_ms(tick(CPU_STATE_IDLE)),
                )
            })
            .collect()
    }

    #[cfg(target_os = "macos")]
    unsafe extern "C" {
        fn mach_host_self() -> libc::mach_port_t;
        fn mach_port_deallocate(
            task: libc::mach_port_t,
            name: libc::mach_port_t,
        ) -> libc::kern_return_t;
    }

    #[cfg(target_os = "macos")]
    struct MachHostPortGuard(libc::mach_port_t);

    #[cfg(target_os = "macos")]
    impl Drop for MachHostPortGuard {
        fn drop(&mut self) {
            if self.0 != 0 {
                // SAFETY: `self.0` is a host send right returned by `mach_host_self()`.
                #[allow(deprecated)]
                unsafe {
                    let _ = mach_port_deallocate(libc::mach_task_self(), self.0);
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn memory() -> Result<MemoryInfo, SysInfoError> {
        let total_bytes = sysctl_byname_u64(c"hw.memsize")
            .ok_or_else(|| SysInfoError::System(std::io::Error::last_os_error()))?;
        let page_size = sysctl_byname_u64(c"hw.pagesize").unwrap_or(4096);

        // SAFETY: `mach_host_self` returns a Mach send right released by `MachHostPortGuard`.
        let host = MachHostPortGuard(unsafe { mach_host_self() });
        let mut vm_stat: libc::vm_statistics64 = unsafe { MaybeUninit::zeroed().assume_init() };
        let mut count = libc::HOST_VM_INFO64_COUNT;
        // SAFETY: `host_statistics64` populates `vm_stat` up to `HOST_VM_INFO64_COUNT`.
        let kr = unsafe {
            libc::host_statistics64(
                host.0,
                libc::HOST_VM_INFO64,
                (&raw mut vm_stat).cast(),
                &raw mut count,
            )
        };
        if kr != libc::KERN_SUCCESS {
            return Err(SysInfoError::System(std::io::Error::from_raw_os_error(kr)));
        }

        let free_bytes = u64::from(vm_stat.free_count)
            .saturating_mul(page_size)
            .min(total_bytes);
        let available_pages = u64::from(vm_stat.free_count)
            .saturating_add(u64::from(vm_stat.inactive_count))
            .saturating_add(u64::from(vm_stat.purgeable_count));
        let available_bytes = available_pages.saturating_mul(page_size).min(total_bytes);
        let used_bytes = total_bytes.saturating_sub(available_bytes);

        let mut swap: libc::xsw_usage = unsafe { MaybeUninit::zeroed().assume_init() };
        let mut swap_len = size_of::<libc::xsw_usage>();
        let (swap_total_bytes, swap_free_bytes) = if unsafe {
            libc::sysctlbyname(
                c"vm.swapusage".as_ptr(),
                (&raw mut swap).cast(),
                &raw mut swap_len,
                ptr::null_mut(),
                0,
            )
        } == 0
            && swap_len == size_of::<libc::xsw_usage>()
        {
            (swap.xsu_total, swap.xsu_avail.min(swap.xsu_total))
        } else {
            (0, 0)
        };

        Ok(MemoryInfo {
            total_bytes,
            free_bytes,
            available_bytes,
            used_bytes,
            swap_total_bytes,
            swap_free_bytes,
        })
    }

    #[cfg(target_os = "freebsd")]
    pub(super) fn cpus() -> Result<Vec<CpuInfo>, SysInfoError> {
        let count = sysctl_byname_u64(c"hw.ncpu")
            .map(|n| n as usize)
            .unwrap_or_else(|| {
                std::thread::available_parallelism()
                    .map(std::num::NonZeroUsize::get)
                    .unwrap_or(1)
            })
            .clamp(1, MAX_CPU_COUNT);
        let model = sysctl_byname_string(c"hw.model").unwrap_or_else(|| "unknown".to_owned());
        let speed_mhz = sysctl_byname_u64(c"hw.clockrate")
            .or_else(|| sysctl_byname_u64(c"dev.cpu.0.freq"))
            .map(|mhz| mhz as f64)
            .unwrap_or(0.0);
        Ok((0..count)
            .map(|idx| CpuInfo::zero_times(model.clone(), speed_mhz, idx as u32))
            .collect())
    }

    #[cfg(target_os = "freebsd")]
    pub(super) fn memory() -> Result<MemoryInfo, SysInfoError> {
        let total_bytes = sysctl_byname_u64(c"hw.physmem")
            .ok_or_else(|| SysInfoError::System(std::io::Error::last_os_error()))?;
        let page_size = sysctl_byname_u64(c"hw.pagesize").unwrap_or(4096);
        let free_pages = sysctl_byname_u64(c"vm.stats.vm.v_free_count").unwrap_or(0);
        let inactive_pages = sysctl_byname_u64(c"vm.stats.vm.v_inactive_count").unwrap_or(0);
        let cache_pages = sysctl_byname_u64(c"vm.stats.vm.v_cache_count").unwrap_or(0);

        let free_bytes = free_pages.saturating_mul(page_size).min(total_bytes);
        let available_bytes = free_pages
            .saturating_add(inactive_pages)
            .saturating_add(cache_pages)
            .saturating_mul(page_size)
            .min(total_bytes);
        let used_bytes = total_bytes.saturating_sub(available_bytes);

        let swap_total_bytes = sysctl_byname_u64(c"vm.swap_total").unwrap_or(0);
        let swap_reserved = sysctl_byname_u64(c"vm.swap_reserved").unwrap_or(0);
        let swap_free_bytes = swap_total_bytes.saturating_sub(swap_reserved);

        Ok(MemoryInfo {
            total_bytes,
            free_bytes,
            available_bytes,
            used_bytes,
            swap_total_bytes,
            swap_free_bytes,
        })
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "freebsd")))]
    pub(super) fn uptime() -> Result<f64, SysInfoError> {
        Err(SysInfoError::Unsupported)
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "freebsd")))]
    pub(super) fn cpus() -> Result<Vec<CpuInfo>, SysInfoError> {
        Err(SysInfoError::Unsupported)
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "freebsd")))]
    pub(super) fn memory() -> Result<MemoryInfo, SysInfoError> {
        Err(SysInfoError::Unsupported)
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod platform {
    use std::collections::{BTreeMap, HashSet};
    use std::mem::size_of;
    use std::net::{Ipv4Addr, Ipv6Addr};
    use std::ptr;

    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_NO_DATA, ERROR_SUCCESS};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_INCLUDE_PREFIX, GetAdaptersAddresses, IF_TYPE_SOFTWARE_LOOPBACK,
        IP_ADAPTER_ADDRESSES_LH, IP_ADAPTER_UNICAST_ADDRESS_LH,
    };
    use windows_sys::Win32::Networking::WinSock::{
        AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR, SOCKADDR_IN, SOCKADDR_IN6,
    };
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD, REG_SZ, RegCloseKey, RegOpenKeyExW,
        RegQueryValueExW,
    };
    use windows_sys::Win32::System::SystemInformation::{
        ComputerNameDnsHostname, GetComputerNameExW, GetSystemInfo, GetTickCount64,
        GlobalMemoryStatusEx, MEMORYSTATUSEX, SYSTEM_INFO,
    };
    use windows_sys::Win32::System::Threading::{ALL_PROCESSOR_GROUPS, GetActiveProcessorCount};

    use super::{
        CpuInfo, DiskUsage, IpFamily, MAX_CPU_COUNT, MAX_NET_INTERFACES, MAX_UNICAST_PER_ADAPTER,
        MemoryInfo, NetworkInterfaceInfo, SysInfoError, format_mac,
    };

    struct RegKeyGuard(HKEY);

    impl Drop for RegKeyGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` was opened via `RegOpenKeyExW`.
                unsafe {
                    let _ = RegCloseKey(self.0);
                }
            }
        }
    }

    fn to_wide_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe fn wide_ptr_to_string(ptr: *const u16, max_units: usize) -> String {
        if ptr.is_null() || max_units == 0 {
            return String::new();
        }
        let mut units = Vec::new();
        let byte_ptr = ptr.cast::<u8>();
        for i in 0..max_units {
            // SAFETY: caller guarantees `ptr` has at least `max_units` `u16` elements
            // (possibly unaligned) within the adapter buffer.
            let ch = unsafe { ptr::read_unaligned(byte_ptr.add(i * 2).cast::<u16>()) };
            if ch == 0 {
                break;
            }
            units.push(ch);
        }
        String::from_utf16_lossy(&units)
    }

    fn ptr_range_in_bounds(ptr: *const u8, size: usize, base: usize, end: usize) -> Option<usize> {
        if ptr.is_null() {
            return None;
        }
        let addr = ptr as usize;
        let ptr_end = addr.checked_add(size)?;
        if addr >= base && ptr_end <= end {
            Some(end - addr)
        } else {
            None
        }
    }

    pub(super) fn hostname() -> Result<String, SysInfoError> {
        let mut len: u32 = 256;
        let mut buf = vec![0u16; len as usize];
        // SAFETY: `buf` has capacity `len` u16 elements.
        if unsafe { GetComputerNameExW(ComputerNameDnsHostname, buf.as_mut_ptr(), &raw mut len) }
            != 0
        {
            let valid = (len as usize).min(buf.len());
            return Ok(String::from_utf16_lossy(&buf[..valid]));
        }
        if len > 256 && len <= 4096 {
            buf.resize(len as usize, 0);
            if unsafe {
                GetComputerNameExW(ComputerNameDnsHostname, buf.as_mut_ptr(), &raw mut len)
            } != 0
            {
                let valid = (len as usize).min(buf.len());
                return Ok(String::from_utf16_lossy(&buf[..valid]));
            }
        }
        Err(SysInfoError::System(std::io::Error::last_os_error()))
    }

    pub(super) fn uptime() -> Result<f64, SysInfoError> {
        // SAFETY: `GetTickCount64` takes no parameters and returns ms since boot.
        let ms = unsafe { GetTickCount64() };
        Ok((ms as f64) / 1000.0)
    }

    fn read_cpu_reg(index: usize) -> (Option<String>, Option<f64>) {
        let subkey = to_wide_nul(&format!(
            "HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\{index}"
        ));
        let mut hkey: HKEY = ptr::null_mut();
        // SAFETY: `subkey` is NUL-terminated UTF-16.
        if unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                subkey.as_ptr(),
                0,
                KEY_READ,
                &raw mut hkey,
            )
        } != ERROR_SUCCESS
        {
            return (None, None);
        }
        let _guard = RegKeyGuard(hkey);

        let name_val = to_wide_nul("ProcessorNameString");
        let mut ty: u32 = 0;
        let mut byte_len: u32 = 512;
        let mut str_buf = vec![0u16; 256];
        let model = if unsafe {
            RegQueryValueExW(
                hkey,
                name_val.as_ptr(),
                ptr::null(),
                &raw mut ty,
                str_buf.as_mut_ptr().cast(),
                &raw mut byte_len,
            )
        } == ERROR_SUCCESS
            && ty == REG_SZ
        {
            let units = (byte_len as usize / 2).min(str_buf.len());
            let slice = &str_buf[..units];
            let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
            let trimmed = String::from_utf16_lossy(&slice[..end]).trim().to_owned();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        } else {
            None
        };

        let mhz_val = to_wide_nul("~MHz");
        let mut mhz_raw: u32 = 0;
        let mut mhz_len = size_of::<u32>() as u32;
        let speed_mhz = if unsafe {
            RegQueryValueExW(
                hkey,
                mhz_val.as_ptr(),
                ptr::null(),
                &raw mut ty,
                (&raw mut mhz_raw).cast(),
                &raw mut mhz_len,
            )
        } == ERROR_SUCCESS
            && ty == REG_DWORD
            && mhz_len == size_of::<u32>() as u32
        {
            Some(f64::from(mhz_raw))
        } else {
            None
        };

        (model, speed_mhz)
    }

    pub(super) fn cpus() -> Result<Vec<CpuInfo>, SysInfoError> {
        let mut sys_info = SYSTEM_INFO::default();
        // SAFETY: `sys_info` is a valid `SYSTEM_INFO`.
        unsafe { GetSystemInfo(&raw mut sys_info) };
        // `GetSystemInfo.dwNumberOfProcessors` is the current processor group
        // (at most 64). `GetActiveProcessorCount(ALL_PROCESSOR_GROUPS)` counts
        // every logical CPU.
        // SAFETY: `ALL_PROCESSOR_GROUPS` is the documented group sentinel.
        let active = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) } as usize;
        let fallback = sys_info.dwNumberOfProcessors as usize;
        let count = if active == 0 { fallback } else { active }.clamp(1, MAX_CPU_COUNT);
        let (fallback_model, fallback_mhz) = read_cpu_reg(0);
        let times = windows_cpu_times(count);
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let (model, mhz) = if i == 0 {
                (fallback_model.clone(), fallback_mhz)
            } else {
                read_cpu_reg(i)
            };
            let mut cpu = CpuInfo::zero_times(
                model
                    .or_else(|| fallback_model.clone())
                    .unwrap_or_else(|| "unknown".to_owned()),
                mhz.or(fallback_mhz).unwrap_or(0.0),
                i as u32,
            );
            if let Some(&(user, sys, idle, irq)) = times.get(i) {
                cpu.user_ms = user;
                cpu.sys_ms = sys;
                cpu.idle_ms = idle;
                cpu.irq_ms = irq;
            }
            out.push(cpu);
        }
        Ok(out)
    }

    /// Per-processor cumulative times `(user_ms, sys_ms, idle_ms, irq_ms)`
    /// from `NtQuerySystemInformation(SystemProcessorPerformanceInformation)`
    /// (100ns units), matching libuv's `uv_cpu_info` accounting: `KernelTime`
    /// includes `IdleTime`, so system time excludes idle.
    fn windows_cpu_times(count: usize) -> Vec<(u64, u64, u64, u64)> {
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct ProcessorPerformance {
            idle_time: i64,
            kernel_time: i64,
            user_time: i64,
            dpc_time: i64,
            interrupt_time: i64,
            interrupt_count: u32,
        }
        #[link(name = "ntdll")]
        unsafe extern "system" {
            fn NtQuerySystemInformation(
                info_class: u32,
                info: *mut core::ffi::c_void,
                info_length: u32,
                return_length: *mut u32,
            ) -> i32;
        }
        const SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION: u32 = 8;
        let mut buffer: Vec<ProcessorPerformance> = Vec::new();
        {
            buffer.resize(
                count,
                ProcessorPerformance {
                    idle_time: 0,
                    kernel_time: 0,
                    user_time: 0,
                    dpc_time: 0,
                    interrupt_time: 0,
                    interrupt_count: 0,
                },
            );
            let needed = (buffer.len() * size_of::<ProcessorPerformance>()) as u32;
            let mut returned: u32 = 0;
            // SAFETY: `buffer` is writable storage for `needed` bytes.
            let status = unsafe {
                NtQuerySystemInformation(
                    SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION,
                    buffer.as_mut_ptr().cast(),
                    needed,
                    &raw mut returned,
                )
            };
            if status == 0 {
                let present = ((returned as usize) / size_of::<ProcessorPerformance>())
                    .min(buffer.len())
                    .min(count);
                return buffer[..present]
                    .iter()
                    .map(|perf| {
                        let to_ms = |ticks: i64| u64::try_from(ticks).unwrap_or(0) / 10_000;
                        let sys_ticks = perf.kernel_time.saturating_sub(perf.idle_time).max(0);
                        (
                            to_ms(perf.user_time),
                            to_ms(sys_ticks),
                            to_ms(perf.idle_time),
                            to_ms(perf.interrupt_time),
                        )
                    })
                    .collect();
            }
            // STATUS_INFO_LENGTH_MISMATCH (-1073741820): grow once if the
            // kernel reports more processors than the outline count.
            let required = (returned as usize) / size_of::<ProcessorPerformance>();
            if required > count && required <= MAX_CPU_COUNT {
                // SAFETY: `count` is a local binding; shadow it via the
                // loop's next sizing pass by resizing directly.
                buffer.resize(
                    required,
                    ProcessorPerformance {
                        idle_time: 0,
                        kernel_time: 0,
                        user_time: 0,
                        dpc_time: 0,
                        interrupt_time: 0,
                        interrupt_count: 0,
                    },
                );
                let needed = (buffer.len() * size_of::<ProcessorPerformance>()) as u32;
                let mut returned2: u32 = 0;
                // SAFETY: `buffer` is writable storage for `needed` bytes.
                let status = unsafe {
                    NtQuerySystemInformation(
                        SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION,
                        buffer.as_mut_ptr().cast(),
                        needed,
                        &raw mut returned2,
                    )
                };
                if status == 0 {
                    let present = ((returned2 as usize) / size_of::<ProcessorPerformance>())
                        .min(buffer.len());
                    return buffer[..present]
                        .iter()
                        .map(|perf| {
                            let to_ms = |ticks: i64| u64::try_from(ticks).unwrap_or(0) / 10_000;
                            let sys_ticks = perf.kernel_time.saturating_sub(perf.idle_time).max(0);
                            (
                                to_ms(perf.user_time),
                                to_ms(sys_ticks),
                                to_ms(perf.idle_time),
                                to_ms(perf.interrupt_time),
                            )
                        })
                        .collect();
                }
            }
        }
        Vec::new()
    }

    pub(super) fn memory() -> Result<MemoryInfo, SysInfoError> {
        let mut ms = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: `ms.dwLength` is set to `size_of::<MEMORYSTATUSEX>()`.
        if unsafe { GlobalMemoryStatusEx(&raw mut ms) } == 0 {
            return Err(SysInfoError::System(std::io::Error::last_os_error()));
        }
        let total_bytes = ms.ullTotalPhys;
        let free_bytes = ms.ullAvailPhys.min(total_bytes);
        let available_bytes = free_bytes;
        let used_bytes = total_bytes.saturating_sub(available_bytes);
        let swap_total_bytes = ms.ullTotalPageFile.saturating_sub(ms.ullTotalPhys);
        let swap_free_bytes = ms
            .ullAvailPageFile
            .saturating_sub(ms.ullAvailPhys)
            .min(swap_total_bytes);
        Ok(MemoryInfo {
            total_bytes,
            free_bytes,
            available_bytes,
            used_bytes,
            swap_total_bytes,
            swap_free_bytes,
        })
    }

    pub(super) fn disk_usage(path: &str) -> Result<DiskUsage, SysInfoError> {
        let wide = to_wide_nul(path);
        let mut avail: u64 = 0;
        let mut total: u64 = 0;
        let mut free: u64 = 0;
        // SAFETY: `wide` is NUL-terminated UTF-16 and output pointers are valid.
        if unsafe {
            GetDiskFreeSpaceExW(wide.as_ptr(), &raw mut avail, &raw mut total, &raw mut free)
        } == 0
        {
            return Err(SysInfoError::System(std::io::Error::last_os_error()));
        }
        Ok(DiskUsage {
            path: path.to_owned(),
            total_bytes: total,
            free_bytes: free,
            available_bytes: avail,
            used_bytes: total.saturating_sub(free),
        })
    }

    pub(super) fn loadavg() -> Result<[f64; 3], SysInfoError> {
        Ok([0.0, 0.0, 0.0])
    }

    pub(super) fn kernel_release() -> Result<String, SysInfoError> {
        Ok(crate::os::release::release().kernel_version)
    }

    pub(super) fn kernel_version() -> Result<String, SysInfoError> {
        kernel_release()
    }

    fn priority_class(priority: i32) -> u32 {
        use windows_sys::Win32::System::Threading::{
            ABOVE_NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS, HIGH_PRIORITY_CLASS,
            IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, REALTIME_PRIORITY_CLASS,
        };
        if priority <= -15 {
            REALTIME_PRIORITY_CLASS
        } else if priority < -7 {
            HIGH_PRIORITY_CLASS
        } else if priority < 0 {
            ABOVE_NORMAL_PRIORITY_CLASS
        } else if priority == 0 {
            NORMAL_PRIORITY_CLASS
        } else if priority >= 19 {
            IDLE_PRIORITY_CLASS
        } else {
            BELOW_NORMAL_PRIORITY_CLASS
        }
    }

    fn priority_value(class: u32) -> i32 {
        use windows_sys::Win32::System::Threading::{
            ABOVE_NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS, HIGH_PRIORITY_CLASS,
            IDLE_PRIORITY_CLASS, REALTIME_PRIORITY_CLASS,
        };
        match class {
            REALTIME_PRIORITY_CLASS => -20,
            HIGH_PRIORITY_CLASS => -14,
            ABOVE_NORMAL_PRIORITY_CLASS => -7,
            BELOW_NORMAL_PRIORITY_CLASS => 10,
            IDLE_PRIORITY_CLASS => 19,
            _ => 0,
        }
    }

    struct ProcessHandleGuard(windows_sys::Win32::Foundation::HANDLE);

    impl Drop for ProcessHandleGuard {
        fn drop(&mut self) {
            // The `GetCurrentProcess()` pseudo-handle (pid == 0) is owned by
            // the kernel's per-process table and must never be closed.
            if !self.0.is_null() && self.0 as isize != -1 {
                // SAFETY: handle was opened by OpenProcess in this module.
                unsafe {
                    windows_sys::Win32::Foundation::CloseHandle(self.0);
                }
            }
        }
    }

    fn open_process_for_priority(
        pid: i32,
        write_access: bool,
    ) -> Result<ProcessHandleGuard, SysInfoError> {
        use windows_sys::Win32::System::Threading::{
            GetCurrentProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SET_INFORMATION,
        };
        if pid < 0 {
            // Negative pids are invalid for priority queries (EINVAL).
            return Err(SysInfoError::System(std::io::Error::from_raw_os_error(22)));
        }
        if pid == 0 {
            return Ok(ProcessHandleGuard(unsafe { GetCurrentProcess() }));
        }
        let access = if write_access {
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION
        } else {
            PROCESS_QUERY_LIMITED_INFORMATION
        };
        // SAFETY: OpenProcess with the requested access on a numeric pid.
        let handle = unsafe { OpenProcess(access, 0, pid as u32) };
        if handle.is_null() {
            let err = std::io::Error::last_os_error();
            // `OpenProcess` on a nonexistent pid fails with
            // `ERROR_INVALID_PARAMETER` (87); libuv/Node report ESRCH.
            if err.raw_os_error() == Some(87) {
                return Err(SysInfoError::System(std::io::Error::from_raw_os_error(3)));
            }
            return Err(SysInfoError::System(err));
        }
        Ok(ProcessHandleGuard(handle))
    }

    pub(super) fn get_priority(pid: i32) -> Result<i32, SysInfoError> {
        use windows_sys::Win32::System::Threading::GetPriorityClass;
        let handle = open_process_for_priority(pid, false)?;
        // SAFETY: handle is a live process handle owned by the guard.
        let class = unsafe { GetPriorityClass(handle.0) };
        if class == 0 {
            return Err(SysInfoError::System(std::io::Error::last_os_error()));
        }
        Ok(priority_value(class))
    }

    pub(super) fn set_priority(pid: i32, priority: i32) -> Result<(), SysInfoError> {
        use windows_sys::Win32::System::Threading::SetPriorityClass;
        let handle = open_process_for_priority(pid, true)?;
        // SAFETY: handle is a live process handle owned by the guard.
        if unsafe { SetPriorityClass(handle.0, priority_class(priority)) } == 0 {
            return Err(SysInfoError::System(std::io::Error::last_os_error()));
        }
        Ok(())
    }

    pub(super) fn process_cpu_times() -> Result<(u64, u64), SysInfoError> {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        let mut creation: FILETIME = unsafe { std::mem::zeroed() };
        let mut exit: FILETIME = unsafe { std::mem::zeroed() };
        let mut kernel: FILETIME = unsafe { std::mem::zeroed() };
        let mut user: FILETIME = unsafe { std::mem::zeroed() };
        // SAFETY: all four FILETIME out-params are valid writable storage.
        let rc = unsafe {
            GetProcessTimes(
                GetCurrentProcess(),
                &raw mut creation,
                &raw mut exit,
                &raw mut kernel,
                &raw mut user,
            )
        };
        if rc == 0 {
            return Err(SysInfoError::System(std::io::Error::last_os_error()));
        }
        let to_us = |ft: FILETIME| -> u64 {
            let ticks = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
            ticks / 10
        };
        Ok((to_us(user), to_us(kernel)))
    }

    pub(super) fn thread_cpu_times() -> Result<(u64, u64), SysInfoError> {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
        let mut creation: FILETIME = unsafe { std::mem::zeroed() };
        let mut exit: FILETIME = unsafe { std::mem::zeroed() };
        let mut kernel: FILETIME = unsafe { std::mem::zeroed() };
        let mut user: FILETIME = unsafe { std::mem::zeroed() };
        // SAFETY: all four FILETIME out-params are valid writable storage.
        let rc = unsafe {
            GetThreadTimes(
                GetCurrentThread(),
                &raw mut creation,
                &raw mut exit,
                &raw mut kernel,
                &raw mut user,
            )
        };
        if rc == 0 {
            return Err(SysInfoError::System(std::io::Error::last_os_error()));
        }
        let to_us = |ft: FILETIME| -> u64 {
            let ticks = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
            ticks / 10
        };
        Ok((to_us(user), to_us(kernel)))
    }

    pub(super) fn process_memory_bytes() -> Result<(u64, u64), SysInfoError> {
        use windows_sys::Win32::System::Threading::GetCurrentProcess;

        // `PROCESS_MEMORY_COUNTERS`/`K32GetProcessMemoryInfo` live in the
        // windows-sys `Win32_System_ProcessStatus` feature, which is not
        // enabled for this crate; declare the ABI directly instead.
        #[repr(C)]
        struct ProcessMemoryCounters {
            cb: u32,
            page_fault_count: u32,
            peak_working_set_size: usize,
            working_set_size: usize,
            quota_peak_paged_pool_usage: usize,
            quota_paged_pool_usage: usize,
            quota_peak_non_paged_pool_usage: usize,
            quota_non_paged_pool_usage: usize,
            pagefile_usage: usize,
            peak_pagefile_usage: usize,
        }
        unsafe extern "system" {
            fn K32GetProcessMemoryInfo(
                process: windows_sys::Win32::Foundation::HANDLE,
                counters: *mut ProcessMemoryCounters,
                cb: u32,
            ) -> i32;
        }

        let mut counters: ProcessMemoryCounters = unsafe { std::mem::zeroed() };
        counters.cb = size_of::<ProcessMemoryCounters>() as u32;
        // SAFETY: `counters` is valid writable storage with cb initialized.
        let rc =
            unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &raw mut counters, counters.cb) };
        if rc == 0 {
            return Err(SysInfoError::System(std::io::Error::last_os_error()));
        }
        Ok((
            counters.working_set_size as u64,
            counters.peak_working_set_size as u64,
        ))
    }

    pub(super) fn network_interfaces()
    -> Result<BTreeMap<String, Vec<NetworkInterfaceInfo>>, SysInfoError> {
        Ok(super::ordered_interfaces_to_map(
            network_interfaces_ordered()?,
        ))
    }

    pub(super) fn network_interfaces_ordered()
    -> Result<Vec<(String, Vec<NetworkInterfaceInfo>)>, SysInfoError> {
        const MAX_BUF_BYTES: u32 = 16 * 1024 * 1024;
        let mut buf_len: u32 = 16 * 1024;
        let mut buffer: Vec<u8> = Vec::new();
        let mut succeeded = false;
        for _ in 0..4 {
            if buf_len == 0 {
                buf_len = 16 * 1024;
            }
            buffer.resize(buf_len as usize, 0);
            // SAFETY: `buffer` has length `buf_len`.
            let rc = unsafe {
                GetAdaptersAddresses(
                    u32::from(AF_UNSPEC),
                    GAA_FLAG_INCLUDE_PREFIX,
                    ptr::null(),
                    buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>(),
                    &raw mut buf_len,
                )
            };
            if rc == ERROR_SUCCESS {
                succeeded = true;
                break;
            }
            if rc == ERROR_NO_DATA {
                return Ok(Vec::new());
            }
            if rc == ERROR_BUFFER_OVERFLOW && buf_len <= MAX_BUF_BYTES {
                continue;
            }
            return Err(SysInfoError::System(std::io::Error::from_raw_os_error(
                rc as i32,
            )));
        }
        if !succeeded {
            return Err(SysInfoError::System(std::io::Error::from_raw_os_error(
                ERROR_BUFFER_OVERFLOW as i32,
            )));
        }

        let valid_len = (buf_len as usize).min(buffer.len());
        if valid_len < size_of::<IP_ADAPTER_ADDRESSES_LH>() {
            return Ok(Vec::new());
        }
        let base = buffer.as_ptr() as usize;
        let end = base + valid_len;

        let mut out: Vec<(String, Vec<NetworkInterfaceInfo>)> = Vec::new();
        let mut cur = buffer.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        let mut seen_adapters = HashSet::new();
        let mut adapter_count = 0usize;
        while !cur.is_null() && adapter_count < MAX_NET_INTERFACES {
            if ptr_range_in_bounds(
                cur.cast::<u8>(),
                size_of::<IP_ADAPTER_ADDRESSES_LH>(),
                base,
                end,
            )
            .is_none()
                || !seen_adapters.insert(cur as usize)
            {
                break;
            }
            adapter_count += 1;
            // SAFETY: `cur` lies inside `buffer[..valid_len]` for `size_of::<IP_ADAPTER_ADDRESSES_LH>()` bytes.
            let adapter = unsafe { ptr::read_unaligned(cur) };
            cur = adapter.Next;

            let friendly = if let Some(avail_bytes) = ptr_range_in_bounds(
                adapter.FriendlyName.cast::<u8>(),
                size_of::<u16>(),
                base,
                end,
            ) {
                let max_units = (avail_bytes / size_of::<u16>()).min(1024);
                // SAFETY: `FriendlyName` has at least `max_units` `u16` elements inside `buffer`.
                unsafe { wide_ptr_to_string(adapter.FriendlyName, max_units) }
            } else {
                String::new()
            };
            let name = if !friendly.is_empty() {
                friendly
            } else if let Some(avail_bytes) =
                ptr_range_in_bounds(adapter.AdapterName.cast::<u8>(), 1, base, end)
            {
                let max_bytes = avail_bytes.min(1024);
                // SAFETY: `AdapterName` lies inside `buffer` for at least `max_bytes` bytes.
                let slice = unsafe {
                    std::slice::from_raw_parts(adapter.AdapterName.cast::<u8>(), max_bytes)
                };
                let nul_pos = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
                String::from_utf8_lossy(&slice[..nul_pos]).into_owned()
            } else {
                continue;
            };

            let mac_len =
                (adapter.PhysicalAddressLength as usize).min(adapter.PhysicalAddress.len());
            let mac = format_mac(&adapter.PhysicalAddress[..mac_len]);
            let internal = adapter.IfType == IF_TYPE_SOFTWARE_LOOPBACK;

            let mut unicast = adapter.FirstUnicastAddress;
            let mut seen_unicast = HashSet::new();
            let mut addr_count = 0usize;
            while !unicast.is_null() && addr_count < MAX_UNICAST_PER_ADAPTER {
                if ptr_range_in_bounds(
                    unicast.cast::<u8>(),
                    size_of::<IP_ADAPTER_UNICAST_ADDRESS_LH>(),
                    base,
                    end,
                )
                .is_none()
                    || !seen_unicast.insert(unicast as usize)
                {
                    break;
                }
                addr_count += 1;
                // SAFETY: `unicast` lies inside `buffer[..valid_len]` for `size_of::<IP_ADAPTER_UNICAST_ADDRESS_LH>()` bytes.
                let uni = unsafe { ptr::read_unaligned(unicast) };
                unicast = uni.Next;

                let sa_ptr = uni.Address.lpSockaddr;
                let sa_len = uni.Address.iSockaddrLength;
                if sa_ptr.is_null()
                    || sa_len < size_of::<SOCKADDR>() as i32
                    || ptr_range_in_bounds(sa_ptr.cast::<u8>(), sa_len as usize, base, end)
                        .is_none()
                {
                    continue;
                }
                // SAFETY: `sa_len >= size_of::<SOCKADDR>()` and `sa_ptr..sa_ptr + sa_len` in bounds checked above.
                let family = unsafe { ptr::read_unaligned(sa_ptr) }.sa_family;
                if family == AF_INET && sa_len >= size_of::<SOCKADDR_IN>() as i32 {
                    // SAFETY: `sa_len >= size_of::<SOCKADDR_IN>()` and in bounds checked above.
                    let sin = unsafe { ptr::read_unaligned(sa_ptr.cast::<SOCKADDR_IN>()) };
                    let b = unsafe { sin.sin_addr.S_un.S_un_b };
                    let addr = Ipv4Addr::new(b.s_b1, b.s_b2, b.s_b3, b.s_b4);
                    let (netmask, cidr) = if uni.OnLinkPrefixLength <= 32 {
                        let prefix = uni.OnLinkPrefixLength;
                        let mask_bits = if prefix == 0 {
                            0u32
                        } else {
                            !0u32 << (32 - u32::from(prefix))
                        };
                        (Ipv4Addr::from(mask_bits), Some(format!("{addr}/{prefix}")))
                    } else {
                        (Ipv4Addr::UNSPECIFIED, None)
                    };
                    super::push_ordered_interface(
                        &mut out,
                        name.clone(),
                        NetworkInterfaceInfo {
                            address: addr.to_string(),
                            netmask: netmask.to_string(),
                            family: IpFamily::IPv4,
                            mac: mac.clone(),
                            internal,
                            cidr,
                            scope_id: None,
                        },
                    );
                } else if family == AF_INET6 && sa_len >= size_of::<SOCKADDR_IN6>() as i32 {
                    // SAFETY: `sa_len >= size_of::<SOCKADDR_IN6>()` and in bounds checked above.
                    let sin6 = unsafe { ptr::read_unaligned(sa_ptr.cast::<SOCKADDR_IN6>()) };
                    let addr = Ipv6Addr::from(unsafe { sin6.sin6_addr.u.Byte });
                    let scope_id = unsafe { sin6.Anonymous.sin6_scope_id };
                    let (netmask, cidr) = if uni.OnLinkPrefixLength <= 128 {
                        let prefix = uni.OnLinkPrefixLength;
                        let mask_bits = if prefix == 0 {
                            0u128
                        } else {
                            !0u128 << (128 - u32::from(prefix))
                        };
                        (Ipv6Addr::from(mask_bits), Some(format!("{addr}/{prefix}")))
                    } else {
                        (Ipv6Addr::UNSPECIFIED, None)
                    };
                    super::push_ordered_interface(
                        &mut out,
                        name.clone(),
                        NetworkInterfaceInfo {
                            address: addr.to_string(),
                            netmask: netmask.to_string(),
                            family: IpFamily::IPv6,
                            mac: mac.clone(),
                            internal,
                            cidr,
                            scope_id: Some(scope_id),
                        },
                    );
                }
            }
        }
        Ok(out)
    }
}

#[cfg(not(any(unix, target_os = "windows")))]
mod platform {
    use std::collections::BTreeMap;

    use super::{CpuInfo, DiskUsage, MemoryInfo, NetworkInterfaceInfo, SysInfoError};

    pub(super) fn hostname() -> Result<String, SysInfoError> {
        Err(SysInfoError::Unsupported)
    }

    pub(super) fn uptime() -> Result<f64, SysInfoError> {
        Err(SysInfoError::Unsupported)
    }

    pub(super) fn cpus() -> Result<Vec<CpuInfo>, SysInfoError> {
        Err(SysInfoError::Unsupported)
    }

    pub(super) fn memory() -> Result<MemoryInfo, SysInfoError> {
        Err(SysInfoError::Unsupported)
    }

    pub(super) fn disk_usage(_path: &str) -> Result<DiskUsage, SysInfoError> {
        Err(SysInfoError::Unsupported)
    }

    pub(super) fn loadavg() -> Result<[f64; 3], SysInfoError> {
        Err(SysInfoError::Unsupported)
    }

    pub(super) fn network_interfaces()
    -> Result<BTreeMap<String, Vec<NetworkInterfaceInfo>>, SysInfoError> {
        Err(SysInfoError::Unsupported)
    }

    pub(super) fn network_interfaces_ordered()
    -> Result<Vec<(String, Vec<NetworkInterfaceInfo>)>, SysInfoError> {
        Err(SysInfoError::Unsupported)
    }

    pub(super) fn kernel_release() -> Result<String, SysInfoError> {
        Err(SysInfoError::Unsupported)
    }

    pub(super) fn kernel_version() -> Result<String, SysInfoError> {
        Err(SysInfoError::Unsupported)
    }

    pub(super) fn get_priority(_pid: i32) -> Result<i32, SysInfoError> {
        Err(SysInfoError::Unsupported)
    }

    pub(super) fn set_priority(_pid: i32, _priority: i32) -> Result<(), SysInfoError> {
        Err(SysInfoError::Unsupported)
    }

    pub(super) fn process_cpu_times() -> Result<(u64, u64), SysInfoError> {
        Err(SysInfoError::Unsupported)
    }

    pub(super) fn thread_cpu_times() -> Result<(u64, u64), SysInfoError> {
        Err(SysInfoError::Unsupported)
    }

    pub(super) fn process_memory_bytes() -> Result<(u64, u64), SysInfoError> {
        Err(SysInfoError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_uptime_samples() {
        assert!((parse_proc_uptime("12345.67 8910.11\n").unwrap() - 12345.67).abs() < 1e-6);
        assert_eq!(parse_proc_uptime("0.00 0.00").unwrap(), 0.0);
        assert!(parse_proc_uptime("").is_err());
        assert!(parse_proc_uptime("-5.0 0.0").is_err());
        assert!(parse_proc_uptime("NaN 0.0").is_err());
    }

    #[test]
    fn parses_proc_meminfo_samples() {
        let sample = "\
MemTotal:       16384000 kB
MemFree:         2048000 kB
MemAvailable:    8192000 kB
Buffers:          512000 kB
Cached:          4096000 kB
SwapTotal:       4096000 kB
SwapFree:        3072000 kB
";
        let mem = parse_proc_meminfo(sample).expect("parse meminfo");
        assert_eq!(mem.total_bytes, 16_384_000 * 1024);
        assert_eq!(mem.free_bytes, 2_048_000 * 1024);
        assert_eq!(mem.available_bytes, 8_192_000 * 1024);
        assert_eq!(mem.used_bytes, (16_384_000 - 8_192_000) * 1024);
        assert_eq!(mem.swap_total_bytes, 4_096_000 * 1024);
        assert_eq!(mem.swap_free_bytes, 3_072_000 * 1024);

        let no_avail = "MemTotal: 1000 kB\nMemFree: 200 kB\nBuffers: 100 kB\nCached: 300 kB\n";
        let mem2 = parse_proc_meminfo(no_avail).expect("fallback available");
        assert_eq!(mem2.available_bytes, 600 * 1024);
        assert_eq!(mem2.used_bytes, 400 * 1024);

        assert!(parse_proc_meminfo("MemFree: 100 kB\n").is_err());
    }

    #[test]
    fn parses_proc_cpuinfo_x86_and_arm() {
        let x86 = "\
processor\t: 0
model name\t: AMD Ryzen 9 7950X
cpu MHz\t\t: 4500.125

processor\t: 1
model name\t: AMD Ryzen 9 7950X
cpu MHz\t\t: 4500.250
";
        let cpus = parse_proc_cpuinfo(x86);
        assert_eq!(cpus.len(), 2);
        assert_eq!(cpus[0].logical_index, 0);
        assert_eq!(cpus[0].model, "AMD Ryzen 9 7950X");
        assert!((cpus[0].speed_mhz - 4500.125).abs() < 1e-6);
        assert_eq!(cpus[1].logical_index, 1);

        let arm = "\
processor\t: 0
BogoMIPS\t: 48.00

processor\t: 1
BogoMIPS\t: 48.00

Hardware\t: BCM2835
Model\t\t: Raspberry Pi 4 Model B
";
        let arm_cpus = parse_proc_cpuinfo(arm);
        assert_eq!(arm_cpus.len(), 2);
        // Trailing global `Model` applies retroactively to every CPU.
        assert_eq!(arm_cpus[0].model, "Raspberry Pi 4 Model B");
        assert_eq!(arm_cpus[1].model, "Raspberry Pi 4 Model B");
        assert_eq!(arm_cpus[0].speed_mhz, 0.0);
    }

    #[test]
    fn parses_proc_cpuinfo_aarch64_without_model_name() {
        // Realistic Linux AArch64 /proc/cpuinfo (e.g. Neoverse / Graviton):
        // no `model name`, no `Model`/`Hardware` — model must be synthesized
        // from the ARM identity fields instead of falling back to "unknown".
        let aarch64 = "\
processor\t: 0
BogoMIPS\t: 200.00
Features\t: fp asimd evtstrm aes pmull sha1 sha2 crc32 atomics fphp asimdhp cpuid asimdrdm lrcpc dcpop asimddp
CPU implementer\t: 0x41
CPU architecture\t: 8
CPU variant\t: 0x3
CPU part\t: 0xd40
CPU revision\t: 1

processor\t: 1
BogoMIPS\t: 200.00
Features\t: fp asimd evtstrm aes pmull sha1 sha2 crc32 atomics fphp asimdhp cpuid asimdrdm lrcpc dcpop asimddp
CPU implementer\t: 0x41
CPU architecture\t: 8
CPU variant\t: 0x3
CPU part\t: 0xd40
CPU revision\t: 1
";
        let cpus = parse_proc_cpuinfo(aarch64);
        assert_eq!(cpus.len(), 2);
        assert_eq!(cpus[0].model, "ARMv8 (implementer 0x41, part 0xd40)");
        assert_eq!(cpus[1].model, "ARMv8 (implementer 0x41, part 0xd40)");
        assert_ne!(cpus[0].model, "unknown");

        // Only `CPU architecture` present: still a descriptive ARM model.
        let arch_only = "\
processor\t: 0
CPU architecture\t: 8
";
        let cpus = parse_proc_cpuinfo(arch_only);
        assert_eq!(cpus.len(), 1);
        assert_eq!(cpus[0].model, "ARMv8");

        // No identity fields at all: genuinely unknown.
        let bare = "processor\t: 0\nBogoMIPS\t: 48.00\n";
        let cpus = parse_proc_cpuinfo(bare);
        assert_eq!(cpus.len(), 1);
        assert_eq!(cpus[0].model, "unknown");
    }

    #[test]
    fn parse_proc_cpuinfo_bounds_model_length_and_cpu_count() {
        // Multi-byte `é` (2 bytes) proves truncation is UTF-8-safe.
        let huge = "é".repeat(4096);
        let mut content = String::new();
        for index in 0..(MAX_CPU_COUNT + 16) {
            content.push_str(&format!(
                "processor\t: {index}\nmodel name\t: {huge}\nCPU implementer\t: {huge}\n\n"
            ));
        }
        content.push_str(&format!("Hardware\t: {huge}\nModel\t: {huge}\n"));

        let cpus = parse_proc_cpuinfo(&content);
        assert!(
            cpus.len() <= MAX_CPU_COUNT,
            "cpu count must be capped at MAX_CPU_COUNT, got {}",
            cpus.len()
        );
        assert_eq!(cpus.len(), MAX_CPU_COUNT);
        assert!(
            cpus.iter()
                .all(|cpu| cpu.model.len() <= MAX_CPU_MODEL_BYTES),
            "every stored model must be truncated to <= MAX_CPU_MODEL_BYTES"
        );

        // Global Model/Hardware-only blocks inherit the bounded global.
        let global_only =
            format!("processor\t: 0\n\nprocessor\t: 1\nHardware\t: {huge}\nModel\t: {huge}\n");
        let cpus = parse_proc_cpuinfo(&global_only);
        assert_eq!(cpus.len(), 2);
        assert!(
            cpus.iter()
                .all(|cpu| cpu.model.len() <= MAX_CPU_MODEL_BYTES)
        );

        // Synthesized ARM models (from huge identity fields) are bounded too.
        let synthesized = format!(
            "processor\t: 0\nCPU implementer\t: {huge}\nCPU part\t: {huge}\nCPU architecture\t: {huge}\n"
        );
        let cpus = parse_proc_cpuinfo(&synthesized);
        assert_eq!(cpus.len(), 1);
        assert!(cpus[0].model.len() <= MAX_CPU_MODEL_BYTES);
    }

    #[test]
    fn parses_proc_stat_cpu_times() {
        let sample = "\
cpu  100 0 100 800 50 10 5 0 0 0
cpu0 50 10 40 400 25 5 5 0 0 0
cpu1 50 0 60 400 25 5 0 0 0 0
";
        let times = parse_proc_stat_cpu_times(sample, 100);
        assert_eq!(times.len(), 2);
        assert_eq!(times[0].logical_index, 0);
        assert_eq!(times[0].user_ms, 500);
        assert_eq!(times[0].nice_ms, 100);
        assert_eq!(times[0].sys_ms, 400);
        assert_eq!(times[0].idle_ms, 4250);
        assert_eq!(times[0].irq_ms, 100);
        assert_eq!(times[1].irq_ms, 50);
        // 250 Hz scaling halves millisecond values.
        let scaled = parse_proc_stat_cpu_times(sample, 250);
        assert_eq!(scaled[0].user_ms, 200);
    }

    #[test]
    fn disk_usage_validates_empty_and_nul() {
        assert!(matches!(disk_usage(""), Err(SysInfoError::InvalidInput(_))));
        assert!(matches!(
            disk_usage("bad\0path"),
            Err(SysInfoError::InvalidInput(_))
        ));
    }
}
