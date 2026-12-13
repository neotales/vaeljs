//! `node:ffi` integration coverage for the QuickJS runtime.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use vaeljs_lite_core::{Runtime, RuntimeOptions};

fn run(source: &str) -> Result<(), vaeljs_lite_core::Error> {
    let mut rt = Runtime::new()?;
    rt.run_source("node_ffi_lite_test.js", source)
}

fn run_with_options(options: RuntimeOptions, source: &str) -> Result<(), vaeljs_lite_core::Error> {
    let mut rt = Runtime::with_options(options)?;
    rt.run_source("node_ffi_lite_test.js", source)
}

fn js_path(path: &Path) -> String {
    path.to_str()
        .expect("UTF-8 fixture path")
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}

fn compile_fixture() -> Option<(tempfile::TempDir, PathBuf)> {
    let dir = tempfile::tempdir().ok()?;
    let source = dir.path().join("node_ffi_fixture.c");
    fs::write(
        &source,
        include_str!("../../../tests/js/shared/fixtures/node_ffi_fixture.c"),
    )
    .ok()?;

    #[cfg(unix)]
    {
        let output = dir.path().join(if cfg!(target_os = "macos") {
            "libnode_ffi_fixture.dylib"
        } else {
            "libnode_ffi_fixture.so"
        });
        let mut command = Command::new("cc");
        if cfg!(target_os = "macos") {
            command.arg("-dynamiclib");
        } else {
            command.arg("-shared");
        }
        let status = command
            .arg("-fPIC")
            .arg("-O2")
            .arg("-o")
            .arg(&output)
            .arg(&source)
            .status()
            .ok()?;
        if !status.success() {
            return None;
        }
        Some((dir, output))
    }

    #[cfg(windows)]
    {
        let output = dir.path().join("node_ffi_fixture.dll");
        let status = Command::new("cl")
            .current_dir(dir.path())
            .arg("/nologo")
            .arg("/LD")
            .arg(&source)
            .arg(format!("/Fe:{}", output.display()))
            .status()
            .ok()?;
        if !status.success() {
            return None;
        }
        Some((dir, output))
    }
}

#[test]
fn compiled_fixture_round_trips_scalars_strings_buffers_and_callbacks() {
    let Some((_dir, library)) = compile_fixture() else {
        current_process_namespace();
        return;
    };
    let header = format!("const fixture = \"{}\";\n", js_path(&library));
    let source = format!(
        r#"{header}
import {{ Buffer }} from "node:buffer";
import assert from "node:assert/strict";
import {{
    DynamicLibrary,
    getRawPointer,
    getInt32,
    getInt64,
    getUint64,
    toBuffer,
    toString,
}} from "node:ffi";

const lib = new DynamicLibrary(fixture);
const add = lib.getFunction("vjs_add", {{ arguments: ["int32", "int32"], return: "int32" }});
assert.equal(add(2, 3), 5);
const mul = lib.getFunction("vjs_mul", {{ arguments: ["double", "double"], return: "double" }});
assert.equal(mul(2.5, 4), 10);
const negate = lib.getFunction("vjs_negate64", {{ arguments: ["int64"], return: "int64" }});
assert.equal(negate(-9n), 9n);
const mask = lib.getFunction("vjs_mask64", {{ arguments: ["uint64"], return: "uint64" }});
assert.equal(mask(0n), 18446744073709551615n);
const greeting = lib.getFunction("vjs_greeting", {{ arguments: [], return: "pointer" }});
assert.equal(toString(greeting()), "hello from C");
const strlen = lib.getFunction("vjs_strlen", {{ arguments: ["string"], return: "uint64" }});
assert.equal(strlen("vaeljs"), 6n);

const buffer = Buffer.alloc(8);
const pointer = getRawPointer(buffer);
const fill = lib.getFunction("vjs_fill", {{ arguments: ["buffer", "uint64", "uint8"], return: "void" }});
fill(buffer, 4n, 65);
assert.deepEqual(Array.from(buffer.subarray(0, 4)), [65, 65, 65, 65]);
const view = toBuffer(pointer, 4, false);
buffer[0] = 1;
assert.equal(view[0], 1);
const copy = toBuffer(pointer, 4, true);
buffer[1] = 2;
assert.equal(copy[1], 65);
assert.equal(getInt32(pointer, 0), 1094779393);

let called = 0;
const callback = lib.registerCallback({{ arguments: ["int32"], return: "void" }}, (value) => {{
    called = value;
}});
const call = lib.getFunction("vjs_call_i32", {{ arguments: ["pointer", "int32"], return: "void" }});
call(callback, 77);
assert.equal(called, 77);
lib.unregisterCallback(callback);

const sort = lib.getFunction("vjs_sort_i32", {{ arguments: ["buffer", "uint64"], return: "void" }});
const values = new Int32Array([4, 2, 3, 1]);
sort(values, 4n);
assert.deepEqual(Array.from(values), [1, 2, 3, 4]);
assert.equal(getInt64(getRawPointer(new BigInt64Array([7n])), 0), 7n);
assert.equal(getUint64(getRawPointer(new BigUint64Array([18446744073709551615n])), 0), 18446744073709551615n);
lib.close();
"#
    );
    run_with_options(RuntimeOptions::new(), &source).expect("compiled fixture");
}

