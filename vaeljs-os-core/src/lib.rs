//! Engine-neutral OS release metadata and standard directory resolution for
//! `vael:os` and `vael:os/dirs`.
//!
//! This crate is shared by both the V8 runtime (`vaeljs-core`) and the `QuickJS`
//! runtime (`vaeljs-lite-core`). It carries zero JavaScript engine
//! dependencies, zero Tokio dependencies, and zero Hyper dependencies.
//!
//! * [`mod@release`] provides cross-platform operating system release and variant
//!   detection (`Desktop`, `Server`, `DomainController`, `Unknown`) backed by
//!   pure, unit-testable parsers for Linux `os-release`, macOS
//!   `SystemVersion.plist`, and Windows `RtlGetVersion` / `GetProductInfo`.
//! * [`dirs`] provides XDG Base Directory Specification resolution, standard
//!   platform directory helpers, and `.NET SpecialFolder` mapping backed by a
//!   pure [`DirEnv`] abstraction alongside real-host entrypoints.

#![deny(unsafe_code)]
#![warn(missing_docs)]

pub mod dirs;
pub mod release;

pub use dirs::{
    DirEnv, DirPlatform, SpecialFolder, XdgDirs, cache_dir, cache_dir_with, config_dir,
    config_dir_with, data_dir, data_dir_with, desktop_dir, desktop_dir_with, documents_dir,
    documents_dir_with, downloads_dir, downloads_dir_with, home_dir, home_dir_with, local_data_dir,
    local_data_dir_with, pictures_dir, pictures_dir_with, runtime_dir, runtime_dir_with,
    special_folder, special_folder_with, state_dir, state_dir_with, temp_dir, temp_dir_with,
    xdg_dirs, xdg_dirs_with,
};
pub use release::{
    OsRelease, OsVariant, classify_windows_release, parse_linux_os_release,
    parse_macos_system_version_plist, release,
};
