import test from "vael:test";
import vaelAssert from "vael:assert";

import { Buffer } from "node:buffer";
import processModule from "node:process";
import {
    Readable,
    Writable,
    Duplex,
    Transform,
    PassThrough,
    pipeline,
    finished,
    compose,
    addAbortSignal,
} from "node:stream";
import { pipeline as pipelineAsync, finished as finishedAsync } from "node:stream/promises";
import * as consumers from "node:stream/consumers";
import {
    ReadableStream,
    WritableStream,
    TextEncoderStream,
    TextDecoderStream,
} from "node:stream/web";
import {
    EventEmitter,
    once,
    on,
    getEventListeners,
    listenerCount,
    getMaxListeners,
    setMaxListeners,
    addAbortListener,
    EventEmitterAsyncResource,
} from "node:events";
import * as dc from "node:diagnostics_channel";
import * as assert from "node:assert";
import nodeAssert from "node:assert";
import { createInterface, emitKeypressEvents, cursorTo, moveCursor } from "node:readline";
import * as readlinePromises from "node:readline/promises";
import { AsyncLocalStorage } from "node:async_hooks";
import * as utilModule from "node:util";

const tick = (ms = 30) => new Promise((resolve) => setTimeout(resolve, ms));

function captureUncaught() {
    const seen = [];
    const handler = (err) => seen.push(err);
    processModule.on("uncaughtException", handler);
    return {
        seen,
        stop() {
            processModule.removeListener("uncaughtException", handler);
        },
    };
}

// ---------------------------------------------------------------------------
// node:stream
// ---------------------------------------------------------------------------

test("stream NSTRM-02: Array.prototype tampering cannot drop buffered chunks", () => {
    const originalPush = Array.prototype.push;
    const r = new Readable({ read() {} });
    try {
        Array.prototype.push = function () { return this.length; };
        r.push(Buffer.from("abc"));
    } finally {
        Array.prototype.push = originalPush;
    }
    vaelAssert.strictEquals(r.readableLength, 3);
    vaelAssert.strictEquals(r.read().toString("utf8"), "abc");
});

test("stream NSTRM-03/18: consumers decode multibyte text and enforce documented caps", async () => {
    const text = await consumers.text(Readable.from(["\u00e9\u00e9", "\u20ac"]));
    vaelAssert.strictEquals(text, "\u00e9\u00e9\u20ac");
    let capError = null;
    try {
        await consumers.text(Readable.from(Array(70000).fill("a")));
    } catch (err) {
        capError = err;
    }
    vaelAssert.ok(capError && capError.code === "ERR_OUT_OF_RANGE", "chunk cap must reject");
});

test("stream NSTRM-04/05: length counters stay exact under load", async () => {
    const r = new Readable({ read() {} });
    for (let i = 0; i < 2000; i++) r.push(Buffer.from("x"));
    vaelAssert.strictEquals(r.readableLength, 2000);
    let received = 0;
    const w = new Writable({
        write(_c, _e, cb) {
            received += 1;
            queueMicrotask(cb);
        },
    });
    w.cork();
    for (let i = 0; i < 2000; i++) w.write("y");
    vaelAssert.strictEquals(w.writableLength, 2000);
    w.uncork();
    await finishedAsync(w.end());
    vaelAssert.strictEquals(received, 2000);
});

test("stream NSTRM-07: Transform applies readable-side backpressure", async () => {
    const t = new Transform({ transform(c, _e, cb) { cb(null, c); } });
    let sawFalse = false;
    for (let i = 0; i < 500; i++) {
        if (t.write(Buffer.alloc(100)) === false) sawFalse = true;
    }
    vaelAssert.ok(sawFalse, "write() must eventually return false");
    vaelAssert.ok(t.readableLength < 30000, `readable buffer bounded, got ${t.readableLength}`);
    t.destroy();
});

test("stream NSTRM-08: compose applies backpressure to its source", async () => {
    const composed = compose(new PassThrough(), new PassThrough());
    for (let i = 0; i < 300; i++) composed.write(Buffer.alloc(100));
    await tick(10);
    vaelAssert.ok(composed.readableLength < 30000, `composed readable bounded, got ${composed.readableLength}`);
    composed.destroy();
});

test("stream NSTRM-09: addAbortSignal disposes the abort listener on finish without close", async () => {
    let added = 0;
    let removed = 0;
    const signal = {
        aborted: false,
        reason: new Error("abort"),
        addEventListener(_t, _fn) { added += 1; },
        removeEventListener() { removed += 1; },
    };
    const w = new Writable({ emitClose: false, write(_c, _e, cb) { cb(); } });
    addAbortSignal(signal, w);
    w.end();
    await tick(20);
    vaelAssert.ok(added >= 1 && removed >= 1, `added=${added} removed=${removed}`);
});

test("stream NSTRM-10/21/25: web writable backpressure, BYOB reader, text streams, pipeTo abort", async () => {
    const ws = new WritableStream(
        { async write() { await tick(15); } },
        { highWaterMark: 2 },
    );
    const writer = ws.getWriter();
    const p1 = writer.write("a");
    const p2 = writer.write("b");
    const p3 = writer.write("c");
    vaelAssert.ok(writer.desiredSize <= 0, `desiredSize must drop, got ${writer.desiredSize}`);
    let readyResolved = false;
    writer.ready.then(() => { readyResolved = true; });
    await tick(5);
    vaelAssert.strictEquals(readyResolved, false);
    vaelAssert.ok(writer.desiredSize <= 0);
    await Promise.all([p1, p2, p3]);
    await tick(5);
    vaelAssert.ok(writer.desiredSize > 0);

    const byteStream = new ReadableStream({
        type: "bytes",
        start(c) {
            c.enqueue(new Uint8Array([104, 105]));
            c.close();
        },
    });
    const byob = byteStream.getReader({ mode: "byob" });
    vaelAssert.strictEquals(byob.constructor.name, "ReadableStreamBYOBReader");
    const view = new Uint8Array(8);
    const res = await byob.read(view);
    vaelAssert.strictEquals(res.done, false);
    vaelAssert.strictEquals(view[0], 104);
    vaelAssert.strictEquals(view[1], 105);
    nodeAssert.throws(() => new ReadableStream({}).getReader({ mode: "byob" }), TypeError);

    const encoded = await new Response(
        new ReadableStream({
            start(c) { c.enqueue("hello"); c.close(); },
        }).pipeThrough(new TextEncoderStream()),
    ).arrayBuffer();
    vaelAssert.strictEquals(new TextDecoder().decode(encoded), "hello");
    const decoded = await new Response(
        new ReadableStream({
            start(c) { c.enqueue(new TextEncoder().encode("world")); c.close(); },
        }).pipeThrough(new TextDecoderStream()),
    ).text();
    vaelAssert.strictEquals(decoded, "world");
});

test("stream NSTRM-11: corked synchronous writes never stall on uncork", async () => {
    let count = 0;
    const w = new Writable({ write(_c, _e, cb) { count += 1; cb(); } });
    w.cork();
    for (let i = 0; i < 8000; i++) w.write("x");
    w.uncork();
    await finishedAsync(w.end());
    vaelAssert.strictEquals(count, 8000);
});

test("stream NSTRM-12/13: pipeline handles duplex destinations, premature close, abort signal", async () => {
    const src = new PassThrough();
    const dst = new PassThrough();
    const done = pipelineAsync(src, dst);
    src.end("hello");
    await done;

    const src2 = new PassThrough();
    const mid = new PassThrough();
    const sink = new Writable({ write(_c, _e, cb) { cb(); } });
    const failing = pipelineAsync(src2, mid, sink);
    src2.write("a");
    mid.destroy();
    let premature = null;
    try { await failing; } catch (err) { premature = err; }
    vaelAssert.ok(premature && premature.code === "ERR_STREAM_PREMATURE_CLOSE", `got ${premature && premature.code}`);

    const ac = new AbortController();
    const src3 = new PassThrough();
    const dst3 = new PassThrough();
    const aborted = pipelineAsync(src3, dst3, { signal: ac.signal });
    setTimeout(() => ac.abort(new Error("stop-pipe")), 10);
    let abortErr = null;
    try { await aborted; } catch (err) { abortErr = err; }
    vaelAssert.ok(abortErr && abortErr.message === "stop-pipe");
    vaelAssert.ok(src3.destroyed && dst3.destroyed);
});

test("stream NSTRM-14: pipe pauses source and preserves buffered chunks on destination error", async () => {
    const src = new Readable({ read() {} });
    const dest = new Writable({
        write(_c, _e, cb) { cb(new Error("dest-boom")); },
    });
    dest.on("error", () => {});
    src.pipe(dest);
    src.push(Buffer.from("a"));
    src.push(Buffer.from("b"));
    src.push(Buffer.from("c"));
    await tick(20);
    vaelAssert.ok(src.isPaused(), "source must pause after destination error");
    vaelAssert.ok(src.readableLength >= 2, `buffered chunks preserved, got ${src.readableLength}`);
});

test("stream NSTRM-15: finish and write-after-end error are asynchronous", async () => {
    const order = [];
    const w = new Writable({ write(_c, _e, cb) { cb(); } });
    w.on("finish", () => order.push("finish"));
    w.on("error", (err) => order.push(`error:${err.code}`));
    w.end("x");
    order.push("afterEnd");
    nodeAssert.deepStrictEqual(order, ["afterEnd"]);
    await tick(20);
    nodeAssert.deepStrictEqual(order, ["afterEnd", "finish"]);
    w.write("y");
    order.push("afterWrite");
    vaelAssert.ok(!order.includes("error:ERR_STREAM_WRITE_AFTER_END"), "error must not fire synchronously");
    await tick(20);
    vaelAssert.ok(order.includes("error:ERR_STREAM_WRITE_AFTER_END"));
});

test("stream NSTRM-16/06: Readable.from destroy runs iterator finally", async () => {
    let finalized = false;
    async function* gen() {
        try {
            yield 1;
            yield 2;
            yield 3;
        } finally {
            finalized = true;
        }
    }
    const r = Readable.from(gen());
    r.on("data", () => {});
    await tick(20);
    r.destroy();
    await tick(20);
    vaelAssert.strictEquals(finalized, true);
});

test("stream NSTRM-17: byte-mode chunk type validation", () => {
    const r = new Readable({ read() {} });
    nodeAssert.throws(() => r.push({ a: 1 }), (err) => err.code === "ERR_INVALID_ARG_TYPE");
    nodeAssert.throws(() => r.push(123), (err) => err.code === "ERR_INVALID_ARG_TYPE");
    nodeAssert.throws(() => r.unshift({}), (err) => err.code === "ERR_INVALID_ARG_TYPE");
    const w = new Writable({ write(_c, _e, cb) { cb(); } });
    nodeAssert.throws(() => w.write({ a: 1 }), (err) => err.code === "ERR_INVALID_ARG_TYPE");
    const obj = new Readable({ objectMode: true, read() {} });
    obj.push({ a: 1 });
    vaelAssert.strictEquals(obj.read().a, 1);
});

test("stream NSTRM-19: Duplex.from supports pairs, web streams, factories, and Blobs", async () => {
    const pair = Duplex.from({
        readable: new ReadableStream({
            start(c) { c.enqueue(new TextEncoder().encode("hi")); c.close(); },
        }),
        writable: new WritableStream({ write() {} }),
    });
    vaelAssert.strictEquals(typeof pair.write, "function");
    vaelAssert.strictEquals(await consumers.text(pair), "hi");

    const fromWebOnly = Duplex.from(new ReadableStream({
        start(c) { c.enqueue("x"); c.close(); },
    }));
    vaelAssert.strictEquals(typeof fromWebOnly.write, "function");
    vaelAssert.strictEquals(await consumers.text(fromWebOnly), "x");

    const fromFn = Duplex.from(async function* () { yield "fn"; });
    vaelAssert.strictEquals(await consumers.text(fromFn), "fn");

    const fromBlob = Duplex.from(new Blob(["blob-text"]));
    vaelAssert.strictEquals(await consumers.text(fromBlob), "blob-text");

    const fromIterable = Duplex.from(["i1", "i2"]);
    vaelAssert.strictEquals(typeof fromIterable.write, "function");
    vaelAssert.strictEquals(await consumers.text(fromIterable), "i1i2");
});

test("stream NSTRM-20: construct option runs before first read and surfaces errors", async () => {
    const eventsLog = [];
    const r = new Readable({
        construct(cb) {
            eventsLog.push("construct");
            queueMicrotask(() => cb());
        },
        read() {
            eventsLog.push("read");
            this.push("data");
            this.push(null);
        },
    });
    const text = await consumers.text(r);
    vaelAssert.strictEquals(text, "data");
    vaelAssert.ok(eventsLog.indexOf("construct") < eventsLog.indexOf("read"), `order ${eventsLog.join(",")}`);

    const boom = new Readable({
        construct(cb) { cb(new Error("construct-boom")); },
        read() { this.push("never"); },
    });
    let caught = null;
    try { await consumers.text(boom); } catch (err) { caught = err; }
    vaelAssert.ok(caught && caught.message === "construct-boom");
});

test("stream NSTRM-22: Writable.toWeb abort resolves instead of throwing", async () => {
    const w = new Writable({ write(_c, _e, cb) { cb(); } });
    const writer = Writable.toWeb(w).getWriter();
    await writer.abort(new Error("stop"));
    vaelAssert.ok(w.destroyed);
});

