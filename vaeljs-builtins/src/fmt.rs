//! Shared metadata and ECMAScript source for the `vael:fmt` built-in module
//! and its five subpaths (`vael:fmt/printf`, `vael:fmt/inspect`,
//! `vael:fmt/strip-ansi-code`, `vael:fmt/bytes`, `vael:fmt/duration`).
//!
//! The runtime logic lives in `fmt.js` as a self-contained factory function
//! `(function installVaelFmt(host) { ... })` parameterized by optional host
//! hooks (`writeStdout(text)` and `getEnv(name)`), returning a frozen map from
//! each canonical specifier to its frozen module object. Neither file depends
//! on V8 or QuickJS.

use crate::{Backend, BuiltinModule};

/// The canonical `vael:fmt` module specifier and registry key.
pub const SPECIFIER: &str = "vael:fmt";

/// The canonical `vael:fmt/printf` subpath specifier and registry key.
pub const PRINTF_SPECIFIER: &str = "vael:fmt/printf";

/// The canonical `vael:fmt/inspect` subpath specifier and registry key.
pub const INSPECT_SPECIFIER: &str = "vael:fmt/inspect";

/// The canonical `vael:fmt/strip-ansi-code` subpath specifier and registry key.
pub const STRIP_ANSI_CODE_SPECIFIER: &str = "vael:fmt/strip-ansi-code";

/// The canonical `vael:fmt/bytes` subpath specifier and registry key.
pub const BYTES_SPECIFIER: &str = "vael:fmt/bytes";

/// The canonical `vael:fmt/duration` subpath specifier and registry key.
pub const DURATION_SPECIFIER: &str = "vael:fmt/duration";

/// The sorted named exports of `vael:fmt`, matching `fmt.esm.js`.
pub const EXPORTS: &[&str] = &[
    "echo",
    "echof",
    "eerrorf",
    "eprint",
    "eprintf",
    "errorf",
    "formatBytes",
    "formatDuration",
    "inspect",
    "print",
    "printf",
    "setNoColor",
    "sprintf",
    "stripAnsiCode",
    "write",
    "writeLine",
];

/// The sorted named exports of `vael:fmt/printf`, matching `fmt_printf.esm.js`.
pub const PRINTF_EXPORTS: &[&str] = &[
    "echo",
    "echof",
    "eerrorf",
    "eprint",
    "eprintf",
    "errorf",
    "print",
    "printf",
    "setNoColor",
    "sprintf",
    "write",
    "writeLine",
];

/// The sorted named exports of `vael:fmt/inspect`, matching `fmt_inspect.esm.js`.
pub const INSPECT_EXPORTS: &[&str] = &["inspect", "setNoColor"];

/// The sorted named exports of `vael:fmt/strip-ansi-code`, matching
/// `fmt_strip_ansi_code.esm.js`.
pub const STRIP_ANSI_CODE_EXPORTS: &[&str] = &["stripAnsiCode"];

/// The sorted named exports of `vael:fmt/bytes`, matching `fmt_bytes.esm.js`.
pub const BYTES_EXPORTS: &[&str] = &["format", "formatBytes"];

/// The sorted named exports of `vael:fmt/duration`, matching
/// `fmt_duration.esm.js`.
pub const DURATION_EXPORTS: &[&str] = &["format", "formatDuration"];

/// Factory expression `(function installVaelFmt(host) { ... })` returning a
/// frozen map from each `vael:fmt*` specifier to its frozen module object.
pub const INSTALLER_SOURCE: &str = concat!(
    "(function () {\n",
    include_str!("ansi_common.js"),
    "\nreturn (\n",
    include_str!("fmt.js"),
    "\n);\n})()"
);

/// ECMAScript module source re-exporting `Vael.getBuiltInModule("vael:fmt")`.
pub const ESM_SOURCE: &str = include_str!("fmt.esm.js");

/// ECMAScript module source re-exporting `Vael.getBuiltInModule("vael:fmt/printf")`.
pub const PRINTF_ESM_SOURCE: &str = include_str!("fmt_printf.esm.js");

/// ECMAScript module source re-exporting `Vael.getBuiltInModule("vael:fmt/inspect")`.
pub const INSPECT_ESM_SOURCE: &str = include_str!("fmt_inspect.esm.js");

/// ECMAScript module source re-exporting
/// `Vael.getBuiltInModule("vael:fmt/strip-ansi-code")`.
pub const STRIP_ANSI_CODE_ESM_SOURCE: &str = include_str!("fmt_strip_ansi_code.esm.js");

/// ECMAScript module source re-exporting `Vael.getBuiltInModule("vael:fmt/bytes")`.
pub const BYTES_ESM_SOURCE: &str = include_str!("fmt_bytes.esm.js");

/// ECMAScript module source re-exporting `Vael.getBuiltInModule("vael:fmt/duration")`.
pub const DURATION_ESM_SOURCE: &str = include_str!("fmt_duration.esm.js");

/// Shared descriptor for `vael:fmt`.
pub const MODULE: BuiltinModule = BuiltinModule {
    specifier: SPECIFIER,
    exports: EXPORTS,
    backend: Backend::Ecmascript,
};

/// Shared descriptor for `vael:fmt/printf`.
pub const PRINTF_MODULE: BuiltinModule = BuiltinModule {
    specifier: PRINTF_SPECIFIER,
    exports: PRINTF_EXPORTS,
    backend: Backend::Ecmascript,
};

/// Shared descriptor for `vael:fmt/inspect`.
pub const INSPECT_MODULE: BuiltinModule = BuiltinModule {
    specifier: INSPECT_SPECIFIER,
    exports: INSPECT_EXPORTS,
    backend: Backend::Ecmascript,
};

/// Shared descriptor for `vael:fmt/strip-ansi-code`.
pub const STRIP_ANSI_CODE_MODULE: BuiltinModule = BuiltinModule {
    specifier: STRIP_ANSI_CODE_SPECIFIER,
    exports: STRIP_ANSI_CODE_EXPORTS,
    backend: Backend::Ecmascript,
};

/// Shared descriptor for `vael:fmt/bytes`.
pub const BYTES_MODULE: BuiltinModule = BuiltinModule {
    specifier: BYTES_SPECIFIER,
    exports: BYTES_EXPORTS,
    backend: Backend::Ecmascript,
};

/// Shared descriptor for `vael:fmt/duration`.
pub const DURATION_MODULE: BuiltinModule = BuiltinModule {
    specifier: DURATION_SPECIFIER,
    exports: DURATION_EXPORTS,
    backend: Backend::Ecmascript,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subpath_exports_are_sorted_unique_and_match_esm_wrappers() {
        let specs: &[(&str, &[&str], &str, &str)] = &[
            (SPECIFIER, EXPORTS, ESM_SOURCE, "fmt"),
            (
                PRINTF_SPECIFIER,
                PRINTF_EXPORTS,
                PRINTF_ESM_SOURCE,
                "fmtPrintf",
            ),
            (
                INSPECT_SPECIFIER,
                INSPECT_EXPORTS,
                INSPECT_ESM_SOURCE,
                "fmtInspect",
            ),
            (
                STRIP_ANSI_CODE_SPECIFIER,
                STRIP_ANSI_CODE_EXPORTS,
                STRIP_ANSI_CODE_ESM_SOURCE,
                "fmtStripAnsiCode",
            ),
            (BYTES_SPECIFIER, BYTES_EXPORTS, BYTES_ESM_SOURCE, "fmtBytes"),
            (
                DURATION_SPECIFIER,
                DURATION_EXPORTS,
                DURATION_ESM_SOURCE,
                "fmtDuration",
            ),
        ];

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
