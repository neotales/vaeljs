//! Pure-Rust macOS / Darwin metadata and property list parsers.

#[cfg(feature = "darwin-plist")]
pub mod plist;

#[cfg(feature = "darwin-plist")]
pub use plist::{
    PlistError, PlistValue, parse_binary_plist, parse_plist, parse_xml_plist, to_binary, to_xml,
};