test("stream NSTRM-23: inspection properties and Readable helpers", async () => {
    const r = Readable.from([1, 2, 3, 4]);
    vaelAssert.strictEquals(r.readableAborted, false);
    vaelAssert.strictEquals(r.readableDidRead, false);
    vaelAssert.strictEquals(r.readableEncoding, null);
    r.setEncoding("utf8");
    vaelAssert.strictEquals(r.readableEncoding, "utf8");
    nodeAssert.deepStrictEqual(await r.map((n) => n * 2).toArray(), [2, 4, 6, 8]);

    nodeAssert.deepStrictEqual(await Readable.from([1, 2, 3]).filter((n) => n > 1).toArray(), [2, 3]);
    nodeAssert.deepStrictEqual(await Readable.from([1, 2, 3]).take(2).toArray(), [1, 2]);
    nodeAssert.deepStrictEqual(await Readable.from([1, 2, 3]).drop(1).toArray(), [2, 3]);
    nodeAssert.deepStrictEqual(await Readable.from([[1], [2, 3]]).flatMap((xs) => xs).toArray(), [1, 2, 3]);
    vaelAssert.strictEquals(await Readable.from([1, 2]).some((n) => n === 2), true);
    vaelAssert.strictEquals(await Readable.from([1, 2]).find((n) => n === 2), 2);
    vaelAssert.strictEquals(await Readable.from([2, 4]).every((n) => n % 2 === 0), true);
    vaelAssert.strictEquals(await Readable.from([1, 2, 3]).reduce((a, n) => a + n, 0), 6);
    let seen = 0;
    await Readable.from([1, 2]).forEach(() => { seen += 1; });
    vaelAssert.strictEquals(seen, 2);

    const disposable = Readable.from(["z"]);
    await disposable[Symbol.asyncDispose]();
    vaelAssert.ok(disposable.destroyed);

    const w = new Writable({ write(_c, _e, cb) { setTimeout(cb, 5); } });
    vaelAssert.strictEquals(w.writableAborted, false);
    vaelAssert.strictEquals(w.writableNeedDrain, false);
    let allTrue = true;
    for (let i = 0; i < 50; i++) {
        if (w.write(Buffer.alloc(1024)) !== false) allTrue = false;
    }
    vaelAssert.ok(!allTrue, "some write must return false");
    vaelAssert.strictEquals(w.writableNeedDrain, true);
    w.destroy();
});

test("stream NSTRM-24/26: finished cleanup option and Transform double-callback destroy", async () => {
    const w = new Writable({ emitClose: false, write(_c, _e, cb) { cb(); } });
    const done = new Promise((resolve) => finished(w, { cleanup: false }, resolve));
    w.end();
    await done;
    await tick(10);
    vaelAssert.ok(
        w.listenerCount("finish") + w.listenerCount("end") > 0,
        "cleanup:false must leave finished() listeners attached",
    );

    const t = new Transform({
        transform(_c, _e, cb) {
            cb();
            cb();
        },
    });
    let errSeen = null;
    t.on("error", (err) => { errSeen = err; });
    t.write("x");
    await tick(20);
    vaelAssert.ok(errSeen && errSeen.code === "ERR_MULTIPLE_CALLBACK");
    vaelAssert.ok(t.destroyed && t.writable === false);
});

// ---------------------------------------------------------------------------
// node:events
// ---------------------------------------------------------------------------

test("events NEVT-01/16: maxListeners warning and validation classes", async () => {
    const warnings = [];
    const onWarning = (w) => warnings.push(w);
    processModule.on("warning", onWarning);
    try {
        const ee = new EventEmitter();
        ee.setMaxListeners(2);
        for (let i = 0; i < 5; i++) ee.on("x", () => {});
        await tick(30);
        vaelAssert.ok(
            warnings.some((w) => w.name === "MaxListenersExceededWarning"),
            `warnings: ${warnings.map((w) => w.name).join(",")}`,
        );
        nodeAssert.throws(() => ee.setMaxListeners("5"), (e) => e instanceof TypeError && e.code === "ERR_INVALID_ARG_TYPE");
        nodeAssert.throws(() => ee.setMaxListeners(-1), (e) => e instanceof RangeError);
        nodeAssert.throws(() => { EventEmitter.defaultMaxListeners = "5"; }, (e) => e instanceof TypeError);
        nodeAssert.throws(() => { EventEmitter.captureRejections = "yes"; }, (e) => e instanceof TypeError);
        nodeAssert.throws(() => setMaxListeners(20, {}), (e) => e instanceof TypeError && e.code === "ERR_INVALID_ARG_TYPE");
    } finally {
        processModule.removeListener("warning", onWarning);
    }
});

test("events NEVT-02/15: single-listener emit allocates no slice and ignores tampering", () => {
    const ee = new EventEmitter();
    let hits = 0;
    ee.on("x", () => { hits += 1; });
    const originalSlice = Array.prototype.slice;
    const originalApply = Function.prototype.apply;
    let sliceCalls = 0;
    try {
        Array.prototype.slice = function (...a) { sliceCalls += 1; return originalSlice.apply(this, a); };
        for (let i = 0; i < 10; i++) ee.emit("x");
        vaelAssert.strictEquals(sliceCalls, 0);
        Function.prototype.apply = function () { throw new Error("apply-tampered"); };
        ee.emit("x");
        hits += 1; // listener ran via captured apply, balance the extra count below
    } finally {
        Array.prototype.slice = originalSlice;
        Function.prototype.apply = originalApply;
    }
    vaelAssert.strictEquals(hits, 12);
});

test("events NEVT-03: on() honours high/low watermarks with pause and resume", async () => {
    const ee = new EventEmitter();
    let pauses = 0;
    let resumes = 0;
    ee.pause = () => { pauses += 1; };
    ee.resume = () => { resumes += 1; };
    const it = on(ee, "x", { highWaterMark: 2, lowWaterMark: 1 });
    for (let i = 0; i < 5; i++) ee.emit("x", i);
    vaelAssert.ok(pauses >= 1, `pauses=${pauses}`);
    for (let i = 0; i < 5; i++) await it.next();
    vaelAssert.ok(resumes >= 1, `resumes=${resumes}`);
    await it.return();
});

test("events NEVT-04/05: abort survives stopImmediatePropagation and rejects with Node AbortError", async () => {
    const ac = new AbortController();
    ac.signal.addEventListener("abort", (ev) => ev.stopImmediatePropagation(), { once: true });
    let caught = null;
    const pending = once(new EventEmitter(), "never", { signal: ac.signal });
    pending.catch((err) => { caught = err; });
    ac.abort();
    await tick(20);
    vaelAssert.ok(caught && caught.name === "AbortError" && caught.code === "ABORT_ERR", `caught=${caught && caught.name}/${caught && caught.code}`);

    const ac2 = new AbortController();
    const custom = new Error("custom-reason");
    ac2.abort(custom);
    let caught2 = null;
    try { await once(new EventEmitter(), "x", { signal: ac2.signal }); } catch (err) { caught2 = err; }
    vaelAssert.ok(caught2 && caught2.name === "AbortError" && caught2.code === "ABORT_ERR");
    vaelAssert.strictEquals(caught2.cause, custom);
});

test("events NEVT-06: once/on validate options and accept on-only emitters", async () => {
    let rejected = null;
    try { await once(new EventEmitter(), "nope", 1); } catch (err) { rejected = err; }
    vaelAssert.ok(rejected && rejected.code === "ERR_INVALID_ARG_TYPE");
    nodeAssert.throws(() => on(new EventEmitter(), "x", "hi"), (e) => e.code === "ERR_INVALID_ARG_TYPE");

    const ee = new EventEmitter();
    const fake = {
        on(ev, fn) { ee.on(ev, fn); },
    };
    const pending = once(fake, "q");
    queueMicrotask(() => ee.emit("q", 7));
    nodeAssert.deepStrictEqual(await pending, [7]);
});

test("events NEVT-07: iterator.throw settles pending next and returns undefined", async () => {
    const it = on(new EventEmitter(), "x");
    const pending = it.next();
    let pendingState = "pending";
    pending.then(() => { pendingState = "resolved"; }, () => { pendingState = "rejected"; });
    const ret = it.throw(new Error("boom"));
    vaelAssert.strictEquals(ret, undefined);
    await tick(10);
    vaelAssert.strictEquals(pendingState, "rejected");
    nodeAssert.deepStrictEqual(await it.next(), { value: undefined, done: true });
});

test("events NEVT-08/09: missing exports, AsyncResource, and legacy fields", () => {
    vaelAssert.strictEquals(typeof getMaxListeners, "function");
    const ee = new EventEmitter().setMaxListeners(33);
    vaelAssert.strictEquals(getMaxListeners(ee), 33);
    vaelAssert.strictEquals(typeof EventEmitter.init, "function");
    vaelAssert.strictEquals(EventEmitter.usingDomains, false);
    const obj = Object.create(EventEmitter.prototype);
    EventEmitter.init.call(obj);
    obj.on("x", () => {});
    vaelAssert.strictEquals(obj.listenerCount("x"), 1);

    vaelAssert.strictEquals(typeof EventEmitterAsyncResource, "function");
    const ear = new EventEmitterAsyncResource("test-resource");
    vaelAssert.strictEquals(ear.runInAsyncScope(() => 42), 42);
    vaelAssert.strictEquals(typeof ear.triggerAsyncId(), "number");

    const ee2 = new EventEmitter().setMaxListeners(7);
    ee2.on("alpha", () => {});
    vaelAssert.strictEquals(typeof ee2._events, "object");
    vaelAssert.strictEquals(ee2._eventsCount, 1);
    vaelAssert.strictEquals(ee2._maxListeners, 7);
    vaelAssert.strictEquals(EventEmitter.prototype._events, undefined);
});

test("events NEVT-10/19: EventTarget listeners are visible and invalid targets throw", () => {
    const target = new EventTarget();
    target.addEventListener("z", () => {});
    vaelAssert.strictEquals(getEventListeners(target, "z").length, 1);
    vaelAssert.strictEquals(listenerCount(target, "z"), 1);
    nodeAssert.throws(() => getEventListeners({}, "z"), (e) => e.code === "ERR_INVALID_ARG_TYPE");
    nodeAssert.throws(() => listenerCount({}, "z"), (e) => e.code === "ERR_INVALID_ARG_TYPE");
});

test("events NEVT-11/12/13/14/17/18: dispose, unhandled error, coercion, once listener, identity, removeAll", async () => {
    let fired = 0;
    const disposable = addAbortListener(AbortSignal.abort(), () => { fired += 1; });
    disposable[Symbol.dispose]();
    await tick(10);
    vaelAssert.strictEquals(fired, 0);

    const ee = new EventEmitter();
    let wrapped = null;
    try { ee.emit("error", Object.create(null)); } catch (err) { wrapped = err; }
    vaelAssert.ok(wrapped && wrapped.code === "ERR_UNHANDLED_ERROR" && wrapped.context !== undefined);
    let wrapped2 = null;
    try { ee.emit("error", { toString() { throw new Error("ts-boom"); } }); } catch (err) { wrapped2 = err; }
    vaelAssert.ok(wrapped2 && wrapped2.code === "ERR_UNHANDLED_ERROR");

    const ee2 = new EventEmitter();
    ee2.on(1, () => {});
    nodeAssert.deepStrictEqual(ee2.eventNames(), ["1"]);
    vaelAssert.strictEquals(ee2.listenerCount("1"), 1);
    const key = { tag: "obj" };
    ee2.on(key, () => {});
    vaelAssert.strictEquals(ee2.listenerCount("[object Object]"), 1);

    let originalCalls = 0;
    const original = () => { originalCalls += 1; };
    const ee3 = new EventEmitter();
    ee3.once("x", original);
    vaelAssert.strictEquals(ee3.rawListeners("x")[0].listener, original);

    vaelAssert.strictEquals(ee3.on, ee3.addListener);
    vaelAssert.strictEquals(ee3.off, ee3.removeListener);

    const ee4 = new EventEmitter();
    const removed = [];
    ee4.on("removeListener", (name) => removed.push(name));
    ee4.on("a", () => {});
    ee4.on("removeListener", () => {});
    ee4.removeAllListeners();
    vaelAssert.ok(removed.filter((n) => n === "removeListener").length >= 1, `removed=${removed.join(",")}`);
});

// ---------------------------------------------------------------------------
// node:diagnostics_channel
// ---------------------------------------------------------------------------

test("diagnostics NDIAG-01/02/05: subscriber errors are isolated and delivery is copy-on-write", async () => {
    const capture = captureUncaught();
    try {
        dc.subscribe("batch4b:iso", () => { throw new Error("sub-boom"); });
        let second = 0;
        dc.subscribe("batch4b:iso", () => { second += 1; });
        const originalSlice = Array.prototype.slice;
        let threwSync = false;
        try {
            Array.prototype.slice = function () { return []; };
            try {
                dc.channel("batch4b:iso").publish({});
            } catch {
                threwSync = true;
            }
        } finally {
            Array.prototype.slice = originalSlice;
        }
        vaelAssert.strictEquals(threwSync, false);
        vaelAssert.strictEquals(second, 1);
        await tick(20);
        vaelAssert.ok(capture.seen.some((e) => e.message === "sub-boom"), "error must surface asynchronously");

        const ch = dc.channel("batch4b:cow");
        const calls = [];
        const late = () => calls.push("late");
        ch.subscribe(() => {
            calls.push("first");
            ch.subscribe(late);
        });
        ch.publish({});
        nodeAssert.deepStrictEqual(calls, ["first"]);
        ch.publish({});
        vaelAssert.ok(calls.includes("late"));
    } finally {
        capture.stop();
    }
});

