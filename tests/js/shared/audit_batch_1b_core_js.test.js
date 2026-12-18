import test from "vael:test";
import assert, { AssertionError } from "vael:assert";
import {
    CancelledError,
    Panic,
    TaggedError,
    TimeoutError,
    UnhandledError,
    VaelError,
    causeChain,
    findCause,
    formatError,
    hasCode,
    isTaggedError,
    matchError,
} from "vael:error";
import * as results from "vael:results";
import {
    Fail,
    Ok,
    ResultError,
    all,
    allSettled,
    allSync,
    fail,
    failFrom,
    fromNullable,
    fromPredicate,
    gen,
    isFail,
    isOk,
    match,
    ok,
    partition,
    step,
    tryCatch,
    tryCatchSync,
} from "vael:results";
import {
    CancellationSignal,
    CancellationSource,
    ConcurrencyError,
    Latch,
    Queue,
    Scope,
    Semaphore,
    all as concAll,
    map,
    race,
    sleep,
    timeout,
} from "vael:concurrency";
import {
    Bulkhead,
    CircuitBreaker,
    Delay,
    ManualClock,
    Pipeline,
    Policy,
    RateLimiter,
    ResilienceError,
    retry,
    retrySync,
} from "vael:resilience";
import { retryAfter, retryStatus } from "vael:resilience/http";
import { v4, v7 } from "vael:uuid";

function withTimeout(promise, ms, label) {
    let timer;
    return Promise.race([
        promise,
        new Promise((_, reject) => {
            timer = setTimeout(() => reject(new Error(`timeout: ${label}`)), ms);
        }),
    ]).finally(() => {
        if (timer !== undefined) clearTimeout(timer);
    });
}

test("audit 1b results: defect normalization, callbacks, gen unwind, step, and ResultError branding", async () => {
    class BadMessageError extends Error {
        get message() {
            throw new Error("message-getter-boom");
        }
    }
    const messageDefect = assert.throws(
        () =>
            ok(1).map(() => {
                throw new BadMessageError();
            }),
        Panic,
    );
    assert.strictEquals(messageDefect.cause instanceof BadMessageError, true);

    const revocable = Proxy.revocable({}, {});
    revocable.revoke();
    assert.throws(
        () =>
            ok(1).map(() => {
                throw revocable.proxy;
            }),
        Panic,
    );

    assert.throws(
        () =>
            fromNullable(null, () => {
                throw new Error("onNull-boom");
            }),
        Panic,
    );
    assert.throws(
        () =>
            fromPredicate(1, () => {
                throw new Error("predicate-boom");
            }, () => "x"),
        Panic,
    );
    assert.throws(
        () =>
            fromPredicate(1, () => false, () => {
                throw new Error("onFalse-boom");
            }),
        Panic,
    );

    const throwingThen = {
        get then() {
            throw new Error("then-getter-boom");
        },
    };
    const thenPanic = assert.throws(() => tryCatchSync(() => throwingThen), Panic);
    assert.ok(thenPanic.message.includes("then accessor threw"));

    const cached = ok(7);
    assert.strictEquals(cached.tuple, cached.tuple);
    const failedCached = fail("e");
    assert.strictEquals(failedCached.tuple, failedCached.tuple);

    let syncDisposed = false;
    const syncFinally = gen(function* ($) {
        using _res = {
            [Symbol.dispose]() {
                syncDisposed = true;
            },
        };
        try {
            yield* $(fail("finally-fail"));
            return ok(1);
        } finally {
            yield "yield-in-finally";
        }
    });
    assert.strictEquals(isFail(syncFinally), true);
    assert.strictEquals(syncFinally.error, "finally-fail");
    assert.strictEquals(syncDisposed, true);

    let asyncDisposed = false;
    const asyncFinally = await gen(async function* ($) {
        await using _res = {
            async [Symbol.asyncDispose]() {
                await Promise.resolve();
                asyncDisposed = true;
            },
        };
        try {
            yield* $(Promise.resolve(fail("async-finally-fail")));
            return ok(1);
        } finally {
            yield "async-yield-in-finally";
        }
    });
    assert.strictEquals(isFail(asyncFinally), true);
    assert.strictEquals(asyncFinally.error, "async-finally-fail");
    assert.strictEquals(asyncDisposed, true);

    const syncAsyncStep = assert.throws(
        () =>
            gen(function* ($) {
                yield* $(Promise.resolve(ok(1)));
                return ok(2);
            }),
        Panic,
    );
    assert.ok(syncAsyncStep.message.includes("async function*"));

    const resultError = assert.throws(() => fail("plain").value, ResultError);
    assert.strictEquals(isTaggedError(resultError), true);
    assert.strictEquals(resultError._tag, "ResultError");
    assert.strictEquals(resultError.code, "VAEL_RESULTS_FAILED");
    assert.strictEquals(
        matchError(resultError, { ResultError: (e) => e.code }),
        "VAEL_RESULTS_FAILED",
    );
    assert.strictEquals(
        assert.throws(() => fail("plain").valueOrThrow("custom"), ResultError).message,
        "custom",
    );

    const unwrapped = assert.throws(() => fail(new Error("boom")).value, Error);
    assert.ok(unwrapped.message.includes("boom"));
    const failJson = fail(new Error("boom")).toJSON();
    assert.strictEquals(typeof failJson.error, "string");
    assert.ok(failJson.error.includes("boom"));
});

test("audit 1b results: handler reads, __proto__ records, single thenable assimilation, iterators, and signal injection", async () => {
    let okReads = 0;
    let failReads = 0;
    const handlers = {
        get ok() {
            okReads += 1;
            return (value) => `ok:${value}`;
        },
        get fail() {
            failReads += 1;
            return (error) => `fail:${error}`;
        },
    };
    assert.strictEquals(match(ok(5), handlers), "ok:5");
    assert.strictEquals(okReads, 1);
    assert.strictEquals(failReads, 1);

    const protoRecord = { a: ok(1) };
    Object.defineProperty(protoRecord, "__proto__", {
        value: ok(2),
        enumerable: true,
        configurable: true,
        writable: true,
    });
    const protoSync = allSync(protoRecord).value;
    assert.strictEquals(Object.prototype.hasOwnProperty.call(protoSync, "__proto__"), true);
    assert.strictEquals(protoSync.a, 1);
    assert.strictEquals(Object.getOwnPropertyDescriptor(protoSync, "__proto__").value, 2);

    const asyncProtoRecord = {
        a: async () => ok(1),
    };
    Object.defineProperty(asyncProtoRecord, "__proto__", {
        value: async () => ok(2),
        enumerable: true,
        configurable: true,
        writable: true,
    });
    const protoAsync = (await all(asyncProtoRecord)).value;
    assert.strictEquals(Object.prototype.hasOwnProperty.call(protoAsync, "__proto__"), true);
    assert.strictEquals(protoAsync.a, 1);
    assert.strictEquals(Object.getOwnPropertyDescriptor(protoAsync, "__proto__").value, 2);

    let thenCalls = 0;
    const countingThenable = {
        then(resolve) {
            thenCalls += 1;
            resolve(ok(42));
        },
    };
    const thenResult = await all([countingThenable]);
    assert.strictEquals(thenResult.value[0], 42);
    assert.strictEquals(thenCalls, 1);

    function* throwingIterator() {
        yield Promise.reject(new Error("iter-pre-reject"));
        throw new Error("iterator-blew-up");
    }
    await assert.rejects(() => all(throwingIterator()), /iterator-blew-up/);
    await assert.rejects(() => allSettled(throwingIterator()), /iterator-blew-up/);
    await assert.rejects(() => partition(throwingIterator()), /iterator-blew-up/);

    const controller = new AbortController();
    const signalResult = await tryCatch(
        async (signal) => (signal === controller.signal ? 55 : 0),
        { signal: controller.signal },
    );
    assert.strictEquals(signalResult.ok, true);
    assert.strictEquals(signalResult.value, 55);
    const mappedSignalResult = await tryCatch(
        async (signal) => {
            if (signal !== controller.signal) throw new Error("no-signal");
            throw "raw";
        },
        (thrown) => `mapped:${String(thrown)}`,
        { signal: controller.signal },
    );
    assert.strictEquals(isFail(mappedSignalResult), true);
    assert.strictEquals(mappedSignalResult.error, "mapped:raw");
});

