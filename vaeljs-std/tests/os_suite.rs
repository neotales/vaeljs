//! Consolidated `vaeljs-std` OS integration tests (dirs/proc/release/signals/sysinfo/user), grouped by shared `required-features = ["os"]`.

#![cfg(feature = "os")]

#[path = "os_suite/os_dirs.rs"]
mod os_dirs;

#[path = "os_suite/os_proc.rs"]
mod os_proc;

#[path = "os_suite/os_release.rs"]
mod os_release;

#[path = "os_suite/os_signals.rs"]
mod os_signals;

#[path = "os_suite/os_sysinfo.rs"]
mod os_sysinfo;

#[path = "os_suite/os_user.rs"]
mod os_user;