test("diagnostics NDIAG-03/04/12/17: store snapshot, null-proto context, dedupe, hasSubscribers", async () => {
    // Null-prototype default context (NDIAG-04)
    Object.prototype.batch4bOp = "polluted";
    try {
        const tc = dc.tracingChannel("batch4b:ctx");
        let seenOp = "unset";
        tc.subscribe({ start: (ctx) => { seenOp = ctx.batch4bOp; } });
        tc.traceSync(() => 1);
        vaelAssert.strictEquals(seenOp, undefined);
    } finally {
        delete Object.prototype.batch4bOp;
    }

    // Snapshot run/withScope at bind time (NDIAG-03) + withScope-only store (NDIAG-12)
    const ch = dc.channel("batch4b:stores");
    let reads = 0;
    const tricky = {};
    Object.defineProperty(tricky, "run", {
        get() {
            reads += 1;
            return reads === 1 ? (v, cb) => cb() : 42;
        },
    });
    ch.bindStore(tricky);
    const tc2 = dc.tracingChannel("batch4b:stores-tc");
    let reads2 = 0;
    const tricky2 = {};
    Object.defineProperty(tricky2, "run", {
        get() {
            reads2 += 1;
            return (v, cb) => cb();
        },
    });
    tc2.start.bindStore(tricky2);
    vaelAssert.strictEquals(tc2.traceSync(() => "ok"), "ok");
    vaelAssert.strictEquals(reads2, 1);

    const als = new AsyncLocalStorage();
    const ch2 = dc.channel("batch4b:als");
    ch2.bindStore(als);
    vaelAssert.strictEquals(ch2.hasSubscribers, true);
    ch2.bindStore(als);
    vaelAssert.strictEquals(ch2.unbindStore(als), true);
    vaelAssert.strictEquals(ch2.unbindStore(als), false);

    const withScopeOnly = {
        withScope(value, cb) { return cb(); },
    };
    tc2.start.bindStore(withScopeOnly);
    vaelAssert.strictEquals(tc2.traceSync(() => "scoped"), "scoped");
});

test("diagnostics NDIAG-06/07/08/09/10/16: registration, end-on-error, non-thenable, callback validation, descriptors", async () => {
    const direct = new dc.Channel("batch4b:direct");
    vaelAssert.strictEquals(dc.channel("batch4b:direct"), direct);
    vaelAssert.strictEquals(dc.channel("batch4b:stable"), dc.channel("batch4b:stable"));

    const tc = dc.tracingChannel("batch4b:events");
    const eventsLog = [];
    tc.subscribe({
        start: () => eventsLog.push("start"),
        end: () => eventsLog.push("end"),
        error: () => eventsLog.push("error"),
        asyncStart: () => eventsLog.push("asyncStart"),
        asyncEnd: () => eventsLog.push("asyncEnd"),
    });
    nodeAssert.throws(() => tc.traceSync(() => { throw new Error("x"); }), /x/);
    nodeAssert.deepStrictEqual(eventsLog, ["start", "error", "end"]);

    eventsLog.length = 0;
    const value = tc.tracePromise(() => 42);
    vaelAssert.strictEquals(value, 42);
    nodeAssert.deepStrictEqual(eventsLog, ["start", "end"]);

    nodeAssert.throws(
        () => tc.traceCallback(() => 99, -1, {}),
        (e) => e.code === "ERR_INVALID_ARG_TYPE",
    );

    nodeAssert.deepStrictEqual(Object.keys(tc), []);
    let assignThrew = false;
    try {
        tc.start = dc.channel("batch4b:fake");
    } catch {
        assignThrew = true;
    }
    vaelAssert.ok(assignThrew, "TracingChannel fields must be read-only");
});

test("diagnostics NDIAG-11/13/14: BoundedChannel and handler validation", () => {
    vaelAssert.strictEquals(typeof dc.boundedChannel, "function");
    vaelAssert.strictEquals(typeof dc.BoundedChannel, "function");
    const bc = dc.boundedChannel("batch4b:bounded");
    const log = [];
    bc.subscribe({ start: () => log.push("start"), end: () => log.push("end") });
    const scope = bc.withScope();
    nodeAssert.deepStrictEqual(log, ["start"]);
    scope[Symbol.dispose]();
    nodeAssert.deepStrictEqual(log, ["start", "end"]);
    vaelAssert.strictEquals(bc.run({}, (x) => x + 1, null, 41), 42);

    const tc = dc.tracingChannel("batch4b:validation");
    nodeAssert.throws(() => tc.subscribe({ start: 123 }), (e) => e.code === "ERR_INVALID_ARG_TYPE");
    nodeAssert.throws(() => dc.unsubscribe(42, () => {}), (e) => e.code === "ERR_INVALID_ARG_TYPE");
});

// ---------------------------------------------------------------------------
// node:assert
// ---------------------------------------------------------------------------

test("assert NASSERT-01/02/08/25: custom inspect disabled, intrinsics captured, messages bounded", () => {
    const sneaky = { [Symbol.for("nodejs.util.inspect.custom")]: () => "CUSTOM" };
    let err = null;
    try { assert.deepStrictEqual(sneaky, {}); } catch (e) { err = e; }
    vaelAssert.ok(err && !err.message.includes("CUSTOM"), `message leaked custom inspect: ${err && err.message}`);

    const originalIs = Object.is;
    try {
        Object.is = () => true;
        nodeAssert.throws(() => assert.strictEqual(1, 2), assert.AssertionError);
    } finally {
        Object.is = originalIs;
    }

    let bigErr = null;
    try { assert.deepStrictEqual("A".repeat(200000), "B"); } catch (e) { bigErr = e; }
    vaelAssert.ok(bigErr && bigErr.message.length <= 1200, `message length ${bigErr && bigErr.message.length}`);

    let errErr = null;
    try {
        assert.deepStrictEqual(new Error("m"), Object.assign(new Error("m"), { extra: 1 }));
    } catch (e) { errErr = e; }
    vaelAssert.ok(errErr && errErr.message.startsWith("Error: m"), `message: ${errErr && errErr.message.slice(0, 40)}`);
});

test("assert NASSERT-03/05/06/07: proxy length snapshot, Set fast path, single index reads, DAG", () => {
    let lengthReads = 0;
    const target = [1, 2, 3];
    const proxy = new Proxy(target, {
        get(obj, prop, receiver) {
            if (prop === "length") {
                lengthReads += 1;
                return lengthReads <= 2 ? 3 : 3 + lengthReads;
            }
            return Reflect.get(obj, prop, receiver);
        },
    });
    let finished = false;
    try {
        assert.deepStrictEqual(proxy, [1, 2, 3]);
        finished = true;
    } catch {
        finished = true;
    }
    vaelAssert.ok(finished);
    vaelAssert.ok(lengthReads < 25, `length reads=${lengthReads}`);

    const reversed = new Set();
    for (let i = 1999; i >= 0; i--) reversed.add(i);
    const forward = new Set();
    for (let i = 0; i < 2000; i++) forward.add(i);
    assert.deepStrictEqual(reversed, forward);

    let getterReads = 0;
    const withGetter = [1, 2, 3];
    Object.defineProperty(withGetter, "0", {
        get() { getterReads += 1; return 1; },
        enumerable: true,
        configurable: true,
    });
    assert.deepStrictEqual(withGetter, [1, 2, 3]);
    vaelAssert.strictEquals(getterReads, 1);

    const leaf = { v: 1 };
    let dagA = leaf;
    let dagB = { v: 1 };
    for (let d = 0; d < 12; d++) {
        dagA = { l: dagA, r: dagA };
        dagB = { l: dagB, r: dagB };
    }
    assert.deepStrictEqual(dagA, dagB);
});

test("assert NASSERT-10/12/13/19/22: throws matcher semantics", () => {
    let wrong = null;
    try { assert.throws(() => { throw new RangeError("r"); }, TypeError); } catch (e) { wrong = e; }
    vaelAssert.ok(wrong instanceof assert.AssertionError && wrong.code === "ERR_ASSERTION");

    class MyErr extends Error {}
    let userClass = null;
    try { assert.throws(() => { throw new RangeError("r"); }, MyErr); } catch (e) { userClass = e; }
    vaelAssert.ok(userClass instanceof assert.AssertionError);

    assert.throws(() => { throw new TypeError("t"); }, TypeError);
    assert.throws(() => { throw new Error("x"); }, (e) => e.message === "x");

    let empty = null;
    try { assert.throws(() => { throw new Error("x"); }, {}); } catch (e) { empty = e; }
    vaelAssert.ok(empty && empty.code === "ERR_INVALID_ARG_VALUE");

    let truthy = null;
    try { assert.throws(() => { throw new Error("x"); }, () => "yes"); } catch (e) { truthy = e; }
    vaelAssert.ok(truthy instanceof assert.AssertionError);

    let instance = null;
    try { assert.throws(() => { throw new Error("other"); }, new Error("expected")); } catch (e) { instance = e; }
    vaelAssert.ok(instance instanceof assert.AssertionError);
    assert.throws(() => { throw new Error("expected"); }, new Error("expected"));

    let operator = null;
    try { assert.throws(() => {}); } catch (e) { operator = e.operator; }
    vaelAssert.strictEquals(operator, "throws");
    let operator2 = null;
    try { assert.doesNotThrow(() => { throw new Error("x"); }); } catch (e) { operator2 = e.operator; }
    vaelAssert.strictEquals(operator2, "doesNotThrow");

    let numeric = null;
    try { assert.throws(() => { throw new Error("dup"); }, 42); } catch (e) { numeric = e; }
    vaelAssert.ok(numeric && numeric.code === "ERR_INVALID_ARG_TYPE");

    let ambiguous = null;
    try { assert.throws(() => { throw new Error("dup"); }, "dup"); } catch (e) { ambiguous = e; }
    vaelAssert.ok(ambiguous && ambiguous.code === "ERR_AMBIGUOUS_ARGUMENT");

    let twoStrings = null;
    try { assert.throws(() => { throw new Error("x"); }, "m1", "m2"); } catch (e) { twoStrings = e; }
    vaelAssert.ok(twoStrings && twoStrings.code === "ERR_INVALID_ARG_TYPE");
});

test("assert NASSERT-11/15/18: loose typed arrays, Error cause/errors, RegExp lastIndex", () => {
    assert.deepEqual(new Float32Array([0]), new Float32Array([-0]));
    nodeAssert.throws(() => assert.deepEqual(new Float64Array([NaN]), new Float64Array([NaN])), assert.AssertionError);
    assert.deepStrictEqual(new Float64Array([NaN]), new Float64Array([NaN]));
    nodeAssert.throws(() => assert.deepEqual(new ArrayBuffer(3), new SharedArrayBuffer(3)), assert.AssertionError);
    nodeAssert.throws(() => assert.deepEqual(new Int16Array([256]), new Uint16Array([256])), assert.AssertionError);

    nodeAssert.throws(
        () => assert.deepStrictEqual(new Error("m", { cause: 1 }), new Error("m", { cause: 2 })),
        assert.AssertionError,
    );
    assert.deepStrictEqual(new Error("m", { cause: 1 }), new Error("m", { cause: 1 }));
    nodeAssert.throws(
        () => assert.deepStrictEqual(new AggregateError([1], "m"), new AggregateError([2], "m")),
        assert.AssertionError,
    );

    const r1 = /a/g;
    r1.lastIndex = 1;
    nodeAssert.throws(() => assert.deepStrictEqual(r1, /a/g), assert.AssertionError);
});

test("assert NASSERT-14/16/20/21/24: rejects semantics, partial equality, Assert, AssertionError shape", async () => {
    let invalidReturn = null;
    try { await assert.rejects(() => 42); } catch (e) { invalidReturn = e; }
    vaelAssert.ok(invalidReturn && invalidReturn.code === "ERR_INVALID_RETURN_VALUE");

    let badPromise = null;
    try { await assert.rejects({ then() {} }); } catch (e) { badPromise = e; }
    vaelAssert.ok(badPromise && badPromise.code === "ERR_INVALID_ARG_TYPE");

    let syncBoom = null;
    try {
        await assert.doesNotReject(() => { throw new Error("sync-boom"); });
    } catch (e) { syncBoom = e; }
    vaelAssert.ok(syncBoom && syncBoom.message === "sync-boom" && !(syncBoom instanceof assert.AssertionError));

    assert.partialDeepStrictEqual({ a: 1, b: 2 }, { a: 1 });
    assert.partialDeepStrictEqual([1, 2, 3], [1, 2]);
    nodeAssert.throws(() => assert.partialDeepStrictEqual({ a: 1 }, { a: 1, b: 2 }), assert.AssertionError);
    nodeAssert.throws(() => assert.partialDeepStrictEqual([1, 2], [1, 2, 3]), assert.AssertionError);

    vaelAssert.strictEquals(typeof assert.Assert, "function");
    const strictInstance = new assert.Assert({ strict: true });
    vaelAssert.ok(strictInstance instanceof assert.Assert);
    strictInstance.strictEqual(1, 1);
    nodeAssert.throws(() => strictInstance.equal("1", 1), assert.AssertionError);
    const looseInstance = new assert.Assert();
    looseInstance.equal("1", 1);

    let missing = null;
    try { assert.strictEqual(1); } catch (e) { missing = e; }
    vaelAssert.ok(missing && missing.code === "ERR_MISSING_ARGS");

    const ae = new assert.AssertionError({ message: "m", actual: 1, expected: 2, operator: "==", diff: "simple" });
    vaelAssert.ok(!Object.keys(ae).includes("name"));
    vaelAssert.ok(String(ae).startsWith("AssertionError [ERR_ASSERTION]: m"));
    vaelAssert.strictEquals(ae.diff, "simple");
    let noNew = null;
    try { assert.AssertionError({ message: "m" }); } catch (e) { noNew = e; }
    vaelAssert.ok(noNew && noNew.code === "ERR_CONSTRUCT_CALL_REQUIRED");

    let matchErr = null;
    try { assert.match(42, /4/); } catch (e) { matchErr = e; }
    vaelAssert.ok(matchErr && matchErr.message.includes("Received type number"));

    let deepErr = null;
    try { assert.deepStrictEqual({ a: { b: { c: { d: 1 } } } }, { a: { b: { c: { d: 2 } } } }); } catch (e) { deepErr = e; }
    vaelAssert.ok(deepErr && deepErr.message.includes("d: 1") && deepErr.message.includes("d: 2"));
});