test("audit 1b error: hostile values, structural errors, labels, redaction, and frozen descriptors", () => {
    const getterCause = {};
    Object.defineProperty(getterCause, "boom", {
        enumerable: true,
        configurable: true,
        get() {
            throw new Error("getter-boom");
        },
    });
    const getterError = new VaelError("g", { cause: getterCause });
    assert.doesNotThrow(() => getterError.toJSON());
    assert.strictEquals(getterError.toJSON().cause.boom, "[Throws]");

    const revoked = Proxy.revocable({}, {});
    revoked.revoke();
    const revokedError = new VaelError("revoked", { cause: revoked.proxy });
    assert.doesNotThrow(() => revokedError.toJSON());
    assert.equals(revokedError.toJSON().cause, "[Unserializable]");
    assert.doesNotThrow(() => causeChain(revoked.proxy));
    assert.doesNotThrow(() => formatError(revoked.proxy));
    assert.strictEquals(findCause(revoked.proxy, Error), undefined);
    assert.doesNotThrow(() => new UnhandledError(revoked.proxy));
    assert.doesNotThrow(() => new Panic("p", { cause: revoked.proxy }));

    const hostile = new Proxy(
        {},
        {
            getPrototypeOf() {
                throw new Error("trap-getPrototypeOf");
            },
            get() {
                throw new Error("trap-get");
            },
            ownKeys() {
                throw new Error("trap-ownKeys");
            },
        },
    );
    assert.doesNotThrow(() => causeChain(hostile));
    assert.doesNotThrow(() => formatError(hostile));
    assert.strictEquals(findCause(hostile, Error), undefined);
    assert.doesNotThrow(() => new UnhandledError(hostile));
    assert.doesNotThrow(() => new VaelError("x", { cause: hostile }));
    assert.doesNotThrow(() => new Panic("x", { cause: hostile }));

    class PlainClass {}
    assert.strictEquals(findCause(new VaelError("x"), PlainClass), undefined);
    assert.strictEquals(
        findCause(new VaelError("x", { cause: new RangeError("r") }), String),
        undefined,
    );

    const reason = new RangeError("underlying");
    const cancelled = new CancelledError({ reason, message: "aborted" });
    assert.strictEquals(causeChain(cancelled).includes(reason), true);
    assert.strictEquals(findCause(cancelled, RangeError), reason);
    assert.ok(formatError(cancelled).includes("Reason:"));
    assert.ok(formatError(cancelled).includes("underlying"));

    const foreign = Object.create(null);
    Object.defineProperty(foreign, "name", { value: "ForeignError" });
    Object.defineProperty(foreign, "message", { value: "foreign boom" });
    Object.defineProperty(foreign, "stack", {
        value: "ForeignError: foreign boom\n    at x",
    });
    assert.strictEquals(new UnhandledError(foreign).message, "foreign boom");
    assert.ok(new VaelError("outer", { cause: foreign }).stack.includes("foreign boom"));

    const panic = new Panic("defect");
    assert.strictEquals(panic instanceof VaelError, true);
    assert.strictEquals(isTaggedError(panic), false);
    const wrappedPanic = new VaelError("wrapper", { cause: panic });
    assert.strictEquals(findCause(wrappedPanic, VaelError), wrappedPanic);
    assert.strictEquals(findCause(panic, VaelError), panic);

    const withSuppressed = new Panic("out", {
        cause: new Error("root-cause"),
        suppressed: new Error("cleanup-cause"),
    });
    const suppressedText = formatError(withSuppressed);
    assert.ok(suppressedText.includes("Suppressed:"));
    assert.ok(suppressedText.includes("cleanup-cause"));

    const withHelp = new VaelError("bad", {
        code: "E_BAD",
        helpUrl: "https://example.test/help",
        cause: new Error("inner"),
    });
    assert.ok(formatError(withHelp).includes("Help: https://example.test/help"));
    assert.strictEquals(
        formatError(withHelp, { includeCauseData: false }).includes("inner"),
        false,
    );

    const secret = new VaelError("auth", {
        cause: {
            password: "hunter2",
            headers: { authorization: "Bearer SECRET" },
            safe: "visible",
        },
    });
    const secretJson = JSON.stringify(secret.toJSON());
    assert.strictEquals(secretJson.includes("hunter2"), false);
    assert.strictEquals(secretJson.includes("SECRET"), false);
    assert.ok(secretJson.includes("[REDACTED]"));
    assert.ok(secretJson.includes("visible"));
    const secretText = formatError(secret);
    assert.strictEquals(secretText.includes("hunter2"), false);
    assert.strictEquals(secretText.includes("SECRET"), false);

    assert.strictEquals(Object.isFrozen(VaelError.prototype), true);
    assert.strictEquals(Object.isFrozen(Panic.prototype), true);
    assert.strictEquals(Object.isFrozen(UnhandledError.prototype), true);
    assert.strictEquals(Object.isFrozen(TimeoutError.prototype), true);
    assert.strictEquals(Object.isFrozen(CancelledError.prototype), true);
    const FrozenTagBase = TaggedError("FrozenTag");
    assert.strictEquals(Object.isFrozen(FrozenTagBase.prototype), true);
    class FrozenTag extends FrozenTagBase {}
    const frozen = new FrozenTag({ message: "m" });
    const detachedIs = FrozenTag.is;
    assert.strictEquals(detachedIs(frozen), true);
    assert.strictEquals([frozen].filter(FrozenTag.is).length, 1);

    const taggedErr = new FrozenTag({ message: "m" });
    assert.strictEquals(Object.getOwnPropertyDescriptor(taggedErr, "code").configurable, false);
    assert.strictEquals(Object.getOwnPropertyDescriptor(taggedErr, "name").configurable, false);
    const timeoutErr = new TimeoutError({ timeoutMs: 5 });
    assert.strictEquals(
        Object.getOwnPropertyDescriptor(timeoutErr, "timeoutMs").configurable,
        false,
    );
    const cancelErr = new CancelledError({ reason: "r" });
    assert.strictEquals(Object.getOwnPropertyDescriptor(cancelErr, "reason").configurable, false);

    const originalBoolean = globalThis.Boolean;
    try {
        globalThis.Boolean = () => true;
        const noStack = formatError(new VaelError("x", { cause: new Error("c") }), {
            includeStack: false,
        });
        assert.strictEquals(noStack.includes("    at "), false);
    } finally {
        globalThis.Boolean = originalBoolean;
    }

    const filtered = [taggedErr, new Error("plain")].filter(isTaggedError);
    assert.strictEquals(filtered.length, 1);
    assert.strictEquals(isTaggedError(null, 123), false);
    assert.strictEquals(hasCode(null, 123), false);
    assert.equals(causeChain(null, -1), []);

    class ClobberErr extends TaggedError("ClobberErr") {}
    const clobber = new ClobberErr({
        toString: "bad-toString",
        toJSON: "bad-toJSON",
        constructor: "bad-constructor",
        then: "bad-then",
    });
    assert.strictEquals(typeof String(clobber), "string");
    assert.strictEquals(String(clobber).includes("bad-toString"), false);
    const clobberJson = JSON.stringify(clobber);
    assert.strictEquals(clobberJson.includes("bad-toJSON"), false);
    assert.ok(clobberJson.includes("ClobberErr"));
    assert.strictEquals(clobber.constructor === "bad-constructor", false);
    assert.strictEquals("then" in clobber, false);

    class DupErr extends TaggedError("DupErr") {}
    const dup = new DupErr();
    assert.strictEquals(dup.message, "DupErr");
    assert.strictEquals(dup.toString(), "DupErr");
    assert.strictEquals(formatError(dup).includes("DupErr: DupErr"), false);
    const unhandledDup = formatError(new UnhandledError("raw string"));
    assert.strictEquals(unhandledDup.split("raw string").length - 1, 1);

    const shaped = new VaelError("shapes", {
        cause: {
            date: new Date(0),
            map: new Map([["k", 1]]),
            set: new Set([1, 2]),
            regexp: /abc/i,
            bytes: new Uint8Array([1, 2]),
        },
    }).toJSON().cause;
    assert.strictEquals(shaped.date, "1970-01-01T00:00:00.000Z");
    assert.strictEquals(Array.isArray(shaped.map["[Map]"]), true);
    assert.strictEquals(shaped.map.size, 1);
    assert.strictEquals(shaped.set.size, 2);
    assert.strictEquals(shaped.regexp, "/abc/i");
    assert.strictEquals(shaped.bytes.length, 2);
});

test("audit 1b assert: collections scaling, diagnostics, errors, brands, snapshots, and AssertionError shapes", () => {
    const mapA = new Map();
    const mapB = new Map();
    for (let i = 0; i < 300; i += 1) {
        mapA.set({ k: i }, i);
        mapB.set({ k: 299 - i }, 299 - i);
    }
    const started = Date.now();
    assert.doesNotThrow(() => assert.equals(mapA, mapB));
    assert.ok(Date.now() - started < 3000, "object-key Map comparison too slow");
    assert.doesNotThrow(() =>
        assert.equals(
            new Map(Array.from({ length: 2000 }, (_, i) => [String(i), i])),
            new Map(Array.from({ length: 2000 }, (_, i) => [String(i), i])),
        ),
    );
    assert.doesNotThrow(() =>
        assert.equals(new Set(Array.from({ length: 2000 }, (_, i) => i)), new Set(Array.from({ length: 2000 }, (_, i) => i))),
    );

    const extraArray = [1, 2];
    extraArray.extra = "yes";
    const arrayErr = assert.throws(() => assert.equals(extraArray, [1, 2]), AssertionError);
    assert.ok(arrayErr.message.includes("extra"));
    assert.ok(arrayErr.message.includes('"yes"') || arrayErr.message.includes("yes"));

    const extraTyped = new Uint8Array([1, 2]);
    extraTyped.extra = 1;
    const typedErr = assert.throws(
        () => assert.equals(extraTyped, new Uint8Array([1, 2])),
        AssertionError,
    );
    assert.ok(typedErr.message.includes("extra"));

    const keyCountErr = assert.throws(
        () => assert.equals({ a: 1, b: 2 }, { a: 1 }),
        AssertionError,
    );
    assert.ok(keyCountErr.message.includes("actual has 2, expected has 1"));
    assert.ok(keyCountErr.message.includes("b"));

    const symErr = assert.throws(
        () => assert.equals({ [Symbol("k")]: 1 }, { [Symbol("k")]: 1 }),
        AssertionError,
    );
    assert.ok(symErr.message.includes("#1"));

    const bigObjA = {};
    const bigObjB = {};
    for (let i = 0; i < 60; i += 1) {
        bigObjA[`k${i}`] = i;
        if (i < 59) bigObjB[`k${i}`] = i;
    }
    const bigErr = assert.throws(() => assert.equals(bigObjA, bigObjB), AssertionError);
    assert.ok(bigErr.message.includes("10 more properties"));

    assert.throws(
        () => assert.equals(new Error("m", { cause: 1 }), new Error("m", { cause: 2 })),
        AssertionError,
    );
    assert.throws(
        () => assert.equals(new AggregateError([1], "m"), new AggregateError([2], "m")),
        AssertionError,
    );

    const assertionError = new AssertionError("branded");
    assert.strictEquals(isTaggedError(assertionError), true);
    assert.strictEquals(assertionError._tag, "AssertionError");
    assert.strictEquals(assertionError.code, "VAEL_ASSERT");
    const nodeShape = new AssertionError({ message: "node", operator: "x", actual: 1 });
    assert.strictEquals(nodeShape.message, "node");
    assert.strictEquals(nodeShape.operator, "x");
    assert.strictEquals(nodeShape.actual, 1);
    const nonObjectOptions = new AssertionError("x", 5);
    assert.strictEquals(nonObjectOptions.operator, "assert");
    const emptyOperator = new AssertionError("x", { operator: "" });
    assert.strictEquals(emptyOperator.operator, "");

    let gets = 0;
    const getterActual = {
        get x() {
            gets += 1;
            return 1;
        },
        z: 2,
    };
    assert.throws(() => assert.equals(getterActual, { x: 2, z: 2 }), AssertionError);
    assert.strictEquals(gets, 1);

    let strictGets = 0;
    const strictA = {
        get a() {
            strictGets += 1;
            return 1;
        },
    };
    const strictB = {
        get a() {
            strictGets += 1;
            return 2;
        },
    };
    assert.throws(() => assert.strictEquals(strictA, strictB), AssertionError);
    assert.strictEquals(strictGets, 0);

    assert.doesNotThrow(() =>
        assert.equals(Object.create(Number.prototype), Object.create(Number.prototype)),
    );
    assert.doesNotThrow(() =>
        assert.equals(Object.create(Map.prototype), Object.create(Map.prototype)),
    );
    assert.doesNotThrow(() =>
        assert.equals(Object.create(Date.prototype), Object.create(Date.prototype)),
    );

    const expectedStringErr = assert.throws(
        () => assert.throws(() => {
            throw new Error("x");
        }, "should throw"),
        TypeError,
    );
    assert.ok(expectedStringErr.message.includes("third argument"));
    const predicateErr = assert.throws(
        () => assert.throws(() => {
            throw new Error("x");
        }, (e) => e.message === "x"),
        TypeError,
    );
    assert.ok(predicateErr.message.includes("validator"));

    const longMessage = new Error("x".repeat(20000) + "truncated");
    const matched = assert.throws(() => {
        throw longMessage;
    }, /truncated/);
    assert.strictEquals(matched, longMessage);
});

