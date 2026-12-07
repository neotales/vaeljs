//! Cross-platform pure-Rust facades for OS service managers (`vael:os/service`)
//! and OS credential keyrings (`vael:os/keyring`).
//!
//! Dispatches to enabled platform backends (`linux`, `darwin`, `freebsd`, `win32`) when
//! compiled and running on the matching OS, and returns `is_available() == false`
//! with `"VAEL_UNSUPPORTED_PLATFORM"` elsewhere.

pub mod keyring;
pub mod service;
