import test from "vael:test";
import vaelAssert from "vael:assert";

import eventsDefault, { EventEmitter, once, on, getEventListeners } from "node:events";
import utilDefault, {
    inspect,
    format,
    promisify,
    callbackify,
    deprecate,
    inherits,
    parseArgs,
    TextEncoder,
    TextDecoder,
    types as utilTypesFromUtil,
} from "node:util";
import utilTypesDefault, {
    isUint8Array,
    isDate,
    isRegExp,
    isPromise,
    isMap,
    isSet,
    isArrayBuffer,
} from "node:util/types";
import nodeAssert, { AssertionError } from "node:assert";
import nodeAssertStrict from "node:assert/strict";
import streamDefault, {
    Readable,
    Writable,
    Duplex,
    Transform,
    PassThrough,
    pipeline,
    finished,
} from "node:stream";
import streamPromisesDefault, {
    pipeline as pipelineAsync,
    finished as finishedAsync,
} from "node:stream/promises";
import streamWebDefault, {
    ReadableStream,
    WritableStream,
    TransformStream,
    ByteLengthQueuingStrategy,
    CountQueuingStrategy,
} from "node:stream/web";
import consumersDefault, {
    text as consumeText,
    json as consumeJson,
    buffer as consumeBuffer,
    arrayBuffer as consumeArrayBuffer,
    blob as consumeBlob,
} from "node:stream/consumers";
import stringDecoderDefault, { StringDecoder } from "node:string_decoder";
import querystringDefault, { parse as qsParse, stringify as qsStringify } from "node:querystring";
import zlibDefault, {
    gzipSync,
    gunzipSync,
    deflateSync,
    inflateSync,
    deflateRawSync,
    inflateRawSync,
    unzipSync,
    crc32,
    constants as zlibConstants,
    codes as zlibCodes,
} from "node:zlib";

import path from "node:path";
import os from "node:os";
import process from "node:process";
import fs from "node:fs";
import { Buffer, Blob, atob, btoa, isUtf8, isAscii } from "node:buffer";
import crypto from "node:crypto";

test("Node-specific globals stay off globalThis by default while Web globals exist", () => {
    const nodeOnlyGlobals = [
        "global",
        "process",
        "Buffer",
        "setImmediate",
        "clearImmediate",
    ];
    for (const key of nodeOnlyGlobals) {
        vaelAssert.strictEquals(
            globalThis[key],
            undefined,
            `globalThis.${key} must remain undefined without --node-globals`,
        );
    }
    const webGlobals = [
        "URL",
        "TextEncoder",
        "TextDecoder",
        "ReadableStream",
        "WritableStream",
        "TransformStream",
        "Blob",
        "File",
        "FormData",
        "crypto",
        "Crypto",
        "SubtleCrypto",
        "CryptoKey",
        "Headers",
        "Request",
        "Response",
        "fetch",
    ];
    for (const key of webGlobals) {
        vaelAssert.ok(
            globalThis[key] !== undefined,
            `globalThis.${key} must exist by default`,
        );
    }
});

test("node:events EventEmitter, once, on, getEventListeners", async () => {
    vaelAssert.strictEquals(eventsDefault.EventEmitter, EventEmitter);
    vaelAssert.strictEquals(eventsDefault.errorMonitor, Symbol.for("nodejs.errorMonitor"));
    vaelAssert.strictEquals(EventEmitter.errorMonitor, Symbol.for("nodejs.errorMonitor"));
    const ee = new EventEmitter();
    const seen = [];
    ee.on("data", (v) => seen.push(v));
    ee.once("data", (v) => seen.push(`once:${v}`));
    vaelAssert.strictEquals(getEventListeners(ee, "data").length, 2);

    ee.emit("data", 1);
    ee.emit("data", 2);
    vaelAssert.strictEquals(seen.join(","), "1,once:1,2");

    const oncePromise = once(ee, "ready");
    queueMicrotask(() => ee.emit("ready", "ok", 42));
    const [a, b] = await oncePromise;
    vaelAssert.strictEquals(a, "ok");
    vaelAssert.strictEquals(b, 42);

    const collected = [];
    queueMicrotask(() => {
        ee.emit("tick", "x");
        ee.emit("tick", "y");
    });
    for await (const [val] of on(ee, "tick")) {
        collected.push(val);
        if (collected.length === 2) {
            break;
        }
    }
    vaelAssert.strictEquals(collected.join(","), "x,y");
});