test("audit 1b concurrency: waiter bounds/timeouts, queue identity and fail/close, Scope.use, hostile signals, AbortSignal fidelity, lazy map, and disposal", async () => {
    const hostileSignal = {
        aborted: false,
        reason: undefined,
        addEventListener() {
            throw new Error("hostile-addEventListener");
        },
        removeEventListener() {},
    };

    const sem = new Semaphore(1, { maxWaiters: 1 });
    const held = sem.tryAcquire();
    const waiter1 = sem.acquire();
    const overLimit = await assert.rejects(
        () => sem.acquire(),
        ConcurrencyError,
    );
    assert.strictEquals(overLimit.code, "VAEL_CONCURRENCY_TOO_MANY_WAITERS");
    held.release();
    await waiter1;

    const hostileSem = new Semaphore(1);
    const hostileHeld = hostileSem.tryAcquire();
    await assert.rejects(() => hostileSem.acquire({ signal: hostileSignal }));
    assert.strictEquals(hostileSem.waiting, 0);
    hostileHeld.release();
    assert.strictEquals(hostileSem.available, 1);

    const timeoutSem = new Semaphore(1);
    const timeoutHeld = timeoutSem.tryAcquire();
    await assert.rejects(
        () => timeoutSem.acquire({ timeoutMs: 5 }),
        TimeoutError,
    );
    assert.strictEquals(timeoutSem.waiting, 0);
    timeoutHeld.release();

    const latch = new Latch({ maxWaiters: 1 });
    const latchWaiter = latch.wait();
    const latchOver = await assert.rejects(() => latch.wait(), ConcurrencyError);
    assert.strictEquals(latchOver.code, "VAEL_CONCURRENCY_TOO_MANY_WAITERS");
    await assert.rejects(() => latch.wait({ signal: hostileSignal }));
    latch.open();
    await latchWaiter;

    const q = new Queue({ capacity: 1 });
    const promisePayload = Promise.resolve(42);
    q.tryPush(promisePayload);
    const takenByIdentity = q.tryTake();
    assert.strictEquals(takenByIdentity.ok, true);
    assert.strictEquals(takenByIdentity.value, promisePayload);

    const poisonOriginal = Object.prototype.then;
    const poisonObj = { marker: "kept" };
    try {
        Object.defineProperty(Object.prototype, "then", {
            configurable: true,
            writable: true,
            value() {
                return undefined;
            },
        });
        q.tryPush(poisonObj);
        const poisonedTake = q.tryTake();
        assert.strictEquals(poisonedTake.value, poisonObj);
        const nullProtoPayload = Object.create(null);
        nullProtoPayload.marker = "null-proto";
        q.tryPush(nullProtoPayload);
        const nullProtoTaken = await q.take();
        assert.strictEquals(nullProtoTaken, nullProtoPayload);
    } finally {
        if (poisonOriginal === undefined) delete Object.prototype.then;
        else Object.prototype.then = poisonOriginal;
    }

    const hostileQueue = new Queue({ capacity: 1 });
    await hostileQueue.push(1);
    await assert.rejects(() => hostileQueue.push(2, { signal: hostileSignal }));
    assert.strictEquals(hostileQueue.size, 1);
    hostileQueue.tryTake();
    const hostileTake = hostileQueue.take.bind(hostileQueue);
    await assert.rejects(() => hostileTake({ signal: hostileSignal }));
    assert.strictEquals(hostileQueue.size, 0);

    const lateQueue = new Queue();
    lateQueue.tryPush("first");
    lateQueue.close();
    const lateBoom = new Error("late-fail");
    lateQueue.fail(lateBoom);
    assert.strictEquals(await lateQueue.take(), "first");
    const lateErr = await assert.rejects(() => lateQueue.take(), Error);
    assert.strictEquals(lateErr, lateBoom);

    let disposeReads = 0;
    let disposed = false;
    const scope = new Scope();
    scope.use({
        get [Symbol.dispose]() {
            disposeReads += 1;
            return () => {
                disposed = true;
            };
        },
    });
    assert.strictEquals(disposeReads, 1);
    await scope.close();
    assert.strictEquals(disposeReads, 1);
    assert.strictEquals(disposed, true);

    let parentAdds = 0;
    let parentRemoves = 0;
    const parentSignal = {
        aborted: false,
        reason: undefined,
        addEventListener() {
            parentAdds += 1;
        },
        removeEventListener() {
            parentRemoves += 1;
        },
    };
    const anySignal = CancellationSignal.any([parentSignal]);
    assert.strictEquals(parentAdds, 1);
    assert.strictEquals(typeof anySignal.dispose, "function");
    anySignal.dispose();
    assert.strictEquals(anySignal.aborted, true);
    assert.strictEquals(parentRemoves, 1);

    const timeoutSignal = CancellationSignal.timeout(60000);
    assert.strictEquals(typeof timeoutSignal.dispose, "function");
    let timeoutSignalCancelled = false;
    timeoutSignal.onCancel(() => {
        timeoutSignalCancelled = true;
    });
    timeoutSignal.dispose();
    assert.strictEquals(timeoutSignal.aborted, true);
    assert.strictEquals(timeoutSignalCancelled, true);

    const eventSource = new CancellationSource();
    let eventArg = null;
    let handleEventThis = null;
    const handleObj = {
        handleEvent(ev) {
            handleEventThis = this;
            void ev;
        },
    };
    eventSource.signal.addEventListener("abort", (ev) => {
        eventArg = ev;
    });
    eventSource.signal.addEventListener("abort", handleObj);
    eventSource.cancel("evt");
    assert.strictEquals(eventArg.type, "abort");
    assert.strictEquals(eventArg.target, eventSource.signal);
    assert.strictEquals(handleEventThis, handleObj);

    const removeSource = new CancellationSource();
    let victimRan = false;
    const victim = () => {
        victimRan = true;
    };
    removeSource.signal.addEventListener("abort", () => {
        removeSource.signal.removeEventListener("abort", victim);
    });
    removeSource.signal.addEventListener("abort", victim);
    removeSource.cancel();
    assert.strictEquals(victimRan, false);

    let pulls = 0;
    function* infiniteItems() {
        for (let i = 0; i < 100000; i += 1) {
            pulls += 1;
            yield i;
        }
    }
    await assert.rejects(
        () =>
            map(
                infiniteItems(),
                async (n) => {
                    if (n === 2) throw new Error("map-stop");
                    await Promise.resolve();
                    return n;
                },
                { concurrency: 1, awaitLosers: false },
            ),
        /map-stop/,
    );
    assert.ok(pulls < 10, `map consumed ${pulls} items before failing`);

    const raced = await withTimeout(
        race(
            [
                async () => new Promise(() => {}),
                async () => "winner",
            ],
            { awaitLosers: false },
        ),
        200,
        "race non-cooperative loser",
    );
    assert.strictEquals(raced, "winner");

    const fastAll = await withTimeout(
        concAll(
            [
                async () => {
                    throw new RangeError("all-stop");
                },
                async () => new Promise(() => {}),
            ],
            { awaitLosers: false },
        ).then(
            () => null,
            (err) => err,
        ),
        200,
        "all non-cooperative sibling",
    );
    assert.strictEquals(fastAll instanceof RangeError, true);

    const concurrencyError = new ConcurrencyError("VAEL_CONCURRENCY_CLOSED", "closed");
    assert.strictEquals(isTaggedError(concurrencyError), true);
    assert.strictEquals(concurrencyError._tag, "ConcurrencyError");
});

