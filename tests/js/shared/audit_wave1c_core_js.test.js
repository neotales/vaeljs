import test from "vael:test";
import assert, { AssertionError } from "vael:assert";
import {
    CancelledError,
    Panic,
    TaggedError,
    VaelError,
    causeChain,
    findCause,
    formatError,
} from "vael:error";
import { Ok, Fail, all, fail, isFail, ok } from "vael:results";
import { ConcurrencyError, Scope, scoped } from "vael:concurrency";
import {
    Bulkhead,
    Pipeline,
    Policy,
    ResilienceError,
} from "vael:resilience";
import nodeAssert from "node:assert";
import nodeAssertLegacy from "node:assert";
import util, {
    inspect,
    stripVTControlCharacters,
} from "node:util";
import * as utilTypes from "node:util/types";
import { Console } from "node:console";
import { AsyncLocalStorage } from "node:async_hooks";
import {
    channel,
    tracingChannel,
} from "node:diagnostics_channel";
import qs from "node:querystring";
import vm from "node:vm";
import { start as startRepl } from "node:repl";
import { PassThrough, Writable, Readable, Transform, compose, pipeline } from "node:stream";
import { pipeline as pipelinePromise } from "node:stream/promises";
import { spawnSync } from "node:child_process";
import process from "node:process";
import { EventEmitter } from "node:events";

async function withTimeout(promiseOrFactory, ms, label) {
    const promise = typeof promiseOrFactory === "function" ? promiseOrFactory() : promiseOrFactory;
    let timer;
    try {
        return await Promise.race([
            promise,
            new Promise((_, reject) => {
                timer = setTimeout(() => reject(new Error(`timeout: ${label}`)), ms);
            }),
        ]);
    } finally {
        if (timer !== undefined) clearTimeout(timer);
    }
}

function createAbortSignalLike() {
    let aborted = false;
    let reason;
    const listeners = new Set();
    return {
        get aborted() {
            return aborted;
        },
        get reason() {
            return reason;
        },
        addEventListener(type, listener) {
            if (type !== "abort") return;
            if (aborted) listener();
            else listeners.add(listener);
        },
        removeEventListener(type, listener) {
            if (type !== "abort") return;
            listeners.delete(listener);
        },
        abort(r) {
            if (aborted) return;
            aborted = true;
            reason = r;
            const snapshot = [...listeners];
            listeners.clear();
            for (const listener of snapshot) listener();
        },
    };
}

test("audit wave1c results: instanceof guards, then poisoning, and abort liveness", async () => {
    const good = ok(1);
    const bad = fail("e");
    assert.strictEquals(good instanceof Ok, true);
    assert.strictEquals(good instanceof Fail, false);
    assert.strictEquals(bad instanceof Fail, true);
    assert.strictEquals(bad instanceof Ok, false);
    assert.strictEquals("then" in good, false);
    assert.strictEquals("then" in bad, false);
    assert.strictEquals(typeof good.then, "undefined");
    assert.strictEquals(typeof bad.then, "undefined");
    assert.strictEquals(Object.prototype.isPrototypeOf(good), false);
    assert.strictEquals(Object.prototype.isPrototypeOf(bad), false);
    assert.strictEquals(String(good), "[object Object]");

    const originalThen = Object.prototype.then;
    try {
        Object.prototype.then = () => {};
        const settled = await withTimeout(
            () => Promise.resolve(good),
            100,
            "await poisoned Result",
        );
        assert.strictEquals(settled, good);
        const allSettled = await withTimeout(
            () => all([Promise.resolve(ok(2))]),
            100,
            "all with poisoned Object.prototype.then",
        );
        assert.strictEquals(allSettled.ok, true);
        assert.strictEquals(allSettled.value[0], 2);
    } finally {
        if (originalThen === undefined) delete Object.prototype.then;
        else Object.prototype.then = originalThen;
    }

    const signal = createAbortSignalLike();
    const batch = all(
        [
            () => new Promise(() => {}),
        ],
        { signal },
    );
    setTimeout(() => signal.abort("abort-stop"), 5);
    const rejected = await withTimeout(
        () => batch.then(
            () => null,
            (err) => err,
        ),
        200,
        "all external abort",
    );
    assert.strictEquals(rejected instanceof CancelledError, true);
    assert.strictEquals(rejected.reason, "abort-stop");

    // External abort after an earlier Fail releases a non-cooperative sibling immediately.
    const lateSignal = createAbortSignalLike();
    const lateBatch = all(
        [
            () => Promise.resolve(fail("already-failed")),
            () => new Promise(() => {}),
        ],
        { signal: lateSignal },
    );
    setTimeout(() => lateSignal.abort("late-abort"), 5);
    const lateSettled = await withTimeout(
        () => lateBatch,
        200,
        "all fail + non-cooperative sibling + late abort",
    );
    assert.strictEquals(isFail(lateSettled), true);
    assert.strictEquals(lateSettled.error, "already-failed");
});

function makeSharedDag(levels, width, leafValue) {
    let node = { leaf: leafValue };
    for (let level = 0; level < levels; level += 1) {
        const next = {};
        for (let i = 0; i < width; i += 1) next[`k${i}`] = node;
        node = next;
    }
    return node;
}

test("audit wave1c assert bounds deep comparison and DAG message expansion", () => {
    let left = {};
    let right = {};
    let lc = left;
    let rc = right;
    for (let i = 0; i < 1000; i += 1) {
        lc.n = {};
        rc.n = {};
        lc = lc.n;
        rc = rc.n;
    }
    const deepError = assert.throws(() => assert.equals(left, right), AssertionError);
    assert.strictEquals(deepError instanceof RangeError, false);
    assert.ok(deepError.message.includes("nested too deeply"));

    const dagA = makeSharedDag(4, 50, 1);
    const dagB = makeSharedDag(4, 50, 1);
    const started = Date.now();
    const dagError = assert.throws(() => assert.notEquals(dagA, dagB), AssertionError);
    const elapsed = Date.now() - started;
    assert.ok(elapsed < 5000, `DAG formatting took ${elapsed}ms`);
    assert.ok(dagError.message.length < 300000, `DAG message too large: ${dagError.message.length}`);
    assert.ok(dagError.message.includes("expected values to differ"));
});

test("audit wave1c error: phantom causes, bounded serialization, and linear stacks", () => {
    class ValidationError extends TaggedError("ValidationError", { code: "E_VALID" }) {}
    const phantom = new RangeError("NOT A CAUSE");
    const suppressedPhantom = new TypeError("NOT SUPPRESSED");
    const validation = new ValidationError({
        errors: [phantom],
        suppressed: suppressedPhantom,
        message: "invalid",
    });
    assert.strictEquals(causeChain(validation).length, 1);
    assert.strictEquals(findCause(validation, RangeError), undefined);
    assert.strictEquals(findCause(validation, TypeError), undefined);
    assert.strictEquals(formatError(validation).includes("NOT A CAUSE"), false);

    const bigArray = new Array(200000).fill("x");
    const started = Date.now();
    const bigError = new VaelError("big-array", { cause: bigArray });
    assert.ok(Date.now() - started < 5000, "huge array serialization too slow");
    assert.ok(bigError.stack.length < 200000);

    const shared = "A".repeat(65536);
    const root = {};
    for (let i = 0; i < 128; i += 1) root[`k${i}`] = shared;
    const ampError = new VaelError("amp", { cause: root });
    assert.ok(ampError.stack.length < 200000, `amplified stack: ${ampError.stack.length}`);

    let previous = new Error("root");
    let last;
    for (let i = 0; i < 120; i += 1) {
        last = new VaelError(`n${i}`, { cause: previous });
        previous = last;
    }
    const blockCount = (last.stack.match(/Caused by:/g) || []).length;
    assert.ok(blockCount <= 8, `expected bounded cause blocks, got ${blockCount}`);
    assert.ok(last.stack.length < 50000, `quadratic stack length: ${last.stack.length}`);
});

test("audit wave1c vael:console formats Error/Map/Set and bounds output", () => {
    const result = spawnSync(
        process.execPath,
        [
            "-e",
            [
                'import process from "node:process";',
                'import "vael:console";',
                'console.error(new Error("boom"));',
                'console.log(new Map([["a", 1]]));',
                'console.log(new Set([1, 2]));',
                'console.log(new Array(20000).fill(7));',
                'const bigMap = new Map(); for (let i = 0; i < 200000; i += 1) bigMap.set(i, i);',
                'const mapStart = Date.now(); console.log(bigMap); process.stdout.write("mapMs=" + (Date.now() - mapStart) + "\\n");',
                'const bigSet = new Set(); for (let i = 0; i < 200000; i += 1) bigSet.add(i);',
                'const setStart = Date.now(); console.log(bigSet); process.stdout.write("setMs=" + (Date.now() - setStart) + "\\n");',
            ].join("\n"),
        ],
        { encoding: "utf8", timeout: 10000 },
    );
    assert.strictEquals(result.status, 0, result.stderr);
    const output = result.stdout + result.stderr;
    assert.ok(output.includes("boom"), output);
    assert.ok(output.includes("Map(1)"), output);
    assert.ok(output.includes("'a' => 1"), output);
    assert.ok(output.includes("Set(2)"), output);
    assert.ok(output.includes("Map(200000)"), output.slice(-2000));
    assert.ok(output.includes("Set(200000)"), output.slice(-2000));
    assert.ok(output.includes("99 => 99"), output.slice(-4000));
    assert.ok(!output.includes("100 => 100"), "large Map must stop at the item budget");
    assert.ok(output.length < 160000, `console output not bounded: ${output.length}`);
    const mapMs = Number((output.match(/mapMs=(\d+)/) || [])[1]);
    const setMs = Number((output.match(/setMs=(\d+)/) || [])[1]);
    assert.ok(mapMs < 1500, `large Map formatting took ${mapMs}ms`);
    assert.ok(setMs < 1500, `large Set formatting took ${setMs}ms`);
});