test("node:util, node:util/types, node:assert, node:assert/strict", async () => {
    vaelAssert.strictEquals(utilDefault.types, utilTypesDefault);
    vaelAssert.strictEquals(utilTypesFromUtil, utilTypesDefault);
    vaelAssert.strictEquals(isUint8Array(new Uint8Array([1])), true);
    vaelAssert.strictEquals(isDate(new Date()), true);
    vaelAssert.strictEquals(isRegExp(/abc/), true);
    vaelAssert.strictEquals(isPromise(Promise.resolve(1)), true);
    vaelAssert.strictEquals(isMap(new Map()), true);
    vaelAssert.strictEquals(isSet(new Set()), true);
    vaelAssert.strictEquals(isArrayBuffer(new ArrayBuffer(4)), true);

    vaelAssert.strictEquals(format("%s:%d:%j", "n", -0, { ok: true }), "n:-0:{\"ok\":true}");
    vaelAssert.ok(inspect({ a: [1, 2] }).includes("1"));

    const parsed = parseArgs({
        args: ["--verbose", "--name=vael", "target.js"],
        options: {
            verbose: { type: "boolean", short: "v" },
            name: { type: "string" },
        },
        allowPositionals: true,
    });
    vaelAssert.strictEquals(parsed.values.verbose, true);
    vaelAssert.strictEquals(parsed.values.name, "vael");
    vaelAssert.strictEquals(parsed.positionals[0], "target.js");

    const te = new TextEncoder();
    const td = new TextDecoder();
    vaelAssert.strictEquals(td.decode(te.encode("vael-utf8")), "vael-utf8");

    function Base() {}
    Base.prototype.kind = "base";
    function Child() {}
    inherits(Child, Base);
    vaelAssert.strictEquals(new Child().kind, "base");

    const addCb = (x, y, cb) => cb(null, x + y);
    const addAsync = promisify(addCb);
    vaelAssert.strictEquals(await addAsync(3, 4), 7);
    const addRoundtrip = callbackify(async (x, y) => x * y);
    const mult = await new Promise((resolve, reject) => {
        addRoundtrip(6, 7, (err, val) => (err ? reject(err) : resolve(val)));
    });
    vaelAssert.strictEquals(mult, 42);
    const dep = deprecate((v) => v + 1, "deprecated fn", "DEP0001");
    vaelAssert.strictEquals(dep(9), 10);

    nodeAssert.strictEqual(1, 1);
    nodeAssertStrict.deepEqual({ a: [1, 2] }, { a: [1, 2] });
    nodeAssert.throws(() => nodeAssertStrict.equal(1, "1"), AssertionError);
    await nodeAssert.rejects(Promise.reject(new Error("boom")), /boom/);
    nodeAssert.match("hello vael", /vael/);
});

