//! Shared metadata and ECMAScript source for the `vael:ansi` built-in module.
//!
//! The runtime logic lives in `ansi.js` as a self-contained factory function
//! `(function installVaelAnsi(host) { ... })` parameterized by optional host
//! hooks (`getEnv(name)` and `isStdoutTty()`), plus `ansi.esm.js` for the ES
//! module wrapper. Neither file depends on V8 or QuickJS.

use crate::{Backend, BuiltinModule};

/// The canonical `vael:ansi` module specifier and registry key.
pub const SPECIFIER: &str = "vael:ansi";

/// The sorted named exports of `vael:ansi`, matching `ansi.esm.js`.
pub const EXPORTS: &[&str] = &[
    "BEL",
    "CSI",
    "ColorLevel",
    "CursorShape",
    "ESC",
    "OSC",
    "RESET",
    "ST",
    "beep",
    "bg",
    "bgBlack",
    "bgBlue",
    "bgBrightBlack",
    "bgBrightBlue",
    "bgBrightCyan",
    "bgBrightGreen",
    "bgBrightMagenta",
    "bgBrightRed",
    "bgBrightWhite",
    "bgBrightYellow",
    "bgCyan",
    "bgGreen",
    "bgHex",
    "bgMagenta",
    "bgRed",
    "bgRgb24",
    "bgRgb256",
    "bgWhite",
    "bgYellow",
    "black",
    "blink",
    "blue",
    "bold",
    "brightBlack",
    "brightBlue",
    "brightCyan",
    "brightGreen",
    "brightMagenta",
    "brightRed",
    "brightWhite",
    "brightYellow",
    "clearScreen",
    "cursorBack",
    "cursorDown",
    "cursorForward",
    "cursorHide",
    "cursorHome",
    "cursorHorizontalAbsolute",
    "cursorMove",
    "cursorNextLine",
    "cursorPrevLine",
    "cursorRestore",
    "cursorSave",
    "cursorShape",
    "cursorShow",
    "cursorTo",
    "cursorUp",
    "cyan",
    "detectColorLevel",
    "dim",
    "disableLineWrap",
    "enableLineWrap",
    "enterAltScreen",
    "eraseLine",
    "eraseLineToEnd",
    "eraseLineToStart",
    "eraseLines",
    "eraseScreen",
    "eraseScreenToEnd",
    "eraseScreenToStart",
    "eraseScrollback",
    "exitAltScreen",
    "fg",
    "gray",
    "green",
    "hex",
    "hidden",
    "hyperlink",
    "inverse",
    "isColorEnabled",
    "italic",
    "magenta",
    "overline",
    "red",
    "reset",
    "rgb",
    "rgb24",
    "rgb256",
    "scrollDown",
    "scrollUp",
    "setColorLevel",
    "setTitle",
    "strikethrough",
    "stripAnsi",
    "style",
    "syncOutput",
    "syncOutputEnd",
    "syncOutputStart",
    "truncate",
    "underline",
    "visibleWidth",
    "white",
    "wrap",
    "yellow",
];

/// Factory expression `(function installVaelAnsi(host) { ... })` returning the
/// frozen `vael:ansi` module object.
pub const INSTALLER_SOURCE: &str = concat!(
    "(function () {\n",
    include_str!("ansi_common.js"),
    "\nreturn (\n",
    include_str!("ansi.js"),
    "\n);\n})()"
);

/// ECMAScript module source re-exporting `Vael.getBuiltInModule("vael:ansi")`.
pub const ESM_SOURCE: &str = include_str!("ansi.esm.js");

/// Shared descriptor for `vael:ansi`.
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
        assert_eq!(EXPORTS.len(), 104);
        for pair in EXPORTS.windows(2) {
            assert!(
                pair[0] < pair[1],
                "EXPORTS not strictly sorted: {} >= {}",
                pair[0],
                pair[1]
            );
        }
        assert!(!ESM_SOURCE.contains("export default"));
        for name in EXPORTS {
            let esm_binding = format!("export const {name} = ansi.{name};");
            assert!(
                ESM_SOURCE.contains(&esm_binding),
                "missing ESM export binding: {esm_binding}"
            );
            let installer_prop = format!("mod.{name} =");
            assert!(
                INSTALLER_SOURCE.contains(&installer_prop),
                "missing installer property: {installer_prop}"
            );
        }
    }
}
