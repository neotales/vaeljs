#![cfg(feature = "node-compat")]

use std::fs;
use std::path::Path;

use vaeljs_lite_core::Runtime;

fn run(source: &str) -> Result<(), vaeljs_lite_core::Error> {
    let mut rt = Runtime::new()?;
    rt.run_source("node_compat_tier1_test.js", source)
}

fn escape_js_str(path: &Path) -> String {
    path.to_str()
        .expect("UTF-8 path")
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}

#[test]
fn lite_asymmetric_crypto() {
    run(include_str!(
        "../../tests/js/shared/node_asymmetric_crypto.mjs"
    ))
    .unwrap();
}

#[test]
fn all_lite_modules_import_and_rejects_v8_only_and_globals() {
    let timers_imports = if cfg!(feature = "timers") {
        r#"
import timersMod from "node:timers";
import timersPromisesMod from "node:timers/promises";
strictEqual(typeof timersMod.setTimeout, "function");
strictEqual(typeof timersPromisesMod.setTimeout, "function");
"#
    } else {
        ""
    };
    let ffi_import = if cfg!(all(feature = "node-ffi", not(target_arch = "wasm32"))) {
        r#"all.push("node:ffi");"#
    } else {
        ""
    };
    let ffi_count = usize::from(cfg!(all(feature = "node-ffi", not(target_arch = "wasm32"))));
    let sqlite_count = usize::from(cfg!(feature = "node-sqlite"));
    // Base list below (49 modules), plus two `timers` modules, one
    // `node:sqlite` module, and one `node:ffi` module when those features
    // are enabled. `node:sea`/`node:repl` are already in the base pushes.
    let quic_count = usize::from(cfg!(all(
        feature = "node-quic",
        not(target_arch = "wasm32")
    )));
    let expected_len =
        49 + 2 * usize::from(cfg!(feature = "timers")) + sqlite_count + ffi_count + quic_count;
    let timers_dyn = if cfg!(feature = "timers") {
        r#"
all.push("node:timers", "node:timers/promises");
"#
    } else {
        r#"
for (const disabledTimer of ["node:timers", "node:timers/promises"]) {{
    let loaded = false;
    try {{
        await import(disabledTimer);
        loaded = true;
    }} catch {{}}
    strictEqual(loaded, false, `${{disabledTimer}} must be rejected without timers feature`);
}}
"#
    };
    let sqlite_dyn = if cfg!(feature = "node-sqlite") {
        r#"
all.push("node:sqlite");
"#
    } else {
        r#"
{
    let loaded = false;
    try {
        await import("node:sqlite");
        loaded = true;
    } catch {}
    strictEqual(loaded, false, "node:sqlite must be rejected without node-sqlite feature");
}
"#
    };
    let quic_import = if cfg!(feature = "node-quic") {
        "import quicMod from \"node:quic\";\nstrictEqual(typeof quicMod.connect, \"function\");"
    } else {
        ""
    };
    let quic_dyn = if cfg!(feature = "node-quic") {
        "all.push(\"node:quic\");"
    } else {
        ""
    };
    let script = format!(
        r#"
import assertDefault, {{ strictEqual }} from "node:assert";
import assertStrictDefault from "node:assert/strict";
import bufferMod from "node:buffer";
import childMod from "node:child_process";
import cryptoMod from "node:crypto";
import asyncHooksMod from "node:async_hooks";
import EventEmitter, {{ once as eventsOnce }} from "node:events";
import readlineMod from "node:readline";
import readlinePromisesMod from "node:readline/promises";
import fsMod from "node:fs";
import fsPromisesMod from "node:fs/promises";
import osMod from "node:os";
import pathMod from "node:path";
import pathPosix from "node:path/posix";
import pathWin32 from "node:path/win32";
import procMod from "node:process";
import qsMod from "node:querystring";
import Stream, {{ Readable }} from "node:stream";
import streamConsumers from "node:stream/consumers";
import streamPromises from "node:stream/promises";
import streamWeb from "node:stream/web";
import sdMod from "node:string_decoder";
{timers_imports}
import urlMod from "node:url";
import utilMod from "node:util";
import utilTypesMod from "node:util/types";
import workerThreadsMod, {{ MessageChannel as WorkerMessageChannel }} from "node:worker_threads";
import zlibMod from "node:zlib";
{quic_import}

strictEqual(typeof assertDefault, "function");
strictEqual(typeof assertStrictDefault, "function");
strictEqual(typeof bufferMod.Buffer, "function");
strictEqual(typeof childMod.spawnSync, "function");
strictEqual(typeof childMod.execFile, "function");
strictEqual(typeof fsPromisesMod.readFile, "function");
strictEqual(typeof cryptoMod.createCipheriv, "function");
strictEqual(typeof asyncHooksMod.AsyncLocalStorage, "function");
strictEqual(typeof EventEmitter, "function");
strictEqual(typeof readlineMod.createInterface, "function");
strictEqual(typeof readlinePromisesMod.createInterface, "function");
strictEqual(typeof eventsOnce, "function");
strictEqual(typeof fsMod.openSync, "function");
strictEqual(typeof osMod.availableParallelism, "function");
strictEqual(typeof pathMod.matchesGlob, "function");
strictEqual(typeof pathPosix.toNamespacedPath, "function");
strictEqual(typeof pathWin32.toNamespacedPath, "function");
strictEqual(typeof procMod.execPath, "string");
strictEqual(typeof qsMod.parse, "function");
strictEqual(typeof Stream, "function");
strictEqual(typeof Readable, "function");
strictEqual(typeof streamConsumers.text, "function");
strictEqual(typeof streamPromises.pipeline, "function");
strictEqual(typeof streamWeb.ReadableStream, "function");
strictEqual(typeof sdMod.StringDecoder, "function");
strictEqual(typeof urlMod.URL, "function");
strictEqual(typeof utilMod.inspect, "function");
strictEqual(typeof utilTypesMod.isProxy, "function");
strictEqual(typeof workerThreadsMod.MessageChannel, "function");
strictEqual(typeof WorkerMessageChannel, "function");
strictEqual(typeof zlibMod.gzipSync, "function");

// Default layer: Web globals present, Node-specific globals absent
for (const key of ["global", "process", "Buffer", "setImmediate", "clearImmediate"]) {{
    strictEqual(globalThis[key], undefined, `globalThis.${{key}} must remain undefined by default`);
}}
for (const key of ["URL", "ReadableStream", "TextEncoder", "crypto", "Crypto", "SubtleCrypto", "CryptoKey", "File", "FormData", "Headers", "Request", "Response", "fetch"]) {{
    strictEqual(globalThis[key] !== undefined, true, `globalThis.${{key}} must be present by default`);
}}

// Dynamic import of all supported Lite modules
const all = [
    "node:assert",
    "node:assert/strict",
    "node:async_hooks",
    "node:buffer",
    "node:child_process",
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
    "node:tty",
    "node:url",
    "node:util",
    "node:util/types",
    "node:vm",
    "node:zlib",
];
// Note: node:console also imports cleanly via dynamic import
all.push("node:console");
all.push("node:constants");
all.push("node:v8", "node:sys", "node:punycode", "node:test", "node:test/reporters");
{sqlite_dyn}
all.push("node:sea", "node:repl");
all.push("node:worker_threads", "node:dgram");
all.push("node:net", "node:tls", "node:dns", "node:dns/promises", "node:http", "node:https", "node:http2");
{timers_dyn}
{ffi_import}
{quic_dyn}
strictEqual(all.length, {expected_len});
for (const spec of all) {{
    const ns = await import(spec);
    const value = Vael.getBuiltInModule(spec);
    if (value === undefined || value !== ns.default || value !== procMod.getBuiltinModule(spec)) {{
        throw new Error(`registry singleton mismatch for ${{spec}}`);
    }}
}}
const listed = Vael.getBuiltInModulesList().filter((s) => s.startsWith("node:"));
strictEqual([...listed].sort().join(), [...all].sort().join());
strictEqual(Vael.getBuiltInModule("fs"), undefined);

"#
    );
    run(&script).expect("all supported modules and rejections");
}

#[test]
fn node_registry_respects_runtime_opt_out() {
    let mut runtime =
        Runtime::with_options(vaeljs_lite_core::RuntimeOptions::new().with_node_compat(false))
            .unwrap();
    runtime
        .run_source(
            "node-registry-disabled.mjs",
            r#"
            if (Vael.getBuiltInModulesList().some((s) => s.startsWith("node:"))
                || Vael.getBuiltInModule("node:fs") !== undefined) {
                throw new Error("disabled Node built-ins appeared in the registry");
            }
            "#,
        )
        .unwrap();
}

