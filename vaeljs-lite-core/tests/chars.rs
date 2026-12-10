//! Cross-engine `vael:chars` contract and QuickJS-specific adapter rules.
//!
//! The contract fixture is shared verbatim with `vaeljs-core/tests/chars_shared.rs`.
//! Only the two adapter tokens differ, so a behavior change in the shared Rust
//! implementation has to satisfy both engines. An additional test proves the
//! exports are native QuickJS functions rather than JavaScript wrappers.
#![cfg(feature = "vael-chars")]

use std::fs;

use vaeljs_lite_core::{Error, Runtime};

/// The same fixture the V8 runtime runs; see the file header for the tokens.
const CONTRACT: &str = include_str!("../../vaeljs-builtins/tests/fixtures/chars_contract.js");

fn write(dir: &tempfile::TempDir, name: &str, source: &str) -> std::path::PathBuf {
    let path = dir.path().join(name);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create module directory");
    }
    fs::write(&path, source).expect("write source");
    path
}

fn contract_source() -> String {
    CONTRACT
        .replace("__CHARS_SPECIFIER__", "vael:chars")
        .replace("__CHARS_REGISTRY_KEY__", "vael:chars")
}

#[test]
fn native_chars_exports_are_native_quickjs_functions() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = write(
        &dir,
        "main.js",
        r#"
import * as chars from "vael:chars";
for (const name of Object.keys(chars)) {
    const text = Function.prototype.toString.call(chars[name]);
    if (!text.includes("[native code]")) {
        throw new Error(`${name} is not a native function: ${text}`);
    }
}
"#,
    );

    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&file).expect("native chars exports");
}

#[test]
fn shared_chars_contract_holds_on_quickjs() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = write(&dir, "main.js", &contract_source());

    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&file).expect("shared chars contract");
}

#[test]
fn only_the_canonical_specifier_is_a_builtin() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = write(&dir, "main.js", "import * as chars from \"chars\";\n");

    let mut runtime = Runtime::new().expect("runtime");
    let error = runtime
        .run_file(&file)
        .expect_err("bare chars must not load");
    let Error::Module { module, message } = error else {
        panic!("expected a module error, got {error:?}");
    };
    assert!(module.ends_with("main.js"), "{module}");
    assert!(message.contains("bare module specifiers"), "{message}");
}

#[test]
fn canonical_builtin_rejects_import_attributes() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = write(
        &dir,
        "main.js",
        "import * as chars from \"vael:chars\" with { type: \"json\" };\n",
    );

    let mut runtime = Runtime::new().expect("runtime");
    let error = runtime
        .run_file(&file)
        .expect_err("builtin attributes must not be ignored");
    let Error::Module { message, .. } = error else {
        panic!("expected a module error, got {error:?}");
    };
    assert!(
        message.contains("ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE"),
        "{message}"
    );
}

#[test]
fn a_query_or_fragment_does_not_alias_the_builtin() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = write(
        &dir,
        "main.js",
        "import * as chars from \"vael:chars?x\";\n",
    );

    let mut runtime = Runtime::new().expect("runtime");
    let error = runtime
        .run_file(&file)
        .expect_err("a query must not resolve the builtin");
    let Error::Module { message, .. } = error else {
        panic!("expected a module error, got {error:?}");
    };
    assert!(
        message.contains("vael:")
            && (message.contains("not implemented")
                || message.contains("cannot resolve")
                || message.contains("only file:")),
        "{message}"
    );
}
