import test from "vael:test";
import assert from "vael:assert";
import process from "node:process";
import { Buffer } from "node:buffer";
import { TextEncoder } from "node:util";
import { clearTimeout, setTimeout as delay } from "node:timers";
import fs from "node:fs";
import { webcrypto } from "node:crypto";
import {
    PassThrough,
    getDefaultHighWaterMark,
    setDefaultHighWaterMark,
} from "node:stream";
import zlib, { constants as zlibConstants, deflateSync } from "node:zlib";
import { AsyncLocalStorage, createHook, executionAsyncId } from "node:async_hooks";
import readline from "node:readline";
import readlinePromises from "node:readline/promises";

const encoder = new TextEncoder();

async function expectRejects(operation, name) {
    try {
        await operation();
    } catch (err) {
        assert.strictEquals(err.name === name || err.code === name, true);
        return err;
    }
    throw new Error(`expected ${name}`);
}

function endStream(stream, payload) {
    return new Promise((resolve, reject) => {
        stream.on("error", reject);
        stream.on("end", resolve);
        if (payload === undefined) stream.end();
        else stream.end(payload);
    });
}

function collectStream(stream) {
    const chunks = [];
    stream.on("data", (chunk) => chunks.push(Buffer.from(chunk)));
    return chunks;
}

function patchQueueMicrotask() {
    const previous = globalThis.queueMicrotask;
    const escaped = [];
    const wrapped = (task) => {
        previous(() => {
            try {
                task();
            } catch (err) {
                escaped.push(err);
            }
        });
    };
    let patched = false;
    try {
        globalThis.queueMicrotask = wrapped;
        patched = globalThis.queueMicrotask === wrapped;
    } catch {
        patched = false;
    }
    if (!patched) {
        globalThis.queueMicrotask = previous;
        throw new Error("queueMicrotask is not patchable");
    }
    return {
        escaped,
        restore() {
            globalThis.queueMicrotask = previous;
        },
    };
}

test("WebCrypto normalizes CryptoKey.algorithm for HMAC and AES", async () => {
    const subtle = webcrypto.subtle;
    const raw = new Uint8Array([1, 2, 3, 4]);
    const key = await subtle.importKey(
        "raw",
        raw,
        { name: "HMAC", hash: "SHA-256" },
        false,
        ["sign", "verify"],
    );
    assert.strictEquals(key.algorithm.name, "HMAC");
    assert.strictEquals(key.algorithm.length, 32);
    assert.strictEquals(typeof key.algorithm.hash, "object");
    assert.strictEquals(key.algorithm.hash.name, "SHA-256");
    assert.strictEquals(Object.isFrozen(key.algorithm), true);
    assert.strictEquals(Object.isFrozen(key.algorithm.hash), true);
    assert.strictEquals(Object.isFrozen(key.usages), true);

    // The exact check `jose` performs against a CryptoKey HMAC algorithm.
    function checkCryptoKey(cryptoKey, alg, usage) {
        if (cryptoKey.algorithm.name !== alg.name) {
            throw new TypeError("CryptoKey does not support this operation");
        }
        if (alg.hash && cryptoKey.algorithm.hash?.name !== alg.hash) {
            throw new TypeError(
                `CryptoKey does not support this operation, its algorithm.hash must be ${alg.hash}`,
            );
        }
        if (!cryptoKey.usages.includes(usage)) {
            throw new TypeError("CryptoKey does not support this operation");
        }
    }
    checkCryptoKey(key, { name: "HMAC", hash: "SHA-256" }, "sign");

    const payload = encoder.encode("jose-style payload");
    const signature = await subtle.sign("HMAC", key, payload);
    assert.strictEquals(new Uint8Array(signature).length, 32);
    assert.strictEquals(await subtle.verify("HMAC", key, signature, payload), true);

    // A dictionary hash and a lowercase string hash normalize the same way.
    const dictKey = await subtle.importKey(
        "raw",
        raw,
        { name: "HMAC", hash: { name: "sha-384" } },
        false,
        ["sign"],
    );
    assert.strictEquals(dictKey.algorithm.hash.name, "SHA-384");
    assert.strictEquals(dictKey.algorithm.length, 32);

    const generated = await subtle.generateKey(
        { name: "HMAC", hash: "SHA-512", length: 256 },
        true,
        ["sign", "verify"],
    );
    assert.strictEquals(generated.algorithm.hash.name, "SHA-512");
    assert.strictEquals(generated.algorithm.length, 256);

    const aes = await subtle.importKey("raw", new Uint8Array(16), "AES-GCM", false, ["encrypt"]);
    assert.strictEquals(aes.algorithm.name, "AES-GCM");
    assert.strictEquals(aes.algorithm.length, 128);
    assert.strictEquals("hash" in aes.algorithm, false);

    const aesGenerated = await subtle.generateKey(
        { name: "AES-CBC", length: 256 },
        true,
        ["encrypt", "decrypt"],
    );
    assert.strictEquals(aesGenerated.algorithm.name, "AES-CBC");
    assert.strictEquals(aesGenerated.algorithm.length, 256);

    await expectRejects(
        () => subtle.importKey("raw", raw, { name: "HMAC", hash: "MD5" }, false, ["sign"]),
        "NotSupportedError",
    );
    await expectRejects(
        () => subtle.importKey("raw", new Uint8Array(0), { name: "HMAC", hash: "SHA-256" }, false, ["sign"]),
        "DataError",
    );
});

