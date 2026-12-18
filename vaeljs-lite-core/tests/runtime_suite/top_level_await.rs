use std::{
    fs,
    sync::{Arc, Mutex},
};

use vaeljs_lite_core::{Error, HostModule, HostValue, Runtime, RuntimeOptions};

#[test]
fn transitive_tla_preserves_order_and_live_bindings() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("entry.js");
    fs::write(
        dir.path().join("async_leaf.js"),
        r#"
globalThis.order = ["leaf started"];
export let value = 0;
await Promise.resolve();
value = 41;
order.push("leaf settled");
export async function bump() { await Promise.resolve(); return ++value; }
"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("sync_mid.js"),
        r#"
import { value } from "./async_leaf.js";
order.push(`middle saw ${value}`);
export { value, bump } from "./async_leaf.js";
"#,
    )
    .unwrap();
    fs::write(
        &entry,
        r#"
import { value, bump } from "./sync_mid.js";
order.push(`entry saw ${value}`);
export function trace() { return order.join(", "); }
export function read() { return value; }
export { bump };
"#,
    )
    .unwrap();
    let mut runtime = Runtime::new().unwrap();
    let loaded = runtime.load_file(entry).unwrap();
    let HostValue::String(trace) = runtime.call_export(&loaded, "trace", vec![]).unwrap() else {
        panic!("trace must be a string");
    };
    assert_eq!(
        trace,
        "leaf started, leaf settled, middle saw 41, entry saw 41"
    );
    for (function, expected) in [("read", 41), ("bump", 42), ("read", 42)] {
        assert!(matches!(
            runtime.call_export(&loaded, function, vec![]).unwrap(),
            HostValue::Int(n) if n == expected
        ));
    }
}

#[test]
fn diamond_tla_propagates_rejections_without_running_ancestors() {
    for (leaf, expected) in [
        ("throw new Error('sync leaf');", "sync leaf"),
        (
            "throw new Error('early async leaf'); await 0;",
            "early async leaf",
        ),
        (
            "await 0; throw new Error('late async leaf');",
            "late async leaf",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("leaf.js"), leaf).unwrap();
        for side in ["left", "right"] {
            fs::write(
                dir.path().join(format!("{side}.js")),
                format!("import './leaf.js'; globalThis.{side} = true;"),
            )
            .unwrap();
        }
        let entry = dir.path().join("entry.js");
        fs::write(
            &entry,
            "import './left.js'; import './right.js'; globalThis.entry = true;",
        )
        .unwrap();
        let mut runtime = Runtime::new().unwrap();
        let error = runtime.load_file(entry).unwrap_err();
        assert!(
            matches!(&error, Error::Module { message, .. } if message.contains(expected)),
            "{error}"
        );
        runtime
            .load_source(
                "observe.js",
                r#"
if (globalThis.left || globalThis.right || globalThis.entry) throw Error("ancestor executed");
"#,
            )
            .expect("an ordinary settled rejection must not poison the session");
    }
}

#[test]
fn parallel_diamond_imports_trace_rejection_order() {
    let dir = tempfile::tempdir().unwrap();
    for (file, source) in [
        (
            "leaf.js",
            r#"
globalThis.trace.push("leaf");
await globalThis.releaseLeaf;
globalThis.trace.push("throw");
throw "shared rejection";
"#,
        ),
        (
            "left.js",
            "import './leaf.js'; globalThis.trace.push('left body');",
        ),
        (
            "right.js",
            "import './leaf.js'; globalThis.trace.push('right body');",
        ),
        (
            "diamond.js",
            "import './left.js'; import './right.js'; globalThis.trace.push('diamond body');",
        ),
        (
            "entry.js",
            r#"
globalThis.trace = [];
let release;
globalThis.releaseLeaf = new Promise(resolve => { release = resolve; });
function observe(promise, label) {
    return promise.then(() => { throw Error(`${label} fulfilled`); }, reason => {
        if (reason !== "shared rejection") throw reason;
        globalThis.trace.push(label);
    });
}
const left = observe(import("./left.js"), "left");
const right = observe(import("./right.js"), "right");
const diamond = observe(import("./diamond.js"), "diamond");
// Let the three import jobs attach to the suspended graph before rejecting.
await 0;
release();
await Promise.all([left, right, diamond]);
export function readTrace() { return globalThis.trace.join(", "); }
"#,
        ),
    ] {
        fs::write(dir.path().join(file), source).unwrap();
    }
    let mut runtime =
        Runtime::with_options(RuntimeOptions::new().with_interrupt_budget(32)).unwrap();
    let loaded = runtime.load_file(dir.path().join("entry.js")).unwrap();
    let HostValue::String(trace) = runtime.call_export(&loaded, "readTrace", vec![]).unwrap()
    else {
        panic!("trace must be a string");
    };
    // AsyncModuleExecutionRejected rejects the current capability before
    // visiting its parents. Only fulfillment is sorted by evaluation order.
    assert_eq!(trace, "leaf, throw, left, diamond, right");
}