test("audit wave1c concurrency: Scope removes completed tasks and close inside task is a deadlock error", async () => {
    const scope = new Scope();
    let syncCloseError = null;
    const task = scope.spawn(async () => {
        try {
            await scope.close();
        } catch (err) {
            syncCloseError = err;
        }
        return "done";
    });
    assert.strictEquals(await task.join(), "done");
    assert.strictEquals(syncCloseError instanceof ConcurrencyError, true);
    assert.strictEquals(syncCloseError.code, "VAEL_CONCURRENCY_DEADLOCK");
    await scope.close();

    // Self-close after await is detected even when no external close is pending.
    const scopeAsync = new Scope();
    const asyncInner = scopeAsync.spawn(async () => {
        await Promise.resolve();
        try {
            await scopeAsync.close();
        } catch (err) {
            return err.code;
        }
        return "nope";
    });
    assert.strictEquals(
        await withTimeout(() => asyncInner.join(), 300, "async self close"),
        "VAEL_CONCURRENCY_DEADLOCK",
    );
    await withTimeout(() => scopeAsync.close(), 300, "close after self-close task");

    const scope2 = new Scope();
    const inner = scope2.spawn(async () => {
        await Promise.resolve();
        try {
            await scope2.close();
        } catch (err) {
            return err.code;
        }
        return "nope";
    });
    const outerClose = scope2.close();
    await withTimeout(() => outerClose, 300, "scope close deadlock");
    assert.strictEquals(await inner.join(), "VAEL_CONCURRENCY_DEADLOCK");

    // Concurrent external close() calls are idempotent while a task is running.
    const scopeExt = new Scope();
    let releaseTask;
    const gate = new Promise((resolve) => { releaseTask = resolve; });
    scopeExt.spawn(async () => {
        await gate;
        return "finished";
    });
    const close1 = scopeExt.close();
    const close2 = scopeExt.close();
    assert.strictEquals(close2, close1);
    releaseTask();
    await withTimeout(() => close1, 300, "concurrent external close");
});

test("audit wave1c resilience: hedge ignores non-cooperative losers and sibling rejection", async () => {
    const nonCooperativePipe = new Pipeline([Policy.hedge({ maxHedges: 2, delayMs: 1 })]);
    let call = 0;
    const outcome = await withTimeout(
        () =>
            nonCooperativePipe.execute(
                async () => {
                    call += 1;
                    if (call === 1) return new Promise(() => {});
                    return ok("fast");
                },
                { idempotent: true },
            ),
        500,
        "hedge non-cooperative loser",
    );
    assert.strictEquals(outcome.kind, "success");
    assert.strictEquals(outcome.value, "fast");

    const bulkhead = new Bulkhead({ maxInFlight: 1, maxQueue: 0 });
    const rejectedPipe = new Pipeline([
        Policy.hedge({ maxHedges: 2, delayMs: 1 }),
        Policy.bulkhead(bulkhead),
    ]);
    let attempt = 0;
    let healthyCancelled = false;
    const rejectedOutcome = await withTimeout(
        () =>
            rejectedPipe.execute(
                async (signal) => {
                    attempt += 1;
                    if (attempt === 1) {
                        signal.onCancel(() => {
                            healthyCancelled = true;
                        });
                        await new Promise((resolve) => setTimeout(resolve, 20));
                        return ok("healthy");
                    }
                    return ok("unexpected");
                },
                { idempotent: true },
            ),
        1000,
        "hedge rejected branch",
    );
    assert.strictEquals(rejectedOutcome.kind, "success");
    assert.strictEquals(rejectedOutcome.value, "healthy");
    assert.strictEquals(healthyCancelled, false);
});

test("audit wave1c stream: iterative write pump, queued length, backpressure, pipeline, and pipe teardown", async () => {
    const writable = new Writable({ write(_c, _e, cb) { cb(); } });
    let callbacks = 0;
    const count = 20000;
    writable.cork();
    for (let i = 0; i < count; i += 1) writable.write("x", () => { callbacks += 1; });
    writable.uncork();
    await new Promise((resolve, reject) => {
        writable.end(() => resolve());
        writable.on("error", reject);
    });
    assert.strictEquals(callbacks, count);

    const paused = new Readable({ read() {} });
    const pushCount = 20000;
    for (let i = 0; i < pushCount; i += 1) paused.push("x");
    assert.strictEquals(paused.readableLength, pushCount);
    let drained = 0;
    while (paused.readableLength > 0) {
        const chunk = paused.read();
        if (chunk !== null) drained += chunk.length;
    }
    assert.strictEquals(drained, pushCount);

    const transform = new Transform({ transform(c, _e, cb) { cb(null, c); } });
    let sawFalse = false;
    for (let i = 0; i < 5000; i += 1) {
        if (transform.write("x".repeat(100)) === false) sawFalse = true;
    }
    assert.strictEquals(sawFalse, true);
    assert.ok(
        transform.readableLength <= transform.readableHighWaterMark + 200,
        `transform readableLength=${transform.readableLength}`,
    );

    const composed = compose(new PassThrough(), new PassThrough());
    for (let i = 0; i < 3000; i += 1) composed.write("x".repeat(100));
    assert.ok(
        composed.readableLength <= composed.readableHighWaterMark * 4 + 1000,
        `compose readableLength=${composed.readableLength}`,
    );

    const src = new PassThrough();
    const dst = new PassThrough();
    const p = pipelinePromise(src, dst);
    src.end("hello");
    await withTimeout(() => p, 500, "pipeline duplex destination");

    const src2 = new PassThrough();
    const mid = new PassThrough();
    const sink = new PassThrough();
    const p2 = pipelinePromise(src2, mid, sink);
    src2.write("a");
    mid.destroy();
    const premature = await withTimeout(
        () => p2.then(() => null, (err) => err),
        500,
        "pipeline intermediate close",
    );
    assert.strictEquals(premature?.code, "ERR_STREAM_PREMATURE_CLOSE");

    const src3 = new PassThrough();
    const dst3 = new PassThrough();
    const controller = new AbortController();
    const p3 = pipelinePromise(src3, dst3, { signal: controller.signal });
    setTimeout(() => controller.abort(new Error("abort-pipeline")), 10);
    const abortErr = await withTimeout(
        () => p3.then(() => null, (err) => err),
        500,
        "pipeline abort",
    );
    assert.strictEquals(abortErr?.message, "abort-pipeline");
    assert.strictEquals(src3.destroyed, true);
    assert.strictEquals(dst3.destroyed, true);

    const src4 = new PassThrough();
    const dst4 = new Writable({
        write(_c, _e, cb) {
            cb(new Error("dest-boom"));
        },
    });
    dst4.on("error", () => {});
    src4.pipe(dst4);
    src4.push("a");
    src4.push("b");
    src4.push("c");
    await new Promise((resolve) => setTimeout(resolve, 20));
    assert.strictEquals(src4.readableLength, 2);
    assert.strictEquals(src4.isPaused(), true);

    // pipe() preserves unhandled error delivery both with and without user listeners.
    const pipeSrc1 = new PassThrough();
    const pipeDst1 = new PassThrough();
    let userErr = null;
    pipeSrc1.on("error", (err) => { userErr = err; });
    pipeSrc1.pipe(pipeDst1);
    const expectedUserErr = new Error("src-user-error");
    assert.doesNotThrow(() => pipeSrc1.emit("error", expectedUserErr));
    assert.strictEquals(userErr, expectedUserErr);

    const pipeSrc2 = new PassThrough();
    const pipeDst2 = new PassThrough();
    const pipeMonitor = Symbol.for("nodejs.errorMonitor");
    let pipeSrc2Monitors = 0;
    pipeSrc2.on(pipeMonitor, () => {
        pipeSrc2Monitors += 1;
    });
    pipeSrc2.pipe(pipeDst2);
    const expectedUnhandledErr = new Error("src-unhandled-error");
    let caughtPipeErr = null;
    try {
        pipeSrc2.emit("error", expectedUnhandledErr);
    } catch (err) {
        caughtPipeErr = err;
    }
    assert.strictEquals(caughtPipeErr, expectedUnhandledErr);
    assert.strictEquals(pipeSrc2Monitors, 1, "unhandled src pipe error must invoke errorMonitor once");
    assert.strictEquals(pipeSrc2.isPaused(), true, "unhandled src pipe error must pause src");
    assert.strictEquals(pipeSrc2.listenerCount("data"), 0, "unhandled src pipe error must tear the pipe down");
    assert.strictEquals(pipeDst2.listenerCount("drain"), 0, "unhandled src pipe error must detach dest");

    const pipeSrc3 = new PassThrough();
    const pipeDst3 = new PassThrough();
    let pipeDst3Monitors = 0;
    pipeDst3.on(pipeMonitor, () => {
        pipeDst3Monitors += 1;
    });
    pipeSrc3.pipe(pipeDst3);
    const expectedDestErr = new Error("dest-unhandled-error");
    let caughtDestErr = null;
    try {
        pipeDst3.emit("error", expectedDestErr);
    } catch (err) {
        caughtDestErr = err;
    }
    assert.strictEquals(caughtDestErr, expectedDestErr);
    assert.strictEquals(pipeDst3Monitors, 1, "unhandled dest pipe error must invoke errorMonitor once");
    assert.strictEquals(pipeSrc3.isPaused(), true, "unhandled dest pipe error must pause src");
    assert.strictEquals(pipeSrc3.listenerCount("data"), 0, "unhandled dest pipe error must tear the pipe down");
});

