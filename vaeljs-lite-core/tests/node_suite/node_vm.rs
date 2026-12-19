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

/// R2-M3: with `node:vm` blocked, `repl.isValidSyntax` fails closed
/// (coded ERR_ACCESS_DENIED inside, surfaced as `false`) instead of
/// a raw TypeError on an undefined vm module.
#[test]
fn vm_blocked_builtins_is_valid_syntax_fails_closed() {
    Runtime::with_options(
        RuntimeOptions::new().with_blocked_builtins(vec!["node:vm".to_string()]),
    )
    .unwrap()
    .run_source(
        "blocked_syntax.mjs",
        r#"
import { isValidSyntax } from "node:repl";
if (isValidSyntax("1 + 1") !== false) throw new Error("isValidSyntax must be false when node:vm is blocked");
"#,
    )
    .expect("isValidSyntax fails closed when node:vm is blocked");
}

/// NVM-06: dynamic import() from a CJS module body works on Lite. The
/// CJS wrapper is compiled under the module filename (evalFunctionWithFilename)
/// instead of QuickJS `<input>`, so the loader allows it while VM-origin
/// scripts stay denied.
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

/// R3-H1: every compileFunction wrapper-breakout form throws
/// SyntaxError with zero side effects on Lite; valid complex bodies
/// (braces in strings/templates/regexes/comments, directives,
/// closures, arrow functions) still compile and run.
#[test]
fn r3_vm_compile_function_breakout_bodies_throw_without_side_effects() {
    Runtime::new()
        .unwrap()
        .run_source(
            "r3_vm_breakout.mjs",
            r#"
import vm from "node:vm";
import assert from "node:assert/strict";
const bodies = [
  "} + (globalThis.__pwned = 1) && function(){",
  "} - (globalThis.__pwned = 1) || function(){",
  "}); (globalThis.__pwned = 1); (function(){",
  "}, (globalThis.__pwned = 1), (function(){",
];
for (const body of bodies) {
  delete globalThis.__pwned;
  let caught = null;
  try { vm.compileFunction(body, ["x"]); } catch (error) { caught = error; }
  assert.ok(caught instanceof SyntaxError, `expected SyntaxError for ${JSON.stringify(body)}, got ${caught}`);
  assert.strictEqual(globalThis.__pwned, undefined, `breakout executed for ${JSON.stringify(body)}`);
}
delete globalThis.__pwned;
assert.strictEqual(vm.compileFunction('return "}";')(), "}");
assert.strictEqual(vm.compileFunction("return `v${x}}`;", ["x"])(7), "v7}");
assert.strictEqual(vm.compileFunction("return /\\}/.test('}');")(), true);
assert.strictEqual(vm.compileFunction("// }\n/* } */ return 3;")(), 3);
assert.strictEqual(vm.compileFunction('"use strict"; return x + 1;', ["x"])(41), 42);
assert.strictEqual(vm.compileFunction("const f = (a) => a + x; return f(1);", ["x"])(41), 42);
assert.strictEqual(vm.compileFunction("return () => x;", ["x"])(9)(), 9);
"#,
        )
        .expect("R3-H1 vm.compileFunction breakouts throw SyntaxError without side effects");
}

/// R3-H1 (CJS): bodies that close one, two, or all three CJS wrapper
/// braces and continue at an outer level throw SyntaxError when the
/// module is required, with zero side effects; valid bodies with
/// braces in strings/regexes/comments and a strict directive still
/// load. The user's body is validated directly as a function body
/// before it is spliced into the capability wrappers.
#[test]
fn r3_npm_cjs_wrapper_breakout_bodies_throw_without_side_effects() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("break1.js"),
        "} + (globalThis.__pwned = 1) && function(){\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("break2.js"),
        "}} } + (globalThis.__pwned = 1) && function(){ return function(){ return function(){\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("break3.js"),
        "}); (globalThis.__pwned = 1); (function(){\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("valid.js"),
        "// } comment\nmodule.exports = \"}\" + (/\\}/.test(\"}\") ? \"ok\" : \"bad\"); /* } */\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("valid-strict.js"),
        "\"use strict\";\nmodule.exports = 40 + 2;\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("main.mjs"),
        r#"
import { createRequire } from "node:module";
const require = createRequire(import.meta.url);
for (const name of ["./break1.js", "./break2.js", "./break3.js"]) {
  let caught = null;
  try { require(name); } catch (error) { caught = error; }
  if (!caught || !(caught instanceof SyntaxError)) {
    throw new Error(`${name}: expected SyntaxError, got ${caught}`);
  }
}
if (globalThis.__pwned !== undefined) throw new Error("CJS breakout executed");
if (require("./valid.js") !== "}ok") throw new Error("valid CJS body did not load");
if (require("./valid-strict.js") !== 42) throw new Error("strict CJS body did not load");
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
    .expect("R3-H1 CJS wrapper breakouts throw SyntaxError without side effects");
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
