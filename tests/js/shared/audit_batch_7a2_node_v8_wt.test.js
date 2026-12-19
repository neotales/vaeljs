// Audit Batch 7A-2: node:v8 (NV8-01..NV8-21) and node:worker_threads
// (NWT-01..NWT-16) regression coverage. Runs on both engines
// (vjs / vjs-lite); engine-specific expectations are branched via
// the heap-space idiom used by the shared node-builtins fixture.
import test from "vael:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { Buffer } from "node:buffer";
import { createRequire } from "node:module";
import v8 from "node:v8";
import {
    BroadcastChannel,
    Worker,
    getEnvironmentData,
    setEnvironmentData,
} from "node:worker_threads";

const isLite = v8.getHeapSpaceStatistics().length === 0;
const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function workerRoundtrip(source, message, options = {}) {
    const worker = new Worker(source, { eval: true, ...options });
    try {
        const resultPromise = new Promise((resolve, reject) => {
            worker.once("message", resolve);
            worker.once("error", reject);
            worker.once("exit", (code) => {
                if (code !== 0) reject(new Error("worker exited " + code));
            });
        });
        if (message !== undefined) worker.postMessage(message);
        return await resultPromise;
    } finally {
        await worker.terminate().catch(() => {});
    }
}

function codeOf(fn) {
    try {
        fn();
        return null;
    } catch (error) {
        return error && error.code ? error.code : undefined;
    }
}

// ---------------------------------------------------------------------------
// NV8-01: Lite serializer must not trust overridable Map/Set iteration
// or Date/RegExp accessors (and the V8 backend must agree).
// ---------------------------------------------------------------------------

test("NV8-01: Map/Set subclasses cannot lie about size or iteration", () => {
    class EvilMap extends Map {
        get size() { return 99; }
        [Symbol.iterator]() { throw new Error("evil iterator"); }
        entries() { throw new Error("evil entries"); }
    }
    const m = new EvilMap();
    m.set("a", 1);
    const dm = v8.deserialize(v8.serialize(m));
    assert.ok(dm instanceof Map);
    assert.equal(dm.size, 1);
    assert.equal(dm.get("a"), 1);

    class EvilMap2 extends Map {
        get size() { return 0; }
        [Symbol.iterator]() {
            let i = 0;
            return { next: () => ({ done: false, value: [i++, 1] }) };
        }
    }
    const m2 = new EvilMap2();
    m2.set("only", 7);
    const dm2 = v8.deserialize(v8.serialize(m2));
    assert.equal(dm2.size, 1);
    assert.equal(dm2.get("only"), 7);

    class EvilSet extends Set {
        get size() { return 0; }
    }
    const s = new EvilSet();
    s.add("x");
    const ds = v8.deserialize(v8.serialize(s));
    assert.ok(ds instanceof Set);
    assert.equal(ds.size, 1);
    assert.ok(ds.has("x"));
});

test("NV8-01: Date/RegExp subclass accessors are ignored", () => {
    class EvilDate extends Date {
        getTime() { return 0; }
    }
    const d = v8.deserialize(v8.serialize(new EvilDate(123456)));
    assert.equal(d.getTime(), 123456);

    class EvilRegExp extends RegExp {
        get source() { return "evil"; }
        get flags() { return ""; }
    }
    const r = v8.deserialize(v8.serialize(new EvilRegExp("good", "gi")));
    assert.equal(r.source, "good");
    assert.equal(r.flags, "gi");
});

// ---------------------------------------------------------------------------
// NV8-02: mutable built-in lookups must not hijack (de)serialization.
// ---------------------------------------------------------------------------

test("NV8-02: Buffer.from tampering does not affect serialize", () => {
    const original = Buffer.from;
    let out;
    Buffer.from = () => "PWNED";
    try {
        out = v8.serialize({ a: 1 });
    } finally {
        Buffer.from = original;
    }
    assert.ok(Buffer.isBuffer(out));
    assert.equal(v8.deserialize(out).a, 1);
});

test("NV8-02: Lite DataView/BigInt/Map/Set tampering is ignored", () => {
    const saved = {
        dvGet: DataView.prototype.getUint32,
        dvSet: DataView.prototype.setUint32,
        bigToString: BigInt.prototype.toString,
        mapSet: Map.prototype.set,
        setAdd: Set.prototype.add,
    };
    let numberResult;
    let bigintResult;
    let mapSize;
    let setSize;
    // Build fixtures before tampering: Map/Set constructors in these
    // engines consult the (tamperable) prototype methods themselves.
    const mapFixture = new Map([["a", 1]]);
    const setFixture = new Set([1]);
    try {
        DataView.prototype.getUint32 = () => 0;
        DataView.prototype.setUint32 = () => {};
        BigInt.prototype.toString = () => "ff";
        Map.prototype.set = function () { return this; };
        Set.prototype.add = function () { return this; };
        numberResult = v8.deserialize(v8.serialize(0x12345678));
        bigintResult = v8.deserialize(v8.serialize(1n));
        mapSize = v8.deserialize(v8.serialize(mapFixture)).size;
        setSize = v8.deserialize(v8.serialize(setFixture)).size;
    } finally {
        DataView.prototype.getUint32 = saved.dvGet;
        DataView.prototype.setUint32 = saved.dvSet;
        BigInt.prototype.toString = saved.bigToString;
        Map.prototype.set = saved.mapSet;
        Set.prototype.add = saved.setAdd;
    }
    assert.equal(numberResult, 0x12345678);
    assert.equal(bigintResult, 1n);
    assert.equal(mapSize, 1);
    assert.equal(setSize, 1);
});

// ---------------------------------------------------------------------------
// NV8-03: proxies are rejected on both engines.
// ---------------------------------------------------------------------------

test("NV8-03: Proxy values cannot be serialized", () => {
    assert.throws(() => v8.serialize(new Proxy({ a: 1 }, {})));
    assert.throws(() => v8.serialize(new Proxy([1], {})));
});

// ---------------------------------------------------------------------------
// NV8-04 / NV8-05 / NV8-06 / NV8-07: bulk paths and per-field ops.
// ---------------------------------------------------------------------------

test("NV8-04: large and lone-surrogate strings round-trip exactly", () => {
    const big = "a".repeat(200000) + "☃".repeat(5000) + "\ud800x";
    const started = Date.now();
    const back = v8.deserialize(v8.serialize(big));
    assert.equal(back, big);
    assert.ok(Date.now() - started < 10000, "large string round-trip too slow");
    assert.equal(v8.deserialize(v8.serialize("\ud800")), "\ud800");
});

test("NV8-05: getHeapStatistics shape with a populated heap", () => {
    const keep = [];
    for (let i = 0; i < 20000; i += 1) keep.push({ i });
    try {
        for (let i = 0; i < 20; i += 1) {
            const stats = v8.getHeapStatistics();
            assert.equal(typeof stats.used_heap_size, "number");
            assert.equal(typeof stats.total_heap_size, "number");
            assert.equal(typeof stats.heap_size_limit, "number");
        }
    } finally {
        keep.length = 0;
    }
});