test("audit wave1c node assert, diagnostics_channel, and querystring", () => {
    let wrongPassed = false;
    try {
        nodeAssertLegacy.throws(() => {
            throw new RangeError("wrong class");
        }, TypeError);
        wrongPassed = true;
    } catch (err) {
        // Node parity (NASSERT-10): a mismatched error-class expectation
        // fails with an AssertionError, not the actual thrown error.
        assert.strictEquals(err instanceof nodeAssertLegacy.AssertionError, true);
    }
    assert.strictEquals(wrongPassed, false);
    class UserError extends Error {}
    nodeAssertLegacy.throws(() => {
        throw new UserError("expected");
    }, UserError);

    const name = `audit:wave1c:dc:${Math.random()}`;
    const ch = channel(name);
    let hitCount = 0;
    const onMessage = () => {
        hitCount += 1;
    };
    ch.subscribe(onMessage);
    assert.doesNotThrow(() => ch.publish({ n: 1 }));
    assert.strictEquals(hitCount, 1);
    ch.unsubscribe(onMessage);

    const tc = tracingChannel(`audit-wave1c-trace-${Math.random()}`);
    let tracingHits = 0;
    const subs = {
        start() {
            tracingHits += 1;
        },
        end() {
            tracingHits += 1;
        },
    };
    tc.subscribe(subs);
    assert.strictEquals(tc.traceSync(() => 42), 42);
    assert.strictEquals(tracingHits, 2);
    tc.unsubscribe(subs);

    // Subscriber exceptions are isolated and reported asynchronously as uncaught errors.
    const dcChildScript = [
        'import process from "node:process";',
        'import { channel, tracingChannel } from "node:diagnostics_channel";',
        'const ch = channel("audit:dc:child");',
        'let secondHits = 0;',
        'ch.subscribe(() => { throw new Error("subscriber-boom"); });',
        'ch.subscribe(() => { secondHits += 1; });',
        'ch.publish({});',
        'process.stdout.write("second=" + secondHits + "\\n");',
        'const tc = tracingChannel("audit:dc:trace-child");',
        'tc.subscribe({ start() { throw new Error("start-boom"); }, end() {} });',
        'process.stdout.write("trace=" + tc.traceSync(() => 42) + "\\n");',
    ].join("\n");
    const dcChild = spawnSync(process.execPath, ["-e", dcChildScript], {
        encoding: "utf8",
        timeout: 10000,
    });
    assert.notStrictEquals(dcChild.status, 0);
    const dcOut = dcChild.stdout + dcChild.stderr;
    assert.ok(dcOut.includes("subscriber-boom"), dcOut);
    assert.ok(dcChild.stdout.includes("second=1"), dcOut);
    assert.ok(dcChild.stdout.includes("trace=42"), dcOut);

    const hugeDelimiterInput = "&".repeat(2000000);
    const started = Date.now();
    const parsed = qs.parse(hugeDelimiterInput, "&", "=", { maxKeys: 1 });
    assert.strictEquals(Object.keys(parsed).length, 0);
    assert.ok(Date.now() - started < 5000, "maxKeys parse too slow");

    const malformed = "%FF".repeat(20000);
    const malformedStarted = Date.now();
    const decoded = qs.unescape(malformed);
    // Each malformed `%FF` byte decodes to one U+FFFD replacement char.
    assert.strictEquals(decoded, "\uFFFD".repeat(20000));
    assert.ok(Date.now() - malformedStarted < 5000, "malformed unescape too slow");
});

test("audit wave1c async_hooks, vm, and repl", async () => {
    const originalMap = globalThis.Map;
    let evilCalls = 0;
    try {
        globalThis.Map = class EvilMap {
            set() { evilCalls += 1; }
            get() { evilCalls += 1; return "EVIL"; }
            has() { evilCalls += 1; return false; }
            delete() { evilCalls += 1; }
        };
        const als = new AsyncLocalStorage();
        let observed;
        als.run("SECRET", () => {
            observed = als.getStore();
        });
        assert.strictEquals(observed, "SECRET");
        assert.strictEquals(evilCalls, 0);
    } finally {
        globalThis.Map = originalMap;
    }

    const als = new AsyncLocalStorage();
    let immediateStore;
    let scheduledStore;
    let thenStore;
    let nextTickStore;
    let timerStore;
    const taskA = (async () => {
        als.enterWith({ tenant: "A" });
        immediateStore = als.getStore();
        const scheduled = new Promise((resolve) => {
            queueMicrotask(() => resolve(als.getStore()));
        });
        const thenScheduled = new Promise((resolve) => {
            Promise.resolve().then(() => resolve(als.getStore()));
        });
        const tickScheduled = new Promise((resolve) => {
            process.nextTick(() => resolve(als.getStore()));
        });
        const timer = new Promise((resolve) => {
            setTimeout(() => resolve(als.getStore()), 0);
        });
        scheduledStore = await scheduled;
        thenStore = await thenScheduled;
        nextTickStore = await tickScheduled;
        timerStore = await timer;
        await Promise.resolve();
        return "done";
    })();
    // Give enterWith's rollback microtask one turn before starting an
    // unrelated later task.
    await Promise.resolve();
    const taskB = (async () => {
        const before = als.getStore();
        await Promise.resolve();
        return [before, als.getStore()];
    })();
    const aResult = await taskA;
    const bResult = await taskB;
    assert.strictEquals(immediateStore?.tenant, "A");
    assert.strictEquals(scheduledStore?.tenant, "A");
    assert.strictEquals(thenStore?.tenant, "A");
    assert.strictEquals(nextTickStore?.tenant, "A");
    assert.strictEquals(timerStore?.tenant, "A");
    assert.strictEquals(aResult, "done");
    if (Vael.engine === "vael-lite") {
        // Lite unwinds enterWith with a rollback microtask after one turn.
        assert.strictEquals(bResult[0], undefined);
        assert.strictEquals(bResult[1], undefined);
    } else {
        // V8 native-pass-through semantics keep the entered context like Node.
        assert.strictEquals(bResult[0]?.tenant, "A");
        assert.strictEquals(bResult[1]?.tenant, "A");
    }
    const laterStore = await (async () => {
        await Promise.resolve();
        return als.getStore();
    })();
    if (Vael.engine === "vael-lite") {
        assert.strictEquals(laterStore, undefined);
    } else {
        assert.strictEquals(laterStore?.tenant, "A");
    }

    const inheritedTimeout = Object.create({ timeout: 15 });
    nodeAssertLegacy.throws(
        () => vm.runInThisContext("for (;;) {}", inheritedTimeout),
        (err) => err && err.code === "ERR_SCRIPT_EXECUTION_TIMEOUT",
    );
    const inheritedBreak = Object.create({ breakOnSigint: true });
    assert.strictEquals(vm.runInThisContext("1", inheritedBreak), 1);
    nodeAssertLegacy.throws(
        () => vm.runInThisContext("1", Object.create({ breakOnSigint: "yes" })),
        (err) => err && err.code === "ERR_INVALID_ARG_TYPE",
    );
    assert.strictEquals(
        vm.runInThisContext("2", Object.create({ get timeout() { throw new Error("getter"); } })),
        2,
    );
    let cycleProxy;
    cycleProxy = new Proxy(
        {},
        {
            getOwnPropertyDescriptor() {
                return undefined;
            },
            getPrototypeOf() {
                return cycleProxy;
            },
        },
    );
    assert.throws(() => vm.runInThisContext("1", cycleProxy), TypeError);
    let deepOptions = Object.create(null);
    for (let i = 0; i < 70; i += 1) deepOptions = Object.create(deepOptions);
    assert.throws(() => vm.runInThisContext("1", deepOptions), TypeError);
    if (Vael.engine === "vael-lite") {
        const sandbox = vm.createContext({ guestValue: 7 });
        const inherited = Object.create({ parsingContext: sandbox });
        const fn = vm.compileFunction("return [typeof process, guestValue]", [], inherited);
        const [processType, guestValue] = fn();
        assert.strictEquals(processType, "undefined");
        assert.strictEquals(guestValue, 7);
    }

    const input = new PassThrough();
    const output = new PassThrough();
    let replText = "";
    output.on("data", (chunk) => {
        replText += chunk.toString();
    });
    const server = startRepl({ input, output, terminal: false, useGlobal: true });
    globalThis.__auditWave1cRepl = 0;
    try {
        input.write("globalThis.__auditWave1cRepl += 1; throw new SyntaxError('await is here')\n");
        for (let i = 0; i < 100 && !replText.includes("Uncaught"); i += 1) {
            await new Promise((resolve) => setTimeout(resolve, 5));
        }
        assert.strictEquals(globalThis.__auditWave1cRepl, 1);
        assert.ok(replText.includes("Uncaught"));
    } finally {
        delete globalThis.__auditWave1cRepl;
        server.close();
    }
});

