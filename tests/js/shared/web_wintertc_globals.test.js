import test from "vael:test";
import assert from "node:assert/strict";
import process from "node:process";

const encoder = new TextEncoder();
const decoder = new TextDecoder();
const FORMATS = ["gzip", "deflate", "deflate-raw"];

async function collectBytes(readable) {
    const reader = readable.getReader();
    const chunks = [];
    let total = 0;
    for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        assert.equal(value instanceof Uint8Array, true, "chunk must be a Uint8Array");
        chunks.push(value);
        total += value.byteLength;
    }
    const out = new Uint8Array(total);
    let offset = 0;
    for (const chunk of chunks) {
        out.set(chunk, offset);
        offset += chunk.byteLength;
    }
    return out;
}

// Helpers read concurrently with writing: the streams are
// TransformStream-backed, so writes correctly pause under
// readable-side backpressure and a sequential write-then-read
// helper would deadlock once the readable queue fills.
async function compressAll(format, chunks) {
    const stream = new CompressionStream(format);
    const writer = stream.writable.getWriter();
    const reading = collectBytes(stream.readable);
    const writing = (async () => {
        for (const chunk of chunks) {
            await writer.write(chunk);
        }
        await writer.close();
    })();
    const [, compressed] = await Promise.all([writing, reading]);
    return compressed;
}

async function decompressAll(format, chunks) {
    const stream = new DecompressionStream(format);
    const writer = stream.writable.getWriter();
    const reading = collectBytes(stream.readable);
    const writing = (async () => {
        for (const chunk of chunks) {
            await writer.write(chunk);
        }
        await writer.close();
    })();
    const [, decompressed] = await Promise.all([writing, reading]);
    return decompressed;
}

function splitInto(bytes, size) {
    const parts = [];
    for (let i = 0; i < bytes.byteLength; i += size) {
        parts.push(bytes.subarray(i, Math.min(bytes.byteLength, i + size)));
    }
    return parts;
}

const isTypeError = (err) => err instanceof TypeError;
const isRangeError = (err) => err instanceof RangeError;

test("WinterTC globals are present with stream/web identity", async () => {
    const present = [
        "ErrorEvent",
        "CloseEvent",
        "CompressionStream",
        "DecompressionStream",
        "Navigator",
        "navigator",
        "Performance",
        "PerformanceObserverEntryList",
        "PerformanceResourceTiming",
        "reportError",
    ];
    for (const name of present) {
        assert.notEqual(globalThis[name], undefined, `missing globalThis.${name}`);
    }
    const web = await import("node:stream/web");
    assert.equal(web.CompressionStream, globalThis.CompressionStream);
    assert.equal(web.DecompressionStream, globalThis.DecompressionStream);
    assert.equal(web.CompressionStream, CompressionStream);
    assert.equal(web.DecompressionStream, DecompressionStream);
});

test("ErrorEvent defaults, Web IDL conversions, and brand checks", () => {
    const plain = new ErrorEvent("error");
    assert.equal(plain instanceof Event, true);
    assert.equal(plain.type, "error");
    assert.equal(plain.message, "");
    assert.equal(plain.filename, "");
    assert.equal(plain.lineno, 0);
    assert.equal(plain.colno, 0);
    assert.equal(plain.error, null);
    assert.equal(plain.bubbles, false);
    assert.equal(plain.cancelable, false);
    assert.equal(plain.composed, false);
    assert.equal(plain.isTrusted, false);
    assert.equal(plain[Symbol.toStringTag], "ErrorEvent");
    assert.equal(Object.prototype.toString.call(plain), "[object ErrorEvent]");

    const thrown = { code: 7 };
    const full = new ErrorEvent("boom", {
        message: 42,
        filename: 42,
        lineno: -1,
        colno: 4294967297.9,
        error: thrown,
        bubbles: 1,
        cancelable: "yes",
        composed: {},
    });
    assert.equal(full.message, "42");
    assert.equal(full.filename, "42");
    assert.equal(full.lineno, 4294967295);
    assert.equal(full.colno, 1);
    assert.equal(full.error, thrown);
    assert.equal(full.bubbles, true);
    assert.equal(full.cancelable, true);
    assert.equal(full.composed, true);

    const weird = new ErrorEvent("x", { lineno: Number.NaN, colno: Infinity, error: undefined });
    assert.equal(weird.lineno, 0);
    assert.equal(weird.colno, 0);
    assert.equal(weird.error, null);

    // Inherited dictionary members count (ordinary lookup), read once.
    const inherited = new ErrorEvent("x", Object.create({ message: "inh", bubbles: true }));
    assert.equal(inherited.message, "inh");
    assert.equal(inherited.bubbles, true);

    let messageReads = 0;
    let bubbleReads = 0;
    const counting = {};
    Object.defineProperty(counting, "message", {
        enumerable: true,
        get() {
            messageReads += 1;
            return "counted";
        },
    });
    Object.defineProperty(counting, "bubbles", {
        enumerable: true,
        get() {
            bubbleReads += 1;
            return true;
        },
    });
    const counted = new ErrorEvent("x", counting);
    assert.equal(counted.message, "counted");
    assert.equal(messageReads, 1);
    assert.equal(bubbleReads, 1);

    // Readonly getters, forged receivers, and constructor guards.
    assert.throws(() => {
        plain.message = "mutated";
    }, isTypeError);
    assert.equal(plain.message, "");
    const messageGet = Object.getOwnPropertyDescriptor(ErrorEvent.prototype, "message").get;
    assert.equal(Object.getOwnPropertyDescriptor(ErrorEvent.prototype, "message").set, undefined);
    assert.throws(() => messageGet.call({}), isTypeError);
    assert.throws(() => Object.create(ErrorEvent.prototype).message, isTypeError);
    assert.throws(() => ErrorEvent("x"), isTypeError);
    assert.throws(() => new ErrorEvent(), isTypeError);
    assert.throws(() => new ErrorEvent("x", 42), isTypeError);
    assert.throws(() => new ErrorEvent("x", { message: Symbol("s") }), isTypeError);

    // Dispatch through a real EventTarget preserves the fields.
    const target = new EventTarget();
    let seen = null;
    target.addEventListener("boom", (event) => {
        seen = event;
    });
    assert.equal(target.dispatchEvent(full), true);
    assert.equal(seen, full);
    assert.equal(seen.error, thrown);
});

