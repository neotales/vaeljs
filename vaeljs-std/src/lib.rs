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
//! * `dotenv` -> [`dotenv`] (`vael:dotenv`)
//! * `env` -> [`mod@env`] (`vael:env`)
//! * `exec` -> [`exec`] (`vael:exec`)
//! * `fetch` -> [`fetch`] (`vael:fetch`)
//! * `fs` -> [`fs`] (`vael:fs`, `vael:fs/acl`)
//! * `http` -> [`http`] (`vael:http`)
//! * `os` -> [`os`] (`vael:os`, `vael:os/dirs`)
//! * `ssh` -> [`ssh`] (`vael:ssh`)
//! * `template` -> [`template`] (`vael:template`)
//! * `test-support` -> purely additive test-only fault-injection hooks inside
//!   [`crypto`] and [`ssh`] when those modules are enabled (never enables
//!   `crypto` or `ssh` by itself).

#![deny(unsafe_code)]
#![warn(missing_docs)]

#[cfg(feature = "archive")]
#[forbid(unsafe_code)]
pub mod archive;

#[cfg(feature = "crypto")]
#[forbid(unsafe_code)]
pub mod crypto;

#[cfg(feature = "darwin-plist")]
#[forbid(unsafe_code)]
pub mod darwin;

#[cfg(feature = "dotenv")]
#[forbid(unsafe_code)]
pub mod dotenv;

#[cfg(feature = "env")]
#[forbid(unsafe_code)]
pub mod env;

#[cfg(feature = "exec")]
pub mod exec;

#[cfg(feature = "fetch")]
#[forbid(unsafe_code)]
pub mod fetch;

#[cfg(feature = "fs")]
pub mod fs;

#[cfg(feature = "http")]
#[forbid(unsafe_code)]
pub mod http;

#[cfg(feature = "os")]
pub mod os;

#[cfg(feature = "ssh")]
#[forbid(unsafe_code)]
pub mod ssh;

#[cfg(feature = "template")]
#[forbid(unsafe_code)]
pub mod template;

#[cfg(any(feature = "win32", feature = "win32-pe"))]
#[cfg_attr(not(feature = "win32"), forbid(unsafe_code))]
pub mod win32;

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