test("audit wave1c node console/util: escaping, getters/proxies, types brands, and VT stripping", () => {
    assert.strictEquals(inspect("a\x1b[31mred\x00"), "'a\\x1B[31mred\\x00'");
    assert.strictEquals(inspect({ "\x1b[31m": 1 }), "{ '\\x1B[31m': 1 }");

    let getterCalls = 0;
    const getterObj = {
        get a() {
            getterCalls += 1;
            return 1;
        },
    };
    assert.strictEquals(inspect(getterObj), "{ a: [Getter] }");
    assert.strictEquals(getterCalls, 0);
    const throwingGetter = {
        get boom() {
            throw new Error("getter-boom");
        },
    };
    assert.strictEquals(inspect(throwingGetter), "{ boom: [Getter] }");

    let proxyTraps = 0;
    const proxy = new Proxy(
        { a: 1 },
        {
            get() {
                proxyTraps += 1;
                return 1;
            },
            getOwnPropertyDescriptor() {
                proxyTraps += 1;
                return { value: 1, writable: true, enumerable: true, configurable: true };
            },
            ownKeys() {
                proxyTraps += 1;
                return ["a"];
            },
            getPrototypeOf() {
                proxyTraps += 1;
                return Object.prototype;
            },
        },
    );
    assert.strictEquals(typeof inspect(proxy), "string");
    assert.strictEquals(proxyTraps, 0);

    const chunks = [];
    const stream = {
        write(text) {
            chunks.push(text);
            return true;
        },
    };
    const logger = new Console({ stdout: stream, stderr: stream, colorMode: false });
    let customInspectCalls = 0;
    logger.dir({
        [Symbol.for("nodejs.util.inspect.custom")]() {
            customInspectCalls += 1;
            return "CUSTOM";
        },
    });
    assert.strictEquals(customInspectCalls, 0);
    logger.log(new Error("boom"));
    logger.log(new Map([["a", 1]]));
    logger.log(new Set([1, 2]));
    logger.log({ get side() { getterCalls += 1; return 1; } });
    logger.table([{ cell: "\x1b]0;PWNED\x07" }]);
    const output = chunks.join("");
    assert.ok(output.includes("Error: boom"), output);
    assert.ok(output.includes("Map(1)"), output);
    assert.ok(output.includes("Set(2)"), output);
    assert.ok(output.includes("side: [Getter]"), output);
    assert.strictEquals(getterCalls, 0);
    assert.strictEquals(output.includes("\x1b]0;PWNED\x07"), false);
    assert.ok(output.includes("\\x1B]0;PWNED\\x07"), output);

    assert.strictEquals(utilTypes.isMapIterator({ [Symbol.toStringTag]: "Map Iterator" }), false);
    assert.strictEquals(utilTypes.isSetIterator({ [Symbol.toStringTag]: "Set Iterator" }), false);
    assert.strictEquals(utilTypes.isNativeError({ [Symbol.toStringTag]: "Error" }), false);
    assert.strictEquals(utilTypes.isArgumentsObject({ [Symbol.toStringTag]: "Arguments" }), false);
    const spoofAsync = function () {};
    Object.setPrototypeOf(spoofAsync, (async function () {}).constructor.prototype);
    assert.strictEquals(utilTypes.isAsyncFunction(spoofAsync), false);
    const spoofGenerator = function () {};
    Object.setPrototypeOf(spoofGenerator, (function* () {}).constructor.prototype);
    assert.strictEquals(utilTypes.isGeneratorFunction(spoofGenerator), false);
    assert.strictEquals(
        utilTypes.isGeneratorObject({ [Symbol.toStringTag]: "Generator" }),
        false,
    );
    assert.strictEquals(
        utilTypes.isModuleNamespaceObject(
            Object.assign(Object.create(null), { [Symbol.toStringTag]: "Module" }),
        ),
        false,
    );
    assert.strictEquals(utilTypes.isNativeError(new Error("x")), true);
    assert.strictEquals(utilTypes.isAsyncFunction(async function () {}), true);
    assert.strictEquals(utilTypes.isGeneratorFunction(function* () {}), true);
    assert.strictEquals(utilTypes.isAsyncFunction(async function* () {}), true);
    assert.strictEquals(utilTypes.isGeneratorFunction(async function* () {}), true);
    assert.strictEquals(util.types.isAsyncGeneratorFunction(async function* () {}), true);
    const methodObj = {
        async m() {},
        *gen() {},
        async *ag() {},
        async() {},
    };
    assert.strictEquals(utilTypes.isAsyncFunction(methodObj.m), true);
    assert.strictEquals(utilTypes.isGeneratorFunction(methodObj.gen), true);
    assert.strictEquals(utilTypes.isAsyncFunction(methodObj.ag), true);
    assert.strictEquals(utilTypes.isGeneratorFunction(methodObj.ag), true);
    assert.strictEquals(util.types.isAsyncGeneratorFunction(methodObj.ag), true);
    assert.strictEquals(utilTypes.isAsyncFunction(methodObj.async), false);
    assert.strictEquals(utilTypes.isGeneratorFunction(methodObj.async), false);
    assert.strictEquals(util.types.isAsyncGeneratorFunction(methodObj.m), false);
    class MethodClass {
        async m() {}
        *gen() {}
        async *ag() {}
    }
    const instance = new MethodClass();
    assert.strictEquals(utilTypes.isAsyncFunction(instance.m), true);
    assert.strictEquals(utilTypes.isGeneratorFunction(instance.gen), true);
    assert.strictEquals(utilTypes.isAsyncFunction(instance.ag), true);
    assert.strictEquals(utilTypes.isGeneratorFunction(instance.ag), true);
    if (Vael.engine === "vael-lite") {
        const realm = vm.runInContext(
            "({ af: async function(){}, gf: function*(){}, agf: async function*(){}, am: ({async m(){}}).m, gm: ({*gen(){}}).gen, agm: ({async *ag(){}}).ag })",
            vm.createContext({}),
        );
        assert.strictEquals(utilTypes.isAsyncFunction(realm.af), true);
        assert.strictEquals(utilTypes.isGeneratorFunction(realm.gf), true);
        assert.strictEquals(utilTypes.isAsyncFunction(realm.agf), true);
        assert.strictEquals(utilTypes.isGeneratorFunction(realm.agf), true);
        assert.strictEquals(util.types.isAsyncGeneratorFunction(realm.agf), true);
        assert.strictEquals(utilTypes.isAsyncFunction(realm.am), true);
        assert.strictEquals(utilTypes.isGeneratorFunction(realm.gm), true);
        assert.strictEquals(utilTypes.isAsyncFunction(realm.agm), true);
        assert.strictEquals(utilTypes.isGeneratorFunction(realm.agm), true);
        const realmSpoof = vm.runInContext(
            "(function spoof(){})",
            vm.createContext({}),
        );
        Object.setPrototypeOf(realmSpoof, (async function () {}).constructor.prototype);
        assert.strictEquals(utilTypes.isAsyncFunction(realmSpoof), false);
        assert.strictEquals(utilTypes.isGeneratorFunction(realmSpoof), false);
    }
    assert.strictEquals(utilTypes.isGeneratorObject((function* () {})()), true);
    assert.strictEquals(
        utilTypes.isArgumentsObject((function () { return arguments; })()),
        true,
    );

    assert.strictEquals(stripVTControlCharacters("a\x1b7b"), "ab");
    assert.strictEquals(stripVTControlCharacters("a\x9b31mb"), "ab");
    assert.strictEquals(stripVTControlCharacters("a\x1b<b"), "ab");
    assert.strictEquals(stripVTControlCharacters("a\x1b]0;title\x07b"), "ab");

    const unterminated = "a\x1b]" + "x".repeat(200000);
    const vtStarted = Date.now();
    assert.strictEquals(stripVTControlCharacters(unterminated), "a");
    assert.ok(Date.now() - vtStarted < 1000, "unterminated OSC strip was not linear");

    let thenGets = 0;
    const thenSpoof = new Proxy({}, {
        get(_target, key) {
            if (key === "then") thenGets += 1;
            return undefined;
        },
    });
    assert.strictEquals(util.types.isPromise(thenSpoof), false);
    assert.strictEquals(thenGets, 0);
    const rejected = Promise.reject(new Error("brand-only"));
    assert.strictEquals(util.types.isPromise(rejected), true);
    rejected.catch(() => {});

    let nameGets = 0;
    const fnProxy = new Proxy(function namedTarget() {}, {
        get(target, key, receiver) {
            if (key === "name") nameGets += 1;
            return Reflect.get(target, key, receiver);
        },
    });
    inspect(fnProxy);
    assert.strictEquals(util.types.isAsyncFunction(fnProxy), false);
    assert.strictEquals(nameGets, 0);

    let messageGets = 0;
    const guarded = new Error("safe");
    Object.defineProperty(guarded, "message", {
        configurable: true,
        enumerable: false,
        get() {
            messageGets += 1;
            return "secret-message";
        },
    });
    const guardedText = inspect(guarded);
    assert.strictEquals(messageGets, 0);
    assert.strictEquals(guardedText.includes("secret-message"), false);
});

test("audit wave1c r2: ALS isolation, vm fail-closed, repl, and foreign assert", async () => {
    const als = new AsyncLocalStorage();
    const originalSet = Map.prototype.set;
    const originalGet = Map.prototype.get;
    const originalEntries = Map.prototype.entries;
    let prototypeCalls = 0;
    Map.prototype.set = function set() {
        prototypeCalls += 1;
        return originalSet.apply(this, arguments);
    };
    Map.prototype.get = function get() {
        prototypeCalls += 1;
        return originalGet.apply(this, arguments);
    };
    Map.prototype.entries = function entries() {
        prototypeCalls += 1;
        return originalEntries.apply(this, arguments);
    };
    try {
        als.enterWith("SECRET");
        assert.strictEquals(als.getStore(), "SECRET");
        assert.strictEquals(prototypeCalls, 0);
    } finally {
        Map.prototype.set = originalSet;
        Map.prototype.get = originalGet;
        Map.prototype.entries = originalEntries;
    }

    if (Vael.engine === "vael-lite") {
        const lite = new AsyncLocalStorage();
        lite.enterWith("A");
        lite.enterWith("B");
        assert.strictEquals(lite.getStore(), "B");
        await Promise.resolve();
        const later = await new Promise((resolve) => {
            setTimeout(() => resolve(lite.getStore()), 15);
        });
        assert.strictEquals(later, undefined);
    } else {
        const native = new AsyncLocalStorage();
        native.enterWith("A");
        native.enterWith("B");
        const captured = await Promise.resolve().then(() => native.getStore());
        assert.strictEquals(captured, "B");
    }

    const throwingDesc = new Proxy({}, {
        getOwnPropertyDescriptor() {
            throw new Error("desc-trap");
        },
        getPrototypeOf() {
            return null;
        },
    });
    let descErr = null;
    try {
        vm.runInThisContext("1", throwingDesc);
    } catch (err) {
        descErr = err;
    }
    assert.strictEquals(descErr && descErr.message, "desc-trap");

    const protoThrow = Object.create(new Proxy(Object.prototype, {
        getOwnPropertyDescriptor() {
            throw new Error("proto-desc");
        },
    }));
    let protoErr = null;
    try {
        vm.runInThisContext("1", protoThrow);
    } catch (err) {
        protoErr = err;
    }
    assert.strictEquals(protoErr && protoErr.message, "proto-desc");

    if (Vael.engine === "vael-lite") {
        const realm = vm.createContext({});
        const Foreign = vm.runInContext(
            "(class Foreign extends Error { constructor(msg) { super(msg); } })",
            realm,
        );
        let seen = null;
        try {
            nodeAssert.throws(() => {
                throw new Error("local-mismatch");
            }, Foreign);
        } catch (err) {
            seen = err;
        }
        // Node parity (NASSERT-10): foreign-class mismatch is an AssertionError.
        assert.strictEquals(seen instanceof nodeAssert.AssertionError, true);
        assert.strictEquals(
            seen && seen.message.startsWith('The error is expected to be an instance of "Foreign"'),
            true,
        );
    } else {
        let vmErr = null;
        try {
            vm.createContext({});
        } catch (err) {
            vmErr = err;
        }
        assert.strictEquals(vmErr && vmErr.code, "ERR_NOT_IMPLEMENTED");
    }
    nodeAssert.throws(() => {
        throw new RangeError("predicate");
    }, (err) => err instanceof RangeError);

    const input = new PassThrough();
    const output = new PassThrough();
    let replText = "";
    output.on("data", (chunk) => {
        replText += chunk.toString();
    });
    const server = startRepl({ input, output, terminal: false, useGlobal: true });
    globalThis.__auditReplRuns = 0;
    try {
        input.write("{x: (globalThis.__auditReplRuns += 1, (function(){ throw new Error('rt'); })())}\n");
        for (let i = 0; i < 100 && globalThis.__auditReplRuns === 0; i += 1) {
            await new Promise((resolve) => setTimeout(resolve, 5));
        }
        await new Promise((resolve) => setTimeout(resolve, 30));
        assert.strictEquals(globalThis.__auditReplRuns, 1, replText);
    } finally {
        delete globalThis.__auditReplRuns;
        server.close();
    }
});