test("CloseEvent defaults, Web IDL conversions, and brand checks", () => {
    const plain = new CloseEvent("close");
    assert.equal(plain instanceof Event, true);
    assert.equal(plain.type, "close");
    assert.equal(plain.wasClean, false);
    assert.equal(plain.code, 0);
    assert.equal(plain.reason, "");
    assert.equal(plain[Symbol.toStringTag], "CloseEvent");
    assert.equal(Object.prototype.toString.call(plain), "[object CloseEvent]");

    const full = new CloseEvent("close", { wasClean: 1, code: 65537, reason: 42, bubbles: true });
    assert.equal(full.wasClean, true);
    assert.equal(full.code, 1);
    assert.equal(full.reason, "42");
    assert.equal(full.bubbles, true);
    assert.equal(new CloseEvent("close", { code: -1 }).code, 65535);
    assert.equal(new CloseEvent("close", { code: Number.NaN }).code, 0);

    const inherited = new CloseEvent("close", Object.create({ reason: "inh", wasClean: true }));
    assert.equal(inherited.reason, "inh");
    assert.equal(inherited.wasClean, true);

    assert.throws(() => {
        plain.code = 1000;
    }, isTypeError);
    const codeGet = Object.getOwnPropertyDescriptor(CloseEvent.prototype, "code").get;
    assert.throws(() => codeGet.call({}), isTypeError);
    assert.throws(() => Object.create(CloseEvent.prototype).wasClean, isTypeError);
    assert.throws(() => CloseEvent("close"), isTypeError);
    assert.throws(() => new CloseEvent(), isTypeError);
    assert.throws(() => new CloseEvent("close", "nope"), isTypeError);
    assert.throws(() => new CloseEvent("close", { reason: Symbol("s") }), isTypeError);
});

test("ErrorEvent/CloseEvent reject BigInt unsigned fields", () => {
    assert.throws(() => new ErrorEvent("x", { lineno: 1n }), isTypeError);
    assert.throws(() => new ErrorEvent("x", { colno: 2n }), isTypeError);
    assert.throws(() => new CloseEvent("close", { code: 1000n }), isTypeError);
    // Unary `+value` (ToNumber) — not `Number(value)` — must reject
    // boxed BigInt and objects whose Symbol.toPrimitive yields BigInt.
    assert.throws(() => new ErrorEvent("x", { lineno: Object(1n) }), isTypeError);
    assert.throws(() => new ErrorEvent("x", { colno: Object(2n) }), isTypeError);
    assert.throws(() => new CloseEvent("close", { code: Object(1000n) }), isTypeError);
    const bigintPrimitive = { [Symbol.toPrimitive]() { return 1n; } };
    assert.throws(() => new ErrorEvent("x", { lineno: bigintPrimitive }), isTypeError);
    assert.throws(() => new ErrorEvent("x", { colno: bigintPrimitive }), isTypeError);
    assert.throws(() => new CloseEvent("close", { code: bigintPrimitive }), isTypeError);
    // Ordinary numbers still convert as before.
    assert.equal(new ErrorEvent("x", { lineno: 3, colno: 4 }).lineno, 3);
    assert.equal(new CloseEvent("close", { code: 1000 }).code, 1000);
});

test("ErrorEvent/CloseEvent read init members in Web IDL lexicographic order", () => {
    const tracked = (values) => {
        const order = [];
        const init = {};
        for (const key of Object.keys(values)) {
            Object.defineProperty(init, key, {
                enumerable: true,
                configurable: true,
                get() {
                    order.push(key);
                    return values[key];
                },
            });
        }
        return { init, order };
    };

    const errValues = {
        message: "m",
        filename: "f.js",
        lineno: 2,
        colno: 1,
        error: { reason: "e" },
        bubbles: true,
        cancelable: true,
        composed: false,
    };
    const errTracked = tracked(errValues);
    const errEvent = new ErrorEvent("boom", errTracked.init);
    assert.deepEqual(errTracked.order, [
        "bubbles",
        "cancelable",
        "composed",
        "colno",
        "error",
        "filename",
        "lineno",
        "message",
    ]);
    assert.equal(errEvent.message, "m");
    assert.equal(errEvent.filename, "f.js");
    assert.equal(errEvent.lineno, 2);
    assert.equal(errEvent.colno, 1);
    assert.equal(errEvent.error, errValues.error);
    assert.equal(errEvent.bubbles, true);
    assert.equal(errEvent.cancelable, true);
    assert.equal(errEvent.composed, false);

    const closeValues = {
        wasClean: true,
        code: 1000,
        reason: "gone",
        bubbles: false,
        cancelable: true,
        composed: true,
    };
    const closeTracked = tracked(closeValues);
    const closeEvent = new CloseEvent("close", closeTracked.init);
    assert.deepEqual(closeTracked.order, [
        "bubbles",
        "cancelable",
        "composed",
        "code",
        "reason",
        "wasClean",
    ]);
    assert.equal(closeEvent.wasClean, true);
    assert.equal(closeEvent.code, 1000);
    assert.equal(closeEvent.reason, "gone");
    assert.equal(closeEvent.cancelable, true);
    assert.equal(closeEvent.composed, true);
});

