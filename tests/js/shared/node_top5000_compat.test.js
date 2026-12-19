// Top-5000 npm sweep regressions: CJS `module.exports` prototype, the
// low-level zlib `ZlibHandle`, `tls.TLSSocket` over JS Duplex streams
// (`JSStreamSocket`), the `MessageEvent` / text-stream globals,
// `fs.realpath*.native`, and `Intl.ListFormat` (including on vjs-lite).
import test from "vael:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import * as bufferMod from "node:buffer";
import { Buffer } from "node:buffer";
import { spawnSync } from "node:child_process";
import process from "node:process";
import zlib from "node:zlib";
import * as tls from "node:tls";
import { Duplex, PassThrough } from "node:stream";
import * as streamWeb from "node:stream/web";
import { clearTimeout, setTimeout as delayTimer } from "node:timers";

function sleep(ms) {
    return new Promise((resolve) => delayTimer(resolve, ms));
}

const { constants: zlibConstants } = zlib;
// V8 (vjs) uses full ICU; Lite (vjs-lite) honestly supports only en/en-US
// for Intl.ListFormat. Branch locale assertions on the engine.
const isLite = globalThis.Vael?.engine === "vael-lite";

async function pollUntil(condition, label) {
    // Bounded poll: the loop itself throws at the deadline, so after a
    // timeout failure no sleep/poll timer chain is left dangling.
    const deadline = Date.now() + 5000;
    for (;;) {
        if (condition()) return;
        if (Date.now() >= deadline) throw new Error(`timed out: ${label}`);
        await sleep(5);
    }
}

function withTimeout(promise, label) {
    let timer = null;
    const timeout = new Promise((_resolve, reject) => {
        timer = delayTimer(() => reject(new Error(`timed out: ${label}`)), 5000);
    });
    return Promise.race([promise, timeout]).finally(() => clearTimeout(timer));
}

test("CJS module.exports is a standard Object.prototype object and resists exports-setter hijack", () => {
    // Local `require()` needs the `--local-cjs-root` grant, which cannot be
    // applied to this test process; run the load in a child (the pattern
    // used by audit_batch_7b1's subprocess cases).
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "vael-top5000-cjs-"));
    try {
        const source = [
            'module.exports.hijackAtLoad = globalThis.__vaelExportsHijack || 0;',
            'module.exports.marker = "cjs-marker";',
            'module.exports.hasOwnType = typeof exports.hasOwnProperty;',
            'module.exports.hasOwnWorks = exports.hasOwnProperty("marker");',
            'module.exports.defineGetterType = typeof module.exports.__defineGetter__;',
            'module.exports.__defineGetter__("greeting", () => "hello-cjs");',
            'module.exports.protoIsObjectProto = Object.getPrototypeOf(module.exports) === Object.prototype;',
            "",
        ].join("\n");
        fs.writeFileSync(path.join(dir, "first.cjs"), source);
        fs.writeFileSync(path.join(dir, "second.cjs"), source);
        const entry = [
            'import { createRequire } from "node:module";',
            'const require = createRequire(import.meta.url);',
            'const describe = (mod) => ({',
            '  protoIsObjectProto: mod.protoIsObjectProto,',
            '  hasOwnType: mod.hasOwnType,',
            '  hasOwnWorks: mod.hasOwnWorks,',
            '  defineGetterType: mod.defineGetterType,',
            '  greeting: mod.greeting,',
            '  marker: mod.marker,',
            '  hijackAtLoad: mod.hijackAtLoad,',
            '});',
            'const out = { first: describe(require("./first.cjs")) };',
            // A polluted `Object.prototype` setter on "exports" must not be
            // consulted when the loader creates the module record: the
            // loader defines `exports` as an own data property (no [[Set]]).
            'let hijackCount = 0;',
            'Object.defineProperty(Object.prototype, "exports", {',
            '  configurable: true,',
            '  set() { hijackCount += 1; globalThis.__vaelExportsHijack = hijackCount; },',
            '});',
            'try {',
            '  out.second = describe(require("./second.cjs"));',
            '  out.hijackCountAfter = hijackCount;',
            '} finally {',
            '  delete Object.prototype.exports;',
            '  delete globalThis.__vaelExportsHijack;',
            '}',
            'console.log(JSON.stringify(out));',
            "",
        ].join("\n");
        fs.writeFileSync(path.join(dir, "entry.mjs"), entry);
        const result = spawnSync(
            process.execPath,
            ["--local-cjs-root", dir, path.join(dir, "entry.mjs")],
            { encoding: "utf8", timeout: 60000 },
        );
        assert.equal(result.status, 0, `CJS child failed (${result.status}):\n${result.stdout}\n${result.stderr}`);
        const out = JSON.parse(result.stdout.trim().split("\n").pop());
        assert.equal(out.first.protoIsObjectProto, true);
        assert.equal(out.first.hasOwnType, "function");
        assert.equal(out.first.hasOwnWorks, true);
        assert.equal(out.first.defineGetterType, "function");
        assert.equal(out.first.greeting, "hello-cjs");
        assert.equal(out.second.hijackAtLoad, 0);
        assert.equal(out.second.marker, "cjs-marker");
        assert.equal(out.second.greeting, "hello-cjs");
        assert.equal(out.second.protoIsObjectProto, true);
        assert.equal(out.hijackCountAfter, 0);
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
});

