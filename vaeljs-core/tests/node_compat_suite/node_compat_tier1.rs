//! Comprehensive V8 integration tests for M7 Wave 2b — all 25 `node:*` modules,
//! shipped module upgrades, Tokio-backed timers/watchers/async ops, handle table
//! caps, `SharedArrayBuffer` rejection, and zero ambient `globalThis` leakage.

use std::fs;
use std::time::Instant;

use vaeljs_core::{Runtime, RuntimeOptions};

fn run(source: &str) -> Result<Option<i32>, vaeljs_core::Error> {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.js");
    fs::write(&file, source).expect("write source");
    let mut runtime = Runtime::with_options(RuntimeOptions::new()).expect("runtime");
    runtime.run_file(&file)?;
    Ok(runtime.exit_code())
}

#[test]
fn v8_node_modules_share_the_vael_registry_without_global_leakage() {
    run(r#"
import process from "node:process";
const ALL_25 = [
    "node:assert",
    "node:assert/strict",
    "node:buffer",
    "node:child_process",
    "node:crypto",
    "node:events",
    "node:fs",
    "node:fs/promises",
    "node:os",
    "node:path",
    "node:path/posix",
    "node:path/win32",
    "node:process",
    "node:querystring",
    "node:stream",
    "node:stream/consumers",
    "node:stream/promises",
    "node:stream/web",
    "node:string_decoder",
    "node:timers",
    "node:timers/promises",
    "node:url",
    "node:util",
    "node:util/types",
    "node:zlib",
];

// 1. Node-only globals stay absent by default while default Web globals are present.
for (const name of [
    "global",
    "process",
    "Buffer",
    "setImmediate",
    "clearImmediate",
    "Deno",
]) {
    if (globalThis[name] !== undefined) {
        throw new Error(`globalThis.${name} leaked by default: ${typeof globalThis[name]}`);
    }
}
for (const name of [
    "URL",
    "URLSearchParams",
    "setTimeout",
    "clearTimeout",
    "setInterval",
    "clearInterval",
    "ReadableStream",
    "WritableStream",
    "TransformStream",
    "TextEncoder",
    "TextDecoder",
    "crypto",
    "Crypto",
    "SubtleCrypto",
    "CryptoKey",
    "atob",
    "btoa",
    "Blob",
    "File",
    "FormData",
    "Headers",
    "Request",
    "Response",
    "fetch",
]) {
    if (globalThis[name] === undefined) {
        throw new Error(`globalThis.${name} missing by default`);
    }
}

// 2. The Vael registry shares the canonical Node singletons, but never bare names.
const vaelList = Vael.getBuiltInModulesList();
if (Vael.getBuiltInModule("fs") !== undefined || vaelList.includes("fs")) {
    throw new Error("Vael accepted a bare name");
}
for (const spec of ALL_25) {
    if (!vaelList.includes(spec)) throw new Error(`missing registry entry ${spec}`);
}
for (const spec of vaelList.filter((s) => s.startsWith("node:"))) {
    const module = Vael.getBuiltInModule(spec);
    const ns = await import(spec);
    if (module === undefined || module !== process.getBuiltinModule(spec) || module !== ns.default) {
        throw new Error(`registry singleton mismatch for ${spec}`);
    }
}
"#)
    .expect("all listed node:* modules share identity");
}

#[test]
fn v8_tier1_events_util_assert_querystring_string_decoder_buffer_os_path_process() {
    run(r#"
import assert from "node:assert";
import assertStrict from "node:assert/strict";
import { EventEmitter, once, on, getEventListeners, setMaxListeners, addAbortListener, listenerCount } from "node:events";
import util from "node:util";
import * as utilTypes from "node:util/types";
import qs from "node:querystring";
import { StringDecoder } from "node:string_decoder";
import { Buffer, Blob, atob, btoa, isUtf8, isAscii } from "node:buffer";
import os from "node:os";
import path from "node:path";
import process from "node:process";

function makeMockAbortController() {
    const listeners = [];
    const signal = {
        aborted: false,
        reason: undefined,
        addEventListener(ev, fn) {
            if (ev === "abort") listeners.push(fn);
        },
        removeEventListener(ev, fn) {
            if (ev !== "abort") return;
            const idx = listeners.indexOf(fn);
            if (idx !== -1) listeners.splice(idx, 1);
        },
    };
    return {
        signal,
        abort(reason) {
            if (signal.aborted) return;
            signal.aborted = true;
            signal.reason = reason;
            for (const fn of listeners.slice()) fn({ type: "abort", target: signal });
        },
    };
}

// events
const ee = new EventEmitter();
setMaxListeners(15, ee);
let seen = 0;
ee.on("ping", (x) => { seen += x; });
ee.emit("ping", 4);
assert.strictEqual(seen, 4);
assert.strictEqual(listenerCount(ee, "ping"), 1);
assert.strictEqual(getEventListeners(ee, "ping").length, 1);

const ac = makeMockAbortController();
let aborted = false;
const disp = addAbortListener(ac.signal, () => { aborted = true; });
ac.abort();
assert.strictEqual(aborted, true);
disp[Symbol.dispose]();

const pOnce = once(ee, "ready");
ee.emit("ready", "ok", 2);
assert.deepStrictEqual(await pOnce, ["ok", 2]);

// async iterator `on`
const it = on(ee, "item");
ee.emit("item", 10);
ee.emit("item", 20);
assert.deepStrictEqual((await it.next()).value, [10]);
assert.deepStrictEqual((await it.next()).value, [20]);
await it.return();

// util & util/types
assert.strictEqual(util.format("hi %s #%d", "vael", 7), "hi vael #7");
assert.strictEqual(util.stripVTControlCharacters("\x1b[31mred\x1b[0m"), "red");
assert.strictEqual(util.isDeepStrictEqual({ a: [1, 2n] }, { a: [1, 2n] }), true);
assert.strictEqual(util.isDeepStrictEqual({ a: 1 }, { a: "1" }), false);

const { values, positionals } = util.parseArgs({
    args: ["--flag", "--name=vael", "pos1"],
    options: { flag: { type: "boolean" }, name: { type: "string" } },
    allowPositionals: true,
});
assert.strictEqual(values.flag, true);
assert.strictEqual(values.name, "vael");
assert.deepStrictEqual(positionals, ["pos1"]);

const enc = new util.TextEncoder();
const dec = new util.TextDecoder("utf-8", { fatal: true });
assert.strictEqual(dec.decode(enc.encode("vaeljs 🚀")), "vaeljs 🚀");

const proxy = new Proxy({}, {});
assert.strictEqual(utilTypes.isProxy(proxy), true);
assert.strictEqual(utilTypes.isProxy({}), false);
assert.strictEqual(utilTypes.isUint8Array(new Uint8Array(2)), true);
assert.strictEqual(utilTypes.isDate(new Date()), true);
assert.strictEqual(utilTypes.isRegExp(/abc/), true);
assert.strictEqual(utilTypes.isPromise(Promise.resolve(1)), true);
assert.strictEqual(utilTypes.isSharedArrayBuffer(new SharedArrayBuffer(4)), true);

const cbFn = (x, cb) => cb(null, x * 2);
const pFn = util.promisify(cbFn);
assert.strictEqual(await pFn(21), 42);
const backToCb = util.callbackify(async (x) => x + 1);
await new Promise((res, rej) => backToCb(41, (err, v) => (err ? rej(err) : (assert.strictEqual(v, 42), res()))));

// assert & assert/strict
assert.equal(1, "1");
assert.throws(() => assertStrict.equal(1, "1"), assert.AssertionError);
await assert.rejects(async () => { throw new TypeError("bad"); }, TypeError);

// querystring
const parsedQs = qs.parse("a=1&b=hello%20world&a=2");
assert.deepStrictEqual(parsedQs.a, ["1", "2"]);
assert.strictEqual(parsedQs.b, "hello world");
assert.strictEqual(qs.stringify({ a: "1", b: "hi there" }), "a=1&b=hi%20there");
assert.strictEqual(qs.unescape(qs.escape("a+b=c")), "a+b=c");

// string_decoder
const sd = new StringDecoder("utf8");
const rocket = Buffer.from("🚀");
assert.strictEqual(sd.write(rocket.subarray(0, 2)), "");
assert.strictEqual(sd.write(rocket.subarray(2)), "🚀");
assert.strictEqual(sd.end(), "");

// buffer utf16le, Blob, atob/btoa, isUtf8/isAscii, numeric read/write
const u16 = Buffer.from("Aé🚀", "utf16le");
assert.strictEqual(Buffer.byteLength("Aé🚀", "utf16le"), 8);
assert.strictEqual(u16.toString("utf16le"), "Aé🚀");
assert.strictEqual(isUtf8(Buffer.from("valid utf8 🚀")), true);
assert.strictEqual(isUtf8(Uint8Array.from([0xff, 0xfe])), false);
assert.strictEqual(isAscii(Buffer.from("ascii123")), true);
assert.strictEqual(isAscii(Buffer.from("é")), false);
assert.strictEqual(atob(btoa("hello")), "hello");
const blob = new Blob(["abc", Buffer.from("def")]);
assert.strictEqual(await blob.text(), "abcdef");
const numBuf = Buffer.alloc(8);
numBuf.writeUInt32BE(0x12345678, 0);
assert.strictEqual(numBuf.readUInt32BE(0), 0x12345678);

// os & path upgrades
assert.ok(os.availableParallelism() >= 1);
assert.strictEqual(typeof os.release(), "string");
assert.ok(os.release().length > 0);
assert.ok(os.devNull === "/dev/null" || os.devNull === "\\\\.\\nul");
assert.strictEqual(typeof os.constants.errno.ENOENT, "number");
assert.strictEqual(path.posix.matchesGlob("src/main.ts", "src/*.ts"), true);
assert.strictEqual(path.posix.matchesGlob("src/a/b.ts", "src/**/*.ts"), true);
assert.strictEqual(path.posix.matchesGlob("src/main.js", "src/*.ts"), false);
assert.strictEqual(path.win32.toNamespacedPath("C:\\foo\\bar"), "\\\\?\\C:\\foo\\bar");
assert.strictEqual(path.posix.toNamespacedPath("/a/b"), "/a/b");

// process upgrades
assert.ok(process.argv0.length > 0);
assert.ok(process.execPath.length > 0);
assert.ok(Array.isArray(process.execArgv));
assert.strictEqual(process.stdin.fd, 0);
assert.strictEqual(process.stdout.fd, 1);
assert.strictEqual(process.stderr.fd, 2);
assert.strictEqual(typeof process.stdout.isTTY, "boolean");
assert.ok(process.uptime() >= 0);

const order = [];
process.nextTick(() => order.push("tick"));
let procEv = "";
process.once("custom-ev", (v) => { procEv = v; });
process.emit("custom-ev", "ok");
assert.strictEqual(procEv, "ok");
await Promise.resolve();
assert.deepStrictEqual(order, ["tick"]);
"#)
    .expect("Tier 1 pure JS & upgraded modules work");
}

#[test]
fn v8_tier1_timers_and_unref_exit_promptly() {
    let start = Instant::now();
    run(r#"
import assert from "node:assert/strict";
import timers, {
    setTimeout,
    clearTimeout,
    setInterval,
    clearInterval,
    setImmediate,
    clearImmediate,
} from "node:timers";
import timersPromises, {
    setTimeout as pTimeout,
    setInterval as pInterval,
    setImmediate as pImmediate,
    scheduler,
} from "node:timers/promises";

function makeMockAbortController() {
    const listeners = [];
    const signal = {
        aborted: false,
        reason: undefined,
        addEventListener(ev, fn) {
            if (ev === "abort") listeners.push(fn);
        },
        removeEventListener(ev, fn) {
            if (ev !== "abort") return;
            const idx = listeners.indexOf(fn);
            if (idx !== -1) listeners.splice(idx, 1);
        },
    };
    return {
        signal,
        abort(reason) {
            if (signal.aborted) return;
            signal.aborted = true;
            signal.reason = reason;
            for (const fn of listeners.slice()) fn({ type: "abort", target: signal });
        },
    };
}

assert.strictEqual(timers.promises, timersPromises);

const order = [];
const cancelled = setTimeout(() => {
    throw new Error("cancelled timeout must not fire");
}, 60_000);
clearTimeout(cancelled);

const cancelledImm = setImmediate(() => {
    throw new Error("cancelled immediate must not fire");
});
clearImmediate(cancelledImm);

// An unref'd long timer must NOT keep the event loop alive!
const unrefed = setTimeout(() => {
    throw new Error("unref'd 60s timer should not block exit");
}, 60_000);
assert.strictEqual(unrefed.hasRef(), true);
unrefed.unref();
assert.strictEqual(unrefed.hasRef(), false);

await new Promise((resolve) => {
    setImmediate(() => {
        order.push("immediate");
        resolve();
    });
});
assert.deepStrictEqual(order, ["immediate"]);

let ticks = 0;
await new Promise((resolve) => {
    const iv = setInterval(() => {
        ticks++;
        if (ticks >= 2) {
            clearInterval(iv);
            resolve();
        }
    }, 5);
});
assert.strictEqual(ticks, 2);

const val = await pTimeout(5, "done");
assert.strictEqual(val, "done");
assert.strictEqual(await pImmediate("imm"), "imm");
await scheduler.wait(5);
await scheduler.yield();

const ac = makeMockAbortController();
let aborted = false;
const abortedP = pTimeout(60_000, "x", { signal: ac.signal }).catch((err) => {
    aborted = err.name === "AbortError";
});
ac.abort();
await abortedP;
assert.strictEqual(aborted, true);

// timers/promises setInterval with AbortController
const ivAc = makeMockAbortController();
let ivCount = 0;
try {
    for await (const v of pInterval(5, "tick", { signal: ivAc.signal })) {
        assert.strictEqual(v, "tick");
        ivCount++;
        if (ivCount === 2) ivAc.abort();
    }
} catch (err) {
    assert.strictEqual(err.name, "AbortError");
}
assert.strictEqual(ivCount, 2);
"#)
    .expect("timers work and unref/cancel exit promptly");
    assert!(
        start.elapsed().as_secs() < 5,
        "timers test took too long ({:?}), likely hung on cancelled/unref'd timer",
        start.elapsed()
    );
}

#[test]
fn v8_tier1_stream_and_zlib_sync_async_streams() {
    run(r#"
import assert from "node:assert/strict";
import { Readable, Writable, PassThrough } from "node:stream";
import { pipeline } from "node:stream/promises";
import { ReadableStream, TransformStream } from "node:stream/web";
import consumers from "node:stream/consumers";
import { TextEncoder, TextDecoder } from "node:util";
import zlib from "node:zlib";
import { Buffer } from "node:buffer";

const payload = Buffer.from("vaeljs-zlib-stream-payload-".repeat(20));

// Sync zlib + crc32 KAT
assert.strictEqual(zlib.crc32("123456789"), 0xcbf43926);
const gz = zlib.gzipSync(payload);
assert.deepStrictEqual(zlib.gunzipSync(gz), payload);
assert.deepStrictEqual(zlib.unzipSync(gz), payload);

const df = zlib.deflateSync(payload, { level: 9 });
assert.deepStrictEqual(zlib.inflateSync(df), payload);
assert.deepStrictEqual(zlib.unzipSync(df), payload);

const raw = zlib.deflateRawSync(payload);
assert.deepStrictEqual(zlib.inflateRawSync(raw), payload);

// Async callback zlib
const gzAsync = await new Promise((res, rej) => zlib.gzip(payload, (e, out) => (e ? rej(e) : res(out))));
const ungzAsync = await new Promise((res, rej) => zlib.gunzip(gzAsync, (e, out) => (e ? rej(e) : res(out))));
assert.deepStrictEqual(ungzAsync, payload);

// Streaming zlib + stream/promises pipeline + consumers
const chunks = [];
const sink = new Writable({
    write(chunk, _enc, cb) {
        chunks.push(chunk);
        cb();
    },
});
await pipeline(
    Readable.from([payload.subarray(0, 100), payload.subarray(100)]),
    zlib.createGzip({ autoDestroy: false }),
    zlib.createGunzip({ autoDestroy: false }),
    new PassThrough({ autoDestroy: false }),
    sink,
);
assert.deepStrictEqual(Buffer.concat(chunks), payload);

// stream/consumers
assert.strictEqual(await consumers.text(Readable.from(["hello stream"])), "hello stream");
assert.deepStrictEqual(await consumers.json(Readable.from(['{"ok":true}'])), { ok: true });

// stream/web
const webRs = new ReadableStream({
    start(c) {
        c.enqueue(new TextEncoder().encode("web-"));
        c.enqueue(new TextEncoder().encode("stream"));
        c.close();
    },
});
const upper = new TransformStream({
    transform(chunk, controller) {
        controller.enqueue(new TextDecoder().decode(chunk).toUpperCase());
    },
});
const reader = webRs.pipeThrough(upper).getReader();
let webOut = "";
while (true) {
    const { done, value } = await reader.read();
    if (done) break;
    webOut += value;
}
assert.strictEqual(webOut, "WEB-STREAM");

// SharedArrayBuffer inputs are snapshotted and accepted on zlib
// (audit NZLIB-04: Node accepts SAB-backed views).
const sabView = new Uint8Array(new SharedArrayBuffer(8));
assert.ok(zlib.gzipSync(sabView).length > 0);
assert.strictEqual(zlib.crc32(sabView), zlib.crc32(new Uint8Array(8)));
const sabGz = await new Promise((res, rej) => zlib.gzip(sabView, (e, out) => (e ? rej(e) : res(out))));
assert.ok(sabGz.length > 0);
"#)
    .expect("stream and zlib sync/async/stream work");
}

#[test]
fn v8_tier1_fs_fd_streams_watch_symlink_cp_and_limits() {
    let start = Instant::now();
    run(r#"
import assert from "node:assert/strict";
import fs from "node:fs";
import fsp from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { finished } from "node:stream/promises";
import { setTimeout } from "node:timers";
import { Buffer } from "node:buffer";

const root = fs.mkdtempSync(path.join(os.tmpdir(), "vaeljs-t1-fs-"));
try {
    // 1. Sync FD ops + in-place readSync
    const fdFile = path.join(root, "fd.bin");
    const fd = fs.openSync(fdFile, "w+", 0o600);
    assert.strictEqual(fs.writeSync(fd, Buffer.from("abcdef"), 0, 6, 0), 6);
    assert.strictEqual(fs.writeSync(fd, Buffer.from("XY"), 0, 2, 2), 2);
    fs.fsyncSync(fd);

    const outBuf = Buffer.alloc(10, 0x2e);
    const nRead = fs.readSync(fd, outBuf, 2, 6, 0);
    assert.strictEqual(nRead, 6);
    assert.strictEqual(outBuf.subarray(2, 8).toString("utf8"), "abXYef");
    assert.strictEqual(outBuf[0], 0x2e);

    const fst = fs.fstatSync(fd);
    assert.strictEqual(fst.isFile(), true);
    assert.strictEqual(fst.isFIFO(), false);
    assert.strictEqual(fst.isSocket(), false);
    assert.strictEqual(fst.isBlockDevice(), false);
    assert.strictEqual(fst.isCharacterDevice(), false);
    assert.ok(typeof fst.mode === "number" && fst.atimeMs > 0 && fst.ctimeMs > 0);
    assert.strictEqual(typeof fst.mtimeMs, "number");
    assert.strictEqual(typeof fst.birthtimeMs, "number");

    fs.ftruncateSync(fd, 4);
    assert.strictEqual(fs.fstatSync(fd).size, 4);
    fs.closeSync(fd);

    // 2. Async FileHandle ops
    const fh = await fsp.open(fdFile, "r+");
    await fh.truncate(3);
    assert.strictEqual((await fh.stat()).size, 3);
    await fh.chmod(0o640);
    await fh.datasync();
    const fhReadBuf = Buffer.alloc(4);
    const { bytesRead } = await fh.read(fhReadBuf, 0, 4, 0);
    assert.strictEqual(bytesRead, 3);
    assert.strictEqual(fhReadBuf.subarray(0, 3).toString("utf8"), "abX");
    await fh.close();

    // 3. symlink, readlink, access, chmod, truncate, cp, readdir parentPath
    const linkPath = path.join(root, "fd.link");
    let symlinkCreated = false;
    try {
        fs.symlinkSync(fdFile, linkPath);
        symlinkCreated = true;
    } catch (err) {
        const isWinPrivilegeErr = process.platform === "win32"
            && (err.code === "EACCES" || err.code === "EPERM" || err.code === "VAEL_FS_PERMISSION_DENIED")
            && /1314|privilege/i.test(String(err));
        if (!isWinPrivilegeErr) {
            throw err;
        }
    }
    if (symlinkCreated) {
        assert.strictEqual(fs.readlinkSync(linkPath), fdFile);
        assert.strictEqual(fs.lstatSync(linkPath).isSymbolicLink(), true);
    }
    fs.accessSync(fdFile, fs.constants.R_OK | fs.constants.W_OK);
    fs.chmodSync(fdFile, 0o600);
    fs.truncateSync(fdFile, 2);
    assert.strictEqual(fs.statSync(fdFile).size, 2);

    const srcDir = path.join(root, "src");
    const destDir = path.join(root, "dest");
    fs.mkdirSync(path.join(srcDir, "nested"), { recursive: true });
    fs.writeFileSync(path.join(srcDir, "a.txt"), "A");
    fs.writeFileSync(path.join(srcDir, "nested", "b.txt"), "B");
    await fsp.cp(srcDir, destDir, { recursive: true });
    assert.strictEqual(fs.readFileSync(path.join(destDir, "nested", "b.txt"), "utf8"), "B");

    const dirents = fs.readdirSync(srcDir, { withFileTypes: true });
    assert.ok(dirents.every((d) => d.parentPath === srcDir));

    // 4. createReadStream / createWriteStream
    const streamSrc = path.join(root, "stream-src.txt");
    const streamDst = path.join(root, "stream-dst.txt");
    fs.writeFileSync(streamSrc, "0123456789");
    const rs = fs.createReadStream(streamSrc, { start: 2, end: 6 });
    const ws = fs.createWriteStream(streamDst);
    for await (const chunk of rs) {
        ws.write(chunk);
    }
    ws.end();
    await finished(ws);
    assert.strictEqual(fs.readFileSync(streamDst, "utf8"), "23456");

    // 5. fs.watch & unref
    const watchDir = path.join(root, "watched");
    fs.mkdirSync(watchDir);
    const events = [];
    let resolveWatch;
    const watchSeen = new Promise((r) => { resolveWatch = r; });
    const watcher = fs.watch(watchDir, (ev, fname) => {
        events.push({ ev, fname });
        if (ev === "rename" && fname === "new.txt") {
            resolveWatch();
        }
    });
    fs.writeFileSync(path.join(watchDir, "new.txt"), "hello");
    const watchDeadline = Date.now() + 2000;
    while (!events.some((e) => e.ev === "rename" && e.fname === "new.txt") && Date.now() < watchDeadline) {
        await Promise.race([watchSeen, new Promise((r) => setTimeout(r, 10))]);
    }
    watcher.close();
    assert.ok(events.some((e) => e.ev === "rename" && e.fname === "new.txt"));

    // Unref'd watcher must NOT keep the event loop alive!
    const bgWatcher = fs.watch(watchDir, { persistent: false }, () => {});
    assert.ok(bgWatcher);

    // 6. SharedArrayBuffer rejection on fs byte ops
    const sabView = new Uint8Array(new SharedArrayBuffer(8));
    assert.throws(() => fs.writeFileSync(path.join(root, "sab.bin"), sabView), TypeError);
    await assert.rejects(() => fsp.writeFile(path.join(root, "sab.bin"), sabView), TypeError);
    const rfd = fs.openSync(fdFile, "r");
    try {
        assert.throws(() => fs.readSync(rfd, sabView, 0, 4, 0), TypeError);
    } finally {
        fs.closeSync(rfd);
    }

    // 7. FdTable cap (MAX_OPEN_FDS = 256)
    const opened = [];
    try {
        for (let i = 0; i < 256; i++) {
            opened.push(fs.openSync(fdFile, "r"));
        }
        assert.throws(() => fs.openSync(fdFile, "r"));
    } finally {
        for (const f of opened) fs.closeSync(f);
    }
} finally {
    fs.rmSync(root, { recursive: true, force: true });
}
"#)
    .expect("Tier 1 fs fd/streams/watch/symlink/cp/limits work");
    assert!(
        start.elapsed().as_secs() < 5,
        "fs watch test took too long ({:?})",
        start.elapsed()
    );
}

#[test]
fn v8_asymmetric_crypto() {
    run(include_str!(
        "../../../tests/js/shared/node_asymmetric_crypto.mjs"
    ))
    .unwrap();
}

#[test]
fn v8_tier1_crypto_ciphers_scrypt_hkdf_random_webcrypto_and_limits() {
    run(r#"
import assert from "node:assert/strict";
import crypto from "node:crypto";
import { TextEncoder } from "node:util";
import { Buffer } from "node:buffer";

// 1. AES-256-GCM cipher & decipher
const key = crypto.randomBytes(32);
const iv12 = crypto.randomBytes(12);
const aad = Buffer.from("header-aad");
const cipher = crypto.createCipheriv("aes-256-gcm", key, iv12);
cipher.setAAD(aad);
const ct1 = cipher.update("hello ", "utf8");
const ct2 = cipher.update("gcm!", "utf8");
const ct3 = cipher.final();
const tag = cipher.getAuthTag();
const ct = Buffer.concat([ct1, ct2, ct3]);

const decipher = crypto.createDecipheriv("aes-256-gcm", key, iv12);
decipher.setAAD(aad);
decipher.setAuthTag(tag);
const pt = Buffer.concat([decipher.update(ct), decipher.final()]).toString("utf8");
assert.strictEqual(pt, "hello gcm!");

// 2. AES-256-CBC cipher & decipher + setAutoPadding(false)
const iv16 = crypto.randomBytes(16);
const cbcEnc = crypto.createCipheriv("aes-256-cbc", key, iv16);
cbcEnc.setAutoPadding(false);
const cbcCt = Buffer.concat([cbcEnc.update(Buffer.alloc(16, 0x41)), cbcEnc.final()]);
const cbcDec = crypto.createDecipheriv("aes-256-cbc", key, iv16);
cbcDec.setAutoPadding(false);
const cbcPt = Buffer.concat([cbcDec.update(cbcCt), cbcDec.final()]);
assert.deepStrictEqual(cbcPt, Buffer.alloc(16, 0x41));

// 3. scryptSync / scrypt, hkdfSync / hkdf, pbkdf2, hash, randomInt, randomFill, getHashes
const scrSync = crypto.scryptSync("pass", "salt", 32, { N: 1024, r: 8, p: 1 });
const scrAsync = await new Promise((res, rej) =>
    crypto.scrypt("pass", "salt", 32, { N: 1024, r: 8, p: 1 }, (e, d) => (e ? rej(e) : res(d))),
);
assert.deepStrictEqual(scrSync, scrAsync);

const hkSync = crypto.hkdfSync("sha256", "ikm", "salt", "info", 32);
const hkAsync = await new Promise((res, rej) =>
    crypto.hkdf("sha256", "ikm", "salt", "info", 32, (e, d) => (e ? rej(e) : res(d))),
);
assert.deepStrictEqual(new Uint8Array(hkSync), new Uint8Array(hkAsync));

const pbSync = crypto.pbkdf2Sync("pw", "salt", 100, 16, "sha256");
const pbAsync = await new Promise((res, rej) =>
    crypto.pbkdf2("pw", "salt", 100, 16, "sha256", (e, d) => (e ? rej(e) : res(d))),
);
assert.deepStrictEqual(pbSync, pbAsync);

assert.strictEqual(crypto.hash("sha256", "abc", "hex").length, 64);
assert.ok(crypto.getHashes().includes("sha256"));
const ri = crypto.randomInt(10, 20);
assert.ok(ri >= 10 && ri < 20);
const rfBuf = Buffer.alloc(16);
await new Promise((res, rej) => crypto.randomFill(rfBuf, (e, b) => (e ? rej(e) : res(b))));

// 4. WebCrypto
const wc = crypto.webcrypto;
const rand = wc.getRandomValues(new Uint8Array(16));
assert.strictEqual(rand.length, 16);
const digest = await wc.subtle.digest("SHA-256", new TextEncoder().encode("abc"));
assert.strictEqual(digest.byteLength, 32);
const hmacKey = await wc.subtle.importKey("raw", key, { name: "HMAC", hash: "SHA-256" }, false, ["sign", "verify"]);
const sig = await wc.subtle.sign("HMAC", hmacKey, new TextEncoder().encode("msg"));
assert.strictEqual(await wc.subtle.verify("HMAC", hmacKey, sig, new TextEncoder().encode("msg")), true);

// 5. SharedArrayBuffer rejection
const sabView = new Uint8Array(new SharedArrayBuffer(32));
assert.throws(() => crypto.createCipheriv("aes-256-gcm", sabView, iv12), TypeError);
assert.throws(() => crypto.scryptSync(sabView, "salt", 16), TypeError);
assert.throws(() => crypto.hkdfSync("sha256", sabView, "salt", "info", 16), TypeError);

// 6. CipherTable cap (MAX_OPEN_CIPHERS = 1024; previous finalized GCM slot was closed on final())
const openCiphers = [];
for (let i = 0; i < 1024; i++) {
    openCiphers.push(crypto.createCipheriv("aes-256-cbc", key, iv16));
}
assert.throws(() => crypto.createCipheriv("aes-256-cbc", key, iv16));
for (const c of openCiphers) {
    c.final();
}
// Finalizing CBC ciphers released slots, so creating a new one succeeds!
const extra = crypto.createCipheriv("aes-256-cbc", key, iv16);
extra.final();
"#)
    .expect("Tier 1 crypto works");
}

#[test]
fn v8_tier1_security_and_compat_regressions() {
    run(r#"
import assert from "node:assert/strict";
import crypto from "node:crypto";
import events from "node:events";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import stream, { Duplex, Readable, Writable, pipeline } from "node:stream";
import { buffer as consumeBuffer } from "node:stream/consumers";
import { ReadableStream } from "node:stream/web";
import { setTimeout as delay } from "node:timers/promises";
import { URL } from "node:url";
import { Buffer, isAscii, isUtf8 } from "node:buffer";
import { TextEncoder } from "node:util";
import zlib, { codes as zlibCodes } from "node:zlib";

// 1. Spoofed `.buffer` on SharedArrayBuffer-backed TypedArray: node:buffer
// reads the real internal slots (Node.js parity, audit NBUF-26), so the
// spoofed own property is ignored and SAB bytes decode normally. Crypto
// host ops still reject shared backing stores; zlib snapshots them
// (audit NZLIB-04).
const sab = new SharedArrayBuffer(32);
const spoofedU8 = new Uint8Array(sab);
Object.defineProperty(spoofedU8, "buffer", { value: new ArrayBuffer(0), configurable: true });
assert.strictEqual(Buffer.prototype.toString.call(spoofedU8, "hex"), "00".repeat(32));
assert.strictEqual(isUtf8(spoofedU8), true);
assert.strictEqual(isAscii(spoofedU8), true);
assert.throws(() => crypto.scryptSync(spoofedU8, "salt", 16), TypeError);
assert.throws(() => crypto.hkdfSync("sha256", spoofedU8, "salt", "info", 16), TypeError);
assert.ok(zlib.gzipSync(spoofedU8).length > 0);
assert.strictEqual(zlib.crc32(spoofedU8), zlib.crc32(new Uint8Array(32)));

const spoofedDv = new DataView(sab);
Object.defineProperty(spoofedDv, "buffer", { value: new ArrayBuffer(0), configurable: true });
assert.throws(() => crypto.createHash("sha256").update(spoofedDv), TypeError);

// 2. CipherTable slots must not leak across 1,100 sequential AES-CBC & AES-GCM encrypt/decrypt ops
const k256 = crypto.randomBytes(32);
const iv12 = crypto.randomBytes(12);
const iv16 = crypto.randomBytes(16);
for (let i = 0; i < 1100; i++) {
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
}

// 3. WebCrypto AES-GCM 128/192/256 + disallowed key.usages enforcement + 1,100 sequential ops
for (const bits of [128, 192, 256]) {
    const wcKey = await crypto.webcrypto.subtle.generateKey(
        { name: "AES-GCM", length: bits },
        false,
        ["encrypt", "decrypt"],
    );
    const pt = new TextEncoder().encode(`aes-${bits}`);
    const ct = await crypto.webcrypto.subtle.encrypt({ name: "AES-GCM", iv: iv12 }, wcKey, pt);
    const dec = await crypto.webcrypto.subtle.decrypt({ name: "AES-GCM", iv: iv12 }, wcKey, ct);
    assert.deepStrictEqual(new Uint8Array(dec), pt);
}
const encryptOnlyKey = await crypto.webcrypto.subtle.generateKey(
    { name: "AES-GCM", length: 256 },
    false,
    ["encrypt"],
);
const sampleCt = await crypto.webcrypto.subtle.encrypt(
    { name: "AES-GCM", iv: iv12 },
    encryptOnlyKey,
    new TextEncoder().encode("only"),
);
await assert.rejects(() =>
    crypto.webcrypto.subtle.decrypt({ name: "AES-GCM", iv: iv12 }, encryptOnlyKey, sampleCt),
);

const signOnlyHmac = await crypto.webcrypto.subtle.generateKey(
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
);
const hmacSig = await crypto.webcrypto.subtle.sign(
    "HMAC",
    signOnlyHmac,
    new TextEncoder().encode("payload"),
);
await assert.rejects(() =>
    crypto.webcrypto.subtle.verify("HMAC", signOnlyHmac, hmacSig, new TextEncoder().encode("payload")),
);

const loopKey = await crypto.webcrypto.subtle.importKey(
    "raw",
    k256,
    { name: "AES-GCM", length: 256 },
    false,
    ["encrypt", "decrypt"],
);
for (let i = 0; i < 1100; i++) {
    const c = await crypto.webcrypto.subtle.encrypt(
        { name: "AES-GCM", iv: iv12 },
        loopKey,
        new TextEncoder().encode("x"),
    );
    const p = await crypto.webcrypto.subtle.decrypt({ name: "AES-GCM", iv: iv12 }, loopKey, c);
    assert.strictEqual(p.byteLength, 1);
}

// 4. URL empty-host special/port guard (`sc://test:12/` stays untouched)
const u = new URL("sc://test:12/");
u.host = "";
assert.strictEqual(u.href, "sc://test:12/");

// 5. events.errorMonitor, node:zlib { codes }, Duplex.writableLength, Readable.unpipe & Readable.fromWeb
assert.strictEqual(events.errorMonitor, Symbol.for("nodejs.errorMonitor"));
assert.strictEqual(zlibCodes.Z_OK, 0);

const duplex = new Duplex({
    read() {},
    write(_chunk, _enc, cb) {
        cb();
    },
});
assert.strictEqual(typeof duplex.writableLength, "number");

const src = Readable.from(["a", "b"]);
const destChunks = [];
const dst = new Writable({
    write(chunk, _enc, cb) {
        destChunks.push(chunk.toString("utf8"));
        cb();
    },
});
src.pipe(dst);
src.unpipe(dst);
assert.strictEqual(destChunks.length, 0);

const webReadable = new ReadableStream({
    start(ctrl) {
        ctrl.enqueue(new Uint8Array([65, 66]));
        ctrl.close();
    },
});
const fromWebChunks = [];
await new Promise((resolve, reject) => {
    const r = Readable.fromWeb(webReadable);
    r.on("data", (c) => fromWebChunks.push(Buffer.from(c).toString("utf8")));
    r.on("end", resolve);
    r.on("error", reject);
});
assert.strictEqual(fromWebChunks.join(""), "AB");

// 6. Flowing multi-chunk fs.createReadStream (>64 KiB), pipeline + gzip, pre-open destroy() FD cleanup, single "close"
const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "vael-reg-"));
try {
    const largeFile = path.join(tmpDir, "large.bin");
    const gzFile = path.join(tmpDir, "large.bin.gz");
    const outFile = path.join(tmpDir, "out.bin");
    const payload = Buffer.alloc(150 * 1024, 0x6b);
    fs.writeFileSync(largeFile, payload);

    const readChunks = [];
    let closeCount = 0;
    await new Promise((resolve, reject) => {
        const rs = fs.createReadStream(largeFile, { highWaterMark: 16 * 1024 });
        rs.on("data", (chunk) => readChunks.push(chunk));
        rs.on("close", () => {
            closeCount++;
            resolve();
        });
        rs.on("error", reject);
    });
    assert.strictEqual(closeCount, 1);
    assert.ok(readChunks.length > 1);
    assert.strictEqual(Buffer.concat(readChunks).length, payload.length);

    await new Promise((resolve, reject) => {
        pipeline(
            fs.createReadStream(largeFile),
            zlib.createGzip(),
            fs.createWriteStream(gzFile),
            (err) => (err ? reject(err) : resolve()),
        );
    });
    assert.deepStrictEqual(zlib.gunzipSync(fs.readFileSync(gzFile)), payload);

    // Pre-open destroy() must not leak FDs across repeated iterations.
    for (let i = 0; i < 300; i++) {
        const rs = fs.createReadStream(largeFile);
        rs.on("error", () => {});
        rs.destroy();
        const ws = fs.createWriteStream(outFile);
        ws.on("error", () => {});
        ws.destroy();
        if ((i % 32) === 31) {
            await delay(5);
        }
    }
    await delay(30);
    const allFds = [];
    try {
        for (let i = 0; i < 256; i++) {
            allFds.push(fs.openSync(largeFile, "r"));
        }
    } finally {
        for (const fd of allFds) {
            fs.closeSync(fd);
        }
    }

    // fs.cpSync depth/cycle/special-file guards & filter preservation
    const cpDir = path.join(tmpDir, "cp-src");
    const cpDst = path.join(tmpDir, "cp-dst");
    fs.mkdirSync(path.join(cpDir, "sub"), { recursive: true });
    fs.writeFileSync(path.join(cpDir, "keep.txt"), "ok");
    fs.writeFileSync(path.join(cpDir, "skip.txt"), "no");
    fs.cpSync(cpDir, cpDst, {
        recursive: true,
        filter: (s) => !s.endsWith("skip.txt"),
    });
    assert.strictEqual(fs.readFileSync(path.join(cpDst, "keep.txt"), "utf8"), "ok");
    assert.strictEqual(fs.existsSync(path.join(cpDst, "skip.txt")), false);

    // 7. 30-iteration ReadStream asyncIterator / consumers.buffer / .on("data") stress test (> 3 * 64 KiB)
    const patternFile = path.join(tmpDir, "pattern-225280.bin");
    const expectedLen = 225_280;
    const expected = Buffer.allocUnsafe(expectedLen);
    for (let i = 0; i < expectedLen; i++) {
        expected[i] = (i * 131 + (i >> 8)) & 0xff;
    }
    fs.writeFileSync(patternFile, expected);

    for (let iter = 0; iter < 30; iter++) {
        const iterChunks = [];
        for await (const chunk of fs.createReadStream(patternFile)) {
            iterChunks.push(chunk);
        }
        const gotIter = Buffer.concat(iterChunks);
        assert.strictEqual(gotIter.length, expectedLen, `for-await iter ${iter} length`);
        assert.strictEqual(gotIter.equals(expected), true, `for-await iter ${iter} bytes`);

        const startChunks = [];
        for await (const chunk of fs.createReadStream(patternFile, { start: 0 })) {
            startChunks.push(chunk);
        }
        const gotStart = Buffer.concat(startChunks);
        assert.strictEqual(gotStart.length, expectedLen, `for-await start:0 iter ${iter} length`);
        assert.strictEqual(gotStart.equals(expected), true, `for-await start:0 iter ${iter} bytes`);

        const gotConsumer = await consumeBuffer(fs.createReadStream(patternFile, { start: 0 }));
        assert.strictEqual(gotConsumer.length, expectedLen, `consumer iter ${iter} length`);
        assert.strictEqual(gotConsumer.equals(expected), true, `consumer iter ${iter} bytes`);

        const dataChunks = [];
        await new Promise((resolve, reject) => {
            const rs = fs.createReadStream(patternFile);
            rs.on("data", (chunk) => dataChunks.push(chunk));
            rs.on("end", resolve);
            rs.on("error", reject);
        });
        const gotData = Buffer.concat(dataChunks);
        assert.strictEqual(gotData.length, expectedLen, `on-data iter ${iter} length`);
        assert.strictEqual(gotData.equals(expected), true, `on-data iter ${iter} bytes`);
    }

    // 8. Early break in `for await` must destroy ReadStream & release FDs (300 iterations > 256 MAX_OPEN_FDS)
    for (let i = 0; i < 300; i++) {
        for await (const _chunk of fs.createReadStream(patternFile)) {
            break;
        }
    }
    await delay(30);
    const verifyFd = fs.openSync(patternFile, "r");
    fs.closeSync(verifyFd);

    // 9. `end: 5` without `start` stops accurately at byte 5 inclusive ("012345")
    const endFile = path.join(tmpDir, "end-slice.txt");
    fs.writeFileSync(endFile, "0123456789abcdefghij");
    const sliced = await consumeBuffer(fs.createReadStream(endFile, { end: 5 }));
    assert.strictEqual(sliced.toString("utf8"), "012345");
} finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
}
"#)
    .expect("Tier 1 V8 security and compat regressions pass");
}

#[test]
fn v8_tier1_stream_finished_and_closed_sync() {
    run(r#"
import assert from "node:assert/strict";
import { Buffer } from "node:buffer";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { Readable, Writable } from "node:stream";
import { finished } from "node:stream/promises";
import { setTimeout } from "node:timers";

// 1. Custom Writable with async _write and _final
let writeDone = false;
let finalDone = false;
const asyncWs = new Writable({
    write(_chunk, _enc, cb) {
        setTimeout(() => {
            writeDone = true;
            cb();
        }, 20);
    },
    final(cb) {
        setTimeout(() => {
            finalDone = true;
            cb();
        }, 20);
    },
});
asyncWs.write("abc");
asyncWs.end();
await finished(asyncWs);
assert.strictEqual(writeDone, true);
assert.strictEqual(finalDone, true);
assert.strictEqual(asyncWs.writableFinished, true);
assert.strictEqual(asyncWs.closed, true);

// 2. fs.createWriteStream immediate write+end while pending === true
const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "vaeljs-t1-finished-"));
try {
    const dst = path.join(tmpDir, "immediate.txt");
    const ws = fs.createWriteStream(dst);
    assert.strictEqual(ws.pending, true);
    ws.write("23456");
    ws.end();
    await finished(ws);
    assert.strictEqual(fs.readFileSync(dst, "utf8"), "23456");
    assert.strictEqual(ws.writableFinished, true);
    assert.strictEqual(ws.closed, true);

    // Also verify ReadStream.closed syncs when EOF auto-closes
    const rs = fs.createReadStream(dst);
    const chunks = [];
    for await (const chunk of rs) {
        chunks.push(chunk);
    }
    assert.strictEqual(Buffer.concat(chunks).toString("utf8"), "23456");
    await finished(rs);
    assert.strictEqual(rs.closed, true);
} finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
}

// 3. Premature destroy() before finish/end rejects with ERR_STREAM_PREMATURE_CLOSE
const destroyedWs = new Writable({
    write(_chunk, _enc, cb) {
        setTimeout(cb, 50);
    },
});
destroyedWs.write("data");
const prematurePromise = finished(destroyedWs);
destroyedWs.destroy();
await assert.rejects(prematurePromise, (err) => err && err.code === "ERR_STREAM_PREMATURE_CLOSE");

const alreadyDestroyedWs = new Writable({
    write(_chunk, _enc, cb) {
        cb();
    },
});
alreadyDestroyedWs.destroy();
await assert.rejects(
    finished(alreadyDestroyedWs),
    (err) => err && err.code === "ERR_STREAM_PREMATURE_CLOSE",
);

// 4. autoDestroy: false Writable resolves on "finish" without hanging,
// including when writable: false is passed on an already-finished stream
let noAutoDestroyDone = false;
const noAutoDestroyWs = new Writable({
    autoDestroy: false,
    write(_chunk, _enc, cb) {
        setTimeout(() => {
            noAutoDestroyDone = true;
            cb();
        }, 15);
    },
});
noAutoDestroyWs.write("ok");
noAutoDestroyWs.end();
await finished(noAutoDestroyWs);
assert.strictEqual(noAutoDestroyDone, true);
assert.strictEqual(noAutoDestroyWs.writableFinished, true);
assert.strictEqual(noAutoDestroyWs.closed, false);
await finished(noAutoDestroyWs, { writable: false });

// 5. Prototype pollution on _closeEmitted / _writableState does not break
// Readable/Writable .closed or finished(readable)
Object.prototype._closeEmitted = true;
Object.prototype._writableState = { finished: false };
try {
    const protoR = new Readable({
        read() {
            this.push("hello");
            this.push(null);
        },
    });
    const protoW = new Writable({
        write(_chunk, _enc, cb) {
            cb();
        },
    });
    assert.strictEqual(protoR.closed, false);
    assert.strictEqual(protoW.closed, false);

    let closedEventCount = 0;
    protoR.on("close", () => {
        closedEventCount += 1;
    });
    protoR.resume();
    await finished(protoR);
    assert.strictEqual(protoR.closed, true);
    assert.strictEqual(closedEventCount, 1);

    protoW.end("bye");
    await finished(protoW);
    assert.strictEqual(protoW.closed, true);
} finally {
    delete Object.prototype._closeEmitted;
    delete Object.prototype._writableState;
}

// 6. finished(stream, { error: false }) on already-errored & closed stream
// resolves cleanly instead of rejecting with ERR_STREAM_PREMATURE_CLOSE
const errClosedWs = new Writable({
    write(_chunk, _enc, cb) {
        cb();
    },
});
errClosedWs.on("error", () => {});
errClosedWs.destroy(new Error("boom"));
await new Promise((resolve) => errClosedWs.once("close", resolve));
await finished(errClosedWs, { error: false });
"#)
    .expect("stream.finished and closed sync regressions pass");
}

#[test]
fn v8_spawn_env_stdio_and_get_builtin_module() {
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
if (getBuiltinModule("toString") !== undefined) throw new Error("toString leaked");
if (getBuiltinModule("node:async_hooks") === undefined) throw new Error("async_hooks missing on v8");

const dir = mkdtempSync(join(tmpdir(), "vaeljs-v8-spawn-"));
const file = join(dir, "ok.js");
writeFileSync(file, "import { exit } from 'node:process'; exit(0);\n");
process.env.VAELJS_V8_SPAWN = "1";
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
    .expect("v8 spawn and getBuiltinModule");
}
