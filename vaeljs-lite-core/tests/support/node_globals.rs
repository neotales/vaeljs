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

const ABSENT: &[&str] = &[
    "Buffer",
    "process",
    "URL",
    "URLSearchParams",
    "TextEncoder",
    "TextDecoder",
    "crypto",
    "setTimeout",
    "EventTarget",
    "Event",
    "CustomEvent",
    "AbortController",
    "AbortSignal",
    "global",
    "performance",
    "ReadableStream",
    "structuredClone",
];

fn assert_absent(source_prefix: &str) -> String {
    format!(
        "{source_prefix}\nfor (const name of {names:?}) {{\n  if (globalThis[name] !== undefined) throw new Error(`globalThis.${{name}} is defined`);\n}}\n",
        names = ABSENT
    )
}

#[test]
fn default_runtime_does_not_install_node_globals() {
    run(RuntimeOptions::new(), &assert_absent("/* default */")).expect("default runtime");
    run(
        RuntimeOptions::new().with_node_globals(false),
        &assert_absent("/* explicit false */"),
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
        run(
            RuntimeOptions::new().with_node_globals(true),
            r#"
const signal = AbortSignal.timeout(60_000);
if (signal.aborted !== false) throw new Error("aborted immediately");
"#,
        )
        .expect("unrefed AbortSignal.timeout");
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
        &assert_absent("/* compat off */"),
    )
    .expect("node_globals ignored when node_compat is off");
}