// ---------------------------------------------------------------------------
// node:readline
// ---------------------------------------------------------------------------

test("readline NRL-04/16/22: use-after-close, question resume, no-callback writes nothing", async () => {
    const input = new PassThrough();
    const rl = createInterface({ input });
    rl.close();
    nodeAssert.throws(() => rl.question("q?", () => {}), (e) => e.code === "ERR_USE_AFTER_CLOSE");
    nodeAssert.throws(() => rl.write("x"), (e) => e.code === "ERR_USE_AFTER_CLOSE");
    nodeAssert.throws(() => rl.pause(), (e) => e.code === "ERR_USE_AFTER_CLOSE");
    nodeAssert.throws(() => rl.resume(), (e) => e.code === "ERR_USE_AFTER_CLOSE");

    const input2 = new PassThrough();
    const rl2 = createInterface({ input: input2 });
    rl2.pause();
    const answerPromise = new Promise((resolve) => rl2.question("q? ", resolve));
    input2.write("answer\n");
    vaelAssert.strictEquals(await answerPromise, "answer");
    rl2.close();

    const input3 = new PassThrough();
    const output3 = new PassThrough();
    let written = "";
    output3.on("data", (c) => { written += c.toString(); });
    const rl3 = createInterface({ input: input3, output: output3 });
    rl3.question("query? ");
    await tick(10);
    vaelAssert.strictEquals(written, "");
    rl3.close();
});

test("readline NRL-05/06/23: shared bounded iterator that does not close the interface", async () => {
    const input = new PassThrough();
    const rl = createInterface({ input });
    const it1 = rl[Symbol.asyncIterator]();
    const it2 = rl[Symbol.asyncIterator]();
    vaelAssert.strictEquals(it1, it2);
    input.write("only-once\n");
    nodeAssert.deepStrictEqual(await it1.next(), { value: "only-once", done: false });
    await it1.return();
    vaelAssert.strictEquals(rl.closed, false);
    const answer = new Promise((resolve) => rl.question("again? ", resolve));
    input.write("still-alive\n");
    vaelAssert.strictEquals(await answer, "still-alive");
    rl.close();

    const fake = new EventEmitter();
    const rl2 = createInterface({ input: fake });
    const it3 = rl2[Symbol.asyncIterator]();
    fake.emit("data", "x\n".repeat(10000));
    rl2.close();
    let count = 0;
    for (;;) {
        const next = await it3.next();
        if (next.done) break;
        count += 1;
    }
    vaelAssert.strictEquals(count, 4096);
});

test("readline NRL-07/08/09/15/18: terminators, crlfDelay, reentrancy, long lines, truncated UTF-8", async () => {
    const input = new PassThrough();
    const rl = createInterface({ input });
    const lines = [];
    rl.on("line", (l) => lines.push(l));
    input.write("a\u2028b\u2029c\n");
    await tick(10);
    nodeAssert.deepStrictEqual(lines, ["a", "b", "c"]);
    rl.close();

    const input2 = new PassThrough();
    const rl2 = createInterface({ input: input2 });
    const lines2 = [];
    rl2.on("line", (l) => lines2.push(l));
    input2.write("a\r");
    await tick(160);
    input2.write("\nb\n");
    await tick(10);
    nodeAssert.deepStrictEqual(lines2, ["a", "", "b"]);
    rl2.close();

    const input3 = new PassThrough();
    const rl3 = createInterface({ input: input3, crlfDelay: Infinity });
    const lines3 = [];
    rl3.on("line", (l) => lines3.push(l));
    input3.write("a\r");
    await tick(160);
    input3.write("\nb\n");
    await tick(10);
    nodeAssert.deepStrictEqual(lines3, ["a", "b"]);
    rl3.close();

    const input4 = new PassThrough();
    const rl4 = createInterface({ input: input4 });
    const lines4 = [];
    rl4.on("line", (l) => {
        lines4.push(l);
        if (l === "a") rl4.write("Z");
    });
    input4.write("a\nb\n");
    await tick(10);
    nodeAssert.deepStrictEqual(lines4, ["a", "b"]);
    input4.write("\n");
    await tick(10);
    nodeAssert.deepStrictEqual(lines4, ["a", "b", "Z"]);
    rl4.close();

    const input5 = new PassThrough();
    const rl5 = createInterface({ input: input5 });
    const lines5 = [];
    rl5.on("line", (l) => lines5.push(l));
    const longLine = "y".repeat(1048577);
    input5.write(`${longLine}\n`);
    await tick(20);
    vaelAssert.strictEquals(lines5.length, 1);
    vaelAssert.strictEquals(lines5[0].length, 1048577);
    rl5.close();

    const input6 = new PassThrough();
    const rl6 = createInterface({ input: input6 });
    const lines6 = [];
    rl6.on("line", (l) => lines6.push(l));
    input6.write(Buffer.from([0x61, 0x62, 0x63, 0xe2, 0x82]));
    input6.end();
    await tick(10);
    nodeAssert.deepStrictEqual(lines6, ["abc"]);
});

test("readline NRL-10/11/22: promises positional args, batch autoCommit/commit, abort cause", async () => {
    const input = new PassThrough();
    const output = new PassThrough();
    const completer = () => [[], 0];
    const rl = readlinePromises.createInterface(input, output, completer, true);
    vaelAssert.strictEquals(rl.output, output);
    vaelAssert.strictEquals(rl.completer, completer);
    vaelAssert.strictEquals(rl.terminal, true);
    rl.close();

    const ac = new AbortController();
    const acInput = new PassThrough();
    const rl2 = readlinePromises.createInterface({ input: acInput });
    const reason = new Error("abort-question");
    const pending = rl2.question("q? ", { signal: ac.signal });
    let caught = null;
    pending.catch((e) => { caught = e; });
    ac.abort(reason);
    await tick(20);
    vaelAssert.ok(caught && caught.name === "AbortError");
    vaelAssert.strictEquals(caught.cause, reason);
    rl2.close();

    const writes = [];
    let pendingCallback = null;
    const fakeWritable = {
        write(chunk, cb) {
            writes.push(String(chunk));
            pendingCallback = cb;
        },
    };
    const batch = new readlinePromises.Readline(fakeWritable, {});
    batch.cursorTo(5).moveCursor(1, 0);
    let committed = false;
    const commitPromise = batch.commit().then(() => { committed = true; });
    await tick(10);
    vaelAssert.strictEquals(committed, false);
    vaelAssert.strictEquals(writes.length, 1);
    pendingCallback();
    await commitPromise;
    vaelAssert.strictEquals(committed, true);

    const autoWrites = [];
    const autoWritable = {
        write(chunk, cb) {
            autoWrites.push(String(chunk));
            if (typeof cb === "function") cb();
            return true;
        },
    };
    const auto = new readlinePromises.Readline(autoWritable, { autoCommit: true });
    auto.clearLine(-1);
    await tick(20);
    vaelAssert.ok(autoWrites.length >= 1 && autoWrites[0].includes("\x1b[1K"));
});

test("readline NRL-12/13/14: terminal key handling, keypress parsing, lazy attach", async () => {
    const input = new PassThrough();
    const rl = createInterface({ input, terminal: true, completer: () => [["hello"], 0] });
    rl.write("hel", { name: "h", sequence: "h" });
    rl.write("l", { name: "l", sequence: "l" });
    rl.write("o", { name: "o", sequence: "o" });
    vaelAssert.strictEquals(rl.line, "hello");
    let emitted = null;
    rl.on("line", (l) => { emitted = l; });
    rl.write(null, { name: "return" });
    vaelAssert.strictEquals(emitted, "hello");
    rl.write("hel", { name: "h", sequence: "h" });
    rl.write(null, { name: "tab" });
    vaelAssert.strictEquals(rl.line, "hello");
    rl.close();

    const keysInput = new PassThrough();
    const keyNames = [];
    keysInput.on("keypress", (_s, k) => keyNames.push(k.name));
    emitKeypressEvents(keysInput);
    keysInput.write("\x1b[3~");
    await tick(10);
    nodeAssert.deepStrictEqual(keyNames, ["delete"]);
    keysInput.write("\x1b");
    keysInput.write("[A");
    await tick(10);
    nodeAssert.deepStrictEqual(keyNames, ["delete", "up"]);
    keysInput.write("\x1b[1;5A");
    await tick(10);
    vaelAssert.strictEquals(keyNames[2], "up");

    const lazyInput = new PassThrough();
    emitKeypressEvents(lazyInput);
    lazyInput.write("abc");
    await tick(10);
    vaelAssert.strictEquals(lazyInput.readableLength, 3);
    lazyInput.on("keypress", () => {});
    await tick(10);
    vaelAssert.strictEquals(lazyInput.readableLength, 0);
});

test("readline NRL-17/19/20/24/25/26: cursor pos, history rules, cursor validation, captured input, signal shape", async () => {
    const input = new PassThrough();
    const rl = createInterface({ input, prompt: "abc> " });
    rl.line = "xy";
    rl.cursor = 2;
    nodeAssert.deepStrictEqual(rl.getCursorPos(), { rows: 0, cols: 7 });
    rl.close();

    const out = new PassThrough();
    const writes = [];
    const fakeOut = { write(s) { writes.push(s); return true; } };
    nodeAssert.throws(() => cursorTo(fakeOut, NaN), (e) => e.code === "ERR_INVALID_ARG_VALUE");
    vaelAssert.strictEquals(writes.length, 0);
    vaelAssert.strictEquals(cursorTo(fakeOut, "x"), true);
    vaelAssert.strictEquals(writes.length, 0);
    nodeAssert.throws(() => cursorTo(fakeOut, 1, 2, "nope"), (e) => e instanceof TypeError);
    nodeAssert.throws(() => moveCursor(fakeOut, NaN, 0), (e) => e.code === "ERR_INVALID_ARG_VALUE");
    void out;

    const hInput = new PassThrough();
    const hRl = createInterface({ input: hInput });
    hInput.write("one\ntwo\n");
    await tick(10);
    nodeAssert.deepStrictEqual(hRl.history, []);
    hRl.close();

    const tInput = new PassThrough();
    const tRl = createInterface({ input: tInput, terminal: true, historySize: 0.5 });
    tInput.write("one\none\ntwo\n");
    await tick(10);
    vaelAssert.ok(tRl.history.length <= 1);
    tRl.close();

    nodeAssert.throws(
        () => createInterface({ input: new PassThrough(), history: "nope" }),
        (e) => e.code === "ERR_INVALID_ARG_TYPE",
    );

    const capInput = new PassThrough();
    const capRl = createInterface({ input: capInput, terminal: true });
    capInput.write(`${"a".repeat(400000)}\n`);
    capInput.write(`${"b".repeat(400000)}\n`);
    capInput.write(`${"c".repeat(400000)}\n`);
    await tick(20);
    const retained = capRl.history.join("").length;
    vaelAssert.ok(retained <= 1048576, `retained=${retained}`);
    capRl.close();

    const origInput = new PassThrough();
    const rl2 = createInterface({ input: origInput });
    rl2.input = new PassThrough();
    rl2.close();
    vaelAssert.strictEquals(origInput.listenerCount("data"), 0);

    nodeAssert.throws(
        () => createInterface({
            input: new PassThrough(),
            signal: { aborted: false, addEventListener() {} },
        }),
        (e) => e.code === "ERR_INVALID_ARG_TYPE",
    );
});

test("readline NRL-02/03/21: exports are mutable and tamper-resistant line processing", async () => {
    const readlineDefault = (await import("node:readline")).default;
    vaelAssert.strictEquals(Object.isFrozen(readlineDefault), false);
    readlineDefault.__batch4bPatch = 1;
    vaelAssert.strictEquals(readlineDefault.__batch4bPatch, 1);
    delete readlineDefault.__batch4bPatch;

    const input = new PassThrough();
    const rl = createInterface({ input });
    const lines = [];
    rl.on("line", (l) => lines.push(l));
    const originalCharCodeAt = String.prototype.charCodeAt;
    const originalUnshift = Array.prototype.unshift;
    try {
        String.prototype.charCodeAt = function () { throw new Error("charCodeAt tampered"); };
        Array.prototype.unshift = function () { throw new Error("unshift tampered"); };
        input.write("safe\n");
    } finally {
        String.prototype.charCodeAt = originalCharCodeAt;
        Array.prototype.unshift = originalUnshift;
    }
    await tick(10);
    nodeAssert.deepStrictEqual(lines, ["safe"]);
    rl.close();
});

// ---------------------------------------------------------------------------
// Round 2 regression tests
// ---------------------------------------------------------------------------

