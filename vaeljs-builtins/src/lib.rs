//! Engine-neutral Vael built-in module implementations.
//!
//! This crate holds Rust and shared ECMAScript implementations and metadata for
//! built-in modules that both the V8 runtime (`vaeljs-core`) and the QuickJS
//! runtime (`vaeljs-lite-core`) expose. It deliberately depends on neither
//! `deno_core` nor `rquickjs`, so it can sit in both dependency graphs without
//! moving an engine across the separation boundary. It performs no I/O.
//!
//! # What is shared
//!
//! A module contributes:
//!
//! * either a Rust implementation (`Backend::Rust`, e.g. `chars`, `os`,
//!   `strings`, and `uuid`) with total predicates and explicit error results,
//!   or a shared ECMAScript factory and ESM wrapper (`Backend::Ecmascript`,
//!   e.g. `assert` and `test`) parameterized by engine host hooks;
//! * a [`BuiltinModule`] descriptor with the canonical specifier and the exact
//!   export names.
//!
//! Each engine keeps its own binding. For Rust modules, V8 creates native V8
//! function objects or host ops and QuickJS exports native QuickJS values and
//! functions. For shared ECMAScript modules, each engine evaluates the shared
//! factory once per realm with its native host hooks and serves the shared
//! `.esm.js` wrapper.
//!
//! # Module selection
//!
//! Every shared module has its own Cargo feature. `assert`, `chars`, `os`,
//! `strings`, `test`, and `uuid` are the current modules (`uuid` registers
//! `vael:uuid`, `vael:uuid/v4`, and `vael:uuid/v7`). The features are off by
//! default; a dependent that wants a module enables it. `vaeljs-core` enables
//! `assert`, `os`, `test`, and `uuid` unconditionally and `chars`/`strings` in
//! its default feature set; `vaeljs-lite-core` enables all six in its default
//! feature set. Cargo features are additive and unify across the dependency
//! graph, so a build that another dependent enables a module for contains that
//! module. Selecting modules is compile-time surface selection, not a sandbox.
//!
//! # Precise limits
//!
//! * Character classification uses the Unicode General_Category tables in the
//!   [`unicode_general_category`] crate, fixed at Unicode 16.0. Case mapping in
//!   `vael:chars` uses generated lookup tables from the pinned Unicode 16.0
//!   `UnicodeData.txt` and `SpecialCasing.txt` artifacts (independent of the
//!   Rust compiler's standard library), keeping both classification and case
//!   mapping pinned to Unicode 16.0.
//! * The module has no host op, no capability, and no I/O. It is not a sandbox.
//! * The Rust functions are not a stable ABI. The public contract is the
//!   JavaScript module behavior; this crate's exact Rust signatures are
//!   internal to the two engines.

#![forbid(unsafe_code)]

/// Bootstrap promise-hook carrier shared by both engines.
///
/// Evaluates to a frozen `{ get, adopt, enqueue, isTrusted }` object. The
/// trusted-registry `WeakSet` is closed over and is not published on
/// `globalThis`. Engines must pass this object only into internal factories
/// and the native promise-hook callback, before guest code runs.
pub const PROMISE_HOOKS_CARRIER_SOURCE: &str = include_str!("promise_hooks_carrier.js");

/// The backend that implements a shared module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    /// Implemented by Rust functions in this crate and bound natively by each
    /// engine. There is no ECMAScript source.
    Rust,
    /// Implemented by shared ECMAScript source in this crate with engine-provided
    /// host hooks.
    Ecmascript,
}

/// One shared built-in module, described without reference to an engine.
#[derive(Debug, Clone, Copy)]
pub struct BuiltinModule {
    /// The canonical `vael:` import specifier and the registry key.
    pub specifier: &'static str,
    /// The named exports, in the implementation's property order.
    pub exports: &'static [&'static str],
    /// How the module is implemented.
    pub backend: Backend,
}