#[test]
fn tier1_events_util_assert_querystring_string_decoder() {
    run(r#"
import assert from "node:assert";
import assertStrict from "node:assert/strict";
import EventEmitter, { once, on, getEventListeners, setMaxListeners, addAbortListener, listenerCount } from "node:events";
import util, { format, inspect, promisify, callbackify, parseArgs, stripVTControlCharacters, TextEncoder, TextDecoder, isDeepStrictEqual } from "node:util";
import types from "node:util/types";
import qs from "node:querystring";
import { StringDecoder } from "node:string_decoder";

// node:events
const ee = new EventEmitter();
const seen = [];
ee.on("ping", (v) => seen.push(v));
ee.once("ping", (v) => seen.push(v * 10));
assert.strictEqual(listenerCount(ee, "ping"), 2);
assert.strictEqual(getEventListeners(ee, "ping").length, 2);
ee.emit("ping", 3);
ee.emit("ping", 4);
assert.deepStrictEqual(seen, [3, 30, 4]);
setMaxListeners(5, ee);
assert.strictEqual(ee.getMaxListeners(), 5);

queueMicrotask(() => ee.emit("done", "ok"));
const [doneVal] = await once(ee, "done");
assert.strictEqual(doneVal, "ok");

// on() async iterator + break
const iter = on(ee, "tick");
queueMicrotask(() => ee.emit("tick", 1));
const first = await iter.next();
assert.deepStrictEqual(first.value, [1]);
await iter.return();

// addAbortListener with AbortSignal-compatible object
let abortCb = null;
const signal = {
    aborted: false,
    addEventListener(name, fn) {
        if (name === "abort") abortCb = fn;
    },
    removeEventListener(name, fn) {
        if (name === "abort" && abortCb === fn) abortCb = null;
    },
};
let aborted = 0;
const disp1 = addAbortListener(signal, () => { aborted += 1; });
disp1[Symbol.dispose]();
assert.strictEqual(abortCb, null);

const disp2 = addAbortListener(signal, () => { aborted += 1; });
signal.aborted = true;
abortCb({ type: "abort" });
assert.strictEqual(aborted, 1);
disp2[Symbol.dispose]();

// node:util & node:util/types
assert.strictEqual(format("hi %s #%d %j", "vael", 7, { a: 1 }), 'hi vael #7 {"a":1}');
assert.ok(inspect({ nested: [1, 2] }).includes("nested"));
assert.strictEqual(stripVTControlCharacters("\x1b[31mred\x1b[39m"), "red");
assert.strictEqual(isDeepStrictEqual({ a: [1, 2n] }, { a: [1, 2n] }), true);
assert.strictEqual(isDeepStrictEqual({ a: 1 }, { a: "1" }), false);

const parsedArgs = parseArgs({
    args: ["--port", "8080", "-v", "entry.js"],
    options: {
        port: { type: "string", short: "p" },
        verbose: { type: "boolean", short: "v" },
    },
    allowPositionals: true,
});
assert.strictEqual(parsedArgs.values.port, "8080");
assert.strictEqual(parsedArgs.values.verbose, true);
assert.deepStrictEqual(parsedArgs.positionals, ["entry.js"]);

const pFn = promisify((x, cb) => cb(null, x + 1));
assert.strictEqual(await pFn(41), 42);
const cFn = callbackify(async (x) => x * 2);
const cRes = await new Promise((res, rej) => cFn(21, (e, v) => (e ? rej(e) : res(v))));
assert.strictEqual(cRes, 42);

const enc = new TextEncoder();
const dec = new TextDecoder("utf-8", { fatal: true });
assert.strictEqual(dec.decode(enc.encode("hello 🚀")), "hello 🚀");
assert.throws(() => dec.decode(new Uint8Array([0xff, 0xfe])));

// util.types including utilIsProxy
const target = { x: 1 };
const proxy = new Proxy(target, {});
assert.strictEqual(types.isProxy(proxy), true);
assert.strictEqual(types.isProxy(target), false);
assert.strictEqual(util.types.isProxy(proxy), true);
assert.strictEqual(types.isUint8Array(new Uint8Array(2)), true);
assert.strictEqual(types.isDate(new Date()), true);
assert.strictEqual(types.isRegExp(/abc/), true);
assert.strictEqual(types.isMap(new Map()), true);
assert.strictEqual(types.isSet(new Set()), true);
assert.strictEqual(types.isPromise(Promise.resolve()), true);

// node:assert & node:assert/strict
assert(true);
assert.equal(1, "1");
assert.throws(() => assertStrict.equal(1, "1"), assertStrict.AssertionError);
assert.throws(() => assert.strict.equal(1, "1"), assert.AssertionError);
await assert.rejects(async () => { throw new Error("boom"); }, /boom/);
await assert.doesNotReject(Promise.resolve(123));
assert.match("vaeljs-lite", /lite$/);

// node:querystring (returns null-prototype object matching Node.js)
assert.deepStrictEqual(
    qs.parse("a=1&b=two&b=three"),
    Object.assign(Object.create(null), { a: "1", b: ["two", "three"] }),
);
assert.strictEqual(qs.stringify({ a: "1", b: ["two", "three"] }), "a=1&b=two&b=three");
assert.strictEqual(qs.unescape(qs.escape("a b&c")), "a b&c");

// node:string_decoder
const sd = new StringDecoder("utf8");
const rocket = new Uint8Array([0xf0, 0x9f, 0x9a, 0x80]);
assert.strictEqual(sd.write(rocket.subarray(0, 2)), "");
assert.strictEqual(sd.write(rocket.subarray(2)), "🚀");
assert.strictEqual(sd.end(), "");
"#)
    .expect("events/util/assert/querystring/string_decoder");
}

#[test]
fn tier1_node_streams_and_zlib_sync() {
    run(r#"
import assert from "node:assert/strict";
import Stream, { Readable, Writable, Transform, PassThrough, pipeline, finished, getDefaultHighWaterMark, setDefaultHighWaterMark } from "node:stream";
import { pipeline as pipelineAsync, finished as finishedAsync } from "node:stream/promises";
import zlib from "node:zlib";

// node:stream & stream/promises
const pt = new PassThrough({ autoDestroy: false });
const upper = new Transform({
    autoDestroy: false,
    transform(chunk, _enc, cb) {
        cb(null, chunk.toString("utf8").toUpperCase());
    },
});
const outChunks = [];
const out = new Writable({
    write(chunk, _enc, cb) {
        outChunks.push(chunk.toString("utf8"));
        cb();
    },
});
const p = pipelineAsync(pt, upper, out);
pt.end("hello stream");
await p;
assert.strictEqual(outChunks.join(""), "HELLO STREAM");

// callback pipeline & finished
const src = Readable.from(["abc"]);
const chunks = [];
const dst = new Writable({
    write(chunk, _enc, cb) {
        chunks.push(chunk.toString("utf8"));
        cb();
    },
});
await new Promise((resolve, reject) => {
    pipeline(src, dst, (err) => (err ? reject(err) : resolve()));
});
assert.deepStrictEqual(chunks, ["abc"]);

const finStream = new Writable({
    write(_chunk, _enc, cb) { cb(); },
});
const finP = finishedAsync(finStream);
finStream.end("bye");
await finP;
assert.strictEqual(typeof Stream, "function");
assert.strictEqual(typeof finished, "function");
assert.strictEqual(Stream.getDefaultHighWaterMark, getDefaultHighWaterMark);
assert.strictEqual(Stream.setDefaultHighWaterMark, setDefaultHighWaterMark);
assert.strictEqual(Stream.getDefaultHighWaterMark(false), 16384);
Stream.setDefaultHighWaterMark(false, 24);
assert.strictEqual(getDefaultHighWaterMark(false), 24);
Stream.setDefaultHighWaterMark(false, 16384);

// node:zlib (sync only)
const payload = "vaeljs zlib tier 1 payload ".repeat(10);
const gz = zlib.gzipSync(payload, { level: 6 });
assert.strictEqual(zlib.gunzipSync(gz).toString("utf8"), payload);
assert.strictEqual(zlib.unzipSync(gz).toString("utf8"), payload);

const def = zlib.deflateSync(payload);
assert.strictEqual(zlib.inflateSync(def).toString("utf8"), payload);
assert.strictEqual(zlib.unzipSync(def).toString("utf8"), payload);

const raw = zlib.deflateRawSync(payload);
assert.strictEqual(zlib.inflateRawSync(raw).toString("utf8"), payload);

const infoOut = zlib.gzipSync("abc", { info: true });
assert.strictEqual(zlib.gunzipSync(infoOut.buffer).toString("utf8"), "abc");

assert.strictEqual(zlib.crc32("123456789"), 0xcbf43926);
assert.strictEqual(zlib.crc32("56789", zlib.crc32("1234")), 0xcbf43926);
assert.strictEqual(typeof zlib.constants.Z_BEST_COMPRESSION, "number");

// Async zlib and stream constructors are available on Lite
for (const asyncKey of ["gzip", "gunzip", "deflate", "inflate", "createGzip", "createGunzip"]) {
    assert.strictEqual(typeof zlib[asyncKey], "function", `zlib.${asyncKey} must be a function on Lite`);
}
"#)
    .expect("node streams and zlib sync");
}

#[test]
fn tier1_web_streams_and_consumers() {
    run(r#"
import assert from "node:assert/strict";
import { ReadableStream, WritableStream, TransformStream } from "node:stream/web";
import consumers from "node:stream/consumers";

const rJson = new ReadableStream({
    start(c) {
        c.enqueue('{"ok":');
        c.enqueue("true}");
        c.close();
    },
});
assert.deepStrictEqual(await consumers.json(rJson), { ok: true });

const webReadable = new ReadableStream({
    start(controller) {
        controller.enqueue("a");
        controller.enqueue("b");
        controller.close();
    },
});
const webTransform = new TransformStream({
    transform(chunk, controller) {
        controller.enqueue(chunk.toUpperCase());
    },
});
const collected = [];
const webWritable = new WritableStream({
    write(chunk) {
        collected.push(chunk);
    },
});
await webReadable.pipeThrough(webTransform).pipeTo(webWritable);
assert.deepStrictEqual(collected, ["A", "B"]);
"#)
    .expect("web streams and consumers");
}

#[test]
fn shipped_upgrades_buffer_path_os_process_fs_crypto_and_caps() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root_str = escape_js_str(tmp.path());

    let script = format!(
        r#"
import assert from "node:assert/strict";
import bufferMod, {{ Buffer, Blob, isUtf8, isAscii, atob, btoa }} from "node:buffer";
import path from "node:path";
import os from "node:os";
import process from "node:process";
import fs from "node:fs";
import crypto from "node:crypto";

// node:buffer utf16le + isUtf8 + isAscii + Blob + atob/btoa
const u16 = Buffer.from("Aé🚀", "utf16le");
assert.strictEqual(Buffer.byteLength("Aé🚀", "utf16le"), 8);
assert.strictEqual(u16.toString("utf16le"), "Aé🚀");
assert.strictEqual(isUtf8(Buffer.from("valid utf8 🚀")), true);
assert.strictEqual(isUtf8(new Uint8Array([0xff, 0xfe])), false);
assert.strictEqual(isAscii(Buffer.from("ascii 123")), true);
assert.strictEqual(isAscii(Buffer.from("é", "utf8")), false);
assert.strictEqual(atob(btoa("hello")), "hello");
const blob = new Blob(["hi ", "blob"]);
assert.strictEqual(await blob.text(), "hi blob");
assert.strictEqual(typeof bufferMod.constants.MAX_LENGTH, "number");

// node:path matchesGlob + toNamespacedPath
assert.strictEqual(path.posix.matchesGlob("/src/a/b.ts", "/src/**/*.ts"), true);
assert.strictEqual(path.posix.matchesGlob("/src/a/b.js", "/src/**/*.ts"), false);
assert.strictEqual(path.win32.toNamespacedPath("C:\\foo\\bar"), "\\\\?\\C:\\foo\\bar");
assert.strictEqual(path.posix.toNamespacedPath("/foo/bar"), "/foo/bar");

// node:os availableParallelism, release, devNull
assert.ok(os.availableParallelism() >= 1);
assert.strictEqual(typeof os.release(), "string");
assert.ok(os.devNull === "/dev/null" || os.devNull === "\\\\.\\nul");

// node:process extended fields
assert.ok(typeof process.argv0 === "string" && process.argv0.length > 0);
assert.ok(typeof process.execPath === "string" && process.execPath.length > 0);
assert.ok(Array.isArray(process.execArgv));
assert.strictEqual(process.stdin.fd, 0);
assert.strictEqual(process.stdout.fd, 1);
assert.strictEqual(process.stderr.fd, 2);
assert.strictEqual(typeof process.stdin.isTTY, "boolean");
assert.strictEqual(typeof process.stdout.isTTY, "boolean");
assert.strictEqual(typeof process.stderr.isTTY, "boolean");
assert.strictEqual(typeof process.uptime(), "number");
let tickRan = false;
process.nextTick(() => {{ tickRan = true; }});
await Promise.resolve();
assert.strictEqual(tickRan, true);

// node:fs async surfaces + FdTable cap (256)
assert.strictEqual(typeof fs.promises, "object");
assert.strictEqual(typeof fs.watch, "function");
assert.strictEqual(typeof fs.createReadStream, "function");
assert.strictEqual(typeof fs.createWriteStream, "function");

const root = "{root_str}";
const fdFile = path.join(root, "fd-test.bin");
const fd = fs.openSync(fdFile, "w+", 0o644);
assert.ok(fd >= 3);
const wrote = fs.writeSync(fd, Buffer.from("hello world"), 0, 11, 0);
assert.strictEqual(wrote, 11);
fs.fsyncSync(fd);
const fst = fs.fstatSync(fd);
assert.strictEqual(fst.isFile(), true);
assert.strictEqual(fst.size, 11);
assert.strictEqual(typeof fst.mode, "number");
assert.strictEqual(typeof fst.atimeMs, "number");
assert.strictEqual(typeof fst.mtimeMs, "number");
assert.strictEqual(typeof fst.ctimeMs, "number");
assert.strictEqual(typeof fst.birthtimeMs, "number");
assert.strictEqual(fst.isFIFO(), false);
assert.strictEqual(fst.isSocket(), false);
assert.strictEqual(fst.isBlockDevice(), false);
assert.strictEqual(fst.isCharacterDevice(), false);

// In-place readSync into target slice
const readBuf = Buffer.alloc(16, 0x2e); // '................'
const nRead = fs.readSync(fd, readBuf, 2, 5, 6); // read "world" into readBuf[2..7]
assert.strictEqual(nRead, 5);
assert.strictEqual(readBuf.toString("utf8", 0, 9), "..world..");

// Zero-byte readSync/writeSync edge case
assert.strictEqual(fs.readSync(fd, Buffer.alloc(0), 0, 0, 0), 0);
assert.strictEqual(fs.writeSync(fd, Buffer.alloc(0), 0, 0, 0), 0);

fs.ftruncateSync(fd, 5);
assert.strictEqual(fs.fstatSync(fd).size, 5);
fs.closeSync(fd);
assert.throws(() => fs.fstatSync(fd));

fs.truncateSync(fdFile, 3);
assert.strictEqual(fs.readFileSync(fdFile, "utf8"), "hel");
fs.accessSync(fdFile, fs.constants.R_OK | fs.constants.W_OK);
fs.chmodSync(fdFile, 0o600);

const linkPath = path.join(root, "link.bin");
let symlinkCreated = false;
try {{
    fs.symlinkSync(fdFile, linkPath);
    symlinkCreated = true;
}} catch (err) {{
    const isWinPrivilegeErr = process.platform === "win32"
        && (err.code === "EACCES" || err.code === "EPERM" || err.code === "VAEL_FS_PERMISSION_DENIED")
        && /1314|privilege/i.test(String(err));
    if (!isWinPrivilegeErr) {{
        throw err;
    }}
}}
if (symlinkCreated) {{
    assert.strictEqual(fs.readlinkSync(linkPath), fdFile);
    assert.strictEqual(Buffer.isBuffer(fs.readlinkSync(linkPath, "buffer")), true);
    assert.strictEqual(fs.lstatSync(linkPath).isSymbolicLink(), true);
}}

const cpSrc = path.join(root, "cp-src");
const cpDst = path.join(root, "cp-dst");
fs.mkdirSync(path.join(cpSrc, "nested"), {{ recursive: true }});
fs.writeFileSync(path.join(cpSrc, "nested", "a.txt"), "AAA");
fs.cpSync(cpSrc, cpDst, {{ recursive: true }});
assert.strictEqual(fs.readFileSync(path.join(cpDst, "nested", "a.txt"), "utf8"), "AAA");

const dirents = fs.readdirSync(path.join(cpDst, "nested"), {{ withFileTypes: true }});
assert.strictEqual(dirents.length, 1);
assert.strictEqual(dirents[0].name, "a.txt");
assert.strictEqual(dirents[0].parentPath, path.join(cpDst, "nested"));

// FdTable cap at 256
const openFds = [];
let fdCapHit = false;
try {{
    for (let i = 0; i < 300; i++) {{
        openFds.push(fs.openSync(fdFile, "r"));
    }}
}} catch {{
    fdCapHit = true;
}} finally {{
    for (const h of openFds) fs.closeSync(h);
}}
assert.strictEqual(openFds.length, 256);
assert.strictEqual(fdCapHit, true);

// node:crypto async surfaces + CipherTable cap (1024)
assert.strictEqual(typeof crypto.scrypt, "function");
assert.strictEqual(typeof crypto.hkdf, "function");
assert.strictEqual(typeof crypto.pbkdf2, "function");
assert.strictEqual(typeof crypto.randomFill, "function");

const key = crypto.randomBytes(32);
const ivGcm = crypto.randomBytes(12);
const aad = Buffer.from("header");
const cipher = crypto.createCipheriv("aes-256-gcm", key, ivGcm);
cipher.setAAD(aad);
const gcmPart1 = cipher.update(Buffer.from("secret "));
const gcmPart2 = cipher.update(Buffer.from("msg"));
const ct = Buffer.concat([gcmPart1, gcmPart2, cipher.final()]);
const tag = cipher.getAuthTag();
assert.strictEqual(tag.length, 16);

const decipher = crypto.createDecipheriv("aes-256-gcm", key, ivGcm);
decipher.setAAD(aad);
decipher.setAuthTag(tag);
const ptParts = decipher.update(ct);
assert.strictEqual(Buffer.concat([ptParts, decipher.final()]).toString("utf8"), "secret msg");

// AES-256-CBC with setAutoPadding
const ivCbc = crypto.randomBytes(16);
const cbcEnc = crypto.createCipheriv("aes-256-cbc", key, ivCbc);
cbcEnc.setAutoPadding(true);
const cbcPart = cbcEnc.update("cbc-data");
const cbcCt = Buffer.concat([cbcPart, cbcEnc.final()]);
const cbcDec = crypto.createDecipheriv("aes-256-cbc", key, ivCbc);
const cbcPtPart = cbcDec.update(cbcCt);
assert.strictEqual(Buffer.concat([cbcPtPart, cbcDec.final()]).toString("utf8"), "cbc-data");

// scryptSync & hkdfSync & hash & randomInt & randomFillSync
const scryptKey = crypto.scryptSync("password", "NaCl", 64, {{ N: 1024, r: 8, p: 16 }});
assert.strictEqual(scryptKey.length, 64);
assert.strictEqual(
    scryptKey.toString("hex"),
    "fdbabe1c9d3472007856e7190d01e9fe7c6ad7cbc8237830e77376634b3731622eaf30d92e22a3886ff109279d9830dac727afb94a83ee6d8360cbdfa2cc0640",
);

const hkdfAb = crypto.hkdfSync("sha256", "ikm", "salt", "info", 32);
assert.ok(hkdfAb instanceof ArrayBuffer);
assert.strictEqual(hkdfAb.byteLength, 32);

assert.strictEqual(
    crypto.hash("sha256", "abc"),
    "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
);

for (let i = 0; i < 20; i++) {{
    const r = crypto.randomInt(10, 20);
    assert.ok(Number.isInteger(r) && r >= 10 && r < 20);
}}

const fillTarget = new Uint8Array(12);
assert.strictEqual(crypto.randomFillSync(fillTarget, 2, 6), fillTarget);
assert.strictEqual(fillTarget[0], 0);
assert.strictEqual(fillTarget[1], 0);
assert.strictEqual(fillTarget[8], 0);

// webcrypto digest & AES-GCM
const webDigest = await crypto.webcrypto.subtle.digest("SHA-256", Buffer.from("abc"));
assert.strictEqual(
    Buffer.from(webDigest).toString("hex"),
    "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
);

// CipherTable cap at 1024 (finalized ciphers above already released their slots)
let openedCiphers = 0;
let cipherCapErr;
try {{
    for (let i = 0; i < 1100; i++) {{
        crypto.createCipheriv("aes-256-gcm", key, ivGcm);
        openedCiphers++;
    }}
}} catch (err) {{
    cipherCapErr = err;
}}
assert.strictEqual(openedCiphers, 1024);
assert.ok(cipherCapErr instanceof Error);
assert.strictEqual(cipherCapErr.code, "ERR_CRYPTO_TOO_MANY_OBJECTS");
"#
    );

    run(&script).expect("shipped upgrades and caps");
    assert!(fs::metadata(tmp.path()).is_ok());
}

#[test]
fn lite_tier1_security_and_compat_regressions() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let root = serde_json::to_string(&tmp.path().display().to_string()).expect("json");
    let script = format!(
        r#"
import assert from "node:assert/strict";
import crypto from "node:crypto";
import events from "node:events";
import fs from "node:fs";
import path from "node:path";
import {{ Buffer, isAscii, isUtf8 }} from "node:buffer";
import {{ TextEncoder }} from "node:util";
import zlib, {{ codes as zlibCodes }} from "node:zlib";

// 1. Spoofed `.buffer` on SharedArrayBuffer-backed TypedArray: node:buffer
// reads the real internal slots (Node.js parity, audit NBUF-26), so the
// spoofed own property is ignored and SAB bytes decode normally. Crypto,
// zlib, and fs host ops still reject shared backing stores.
const sab = new SharedArrayBuffer(32);
const spoofedU8 = new Uint8Array(sab);
Object.defineProperty(spoofedU8, "buffer", {{ value: new ArrayBuffer(0), configurable: true }});
assert.strictEqual(Buffer.prototype.toString.call(spoofedU8, "hex"), "00".repeat(32));
assert.strictEqual(isUtf8(spoofedU8), true);
assert.strictEqual(isAscii(spoofedU8), true);
assert.throws(() => crypto.scryptSync(spoofedU8, "salt", 16), TypeError);
assert.throws(() => crypto.hkdfSync("sha256", spoofedU8, "salt", "info", 16), TypeError);
assert.ok(zlib.gzipSync(spoofedU8).length > 0);
assert.strictEqual(zlib.crc32(spoofedU8), zlib.crc32(new Uint8Array(32)));

const root = {root};
const tmpFd = fs.openSync(path.join(root, "sab.bin"), "w+");
try {{
    assert.throws(() => fs.writeSync(tmpFd, spoofedU8), TypeError);
}} finally {{
    fs.closeSync(tmpFd);
}}

const spoofedDv = new DataView(sab);
Object.defineProperty(spoofedDv, "buffer", {{ value: new ArrayBuffer(0), configurable: true }});
assert.throws(() => crypto.createHash("sha256").update(spoofedDv), TypeError);

// 2. 1,100 sequential AES-CBC & AES-GCM encrypt/decrypt ops without hitting CipherTable cap
const k256 = crypto.randomBytes(32);
const iv12 = crypto.randomBytes(12);
const iv16 = crypto.randomBytes(16);
for (let i = 0; i < 1100; i++) {{
    const c = crypto.createCipheriv("aes-256-cbc", k256, iv16);
    const ct = Buffer.concat([c.update("msg"), c.final()]);
    const d = crypto.createDecipheriv("aes-256-cbc", k256, iv16);
    assert.strictEqual(Buffer.concat([d.update(ct), d.final()]).toString("utf8"), "msg");

    const gc = crypto.createCipheriv("aes-256-gcm", k256, iv12);
    const gct = Buffer.concat([gc.update("gcm"), gc.final()]);
    const tag = gc.getAuthTag();
    const gd = crypto.createDecipheriv("aes-256-gcm", k256, iv12);
    gd.setAuthTag(tag);
    assert.strictEqual(Buffer.concat([gd.update(gct), gd.final()]).toString("utf8"), "gcm");
}}

// 3. WebCrypto AES-GCM 128/192/256 + disallowed key.usages enforcement + 1,100 sequential ops
for (const bits of [128, 192, 256]) {{
    const wcKey = await crypto.webcrypto.subtle.generateKey(
        {{ name: "AES-GCM", length: bits }},
        false,
        ["encrypt", "decrypt"],
    );
    const pt = new TextEncoder().encode(`aes-${{bits}}`);
    const ct = await crypto.webcrypto.subtle.encrypt({{ name: "AES-GCM", iv: iv12 }}, wcKey, pt);
    const dec = await crypto.webcrypto.subtle.decrypt({{ name: "AES-GCM", iv: iv12 }}, wcKey, ct);
    assert.deepStrictEqual(new Uint8Array(dec), pt);
}}
const encryptOnlyKey = await crypto.webcrypto.subtle.generateKey(
    {{ name: "AES-GCM", length: 256 }},
    false,
    ["encrypt"],
);
const sampleCt = await crypto.webcrypto.subtle.encrypt(
    {{ name: "AES-GCM", iv: iv12 }},
    encryptOnlyKey,
    new TextEncoder().encode("only"),
);
await assert.rejects(() =>
    crypto.webcrypto.subtle.decrypt({{ name: "AES-GCM", iv: iv12 }}, encryptOnlyKey, sampleCt),
);

const loopKey = await crypto.webcrypto.subtle.importKey(
    "raw",
    k256,
    {{ name: "AES-GCM", length: 256 }},
    false,
    ["encrypt", "decrypt"],
);
for (let i = 0; i < 1100; i++) {{
    const c = await crypto.webcrypto.subtle.encrypt(
        {{ name: "AES-GCM", iv: iv12 }},
        loopKey,
        new TextEncoder().encode("x"),
    );
    const p = await crypto.webcrypto.subtle.decrypt({{ name: "AES-GCM", iv: iv12 }}, loopKey, c);
    assert.strictEqual(p.byteLength, 1);
}}

// 4. events.errorMonitor & node:zlib {{ codes }}
assert.strictEqual(events.errorMonitor, Symbol.for("nodejs.errorMonitor"));
assert.strictEqual(zlibCodes.Z_OK, 0);
"#
    );

    run(&script).expect("Lite security and compat regressions");
}

#[test]
fn lite_node_async_parity_surfaces() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root_str = escape_js_str(dir.path());

    let timers_block = if cfg!(feature = "timers") {
        r#"
const timers = (await import("node:timers")).default;
const timersPromises = (await import("node:timers/promises")).default;

// 1. node:timers & node:timers/promises
const timerOrder = [];
await new Promise((resolve) => {
    const cancelled = timers.setTimeout(() => timerOrder.push("cancelled"), 5);
    timers.clearTimeout(cancelled);

    timers.setImmediate(() => timerOrder.push("immediate"));
    let ticks = 0;
    const iv = timers.setInterval(() => {
        ticks++;
        timerOrder.push(`iv-${ticks}`);
        if (ticks === 2) {
            timers.clearInterval(iv);
            timers.setTimeout(() => {
                timerOrder.push("done");
                resolve();
            }, 5);
        }
    }, 5);
});
assert.ok(timerOrder.includes("immediate"));
assert.ok(!timerOrder.includes("cancelled"));
assert.ok(timerOrder.includes("iv-1"));
assert.ok(timerOrder.includes("iv-2"));
assert.strictEqual(timerOrder[timerOrder.length - 1], "done");

const tVal = await timersPromises.setTimeout(5, "tp-ok");
assert.strictEqual(tVal, "tp-ok");
const iVal = await timersPromises.setImmediate("imm-ok");
assert.strictEqual(iVal, "imm-ok");

let ivCount = 0;
for await (const tick of timersPromises.setInterval(5, "pulse")) {
    assert.strictEqual(tick, "pulse");
    ivCount++;
    if (ivCount === 2) break;
}
assert.strictEqual(ivCount, 2);
"#
    } else {
        ""
    };

    let watch_block = if cfg!(feature = "timers") {
        r#"
// fs.watch polling watcher
const watchEvents = [];
let resolveWatch;
const watchSeen = new Promise((r) => { resolveWatch = r; });
const watcher = fs.watch(subDir, (eventType, filename) => {
    watchEvents.push({ eventType, filename });
    if (filename && filename.includes("watched.txt")) {
        resolveWatch();
    }
});
let watchTimer;
try {
    await timersPromises.setTimeout(80);
    await fsp.writeFile(path.join(subDir, "watched.txt"), "ping");
    await Promise.race([
        watchSeen,
        new Promise((r) => { watchTimer = timers.setTimeout(r, 5000); }),
    ]);
} finally {
    if (watchTimer !== undefined) {
        timers.clearTimeout(watchTimer);
    }
    watcher.close();
}
assert.ok(watchEvents.some((e) => e.filename && e.filename.includes("watched.txt")));
"#
    } else {
        ""
    };

    let script = format!(
        r#"
import assert from "node:assert/strict";
import {{ Buffer }} from "node:buffer";
import childProcess from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import fsp from "node:fs/promises";
import path from "node:path";
import process from "node:process";
import {{ pipeline }} from "node:stream/promises";
import zlib from "node:zlib";

assert.strictEqual(fs.promises, fsp);

{timers_block}

// 2. node:fs/promises + fs streams + fs.watch
const root = "{root_str}";
const subDir = path.join(root, "async-dir");
await fsp.mkdir(subDir, {{ recursive: true }});
const f1 = path.join(subDir, "alpha.txt");
const f2 = path.join(subDir, "beta.txt");
await fsp.writeFile(f1, "hello");
await fsp.appendFile(f1, " async");
assert.strictEqual(await fsp.readFile(f1, "utf8"), "hello async");

const st = await fsp.stat(f1);
assert.strictEqual(st.isFile(), true);
assert.strictEqual(st.size, 11);

await fsp.copyFile(f1, f2);
assert.strictEqual(await fsp.readFile(f2, "utf8"), "hello async");

const entries = await fsp.readdir(subDir);
assert.deepStrictEqual(entries.sort(), ["alpha.txt", "beta.txt"]);

const fh = await fsp.open(f2, "r+");
const buf = Buffer.alloc(5);
const rd = await fh.read(buf, 0, 5, 6);
assert.strictEqual(rd.bytesRead, 5);
assert.strictEqual(buf.toString("utf8"), "async");
await fh.close();

// fs.createWriteStream & fs.createReadStream
const streamFile = path.join(subDir, "streamed.txt");
await new Promise((resolve, reject) => {{
    const ws = fs.createWriteStream(streamFile);
    ws.on("finish", resolve);
    ws.on("error", reject);
    ws.write("part1-");
    ws.end("part2");
}});
const readBack = await new Promise((resolve, reject) => {{
    const chunks = [];
    const rs = fs.createReadStream(streamFile, {{ encoding: "utf8" }});
    rs.on("data", (c) => chunks.push(c));
    rs.on("end", () => resolve(chunks.join("")));
    rs.on("error", reject);
}});
assert.strictEqual(readBack, "part1-part2");

{watch_block}

// 3. node:zlib async + Transform streams
const zlibInput = "vaeljs async zlib payload ".repeat(16);
const gzBuf = await new Promise((resolve, reject) => {{
    zlib.gzip(zlibInput, (err, out) => (err ? reject(err) : resolve(out)));
}});
const ungzBuf = await new Promise((resolve, reject) => {{
    zlib.gunzip(gzBuf, (err, out) => (err ? reject(err) : resolve(out)));
}});
assert.strictEqual(ungzBuf.toString("utf8"), zlibInput);

const defBuf = await new Promise((resolve, reject) => {{
    zlib.deflate(zlibInput, (err, out) => (err ? reject(err) : resolve(out)));
}});
const infBuf = await new Promise((resolve, reject) => {{
    zlib.inflate(defBuf, (err, out) => (err ? reject(err) : resolve(out)));
}});
assert.strictEqual(infBuf.toString("utf8"), zlibInput);

const rawBuf = await new Promise((resolve, reject) => {{
    zlib.deflateRaw(zlibInput, (err, out) => (err ? reject(err) : resolve(out)));
}});
const rawOut = await new Promise((resolve, reject) => {{
    zlib.inflateRaw(rawBuf, (err, out) => (err ? reject(err) : resolve(out)));
}});
assert.strictEqual(rawOut.toString("utf8"), zlibInput);

const unzipOut = await new Promise((resolve, reject) => {{
    zlib.unzip(gzBuf, (err, out) => (err ? reject(err) : resolve(out)));
}});
assert.strictEqual(unzipOut.toString("utf8"), zlibInput);

// zlib Transform streams via stream/promises.pipeline
const gzipStream = zlib.createGzip();
const gunzipStream = zlib.createGunzip();
const streamChunks = [];
const {{ Readable, Writable }} = await import("node:stream");
await pipeline(
    Readable.from(["streamed-", "zlib-", "payload"]),
    gzipStream,
    gunzipStream,
    new Writable({{
        write(chunk, _enc, cb) {{
            streamChunks.push(chunk.toString("utf8"));
            cb();
        }},
    }}),
);
assert.strictEqual(streamChunks.join(""), "streamed-zlib-payload");

// 4. node:crypto async
const scryptDerived = await new Promise((resolve, reject) => {{
    crypto.scrypt("password", "salt", 32, {{ N: 1024, r: 8, p: 1 }}, (err, dk) =>
        err ? reject(err) : resolve(dk),
    );
}});
assert.strictEqual(scryptDerived.length, 32);
assert.strictEqual(
    scryptDerived.equals(crypto.scryptSync("password", "salt", 32, {{ N: 1024, r: 8, p: 1 }})),
    true,
);

const hkdfDerived = await new Promise((resolve, reject) => {{
    crypto.hkdf("sha256", "ikm", "salt", "info", 32, (err, dk) =>
        err ? reject(err) : resolve(Buffer.from(dk)),
    );
}});
assert.strictEqual(hkdfDerived.length, 32);
assert.strictEqual(
    hkdfDerived.equals(Buffer.from(crypto.hkdfSync("sha256", "ikm", "salt", "info", 32))),
    true,
);

const pbkdf2Derived = await new Promise((resolve, reject) => {{
    crypto.pbkdf2("secret", "salt", 1000, 32, "sha256", (err, dk) =>
        err ? reject(err) : resolve(dk),
    );
}});
assert.strictEqual(pbkdf2Derived.length, 32);
assert.strictEqual(
    pbkdf2Derived.equals(crypto.pbkdf2Sync("secret", "salt", 1000, 32, "sha256")),
    true,
);

const randTarget = Buffer.alloc(24);
const filled = await new Promise((resolve, reject) => {{
    crypto.randomFill(randTarget, (err, out) => (err ? reject(err) : resolve(out)));
}});
assert.strictEqual(filled, randTarget);
assert.strictEqual(filled.some((b) => b !== 0), true);

// 5. node:child_process.execFile (callback + Promise + Buffer/utf8)
const [cmd, args] = process.platform === "win32"
    ? ["cmd.exe", ["/C", "echo hello-execfile"]]
    : ["/bin/sh", ["-c", "printf hello-execfile"]];
const execOut = await new Promise((resolve, reject) => {{
    childProcess.execFile(cmd, args, {{ encoding: "utf8" }}, (err, stdout, stderr) => {{
        if (err) return reject(err);
        resolve({{ stdout, stderr }});
    }});
}});
assert.strictEqual(execOut.stdout.trim(), "hello-execfile");
assert.strictEqual(execOut.stderr, "");

const execBufOut = await childProcess.execFile(cmd, args);
assert.strictEqual(execBufOut.stdout.toString("utf8").trim(), "hello-execfile");

// 6. node:fs/promises error codes: ENOENT, EEXIST, EBADF
let enoentErr = null;
try {{
    await fsp.readFile(path.join(root, "does-not-exist.txt"));
}} catch (err) {{
    enoentErr = err;
}}
assert.strictEqual(enoentErr && enoentErr.code, "ENOENT");

let eexistErr = null;
try {{
    await fsp.mkdir(subDir, {{ recursive: false }});
}} catch (err) {{
    eexistErr = err;
}}
assert.strictEqual(eexistErr && eexistErr.code, "EEXIST");

const fhClosed = await fsp.open(f2, "r");
await fhClosed.close();
let ebadfErr = null;
try {{
    await fhClosed.read(Buffer.alloc(4), 0, 4, 0);
}} catch (err) {{
    ebadfErr = err;
}}
assert.strictEqual(ebadfErr && ebadfErr.code, "EBADF");
"#
    );

    run(&script).expect("Lite Node async parity surfaces");
}

