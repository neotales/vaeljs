//! Opt-in Node.js globals on the V8 runtime.

use vaeljs_core::{Runtime, RuntimeOptions};

const PROBE: &str = include_str!("../../../tests/js/shared/node_globals_probe.js");

fn run(options: RuntimeOptions, source: &str) -> Result<(), vaeljs_core::Error> {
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
    run(RuntimeOptions::new().with_node_globals(true), PROBE).expect("node globals");
}

#[test]
fn abort_signal_timeout_does_not_hang_exit() {
    let start = std::time::Instant::now();
    run(
        RuntimeOptions::new().with_node_globals(true),
        r#"
const signal = AbortSignal.timeout(60_000);
if (signal.aborted !== false) throw new Error("aborted immediately");
"#,
    )
    .expect("unrefed AbortSignal.timeout");
    assert!(
        start.elapsed() < std::time::Duration::from_secs(2),
        "AbortSignal.timeout(60000) took {:?}",
        start.elapsed()
    );
}

#[test]
fn deno_namespace_is_hidden_from_user_code() {
    let script = r#"
import process from "node:process";
if (typeof globalThis.Deno !== "undefined") throw new Error("Deno leaked");
const argv = globalThis.Deno ? globalThis.Deno.args : process.argv;
if (!Array.isArray(argv)) throw new Error("argv is not an array");
function hasFlag(flag, args = globalThis.Deno ? globalThis.Deno.args : process.argv) {
  return args.indexOf(flag);
}
if (typeof hasFlag("no-color") !== "number") throw new Error("hasFlag");
"#;
    run(RuntimeOptions::new(), script).expect("default hides Deno");
    run(RuntimeOptions::new().with_node_globals(true), script).expect("node-globals hides Deno");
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