fn current_process_namespace() {
    let source = r#"
import assert from "node:assert/strict";
import { DynamicLibrary, getInt32, getRawPointer } from "node:ffi";

const lib = new DynamicLibrary(null);
const strlen = lib.getFunction("strlen", { arguments: ["string"], return: "int32" });
assert.equal(strlen("vaeljs"), 6);
const abs = lib.getFunction("abs", { arguments: ["int32"], return: "int32" });
assert.equal(abs(-11), 11);
assert.equal(getInt32(getRawPointer(new Int32Array([1234])), 0), 1234);
lib.close();
assert.throws(() => lib.getSymbol("strlen"), (error) => error.code === "ERR_FFI_LIBRARY_CLOSED");
"#;
    run(source).expect("process namespace");
}

#[test]
fn current_process_namespace_is_available_without_a_compiler() {
    current_process_namespace();
}

#[test]
fn qsort_uses_a_thread_checked_javascript_comparator() {
    let source = r#"
import assert from "node:assert/strict";
import { DynamicLibrary, getInt32 } from "node:ffi";

const lib = new DynamicLibrary(null);
const qsort = lib.getFunction("qsort", {
    arguments: ["buffer", "uint64", "uint64", "pointer"],
    return: "void",
});
const values = new Int32Array([5, 3, 1, 4, 2]);
const callback = lib.registerCallback({ arguments: ["pointer", "pointer"], return: "int32" }, (left, right) => {
    const a = getInt32(left);
    const b = getInt32(right);
    return a < b ? -1 : a > b ? 1 : 0;
});
lib.refCallback(callback);
lib.unrefCallback(callback);
qsort(values, 5n, 4n, callback);
assert.deepEqual(Array.from(values), [1, 2, 3, 4, 5]);
lib.unregisterCallback(callback);
lib.close();
"#;
    run(source).expect("qsort callback");
}

#[test]
fn access_denied_is_raised_before_any_library_is_opened() {
    let source = r#"
import assert from "node:assert/strict";
import { DynamicLibrary, exportString, getInt8 } from "node:ffi";

assert.throws(() => new DynamicLibrary(null), (error) => error.code === "ERR_ACCESS_DENIED");
assert.throws(() => getInt8(1n), (error) => error.code === "ERR_ACCESS_DENIED");
assert.throws(() => exportString("x", 1n, 2), (error) => error.code === "ERR_ACCESS_DENIED");
"#;
    run_with_options(RuntimeOptions::new().with_allow_ffi(false), source).expect("access denied");
}

#[test]
fn invalid_pointer_and_range_errors_are_typed() {
    let source = r#"
import assert from "node:assert/strict";
import { DynamicLibrary, getInt8, setInt8, toBuffer, toArrayBuffer, getCurrentEventLoop, getRawPointer } from "node:ffi";

assert.throws(() => getInt8(0n), (error) => error.code === "ERR_FFI_INVALID_POINTER");
assert.throws(() => toBuffer(0n, 4), (error) => error.code === "ERR_FFI_INVALID_POINTER");
assert.throws(() => getInt8("x"), (error) => error.code === "ERR_INVALID_ARG_TYPE");
assert.throws(() => getCurrentEventLoop(), (error) => error.code === "ERR_NOT_IMPLEMENTED");
const lib = new DynamicLibrary(null);
const buffer = new Uint8Array(8);
const pointer = getRawPointer(buffer);
assert.throws(() => setInt8(pointer, 0, 1.5), (error) => error.code === "ERR_INVALID_ARG_VALUE");
assert.throws(() => setInt8(pointer, 0, 128), (error) => error.code === "ERR_OUT_OF_RANGE");
assert.throws(() => toArrayBuffer(pointer, 2 ** 31), (error) => error.code === "ERR_OUT_OF_RANGE");
lib.close();
"#;
    run(source).expect("typed errors");
}
