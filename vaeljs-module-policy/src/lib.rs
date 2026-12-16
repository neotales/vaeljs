//! Engine-independent module policy shared by the vaeljs runtimes.
//!
//! This crate holds the decisions that do not depend on V8, QuickJS, or any
//! other JavaScript engine: which file extensions are executable modules, which
//! extensions are recognised but unsupported, and which specifiers are file
//! paths rather than bare module names. Both the V8 runtime (`vaeljs-core`) and
//! the QuickJS runtime (`vaeljs-lite-core`) depend on it, so an extension that one
//! engine rejects is rejected with the same reason by the other.
//!
//! With default features, the crate has no dependencies and performs no I/O.
//! Opt-in features expose deterministic test-glob expansion (`test-glob`) and
//! erasable TypeScript stripping (`typescript`). Engine-specific work — reading
//! files, loading modules, and reporting JavaScript errors — stays in each
//! runtime.
//!
//! This is deliberately a small shared surface. It does not claim that the two
//! runtimes implement the same JavaScript surface: the QuickJS runtime executes
//! ECMAScript and erasable TypeScript modules without host asynchrony or remote
//! loading.

#![forbid(unsafe_code)]

use std::path::Path;

pub mod cjs_exports;
#[cfg(feature = "cjs-exports")]
pub mod esm_static;
pub mod host;
pub mod import_attr;
pub mod permissions;
#[cfg(feature = "repl")]
pub mod repl;
#[cfg(feature = "test-glob")]
pub mod test_glob;
#[cfg(feature = "typescript")]
pub mod typescript;

pub use permissions::*;

#[cfg(feature = "cjs-exports")]
pub use cjs_exports::{
    CJS_REEXPORT_MAX_DEPTH, CJS_REEXPORT_MAX_FILES, CjsExportScan, MAX_CJS_EXPORT_SOURCE_BYTES,
    MAX_REEXPORT_ATTEMPTS, MAX_REEXPORT_TOTAL_BYTES, extract_cjs_named_exports,
    looks_like_esm_syntax, named_exports_following, named_exports_following_resolved,
    scan_cjs_exports,
};
pub use cjs_exports::{
    CjsReexportTarget, js_string_literal, render_cjs_facade, render_json_facade,
};
#[cfg(feature = "cjs-exports")]
pub use esm_static::{EsmStaticEdge, EsmStaticScan, scan_esm_static};

fn normalize_blocked_entry(entry: &str) -> String {
    let mut normalized = entry.to_ascii_lowercase();
    while normalized.ends_with('/') {
        normalized.pop();
    }
    normalized
}

fn blocked_aliases(specifier: &str) -> Option<String> {
    let (prefix, rest) = match specifier.strip_prefix("node:") {
        Some(rest) => ("node:", rest),
        None => ("", specifier),
    };
    for (from, to) in [("sys", "util"), ("util", "sys")] {
        let Some(tail) = rest.strip_prefix(from) else {
            continue;
        };
        if tail.is_empty() || tail.starts_with('/') {
            return Some(format!("{prefix}{to}{tail}"));
        }
    }
    None
}

fn push_blocked_variants(specifier: &str, include_prefixes: bool, out: &mut Vec<String>) {
    let mut current = specifier.to_owned();
    loop {
        let mut push = |value: String| {
            if !out.contains(&value) {
                out.push(value);
            }
        };
        push(current.clone());
        if let Some(bare) = current.strip_prefix("node:") {
            push(bare.to_owned());
        }
        if let Some(alias) = blocked_aliases(&current) {
            push(alias.clone());
            if let Some(bare) = alias.strip_prefix("node:") {
                push(bare.to_owned());
            }
        }
        if !include_prefixes {
            break;
        }
        let Some(pos) = current.rfind('/') else {
            break;
        };
        current.truncate(pos);
    }
}

