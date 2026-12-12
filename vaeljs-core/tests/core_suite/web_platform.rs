use vaeljs_core::{Runtime, RuntimeOptions};

const PROBE: &str = include_str!("../../../tests/js/shared/native_web_platform.mjs");

#[test]
fn native_web_platform_without_node() {
    let mut runtime = Runtime::with_options(RuntimeOptions::new().with_node_compat(false)).unwrap();
    runtime
        .run_source(
            "native-web-platform.mjs",
            &format!("{PROBE}\nawait run('N');"),
        )
        .unwrap();
}
