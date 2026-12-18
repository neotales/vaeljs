//! Consolidated `vaeljs-std` Win32 integration tests (PE version info + suite), grouped by shared `required-features = ["win32"]`. `fuzz_win32_pe` stays separate under `required-features = ["win32-pe"]`.

#![cfg(feature = "win32")]

#[path = "win32_suite/win32_pe.rs"]
mod win32_pe;

#[path = "win32_suite/suite.rs"]
mod suite;