/// Returns `true` when canonical builtin `canonical` is disabled by `blocked`.
///
/// Blocking a parent module also blocks every `/`-separated subpath
/// (`node:fs` blocks `node:fs/promises`, `vael:db` blocks `vael:db/migrate`),
/// bare and `node:`-prefixed forms match alike, and `node:sys` is treated as an
/// alias of `node:util` (including subpaths). Blocking a subpath does not block
/// its parent. Entries are normalized with ASCII lowercasing and trailing `/`
/// trimming, so `Node:FS/` and `fs/` behave like `node:fs`.
pub fn is_builtin_blocked<'a, I>(canonical: &str, blocked: I) -> bool
where
    I: IntoIterator<Item = &'a str>,
{
    let canonical = normalize_blocked_entry(canonical);
    let mut canonical_forms = Vec::new();
    push_blocked_variants(&canonical, true, &mut canonical_forms);
    for entry in blocked {
        let entry = normalize_blocked_entry(entry);
        if entry.is_empty() {
            continue;
        }
        let mut entry_forms = Vec::new();
        push_blocked_variants(&entry, false, &mut entry_forms);
        if canonical_forms
            .iter()
            .any(|candidate| entry_forms.contains(candidate))
        {
            return true;
        }
    }
    false
}

/// How a file would be executed, decided by its name alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModuleFormat {
    /// ECMAScript, passed to the engine unchanged.
    JavaScript,
    /// TypeScript, which a runtime must reduce to ECMAScript before evaluating.
    TypeScript,
}

/// The module type declared by the nearest `package.json` `"type"` field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackageType {
    /// `"type": "module"` — `.js` and `.ts` files are treated as ECMAScript/TypeScript modules.
    Module,
    /// `"type": "commonjs"` — `.js` files are CommonJS and rejected.
    CommonJs,
    /// `"type"` is omitted — `.js` defaults to CommonJS in npm packages and is rejected.
    Unspecified,
}

const JSX_REASON: &str =
    "JSX and TSX are not implemented; use .ts, .mts, or .vts, or transpile the JSX first";
const CTS_REASON: &str =
    "CommonJS TypeScript (.cts) is not supported; use .ts, .mts, or .vts instead";
const DECLARATION_REASON: &str = "declaration files (.d.ts, .d.mts, .d.vts, and .d.cts) describe types and contain no runnable code";
const COMMONJS_REASON: &str = "the .cjs extension is not supported; vaeljs runs ECMAScript modules";
const PACKAGE_COMMONJS_REASON: &str = "CommonJS modules (.js without \"type\": \"module\") are not supported; vaeljs runs ECMAScript modules";
const PACKAGE_EXPLICIT_COMMONJS_REASON: &str = "CommonJS modules (.js under \"type\": \"commonjs\") are not supported; vaeljs runs ECMAScript modules";
const PACKAGE_TS_TYPE_REASON: &str =
    "TypeScript (.ts) inside a package requires \"type\": \"module\" in the nearest package.json";
const PACKAGE_EXTENSIONLESS_REASON: &str = "extensionless files inside a package are not supported; use .mjs, .vjs, .mts, .vts, or .js/.ts under \"type\": \"module\"";
const JSON_REASON: &str = "ERR_IMPORT_ATTRIBUTE_MISSING: JSON modules require an import attribute `with { type: \"json\" }`";
const WASM_REASON: &str =
    "WebAssembly modules are not implemented; only ECMAScript modules are loaded";
const NATIVE_REASON: &str = "native addons are not implemented";

/// Returns the format of a file, or why it is not an executable module.
///
/// `.js`, `.mjs`, and `.vjs` are JavaScript. `.ts`, `.mts`, and `.vts` are
/// TypeScript and must be type-stripped by the calling runtime before
/// evaluation. An absent extension is accepted and treated as JavaScript.
/// Declaration files, JSX and TSX, CommonJS, JSON, WebAssembly, native addons,
/// and unknown extensions are rejected with a reason. The check is by name
/// only; the file is not opened.
///
/// A runtime that does not implement TypeScript must reject
/// [`ModuleFormat::TypeScript`] explicitly rather than passing the source to an
/// engine. This function only classifies the name.
pub fn module_format(path: &Path) -> Result<ModuleFormat, String> {
    if is_declaration_file(path) {
        return Err(DECLARATION_REASON.to_string());
    }
    let Some(extension) = path.extension() else {
        return Ok(ModuleFormat::JavaScript);
    };
    let extension = match extension.to_str() {
        Some(extension) => extension.to_ascii_lowercase(),
        None => return Err("the file extension is not valid UTF-8".to_string()),
    };

    let reason = match extension.as_str() {
        "js" | "mjs" | "vjs" => return Ok(ModuleFormat::JavaScript),
        "ts" | "mts" | "vts" => return Ok(ModuleFormat::TypeScript),
        "tsx" | "jsx" => JSX_REASON,
        "cts" => CTS_REASON,
        "cjs" => COMMONJS_REASON,
        "json" => JSON_REASON,
        "wasm" => WASM_REASON,
        "node" => NATIVE_REASON,
        other => {
            return Err(format!(
                "unknown module extension `.{other}`; vaeljs loads ECMAScript modules (.js, .mjs, or .vjs) and erasable TypeScript (.ts, .mts, or .vts)"
            ));
        }
    };
    Err(reason.to_string())
}