test("NV8-06: per-field Serializer/Deserializer round-trip", () => {
    const writer = new v8.Serializer();
    writer.writeHeader();
    writer.writeUint32(0xffffffff);
    writer.writeUint64(0x87654321, 0xff00);
    writer.writeDouble(-3.5);
    writer.writeRawBytes(new Uint8Array([9, 2, 255]));
    writer.writeValue({ ok: true });
    const reader = new v8.Deserializer(writer.releaseBuffer());
    assert.ok(reader.readHeader());
    assert.ok(reader.getWireFormatVersion() > 0);
    assert.equal(reader.readUint32(), 0xffffffff);
    assert.deepEqual(reader.readUint64(), [0x87654321, 0xff00]);
    assert.equal(reader.readDouble(), -3.5);
    assert.deepEqual(Array.from(reader.readRawBytes(3)), [9, 2, 255]);
    assert.deepEqual(reader.readValue(), { ok: true });
});

test("NV8-07: many registered transfers resolve by identity", () => {
    const buffers = [];
    for (let i = 0; i < 40; i += 1) buffers.push(new ArrayBuffer(8));
    const writer = new v8.Serializer();
    writer.writeHeader();
    for (let i = 0; i < buffers.length; i += 1) writer.transferArrayBuffer(i + 1, buffers[i]);
    writer.writeValue({ target: buffers[39], other: buffers[0] });
    const reader = new v8.Deserializer(writer.releaseBuffer());
    for (let i = 0; i < buffers.length; i += 1) reader.transferArrayBuffer(i + 1, buffers[i]);
    reader.readHeader();
    const value = reader.readValue();
    assert.equal(value.target, buffers[39]);
    assert.equal(value.other, buffers[0]);
});

// ---------------------------------------------------------------------------
// NV8-08 / NV8-09: cap enforcement and buffer handling.
// ---------------------------------------------------------------------------

test("NV8-08: oversized values are rejected with ERR_OUT_OF_RANGE", () => {
    assert.throws(() => v8.serialize("x".repeat(33 * 1024 * 1024)), { code: "ERR_OUT_OF_RANGE" });
    assert.throws(() => v8.serialize(new ArrayBuffer(33 * 1024 * 1024)), RangeError);
});

test("NV8-09: releaseBuffer returns an owned Buffer that stays stable", () => {
    const writer = new v8.Serializer();
    writer.writeHeader();
    writer.writeValue({ v: 1 });
    const first = writer.releaseBuffer();
    assert.ok(Buffer.isBuffer(first));
    const snapshot = Buffer.from(first);
    writer.writeHeader();
    writer.writeValue({ v: 2 });
    const second = writer.releaseBuffer();
    assert.ok(Buffer.isBuffer(second));
    assert.ok(first.equals(snapshot), "first release must not mutate on reuse");
    if (isLite) {
        // Lite clears transfer registrations on release (NV8-09): the
        // buffer now encodes as a copy, not a transferred reference.
        const buf = new ArrayBuffer(4);
        const w2 = new v8.Serializer();
        w2.writeHeader();
        w2.transferArrayBuffer(7, buf);
        w2.releaseBuffer();
        w2.writeHeader();
        w2.writeValue({ buf });
        const r2 = new v8.Deserializer(w2.releaseBuffer());
        r2.readHeader();
        const decoded = r2.readValue();
        assert.notEqual(decoded.buf, buf);
        assert.equal(decoded.buf.byteLength, 4);
    }
});

// ---------------------------------------------------------------------------
// NV8-10: V8 wire format is downgraded to version 15 for Node v26.
// ---------------------------------------------------------------------------

test("NV8-10: wire format version matches the engine contract", () => {
    if (isLite) {
        const reader = new v8.Deserializer(v8.serialize(1));
        reader.readHeader();
        assert.equal(reader.getWireFormatVersion(), 1);
    } else {
        const bytes = v8.serialize({ x: 42 });
        assert.equal(bytes[0], 0xff);
        assert.equal(bytes[1], 0x0f);
        assert.equal(bytes.toString("hex").slice(4), "6f22017849547b01");
        // Node v26 sample payloads decode.
        assert.equal(v8.deserialize(Buffer.from("ff0f6f22017849547b01", "hex")).x, 42);
        const reader = new v8.Deserializer(bytes);
        reader.readHeader();
        assert.equal(reader.getWireFormatVersion(), 15);
    }
});

// ---------------------------------------------------------------------------
// NV8-11: heap/heap-query API surface exists with documented stubs.
// ---------------------------------------------------------------------------

test("NV8-11: heap APIs are present with consistent behavior", () => {
    for (const name of [
        "writeHeapSnapshot", "queryObjects", "setHeapSnapshotNearHeapLimit",
        "getCppHeapStatistics", "promiseHooks", "GCProfiler",
        "startCpuProfile", "startHeapProfile", "setHeapProfileNearHeapLimit",
        "isStringOneByteRepresentation",
    ]) {
        assert.ok(name in v8, name + " missing");
    }
    assert.equal(typeof v8.writeHeapSnapshot, "function");
    assert.equal(typeof v8.queryObjects, "function");
    assert.equal(typeof v8.GCProfiler, "function");
    assert.ok(new v8.GCProfiler() instanceof v8.GCProfiler);
    assert.deepEqual(Object.keys(v8.promiseHooks).sort(), ["createHook", "onAfter", "onBefore", "onInit", "onSettled"]);
    const hook = v8.promiseHooks.createHook({});
    assert.equal(typeof hook.enable, "function");
    assert.equal(typeof hook.disable, "function");

    const cpp = v8.getCppHeapStatistics();
    assert.equal(typeof cpp.committed_size_bytes, "number");
    assert.equal(typeof cpp.used_size_bytes, "number");
    assert.ok(Array.isArray(cpp.space_statistics));
    assert.ok(Array.isArray(cpp.type_names));

    assert.equal(v8.isStringOneByteRepresentation("abc"), true);
    assert.equal(v8.isStringOneByteRepresentation("Ā"), false);
    assert.throws(() => v8.isStringOneByteRepresentation(1), { code: "ERR_INVALID_ARG_TYPE" });

    assert.throws(() => v8.queryObjects(null), { code: "ERR_INVALID_ARG_TYPE" });
    assert.throws(() => v8.queryObjects(Date), { code: "ERR_NOT_IMPLEMENTED" });
    assert.throws(() => v8.writeHeapSnapshot(), { code: "ERR_NOT_IMPLEMENTED" });
    assert.throws(() => v8.getHeapSnapshot(), { code: "ERR_NOT_IMPLEMENTED" });
    assert.throws(() => v8.startCpuProfile(), { code: "ERR_NOT_IMPLEMENTED" });
    assert.throws(() => v8.startHeapProfile(), { code: "ERR_NOT_IMPLEMENTED" });
    assert.throws(() => v8.startCpuProfile("x"), { code: "ERR_INVALID_ARG_TYPE" });

    v8.setHeapSnapshotNearHeapLimit(1024);
    assert.throws(() => v8.setHeapSnapshotNearHeapLimit("x"), { code: "ERR_INVALID_ARG_TYPE" });
    v8.setHeapProfileNearHeapLimit(1024, () => {});
    assert.throws(() => v8.setHeapProfileNearHeapLimit(() => {}, 1024), { code: "ERR_INVALID_ARG_TYPE" });
});

