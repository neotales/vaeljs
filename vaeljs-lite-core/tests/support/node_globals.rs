//! Opt-in Node.js globals on the QuickJS runtime.

use vaeljs_lite_core::{Runtime, RuntimeOptions};

const PROBE: &str = include_str!("../../../tests/js/shared/node_globals_probe.js");

/// When the `timers` feature is off the runtime installs no timer globals. The
/// shared probe is told to assert their absence instead of their identity and
/// to expect `AbortSignal.timeout` to reject.
fn probe_source() -> String {
    if cfg!(feature = "timers") {
        PROBE.to_string()
    } else {
        format!("globalThis.__vaelNodeGlobalsTimers = false;\n{PROBE}")
    }
}

fn run(options: RuntimeOptions, source: &str) -> Result<(), vaeljs_lite_core::Error> {
    let mut runtime = Runtime::with_options(options)?;
    runtime.run_source("node_globals.js", source)
}

const ABSENT_WITHOUT_NODE_COMPAT: &[&str] = &[
    "Buffer",
    "process",
    "URL",
    "URLSearchParams",
    "TextEncoder",
    "TextDecoder",
    "crypto",
    "Crypto",
    "SubtleCrypto",
    "CryptoKey",
    "setTimeout",
    "setImmediate",
    "EventTarget",
    "Event",
    "CustomEvent",
    "AbortController",
    "AbortSignal",
    "DOMException",
    "atob",
    "btoa",
    "global",
    "performance",
    "ReadableStream",
    "File",
    "FormData",
    "Headers",
    "Request",
    "Response",
    "fetch",
    "structuredClone",
    "queueMicrotask",
];

const NODE_ONLY_ABSENT_BY_DEFAULT: &[&str] = &[
    "global",
    "process",
    "Buffer",
    "setImmediate",
    "clearImmediate",
];

const WEB_PRESENT_NON_TIMER: &[&str] = &[
    "URL",
    "URLSearchParams",
    "TextEncoder",
    "TextDecoder",
    "atob",
    "btoa",
    "Blob",
    "File",
    "FormData",
    "crypto",
    "Crypto",
    "SubtleCrypto",
    "CryptoKey",
    "EventTarget",
    "Event",
    "CustomEvent",
    "AbortController",
    "AbortSignal",
    "DOMException",
    "performance",
    "PerformanceEntry",
    "PerformanceMark",
    "PerformanceMeasure",
    "PerformanceObserver",
    "ReadableStream",
    "ReadableStreamDefaultController",
    "ReadableStreamDefaultReader",
    "WritableStream",
    "WritableStreamDefaultController",
    "WritableStreamDefaultWriter",
    "TransformStream",
    "TransformStreamDefaultController",
    "ByteLengthQueuingStrategy",
    "CountQueuingStrategy",
    "structuredClone",
    "queueMicrotask",
    "Headers",
    "Request",
    "Response",
    "fetch",
];

fn assert_default_layer(source_prefix: &str) -> String {
    let timer_names = if cfg!(feature = "timers") {
        vec!["setTimeout", "clearTimeout", "setInterval", "clearInterval"]
    } else {
        vec![]
    };
    let mut absent: Vec<&str> = NODE_ONLY_ABSENT_BY_DEFAULT.to_vec();
    if !cfg!(feature = "timers") {
        absent.extend(["setTimeout", "clearTimeout", "setInterval", "clearInterval"]);
    }
    let mut present: Vec<&str> = WEB_PRESENT_NON_TIMER.to_vec();
    present.extend(timer_names);
    format!(
        r#"{source_prefix}
for (const name of {absent:?}) {{
  if (globalThis[name] !== undefined) throw new Error(`globalThis.${{name}} must be undefined by default`);
}}
for (const name of {present:?}) {{
  if (globalThis[name] === undefined) throw new Error(`globalThis.${{name}} missing by default`);
}}
if (!(globalThis.crypto instanceof globalThis.Crypto)) throw new Error("crypto instanceof Crypto");
if (!(globalThis.crypto.subtle instanceof globalThis.SubtleCrypto)) throw new Error("subtle instanceof SubtleCrypto");
"#,
    )
}

fn assert_all_absent(source_prefix: &str) -> String {
    format!(
        "{source_prefix}\nfor (const name of {names:?}) {{\n  if (globalThis[name] !== undefined) throw new Error(`globalThis.${{name}} is defined`);\n}}\n",
        names = ABSENT_WITHOUT_NODE_COMPAT
    )
}

#[test]
fn default_runtime_does_not_install_node_globals() {
    run(
        RuntimeOptions::new(),
        &assert_default_layer("/* default */"),
    )
    .expect("default runtime");
    run(
        RuntimeOptions::new().with_node_globals(false),
        &assert_default_layer("/* explicit false */"),
    )
    .expect("explicit false");
}

#[test]
fn node_globals_installs_identity_and_event_abort_primitives() {
    run(
        RuntimeOptions::new().with_node_globals(true),
        &probe_source(),
    )
    .expect("node globals");
}

#[test]
fn abort_signal_timeout_does_not_hang_exit() {
    let start = std::time::Instant::now();
    if cfg!(feature = "timers") {
        for opts in [
            RuntimeOptions::new(),
            RuntimeOptions::new().with_node_globals(true),
        ] {
            run(
                opts,
                r#"
const signal = AbortSignal.timeout(60_000);
if (signal.aborted !== false) throw new Error("aborted immediately");
"#,
            )
            .expect("unrefed AbortSignal.timeout");
        }
    } else {
        let error = run(
            RuntimeOptions::new().with_node_globals(true),
            r#"
AbortSignal.timeout(60_000);
"#,
        )
        .expect_err("AbortSignal.timeout requires the timers feature");
        assert!(error.to_string().contains("requires timers"), "{error}");
    }
    assert!(
        start.elapsed() < std::time::Duration::from_secs(2),
        "AbortSignal.timeout(60000) took {:?}",
        start.elapsed()
    );
}

#[test]
fn node_globals_without_node_compat_is_a_no_op() {
    run(
        RuntimeOptions::new()
            .with_node_compat(false)
            .with_node_globals(true),
        &assert_all_absent("/* compat off */"),
    )
    .expect("node_globals ignored when node_compat is off");
}
