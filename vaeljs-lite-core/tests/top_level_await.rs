use std::fs;

use vaeljs_lite_core::{Error, HostValue, Runtime, RuntimeOptions};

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
    // Phase 2 (QuickJS-NG / Test262 rejection-order): the pinned engine
    // recurses into async parents before rejecting the current module, so
    // diamond precedes left. Node v26.14.0 and current Test262 expect the
    // current module to reject first (here: left, diamond, right).
    // ES2022 sorts by async evaluation order on fulfillment, not rejection.
    assert_eq!(trace, "leaf, throw, diamond, left, right");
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