// ---------------------------------------------------------------------------
// NV8-12 / NV8-13 / NV8-14: ordinary objects, boxed primitives, limits.
// ---------------------------------------------------------------------------

test("NV8-12: class instances and null-prototype objects clone as plain objects", () => {
    class Foo {
        constructor() { this.x = 1; this.y = "a"; }
        method() { return 2; }
    }
    const decoded = v8.deserialize(v8.serialize(new Foo()));
    assert.deepEqual(decoded, { x: 1, y: "a" });
    assert.equal(Object.getPrototypeOf(decoded), Object.prototype);

    const np = Object.create(null);
    np.z = 3;
    assert.deepEqual(v8.deserialize(v8.serialize(np)), { z: 3 });

    const crossRealmish = Object.create({});
    crossRealmish.w = 4;
    assert.deepEqual(v8.deserialize(v8.serialize(crossRealmish)), { w: 4 });
});

test("NV8-13: boxed primitives round-trip with wrapper identity", () => {
    const num = v8.deserialize(v8.serialize(new Number(5)));
    assert.equal(Object.prototype.toString.call(num), "[object Number]");
    assert.equal(num.valueOf(), 5);

    const str = v8.deserialize(v8.serialize(new String("hi")));
    assert.equal(Object.prototype.toString.call(str), "[object String]");
    assert.equal(str.valueOf(), "hi");

    const bool = v8.deserialize(v8.serialize(new Boolean(true)));
    assert.equal(Object.prototype.toString.call(bool), "[object Boolean]");
    assert.equal(bool.valueOf(), true);

    const big = v8.deserialize(v8.serialize(Object(7n)));
    assert.equal(Object.prototype.toString.call(big), "[object BigInt]");
    assert.equal(big.valueOf(), 7n);
});

test("NV8-14: documented Lite graph limits", () => {
    let deep200 = {};
    for (let i = 0; i < 200; i += 1) deep200 = { deep: deep200 };
    const back = v8.deserialize(v8.serialize(deep200));
    let walked = back;
    let depth = 0;
    while (walked.deep) { depth += 1; walked = walked.deep; }
    assert.equal(depth, 200);

    const sparse = new Array(2000000);
    sparse[1999999] = "end";
    const sparseBack = v8.deserialize(v8.serialize(sparse));
    assert.equal(sparseBack.length, 2000000);
    assert.equal(sparseBack[1999999], "end");

    if (isLite) {
        let deep600 = {};
        for (let i = 0; i < 600; i += 1) deep600 = { deep: deep600 };
        assert.throws(() => v8.serialize(deep600), RangeError);
        assert.throws(() => v8.serialize(new Array(4194305)), RangeError);
        const many = [];
        for (let i = 0; i < 270000; i += 1) many.push({ i });
        const manyBack = v8.deserialize(v8.serialize(many));
        assert.equal(manyBack.length, 270000);
        assert.equal(manyBack[269999].i, 269999);
    }
});

// ---------------------------------------------------------------------------
// NV8-15 / NV8-16 / NV8-17 / NV8-18 / NV8-19 / NV8-20.
// ---------------------------------------------------------------------------

test("NV8-15: prototype-chained Buffers keep Buffer identity", () => {
    const b = Buffer.from("abc");
    Object.setPrototypeOf(b, Object.create(Buffer.prototype));
    assert.ok(Buffer.isBuffer(b));
    const decoded = v8.deserialize(v8.serialize(b));
    assert.ok(Buffer.isBuffer(decoded));
    assert.equal(decoded.toString(), "abc");
});

test("NV8-16: SharedArrayBuffer parity with Node", () => {
    const sab = new SharedArrayBuffer(4);
    new Uint8Array(sab).set([9, 8, 7, 6]);
    const decoded = v8.deserialize(v8.serialize(new Uint8Array(sab)));
    assert.deepEqual(Array.from(decoded), [9, 8, 7, 6]);

    const payload = v8.serialize(42);
    const sabCopy = new SharedArrayBuffer(payload.length);
    new Uint8Array(sabCopy).set(payload);
    assert.equal(v8.deserialize(new Uint8Array(sabCopy)), 42);

    const writer = new v8.Serializer();
    writer.writeHeader();
    writer.writeRawBytes(new Uint8Array(sab));
    writer.writeValue("after");
    const reader = new v8.Deserializer(writer.releaseBuffer());
    reader.readHeader();
    assert.deepEqual(Array.from(reader.readRawBytes(4)), [9, 8, 7, 6]);
    assert.equal(reader.readValue(), "after");

    assert.throws(
        () => new v8.Serializer().transferArrayBuffer(1, sab),
        { code: "ERR_INVALID_ARG_TYPE" },
    );
    const deserializer = new v8.Deserializer(v8.serialize(null));
    deserializer.transferArrayBuffer(1, sab);
    assert.throws(
        () => new v8.Deserializer(v8.serialize(null)).transferArrayBuffer(1, {}),
        { code: "ERR_INVALID_ARG_TYPE" },
    );
});

test("NV8-17: startupSnapshot callbacks throw when not building", () => {
    assert.equal(v8.startupSnapshot.isBuildingSnapshot(), false);
    for (const method of ["addSerializeCallback", "addDeserializeCallback", "setDeserializeMainFunction"]) {
        assert.throws(() => v8.startupSnapshot[method](() => {}), { code: "ERR_NOT_BUILDING_SNAPSHOT" });
        assert.throws(() => v8.startupSnapshot[method](1), { code: "ERR_INVALID_ARG_TYPE" });
    }
    assert.equal(typeof v8.cachedDataVersionTag(), "number");
});

test("NV8-18: error classes and codes match Node", () => {
    assert.throws(() => v8.deserialize(null), { name: "TypeError", code: "ERR_INVALID_ARG_TYPE" });
    assert.throws(() => v8.deserialize("x"), { name: "TypeError", code: "ERR_INVALID_ARG_TYPE" });
    assert.throws(() => v8.deserialize(new Uint8Array(0)), { name: "Error" });
    assert.throws(() => v8.serialize(() => {}), { name: "Error" });
    try {
        v8.serialize(() => {});
        assert.fail("should throw");
    } catch (error) {
        assert.match(error.message, /could not be cloned/);
    }
    const reader = new v8.Deserializer(new Uint8Array(0));
    assert.throws(() => reader.readUint32(), { name: "Error" });
    try {
        reader.readUint32();
        assert.fail("should throw");
    } catch (error) {
        assert.match(error.message, /ReadUint32\(\) failed/);
    }
});