fn write_graph(modules: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, source) in modules {
        fs::write(dir.path().join(name), source).unwrap();
    }
    dir
}

#[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
fn run_graph_with_tokio(entry: &std::path::Path) -> Result<(), Error> {
    let driver = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let options = RuntimeOptions::new().with_tokio_handle(driver.handle().clone());
    let mut runtime = Runtime::with_options(options).unwrap();
    driver.block_on(async {
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            runtime.run_file_async(entry),
        )
        .await
        .expect("Tokio module evaluation did not return")
    })
}

fn assert_graph_runs(modules: &[(&str, &str)]) {
    let dir = write_graph(modules);
    let entry = dir.path().join("entry.js");
    Runtime::new()
        .unwrap()
        .run_file(&entry)
        .expect("synchronous module evaluation");
    #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
    run_graph_with_tokio(&entry).expect("Tokio module evaluation");
}

#[test]
fn late_import_of_completed_sync_waiter() {
    // Reduced from the dependency shape in Test262 module-graphs-does-not-hang.js.
    assert_graph_runs(&[
        ("leaf.js", "await 0; export const value = 42;"),
        ("parent.js", "export { value } from './leaf.js';"),
        ("grandparent.js", "export { value } from './parent.js';"),
        (
            "entry.js",
            r#"
import * as parent from "./parent.js";
if (await import("./parent.js") !== parent) throw Error("changed parent namespace");
const grandparent = await import("./grandparent.js");
if (grandparent.value !== 42) throw Error("lost grandparent binding");
"#,
        ),
    ]);
}

#[cfg(all(
    feature = "timers",
    feature = "vael-concurrency",
    not(target_arch = "wasm32")
))]
#[test]
fn late_import_after_timer_of_completed_sync_cycle_root() {
    assert_graph_runs(&[
        (
            "a.js",
            "import './b.js'; globalThis.rootRuns = (globalThis.rootRuns ?? 0) + 1;",
        ),
        ("b.js", "import './a.js'; import './leaf.js';"),
        ("leaf.js", "await 0;"),
        ("outer.js", "export * as root from './a.js';"),
        (
            "entry.js",
            r#"
import * as root from "./a.js";
import { sleep } from "vael:concurrency";
await sleep(1);
const outer = await import("./outer.js");
if (outer.root !== root || await import("./a.js") !== root || rootRuns !== 1) {
    throw Error("cycle root was not reused");
}
"#,
        ),
    ]);
}

#[test]
fn dependent_import_rejects_after_its_dependency() {
    // Test262 rejection-order.js: observe B first, then A while B is suspended.
    assert_graph_runs(&[
        ("a.js", "import './started.js'; import './b.js';"),
        ("started.js", "globalThis.aStarted.resolve();"),
        (
            "b.js",
            "globalThis.bStarted.resolve(); await globalThis.gate.promise;",
        ),
        (
            "entry.js",
            r#"
globalThis.aStarted = Promise.withResolvers();
globalThis.bStarted = Promise.withResolvers();
globalThis.gate = Promise.withResolvers();
const trace = [];
const reason = {};
function observe(promise, label) {
    return promise.then(() => { throw Error(`${label} fulfilled`); }, error => {
        if (error !== reason) throw Error(`${label} changed rejection identity`);
        trace.push(label);
    });
}
const b = observe(import("./b.js"), "B");
const a = bStarted.promise.then(() => observe(import("./a.js"), "A"));
await aStarted.promise;
gate.reject(reason);
await Promise.all([a, b]);
if (trace.join(", ") !== "B, A") throw Error(`rejection order: ${trace.join(", ")}`);
"#,
        ),
    ]);
}

