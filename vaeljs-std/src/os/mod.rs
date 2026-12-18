//! Engine-neutral OS release metadata, user/group introspection, standard
//! directory resolution, signal handling, system information, and process
//! inspection for `vael:os/release`, `vael:os/user`, `vael:os/dirs`,
//! `vael:os/signals`, `vael:os/sysinfo`, and `vael:os/proc`.
//!
//! This crate is shared by both the V8 runtime (`vaeljs-core`) and the `QuickJS`
//! runtime (`vaeljs-lite-core`). It carries zero JavaScript engine
//! dependencies, zero Tokio dependencies, and zero Hyper dependencies.
//!
//! * [`mod@release`] provides cross-platform operating system release and variant
//!   detection (`Desktop`, `Server`, `DomainController`, `Unknown`) backed by
//!   pure, unit-testable parsers for Linux `os-release`, macOS
//!   `SystemVersion.plist` (via [`crate::darwin::plist`]), FreeBSD
//!   `freebsd-version`, and Windows `RtlGetVersion` / `GetProductInfo` /
//!   Registry / PE `VS_VERSIONINFO` (via [`crate::win32::pe`]).
//! * [`user`] provides cross-platform OS user, group, and elevation queries.
//! * [`dirs`] provides XDG Base Directory Specification resolution, standard
//!   platform directory helpers, and `.NET SpecialFolder` mapping backed by a
//!   pure [`DirEnv`] abstraction alongside real-host entrypoints.
//! * [`signals`] provides async-signal-safe Unix self-pipe and Windows console
//!   control signal subscriptions, async waiting, and process signaling.
//! * [`sysinfo`] provides hostname, uptime, CPU, memory, disk usage, load
//!   average, and network interface queries.
//! * [`proc`] provides read-only process inspection across Linux, macOS,
//!   FreeBSD, and Windows.

pub mod dirs;
pub mod proc;
pub mod release;
pub mod signals;
pub mod sysinfo;
pub mod tty;
pub mod user;

pub use dirs::{
    DirEnv, DirPlatform, SpecialFolder, XdgDirs, cache_dir, cache_dir_with, config_dir,
    config_dir_with, data_dir, data_dir_with, desktop_dir, desktop_dir_with, documents_dir,
    documents_dir_with, downloads_dir, downloads_dir_with, home_dir, home_dir_with, local_data_dir,
    local_data_dir_with, pictures_dir, pictures_dir_with, runtime_dir, runtime_dir_with,
    special_folder, special_folder_with, state_dir, state_dir_with, temp_dir, temp_dir_with,
    xdg_dirs, xdg_dirs_with,
};
pub use proc::{
    MAX_PROCESS_COUNT, MAX_TOTAL_BYTES, ProcError, ProcQuery, ProcessInfo,
    current as current_process, find_by_name as find_processes_by_name,
    find_by_name_with as find_processes_by_name_with, get as get_process,
    get_with as get_process_with, is_running as is_process_running, list as list_processes,
    list_with as list_processes_with, parse_macos_procargs2, parse_proc_cmdline, parse_proc_stat,
    parse_proc_status_uid,
};
pub use release::{
    OsRelease, OsVariant, WindowsRegistryRelease, classify_windows_release, merge_windows_release,
    normalize_architecture, parse_freebsd_version, parse_linux_os_release,
    parse_macos_system_version_plist, parse_macos_system_version_plist_bytes, release,
};
pub use signals::{
    MAX_SIGNAL_LISTENERS, MAX_WAIT_TIMEOUT_MS, Signal, SignalCallback, SignalError,
    SignalSendTarget, Subscription, WaitCallback, WaitHandle, raise as raise_signal,
    send as send_signal, subscribe as subscribe_signal, supported_signals,
    wait_for as wait_for_signal,
};
pub use sysinfo::{
    CpuInfo, DiskUsage, IpFamily, MemoryInfo, NetworkInterfaceInfo, SysInfoError, cpus, disk_usage,
    hostname, loadavg, memory, network_interfaces, parse_proc_cpuinfo, parse_proc_meminfo,
    parse_proc_uptime, uptime,
};
pub use user::{
    LookupKey, OsGroup, OsUser, UserError, current as current_user, groups as user_groups,
    is_elevated, lookup as lookup_user, lookup_group,
};