test("ErrorEvent/CloseEvent ignore polluted Object.prototype when init omitted", () => {
    const polluted = {
        message: "polluted-message",
        filename: "polluted.js",
        lineno: 111,
        colno: 222,
        error: "polluted-error",
        bubbles: true,
        cancelable: true,
        composed: true,
        code: 9999,
        reason: "polluted-reason",
        wasClean: true,
    };
    const keys = Object.keys(polluted);
    for (const key of keys) {
        Object.defineProperty(Object.prototype, key, {
            value: polluted[key],
            configurable: true,
            writable: true,
        });
    }
    try {
        for (const make of [
            () => new ErrorEvent("error"),
            () => new ErrorEvent("error", undefined),
            () => new ErrorEvent("error", null),
        ]) {
            const event = make();
            assert.equal(event.message, "");
            assert.equal(event.filename, "");
            assert.equal(event.lineno, 0);
            assert.equal(event.colno, 0);
            assert.equal(event.error, null);
            assert.equal(event.bubbles, false);
            assert.equal(event.cancelable, false);
            assert.equal(event.composed, false);
        }
        for (const make of [
            () => new CloseEvent("close"),
            () => new CloseEvent("close", undefined),
            () => new CloseEvent("close", null),
        ]) {
            const event = make();
            assert.equal(event.code, 0);
            assert.equal(event.reason, "");
            assert.equal(event.wasClean, false);
            assert.equal(event.bubbles, false);
            assert.equal(event.cancelable, false);
            assert.equal(event.composed, false);
        }
    } finally {
        for (const key of keys) {
            delete Object.prototype[key];
        }
    }
});

test("CompressionStream format validation and branded getters", () => {
    for (const Ctor of [CompressionStream, DecompressionStream]) {
        assert.throws(() => Ctor("gzip"), isTypeError);
        assert.throws(() => new Ctor(), isTypeError);
        assert.throws(() => new Ctor("br"), isTypeError);
        assert.throws(() => new Ctor("GZIP"), isTypeError);
        assert.throws(() => new Ctor(42), isTypeError);
        assert.throws(() => new Ctor(null), isTypeError);
        assert.throws(() => new Ctor({}), isTypeError);
        assert.throws(() => new Ctor(Symbol("gzip")), isTypeError);
    }
    const cs = new CompressionStream("gzip");
    assert.equal(cs instanceof TransformStream, false);
    assert.equal(cs.readable instanceof ReadableStream, true);
    assert.equal(cs.writable instanceof WritableStream, true);
    assert.equal(cs.readable, cs.readable);
    assert.equal(cs.writable, cs.writable);
    assert.equal(cs[Symbol.toStringTag], "CompressionStream");
    assert.equal(Object.prototype.toString.call(cs), "[object CompressionStream]");

    const ds = new DecompressionStream("deflate-raw");
    assert.equal(ds[Symbol.toStringTag], "DecompressionStream");
    assert.equal(Object.prototype.toString.call(ds), "[object DecompressionStream]");

    for (const [Ctor, prop] of [
        [CompressionStream, "readable"],
        [CompressionStream, "writable"],
        [DecompressionStream, "readable"],
        [DecompressionStream, "writable"],
    ]) {
        const desc = Object.getOwnPropertyDescriptor(Ctor.prototype, prop);
        assert.equal(typeof desc.get, "function");
        assert.equal(desc.set, undefined);
        assert.equal(desc.enumerable, true);
        assert.throws(() => desc.get.call({}), isTypeError);
        assert.throws(() => desc.get.call(Object.create(Ctor.prototype)), isTypeError);
    }
});

for (const format of FORMATS) {
    test(`CompressionStream/DecompressionStream round-trip (${format})`, async () => {
        // Empty input (no writes and one empty chunk).
        const emptyCompressed = await compressAll(format, []);
        assert.equal(emptyCompressed.byteLength > 0, true, "empty input still frames");
        assert.deepEqual(await decompressAll(format, [emptyCompressed]), new Uint8Array(0));
        const emptyChunkCompressed = await compressAll(format, [new Uint8Array(0)]);
        assert.deepEqual(await decompressAll(format, [emptyChunkCompressed]), new Uint8Array(0));

        // Small payload.
        const small = encoder.encode("hello wintertc");
        const smallCompressed = await compressAll(format, [small]);
        assert.deepEqual(await decompressAll(format, [smallCompressed]), small);

        // Multi-chunk write and split read of the compressed bytes.
        const parts = [
            encoder.encode("abc"),
            encoder.encode("def"),
            new Uint8Array([0, 255, 1, 254, 0, 128]),
            encoder.encode("ghi"),
        ];
        const joined = encoder.encode("abcdef");
        const expected = new Uint8Array(joined.byteLength + 6 + 3);
        expected.set(joined, 0);
        expected.set(parts[2], 6);
        expected.set(parts[3], 12);
        const multiCompressed = await compressAll(format, parts);
        assert.deepEqual(await decompressAll(format, splitInto(multiCompressed, 3)), expected);

        // Large payload (256 KiB) in many chunks.
        const large = new Uint8Array(256 * 1024);
        for (let i = 0; i < large.byteLength; i++) {
            large[i] = (i * 31 + 7) % 251;
        }
        const largeCompressed = await compressAll(format, splitInto(large, 32 * 1024));
        assert.deepEqual(await decompressAll(format, splitInto(largeCompressed, 16 * 1024)), large);
    });
}