#[test]
fn suspended_cycle_rejects_outside_importers_and_late_reimport() {
    assert_graph_runs(&[
        ("a.js", "import './b.js'; globalThis.unexpectedBody = true;"),
        (
            "b.js",
            "import './a.js'; await globalThis.gate.promise; throw globalThis.reason;",
        ),
        (
            "left.js",
            "import './a.js'; globalThis.unexpectedBody = true;",
        ),
        (
            "right.js",
            "import './b.js'; globalThis.unexpectedBody = true;",
        ),
        (
            "entry.js",
            r#"
globalThis.gate = Promise.withResolvers();
globalThis.reason = {};
let reports = 0;
async function observe(path) {
    try {
        await import(path);
    } catch (error) {
        if (error !== reason) throw Error(`${path} changed rejection identity`);
        reports++;
        return;
    }
    throw Error(`${path} fulfilled`);
}
const left = observe("./left.js");
const right = observe("./right.js");
await 0; // Both import jobs have attached to the suspended cycle.
gate.resolve();
await Promise.all([left, right]);
await observe("./a.js");
await observe("./b.js");
if (reports !== 4 || globalThis.unexpectedBody) throw Error("unexpected cycle evaluation");
"#,
        ),
    ]);
}

const MUTUALLY_WAITING_GRAPH: &[(&str, &str)] = &[
    ("a.js", "await import('./b.js');"),
    ("b.js", "await import('./a.js');"),
    ("entry.js", "await import('./a.js');"),
];

#[test]
fn sync_mutually_waiting_module_promises_report_no_driver() {
    let dir = write_graph(MUTUALLY_WAITING_GRAPH);
    let error = Runtime::new()
        .unwrap()
        .run_file(dir.path().join("entry.js"))
        .unwrap_err();
    assert!(
        matches!(&error, Error::Module { message, .. } if message.contains("without an active async driver")),
        "{error}"
    );
}

#[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
#[test]
fn tokio_mutually_waiting_module_promises_report_no_driver() {
    let dir = write_graph(MUTUALLY_WAITING_GRAPH);
    let error = run_graph_with_tokio(&dir.path().join("entry.js")).unwrap_err();
    assert!(
        matches!(&error, Error::Module { message, .. } if message.contains("without an active async driver")),
        "{error}"
    );
}

#[test]
fn diamond_and_cycle_share_one_async_leaf_evaluation() {
    let dir = tempfile::tempdir().unwrap();
    for (file, source) in [
        (
            "leaf.js",
            "import './left.js'; globalThis.order = ['leaf']; await 0; order.push('resumed');",
        ),
        ("left.js", "import './leaf.js'; order.push('left');"),
        ("right.js", "import './leaf.js'; order.push('right');"),
        (
            "entry.js",
            r#"
import './left.js';
import './right.js';
if (order.join() !== "leaf,resumed,left,right") throw Error(order.join());
"#,
        ),
    ] {
        fs::write(dir.path().join(file), source).unwrap();
    }
    Runtime::new()
        .unwrap()
        .run_file(dir.path().join("entry.js"))
        .unwrap();
}

#[test]
fn session_quarantines_aborted_module_evaluation() {
    for (source, expected) in [
        ("await Promise.resolve(); for (;;) {}", "interrupted"),
        (
            "await 0; function recurse() { recurse(); } recurse();",
            "Maximum call stack size exceeded",
        ),
        (
            "await new Promise(() => {});",
            "top-level await could not settle",
        ),
    ] {
        let mut runtime =
            Runtime::with_options(RuntimeOptions::default().with_interrupt_budget(32)).unwrap();
        let loaded = runtime
            .load_source("ready.js", "export function value() { return 42; }")
            .unwrap();
        let error = runtime.load_source("aborted.js", source).unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
        assert!(matches!(
            runtime.load_source("next.js", ""),
            Err(Error::RuntimeConsumed)
        ));
        assert!(matches!(
            runtime.call_export(&loaded, "value", vec![]),
            Err(Error::RuntimeConsumed)
        ));
    }
}

