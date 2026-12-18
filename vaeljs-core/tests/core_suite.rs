//! Consolidated core integration tests for `vaeljs-core`.
//!
//! Combines the unconditional and core-feature test suites into a single
//! integration test binary to eliminate redundant V8 linkage overhead.

#[path = "core_suite/age.rs"]
mod age;
#[path = "core_suite/artifact_scan.rs"]
mod artifact_scan;
#[cfg(feature = "vael-chars")]
#[path = "core_suite/chars_shared.rs"]
mod chars_shared;
#[cfg(feature = "vael-config")]
#[path = "core_suite/config.rs"]
mod config;
#[path = "core_suite/cron.rs"]
mod cron;
#[path = "core_suite/crypto.rs"]
mod crypto;
#[path = "core_suite/crypto_blake.rs"]
mod crypto_blake;
#[path = "core_suite/crypto_cipher.rs"]
mod crypto_cipher;
#[path = "core_suite/crypto_hash.rs"]
mod crypto_hash;
#[path = "core_suite/crypto_password.rs"]
mod crypto_password;
#[path = "core_suite/crypto_shamir.rs"]
mod crypto_shamir;
#[cfg(all(
    feature = "vael-ansi",
    feature = "vael-archive",
    feature = "vael-chars",
    feature = "vael-concurrency",
    feature = "vael-db",
    feature = "vael-dotenv",
    feature = "vael-env",
    feature = "vael-error",
    feature = "vael-exec",
    feature = "vael-fetch",
    feature = "vael-fmt",
    feature = "vael-http",
    feature = "vael-keepass",
    feature = "vael-resilience",
    feature = "vael-results",
    feature = "vael-slices",
    feature = "vael-strings",
    feature = "vael-template",
    feature = "vael-win32",
    feature = "node-compat"
))]
#[path = "core_suite/dts_drift.rs"]
mod dts_drift;
#[path = "core_suite/feature_flags.rs"]
mod feature_flags;
#[path = "core_suite/fs.rs"]
mod fs;
#[path = "core_suite/fs_acl.rs"]
mod fs_acl;
#[cfg(feature = "test-support")]
#[path = "core_suite/github.rs"]
mod github;
#[cfg(feature = "npm")]
#[path = "core_suite/github_pkg.rs"]
mod github_pkg;
#[cfg(feature = "test-support")]
#[path = "core_suite/jsr.rs"]
mod jsr;
#[cfg(feature = "npm")]
#[path = "core_suite/jsr_lock.rs"]
mod jsr_lock;
#[cfg(feature = "vael-keepass")]
#[path = "core_suite/keepass.rs"]
mod keepass;
#[path = "core_suite/manifest.rs"]
mod manifest;
#[path = "core_suite/npm_loader.rs"]
mod npm_loader;
#[path = "core_suite/npm_loader_vael.rs"]
mod npm_loader_vael;
#[path = "core_suite/os.rs"]
mod os;
#[path = "core_suite/os_dirs.rs"]
mod os_dirs;
#[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
#[path = "core_suite/otel.rs"]
mod otel;
#[path = "core_suite/path.rs"]
mod path;
#[path = "core_suite/plain_object.rs"]
mod plain_object;
#[cfg(feature = "test-support")]
#[path = "core_suite/remote.rs"]
mod remote;
#[path = "core_suite/runtime.rs"]
mod runtime;
#[cfg(feature = "vael-slices")]
#[cfg(feature = "vael-s3")]
#[path = "core_suite/s3.rs"]
mod s3;
#[cfg(feature = "vael-slices")]
#[path = "core_suite/slices.rs"]
mod slices;
#[path = "core_suite/ssh.rs"]
mod ssh;
#[path = "core_suite/stdio.rs"]
mod stdio;
#[cfg(feature = "vael-strings")]
#[path = "core_suite/strings_shared.rs"]
mod strings_shared;
#[cfg(all(feature = "vael-strings", feature = "test-support"))]
#[path = "core_suite/strings_streaming.rs"]
mod strings_streaming;
#[path = "core_suite/uuid.rs"]
mod uuid;
#[path = "core_suite/vael.rs"]
mod vael;
#[path = "core_suite/web_platform.rs"]
mod web_platform;
#[cfg(feature = "vael-win32")]
#[path = "core_suite/win32.rs"]
mod win32;