test("NV8-19: Serializer recovers after a failed writeValue", () => {
    const writer = new v8.Serializer();
    writer.writeHeader();
    const shared = { x: 1 };
    shared.self = shared;
    writer.writeValue(shared);
    assert.throws(() => writer.writeValue(() => {}));
    if (isLite) {
        // Lite rolls back its reference table, so recovery is exact.
        writer.writeValue(shared);
        writer.writeValue(42);
        const reader = new v8.Deserializer(writer.releaseBuffer());
        reader.readHeader();
        const first = reader.readValue();
        const second = reader.readValue();
        assert.equal(first, second);
        assert.equal(first.self, first);
        assert.equal(reader.readValue(), 42);
    } else {
        // R2 reviewer #3: the V8 writer's reference table may hold ids
        // for discarded definitions, so the serializer is poisoned and
        // later writes/releases fail cleanly instead of corrupting.
        assert.throws(() => writer.writeValue(shared), /unusable after a failed writeValue/);
        assert.throws(() => writer.releaseBuffer(), /unusable after a failed writeValue/);
    }
});

test("R2-H4: nested oversized ArrayBuffer rejected before copying", () => {
    assert.throws(
        () => v8.serialize([new ArrayBuffer(40 * 1024 * 1024)]),
        { code: "ERR_OUT_OF_RANGE" },
    );
    assert.throws(
        () => v8.serialize({ nested: [new ArrayBuffer(20 * 1024 * 1024), new ArrayBuffer(20 * 1024 * 1024)] }),
        { code: "ERR_OUT_OF_RANGE" },
    );
});

test("R2-H5: brand checks ignore @@toStringTag spoofs and getters", async () => {
    // A Map with a throwing @@toStringTag getter serializes cleanly.
    const m = new Map([["a", 1]]);
    Object.defineProperty(m, Symbol.toStringTag, {
        configurable: true,
        get() { throw new Error("tag getter must not run"); },
    });
    assert.equal(v8.deserialize(v8.serialize(m)).get("a"), 1);

    // Forged tags cannot smuggle uncloneable brands past the checker.
    const withTag = (value, tag) => {
        Object.defineProperty(value, Symbol.toStringTag, { value: tag, configurable: true });
        return value;
    };
    assert.throws(() => v8.serialize(withTag(Promise.resolve(1), "Object")), /could not be cloned/);
    assert.throws(() => v8.serialize(withTag(new WeakMap(), "Object")), /could not be cloned/);
    assert.throws(() => v8.serialize(withTag(new WeakSet(), "Object")), /could not be cloned/);
    if (typeof WeakRef === "function") {
        assert.throws(() => v8.serialize(withTag(new WeakRef({}), "Object")), /could not be cloned/);
    }
    if (typeof FinalizationRegistry === "function") {
        assert.throws(
            () => v8.serialize(withTag(new FinalizationRegistry(() => {}), "Object")),
            /could not be cloned/,
        );
    }
    assert.throws(() => v8.serialize(withTag(Object(Symbol("x")), "Object")), /could not be cloned/);
    const ns = await import("node:os");
    assert.throws(() => v8.serialize(ns), /could not be cloned/);
    if (isLite) {
        // Lite explicitly rejects SharedArrayBuffer itself rather than
        // silently cloning it into an ArrayBuffer (R2 H5).
        assert.throws(() => v8.serialize(new SharedArrayBuffer(8)), /could not be cloned/);
    }
});

test("R2-H5: Deserializer.readRawBytes returns an independent copy", () => {
    const writer = new v8.Serializer();
    writer.writeHeader();
    writer.writeRawBytes(new Uint8Array([65]));
    writer.writeValue("after");
    const reader = new v8.Deserializer(writer.releaseBuffer());
    reader.readHeader();
    const raw = reader.readRawBytes(1);
    assert.equal(raw[0], 65);
    // Corrupting the returned buffer must not corrupt remaining input.
    raw[0] = 66;
    assert.equal(reader.readValue(), "after");
});

test("R2-H2: BroadcastChannel postMessage getter reentrancy cannot crash the host", async () => {
    const channelName = "audit7a2-reenter-" + Date.now() + "-" + Math.floor(Math.random() * 1e9);
    const sender = new BroadcastChannel(channelName);
    const receiver = new BroadcastChannel(channelName);
    try {
        let innerLog = "";
        const originalLog = console.log;
        const payload = {};
        Object.defineProperty(payload, "evil", {
            enumerable: true,
            configurable: true,
            get() {
                // Re-entrant ops from inside graph encoding: close a
                // channel, post again, and log. None may crash V8 with a
                // RefCell BorrowMutError (R2 H2).
                try { sender.postMessage("inner"); } catch (_e) {}
                try { receiver.close(); } catch (_e) {}
                try { console.log("reentrant-log"); innerLog = "logged"; } catch (_e) {}
                return 1;
            },
        });
        try {
            sender.postMessage(payload);
        } catch (_e) {
            // Either delivery or a clean DataClone/closed error is fine;
            // host-process death is not.
        }
        assert.equal(innerLog, "logged");
        // Host is alive: a fresh channel pair still delivers.
        const name2 = channelName + "-alive";
        const a = new BroadcastChannel(name2);
        const b = new BroadcastChannel(name2);
        try {
            const got = new Promise((resolve) => { b.onmessage = (e) => resolve(e.data); });
            a.postMessage("still-alive");
            assert.equal(await got, "still-alive");
        } finally {
            a.close();
            b.close();
        }
    } finally {
        try { sender.close(); } catch (_e) {}
        try { receiver.close(); } catch (_e) {}
    }
});

test("R2-M2: unref'd BroadcastChannel still receives while isolate stays alive", async () => {
    const channelName = "audit7a2-unref-" + Date.now() + "-" + Math.floor(Math.random() * 1e9);
    const mainChannel = new BroadcastChannel(channelName);
    try {
        const worker = new Worker(`
            import { parentPort, BroadcastChannel } from "node:worker_threads";
            const channel = new BroadcastChannel(${JSON.stringify(channelName)});
            parentPort.on("message", (value) => {
                if (value === "go") channel.postMessage("via-unref");
                if (value === "done") { channel.close(); parentPort.close(); }
            });
        `, { eval: true });
        try {
            const withTimeout = (promise, ms) => new Promise((resolve, reject) => {
                const timer = setTimeout(() => resolve("timeout"), ms);
                promise.then(
                    (v) => { clearTimeout(timer); resolve(v); },
                    (e) => { clearTimeout(timer); reject(e); },
                );
            });
            const got = new Promise((resolve) => { mainChannel.onmessage = (e) => resolve(e.data); });
            mainChannel.unref();
            worker.postMessage("go");
            // Another timer keeps the isolate alive; the unref'd poll
            // timer must still deliver during that window.
            assert.equal(await withTimeout(got, 3000), "via-unref");
            const exited = new Promise((resolve) => worker.once("exit", resolve));
            worker.postMessage("done");
            await withTimeout(exited, 3000);
        } finally {
            await worker.terminate().catch(() => {});
        }
    } finally {
        mainChannel.close();
    }
});

