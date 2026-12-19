use std::fs;
use std::path::Path;

use vaeljs_lite_core::Runtime;

#[path = "../node_compat_tier2/node_builtins.rs"]
mod node_builtins;
#[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
#[path = "../node_compat_tier2/node_ffi.rs"]
mod node_ffi;

fn run(source: &str) -> Result<(), vaeljs_lite_core::Error> {
    let mut rt = Runtime::new()?;
    rt.run_source("node_compat_tier2_test.js", source)
}

#[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
#[test]
fn http_upgrade_hands_off_the_raw_socket() {
    run(include_str!(
        "../../../tests/js/shared/node_http_upgrade.mjs"
    ))
    .unwrap();
}

#[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
#[test]
fn http_upgrade_preserves_pipelined_bytes_and_socket_ownership() {
    run(include_str!(
        "../../../tests/js/shared/node_http_upgrade_ownership.mjs"
    ))
    .unwrap();
}

fn escape_js_str(path: &Path) -> String {
    path.to_str()
        .expect("UTF-8 path")
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}

#[test]
fn all_lite_modules_import_and_rejects_v8_only_tier2_and_globals() {
    let timers_supported = if cfg!(feature = "timers") {
        r#"    "node:timers",
    "node:timers/promises","#
    } else {
        ""
    };
    let timers_rejected = if cfg!(feature = "timers") {
        ""
    } else {
        r#"    "node:timers",
    "node:timers/promises","#
    };
    let script = r#"
import dcDefault, {
    Channel,
    TracingChannel,
    channel,
    hasSubscribers,
    subscribe,
    unsubscribe,
    tracingChannel,
} from "node:diagnostics_channel";
import perfDefault, {
    PerformanceEntry,
    PerformanceMark,
    PerformanceMeasure,
    PerformanceObserver,
    constants as perfConstants,
    performance,
} from "node:perf_hooks";
import ttyDefault, { isatty, WriteStream } from "node:tty";
import modDefault, {
    builtinModules,
    createRequire,
    findPackageJSON,
    isBuiltin,
    syncBuiltinESMExports,
} from "node:module";
import nodeConsoleDefault, {
    Console,
    log as consoleLog,
    assert as consoleAssert,
    count as consoleCount,
    time as consoleTime,
    timeEnd as consoleTimeEnd,
} from "node:console";
import { strictEqual, ok } from "node:assert";

strictEqual(typeof Channel, "function");
strictEqual(typeof TracingChannel, "function");
strictEqual(typeof channel, "function");
strictEqual(typeof hasSubscribers, "function");
strictEqual(typeof subscribe, "function");
strictEqual(typeof unsubscribe, "function");
strictEqual(typeof tracingChannel, "function");
strictEqual(dcDefault.channel, channel);

strictEqual(typeof PerformanceEntry, "function");
strictEqual(typeof PerformanceMark, "function");
strictEqual(typeof PerformanceMeasure, "function");
strictEqual(typeof PerformanceObserver, "function");
strictEqual(typeof perfConstants, "object");
strictEqual(typeof performance.now, "function");
strictEqual(perfDefault.performance, performance);
strictEqual(typeof perfDefault.monitorEventLoopDelay, "function");

strictEqual(typeof isatty, "function");
strictEqual(ttyDefault.isatty, isatty);
strictEqual(typeof ttyDefault.ReadStream, "function");
strictEqual(typeof WriteStream, "function");
strictEqual(ttyDefault.WriteStream, WriteStream);

ok(Array.isArray(builtinModules));
strictEqual(Object.isFrozen(builtinModules), true);
strictEqual(typeof createRequire, "function");
strictEqual(typeof findPackageJSON, "function");
strictEqual(typeof isBuiltin, "function");
strictEqual(typeof syncBuiltinESMExports, "function");
strictEqual(modDefault.builtinModules, builtinModules);

strictEqual(typeof Console, "function");
strictEqual(typeof consoleLog, "function");
strictEqual(typeof consoleAssert, "function");
strictEqual(typeof consoleCount, "function");
strictEqual(typeof consoleTime, "function");
strictEqual(typeof consoleTimeEnd, "function");
strictEqual(nodeConsoleDefault.Console, Console);

// Default layer: Web globals present; Node-only globals & internal exports absent
for (const key of [
    "Channel",
    "TracingChannel",
    "require",
    "global",
    "process",
    "Buffer",
    "setImmediate",
    "clearImmediate",
]) {
    strictEqual(globalThis[key], undefined, `globalThis.${key} must be undefined by default`);
}
strictEqual(globalThis.performance, performance);
strictEqual(globalThis.PerformanceObserver, PerformanceObserver);
strictEqual(typeof globalThis.fetch, "function");
strictEqual(typeof globalThis.URL, "function");
strictEqual(typeof globalThis.ReadableStream, "function");
strictEqual(typeof globalThis.TextEncoder, "function");
strictEqual(typeof globalThis.crypto, "object");

// Dynamic import of all Lite-supported node:* modules.
const supported = [
    "node:assert",
    "node:assert/strict",
    "node:async_hooks",
    "node:buffer",
    "node:child_process",
    "node:console",
    "node:constants",
    "node:v8",
    "node:sys",
    "node:punycode",
    "node:test",
    "node:test/reporters",
    "node:crypto",
    "node:diagnostics_channel",
    "node:events",
    "node:fs",
    "node:fs/promises",
    "node:module",
    "node:os",
    "node:path",
    "node:path/posix",
    "node:path/win32",
    "node:perf_hooks",
    "node:process",
    "node:querystring",
    "node:readline",
    "node:readline/promises",
    "node:stream",
    "node:stream/consumers",
    "node:stream/promises",
    "node:stream/web",
    "node:string_decoder",
__TIMERS_SUPPORTED__
    "node:tty",
    "node:url",
    "node:util",
    "node:util/types",
    "node:worker_threads",
    "node:zlib",
    "node:net",
    "node:tls",
    "node:http",
    "node:http2",
    "node:https",
    "node:dgram",
    "node:dns",
    "node:dns/promises",
];
for (const spec of supported) {
    const ns = await import(spec);
    if (!ns || ns.default === undefined) {
        throw new Error(`dynamic import(${spec}) missing default export`);
    }
}

// Feature-disabled timers must be rejected on Lite
for (const v8Only of [
__TIMERS_REJECTED__
]) {
    let loaded = false;
    try {
        await import(v8Only);
        loaded = true;
    } catch {
        // expected
    }
    strictEqual(loaded, false, `${v8Only} must be rejected on Lite`);
}
"#
    .replace("__TIMERS_SUPPORTED__", timers_supported)
    .replace("__TIMERS_REJECTED__", timers_rejected);
    run(&script).expect("all Lite modules and V8-only rejections");
}