#[cfg(feature = "timers")]
#[test]
fn node_timers_ref_unref_abort_signal_and_scheduler_wait() {
    use std::time::{Duration, Instant};

    let started = Instant::now();
    run(r#"
import assert from "node:assert/strict";
import timers from "node:timers";
import timersPromises, { scheduler } from "node:timers/promises";

// Unrefed long timer must NOT delay completion once active work finishes.
const unrefed = timers.setTimeout(() => {
    throw new Error("unrefed 60s timer should never fire");
}, 60_000);
assert.strictEqual(typeof unrefed.ref, "function");
assert.strictEqual(typeof unrefed.unref, "function");
unrefed.ref();
unrefed.unref();

function makeSignal() {
    const listeners = [];
    const signal = {
        aborted: false,
        addEventListener(name, cb) {
            if (name === "abort") listeners.push(cb);
        },
        removeEventListener(name, cb) {
            if (name === "abort") {
                const idx = listeners.indexOf(cb);
                if (idx >= 0) listeners.splice(idx, 1);
            }
        },
    };
    return {
        signal,
        abort() {
            if (!signal.aborted) {
                signal.aborted = true;
                for (const cb of listeners.slice()) cb({ type: "abort" });
            }
        },
    };
}

// AbortSignal on timers/promises.setTimeout rejects with AbortError.
const ac = makeSignal();
const pAbort = timersPromises.setTimeout(60_000, "never", { signal: ac.signal });
ac.abort();
let abortErr = null;
try {
    await pAbort;
} catch (err) {
    abortErr = err;
}
assert.strictEqual(abortErr && abortErr.name, "AbortError");

// scheduler.wait resolves and also respects AbortSignal.
await scheduler.wait(5);
const acSched = makeSignal();
const pSched = scheduler.wait(60_000, { signal: acSched.signal });
acSched.abort();
let schedAbortErr = null;
try {
    await pSched;
} catch (err) {
    schedAbortErr = err;
}
assert.strictEqual(schedAbortErr && schedAbortErr.name, "AbortError");
"#)
    .expect("node:timers ref/unref/AbortSignal/scheduler.wait");
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn process_exit_mid_flight_and_post_exit_session_consumed() {
    use vaeljs_lite_core::{Error, HostValue};

    let mut rt = Runtime::new().expect("runtime");
    let loaded = rt
        .load_source(
            "exit_session.js",
            r#"
import process from "node:process";
export async function exitAsync() {
    await Promise.resolve();
    process.exit(37);
    return "unreachable";
}
export function ping() {
    return "alive";
}
"#,
        )
        .expect("load exit_session.js");

    let out = rt
        .call_export(&loaded, "exitAsync", vec![])
        .expect("process.exit() in session callback returns Undefined cleanly");
    assert_eq!(out, HostValue::Undefined);
    assert_eq!(rt.exit_code(), Some(37));

    let err = rt
        .call_export(&loaded, "ping", vec![])
        .expect_err("post-exit session call must return RuntimeConsumed");
    assert!(
        matches!(err, Error::RuntimeConsumed),
        "expected RuntimeConsumed, got {err:?}"
    );
    assert_eq!(rt.exit_code(), Some(37));
}

#[test]
fn lite_spawn_env_stdio_and_get_builtin_module() {
    run(
        r#"
import { getBuiltinModule } from "node:process";
import process from "node:process";
import { spawn } from "node:child_process";
import { mkdtempSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

if (getBuiltinModule("fs") === undefined) throw new Error("fs missing");
if (getBuiltinModule("node:fs") !== getBuiltinModule("fs")) throw new Error("prefix mismatch");
if (getBuiltinModule("vm") !== (await import("node:vm")).default) throw new Error("vm should be a singleton");
if (getBuiltinModule("node:vm") !== getBuiltinModule("vm")) throw new Error("vm aliases should agree");
if (getBuiltinModule("toString") !== undefined) throw new Error("toString leaked");
if (getBuiltinModule("__proto__") !== undefined) throw new Error("proto leaked");
if (getBuiltinModule("node:async_hooks") === undefined) throw new Error("async_hooks missing on lite");
if (getBuiltinModule("node:readline") === undefined) throw new Error("readline missing on lite");
if (getBuiltinModule("node:readline/promises") === undefined) throw new Error("readline/promises missing on lite");

const dir = mkdtempSync(join(tmpdir(), "vaeljs-lite-spawn-"));
const file = join(dir, "ok.js");
writeFileSync(file, "import { exit } from 'node:process'; exit(0);\n");
try {
    let ipc;
    try { spawn(process.execPath, [file], { stdio: "ipc" }); }
    catch (err) { ipc = err; }
    if (!ipc || ipc.code !== "ERR_UNSUPPORTED") throw new Error("ipc should throw");
    const code = await new Promise((resolve, reject) => {
        const child = spawn(process.execPath, [file], { stdio: "ignore" });
        child.on("error", reject);
        child.on("exit", resolve);
    });
    if (code !== 0) throw new Error("spawn exit " + code);
} finally {
    rmSync(dir, { recursive: true, force: true });
}
"#,
    )
    .expect("lite spawn and getBuiltinModule");
}

#[path = "support/node_globals.rs"]
mod node_globals;

#[cfg(feature = "node-quic")]
fn quic_material() -> (String, String, String) {
    (
        serde_json::to_string(include_str!(
            "../../tests/js/shared/fixtures/quic/server.pem"
        ))
        .unwrap(),
        serde_json::to_string(include_str!(
            "../../tests/js/shared/fixtures/quic/server.key"
        ))
        .unwrap(),
        serde_json::to_string(include_str!("../../tests/js/shared/fixtures/quic/ca.pem")).unwrap(),
    )
}

#[cfg(feature = "node-quic")]
#[test]
fn lite_node_quic_transport_roundtrip() {
    let (cert, key, ca) = quic_material();
    let source = format!(
        r#"
import assert from "node:assert/strict";
import process from "node:process";
import * as moduleMod from "node:module";
import {{ listen, connect }} from "node:quic";

assert.equal(process.features.quic, true);
assert.equal(moduleMod.isBuiltin("node:quic"), true);
assert.equal(moduleMod.isBuiltin("quic"), false);
assert.ok(moduleMod.builtinModules.includes("node:quic"));
assert.ok(!moduleMod.builtinModules.includes("quic"));
assert.equal(process.getBuiltinModule("quic"), undefined);
let bareError = null;
try {{ await import("quic"); }} catch (error) {{ bareError = error; }}
assert.ok(bareError);

const decoder = new TextDecoder();
let resolveSession;
const sessionPromise = new Promise((resolve) => {{ resolveSession = resolve; }});
const endpoint = await listen((session) => {{
    session.on("error", () => {{}});
    session.on("stream", (stream) => {{
        stream.on("error", () => {{}});
        void (async () => {{
            for await (const chunk of stream) {{
                if (stream.direction === "uni") continue;
                await stream.write(chunk);
            }}
            if (stream.direction !== "uni") await stream.end();
        }})().catch(() => {{}});
    }});
    resolveSession(session);
}}, {{
    address: "127.0.0.1:0",
    alpn: "vael-lite-quic",
    certs: [{cert}],
    keys: [{key}],
}});
const session = await connect(endpoint.address, {{
    alpn: "vael-lite-quic",
    ca: [{ca}],
    servername: "localhost",
    cc: "reno",
}});
session.on("error", () => {{}});
await session.opened;
assert.equal(session.protocol, "vael-lite-quic");
const serverSession = await sessionPromise;
await serverSession.opened;
const stream = await session.createBidirectionalStream();
await stream.write("hello lite");
await stream.end();
let echoed = "";
for await (const chunk of stream) echoed += decoder.decode(chunk);
assert.equal(echoed, "hello lite");
const datagram = new Promise((resolve) => serverSession.once("datagram", resolve));
await session.sendDatagram(new TextEncoder().encode("datagram"));
assert.equal(decoder.decode(await datagram), "datagram");
const stats = await session.refreshStats();
assert.ok(stats.bytesSent > 0n);
await session.close();
await endpoint.close();
"#
    );
    run(&source).expect("node:quic Lite roundtrip");
}

#[cfg(not(feature = "node-quic"))]
#[test]
fn lite_node_quic_is_absent_without_the_feature() {
    let source = r#"
import assert from "node:assert/strict";
import process from "node:process";
import * as moduleMod from "node:module";
assert.equal(process.features.quic, false);
assert.equal(moduleMod.isBuiltin("node:quic"), false);
assert.equal(moduleMod.builtinModules.includes("node:quic"), false);
assert.equal(process.getBuiltinModule("node:quic"), undefined);
let error = null;
try { await import("node:quic"); } catch (caught) { error = caught; }
assert.ok(error);
"#;
    run(source).expect("node:quic absent on Lite without the feature");
}

#[cfg(feature = "virtual-fs")]
#[test]
fn lite_node_quic_is_denied_in_virtual_fs() {
    // NQUIC-14 (Sec L4): in virtual-fs mode ALL `node:*` imports are gated
    // off (`node_compat && !in_virtual_fs`), so this test must not import
    // `node:process`/`node:module` — those are denied too and would fail
    // before any quic assertion runs. It asserts only that
    // `await import("node:quic")` is rejected. The feature-flag / builtin
    // surface assertions (`process.features.quic === false`,
    // `module.isBuiltin("node:quic") === false`, builtin list exclusion)
    // live in `lite_node_quic_is_absent_without_the_feature`, which runs
    // outside virtual-fs where `node:process`/`node:module` are available.
    let source = r#"
let error = null;
try { await import("node:quic"); } catch (caught) { error = caught; }
if (error === null) throw new Error("node:quic must be denied in virtual-fs");
"#;
    let files =
        std::collections::BTreeMap::from([("/main.mjs".to_owned(), source.as_bytes().to_vec())]);
    let mut runtime =
        Runtime::with_options(vaeljs_lite_core::RuntimeOptions::new().with_virtual_fs(files))
            .expect("virtual-fs runtime");
    runtime
        .run_source("/main.mjs", source)
        .expect("node:quic denied in virtual-fs");
}

#[cfg(all(feature = "vael-env", feature = "vael-exec", unix))]
#[test]
fn lite_env_overlay_is_shared_with_process_env_exec_and_children() {
    run(r#"
import * as env from "vael:os/env";
import process from "node:process";
import { execSync } from "vael:exec";
import { spawnSync } from "node:child_process";

const KEY = "VAEL_ENV_OVERLAY_TEST_KEY";
env.set(KEY, "from-env");
if (process.env[KEY] !== "from-env") throw new Error("process.env did not see vael:os/env.set");
if (env.get(KEY) !== "from-env") throw new Error("vael:os/env did not see its own set");
if (env.expand(`\${${KEY}}`) !== "from-env") throw new Error("expand did not see the overlay store");

process.env[KEY] = "from-process";
if (env.get(KEY) !== "from-process") throw new Error("vael:os/env did not see process.env write");

const execOut = execSync("/bin/sh", ["-c", 'printf %s "$VAEL_ENV_OVERLAY_TEST_KEY"']);
if (execOut.text() !== "from-process") {
    throw new Error(`vael:exec child env mismatch: ${JSON.stringify(execOut.text())}`);
}
const child = spawnSync("/bin/sh", ["-c", 'printf %s "$VAEL_ENV_OVERLAY_TEST_KEY"'], { encoding: "utf8" });
if (child.status !== 0 || child.stdout !== "from-process") {
    throw new Error(`node:child_process env mismatch: ${JSON.stringify(child)}`);
}

env.remove(KEY);
if (process.env[KEY] !== undefined) throw new Error("process.env still has removed key");
if (env.has(KEY)) throw new Error("vael:os/env still has removed key");
const scrubbed = spawnSync("/bin/sh", ["-c", 'printf "%s" "${VAEL_ENV_OVERLAY_TEST_KEY-unset}"'], { encoding: "utf8" });
if (scrubbed.stdout !== "unset") {
    throw new Error(`removed key leaked to node:child_process child: ${JSON.stringify(scrubbed.stdout)}`);
}
const scrubbedExec = execSync("/bin/sh", ["-c", 'printf "%s" "${VAEL_ENV_OVERLAY_TEST_KEY-unset}"']);
if (scrubbedExec.text() !== "unset") {
    throw new Error(`removed key leaked to vael:exec child: ${JSON.stringify(scrubbedExec.text())}`);
}

process.env[KEY] = "temporary";
delete process.env[KEY];
if (env.has(KEY)) throw new Error("delete process.env did not remove from overlay store");
"#)
    .expect("env overlay shared");
}

#[cfg(feature = "vael-env")]
#[test]
fn lite_env_expand_bounds_recursion_depth() {
    run(r#"
import * as env from "vael:os/env";

const shallow = env.expand("${A:-${B:-fine}}", { get: () => undefined });
if (shallow !== "fine") throw new Error(`unexpected shallow expand: ${shallow}`);

const depth = 512;
const template = "${A:-".repeat(depth) + "x" + "}".repeat(depth);
let caught = null;
try {
    env.expand(template, { get: () => undefined });
} catch (err) {
    caught = err;
}
if (caught === null || caught.code !== "VAEL_ENV_SYNTAX") {
    throw new Error(`deep expand must fail with VAEL_ENV_SYNTAX, got ${caught}`);
}
"#)
    .expect("expand depth bounded");
}

#[cfg(all(feature = "node-compat", feature = "vael-fs", unix))]
#[test]
fn lite_process_identity_and_fs_stat_uid_gid() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("identity.txt");
    fs::write(&file, "x").expect("write file");
    // On macOS `/private/tmp` is owned by root:wheel (`gid=0`), so a newly
    // created file inherits gid 0 rather than `process.getgid()`. Compare
    // stat results against the file's real OS uid/gid instead of assuming
    // they equal the process identity (the uid must still match).
    let metadata = fs::metadata(&file).expect("metadata");
    let (expected_uid, expected_gid) = {
        use std::os::unix::fs::MetadataExt as _;
        (metadata.uid(), metadata.gid())
    };
    let path_lit = serde_json::to_string(file.to_str().unwrap()).unwrap();
    let source = format!(
        r#"
import process from "node:process";
import fs from "node:fs";
import fsp from "node:fs/promises";

const file = {path_lit};
const expectedUid = {expected_uid};
const expectedGid = {expected_gid};
if (process.platform === "win32") {{
    for (const name of ["getuid", "geteuid", "getgid", "getegid", "getgroups"]) {{
        if (process[name] !== undefined) throw new Error(`process.${{name}} must be undefined on Windows`);
    }}
    const st = fs.statSync(file);
    if (st.uid !== 0 || st.gid !== 0) throw new Error("Windows uid/gid must be 0");
}} else {{
    for (const name of ["getuid", "geteuid", "getgid", "getegid"]) {{
        if (typeof process[name] !== "function") throw new Error(`process.${{name}} missing`);
        const value = process[name]();
        if (!Number.isInteger(value) || value < 0) throw new Error(`process.${{name}} invalid: ${{value}}`);
    }}
    const groups = process.getgroups();
    if (!Array.isArray(groups) || !groups.every((g) => Number.isInteger(g) && g >= 0)) {{
        throw new Error(`process.getgroups invalid: ${{JSON.stringify(groups)}}`);
    }}
    if (!groups.includes(process.getegid())) {{
        throw new Error(`process.getgroups missing effective gid: ${{JSON.stringify(groups)}}`);
    }}
    const uid = process.getuid();
    const gid = process.getgid();
    if (!Number.isInteger(gid) || gid < 0) throw new Error(`process.getgid invalid: ${{gid}}`);
    if (expectedUid !== uid) throw new Error(`file uid ${{expectedUid}} !== process.getuid() ${{uid}}`);
    const st = fs.statSync(file);
    const lst = fs.lstatSync(file);
    if (st.uid !== expectedUid || st.gid !== expectedGid) throw new Error("statSync uid/gid mismatch");
    if (lst.uid !== expectedUid || lst.gid !== expectedGid) throw new Error("lstatSync uid/gid mismatch");
    for (const key of ["size", "dev", "ino", "nlink", "rdev", "blksize", "blocks", "uid", "gid"]) {{
        if (typeof st[key] !== "number" || !Number.isInteger(st[key])) {{
            throw new Error(`statSync ${{key}} is not a safe JS number: ${{typeof st[key]}}`);
        }}
    }}
    const fd = fs.openSync(file, "r");
    let fst;
    try {{ fst = fs.fstatSync(fd); }} finally {{ fs.closeSync(fd); }}
    if (fst.uid !== expectedUid || fst.gid !== expectedGid) throw new Error("fstatSync uid/gid mismatch");

    const pst = await fsp.stat(file);
    const plst = await fsp.lstat(file);
    if (pst.uid !== expectedUid || pst.gid !== expectedGid) throw new Error("fs.promises.stat uid/gid mismatch");
    if (plst.uid !== expectedUid || plst.gid !== expectedGid) throw new Error("fs.promises.lstat uid/gid mismatch");

    const cbStat = await new Promise((resolve, reject) => fs.stat(file, (e, s) => e ? reject(e) : resolve(s)));
    if (cbStat.uid !== expectedUid || cbStat.gid !== expectedGid) throw new Error("fs.stat callback uid/gid mismatch");
    const cbLstat = await new Promise((resolve, reject) => fs.lstat(file, (e, s) => e ? reject(e) : resolve(s)));
    if (cbLstat.uid !== expectedUid || cbLstat.gid !== expectedGid) throw new Error("fs.lstat callback uid/gid mismatch");
    await new Promise((resolve, reject) => {{
        const cbFd = fs.openSync(file, "r");
        fs.fstat(cbFd, (e, s) => {{
            fs.closeSync(cbFd);
            if (e) return reject(e);
            if (s.uid !== expectedUid || s.gid !== expectedGid) return reject(new Error("fs.fstat callback uid/gid mismatch"));
            resolve();
        }});
    }});
}}
"#
    );
    run(&source).expect("process identity and fs stat identity");
}

#[cfg(all(feature = "node-compat", feature = "vael-env", feature = "vael-fs"))]
#[test]
fn lite_blocked_builtins_normalizes_parent_prefix_subpaths_and_bare_resolver() {
    let dir = tempfile::tempdir().expect("temp dir");
    let main = dir.path().join("main.mjs");
    fs::write(
        &main,
        r#"
import process from "node:process";

const blocked = [
    "node:fs/promises",
    "node:stream/promises",
    "node:stream/consumers",
    "node:stream/web",
    "node:path/posix",
    "node:path/win32",
    "node:timers/promises",
    "node:dns/promises",
    "node:readline/promises",
    "node:assert/strict",
    "node:test/reporters",
    "node:util/types",
    "node:sys",
    "vael:fs/acl",
];
for (const name of blocked) {
    if (Vael.getBuiltInModule(name) !== undefined) throw new Error(`Vael registry leaked ${name}`);
    if (process.getBuiltinModule(name) !== undefined) throw new Error(`process leaked ${name}`);
    let loaded = false;
    try { await import(name); loaded = true; } catch {}
    if (loaded) throw new Error(`import leaked ${name}`);
}
for (const bare of ["path", "path/posix", "readline", "readline/promises", "fs/promises"]) {
    let loaded = false;
    try { await import(bare); loaded = true; } catch {}
    if (loaded) throw new Error(`bare specifier leaked ${bare}`);
}
const osMod = await import("os");
if (typeof (osMod.platform ?? osMod.default?.platform) !== "function") {
    throw new Error("allowed bare specifier os did not resolve");
}
"#,
    )
    .expect("write main");
    vaeljs_lite_core::Runtime::with_options(
        vaeljs_lite_core::RuntimeOptions::new()
            .with_bare_node_specifiers(true)
            .with_blocked_builtins(vec![
                "node:fs".into(),
                "node:stream".into(),
                "node:path".into(),
                "node:timers".into(),
                "node:dns".into(),
                "node:readline".into(),
                "node:assert".into(),
                "node:test".into(),
                "node:util".into(),
                "vael:fs".into(),
            ]),
    )
    .expect("runtime")
    .run_file(&main)
    .expect("blocked builtins normalized");
}

#[cfg(all(
    feature = "node-compat",
    feature = "vael-env",
    feature = "vael-exec",
    unix
))]
#[test]
fn lite_worker_env_scrubbing_applies_to_spawned_children() {
    let worker_source = r#"
import process from "node:process";
import * as env from "vael:os/env";
import { parentPort } from "node:worker_threads";
import { spawnSync } from "node:child_process";
import { execSync } from "vael:exec";

env.remove("VAEL_WORKER_SECRET_TEST");
const hasLine = (text) => text.split("\n").some((line) => line.startsWith("VAEL_WORKER_SECRET_TEST="));
const child = spawnSync("/bin/sh", ["-c", "env"], { encoding: "utf8" });
const execOut = execSync("/bin/sh", ["-c", "env"]);
parentPort.postMessage({
    processValue: process.env.VAEL_WORKER_SECRET_TEST,
    envValue: env.get("VAEL_WORKER_SECRET_TEST"),
    childHasSecret: hasLine(child.stdout),
    execHasSecret: hasLine(execOut.text()),
});
"#;
    let worker_lit = serde_json::to_string(worker_source).expect("worker source literal");
    let source = r#"
import process from "node:process";
import * as env from "vael:os/env";
import { Worker } from "node:worker_threads";

const KEY = "VAEL_WORKER_SECRET_TEST";
env.set(KEY, "topsecret");
const workerSource = __WORKER_LIT__;
const worker = new Worker(workerSource, { eval: true });
const result = await new Promise((resolve, reject) => {
    worker.once("message", resolve);
    worker.once("error", reject);
});
await new Promise((resolve) => worker.once("exit", resolve));
if (result.processValue !== undefined || result.envValue !== undefined
    || result.childHasSecret || result.execHasSecret) {
    throw new Error("worker secret leaked to child: " + JSON.stringify(result));
}
env.remove(KEY);
"#
    .replace("__WORKER_LIT__", &worker_lit);
    vaeljs_lite_core::Runtime::with_options(
        vaeljs_lite_core::RuntimeOptions::new().with_worker_host(true),
    )
    .expect("runtime")
    .run_source("worker-env-scrub.js", &source)
    .expect("worker env scrubbing applies to children");
}

#[cfg(all(
    feature = "node-compat",
    feature = "node-sqlite",
    not(target_arch = "wasm32")
))]
#[test]
fn lite_sqlite_confinement_follows_bare_and_noncanonical_fs_blocks() {
    for entry in ["fs", "node:fs", "Node:FS/"] {
        let source = format!(
            r#"
import {{ DatabaseSync }} from "node:sqlite";
import process from "node:process";
if (process.getBuiltinModule("node:fs") !== undefined) throw new Error("blocked node:fs leaked");
const db = new DatabaseSync(":memory:");
db.exec("CREATE TABLE items (id INTEGER)");
db.close();
let denied = false;
try {{ new DatabaseSync("/tmp/vaeljs-lite-blocked-sqlite-{entry}.db"); }}
catch (error) {{ denied = error.code === "ERR_INVALID_STATE"; }}
if (!denied) throw new Error("filesystem access was not confined for blocked entry");
"#
        );
        vaeljs_lite_core::Runtime::with_options(
            vaeljs_lite_core::RuntimeOptions::new().with_blocked_builtins(vec![entry.to_owned()]),
        )
        .unwrap_or_else(|error| panic!("blocked entry `{entry}`: {error}"))
        .run_source("/sqlite-confined.mjs", &source)
        .unwrap_or_else(|error| panic!("blocked entry `{entry}`: {error}"));
    }
}