#[cfg(feature = "ansi")]
pub mod ansi;
#[cfg(feature = "assert")]
pub mod assert;
#[cfg(feature = "chars")]
pub mod chars;
#[cfg(feature = "concurrency")]
pub mod concurrency;
#[cfg(feature = "console")]
pub mod console;
#[cfg(feature = "db")]
pub mod db;
#[cfg(feature = "error")]
pub mod error;
#[cfg(feature = "vael-exec")]
pub mod exec;
#[cfg(feature = "fmt")]
pub mod fmt;
#[cfg(feature = "fs")]
pub mod fs;
#[cfg(feature = "os")]
pub mod os;
#[cfg(feature = "path")]
pub mod path;
#[cfg(feature = "repl")]
pub mod repl;
#[cfg(feature = "resilience")]
pub mod resilience;
#[cfg(feature = "results")]
pub mod results;
#[cfg(feature = "slices")]
pub mod slices;
#[cfg(feature = "stdio")]
pub mod stdio;
#[cfg(feature = "strings")]
pub mod strings;
#[cfg(any(feature = "vael-log", feature = "vael-trace", feature = "vael-metrics"))]
pub mod telemetry;
#[cfg(feature = "test")]
pub mod test;
#[cfg(feature = "uuid")]
pub mod uuid;
#[cfg(feature = "web-intrinsics")]
pub mod web_intrinsics;
#[cfg(feature = "web-url")]
pub mod web_url;

/// Every shared module this build selected, in registration order.
pub static MODULES: &[BuiltinModule] = &[
    #[cfg(feature = "ansi")]
    ansi::MODULE,
    #[cfg(feature = "assert")]
    assert::MODULE,
    #[cfg(feature = "chars")]
    chars::MODULE,
    #[cfg(feature = "concurrency")]
    concurrency::MODULE,
    #[cfg(feature = "console")]
    console::MODULE,
    #[cfg(feature = "db")]
    db::MODULE,
    #[cfg(feature = "db")]
    db::MIGRATE_MODULE,
    #[cfg(feature = "error")]
    error::MODULE,
    #[cfg(feature = "fmt")]
    fmt::MODULE,
    #[cfg(feature = "fmt")]
    fmt::PRINTF_MODULE,
    #[cfg(feature = "fmt")]
    fmt::INSPECT_MODULE,
    #[cfg(feature = "fmt")]
    fmt::STRIP_ANSI_CODE_MODULE,
    #[cfg(feature = "fmt")]
    fmt::BYTES_MODULE,
    #[cfg(feature = "fmt")]
    fmt::DURATION_MODULE,
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    exec::SCRIPT_MODULE,
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    exec::SH_MODULE,
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    exec::BASH_MODULE,
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    exec::PWSH_MODULE,
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    exec::POWERSHELL_MODULE,
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    exec::CMD_MODULE,
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    exec::PYTHON_MODULE,
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    exec::UV_MODULE,
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    exec::NODE_MODULE,
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    exec::DENO_MODULE,
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    exec::BUN_MODULE,
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    exec::GO_MODULE,
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    exec::DOTNET_MODULE,
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    exec::RUBY_MODULE,
    #[cfg(feature = "os")]
    os::MODULE,
    #[cfg(feature = "path")]
    path::MODULE,
    #[cfg(feature = "resilience")]
    resilience::MODULE,
    #[cfg(feature = "resilience")]
    resilience::HTTP_MODULE,
    #[cfg(feature = "results")]
    results::MODULE,
    #[cfg(feature = "slices")]
    slices::MODULE,
    #[cfg(feature = "strings")]
    strings::MODULE,
    #[cfg(feature = "test")]
    test::MODULE,
    #[cfg(feature = "vael-log")]
    telemetry::LOG_MODULE,
    #[cfg(feature = "vael-log")]
    telemetry::LOG_JSON_MODULE,
    #[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
    telemetry::LOG_FILE_MODULE,
    #[cfg(feature = "vael-trace")]
    telemetry::TRACE_MODULE,
    #[cfg(feature = "vael-metrics")]
    telemetry::METRICS_MODULE,
    #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
    telemetry::OTEL_MODULE,
    #[cfg(feature = "uuid")]
    uuid::MODULE,
    #[cfg(feature = "uuid")]
    uuid::V4_MODULE,
    #[cfg(feature = "uuid")]
    uuid::V7_MODULE,
];

