//! Shared metadata and ECMAScript source for the `vael:results` built-in module.
//!
//! The runtime logic lives in `results.js` as a self-contained factory function
//! `(function installVaelResults(host) { ... })` parameterized by the
//! `vael:error` exports and optional Promise/cancellation hooks, plus
//! `results.esm.js` for the ES module wrapper. Neither file depends on V8 or
//! QuickJS.

use crate::{Backend, BuiltinModule};

/// The canonical `vael:results` module specifier and registry key.
pub const SPECIFIER: &str = "vael:results";

/// The sorted named exports of `vael:results`, matching `results.esm.js`.
pub const EXPORTS: &[&str] = &[
    "Fail",
    "Ok",
    "Result",
    "ResultError",
    "all",
    "allSettled",
    "allSettledSync",
    "allSync",
    "fail",
    "failFrom",
    "fromNullable",
    "fromPredicate",
    "gen",
    "isFail",
    "isOk",
    "isResult",
    "match",
    "ok",
    "partition",
    "partitionSync",
    "step",
    "tryCatch",
    "tryCatchSync",
];

/// Factory expression `(function installVaelResults(host) { ... })` returning
/// the frozen `vael:results` module object.
pub const INSTALLER_SOURCE: &str = concat!("(\n", include_str!("results.js"), "\n)");

/// ECMAScript module source re-exporting `Vael.getBuiltInModule("vael:results")`.
pub const ESM_SOURCE: &str = include_str!("results.esm.js");

/// Shared descriptor for `vael:results`.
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
        assert_eq!(EXPORTS.len(), 23);
        for pair in EXPORTS.windows(2) {
            assert!(
                pair[0] < pair[1],
                "EXPORTS not strictly sorted: {} >= {}",
                pair[0],
                pair[1]
            );
        }
        assert!(!ESM_SOURCE.contains("export default"));
        assert!(INSTALLER_SOURCE.contains("function installVaelResults(host)"));
        for name in EXPORTS {
            let esm_binding = format!("export const {name} = results.{name};");
            assert!(
                ESM_SOURCE.contains(&esm_binding),
                "missing ESM export binding: {esm_binding}"
            );
        }
    }

    #[test]
    fn rust_idioms_and_thenable_are_absent_from_surface() {
        for banned in [
            "unwrap",
            "unwrapOr",
            "unwrapOrElse",
            "unwrapErr",
            "andThen",
            "orElse",
            "mapErr",
            "okOr",
            "expect",
        ] {
            assert!(
                !EXPORTS.contains(&banned),
                "banned Rust idiom in EXPORTS: {banned}"
            );
            assert!(
                !ESM_SOURCE.contains(&format!("export const {banned} ")),
                "banned Rust idiom in ESM_SOURCE: {banned}"
            );
        }
    }
}