#[test]
fn session_quarantines_oom_before_and_after_await() {
    for prefix in ["", "await 0;"] {
        let mut runtime =
            Runtime::with_options(RuntimeOptions::new().with_memory_limit(8 * 1024 * 1024))
                .unwrap();
        let loaded = runtime
            .load_source("ready.js", "export function value() { return 42; }")
            .unwrap();
        let source =
            format!("{prefix} globalThis.large = new ArrayBuffer(16 * 1024 * 1024); await 0;");
        assert!(matches!(
            runtime.load_source("oom.js", &source),
            Err(Error::MemoryLimitExceeded)
        ));
        assert!(matches!(
            runtime.call_export(&loaded, "value", vec![]),
            Err(Error::MemoryLimitExceeded)
        ));
        assert!(matches!(
            runtime.load_source("next.js", ""),
            Err(Error::MemoryLimitExceeded)
        ));
    }
}

fn assert_suspended_cycle_quarantine_and_recovery(
    failure: &str,
    is_quarantine: fn(&Error) -> bool,
    is_failure: fn(&Error) -> bool,
) {
    let leaf = format!(
        r#"
globalThis.record("leaf started");
await 0;
globalThis.record("leaf resumed");
if (globalThis.failLeaf) {{ {failure} }}
export const value = 42;
"#
    );
    let graph = write_graph(&[
        ("leaf.js", &leaf),
        (
            "a.js",
            "import './b.js'; globalThis.record('cycle root'); export { value } from './b.js';",
        ),
        (
            "b.js",
            "import './a.js'; globalThis.record('cycle member'); export { value } from './leaf.js';",
        ),
        (
            "entry.js",
            r#"
import { value } from './a.js';
globalThis.record("sync parent");
export function read() { return value; }
"#,
        ),
    ]);
    let trace = Arc::new(Mutex::new(Vec::new()));
    let new_runtime = || {
        let trace = Arc::clone(&trace);
        let observer = HostModule::new("test:observer")
            .with_sync_fn("record", move |_, args| {
                trace
                    .lock()
                    .unwrap()
                    .push(args[0].as_str().unwrap().to_owned());
                Ok(HostValue::Undefined)
            })
            .with_esm_wrapper("export { record } from 'vael-host-native:test:observer';");
        Runtime::with_options(
            RuntimeOptions::new()
                .with_host_module(observer)
                .with_memory_limit(8 * 1024 * 1024)
                .with_interrupt_budget(32),
        )
        .unwrap()
    };
    let entry = graph.path().join("entry.js");
    {
        let mut runtime = new_runtime();
        let ready = runtime
            .load_source(
                "ready.js",
                r#"
import { record } from "test:observer";
globalThis.record = record;
globalThis.failLeaf = true;
export function value() { return 42; }
"#,
            )
            .unwrap();
        let error = runtime.load_file(&entry).unwrap_err();
        assert!(is_failure(&error), "{error}");
        let load_error = runtime.load_source("next.js", "").unwrap_err();
        assert!(is_quarantine(&load_error), "{load_error}");
        let export_error = runtime.call_export(&ready, "value", vec![]).unwrap_err();
        assert!(is_quarantine(&export_error), "{export_error}");
    }
    assert_eq!(
        std::mem::take(&mut *trace.lock().unwrap()),
        ["leaf started", "leaf resumed"]
    );

    // Re-evaluate the exact same graph and paths just after dropping the
    // quarantined runtime, with the fault disabled in the new context.
    let mut fresh = new_runtime();
    fresh
        .load_source(
            "ready.js",
            "import { record } from 'test:observer'; globalThis.record = record;",
        )
        .unwrap();
    let recovered = fresh.load_file(&entry).unwrap();
    assert!(matches!(
        fresh.call_export(&recovered, "read", vec![]).unwrap(),
        HostValue::Int(42)
    ));
    assert_eq!(
        *trace.lock().unwrap(),
        [
            "leaf started",
            "leaf resumed",
            "cycle member",
            "cycle root",
            "sync parent",
        ]
    );
}