/// Returns the shared module for a canonical specifier, or `None`.
///
/// The lookup is exact: a bare name, a different scheme, a query, or a fragment
/// does not match. Each engine's loader decides whether it also accepts a
/// legacy spelling and normalizes it before calling this function.
pub fn module(specifier: &str) -> Option<&'static BuiltinModule> {
    MODULES
        .iter()
        .find(|builtin| builtin.specifier == specifier)
}

#[cfg(all(
    doctest,
    feature = "ansi",
    feature = "chars",
    feature = "os",
    feature = "path",
    feature = "strings",
    feature = "uuid"
))]
#[doc = include_str!("../README.md")]
#[allow(missing_docs)]
mod readme_doctests {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_registry_is_canonical_and_exact() {
        #[cfg(feature = "ansi")]
        {
            assert_eq!(
                module("vael:ansi").map(|builtin| builtin.specifier),
                Some("vael:ansi")
            );
            assert!(module("ansi").is_none());
            assert!(module("VAEL:ansi").is_none());
            assert!(module("vael:ansi?x").is_none());
            assert!(module("vael:ansi#x").is_none());
            assert_eq!(ansi::MODULE.specifier, "vael:ansi");
            assert_eq!(ansi::MODULE.backend, Backend::Ecmascript);
        }
        #[cfg(not(feature = "ansi"))]
        {
            assert!(module("vael:ansi").is_none());
        }

        #[cfg(feature = "assert")]
        {
            assert_eq!(
                module("vael:assert").map(|builtin| builtin.specifier),
                Some("vael:assert")
            );
            assert!(module("assert").is_none());
            assert!(module("VAEL:assert").is_none());
            assert!(module("vael:assert?x").is_none());
            assert!(module("vael:assert#x").is_none());
            assert_eq!(assert::MODULE.specifier, "vael:assert");
            assert_eq!(assert::MODULE.backend, Backend::Ecmascript);
        }
        #[cfg(not(feature = "assert"))]
        {
            assert!(module("vael:assert").is_none());
        }

        #[cfg(feature = "chars")]
        {
            assert_eq!(
                module("vael:chars").map(|builtin| builtin.specifier),
                Some("vael:chars")
            );
            assert!(module("chars").is_none());
            assert!(module("VAEL:chars").is_none());
            assert!(module("vael:chars?x").is_none());
            assert!(module("vael:chars#x").is_none());
            assert_eq!(chars::MODULE.specifier, "vael:chars");
            assert_eq!(chars::MODULE.backend, Backend::Rust);
        }
        #[cfg(not(feature = "chars"))]
        {
            assert!(module("vael:chars").is_none());
        }

        #[cfg(feature = "concurrency")]
        {
            assert_eq!(
                module("vael:concurrency").map(|builtin| builtin.specifier),
                Some("vael:concurrency")
            );
            assert!(module("concurrency").is_none());
            assert!(module("VAEL:concurrency").is_none());
            assert!(module("vael:concurrency?x").is_none());
            assert!(module("vael:concurrency#x").is_none());
            assert_eq!(concurrency::MODULE.specifier, "vael:concurrency");
            assert_eq!(concurrency::MODULE.backend, Backend::Ecmascript);
        }
        #[cfg(not(feature = "concurrency"))]
        {
            assert!(module("vael:concurrency").is_none());
        }