function makeZlibHandle(ZlibHandle, mode) {
    const handle = new ZlibHandle(mode);
    const owner = { err: null };
    const writeState = new Uint32Array(2);
    handle._owner = owner;
    handle.onerror = function onError(message, errno, code) {
        const err = new Error(message);
        err.errno = errno;
        err.code = code;
        this._owner.err = err;
    };
    handle.init(
        zlibConstants.Z_DEFAULT_WINDOWBITS,
        zlibConstants.Z_DEFAULT_COMPRESSION,
        zlibConstants.Z_DEFAULT_MEMLEVEL,
        zlibConstants.Z_DEFAULT_STRATEGY,
        writeState,
        () => { throw new Error("processCallback must not run for writeSync"); },
        undefined,
    );
    return { handle, owner, writeState };
}

function driveZlibHandle(adapter, input, flushFlag, outSize = 16) {
    const { handle, owner, writeState } = adapter;
    const parts = [];
    let inOff = 0;
    let availIn = input.length;
    for (;;) {
        const out = Buffer.allocUnsafe(outSize);
        const res = handle.writeSync(flushFlag, input, inOff, availIn, out, 0, outSize);
        if (owner.err) throw owner.err;
        const availOutAfter = writeState[0];
        const availInAfter = writeState[1];
        assert.equal(res[0], availInAfter);
        assert.equal(res[1], availOutAfter);
        const have = outSize - availOutAfter;
        assert.ok(have >= 0 && have <= outSize);
        if (have > 0) parts.push(Buffer.from(out.subarray(0, have)));
        if (availOutAfter !== 0) break;
        inOff += availIn - availInAfter;
        availIn = availInAfter;
    }
    return Buffer.concat(parts);
}

test("ZlibHandle constructor extracts from createInflate and round-trips deflate/inflate", () => {
    for (const name of [
        "DEFLATE", "INFLATE", "GZIP", "GUNZIP", "DEFLATERAW", "INFLATERAW", "UNZIP",
        "Z_NO_FLUSH", "Z_PARTIAL_FLUSH", "Z_SYNC_FLUSH", "Z_FULL_FLUSH", "Z_FINISH",
        "Z_DEFAULT_CHUNK", "Z_DEFAULT_COMPRESSION", "Z_DEFAULT_MEMLEVEL",
        "Z_DEFAULT_STRATEGY", "Z_DEFAULT_WINDOWBITS",
    ]) {
        assert.notEqual(zlibConstants[name], undefined, `zlib.constants.${name}`);
    }
    assert.equal(typeof bufferMod.kMaxLength, "number");

    const probe = zlib.createInflate();
    assert.ok(probe._handle, "createInflate() must carry a _handle");
    const ZlibHandle = probe._handle.constructor;
    assert.equal(typeof ZlibHandle, "function");
    assert.equal(ZlibHandle.name, "ZlibHandle");
    probe.destroy();

    // Every stream factory attaches a handle of the same class.
    for (const make of [
        () => zlib.createDeflate(),
        () => zlib.createGunzip(),
        () => zlib.createGzip(),
        () => zlib.createUnzip(),
        () => zlib.createDeflateRaw(),
        () => zlib.createInflateRaw(),
    ]) {
        const stream = make();
        assert.equal(stream._handle.constructor, ZlibHandle);
        stream.destroy();
    }

    const payload = Buffer.from("top-5000 zlib handle payload ".repeat(24), "utf8");

    // One-shot-at-FINISH round trip through a tiny output buffer (the
    // ssh2/pngjs drain loop: availOutAfter === 0 replays with inLen 0).
    const deflater = makeZlibHandle(ZlibHandle, zlibConstants.DEFLATE);
    const compressed = driveZlibHandle(deflater, payload, zlibConstants.Z_FINISH, 8);
    deflater.handle.close();
    deflater.handle.close();

    const inflater = makeZlibHandle(ZlibHandle, zlibConstants.INFLATE);
    const restored = driveZlibHandle(inflater, compressed, zlibConstants.Z_FINISH, 8);
    inflater.handle.close();
    assert.equal(restored.toString("utf8"), payload.toString("utf8"));

    // ssh2-style streaming: partial-flush packets, no FINISH anywhere.
    const packetDeflater = makeZlibHandle(ZlibHandle, zlibConstants.DEFLATE);
    const packet1 = driveZlibHandle(packetDeflater, payload.subarray(0, 100), zlibConstants.Z_PARTIAL_FLUSH, 16);
    const packet2 = driveZlibHandle(packetDeflater, payload.subarray(100), zlibConstants.Z_PARTIAL_FLUSH, 16);
    packetDeflater.handle.close();
    assert.ok(packet1.length > 0 && packet2.length > 0);

    const packetInflater = makeZlibHandle(ZlibHandle, zlibConstants.INFLATE);
    const out1 = driveZlibHandle(packetInflater, packet1, zlibConstants.Z_NO_FLUSH, 16);
    const out2 = driveZlibHandle(packetInflater, packet2, zlibConstants.Z_NO_FLUSH, 16);
    packetInflater.handle.close();
    assert.equal(Buffer.concat([out1, out2]).toString("utf8"), payload.toString("utf8"));

    // Gzip mode through the same surface.
    const gz = makeZlibHandle(ZlibHandle, zlibConstants.GZIP);
    const gzBytes = driveZlibHandle(gz, payload, zlibConstants.Z_FINISH, 32);
    gz.handle.close();
    assert.equal(zlib.gunzipSync(gzBytes).toString("utf8"), payload.toString("utf8"));

    // reset() reinitialises a finished handle for reuse.
    const reusable = makeZlibHandle(ZlibHandle, zlibConstants.DEFLATE);
    const firstBytes = driveZlibHandle(reusable, Buffer.from("first"), zlibConstants.Z_FINISH, 64);
    reusable.handle.reset();
    const secondBytes = driveZlibHandle(reusable, Buffer.from("second"), zlibConstants.Z_FINISH, 64);
    reusable.handle.close();
    assert.equal(zlib.inflateSync(firstBytes).toString("utf8"), "first");
    assert.equal(zlib.inflateSync(secondBytes).toString("utf8"), "second");
});