/// Returns the format of a file inside a package whose nearest `package.json`
/// declares `nearest_type`, or why it is not an executable module.
///
/// Unlike [`module_format`], this applies strict package-boundary rules:
/// - `.mjs` and `.vjs` are always [`ModuleFormat::JavaScript`].
/// - `.mts` and `.vts` are always [`ModuleFormat::TypeScript`].
/// - `.js` is [`ModuleFormat::JavaScript`] only when `nearest_type` is
///   [`PackageType::Module`]; [`PackageType::CommonJs`] and
///   [`PackageType::Unspecified`] fail closed as unsupported CommonJS.
/// - `.ts` is [`ModuleFormat::TypeScript`] only when `nearest_type` is
///   [`PackageType::Module`].
/// - `.cjs`, `.cts`, `.d.ts`, `.d.mts`, `.d.vts`, `.d.cts`, `.tsx`, `.jsx`,
///   `.json`, `.wasm`, `.node`, extensionless files, and unknown extensions
///   fail closed.
pub fn package_module_format(
    path: &Path,
    nearest_type: PackageType,
) -> Result<ModuleFormat, String> {
    if is_declaration_file(path) {
        return Err(DECLARATION_REASON.to_string());
    }
    let Some(extension) = path.extension() else {
        return Err(PACKAGE_EXTENSIONLESS_REASON.to_string());
    };
    let extension = match extension.to_str() {
        Some(extension) => extension.to_ascii_lowercase(),
        None => return Err("the file extension is not valid UTF-8".to_string()),
    };

    let reason = match extension.as_str() {
        "mjs" | "vjs" => return Ok(ModuleFormat::JavaScript),
        "mts" | "vts" => return Ok(ModuleFormat::TypeScript),
        "js" => match nearest_type {
            PackageType::Module => return Ok(ModuleFormat::JavaScript),
            PackageType::CommonJs => PACKAGE_EXPLICIT_COMMONJS_REASON,
            PackageType::Unspecified => PACKAGE_COMMONJS_REASON,
        },
        "ts" => match nearest_type {
            PackageType::Module => return Ok(ModuleFormat::TypeScript),
            PackageType::CommonJs | PackageType::Unspecified => PACKAGE_TS_TYPE_REASON,
        },
        "tsx" | "jsx" => JSX_REASON,
        "cts" => CTS_REASON,
        "cjs" => COMMONJS_REASON,
        "json" => JSON_REASON,
        "wasm" => WASM_REASON,
        "node" => NATIVE_REASON,
        other => {
            return Err(format!(
                "unknown module extension `.{other}`; vaeljs loads ECMAScript modules (.mjs, .vjs, or .js under \"type\": \"module\") and erasable TypeScript (.mts, .vts, or .ts under \"type\": \"module\")"
            ));
        }
    };
    Err(reason.to_string())
}

/// How an `npm:` package file is loaded when confined CommonJS is enabled.
///
/// [`package_module_format`] stays the ESM contract. Callers that want CJS or
/// JSON inside a virtual `npm://` package call this function instead.
/// `--no-npm-cjs` keeps calling [`package_module_format`], so those error
/// strings stay stable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NpmLoadKind {
    /// ECMAScript or erasable TypeScript. Do not wrap.
    Esm(ModuleFormat),
    /// CommonJS. The loader emits a facade and evaluates the wrapper.
    CommonJs,
    /// JSON. The loader emits a JSON facade. Not an ESM import under
    /// [`package_module_format`].
    Json,
    /// A non-executable package file resolved for an import attribute.
    ///
    /// `.json`, `.txt`, `.bin`, `.wasm`, and the other names
    /// [`import_attr::is_import_attribute_asset`] accepts are not ECMAScript.
    /// Executable loaders must reject this variant. A
    /// `with { type: "json" | "text" | "bytes" }` load reads the verified bytes
    /// separately. An untyped import fails closed.
    Asset,
}

