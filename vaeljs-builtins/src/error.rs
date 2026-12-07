//! Shared metadata and ECMAScript source for the `vael:error` built-in module.
//!
//! The runtime logic lives in `error.js` as a self-contained factory function
//! `(function installVaelError(host) { ... })` returning a frozen module
//! object, plus `error.esm.js` for the ES module wrapper. Neither file depends
//! on V8 or QuickJS.

use crate::{Backend, BuiltinModule};

/// The canonical `vael:error` module specifier and registry key.
pub const SPECIFIER: &str = "vael:error";

/// The sorted named exports of `vael:error`, matching `error.esm.js`.
pub const EXPORTS: &[&str] = &[
    "CancelledError",
    "Panic",
    "TaggedError",
    "TimeoutError",
    "UnhandledError",
    "VaelError",
    "causeChain",
    "findCause",
    "formatError",
    "hasCode",
    "isPanic",
    "isTaggedError",
    "matchError",
    "matchErrorPartial",
    "panic",
];

/// Factory expression `(function installVaelError(host) { ... })` returning the
/// frozen `vael:error` module object.
pub const INSTALLER_SOURCE: &str = concat!("(\n", include_str!("error.js"), "\n)");

/// ECMAScript module source re-exporting `Vael.getBuiltInModule("vael:error")`.
pub const ESM_SOURCE: &str = include_str!("error.esm.js");

/// Shared descriptor for `vael:error`.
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
        assert_eq!(EXPORTS.len(), 15);
        for pair in EXPORTS.windows(2) {
            assert!(
                pair[0] < pair[1],
                "EXPORTS not strictly sorted: {} >= {}",
                pair[0],
                pair[1]
            );
        }
        assert!(!ESM_SOURCE.contains("export default"));
        assert!(INSTALLER_SOURCE.contains("function installVaelError(host)"));
        for name in EXPORTS {
            let esm_binding = format!("export const {name} = error.{name};");
            assert!(
                ESM_SOURCE.contains(&esm_binding),
                "missing ESM export binding: {esm_binding}"
            );
        }
    }
}