test("R2 stream BYOB: exact-length return, EOF zero, SAB/detached/shrunk rejection", async () => {
    const stream = new ReadableStream({
        type: "bytes",
        start(c) {
            c.enqueue(new Uint8Array([104, 105]));
            c.close();
        },
    });
    const byob = stream.getReader({ mode: "byob" });
    const view = new Uint8Array(8);
    view.fill(65);
    const first = await byob.read(view);
    vaelAssert.strictEquals(first.done, false);
    vaelAssert.strictEquals(first.value.length, 2, "BYOB must return a view sliced to count, not the full buffer");
    vaelAssert.strictEquals(first.value[0], 104);
    vaelAssert.strictEquals(first.value[1], 105);
    const eof = await byob.read(new Uint8Array(4));
    vaelAssert.strictEquals(eof.done, true);
    vaelAssert.strictEquals(eof.value.length, 0, "BYOB EOF value must be zero-length");

    const stream2 = new ReadableStream({ type: "bytes", start(c) { c.enqueue(new Uint8Array([1])); } });
    const byob2 = stream2.getReader({ mode: "byob" });
    let sabErr = null;
    try { await byob2.read(new Uint8Array(new SharedArrayBuffer(8))); } catch (e) { sabErr = e; }
    vaelAssert.ok(sabErr instanceof TypeError, `SAB-backed BYOB view must reject, got ${sabErr}`);

    let ctrl;
    const stream3 = new ReadableStream({ type: "bytes", start(c) { ctrl = c; } });
    const byob3 = stream3.getReader({ mode: "byob" });
    const rab = new ArrayBuffer(8, { maxByteLength: 8 });
    const shrunkView = new Uint8Array(rab, 0, 8);
    const pending = byob3.read(shrunkView);
    let pendingErr = null;
    pending.catch((e) => { pendingErr = e; });
    rab.resize(2);
    setTimeout(() => ctrl.enqueue(new Uint8Array([65, 66, 67])), 10);
    await tick(40);
    vaelAssert.ok(pendingErr instanceof TypeError, `shrunk view must reject, got ${pendingErr}`);
    const recovered = await byob3.read(new Uint8Array(8));
    vaelAssert.strictEquals(recovered.done, false);
    vaelAssert.strictEquals(recovered.value.length, 3, "dequeued bytes must not be lost on shrink");
    vaelAssert.strictEquals(recovered.value[0], 65);

    nodeAssert.throws(() => ctrl.respond(-1), TypeError);
    nodeAssert.throws(() => ctrl.respond(999), (e) => e instanceof TypeError || e instanceof RangeError);
});

test("R2 stream pipeTo: abort race wins over stopImmediatePropagation with preventCancel", async () => {
    const src = new ReadableStream({ pull() { return new Promise(() => {}); } });
    const dst = new WritableStream({ write() {} });
    const ac = new AbortController();
    ac.signal.addEventListener("abort", (ev) => ev.stopImmediatePropagation());
    const piped = src.pipeTo(dst, { signal: ac.signal, preventCancel: true, preventAbort: true });
    let caught = null;
    piped.catch((e) => { caught = e; });
    ac.abort(new Error("stop-pipe"));
    await tick(30);
    vaelAssert.ok(caught && caught.message === "stop-pipe", `pipeTo must reject via abort race, got ${caught && caught.message}`);
    vaelAssert.strictEquals(src.locked, false);
    vaelAssert.strictEquals(dst.locked, false);
});

test("R2 writable ready: fail/abort rejects pending writer.ready", async () => {
    const ws = new WritableStream({ write() { return new Promise(() => {}); } }, { highWaterMark: 1 });
    const writer = ws.getWriter();
    const writeP = writer.write("a");
    writeP.catch(() => {});
    let readyErr = null;
    writer.ready.catch((e) => { readyErr = e; });
    await writer.abort(new Error("boom-ready"));
    await tick(20);
    vaelAssert.ok(readyErr && readyErr.message === "boom-ready", `writer.ready must reject on fail, got ${readyErr && readyErr.message}`);
});

test("R2 TextDecoderStream: label/fatal signature and label validation", async () => {
    let labelErr = null;
    try { new TextDecoderStream("not-a-real-encoding"); } catch (e) { labelErr = e; }
    vaelAssert.ok(labelErr instanceof RangeError, `invalid label must throw RangeError, got ${labelErr}`);
    const bad = new ReadableStream({
        start(c) { c.enqueue(new Uint8Array([0xff, 0xfe])); c.close(); },
    }).pipeThrough(new TextDecoderStream("utf-8", { fatal: true }));
    let decodeErr = null;
    try { await new Response(bad).text(); } catch (e) { decodeErr = e; }
    vaelAssert.ok(decodeErr !== null, "fatal decoder must reject invalid UTF-8");
});

test("R2 stream construct sync callback and finished cleanup semantics", async () => {
    let writes = 0;
    const w = new Writable({
        construct(cb) { cb(); },
        write(_c, _e, cb) { writes += 1; cb(); },
    });
    await finishedAsync(w.end("x"));
    vaelAssert.strictEquals(writes, 1, "synchronous construct must not stall the writable queue");

    const w2 = new Writable({ write(_c, _e, cb) { cb(); } });
    let callbackCalls = 0;
    const cleanup = finished(w2, () => { callbackCalls += 1; });
    vaelAssert.strictEquals(typeof cleanup, "function");
    cleanup();
    w2.end();
    await tick(20);
    vaelAssert.strictEquals(callbackCalls, 0, "finished() cleanup must only remove listeners, never invoke cb");

    const w3 = new Writable({ write(_c, _e, cb) { cb(); } });
    await finishedAsync(w3.end());
    vaelAssert.strictEquals(w3.listenerCount("finish"), 0, "promises.finished default cleanup must remove listeners");
});

test("R2 consumers: large ASCII string within byte budget succeeds", async () => {
    const big = "a".repeat(23 * 1024 * 1024);
    const text = await consumers.text(Readable.from([big]));
    vaelAssert.strictEquals(text.length, big.length);
});

test("R2 Readable asyncIterator applies backpressure to the source", async () => {
    let readCalls = 0;
    const r = new Readable({
        read() {
            readCalls += 1;
            this.push(Buffer.alloc(10));
        },
    });
    const it = r[Symbol.asyncIterator]();
    const first = await it.next();
    vaelAssert.strictEquals(first.done, false);
    await it.return();
    await tick(20);
    vaelAssert.ok(readCalls < 100, `_read must be paused by backpressure, got ${readCalls} calls`);
    vaelAssert.strictEquals(r.readableDidRead, true);
});

test("R2 Duplex.from web pairs release locks on destroy; pipeline removes error listeners; Writable.toWeb cleans up", async () => {
    const ws = new WritableStream({ write() {} });
    const fromWritable = Duplex.from(ws);
    fromWritable.destroy();
    await tick(20);
    vaelAssert.strictEquals(ws.locked, false, "Duplex.from(writable) destroy must release the Web writer lock");

    const rs = new ReadableStream({ start(c) { c.enqueue("x"); } });
    const ws2 = new WritableStream({ write() {} });
    const pair = Duplex.fromWeb({ readable: rs, writable: ws2 });
    pair.destroy();
    await tick(20);
    vaelAssert.strictEquals(rs.locked, false);
    vaelAssert.strictEquals(ws2.locked, false);

    const src = new PassThrough();
    const dst = new Writable({ write(_c, _e, cb) { cb(); } });
    await pipelineAsync(src.end("hi"), dst);
    vaelAssert.strictEquals(src.listenerCount("error"), 0, "pipeline must remove per-stage error listeners");
    vaelAssert.strictEquals(dst.listenerCount("error"), 0);

    const w = new Writable({ write(_c, _e, cb) { cb(); } });
    const writer = Writable.toWeb(w).getWriter();
    await writer.close();
    vaelAssert.strictEquals(w.listenerCount("error"), 0, "Writable.toWeb close must remove its error listener");
});

test("R2 events: no Symbol.for escape hatch, facade copies, EAR options form, on() watermarks/errors", async () => {
    vaelAssert.strictEquals(
        Object.getOwnPropertyDescriptor(EventTarget.prototype, Symbol.for("vaeljs.eventTargetListeners")),
        undefined,
        "EventTarget.prototype must not expose listeners via Symbol.for",
    );
    const target = new EventTarget();
    target.addEventListener("z", () => {});
    vaelAssert.strictEquals(getEventListeners(target, "z").length, 1, "EventTarget listeners still visible via private wiring");

    const ee = new EventEmitter();
    const originalSlice = Array.prototype.slice;
    try {
        Array.prototype.slice = function () { throw new Error("slice-tampered"); };
        ee.on("x", () => {});
        ee.on("x", () => {});
    } finally {
        Array.prototype.slice = originalSlice;
    }
    vaelAssert.strictEquals(ee._events.x.length, 2);
    ee._events.x.push(() => {});
    vaelAssert.strictEquals(ee.listenerCount("x"), 2, "_events facade must be a copy, not the raw internal list");

    const ear = new EventEmitterAsyncResource({ name: "r2-ear", captureRejections: false });
    vaelAssert.strictEquals(ear.runInAsyncScope(() => 7), 7);
    vaelAssert.strictEquals(typeof ear.triggerAsyncId(), "number");
    vaelAssert.strictEquals(Object.prototype.hasOwnProperty.call(ear, "_asyncResource"), false);

    nodeAssert.throws(
        () => on(new EventEmitter(), "x", { highWaterMark: 1, lowWaterMark: 2 }),
        (e) => e.code === "ERR_OUT_OF_RANGE",
    );

    const ee2 = new EventEmitter();
    const it = on(ee2, "x");
    const p1 = it.next();
    const p2 = it.next();
    const settled = [];
    p1.catch((e) => settled.push(e.message));
    p2.catch((e) => settled.push(e.message));
    ee2.emit("error", new Error("multi-reject"));
    await tick(20);
    vaelAssert.strictEquals(settled.length, 2, "errorHandler must reject ALL pending next() waiters");
    await it.return();
    nodeAssert.deepStrictEqual(await it.next(), { value: undefined, done: true });
});

test("R2 diagnostics: ALS as store via runStores, name validation, async subscriber errors", async () => {
    const als = new AsyncLocalStorage();
    const ch = dc.channel("batch4b:als-run");
    ch.bindStore(als);
    const ctx = { marker: 42 };
    const seen = ch.runStores(ctx, () => als.getStore());
    vaelAssert.strictEquals(seen, ctx, "ALS.getStore() must see the bound store inside runStores");
    nodeAssert.throws(() => dc.channel(42), (e) => e.code === "ERR_INVALID_ARG_TYPE");
    nodeAssert.throws(() => new dc.Channel(42), (e) => e.code === "ERR_INVALID_ARG_TYPE");

    const capture = captureUncaught();
    try {
        dc.subscribe("batch4b:async-err", () => { throw new Error("async-sub-boom"); });
        dc.channel("batch4b:async-err").publish({});
        vaelAssert.strictEquals(capture.seen.length, 0, "subscriber errors must never surface synchronously");
        await tick(30);
        vaelAssert.ok(capture.seen.some((e) => e.message === "async-sub-boom"));
    } finally {
        capture.stop();
    }
});

test("R2 assert: lastIndex, cycle poisoning, partial Set/Map/array/boxed, Assert missing args, DAG format bound", () => {
    assert.deepStrictEqual(/a/, /a/);
    const r1 = /a/g;
    r1.lastIndex = 1;
    nodeAssert.throws(() => assert.deepStrictEqual(r1, /a/g), assert.AssertionError);
    assert.deepStrictEqual(/a/g, /a/g);

    const a = { diff: 1 };
    a.self = a;
    const b = { diff: 2 };
    b.self = b;
    nodeAssert.throws(() => assert.deepStrictEqual(new Set([a]), new Set([b])), assert.AssertionError);
    nodeAssert.throws(() => assert.deepStrictEqual(new Map([[a, 1]]), new Map([[b, 1]])), assert.AssertionError);
    const a2 = { diff: 1 };
    a2.self = a2;
    const b2 = { diff: 1 };
    b2.self = b2;
    assert.deepStrictEqual(new Set([a2]), new Set([b2]));

    assert.partialDeepStrictEqual([1, 2, 3], [2, 3]);
    nodeAssert.throws(() => assert.partialDeepStrictEqual([1, 2, 3], [3, 2]), assert.AssertionError);
    assert.partialDeepStrictEqual(new Set([1, 2, 3]), new Set([2, 3]));
    nodeAssert.throws(() => assert.partialDeepStrictEqual(new Set([1, 2]), new Set([3])), assert.AssertionError);
    assert.partialDeepStrictEqual(new Map([[1, { a: 1, b: 2 }], [2, 9]]), new Map([[1, { a: 1 }]]));
    nodeAssert.throws(() => assert.partialDeepStrictEqual(new Map([[1, 1]]), new Map([[1, 2]])), assert.AssertionError);
    assert.partialDeepStrictEqual(new Number(1), new Number(1));
    nodeAssert.throws(() => assert.partialDeepStrictEqual(new Number(1), new Number(2)), assert.AssertionError);

    let missing = null;
    try { new assert.Assert().strictEqual(1); } catch (e) { missing = e; }
    vaelAssert.ok(missing && missing.code === "ERR_MISSING_ARGS", `Assert forwarding must preserve arguments.length, got ${missing && missing.code}`);

    let leaf = { v: 1 };
    let dag = leaf;
    for (let d = 0; d < 20; d++) dag = { l: dag, r: dag };
    let dagErr = null;
    try { assert.deepStrictEqual(dag, {}); } catch (e) { dagErr = e; }
    vaelAssert.ok(dagErr && dagErr.message.length <= 2000, `DAG inspect must be bounded, length=${dagErr && dagErr.message.length}`);
});

test("R2 readline: overlong escape flush, buffer ceiling, history rules, batch cap, history element validation", async () => {
    const keysInput = new PassThrough();
    const keyNames = [];
    keysInput.on("keypress", (_s, k) => keyNames.push(k.name));
    emitKeypressEvents(keysInput);
    keysInput.write("\x1b[" + "1;".repeat(300));
    await tick(20);
    vaelAssert.ok(keyNames.includes("escape"), `overlong CSI must flush a lone escape, got ${keyNames.slice(0, 8).join(",")}`);
    keysInput.destroy();

    nodeAssert.throws(
        () => createInterface({ input: new PassThrough(), history: [42] }),
        (e) => e.code === "ERR_INVALID_ARG_TYPE",
    );

    const input = new PassThrough();
    const rl = createInterface({ input, terminal: true });
    const longLine = "a".repeat(1048577);
    input.write(`${longLine}\n`);
    await tick(20);
    vaelAssert.strictEquals(rl.history.length, 0, "a single line over the 1 MiB history cap must not be retained");
    rl.close();

    const batchInput = new PassThrough();
    const fakeWritable = { write(_c, cb) { if (typeof cb === "function") cb(); return true; } };
    const batch = new readlinePromises.Readline(fakeWritable, {});
    for (let i = 0; i < 65536; i++) batch.cursorTo(1);
    nodeAssert.throws(() => batch.cursorTo(1), (e) => e.code === "ERR_OUT_OF_RANGE");
    void batchInput;
});