#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
#[test]
fn lite_blocked_stream_subpath_hides_parent_namespace_properties() {
    vaeljs_lite_core::Runtime::with_options(
        vaeljs_lite_core::RuntimeOptions::new().with_blocked_builtins(vec![
            "node:stream/promises".to_owned(),
            "node:stream/consumers".to_owned(),
        ]),
    )
    .expect("runtime")
    .run_source(
        "/blocked-stream-subpath.mjs",
        r#"
import process from "node:process";
const stream = process.getBuiltinModule("node:stream");
if (stream === undefined) throw new Error("node:stream should load");
if (stream.promises !== undefined) throw new Error("blocked promises leaked via namespace");
if (stream.consumers !== undefined) throw new Error("blocked consumers leaked via namespace");
let loaded = false;
try { await import("node:stream/promises"); loaded = true; } catch {}
if (loaded) throw new Error("import leaked node:stream/promises");
"#,
    )
    .expect("subpath-blocked stream parent must hide blocked properties");

    vaeljs_lite_core::Runtime::with_options(
        vaeljs_lite_core::RuntimeOptions::new()
            .with_blocked_builtins(vec!["node:assert".to_owned()]),
    )
    .expect("runtime")
    .run_source(
        "/blocked-assert-strict.mjs",
        r#"
import process from "node:process";
if (process.getBuiltinModule("node:assert/strict") !== undefined) {
    throw new Error("blocked node:assert leaked strict subpath");
}
let loaded = false;
try { await import("node:assert/strict"); loaded = true; } catch {}
if (loaded) throw new Error("import leaked node:assert/strict");
"#,
    )
    .expect("parent-blocked assert must block strict subpath");
}