test("audit 1b resilience: bounds, server hints, probe classification, sync timeout, and tagged errors", async () => {
    const tooManyHedges = assert.throws(
        () => Policy.hedge({ maxHedges: 64, delayMs: 1 }),
        ResilienceError,
    );
    assert.strictEquals(tooManyHedges.code, "VAEL_RESILIENCE_INVALID_POLICY");
    assert.doesNotThrow(() => Policy.hedge({ maxHedges: 2, delayMs: 1 }));
    assert.doesNotThrow(() => Policy.hedge({ maxAttempts: 2, delayMs: 1 }));

    const hugeRetryAfter = retryAfter("999999999999999");
    assert.strictEquals(hugeRetryAfter, null);
    const cappedRetryAfter = retryAfter("9999999999");
    assert.strictEquals(cappedRetryAfter, 2147483647);
    assert.strictEquals(retryAfter("1".repeat(100)), null);
    assert.strictEquals(retryAfter("120"), 120000);
    assert.strictEquals(retryStatus(501), true);
    assert.strictEquals(retryStatus(501, { includeServerError: "transient" }), false);
    assert.strictEquals(retryStatus(502, { includeServerError: "transient" }), true);
    assert.strictEquals(retryStatus(505, { includeServerError: "transient" }), false);

    assert.throws(() => Delay.fixed(3_000_000_000), ResilienceError);
    assert.throws(() => Policy.hedge({ maxHedges: 2, delayMs: 3_000_000_000 }), ResilienceError);
    assert.throws(
        () => Policy.retry({ maxAttempts: 2, delay: Delay.fixed(1), maxRetryAfterMs: 3_000_000_000 }),
        ResilienceError,
    );

    const originalGetUTCFullYear = Date.prototype.getUTCFullYear;
    try {
        Date.prototype.getUTCFullYear = () => {
            throw new Error("patched-date");
        };
        const baseMs = 0;
        assert.strictEquals(
            retryAfter("Thu, 01 Jan 1970 00:00:10 GMT", { nowMs: baseMs }),
            10000,
        );
    } finally {
        Date.prototype.getUTCFullYear = originalGetUTCFullYear;
    }

    const breakClock = new ManualClock(0);
    const breaker = new CircuitBreaker({
        threshold: 1,
        breakForMs: Delay.exponential({ baseMs: 100, maxMs: 400 }),
        maxBreakForMs: 300,
        clock: breakClock,
    });
    assert.strictEquals(breaker.executeSync(() => fail("e")).kind, "failure");
    assert.strictEquals(breaker.state, "open");
    breakClock.advance(99);
    assert.strictEquals(breaker.executeSync(() => ok(1)).kind, "rejected");
    breakClock.advance(1);
    assert.strictEquals(breaker.executeSync(() => fail("probe")).kind, "failure");
    assert.strictEquals(breaker.state, "open");
    breakClock.advance(199);
    assert.strictEquals(breaker.executeSync(() => ok(1)).kind, "rejected");
    breakClock.advance(1);
    assert.strictEquals(breaker.executeSync(() => ok("recovered")).kind, "success");

    const probeClock = new ManualClock(0);
    const probeBreaker = new CircuitBreaker({
        threshold: 1,
        breakForMs: 10,
        clock: probeClock,
    });
    const probeFlags = [];
    const probePipe = new Pipeline([Policy.breaker(probeBreaker)]);
    const classifyProbe = (item, ctx) => {
        probeFlags.push(ctx ? ctx.probe : "missing");
        return "handled";
    };
    await probePipe.execute(async () => fail("trip"), { classify: classifyProbe });
    probeClock.advance(10);
    await probePipe.execute(async () => fail("probe-fail"), { classify: classifyProbe });
    assert.equals(probeFlags, [false, true]);

    const limiter = RateLimiter.tokenBucket({
        capacity: 2,
        refill: 0,
        intervalMs: 1000,
        clock: new ManualClock(0),
    });
    const costPipe = new Pipeline([Policy.rateLimit(limiter, { cost: 2 })]);
    assert.strictEquals((await costPipe.execute(async () => ok(1))).kind, "success");
    assert.strictEquals((await costPipe.execute(async () => ok(2))).kind, "rejected");

    const delayClock = new ManualClock(0);
    const delayLimiter = RateLimiter.tokenBucket({
        capacity: 1,
        refill: 1,
        intervalMs: 10,
        clock: delayClock,
    });
    const delayPipe = new Pipeline([
        Policy.rateLimit(delayLimiter, { mode: "delay" }),
    ]);
    const delayOptions = {
        sleeper: async (ms) => {
            delayClock.advance(ms);
        },
    };
    assert.strictEquals((await delayPipe.execute(async () => ok("a"), delayOptions)).kind, "success");
    assert.strictEquals((await delayPipe.execute(async () => ok("b"), delayOptions)).kind, "success");

    const retryDelays = [];
    await retry(async () => fail("retryable"), {
        maxAttempts: 2,
        delay: Delay.fixed(0),
        retryAfterMs: () => 50,
        onRetry: (_attempt, ms) => retryDelays.push(ms),
        sleeper: async () => {},
    });
    assert.equals(retryDelays, [50]);
    const cappedRetryDelays = [];
    retrySync(() => fail("retryable"), {
        maxAttempts: 2,
        delay: Delay.fixed(0),
        retryAfterMs: () => 500,
        maxRetryAfterMs: 20,
        sleeper: () => {},
        onRetry: (_attempt, ms) => cappedRetryDelays.push(ms),
    });
    assert.equals(cappedRetryDelays, [20]);

    const syncTimeoutClock = new ManualClock(0);
    const syncTimeoutPipe = new Pipeline([Policy.timeout(10)]);
    const lateOk = syncTimeoutPipe.executeSync(
        () => {
            syncTimeoutClock.advance(20);
            return ok("late-success");
        },
        { clock: syncTimeoutClock },
    );
    assert.strictEquals(lateOk.kind, "timed_out");
    const lateFail = syncTimeoutPipe.executeSync(
        () => {
            syncTimeoutClock.advance(20);
            return fail("late-fail");
        },
        { clock: syncTimeoutClock },
    );
    assert.strictEquals(lateFail.kind, "timed_out");

    const bulkhead = new Bulkhead({ maxInFlight: 1, maxQueue: 1 });
    assert.strictEquals(bulkhead.available, 1);
    assert.strictEquals(await bulkhead.withPermit(async () => "with-permit"), "with-permit");
    assert.strictEquals(bulkhead.inFlight, 0);
    void allSync;

    const resilienceError = new ResilienceError("VAEL_RESILIENCE_REJECTED", "rejected", {
        reason: "bulkhead_full",
    });
    assert.strictEquals(isTaggedError(resilienceError), true);
    assert.strictEquals(resilienceError._tag, "ResilienceError");

    let lateObserved = false;
    const timeoutPipe = new Pipeline([Policy.timeout(5)]);
    const timedOut = await timeoutPipe.execute(
        () =>
            new Promise((_, reject) => {
                setTimeout(() => {
                    lateObserved = true;
                    reject(new Error("late-reject"));
                }, 20);
            }),
    );
    assert.strictEquals(timedOut.kind, "timed_out");
    await sleep(35);
    assert.strictEquals(lateObserved, true);
});

test("audit 1b uuid: v7 stays monotonic inside a millisecond and across bursts", () => {
    let previous = v7();
    for (let i = 0; i < 5000; i += 1) {
        const current = v7();
        assert.ok(current > previous, `${current} should sort after ${previous}`);
        previous = current;
    }
    const timestamp = Number.parseInt(previous.slice(0, 8) + previous.slice(9, 13), 16);
    assert.ok(timestamp > 0);
    assert.strictEquals(v4().length, 36);
});

test("audit 1b r2: redaction, Panic subclasses, findCause predicates, and container guards", () => {
    const mapError = new VaelError("auth", {
        cause: new Map([
            ["authorization", "Bearer SECRET"],
            ["password", { nested: "hidden" }],
            ["safe", "visible"],
        ]),
    });
    const mapJson = JSON.stringify(mapError.toJSON());
    assert.strictEquals(mapJson.includes("SECRET"), false);
    assert.strictEquals(mapJson.includes("hidden"), false);
    assert.ok(mapJson.includes("[REDACTED]"));
    assert.ok(mapJson.includes("visible"));

    const originalRedactDefault = Object.getOwnPropertyDescriptor(
        Object.prototype,
        "redactDefault",
    );
    try {
        Object.defineProperty(Object.prototype, "redactDefault", {
            configurable: true,
            writable: true,
            value: false,
        });
        const polluted = JSON.stringify(
            new VaelError("auth", { cause: { password: "hunter2" } }).toJSON(),
        );
        assert.strictEquals(polluted.includes("hunter2"), false);
        assert.ok(polluted.includes("[REDACTED]"));
    } finally {
        if (originalRedactDefault === undefined) delete Object.prototype.redactDefault;
        else Object.defineProperty(Object.prototype, "redactDefault", originalRedactDefault);
    }

    const originalArrayToJSON = Array.prototype.toJSON;
    const originalObjectToJSON = Object.prototype.toJSON;
    try {
        Object.defineProperty(Array.prototype, "toJSON", {
            configurable: true,
            writable: true,
            value() {
                return "POISON-ARRAY";
            },
        });
        Object.defineProperty(Object.prototype, "toJSON", {
            configurable: true,
            writable: true,
            value() {
                return "POISON-OBJECT";
            },
        });
        const guarded = JSON.stringify(
            new VaelError("x", {
                cause: new Map([["k", [1, 2]]]),
            }).toJSON(),
        );
        assert.strictEquals(guarded.includes("POISON"), false);
        assert.ok(guarded.includes("k"));
    } finally {
        if (originalArrayToJSON === undefined) delete Array.prototype.toJSON;
        else Array.prototype.toJSON = originalArrayToJSON;
        if (originalObjectToJSON === undefined) delete Object.prototype.toJSON;
        else Object.prototype.toJSON = originalObjectToJSON;
    }

    const longPanic = new Panic("Z".repeat(5000));
    const panicJson = longPanic.toJSON({ maxStringLength: 8 });
    assert.ok(panicJson.message.length < 128);
    assert.strictEquals(panicJson.message.includes("Z".repeat(32)), false);

    class MyPanic extends Panic {}
    const myPanic = new MyPanic("subclass");
    assert.strictEquals(myPanic instanceof Panic, true);
    assert.strictEquals(myPanic.name, "Panic");
    assert.strictEquals(myPanic._tag, "Panic");
    assert.strictEquals(myPanic.code, "VAEL_ERROR_PANIC");

    const inner = new RangeError("inner");
    const outer = new VaelError("outer", { cause: inner });
    function ordinaryPredicate(err) {
        return err === inner;
    }
    assert.strictEquals(findCause(outer, ordinaryPredicate), inner);
});

test("audit 1b r2 assert: order-independent collection hashes, private cycle sets, and read caching", () => {
    const setA = new Set(Array.from({ length: 12 }, (_, i) => i));
    const setB = new Set(Array.from({ length: 12 }, (_, i) => 11 - i));
    const mapA = new Map(Array.from({ length: 12 }, (_, i) => [i, `v${i}`]));
    const mapB = new Map(
        Array.from({ length: 12 }, (_, i) => [11 - i, `v${11 - i}`]),
    );
    assert.doesNotThrow(() =>
        assert.equals(new Map([[setA, "set"]]), new Map([[setB, "set"]])),
    );
    assert.doesNotThrow(() =>
        assert.equals(new Set([setA]), new Set([setB])),
    );
    assert.doesNotThrow(() =>
        assert.equals(new Map([[mapA, "map"]]), new Map([[mapB, "map"]])),
    );
    assert.doesNotThrow(() => assert.equals(new Set([mapA]), new Set([mapB])));

    const shared = new Set([1]);
    const expectedA = new Set([1]);
    const expectedB = new Set([1]);
    assert.doesNotThrow(() =>
        assert.equals(
            { a: shared, b: shared },
            { a: expectedA, b: expectedB },
        ),
    );
    assert.strictEquals(expectedA.size, 1);
    assert.strictEquals(expectedA.has(1), true);
    assert.strictEquals(expectedA.has(expectedB), false);

    let keyGets = 0;
    function makeKey() {
        return {
            get v() {
                keyGets += 1;
                return { n: 1 };
            },
        };
    }
    const keyA = makeKey();
    const keyB = makeKey();
    assert.doesNotThrow(() =>
        assert.equals(new Map([[keyA, "value"]]), new Map([[keyB, "value"]])),
    );
    assert.strictEquals(keyGets, 2);
});