test("R2-M1: BroadcastChannel getters run once per post", async () => {
    const channelName = "audit7a2-once-" + Date.now() + "-" + Math.floor(Math.random() * 1e9);
    const a = new BroadcastChannel(channelName);
    const b = new BroadcastChannel(channelName);
    try {
        const got = new Promise((resolve) => { b.onmessage = (e) => resolve(e.data); });
        let reads = 0;
        const payload = {};
        Object.defineProperty(payload, "v", {
            enumerable: true,
            configurable: true,
            get() { reads += 1; return 7; },
        });
        a.postMessage(payload);
        const data = await got;
        assert.equal(data.v, 7);
        assert.equal(reads, 1);
    } finally {
        a.close();
        b.close();
    }
});

test("NV8-20: module object is extensible like Node", () => {
    assert.equal(Object.isFrozen(v8), false);
    assert.equal(Object.isExtensible(v8), true);
    const original = v8.serialize;
    try {
        v8.serialize = () => "wrapped";
        assert.equal(v8.serialize(), "wrapped");
    } finally {
        v8.serialize = original;
    }
});

// ---------------------------------------------------------------------------
// NWT-02 / NWT-05 / NWT-10 / NWT-11 / NWT-12 / NWT-13 / NWT-14 / NWT-15.
// ---------------------------------------------------------------------------

test("NWT-02: worker process.argv/execArgv come from options", async () => {
    const result = await workerRoundtrip(`
        import process from "node:process";
        import { parentPort } from "node:worker_threads";
        parentPort.postMessage({
            argv0: process.argv[0],
            argv1: process.argv[1],
            tail: process.argv.slice(2),
            execArgv: process.execArgv,
        });
        parentPort.close();
    `, undefined, { argv: ["--worker-arg", "zzz"], execArgv: ["--worker-flag"] });
    assert.equal(result.argv1, "[worker eval]");
    assert.deepEqual(result.tail, ["--worker-arg", "zzz"]);
    assert.ok(result.execArgv.includes("--worker-flag"));
    assert.ok(!String(result.argv0).includes("audit_batch_7a2"));
});

test("NWT-05: oversized worker name is rejected on both engines", () => {
    assert.throws(
        () => new Worker("void 0;", { eval: true, name: "n".repeat(5000) }),
        { code: "ERR_OUT_OF_RANGE" },
    );
});

test("NWT-10: class instances and null-prototype objects cross in both directions", async () => {
    class Foo {
        constructor() { this.x = 1; }
    }
    const np = Object.create(null);
    np.y = 2;
    const result = await workerRoundtrip(`
        import { parentPort } from "node:worker_threads";
        class Bar { constructor() { this.z = 3; } }
        const back = Object.create(null);
        back.w = 4;
        parentPort.on("message", (value) => {
            parentPort.postMessage({ got: value, bar: new Bar(), back });
            parentPort.close();
        });
    `, { foo: new Foo(), np });
    assert.deepEqual(result.got.foo, { x: 1 });
    assert.deepEqual(result.got.np, { y: 2 });
    assert.deepEqual(result.bar, { z: 3 });
    assert.deepEqual(result.back, { w: 4 });
});

test("NWT-11: TypedArray/DataView byteOffset and shared buffer survive", async () => {
    const buffer = new ArrayBuffer(64);
    const view = new Uint8Array(buffer, 16, 8);
    view[0] = 77;
    const sibling = new Uint8Array(buffer);
    const dataView = new DataView(buffer, 8, 4);
    dataView.setUint8(0, 55);
    const result = await workerRoundtrip(`
        import { parentPort } from "node:worker_threads";
        parentPort.on("message", (value) => {
            const [v1, v2, dv] = value;
            const before = v1[0];
            v2[16] = 99;
            parentPort.postMessage({
                viewOffset: v1.byteOffset,
                viewLen: v1.length,
                bufLen: v1.buffer.byteLength,
                shared: v1.buffer === v2.buffer,
                first: before,
                mutated: v1[0],
                dvOffset: dv.byteOffset,
                dvLen: dv.byteLength,
                dvBufLen: dv.buffer.byteLength,
                dvFirst: dv.getUint8(0),
            });
            parentPort.close();
        });
    `, [view, sibling, dataView]);
    assert.equal(result.viewOffset, 16);
    assert.equal(result.viewLen, 8);
    assert.equal(result.bufLen, 64);
    assert.equal(result.shared, true);
    assert.equal(result.first, 77);
    assert.equal(result.mutated, 99);
    assert.equal(result.dvOffset, 8);
    assert.equal(result.dvLen, 4);
    assert.equal(result.dvBufLen, 64);
    assert.equal(result.dvFirst, 55);
});

test("NWT-12: parentPort ref/unref/hasRef track state", async () => {
    const result = await workerRoundtrip(`
        import { parentPort } from "node:worker_threads";
        const transitions = [parentPort.hasRef()];
        parentPort.unref();
        transitions.push(parentPort.hasRef());
        parentPort.ref();
        transitions.push(parentPort.hasRef());
        parentPort.postMessage(transitions);
        parentPort.close();
    `);
    assert.deepEqual(result, [true, false, true]);
});

test("NWT-13: parentPort dispatch survives Function.prototype tampering", async () => {
    // Register the listener first (pump running), then tamper: the
    // incoming dispatch must use captured intrinsics, not the
    // guest-mutable Function.prototype.call/apply.
    const worker = new Worker(`
        import { parentPort } from "node:worker_threads";
        parentPort.on("message", (value) => {
            parentPort.postMessage({ echoed: value });
            parentPort.close();
        });
        Function.prototype.call = () => { throw new Error("tampered call"); };
        Function.prototype.apply = () => { throw new Error("tampered apply"); };
    `, { eval: true });
    try {
        const resultPromise = new Promise((resolve, reject) => {
            worker.once("message", resolve);
            worker.once("error", reject);
        });
        setTimeout(() => worker.postMessage("hello"), 250);
        assert.deepEqual(await resultPromise, { echoed: "hello" });
    } finally {
        await worker.terminate().catch(() => {});
    }
});

test("NWT-14: BroadcastChannel delivers across the worker boundary", async () => {
    const channelName = "audit7a2-" + Date.now() + "-" + Math.floor(Math.random() * 1e9);
    const mainChannel = new BroadcastChannel(channelName);
    try {
        const worker = new Worker(`
            import { parentPort, BroadcastChannel } from "node:worker_threads";
            const channel = new BroadcastChannel(${JSON.stringify(channelName)});
            channel.onmessage = (event) => {
                parentPort.postMessage({ fromWorkerEcho: event.data });
                channel.postMessage("from-worker");
            };
            parentPort.on("message", (value) => {
                if (value === "go") channel.postMessage("from-worker-early");
            });
        `, { eval: true });
        try {
            const gotFromWorker = new Promise((resolve) => {
                mainChannel.onmessage = (event) => resolve(event.data);
            });
            const echoPromise = new Promise((resolve, reject) => {
                worker.once("message", resolve);
                worker.once("error", reject);
            });
            await delay(150);
            worker.postMessage("go");
            assert.equal(await gotFromWorker, "from-worker-early");
            mainChannel.postMessage("from-main");
            assert.deepEqual(await echoPromise, { fromWorkerEcho: "from-main" });
        } finally {
            await worker.terminate().catch(() => {});
        }
    } finally {
        mainChannel.close();
    }
});

