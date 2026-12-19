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
    const NESTED: &str =
        include_str!("../../../tests/fixtures/node-builtins/test-nested-failure.mjs");
    const ALL_SKIPPED: &str =
        include_str!("../../../tests/fixtures/node-builtins/test-all-skipped.mjs");
    const DOUBLE_DONE: &str =
        include_str!("../../../tests/fixtures/node-builtins/test-double-done.mjs");
    let output = Arc::new(Mutex::new(Vec::new()));
    let options = RuntimeOptions::new().with_stdout(Arc::clone(&output));
    let cases = [
        ("pass.mjs", RUNNER, 4, 4, 0, 0, None),
        ("fail.mjs", FAILURE, 4, 1, 1, 2, Some("timed out")),
        (
            "nested.mjs",
            NESTED,
            1,
            0,
            1,
            0,
            Some("original nested failure"),
        ),
        ("skip.mjs", ALL_SKIPPED, 2, 0, 0, 2, None),
        (
            "done.mjs",
            DOUBLE_DONE,
            1,
            0,
            1,
            0,
            Some("called more than once"),
        ),
    ];
    for (name, source, _, _, failed, _, message) in cases {
        let mut standalone = Runtime::with_options(options.clone()).unwrap();
        standalone.run_source(name, source).unwrap();
        assert_eq!(standalone.exit_code().unwrap_or(0), failed, "{name}");
        let tap = String::from_utf8(std::mem::take(&mut *output.lock().unwrap())).unwrap();
        assert_eq!(tap.matches("TAP version 13\n").count(), 1, "{tap}");
        if let Some(message) = message {
            assert!(tap.contains(message), "{tap}");
        }
        if name == "nested.mjs" {
            assert!(
                tap.contains("# Subtest: outer\n    # Subtest: inner\n    not ok 1 - inner"),
                "{tap}"
            );
        } else if name == "fail.mjs" {
            // Only-filtered tests are omitted from TAP entirely (NTEST-16).
            assert!(!tap.contains("# SKIP only filter"), "{tap}");
            assert!(!tap.contains("only filter did not run"), "{tap}");
        } else if name == "skip.mjs" {
            assert!(
                tap.contains("# pass 0\n# fail 0\n# cancelled 0\n# skipped 1\n# todo 1"),
                "{tap}"
            );
        }
    }

    for (name, source, total, passed, failed, skipped, message) in cases {
        let mut managed = Runtime::with_options(options.clone()).unwrap();
        managed.use_node_test_harness();
        managed.run_source(name, source).unwrap();
        assert_eq!(managed.exit_code().unwrap_or(0), 0);
        let report = managed.run_tests().unwrap();
        assert_eq!(
            (
                report.total,
                report.passed,
                report.failed,
                report.skipped,
                report.unhandled
            ),
            (total, passed, failed as u32, skipped, 0),
            "{report:?}"
        );
        if let Some(message) = message {
            assert!(report.failures[0].contains(message), "{report:?}");
        }
        if name == "nested.mjs" {
            assert!(
                report.failures[0].starts_with("outer > inner:"),
                "{report:?}"
            );
        }
    }
    let output = String::from_utf8(output.lock().unwrap().clone()).unwrap();
    assert!(!output.contains("TAP version"), "{output}");
}

#[cfg(all(feature = "timers", feature = "vael-test"))]
#[test]
fn node_test_standalone_observes_reporter_failure() {
    use std::sync::{Arc, Mutex};

    let error = Arc::new(Mutex::new(Vec::new()));
    let options = RuntimeOptions::new()
        .with_stdout(Arc::new(Mutex::new(Vec::new())))
        .with_stderr(Arc::clone(&error));
    let mut runtime = Runtime::with_options(options).unwrap();
    runtime
        .run_source(
            "reporter.mjs",
            include_str!("../../../tests/fixtures/node-builtins/test-reporter-failure.mjs"),
        )
        .unwrap();
    assert_eq!(runtime.exit_code(), Some(1));
    let error = String::from_utf8(error.lock().unwrap().clone()).unwrap();
    assert!(
        error.contains("node:test runner failed: Error: reporter conversion failure"),
        "{error}"
    );
}

// NTEST-03 (Lite): blocking transitive built-ins must degrade `node:test`
// gracefully (fallback assert + fallback TAP reporter).
#[test]
fn node_test_degrades_when_transitive_builtins_blocked() {
    use std::sync::{Arc, Mutex};

    let output = Arc::new(Mutex::new(Vec::new()));
    let options = RuntimeOptions::new()
        .with_stdout(Arc::clone(&output))
        .with_blocked_builtins(vec![
            "node:test/reporters".into(),
            "node:assert/strict".into(),
        ]);
    let mut runtime = Runtime::with_options(options).unwrap();
    runtime
        .run_source(
            "blocked-deps.mjs",
            r#"
import test from "node:test";
test("still runs", (t) => {
    t.assert.ok(true);
    t.assert.equal(1, 1);
});
"#,
        )
        .unwrap();
    assert_eq!(runtime.exit_code().unwrap_or(0), 0);
    let tap = String::from_utf8(std::mem::take(&mut *output.lock().unwrap())).unwrap();
    assert!(tap.contains("TAP version 13"), "{tap}");
    assert!(tap.contains("ok 1 - still runs"), "{tap}");
}