test("audit wave1c r2: scope observe, hedge classifier, streams, and result cleanup", async () => {
    const observedScope = new Scope();
    const failed = observedScope.spawn(async () => {
        throw new Error("observed-later");
    });
    await Promise.resolve();
    await Promise.resolve();
    const failedResult = await failed.result();
    assert.strictEquals(failedResult.ok, false);
    await withTimeout(() => observedScope.close(), 300, "close after late observe");

    const hidden = new Scope();
    hidden.spawn(async () => {
        throw new Error("unobserved-boom");
    });
    await Promise.resolve();
    await Promise.resolve();
    const hiddenClose = await hidden.close().then(() => null, (err) => err);
    assert.strictEquals(hiddenClose && hiddenClose.message, "unobserved-boom");

    const hedgePipe = new Pipeline([
        Policy.hedge({ maxHedges: 1, delayMs: 0 }),
        Policy.timeout(30),
    ]);
    const hedgeOutcome = await withTimeout(
        () => hedgePipe.execute(async () => new Promise(() => {}), {
            idempotent: true,
            classify(event) {
                if (event.kind === "timeout") throw new Error("classifier-boom");
                return "unhandled";
            },
        }),
        500,
        "hedge classifier throw",
    );
    assert.strictEquals(hedgeOutcome.kind, "timed_out");

    let releaseWrite;
    const counted = new Writable({
        highWaterMark: 4,
        write(_chunk, _encoding, callback) {
            releaseWrite = callback;
        },
    });
    const accepted = counted.write("12345678");
    assert.strictEquals(counted.writableLength, 8);
    assert.strictEquals(accepted, false);
    releaseWrite();
    assert.strictEquals(counted.writableLength, 0);

    const stalled = new Writable({
        write(_chunk, _encoding, _callback) {},
        destroy(_err, _callback) {},
    });
    const abortSource = new PassThrough();
    const abortController = new AbortController();
    const aborted = pipelinePromise(abortSource, stalled, { signal: abortController.signal });
    abortController.abort(new Error("stall-abort"));
    const stallErr = await withTimeout(
        () => aborted.then(() => null, (err) => err),
        200,
        "stalled pipeline abort",
    );
    assert.strictEquals(stallErr && stallErr.message, "stall-abort");

    const onceSrc = new PassThrough();
    const onceDst = new PassThrough();
    let onceHandled = 0;
    onceSrc.once("error", () => {
        onceHandled += 1;
    });
    onceSrc.pipe(onceDst);
    assert.doesNotThrow(() => onceSrc.emit("error", new Error("once-handled")));
    assert.strictEquals(onceHandled, 1);

    const iterable = Readable.from(["a", "b", "c"]);
    const chunks = [];
    for await (const chunk of iterable) chunks.push(String(chunk));
    assert.strictEquals(chunks.join(","), "a,b,c");

    const signal = createAbortSignalLike();
    signal.removeEventListener = () => {
        throw new Error("remove-boom");
    };
    const settled = await withTimeout(
        () => all([Promise.resolve(ok(7))], { signal }),
        200,
        "throwing removeEventListener",
    );
    assert.strictEquals(settled.ok, true);
    assert.strictEquals(settled.value[0], 7);
});

test("audit wave1c r2: assert formatting, depth limit, and error budget", () => {
    const big = new Map();
    for (let i = 0; i < 5000; i += 1) big.set(i, i);
    const originalForEach = Map.prototype.forEach;
    let visits = 0;
    Map.prototype.forEach = function forEach() {
        visits += 1;
        return originalForEach.apply(this, arguments);
    };
    try {
        const formatted = assert.throws(() => assert.equals(big, new Map()), AssertionError);
        assert.ok(formatted.message.includes("Map(5000)"));
        assert.ok(formatted.message.includes("..."));
        assert.strictEquals(formatted.message.includes("50 => 50"), false);
    } finally {
        Map.prototype.forEach = originalForEach;
    }
    assert.strictEquals(visits, 0);

    let left = { v: 1 };
    let right = { v: 1 };
    let leftCursor = left;
    let rightCursor = right;
    for (let i = 0; i < 250; i += 1) {
        leftCursor = leftCursor.n = {};
        rightCursor = rightCursor.n = {};
    }
    leftCursor.v = 1;
    rightCursor.v = 2;
    const depthError = assert.throws(() => assert.notEquals(left, right), AssertionError);
    assert.ok(depthError.message.includes("nested too deeply"));
    assert.doesNotThrow(() => assert.notEquals(1, 2));

    const nested = new Error("M".repeat(200000));
    nested["K".repeat(100000)] = "v";
    const outer = new VaelError("outer", { cause: nested });
    const json = JSON.stringify(outer.toJSON());
    assert.ok(json.length < 80000, `serialized error was ${json.length}`);
    assert.strictEquals(json.includes("M".repeat(10000)), false);
    assert.strictEquals(json.includes("K".repeat(10000)), false);

    let cellGets = 0;
    const row = {};
    Object.defineProperty(row, "cell", {
        enumerable: true,
        configurable: true,
        get() {
            cellGets += 1;
            return "hidden";
        },
    });
    const chunks = [];
    const stream = {
        write(text) {
            chunks.push(text);
            return true;
        },
    };
    const logger = new Console({ stdout: stream, stderr: stream, colorMode: false });
    logger.table([row]);
    logger.table({ ["\x1b]0;HDR\x07"]: { v: 1 } });
    const output = chunks.join("");
    assert.strictEquals(cellGets, 0);
    assert.strictEquals(output.includes("hidden"), false);
    assert.strictEquals(output.includes("\x1b]0;HDR\x07"), false);
    assert.ok(output.includes("\\x1B]0;HDR\\x07"), output);
});