test("R3 BYOB: byobRequest.view/respond fulfills pending read", async () => {
    let sawReqView = null;
    const rs = new ReadableStream({
        type: "bytes",
        pull(ctrl) {
            const req = ctrl.byobRequest;
            if (req) {
                sawReqView = req.view;
                req.view[0] = 65;
                req.view[1] = 66;
                req.view[2] = 67;
                req.respond(3);
            }
        },
    });
    const reader = rs.getReader({ mode: "byob" });
    const view = new Uint8Array(8);
    const res = await reader.read(view);
    vaelAssert.ok(sawReqView === view, "byobRequest.view must be the pending view object");
    vaelAssert.strictEquals(res.done, false);
    vaelAssert.strictEquals(res.value.length, 3);
    vaelAssert.strictEquals(res.value[0], 65);
    vaelAssert.strictEquals(res.value[2], 67);
    await reader.cancel(new Error("done-r3")).catch(() => {});
});

test("R3 BYOB: remainder survives controller.close() and Uint16 view alignment", async () => {
    let ctrl2;
    const rs = new ReadableStream({
        type: "bytes",
        start(c) { ctrl2 = c; c.enqueue(new Uint8Array([97, 98, 99, 100, 101, 102, 103, 104])); },
    });
    const reader = rs.getReader({ mode: "byob" });
    const first = await reader.read(new Uint8Array(3));
    vaelAssert.strictEquals(first.value.length, 3);
    ctrl2.close();
    const second = await reader.read(new Uint8Array(8));
    vaelAssert.strictEquals(second.done, false, "remainder must be delivered before done after close");
    vaelAssert.strictEquals(second.value.length, 5);
    vaelAssert.strictEquals(second.value[0], 100);
    const third = await reader.read(new Uint8Array(8));
    vaelAssert.strictEquals(third.done, true);

    const rs16 = new ReadableStream({
        type: "bytes",
        start(c) { c.enqueue(new Uint8Array([1, 0, 2, 0, 3])); c.close(); },
    });
    const r16 = rs16.getReader({ mode: "byob" });
    const res16 = await r16.read(new Uint16Array(4));
    vaelAssert.ok(res16.value instanceof Uint16Array, `result must keep caller ctor, got ${res16.value && res16.value.constructor.name}`);
    vaelAssert.strictEquals(res16.value.length, 2, "5 source bytes align down to 2 Uint16 elements");
});

test("R3 TransformStream: async rejection errors readable, abort/cancel propagate, backpressure gates", async () => {
    const bad = new TransformStream({
        async transform() { throw new Error("tx-boom"); },
    });
    const badWriter = bad.writable.getWriter();
    const badReader = bad.readable.getReader();
    const writeErrP = badWriter.write("x").then(() => null, (e) => e);
    let readErr = null;
    try { await badReader.read(); } catch (e) { readErr = e; }
    vaelAssert.ok(readErr && readErr.message === "tx-boom", `readable must reject with transform error, got ${readErr}`);
    vaelAssert.ok((await writeErrP) !== null, "writer.write must reject too");

    const ts = new TransformStream({ transform(c, ctl) { ctl.enqueue(c); } });
    const w = ts.writable.getWriter();
    const r = ts.readable.getReader();
    const pendingRead = r.read();
    pendingRead.catch(() => {});
    await w.abort(new Error("abort-tx"));
    let abortReadErr = null;
    try { await pendingRead; } catch (e) { abortReadErr = e; }
    vaelAssert.ok(abortReadErr && abortReadErr.message === "abort-tx", `writable.abort must error readable, got ${abortReadErr}`);

    let transforms = 0;
    const bp = new TransformStream({
        transform(c, ctl) { transforms += 1; ctl.enqueue(c); },
    });
    const bpWriter = bp.writable.getWriter();
    const bpReader = bp.readable.getReader();
    const writes = [bpWriter.write("a"), bpWriter.write("b"), bpWriter.write("c")];
    writes.forEach((p) => p.catch(() => {}));
    await tick(30);
    vaelAssert.strictEquals(transforms, 1, `backpressure must gate later writes, transforms=${transforms}`);
    const v1 = await bpReader.read();
    const v2 = await bpReader.read();
    const v3 = await bpReader.read();
    vaelAssert.strictEquals(v1.value, "a");
    vaelAssert.strictEquals(v2.value, "b");
    vaelAssert.strictEquals(v3.value, "c");
    await Promise.all(writes);
});

test("R3 Readable asyncIterator: true pull-based backpressure", async () => {
    let produced = 0;
    async function* gen() {
        for (let i = 0; i < 100; i++) { produced += 1; yield i; }
    }
    const stream = Readable.from(gen(), { highWaterMark: 1 });
    const iter = stream[Symbol.asyncIterator]();
    const first = await iter.next();
    vaelAssert.strictEquals(first.value, 0);
    await tick(40);
    vaelAssert.ok(produced < 50, `producer must not run ahead unbounded, produced=${produced}`);
    await iter.return();
});

test("R3 EventEmitter: Object.prototype.listener and Array species immunity", async () => {
    const ee = new EventEmitter();
    const fn = () => {};
    ee.on("z", fn);
    Object.prototype.listener = () => { throw new Error("polluted-listener"); };
    try {
        vaelAssert.strictEquals(ee.listenerCount("z", fn), 1, "polluted Object.prototype.listener must not affect unwrap");
    } finally {
        delete Object.prototype.listener;
    }

    const ee2 = new EventEmitter();
    let hits = 0;
    ee2.on("a", () => { hits += 1; });
    ee2.on("a", () => { hits += 1; });
    const speciesDesc = Object.getOwnPropertyDescriptor(Array, Symbol.species);
    Object.defineProperty(Array, Symbol.species, {
        value: function () { throw new Error("species-boom"); },
        configurable: true,
    });
    try {
        vaelAssert.strictEquals(ee2.listeners("a").length, 2);
        ee2.emit("a");
        vaelAssert.strictEquals(hits, 2);
    } finally {
        if (speciesDesc) Object.defineProperty(Array, Symbol.species, speciesDesc);
        else delete Array[Symbol.species];
    }
});

test("R3 assert/util: partial DAG memo, spoofed size, deep 600, skipPrototype sparse, null-proto throws", async () => {
    const mkDag = (leafVal) => {
        let node = { v: leafVal };
        for (let i = 0; i < 30; i++) node = { l: node, r: node };
        return node;
    };
    assert.partialDeepStrictEqual(mkDag(1), mkDag(1));
    let dagMismatch = null;
    try { assert.partialDeepStrictEqual(mkDag(1), mkDag(2)); } catch (e) { dagMismatch = e; }
    vaelAssert.ok(dagMismatch !== null && dagMismatch.name === "AssertionError", "unequal DAG must fail fast with AssertionError");

    const s1 = new Set([1, 2]);
    Object.defineProperty(s1, "size", { value: 999, configurable: true });
    assert.deepStrictEqual(s1, new Set([1, 2]));
    const m1 = new Map([["a", 1]]);
    Object.defineProperty(m1, "size", { value: 555, configurable: true });
    assert.deepStrictEqual(m1, new Map([["a", 1]]));

    const mkDeep = (depth, leaf) => {
        let o = { leaf };
        for (let i = 0; i < depth; i++) o = { n: o };
        return o;
    };
    assert.deepStrictEqual(mkDeep(600, 7), mkDeep(600, 7));

    const aSkip = new assert.Assert({ skipPrototype: true });
    aSkip.deepStrictEqual([1, , 2], [1, , 2]);
    let sparseErr = null;
    try { aSkip.deepStrictEqual([1, , 2], [1, undefined, 2]); } catch (e) { sparseErr = e; }
    vaelAssert.ok(sparseErr !== null, "hole vs undefined must not deep-equal under skipPrototype");
    let lenErr = null;
    try { aSkip.deepStrictEqual([1, , 2], [1, 2, ]); } catch (e) { lenErr = e; }
    vaelAssert.ok(lenErr !== null, "different lengths must not deep-equal under skipPrototype");

    let caught1 = null;
    try { assert.doesNotThrow(() => { throw Object.create(null); }); } catch (e) { caught1 = e; }
    vaelAssert.ok(caught1 && caught1.name === "AssertionError", `doesNotThrow null-proto must raise AssertionError, got ${caught1 && caught1.name}`);
    let caught2 = null;
    try { assert.throws(() => { throw Object.create(null); }, /a/); } catch (e) { caught2 = e; }
    vaelAssert.ok(caught2 && caught2.name === "AssertionError", `throws null-proto must raise AssertionError, got ${caught2 && caught2.name}`);
});

test("R3 diagnostics_channel: traceCallback preserves callback this", async () => {
    const tc = dc.tracingChannel("r3-trace-cb");
    const thisArg = { marker: 42 };
    let seenThis = null;
    tc.traceCallback((cb) => cb.call(thisArg, null, "ok"), -1, {}, undefined, function () {
        seenThis = this;
    });
    vaelAssert.ok(seenThis === thisArg, "traceCallback wrapper must preserve callback this");
});

test("R3 diagnostics_channel: traceCallback callback throw publishes error channel", async () => {
    const tc = dc.tracingChannel("r3-trace-cb-throw");
    let errorSeen = null;
    tc.error.subscribe((ctx) => { errorSeen = ctx.error; });
    let thrown = null;
    try {
        tc.traceCallback((cb) => cb(null, "ok"), -1, {}, undefined, () => { throw new Error("cb-boom-2"); });
    } catch (e) { thrown = e; }
    vaelAssert.ok(thrown && thrown.message === "cb-boom-2", `callback throw must propagate, got ${thrown}`);
    vaelAssert.ok(errorSeen && errorSeen.message === "cb-boom-2", `error channel must see callback throw, got ${errorSeen}`);

    const tc2 = dc.tracingChannel("r3-atomic-sub");
    let subErr = null;
    try { tc2.subscribe({ start() {}, error: 42 }); } catch (e) { subErr = e; }
    vaelAssert.ok(subErr !== null, "invalid subscriber entry must throw");
    vaelAssert.strictEquals(tc2.start.hasSubscribers, false, "subscribe must be atomic: start must not be subscribed on failure");
    const bc = dc.boundedChannel("r3-atomic-bounded");
    let bcErr = null;
    try { bc.subscribe({ start() {}, end: "nope" }); } catch (e) { bcErr = e; }
    vaelAssert.ok(bcErr !== null, "invalid bounded subscriber must throw");
    vaelAssert.strictEquals(bc.start.hasSubscribers, false, "bounded subscribe must be atomic");
});

test("R3 readline: overlong CSI 5000 and concurrent asyncIterator next()", async () => {
    const csiInput = new PassThrough();
    const keyNames = [];
    csiInput.on("keypress", (_s, k) => keyNames.push(k.name));
    emitKeypressEvents(csiInput);
    csiInput.write("\x1b[" + ";".repeat(5000) + "A");
    await tick(30);
    vaelAssert.ok(keyNames.includes("escape"), `overlong CSI must flush lone escape, got ${keyNames.slice(0, 6).join(",")}`);
    csiInput.destroy();

    const input = new PassThrough();
    const rl = createInterface({ input });
    const it = rl[Symbol.asyncIterator]();
    const p1 = it.next();
    const p2 = it.next();
    input.write("one\n");
    input.write("two\n");
    const r1 = await p1;
    const r2 = await p2;
    vaelAssert.strictEquals(r1.value, "one");
    vaelAssert.strictEquals(r2.value, "two");
    rl.close();
});

// ---------------------------------------------------------------------------
// Round 4 regression tests
// ---------------------------------------------------------------------------

test("R4 BYOB: concurrent reads queue FIFO and respondWithNewView validates", async () => {
    let ctrl = null;
    const rs = new ReadableStream({
        type: "bytes",
        start(c) { ctrl = c; },
    });
    const reader = rs.getReader({ mode: "byob" });
    const v1 = new Uint8Array(4);
    const v2 = new Uint8Array(4);
    const p1 = reader.read(v1);
    const p2 = reader.read(v2);
    p1.catch(() => {});
    p2.catch(() => {});
    await tick(20);
    vaelAssert.ok(ctrl !== null, "controller must be captured from start");
    vaelAssert.strictEquals(ctrl.byobRequest.view, v1, "oldest pending BYOB request must be exposed first");
    nodeAssert.throws(() => ctrl.byobRequest.respondWithNewView(new ArrayBuffer(2)), TypeError);
    nodeAssert.throws(() => ctrl.byobRequest.respondWithNewView(new Uint8Array(8)), TypeError);
    nodeAssert.throws(
        () => ctrl.byobRequest.respondWithNewView(new Uint8Array(new ArrayBuffer(8), 2, 2)),
        TypeError,
    );
    vaelAssert.strictEquals(ctrl.byobRequest.view, v1, "rejected views must not consume the pending request");
    nodeAssert.throws(
        () => ctrl.byobRequest.respondWithNewView(new Uint8Array([65, 66])),
        TypeError,
        "unrelated-buffer views must be rejected (buffer identity required)",
    );
    const nv1 = new Uint8Array(v1.buffer, v1.byteOffset, 2);
    nv1.set([65, 66]);
    ctrl.byobRequest.respondWithNewView(nv1);
    const r1 = await p1;
    vaelAssert.strictEquals(r1.done, false);
    vaelAssert.strictEquals(r1.value.length, 2);
    vaelAssert.strictEquals(v1[0], 65);
    vaelAssert.strictEquals(v1[1], 66);
    vaelAssert.strictEquals(ctrl.byobRequest.view, v2, "second pending request becomes oldest after first fulfills");
    const nv2 = new Uint8Array(v2.buffer, v2.byteOffset, 2);
    nv2.set([67, 68]);
    ctrl.byobRequest.respondWithNewView(nv2);
    const r2 = await p2;
    vaelAssert.strictEquals(r2.done, false);
    vaelAssert.strictEquals(r2.value.length, 2);
    vaelAssert.strictEquals(v2[0], 67);
    vaelAssert.strictEquals(v2[1], 68);
    await reader.cancel(new Error("r4-byob-done")).catch(() => {});
});