test("CompressionStream pipeThrough integration and format framing", async () => {
    const source = new ReadableStream({
        start(controller) {
            controller.enqueue(encoder.encode("pipe-through payload"));
            controller.close();
        },
    });
    const compressed = await collectBytes(source.pipeThrough(new CompressionStream("gzip")));
    assert.deepEqual([...compressed.subarray(0, 3)], [0x1f, 0x8b, 0x08]);

    const deflated = await compressAll("deflate", [encoder.encode("pipe-through payload")]);
    const restored = new ReadableStream({
        start(controller) {
            controller.enqueue(deflated);
            controller.close();
        },
    }).pipeThrough(new DecompressionStream("deflate"));
    assert.equal(decoder.decode(await collectBytes(restored)), "pipe-through payload");
});

test("CompressionStream accepts BufferSource varieties and snapshots input", async () => {
    // ArrayBuffer, DataView, and non-Uint8 views all count as BufferSource.
    const buffer = new ArrayBuffer(4);
    new Uint8Array(buffer).set([1, 2, 3, 4]);
    const fromBuffer = await compressAll("deflate-raw", [buffer]);
    assert.deepEqual(await decompressAll("deflate-raw", [fromBuffer]), new Uint8Array([1, 2, 3, 4]));

    const backing = new Uint8Array([9, 9, 5, 6, 7, 9]);
    const view = new DataView(backing.buffer, 2, 3);
    const fromView = await compressAll("gzip", [view]);
    assert.deepEqual(await decompressAll("gzip", [fromView]), new Uint8Array([5, 6, 7]));

    const u16 = new Uint16Array([0x4241, 0x4443]);
    const fromU16 = await compressAll("gzip", [u16]);
    assert.deepEqual(await decompressAll("gzip", [fromU16]), new Uint8Array(u16.buffer));

    if (typeof SharedArrayBuffer === "function") {
        const sab = new SharedArrayBuffer(4);
        const sabView = new Uint8Array(sab);
        sabView.set([10, 20, 30, 40]);
        const fromSab = await compressAll("gzip", [sabView]);
        assert.deepEqual(await decompressAll("gzip", [fromSab]), new Uint8Array([10, 20, 30, 40]));
    }

    // Mutation after the awaited write must not change already-fed bytes.
    const cs = new CompressionStream("gzip");
    const writer = cs.writable.getWriter();
    const mutable = encoder.encode("snapshot-me");
    await writer.write(mutable);
    mutable.fill(0x58);
    await writer.close();
    const compressed = await collectBytes(cs.readable);
    assert.equal(decoder.decode(await decompressAll("gzip", [compressed])), "snapshot-me");
});

test("CompressionStream rejects non-BufferSource chunks with TypeError", async () => {
    const badChunks = [
        "string chunk",
        42,
        null,
        {},
        [],
        { byteLength: 3, buffer: new ArrayBuffer(3) },
    ];
    for (const bad of badChunks) {
        const cs = new CompressionStream("gzip");
        const writer = cs.writable.getWriter();
        await assert.rejects(writer.write(bad), isTypeError);
        await assert.rejects(collectBytes(cs.readable), isTypeError);
    }
    const ds = new DecompressionStream("deflate");
    const dsWriter = ds.writable.getWriter();
    await assert.rejects(dsWriter.write("compressed please"), isTypeError);
    await assert.rejects(collectBytes(ds.readable), isTypeError);
});

test("DecompressionStream rejects truncated, corrupt, trailing, and empty input", async () => {
    const payload = encoder.encode("attack at dawn, bring the payload");
    for (const format of FORMATS) {
        const compressed = await compressAll(format, [payload]);

        // Truncated: dropping the trailer/final bytes must fail.
        const truncated = compressed.subarray(0, compressed.byteLength - 4);
        await assert.rejects(decompressAll(format, [truncated]), isTypeError);

        // Trailing garbage after a complete stream must fail.
        const trailing = new Uint8Array(compressed.byteLength + 3);
        trailing.set(compressed, 0);
        trailing.set([1, 2, 3], compressed.byteLength);
        await assert.rejects(decompressAll(format, [trailing]), isTypeError);
        // Trailing garbage in a separate later chunk must also fail.
        await assert.rejects(decompressAll(format, [compressed, new Uint8Array([7])]), isTypeError);

        // Empty input (immediate close) is a truncated stream.
        await assert.rejects(decompressAll(format, []), isTypeError);

        // Plain garbage is not a compressed stream in any format.
        await assert.rejects(
            decompressAll(format, [new Uint8Array([0xff, 0xff, 0xff, 0xff, 0xff, 0xff])]),
            isTypeError,
        );
    }

    // WHATWG gzip permits exactly one member: a second valid gzip
    // member (same chunk or a later chunk) must fail, unlike
    // `node:zlib` gunzip which decodes concatenated members.
    const member = await compressAll("gzip", [payload]);
    const twoMembers = new Uint8Array(member.byteLength * 2);
    twoMembers.set(member, 0);
    twoMembers.set(member, member.byteLength);
    await assert.rejects(decompressAll("gzip", [twoMembers]), isTypeError);
    await assert.rejects(decompressAll("gzip", [member, member]), isTypeError);

    // Corrupted checksums/trailers fail for the framed formats.
    for (const format of ["gzip", "deflate"]) {
        const compressed = new Uint8Array(await compressAll(format, [payload]));
        compressed[compressed.byteLength - 1] ^= 0xff;
        await assert.rejects(decompressAll(format, [compressed]), isTypeError);
    }
});