// NTIM-01 (Lite): blocking `node:timers` must also remove the timer
// web/node globals, not just module resolution.
#[test]
fn timers_block_removes_timer_globals() {
    let mut runtime = Runtime::with_options(
        RuntimeOptions::new()
            .with_blocked_builtins(vec!["node:timers".into()])
            .with_node_globals(true),
    )
    .unwrap();
    runtime
        .run_source(
            "blocked-timers.mjs",
            r#"
if (globalThis.setTimeout !== undefined) {
    throw new Error("setTimeout global leaked past node:timers block");
}
if (globalThis.clearTimeout !== undefined) {
    throw new Error("clearTimeout global leaked past node:timers block");
}
if (globalThis.setInterval !== undefined) {
    throw new Error("setInterval global leaked past node:timers block");
}
if (globalThis.setImmediate !== undefined) {
    throw new Error("setImmediate global leaked past node:timers block");
}
"#,
        )
        .unwrap();
}

// SEC-M1 (Lite): blocking `node:timers/promises` must hide
// `(await import("node:timers")).promises` and the `util.promisify.custom`
// hooks, while callback timers keep working.
#[test]
fn timers_promises_block_hides_promises_property() {
    let mut runtime = Runtime::with_options(
        RuntimeOptions::new().with_blocked_builtins(vec!["node:timers/promises".into()]),
    )
    .unwrap();
    runtime
        .run_source(
            "blocked-timers-promises.mjs",
            r#"
const timers = await import("node:timers");
if (timers.promises !== undefined) {
    throw new Error("node:timers/promises leaked through timers.promises");
}
const custom = Symbol.for("nodejs.util.promisify.custom");
if (timers.setTimeout[custom] !== undefined || timers.setImmediate[custom] !== undefined) {
    throw new Error("promisify.custom leaked past node:timers/promises block");
}
await new Promise((resolve) => timers.setTimeout(resolve, 1));
let directError = null;
try {
    await import("node:timers/promises");
} catch (e) {
    directError = e;
}
if (directError === null) {
    throw new Error("direct node:timers/promises import leaked past block");
}
"#,
        )
        .unwrap();
}

// NPERF-02 (Lite): blocking `node:perf_hooks` must also remove the
// `performance` web global, not just module resolution.
#[test]
fn perf_hooks_block_removes_global_performance() {
    let mut runtime = Runtime::with_options(
        RuntimeOptions::new().with_blocked_builtins(vec!["node:perf_hooks".into()]),
    )
    .unwrap();
    runtime
        .run_source(
            "blocked-perf.mjs",
            r#"
if (globalThis.performance !== undefined) {
    throw new Error("performance global leaked past node:perf_hooks block");
}
if (globalThis.PerformanceObserver !== undefined) {
    throw new Error("PerformanceObserver global leaked past node:perf_hooks block");
}
"#,
        )
        .unwrap();
}

// SW1 (Lite): blocking `node:net`/`node:tls` must fail WebSocket closed
// through the boot-captured builtin resolver -- never through the mutable
// `process.getBuiltinModule` property -- for both `ws://` and `wss://`.
#[test]
fn websocket_blocked_net_and_tls_fail_closed() {
    for (blocked, url) in [
        ("node:net", "ws://127.0.0.1:9/"),
        ("node:tls", "wss://127.0.0.1:9/"),
    ] {
        let mut runtime = Runtime::with_options(
            RuntimeOptions::new().with_blocked_builtins(vec![blocked.to_owned()]),
        )
        .unwrap();
        let source = format!(
            r#"
import process from "node:process";
if (process.getBuiltinModule("{blocked}") !== undefined) {{
    throw new Error("blocked builtin leaked through process.getBuiltinModule");
}}
const ws = new WebSocket("{url}");
let errorFired = false;
ws.addEventListener("error", () => {{ errorFired = true; }});
const closeEvent = await new Promise((resolve) => {{
    const timer = setTimeout(() => resolve(null), 8000);
    ws.addEventListener("close", (event) => {{ clearTimeout(timer); resolve(event); }});
}});
if (closeEvent === null) throw new Error("WebSocket did not fail closed when {blocked} is blocked");
if (closeEvent.wasClean !== false || closeEvent.code !== 1006) {{
    throw new Error("expected abnormal close 1006, got wasClean=" + closeEvent.wasClean + " code=" + closeEvent.code);
}}
if (!errorFired) throw new Error("expected error event before close");
if (ws.readyState !== WebSocket.CLOSED) throw new Error("expected CLOSED readyState");
"#
        );
        runtime
            .run_source("blocked-websocket.mjs", &source)
            .unwrap();
    }
}
