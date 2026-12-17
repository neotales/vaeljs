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

/// Parses Linux `/proc/cpuinfo` text into a list of [`CpuInfo`] descriptors.
#[must_use]
pub fn parse_proc_cpuinfo(content: &str) -> Vec<CpuInfo> {
    let mut out = Vec::new();
    let mut cur_index: Option<u32> = None;
    let mut cur_model: Option<String> = None;
    let mut cur_mhz: Option<f64> = None;
    let mut global_model: Option<String> = None;

    let flush = |out: &mut Vec<CpuInfo>,
                 cur_index: &mut Option<u32>,
                 cur_model: &mut Option<String>,
                 cur_mhz: &mut Option<f64>,
                 global_model: &Option<String>| {
        if let Some(idx) = cur_index.take() {
            let model = cur_model
                .take()
                .or_else(|| global_model.clone())
                .unwrap_or_else(|| "unknown".to_owned());
            let speed_mhz = cur_mhz
                .take()
                .filter(|v| v.is_finite() && *v >= 0.0)
                .unwrap_or(0.0);
            out.push(CpuInfo {
                model,
                speed_mhz,
                logical_index: idx,
            });
        } else {
            *cur_model = None;
            *cur_mhz = None;
        }
    };

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush(
                &mut out,
                &mut cur_index,
                &mut cur_model,
                &mut cur_mhz,
                &global_model,
            );
            continue;
        }
        let Some((raw_key, raw_val)) = trimmed.split_once(':') else {
            continue;
        };
        let key = raw_key.trim();
        let val = raw_val.trim();
        match key {
            "processor" => {
                if cur_index.is_some() {
                    flush(
                        &mut out,
                        &mut cur_index,
                        &mut cur_model,
                        &mut cur_mhz,
                        &global_model,
                    );
                }
                if let Ok(idx) = val.parse::<u32>() {
                    cur_index = Some(idx);
                }
            }
            "model name" | "Model" | "Hardware" | "Processor" => {
                if !val.is_empty() {
                    if key == "model name" || cur_model.is_none() {
                        cur_model = Some(val.to_owned());
                    }
                    if key == "Model" || key == "Hardware" {
                        global_model = Some(val.to_owned());
                    }
                }
            }
            "cpu MHz" => {
                if let Ok(mhz) = val.parse::<f64>()
                    && mhz.is_finite()
                    && mhz >= 0.0
                {
                    cur_mhz = Some(mhz);
                }
            }
            _ => {}
        }
    }
    flush(
        &mut out,
        &mut cur_index,
        &mut cur_model,
        &mut cur_mhz,
        &global_model,
    );
    out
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

        let mut out: BTreeMap<String, Vec<NetworkInterfaceInfo>> = BTreeMap::new();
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
                out.entry(name).or_default().push(NetworkInterfaceInfo {
                    address: addr.to_string(),
                    netmask: netmask_addr.to_string(),
                    family: IpFamily::IPv4,
                    mac,
                    internal,
                    cidr,
                    scope_id: None,
                });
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
                out.entry(name).or_default().push(NetworkInterfaceInfo {
                    address: addr.to_string(),
                    netmask: netmask_addr.to_string(),
                    family: IpFamily::IPv6,
                    mac,
                    internal,
                    cidr,
                    scope_id: Some(sin6.sin6_scope_id),
                });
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

        if list.is_empty() {
            let n = std::thread::available_parallelism()
                .map(std::num::NonZeroUsize::get)
                .unwrap_or(1)
                .min(MAX_CPU_COUNT);
            for i in 0..n {
                list.push(CpuInfo {
                    model: "unknown".to_owned(),
                    speed_mhz: 0.0,
                    logical_index: i as u32,
                });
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
        Ok((0..count)
            .map(|idx| CpuInfo {
                model: model.clone(),
                speed_mhz,
                logical_index: idx as u32,
            })
            .collect())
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
            .map(|idx| CpuInfo {
                model: model.clone(),
                speed_mhz,
                logical_index: idx as u32,
            })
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
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let (model, mhz) = if i == 0 {
                (fallback_model.clone(), fallback_mhz)
            } else {
                read_cpu_reg(i)
            };
            out.push(CpuInfo {
                model: model
                    .or_else(|| fallback_model.clone())
                    .unwrap_or_else(|| "unknown".to_owned()),
                speed_mhz: mhz.or(fallback_mhz).unwrap_or(0.0),
                logical_index: i as u32,
            });
        }
        Ok(out)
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

    pub(super) fn network_interfaces()
    -> Result<BTreeMap<String, Vec<NetworkInterfaceInfo>>, SysInfoError> {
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
                return Ok(BTreeMap::new());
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
            return Ok(BTreeMap::new());
        }
        let base = buffer.as_ptr() as usize;
        let end = base + valid_len;

        let mut out: BTreeMap<String, Vec<NetworkInterfaceInfo>> = BTreeMap::new();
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
                    out.entry(name.clone())
                        .or_default()
                        .push(NetworkInterfaceInfo {
                            address: addr.to_string(),
                            netmask: netmask.to_string(),
                            family: IpFamily::IPv4,
                            mac: mac.clone(),
                            internal,
                            cidr,
                            scope_id: None,
                        });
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
                    out.entry(name.clone())
                        .or_default()
                        .push(NetworkInterfaceInfo {
                            address: addr.to_string(),
                            netmask: netmask.to_string(),
                            family: IpFamily::IPv6,
                            mac: mac.clone(),
                            internal,
                            cidr,
                            scope_id: Some(scope_id),
                        });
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
        assert_eq!(arm_cpus[0].model, "unknown");
        assert_eq!(arm_cpus[0].speed_mhz, 0.0);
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
