import test from "vael:test";
import assert from "vael:assert";
import { Buffer } from "node:buffer";
import { clearTimeout, setTimeout as delay } from "node:timers";
import { promisify } from "node:util";
import zlib, { constants } from "node:zlib";

function bytesOf(length) {
    // Deterministic incompressible payload (xorshift32): highly
    // compressible data now legitimately produces no encoder output until
    // the codec's internal buffer fills or the stream finishes-flushes,
    // because the periodic sync flush was removed (audit NZLIB-06).
    const out = new Uint8Array(length);
    let state = 0x12345678;
    for (let i = 0; i < length; i++) {
        state ^= state << 13;
        state ^= state >>> 17;
        state ^= state << 5;
        out[i] = (state >>> 24) & 0xff;
    }
    return out;
}

function sameBytes(actual, expected) {
    const left = Buffer.from(actual);
    const right = Buffer.from(expected);
    assert.strictEquals(left.length, right.length);
    assert.strictEquals(left.equals(right), true);
}

function concat(chunks) {
    let total = 0;
    for (let i = 0; i < chunks.length; i++) total += chunks[i].length;
    const out = new Uint8Array(total);
    let offset = 0;
    for (let i = 0; i < chunks.length; i++) {
        out.set(chunks[i], offset);
        offset += chunks[i].length;
    }
    return out;
}

function writeChunked(stream, payload, chunkSize) {
    return new Promise((resolve, reject) => {
        const beforeEnd = [];
        let ended = false;
        const all = [];
        stream.on("data", (chunk) => {
            const bytes = chunk instanceof Uint8Array ? chunk : new Uint8Array(chunk);
            all.push(bytes);
            if (!ended) beforeEnd.push(bytes);
        });
        stream.on("error", reject);
        stream.on("end", () => resolve({ beforeEnd, all: concat(all) }));
        for (let offset = 0; offset < payload.length; offset += chunkSize) {
            stream.write(payload.subarray(offset, offset + chunkSize));
        }
        ended = true;
        stream.end();
    });
}

test("incremental zlib and brotli streams emit data before end", async () => {
    const payload = bytesOf(512 * 1024);
    const pairs = [
        [zlib.createGzip, zlib.createGunzip],
        [zlib.createDeflate, zlib.createInflate],
        [zlib.createDeflateRaw, zlib.createInflateRaw],
        [zlib.createGzip, zlib.createUnzip],
        [zlib.createBrotliCompress, zlib.createBrotliDecompress],
    ];
    for (let i = 0; i < pairs.length; i++) {
        const [compress, decompress] = pairs[i];
        const compressed = await writeChunked(compress(), payload, 16 * 1024);
        assert.ok(compressed.beforeEnd.length > 0, "compressor emitted no data before end");
        assert.ok(concat(compressed.beforeEnd).length > 0);
        const restored = await writeChunked(decompress(), compressed.all, 1024);
        assert.ok(restored.beforeEnd.length > 0, "decompressor emitted no data before end");
        sameBytes(restored.all, payload);
    }
});

test("brotli sync, callback, promisify, quality, and caps", async () => {
    const payload = bytesOf(4096);
    const sync = zlib.brotliCompressSync(payload, {
        params: { [constants.BROTLI_PARAM_QUALITY]: 4, [constants.BROTLI_PARAM_LGWIN]: 18 },
    });
    sameBytes(zlib.brotliDecompressSync(sync), payload);
    assert.strictEquals(constants.BROTLI_DEFAULT_QUALITY, 11);
    assert.strictEquals(constants.BROTLI_DEFAULT_WINDOW, 22);
    assert.strictEquals(constants.BROTLI_PARAM_QUALITY, 1);

    const fromCallback = await new Promise((resolve, reject) => {
        zlib.brotliCompress(payload, { params: { [constants.BROTLI_PARAM_QUALITY]: 4 } }, (err, out) => {
            if (err) reject(err);
            else resolve(out);
        });
    });
    const decoded = await new Promise((resolve, reject) => {
        zlib.brotliDecompress(fromCallback, (err, out) => {
            if (err) reject(err);
            else resolve(out);
        });
    });
    sameBytes(decoded, payload);

    const promisified = promisify(zlib.brotliCompress);
    const viaPromise = await promisified(payload);
    sameBytes(zlib.brotliDecompressSync(viaPromise), payload);

    let threw = false;
    try {
        zlib.brotliCompressSync(payload, { params: { [constants.BROTLI_PARAM_QUALITY]: 99 } });
    } catch (err) {
        threw = true;
        assert.strictEquals(err.code, "ERR_OUT_OF_RANGE");
    }
    assert.strictEquals(threw, true);

    const bomb = zlib.brotliCompressSync(new Uint8Array(64 * 1024), {
        params: { [constants.BROTLI_PARAM_QUALITY]: 1 },
    });
    threw = false;
    try {
        zlib.brotliDecompressSync(bomb, { maxOutputLength: 128 });
    } catch (err) {
        threw = true;
        assert.ok(err.code === "ERR_BUFFER_TOO_LARGE" || err.code === "ERR_OUT_OF_RANGE");
    }
    assert.strictEquals(threw, true);

    threw = false;
    try {
        zlib.brotliDecompressSync(new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8]));
    } catch (err) {
        threw = true;
        assert.strictEquals(err.code, "Z_DATA_ERROR");
    }
    assert.strictEquals(threw, true);

    const badParams = [[1], new Uint8Array([1]), new ArrayBuffer(1)];
    if (typeof SharedArrayBuffer === "function") {
        badParams.push(new SharedArrayBuffer(1));
    }
    for (let i = 0; i < badParams.length; i++) {
        threw = false;
        try {
            zlib.brotliCompressSync(payload, { params: badParams[i] });
        } catch (err) {
            threw = true;
            assert.strictEquals(err.code, "ERR_INVALID_ARG_TYPE");
        }
        assert.strictEquals(threw, true);
    }
});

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