test("audit wave1c r3: native brands, ALS nested enterWith, streams, repl, and depth", async () => {
    assert.strictEquals(util.types.isPromise(Object.create(Promise.prototype)), false);
    assert.strictEquals(util.types.isPromise(Promise.resolve(1)), true);
    assert.strictEquals(utilTypes.isMapIterator(new Map().entries()), true);
    assert.strictEquals(utilTypes.isSetIterator(new Set().values()), true);
    assert.strictEquals(
        utilTypes.isMapIterator(Object.create(Object.getPrototypeOf(new Map().entries()))),
        false,
    );
    assert.strictEquals(
        utilTypes.isSetIterator(Object.create(Object.getPrototypeOf(new Set().values()))),
        false,
    );
    assert.strictEquals(utilTypes.isModuleNamespaceObject(utilTypes), true);
    assert.strictEquals(
        utilTypes.isModuleNamespaceObject(Object.create(null, {
            [Symbol.toStringTag]: {
                value: "Module",
                writable: false,
                enumerable: false,
                configurable: false,
            },
        })),
        false,
    );

    let hookCalls = 0;
    const evil = {};
    Object.defineProperty(evil, Symbol.for("nodejs.util.inspect.custom"), {
        value() {
            hookCalls += 1;
            return "\x1b]0;PWNED\x07";
        },
    });
    const tableChunks = [];
    const tableLogger = new Console({
        stdout: { write(text) { tableChunks.push(text); return true; } },
        stderr: { write(text) { tableChunks.push(text); return true; } },
        colorMode: false,
    });
    tableLogger.table([{ cell: evil }, "\x1b]0;CELL\x07"]);
    const tableText = tableChunks.join("");
    assert.strictEquals(hookCalls, 0);
    assert.strictEquals(tableText.includes("\x1b"), false);

    if (Vael.engine === "vael-lite") {
        const nested = new AsyncLocalStorage();
        nested.enterWith("outer");
        nested.run("inner", () => {
            nested.enterWith("inner2");
            assert.strictEquals(nested.getStore(), "inner2");
        });
        assert.strictEquals(nested.getStore(), "outer");
        await Promise.resolve();
        assert.strictEquals(nested.getStore(), undefined);
    }

    for (const reason of [0, ""]) {
        const src = new PassThrough();
        const dst = new PassThrough();
        const controller = new AbortController();
        const pending = pipelinePromise(src, dst, { signal: controller.signal });
        controller.abort(reason);
        const err = await withTimeout(
            () => pending.then(() => null, (caught) => caught),
            200,
            `pipeline abort ${JSON.stringify(reason)}`,
        );
        assert.ok(err instanceof Error, `falsy abort reason ${JSON.stringify(reason)} resolved`);
        assert.strictEquals(err.name, "AbortError");
        assert.strictEquals(err.code, "ABORT_ERR");
    }

    const unhandledSrc = new PassThrough();
    const unhandledDst = new PassThrough();
    unhandledSrc.pipe(unhandledDst);
    assert.throws(() => unhandledSrc.emit("error", new Error("pipe-unhandled")));

    const afterSrc = new PassThrough();
    const afterDst = new PassThrough();
    afterSrc.pipe(afterDst);
    let afterHandled = 0;
    afterSrc.prependOnceListener("error", () => {
        afterHandled += 1;
    });
    assert.doesNotThrow(() => afterSrc.emit("error", new Error("pipe-after")));
    assert.strictEquals(afterHandled, 1);

    const beforeSrc = new PassThrough();
    const beforeDst = new PassThrough();
    let beforeHandled = 0;
    beforeSrc.prependOnceListener("error", () => {
        beforeHandled += 1;
    });
    beforeSrc.pipe(beforeDst);
    assert.doesNotThrow(() => beforeSrc.emit("error", new Error("pipe-before")));
    assert.strictEquals(beforeHandled, 1);

    const replInput = new PassThrough();
    const replOutput = new PassThrough();
    let replText = "";
    replOutput.on("data", (chunk) => {
        replText += chunk.toString();
    });
    const server = startRepl({ input: replInput, output: replOutput, terminal: false, useGlobal: true });
    globalThis.__auditReplSyntaxRuns = 0;
    try {
        replInput.write("{x: (globalThis.__auditReplSyntaxRuns += 1, (function(){ throw new SyntaxError('boom'); })())}\n");
        for (let i = 0; i < 100 && globalThis.__auditReplSyntaxRuns === 0; i += 1) {
            await new Promise((resolve) => setTimeout(resolve, 5));
        }
        await new Promise((resolve) => setTimeout(resolve, 40));
        assert.strictEquals(globalThis.__auditReplSyntaxRuns, 1, replText);
    } finally {
        delete globalThis.__auditReplSyntaxRuns;
        server.close();
    }

    function nest(leaf, levels) {
        let node = leaf;
        for (let i = 0; i < levels; i += 1) node = { n: node };
        return node;
    }
    const mapLeft = new Map([[nest({ v: 1 }, 250), "a"]]);
    const mapRight = new Map([[nest({ v: 2 }, 250), "a"]]);
    const mapDepth = assert.throws(() => assert.notEquals(mapLeft, mapRight), AssertionError);
    assert.ok(mapDepth.message.includes("nested too deeply"));
    const setLeft = new Set([nest({ v: 1 }, 250)]);
    const setRight = new Set([nest({ v: 2 }, 250)]);
    const setDepth = assert.throws(() => assert.notEquals(setLeft, setRight), AssertionError);
    assert.ok(setDepth.message.includes("nested too deeply"));

    const huge = new VaelError("Z".repeat(200000));
    huge["Q".repeat(100000)] = "v";
    const top = JSON.stringify(huge.toJSON());
    assert.ok(top.length < 80000, `top-level serialized error was ${top.length}`);
    assert.strictEquals(top.includes("Z".repeat(10000)), false);
    assert.strictEquals(top.includes("Q".repeat(10000)), false);
});

test("audit wave1c r4: table fallback, error byte budget, and pipe cleanup", () => {
    const MAX_SERIALIZE_BYTES = 65536;
    const errorMonitor = Symbol.for("nodejs.errorMonitor");

    let hookCalls = 0;
    const empty = {};
    Object.defineProperty(empty, Symbol.for("nodejs.util.inspect.custom"), {
        configurable: true,
        value() {
            hookCalls += 1;
            return "\x1b]0;PWNED\x07\x00\x7f\x85";
        },
    });
    const tableChunks = [];
    const tableLogger = new Console({
        stdout: { write(text) { tableChunks.push(text); return true; } },
        stderr: { write(text) { tableChunks.push(text); return true; } },
        colorMode: false,
    });
    tableLogger.table(empty);
    tableLogger.table(new RegExp("\x1b]0;PWNED\x07"));
    const tableText = tableChunks.join("");
    assert.strictEquals(hookCalls, 0);
    assert.strictEquals(tableText.includes("\x1b"), false, tableText);
    assert.strictEquals(tableText.includes("\x00"), false, tableText);
    assert.strictEquals(tableText.includes("\x7f"), false, tableText);
    assert.ok(tableText.includes("\\x1B"), tableText);

    function utf8JsonBytes(value) {
        return new TextEncoder().encode(JSON.stringify(value)).length;
    }

    const accented = new VaelError("x");
    for (let i = 0; i < 30; i += 1) accented["p" + i] = "é".repeat(4096);
    const accentedBytes = utf8JsonBytes(accented.toJSON());
    assert.ok(accentedBytes <= MAX_SERIALIZE_BYTES, `accented toJSON was ${accentedBytes} bytes`);

    const escaped = new VaelError("x");
    for (let i = 0; i < 30; i += 1) escaped["q" + i] = "\"\\\n\u0000".repeat(4096);
    const escapedBytes = utf8JsonBytes(escaped.toJSON());
    assert.ok(escapedBytes <= MAX_SERIALIZE_BYTES, `escaped toJSON was ${escapedBytes} bytes`);

    let metaToJsonCalls = 0;
    const metaBomb = {
        toJSON() {
            metaToJsonCalls += 1;
            return "é".repeat(100000);
        },
        payload: "é".repeat(4096),
    };
    const meta = new VaelError("x");
    for (const key of ["_tag", "code", "helpUrl"]) {
        Object.defineProperty(meta, key, {
            configurable: true,
            enumerable: true,
            writable: true,
            value: metaBomb,
        });
    }
    const metaJson = meta.toJSON();
    assert.strictEquals(metaJson._tag === metaBomb, false);
    assert.strictEquals(metaJson.code === metaBomb, false);
    assert.strictEquals(metaJson.helpUrl === metaBomb, false);
    const metaBytes = utf8JsonBytes(metaJson);
    assert.strictEquals(metaToJsonCalls, 0);
    assert.ok(metaBytes <= MAX_SERIALIZE_BYTES, `metadata toJSON was ${metaBytes} bytes`);

    function assertNoPipeTracking(stream, label) {
        assert.strictEquals(stream.listenerCount("newListener"), 0, label);
        assert.strictEquals(stream.listenerCount("removeListener"), 0, label);
        assert.strictEquals(stream.listenerCount("error"), 0, label);
        assert.strictEquals(stream.listenerCount(errorMonitor), 0, label);
    }
    const src = new PassThrough();
    const first = new PassThrough();
    const second = new PassThrough();
    src.pipe(first);
    src.pipe(second);
    assertNoPipeTracking(src, "pipe adds no tracking listeners on src");
    assertNoPipeTracking(first, "pipe adds no tracking listeners on dest");
    assertNoPipeTracking(second, "pipe adds no tracking listeners on dest");
    src.unpipe(first);
    assertNoPipeTracking(first, "unpipe leaves dest clean");
    assertNoPipeTracking(src, "a live second pipe still adds no tracking listeners");
    assert.strictEquals(src.listenerCount("data"), 1, "second pipe stays attached after unpipe of the first");
    src.unpipe(second);
    assertNoPipeTracking(src, "unpipe clears src");
    assertNoPipeTracking(second, "unpipe clears dest");
    assert.strictEquals(src.listenerCount("data"), 0);

    const removedSrc = new PassThrough();
    const removedDest = new PassThrough();
    const removedLive = new PassThrough();
    let removedRan = 0;
    function removedUser() {
        removedRan += 1;
    }
    removedSrc.on("error", removedUser);
    removedSrc.pipe(removedDest);
    removedSrc.pipe(removedLive);
    removedSrc.removeListener("error", removedUser);
    removedSrc.unpipe(removedDest);
    assert.strictEquals(removedSrc.listenerCount("newListener"), 0, "second pipe adds no newListener hook");
    assert.strictEquals(removedSrc.listenerCount("removeListener"), 0, "second pipe adds no removeListener hook");
    assert.strictEquals(removedSrc.listenerCount("error"), 0, "second pipe adds no error listener");
    assert.strictEquals(removedSrc.listenerCount(errorMonitor), 0, "second pipe adds no errorMonitor listener");
    let removedThrew = false;
    try {
        removedSrc.emit("error", new Error("after-remove"));
    } catch (err) {
        removedThrew = err instanceof Error && err.message === "after-remove";
    }
    assert.strictEquals(removedRan, 0);
    assert.strictEquals(removedThrew, true, "removed listener must not stay tracked while another pipe is live");
    removedSrc.unpipe(removedLive);
    const removedNext = new PassThrough();
    removedSrc.pipe(removedNext);
    removedThrew = false;
    try {
        removedSrc.emit("error", new Error("after-remove"));
    } catch (err) {
        removedThrew = err instanceof Error && err.message === "after-remove";
    }
    assert.strictEquals(removedRan, 0);
    assert.strictEquals(removedThrew, true);
    removedSrc.unpipe(removedNext);

    const monitorSrc = new PassThrough();
    const monitorDest = new PassThrough();
    let monitorRan = 0;
    function monitorUser() {
        monitorRan += 1;
    }
    monitorSrc.once("error", monitorUser);
    monitorSrc.on(errorMonitor, () => {
        monitorSrc.removeListener("error", monitorUser);
    });
    monitorSrc.pipe(monitorDest);
    let monitorThrew = false;
    try {
        monitorSrc.emit("error", new Error("monitor-removed"));
    } catch (err) {
        monitorThrew = err instanceof Error && err.message === "monitor-removed";
    }
    assert.strictEquals(monitorRan, 0);
    assert.strictEquals(monitorThrew, true, "errorMonitor removal must not swallow the error");

    const handledSrc = new PassThrough();
    const handledDest = new PassThrough();
    let handledRan = 0;
    handledSrc.once("error", () => {
        handledRan += 1;
    });
    handledSrc.on(errorMonitor, () => {});
    handledSrc.pipe(handledDest);
    assert.doesNotThrow(() => handledSrc.emit("error", new Error("monitor-observed")));
    assert.strictEquals(handledRan, 1);
});