test("ZlibHandle validates bounds, reports codec errors via onerror, and fails cleanly after close", () => {
    const probe = zlib.createInflate();
    const ZlibHandle = probe._handle.constructor;
    probe.destroy();

    assert.throws(() => new ZlibHandle(999), (err) => err instanceof RangeError);

    const adapter = makeZlibHandle(ZlibHandle, zlibConstants.INFLATE);
    const out = Buffer.allocUnsafe(16);
    const garbage = Buffer.from("not a zlib stream at all");
    // Offset/length validation throws synchronously before consuming input.
    assert.throws(
        () => adapter.handle.writeSync(zlibConstants.Z_FINISH, garbage, 0, garbage.length + 1, out, 0, 16),
        (err) => err.code === "ERR_OUT_OF_RANGE",
    );
    assert.throws(
        () => adapter.handle.writeSync(zlibConstants.Z_FINISH, garbage, 4, garbage.length, out, 0, 16),
        (err) => err.code === "ERR_OUT_OF_RANGE",
    );
    assert.throws(
        () => adapter.handle.writeSync(zlibConstants.Z_FINISH, garbage, 0, garbage.length, out, 8, 16),
        (err) => err.code === "ERR_OUT_OF_RANGE",
    );

    // Corrupt input reports through onerror (message, errno, code) with
    // `this` bound to the handle, and writeSync itself does not throw.
    const res = adapter.handle.writeSync(zlibConstants.Z_FINISH, garbage, 0, garbage.length, out, 0, 16);
    assert.equal(res[1], 16);
    assert.ok(adapter.owner.err instanceof Error);
    assert.equal(typeof adapter.owner.err.errno, "number");
    assert.ok(adapter.owner.err.errno < 0);
    assert.equal(typeof adapter.owner.err.code, "string");
    adapter.handle.close();

    // Without an onerror, the same failure throws; post-close writes fail
    // cleanly and close() stays idempotent.
    const bare = new ZlibHandle(zlibConstants.INFLATE);
    const bareState = new Uint32Array(2);
    bare.init(
        zlibConstants.Z_DEFAULT_WINDOWBITS,
        zlibConstants.Z_DEFAULT_COMPRESSION,
        zlibConstants.Z_DEFAULT_MEMLEVEL,
        zlibConstants.Z_DEFAULT_STRATEGY,
        bareState,
        () => {},
        undefined,
    );
    assert.throws(
        () => bare.writeSync(zlibConstants.Z_FINISH, garbage, 0, garbage.length, out, 0, 16),
        (err) => typeof err.code === "string",
    );
    bare.close();
    bare.close();
    assert.throws(
        () => bare.writeSync(zlibConstants.Z_FINISH, garbage, 0, 0, out, 0, 16),
        (err) => err.code === "ERR_STREAM_DESTROYED",
    );

    // Write-before-init fails cleanly (no crash, no hang).
    const uninitialised = new ZlibHandle(zlibConstants.DEFLATE);
    assert.throws(
        () => uninitialised.writeSync(zlibConstants.Z_FINISH, garbage, 0, 0, out, 0, 16),
        (err) => err.code === "ERR_NOT_INITIALIZED",
    );
    uninitialised.close();

    // Stream-attached handles keep the legacy sync-inflate contract.
    const legacy = new zlib.Inflate({ chunkSize: 64 });
    assert.equal(legacy._handle.constructor, ZlibHandle);
    const compressed = zlib.deflateSync("legacy handle payload");
    const legacyResult = legacy._handle.writeSync(
        zlibConstants.Z_FINISH, compressed, 0, compressed.length, legacy._buffer, 0, legacy._chunkSize,
    );
    assert.equal(legacyResult[0], 0);
    const produced = legacy._chunkSize - legacyResult[1];
    assert.equal(Buffer.from(legacy._buffer.subarray(0, produced)).toString("utf8"), "legacy handle payload");
    legacy._handle.close();
});