test("process.features exposes the frozen Node capability shape", () => {
    const features = process.features;
    assert.strictEquals(Object.isFrozen(features), true);
    for (const name of [
        "inspector",
        "debug",
        "uv",
        "ipv6",
        "tls_alpn",
        "tls_sni",
        "tls_ocsp",
        "tls",
        "openssl_is_boringssl",
        "cached_builtins",
        "require_module",
        "dtls",
        "quic",
    ]) {
        assert.strictEquals(typeof features[name], "boolean");
    }
    assert.strictEquals(features.inspector, false);
    assert.strictEquals(features.uv, false);
    assert.strictEquals(features.require_module, true);
    assert.strictEquals(features.typescript, "strip");
});

test("node:fs is an extensible object like Node", () => {
    assert.strictEquals(Object.isExtensible(fs), true);
    const marker = Symbol.for("vaeljs.wave2.fs");
    const originalReadStream = fs.ReadStream;
    fs[marker] = "attached";
    fs.ReadStream = originalReadStream;
    fs.__wave2Probe = 7;
    assert.strictEquals(fs[marker], "attached");
    assert.strictEquals(fs.__wave2Probe, 7);
    delete fs[marker];
    delete fs.__wave2Probe;
    assert.strictEquals(fs[marker], undefined);
});

test("stream default high-water marks are configurable and used", () => {
    assert.strictEquals(getDefaultHighWaterMark(), 16384);
    assert.strictEquals(getDefaultHighWaterMark(true), 16);

    try {
        setDefaultHighWaterMark(false, 8192);
        setDefaultHighWaterMark(true, 32);
        const bytes = new PassThrough();
        const objects = new PassThrough({ objectMode: true });
        assert.strictEquals(bytes.writableHighWaterMark, 8192);
        assert.strictEquals(objects.writableHighWaterMark, 32);
        assert.strictEquals(new PassThrough({ highWaterMark: 123 }).writableHighWaterMark, 123);
        assert.strictEquals(setDefaultHighWaterMark(false, 4096), undefined);
    } finally {
        setDefaultHighWaterMark(false, 16384);
        setDefaultHighWaterMark(true, 16);
    }

    const typeError = assert.throws(() => setDefaultHighWaterMark(false, "1"), TypeError);
    assert.strictEquals(typeError.code, "ERR_INVALID_ARG_TYPE");
    const rangeError = assert.throws(() => setDefaultHighWaterMark(false, -1), RangeError);
    assert.strictEquals(rangeError.code, "ERR_OUT_OF_RANGE");
    assert.throws(() => setDefaultHighWaterMark(false, 1.5), RangeError);
});

