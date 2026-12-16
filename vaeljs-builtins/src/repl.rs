//! Private interactive REPL realm helper source.
//!
//! This is not a `vael:repl` public module. Each engine evaluates the
//! installer once after runtime bootstrap and keeps the returned helper rooted
//! privately; no guest global or re-importable specifier is created. The helper
//! captures its intrinsics before user code, holds the private binding cell
//! table and automatic `_`/`_error` slots, validates and commits turn records,
//! renders values safely with `vael:fmt`/`vael:ansi`, and performs getter-free,
//! proxy-safe tab completion.

/// Factory expression `(function installVaelRepl(host) { ... })` returning the
/// private helper object. The engine supplies `host` with private native
/// predicates (`isProxy`, `isPromise`, `isError`), environment lookup, the
/// captured real global object, the enabled module snapshot, and the private
/// `fmt`/`ansi` module objects.
pub const INSTALLER_SOURCE: &str = concat!("(\n", include_str!("repl.js"), "\n)");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repl_is_not_a_public_builtin_module() {
        assert!(crate::module("vael:repl").is_none());
        assert!(crate::module("repl").is_none());
        assert!(
            !crate::MODULES
                .iter()
                .any(|module| module.specifier.contains("repl"))
        );
    }

    #[test]
    fn installer_source_is_private_factory_with_expected_surface() {
        assert!(INSTALLER_SOURCE.contains("function installVaelRepl(host)"));
        for marker in [
            "function invoke(factory)",
            "function commitSuccess(box, expectedNames, columns, interactive)",
            "function commitFailure(box, columns, interactive)",
            "function complete(kind, prefix, root, segmentsJoined)",
            "function requireExport(mod, name)",
            "function formatReason(reason, columns)",
            "hostIsProxy",
            "hostIsPromise",
            "hostIsError",
            "getOwnPropertyDescriptor",
            "setAutomaticSlot",
            "validateStyle",
            "NO_COLOR",
            "FORCE_COLOR",
            "TERM",
            "opts.colors = false",
            "opts.getters = false",
        ] {
            assert!(
                INSTALLER_SOURCE.contains(marker),
                "missing marker: {marker}"
            );
        }
        // No public module facade or export statement is embedded.
        assert!(!INSTALLER_SOURCE.contains("export const"));
        assert!(!INSTALLER_SOURCE.contains("Vael.getBuiltInModule(\"vael:repl\""));
    }

    #[test]
    fn styling_is_allowlisted_zero_cyan() {
        assert!(INSTALLER_SOURCE.contains("\"\\x1b[32m\""));
        assert!(INSTALLER_SOURCE.contains("\"\\x1b[33m\""));
        assert!(INSTALLER_SOURCE.contains("\"\\x1b[35m\""));
        assert!(INSTALLER_SOURCE.contains("\"\\x1b[90m\""));
        assert!(INSTALLER_SOURCE.contains("\"\\x1b[39m\""));
        for forbidden in ["\\x1b[36m", "\\x1b[96m", "\\x1b[46m", "\\x1b[106m"] {
            assert!(!INSTALLER_SOURCE.contains(forbidden), "{forbidden}");
        }
    }

    #[test]
    fn completion_never_uses_user_key_reads_or_for_in() {
        assert!(!INSTALLER_SOURCE.contains("receiver[key]"));
        assert!(!INSTALLER_SOURCE.contains("for (const key in"));
        assert!(!INSTALLER_SOURCE.contains("for (let key in"));
        assert!(!INSTALLER_SOURCE.contains("instanceof"));
    }
}