test("CompressionStream cancel, abort, and close cleanup", async () => {
    // Canceling the readable side errors the writable side and releases
    // the native handle; later writes reject instead of hanging.
    const cs = new CompressionStream("gzip");
    const writer = cs.writable.getWriter();
    await writer.write(encoder.encode("before-cancel"));
    await cs.readable.cancel("stop-now");
    await assert.rejects(writer.write(encoder.encode("after-cancel")));
    await assert.rejects(writer.close());

    // Aborting the writable side errors the readable side with the reason.
    const ds = new DecompressionStream("gzip");
    const dsWriter = ds.writable.getWriter();
    const failingRead = collectBytes(ds.readable);
    await dsWriter.abort("abort-reason");
    await assert.rejects(failingRead, (err) => err === "abort-reason");

    // Writes after a clean close reject.
    const closed = new CompressionStream("deflate");
    const closedWriter = closed.writable.getWriter();
    await closedWriter.write(encoder.encode("done"));
    await closedWriter.close();
    assert.equal((await collectBytes(closed.readable)).byteLength > 0, true);
    await assert.rejects(closedWriter.write(encoder.encode("late")), isTypeError);

    // Repeated create/finish cycles keep working (handles are released).
    for (let i = 0; i < 32; i++) {
        const round = encoder.encode("cycle-" + i);
        const compressed = await compressAll("gzip", [round]);
        assert.deepEqual(await decompressAll("gzip", [compressed]), round);
    }
});

test("CompressionStream writes pause under readable backpressure until read", async () => {
    const cs = new CompressionStream("gzip");
    const writer = cs.writable.getWriter();
    const chunks = [];
    for (let c = 0; c < 8; c++) {
        const chunk = new Uint8Array(128 * 1024);
        for (let i = 0; i < chunk.byteLength; i++) {
            chunk[i] = (i * 31 + c * 17 + 7) % 251;
        }
        chunks.push(chunk);
    }
    let settledWrites = 0;
    const writes = chunks.map(async (chunk) => {
        await writer.write(chunk);
        settledWrites += 1;
    });
    // Give the writable queue time to run: with nobody reading, the
    // readable queue fills after the first produced chunk and the
    // remaining writes must stay pending (backpressure), not
    // resolve into an unbounded internal queue.
    await new Promise((resolve) => setTimeout(resolve, 50));
    assert.equal(
        settledWrites < chunks.length,
        true,
        `expected unread writes to be backpressured, settled=${settledWrites}/${chunks.length}`,
    );

    // Reading concurrently releases the paused writes.
    const reading = collectBytes(cs.readable);
    const closing = writer.close();
    const compressed = await reading;
    await closing;
    await Promise.all(writes);

    const expected = new Uint8Array(chunks.length * 128 * 1024);
    chunks.forEach((chunk, i) => expected.set(chunk, i * 128 * 1024));
    const restored = await decompressAll("gzip", [compressed]);
    assert.equal(restored.byteLength, expected.byteLength);
    let mismatch = -1;
    for (let i = 0; i < expected.byteLength; i++) {
        if (restored[i] !== expected[i]) {
            mismatch = i;
            break;
        }
    }
    assert.equal(mismatch, -1, `backpressured round-trip mismatch at byte ${mismatch}`);
});

test("CompressionStream snapshot is species-free and rejects raw SharedArrayBuffer", async () => {
    if (typeof SharedArrayBuffer === "function") {
        const cs = new CompressionStream("gzip");
        const writer = cs.writable.getWriter();
        const reading = collectBytes(cs.readable);
        await assert.rejects(writer.write(new SharedArrayBuffer(8)), isTypeError);
        await assert.rejects(reading, isTypeError);
    }

    const speciesDesc = Object.getOwnPropertyDescriptor(Uint8Array, Symbol.species);
    let speciesConsulted = false;
    Object.defineProperty(Uint8Array, Symbol.species, {
        configurable: true,
        get() {
            speciesConsulted = true;
            throw new Error("poisoned Uint8Array species");
        },
    });
    try {
        const payload = encoder.encode("species-free snapshot payload");
        const compressed = await compressAll("gzip", [payload]);
        assert.deepEqual(await decompressAll("gzip", [compressed]), payload);
        assert.equal(speciesConsulted, false, "snapshot must not consult Uint8Array[Symbol.species]");
    } finally {
        if (speciesDesc !== undefined) {
            Object.defineProperty(Uint8Array, Symbol.species, speciesDesc);
        } else {
            delete Uint8Array[Symbol.species];
        }
    }
});