test("legacy zlib constructors support call, new, and _processChunk", async () => {
    assert.strictEquals(zlib.Z_MIN_CHUNK, 64);
    assert.strictEquals(zlibConstants.Z_MIN_CHUNK, 64);

    for (const name of [
        "Deflate",
        "Inflate",
        "Gzip",
        "Gunzip",
        "DeflateRaw",
        "InflateRaw",
        "Unzip",
        "BrotliCompress",
        "BrotliDecompress",
        "ZstdCompress",
        "ZstdDecompress",
    ]) {
        assert.strictEquals(typeof zlib[name], "function", `${name} is a constructor`);
    }

    const compressed = deflateSync("cellular automata");

    // `pngjs` calls `zlib.Inflate.call(this, opts)` on an object that already
    // owns its own prototype chain.
    function PngInflate(options) {
        if (!(this instanceof PngInflate)) return new PngInflate(options);
        zlib.Inflate.call(this, options);
    }
    Object.setPrototypeOf(PngInflate.prototype, zlib.Inflate.prototype);
    PngInflate.prototype.constructor = PngInflate;

    const inflate = new PngInflate({ chunkSize: 64 });
    assert.strictEquals(inflate._chunkSize, 64);
    assert.strictEquals(typeof inflate._handle.writeSync, "function");

    // `pngjs`'s own sync path reads `_handle.writeSync` into `_buffer`.
    const result = inflate._handle.writeSync(
        zlibConstants.Z_FINISH,
        compressed,
        0,
        compressed.length,
        inflate._buffer,
        0,
        inflate._chunkSize,
    );
    assert.strictEquals(result[0], 0);
    const produced = inflate._chunkSize - result[1];
    const viaHandle = Buffer.from(inflate._buffer.slice(0, produced)).toString("utf8");
    assert.strictEquals(viaHandle, "cellular automata");
    inflate._handle.close();

    const direct = new zlib.Inflate();
    const out = direct._processChunk(compressed, zlibConstants.Z_FINISH);
    assert.strictEquals(Buffer.from(out).toString("utf8"), "cellular automata");
    direct._handle.close();

    const callable = zlib.Inflate();
    assert.strictEquals(callable instanceof zlib.Inflate, true);
    assert.strictEquals(typeof callable.flush, "function");
    assert.strictEquals(typeof callable.close, "function");
    callable._handle.close();

    // Ordinary writes must run through the real codec, not the pass-through
    // `_transform` the legacy stream used to inherit.
    const gzipStream = new zlib.Gzip();
    const compressedChunks = collectStream(gzipStream);
    await endStream(gzipStream, Buffer.from("legacy stream payload"));
    assert.strictEquals(
        zlib.gunzipSync(Buffer.concat(compressedChunks)).toString("utf8"),
        "legacy stream payload",
    );

    // The `zlib.Inflate.call(this, opts)` subclass is also a functioning
    // transform once the stream base is initialized.
    const subclassInflate = new PngInflate({ chunkSize: 64 });
    const restoredChunks = collectStream(subclassInflate);
    await endStream(subclassInflate, compressed);
    assert.strictEquals(
        Buffer.concat(restoredChunks).toString("utf8"),
        "cellular automata",
    );
});

test("legacy zlib streams release handles and honour the 16 MiB output bound", async () => {
    // Each constructor allocates a native handle; destroy must release it.
    for (let i = 0; i < 300; i++) {
        const stream = new zlib.Gzip();
        stream.destroy();
    }
    const stillWorks = new zlib.Gzip();
    const chunks = collectStream(stillWorks);
    await endStream(stillWorks, Buffer.from("after destroy churn"));
    assert.strictEquals(
        zlib.gunzipSync(Buffer.concat(chunks)).toString("utf8"),
        "after destroy churn",
    );

    // A caller limit smaller than the ceiling is honoured before allocation.
    const small = new zlib.Inflate({ maxOutputLength: 8 });
    let threw = false;
    try {
        small._processChunk(deflateSync("0123456789"), zlibConstants.Z_FINISH);
    } catch (err) {
        threw = true;
        assert.strictEquals(err.code, "ERR_OUT_OF_RANGE");
    }
    assert.strictEquals(threw, true);
    small.destroy();

    // A declared limit larger than the ceiling fails at construction.
    threw = false;
    try {
        new zlib.Inflate({ maxOutputLength: 16 * 1024 * 1024 + 1 });
    } catch (err) {
        threw = true;
        assert.strictEquals(err.code, "ERR_OUT_OF_RANGE");
    }
    assert.strictEquals(threw, true);

    // Decompression defaults to the 16 MiB ceiling even without a limit.
    const bomb = deflateSync(new Uint8Array(16 * 1024 * 1024 + 1));
    const direct = new zlib.Inflate();
    threw = false;
    try {
        direct._processChunk(bomb, zlibConstants.Z_FINISH);
    } catch (err) {
        threw = true;
        assert.strictEquals(err.code, "ERR_OUT_OF_RANGE");
    }
    assert.strictEquals(threw, true);
    direct.destroy();

    // The synchronous handle path reports the bound as an error event and
    // never buffers output past it.
    const limitedInput = deflateSync("0123456789");
    const handleLimited = new zlib.Inflate({ maxOutputLength: 8 });
    let handleErr = null;
    handleLimited.on("error", (err) => {
        handleErr = err;
    });
    const handleResult = handleLimited._handle.writeSync(
        zlibConstants.Z_FINISH,
        limitedInput,
        0,
        limitedInput.length,
        handleLimited._buffer,
        0,
        handleLimited._chunkSize,
    );
    assert.strictEquals(handleResult[0], 0);
    assert.ok(handleErr);
    assert.strictEquals(handleErr.code, "ERR_OUT_OF_RANGE");
    handleLimited._handle.close();

    // The asynchronous path delivers the same bound through the callback once.
    const asyncLimited = new zlib.Inflate({ maxOutputLength: 8 });
    let asyncCalls = 0;
    let asyncErr = null;
    await new Promise((resolve, reject) => {
        const timer = delay(() => reject(new Error("async _processChunk did not complete")), 2000);
        asyncLimited._processChunk(limitedInput, (err) => {
            asyncCalls += 1;
            asyncErr = err;
            delay(() => {
                clearTimeout(timer);
                resolve();
            }, 30);
        });
    });
    assert.strictEquals(asyncCalls, 1);
    assert.ok(asyncErr);
    assert.strictEquals(asyncErr.code, "ERR_OUT_OF_RANGE");
    asyncLimited.destroy();
});