#[test]
fn diagnostics_channel_perf_hooks_tty_console_behavior() {
    run(r#"
import { strictEqual, deepStrictEqual, ok } from "node:assert";
import {
    channel,
    hasSubscribers,
    subscribe,
    unsubscribe,
    tracingChannel,
} from "node:diagnostics_channel";
import { performance, PerformanceObserver, constants as perfConstants } from "node:perf_hooks";
import { isatty } from "node:tty";
import { Console } from "node:console";

// node:diagnostics_channel
const seen = [];
const handler = (msg, name) => seen.push({ msg, name });
strictEqual(hasSubscribers("lite:test"), false);
subscribe("lite:test", handler);
strictEqual(hasSubscribers("lite:test"), true);
const ch = channel("lite:test");
ch.publish({ n: 42 });
strictEqual(seen.length, 1);
strictEqual(seen[0].msg.n, 42);
strictEqual(seen[0].name, "lite:test");
strictEqual(unsubscribe("lite:test", handler), true);
strictEqual(hasSubscribers("lite:test"), false);

const tc = tracingChannel("lite:trace");
const events = [];
tc.subscribe({
    start: (ctx) => events.push(["start", ctx.op]),
    end: (ctx) => events.push(["end", ctx.result]),
});
const sum = tc.traceSync((a, b) => a + b, { op: "add" }, null, 20, 22);
strictEqual(sum, 42);
deepStrictEqual(events, [["start", "add"], ["end", 42]]);

// node:perf_hooks
const observed = [];
const obs = new PerformanceObserver((list) => {
    for (const e of list.getEntries()) {
        observed.push(e.name);
    }
});
obs.observe({ entryTypes: ["mark", "measure"] });

ok(typeof performance.timeOrigin === "number" && performance.timeOrigin > 0);
const t0 = performance.now();
ok(typeof t0 === "number" && t0 >= 0);
const m1 = performance.mark("a", { detail: { step: 1 } });
strictEqual(m1.entryType, "mark");
strictEqual(m1.duration, 0);
const m2 = performance.mark("b");
const meas = performance.measure("a-to-b", "a", "b");
strictEqual(meas.entryType, "measure");
ok(meas.duration >= 0);
strictEqual(performance.getEntriesByName("a", "mark").length, 1);
performance.clearMarks("a");
strictEqual(performance.getEntriesByName("a", "mark").length, 0);
performance.clearMeasures();
strictEqual(performance.getEntriesByType("measure").length, 0);
ok(perfConstants.NODE_PERFORMANCE_GC_MAJOR > 0);

// Observer delivery is a macrotask (check phase), like Node (NPERF-11).
const { setImmediate: perfSetImmediate } = await import("node:timers");
await new Promise((resolve) => perfSetImmediate(resolve));
await new Promise((resolve) => perfSetImmediate(resolve));
ok(observed.includes("a"));
ok(observed.includes("a-to-b"));
obs.disconnect();

// node:tty
strictEqual(isatty(-1), false);
strictEqual(isatty(9999), false);
strictEqual(typeof isatty(0), "boolean");
strictEqual(typeof isatty(1), "boolean");
strictEqual(typeof isatty(2), "boolean");

// node:console
const outLines = [];
const errLines = [];
const custom = new Console({
    stdout: { write: (chunk) => { outLines.push(chunk); return true; } },
    stderr: { write: (chunk) => { errLines.push(chunk); return true; } },
    colorMode: false,
});
custom.log("hello", 123);
custom.warn("careful");
custom.assert(false, "broken");
custom.count("hits");
custom.count("hits");
custom.countReset("hits");
custom.group("grp");
custom.info("inside");
custom.groupEnd();
custom.time("t");
custom.timeLog("t", "mid");
custom.timeEnd("t");
custom.trace("here");

ok(outLines.some((s) => s.includes("hello 123")));
ok(outLines.some((s) => s.includes("hits: 1")));
ok(outLines.some((s) => s.includes("hits: 2")));
ok(outLines.some((s) => s.includes("  inside")));
ok(outLines.some((s) => s.includes("t:")));
ok(errLines.some((s) => s.includes("careful")));
ok(errLines.some((s) => s.includes("Assertion failed: broken")));
ok(errLines.some((s) => s.includes("Trace: here")));
"#)
    .expect("Tier 2 shared runtime behavior on Lite");
}

#[test]
fn node_module_exports_and_find_package_json() {
    let dir = tempfile::tempdir().expect("temp dir");
    let pkg_dir = dir.path().join("app");
    let sub_dir = pkg_dir.join("src").join("nested");
    fs::create_dir_all(&sub_dir).expect("create nested dir");
    let pkg_json = pkg_dir.join("package.json");
    fs::write(&pkg_json, r#"{"name":"vael-lite-pkg","version":"1.0.0"}"#).expect("write pkg");
    let entry_file = sub_dir.join("index.js");
    fs::write(&entry_file, "// entry").expect("write entry");

    let expected_pkg = escape_js_str(&pkg_json);
    let entry_str = escape_js_str(&entry_file);

    let expected_builtin_count = vaeljs_node_core::canonical::SUPPORTED_LITE_NODE_MODULES.len()
        - 2 * usize::from(!cfg!(feature = "timers"))
        - usize::from(!cfg!(feature = "node-sqlite"))
        - usize::from(!cfg!(all(
            feature = "node-ffi",
            not(target_arch = "wasm32")
        )));
    let mut expected_builtins: Vec<&str> = vec![
        "fs",
        "fs/promises",
        "path",
        "console",
        "constants",
        "diagnostics_channel",
        "perf_hooks",
        "async_hooks",
        "readline",
        "readline/promises",
        "repl",
        "tty",
        "module",
        "v8",
        "worker_threads",
    ];
    if cfg!(feature = "node-sqlite") {
        expected_builtins.push("node:sqlite");
    }
    if cfg!(all(feature = "node-ffi", not(target_arch = "wasm32"))) {
        expected_builtins.push("node:ffi");
    }
    if cfg!(feature = "timers") {
        expected_builtins.push("timers");
        expected_builtins.push("timers/promises");
    }
    let expected_builtins = format!(
        "[{}]",
        expected_builtins
            .iter()
            .map(|name| format!("\"{name}\""))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let rejected_timers = if cfg!(feature = "timers") {
        ""
    } else {
        r#""timers", "timers/promises""#
    };

    let script = format!(
        r#"
import {{ strictEqual, ok, throws }} from "node:assert";
import {{
    builtinModules,
    createRequire,
    findPackageJSON,
    isBuiltin,
    syncBuiltinESMExports,
}} from "node:module";

strictEqual(builtinModules.length, {expected_builtin_count});
for (const expected of {expected_builtins}) {{
    ok(builtinModules.includes(expected), `missing ${{expected}}`);
}}
for (const v8Only of [{rejected_timers}]) {{
    strictEqual(builtinModules.includes(v8Only), false, `Lite must not list ${{v8Only}}`);
}}

strictEqual(isBuiltin("node:console"), true);
strictEqual(isBuiltin("diagnostics_channel"), true);
strictEqual(isBuiltin("perf_hooks"), true);
strictEqual(isBuiltin("tty"), true);
strictEqual(isBuiltin("module"), true);
for (const name of ["net", "tls", "dns", "dns/promises", "http", "https", "http2"]) {{
    ok(builtinModules.includes(name));
    strictEqual(isBuiltin(name), true);
    strictEqual(isBuiltin("node:" + name), true);
}}
strictEqual(isBuiltin("not-a-module"), false);

throws(() => createRequire("{entry_str}"), (err) => err && err.code === "ERR_UNSUPPORTED");
strictEqual(syncBuiltinESMExports(), undefined);

const found = findPackageJSON(".", "{entry_str}");
strictEqual(found, "{expected_pkg}");
"#
    );

    run(&script).expect("node:module tests on Lite");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn sea_assets_and_repl_work_on_lite() {
    use vaeljs_lite_core::{RuntimeOptions, SeaAssets};

    let mut assets = SeaAssets::new();
    assets
        .try_insert("config.json", br#"{"enabled":true}"#.to_vec())
        .unwrap();
    assets.try_insert("raw.bin", vec![1, 2, 3, 4]).unwrap();
    let source = r#"
import assert from "node:assert/strict";
import { isSea, getAsset, getAssetAsBlob, getRawAsset, getAssetKeys } from "node:sea";
import { PassThrough } from "node:stream";
import { Interface } from "node:readline";
import { start, REPLServer, isValidSyntax, Recoverable } from "node:repl";

assert.equal(isSea(), true);
assert.deepEqual(getAssetKeys(), ["config.json", "raw.bin"]);
const first = getRawAsset("raw.bin");
assert.deepEqual(new Uint8Array(first), new Uint8Array([1, 2, 3, 4]));
new Uint8Array(first)[0] = 9;
assert.deepEqual(new Uint8Array(getRawAsset("raw.bin")), new Uint8Array([1, 2, 3, 4]));
assert.equal(getAsset("config.json", "utf-8"), '{"enabled":true}');
const copy = getAsset("raw.bin");
new Uint8Array(copy)[1] = 8;
assert.deepEqual(new Uint8Array(getAsset("raw.bin")), new Uint8Array([1, 2, 3, 4]));
const blob = getAssetAsBlob("config.json", { type: "application/json" });
assert.equal(blob.type, "application/json");
assert.throws(() => getAsset("missing"), (error) =>
    error.code === "ERR_SINGLE_EXECUTABLE_APPLICATION_ASSET_NOT_FOUND");

assert.equal(isValidSyntax("1 + 1"), true);
assert.equal(isValidSyntax("if ("), false);
assert.equal(new Recoverable(new SyntaxError("x")) instanceof SyntaxError, true);

const input = new PassThrough();
const output = new PassThrough();
const server = start({ input, output, terminal: false, useGlobal: false });
assert.equal(server instanceof REPLServer, true);
assert.equal(server instanceof Interface, true);
let text = "";
const evaluated = new Promise((resolve) => {
    output.on("data", (chunk) => {
        text += chunk.toString();
        if (text.includes("42\n")) resolve();
    });
    server.once("exit", resolve);
});
input.write("x = 41\n");
input.write("x + 1\n");
await evaluated;
assert.ok(text.includes("41\n"), text);
assert.ok(text.includes("42\n"), text);
const exited = new Promise((resolve) => server.once("exit", resolve));
server.close();
await exited;
"#;
    let mut runtime = Runtime::with_options(RuntimeOptions::new().with_sea_assets(assets)).unwrap();
    runtime
        .run_source("node_sea_repl_lite_test.mjs", source)
        .expect("node:sea and node:repl on Lite");

    let source = r#"
import assert from "node:assert/strict";
import { isSea, getAsset, getRawAsset, getAssetAsBlob, getAssetKeys } from "node:sea";
assert.equal(isSea(), false);
for (const getter of [
    () => getAsset("x"),
    () => getRawAsset("x"),
    () => getAssetAsBlob("x"),
    () => getAssetKeys(),
]) {
    assert.throws(getter, (error) => error.code === "ERR_NOT_IN_SINGLE_EXECUTABLE_APPLICATION");
}
"#;
    Runtime::new()
        .unwrap()
        .run_source("node_sea_standard_lite_test.mjs", source)
        .expect("node:sea standard mode on Lite");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn sea_accessors_ignore_prototype_pollution_on_lite() {
    use vaeljs_lite_core::{RuntimeOptions, SeaAssets};

    let mut assets = SeaAssets::new();
    assets
        .try_insert("config.json", br#"{"enabled":true}"#.to_vec())
        .unwrap();
    assets.try_insert("raw.bin", vec![1, 2, 3, 4]).unwrap();
    let source = r#"
import assert from "node:assert/strict";
import { getAsset, getAssetAsBlob, getAssetKeys, getRawAsset } from "node:sea";

const savedIterator = Array.prototype[Symbol.iterator];
const savedFatal = Object.prototype.fatal;
const savedType = Object.prototype.type;
const savedSpecies = Object.getOwnPropertyDescriptor(ArrayBuffer, Symbol.species);
const savedArraySpecies = Object.getOwnPropertyDescriptor(Array, Symbol.species);
const savedDecode = TextDecoder.prototype.decode;
try {
    Array.prototype[Symbol.iterator] = function* polluted() {
        throw new Error("polluted Array.prototype iterator");
    };
    Object.prototype.fatal = true;
    Object.prototype.type = "text/polluted";
    Object.defineProperty(ArrayBuffer, Symbol.species, {
        configurable: true,
        get() { throw new Error("polluted ArrayBuffer species"); },
    });
    Object.defineProperty(Array, Symbol.species, {
        configurable: true,
        value: () => { throw new Error("polluted Array species"); },
    });
    TextDecoder.prototype.decode = () => "polluted decode";

    const raw = getRawAsset("raw.bin");
    assert.equal(new Uint8Array(raw)[2], 3);

    assert.equal(getAsset("config.json", "utf-8"), '{"enabled":true}');

    const keys = getAssetKeys();
    assert.equal(keys.length, 2);
    assert.equal(keys[0], "config.json");
    assert.equal(keys[1], "raw.bin");

    const blob = getAssetAsBlob("config.json", { type: "application/json" });
    assert.equal(blob.type, "application/json");
    assert.equal(await blob.text(), '{"enabled":true}');
} finally {
    Array.prototype[Symbol.iterator] = savedIterator;
    if (savedFatal === undefined) delete Object.prototype.fatal;
    else Object.prototype.fatal = savedFatal;
    if (savedType === undefined) delete Object.prototype.type;
    else Object.prototype.type = savedType;
    if (savedSpecies === undefined) delete ArrayBuffer[Symbol.species];
    else Object.defineProperty(ArrayBuffer, Symbol.species, savedSpecies);
    if (savedArraySpecies === undefined) delete Array[Symbol.species];
    else Object.defineProperty(Array, Symbol.species, savedArraySpecies);
    TextDecoder.prototype.decode = savedDecode;
}
"#;
    let mut runtime = Runtime::with_options(RuntimeOptions::new().with_sea_assets(assets)).unwrap();
    runtime
        .run_source("node_sea_repl_pollution_lite_test.mjs", source)
        .expect("node:sea pollution immunity on Lite");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn sea_decode_is_boot_captured_before_first_import_on_lite() {
    use vaeljs_lite_core::{RuntimeOptions, SeaAssets};

    // R3 (Sec M1): `decode` is captured into `coreDeps` when the core
    // factory runs, so overwriting `TextDecoder.prototype.decode`
    // BEFORE the lazy `node:sea` group first loads (dynamic import)
    // still cannot hijack `getAsset(key, "utf-8")` on Lite either.
    let mut assets = SeaAssets::new();
    assets
        .try_insert("config.json", br#"{"enabled":true}"#.to_vec())
        .unwrap();
    let source = r#"
import assert from "node:assert/strict";

const savedDecode = TextDecoder.prototype.decode;
TextDecoder.prototype.decode = () => "polluted decode";
try {
    const sea = await import("node:sea");
    assert.equal(sea.getAsset("config.json", "utf-8"), '{"enabled":true}');
} finally {
    TextDecoder.prototype.decode = savedDecode;
}
"#;
    let mut runtime = Runtime::with_options(RuntimeOptions::new().with_sea_assets(assets)).unwrap();
    runtime
        .run_source("node_sea_boot_capture_lite_test.mjs", source)
        .expect("node:sea boot-captured decode on Lite");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn sea_get_asset_keys_ignores_index_setter_before_import_on_lite() {
    use vaeljs_lite_core::{RuntimeOptions, SeaAssets};

    // R3 (Sec L1): the QuickJS `seaGetAssetKeys` host hook defines own
    // indexed elements, so a pre-load `Object.prototype[0]` setter
    // (installed before the first `node:sea` import) cannot intercept
    // the key table.
    let mut assets = SeaAssets::new();
    assets
        .try_insert("config.json", br#"{"enabled":true}"#.to_vec())
        .unwrap();
    assets.try_insert("raw.bin", vec![1, 2, 3, 4]).unwrap();
    let source = r#"
import assert from "node:assert/strict";

let hits = 0;
Object.defineProperty(Object.prototype, "0", {
    configurable: true,
    get() { return "polluted"; },
    set() { hits++; },
});
try {
    const sea = await import("node:sea");
    assert.deepEqual(sea.getAssetKeys(), ["config.json", "raw.bin"]);
    assert.equal(hits, 0);
} finally {
    delete Object.prototype[0];
}
"#;
    let mut runtime = Runtime::with_options(RuntimeOptions::new().with_sea_assets(assets)).unwrap();
    runtime
        .run_source("node_sea_index_setter_lite_test.mjs", source)
        .expect("node:sea index-setter immunity on Lite");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn sea_encodings_blob_null_and_message_on_lite() {
    use vaeljs_lite_core::{RuntimeOptions, SeaAssets};

    let mut assets = SeaAssets::new();
    let mut utf16 = Vec::new();
    for unit in "héllo".encode_utf16() {
        utf16.extend_from_slice(&unit.to_le_bytes());
    }
    assets.try_insert("utf16.txt", utf16).unwrap();
    assets.try_insert("euro.txt", vec![0x80]).unwrap();
    assets.try_insert("lodz.txt", vec![0xb3]).unwrap();
    let source = r#"
import assert from "node:assert/strict";
import sea, { getAsset, getAssetAsBlob } from "node:sea";

assert.equal(getAsset("utf16.txt", "utf-16le"), "héllo");
assert.equal(getAsset("euro.txt", "windows-1252"), "\u20ac");
assert.equal(getAsset("euro.txt", "latin1"), "\u20ac");
assert.equal(getAsset("lodz.txt", "iso-8859-2"), "\u0142");
assert.throws(() => getAsset("euro.txt", "shift_jis"),
    (error) => error instanceof RangeError && error.code === "ERR_ENCODING_NOT_SUPPORTED");
assert.throws(() => getAsset("missing"),
    (error) => error.code === "ERR_SINGLE_EXECUTABLE_APPLICATION_ASSET_NOT_FOUND"
        && error.message === "Cannot find asset missing for the single executable application");
assert.equal(getAssetAsBlob("euro.txt", null).type, "");
sea.getAsset = () => "stubbed";
assert.equal(sea.getAsset(), "stubbed");
assert.equal(getAsset("euro.txt", "utf-8").length, 1);
sea.getAsset = getAsset;
"#;
    let mut runtime = Runtime::with_options(RuntimeOptions::new().with_sea_assets(assets)).unwrap();
    runtime
        .run_source("node_sea_encodings_lite_test.mjs", source)
        .expect("node:sea encodings on Lite");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn sea_assets_are_inherited_by_worker_threads_on_lite() {
    use vaeljs_lite_core::{RuntimeOptions, SeaAssets};

    let mut assets = SeaAssets::new();
    assets
        .try_insert("config.json", br#"{"enabled":true}"#.to_vec())
        .unwrap();
    assets.try_insert("raw.bin", vec![1, 2, 3, 4]).unwrap();
    let worker_source = r#"
import { parentPort } from "node:worker_threads";
import { isSea, getAsset, getAssetKeys } from "node:sea";
parentPort.postMessage({
    isSea: isSea(),
    config: getAsset("config.json", "utf-8"),
    keys: getAssetKeys(),
});
"#;
    let worker_lit = serde_json::to_string(worker_source).expect("worker source literal");
    let source = format!(
        r#"
import assert from "node:assert/strict";
import {{ Worker }} from "node:worker_threads";
const worker = new Worker({worker_lit}, {{ eval: true }});
const result = await new Promise((resolve, reject) => {{
    worker.once("message", resolve);
    worker.once("error", reject);
}});
await new Promise((resolve) => worker.once("exit", resolve));
assert.equal(result.isSea, true);
assert.equal(result.config, '{{"enabled":true}}');
assert.deepEqual(result.keys, ["config.json", "raw.bin"]);
"#
    );
    let mut runtime = Runtime::with_options(
        RuntimeOptions::new()
            .with_worker_host(true)
            .with_sea_assets(assets),
    )
    .unwrap();
    runtime
        .run_source("node_sea_worker_lite_test.mjs", &source)
        .expect("node:sea inside a Lite worker");
}

#[cfg(all(feature = "node-compat", not(feature = "node-ffi")))]
#[test]
fn lite_without_node_ffi_rejects_the_module() {
    run(r#"
import assert from "node:assert/strict";
assert.equal(Vael.getBuiltInModule("node:ffi"), undefined);
let loaded = false;
try {
    await import("node:ffi");
    loaded = true;
} catch {}
assert.equal(loaded, false);
"#)
    .unwrap();
}
