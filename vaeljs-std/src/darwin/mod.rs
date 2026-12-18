//! macOS / Darwin Keychain, `launchd`, and pure-Rust bounded property list
//! cores (`vael:darwin/*`).
//!
//! When only the `darwin-plist` feature is enabled, only the `#![forbid(unsafe_code)]`
//! [`plist`] module is compiled (supporting all OSes and `wasm32`). When the
//! full `darwin` feature is enabled, [`keychain`] and [`launchd`] are also
//! exposed (returning `is_available() == false` and
//! [`DarwinError::UnsupportedPlatform`] on non-macOS hosts).

#[cfg(feature = "darwin-plist")]
// Not `#[forbid(unsafe_code)]`: the Unix atomic-write helper needs
// `openat`/`renameat`/`fstatat`. The parsers/serializers stay pure
// safe Rust regardless.
pub mod plist;

#[cfg(feature = "darwin-plist")]
pub use plist::{
    PlistError, PlistValue, parse_binary_plist, parse_plist, parse_xml_plist, to_binary, to_xml,
};

#[cfg(all(feature = "darwin-plist", not(target_arch = "wasm32")))]
pub use plist::{PlistIoError, read_file, write_binary_file, write_xml_file};

#[cfg(any(feature = "darwin", feature = "darwin-plist"))]
mod error {
    use std::io;

    use thiserror::Error;

    /// Machine-readable error codes for [`DarwinError`].
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[non_exhaustive]
    pub enum DarwinErrorCode {
        /// Operation is not supported on this platform.
        UnsupportedPlatform,
        /// Caller supplied an invalid label, identifier, or argument.
        InvalidInput,
        /// Requested item, service, or plist file was not found.
        NotFound,
        /// Keychain or launchd denied access / authentication.
        PermissionDenied,
        /// User interaction is required or canceled.
        InteractionRequired,
        /// Input, buffer, or result count exceeded safety bounds.
        LimitExceeded,
        /// `launchctl` command failed.
        CommandFailed,
        /// `launchctl` command timed out.
        Timeout,
        /// Malformed plist, UTF-8, or `launchctl` output.
        InvalidFormat,
        /// Underlying OS / Security framework failure.
        System,
    }

    impl DarwinErrorCode {
        /// Returns the stable `VAEL_*` error code string.
        #[must_use]
        pub const fn as_str(self) -> &'static str {
            match self {
                Self::UnsupportedPlatform => "VAEL_UNSUPPORTED_PLATFORM",
                Self::InvalidInput => "VAEL_DARWIN_INVALID_INPUT",
                Self::NotFound => "VAEL_DARWIN_NOT_FOUND",
                Self::PermissionDenied => "VAEL_DARWIN_PERMISSION_DENIED",
                Self::InteractionRequired => "VAEL_DARWIN_INTERACTION_REQUIRED",
                Self::LimitExceeded => "VAEL_DARWIN_LIMIT_EXCEEDED",
                Self::CommandFailed => "VAEL_DARWIN_COMMAND_FAILED",
                Self::Timeout => "VAEL_DARWIN_TIMEOUT",
                Self::InvalidFormat => "VAEL_DARWIN_INVALID_FORMAT",
                Self::System => "VAEL_DARWIN_SYSTEM",
            }
        }
    }

    /// Errors produced by `vaeljs_std::darwin`.
    ///
    /// Error messages never echo caller secrets or sensitive input strings.
    #[derive(Debug, Error)]
    #[non_exhaustive]
    pub enum DarwinError {
        /// Operation is unsupported on this platform.
        #[error("darwin operation is not supported on this platform")]
        UnsupportedPlatform,
        /// Invalid label, identifier, or option.
        #[error("invalid darwin argument: {0}")]
        InvalidInput(&'static str),
        /// Target keychain item, job, or file was not found.
        #[error("darwin entity not found")]
        NotFound,
        /// Keychain or OS denied access.
        #[error("darwin permission denied: {0}")]
        PermissionDenied(&'static str),
        /// Keychain requires user interaction or user canceled prompt.
        #[error("darwin user interaction required or canceled")]
        InteractionRequired,
        /// Payload or listing exceeded safety bounds.
        #[error("darwin safety limit exceeded: {0}")]
        LimitExceeded(&'static str),
        /// `launchctl` subprocess failed.
        #[error(
            "darwin command `{context}` failed (exit code: {exit_code:?}, stderr: {stderr_excerpt})"
        )]
        CommandFailed {
            /// Static operation context.
            context: &'static str,
            /// Process exit code when available.
            exit_code: Option<i32>,
            /// Bounded, sanitized excerpt of the command's stderr
            /// (empty when the command produced no stderr).
            stderr_excerpt: String,
        },
        /// Subprocess timed out.
        #[error("darwin operation timed out: {0}")]
        Timeout(&'static str),
        /// Invalid UTF-8 secret or malformed `launchctl` / plist format.
        #[error("invalid darwin data format: {0}")]
        InvalidFormat(&'static str),
        /// Underlying Security framework or I/O failure.
        #[error("darwin system error: {0}")]
        System(#[from] io::Error),
    }

    impl DarwinError {
        /// Returns the stable [`DarwinErrorCode`] for this error.
        #[must_use]
        pub const fn code(&self) -> DarwinErrorCode {
            match self {
                Self::UnsupportedPlatform => DarwinErrorCode::UnsupportedPlatform,
                Self::InvalidInput(_) => DarwinErrorCode::InvalidInput,
                Self::NotFound => DarwinErrorCode::NotFound,
                Self::PermissionDenied(_) => DarwinErrorCode::PermissionDenied,
                Self::InteractionRequired => DarwinErrorCode::InteractionRequired,
                Self::LimitExceeded(_) => DarwinErrorCode::LimitExceeded,
                Self::CommandFailed { .. } => DarwinErrorCode::CommandFailed,
                Self::Timeout(_) => DarwinErrorCode::Timeout,
                Self::InvalidFormat(_) => DarwinErrorCode::InvalidFormat,
                Self::System(_) => DarwinErrorCode::System,
            }
        }
    }
}

#[cfg(any(feature = "darwin", feature = "darwin-plist"))]
pub use error::{DarwinError, DarwinErrorCode};

#[cfg(feature = "darwin")]
pub mod keychain;

#[cfg(feature = "darwin")]
#[forbid(unsafe_code)]
pub mod launchd;
