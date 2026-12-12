use vaeljs_core::{Runtime, RuntimeOptions};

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
            include_str!("../../../tests/js/fixtures/node_vm_v8.mjs"),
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

fn probe_embedder_slots() {
    use deno_core::{CONTEXT_STATE_SLOT_INDEX, MODULE_MAP_SLOT_INDEX, v8};

    // Read-only binding already used internally by rusty_v8 150.4.0. Probe
    // slot capacity, not the invalid pointer. Never enter or execute guest JS.
    unsafe extern "C" {
        fn v8__Context__GetNumberOfEmbedderDataFields(context: *const v8::Context) -> u32;
    }
    let mut runtime = deno_core::JsRuntime::new(Default::default());
    let main = runtime.main_context();
    v8::scope!(let scope, runtime.v8_isolate());
    let main = v8::Local::new(scope, main);
    let bare = v8::Context::new(scope, Default::default());
    // SAFETY: both are live Context handles in the entered isolate, and the
    // function reads only their underlying embedder data array lengths.
    let (main_fields, bare_fields) = unsafe {
        (
            v8__Context__GetNumberOfEmbedderDataFields(&*main),
            v8__Context__GetNumberOfEmbedderDataFields(&*bare),
        )
    };
    assert!(bare_fields <= CONTEXT_STATE_SLOT_INDEX as u32);
    assert!(main_fields > MODULE_MAP_SLOT_INDEX as u32);
    eprintln!("embedder data fields: deno main={main_fields}, bare context={bare_fields}");
}

#[test]
fn vm_v8_subprocess_safety() {
    const NAME: &str = concat!(module_path!(), "::vm_v8_subprocess_safety");
    let name = NAME.split_once("::").unwrap().1;
    if let Ok(scenario) = std::env::var("VAELJS_VM_TEST_CHILD") {
        match scenario.as_str() {
            "v8-embedder-slot-probe" => probe_embedder_slots(),
            "v8-main-realm" => runtime_with_fixture(),
            "v8-wasm-streaming" => Runtime::new()
                .unwrap()
                .run_source(
                    "vm_wasm_streaming.mjs",
                    r#"
import assert from "node:assert/strict";
import { runInThisContext } from "node:vm";
const bytes = new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]);
const makeSource = () => new Response(bytes, { headers: { "Content-Type": "application/wasm" } });
const blocked = { code: "ERR_NOT_IMPLEMENTED" };
await assert.rejects(WebAssembly.compileStreaming(makeSource()), blocked);
await assert.rejects(WebAssembly.instantiateStreaming(makeSource()), blocked);
globalThis.vmWasmSource = makeSource;
await assert.rejects(runInThisContext("WebAssembly.compileStreaming(vmWasmSource())"), blocked);
await assert.rejects(runInThisContext("WebAssembly.instantiateStreaming(vmWasmSource())"), blocked);
assert.ok(new WebAssembly.Module(bytes) instanceof WebAssembly.Module);
"#,
                )
                .unwrap(),
            "v8-unhandled-rejection" => {
                let error = Runtime::new()
                    .unwrap()
                    .run_source(
                        "reject.mjs",
                        "import { runInThisContext } from 'node:vm'; runInThisContext(`Promise.reject(new Error('vm-unhandled-sentinel'))`);",
                    )
                    .expect_err("unhandled rejection must reach the runtime");
                assert!(
                    error.to_string().contains("vm-unhandled-sentinel"),
                    "{error}"
                );
            }
            "v8-worker-termination" => {
                Runtime::with_options(RuntimeOptions::new().with_worker_host(true))
                    .unwrap()
                    .run_source(
                        "vm_worker.mjs",
                        include_str!("../../../tests/js/fixtures/node_vm_worker.mjs"),
                    )
                    .unwrap()
            }
            "v8-memory-limit" => {
                let error =
                    Runtime::with_options(RuntimeOptions::new().with_memory_limit(32 << 20))
                        .unwrap()
                        .run_source("vm_limit.mjs", subprocess::MEMORY_LIMIT_SOURCE)
                        .expect_err("allocation must hit the isolate memory limit first");
                assert!(
                    matches!(error, vaeljs_core::Error::MemoryLimitExceeded),
                    "{error}"
                );
            }
            _ => panic!("unknown VM subprocess scenario"),
        }
    } else {
        for scenario in [
            "v8-embedder-slot-probe",
            "v8-main-realm",
            "v8-wasm-streaming",
            "v8-unhandled-rejection",
            "v8-worker-termination",
            "v8-memory-limit",
        ] {
            subprocess::verify_child(name, scenario);
        }
    }
}