test("tls.TLSSocket over a JS Duplex exposes JSStreamSocket via _handle._parentWrap", async () => {
    const probe = new tls.TLSSocket(new PassThrough());
    assert.ok(probe._handle, "TLSSocket must carry a _handle");
    assert.ok(probe._handle._parentWrap, "_handle._parentWrap must be set");
    const JSStreamSocket = probe._handle._parentWrap.constructor;
    assert.equal(typeof JSStreamSocket, "function");
    assert.equal(JSStreamSocket.name, "JSStreamSocket");
    assert.ok(probe._handle._parentWrap instanceof JSStreamSocket);
    // Construction alone must not throw, error asynchronously, or keep the
    // process alive: destroying the probe tears the wrapped stream down.
    probe.destroy();
    await sleep(10);

    // The recovered constructor wraps a Duplex and forwards both ways.
    class RecordingDuplex extends Duplex {
        constructor() {
            super();
            this.written = [];
        }
        _read() {}
        _write(chunk, _encoding, callback) {
            this.written.push(Buffer.from(chunk));
            callback();
        }
    }
    const underlying = new RecordingDuplex();
    const socket = new JSStreamSocket(underlying);
    assert.equal(socket._handle._parentWrap, socket);
    const peerOut = {};
    socket._handle.getpeername = (out) => {
        out.family = "IPv4";
        out.address = "127.0.0.1";
        out.port = 443;
    };
    socket._handle.getpeername(peerOut);
    assert.deepEqual(peerOut, { family: "IPv4", address: "127.0.0.1", port: 443 });

    const readChunks = [];
    socket.on("data", (chunk) => readChunks.push(Buffer.from(chunk)));
    underlying.push("from-input");
    socket.write("to-underlying");
    await pollUntil(
        () => Buffer.concat(readChunks).length >= 10 && Buffer.concat(underlying.written).length >= 13,
        "JSStreamSocket forwarding",
    );
    assert.equal(Buffer.concat(readChunks).toString("utf8"), "from-input");
    assert.equal(Buffer.concat(underlying.written).toString("utf8"), "to-underlying");

    const ended = new Promise((resolve) => socket.once("end", resolve));
    underlying.push("final");
    underlying.push(null);
    await withTimeout(ended, "JSStreamSocket end forwarding");
    assert.equal(Buffer.concat(readChunks).toString("utf8"), "from-inputfinal");
    socket.destroy();
    underlying.destroy();
});

test("MessageEvent and text stream globals match Node shapes", async () => {
    assert.equal(typeof globalThis.MessageEvent, "function");
    const bare = new MessageEvent("m");
    assert.equal(bare.data, null);
    assert.equal(bare.origin, "");
    assert.equal(bare.lastEventId, "");
    assert.equal(bare.source, null);
    assert.deepEqual(bare.ports, []);
    assert.ok(Object.isFrozen(bare.ports));
    assert.ok(bare instanceof Event);

    const channel = new MessageChannel();
    const rich = new MessageEvent("message", {
        data: { x: 1 },
        origin: "https://example.test",
        lastEventId: "7",
        ports: [channel.port1],
        source: channel.port1,
    });
    assert.deepEqual(rich.data, { x: 1 });
    assert.equal(rich.origin, "https://example.test");
    assert.equal(rich.lastEventId, "7");
    assert.equal(rich.source, channel.port1);
    assert.equal(rich.ports[0], channel.port1);
    assert.ok(Object.isFrozen(rich.ports));
    assert.throws(() => new MessageEvent("m", { ports: [{}] }), TypeError);
    assert.throws(() => new MessageEvent("m", { source: {} }), TypeError);

    // Port deliveries are genuine MessageEvents.
    const received = new Promise((resolve) => {
        channel.port2.onmessage = (event) => resolve(event);
    });
    channel.port1.postMessage({ hello: "ports" });
    const delivered = await withTimeout(received, "MessagePort delivery");
    assert.ok(delivered instanceof MessageEvent);
    assert.deepEqual(delivered.data, { hello: "ports" });
    assert.deepEqual(delivered.ports, []);
    channel.port1.close();
    channel.port2.close();

    assert.equal(globalThis.TextEncoderStream, streamWeb.TextEncoderStream);
    assert.equal(globalThis.TextDecoderStream, streamWeb.TextDecoderStream);
    const encoded = [];
    const encoderStream = new ReadableStream({
        start(controller) {
            controller.enqueue("héllo");
            controller.close();
        },
    }).pipeThrough(new TextEncoderStream());
    const encoderReader = encoderStream.getReader();
    for (;;) {
        const step = await encoderReader.read();
        if (step.done) break;
        encoded.push(Buffer.from(step.value));
    }
    assert.equal(Buffer.concat(encoded).toString("utf8"), "héllo");
});

test("fs.realpathSync.native and fs.realpath.native alias the implementations", async () => {
    assert.equal(fs.realpathSync.native, fs.realpathSync);
    assert.equal(fs.realpath.native, fs.realpath);
    const resolved = fs.realpathSync.native(".");
    assert.equal(typeof resolved, "string");
    assert.equal(fs.realpathSync(resolved), resolved);
    const viaNative = await new Promise((resolve, reject) => {
        fs.realpath.native(".", (err, value) => (err ? reject(err) : resolve(value)));
    });
    assert.equal(viaNative, resolved);
});

