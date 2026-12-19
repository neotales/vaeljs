//! A small embeddable QuickJS runtime for VaelJS Lite.
//!
//! This is the primary VaelJS Lite interface: embed [`Runtime`] and run a module
//! file. The `vaeljs-lite` executable is a secondary command-line wrapper.
//!
//! `vaeljs-lite-core` executes ECMAScript and erasable TypeScript module files
//! with [rquickjs] and QuickJS-NG. It is a separate crate from the V8-based
//! `vaeljs-core`; the default `cargo build` in this workspace does not compile it
//! and does not put QuickJS or `rquickjs` in the V8 graph. Both runtimes share
//! the engine-neutral module policy and erasable TypeScript stripper in
//! `vaeljs-module-policy`, so extension handling, TypeScript diagnostics, and
//! failure reasons agree, and the shared built-ins in `vaeljs-builtins`, so
//! module behavior and imports agree where the modules are implemented.
//!
//! # What works
//!
//! * [`Runtime::run_file`] / [`Runtime::run_file_async`] read an entry module
//!   (`.js`, `.mjs`, `.vjs`, extensionless, and `.ts`/`.mts`/`.vts` when the
//!   `typescript` feature is enabled) and evaluate it.
//! * [`Runtime::run_source`] / [`Runtime::run_source_async`] evaluate an
//!   in-memory module (stripping erasable `.ts`/`.mts`/`.vts` when `typescript`
//!   is enabled); their name is the identity and base for relative imports.
//! * Multi-turn sessions via [`Runtime::load_file`], [`Runtime::load_source`],
//!   [`Runtime::call_export`], [`Runtime::call_function`], and their `*_async`
//!   counterparts preserve module state, captured [`JsFunctionHandle`]s, and
//!   live `HostReactor` timers/streams across turns, with optional embedder
//!   [`HostModule`] plugins and [`HostMarshalLimits`].
//! * [`Runtime::run_tests`] / [`Runtime::run_tests_async`] run tests
//!   registered with `vael:test` and return a [`TestReport`] with
//!   pass/fail/pending/unhandled/unsettled counts.
//! * Relative imports, absolute paths, and `file:` URLs are resolved from the
//!   importing module. Static imports and dynamic `import()` use the same loader.
//! * Erasable TypeScript (`.ts`, `.mts`, and `.vts`), enabled by default via
//!   the `typescript` feature (and opt-outable with `--no-default-features`),
//!   strips type annotations, interfaces, type aliases, generics,
//!   `as`/`satisfies`, and `import type` via `vaeljs-module-policy` while
//!   preserving line and column numbers for QuickJS stack traces. No type
//!   checking happens, and constructs that need a transform (`enum`,
//!   `namespace`, parameter properties) are rejected. `.tsx`, `.jsx`, `.cts`,
//!   and declaration files are rejected by extension. When the `typescript`
//!   feature is disabled, `.ts`, `.mts`, and `.vts` are rejected with
//!   [`Error::UnsupportedEntry`] / a loader error stating TypeScript is not
//!   enabled in the build, and `deno_ast` is absent from the dependency graph.
//! * With the opt-in `manifest` Cargo feature enabled, embedders can also
//!   depend on `vaeljs-manifest`, build an `ImportResolver` via
//!   `vaeljs_manifest::discover_manifest` (`ImportResolver::from_manifest` or
//!   `Workspace::load` + `ImportResolver::from_workspace`), and pass it to
//!   `Runtime::with_import_resolver`; [`Runtime::new`] performs zero implicit
//!   manifest discovery.
//! * Top-level `await` works when it settles from the QuickJS job queue or from
//!   the zero-Tokio `HostReactor` (combining the native `TimerQueue` with a
//!   bounded background worker pool for async `vael:*` and `node:*` ops on
//!   non-`wasm32` targets, or an opt-in `tokio-reactor` handle when configured).
//! * After the entry settles, queued jobs are drained, so a trailing `.then` or
//!   an unawaited dynamic import still runs. The drain is bounded and fails
//!   closed on a nonconverging chain. A queued job that throws is an error.
//! * A promise that is still rejected without a handler when the queue empties
//!   is an error (or recorded in [`TestReport::unhandled`] when `vael:test` is
//!   active). A rejection handled later in the queue is not an error. Entry and
//!   rejection diagnostics never invoke getters, proxy traps, `toString`, or
//!   `String`.
//! * `console.{log, debug, info, warn, error}` write formatted arguments to
//!   stdout/stderr (when `vael-console` is enabled; minimal `log`/`error` when
//!   opted out).
//! * A minimal `Vael` global reports `engine` `"vael-lite"`. With default
//!   features enabled, native Lite ships 64 `vael:*` modules, including
//!   synchronous byte streams (`vael:stdio`), and 51 `node:*` compatibility
//!   modules, with both sync and `HostReactor`-backed async surfaces. Opt-in
//!   `tokio-reactor` and `vael-db`..`vael-db-all` add `vael:db` and
//!   `vael:db/migrate` on non-`wasm32` targets without putting Tokio in default
//!   builds.
//!   `Vael.getBuiltInModulesList()` returns one frozen array of canonical
//!   `vael:*` specifiers, and `Vael.getBuiltInModule(specifier)` returns the
//!   cached registry object (frozen for every module except `vael:console`,
//!   which is the live mutable `globalThis.console` object) whose named exports
//!   share identity with the module namespace exports; the namespace itself is
//!   a distinct object. A bare name, unavailable built-in, or another scheme
//!   returns `undefined`; a non-string name throws `TypeError`. With
//!   `default-features = false` the registry and list are empty and no module
//!   source is compiled in.
//!
//! # Scope and boundaries
//!
//! The runtime is deliberately focused and does **not** claim parity with the
//! entire `vaeljs` (V8) surface:
//!
//! * **No non-erasable TypeScript, JSX, or type checking.** Only erasable `.ts`,
//!   `.mts`, and `.vts` syntax is supported (and only when the `typescript`
//!   feature is enabled). Transforms (`enum`, `namespace`, parameter properties),
//!   `.tsx`, `.jsx`, `.cts`, and declaration files are rejected.
//! * **Zero-Tokio `HostReactor` (opt-in `tokio-reactor` for `vael:db*`).**
//!   With `timers` enabled on native targets, `vael:concurrency`,
//!   `vael:resilience`, `node:timers`, and `node:timers/promises` run on the
//!   zero-Tokio `TimerQueue`, while async `vael:archive`, `vael:crypto`,
//!   `vael:exec`, `vael:fetch`, `vael:fs`, `vael:ssh`, `node:fs/promises`,
//!   `node:zlib`, `node:crypto`, and `node:child_process.execFile` run on a
//!   bounded `HostReactor` worker pool (never spawning Tokio unless an embedder
//!   explicitly enables `tokio-reactor` / `vael-db*`). On `wasm32` (and in
//!   `virtual-fs` mode for yielding ops), background host workers are disabled
//!   and unresolved external awaits fail closed instead of hanging.
//! * **Networking is native-only.** `node:net`, `node:tls`, `node:dns`,
//!   `node:dns/promises`, `node:http`, and `node:https` use a zero-Tokio driver.
//!   `node:http2` exposes settings and classes but does not open connections.
//! * **V8-only modules are absent.** This includes `vael:age` and `vael:cron`.
//!   Synchronous `node:sqlite` and native `node:ffi` are available on native
//!   targets (both excluded on `wasm32`).
//! * **No sandbox.** Permissions, host capabilities, and isolation are not
//!   implemented (outside opt-in `virtual-fs` path/module confinement).
//!
//! These are current limitations, not planned API contracts. Check the tests
//! and the crate-level documentation for the surface that exists today.

