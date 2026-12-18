//! Engine-neutral synchronous standard library cores for `vael:*` modules.
//!
//! This crate consolidates the synchronous, engine-neutral Rust backends shared
//! by both the V8 runtime (`vaeljs-core`) and the QuickJS runtime
//! (`vaeljs-lite-core`). It carries zero JavaScript engine dependencies
//! (`deno_core`, `deno_ast`, `v8`, `rquickjs`), zero `tokio`, and zero `hyper`
//! dependencies.
//!
//! Every subsystem is opt-in via its Cargo feature (`default = []`):
//!
//! * `archive` -> [`archive`] (`vael:archive`)
//! * `crypto` -> [`crypto`] (`vael:crypto`)
//! * `darwin-plist` -> [`darwin::plist`] (`vael:darwin/plist`)
//! * `darwin` -> [`darwin`] (`vael:darwin/keychain`, `vael:darwin/plist`, `vael:darwin/launchd`)
//! * `dotenv` -> [`dotenv`] (`vael:dotenv`)
//! * `env` -> [`mod@env`] (`vael:os/env`)
//! * `exec` -> [`exec`] (`vael:exec`)
//! * `fetch` -> [`fetch`] (`vael:fetch`)
//! * `freebsd` -> [`freebsd`] (`vael:freebsd/jails`, `vael:freebsd/rc`)
//! * `fs` -> [`fs`] (`vael:fs`, `vael:fs/acl`)
//! * `html` -> [`html`] (`vael:html`)
//! * `http` -> [`http`] (`vael:http`)
//! * `keepass` -> [`keepass`] (`vael:keepass`)
//! * (unconditional, non-wasm) [`log_file`] (`vael:log/file` native sink)
//! * `linux` -> [`linux`] (`vael:linux/libsecret`, `vael:linux/keyring`, `vael:linux/systemd`, `vael:linux/mounts`)
//! * `os` -> [`os`] (`vael:os`, `vael:os/dirs`)
//! * `platform-facades` -> [`os_facades`] (`vael:os/service`, `vael:os/keyring`)
//! * `s3` -> [`s3`] (`vael:s3`)
//! * `ssh` -> [`ssh`] (`vael:ssh`)
//! * `otel` -> `otel` (`vael:otel`, native-only)
//! * `template` -> [`template`] (`vael:template`)
//! * `unix` -> [`unix`] (`vael:unix/user`, `vael:unix/signals`, `vael:unix/rlimit`)
//! * `win32-pe` -> [`win32::pe`] (`vael:win32/pe`)
//! * `win32` -> [`win32`] (`vael:win32/*`)
//! * `test-support` -> purely additive test-only fault-injection hooks inside
//!   [`crypto`] and [`ssh`] when those modules are enabled (never enables
//!   `crypto` or `ssh` by itself).

#![deny(unsafe_code)]
#![warn(missing_docs)]

#[cfg(all(feature = "archive", unix, not(target_arch = "wasm32")))]
mod archive_pin;

#[cfg(feature = "archive")]
#[forbid(unsafe_code)]
pub mod archive;

#[cfg(feature = "crypto")]
#[forbid(unsafe_code)]
pub mod crypto;

#[cfg(any(feature = "darwin", feature = "darwin-plist"))]
// `deny` (not `forbid`) when only `darwin-plist` is enabled so the
// plist module's single Unix atomic-write `#[allow(unsafe_code)]`
// site can override; safe-code submodules keep their own forbids.
#[cfg_attr(not(feature = "darwin"), deny(unsafe_code))]
pub mod darwin;

#[cfg(feature = "dotenv")]
#[forbid(unsafe_code)]
pub mod dotenv;

#[cfg(feature = "env")]
// On native targets this module is not `forbid(unsafe_code)`: the
// edition-2024 `std::env::set_var` / `remove_var` are unsafe, and the
// host-mutating process-env writers are exposed as `unsafe fn` with explicit
// `# Safety` contracts. On `wasm32` the writers are compiled out, so restore
// `forbid(unsafe_code)` there. The crate-level `deny(unsafe_code)` still
// applies everywhere else.
#[cfg_attr(target_arch = "wasm32", forbid(unsafe_code))]
pub mod env;

