//! Error type shared by the `node:ffi` facade and both native runtimes.

use std::fmt;

/// A failure from the native FFI backend.
///
/// [`Self::code`] returns the exact `error.code` string the JavaScript
/// `node:ffi` facade must expose. The engine adapters preserve the string on
/// the thrown error object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FfiError {
    /// A non-string/null library path, symbol name, or callback argument type.
    InvalidArgType(String),
    /// A structurally valid value with unsupported contents (for example an
    /// unknown FFI type name or a `void` function argument).
    InvalidArgValue(String),
    /// A numeric value or byte length outside the accepted range.
    OutOfRange(String),
    /// `dlopen`/`dlsym`/libffi refused the request.
    CallFailed(String),
    /// The library handle was already closed.
    LibraryClosed,
    /// A null or overflowing pointer was dereferenced.
    InvalidPointer,
    /// The runtime sandbox or policy denied native FFI access.
    AccessDenied(String),
    /// A libffi closure was invoked from a thread that does not own the JS
    /// isolate. The trampoline returns zeroed storage and never touches the
    /// engine.
    CallbackWrongThread,
    /// More than [`crate::MAX_OPEN_LIBRARIES`] libraries are open.
    TooManyLibraries,
    /// More than [`crate::MAX_ACTIVE_CALLBACKS`] closures are registered.
    TooManyCallbacks,
}

impl FfiError {
    /// Returns the JavaScript `error.code` string.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidArgType(_) => "ERR_INVALID_ARG_TYPE",
            Self::InvalidArgValue(_) => "ERR_INVALID_ARG_VALUE",
            Self::OutOfRange(_) => "ERR_OUT_OF_RANGE",
            Self::CallFailed(_) => "ERR_FFI_CALL_FAILED",
            Self::LibraryClosed => "ERR_FFI_LIBRARY_CLOSED",
            Self::InvalidPointer => "ERR_FFI_INVALID_POINTER",
            Self::AccessDenied(_) => "ERR_ACCESS_DENIED",
            Self::CallbackWrongThread => "ERR_FFI_CALLBACK_WRONG_THREAD",
            Self::TooManyLibraries | Self::TooManyCallbacks => "ERR_OUT_OF_RANGE",
        }
    }

    /// Returns the JavaScript error constructor name (`TypeError`,
    /// `RangeError`, or `Error`).
    #[must_use]
    pub const fn class(&self) -> &'static str {
        match self {
            Self::InvalidArgType(_) | Self::InvalidArgValue(_) => "TypeError",
            Self::OutOfRange(_) | Self::TooManyLibraries | Self::TooManyCallbacks => "RangeError",
            _ => "Error",
        }
    }

    /// Returns the human-readable message.
    #[must_use]
    pub fn message(&self) -> &str {
        match self {
            Self::InvalidArgType(message)
            | Self::InvalidArgValue(message)
            | Self::OutOfRange(message)
            | Self::CallFailed(message)
            | Self::AccessDenied(message) => message,
            Self::LibraryClosed => "Library is closed",
            Self::InvalidPointer => "Cannot dereference a null pointer",
            Self::CallbackWrongThread => {
                "FFI callback was invoked from a thread that does not own the JavaScript context"
            }
            Self::TooManyLibraries => "Too many open FFI libraries (limit 64)",
            Self::TooManyCallbacks => "Too many registered FFI callbacks (limit 256)",
        }
    }
}

impl fmt::Display for FfiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for FfiError {}

/// Convenience result alias for the native FFI backend.
pub type Result<T> = std::result::Result<T, FfiError>;