test("CompressionStream slot cap releases on close, cancel, and error", async () => {
    const streams = [];
    try {
        // Fill every remaining web-stream slot. Earlier tests in
        // this process may have left a few unclosed streams whose
        // finalizers have not run yet, so fill until the cap itself
        // refuses instead of assuming an empty counter.
        let created = 0;
        let capped = false;
        for (let i = 0; i < 2048 && !capped; i++) {
            try {
                streams.push(new CompressionStream("gzip"));
                created += 1;
            } catch (err) {
                assert.throws(() => { throw err; }, isRangeError);
                capped = true;
            }
        }
        assert.equal(capped, true, "web compression stream cap must refuse new streams");
        assert.equal(created >= 1 && created <= 1024, true, `created ${created} streams to reach the cap`);
        assert.throws(() => new CompressionStream("gzip"), isRangeError);
        assert.throws(() => new DecompressionStream("deflate"), isRangeError);

        // Clean finish releases a slot.
        const finishing = streams.shift();
        const finishWriter = finishing.writable.getWriter();
        await finishWriter.close();
        await collectBytes(finishing.readable);
        streams.push(new CompressionStream("gzip"));
        assert.throws(() => new CompressionStream("gzip"), isRangeError);

        // Readable cancel releases a slot.
        const canceling = streams.shift();
        await canceling.readable.cancel("slot-test-cancel");
        streams.push(new CompressionStream("deflate"));
        assert.throws(() => new CompressionStream("gzip"), isRangeError);

        // A processing error releases a slot.
        const failing = streams.shift();
        const failWriter = failing.writable.getWriter();
        await assert.rejects(failWriter.write("not-a-buffer-source"), isTypeError);
        await assert.rejects(collectBytes(failing.readable), isTypeError);
        streams.push(new DecompressionStream("gzip"));
        assert.throws(() => new DecompressionStream("gzip"), isRangeError);
    } finally {
        for (const stream of streams) {
            try {
                await stream.readable.cancel("slot-test-cleanup");
            } catch { /* already closed or errored */ }
        }
    }
});

test("navigator and Navigator match WinterTC and Node 26", () => {
    assert.equal(typeof Navigator, "function");
    assert.equal(globalThis.navigator, navigator);
    assert.equal(navigator instanceof Navigator, true);
    assert.equal(navigator[Symbol.toStringTag], "Navigator");
    assert.equal(Object.prototype.toString.call(navigator), "[object Navigator]");

    assert.throws(() => new Navigator(), (err) => err instanceof TypeError && /Illegal constructor/.test(err.message));
    assert.throws(() => Navigator(), isTypeError);
    class SubNavigator extends Navigator {}
    assert.throws(() => new SubNavigator(), isTypeError);

    assert.equal(typeof navigator.userAgent, "string");
    assert.equal(navigator.userAgent.startsWith("VaelJS/"), true);
    assert.equal(navigator.userAgent.length > "VaelJS/".length, true);
    assert.equal(Number.isInteger(navigator.hardwareConcurrency), true);
    assert.equal(navigator.hardwareConcurrency >= 1, true);
    assert.equal(navigator.language, "en-US");
    assert.deepEqual(navigator.languages, ["en-US"]);
    assert.equal(Object.isFrozen(navigator.languages), true);
    assert.equal(navigator.languages, navigator.languages);

    for (const prop of ["userAgent", "hardwareConcurrency", "language", "languages"]) {
        const desc = Object.getOwnPropertyDescriptor(Navigator.prototype, prop);
        assert.equal(typeof desc.get, "function", prop);
        assert.equal(desc.set, undefined, prop);
        assert.equal(desc.enumerable, true, prop);
        assert.equal(desc.configurable, true, prop);
        assert.throws(() => desc.get.call({}), isTypeError);
        assert.throws(() => desc.get.call(Object.create(Navigator.prototype)), isTypeError);
    }
    assert.throws(() => {
        navigator.userAgent = "Forged/1.0";
    }, isTypeError);
    assert.equal(navigator.userAgent.startsWith("VaelJS/"), true);
});

test("Performance, PerformanceObserverEntryList, and PerformanceResourceTiming", async () => {
    assert.equal(typeof Performance, "function");
    assert.equal(globalThis.Performance, Performance);
    assert.equal(performance instanceof Performance, true);
    assert.throws(() => new Performance(), (err) => err instanceof TypeError && /Illegal constructor/.test(err.message));
    assert.throws(() => Performance(), isTypeError);

    assert.equal(typeof PerformanceObserverEntryList, "function");
    assert.throws(() => new PerformanceObserverEntryList(), (err) => err instanceof TypeError && /Illegal constructor/.test(err.message));
    assert.throws(() => PerformanceObserverEntryList(), isTypeError);

    assert.equal(typeof PerformanceResourceTiming, "function");
    assert.throws(() => new PerformanceResourceTiming(), (err) => err instanceof TypeError && /Illegal constructor/.test(err.message));
    assert.equal(Object.getPrototypeOf(PerformanceResourceTiming), PerformanceEntry);
    assert.equal(PerformanceResourceTiming.prototype instanceof PerformanceEntry, true);

    // Observer callbacks receive a genuine PerformanceObserverEntryList.
    await new Promise((resolve, reject) => {
        const observer = new PerformanceObserver((list, obs) => {
            try {
                assert.equal(list instanceof PerformanceObserverEntryList, true);
                const entries = list.getEntries();
                assert.equal(Array.isArray(entries), true);
                assert.equal(entries.some((entry) => entry.name === "wintertc-mark"), true);
                assert.equal(list.getEntriesByType("mark").length >= 1, true);
                assert.equal(list.getEntriesByName("wintertc-mark", "mark").length >= 1, true);
                obs.disconnect();
                resolve();
            } catch (err) {
                reject(err);
            }
        });
        observer.observe({ entryTypes: ["mark"] });
        performance.mark("wintertc-mark");
    });

    // Resource timings are genuine instances when recorded.
    if (typeof performance.markResourceTiming === "function") {
        const entry = performance.markResourceTiming(
            {
                name: "https://example.test/wintertc",
                startTime: 0,
                duration: 5,
                initiatorType: "fetch",
                transferSize: 128,
                encodedBodySize: 100,
                decodedBodySize: 100,
            },
        );
        assert.equal(entry instanceof PerformanceResourceTiming, true);
        assert.equal(entry instanceof PerformanceEntry, true);
        assert.equal(entry.entryType, "resource");
        assert.equal(entry.name, "https://example.test/wintertc");
        assert.equal(entry.transferSize, 128);
        assert.equal(entry.decodedBodySize, 100);
        const recorded = performance.getEntriesByType("resource");
        assert.equal(recorded.some((candidate) => candidate instanceof PerformanceResourceTiming), true);
    }
});