test("audit wave1c r5: essential error fields, toJSON guards, pipe dispatch, and regexp flags", () => {
    const MAX_SERIALIZE_BYTES = 65536;
    const errorMonitor = Symbol.for("nodejs.errorMonitor");

    function utf8JsonBytes(value) {
        return new TextEncoder().encode(JSON.stringify(value)).length;
    }

    const tagged = new VaelError("essential-message", { code: "ESSENTIAL" });
    const oversizedTag = {};
    for (let i = 0; i < 30; i += 1) oversizedTag["k" + i] = "é".repeat(4096);
    Object.defineProperty(tagged, "_tag", {
        configurable: true,
        enumerable: true,
        writable: true,
        value: oversizedTag,
    });
    const taggedJson = tagged.toJSON();
    assert.strictEquals(taggedJson.code, "ESSENTIAL");
    assert.strictEquals(taggedJson.message, "essential-message");
    const taggedBytes = utf8JsonBytes(taggedJson);
    assert.ok(taggedBytes <= MAX_SERIALIZE_BYTES, `oversized _tag toJSON was ${taggedBytes} bytes`);

    try {
        Object.prototype.toJSON = function pollutedObjectToJSON() {
            return "é".repeat(100000);
        };
        Array.prototype.toJSON = function pollutedArrayToJSON() {
            return "é".repeat(100000);
        };
        const guarded = new VaelError("guarded-message", { code: "GUARDED", cause: new Error("nested-cause") });
        guarded.extra = { nested: [1, 2, { n: 3 }] };
        guarded.bytes = new Uint8Array([1, 2, 3]);
        const guardedJson = guarded.toJSON();
        const guardedText = JSON.stringify(guardedJson);
        const guardedBytes = new TextEncoder().encode(guardedText).length;
        assert.ok(guardedBytes <= MAX_SERIALIZE_BYTES, `polluted toJSON was ${guardedBytes} bytes`);
        assert.strictEquals(guardedText.includes("é".repeat(100)), false);
        assert.strictEquals(guardedJson.message, "guarded-message");
        assert.strictEquals(guardedJson.code, "GUARDED");
        assert.strictEquals(guardedJson.cause.message, "nested-cause");
        assert.strictEquals(guardedJson.extra.nested[0], 1);
    } finally {
        delete Object.prototype.toJSON;
        delete Array.prototype.toJSON;
    }

    const removedMonitorSrc = new PassThrough();
    const removedMonitorDest = new PassThrough();
    function removedMonitor() {}
    removedMonitorSrc.on(errorMonitor, removedMonitor);
    removedMonitorSrc.pipe(removedMonitorDest);
    removedMonitorSrc.on("error", () => {
        removedMonitorSrc.removeListener(errorMonitor, removedMonitor);
    });
    assert.doesNotThrow(() => removedMonitorSrc.emit("error", new Error("remove-monitor")));
    assert.strictEquals(removedMonitorSrc.listenerCount(errorMonitor), 0);

    const addedMonitorSrc = new PassThrough();
    const addedMonitorDest = new PassThrough();
    function addedMonitor() {}
    addedMonitorSrc.pipe(addedMonitorDest);
    addedMonitorSrc.on("error", () => {
        addedMonitorSrc.on(errorMonitor, addedMonitor);
    });
    assert.doesNotThrow(() => addedMonitorSrc.emit("error", new Error("add-monitor")));
    assert.strictEquals(addedMonitorSrc.listenerCount(errorMonitor), 1);
    assert.strictEquals(addedMonitorSrc.listeners(errorMonitor)[0], addedMonitor);

    const nestedSrc = new PassThrough();
    const nestedDest = new PassThrough();
    nestedSrc.pipe(nestedDest);
    nestedSrc.prependListener("error", function onOuter(err) {
        if (err && err.message === "outer-handled") {
            nestedSrc.removeListener("error", onOuter);
            nestedSrc.emit("error", new Error("inner-unhandled"));
        }
    });
    let nestedThrown = null;
    try {
        nestedSrc.emit("error", new Error("outer-handled"));
    } catch (err) {
        nestedThrown = err;
    }
    assert.ok(nestedThrown instanceof Error, "unhandled inner error must throw");
    assert.strictEquals(nestedThrown && nestedThrown.message, "inner-unhandled");

    const repipeSrc = new PassThrough();
    const repipeDest = new PassThrough();
    const repipeNext = new PassThrough();
    let repiped = false;
    repipeSrc.pipe(repipeDest);
    repipeSrc.on("error", (err) => {
        if (!err || err.message !== "repipe" || repiped) return;
        repipeSrc.unpipe(repipeDest);
        repipeSrc.pipe(repipeNext);
        repiped = true;
    });
    assert.doesNotThrow(() => repipeSrc.emit("error", new Error("repipe")));
    assert.strictEquals(repiped, true);
    assert.strictEquals(repipeSrc.listenerCount("newListener"), 0, "re-pipe adds no newListener hook");
    assert.strictEquals(repipeSrc.listenerCount("removeListener"), 0, "re-pipe adds no removeListener hook");
    assert.strictEquals(repipeSrc.listenerCount(errorMonitor), 0, "re-pipe adds no errorMonitor listener");
    assert.strictEquals(repipeSrc.listenerCount("data"), 1, "in-flight error must not tear down the replacement pipe");
    assert.strictEquals(repipeNext.listenerCount("drain"), 1, "replacement pipe stays attached");
    let repipeGot = "";
    repipeNext.on("data", (chunk) => {
        repipeGot += chunk;
    });
    repipeSrc.push("Z");
    assert.strictEquals(repipeGot, "Z", "replacement pipe must still flow");
    assert.doesNotThrow(() => repipeSrc.emit("error", new Error("again")));
    assert.strictEquals(repipeSrc.listenerCount("data"), 0, "subsequent error must tear the replacement pipe down");
    assert.strictEquals(repipeNext.listenerCount("drain"), 0, "subsequent error must detach the replacement dest");
    assert.strictEquals(repipeSrc.isPaused(), true, "subsequent error must pause src");

    let flagReads = 0;
    const flagged = /abc/g;
    Object.defineProperty(flagged, "global", {
        configurable: true,
        enumerable: true,
        get() {
            flagReads += 1;
            return false;
        },
    });
    const inspected = inspect(flagged, { getters: false });
    assert.strictEquals(flagReads, 0);
    assert.strictEquals(inspected, "/abc/g");
    const flagChunks = [];
    const flagLogger = new Console({
        stdout: { write(text) { flagChunks.push(text); return true; } },
        stderr: { write(text) { flagChunks.push(text); return true; } },
        colorMode: false,
    });
    flagLogger.table(flagged);
    assert.strictEquals(flagReads, 0, "console.table must not read RegExp flag getters");
    assert.ok(flagChunks.join("").includes("/abc/g"));
});

test("audit wave1c r6: nested errorMonitor dispatch, single monitor fire, and once unhook", () => {
    const errorMonitor = Symbol.for("nodejs.errorMonitor");

    const nestedSrc = new PassThrough();
    const nestedDest = new PassThrough();
    const inner = new Error("inner");
    const outer = new Error("outer");
    let handled = 0;
    let innerThrown = null;
    let outerThrown = null;
    function handler() {
        handled += 1;
    }
    nestedSrc.pipe(nestedDest);
    nestedSrc.once("error", handler);
    nestedSrc.on(errorMonitor, (err) => {
        if (err === inner) {
            nestedSrc.removeListener("error", handler);
            return;
        }
        try {
            nestedSrc.emit("error", inner);
        } catch (caught) {
            innerThrown = caught;
        }
    });
    try {
        nestedSrc.emit("error", outer);
    } catch (caught) {
        outerThrown = caught;
    }
    assert.strictEquals(handled, 0, "removed user listener must not run");
    assert.strictEquals(innerThrown, inner, "inner error must throw");
    assert.strictEquals(outerThrown, outer, "outer error must throw");

    const monitorSrc = new PassThrough();
    const monitorDest = new PassThrough();
    const plain = new Error("plain");
    let calls = 0;
    let monitorThrown = null;
    monitorSrc.pipe(monitorDest);
    monitorSrc.on(errorMonitor, () => {
        calls += 1;
    });
    try {
        monitorSrc.emit("error", plain);
    } catch (caught) {
        monitorThrown = caught;
    }
    assert.strictEquals(calls, 1, "unhandled pipe error must invoke errorMonitor once");
    assert.strictEquals(monitorThrown, plain);

    const onceSrc = new PassThrough();
    const onceDest = new PassThrough();
    const onceInner = new Error("inner");
    const onceOuter = new Error("outer");
    let onceCalls = 0;
    function onceMonitor() {
        onceCalls += 1;
    }
    onceSrc.pipe(onceDest);
    onceSrc.on(errorMonitor, (err) => {
        if (err === onceOuter) onceSrc.once(errorMonitor, onceMonitor);
    });
    onceSrc.on("error", (err) => {
        if (err === onceOuter) onceSrc.emit("error", onceInner);
    });
    assert.doesNotThrow(() => onceSrc.emit("error", onceOuter));
    assert.strictEquals(onceCalls, 1, "nested error must invoke the once monitor");
    assert.strictEquals(onceSrc.listenerCount(errorMonitor, onceMonitor), 0);
    assert.strictEquals(onceSrc.listenerCount(errorMonitor), 1, "outer monitor must survive nested unwrap");
});

