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

    // Read-only binding already used internally by rusty_v8. Probe slot capacity
    // and verify a bare V8 context lacks Deno's realm pointers. Never enter or
    // execute guest JS.
    unsafe extern "C" {
        fn v8__Context__GetNumberOfEmbedderDataFields(context: *const v8::Context) -> u32;
    }
    // Deno's V8 runtime may post delayed tasks while bootstrapping. Enter a
    // current-thread tokio runtime first so the V8 embedder always has runtime
    // context. `runtime` is declared after the guard, so it drops before the
    // guard leaves the tokio context.
    let tokio_rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build tokio runtime for v8 probe");
    let _tokio_guard = tokio_rt.enter();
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
    // `v8::Context` offsets user embedder slots by `INTERNAL_SLOT_COUNT` (2).
    // Even when V8 pre-allocates raw embedder slots on a bare context, Deno's
    // realm slots remain uninitialized (`undefined`) and `main` reserves more
    // slots than `bare`.
    const INTERNAL_SLOT_COUNT: u32 = 2;
    let bare_lacks_slot = |slot: i32| {
        bare_fields <= slot as u32 + INTERNAL_SLOT_COUNT
            || bare
                .get_embedder_data(scope, slot)
                .is_none_or(|value| value.is_undefined())
    };
    assert!(bare_lacks_slot(CONTEXT_STATE_SLOT_INDEX));
    assert!(bare_lacks_slot(MODULE_MAP_SLOT_INDEX));
    assert!(bare_fields < main_fields);
    assert!(main_fields > MODULE_MAP_SLOT_INDEX as u32 + INTERNAL_SLOT_COUNT);
    eprintln!("embedder data fields: deno main={main_fields}, bare context={bare_fields}");
}

/// NREPL-08: with `node:vm` blocked, node:repl construction fails with a
/// coded ERR_ACCESS_DENIED instead of a raw TypeError on undefined.
#[test]
fn vm_blocked_builtins_repl_fails_closed() {
    let error = Runtime::with_options(
        RuntimeOptions::new().with_blocked_builtins(vec!["node:vm".to_string()]),
    )
    .unwrap()
    .run_source(
        "blocked_repl.mjs",
        r#"
import { PassThrough } from "node:stream";
import { start } from "node:repl";
start({ input: new PassThrough(), output: new PassThrough(), terminal: false });
"#,
    )
    .expect_err("node:repl must fail closed when node:vm is blocked");
    let text = error.to_string();
    assert!(
        text.contains("ERR_ACCESS_DENIED") || text.contains("blocked by policy"),
        "{text}"
    );
}

/// NVM-06 (V8 side): dynamic import() from a CJS module body works and
/// resolves bare builtins like Node.
#[test]
fn vm_cjs_dynamic_import_allowed() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("entry.js"),
        r#"
module.exports = async () => {
  const m = await import("node:path");
  if (m.join("a", "b") !== require("node:path").join("a", "b")) {
    throw new Error("join mismatch");
  }
};
"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("main.mjs"),
        r#"
import { createRequire } from "node:module";
const require = createRequire(import.meta.url);
const load = require("./entry.js");
await load();
"#,
    )
    .unwrap();
    Runtime::with_options(
        RuntimeOptions::new()
            .with_local_cjs_root(dir.path())
            .with_bare_node_specifiers(true),
    )
    .unwrap()
    .run_file(dir.path().join("main.mjs"))
    .expect("CJS dynamic import");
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