test("zlib callbacks throw once and are not re-invoked with that error", async () => {
    const payload = bytesOf(64);
    const brotli = zlib.brotliCompressSync(payload);
    const gzipped = zlib.gzipSync(payload);
    const cases = [
        (cb) => zlib.brotliCompress(payload, cb),
        (cb) => zlib.brotliDecompress(brotli, cb),
        (cb) => zlib.gzip(payload, cb),
        (cb) => zlib.gunzip(gzipped, cb),
    ];
    const patch = patchQueueMicrotask();
    try {
        for (let i = 0; i < cases.length; i++) {
            patch.escaped.length = 0;
            const calls = [];
            await new Promise((resolve, reject) => {
                const timer = delay(() => reject(new Error("zlib callback did not run")), 2000);
                cases[i](function onZlib(err, value) {
                    calls.push({ err, value, argc: arguments.length });
                    delay(() => {
                        clearTimeout(timer);
                        resolve();
                    }, 30);
                    throw new Error("user-callback-throw");
                });
            });
            assert.strictEquals(calls.length, 1, `callback ${i} invoked ${calls.length} times`);
            assert.strictEquals(calls[0].err, null);
            assert.ok(calls[0].value && calls[0].value.length > 0);
            assert.strictEquals(patch.escaped.length, 1);
            assert.strictEquals(patch.escaped[0].message, "user-callback-throw");
            assert.ok(!calls.some((call) => call.err && call.err.message === "user-callback-throw"));
        }
    } finally {
        patch.restore();
    }
});

test("gzip and brotli flush emit chunks before end and invoke the callback once", async () => {
    const payload = bytesOf(256);

    async function flushRoundTrip(createCompress, createDecompress, kind) {
        const stream = createCompress();
        const beforeEnd = [];
        let ended = false;
        const all = [];
        let streamErr = null;
        stream.on("data", (chunk) => {
            const bytes = chunk instanceof Uint8Array ? chunk : new Uint8Array(chunk);
            all.push(bytes);
            if (!ended) beforeEnd.push(bytes);
        });
        stream.on("error", (err) => {
            streamErr = err;
        });
        stream.write(payload);
        const beforeFlush = concat(beforeEnd).length;
        let calls = 0;
        await new Promise((resolve, reject) => {
            const timer = delay(() => reject(new Error("flush callback did not run")), 2000);
            const cb = (err) => {
                calls += 1;
                delay(() => {
                    clearTimeout(timer);
                    if (calls !== 1) reject(new Error("flush callback invoked twice"));
                    else if (err) reject(err);
                    else resolve();
                }, 30);
            };
            if (kind === undefined) stream.flush(cb);
            else stream.flush(kind, cb);
        });
        assert.strictEquals(calls, 1);
        assert.strictEquals(streamErr, null);
        assert.ok(concat(beforeEnd).length > beforeFlush, "flush emitted no chunk before end");
        ended = true;
        await new Promise((resolve, reject) => {
            stream.on("error", reject);
            stream.on("end", resolve);
            stream.end();
        });
        const restored = await writeChunked(createDecompress(), concat(all), 64);
        sameBytes(restored.all, payload);
        stream.destroy();
    }

    await flushRoundTrip(zlib.createGzip, zlib.createGunzip, constants.Z_SYNC_FLUSH);
    await flushRoundTrip(zlib.createBrotliCompress, zlib.createBrotliDecompress, undefined);

    const closed = zlib.createGzip();
    closed.destroy();
    const closedErr = await new Promise((resolve, reject) => {
        const timer = delay(() => reject(new Error("closed flush callback did not run")), 2000);
        closed.flush((err) => {
            clearTimeout(timer);
            resolve(err);
        });
    });
    assert.ok(closedErr);
    assert.strictEquals(closedErr.code, "ERR_STREAM_DESTROYED");

    const badKind = zlib.createGzip();
    let threw = false;
    try {
        badKind.flush(99, () => {});
    } catch (err) {
        threw = true;
        assert.strictEquals(err.code, "ERR_OUT_OF_RANGE");
    } finally {
        badKind.destroy();
    }
    assert.strictEquals(threw, true);
});

test("destroying streams does not exhaust the 256 handle cap", () => {
    for (let i = 0; i < 300; i++) {
        const stream = zlib.createGzip();
        stream.destroy();
    }
    const again = zlib.createGzip();
    again.destroy();
    assert.strictEquals(typeof zlib.createBrotliCompress, "function");
});