#[cfg(feature = "npm")]
mod github_pkg_loader;
mod loader;
mod reactor;
mod runtime;
mod web_platform;

#[cfg(feature = "vael-archive")]
mod archive;
#[cfg(feature = "vael-chars")]
mod chars;
#[cfg(all(
    not(target_arch = "wasm32"),
    any(
        feature = "vael-os",
        feature = "vael-unix",
        feature = "vael-linux",
        feature = "vael-darwin",
        feature = "vael-darwin-plist",
        feature = "vael-freebsd",
        feature = "vael-os-facades",
        feature = "vael-darwin-plist"
    )
))]
mod coded_job;
#[cfg(feature = "vael-config")]
mod config;
#[cfg(feature = "vael-crypto")]
mod crypto;
#[cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]
mod db;
#[cfg(feature = "vael-dotenv")]
mod dotenv;
#[cfg(feature = "vael-env")]
mod env;
#[cfg(feature = "vael-exec")]
mod exec;
#[cfg(feature = "vael-fetch")]
mod fetch;
#[cfg(feature = "vael-fs")]
mod fs;
#[cfg(feature = "vael-fs")]
mod fs_acl;
#[cfg(any(feature = "vael-fs", feature = "virtual-fs", feature = "vael-fetch"))]
mod fs_hooks;
mod host_bridge;
#[cfg(feature = "vael-html")]
mod html;
#[cfg(feature = "intl-segmenter")]
mod intl_segmenter;
#[cfg(all(feature = "vael-keepass", not(target_arch = "wasm32")))]
mod keepass;
mod native;
#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
mod node_child_spawn;
#[cfg(feature = "node-compat")]
mod node_compat;
#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
mod node_dgram;
#[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
mod node_ffi;
#[cfg(all(feature = "node-http2", not(target_arch = "wasm32")))]
mod node_http2;
#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
mod node_net_tls_dns;
#[cfg(all(feature = "node-quic", not(target_arch = "wasm32")))]
mod node_quic;
#[cfg(all(feature = "node-sqlite", not(target_arch = "wasm32")))]
mod node_sqlite;
#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
mod node_vm;
#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
mod npm_cjs;
#[cfg(feature = "npm")]
mod npm_loader;
#[cfg(all(
    not(target_arch = "wasm32"),
    any(feature = "vael-os", feature = "vael-unix")
))]
mod nss_limit;
#[cfg(feature = "vael-os")]
mod os;
mod perm_state;
mod permissions_api;
#[cfg(any(
    feature = "vael-darwin",
    feature = "vael-darwin-plist",
    all(
        not(target_arch = "wasm32"),
        any(
            feature = "vael-freebsd",
            feature = "vael-linux",
            feature = "vael-os-facades",
            feature = "vael-unix"
        )
    )
))]
mod platform_os;
#[cfg(any(
    feature = "vael-assert",
    feature = "vael-test",
    feature = "vael-results",
    feature = "vael-concurrency"
))]
mod promise;
#[cfg(feature = "remote")]
mod remote_loader;