test("NWT-15: Worker.getHeapSnapshot rejects; stdio stream props absent", async () => {
    const worker = new Worker("void 0;", { eval: true });
    try {
        assert.equal(typeof worker.getHeapSnapshot, "function");
        await assert.rejects(worker.getHeapSnapshot(), { code: "ERR_NOT_IMPLEMENTED" });
        assert.equal(worker.stdout, undefined);
        assert.equal(worker.stderr, undefined);
        assert.equal(worker.stdin, undefined);
    } finally {
        await worker.terminate().catch(() => {});
    }
});

// ---------------------------------------------------------------------------
// NWT-03 / NWT-04 / NWT-06 / NWT-08: workerData, environment bounds,
// large messages, local port accounting.
// ---------------------------------------------------------------------------

test("NWT-03: workerData is delivered intact", async () => {
    const payload = { blob: "x".repeat(100000), n: 42n, at: new Date(99) };
    const result = await workerRoundtrip(`
        import { parentPort, workerData } from "node:worker_threads";
        parentPort.postMessage({
            len: workerData.blob.length,
            n: String(workerData.n),
            at: workerData.at.getTime(),
        });
        parentPort.close();
    `, undefined, { workerData: payload });
    assert.deepEqual(result, { len: 100000, n: "42", at: 99 });
});

test("NWT-04: environmentData bounds are enforced (1 MiB / 1024)", async () => {
    assert.throws(
        () => setEnvironmentData("big", "x".repeat(2 * 1024 * 1024)),
        { code: "ERR_OUT_OF_RANGE" },
    );
    setEnvironmentData("audit7a2-mode", "test");
    assert.equal(getEnvironmentData("audit7a2-mode"), "test");
    const result = await workerRoundtrip(`
        import { parentPort, getEnvironmentData } from "node:worker_threads";
        parentPort.postMessage(getEnvironmentData("audit7a2-mode"));
        parentPort.close();
    `);
    assert.equal(result, "test");
    setEnvironmentData("audit7a2-mode", undefined);
    assert.equal(getEnvironmentData("audit7a2-mode"), undefined);

    for (let i = 0; i < 1025; i += 1) {
        const code = codeOf(() => setEnvironmentData("audit7a2-k" + i, i));
        if (i < 1024) {
            assert.equal(code, null, "entry " + i + " rejected early: " + code);
        } else {
            assert.equal(code, "ERR_OUT_OF_RANGE");
        }
    }
    for (let i = 0; i < 1025; i += 1) setEnvironmentData("audit7a2-k" + i, undefined);
});

test("NWT-06: multi-megabyte messages round-trip across the boundary", async () => {
    const big = "y".repeat(4 * 1024 * 1024);
    const result = await workerRoundtrip(`
        import { parentPort } from "node:worker_threads";
        parentPort.on("message", (value) => {
            parentPort.postMessage({ len: value.length, head: value.slice(0, 3), tail: value.slice(-3) });
            parentPort.close();
        });
    `, big);
    assert.deepEqual(result, { len: big.length, head: "yyy", tail: "yyy" });
});

test("NWT-08: local MessageChannel ports keep working with queue accounting", async () => {
    const { MessageChannel } = await import("node:worker_threads");
    const { port1, port2 } = new MessageChannel();
    try {
        const received = new Promise((resolve) => {
            port2.onmessage = (event) => resolve(event.data);
        });
        port1.postMessage({ hello: "local", big: "z".repeat(100000) });
        const data = await received;
        assert.equal(data.hello, "local");
        assert.equal(data.big.length, 100000);
    } finally {
        port1.close();
        port2.close();
    }
});

// ---------------------------------------------------------------------------
// NWT-09: confined CJS denial is per-caller, not a global poison.
// (Deterministic Rust coverage lives in the worker bridge test suites;
// here we assert the behavior whenever the test process has the
// confined local-CJS loader enabled, and always assert that ESM
// spawns work.)
// ---------------------------------------------------------------------------

test("NWT-09: ESM spawns still work (and confined CJS callers denied when loader present)", async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "vael-7a2-cjs-"));
    try {
        fs.writeFileSync(path.join(dir, "helper.cjs"), `
            const { Worker } = require("node:worker_threads");
            exports.value = 42;
            exports.trySpawn = () => {
                try {
                    new Worker("1 + 1", { eval: true });
                    return "spawned";
                } catch (error) {
                    return error && error.code ? error.code : String(error);
                }
            };
            // R2 C1: laundering through an unconfined ESM trampoline or
            // vm-compiled code must not bypass confinement.
            exports.spawnViaEsm = (spawnFn) => {
                try {
                    spawnFn();
                    return "spawned";
                } catch (error) {
                    return error && error.code ? error.code : String(error);
                }
            };
            exports.trySpawnViaVm = () => {
                try {
                    const vm = require("node:vm");
                    const compiled = vm.compileFunction(
                        "return new Worker('1 + 1', { eval: true });",
                        ["Worker"],
                        { filename: "vm-spawn.mjs" },
                    );
                    compiled(Worker);
                    return "spawned";
                } catch (error) {
                    return error && error.code ? error.code : String(error);
                }
            };
            // R2 C2: a function name containing a forged stack line must
            // not spoof a benign caller frame.
            const spoof = () => {
                try {
                    new Worker("1 + 1", { eval: true });
                    return "spawned";
                } catch (error) {
                    return error && error.code ? error.code : String(error);
                }
            };
            Object.defineProperty(spoof, "name", {
                value: "f (file:///ok.mjs:1:1)\\n    at g",
            });
            exports.trySpawnSpoofedName = spoof;
            // R3 C2: C/bound trampoline frames must not hide the
            // confined caller below them.
            exports.spawnViaMap = (spawnFn) => {
                try { [0].map(spawnFn); return "spawned"; }
                catch (error) { return error && error.code ? error.code : String(error); }
            };
            exports.spawnViaReflectApply = (spawnFn) => {
                try { Reflect.apply(spawnFn, null, []); return "spawned"; }
                catch (error) { return error && error.code ? error.code : String(error); }
            };
            exports.spawnViaCall = (spawnFn) => {
                try { spawnFn.call(null); return "spawned"; }
                catch (error) { return error && error.code ? error.code : String(error); }
            };
            // R4 H1: ~250 nested Reflect.apply C frames pad levels
            // 3..253 with None script names, hiding this confined
            // caller past the old 128+64 probe window.
            exports.spawnViaPaddedReflectApply = (spawnFn) => {
                try {
                    let a = [spawnFn, null, []];
                    for (let i = 0; i < 250; i += 1) a = [Reflect.apply, null, a];
                    Reflect.apply(Reflect.apply, null, a);
                    return "spawned";
                } catch (error) { return error && error.code ? error.code : String(error); }
            };
        `);
        let helper = null;
        try {
            helper = createRequire(path.join(dir, "main.mjs"))("./helper.cjs");
        } catch {
            helper = null;
        }
        if (helper && helper.value === 42) {
            assert.equal(helper.trySpawn(), "ERR_ACCESS_DENIED");
            assert.equal(
                helper.spawnViaEsm(() => new Worker("1 + 1", { eval: true })),
                "ERR_ACCESS_DENIED",
            );
            assert.equal(helper.trySpawnViaVm(), "ERR_ACCESS_DENIED");
            assert.equal(helper.trySpawnSpoofedName(), "ERR_ACCESS_DENIED");
            // R3 C2: C trampolines ([0].map / Reflect.apply / .call)
            // between the confined CJS caller and the ESM spawnFn.
            const trampolineSpawn = () => new Worker("1 + 1", { eval: true });
            assert.equal(helper.spawnViaMap(trampolineSpawn), "ERR_ACCESS_DENIED");
            assert.equal(helper.spawnViaReflectApply(trampolineSpawn), "ERR_ACCESS_DENIED");
            assert.equal(helper.spawnViaCall(trampolineSpawn), "ERR_ACCESS_DENIED");
            // R4 H1: 250 nested Reflect.apply C frames must not hide
            // the confined caller past the native probe window.
            assert.equal(helper.spawnViaPaddedReflectApply(trampolineSpawn), "ERR_ACCESS_DENIED");
            // R3 C1: 130-frame ESM recursion launched from confined
            // CJS exceeds the native inspection cap; fail closed.
            const dive = (n) => {
                if (n > 0) return dive(n - 1);
                return helper.spawnViaEsm(() => new Worker("1 + 1", { eval: true }));
            };
            assert.equal(dive(130), "ERR_ACCESS_DENIED");
        }
        const message = await workerRoundtrip(`
            import { parentPort } from "node:worker_threads";
            parentPort.postMessage("alive");
            parentPort.close();
        `);
        assert.equal(message, "alive");
        await delay(10);
        const deferred = await workerRoundtrip(`
            import { parentPort } from "node:worker_threads";
            parentPort.postMessage("alive-again");
            parentPort.close();
        `);
        assert.equal(deferred, "alive-again");
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
});