        #[cfg(feature = "console")]
        {
            assert_eq!(
                module("vael:console").map(|builtin| builtin.specifier),
                Some("vael:console")
            );
            assert!(module("console").is_none());
            assert!(module("VAEL:console").is_none());
            assert!(module("vael:console?x").is_none());
            assert!(module("vael:console#x").is_none());
            assert_eq!(console::MODULE.specifier, "vael:console");
            assert_eq!(console::MODULE.backend, Backend::Ecmascript);
        }
        #[cfg(not(feature = "console"))]
        {
            assert!(module("vael:console").is_none());
        }

        #[cfg(feature = "vael-log")]
        {
            assert_eq!(module("vael:log").map(|b| b.specifier), Some("vael:log"));
            assert!(module("log").is_none());
            assert_eq!(telemetry::LOG_MODULE.backend, Backend::Ecmascript);
            assert_eq!(
                module("vael:log/json").map(|b| b.specifier),
                Some("vael:log/json")
            );
            assert_eq!(telemetry::LOG_JSON_MODULE.backend, Backend::Ecmascript);
        }
        #[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
        {
            assert_eq!(
                module("vael:log/file").map(|b| b.specifier),
                Some("vael:log/file")
            );
            assert_eq!(telemetry::LOG_FILE_MODULE.backend, Backend::Ecmascript);
        }
        #[cfg(not(feature = "vael-log"))]
        {
            assert!(module("vael:log").is_none());
        }
        #[cfg(feature = "vael-trace")]
        {
            assert_eq!(
                module("vael:trace").map(|b| b.specifier),
                Some("vael:trace")
            );
            assert_eq!(telemetry::TRACE_MODULE.backend, Backend::Ecmascript);
        }
        #[cfg(not(feature = "vael-trace"))]
        {
            assert!(module("vael:trace").is_none());
        }
        #[cfg(feature = "vael-metrics")]
        {
            assert_eq!(
                module("vael:metrics").map(|b| b.specifier),
                Some("vael:metrics")
            );
            assert_eq!(telemetry::METRICS_MODULE.backend, Backend::Ecmascript);
        }
        #[cfg(not(feature = "vael-metrics"))]
        {
            assert!(module("vael:metrics").is_none());
        }
        #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
        {
            assert_eq!(module("vael:otel").map(|b| b.specifier), Some("vael:otel"));
            assert!(module("otel").is_none());
            assert!(module("VAEL:otel").is_none());
            assert!(module("vael:otel?x").is_none());
            assert_eq!(telemetry::OTEL_MODULE.backend, Backend::Ecmascript);
        }
        #[cfg(not(all(feature = "vael-otel", not(target_arch = "wasm32"))))]
        {
            assert!(module("vael:otel").is_none());
        }

        #[cfg(feature = "db")]
        {
            for specifier in ["vael:db", "vael:db/migrate"] {
                assert_eq!(
                    module(specifier).map(|builtin| builtin.specifier),
                    Some(specifier)
                );
            }
            for invalid in [
                "db",
                "db/migrate",
                "VAEL:db",
                "vael:db?x",
                "vael:db#x",
                "vael:db/unknown",
            ] {
                assert!(module(invalid).is_none(), "{invalid}");
            }
            assert_eq!(db::MODULE.specifier, "vael:db");
            assert_eq!(db::MODULE.backend, Backend::Ecmascript);
            assert_eq!(db::MIGRATE_MODULE.specifier, "vael:db/migrate");
            assert_eq!(db::MIGRATE_MODULE.backend, Backend::Ecmascript);
        }
        #[cfg(not(feature = "db"))]
        {
            assert!(module("vael:db").is_none());
            assert!(module("vael:db/migrate").is_none());
        }

        #[cfg(feature = "error")]
        {
            assert_eq!(
                module("vael:error").map(|builtin| builtin.specifier),
                Some("vael:error")
            );
            assert!(module("error").is_none());
            assert!(module("VAEL:error").is_none());
            assert!(module("vael:error?x").is_none());
            assert!(module("vael:error#x").is_none());
            assert_eq!(error::MODULE.specifier, "vael:error");
            assert_eq!(error::MODULE.backend, Backend::Ecmascript);
        }
        #[cfg(not(feature = "error"))]
        {
            assert!(module("vael:error").is_none());
        }

