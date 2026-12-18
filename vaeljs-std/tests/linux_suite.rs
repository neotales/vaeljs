//! Consolidated `vaeljs-std` Linux integration tests (`linux_os` + fuzz mounts), grouped by shared `required-features = ["linux"]`.

#![cfg(feature = "linux")]

#[path = "linux_suite/linux_os.rs"]
mod linux_os;

#[path = "linux_suite/fuzz_linux_mounts.rs"]
mod fuzz_linux_mounts;