test("node:stream, node:stream/promises, node:stream/web, node:stream/consumers", async () => {
    vaelAssert.strictEquals(streamDefault.Readable, Readable);
    vaelAssert.strictEquals(streamPromisesDefault.pipeline, pipelineAsync);
    vaelAssert.strictEquals(streamWebDefault.ReadableStream, ReadableStream);
    vaelAssert.strictEquals(consumersDefault.text, consumeText);

    const src = Readable.from(["hello ", "stream"]);
    const upper = new Transform({
        transform(chunk, _enc, cb) {
            cb(null, Buffer.from(chunk.toString("utf8").toUpperCase()));
        },
    });
    const outChunks = [];
    const sink = new Writable({
        write(chunk, _enc, cb) {
            outChunks.push(chunk.toString("utf8"));
            cb();
        },
    });
    await pipelineAsync(src, upper, sink);
    vaelAssert.strictEquals(outChunks.join(""), "HELLO STREAM");

    const pt = new PassThrough();
    const ptFinished = finishedAsync(pt);
    let ended = false;
    await new Promise((resolve, reject) => {
        pipeline(Readable.from(["a", "b"]), pt, new Writable({
            write(_c, _e, cb) {
                cb();
            },
        }), (err) => (err ? reject(err) : resolve()));
    });
    await ptFinished.then(() => {
        ended = true;
    });
    vaelAssert.strictEquals(ended, true);
    vaelAssert.strictEquals(typeof Duplex, "function");
    vaelAssert.strictEquals(typeof finished, "function");

    const makeTextStream = (s) =>
        new ReadableStream(
            {
                start(controller) {
                    controller.enqueue(new TextEncoder().encode(s));
                    controller.close();
                },
            },
            new CountQueuingStrategy({ highWaterMark: 4 }),
        );
    vaelAssert.strictEquals(await consumeText(makeTextStream("abc")), "abc");
    vaelAssert.strictEquals((await consumeJson(makeTextStream("{\"ok\":1}"))).ok, 1);
    vaelAssert.strictEquals((await consumeBuffer(makeTextStream("buf"))).toString("utf8"), "buf");
    vaelAssert.strictEquals((await consumeArrayBuffer(makeTextStream("ab"))).byteLength, 2);
    vaelAssert.strictEquals(await (await consumeBlob(makeTextStream("blob"))).text(), "blob");

    const webOut = [];
    const webSink = new WritableStream(
        {
            write(chunk) {
                webOut.push(chunk);
            },
        },
        new ByteLengthQueuingStrategy({ highWaterMark: 16 }),
    );
    const webTx = new TransformStream({
        transform(chunk, controller) {
            controller.enqueue(chunk.toUpperCase());
        },
    });
    const writer = webTx.writable.getWriter();
    await Promise.all([
        writer.write("vael").then(() => writer.close()),
        webTx.readable.pipeTo(webSink),
    ]);
    vaelAssert.strictEquals(webOut.join(""), "VAEL");
});

test("node:string_decoder, node:querystring, node:zlib sync + crc32", () => {
    vaelAssert.strictEquals(stringDecoderDefault.StringDecoder, StringDecoder);
    const sd = new StringDecoder("utf8");
    const euro = Buffer.from("€", "utf8");
    vaelAssert.strictEquals(sd.write(euro.subarray(0, 1)), "");
    vaelAssert.strictEquals(sd.write(euro.subarray(1, 2)), "");
    vaelAssert.strictEquals(sd.write(euro.subarray(2, 3)), "€");
    vaelAssert.strictEquals(sd.end(), "");

    const sd16 = new StringDecoder("utf16le");
    const utf16 = Buffer.from("hi", "utf16le");
    vaelAssert.strictEquals(sd16.write(utf16.subarray(0, 1)), "");
    vaelAssert.strictEquals(sd16.write(utf16.subarray(1)), "hi");

    const sd64 = new StringDecoder("base64");
    vaelAssert.strictEquals(sd64.write(Buffer.from([0x4d, 0x61])), "");
    vaelAssert.strictEquals(sd64.write(Buffer.from([0x6e])), "TWFu");

    vaelAssert.strictEquals(querystringDefault.parse, qsParse);
    const q = qsParse("a=1&b=hello%20world&a=2");
    vaelAssert.strictEquals(q.a[0], "1");
    vaelAssert.strictEquals(q.a[1], "2");
    vaelAssert.strictEquals(q.b, "hello world");
    vaelAssert.strictEquals(qsStringify({ x: "a b", y: [1, 2] }), "x=a%20b&y=1&y=2");

    vaelAssert.strictEquals(zlibDefault.crc32, crc32);
    vaelAssert.strictEquals(zlibConstants.Z_OK, 0);
    vaelAssert.strictEquals(zlibCodes.Z_OK, 0);
    vaelAssert.strictEquals(zlibDefault.codes.Z_OK, 0);
    const payload = Buffer.from("vaeljs-zlib-roundtrip-payload".repeat(4));
    vaelAssert.strictEquals(gunzipSync(gzipSync(payload)).equals(payload), true);
    vaelAssert.strictEquals(inflateSync(deflateSync(payload)).equals(payload), true);
    vaelAssert.strictEquals(inflateRawSync(deflateRawSync(payload)).equals(payload), true);
    vaelAssert.strictEquals(unzipSync(gzipSync(payload)).equals(payload), true);
    vaelAssert.strictEquals(unzipSync(deflateSync(payload)).equals(payload), true);
    vaelAssert.strictEquals(crc32("hello world"), 0x0d4a1185);
});