#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
#[test]
fn lite_blocked_builtins_normalize_case_and_trailing_slashes() {
    for entry in ["Node:FS/", "fs/", "FS//"] {
        let source = r#"
import process from "node:process";
if (process.getBuiltinModule("node:fs") !== undefined) throw new Error("blocked node:fs leaked");
if (Vael.getBuiltInModule("node:fs") !== undefined) throw new Error("Vael leaked node:fs");
let loaded = false;
try { await import("node:fs"); loaded = true; } catch {}
if (loaded) throw new Error("import leaked node:fs");
if (process.getBuiltinModule("node:path") === undefined) throw new Error("unrelated builtin blocked");
"#;
        vaeljs_lite_core::Runtime::with_options(
            vaeljs_lite_core::RuntimeOptions::new().with_blocked_builtins(vec![entry.to_owned()]),
        )
        .unwrap_or_else(|error| panic!("blocked entry `{entry}`: {error}"))
        .run_source("/blocked-normalized.mjs", source)
        .unwrap_or_else(|error| panic!("blocked entry `{entry}`: {error}"));
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn lite_web_crypto_respects_noncanonical_node_crypto_block() {
    for node_compat in [false, true] {
        for entry in ["Node:Crypto/", "NODE:CRYPTO//"] {
            let source = r#"
for (const name of ["crypto", "Crypto", "CryptoKey", "SubtleCrypto"]) {
    if (name in globalThis) throw new Error(`${name} escaped the blocklist`);
}
"#;
            vaeljs_lite_core::Runtime::with_options(
                vaeljs_lite_core::RuntimeOptions::new()
                    .with_node_compat(node_compat)
                    .with_blocked_builtins(vec![entry.to_owned()]),
            )
            .unwrap_or_else(|error| panic!("node_compat={node_compat} entry `{entry}`: {error}"))
            .run_source("/blocked-web-crypto.mjs", source)
            .unwrap_or_else(|error| panic!("node_compat={node_compat} entry `{entry}`: {error}"));
        }
    }
}

#[cfg(all(feature = "node-compat", feature = "vael-env", unix))]
#[test]
fn lite_process_env_writes_validate_keys_and_values() {
    run(r#"
import process from "node:process";
import { spawnSync } from "node:child_process";

for (const key of ["", "A=B", "A\0B"]) {
    process.env[key] = "invalid";
    if (process.env[key] !== undefined) throw new Error(`invalid key accepted: ${JSON.stringify(key)}`);
}
process.env.NUL_VALUE = "x\0y";
if (process.env.NUL_VALUE !== "x") throw new Error("NUL value not truncated like Node");
delete process.env["A=B"];

process.env.VAEL_ENV_VALID = "ok";
if (process.env.VAEL_ENV_VALID !== "ok") throw new Error("valid key rejected");
for (const key of Object.keys(process.env)) {
    if (key.length === 0 || key.includes("=") || key.includes("\0")) {
        throw new Error(`invalid key leaked into process.env: ${JSON.stringify(key)}`);
    }
}
const child = spawnSync("/bin/sh", ["-c", 'printf "%s|%s" "${VAEL_ENV_VALID-unset}" "${VAEL_ENV_INVALID-unset}"'], { encoding: "utf8" });
if (child.status !== 0 || child.stdout !== "ok|unset") {
    throw new Error(`invalid env poisoned child: ${JSON.stringify(child)}`);
}
"#)
    .expect("process.env validation");
}

#[cfg(all(feature = "node-compat", feature = "vael-env", windows))]
#[test]
fn lite_process_env_windows_keys_are_case_insensitive() {
    run(r#"
import process from "node:process";
process.env["VaelCaseKey"] = "one";
if (process.env["VAELCASEKEY"] !== "one") throw new Error("case-insensitive lookup failed");
process.env["VAELCASEKEY"] = "two";
if (process.env["VaelCaseKey"] !== "two") throw new Error("case-insensitive update failed");
delete process.env["vaelcasekey"];
if (process.env["VAELCASEKEY"] !== undefined) throw new Error("case-insensitive delete failed");
for (const key of Object.keys(process.env)) {
    if (key.toLowerCase() === "vaelcasekey") throw new Error("old casing survived delete");
}
"#)
    .expect("windows env casing");
}
