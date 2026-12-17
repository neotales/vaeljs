//! Shared metadata and ECMAScript source for the `vael:resilience` and
//! `vael:resilience/http` built-in modules.
//!
//! The runtime logic lives in `resilience.js` as a self-contained factory
//! function `(function installVaelResilience(host) { ... })` parameterized by
//! `vael:error`, `vael:results`, and `vael:concurrency` exports plus optional
//! monotonic `nowMs()`, `isNativePromise()`, and `observePromise()` host hooks,
//! returning a frozen map from each canonical specifier to its frozen module
//! object. Neither file depends on V8 or QuickJS.

use crate::{Backend, BuiltinModule};

/// The canonical `vael:resilience` module specifier and registry key.
pub const SPECIFIER: &str = "vael:resilience";

/// The canonical `vael:resilience/http` subpath specifier and registry key.
pub const HTTP_SPECIFIER: &str = "vael:resilience/http";

/// The sorted named exports of `vael:resilience`, matching `resilience.esm.js`.
pub const EXPORTS: &[&str] = &[
    "Bulkhead",
    "CircuitBreaker",
    "Delay",
    "ManualClock",
    "Pipeline",
    "Policy",
    "RateLimiter",
    "ResilienceError",
    "SystemClock",
    "outcomeToResult",
    "retry",
    "retrySync",
];

/// The sorted named exports of `vael:resilience/http`, matching
/// `resilience_http.esm.js`.
pub const HTTP_EXPORTS: &[&str] = &["mayRetryMethod", "retryAfter", "retryStatus"];

/// Factory expression `(function installVaelResilience(host) { ... })`
/// returning a frozen map from each `vael:resilience*` specifier to its
/// frozen module object.
pub const INSTALLER_SOURCE: &str = concat!("(\n", include_str!("resilience.js"), "\n)");

/// ECMAScript module source re-exporting `Vael.getBuiltInModule("vael:resilience")`.
pub const ESM_SOURCE: &str = include_str!("resilience.esm.js");

/// ECMAScript module source re-exporting `Vael.getBuiltInModule("vael:resilience/http")`.
pub const HTTP_ESM_SOURCE: &str = include_str!("resilience_http.esm.js");

/// Shared descriptor for `vael:resilience`.
pub const MODULE: BuiltinModule = BuiltinModule {
    specifier: SPECIFIER,
    exports: EXPORTS,
    backend: Backend::Ecmascript,
};

/// Shared descriptor for `vael:resilience/http`.
pub const HTTP_MODULE: BuiltinModule = BuiltinModule {
    specifier: HTTP_SPECIFIER,
    exports: HTTP_EXPORTS,
    backend: Backend::Ecmascript,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_are_sorted_unique_and_match_esm_wrappers() {
        let specs: &[(&str, &[&str], &str, &str)] = &[
            (SPECIFIER, EXPORTS, ESM_SOURCE, "resilience"),
            (
                HTTP_SPECIFIER,
                HTTP_EXPORTS,
                HTTP_ESM_SOURCE,
                "resilienceHttp",
            ),
        ];

        assert_eq!(EXPORTS.len(), 12);
        assert_eq!(HTTP_EXPORTS.len(), 3);
        assert!(INSTALLER_SOURCE.contains("function installVaelResilience(host)"));

        for (specifier, exports, esm, var_name) in specs {
            for pair in exports.windows(2) {
                assert!(
                    pair[0] < pair[1],
                    "{specifier} EXPORTS not strictly sorted: {} >= {}",
                    pair[0],
                    pair[1]
                );
            }
            assert!(
                !esm.contains("export default"),
                "{specifier} must not have a default export"
            );
            let bundle_key = format!("bundle[\"{specifier}\"]");
            assert!(
                INSTALLER_SOURCE.contains(&bundle_key),
                "missing bundle entry for {specifier}"
            );
            for name in *exports {
                let binding = format!("export const {name} = {var_name}.{name};");
                assert!(
                    esm.contains(&binding),
                    "missing ESM binding in {specifier}: {binding}"
                );
            }
        }
    }
}
