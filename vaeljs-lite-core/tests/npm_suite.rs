//! Consolidated `vaeljs-lite-core` npm integration tests, grouped by shared `required-features = ["npm"]`.

#![cfg(feature = "npm")]

#[cfg(feature = "npm")]
#[path = "npm_suite/github_pkg.rs"]
mod github_pkg;

#[cfg(feature = "npm")]
#[path = "npm_suite/jsr_lock.rs"]
mod jsr_lock;

#[cfg(feature = "npm")]
#[path = "npm_suite/npm_loader.rs"]
mod npm_loader;