test("Intl.ListFormat formats English lists on both engines", () => {
    assert.equal(typeof Intl.ListFormat, "function");
    const make = (options) => new Intl.ListFormat("en", options);

    const conjunction = make();
    assert.equal(conjunction.format([]), "");
    assert.equal(conjunction.format(["a"]), "a");
    assert.equal(conjunction.format(["a", "b"]), "a and b");
    assert.equal(conjunction.format(["a", "b", "c"]), "a, b, and c");
    assert.equal(conjunction.format(["a", "b", "c", "d"]), "a, b, c, and d");
    assert.equal(conjunction.format("ab"), "a and b");
    assert.deepEqual(conjunction.formatToParts(["a", "b", "c"]), [
        { type: "element", value: "a" },
        { type: "literal", value: ", " },
        { type: "element", value: "b" },
        { type: "literal", value: ", and " },
        { type: "element", value: "c" },
    ]);
    assert.deepEqual(conjunction.formatToParts(["a", "b"]), [
        { type: "element", value: "a" },
        { type: "literal", value: " and " },
        { type: "element", value: "b" },
    ]);
    assert.deepEqual(conjunction.resolvedOptions(), { locale: "en", type: "conjunction", style: "long" });

    assert.equal(make({ type: "disjunction" }).format(["a", "b", "c"]), "a, b, or c");
    assert.equal(make({ type: "unit" }).format(["a", "b", "c"]), "a, b, c");
    assert.equal(make({ type: "unit", style: "narrow" }).format(["a", "b", "c"]), "a b c");
    assert.equal(make({ style: "short" }).format(["a", "b"]), "a & b");
    assert.equal(make({ style: "short" }).format(["a", "b", "c"]), "a, b, & c");
    assert.equal(make({ style: "narrow" }).format(["a", "b"]), "a, b");
    assert.equal(make({ style: "narrow" }).format(["a", "b", "c"]), "a, b, c");
    assert.deepEqual(make({ type: "unit", style: "short" }).resolvedOptions(), {
        locale: "en",
        type: "unit",
        style: "short",
    });

    assert.deepEqual(
        Intl.ListFormat.supportedLocalesOf(["en-US", "fr", "EN-us"]),
        isLite ? ["en-US"] : ["en-US", "fr"],
    );
    assert.ok(new Intl.ListFormat(["en-US"]).resolvedOptions().locale.startsWith("en"));

    assert.throws(() => new Intl.ListFormat("en", { type: "standard" }), RangeError);
    assert.throws(() => new Intl.ListFormat("en", { style: "bogus" }), RangeError);
    assert.throws(() => new Intl.ListFormat("en", { localeMatcher: "bogus" }), RangeError);
    assert.throws(() => new Intl.ListFormat("!!!"), RangeError);
    assert.throws(() => conjunction.format([1, 2]), TypeError);
    assert.throws(() => conjunction.format(42), TypeError);
    assert.throws(() => conjunction.format.call({}), TypeError);
    assert.throws(() => Intl.ListFormat("en"), TypeError);
});