/// Classifies a file inside an `npm:` package for the confined CommonJS loader.
///
/// Extension rules match [`package_module_format`], including the same error
/// strings for `.node`, `.cts`, `.tsx`, `.jsx`, `.wasm`, declaration files,
/// extensionless paths, and unknown extensions. `.cjs` and `.json` are
/// accepted here, and `.js` without `"type": "module"` is [`NpmLoadKind::CommonJs`]
/// rather than an error. `.mjs` inside a CommonJS package stays ESM.
pub fn npm_load_kind(path: &Path, nearest_type: PackageType) -> Result<NpmLoadKind, String> {
    if is_declaration_file(path) {
        return Err(DECLARATION_REASON.to_string());
    }
    let Some(extension) = path.extension() else {
        return Err(PACKAGE_EXTENSIONLESS_REASON.to_string());
    };
    let extension = match extension.to_str() {
        Some(extension) => extension.to_ascii_lowercase(),
        None => return Err("the file extension is not valid UTF-8".to_string()),
    };

    match extension.as_str() {
        "mjs" | "vjs" => Ok(NpmLoadKind::Esm(ModuleFormat::JavaScript)),
        "mts" | "vts" => Ok(NpmLoadKind::Esm(ModuleFormat::TypeScript)),
        "js" => match nearest_type {
            PackageType::Module => Ok(NpmLoadKind::Esm(ModuleFormat::JavaScript)),
            PackageType::CommonJs | PackageType::Unspecified => Ok(NpmLoadKind::CommonJs),
        },
        "ts" => match nearest_type {
            PackageType::Module => Ok(NpmLoadKind::Esm(ModuleFormat::TypeScript)),
            PackageType::CommonJs | PackageType::Unspecified => {
                Err(PACKAGE_TS_TYPE_REASON.to_string())
            }
        },
        "cjs" => Ok(NpmLoadKind::CommonJs),
        "json" => Ok(NpmLoadKind::Json),
        "tsx" | "jsx" => Err(JSX_REASON.to_string()),
        "cts" => Err(CTS_REASON.to_string()),
        "wasm" => Err(WASM_REASON.to_string()),
        "node" => Err(NATIVE_REASON.to_string()),
        other => Err(format!(
            "unknown module extension `.{other}`; vaeljs loads ECMAScript modules (.mjs, .vjs, or .js under \"type\": \"module\") and erasable TypeScript (.mts, .vts, or .ts under \"type\": \"module\")"
        )),
    }
}

/// Returns whether a file name is a declaration file.
///
/// `.d.ts`, `.d.mts`, `.d.vts`, and `.d.cts` are recognised for identity only;
/// they contain no runnable code.
fn is_declaration_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".d.ts")
        || lower.ends_with(".d.mts")
        || lower.ends_with(".d.vts")
        || lower.ends_with(".d.cts")
}

/// Returns whether a specifier is written as a filesystem path rather than a
/// bare module name.
///
/// This recognises POSIX absolute paths, POSIX relative paths, Windows relative
/// paths written with backslashes, and Windows UNC paths. It does not decide
/// whether a file exists and does not normalise or canonicalise the path.
pub fn is_path_specifier(specifier: &str) -> bool {
    specifier.starts_with('/')
        || specifier.starts_with("./")
        || specifier.starts_with("../")
        || specifier.starts_with(".\\")
        || specifier.starts_with("..\\")
        || specifier.starts_with("\\\\")
}

#[cfg(all(doctest, feature = "typescript"))]
#[doc = include_str!("../README.md")]
#[allow(missing_docs)]
mod readme_doctests {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn javascript_extensions_are_executable() {
        assert_eq!(
            module_format(Path::new("main.js")),
            Ok(ModuleFormat::JavaScript)
        );
        assert_eq!(
            module_format(Path::new("MAIN.MJS")),
            Ok(ModuleFormat::JavaScript)
        );
        assert_eq!(
            module_format(Path::new("main.vjs")),
            Ok(ModuleFormat::JavaScript)
        );
        assert_eq!(
            module_format(Path::new("MAIN.VJS")),
            Ok(ModuleFormat::JavaScript)
        );
        assert_eq!(
            module_format(Path::new("main")),
            Ok(ModuleFormat::JavaScript)
        );
    }