test("audit wave1c r7: pipe hooks leave error dispatch to events.js", () => {
    const errorMonitor = Symbol.for("nodejs.errorMonitor");

    function assertNoPipeTracking(stream, label) {
        assert.strictEquals(stream.listenerCount("newListener"), 0, label);
        assert.strictEquals(stream.listenerCount("removeListener"), 0, label);
        assert.strictEquals(stream.listenerCount("error"), 0, label);
        assert.strictEquals(stream.listenerCount(errorMonitor), 0, label);
    }

    const cleanSrc = new PassThrough();
    const cleanDest = new PassThrough();
    cleanSrc.pipe(cleanDest);
    assertNoPipeTracking(cleanSrc, "pipe adds no tracking listeners");
    assertNoPipeTracking(cleanDest, "pipe adds no tracking listeners on dest");
    assert.strictEquals(cleanSrc.emit, PassThrough.prototype.emit, "pipe must not override emit");

    const dupSrc = new PassThrough();
    const dupDest = new PassThrough();
    dupSrc.pipe(dupDest);
    let dupRan = 0;
    function onDupError() {
        dupRan += 1;
    }
    dupSrc.on("error", onDupError);
    dupSrc.prependOnceListener("error", onDupError);
    dupSrc.removeListener("error", onDupError);
    assert.doesNotThrow(() => dupSrc.emit("error", new Error("ordinary handled error")));
    assert.strictEquals(dupRan, 1, "duplicate callback must run once and handle the error");
    assert.strictEquals(dupSrc.isPaused(), true);

    const unpipeSrc = new PassThrough();
    const unpipeDest = new PassThrough();
    unpipeSrc.pipe(unpipeDest);
    let unpipeRan = 0;
    unpipeSrc.prependListener("error", () => {
        unpipeRan += 1;
        unpipeSrc.unpipe(unpipeDest);
    });
    assert.doesNotThrow(() => unpipeSrc.emit("error", new Error("ordinary handled error")));
    assert.strictEquals(unpipeRan, 1, "unpipe inside a prepended error listener must not throw");
    assert.strictEquals(unpipeSrc.listenerCount("data"), 0);
    assert.strictEquals(unpipeSrc.isPaused(), true);

    const detachSrc = new PassThrough();
    const detachDest = new PassThrough();
    const detachNext = new PassThrough();
    const originalEmit = detachSrc.emit;
    let detachRepiped = false;
    detachSrc.on("removeListener", (event) => {
        if (event === "data" && !detachRepiped) {
            detachRepiped = true;
            detachSrc.pipe(detachNext);
        }
    });
    detachSrc.pipe(detachDest);
    detachSrc.unpipe(detachDest);
    assert.strictEquals(detachRepiped, true);
    assert.strictEquals(detachSrc.emit, originalEmit, "unpipe must not leave an emit wrapper");
    assert.strictEquals(detachSrc.listenerCount("newListener"), 0);
    assert.strictEquals(detachSrc.listenerCount("removeListener"), 1, "only the user removeListener remains");
    assert.strictEquals(detachSrc.listenerCount("data"), 1, "re-pipe during unpipe must stay attached");
    let detachSaw = "";
    detachNext.on("data", (chunk) => {
        detachSaw += chunk;
    });
    detachSrc.push("Q");
    assert.strictEquals(detachSaw, "Q", "re-pipe during removeListener must flow");
    detachSrc.unpipe(detachNext);
    assert.strictEquals(detachSrc.listenerCount("data"), 0, "unpipe(next) must tear the replacement pipe down");
    assert.strictEquals(detachNext.listenerCount("drain"), 0);
    assert.strictEquals(detachSrc.listenerCount("newListener"), 0);
    assert.strictEquals(detachSrc.listenerCount("error"), 0);
    assert.strictEquals(detachSrc.listenerCount(errorMonitor), 0);

    const detachErrSrc = new PassThrough();
    const detachErrDest = new PassThrough();
    const detachErrNext = new PassThrough();
    let detachErrRepiped = false;
    detachErrSrc.on("removeListener", (event) => {
        if (event === "data" && !detachErrRepiped) {
            detachErrRepiped = true;
            detachErrSrc.pipe(detachErrNext);
        }
    });
    detachErrSrc.pipe(detachErrDest);
    detachErrSrc.unpipe(detachErrDest);
    assert.strictEquals(detachErrSrc.listenerCount("data"), 1);
    let detachErrThrown = null;
    try {
        detachErrSrc.emit("error", new Error("repipe-remove-error"));
    } catch (err) {
        detachErrThrown = err;
    }
    assert.strictEquals(detachErrThrown && detachErrThrown.message, "repipe-remove-error");
    assert.strictEquals(detachErrSrc.isPaused(), true);
    assert.strictEquals(detachErrSrc.listenerCount("data"), 0, "error after re-pipe during unpipe must tear down");
    assert.strictEquals(detachErrNext.listenerCount("drain"), 0);

    const replaceErrSrc = new PassThrough();
    const replaceErrDest = new PassThrough();
    const replaceErrNext = new PassThrough();
    let replaceErrRepiped = false;
    replaceErrSrc.on("removeListener", (event) => {
        if (event === "data" && !replaceErrRepiped) {
            replaceErrRepiped = true;
            replaceErrSrc.pipe(replaceErrNext);
        }
    });
    replaceErrSrc.pipe(replaceErrDest);
    replaceErrSrc.on("error", () => {});
    assert.doesNotThrow(() => replaceErrSrc.emit("error", new Error("repipe-during-error")));
    assert.strictEquals(replaceErrRepiped, true, "removeListener during error cleanup must re-pipe");
    assert.strictEquals(replaceErrSrc.listenerCount("data"), 1, "replacement pipe must stay attached");
    assert.strictEquals(replaceErrSrc.isPaused(), false, "replacement pipe must not be paused");
    let replaceErrSaw = "";
    replaceErrNext.on("data", (chunk) => {
        replaceErrSaw += chunk;
    });
    replaceErrSrc.push("R");
    assert.strictEquals(replaceErrSaw, "R", "replacement pipe must flow without resume");

    const dotSrc = new PassThrough();
    const dotDest = new PassThrough();
    dotSrc.pipe(dotDest);
    let dotCalls = 0;
    function dotListener() {
        dotCalls += 1;
    }
    dotListener.listener = () => {};
    dotSrc.on(errorMonitor, dotListener);
    dotSrc.on("error", (err) => {
        if (err && err.message === "outer") dotSrc.emit("error", new Error("inner"));
    });
    assert.doesNotThrow(() => dotSrc.emit("error", new Error("outer")));
    assert.strictEquals(dotCalls, 2, "persistent monitor with .listener must run for the nested error");
    assert.strictEquals(dotSrc.listenerCount(errorMonitor, dotListener), 1, "persistent monitor must survive nested emit");

    const rawSrc = new PassThrough();
    const rawDest = new PassThrough();
    function rawListener() {}
    rawSrc.once(errorMonitor, rawListener);
    const raw = rawSrc.rawListeners(errorMonitor)[0];
    rawSrc.removeListener(errorMonitor, raw);
    rawSrc.pipe(rawDest);
    let nextRaw;
    rawSrc.on(errorMonitor, () => {
        if (!nextRaw) {
            rawSrc.once(errorMonitor, rawListener);
            nextRaw = rawSrc.rawListeners(errorMonitor)[1];
        }
    });
    rawSrc.on("error", () => {
        rawSrc.removeListener(errorMonitor, nextRaw);
    });
    assert.doesNotThrow(() => rawSrc.emit("error", new Error("handled")));
    assert.strictEquals(rawSrc.listenerCount(errorMonitor, rawListener), 0, "raw once wrapper removal must drop the monitor");
});

test("audit wave1c r9: pipe teardown keeps remaining live destinations flowing", async () => {
    const src = new Readable({ read() {} });
    const first = new EventEmitter();
    const live = new EventEmitter();
    let received = "";
    first.writable = true;
    first.write = function write() {
        this.writable = false;
        return true;
    };
    live.write = (chunk) => {
        received += chunk;
        return true;
    };
    src.pipe(first);
    src.pipe(live);
    src.push("a");
    src.push("b");
    await new Promise((resolve) => setTimeout(resolve, 10));
    assert.strictEquals(src.isPaused(), false, "live destination must keep src flowing");
    assert.strictEquals(received, "ab", "live destination must receive every chunk");
    src.unpipe(live);
});

test("audit wave1c r10: detached pipe must not pause surviving pipes", async () => {
    const src = new Readable({ read() {} });
    const first = new EventEmitter();
    const live = new EventEmitter();
    let liveReceived = "";
    first.writable = true;
    first.write = function write() {
        src.unpipe(first);
        return false;
    };
    live.writable = true;
    live.write = (chunk) => {
        liveReceived += chunk;
        return true;
    };
    src.pipe(first);
    src.pipe(live);
    src.push("a");
    src.push("b");
    await new Promise((resolve) => setTimeout(resolve, 10));
    assert.strictEquals(src.isPaused(), false, "detached destination must not pause src");
    assert.strictEquals(liveReceived, "ab", "surviving destination must receive every chunk");
    src.unpipe(live);
});

test("audit wave1c r10: reentrant newListener cleanup during pipe setup leaks no listeners", () => {
    const src = new PassThrough();
    const dest = new PassThrough();
    let triggered = false;
    src.on("newListener", (event) => {
        if (event !== "data" || triggered) return;
        triggered = true;
        src.once("error", () => {});
        src.emit("error", new Error("reentrant-setup"));
    });
    src.pipe(dest);
    assert.strictEquals(triggered, true);
    for (const event of ["data", "end", "close", "drain", "error"]) {
        assert.strictEquals(src.listenerCount(event), 0, `src leaked ${event} listener`);
        assert.strictEquals(dest.listenerCount(event), 0, `dest leaked ${event} listener`);
    }
});

test("audit wave1c r10: error JSON byte budget ignores overridden String.prototype.charCodeAt", () => {
    const err = new VaelError("x");
    for (let i = 0; i < 30; i += 1) err["p" + i] = "é".repeat(4096);
    const originalCharCodeAt = String.prototype.charCodeAt;
    try {
        String.prototype.charCodeAt = () => 65;
        const bytes = new TextEncoder().encode(JSON.stringify(err.toJSON())).length;
        assert.ok(bytes <= 65536, `overridden charCodeAt toJSON was ${bytes} bytes`);
    } finally {
        String.prototype.charCodeAt = originalCharCodeAt;
    }
});