test("reportError argument handling and uncaughtException routing", async () => {
    assert.equal(typeof reportError, "function");
    assert.throws(() => reportError(), isTypeError);

    const seen = [];
    const handler = (err) => {
        seen.push(err);
    };
    process.on("uncaughtException", handler);
    try {
        const boom = new Error("boom-report");
        assert.equal(reportError(boom), undefined);
        assert.equal(seen.length, 1);
        assert.equal(seen[0], boom);

        assert.equal(reportError(undefined), undefined);
        assert.equal(seen.length, 2);
        assert.equal(seen[1], undefined);

        assert.equal(reportError("string-error"), undefined);
        assert.equal(seen.length, 3);
        assert.equal(seen[2], "string-error");
    } finally {
        process.removeListener("uncaughtException", handler);
    }

    // A throwing dispatchEvent must not make reportError throw; it
    // falls back to the process channel.
    const fallbackSeen = [];
    const fallbackHandler = (err) => {
        fallbackSeen.push(err);
    };
    process.on("uncaughtException", fallbackHandler);
    const previousDispatch = globalThis.dispatchEvent;
    globalThis.dispatchEvent = () => {
        throw new Error("dispatch exploded");
    };
    try {
        const err = new Error("fallback-boom");
        assert.equal(reportError(err), undefined);
        assert.equal(fallbackSeen.length, 1);
        assert.equal(fallbackSeen[0], err);
    } finally {
        if (previousDispatch === undefined) {
            delete globalThis.dispatchEvent;
        } else {
            globalThis.dispatchEvent = previousDispatch;
        }
        process.removeListener("uncaughtException", fallbackHandler);
    }
});

test("reportError dispatches a cancelable ErrorEvent when dispatchEvent exists", () => {
    const target = new EventTarget();
    let seenEvent = null;
    target.addEventListener("error", (event) => {
        seenEvent = event;
        event.preventDefault();
    });
    const previousDispatch = globalThis.dispatchEvent;
    globalThis.dispatchEvent = (event) => target.dispatchEvent(event);
    try {
        const err = new Error("boom-dispatch");
        assert.equal(reportError(err), undefined);
        assert.equal(seenEvent instanceof ErrorEvent, true);
        assert.equal(seenEvent.type, "error");
        assert.equal(seenEvent.error, err);
        assert.equal(seenEvent.message, "boom-dispatch");
        assert.equal(seenEvent.cancelable, true);
        assert.equal(seenEvent.defaultPrevented, true);
    } finally {
        if (previousDispatch === undefined) {
            delete globalThis.dispatchEvent;
        } else {
            globalThis.dispatchEvent = previousDispatch;
        }
    }
});

test("WinterTC globals resist prototype pollution and intrinsic tampering", async () => {
    Object.defineProperty(Object.prototype, "message", {
        value: "polluted-message",
        configurable: true,
        writable: true,
    });
    Object.defineProperty(Object.prototype, "userAgent", {
        value: "Polluted/1.0",
        configurable: true,
        writable: true,
    });
    Object.defineProperty(Object.prototype, "code", {
        value: 9999,
        configurable: true,
        writable: true,
    });
    Object.defineProperty(Object.prototype, "readable", {
        value: "polluted-readable",
        configurable: true,
        writable: true,
    });
    const originalTrunc = Math.trunc;
    let setterObserved = null;
    try {
        // Null-prototype dictionaries never consult the polluted chain.
        const nullProtoEvent = new ErrorEvent("error", Object.create(null));
        assert.equal(nullProtoEvent.message, "");
        assert.equal(nullProtoEvent.error, null);
        const nullProtoClose = new CloseEvent("close", Object.create(null));
        assert.equal(nullProtoClose.code, 0);
        assert.equal(nullProtoClose.reason, "");

        // Explicit dictionary members win over polluted prototypes.
        const explicit = new ErrorEvent("error", { message: "genuine", lineno: 3 });
        assert.equal(explicit.message, "genuine");
        assert.equal(explicit.lineno, 3);

        // Prototype getters are branded: pollution cannot mint fields.
        assert.equal(navigator.userAgent.startsWith("VaelJS/"), true);
        const cs = new CompressionStream("gzip");
        assert.equal(cs.readable instanceof ReadableStream, true);
        assert.throws(() => Object.create(CompressionStream.prototype).readable, isTypeError);
        assert.throws(() => Object.create(Navigator.prototype).userAgent, isTypeError);
        assert.throws(() => Object.create(ErrorEvent.prototype).message, isTypeError);

        // Boot-captured conversions ignore a tampered Math.trunc.
        Math.trunc = () => {
            throw new Error("poisoned trunc");
        };
        assert.equal(new ErrorEvent("error", { lineno: 7 }).lineno, 7);
        assert.equal(new CloseEvent("close", { code: 9 }).code, 9);

        // Array.prototype index setters are not consulted by the
        // dictionary/event construction paths under test.
        Object.defineProperty(Array.prototype, 0, {
            configurable: true,
            get() {
                return undefined;
            },
            set(value) {
                setterObserved = value;
            },
        });
        const armed = new ErrorEvent("error", { message: "armed", lineno: 1 });
        assert.equal(armed.message, "armed");
        const armedClose = new CloseEvent("close", { code: 1000 });
        assert.equal(armedClose.code, 1000);
        assert.equal(navigator.language, "en-US");
        assert.equal(setterObserved, null);
    } finally {
        Math.trunc = originalTrunc;
        delete Object.prototype.message;
        delete Object.prototype.userAgent;
        delete Object.prototype.code;
        delete Object.prototype.readable;
        delete Array.prototype[0];
    }

    // A full round-trip still works after the pollution attempt.
    const round = encoder.encode("post-pollution");
    const compressed = await compressAll("deflate", [round]);
    assert.deepEqual(await decompressAll("deflate", [compressed]), round);
});

