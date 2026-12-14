//! `node:ffi` integration coverage for the V8 runtime.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use vaeljs_core::{Error, Runtime, RuntimeOptions};

fn run_with_options(options: RuntimeOptions, source: &str) -> Result<(), Error> {
    let mut runtime = Runtime::with_options(options)?;
    runtime.run_source("node_ffi_test.mjs", source)
}

fn js_path(path: &Path) -> String {
    path.to_str()
        .expect("UTF-8 fixture path")
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}

/// Opens a CRT handle portably. `DynamicLibrary(null)` opens the executable
/// itself (which does not export `strlen` on Windows), so fall back to the UCRT
/// and then the legacy CRT while keeping open/close of the null handle covered.
const OPEN_LIBC_JS: &str = r#"
function openLibc() {
    for (const candidate of [null, "ucrtbase.dll", "msvcrt.dll"]) {
        let lib = null;
        try {
            lib = new DynamicLibrary(candidate);
            lib.getSymbol("strlen");
            return lib;
        } catch {
            try {
                if (lib !== null) lib.close();
            } catch {}
        }
    }
    throw new Error("no C runtime available");
}
"#;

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
        // A compiler is not available on this host; the libc coverage below
        // still exercises the loader, Cif, and memory helpers.
        current_process_namespace_fallback();
        return;
    };
    let header = format!("const fixture = \"{}\";\n", js_path(&library));
    let source = format!(
        r#"{header}
import assert from "node:assert/strict";
import {{ Buffer }} from "node:buffer";
import {{
    DynamicLibrary,
    getRawPointer,
    getInt32,
    getInt64,
    getUint64,
    toArrayBuffer,
    toBuffer,
    toString,
    setUint8,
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

const bytes = new Uint8Array(8);
const pointer = getRawPointer(bytes);
const fill = lib.getFunction("vjs_fill", {{ arguments: ["buffer", "uint64", "uint8"], return: "void" }});
fill(bytes, 4n, 65);
assert.deepEqual(Array.from(bytes.slice(0, 4)), [65, 65, 65, 65]);
setUint8(pointer, 4, 66);
const view = toBuffer(pointer, 5, false);
assert.deepEqual(Array.from(view), [65, 65, 65, 65, 66]);
const copy = toBuffer(pointer, 5, true);
bytes[0] = 1;
assert.equal(copy[0], 65);
assert.equal(getInt32(pointer, 0), 1094795521);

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

const callI64 = lib.getFunction("vjs_call_i64", {{ arguments: ["pointer", "int64"], return: "int64" }});
const cbI64 = lib.registerCallback({{ arguments: ["int64"], return: "int64" }}, (value) => -value);
assert.equal(callI64(cbI64, 9n), -9n);
lib.unregisterCallback(cbI64);
const callU64 = lib.getFunction("vjs_call_u64", {{ arguments: ["pointer", "uint64"], return: "uint64" }});
const cbU64 = lib.registerCallback({{ arguments: ["uint64"], return: "uint64" }}, (value) => value ^ 1n);
assert.equal(callU64(cbU64, 0n), 1n);
lib.unregisterCallback(cbU64);
// Out-of-range BigInt callback returns are rejected instead of wrapping.
const cbBadI = lib.registerCallback({{ arguments: ["int64"], return: "int64" }}, () => 1n << 64n);
assert.equal(callI64(cbBadI, 5n), 0n);
lib.unregisterCallback(cbBadI);
const cbBadU = lib.registerCallback({{ arguments: ["uint64"], return: "uint64" }}, () => -1n);
assert.equal(callU64(cbBadU, 5n), 0n);
lib.unregisterCallback(cbBadU);

assert.equal(getRawPointer(Buffer.alloc(0)), 0n);
assert.equal(getRawPointer(new ArrayBuffer(0)), 0n);
assert.equal(toBuffer(0n, 0).length, 0);
assert.equal(toArrayBuffer(0n, 0).byteLength, 0);

let selfSeen = 0;
let selfCb;
selfCb = lib.registerCallback({{ arguments: ["int32"], return: "void" }}, (value) => {{
    selfSeen = value;
    lib.unregisterCallback(selfCb);
}});
call(selfCb, 3);
assert.equal(selfSeen, 3);
call(selfCb, 4);
assert.equal(selfSeen, 3);

let closedSeen = 0;
let closingCb;
closingCb = lib.registerCallback({{ arguments: ["int32"], return: "void" }}, (value) => {{
    closedSeen = value;
    lib.close();
}});
call(closingCb, 13);
assert.equal(closedSeen, 13);
assert.throws(() => lib.getSymbol("vjs_add"), (error) => error.code === "ERR_FFI_LIBRARY_CLOSED");
"#
    );
    run_with_options(RuntimeOptions::new(), &source).expect("compiled fixture");
}

fn current_process_namespace_fallback() {
    let source = format!(
        r#"{OPEN_LIBC_JS}
import assert from "node:assert/strict";
import {{ DynamicLibrary, getInt32, getRawPointer }} from "node:ffi";

const lib = openLibc();
const strlen = lib.getFunction("strlen", {{ arguments: ["string"], return: "int32" }});
assert.equal(strlen("vaeljs"), 6);
const abs = lib.getFunction("abs", {{ arguments: ["int32"], return: "int32" }});
assert.equal(abs(-11), 11);
assert.equal(getInt32(getRawPointer(new Int32Array([1234])), 0), 1234);
lib.close();
assert.throws(() => lib.getSymbol("strlen"), (error) => error.code === "ERR_FFI_LIBRARY_CLOSED");

// `DynamicLibrary(null)` must still open the executable itself and yield a
// usable handle even when Unix CRT symbols are not exported there.
const selfHandle = new DynamicLibrary(null);
assert.equal(selfHandle.path, null);
selfHandle.close();
"#
    );
    run_with_options(RuntimeOptions::new(), &source).expect("process namespace");
}

#[test]
fn current_process_namespace_is_available_without_a_compiler() {
    current_process_namespace_fallback();
}

#[test]
fn qsort_uses_a_thread_checked_javascript_comparator() {
    let source = format!(
        r#"{OPEN_LIBC_JS}
import assert from "node:assert/strict";
import {{ DynamicLibrary, getInt32 }} from "node:ffi";

const lib = openLibc();
const qsort = lib.getFunction("qsort", {{
    arguments: ["buffer", "uint64", "uint64", "pointer"],
    return: "void",
}});
const values = new Int32Array([5, 3, 1, 4, 2]);
let calls = 0;
const callback = lib.registerCallback({{ arguments: ["pointer", "pointer"], return: "int32" }}, (left, right) => {{
    calls++;
    const a = getInt32(left);
    const b = getInt32(right);
    return a < b ? -1 : a > b ? 1 : 0;
}});
qsort(values, 5n, 4n, callback);
assert.deepEqual(Array.from(values), [1, 2, 3, 4, 5]);
assert.ok(calls > 0);
lib.unregisterCallback(callback);
lib.close();
"#
    );
    run_with_options(RuntimeOptions::new(), &source).expect("qsort callback");
}

#[test]
fn access_denied_is_raised_before_any_library_is_opened() {
    let source = r#"
import assert from "node:assert/strict";
import { DynamicLibrary, exportString, getInt8, getRawPointer } from "node:ffi";

assert.throws(() => new DynamicLibrary(null), (error) => {
    assert.equal(error.code, "ERR_ACCESS_DENIED");
    return true;
});
assert.throws(() => getInt8(1n), (error) => error.code === "ERR_ACCESS_DENIED");
assert.throws(() => exportString("x", 1n, 2), (error) => error.code === "ERR_ACCESS_DENIED");
// Raw heap addresses must not leak under --allow-remote / with_allow_ffi(false).
assert.throws(() => getRawPointer(new ArrayBuffer(0)), (error) => error.code === "ERR_ACCESS_DENIED");
assert.throws(() => getRawPointer(new Uint8Array(1)), (error) => error.code === "ERR_ACCESS_DENIED");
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
    run_with_options(RuntimeOptions::new(), source).expect("typed errors");
}

#[test]
fn node_v26_argument_contracts_callback_ownership_and_prototype_pollution_hold() {
    let source = format!(
        r#"{OPEN_LIBC_JS}
import assert from "node:assert/strict";
import {{ Buffer }} from "node:buffer";
import {{
    DynamicLibrary,
    exportBuffer,
    getRawPointer,
    setInt32,
}} from "node:ffi";

const lib = openLibc();
const other = openLibc();
const pointer = getRawPointer(Buffer.alloc(8));

assert.throws(() => setInt32(pointer, undefined, 9), (error) => error.code === "ERR_INVALID_ARG_VALUE");
assert.throws(() => lib.getFunction("strlen", undefined), (error) => error.code === "ERR_INVALID_ARG_TYPE");
assert.throws(() => lib.getFunction("strlen", null), (error) => error.code === "ERR_INVALID_ARG_TYPE");
assert.throws(() => lib.toFunction(lib.getSymbol("strlen"), undefined), (error) => error.code === "ERR_INVALID_ARG_TYPE");
assert.throws(
    () => lib.getFunction("strlen", {{ arguments: [, "int32"], return: "int32" }}),
    (error) => error.code === "ERR_INVALID_ARG_VALUE",
);

const callback = lib.registerCallback({{ arguments: [], return: "int32" }}, () => 7);
assert.throws(() => other.unregisterCallback(callback), (error) => error.code === "ERR_INVALID_ARG_VALUE" && /Callback not found/.test(error.message));
assert.throws(() => other.refCallback(callback), (error) => error.code === "ERR_INVALID_ARG_VALUE");
assert.throws(() => other.unrefCallback(callback), (error) => error.code === "ERR_INVALID_ARG_VALUE");
lib.unregisterCallback(callback);

const target = Buffer.alloc(4);
const targetPointer = getRawPointer(target);
const source = Buffer.alloc(64, 0x41);
Object.defineProperty(source, "length", {{ value: 0, configurable: true }});
assert.throws(() => exportBuffer(source, targetPointer, 4), (error) => error.code === "ERR_OUT_OF_RANGE");
const originalIsBuffer = Buffer.isBuffer;
Buffer.isBuffer = () => true;
try {{
    assert.throws(() => exportBuffer(new Uint8Array(8), targetPointer, 4), (error) => error.code === "ERR_INVALID_ARG_TYPE");
}} finally {{
    Buffer.isBuffer = originalIsBuffer;
}}

Object.defineProperty(Object.prototype, "0", {{
    configurable: true,
    get() {{ return "int32"; }},
    set() {{}},
}});
try {{
    const abs = lib.getFunction("abs", {{ arguments: ["int32"], return: "int32" }});
    assert.equal(abs(-5), 5);
    const strlen = lib.getFunction("strlen", {{ arguments: ["string"], return: "int32" }});
    assert.equal(strlen("abc"), 3);
}} finally {{
    delete Object.prototype[0];
}}

lib.close();
other.close();
assert.throws(() => lib.symbols, (error) => error.code === "ERR_FFI_LIBRARY_CLOSED");
"#
    );
    run_with_options(RuntimeOptions::new(), &source).expect("node v26 contracts");
}

#[test]
fn process_get_builtin_module_respects_blocked_builtins_and_set_has_mutation() {
    let source = r#"
import assert from "node:assert/strict";
import process from "node:process";

const original = Set.prototype.has;
Set.prototype.has = () => false;
try {
    assert.equal(process.getBuiltinModule("node:ffi"), undefined);
} finally {
    Set.prototype.has = original;
}
"#;
    run_with_options(
        RuntimeOptions::new().with_blocked_builtins(vec!["node:ffi".to_owned()]),
        source,
    )
    .expect("blocked node:ffi");

    let sys_source = r#"
import assert from "node:assert/strict";
import process from "node:process";

const original = Set.prototype.has;
Set.prototype.has = () => false;
try {
    assert.equal(process.getBuiltinModule("node:sys"), undefined);
    assert.equal(process.getBuiltinModule("node:util"), undefined);
} finally {
    Set.prototype.has = original;
}
"#;
    run_with_options(
        RuntimeOptions::new().with_blocked_builtins(vec!["node:util".to_owned()]),
        sys_source,
    )
    .expect("blocked node:sys alias");
}

#[test]
fn worker_threads_inherit_denied_ffi_policy() {
    let source = r#"
import assert from "node:assert/strict";
import { Worker } from "node:worker_threads";

const code = `
import assert from "node:assert/strict";
import { DynamicLibrary, getRawPointer } from "node:ffi";

assert.throws(() => new DynamicLibrary(null), (error) => error.code === "ERR_ACCESS_DENIED");
assert.throws(() => getRawPointer(new ArrayBuffer(0)), (error) => error.code === "ERR_ACCESS_DENIED");
`;
const worker = new Worker(code, { eval: true });
await new Promise((resolve, reject) => {
    worker.once("error", reject);
    worker.once("exit", (exitCode) => {
        if (exitCode !== 0) reject(new Error(`worker exited with ${exitCode}`));
        else resolve();
    });
});
"#;
    run_with_options(RuntimeOptions::new().with_allow_ffi(false), source)
        .expect("worker inherits allow_ffi=false");
}
