use vaeljs_core::{Runtime, RuntimeOptions};

const PROBE: &str = include_str!("../../../tests/js/shared/native_web_platform.mjs");

fn run_probe(options: RuntimeOptions, check: &str) {
    let mut runtime = Runtime::with_options(options).unwrap();
    runtime
        .run_source("native-web-platform.mjs", &format!("{PROBE}\n{check}"))
        .unwrap();
}

#[test]
fn native_web_platform_without_node() {
    run_probe(
        RuntimeOptions::new()
            .with_node_compat(false)
            .with_node_globals(false),
        "await run('N'); await testTextDecodeByteLimit();",
    );
}

#[cfg(feature = "node-compat")]
#[test]
fn native_web_platform_with_node_modules_only() {
    run_probe(
        RuntimeOptions::new()
            .with_node_compat(true)
            .with_node_globals(false),
        "await run('C');",
    );
}

#[cfg(feature = "node-compat")]
#[test]
fn native_web_platform_with_node_globals() {
    run_probe(
        RuntimeOptions::new()
            .with_node_compat(true)
            .with_node_globals(true),
        "await run('G');",
    );
}