    #[test]
    fn typescript_extensions_are_classified_for_stripping() {
        assert_eq!(
            module_format(Path::new("main.ts")),
            Ok(ModuleFormat::TypeScript)
        );
        assert_eq!(
            module_format(Path::new("main.MTS")),
            Ok(ModuleFormat::TypeScript)
        );
        assert_eq!(
            module_format(Path::new("main.vts")),
            Ok(ModuleFormat::TypeScript)
        );
        assert_eq!(
            module_format(Path::new("MAIN.VTS")),
            Ok(ModuleFormat::TypeScript)
        );
    }

    #[test]
    fn unsupported_extensions_name_the_reason() {
        let cases = [
            ("old.cjs", ".cjs extension is not supported"),
            ("view.tsx", "JSX and TSX are not implemented"),
            ("types.d.ts", "declaration files"),
            ("types.d.vts", "declaration files"),
            ("TYPES.D.VTS", "declaration files"),
            ("data.json", "ERR_IMPORT_ATTRIBUTE_MISSING"),
            ("module.wasm", "WebAssembly modules are not implemented"),
            ("addon.node", "native addons are not implemented"),
        ];
        for (name, expected) in cases {
            let reason = module_format(Path::new(name)).expect_err(name);
            assert!(reason.contains(expected), "`{name}`: {reason}");
        }
    }

    #[test]
    fn unknown_extensions_are_rejected() {
        let reason = module_format(Path::new("main.txt")).expect_err("unknown extension");
        assert!(
            reason.contains("unknown module extension `.txt`"),
            "{reason}"
        );
    }

    #[test]
    fn path_specifiers_cover_both_separators() {
        for specifier in [
            "/tmp/main.js",
            "./main.js",
            "../main.js",
            ".\\main.js",
            "..\\main.js",
            "\\\\server\\share\\main.js",
        ] {
            assert!(is_path_specifier(specifier), "{specifier}");
        }
        for specifier in [
            "main.js",
            "vael:assert",
            "file:///tmp/main.js",
            "https://example.com/main.js",
        ] {
            assert!(!is_path_specifier(specifier), "{specifier}");
        }
    }

    #[test]
    fn package_module_format_enforces_nearest_package_type() {
        for pkg_type in [
            PackageType::Module,
            PackageType::CommonJs,
            PackageType::Unspecified,
        ] {
            assert_eq!(
                package_module_format(Path::new("index.mjs"), pkg_type),
                Ok(ModuleFormat::JavaScript)
            );
            assert_eq!(
                package_module_format(Path::new("index.vjs"), pkg_type),
                Ok(ModuleFormat::JavaScript)
            );
            assert_eq!(
                package_module_format(Path::new("INDEX.VJS"), pkg_type),
                Ok(ModuleFormat::JavaScript)
            );
            assert_eq!(
                package_module_format(Path::new("INDEX.MTS"), pkg_type),
                Ok(ModuleFormat::TypeScript)
            );
            assert_eq!(
                package_module_format(Path::new("index.vts"), pkg_type),
                Ok(ModuleFormat::TypeScript)
            );
            assert_eq!(
                package_module_format(Path::new("INDEX.VTS"), pkg_type),
                Ok(ModuleFormat::TypeScript)
            );
        }

        assert_eq!(
            package_module_format(Path::new("index.js"), PackageType::Module),
            Ok(ModuleFormat::JavaScript)
        );
        assert_eq!(
            package_module_format(Path::new("index.ts"), PackageType::Module),
            Ok(ModuleFormat::TypeScript)
        );

        for pkg_type in [PackageType::CommonJs, PackageType::Unspecified] {
            let js_err = package_module_format(Path::new("index.js"), pkg_type)
                .expect_err("non-module .js must fail closed");
            assert!(js_err.contains("CommonJS"), "{js_err}");

            let ts_err = package_module_format(Path::new("index.ts"), pkg_type)
                .expect_err("non-module .ts must fail closed");
            assert!(ts_err.contains("type"), "{ts_err}");
        }

        for rejected in [
            "mod.cjs",
            "mod.cts",
            "types.d.ts",
            "types.d.mts",
            "types.d.vts",
            "types.d.cts",
            "view.tsx",
            "view.jsx",
            "data.json",
            "mod.wasm",
            "native.node",
            "noext",
            "readme.md",
        ] {
            for pkg_type in [
                PackageType::Module,
                PackageType::CommonJs,
                PackageType::Unspecified,
            ] {
                assert!(
                    package_module_format(Path::new(rejected), pkg_type).is_err(),
                    "`{rejected}` should be rejected under {pkg_type:?}"
                );
            }
        }
    }