        #[cfg(feature = "fmt")]
        {
            for specifier in [
                "vael:fmt",
                "vael:fmt/printf",
                "vael:fmt/inspect",
                "vael:fmt/strip-ansi-code",
                "vael:fmt/bytes",
                "vael:fmt/duration",
            ] {
                assert_eq!(
                    module(specifier).map(|builtin| builtin.specifier),
                    Some(specifier)
                );
            }
            for invalid in [
                "fmt",
                "fmt/printf",
                "VAEL:fmt",
                "vael:fmt?x",
                "vael:fmt#x",
                "vael:fmt/unknown",
            ] {
                assert!(module(invalid).is_none(), "{invalid}");
            }
            assert_eq!(fmt::MODULE.specifier, "vael:fmt");
            assert_eq!(fmt::MODULE.backend, Backend::Ecmascript);
            assert_eq!(fmt::PRINTF_MODULE.specifier, "vael:fmt/printf");
            assert_eq!(fmt::PRINTF_MODULE.backend, Backend::Ecmascript);
            assert_eq!(fmt::INSPECT_MODULE.specifier, "vael:fmt/inspect");
            assert_eq!(fmt::INSPECT_MODULE.backend, Backend::Ecmascript);
            assert_eq!(
                fmt::STRIP_ANSI_CODE_MODULE.specifier,
                "vael:fmt/strip-ansi-code"
            );
            assert_eq!(fmt::STRIP_ANSI_CODE_MODULE.backend, Backend::Ecmascript);
            assert_eq!(fmt::BYTES_MODULE.specifier, "vael:fmt/bytes");
            assert_eq!(fmt::BYTES_MODULE.backend, Backend::Ecmascript);
            assert_eq!(fmt::DURATION_MODULE.specifier, "vael:fmt/duration");
            assert_eq!(fmt::DURATION_MODULE.backend, Backend::Ecmascript);
        }
        #[cfg(not(feature = "fmt"))]
        {
            assert!(module("vael:fmt").is_none());
            assert!(module("vael:fmt/printf").is_none());
            assert!(module("vael:fmt/inspect").is_none());
            assert!(module("vael:fmt/strip-ansi-code").is_none());
            assert!(module("vael:fmt/bytes").is_none());
            assert!(module("vael:fmt/duration").is_none());
        }

        #[cfg(feature = "os")]
        {
            assert_eq!(
                module("vael:os").map(|builtin| builtin.specifier),
                Some("vael:os")
            );
            assert!(module("os").is_none());
            assert!(module("VAEL:os").is_none());
            assert!(module("vael:os?x").is_none());
            assert!(module("vael:os#x").is_none());
            assert_eq!(os::MODULE.specifier, "vael:os");
            assert_eq!(os::MODULE.backend, Backend::Rust);
        }
        #[cfg(not(feature = "os"))]
        {
            assert!(module("vael:os").is_none());
        }

        #[cfg(feature = "path")]
        {
            assert_eq!(
                module("vael:path").map(|builtin| builtin.specifier),
                Some("vael:path")
            );
            assert!(module("path").is_none());
            assert!(module("VAEL:path").is_none());
            assert!(module("vael:path?x").is_none());
            assert!(module("vael:path#x").is_none());
            assert_eq!(path::MODULE.specifier, "vael:path");
            assert_eq!(path::MODULE.backend, Backend::Ecmascript);
        }
        #[cfg(not(feature = "path"))]
        {
            assert!(module("vael:path").is_none());
        }

