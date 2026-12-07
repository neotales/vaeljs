//! Pure-Rust Windows metadata and binary format parsers.

#[cfg(feature = "win32-pe")]
pub mod pe;

#[cfg(feature = "win32-pe")]
pub use pe::{
    PeError, PeStringTable, PeVersionInfo, VsFixedFileInfo, parse_pe_version,
    parse_pe_version as pe_version,
};