#[cfg(feature = "exec")]
pub mod exec;

#[cfg(all(feature = "fetch", unix, not(target_arch = "wasm32")))]
mod fetch_socket_unix;

#[cfg(all(feature = "fetch", windows, not(target_arch = "wasm32")))]
mod fetch_socket_windows;

#[cfg(all(feature = "http", windows, not(target_arch = "wasm32")))]
#[path = "http/static_openat_windows.rs"]
mod http_static_openat_windows;

#[cfg(all(feature = "fetch", not(target_arch = "wasm32")))]
#[forbid(unsafe_code)]
pub mod fetch;

#[cfg(feature = "freebsd")]
pub mod freebsd;

#[cfg(feature = "fs")]
pub mod fs;

#[cfg(feature = "html")]
#[forbid(unsafe_code)]
pub mod html;

#[cfg(feature = "http")]
#[forbid(unsafe_code)]
pub mod http;

#[cfg(feature = "keepass")]
#[forbid(unsafe_code)]
pub mod keepass;

#[cfg(feature = "config")]
pub mod config;

#[cfg(feature = "linux")]
pub mod linux;

/// Bounded native log-file sink for `vael:log/file` (std-only).
/// The Unix `libc` path uses raw `openat`/`fstatat`/`unlinkat`/
/// `renameat` FFI against a pinned dirfd, so `unsafe_code` is
/// allowed inside this module only.
#[cfg(not(target_arch = "wasm32"))]
#[allow(unsafe_code)]
pub mod log_file;

#[cfg(feature = "os")]
pub mod os;

#[cfg(feature = "repl")]
pub mod repl;

#[cfg(feature = "platform-facades")]
#[forbid(unsafe_code)]
pub mod os_facades;

#[cfg(all(feature = "otel", not(target_arch = "wasm32")))]
#[forbid(unsafe_code)]
pub mod otel;

#[cfg(all(feature = "s3", not(target_arch = "wasm32")))]
#[forbid(unsafe_code)]
pub mod s3;

#[cfg(all(feature = "ssh", windows, not(target_arch = "wasm32")))]
mod sftp_windows;

#[cfg(feature = "ssh")]
#[forbid(unsafe_code)]
pub mod ssh;

#[cfg(feature = "template")]
#[forbid(unsafe_code)]
pub mod template;

#[cfg(feature = "unix")]
pub mod unix;

#[cfg(any(feature = "win32", feature = "win32-pe"))]
#[cfg_attr(not(feature = "win32"), forbid(unsafe_code))]
pub mod win32;

/// Returns `true` when an open Windows file handle is a regular
/// disk file (`GetFileType(handle) == FILE_TYPE_DISK`), rejecting
/// pipes, devices, consoles, and FIFOs consistently with the Unix
/// `fstat` regular-file check. Lives at the crate root (only
/// `deny(unsafe_code)` applies here, locally allow-able) so the
/// `#[forbid(unsafe_code)]` standalone `darwin-plist` / `win32-pe`
/// modules can call it on Windows without the `windows-sys`
/// dependency that only the full `win32` feature enables.
#[cfg(all(
    windows,
    any(feature = "win32-pe", feature = "darwin-plist"),
    not(target_arch = "wasm32")
))]
#[allow(unsafe_code)]
pub(crate) fn windows_file_is_regular_disk(file: &std::fs::File) -> bool {
    use std::os::windows::io::AsRawHandle as _;

    unsafe extern "system" {
        fn GetFileType(handle: *mut std::ffi::c_void) -> u32;
    }
    const FILE_TYPE_DISK: u32 = 1;
    // SAFETY: `file` is a live open handle owned by the caller;
    // `GetFileType` only inspects the handle value.
    unsafe { GetFileType(file.as_raw_handle().cast()) == FILE_TYPE_DISK }
}

#[cfg(all(
    doctest,
    feature = "crypto",
    feature = "template",
    feature = "fs",
    feature = "ssh"
))]
#[doc = include_str!("../README.md")]
#[allow(missing_docs)]
mod readme_doctests {}