test("R4 BYOB: unaligned remainder merges with next chunk and rejects at EOF", async () => {
    const rs = new ReadableStream({
        type: "bytes",
        start(c) {
            c.enqueue(new Uint8Array([1, 2, 3]));
            c.enqueue(new Uint8Array([4, 5]));
            c.close();
        },
    });
    const reader = rs.getReader({ mode: "byob" });
    const r1 = await reader.read(new Uint16Array(2));
    vaelAssert.strictEquals(r1.done, false);
    vaelAssert.strictEquals(r1.value.length, 1);
    vaelAssert.strictEquals(r1.value[0], 513);
    const r2 = await reader.read(new Uint16Array(2));
    vaelAssert.strictEquals(r2.done, false, "1-byte remainder must merge with next chunk instead of livelocking");
    vaelAssert.strictEquals(r2.value.length, 1);
    vaelAssert.strictEquals(r2.value[0], 1027);
    let eofErr = null;
    try {
        await reader.read(new Uint16Array(2));
    } catch (e) {
        eofErr = e;
    }
    vaelAssert.ok(eofErr instanceof TypeError, `unaligned remainder at EOF must reject TypeError, got ${eofErr}`);
});

test("R4 TransformStream: highWaterMark 0 backpressure wakes on readable.cancel()", async () => {
    const ts = new TransformStream(
        { transform(c, ctl) { ctl.enqueue(c); } },
        undefined,
        { highWaterMark: 0 },
    );
    const writer = ts.writable.getWriter();
    let writeState = "pending";
    let writeErr = null;
    const wp = writer.write("x").then(
        () => { writeState = "resolved"; },
        (e) => { writeState = "rejected"; writeErr = e; },
    );
    await tick(20);
    vaelAssert.strictEquals(writeState, "pending", "write must be gated by zero highWaterMark before cancel");
    await ts.readable.cancel(new Error("cancel-tx"));
    let timedOut = false;
    await Promise.race([wp, tick(80).then(() => { timedOut = true; })]);
    vaelAssert.strictEquals(timedOut, false, "cancel during backpressure must not deadlock");
    vaelAssert.strictEquals(writeState, "rejected");
    vaelAssert.ok(writeErr !== null, "pending write must reject after cancel");
});

test("R4 releaseLock: already-settled closed promises are replaced with TypeError", async () => {
    const rs = new ReadableStream({
        start(c) { c.enqueue("x"); c.close(); },
    });
    const reader = rs.getReader();
    const first = await reader.read();
    vaelAssert.strictEquals(first.value, "x");
    const eof = await reader.read();
    vaelAssert.strictEquals(eof.done, true);
    await reader.closed;
    reader.releaseLock();
    let readerErr = null;
    try { await reader.closed; } catch (e) { readerErr = e; }
    vaelAssert.ok(readerErr instanceof TypeError, `reader.closed after releaseLock must reject TypeError, got ${readerErr}`);

    const ws = new WritableStream({ write() {} });
    const writer = ws.getWriter();
    await writer.close();
    await writer.closed;
    writer.releaseLock();
    let writerErr = null;
    try { await writer.closed; } catch (e) { writerErr = e; }
    vaelAssert.ok(writerErr instanceof TypeError, `writer.closed after releaseLock must reject TypeError, got ${writerErr}`);
});

test("R4 util: deep-wrapped cyclic Map/Set, brand extra props, push poisoning", async () => {
    const wrapDeep = (leaf, depth) => {
        let o = { leaf };
        for (let i = 0; i < depth; i++) o = { n: o };
        return o;
    };
    const mkCyclicMap = (v) => {
        const m = new Map();
        m.set(m, v);
        m.set("self", m);
        return m;
    };
    vaelAssert.strictEquals(
        utilModule.isDeepStrictEqual(wrapDeep(mkCyclicMap(1), 8000), wrapDeep(mkCyclicMap(1), 8000)),
        true,
        "deep-wrapped cyclic Map must compare equal without stack overflow",
    );
    vaelAssert.strictEquals(
        utilModule.isDeepStrictEqual(wrapDeep(mkCyclicMap(1), 8000), wrapDeep(mkCyclicMap(2), 8000)),
        false,
        "deep-wrapped cyclic Map mismatch must be detected",
    );

    const mkCyclicSet = (v) => {
        const s = new Set();
        const o = { v };
        s.add(s);
        s.add(o);
        o.owner = s;
        return s;
    };
    assert.deepStrictEqual(mkCyclicSet(1), mkCyclicSet(1));
    nodeAssert.throws(() => assert.deepStrictEqual(mkCyclicSet(1), mkCyclicSet(2)), assert.AssertionError);

    let dagA = new Map([["v", 1]]);
    let dagB = new Map([["v", 1]]);
    for (let d = 0; d < 30; d++) {
        const na = new Map();
        na.set(dagA, dagA);
        na.set("x", dagA);
        const nb = new Map();
        nb.set(dagB, dagB);
        nb.set("x", dagB);
        dagA = na;
        dagB = nb;
    }
    assert.deepStrictEqual(dagA, dagB);

    const d1 = new Date(1000);
    d1.extra = 1;
    const d2 = new Date(1000);
    d2.extra = 2;
    const d3 = new Date(1000);
    d3.extra = 1;
    vaelAssert.strictEquals(
        utilModule.isDeepStrictEqual(wrapDeep(d1, 8000), wrapDeep(d2, 8000)),
        false,
        "Date extra own property must be compared",
    );
    vaelAssert.strictEquals(
        utilModule.isDeepStrictEqual(wrapDeep(d1, 8000), wrapDeep(d3, 8000)),
        true,
    );

    const m1 = new Map([["a", 1]]);
    m1.extra = "one";
    const m2 = new Map([["a", 1]]);
    m2.extra = "two";
    nodeAssert.throws(() => assert.deepStrictEqual(m1, m2), assert.AssertionError);
    const m3 = new Map([["a", 1]]);
    m3.extra = "one";
    assert.deepStrictEqual(m1, m3);

    const sym = Symbol("r4sym");
    const originalPush = Array.prototype.push;
    try {
        Array.prototype.push = function () { throw new Error("push-poisoned"); };
        assert.deepStrictEqual({ [sym]: 1, arr: [1, { nested: true }] }, { [sym]: 1, arr: [1, { nested: true }] });
    } finally {
        Array.prototype.push = originalPush;
    }
});

test("R4 readline: ReadlineBatch.commit assimilates a non-Promise thenable", async () => {
    const writes = [];
    const fakeWritable = {
        write(chunk, _cb) {
            writes.push(String(chunk));
            return {
                then(onFulfilled) {
                    queueMicrotask(() => onFulfilled());
                },
            };
        },
    };
    const batch = new readlinePromises.Readline(fakeWritable, {});
    batch.cursorTo(3).moveCursor(1, 0);
    let commitErr = null;
    let timedOut = false;
    await Promise.race([
        batch.commit().then(() => {}, (e) => { commitErr = e; }),
        tick(80).then(() => { timedOut = true; }),
    ]);
    vaelAssert.strictEquals(timedOut, false, "commit with custom thenable must resolve without callback");
    vaelAssert.strictEquals(commitErr, null, `commit must not reject, got ${commitErr}`);
    vaelAssert.strictEquals(writes.length, 1);
});

// ---------------------------------------------------------------------------
// Round 5 regression tests
// ---------------------------------------------------------------------------

test("R5 BYOB: 1-byte chunks merge into a single Uint16 read", async () => {
    let ctrl;
    const rs = new ReadableStream({ type: "bytes", start(c) { ctrl = c; } });
    await tick(10);
    vaelAssert.ok(ctrl !== null, "byte controller must be captured from start");
    const reader = rs.getReader({ mode: "byob" });
    const readP = reader.read(new Uint16Array(1));
    let settled = false;
    readP.then(() => { settled = true; }, () => { settled = true; });
    ctrl.enqueue(new Uint8Array([0x34]));
    await tick(20);
    vaelAssert.strictEquals(settled, false, "1-byte chunk must not resolve an empty Uint16 read");
    ctrl.enqueue(new Uint8Array([0x12]));
    let timedOut = false;
    const res = await Promise.race([
        readP,
        tick(80).then(() => { timedOut = true; return null; }),
    ]);
    vaelAssert.strictEquals(timedOut, false, "merged BYOB read must resolve promptly");
    vaelAssert.strictEquals(res.done, false);
    vaelAssert.ok(res.value instanceof Uint16Array, `merged value must keep caller ctor, got ${res.value && res.value.constructor.name}`);
    vaelAssert.strictEquals(res.value.length, 1);
    vaelAssert.strictEquals(res.value[0], 0x1234);
    await reader.cancel(new Error("r5-byob-merged-done")).catch(() => {});
});

test("R5 BYOB: pending Uint32 read rejects promptly on close with unaligned remainder", async () => {
    let ctrl;
    const rs = new ReadableStream({ type: "bytes", start(c) { ctrl = c; } });
    await tick(10);
    vaelAssert.ok(ctrl !== null, "byte controller must be captured from start");
    const reader = rs.getReader({ mode: "byob" });
    ctrl.enqueue(new Uint8Array([1, 2]));
    const readP = reader.read(new Uint32Array(1));
    let readSettled = false;
    let readErr = null;
    const tracked = readP.then(
        () => { readSettled = true; },
        (e) => { readSettled = true; readErr = e; },
    );
    await tick(20);
    vaelAssert.strictEquals(readSettled, false, "2-byte chunk must stay pending for a Uint32 read");
    let closedSettled = false;
    reader.closed.then(() => { closedSettled = true; }, () => { closedSettled = true; });
    ctrl.close();
    let timedOut = false;
    await Promise.race([tracked, tick(80).then(() => { timedOut = true; })]);
    vaelAssert.strictEquals(timedOut, false, "pending BYOB read must not hang on controller.close()");
    vaelAssert.strictEquals(readSettled, true);
    vaelAssert.ok(readErr instanceof TypeError, `unaligned BYOB read at EOF must reject TypeError, got ${readErr}`);
    vaelAssert.ok(String(readErr.message).includes("unaligned"), `error must name unaligned partial element, got ${readErr.message}`);
    await tick(20);
    vaelAssert.strictEquals(closedSettled, true, "reader.closed must settle after the EOF rejection");
});

test("R5 TransformStream: backpressured write rejects on controller.error() and terminate()", async () => {
    async function bpScenario(mode) {
        let ctl = null;
        const ts = new TransformStream(
            {
                start(c) { ctl = c; },
                transform(ch, c2) { c2.enqueue(ch); },
            },
            undefined,
            { highWaterMark: 0 },
        );
        const writer = ts.writable.getWriter();
        let writeSettled = false;
        let writeErr = null;
        const tracked = writer.write("x").then(
            () => { writeSettled = true; },
            (e) => { writeSettled = true; writeErr = e; },
        );
        await tick(20);
        vaelAssert.strictEquals(writeSettled, false, `${mode}: write must be gated by zero highWaterMark first`);
        vaelAssert.ok(ctl !== null, `${mode}: transform controller must be captured from start`);
        if (mode === "error") ctl.error(new Error("tx-r5-error"));
        else ctl.terminate();
        let timedOut = false;
        await Promise.race([tracked, tick(80).then(() => { timedOut = true; })]);
        vaelAssert.strictEquals(timedOut, false, `${mode}: backpressured write must wake promptly`);
        vaelAssert.strictEquals(writeSettled, true, `${mode}: backpressured write must settle`);
        vaelAssert.ok(writeErr !== null, `${mode}: backpressured write must reject`);
        return writeErr;
    }
    const err1 = await bpScenario("error");
    vaelAssert.ok(err1 && err1.message === "tx-r5-error", `error() write must reject with the controller error, got ${err1 && err1.message}`);
    const err2 = await bpScenario("terminate");
    vaelAssert.ok(err2 instanceof TypeError, `terminate() write must reject with TypeError, got ${err2}`);
});

test("R5 releaseLock: succeeds and unlocks when Promise[Symbol.species] throws", async () => {
    const ws = new WritableStream({ write() {} });
    const writer = ws.getWriter();
    const speciesDesc = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
    Object.defineProperty(Promise, Symbol.species, {
        configurable: true,
        get() { throw new Error("species-boom-r5"); },
    });
    let releaseErr = null;
    let getterErr = null;
    let readyPromise = null;
    let closedPromise = null;
    try {
        writer.releaseLock();
    } catch (e) {
        releaseErr = e;
    }
    try {
        readyPromise = writer.ready;
        closedPromise = writer.closed;
    } catch (e) {
        getterErr = e;
    }
    if (speciesDesc) Object.defineProperty(Promise, Symbol.species, speciesDesc);
    else delete Promise[Symbol.species];
    vaelAssert.strictEquals(releaseErr, null, `releaseLock must not throw under poisoned species, got ${releaseErr}`);
    vaelAssert.strictEquals(getterErr, null, `ready/closed getters must not throw synchronously under poisoned species, got ${getterErr}`);
    vaelAssert.strictEquals(ws.locked, false, "stream must be unlocked despite poisoned Promise[Symbol.species]");
    let readyErr = null;
    try { await readyPromise; } catch (e) { readyErr = e; }
    vaelAssert.ok(readyErr instanceof TypeError, `writer.ready after release must reject TypeError, got ${readyErr}`);
    let closedErr = null;
    try { await closedPromise; } catch (e) { closedErr = e; }
    vaelAssert.ok(closedErr instanceof TypeError, `writer.closed after release must reject TypeError, got ${closedErr}`);
    const writer2 = ws.getWriter();
    vaelAssert.ok(writer2 !== null && writer2 !== writer, "stream must be lockable again after species-safe releaseLock");
    writer2.releaseLock();
});