test("shipped upgrades: path, os, process, fs fd/ops, buffer, crypto", () => {
    vaelAssert.strictEquals(path.matchesGlob("/a/b/file.ts", "/a/**/*.ts"), true);
    vaelAssert.strictEquals(path.matchesGlob("/a/b/file.js", "/a/**/*.ts"), false);
    vaelAssert.strictEquals(path.posix.toNamespacedPath("/tmp/x"), "/tmp/x");
    vaelAssert.strictEquals(path.win32.toNamespacedPath("C:\\tmp\\x"), "\\\\?\\C:\\tmp\\x");
    if (os.platform() === "win32") {
        vaelAssert.ok(path.toNamespacedPath("C:\\tmp\\x").startsWith("\\\\?\\"));
    } else {
        vaelAssert.strictEquals(path.toNamespacedPath("/tmp/x"), "/tmp/x");
    }

    vaelAssert.ok(os.availableParallelism() >= 1);
    vaelAssert.ok(typeof os.release() === "string" && os.release().length > 0);
    vaelAssert.strictEquals(os.devNull, os.platform() === "win32" ? "\\\\.\\nul" : "/dev/null");
    vaelAssert.strictEquals(typeof os.constants.errno.ENOENT, "number");

    vaelAssert.strictEquals(typeof process.nextTick, "function");
    vaelAssert.strictEquals(typeof process.on, "function");
    vaelAssert.ok(typeof process.execPath === "string" && process.execPath.length > 0);
    vaelAssert.ok(process.uptime() >= 0);
    let customEvt = 0;
    const onCustom = (n) => {
        customEvt += n;
    };
    process.on("vaelTier1Custom", onCustom);
    process.emit("vaelTier1Custom", 5);
    process.off("vaelTier1Custom", onCustom);
    vaelAssert.strictEquals(customEvt, 5);

    const b16 = Buffer.from("vael", "utf16le");
    vaelAssert.strictEquals(Buffer.byteLength("vael", "utf16le"), 8);
    vaelAssert.strictEquals(b16.toString("utf16le"), "vael");
    vaelAssert.strictEquals(isUtf8(Buffer.from("utf8-✓")), true);
    vaelAssert.strictEquals(isAscii(Buffer.from("ascii")), true);
    vaelAssert.strictEquals(isAscii(Buffer.from("✓")), false);
    vaelAssert.strictEquals(atob(btoa("hello")), "hello");
    const blob = new Blob(["ab", "cd"], { type: "text/plain" });
    vaelAssert.strictEquals(blob.size, 4);
    vaelAssert.strictEquals(blob.type, "text/plain");

    const rw = Buffer.alloc(8);
    rw.writeUInt32BE(0x12345678, 0);
    rw.writeInt32LE(-42, 4);
    vaelAssert.strictEquals(rw.readUInt32BE(0), 0x12345678);
    vaelAssert.strictEquals(rw.readInt32LE(4), -42);
    const sw = Buffer.from([0x01, 0x02, 0x03, 0x04]);
    sw.swap16();
    vaelAssert.strictEquals(sw.toString("hex"), "02010403");

    const key = Buffer.alloc(32, 0x11);
    const iv = Buffer.alloc(12, 0x22);
    const aad = Buffer.from("aad");
    const cipher = crypto.createCipheriv("aes-256-gcm", key, iv);
    cipher.setAAD(aad);
    const enc = Buffer.concat([cipher.update("secret-msg"), cipher.final()]);
    const tag = cipher.getAuthTag();
    const decipher = crypto.createDecipheriv("aes-256-gcm", key, iv);
    decipher.setAAD(aad);
    decipher.setAuthTag(tag);
    const dec = Buffer.concat([decipher.update(enc), decipher.final()]);
    vaelAssert.strictEquals(dec.toString("utf8"), "secret-msg");

    vaelAssert.strictEquals(
        crypto.scryptSync("pw", "salt", 32).equals(crypto.scryptSync("pw", "salt", 32)),
        true,
    );
    vaelAssert.strictEquals(crypto.hkdfSync("sha256", "ikm", "salt", "info", 16).byteLength, 16);
    vaelAssert.strictEquals(crypto.hash("sha256", "abc"), crypto.createHash("sha256").update("abc").digest("hex"));
    const rnd = crypto.randomInt(10, 20);
    vaelAssert.ok(rnd >= 10 && rnd < 20);
    const fillBuf = Buffer.alloc(16);
    crypto.randomFillSync(fillBuf);
    vaelAssert.strictEquals(typeof crypto.webcrypto.getRandomValues, "function");

    const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), "vael-tier1-"));
    try {
        const fileA = path.join(tmpRoot, "a.txt");
        const fd = fs.openSync(fileA, "w+");
        try {
            const written = fs.writeSync(fd, Buffer.from("hello-fd!!"));
            vaelAssert.strictEquals(written, 10);
            fs.fsyncSync(fd);
            fs.ftruncateSync(fd, 5);
            const fstat = fs.fstatSync(fd);
            vaelAssert.strictEquals(fstat.size, 5);
            const rbuf = Buffer.alloc(8);
            const n = fs.readSync(fd, rbuf, 0, 8, 0);
            vaelAssert.strictEquals(n, 5);
            vaelAssert.strictEquals(rbuf.subarray(0, n).toString("utf8"), "hello");
        } finally {
            fs.closeSync(fd);
        }
        fs.accessSync(fileA, fs.constants.R_OK | fs.constants.W_OK);
        fs.chmodSync(fileA, 0o640);
        const linkPath = path.join(tmpRoot, "a.link");
        let symlinkCreated = false;
        try {
            fs.symlinkSync(fileA, linkPath);
            symlinkCreated = true;
        } catch (err) {
            const isWinPrivErr =
                os.platform() === "win32" &&
                err != null &&
                (err.code === "EACCES" ||
                    err.code === "EPERM" ||
                    err.code === "VAEL_FS_PERMISSION_DENIED") &&
                /1314|privilege/i.test(String(err));
            if (!isWinPrivErr) {
                throw err;
            }
        }
        if (symlinkCreated) {
            vaelAssert.strictEquals(fs.readlinkSync(linkPath), fileA);
        }
        const cpTarget = path.join(tmpRoot, "copy.txt");
        fs.cpSync(fileA, cpTarget);
        vaelAssert.strictEquals(fs.readFileSync(cpTarget, "utf8"), "hello");
        fs.truncateSync(cpTarget, 2);
        vaelAssert.strictEquals(fs.readFileSync(cpTarget, "utf8"), "he");
    } finally {
        fs.rmSync(tmpRoot, { recursive: true, force: true });
    }
});