#[test]
fn oom_in_suspended_cycle_quarantines_session_and_fresh_runtime_recovers() {
    let is_oom = |error: &Error| matches!(error, Error::MemoryLimitExceeded);
    assert_suspended_cycle_quarantine_and_recovery(
        "globalThis.large = new ArrayBuffer(16 * 1024 * 1024);",
        is_oom,
        is_oom,
    );
}

#[test]
fn interrupt_in_suspended_cycle_quarantines_session_and_fresh_runtime_recovers() {
    assert_suspended_cycle_quarantine_and_recovery(
        "for (;;) {}",
        |error| matches!(error, Error::RuntimeConsumed),
        |error| matches!(error, Error::Module { message, .. } if message.contains("interrupted")),
    );
}

#[test]
fn async_session_drains_microtasks_and_quarantines_exhausted_job_budget() {
    use std::task::{Context, Poll, Waker};
    let mut runtime = Runtime::new().unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    let result = std::pin::pin!(runtime.load_source_async(
        "rejection.js",
        "await 0; Promise.resolve().then(() => {}).then(() => { throw 'detached'; });",
    ))
    .poll(&mut cx);
    assert!(
        matches!(result, Poll::Ready(Err(Error::UnhandledRejection { details, .. })) if details.contains("detached"))
    );
    let result = std::pin::pin!(runtime.load_source_async(
        "runaway.js",
        "function spin() { Promise.resolve().then(spin); } spin(); await new Promise(() => {});",
    ))
    .poll(&mut cx);
    assert!(matches!(
        result,
        Poll::Ready(Err(Error::NonConvergingJobs { .. }))
    ));
    assert!(matches!(
        std::pin::pin!(runtime.load_source_async("next.js", "")).poll(&mut cx),
        Poll::Ready(Err(Error::RuntimeConsumed))
    ));
}

#[cfg(all(
    feature = "timers",
    feature = "vael-concurrency",
    not(target_arch = "wasm32")
))]
#[test]
fn session_load_file_leaves_refed_timer_for_later_calls() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("session.js");
    fs::write(
        &entry,
        r#"
import { sleep, CancellationSource } from "vael:concurrency";
const stop = new CancellationSource();
const background = sleep(1_000, { signal: stop.signal }).then(() => true, () => false);
export let value = 0;
await sleep(10);
value = 42;
export async function finish() {
    stop.cancel();
    if (await background) throw Error("background timer was drained by load_file");
    return value;
}
"#,
    )
    .unwrap();
    let mut runtime = Runtime::with_options(RuntimeOptions::default()).unwrap();
    let loaded = runtime.load_file(entry).unwrap();
    assert!(matches!(
        runtime.call_export(&loaded, "finish", vec![]).unwrap(),
        HostValue::Int(42)
    ));
}

#[cfg(all(
    feature = "timers",
    feature = "vael-concurrency",
    not(target_arch = "wasm32")
))]
#[test]
fn single_shot_drains_unawaited_refed_timer() {
    let mut runtime = Runtime::new().unwrap();
    let error = runtime
        .run_source(
            "single-shot.js",
            r#"
import { sleep } from "vael:concurrency";
await sleep(1);
sleep(10).then(() => { throw Error("trailing timer ran"); });
"#,
        )
        .unwrap_err();
    assert!(
        matches!(error, Error::UnhandledRejection { details, .. } if details.contains("trailing timer ran"))
    );
}

#[cfg(all(
    feature = "tokio-reactor",
    feature = "timers",
    feature = "vael-concurrency",
    not(target_arch = "wasm32")
))]
#[test]
fn dropping_a_pending_async_load_consumes_the_session() {
    use std::task::{Context, Poll, Waker};

    let driver = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let mut runtime =
        Runtime::with_options(RuntimeOptions::new().with_tokio_handle(driver.handle().clone()))
            .unwrap();
    driver.block_on(async {
        {
            let mut load = std::pin::pin!(runtime.load_source_async(
                "cancelled.js",
                "import { sleep } from 'vael:concurrency'; await sleep(60_000);",
            ));
            assert!(matches!(
                load.as_mut().poll(&mut Context::from_waker(Waker::noop())),
                Poll::Pending
            ));
        }
        assert!(matches!(
            runtime.load_source_async("next.js", "").await,
            Err(Error::RuntimeConsumed)
        ));
    });
}
