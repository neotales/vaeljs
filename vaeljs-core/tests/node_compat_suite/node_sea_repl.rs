//! `node:sea` and `node:repl` integration coverage for the V8 runtime.

use vaeljs_core::{Runtime, RuntimeOptions, SeaAssets};

fn run_with_options(options: RuntimeOptions, source: &str) -> Result<(), vaeljs_core::Error> {
    let mut runtime = Runtime::with_options(options)?;
    runtime.run_source("node_sea_repl_test.mjs", source)
}

fn sea_assets() -> SeaAssets {
    let mut assets = SeaAssets::new();
    assets
        .try_insert("config.json", br#"{"enabled":true}"#.to_vec())
        .unwrap();
    assets.try_insert("raw.bin", vec![1, 2, 3, 4]).unwrap();
    assets
        .try_insert("greeting.txt", b"hello sea".to_vec())
        .unwrap();
    assets
}

#[test]
fn sea_assets_are_exposed_and_copied_defensively() {
    let source = r#"
import assert from "node:assert/strict";
import sea, {
    isSea,
    getAsset,
    getAssetAsBlob,
    getRawAsset,
    getAssetKeys,
} from "node:sea";

assert.equal(isSea(), true);
assert.equal(sea.isSea(), true);
assert.deepEqual(getAssetKeys(), ["config.json", "raw.bin", "greeting.txt"]);
assert.deepEqual(Object.keys(sea), ["isSea", "getAsset", "getRawAsset", "getAssetAsBlob", "getAssetKeys"]);

const first = getRawAsset("raw.bin");
assert.equal(Object.prototype.toString.call(first), "[object ArrayBuffer]");
assert.deepEqual(new Uint8Array(first), new Uint8Array([1, 2, 3, 4]));
new Uint8Array(first)[0] = 99;
const second = getRawAsset("raw.bin");
assert.deepEqual(new Uint8Array(second), new Uint8Array([1, 2, 3, 4]));

const copy = getAsset("raw.bin");
new Uint8Array(copy)[1] = 77;
assert.deepEqual(new Uint8Array(getAsset("raw.bin")), new Uint8Array([1, 2, 3, 4]));
assert.equal(getAsset("config.json", "utf-8"), '{"enabled":true}');
assert.equal(getAsset("greeting.txt", "utf-8"), "hello sea");

const blob = getAssetAsBlob("greeting.txt", { type: "text/plain" });
assert.equal(blob.type, "text/plain");
assert.equal(await blob.text(), "hello sea");

assert.throws(() => getAsset("missing"), (error) => {
    assert.equal(error.code, "ERR_SINGLE_EXECUTABLE_APPLICATION_ASSET_NOT_FOUND");
    assert.equal(error.message, "Cannot find asset missing for the single executable application");
    return true;
});
// NSEA-07: null options are a legal empty dictionary, and the asset
// resolves before options are read.
assert.equal(getAssetAsBlob("greeting.txt", null).type, "");
assert.throws(() => getAssetAsBlob("missing", { get type() { throw new Error("getter ran"); } }),
    (error) => error.code === "ERR_SINGLE_EXECUTABLE_APPLICATION_ASSET_NOT_FOUND");
// NSEA-09: the module object is extensible with writable bindings (Node parity).
sea.getAsset = () => "stubbed";
assert.equal(sea.getAsset(), "stubbed");
assert.equal(getAsset("greeting.txt", "utf-8"), "hello sea");
sea.getAsset = getAsset;
assert.equal(sea.getAsset, getAsset);
assert.throws(() => getRawAsset("missing"), (error) =>
    error.code === "ERR_SINGLE_EXECUTABLE_APPLICATION_ASSET_NOT_FOUND");
assert.throws(() => getAssetAsBlob("missing"), (error) =>
    error.code === "ERR_SINGLE_EXECUTABLE_APPLICATION_ASSET_NOT_FOUND");
"#;
    run_with_options(RuntimeOptions::new().with_sea_assets(sea_assets()), source)
        .expect("node:sea in SEA mode");
}

#[test]
fn sea_without_assets_reports_standard_execution() {
    let source = r#"
import assert from "node:assert/strict";
import { isSea, getAsset, getAssetAsBlob, getRawAsset, getAssetKeys } from "node:sea";

assert.equal(isSea(), false);
for (const getter of [
    () => getAsset("x"),
    () => getRawAsset("x"),
    () => getAssetAsBlob("x"),
    () => getAssetKeys(),
]) {
    assert.throws(getter, (error) => {
        assert.equal(error.name, "Error");
        assert.equal(error.code, "ERR_NOT_IN_SINGLE_EXECUTABLE_APPLICATION");
        assert.equal(error.message, "Operation cannot be invoked when not in a single-executable application");
        return true;
    });
}
assert.throws(() => getAsset(1), (error) => error.code === "ERR_INVALID_ARG_TYPE");
"#;
    run_with_options(RuntimeOptions::new(), source).expect("node:sea standard mode");
}

#[test]
fn repl_programmatic_streams_and_context_evaluation() {
    let source = r#"
import assert from "node:assert/strict";
import { PassThrough } from "node:stream";
import repl, {
    REPLServer,
    REPL_MODE_SLOPPY,
    REPL_MODE_STRICT,
    Recoverable,
    isValidSyntax,
    start,
    writer,
} from "node:repl";

assert.equal(typeof start, "function");
assert.equal(typeof writer, "function");
assert.equal(typeof writer.options, "object");
assert.equal(typeof REPLServer, "function");
assert.equal(typeof repl.builtinModules, "object");
assert.equal(REPL_MODE_SLOPPY.description, "repl-sloppy");
assert.equal(REPL_MODE_STRICT.description, "repl-strict");
assert.equal(new Recoverable(new SyntaxError("x")) instanceof SyntaxError, true);
assert.equal(isValidSyntax("1 + 1"), true);
assert.equal(isValidSyntax("if ("), false);
assert.equal(repl.builtinModules.includes("repl"), true);
assert.equal(repl.builtinModules.includes("sea"), false);
assert.equal(repl.builtinModules.includes("sqlite"), false);

async function collect(server, output, action) {
    let text = "";
    output.on("data", (chunk) => { text += chunk.toString(); });
    action();
    for (let attempt = 0; attempt < 200; attempt++) {
        if (text.includes("> ") && text.trim().endsWith(">")) break;
        await new Promise((resolve) => setTimeout(resolve, 5));
    }
    return text;
}

const input = new PassThrough();
const output = new PassThrough();
const server = start({ input, output, terminal: false, useGlobal: false });
assert.equal(server instanceof REPLServer, true);
assert.equal(server instanceof (await import("node:readline")).Interface, true);
input.write("x = 1\n");
input.write("x + 1\n");
let text = await collect(server, output, () => {});
assert.ok(text.includes("1\n"), text);
assert.ok(text.includes("2\n"), text);

const exited = new Promise((resolve) => server.once("exit", resolve));
server.close();
await exited;
"#;
    run_with_options(RuntimeOptions::new(), source).expect("node:repl basic");
}

#[test]
fn sea_accessors_are_immune_to_prototype_pollution() {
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
    assert.equal(new Uint8Array(raw)[3], 4);

    assert.equal(getAsset("greeting.txt", "utf-8"), "hello sea");

    const keys = getAssetKeys();
    assert.equal(keys.length, 3);
    assert.equal(keys[0], "config.json");
    assert.equal(keys[1], "raw.bin");
    assert.equal(keys[2], "greeting.txt");

    const blob = getAssetAsBlob("greeting.txt", { type: "text/plain" });
    assert.equal(blob.type, "text/plain");
    assert.equal(blob.size, 9);
    assert.equal(await blob.text(), "hello sea");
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
    run_with_options(RuntimeOptions::new().with_sea_assets(sea_assets()), source)
        .expect("node:sea prototype pollution immunity");
}

#[test]
fn sea_decode_is_boot_captured_before_first_import() {
    // R3 (Sec M1): `decode` is captured into `coreDeps` when the core
    // factory runs, so overwriting `TextDecoder.prototype.decode`
    // BEFORE the lazy `node:sea` group first loads (dynamic import)
    // still cannot hijack `getAsset(key, "utf-8")`.
    let source = r#"
import assert from "node:assert/strict";

const savedDecode = TextDecoder.prototype.decode;
TextDecoder.prototype.decode = () => "polluted decode";
try {
    const sea = await import("node:sea");
    assert.equal(sea.getAsset("greeting.txt", "utf-8"), "hello sea");
} finally {
    TextDecoder.prototype.decode = savedDecode;
}
"#;
    run_with_options(RuntimeOptions::new().with_sea_assets(sea_assets()), source)
        .expect("node:sea boot-captured decode");
}

#[test]
fn sea_get_asset_decodes_whatwg_single_byte_and_utf16_labels() {
    let mut assets = SeaAssets::new();
    // "héllo" in UTF-16LE, the Euro sign in windows-1252, ł in iso-8859-2.
    let mut utf16 = Vec::new();
    for unit in "héllo".encode_utf16() {
        utf16.extend_from_slice(&unit.to_le_bytes());
    }
    assets.try_insert("utf16.txt", utf16).unwrap();
    assets.try_insert("euro.txt", vec![0x80]).unwrap();
    assets.try_insert("lodz.txt", vec![0xb3]).unwrap();
    let source = r#"
import assert from "node:assert/strict";
import { getAsset } from "node:sea";

assert.equal(getAsset("utf16.txt", "utf-16le"), "héllo");
assert.equal(getAsset("utf16.txt", "utf-16"), "héllo");
assert.equal(getAsset("euro.txt", "windows-1252"), "\u20ac");
assert.equal(getAsset("euro.txt", "latin1"), "\u20ac");
assert.equal(getAsset("lodz.txt", "iso-8859-2"), "\u0142");
assert.throws(() => getAsset("euro.txt", "shift_jis"),
    (error) => error instanceof RangeError && error.code === "ERR_ENCODING_NOT_SUPPORTED");
"#;
    run_with_options(RuntimeOptions::new().with_sea_assets(assets), source)
        .expect("node:sea WHATWG encodings on V8");
}

#[test]
fn sea_assets_are_inherited_by_worker_threads() {
    let worker_source = r#"
import { parentPort } from "node:worker_threads";
import { isSea, getAsset, getAssetKeys } from "node:sea";
parentPort.postMessage({
    isSea: isSea(),
    greeting: getAsset("greeting.txt", "utf-8"),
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
assert.equal(result.greeting, "hello sea");
assert.deepEqual(result.keys, ["config.json", "raw.bin", "greeting.txt"]);
"#
    );
    run_with_options(
        RuntimeOptions::new()
            .with_worker_host(true)
            .with_sea_assets(sea_assets()),
        &source,
    )
    .expect("node:sea inside a V8 worker");
}
