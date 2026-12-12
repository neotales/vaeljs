use std::sync::{Arc, Mutex};

use vaeljs_core::{Runtime, RuntimeOptions};

#[test]
fn sys_alias_punycode_and_native_v8_wire() {
    let mut runtime = Runtime::new().unwrap();
    runtime
        .run_source(
            "node-builtins.mjs",
            include_str!("../../../tests/fixtures/node-builtins/shared.mjs"),
        )
        .unwrap();
}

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

const RUNNER: &str = include_str!("../../../tests/fixtures/node-builtins/test-runner.mjs");
const FAILURE: &str = include_str!("../../../tests/fixtures/node-builtins/test-failure.mjs");

#[test]
fn node_test_runner_standalone_and_managed() {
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

#[cfg(feature = "vael-db")]
#[test]
fn sqlite_bindings_statements_and_resource_limits() {
    Runtime::new()
        .unwrap()
        .run_source(
            "sqlite.mjs",
            include_str!("../../../tests/fixtures/node-builtins/sqlite.mjs"),
        )
        .unwrap();
}

#[cfg(feature = "vael-db")]
#[test]
fn sqlite_files_read_only_and_foreign_key_options() {
    let directory = tempfile::tempdir().unwrap();
    let location = serde_json::to_string(&directory.path().join("database.sqlite")).unwrap();
    let extra_path = directory.path().join("outside.sqlite");
    let extra_sql = serde_json::to_string(&format!(
        "VACUUM INTO '{}'",
        extra_path.display().to_string().replace('\'', "''")
    ))
    .unwrap();
    Runtime::new()
        .unwrap()
        .run_source(
            "sqlite-files.mjs",
            &format!(
                r#"
import assert from "node:assert/strict";
import {{ DatabaseSync }} from "node:sqlite";
const db = new DatabaseSync({location});
assert.ok(db.location().endsWith("database.sqlite"));
db.exec("CREATE TABLE p (id PRIMARY KEY); CREATE TABLE c (pid REFERENCES p(id))");
assert.throws(() => db.exec("INSERT INTO c VALUES (7)"), {{ code: "ERR_SQLITE_ERROR" }});
assert.throws(() => db.prepare('SELECT "text"'), {{ code: "ERR_SQLITE_ERROR" }});
assert.throws(() => db.exec({extra_sql}), {{ code: "ERR_SQLITE_ERROR" }});
db.close();
const reader = new DatabaseSync({location}, {{ readOnly: true, enableDoubleQuotedStringLiterals: true }});
assert.equal(reader.prepare('SELECT "text" as text').get().text, "text");
assert.throws(() => reader.exec("INSERT INTO p VALUES (7)"), {{ code: "ERR_SQLITE_ERROR" }});
reader.close();
"#
            ),
        )
        .unwrap();
    assert!(!extra_path.exists());
}