test("reportError nested calls and throwing listeners reach the console fallback", () => {
    const originalError = console.error;
    const calls = [];
    console.error = (...args) => {
        calls.push(args.map((arg) => String(arg)).join(" "));
    };
    const target = new EventTarget();
    target.addEventListener("error", (event) => {
        const message = event.error && event.error.message;
        if (message === "outer-nested") {
            // Nested report while the outer report is dispatching:
            // must reach the non-recursive fallback, not vanish.
            reportError(new Error("inner-nested"));
        } else if (message === "outer-throw") {
            throw new Error("listener-threw");
        }
    });
    const previousDispatch = globalThis.dispatchEvent;
    globalThis.dispatchEvent = (event) => target.dispatchEvent(event);
    try {
        assert.equal(reportError(new Error("outer-nested")), undefined);
        assert.equal(
            calls.some((call) => call.includes("inner-nested")),
            true,
            `nested reportError must reach console fallback, saw ${JSON.stringify(calls)}`,
        );

        calls.length = 0;
        assert.equal(reportError(new Error("outer-throw")), undefined);
        assert.equal(
            calls.some((call) => call.includes("listener-threw")),
            true,
            `throwing listener must reach console fallback, saw ${JSON.stringify(calls)}`,
        );
    } finally {
        console.error = originalError;
        if (previousDispatch === undefined) {
            delete globalThis.dispatchEvent;
        } else {
            globalThis.dispatchEvent = previousDispatch;
        }
    }
});

test("TransformStream never reads symbol properties from a Proxy transformer", async () => {
    // Regression: the internal teardown hook must live in a private
    // WeakMap, not a symbol-keyed property on the transformer — a
    // Proxy must see zero symbol `get` traps for internal hooks.
    let symbolGets = 0;
    const target = {
        transform(chunk, controller) {
            controller.enqueue(chunk);
        },
    };
    const proxy = new Proxy(target, {
        get(t, prop, receiver) {
            if (typeof prop === "symbol") {
                symbolGets += 1;
            }
            return Reflect.get(t, prop, receiver);
        },
    });
    const ts = new TransformStream(proxy);
    assert.equal(symbolGets, 0, "TransformStream must not get symbol props from transformer");
    const writer = ts.writable.getWriter();
    const reader = ts.readable.getReader();
    const reading = reader.read();
    await writer.write("through-proxy");
    const { done, value } = await reading;
    assert.equal(done, false);
    assert.equal(value, "through-proxy");
    await writer.close();
    assert.equal((await reader.read()).done, true);
    assert.equal(symbolGets, 0, "no symbol get traps after write/read/close");
});

test("TransformStream/CompressionStream ignore Object.prototype readable/writable setters", async () => {
    // Regression: `readable`/`writable` must be installed with
    // boot-captured Object.defineProperty, not [[Set]], so a setter
    // planted on Object.prototype cannot intercept construction.
    let readableSetterCalls = 0;
    let writableSetterCalls = 0;
    Object.defineProperty(Object.prototype, "readable", {
        configurable: true,
        set() {
            readableSetterCalls += 1;
        },
    });
    Object.defineProperty(Object.prototype, "writable", {
        configurable: true,
        set() {
            writableSetterCalls += 1;
        },
    });
    try {
        const ts = new TransformStream();
        assert.equal(readableSetterCalls, 0, "readable setter must not run for TransformStream");
        assert.equal(writableSetterCalls, 0, "writable setter must not run for TransformStream");
        assert.equal(ts.readable instanceof ReadableStream, true);
        assert.equal(ts.writable instanceof WritableStream, true);
        assert.equal(Object.prototype.hasOwnProperty.call(ts, "readable"), true);
        assert.equal(Object.prototype.hasOwnProperty.call(ts, "writable"), true);

        const cs = new CompressionStream("gzip");
        assert.equal(readableSetterCalls, 0, "readable setter must not run for CompressionStream");
        assert.equal(writableSetterCalls, 0, "writable setter must not run for CompressionStream");
        assert.equal(cs.readable instanceof ReadableStream, true);
        assert.equal(cs.writable instanceof WritableStream, true);
        await cs.readable.cancel("setter-test-cleanup");
    } finally {
        delete Object.prototype.readable;
        delete Object.prototype.writable;
    }
    assert.equal(readableSetterCalls, 0);
    assert.equal(writableSetterCalls, 0);
});