test("audit 1b r2 concurrency: waiter churn, transactional listeners, queue handoff, scope undefined, and iterator close", async () => {
    const sem = new Semaphore(1, { maxWaiters: 1 });
    const held = sem.tryAcquire();
    for (let i = 0; i < 200; i += 1) {
        const waiting = sem.acquire({ timeoutMs: 0 });
        await assert.rejects(() => waiting, TimeoutError);
    }
    assert.strictEquals(sem.waiting, 0);
    held.release();

    const syncSignal = {
        aborted: false,
        addEventListener(_type, listener) {
            listener();
        },
        removeEventListener() {},
    };
    const syncSem = new Semaphore(1);
    const syncHeld = syncSem.tryAcquire();
    await assert.rejects(() => syncSem.acquire({ signal: syncSignal }), CancelledError);
    assert.strictEquals(syncSem.waiting, 0);
    syncHeld.release();

    const throwingRemoveSignal = {
        aborted: false,
        addEventListener() {},
        removeEventListener() {
            throw new Error("remove-boom");
        },
    };
    await sleep(1, { signal: throwingRemoveSignal });

    const q = new Queue({ capacity: 1 });
    let reentrantResult = null;
    const reentrantSignal = {
        aborted: false,
        addEventListener(_type, listener) {
            this.listener = listener;
        },
        removeEventListener() {
            reentrantResult = q.tryPush(3);
        },
    };
    q.tryPush(1);
    const waitingPush = q.push(2, { signal: reentrantSignal });
    assert.strictEquals(q.tryTake().value, 1);
    await waitingPush;
    assert.strictEquals(reentrantResult, false);
    assert.strictEquals(q.size, 1);
    assert.strictEquals(q.tryTake().value, 2);

    const originalThen = Object.getOwnPropertyDescriptor(Object.prototype, "then");
    try {
        Object.defineProperty(Object.prototype, "then", {
            configurable: true,
            writable: true,
            value() {
                return undefined;
            },
        });
        const payload = { marker: "raw" };
        const eq = new Queue();
        eq.tryPush(payload);
        const envelope = await eq.takeEnvelope();
        assert.strictEquals(envelope.value, payload);
        assert.strictEquals("then" in envelope, false);
    } finally {
        if (originalThen === undefined) delete Object.prototype.then;
        else Object.defineProperty(Object.prototype, "then", originalThen);
    }

    const undefinedScope = new Scope();
    undefinedScope.spawn(async () => {
        throw undefined;
    });
    let scopeRejected = false;
    let scopeReason = "sentinel";
    try {
        await undefinedScope.close();
    } catch (err) {
        scopeRejected = true;
        scopeReason = err;
    }
    assert.strictEquals(scopeRejected, true);
    assert.strictEquals(scopeReason, undefined);

    const cleanupScope = new Scope();
    cleanupScope.defer(() => {
        throw undefined;
    });
    let cleanupRejected = false;
    let cleanupReason = "sentinel";
    try {
        await cleanupScope.close();
    } catch (err) {
        cleanupRejected = true;
        cleanupReason = err;
    }
    assert.strictEquals(cleanupRejected, true);
    assert.strictEquals(cleanupReason, undefined);

    let returnCalls = 0;
    const iterable = {
        [Symbol.iterator]() {
            let i = 0;
            return {
                next() {
                    i += 1;
                    if (i > 100) return { done: true, value: undefined };
                    return { done: false, value: i };
                },
                return() {
                    returnCalls += 1;
                    return { done: true, value: undefined };
                },
            };
        },
    };
    await assert.rejects(
        () =>
            map(
                iterable,
                async (n) => {
                    if (n === 2) throw new Error("map-stop");
                    return n;
                },
                { concurrency: 1 },
            ),
        /map-stop/,
    );
    assert.strictEquals(returnCalls, 1);
});

test("audit 1b r2 resilience: breaker staging, safe limiter, bulkhead retention, nested hedge, and RFC850 pivot", async () => {
    const mutableDelay = { kind: "fixed", ms: 100 };
    const breakClock = new ManualClock(0);
    const snapshotBreaker = new CircuitBreaker({
        threshold: 1,
        breakForMs: mutableDelay,
        clock: breakClock,
    });
    mutableDelay.ms = 1;
    snapshotBreaker.executeSync(() => fail("e"));
    assert.strictEquals(snapshotBreaker.state, "open");
    breakClock.advance(50);
    assert.strictEquals(snapshotBreaker.executeSync(() => ok(1)).kind, "rejected");
    breakClock.advance(50);
    assert.strictEquals(snapshotBreaker.executeSync(() => ok(2)).kind, "success");

    const memo = new ManualClock(0);
    const throwingClock = {
        nowMs() {
            throw new Error("clock-boom");
        },
    };
    const clockBreaker = new CircuitBreaker({
        threshold: 1,
        breakForMs: 100,
        clock: throwingClock,
    });
    assert.throws(() => clockBreaker.isolate(), Error);
    assert.strictEquals(clockBreaker.state, "closed");
    assert.throws(() => clockBreaker.executeSync(() => fail("e")), Error);
    assert.strictEquals(clockBreaker.state, "closed");

    let jitterCalls = 0;
    const jitterBreaker = new CircuitBreaker({
        threshold: 1,
        breakForMs: Delay.jitteredExponential({
            baseMs: 10,
            maxMs: 20,
            random() {
                jitterCalls += 1;
                if (jitterCalls > 1) throw new Error("jitter-boom");
                return 0.5;
            },
        }),
        clock: memo,
    });
    assert.throws(() => jitterBreaker.executeSync(() => fail("e")), Error);
    assert.strictEquals(jitterBreaker.state, "closed");

    assert.throws(
        () =>
            RateLimiter.tokenBucket({
                capacity: Number.MAX_SAFE_INTEGER + 1,
                refill: 1,
                intervalMs: 1000,
            }),
        ResilienceError,
    );
    assert.throws(
        () =>
            RateLimiter.tokenBucket({
                capacity: 2,
                refill: 1,
                intervalMs: Number.MIN_VALUE,
            }),
        ResilienceError,
    );
    const zeroRefillClock = new ManualClock(0);
    const zeroRefill = RateLimiter.tokenBucket({
        capacity: 1,
        refill: 0,
        intervalMs: 1,
        clock: zeroRefillClock,
    });
    assert.strictEquals(zeroRefill.tryAcquire(), true);
    zeroRefillClock.advance(1e9);
    assert.strictEquals(zeroRefill.tryAcquire(), false);

    const bulkhead = new Bulkhead({ maxInFlight: 1 });
    const bulkheadPipe = new Pipeline([Policy.bulkhead(bulkhead)]);
    let releaseGate;
    let startedGate;
    const gate = new Promise((resolve) => {
        releaseGate = resolve;
    });
    const started = new Promise((resolve) => {
        startedGate = resolve;
    });
    const source = new CancellationSource();
    const running = bulkheadPipe.execute(
        () => {
            startedGate();
            return gate.then(() => ok("done"));
        },
        { signal: source.signal },
    );
    await started;
    source.cancel("stop");
    const cancelled = await running;
    assert.strictEquals(cancelled.kind, "cancelled");
    assert.strictEquals(bulkhead.inFlight, 1);
    assert.strictEquals(bulkhead.tryAcquire(), null);
    releaseGate();
    await sleep(0);
    await sleep(0);
    assert.strictEquals(bulkhead.inFlight, 0);
    const recovered = bulkhead.tryAcquire();
    assert.ok(recovered !== null);
    if (recovered !== null) recovered.release();

    const nestedHedge = assert.throws(
        () =>
            new Pipeline([
                Policy.hedge({ maxHedges: 2, delayMs: 1 }),
                Policy.hedge({ maxHedges: 2, delayMs: 1 }),
            ]),
        ResilienceError,
    );
    assert.strictEquals(nestedHedge.code, "VAEL_RESILIENCE_INVALID_POLICY");

    const nowMs = Date.UTC(2026, 5, 1, 0, 0, 0);
    const future70 = retryAfter("Sunday, 06-Nov-70 08:49:37 GMT", { nowMs });
    assert.ok(future70 !== null && future70 > 0);
    const past94 = retryAfter("Sunday, 06-Nov-94 08:49:37 GMT", { nowMs });
    assert.strictEquals(past94, null);
});

test("audit 1b r3: cyclic collection hashing, Error read cache, redaction, predicates, task `this`, and iterator close", async () => {
    const cycA = { a: 1, b: 2 };
    cycA.self = cycA;
    const cycB = { b: 2, a: 1 };
    cycB.self = cycB;
    assert.doesNotThrow(() => assert.equals(new Set([cycA]), new Set([cycB])));
    assert.doesNotThrow(() =>
        assert.equals(new Map([[cycA, "v"]]), new Map([[cycB, "v"]])),
    );

    const one = {};
    one.next = one;
    const twoA = {};
    const twoB = {};
    twoA.next = twoB;
    twoB.next = twoA;
    assert.doesNotThrow(() => assert.equals(new Set([one]), new Set([twoA])));
    assert.doesNotThrow(() =>
        assert.equals(new Map([[one, 1]]), new Map([[twoA, 1]])),
    );

    let errorNameReads = 0;
    let errorMessageReads = 0;
    const statefulError = new Error();
    Object.defineProperty(statefulError, "name", {
        configurable: true,
        get() {
            errorNameReads += 1;
            return "Stateful" + errorNameReads;
        },
    });
    Object.defineProperty(statefulError, "message", {
        configurable: true,
        get() {
            errorMessageReads += 1;
            return "message" + errorMessageReads;
        },
    });
    const plainError = new Error("other");
    const errorSetErr = assert.throws(
        () => assert.equals(new Set([statefulError]), new Set([plainError])),
        AssertionError,
    );
    assert.strictEquals(errorNameReads, 1);
    assert.strictEquals(errorMessageReads, 1);
    assert.ok(errorSetErr.message.includes("Stateful1: message1"));

    assert.throws(
        () => new Panic("x").toJSON({ redact: new Array(1025).fill("secret") }),
        RangeError,
    );
    const redactedPanic = new Panic("boom", {
        cause: new Error("raw-secret"),
    }).toJSON({ redact: ["cause"] });
    assert.strictEquals(redactedPanic.cause, "[REDACTED]");
    const redactedFields = new VaelError("raw-message", {
        code: "raw-code",
        cause: "raw-cause",
    }).toJSON({ redact: ["message", "code", "cause"] });
    assert.strictEquals(redactedFields.message, "[REDACTED]");
    assert.strictEquals(redactedFields.code, "[REDACTED]");
    assert.strictEquals(redactedFields.cause, "[REDACTED]");

    const inner = new RangeError("inner");
    const outer = new VaelError("outer", { cause: inner });
    function ordinaryPredicate(err) {
        return err === inner;
    }
    ordinaryPredicate.is = (err) => err === outer;
    assert.strictEquals(findCause(outer, ordinaryPredicate), inner);

    class TaggedBase extends TaggedError("TaggedBase") {
        static tag = "TaggedChild";
    }
    const taggedChild = new TaggedBase({ message: "child" });
    assert.strictEquals(taggedChild.name, "TaggedBase");
    assert.strictEquals(taggedChild._tag, "TaggedBase");
    class TimeoutChild extends TimeoutError {
        static tag = "TimeoutChild";
    }
    const timeoutChild = new TimeoutChild({ timeoutMs: 1 });
    assert.strictEquals(timeoutChild.name, "TimeoutError");

    const makeSloppyTask = new Function(
        "ok",
        "return function (signal) { return ok(Array.isArray(this) ? 'leaked' : 'safe'); }",
    );
    const sloppyTask = makeSloppyTask(ok);
    const sloppyAll = await all([sloppyTask]);
    assert.strictEquals(sloppyAll.value[0], "safe");
    const sloppyPartition = await partition([makeSloppyTask(ok)]);
    assert.strictEquals(sloppyPartition.ok[0], "safe");
    const sloppySettled = await allSettled([makeSloppyTask(ok)]);
    assert.strictEquals(sloppySettled[0].value, "safe");

    const iterableWithThrowingReturn = {
        [Symbol.iterator]() {
            return {
                next() {
                    return {
                        done: false,
                        value: async () => {
                            throw undefined;
                        },
                    };
                },
                return() {
                    throw new Error("return-boom");
                },
            };
        },
    };
    let undefinedRejection = "sentinel";
    try {
        await concAll(iterableWithThrowingReturn, { concurrency: 1 });
    } catch (err) {
        undefinedRejection = err;
    }
    assert.strictEquals(undefinedRejection, undefined);

    const controller = new AbortController();
    let returnCalledDuringNext = false;
    let returnCalledAfterNext = false;
    let inNext = false;
    let dispatchedTask = false;
    const cancellingIterable = {
        [Symbol.iterator]() {
            return {
                next() {
                    inNext = true;
                    controller.abort("stop-in-next");
                    inNext = false;
                    return {
                        done: false,
                        value: async () => {
                            dispatchedTask = true;
                            return 1;
                        },
                    };
                },
                return() {
                    if (inNext) returnCalledDuringNext = true;
                    else returnCalledAfterNext = true;
                    return { done: true, value: undefined };
                },
            };
        },
    };
    let cancelled = false;
    try {
        await concAll(cancellingIterable, {
            signal: controller.signal,
            awaitLosers: true,
        });
    } catch (err) {
        cancelled = err instanceof CancelledError;
    }
    assert.strictEquals(cancelled, true);
    assert.strictEquals(returnCalledDuringNext, false);
    assert.strictEquals(returnCalledAfterNext, true);
    assert.strictEquals(dispatchedTask, false);

    const nanClock = { nowMs: () => NaN };
    const nanBreaker = new CircuitBreaker({
        threshold: 1,
        breakForMs: 100,
        clock: nanClock,
    });
    assert.throws(() => nanBreaker.isolate(), ResilienceError);
    assert.strictEquals(nanBreaker.state, "closed");
    assert.throws(
        () =>
            RateLimiter.tokenBucket({
                capacity: 1,
                refill: 1,
                intervalMs: 10,
                clock: nanClock,
            }),
        ResilienceError,
    );

    const januaryNow = Date.UTC(2026, 0, 1, 0, 0, 0);
    assert.strictEquals(
        retryAfter("Sunday, 06-Dec-76 08:49:37 GMT", { nowMs: januaryNow }),
        null,
    );
});

