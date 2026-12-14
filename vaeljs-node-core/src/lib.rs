//! Engine-neutral shared Rust backend for essential `node:*` built-in modules.
//!
//! `vaeljs-node-core` implements the safe, synchronous, cross-platform Rust
//! primitives shared across JavaScript runtimes (`vaeljs-core` / V8 and
//! `vaeljs-lite-core` / QuickJS) for:
//!
//! * [`path`]: POSIX and Win32 lexical path manipulation (`join`, `resolve`,
//!   `normalize`, `relative`, `dirname`, `basename`, `extname`, `parse`, `format`,
//!   `is_absolute`, `matches_glob`, `to_namespaced_path`, `sep`, `delimiter`) with bounded input lengths.
//! * [`os`]: Node-vocabulary operating system metadata (`platform`, `arch`,
//!   `eol`, `homedir`, `tmpdir`, `hostname`, `cpus_count`, `endianness`,
//!   `os_type`, `machine`, `available_parallelism`, `release`, `dev_null`).
//! * [`process`]: Current working directory, environment inspection, process
//!   identifier, `exec_path`, stdio helpers, and monotonic nanosecond clock.
//! * [`child_process`]: Safe, shell-free synchronous process execution with
//!   concurrent bounded pipe draining and timeout reaping.
//! * [`url`]: Hardened `file:` URL to local path conversion and formatting.
//! * [`buffer`]: Bounded encoding and decoding for `utf8`, `hex`, `base64`,
//!   `base64url`, `latin1`, `ascii`, and `utf16le`.
//! * [`zlib`]: Bounded gzip/deflate/deflate-raw/unzip/Brotli/Zstd compression, incremental
//!   streams, and IEEE CRC-32 checksums (`crc32`).
//! * [`tty`]: Standard I/O terminal detection (`isatty`).
//! * [`net`]: Strict IPv4/IPv6 parsing, CIDR/`BlockList` containment helpers, and
//!   bounded RFC 1035 DNS wire-format query/response codecs.
//! * [`canonical`]: Supported `node:*` module lists and bare-name guard.
//! * [`worker_threads`]: Engine-neutral structured-clone values, bounded message
//!   queues, worker entry policy, and the tree-wide worker budget/depth RAII slot.
//! * [`fs`] and [`crypto`]: Direct re-exports of [`vaeljs_std::fs`] and
//!   [`vaeljs_std::crypto`] for `node:fs`, `node:fs/promises`, and `node:crypto`.
//!
//! This crate carries `#![forbid(unsafe_code)]`, zero JavaScript engine
//! dependencies (`v8`, `deno_core`, `rquickjs`), and zero `tokio` dependencies.
//!
//! # Example
//!
//! ```
//! use vaeljs_node_core::buffer::{Encoding, decode, encode};
//! use vaeljs_node_core::canonical::{SUPPORTED_NODE_MODULES, is_known_bare_node_module};
//! use vaeljs_node_core::path::{Style, join};
//!
//! assert_eq!(join(Style::Posix, &["/opt", "vaeljs", "bin"]).unwrap(), "/opt/vaeljs/bin");
//! let b64 = encode(b"vaeljs", Encoding::Base64);
//! assert_eq!(decode(&b64, Encoding::Base64).unwrap(), b"vaeljs");
//! assert!(SUPPORTED_NODE_MODULES.contains(&"node:path"));
//! assert!(is_known_bare_node_module("fs"));
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs)]

#[cfg(not(target_arch = "wasm32"))]
pub mod dgram;

pub mod buffer;
pub mod canonical;
pub mod child_process;
pub mod cjs_caller;
#[cfg(not(target_arch = "wasm32"))]
pub mod cjs_local;
pub mod crypto_asymmetric;
pub mod error;
pub mod helpers;
pub mod net;
pub mod os;
pub mod path;
pub mod process;
#[cfg(all(feature = "node-quic", not(target_arch = "wasm32")))]
pub mod quic;
pub mod sea;
pub mod tty;
pub mod url;
pub mod vm;
pub mod worker_threads;
pub mod zlib;

pub use error::{NodeCoreError, NodeCoreErrorCode};
pub use helpers::{
    NODE_COMPAT_CORE_FACTORY_SOURCE, NODE_COMPAT_FACTORY_SOURCE, NODE_COMPAT_LITE_FACTORY_SOURCE,
    NODE_GLOBALS_INSTALL_SOURCE, NPM_CJS_RUNNER_SPECIFIER, NPM_CJS_RUNTIME_SOURCE,
    NPM_CJS_RUNTIME_SPECIFIER, WEB_GLOBALS_INSTALL_SOURCE, lazy_node_group_source,
};
pub use vaeljs_std::crypto;
pub use vaeljs_std::fs;

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
#[allow(missing_docs)]
mod readme_doctests {}