    #[test]
    fn npm_load_kind_accepts_cjs_and_json_without_loosening_esm_errors() {
        for pkg_type in [
            PackageType::Module,
            PackageType::CommonJs,
            PackageType::Unspecified,
        ] {
            assert_eq!(
                npm_load_kind(Path::new("index.mjs"), pkg_type),
                Ok(NpmLoadKind::Esm(ModuleFormat::JavaScript))
            );
            assert_eq!(
                npm_load_kind(Path::new("INDEX.VJS"), pkg_type),
                Ok(NpmLoadKind::Esm(ModuleFormat::JavaScript))
            );
            assert_eq!(
                npm_load_kind(Path::new("index.mts"), pkg_type),
                Ok(NpmLoadKind::Esm(ModuleFormat::TypeScript))
            );
            assert_eq!(
                npm_load_kind(Path::new("INDEX.VTS"), pkg_type),
                Ok(NpmLoadKind::Esm(ModuleFormat::TypeScript))
            );
            assert_eq!(
                npm_load_kind(Path::new("mod.CJS"), pkg_type),
                Ok(NpmLoadKind::CommonJs)
            );
            assert_eq!(
                npm_load_kind(Path::new("data.JSON"), pkg_type),
                Ok(NpmLoadKind::Json)
            );
        }

        assert_eq!(
            npm_load_kind(Path::new("index.js"), PackageType::Module),
            Ok(NpmLoadKind::Esm(ModuleFormat::JavaScript))
        );
        assert_eq!(
            npm_load_kind(Path::new("index.ts"), PackageType::Module),
            Ok(NpmLoadKind::Esm(ModuleFormat::TypeScript))
        );
        for pkg_type in [PackageType::CommonJs, PackageType::Unspecified] {
            assert_eq!(
                npm_load_kind(Path::new("index.js"), pkg_type),
                Ok(NpmLoadKind::CommonJs)
            );
            assert_eq!(
                npm_load_kind(Path::new("index.ts"), pkg_type).unwrap_err(),
                package_module_format(Path::new("index.ts"), pkg_type).unwrap_err()
            );
        }

        for rejected in [
            "mod.cts",
            "types.d.ts",
            "types.d.mts",
            "types.d.vts",
            "types.d.cts",
            "view.tsx",
            "view.jsx",
            "mod.wasm",
            "native.node",
            "noext",
            "readme.md",
        ] {
            for pkg_type in [
                PackageType::Module,
                PackageType::CommonJs,
                PackageType::Unspecified,
            ] {
                assert_eq!(
                    npm_load_kind(Path::new(rejected), pkg_type).unwrap_err(),
                    package_module_format(Path::new(rejected), pkg_type).unwrap_err(),
                    "`{rejected}` under {pkg_type:?}"
                );
            }
        }
    }
    #[test]
    fn blocked_builtins_normalize_case_and_trailing_slashes() {
        for entry in ["Node:FS/", "fs/", "FS", "node:fs/", "node:fs//"] {
            assert!(
                is_builtin_blocked("node:fs", [entry]),
                "`{entry}` must block node:fs"
            );
            assert!(
                is_builtin_blocked("node:fs/promises", [entry]),
                "`{entry}` must block node:fs/promises"
            );
            assert!(
                is_builtin_blocked("fs", [entry]),
                "`{entry}` must block bare fs"
            );
        }
        assert!(is_builtin_blocked("node:util", ["NODE:SYS/"]));
        assert!(!is_builtin_blocked("node:path", ["Node:FS/"]));
        assert!(!is_builtin_blocked("node:fs", ["/"]));
    }
}