        #[cfg(feature = "resilience")]
        {
            for specifier in ["vael:resilience", "vael:resilience/http"] {
                assert_eq!(
                    module(specifier).map(|builtin| builtin.specifier),
                    Some(specifier)
                );
            }
            for invalid in [
                "resilience",
                "resilience/http",
                "VAEL:resilience",
                "vael:resilience?x",
                "vael:resilience#x",
                "vael:resilience/unknown",
            ] {
                assert!(module(invalid).is_none(), "{invalid}");
            }
            assert_eq!(resilience::MODULE.specifier, "vael:resilience");
            assert_eq!(resilience::MODULE.backend, Backend::Ecmascript);
            assert_eq!(resilience::HTTP_MODULE.specifier, "vael:resilience/http");
            assert_eq!(resilience::HTTP_MODULE.backend, Backend::Ecmascript);
        }
        #[cfg(not(feature = "resilience"))]
        {
            assert!(module("vael:resilience").is_none());
            assert!(module("vael:resilience/http").is_none());
        }

        #[cfg(feature = "results")]
        {
            assert_eq!(
                module("vael:results").map(|builtin| builtin.specifier),
                Some("vael:results")
            );
            assert!(module("results").is_none());
            assert!(module("VAEL:results").is_none());
            assert!(module("vael:results?x").is_none());
            assert!(module("vael:results#x").is_none());
            assert_eq!(results::MODULE.specifier, "vael:results");
            assert_eq!(results::MODULE.backend, Backend::Ecmascript);
        }
        #[cfg(not(feature = "results"))]
        {
            assert!(module("vael:results").is_none());
        }

        #[cfg(feature = "slices")]
        {
            assert_eq!(
                module("vael:slices").map(|builtin| builtin.specifier),
                Some("vael:slices")
            );
            assert!(module("slices").is_none());
            assert!(module("VAEL:slices").is_none());
            assert!(module("vael:slices?x").is_none());
            assert!(module("vael:slices#x").is_none());
            assert_eq!(slices::MODULE.specifier, "vael:slices");
            assert_eq!(slices::MODULE.backend, Backend::Ecmascript);
        }
        #[cfg(not(feature = "slices"))]
        {
            assert!(module("vael:slices").is_none());
        }

        #[cfg(feature = "strings")]
        {
            assert_eq!(
                module("vael:strings").map(|builtin| builtin.specifier),
                Some("vael:strings")
            );
            assert!(module("strings").is_none());
            assert!(module("VAEL:strings").is_none());
            assert!(module("vael:strings?x").is_none());
            assert!(module("vael:strings#x").is_none());
            assert_eq!(strings::MODULE.specifier, "vael:strings");
            assert_eq!(strings::MODULE.backend, Backend::Rust);
        }
        #[cfg(not(feature = "strings"))]
        {
            assert!(module("vael:strings").is_none());
        }

        #[cfg(feature = "test")]
        {
            assert_eq!(
                module("vael:test").map(|builtin| builtin.specifier),
                Some("vael:test")
            );
            assert!(module("test").is_none());
            assert!(module("VAEL:test").is_none());
            assert!(module("vael:test?x").is_none());
            assert!(module("vael:test#x").is_none());
            assert_eq!(test::MODULE.specifier, "vael:test");
            assert_eq!(test::MODULE.backend, Backend::Ecmascript);
        }
        #[cfg(not(feature = "test"))]
        {
            assert!(module("vael:test").is_none());
        }