test("audit 1b r4: conservative cycle buckets, unified Error cache, AggregateError hashing, formatError redaction, abort setup, and callback ownership", async () => {
    const oneNode = {};
    oneNode.next = oneNode;
    const fiveNodes = [];
    for (let i = 0; i < 5; i += 1) fiveNodes.push({});
    for (let i = 0; i < 5; i += 1) fiveNodes[i].next = fiveNodes[(i + 1) % 5];
    const fiveNode = fiveNodes[0];
    assert.doesNotThrow(() =>
        assert.equals(new Set([oneNode]), new Set([fiveNode])),
    );
    assert.doesNotThrow(() =>
        assert.equals(new Map([[oneNode, 1]]), new Map([[fiveNode, 1]])),
    );

    let enumerableMessageReads = 0;
    const getterError = new Error("x");
    Object.defineProperty(getterError, "message", {
        enumerable: true,
        configurable: true,
        get() {
            enumerableMessageReads += 1;
            return "message" + enumerableMessageReads;
        },
    });
    assert.throws(
        () => assert.equals(new Set([getterError]), new Set([new Error("other")])),
        AssertionError,
    );
    assert.strictEquals(enumerableMessageReads, 1);

    let ordinaryErrorsReads = 0;
    const ordinaryError = new Error("plain");
    Object.defineProperty(ordinaryError, "errors", {
        configurable: true,
        get() {
            ordinaryErrorsReads += 1;
            return [new Error("hidden")];
        },
    });
    assert.throws(
        () => assert.equals(new Set([ordinaryError]), new Set([new Error("different")])),
        AssertionError,
    );
    assert.strictEquals(ordinaryErrorsReads, 0);
    assert.throws(
        () =>
            assert.equals(
                new Set([new AggregateError([new Error("a")], "m")]),
                new Set([new AggregateError([new Error("b")], "m")]),
            ),
        AssertionError,
    );

    const longThrown = new Error("a".repeat(9000) + "tail");
    assert.strictEquals(
        assert.throws(() => {
            throw longThrown;
        }, /tail$/),
        longThrown,
    );
    const mismatchError = assert.throws(
        () =>
            assert.throws(() => {
                throw new Error("b".repeat(9000));
            }, /not-present/),
        AssertionError,
    );
    assert.strictEquals(mismatchError.actual, "b".repeat(9000));
    assert.ok(mismatchError.message.length < 20000);

    assert.throws(
        () =>
            formatError(new Error("x"), {
                redact: new Proxy([], {
                    get(target, property) {
                        if (property === "length") return Number.NaN;
                        return target[property];
                    },
                }),
            }),
        TypeError,
    );
    let redactGetterThrew = false;
    const throwingRedact = [];
    Object.defineProperty(throwingRedact, "0", {
        enumerable: true,
        configurable: true,
        get() {
            redactGetterThrew = true;
            throw new Error("redact-boom");
        },
    });
    assert.throws(
        () => formatError(new Error("x"), { redact: throwingRedact }),
        /redact-boom/,
    );
    assert.strictEquals(redactGetterThrew, true);

    const redactedError = new VaelError("root-secret", {
        code: "CODE_SECRET",
        helpUrl: "https://secret.test/help",
        cause: new Error("cause-secret"),
    });
    const redactedText = formatError(redactedError, {
        includeStack: true,
        redact: ["message", "code", "helpUrl", "cause"],
    });
    assert.strictEquals(redactedText.includes("root-secret"), false);
    assert.strictEquals(redactedText.includes("CODE_SECRET"), false);
    assert.strictEquals(redactedText.includes("secret.test"), false);
    assert.strictEquals(redactedText.includes("cause-secret"), false);
    assert.ok(redactedText.includes("[REDACTED]"));
    assert.ok(redactedText.includes("Caused by: [REDACTED]"));

    const syncAbortSignal = {
        aborted: false,
        addEventListener(_type, listener) {
            this.aborted = true;
            listener();
        },
        removeEventListener() {},
    };
    let taskRan = false;
    await assert.rejects(
        () =>
            all([async () => {
                taskRan = true;
                return ok(1);
            }], { signal: syncAbortSignal }),
        CancelledError,
    );
    assert.strictEquals(taskRan, false);

    const silentAbortSignal = {
        aborted: false,
        addEventListener(_type, _listener) {
            this.aborted = true;
        },
        removeEventListener() {},
    };
    await assert.rejects(
        () => all([Promise.resolve(ok(1))], { signal: silentAbortSignal }),
        CancelledError,
    );

    const throwingSignal = {
        aborted: false,
        reason: undefined,
        addEventListener() {
            throw new Error("register-boom");
        },
        removeEventListener() {},
    };
    await assert.rejects(
        () => allSettled([Promise.reject(new Error("pre-rejected"))], {
            signal: throwingSignal,
        }),
        /register-boom/,
    );

    const probeClock = new ManualClock(0);
    let probeRandomCalls = 0;
    let reentrantProbeOutcome = null;
    const probeBreaker = new CircuitBreaker({
        threshold: 1,
        breakForMs: Delay.jitteredExponential({
            baseMs: 10,
            maxMs: 10,
            random() {
                probeRandomCalls += 1;
                if (probeRandomCalls === 3) {
                    reentrantProbeOutcome = probeBreaker.executeSync(() => ok(1));
                }
                return 0.5;
            },
        }),
        clock: probeClock,
    });
    probeBreaker.executeSync(() => fail("boot"));
    probeClock.advance(10);
    probeBreaker.executeSync(() => fail("probe-fail"));
    assert.strictEquals(reentrantProbeOutcome !== null, true);
    assert.strictEquals(reentrantProbeOutcome.kind, "rejected");
    assert.strictEquals(reentrantProbeOutcome.reason, "breaker_open");

    const throwClock = new ManualClock(0);
    let throwRandomCalls = 0;
    const throwingProbeBreaker = new CircuitBreaker({
        threshold: 1,
        breakForMs: Delay.jitteredExponential({
            baseMs: 10,
            maxMs: 10,
            random() {
                throwRandomCalls += 1;
                if (throwRandomCalls >= 3) throw new Error("jitter-boom");
                return 0.5;
            },
        }),
        clock: throwClock,
    });
    throwingProbeBreaker.executeSync(() => fail("boot"));
    throwClock.advance(10);
    assert.throws(() => throwingProbeBreaker.executeSync(() => fail("probe")), /jitter-boom/);
    assert.strictEquals(throwingProbeBreaker.state, "half_open");
    const recovered = throwingProbeBreaker.executeSync(() => ok(9));
    assert.strictEquals(recovered.kind, "success");
    assert.strictEquals(throwingProbeBreaker.state, "closed");

    const limiterClock = new ManualClock(0);
    const limiter = RateLimiter.tokenBucket({
        capacity: 1,
        refill: 1,
        intervalMs: 10,
        clock: limiterClock,
    });
    assert.strictEquals(limiter.tryAcquire(), true);
    limiterClock.advance(15);
    assert.strictEquals(limiter.tryAcquire(), true);
    limiterClock.advance(5);
    assert.strictEquals(limiter.tryAcquire(), true);

    let thenReads = 0;
    const statefulThenable = {
        get then() {
            thenReads += 1;
            if (thenReads === 1) return (resolve) => resolve(ok(7));
            throw new Error("second-then-read");
        },
    };
    const statefulOutcome = await new Pipeline([]).execute(() => statefulThenable);
    assert.strictEquals(statefulOutcome.kind, "success");
    assert.strictEquals(statefulOutcome.value, 7);
    assert.strictEquals(thenReads, 1);

    const bulkhead = new Bulkhead({ maxInFlight: 1 });
    let releaseFallback;
    const fallbackGate = new Promise((resolve) => {
        releaseFallback = resolve;
    });
    const fallbackPipe = new Pipeline([
        Policy.bulkhead(bulkhead),
        Policy.timeout(5),
        Policy.fallback(() => fallbackGate.then(() => ok("late"))),
    ]);
    const fallbackOutcome = await withTimeout(
        fallbackPipe.execute(() => fail(new Error("boom"))),
        500,
        "fallback-retain",
    );
    assert.strictEquals(fallbackOutcome.kind, "timed_out");
    assert.strictEquals(bulkhead.inFlight, 1);
    releaseFallback();
    await sleep(0);
    await sleep(0);
    assert.strictEquals(bulkhead.inFlight, 0);

    let prototypeHops = 0;
    const cyclicPrototype = new Proxy(
        {},
        {
            getPrototypeOf() {
                prototypeHops += 1;
                return cyclicPrototype;
            },
        },
    );
    assert.doesNotThrow(() => causeChain(cyclicPrototype));
    assert.ok(prototypeHops <= 130);

    const semaphore = new Semaphore(1);
    const heldPermit = semaphore.tryAcquire();
    let semaphoreRemoved = 0;
    const reentrantSemaphoreSignal = {
        aborted: false,
        addEventListener() {
            heldPermit.release();
        },
        removeEventListener() {
            semaphoreRemoved += 1;
        },
    };
    const reentrantPermit = await semaphore.acquire({
        signal: reentrantSemaphoreSignal,
    });
    assert.ok(reentrantPermit !== null);
    assert.ok(semaphoreRemoved >= 1);
    reentrantPermit.release();

    const latch = new Latch();
    const latchSignal = {
        aborted: false,
        addEventListener() {
            latch.open();
        },
        removeEventListener() {},
    };
    await latch.wait({ signal: latchSignal });

    const queue = new Queue({ capacity: 1 });
    const queueSignal = {
        aborted: false,
        addEventListener() {
            queue.tryPush(1);
        },
        removeEventListener() {},
    };
    const envelope = await queue.takeEnvelope({ signal: queueSignal });
    assert.strictEquals(envelope.value, 1);

    let iteratorClosed = 0;
    const iterableWithReturn = {
        [Symbol.iterator]() {
            return {
                next() {
                    return { done: false, value: async () => 1 };
                },
                return() {
                    iteratorClosed += 1;
                    return { done: true, value: undefined };
                },
            };
        },
    };
    const hostileSignal = {
        aborted: false,
        reason: undefined,
        addEventListener() {
            throw new Error("hostile-register");
        },
        removeEventListener() {},
    };
    await assert.rejects(
        () => concAll(iterableWithReturn, { signal: hostileSignal }),
        /hostile-register/,
    );
    assert.strictEquals(iteratorClosed, 1);

    const rfc850Now = Date.UTC(2076, 5, 1, 0, 0, 0, 500);
    assert.ok(
        retryAfter("Monday, 01-Jun-26 00:00:00 GMT", {
            nowMs: rfc850Now,
            maxMs: Infinity,
        }) !== null,
    );
});