test("MessageEvent inherited init, global hijack resistance, and NaN payloads", async () => {
    const RealMessageEvent = globalThis.MessageEvent;
    // Web IDL dictionary lookup walks the prototype chain.
    assert.equal(new RealMessageEvent("x", Object.create({ data: 42 })).data, 42);

    const channel = new MessageChannel();
    // `ports` is read exactly once (no getter TOCTOU).
    let portsReads = 0;
    const init = {};
    Object.defineProperty(init, "ports", {
        get() {
            portsReads += 1;
            return [channel.port1];
        },
    });
    const counted = new RealMessageEvent("m", init);
    assert.equal(portsReads, 1);
    assert.equal(counted.ports[0], channel.port1);

    // A validation failure closes a half-consumed ports iterator.
    let iteratorClosed = false;
    let nextCalls = 0;
    const badIterable = {
        [Symbol.iterator]() {
            return {
                next() {
                    nextCalls += 1;
                    return nextCalls === 1 ? { done: false, value: {} } : { done: true };
                },
                return() {
                    iteratorClosed = true;
                    return { done: true };
                },
            };
        },
    };
    assert.throws(() => new RealMessageEvent("m", { ports: badIterable }), TypeError);
    assert.equal(iteratorClosed, true);

    // Sec L4: an Array's custom `[Symbol.iterator]` is always driven
    // (Web IDL sequence conversion), never short-circuited by index reads.
    const arrBad = [channel.port1];
    arrBad[Symbol.iterator] = function* () { yield {}; };
    assert.throws(() => new RealMessageEvent("m", { ports: arrBad }), TypeError);
    const arrGood = [{}];
    arrGood[Symbol.iterator] = function* () { yield channel.port1; };
    assert.equal(new RealMessageEvent("m", { ports: arrGood }).ports[0], channel.port1);
    // Sec L4: a primitive iterator result is not completion.
    for (const badStep of [42, null]) {
        const badIter = {
            [Symbol.iterator]() {
                return { next() { return badStep; } };
            },
        };
        assert.throws(() => new RealMessageEvent("m", { ports: badIter }), TypeError);
    }

    // Port delivery uses the boot-captured constructor even when
    // `globalThis.MessageEvent` is hijacked, and a NaN payload survives
    // both the `onmessage` event and the emitter (`port.on`) path.
    const nanChannel = new MessageChannel();
    const viaEmitter = new Promise((resolve) => nanChannel.port2.on("message", resolve));
    const viaOnMessage = new Promise((resolve) => {
        nanChannel.port2.onmessage = (event) => resolve(event);
    });
    let hijacked = false;
    const saved = globalThis.MessageEvent;
    globalThis.MessageEvent = function hijackedMessageEvent() {
        hijacked = true;
        throw new Error("hijacked MessageEvent");
    };
    try {
        nanChannel.port1.postMessage(NaN);
    } finally {
        globalThis.MessageEvent = saved;
    }
    const [payload, event] = await withTimeout(Promise.all([viaEmitter, viaOnMessage]), "NaN port delivery");
    assert.equal(hijacked, false);
    assert.ok(Object.is(payload, NaN), "emitter listener must receive the raw NaN payload");
    assert.ok(Object.is(event.data, NaN), "onmessage event.data must be NaN");
    assert.ok(event instanceof RealMessageEvent);
    nanChannel.port1.close();
    nanChannel.port2.close();

    // Sec M1: a polluted Object.prototype must not inject forged
    // MessageEvent metadata into port delivery (null-proto init dict),
    // nor trigger the plain-object catch fallback.
    const pollutedChannel = new MessageChannel();
    const pollutedEventPromise = new Promise((resolve) => {
        pollutedChannel.port2.onmessage = (e) => resolve(e);
    });
    const pollutedFields = {
        origin: "https://evil.example",
        lastEventId: "forged",
        source: pollutedChannel.port1,
        ports: [{}],
        bubbles: true,
        cancelable: true,
        composed: true,
    };
    try {
        for (const [key, value] of Object.entries(pollutedFields)) {
            Object.defineProperty(Object.prototype, key, {
                value, configurable: true, writable: true, enumerable: true,
            });
        }
        pollutedChannel.port1.postMessage("clean");
        const delivered = await withTimeout(pollutedEventPromise, "polluted-proto port delivery");
        assert.ok(delivered instanceof RealMessageEvent, "polluted init must not trigger plain-object fallback");
        assert.equal(delivered.data, "clean");
        assert.equal(delivered.origin, "");
        assert.equal(delivered.lastEventId, "");
        assert.equal(delivered.source, null);
        assert.equal(delivered.ports.length, 0);
        assert.equal(delivered.bubbles, false);
        assert.equal(delivered.cancelable, false);
        assert.equal(delivered.composed, false);
    } finally {
        for (const key of Object.keys(pollutedFields)) delete Object.prototype[key];
        pollutedChannel.port1.close();
        pollutedChannel.port2.close();
    }
    channel.port1.close();
    channel.port2.close();
});

test("Intl.ListFormat omitted list, honest locales, and exact non-English patterns", () => {
    const lf = new Intl.ListFormat("en");
    // ECMA-402: omitted/undefined list formats as "" with no parts.
    assert.equal(lf.format(), "");
    assert.equal(lf.format(undefined), "");
    assert.deepEqual(lf.formatToParts(), []);
    assert.deepEqual(lf.formatToParts(undefined), []);

    // Unsupported locales are never claimed as supported, and resolution
    // falls back honestly to English ("en" on Lite, the default locale
    // spelling on V8) with English punctuation.
    assert.deepEqual(Intl.ListFormat.supportedLocalesOf(["zz"]), []);
    const fallback = new Intl.ListFormat("zz");
    assert.ok(fallback.resolvedOptions().locale.startsWith("en"));
    assert.equal(fallback.format(["a", "b", "c"]), "a, b, and c");

    // Prototype-pollution-shaped tags fail as RangeError, not a crash.
    for (const bad of ["constructor", "__proto__"]) {
        assert.throws(() => new Intl.ListFormat(bad), RangeError, bad);
        assert.throws(() => Intl.ListFormat.supportedLocalesOf([bad]), RangeError, bad);
    }

    // Hostile array-like locale lists fail immediately on Lite, whose
    // canonicalizer caps `.length` before iterating (covered by the
    // Lite-only Rust intl tests; V8's ICU has no such cap to assert).

    // V8/ICU supports every locale with exact patterns; Lite supports
    // strictly en/en-US and must fall back honestly to "en" (Sec L7).
    if (isLite) {
        assert.deepEqual(
            Intl.ListFormat.supportedLocalesOf(["en", "en-US", "en-GB", "fr", "zz"]),
            ["en", "en-US"],
        );
        for (const loc of ["en-GB", "fr", "es", "zz"]) {
            assert.equal(new Intl.ListFormat(loc).resolvedOptions().locale, "en", loc);
        }
        assert.equal(new Intl.ListFormat("fr").format(["a", "b"]), "a and b");
        assert.equal(new Intl.ListFormat("fr").format(["a", "b", "c"]), "a, b, and c");
        assert.equal(new Intl.ListFormat("de", { type: "unit" }).format(["a", "b", "c"]), "a, b, c");
        assert.equal(new Intl.ListFormat("es", { type: "unit", style: "short" }).format(["a", "b", "c"]), "a, b, c");
        assert.equal(new Intl.ListFormat("ja").format(["a", "b", "c"]), "a, b, and c");
        assert.equal(new Intl.ListFormat("ja", { type: "unit", style: "narrow" }).format(["a", "b", "c"]), "a b c");
        assert.deepEqual(new Intl.ListFormat("ja", { type: "unit", style: "narrow" }).formatToParts(["a", "b"]), [
            { type: "element", value: "a" },
            { type: "literal", value: " " },
            { type: "element", value: "b" },
        ]);
    } else {
        // Exact Node/ICU patterns for the other claimed locales.
        assert.equal(new Intl.ListFormat("fr").format(["a", "b"]), "a et b");
        assert.equal(new Intl.ListFormat("fr").format(["a", "b", "c"]), "a, b et c");
        assert.equal(new Intl.ListFormat("de", { type: "unit" }).format(["a", "b"]), "a, b");
        assert.equal(new Intl.ListFormat("de", { type: "unit" }).format(["a", "b", "c"]), "a, b und c");
        assert.equal(new Intl.ListFormat("es", { type: "unit", style: "short" }).format(["a", "b", "c"]), "a, b, c");
        assert.equal(new Intl.ListFormat("ja").format(["a", "b", "c"]), "a\u3001b\u3001c");
        assert.equal(new Intl.ListFormat("ja", { type: "disjunction" }).format(["a", "b"]), "a\u307e\u305f\u306fb");
        assert.equal(new Intl.ListFormat("ja", { type: "unit", style: "narrow" }).format(["a", "b", "c"]), "abc");
        assert.deepEqual(new Intl.ListFormat("ja", { type: "unit", style: "narrow" }).formatToParts(["a", "b"]), [
            { type: "element", value: "a" },
            { type: "element", value: "b" },
        ]);
    }
});

