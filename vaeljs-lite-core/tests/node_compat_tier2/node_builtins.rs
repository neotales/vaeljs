use vaeljs_lite_core::{Runtime, RuntimeOptions};

#[test]
fn sys_alias_punycode_and_lite_clone_wire() {
    Runtime::with_options(RuntimeOptions::new().with_memory_limit(64 * 1024 * 1024))
        .unwrap()
        .run_source(
            "node-builtins.mjs",
            concat!(
                include_str!("../../../tests/fixtures/node-builtins/shared.mjs"),
                "\nassert.equal(before.heap_size_limit, 64 * 1024 * 1024);\n"
            ),
        )
        .unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn sys_commonjs_returns_the_util_object() {
    let directory = tempfile::tempdir().unwrap();
    let entry = directory.path().join("entry.cjs");
    std::fs::write(
        &entry,
        r#"
const assert = require("node:assert/strict");
const util = require("node:util");
assert.equal(require("sys"), util);
assert.equal(require("node:sys"), util);
assert.equal(require("node:process").getBuiltinModule("node:sys"), util);
"#,
    )
    .unwrap();
    Runtime::with_options(RuntimeOptions::new().with_local_cjs_root(directory.path()))
        .unwrap()
        .run_cjs_file(&entry)
        .unwrap();
}

#[cfg(all(feature = "timers", feature = "vael-test"))]
#[test]
fn node_test_runner_standalone_and_managed() {
    use std::sync::{Arc, Mutex};

    const RUNNER: &str = include_str!("../../../tests/fixtures/node-builtins/test-runner.mjs");
    const FAILURE: &str = include_str!("../../../tests/fixtures/node-builtins/test-failure.mjs");
    let output = Arc::new(Mutex::new(Vec::new()));
    let options = RuntimeOptions::new().with_stdout(Arc::clone(&output));
    for (name, source, expected) in [("pass.mjs", RUNNER, 0), ("fail.mjs", FAILURE, 1)] {
        let mut standalone = Runtime::with_options(options.clone()).unwrap();
        standalone.run_source(name, source).unwrap();
        assert_eq!(standalone.exit_code().unwrap_or(0), expected);
    }
    let tap = String::from_utf8(output.lock().unwrap().split_off(0)).unwrap();
    assert_eq!(tap.matches("TAP version 13\n").count(), 2, "{tap}");
    assert!(tap.contains("not ok 2 - times out"), "{tap}");
    assert!(tap.contains("# SKIP only filter"), "{tap}");
    assert!(tap.contains("# TODO"), "{tap}");

    for (name, source, total, failed) in [("pass.mjs", RUNNER, 3, 0), ("fail.mjs", FAILURE, 4, 1)] {
        let mut managed = Runtime::with_options(options.clone()).unwrap();
        managed.use_node_test_harness();
        managed.run_source(name, source).unwrap();
        assert_eq!(managed.exit_code().unwrap_or(0), 0);
        let report = managed.run_tests().unwrap();
        assert_eq!(
            (report.total, report.failed, report.unhandled),
            (total, failed, 0),
            "{report:?}"
        );
    }
    let output = String::from_utf8(output.lock().unwrap().clone()).unwrap();
    assert!(!output.contains("TAP version"), "{output}");
}