test("audit 1b r5: redacted stacks/function names, hash alignment, key normalization, abort guards, and PromiseLike retention", async () => {
    class SECRET_NAME extends Error {}
    const secretNameError = new SECRET_NAME("secret-message");
    const nameRedactedText = formatError(secretNameError, {
        redact: ["name"],
        includeStack: true,
    });
    assert.strictEquals(nameRedactedText.includes("SECRET_NAME"), false);
    assert.strictEquals(nameRedactedText.includes("    at "), false);

    function SECRET_FN_NAME() {}
    const functionCauseError = new VaelError("root", { cause: SECRET_FN_NAME });
    const functionCauseText = formatError(functionCauseError, { redact: ["name"] });
    assert.strictEquals(functionCauseText.includes("SECRET_FN_NAME"), false);
    assert.ok(functionCauseText.includes("[Function: [REDACTED]]"));

    const tagStackError = new VaelError("tag-message");
    const tagRedactedText = formatError(tagStackError, {
        redact: ["_tag"],
        includeStack: true,
    });
    assert.strictEquals(tagRedactedText.includes("    at "), false);

    const nonEnumerableA = [];
    const nonEnumerableB = [];
    nonEnumerableA.length = 1;
    nonEnumerableB.length = 1;
    Object.defineProperty(nonEnumerableA, "0", {
        value: { hidden: "A" },
        enumerable: false,
        configurable: true,
    });
    Object.defineProperty(nonEnumerableB, "0", {
        value: { hidden: "B" },
        enumerable: false,
        configurable: true,
    });
    assert.doesNotThrow(() =>
        assert.equals(new Set([nonEnumerableA]), new Set([nonEnumerableB])),
    );

    const sparseErrors = [];
    sparseErrors.length = 1;
    const sparseAggregate = new AggregateError([], "aggregate");
    const undefinedAggregate = new AggregateError([], "aggregate");
    Object.defineProperty(sparseAggregate, "errors", {
        value: sparseErrors,
        enumerable: false,
        configurable: true,
        writable: true,
    });
    Object.defineProperty(undefinedAggregate, "errors", {
        value: [undefined],
        enumerable: false,
        configurable: true,
        writable: true,
    });
    assert.doesNotThrow(() =>
        assert.equals(new Set([sparseAggregate]), new Set([undefinedAggregate])),
    );

    let indexedGets = 0;
    const indexed = [];
    Object.defineProperty(indexed, "0", {
        enumerable: true,
        configurable: true,
        get() {
            indexedGets += 1;
            return 1;
        },
    });
    indexed.length = 1;
    assert.doesNotThrow(() => assert.equals(new Set([indexed]), new Set([[1]])));
    assert.strictEquals(indexedGets, 1);

    let abortListener = null;
    let removedCount = 0;
    const hostileReason = new Proxy(
        {},
        {
            getPrototypeOf() {
                throw new Error("reason-prototype-boom");
            },
        },
    );
    const abortBridgeSignal = {
        aborted: false,
        reason: hostileReason,
        addEventListener(type, listener) {
            if (type === "abort") abortListener = listener;
        },
        removeEventListener(type) {
            if (type === "abort") removedCount += 1;
        },
    };
    const runningBatch = all(
        [async () => new Promise(() => {})],
        { signal: abortBridgeSignal },
    );
    let bridgeThrew = false;
    try {
        if (typeof abortListener === "function") abortListener();
        else bridgeThrew = true;
    } catch {
        bridgeThrew = true;
    }
    assert.strictEquals(bridgeThrew, false);
    const bridgeSettled = await withTimeout(
        runningBatch.then(
            (value) => ({ ok: true, value }),
            (error) => ({ ok: false, error }),
        ),
        200,
        "hostile abort bridge reason",
    );
    assert.strictEquals(bridgeSettled.ok, false);
    assert.strictEquals(bridgeSettled.error instanceof CancelledError, true);
    assert.ok(removedCount >= 1);

    function makeHostileReasonHarness() {
        let listener = null;
        let removed = 0;
        return {
            signal: {
                aborted: false,
                get reason() {
                    throw new Error("reason-getter-boom");
                },
                addEventListener(type, cb) {
                    if (type === "abort") listener = cb;
                },
                removeEventListener(type) {
                    if (type === "abort") removed += 1;
                },
            },
            fire() {
                const cb = listener;
                listener = null;
                if (typeof cb === "function") cb();
            },
            removed() {
                return removed;
            },
        };
    }

    const sem = new Semaphore(1);
    const heldPermit = sem.tryAcquire();
    const semHarness = makeHostileReasonHarness();
    const semWaiter = sem.acquire({ signal: semHarness.signal });
    let semFireThrew = false;
    try {
        semHarness.fire();
    } catch {
        semFireThrew = true;
    }
    assert.strictEquals(semFireThrew, false);
    const semRejected = await withTimeout(
        semWaiter.then(
            () => null,
            (error) => error,
        ),
        200,
        "semaphore hostile reason",
    );
    assert.strictEquals(semRejected instanceof CancelledError, true);
    assert.strictEquals(sem.waiting, 0);
    assert.ok(semHarness.removed() >= 1);
    heldPermit.release();

    const latch = new Latch();
    const latchHarness = makeHostileReasonHarness();
    const latchWaiter = latch.wait({ signal: latchHarness.signal });
    let latchFireThrew = false;
    try {
        latchHarness.fire();
    } catch {
        latchFireThrew = true;
    }
    assert.strictEquals(latchFireThrew, false);
    const latchRejected = await withTimeout(
        latchWaiter.then(
            () => null,
            (error) => error,
        ),
        200,
        "latch hostile reason",
    );
    assert.strictEquals(latchRejected instanceof CancelledError, true);
    assert.ok(latchHarness.removed() >= 1);

    const queuePush = new Queue({ capacity: 1 });
    queuePush.tryPush(1);
    const pushHarness = makeHostileReasonHarness();
    const pushWaiter = queuePush.push(2, { signal: pushHarness.signal });
    let pushFireThrew = false;
    try {
        pushHarness.fire();
    } catch {
        pushFireThrew = true;
    }
    assert.strictEquals(pushFireThrew, false);
    const pushRejected = await withTimeout(
        pushWaiter.then(
            () => null,
            (error) => error,
        ),
        200,
        "queue push hostile reason",
    );
    assert.strictEquals(pushRejected instanceof CancelledError, true);
    assert.strictEquals(queuePush.size, 1);
    assert.ok(pushHarness.removed() >= 1);

    const queueTake = new Queue();
    const takeHarness = makeHostileReasonHarness();
    const takeWaiter = queueTake.take({ signal: takeHarness.signal });
    let takeFireThrew = false;
    try {
        takeHarness.fire();
    } catch {
        takeFireThrew = true;
    }
    assert.strictEquals(takeFireThrew, false);
    const takeRejected = await withTimeout(
        takeWaiter.then(
            () => null,
            (error) => error,
        ),
        200,
        "queue take hostile reason",
    );
    assert.strictEquals(takeRejected instanceof CancelledError, true);
    assert.ok(takeHarness.removed() >= 1);

    let abortedReads = 0;
    const flakyAbortSignal = {
        get aborted() {
            abortedReads += 1;
            if (abortedReads >= 2) throw new Error("aborted-boom");
            return false;
        },
        reason: undefined,
        addEventListener() {},
        removeEventListener() {},
    };
    let closedIterations = 0;
    const closableIterable = {
        [Symbol.iterator]() {
            return {
                next() {
                    return { done: false, value: async () => 1 };
                },
                return() {
                    closedIterations += 1;
                    return { done: true, value: undefined };
                },
            };
        },
    };
    await assert.rejects(
        () => concAll(closableIterable, { signal: flakyAbortSignal }),
        /aborted-boom/,
    );
    assert.strictEquals(closedIterations, 1);

    let simpleThenReads = 0;
    const simpleFakePromise = Object.create(Promise.prototype);
    Object.defineProperty(simpleFakePromise, "then", {
        configurable: true,
        get() {
            simpleThenReads += 1;
            return (resolve) => resolve(ok(7));
        },
    });
    const simpleOutcome = await new Pipeline([]).execute(() => simpleFakePromise);
    assert.strictEquals(simpleOutcome.kind, "success");
    assert.strictEquals(simpleOutcome.value, 7);
    assert.strictEquals(simpleThenReads, 1);

    const bulkhead = new Bulkhead({ maxInFlight: 1 });
    const bulkheadPipe = new Pipeline([Policy.bulkhead(bulkhead)]);
    let startedResolve;
    const started = new Promise((resolve) => {
        startedResolve = resolve;
    });
    let resolveHeldFake = null;
    const heldFake = Object.create(Promise.prototype);
    heldFake.then = (resolve) => {
        resolveHeldFake = resolve;
    };
    const cancellationSource = new CancellationSource();
    const bulkheadRun = bulkheadPipe.execute(
        () => {
            startedResolve();
            return heldFake;
        },
        { signal: cancellationSource.signal },
    );
    await withTimeout(started, 200, "bulkhead fake start");
    await sleep(0);
    await sleep(0);
    cancellationSource.cancel("stop");
    const bulkheadCancelled = await withTimeout(
        bulkheadRun,
        200,
        "bulkhead fake cancel",
    );
    assert.strictEquals(bulkheadCancelled.kind, "cancelled");
    assert.strictEquals(bulkhead.inFlight, 1);
    assert.strictEquals(typeof resolveHeldFake, "function");
    resolveHeldFake(ok("late"));
    await sleep(0);
    await sleep(0);
    assert.strictEquals(bulkhead.inFlight, 0);
});