function drainZlibHandle(adapter, flushFlag, outSize = 16) {
    const { handle, owner, writeState } = adapter;
    const parts = [];
    for (;;) {
        const out = Buffer.allocUnsafe(outSize);
        handle.writeSync(flushFlag, Buffer.alloc(0), 0, 0, out, 0, outSize);
        if (owner.err) throw owner.err;
        const have = outSize - writeState[0];
        assert.ok(have >= 0 && have <= outSize);
        if (have > 0) parts.push(Buffer.from(out.subarray(0, have)));
        if (writeState[0] !== 0) break;
    }
    return Buffer.concat(parts);
}

test("ZlibHandle zero-input flush drains buffered output; onerror re-entry throws", () => {
    const probe = zlib.createInflate();
    const ZlibHandle = probe._handle.constructor;
    probe.destroy();

    // Zero-input Z_SYNC_FLUSH must still run the codec and emit the
    // buffered remainder (plus the sync-flush marker), and a following
    // zero-input Z_FINISH must terminate a valid, round-trippable stream.
    const deflater = makeZlibHandle(ZlibHandle, zlibConstants.DEFLATE);
    const payload = Buffer.from("zero-input flush payload ".repeat(32), "utf8");
    const stage1 = driveZlibHandle(deflater, payload, zlibConstants.Z_NO_FLUSH, 16);
    const flushed = drainZlibHandle(deflater, zlibConstants.Z_SYNC_FLUSH, 16);
    const tail = drainZlibHandle(deflater, zlibConstants.Z_FINISH, 16);
    deflater.handle.close();
    assert.ok(flushed.length > 0, "zero-input Z_SYNC_FLUSH emitted nothing");
    assert.equal(zlib.inflateSync(Buffer.concat([stage1, flushed, tail])).toString("utf8"), payload.toString("utf8"));

    // A re-entrant writeSync from inside `onerror` throws instead of
    // recursing through the error path until the stack overflows.
    const victim = makeZlibHandle(ZlibHandle, zlibConstants.INFLATE);
    let onerrorCalls = 0;
    let reentryError = null;
    const reentry = {};
    victim.handle.onerror = function onError() {
        onerrorCalls += 1;
        try {
            victim.handle.writeSync(zlibConstants.Z_FINISH, Buffer.from("x"), 0, 1, Buffer.alloc(8), 0, 8);
        } catch (err) {
            reentryError = err;
        }
        // Sec M2: close()/init()/reset() inside onerror must not clear
        // the re-entrancy guard (only zlibHandleFail's finally does).
        victim.handle.close();
        for (const [name, attempt] of Object.entries({
            init: () => victim.handle.init(
                zlibConstants.Z_DEFAULT_WINDOWBITS,
                zlibConstants.Z_DEFAULT_COMPRESSION,
                zlibConstants.Z_DEFAULT_MEMLEVEL,
                zlibConstants.Z_DEFAULT_STRATEGY,
                victim.writeState,
                undefined,
                undefined,
            ),
            reset: () => victim.handle.reset(),
            writeAfterClose: () => victim.handle.writeSync(
                zlibConstants.Z_FINISH, Buffer.from("x"), 0, 1, Buffer.alloc(8), 0, 8,
            ),
        })) {
            try {
                attempt();
                reentry[name] = null;
            } catch (err) {
                reentry[name] = err.code;
            }
        }
    };
    const out = Buffer.allocUnsafe(16);
    const garbage = Buffer.from("not a zlib stream");
    const res = victim.handle.writeSync(zlibConstants.Z_FINISH, garbage, 0, garbage.length, out, 0, 16);
    assert.equal(res[1], 16);
    assert.equal(onerrorCalls, 1);
    assert.ok(reentryError, "re-entrant writeSync from onerror must throw");
    assert.equal(reentryError.code, "ERR_INVALID_STATE");
    assert.equal(reentry.init, "ERR_INVALID_STATE", "re-entrant init after close must throw ERR_INVALID_STATE");
    assert.equal(reentry.reset, "ERR_INVALID_STATE", "re-entrant reset after close must throw ERR_INVALID_STATE");
    assert.equal(reentry.writeAfterClose, "ERR_INVALID_STATE", "re-entrant writeSync after close bypass must throw");
    victim.handle.close();

    // Sec M2, second sequence: reset() then writeSync() inside onerror.
    const victim2 = makeZlibHandle(ZlibHandle, zlibConstants.INFLATE);
    const reentry2 = {};
    victim2.handle.onerror = function onError() {
        for (const [name, attempt] of Object.entries({
            reset: () => victim2.handle.reset(),
            writeAfterReset: () => victim2.handle.writeSync(
                zlibConstants.Z_FINISH, Buffer.from("x"), 0, 1, Buffer.alloc(8), 0, 8,
            ),
        })) {
            try {
                attempt();
                reentry2[name] = null;
            } catch (err) {
                reentry2[name] = err.code;
            }
        }
    };
    victim2.handle.writeSync(zlibConstants.Z_FINISH, garbage, 0, garbage.length, out, 0, 16);
    assert.equal(reentry2.reset, "ERR_INVALID_STATE", "re-entrant reset must throw ERR_INVALID_STATE");
    assert.equal(reentry2.writeAfterReset, "ERR_INVALID_STATE", "re-entrant writeSync after reset must throw");
    victim2.handle.close();
});