/// On `wasm32` the native `vael:s3` module is compiled out, which would
/// leave the `vael-s3` feature's `vaeljs-std`/`serde_json` dependencies
/// unused. This anchor keeps those dependencies referenced on wasm.
#[cfg(all(feature = "vael-s3", target_arch = "wasm32"))]
#[allow(dead_code)]
fn vael_s3_wasm_dependency_anchor() {
    use vaeljs_std as _;
    let _ = serde_json::json!(null);
}

#[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
mod otel;
#[cfg(all(feature = "vael-s3", not(target_arch = "wasm32")))]
mod s3;
#[cfg(feature = "vael-ssh")]
mod ssh;
#[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
mod stdio;
#[cfg(feature = "vael-strings")]
mod strings;
#[cfg(feature = "vael-template")]
mod template;
#[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
mod timers;
#[cfg(feature = "vael-uuid")]
mod uuid;
mod vael;
#[cfg(feature = "virtual-fs")]
mod virtual_fs;
#[cfg(any(feature = "vael-win32", feature = "vael-win32-pe"))]
mod win32;
/// QuickJS worker-thread bridge for the engine-neutral `node:worker_threads`
/// protocol.
///
/// Available with the `node-compat` feature on native targets. Spawns one OS
/// thread per worker, constructs the `!Send` QuickJS [`Runtime`] on that
/// thread, installs the shared `host.*` callbacks consumed by the
/// `node:worker_threads` JavaScript, and exposes the shared bounded
/// command/event channels, message ports, worker budget, and termination
/// token.
#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
pub mod worker_threads;

/// Engine-neutral host plugin contract (`HostModule`, `HostValue`, `HostError`,
/// `JsFunctionHandle`, etc.) re-exported from [`vaeljs_module_policy::host`].
pub mod host {
    pub use vaeljs_module_policy::host::*;
}
/// Engine-neutral runtime permission policy re-exported from
/// `vaeljs-module-policy`. The same module (with nominal type identity) is
/// available from `vaeljs-core` as well.
pub use vaeljs_module_policy::permissions;
pub use vaeljs_module_policy::permissions::{
    PermissionEngine, PermissionEngineBuilder, PermissionPolicy, PermissionRule,
};