// ---------------------------------------------------------------------------
// Round 6 regression tests
// ---------------------------------------------------------------------------

test("R6 BYOB: concurrent reads serialize FIFO so oldest owns partial bytes", async () => {
    let ctrl;
    const rs = new ReadableStream({ type: "bytes", start(c) { ctrl = c; } });
    await tick(10);
    vaelAssert.ok(ctrl !== null, "byte controller must be captured from start");
    const reader = rs.getReader({ mode: "byob" });
    const v1 = new Uint16Array(1);
    const v2 = new Uint16Array(1);
    const order = [];
    const p1 = reader.read(v1).then(
        (r) => { order.push("p1"); return r; },
        (e) => { order.push("p1-reject"); throw e; },
    );
    let p2Settled = false;
    const p2 = reader.read(v2).then(
        (r) => { order.push("p2"); p2Settled = true; return r; },
        (e) => { order.push("p2-reject"); p2Settled = true; throw e; },
    );
    ctrl.enqueue(new Uint8Array([0x34]));
    await tick(20);
    ctrl.enqueue(new Uint8Array([0x12]));
    await tick(30);
    nodeAssert.deepStrictEqual(order, ["p1"], "oldest read must resolve first with the merged partial bytes");
    vaelAssert.strictEquals(p2Settled, false, "second read must stay pending until further bytes arrive");
    const r1 = await p1;
    vaelAssert.strictEquals(r1.done, false);
    vaelAssert.strictEquals(r1.value.length, 1);
    vaelAssert.strictEquals(r1.value[0], 0x1234);
    vaelAssert.strictEquals(v1[0], 0x1234);
    ctrl.enqueue(new Uint8Array([0x78, 0x56]));
    const r2 = await p2;
    vaelAssert.strictEquals(r2.done, false);
    vaelAssert.strictEquals(r2.value.length, 1);
    vaelAssert.strictEquals(r2.value[0], 0x5678);
    vaelAssert.strictEquals(v2[0], 0x5678);
    nodeAssert.deepStrictEqual(order, ["p1", "p2"]);
    await reader.cancel(new Error("r6-concurrent-done")).catch(() => {});
});

test("R6 BYOB: resizable ArrayBuffer shrunk to 0 rejects TypeError without losing bytes", async () => {
    let ctrl;
    const rs = new ReadableStream({ type: "bytes", start(c) { ctrl = c; } });
    await tick(10);
    vaelAssert.ok(ctrl !== null, "byte controller must be captured from start");
    const reader = rs.getReader({ mode: "byob" });
    const rab = new ArrayBuffer(4, { maxByteLength: 4 });
    const view = new Uint16Array(rab);
    const pending = reader.read(view);
    let pendingErr = null;
    pending.catch((e) => { pendingErr = e; });
    rab.resize(0);
    ctrl.enqueue(new Uint8Array([65, 66]));
    await tick(30);
    vaelAssert.ok(pendingErr instanceof TypeError, `shrunk-to-zero view must reject TypeError promptly, got ${pendingErr}`);
    ctrl.enqueue(new Uint8Array([67]));
    await tick(10);
    const recovered = await reader.read(new Uint8Array(4));
    vaelAssert.strictEquals(recovered.done, false);
    vaelAssert.strictEquals(recovered.value.length, 2, "bytes dequeued for the shrunk view must be preserved as remainder");
    vaelAssert.strictEquals(recovered.value[0], 65);
    vaelAssert.strictEquals(recovered.value[1], 66);
    const next = await reader.read(new Uint8Array(4));
    vaelAssert.strictEquals(next.done, false);
    vaelAssert.strictEquals(next.value.length, 1, "subsequent stream bytes must not be lost");
    vaelAssert.strictEquals(next.value[0], 67);
    await reader.cancel(new Error("r6-shrink-done")).catch(() => {});
});

test("R6 silenceRejection: constructor restored and pipeTo abort releases locks under poison", async () => {
    const rs0 = new ReadableStream({ start(c) { c.enqueue("x"); c.close(); } });
    const reader0 = rs0.getReader();
    vaelAssert.strictEquals(reader0.closed.constructor, Promise, "silenceRejection must restore reader.closed.constructor === Promise");

    const src = new ReadableStream({ start(c) { c.enqueue("x"); } });
    const dst = new WritableStream({ write() {} });
    const ac = new AbortController();
    const speciesDesc = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
    const protoGetDesc = Object.getOwnPropertyDescriptor(Object.prototype, "get");
    let piped = null;
    Object.defineProperty(Promise, Symbol.species, {
        configurable: true,
        get() { throw new Error("species-boom-r6"); },
    });
    Object.prototype.get = function () { throw new Error("proto-get-boom-r6"); };
    try {
        piped = src.pipeTo(dst, { signal: ac.signal, preventCancel: true, preventAbort: true });
        ac.abort(new Error("stop-r6"));
    } catch { /* synchronous poison fallout is captured via piped/locks below */ }
    if (speciesDesc) Object.defineProperty(Promise, Symbol.species, speciesDesc);
    else delete Promise[Symbol.species];
    if (protoGetDesc) Object.defineProperty(Object.prototype, "get", protoGetDesc);
    else delete Object.prototype.get;
    vaelAssert.ok(piped !== null, "pipeTo must return a promise under poisoned Promise[Symbol.species]");
    let pipeErr = null;
    try { await piped; } catch (e) { pipeErr = e; }
    vaelAssert.ok(pipeErr !== null, "pipeTo must settle (reject) after abort under poisoned species");
    vaelAssert.strictEquals(src.locked, false, "pipeTo abort must release the source lock under poison");
    vaelAssert.strictEquals(dst.locked, false, "pipeTo abort must release the destination lock under poison");
    reader0.releaseLock();
});

// ---------------------------------------------------------------------------
// Round 7 regression tests
// ---------------------------------------------------------------------------

test("R7 BYOB: queued read shrunk to 0 on closed stream rejects, preserves remainder, later read recovers", async () => {
    let ctrl;
    const rs = new ReadableStream({ type: "bytes", start(c) { ctrl = c; } });
    await tick(10);
    vaelAssert.ok(ctrl !== null, "byte controller must be captured from start");
    const reader = rs.getReader({ mode: "byob" });
    const v1 = new Uint8Array(2);
    const p1 = reader.read(v1);
    const rab = new ArrayBuffer(4, { maxByteLength: 4 });
    const v2 = new Uint8Array(rab);
    const p2 = reader.read(v2);
    let p2Settled = false;
    let p2Err = null;
    const tracked2 = p2.then(
        () => { p2Settled = true; },
        (e) => { p2Settled = true; p2Err = e; },
    );
    rab.resize(0);
    ctrl.enqueue(new Uint8Array([1, 2, 3, 4]));
    ctrl.close();
    const r1 = await p1;
    vaelAssert.strictEquals(r1.done, false);
    vaelAssert.strictEquals(r1.value.length, 2);
    vaelAssert.strictEquals(r1.value[0], 1);
    vaelAssert.strictEquals(r1.value[1], 2);
    let timedOut = false;
    await Promise.race([tracked2, tick(80).then(() => { timedOut = true; })]);
    vaelAssert.strictEquals(timedOut, false, "shrunk queued BYOB read must not deadlock on a closed stream");
    vaelAssert.strictEquals(p2Settled, true, "shrunk queued BYOB read must settle");
    vaelAssert.ok(p2Err instanceof TypeError, `shrunk queued BYOB read must reject TypeError, got ${p2Err}`);
    vaelAssert.ok(String(p2Err.message).includes("detached or out of bounds"), `error must name detached/out-of-bounds view, got ${p2Err.message}`);
    const recovered = await reader.read(new Uint8Array(4));
    vaelAssert.strictEquals(recovered.done, false, "remainder must survive the shrunk queued read");
    vaelAssert.strictEquals(recovered.value.length, 2, "recovered read must return exactly the leftover remainder bytes");
    vaelAssert.strictEquals(recovered.value[0], 3);
    vaelAssert.strictEquals(recovered.value[1], 4);
    const eof = await reader.read(new Uint8Array(4));
    vaelAssert.strictEquals(eof.done, true, "clean EOF must follow once the remainder is drained");
});

test("R7 BYOB: pending read shrunk to 0 rejects TypeError at clean EOF with no remainder", async () => {
    let ctrl;
    const rs = new ReadableStream({ type: "bytes", start(c) { ctrl = c; } });
    await tick(10);
    vaelAssert.ok(ctrl !== null, "byte controller must be captured from start");
    const reader = rs.getReader({ mode: "byob" });
    const rab = new ArrayBuffer(4, { maxByteLength: 4 });
    const view = new Uint8Array(rab);
    const pending = reader.read(view);
    let settled = false;
    let settledErr = null;
    let settledRes = null;
    const tracked = pending.then(
        (r) => { settled = true; settledRes = r; },
        (e) => { settled = true; settledErr = e; },
    );
    rab.resize(0);
    ctrl.close();
    let timedOut = false;
    await Promise.race([tracked, tick(80).then(() => { timedOut = true; })]);
    vaelAssert.strictEquals(timedOut, false, "shrunk pending BYOB read must settle promptly at EOF");
    vaelAssert.strictEquals(settled, true, "shrunk pending BYOB read must settle at EOF");
    vaelAssert.strictEquals(settledRes, null, "shrunk-to-zero view must not resolve { done: true } at EOF");
    vaelAssert.ok(settledErr instanceof TypeError, `shrunk-to-zero view at clean EOF must reject TypeError, got ${settledErr}`);
    vaelAssert.ok(String(settledErr.message).includes("detached or out of bounds"), `error must name detached/out-of-bounds view, got ${settledErr.message}`);
});

test("R7 pipeTo: default preventAbort/preventCancel abort under poisoned Promise[Symbol.species] releases both locks", async () => {
    const src = new ReadableStream({ start(c) {} });
    const dst = new WritableStream({ write() {} });
    const ac = new AbortController();
    const piped = src.pipeTo(dst, { signal: ac.signal });
    await tick(20);
    const speciesDesc = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
    let syncErr = null;
    Object.defineProperty(Promise, Symbol.species, {
        configurable: true,
        get() { throw new Error("species-boom-r7"); },
    });
    try {
        ac.abort(new Error("stop-r7"));
    } catch (e) {
        syncErr = e;
    }
    if (speciesDesc) Object.defineProperty(Promise, Symbol.species, speciesDesc);
    else delete Promise[Symbol.species];
    vaelAssert.strictEquals(syncErr, null, `pipeTo/abort must not throw synchronously under poisoned species, got ${syncErr}`);
    vaelAssert.ok(piped !== null, "pipeTo must return a promise under poisoned Promise[Symbol.species]");
    let pipeErr = null;
    let timedOut = false;
    await Promise.race([
        piped.then(() => {}, (e) => { pipeErr = e; }),
        tick(80).then(() => { timedOut = true; }),
    ]);
    vaelAssert.strictEquals(timedOut, false, "pipeTo must settle promptly after abort under poisoned species");
    vaelAssert.ok(pipeErr !== null, "pipeTo must reject after abort");
    vaelAssert.ok(String(pipeErr.message).includes("stop-r7"), `pipeTo must reject with the abort reason, got ${pipeErr.message}`);
    vaelAssert.strictEquals(src.locked, false, "pipeTo abort must release the source lock under poison");
    vaelAssert.strictEquals(dst.locked, false, "pipeTo abort must release the destination lock under poison");
});

// ---------------------------------------------------------------------------
// R1 dual-review regression tests: stream `reading`/`sync` pull guards
// ---------------------------------------------------------------------------

test("R1 stream: unshift preserves in-flight _read", () => {
    let n = 0;
    const r = new Readable({ read() { n += 1; } });
    r.read();
    r.unshift(Buffer.from("x"));
    const first = r.read();
    r.read();
    nodeAssert.strictEqual(n, 1, "unshift must not clear reading and re-invoke _read");
    vaelAssert.strictEquals(first.toString("utf8"), "x");
});

test("R1 stream: flowing data listener calling read() during synchronous _read does not re-enter synchronously", async () => {
    let readCalls = 0;
    let dataCalls = 0;
    let inRead = false;
    let syncReentry = false;
    const r = new Readable({
        read() {
            if (inRead) syncReentry = true;
            inRead = true;
            readCalls += 1;
            try {
                if (readCalls < 3) this.push(Buffer.from("x"));
                else this.push(null);
            } finally {
                inRead = false;
            }
        },
    });
    r.on("data", () => {
        dataCalls += 1;
        r.read();
    });
    await tick(30);
    vaelAssert.strictEquals(syncReentry, false, "_read must not re-enter on the same stack");
    vaelAssert.strictEquals(readCalls, 3, `expected 3 deferred _read calls, got ${readCalls}`);
    vaelAssert.strictEquals(dataCalls, 2, `expected 2 data chunks, got ${dataCalls}`);
});
