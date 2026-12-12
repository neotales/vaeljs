#![cfg(all(
    feature = "native-addons",
    any(
        target_os = "linux",
        target_os = "macos",
        all(target_os = "windows", target_env = "msvc")
    )
))]

use std::{
    fs,
    sync::{Arc, Mutex},
};
use vaeljs_core::{Runtime, RuntimeOptions};

#[path = "../../vaeljs-napi/tests/fixtures/support.rs"]
mod fixture;

#[test]
fn repeated_isolates_dispatch_and_finalize_exactly_once() {
    let dir = tempfile::tempdir().unwrap();
    fixture::fixtures(dir.path());
    let stdout = Arc::new(Mutex::new(Vec::<u8>::new()));
    let options = RuntimeOptions::new()
        .with_local_cjs_root(dir.path())
        .with_allow_native(true)
        .with_stdout(stdout.clone());

    for i in 0..3 {
        let mut runtime = Runtime::with_options(options.clone()).unwrap();
        let check = dir.path().join("counts.mjs");
        fs::write(
            &check,
            format!(
                "import assert from 'node:assert/strict';\n\
             import {{ createRequire }} from 'node:module';\n\
             const require = createRequire(import.meta.url);\n\
             assert.deepEqual(require('./direct.node').counts(), [{i},{i},{i},{i},{i}]);\n\
             assert.equal(require('./constructor.node').constructorValue, 17);\n{}",
                if i < 2 {
                    "await import('./exercise.mjs');"
                } else {
                    ""
                },
            ),
        )
        .unwrap();
        runtime.run_file(&check).unwrap();
    }
    assert_eq!(
        String::from_utf8_lossy(&stdout.lock().unwrap()),
        fixture::OUTPUT.repeat(2)
    );
}

#[test]
fn confined_require_defaults_to_deny() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.mjs");
    fs::write(dir.path().join("denied.node"), "not a shared object").unwrap();
    fs::write(
        &entry,
        "
        import assert from 'node:assert/strict';
        import { createRequire } from 'node:module';
        const require = createRequire(import.meta.url);
        for (let i = 0; i < 2; i++) {
            assert.throws(() => require('./denied.node'), { code: 'ERR_NATIVE_DENIED' });
        }
    ",
    )
    .unwrap();
    Runtime::with_options(RuntimeOptions::new().with_local_cjs_root(dir.path()))
        .unwrap()
        .run_file(entry)
        .unwrap();
}