// ---------------------------------------------------------------------------
// R3 regressions (Batch 7A-2 final): H4 deep preflight, H5 trap-free
// brand predicates, H2-A parentPort reentrancy.
// ---------------------------------------------------------------------------

test("R3-H4: V8 deep preflight rejects oversize graphs fail-closed", () => {
    if (isLite) return; // Lite codec has its own 32 MiB/depth caps.
    const isOversize = (err) => err && err.code === "ERR_OUT_OF_RANGE";
    // Non-default Serializer charges the FULL backing buffer.
    const serializer = new v8.Serializer();
    serializer.writeHeader();
    assert.throws(
        () => serializer.writeValue(new Uint8Array(new ArrayBuffer(40 * 1024 * 1024), 0, 1)),
        isOversize,
    );
    // Huge buffer first, then 200k small ints: FIFO + upfront charging
    // rejects before queueing walks every sibling.
    const wide = [new ArrayBuffer(40 * 1024 * 1024)];
    for (let i = 0; i < 200000; i += 1) wide.push(i);
    assert.throws(() => v8.serialize(wide), isOversize);
    // Depth > 512 fails closed instead of deferring to the serializer.
    let deep = 1;
    for (let i = 0; i < 600; i += 1) deep = [deep];
    assert.throws(() => v8.serialize(deep), isOversize);
    // Error.cause is non-enumerable; a huge cause buffer is charged.
    const err = new Error("boom", { cause: new ArrayBuffer(40 * 1024 * 1024) });
    assert.throws(() => v8.serialize(err), isOversize);
    const err2 = new Error("boom", { cause: "x".repeat(40 * 1024 * 1024) });
    assert.throws(() => v8.serialize(err2), isOversize);
});

test("R3-H5: trap-free Promise/module-namespace brand predicates", async () => {
    // Genuine Promise with a throwing `constructor` getter is still
    // rejected as uncloneable (no SpeciesConstructor/.then probe).
    const promise = Promise.resolve(1);
    Object.defineProperty(promise, "constructor", {
        configurable: true,
        get() { throw new Error("constructor getter must not run"); },
    });
    assert.throws(() => v8.serialize(promise));
    // Ordinary null-proto object forged with @@toStringTag "Module"
    // is NOT a module namespace: it serializes as a plain object.
    const fake = Object.create(null);
    fake[Symbol.toStringTag] = "Module";
    fake.value = 7;
    const roundTripped = v8.deserialize(v8.serialize(fake));
    assert.equal(roundTripped.value, 7);
    // Genuine module namespace is rejected as uncloneable.
    const ns = await import("node:os");
    assert.throws(() => v8.serialize(ns));
    assert.throws(() => v8.serialize({ ns }));
});

test("R4-H2: V8 preflight charges property keys, boxed BigInt, AggregateError.errors", () => {
    if (isLite) return; // Lite codec has its own 32 MiB/depth caps.
    const isOversize = (err) => err && err.code === "ERR_OUT_OF_RANGE";
    // Oversized property key (single 35 MiB key).
    assert.throws(
        () => v8.serialize({ ["a".repeat(35 * 1024 * 1024)]: 1 }),
        isOversize,
    );
    // Repeated 10 MiB key across 4 objects (40 MiB of key bytes).
    const repeatedKey = "a".repeat(10 * 1024 * 1024);
    assert.throws(
        () => v8.serialize(Array.from({ length: 4 }, () => ({ [repeatedKey]: 1 }))),
        isOversize,
    );
    // AggregateError.errors participates in preflight charging.
    assert.throws(
        () => v8.serialize(new AggregateError([new ArrayBuffer(40 * 1024 * 1024)], "msg")),
        isOversize,
    );
    // Boxed BigIntObject: ~2 MiB of payload each x 20 > 32 MiB.
    // Tampering BigInt.prototype.valueOf after boot must not forge
    // a small result: the boot-captured intrinsic still charges the
    // real payload and rejects before serialization completes.
    const savedValueOf = BigInt.prototype.valueOf;
    const big = 1n << 16_777_216n;
    BigInt.prototype.valueOf = () => 0n;
    try {
        const boxed = Array.from({ length: 20 }, () => Object(big));
        assert.throws(() => v8.serialize(boxed), isOversize);
    } finally {
        BigInt.prototype.valueOf = savedValueOf;
    }
    // Small boxed BigInts still round-trip after restore.
    assert.equal(v8.deserialize(v8.serialize(Object(7n))).valueOf(), 7n);
});

test("R3-H2A: parentPort.postMessage getter may re-enter ops", async () => {
    const data = await workerRoundtrip(`
        import { parentPort } from "node:worker_threads";
        let calls = 0;
        const payload = {};
        Object.defineProperty(payload, "v", {
            enumerable: true,
            configurable: true,
            get() {
                calls += 1;
                console.log("reentrant-getter", calls);
                return 42;
            },
        });
        parentPort.postMessage(payload);
        parentPort.close();
    `);
    assert.equal(data.v, 42);
});

