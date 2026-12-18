use vaeljs_lite_core::{Runtime, RuntimeOptions};

#[path = "../../../tests/support/node_vm_subprocess.rs"]
mod subprocess;

fn runtime_with_fixture() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vm.mjs");
    std::fs::write(
        &path,
        concat!(
            include_str!("../../../tests/js/fixtures/node_vm_shared.mjs"),
            "\n",
            include_str!("../../../tests/js/fixtures/node_vm_lite.mjs"),
            "\n",
            include_str!("../../../tests/js/fixtures/node_vm_caller.mjs"),
        ),
    )
    .unwrap();
    Runtime::with_options(RuntimeOptions::new().with_local_cjs_root(dir.path()))
        .unwrap()
        .run_file(path)
        .unwrap();
}

#[test]
fn vm_lite_subprocess_safety() {
    if let Ok(scenario) = std::env::var("VAELJS_VM_TEST_CHILD") {
        match scenario.as_str() {
            "lite-guest-realm" => runtime_with_fixture(),
            "lite-unhandled-rejection" => {
                let error = Runtime::new()
                    .unwrap()
                    .run_source(
                        "reject.mjs",
                        "import { runInNewContext } from 'node:vm'; runInNewContext(`Promise.reject(new Error('vm-unhandled-sentinel'))`);",
                    )
                    .expect_err("unhandled rejection must reach the runtime");
                assert!(
                    error.to_string().contains("vm-unhandled-sentinel"),
                    "{error}"
                );
            }
            "lite-worker-termination" => {
                Runtime::with_options(RuntimeOptions::new().with_worker_host(true))
                    .unwrap()
                    .run_source(
                        "vm_worker.mjs",
                        include_str!("../../../tests/js/fixtures/node_vm_worker.mjs"),
                    )
                    .unwrap()
            }
            "lite-memory-limit" => {
                let error =
                    Runtime::with_options(RuntimeOptions::new().with_memory_limit(32 << 20))
                        .unwrap()
                        .run_source("vm_limit.mjs", subprocess::MEMORY_LIMIT_SOURCE)
                        .expect_err("allocation must hit the runtime memory limit first");
                assert!(
                    matches!(error, vaeljs_lite_core::Error::MemoryLimitExceeded),
                    "{error}"
                );
            }
            _ => panic!("unknown VM subprocess scenario"),
        }
    } else {
        for scenario in [
            "lite-guest-realm",
            "lite-unhandled-rejection",
            "lite-worker-termination",
            "lite-memory-limit",
        ] {
            const NAME: &str = concat!(module_path!(), "::vm_lite_subprocess_safety");
            let name = NAME.split_once("::").unwrap().1;
            subprocess::verify_child(name, scenario);
        }
    }
}