test("audit 1b r6: fallback redaction, mixed AggregateError shapes, pre-abort getters, and native Promise observation", async () => {
    function NESTED_SECRET_FN() {}
    const nestedFallbackText = formatError(
        new VaelError("root", {
            __proto__: null,
            cause: {
                fn: NESTED_SECRET_FN,
                stack: "STACK_SECRET_FROM_NAME_REDACT",
            },
        }),
        { redact: ["name"], includeStack: true },
    );
    assert.strictEquals(nestedFallbackText.includes("NESTED_SECRET_FN"), false);
    assert.strictEquals(
        nestedFallbackText.includes("STACK_SECRET_FROM_NAME_REDACT"),
        false,
    );
    assert.ok(nestedFallbackText.includes("[Function: [REDACTED]]"));

    let redactedFunctionNameReads = 0;
    const throwingNameFn = function throwingName() {};
    Object.defineProperty(throwingNameFn, "name", {
        configurable: true,
        get() {
            redactedFunctionNameReads += 1;
            throw new Error("name-getter-boom");
        },
    });
    const directFnText = formatError(
        new Error("root", { cause: throwingNameFn }),
        { redact: ["name"] },
    );
    const nestedFnText = formatError(
        new Error("root", { cause: { __proto__: null, fn: throwingNameFn } }),
        { redact: ["name"] },
    );
    assert.strictEquals(redactedFunctionNameReads, 0);
    assert.ok(directFnText.includes("[Function: [REDACTED]]"));
    assert.ok(nestedFnText.includes("[Function: [REDACTED]]"));
    const anonymousFnText = formatError(
        new Error("root", { cause: () => {} }),
        { redact: ["name"] },
    );
    assert.ok(anonymousFnText.includes("[Function: [REDACTED]]"));

    const nestedEnumerableError = new Error("nested-error");
    Object.defineProperty(nestedEnumerableError, "stack", {
        value: "ENUM_STACK_SECRET",
        enumerable: true,
        configurable: true,
        writable: true,
    });
    const nestedEnumerableText = formatError(
        new VaelError("outer", {
            __proto__: null,
            cause: { inner: nestedEnumerableError },
        }),
        { redact: ["_tag"], includeStack: true },
    );
    assert.strictEquals(nestedEnumerableText.includes("ENUM_STACK_SECRET"), false);
    assert.ok(nestedEnumerableText.includes("[REDACTED]"));

    const mixedArrayAggregate = new AggregateError([1, 2], "mixed");
    const mixedNonArrayAggregate = new AggregateError([1, 2], "mixed");
    Object.defineProperty(mixedNonArrayAggregate, "errors", {
        value: "not-an-array",
        enumerable: false,
        configurable: true,
        writable: true,
    });
    assert.throws(
        () => assert.equals(mixedArrayAggregate, mixedNonArrayAggregate),
        AssertionError,
    );
    assert.throws(
        () =>
            assert.equals(
                new Set([mixedArrayAggregate]),
                new Set([mixedNonArrayAggregate]),
            ),
        AssertionError,
    );
    assert.throws(
        () =>
            assert.equals(
                new Set([mixedNonArrayAggregate]),
                new Set([mixedArrayAggregate]),
            ),
        AssertionError,
    );
    assert.throws(
        () =>
            assert.equals(
                new Map([[mixedArrayAggregate, 1]]),
                new Map([[mixedNonArrayAggregate, 1]]),
            ),
        AssertionError,
    );

    function makeFlakyAbortedSignal() {
        let reads = 0;
        return {
            get aborted() {
                reads += 1;
                if (reads >= 2) throw new Error("aborted-getter-boom");
                return false;
            },
            reason: undefined,
            addEventListener() {},
            removeEventListener() {},
        };
    }

    function makeThrowingReasonSignal() {
        return {
            aborted: true,
            get reason() {
                throw new Error("reason-getter-boom");
            },
            addEventListener() {},
            removeEventListener() {},
        };
    }

    const waiterCases = [
        ["Semaphore.acquire", (signal) => new Semaphore(1).acquire({ signal })],
        ["Latch.wait", (signal) => new Latch().wait({ signal })],
        ["Queue.push", (signal) => new Queue({ capacity: 1 }).push(1, { signal })],
        ["Queue.take", (signal) => new Queue().take({ signal })],
        ["Queue.takeEnvelope", (signal) => new Queue().takeEnvelope({ signal })],
    ];

    for (const [label, invoke] of waiterCases) {
        let threw = false;
        let waiter = null;
        try {
            waiter = invoke(makeFlakyAbortedSignal());
        } catch {
            threw = true;
        }
        assert.strictEquals(threw, false);
        const flakyRejection = await withTimeout(
            waiter.then(
                () => null,
                (error) => error,
            ),
            200,
            `${label} flaky aborted getter`,
        );
        assert.strictEquals(flakyRejection && flakyRejection.message, "aborted-getter-boom");

        let reasonThrew = false;
        let reasonWaiter = null;
        try {
            reasonWaiter = invoke(makeThrowingReasonSignal());
        } catch {
            reasonThrew = true;
        }
        assert.strictEquals(reasonThrew, false);
        const reasonRejection = await withTimeout(
            reasonWaiter.then(
                () => null,
                (error) => error,
            ),
            200,
            `${label} throwing reason getter`,
        );
        assert.strictEquals(reasonRejection instanceof CancelledError, true);
    }

    let throwingThenReads = 0;
    const nativeThrowingThen = Promise.resolve(ok(11));
    Object.defineProperty(nativeThrowingThen, "then", {
        configurable: true,
        get() {
            throwingThenReads += 1;
            throw new Error("native-then-boom");
        },
    });
    const throwingThenOutcome = await withTimeout(
        new Pipeline([]).execute(() => nativeThrowingThen),
        200,
        "native Promise throwing then",
    );
    assert.strictEquals(throwingThenOutcome.kind, "success");
    assert.strictEquals(throwingThenOutcome.value, 11);
    assert.strictEquals(throwingThenReads, 0);

    const speciesBulkhead = new Bulkhead({ maxInFlight: 1 });
    const speciesPipeline = new Pipeline([Policy.bulkhead(speciesBulkhead)]);
    let speciesStartedResolve;
    const speciesStarted = new Promise((resolve) => {
        speciesStartedResolve = resolve;
    });
    let resolveSpecies;
    const speciesPromise = new Promise((resolve) => {
        resolveSpecies = resolve;
    });
    Object.defineProperty(speciesPromise, "constructor", {
        configurable: true,
        get() {
            throw new Error("species-constructor-boom");
        },
    });
    const speciesRun = speciesPipeline.execute(() => {
        speciesStartedResolve();
        return speciesPromise;
    });
    await withTimeout(speciesStarted, 200, "species bulkhead start");
    await sleep(0);
    assert.strictEquals(speciesBulkhead.inFlight, 1);
    resolveSpecies(ok("settled"));
    const speciesOutcome = await withTimeout(
        speciesRun,
        200,
        "species bulkhead settlement",
    );
    assert.strictEquals(speciesOutcome.kind, "success");
    assert.strictEquals(speciesOutcome.value, "settled");
    await sleep(0);
    await sleep(0);
    assert.strictEquals(speciesBulkhead.inFlight, 0);
});

test("audit 1b r2 results: batch cleanup does not invoke Object.prototype.unlinkParent", async () => {
    let unlinkParentCalls = 0;
    const originalUnlinkParent = Object.getOwnPropertyDescriptor(
        Object.prototype,
        "unlinkParent",
    );
    let externalRemoves = 0;
    const externalSignal = {
        aborted: false,
        reason: undefined,
        addEventListener() {},
        removeEventListener() {
            externalRemoves += 1;
        },
    };
    try {
        Object.defineProperty(Object.prototype, "unlinkParent", {
            configurable: true,
            writable: true,
            value() {
                unlinkParentCalls += 1;
            },
        });
        const promised = await all([
            Promise.resolve(ok(1)),
            Promise.resolve(ok(2)),
        ]);
        assert.equals(promised.value, [1, 2]);
        const failedFast = await all([
            async () => ok("slow"),
            async () => fail("fast-fail-r2"),
        ]);
        assert.strictEquals(failedFast.error, "fast-fail-r2");
        const signalled = await all([Promise.resolve(ok(9))], {
            signal: externalSignal,
        });
        assert.equals(signalled.value, [9]);
        assert.strictEquals(externalRemoves, 1);
        assert.strictEquals(unlinkParentCalls, 0);
    } finally {
        if (originalUnlinkParent === undefined) delete Object.prototype.unlinkParent;
        else Object.defineProperty(Object.prototype, "unlinkParent", originalUnlinkParent);
    }
});