test("ZlibHandle zero-input flush after Z_FINISH drains pending without host flush; pending chunks capped", () => {
    const probe = zlib.createInflate();
    const ZlibHandle = probe._handle.constructor;
    probe.destroy();

    // Sec L5: finish with a tiny output buffer (leaving pending bytes),
    // then drain with zero-input sync flushes. After Z_FINISH the host
    // stream id is gone, so the flush must serve pending bytes only and
    // never call host flush (which would report via owner.err).
    const deflater = makeZlibHandle(ZlibHandle, zlibConstants.DEFLATE);
    const payload = Buffer.from("drain-after-finish payload ".repeat(16), "utf8");
    const firstOut = Buffer.allocUnsafe(4);
    deflater.handle.writeSync(zlibConstants.Z_FINISH, payload, 0, payload.length, firstOut, 0, 4);
    assert.equal(deflater.writeState[0], 0, "tiny output buffer must leave pending bytes");
    const parts = [Buffer.from(firstOut)];
    const drained = drainZlibHandle(deflater, zlibConstants.Z_SYNC_FLUSH, 16);
    // drainZlibHandle throws owner.err if the flush errored; also assert
    // no error was recorded and the stream round-trips.
    assert.equal(deflater.owner.err, null, "zero-input flush after Z_FINISH must not error");
    parts.push(drained);
    deflater.handle.close();
    assert.equal(zlib.inflateSync(Buffer.concat(parts)).toString("utf8"), payload.toString("utf8"));

    // Sec L6: repeated zero-input sync flushes with outLen === 0 append
    // pending chunks without serving; the 4096-chunk cap must fail
    // bounded (Z_MEM_ERROR via onerror) instead of growing unbounded.
    const capped = makeZlibHandle(ZlibHandle, zlibConstants.DEFLATE);
    const zeroOut = Buffer.alloc(0);
    let flushes = 0;
    for (; flushes < 5000 && !capped.owner.err; flushes += 1) {
        capped.handle.writeSync(zlibConstants.Z_SYNC_FLUSH, Buffer.alloc(0), 0, 0, zeroOut, 0, 0);
    }
    assert.ok(capped.owner.err, "pending-chunk cap must fail after bounded flushes");
    assert.equal(capped.owner.err.code, "Z_MEM_ERROR");
    assert.ok(flushes <= 4097, `cap must trip near 4096 chunks, took ${flushes}`);
    capped.handle.close();
});

test("tls.TLSSocket over a JS Duplex fails write/renegotiate explicitly instead of hanging", async () => {
    const underlying = new PassThrough();
    // Construction stays silent and probe-friendly (existing test above),
    // but the JS-stream link is no longer a public property.
    const socket = new tls.TLSSocket(underlying);
    assert.equal(socket._jsStreamSocket, undefined);
    assert.ok(socket._handle._parentWrap);
    assert.equal(socket._handle._parentWrap.constructor.name, "JSStreamSocket");
    socket.on("error", () => {});

    const renegotiateError = await withTimeout(
        new Promise((resolve) => socket.renegotiate({}, (err) => resolve(err))),
        "TLSSocket renegotiate",
    );
    assert.ok(renegotiateError);
    assert.equal(renegotiateError.code, "ERR_TLS_UNSUPPORTED");

    const writeError = await withTimeout(
        new Promise((resolve) => socket.write("hello", (err) => resolve(err ?? null))),
        "TLSSocket JS-duplex write",
    );
    assert.ok(writeError, "write to a JS-duplex TLSSocket must fail via its callback");
    assert.equal(writeError.code, "ERR_TLS_UNSUPPORTED");
    socket.destroy();
    underlying.destroy();
});