#[cfg(feature = "npm")]
pub use npm_loader::NpmOptions;
#[cfg(all(feature = "repl", not(target_arch = "wasm32")))]
pub use runtime::{Error, LoadedModule, ReplSession, Runtime, RuntimeOptions, TestReport};
#[cfg(not(all(feature = "repl", not(target_arch = "wasm32"))))]
pub use runtime::{Error, LoadedModule, Runtime, RuntimeOptions, TestReport};

/// Canonical `node:*` specifiers that resolve on native Lite but are excluded on
/// `wasm32-unknown-unknown`.
///
/// `node:sea` is intentionally absent: it is the only `node:*` module that
/// remains available in a `node-compat` `wasm32` build. `node:repl` is excluded
/// together with its `node:vm` dependency, and `node:ffi` is native-only.
pub const WASM_EXCLUDED_NODE_MODULES: &[&str] = &[
    "node:fs/promises",
    "node:dgram",
    "node:vm",
    "node:repl",
    "node:ffi",
    "node:net",
    "node:tls",
    "node:dns",
    "node:dns/promises",
    "node:http",
    "node:https",
    "node:http2",
    "node:quic",
];

/// Returns whether `specifier` is excluded on `wasm32` regardless of the
/// current compilation target.
///
/// # Example
///
/// ```
/// use vaeljs_lite_core::is_node_module_wasm_excluded;
///
/// assert!(!is_node_module_wasm_excluded("node:sea"));
/// assert!(is_node_module_wasm_excluded("node:repl"));
/// assert!(is_node_module_wasm_excluded("node:ffi"));
/// ```
#[must_use]
pub fn is_node_module_wasm_excluded(specifier: &str) -> bool {
    WASM_EXCLUDED_NODE_MODULES.contains(&specifier)
}
#[cfg(feature = "manifest")]
pub use vaeljs_manifest::ImportResolver;
pub use vaeljs_module_policy::host::{
    HostAsyncFn, HostAsyncFuture, HostBigInt, HostCallContext, HostError, HostMarshalLimits,
    HostModule, HostModuleValidationError, HostSyncFn, HostValue, JsFunctionHandle,
};
#[cfg(feature = "node-compat")]
pub use vaeljs_node_core::sea::{SeaAssetError, SeaAssets};
#[cfg(feature = "remote")]
pub use vaeljs_remote::RemoteOptions;

/// Test-only hooks. Compiled only with the off-by-default `test-support`
/// feature, which a normal build never enables.
#[cfg(all(
    feature = "test-support",
    any(feature = "vael-strings", feature = "vael-uuid", feature = "remote")
))]
#[doc(hidden)]
pub mod test_support {
    /// Scripted HTTP response for `Runtime::with_options_and_transport` tests.
    #[cfg(feature = "remote")]
    pub use vaeljs_remote::TestRemoteResponse;
    /// Return `(units, windows)` copied from QuickJS strings by the last
    /// `indexOfFold`/`lastIndexOfFold` calls.
    ///
    /// Used to prove that a small `fromIndex` reads a bounded prefix instead of
    /// copying the whole text.
    #[cfg(feature = "vael-strings")]
    pub fn strings_text_reads() -> (usize, usize) {
        crate::strings::test_reads()
    }

    /// Return the number of source read attempts, including a failed one.
    #[cfg(feature = "vael-strings")]
    pub fn strings_text_attempts() -> usize {
        crate::strings::test_attempts()
    }

    /// Reset the streaming-search read counters and injected failure.
    #[cfg(feature = "vael-strings")]
    pub fn reset_strings_text_reads() {
        crate::strings::reset_test_reads();
    }

    /// Make the read after `loads` successful windows fail with a
    /// guest-visible exception.
    #[cfg(feature = "vael-strings")]
    pub fn fail_strings_after_loads(loads: usize) {
        crate::strings::fail_after_loads(loads);
    }

    /// Make the next UUID entropy draw fail with `VAEL_UUID_RANDOM`.
    ///
    /// The injection is consumed once and exists so the JavaScript error path
    /// can be tested deterministically without a production hook.
    #[cfg(feature = "vael-uuid")]
    pub fn fail_next_uuid_random() {
        crate::uuid::fail_next_uuid_random();
    }
}

#[cfg(all(doctest, feature = "remote"))]
#[doc = include_str!("../README.md")]
#[allow(missing_docs)]
mod readme_doctests {}