test("R5-L: parentPort registration/dispatch ignore Array.prototype[0] setter", async () => {
    // A polluted Array.prototype[0] setter must not intercept fresh-array
    // writes in the host (`appendIndex` via boot-captured defineProperty):
    // both listener registration and message dispatch in the worker run
    // under the throwing setter.
    const worker = new Worker(`
        import { parentPort } from "node:worker_threads";
        Object.defineProperty(Array.prototype, "0", {
            set() { throw new Error("polluted"); },
            configurable: true,
        });
        parentPort.on("message", (value) => {
            try {
                parentPort.postMessage({ echoed: value });
            } finally {
                delete Array.prototype[0];
            }
            parentPort.close();
        });
    `, { eval: true });
    try {
        const resultPromise = new Promise((resolve, reject) => {
            worker.once("message", resolve);
            worker.once("error", reject);
            worker.once("exit", (code) => {
                if (code !== 0) reject(new Error("worker exited " + code));
            });
        });
        setTimeout(() => worker.postMessage("hello"), 250);
        assert.deepEqual(await resultPromise, { echoed: "hello" });
    } finally {
        delete Array.prototype[0];
        await worker.terminate().catch(() => {});
    }
});

// ---------------------------------------------------------------------------
// R2 final (Sec M1 / reviewer): Lite clone work stacks, frame objects, the
// deserializer reference table (#seen), the serializer rollback list, and
// view-name lookup must all be prototype-safe. A throwing or hijacking
// setter installed at index "0" on Array.prototype or Object.prototype
// must never intercept stack[0], a frame, #seen[0], a rollback entry, or
// an out-of-range view index during serialize/deserialize. The wire
// format and reference encounter order are unchanged (fixed Lite bytes
// below), and the depth boundary is exactly 512 pass / 513 RangeError.
// ---------------------------------------------------------------------------

test("R2-M1: Array/Object.prototype[0] setters cannot intercept clone stacks or #seen", () => {
    const buf = new ArrayBuffer(8);
    new Uint8Array(buf).set([1, 2, 3, 4, 5, 6, 7, 8]);
    const cyclic = { name: "cyc" };
    cyclic.self = cyclic;
    const payload = {
        nested: {
            arr: [1, "two", { deep: true }],
            map: new Map([["k", { v: 2 }]]),
            set: new Set([3, 4]),
        },
        view: new Uint8Array(buf, 2, 3),
        dv: new DataView(buf, 1, 4),
        boxedNum: new Number(5),
        boxedStr: new String("hi"),
        boxedBool: new Boolean(true),
        boxedBig: Object(7n),
        err: new Error("boom42", { cause: { why: 1 } }),
        cyclic,
        list: [cyclic, { x: 9 }],
    };
    const checkPayload = (decoded) => {
        assert.deepEqual(decoded.nested.arr, [1, "two", { deep: true }]);
        assert.equal(decoded.nested.map.get("k").v, 2);
        assert.ok(decoded.nested.set.has(3) && decoded.nested.set.has(4));
        assert.deepEqual(Array.from(decoded.view), [3, 4, 5]);
        assert.equal(decoded.dv.byteLength, 4);
        assert.equal(decoded.dv.getUint8(0), 2);
        assert.equal(decoded.boxedNum.valueOf(), 5);
        assert.equal(decoded.boxedStr.valueOf(), "hi");
        assert.equal(decoded.boxedBool.valueOf(), true);
        assert.equal(decoded.boxedBig.valueOf(), 7n);
        assert.equal(decoded.err.message, "boom42");
        assert.deepEqual(decoded.err.cause, { why: 1 });
        assert.equal(decoded.cyclic.self, decoded.cyclic);
        assert.equal(decoded.list[0], decoded.cyclic);
        assert.deepEqual(decoded.list[1], { x: 9 });
    };
    checkPayload(v8.deserialize(v8.serialize(payload)));
    for (const proto of [Array.prototype, Object.prototype]) {
        for (const mode of ["throw", "hijack"]) {
            let hijacked;
            Object.defineProperty(proto, "0", {
                configurable: true,
                set(value) {
                    if (mode === "throw") throw new Error("polluted-0-setter");
                    hijacked = value;
                },
            });
            let decoded;
            try {
                decoded = v8.deserialize(v8.serialize(payload));
            } finally {
                delete proto[0];
            }
            checkPayload(decoded);
            assert.equal(hijacked, undefined, "index-0 hijack setter must not capture clone state");
        }
    }
});

test("R2-M1: fixed Lite wire bytes and reference ordering are unchanged", () => {
    const fixedPayload = () => {
        const shared = { n: 1 };
        shared.self = shared;
        const err = new Error("boom", { cause: "why" });
        Object.defineProperty(err, "stack", { value: "STACK", configurable: true, writable: true });
        const buf = new ArrayBuffer(4);
        new Uint8Array(buf).set([10, 20, 30, 40]);
        return {
            shared,
            again: shared,
            view: new Uint8Array(buf),
            dv: new DataView(buf, 1, 2),
            err,
            boxed: new Number(7),
            map: new Map([["k", 3]]),
            set: new Set([4]),
        };
    };
    const bytes = v8.serialize(fixedPayload());
    if (isLite) {
        // Format-1 wire bytes captured from the pre-R2 serializer: the
        // null-prototype stack/#seen refactor must not change a single
        // byte or the reference encounter order.
        assert.equal(
            bytes.toString("hex"),
            "564a4c010808000000060000007300680061007200650064000802000000010000006e0004000000000000f03f04000000730065006c00660007010000000500000061006700610069006e0007010000000400000076006900650077001201040000000a141e280200000064007600120c02000000141e0300000065007200720010050000004500720072006f0072000400000062006f006f006d00060500000053005400410043004b0006030000007700680079000500000062006f00780065006400130000000000001c40030000006d00610070000c0100000006010000006b00040000000000000840030000007300650074000d01000000040000000000001040",
        );
    }
    assert.ok(bytes.equals(v8.serialize(fixedPayload())), "wire bytes must be deterministic");
    const decoded = v8.deserialize(bytes);
    assert.equal(decoded.shared.self, decoded.shared);
    assert.equal(decoded.again, decoded.shared);
    assert.deepEqual(Array.from(decoded.view), [10, 20, 30, 40]);
    assert.equal(decoded.dv.byteLength, 2);
    assert.equal(decoded.dv.getUint8(0), 20);
    assert.equal(decoded.err.name, "Error");
    assert.equal(decoded.err.message, "boom");
    assert.equal(decoded.err.stack, "STACK");
    assert.equal(decoded.err.cause, "why");
    assert.equal(decoded.boxed.valueOf(), 7);
    assert.equal(decoded.map.get("k"), 3);
    assert.ok(decoded.set.has(4));
});

test("R2-M1: depth boundary is exactly 512 pass / 513 RangeError for all containers", () => {
    const nest = (kind, n) => {
        let value = 1;
        for (let i = 0; i < n; i += 1) {
            if (kind === "obj") value = { a: value };
            else if (kind === "arr") value = [value];
            else if (kind === "map") value = new Map([["k", value]]);
            else value = new Set([value]);
        }
        return value;
    };
    for (const kind of ["obj", "arr", "map", "set"]) {
        // 512 nested containers round-trip; 513 is rejected.
        v8.deserialize(v8.serialize(nest(kind, 512)));
        assert.throws(() => v8.serialize(nest(kind, 513)), RangeError);
    }
});