test("legacy zlib constructor failures release native handles", () => {
    // An integer `chunkSize` above `Buffer`'s maximum passes the local minimum
    // check and fails in `Buffer.allocUnsafe`. More failures than the
    // 256-entry native handle table must not exhaust it.
    const oversized = { chunkSize: Number.MAX_SAFE_INTEGER };
    for (let i = 0; i < 300; i++) {
        assert.throws(() => new zlib.Inflate(oversized), RangeError);
    }
    // The `zlib.Inflate.call(this, opts)` path must release on failure too.
    for (let i = 0; i < 40; i++) {
        const receiver = Object.create(zlib.Inflate.prototype);
        assert.throws(() => zlib.Inflate.call(receiver, oversized), RangeError);
    }

    const healthy = new zlib.Inflate();
    const restored = healthy._processChunk(deflateSync("no handle leak"), zlibConstants.Z_FINISH);
    assert.strictEquals(Buffer.from(restored).toString("utf8"), "no handle leak");
    healthy.destroy();
});

test("legacy zlib callbacks run once and their throw is not redelivered", async () => {
    const patch = patchQueueMicrotask();
    try {
        const deflated = deflateSync("legacy async");
        const calls = [];
        const stream = new zlib.Inflate();
        await new Promise((resolve, reject) => {
            const timer = delay(() => reject(new Error("legacy callback did not run")), 2000);
            stream._processChunk(deflated, function legacyCallback(err, out) {
                calls.push({ err, out });
                delay(() => {
                    clearTimeout(timer);
                    stream.destroy();
                    resolve();
                }, 30);
                throw new Error("legacy-callback-throw");
            });
        });
        assert.strictEquals(calls.length, 1);
        assert.strictEquals(calls[0].err, null);
        assert.strictEquals(Buffer.from(calls[0].out).toString("utf8"), "legacy async");
        assert.strictEquals(patch.escaped.length, 1);
        assert.strictEquals(patch.escaped[0].message, "legacy-callback-throw");
    } finally {
        patch.restore();
    }
});

test("node:async_hooks is available on both engines", async () => {
    const storage = new AsyncLocalStorage();
    storage.run({ requestId: 7 }, () => {
        assert.strictEquals(storage.getStore().requestId, 7);
    });
    assert.strictEquals(storage.getStore(), undefined);
    assert.strictEquals(typeof executionAsyncId(), "number");

    const hook = createHook({ init() {}, before() {}, after() {}, destroy() {}, promiseResolve() {} });
    assert.strictEquals(hook.enable(), hook);
    await new Promise((resolve) => {
        Promise.resolve().then(() => {
            assert.strictEquals(typeof executionAsyncId(), "number");
            resolve();
        });
    });
    hook.disable();
});

test("node:readline and node:readline/promises are available on both engines", () => {
    const input = new PassThrough();
    const output = new PassThrough();
    const rl = readline.createInterface({ input, output, terminal: false });
    assert.strictEquals(typeof rl.write, "function");
    rl.close();

    assert.strictEquals(typeof readline.clearLine, "function");
    assert.strictEquals(typeof readline.cursorTo, "function");
    assert.strictEquals(typeof readlinePromises.createInterface, "function");
    const promisesInterface = readlinePromises.createInterface({
        input: new PassThrough(),
        output: new PassThrough(),
        terminal: false,
    });
    promisesInterface.close();
});
