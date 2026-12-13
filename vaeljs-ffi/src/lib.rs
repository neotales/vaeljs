//! Native FFI backend for the VaelJS `node:ffi` built-in module.
//!
//! This crate is the only workspace crate that links `libloading` and
//! `libffi`. It is deliberately engine-neutral: V8 (`vaeljs-core`) and QuickJS
//! (`vaeljs-lite-core`) each translate their own JavaScript values into
//! [`types::FfiArg`] / [`types::FfiValue`] and supply a callback closure. It has
//! zero `v8`, `rquickjs`, `tokio`, or `hyper` dependencies.
//!
//! # Safety model
//!
//! `node:ffi` is an explicitly unsafe capability. Loading a shared library runs
//! native initialization code, and calling an arbitrary address can violate
//! memory safety. The crate still defends the engine boundary:
//!
//! * open libraries, active callbacks, and transfer lengths are bounded;
//! * null pointers and pointer arithmetic overflow are rejected;
//! * libffi closure trampolines check the owner thread before touching a
//!   JavaScript isolate;
//! * unregistered closures are retained so a stale C pointer cannot become a
//!   use-after-free;
//! * closing a library invalidates every callback it owns.
//!
//! Embedders decide whether the capability is enabled at all through
//! [`runtime::FfiRuntime::new`]'s `allow` flag, which the engines wire to their
//! sandbox/security policy and expose as `ERR_ACCESS_DENIED`.
//!
//! # Example
//!
//! The example resolves `strlen` from the current process namespace, which is
//! available on Unix. On Windows the CRT lives in `ucrtbase.dll`/`msvcrt.dll`
//! and the executable does not export those symbols, so the example is not run
//! there.
//!
//! ```no_run
//! use vaeljs_ffi::{FfiArg, FfiSignature, FfiType, FfiValue, FfiRuntime};
//!
//! let runtime = FfiRuntime::new(true);
//! let library = runtime.open(None).unwrap();
//! let strlen = runtime.symbol(library, "strlen").unwrap();
//! let signature = FfiSignature {
//!     arguments: vec![FfiType::String],
//!     return_type: FfiType::Int32,
//! };
//! let value = runtime
//!     .call(&signature, strlen, &[FfiArg::String("vaeljs".to_owned())])
//!     .unwrap();
//! assert_eq!(value, FfiValue::I64(6));
//! runtime.close(library).unwrap();
//! ```

#![warn(missing_docs)]
#![deny(unsafe_op_in_unsafe_fn)]

pub mod callback;
pub mod error;
pub mod library;
pub mod memory;
pub mod runtime;
pub mod types;

pub use callback::{MAX_ACTIVE_CALLBACKS, MAX_RETAINED_CALLBACKS};
pub use error::{FfiError, Result};
pub use library::{MAX_LIBRARY_PATH_BYTES, MAX_OPEN_LIBRARIES, MAX_SYMBOL_NAME_BYTES};
pub use memory::MAX_TRANSFER_BYTES;
pub use runtime::FfiRuntime;
pub use types::{FfiArg, FfiSignature, FfiType, FfiValue};

/// Maximum number of arguments accepted by one FFI call or callback.
pub const MAX_CALL_ARGUMENTS: usize = 64;