        #[cfg(feature = "uuid")]
        {
            for specifier in ["vael:uuid", "vael:uuid/v4", "vael:uuid/v7"] {
                assert_eq!(
                    module(specifier).map(|builtin| builtin.specifier),
                    Some(specifier)
                );
            }
            for invalid in [
                "uuid",
                "uuid/v4",
                "uuid/v7",
                "VAEL:uuid",
                "vael:uuid?x",
                "vael:uuid#x",
            ] {
                assert!(module(invalid).is_none(), "{invalid}");
            }
            assert_eq!(uuid::MODULE.specifier, "vael:uuid");
            assert_eq!(uuid::MODULE.backend, Backend::Rust);
            assert_eq!(uuid::V4_MODULE.specifier, "vael:uuid/v4");
            assert_eq!(uuid::V4_MODULE.backend, Backend::Rust);
            assert_eq!(uuid::V7_MODULE.specifier, "vael:uuid/v7");
            assert_eq!(uuid::V7_MODULE.backend, Backend::Rust);
        }
        #[cfg(not(feature = "uuid"))]
        {
            assert!(module("vael:uuid").is_none());
            assert!(module("vael:uuid/v4").is_none());
            assert!(module("vael:uuid/v7").is_none());
        }

        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        {
            for specifier in [
                "vael:exec/script",
                "vael:exec/sh",
                "vael:exec/bash",
                "vael:exec/pwsh",
                "vael:exec/powershell",
                "vael:exec/cmd",
                "vael:exec/python",
                "vael:exec/uv",
                "vael:exec/node",
                "vael:exec/deno",
                "vael:exec/bun",
                "vael:exec/go",
                "vael:exec/dotnet",
                "vael:exec/ruby",
            ] {
                assert_eq!(
                    module(specifier).map(|builtin| builtin.specifier),
                    Some(specifier)
                );
                assert_eq!(module(specifier).unwrap().backend, Backend::Ecmascript);
            }
            for invalid in ["exec/script", "vael:exec/unknown", "VAEL:exec/sh"] {
                assert!(module(invalid).is_none(), "{invalid}");
            }
        }
        #[cfg(not(all(feature = "vael-exec", not(target_arch = "wasm32"))))]
        {
            assert!(module("vael:exec/script").is_none());
            assert!(module("vael:exec/bash").is_none());
        }

        #[cfg(not(any(
            feature = "ansi",
            feature = "assert",
            feature = "vael-exec",
            feature = "chars",
            feature = "concurrency",
            feature = "console",
            feature = "db",
            feature = "error",
            feature = "fmt",
            feature = "os",
            feature = "path",
            feature = "resilience",
            feature = "results",
            feature = "slices",
            feature = "strings",
            feature = "test",
            feature = "uuid",
            feature = "vael-log",
            feature = "vael-trace",
            feature = "vael-metrics",
            feature = "vael-otel"
        )))]
        assert!(MODULES.is_empty());
    }

    #[test]
    fn every_descriptor_has_exports_and_expected_backend() {
        for builtin in MODULES {
            assert!(builtin.specifier.starts_with("vael:"));
            assert!(!builtin.exports.is_empty());
            match builtin.specifier {
                "vael:chars" | "vael:os" | "vael:strings" | "vael:uuid" | "vael:uuid/v4"
                | "vael:uuid/v7" => {
                    assert_eq!(builtin.backend, Backend::Rust)
                }
                "vael:ansi"
                | "vael:assert"
                | "vael:exec/script"
                | "vael:exec/sh"
                | "vael:exec/bash"
                | "vael:exec/pwsh"
                | "vael:exec/powershell"
                | "vael:exec/cmd"
                | "vael:exec/python"
                | "vael:exec/uv"
                | "vael:exec/node"
                | "vael:exec/deno"
                | "vael:exec/bun"
                | "vael:exec/go"
                | "vael:exec/dotnet"
                | "vael:exec/ruby"
                | "vael:concurrency"
                | "vael:console"
                | "vael:db"
                | "vael:db/migrate"
                | "vael:error"
                | "vael:fmt"
                | "vael:fmt/printf"
                | "vael:fmt/inspect"
                | "vael:fmt/strip-ansi-code"
                | "vael:fmt/bytes"
                | "vael:fmt/duration"
                | "vael:path"
                | "vael:resilience"
                | "vael:resilience/http"
                | "vael:results"
                | "vael:slices"
                | "vael:test"
                | "vael:log"
                | "vael:log/json"
                | "vael:log/file"
                | "vael:trace"
                | "vael:metrics"
                | "vael:otel" => {
                    assert_eq!(builtin.backend, Backend::Ecmascript)
                }
                other => panic!("unexpected built-in module: {other}"),
            }
        }
    }
}
