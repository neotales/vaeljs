//! Shared metadata and ECMAScript source for the `vael:concurrency` built-in module.
//!
//! The runtime logic lives in `concurrency.js` as a self-contained factory
//! function `(function installVaelConcurrency(host, promiseHooks) { ... })` parameterized by
//! `vael:error` exports, optional `vael:results` exports (for `Task.result()`
//! and `allSettled()`), and optional host timer hooks (`createTimer`,
//! `cancelTimer`), plus `concurrency.esm.js` for the ES module wrapper.
//! Neither file depends on V8 or QuickJS.

use crate::{Backend, BuiltinModule};

/// The canonical `vael:concurrency` module specifier and registry key.
pub const SPECIFIER: &str = "vael:concurrency";

/// The sorted named exports of `vael:concurrency`, matching `concurrency.esm.js`.
pub const EXPORTS: &[&str] = &[
    "CancellationSignal",
    "CancellationSource",
    "ConcurrencyError",
    "Deferred",
    "Latch",
    "Mutex",
    "Queue",
    "Scope",
    "Semaphore",
    "all",
    "allSettled",
    "hasTimers",
    "linkSignals",
    "map",
    "race",
    "raceOk",
    "scoped",
    "sleep",
    "timeout",
];

/// Factory expression `(function installVaelConcurrency(host, promiseHooks) { ... })`
/// returning the frozen `vael:concurrency` module object.
pub const INSTALLER_SOURCE: &str = concat!("(\n", include_str!("concurrency.js"), "\n)");

/// ECMAScript module source re-exporting `Vael.getBuiltInModule("vael:concurrency")`.
pub const ESM_SOURCE: &str = include_str!("concurrency.esm.js");

/// Shared descriptor for `vael:concurrency`.
pub const MODULE: BuiltinModule = BuiltinModule {
    specifier: SPECIFIER,
    exports: EXPORTS,
    backend: Backend::Ecmascript,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_are_sorted_unique_and_match_sources() {
        assert_eq!(EXPORTS.len(), 19);
        for pair in EXPORTS.windows(2) {
            assert!(
                pair[0] < pair[1],
                "EXPORTS not strictly sorted: {} >= {}",
                pair[0],
                pair[1]
            );
        }
        assert!(!ESM_SOURCE.contains("export default"));
        assert!(INSTALLER_SOURCE.contains("function installVaelConcurrency(host, promiseHooks)"));
        for name in EXPORTS {
            let esm_binding = format!("export const {name} = concurrency.{name};");
            assert!(
                ESM_SOURCE.contains(&esm_binding),
                "missing ESM export binding: {esm_binding}"
            );
        }
    }
}
