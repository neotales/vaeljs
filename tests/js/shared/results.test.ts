import test from "vael:test";
import assert from "vael:assert";
import { Panic, TaggedError, UnhandledError, isPanic } from "vael:error";
import type { CancellationSignal } from "vael:concurrency";
import type { AbortSignalLike } from "vael:concurrency";
import * as resultsNs from "vael:results";
import {
  Fail,
  Ok,
  Result,
  ResultError,
  all,
  allSettled,
  allSettledSync,
  allSync,
  fail,
  failFrom,
  fromNullable,
  fromPredicate,
  gen,
  isFail,
  isOk,
  isResult,
  match,
  ok,
  partition,
  partitionSync,
  step,
  tryCatch,
  tryCatchSync,
  type Result as ResultType,
} from "vael:results";

const EXPECTED_EXPORTS = [
  "Fail",
  "Ok",
  "Result",
  "ResultError",
  "all",
  "allSettled",
  "allSettledSync",
  "allSync",
  "fail",
  "failFrom",
  "fromNullable",
  "fromPredicate",
  "gen",
  "isFail",
  "isOk",
  "isResult",
  "match",
  "ok",
  "partition",
  "partitionSync",
  "step",
  "tryCatch",
  "tryCatchSync",
] as const;

class DomainErr extends TaggedError("DomainErr", { code: "E_DOMAIN" })<{
  readonly detail: string;
}> {}

class SecondaryErr extends TaggedError("SecondaryErr", { code: "E_SECOND" }) {}

test("vael:results exports all 23 symbols, matches frozen registry, and preserves anti-Thenable invariant", async () => {
  const nsKeys = Object.keys(resultsNs).sort();
  assert.equals(nsKeys, [...EXPECTED_EXPORTS].sort());
  assert.strictEquals(nsKeys.length, 23);
  assert.strictEquals("default" in resultsNs, false);

  const registry = Vael.getBuiltInModule("vael:results");
  assert.strictEquals(Object.isFrozen(registry), true);
  assert.equals(Object.keys(registry).sort(), [...EXPECTED_EXPORTS].sort());
  assert.strictEquals(ok, registry.ok);
  assert.strictEquals(fail, registry.fail);
  assert.strictEquals(Result, registry.Result);
  assert.strictEquals(gen, registry.gen);
  assert.strictEquals(step, registry.step);

  const good = ok(42);
  const bad = fail("nope");
  assert.strictEquals("then" in good, false);
  assert.strictEquals("then" in bad, false);
  assert.strictEquals(Object.isFrozen(good), true);
  assert.strictEquals(Object.isFrozen(bad), true);

  // await Promise.resolve(Result) must return the Result intact without unwrapping.
  const awaitedOk = await Promise.resolve(good);
  const awaitedFail = await Promise.resolve(bad);
  assert.strictEquals(awaitedOk, good);
  assert.strictEquals(awaitedFail, bad);
  assert.strictEquals(isOk(awaitedOk), true);
  assert.strictEquals(isFail(awaitedFail), true);
});

test("ok(), fail(), failFrom(), and unforgeable Result/Ok/Fail guards behave correctly", () => {
  const emptyOk = ok();
  assert.strictEquals(emptyOk.ok, true);
  assert.strictEquals(emptyOk.failed, false);
  assert.strictEquals(emptyOk.status, "ok");
  assert.strictEquals(emptyOk.value, undefined);
  assert.strictEquals(emptyOk.error, undefined);
  assert.strictEquals(emptyOk instanceof Ok, true);
  assert.strictEquals(emptyOk instanceof Result, true);

  const bad = fail("boom");
  assert.strictEquals(bad.ok, false);
  assert.strictEquals(bad.failed, true);
  assert.strictEquals(bad.status, "error");
  assert.strictEquals(bad.error, "boom");
  assert.strictEquals(bad instanceof Fail, true);
  assert.strictEquals(bad instanceof Result, true);

  assert.throws(() => fail(null as unknown as string), TypeError);
  assert.throws(() => fail(undefined as unknown as string), TypeError);
  assert.throws(() => new (Result as unknown as new () => unknown)(), TypeError);

  const origErr = new RangeError("bad range");
  const fromErr = failFrom(origErr);
  assert.strictEquals(fromErr.error, origErr);

  const fromStr = failFrom("raw string");
  assert.strictEquals(UnhandledError.is(fromStr.error), true);
  assert.strictEquals(fromStr.error.cause, "raw string");

  const fromNull = failFrom(null);
  assert.strictEquals(UnhandledError.is(fromNull.error), true);
  assert.strictEquals(fromNull.error.cause, null);

  const fromUndef = failFrom(undefined);
  assert.strictEquals(UnhandledError.is(fromUndef.error), true);
  assert.strictEquals(fromUndef.error.cause, undefined);

  // Brand checks reject spoofed plain objects and Object.create prototypes.
  const spoofOk = { ok: true, failed: false, status: "ok", value: 1 };
  const spoofFail = { ok: false, failed: true, status: "error", error: "e" };
  assert.strictEquals(isResult(spoofOk), false);
  assert.strictEquals(Result.isResult(spoofFail), false);
  assert.strictEquals(spoofOk instanceof Result, false);
  assert.strictEquals(isOk(spoofOk), false);
  assert.strictEquals(isFail(spoofFail), false);
  assert.strictEquals(isResult(Object.create(Ok.prototype)), false);
  assert.strictEquals(isResult(Object.create(Fail.prototype)), false);
  assert.strictEquals(isResult(emptyOk), true);
  assert.strictEquals(isResult(bad), true);
});

test("unwrap getters, valueOrThrow, valueOr (including function thunks), and tuple destructuring work", () => {
  const good = ok(99);
  assert.strictEquals(good.value, 99);
  assert.strictEquals(good.valueOrThrow(), 99);
  assert.strictEquals(good.valueOrThrow("unused"), 99);
  assert.strictEquals(good.valueOr(0), 99);

  const [okErr, okVal] = good;
  assert.strictEquals(okErr, null);
  assert.strictEquals(okVal, 99);
  assert.equals([...good.tuple], [null, 99]);

  // Fail with Error vs non-Error payload.
  const domErr = new DomainErr({ detail: "missing" });
  const failErr = fail(domErr);
  assert.strictEquals(assert.throws(() => failErr.value, DomainErr), domErr);
  assert.strictEquals(assert.throws(() => failErr.valueOrThrow(), DomainErr), domErr);

  const failStr = fail("plain failure");
  const wrapped = assert.throws(() => failStr.value, ResultError);
  assert.strictEquals(wrapped.code, "VAEL_RESULTS_FAILED");
  assert.strictEquals(wrapped.cause, "plain failure");

  const customMsg = assert.throws(() => failStr.valueOrThrow("custom failure"), ResultError);
  assert.strictEquals(customMsg.code, "VAEL_RESULTS_FAILED");
  assert.strictEquals(customMsg.message, "custom failure");
  assert.strictEquals(customMsg.cause, "plain failure");

  const mappedThrown = assert.throws(
    () => failStr.valueOrThrow((e) => new RangeError(`mapped:${e}`)),
    RangeError,
  );
  assert.strictEquals(mappedThrown.message, "mapped:plain failure");

  assert.strictEquals(failStr.valueOr("fallback"), "fallback");
  assert.strictEquals(failStr.valueOr((e) => `lazy:${e}`), "lazy:plain failure");

  // Function-valued Result uses thunk in valueOr.
  const defaultFn = (x: number): number => x + 1;
  const realFn = (x: number): number => x * 2;
  const okFnRes: ResultType<(x: number) => number, string> = ok(realFn);
  const failFnRes: ResultType<(x: number) => number, string> = fail("no fn");
  assert.strictEquals(okFnRes.valueOr(() => defaultFn)(5), 10);
  assert.strictEquals(failFnRes.valueOr(() => defaultFn)(5), 6);

  const [fErr, fVal] = failStr;
  assert.strictEquals(fErr, "plain failure");
  assert.strictEquals(fVal, undefined);
  assert.equals([...failStr.tuple], ["plain failure", undefined]);
});

test("Result transforms, hooks, toPromise, toJSON, and Panic propagation on callback throws", async () => {
  const seen: string[] = [];
  const res = ok(10)
    .onOk((v) => seen.push(`ok:${v}`))
    .onError(() => seen.push("err-skip"))
    .map((v) => v + 5)
    .flatMap((v) => ok(v * 2))
    .mapError(() => "unused");

  assert.equals(seen, ["ok:10"]);
  assert.strictEquals(res.value, 30);
  assert.equals(res.toJSON(), { ok: true, value: 30 });
  assert.strictEquals(await res.toPromise(), 30);

  const asyncChained = await ok(3).flatMapAsync(async (v) => ok(v + 4));
  assert.strictEquals(asyncChained.value, 7);

  const errSeen: string[] = [];
  const failed = fail("e1")
    .onOk(() => errSeen.push("ok-skip"))
    .onError((e) => errSeen.push(`err:${e}`))
    .map((x: never) => x)
    .flatMap((x: never) => ok(x))
    .mapError((e) => `${e}-mapped`);

  assert.equals(errSeen, ["err:e1"]);
  assert.strictEquals(failed.error, "e1-mapped");
  assert.equals(failed.toJSON(), { ok: false, error: "e1-mapped" });

  const rejected = await assert.rejects(() => failed.toPromise(), ResultError);
  assert.strictEquals(rejected.cause, "e1-mapped");

  const recoveredSync = failed.recover((e) => ok(`recovered:${e}`));
  assert.strictEquals(recoveredSync.value, "recovered:e1-mapped");

  const recoveredAsync = await failed.recoverAsync(async (e) => ok(`async:${e}`));
  assert.strictEquals(recoveredAsync.value, "async:e1-mapped");

  assert.strictEquals(
    res.match({ ok: (v) => `v=${v}`, fail: () => "f" }),
    "v=30",
  );
  assert.strictEquals(
    failed.match({ ok: () => "ok", fail: (e) => `e=${e}` }),
    "e=e1-mapped",
  );

  // Callback throws inside Result transforms become Panic (never silently Fail).
  assert.throws(
    () =>
      ok(1).map(() => {
        throw new Error("bug in map");
      }),
    Panic,
  );
  assert.throws(
    () =>
      ok(1).flatMap(() => {
        throw new Error("bug in flatMap");
      }),
    Panic,
  );
  assert.throws(
    () => ok(1).flatMap((() => "not-a-result") as unknown as () => ResultType<number, never>),
    Panic,
  );
  assert.throws(
    () =>
      fail("e").mapError(() => {
        throw new Error("bug in mapError");
      }),
    Panic,
  );
  assert.throws(
    () =>
      fail("e").recover(() => {
        throw new Error("bug in recover");
      }),
    Panic,
  );
  assert.throws(
    () =>
      ok(1).match({
        ok: () => {
          throw new Error("bug in match");
        },
        fail: () => "no",
      }),
    Panic,
  );
  await assert.rejects(
    () =>
      ok(1).flatMapAsync(async () => {
        throw new Error("bug in flatMapAsync");
      }),
    Panic,
  );
  await assert.rejects(
    () =>
      fail("e").recoverAsync(async () => {
        throw new Error("bug in recoverAsync");
      }),
    Panic,
  );
});

test("fromNullable, fromPredicate, and standalone match handle valid and error paths", () => {
  const present = fromNullable("hello", () => "missing");
  assert.strictEquals(present.value, "hello");
  const missing = fromNullable(null as string | null, () => "was-null");
  assert.strictEquals(missing.error, "was-null");
  const undef = fromNullable(undefined as string | undefined, () => "was-undef");
  assert.strictEquals(undef.error, "was-undef");

  const isNonEmptyStr = (v: unknown): v is string => typeof v === "string" && v.length > 0;
  const predOk = fromPredicate("abc" as unknown, isNonEmptyStr, () => "not-str");
  assert.strictEquals(predOk.value, "abc");
  const predFail = fromPredicate(123 as unknown, isNonEmptyStr, (v) => `bad:${typeof v}`);
  assert.strictEquals(predFail.error, "bad:number");

  const boolPred = fromPredicate(10, (n) => n > 20, (n) => `too-small:${n}`);
  assert.strictEquals(boolPred.error, "too-small:10");

  assert.strictEquals(
    match(present, { ok: (v) => v.toUpperCase(), fail: () => "" }),
    "HELLO",
  );
  assert.strictEquals(
    match(missing, { ok: () => "", fail: (e) => `err:${e}` }),
    "err:was-null",
  );
});

test("tryCatch and tryCatchSync normalize errors while rethrowing Panic and rejecting async in sync boundary", async () => {
  const asyncOk = await tryCatch(async () => 123);
  assert.strictEquals(asyncOk.value, 123);

  const syncInAsyncOk = await tryCatch(() => "sync-ok");
  assert.strictEquals(syncInAsyncOk.value, "sync-ok");

  const asyncDefaultFail = await tryCatch(async () => {
    throw "boom";
  });
  if (!isFail(asyncDefaultFail)) assert.fail("expected Fail");
  assert.strictEquals(UnhandledError.is(asyncDefaultFail.error), true);
  assert.strictEquals(asyncDefaultFail.error.cause, "boom");

  const asyncMappedFail = await tryCatch(
    async () => {
      throw new RangeError("bad");
    },
    (thrown) => new DomainErr({ detail: (thrown as Error).message }),
  );
  if (!isFail(asyncMappedFail)) assert.fail("expected Fail");
  assert.strictEquals(DomainErr.is(asyncMappedFail.error), true);
  assert.strictEquals(asyncMappedFail.error.detail, "bad");

  const panicInAsync = await assert.rejects(
    () =>
      tryCatch(async () => {
        throw new Panic("fatal");
      }),
    Panic,
  );
  assert.strictEquals(panicInAsync.message, "fatal");

  await assert.rejects(
    () =>
      tryCatch(
        async () => {
          throw new Error("x");
        },
        () => {
          throw new Error("mapper broke");
        },
      ),
    Panic,
  );

  // tryCatchSync
  const syncOk = tryCatchSync(() => 456);
  assert.strictEquals(syncOk.value, 456);

  const syncDefaultFail = tryCatchSync(() => {
    throw 42;
  });
  if (!isFail(syncDefaultFail)) assert.fail("expected Fail");
  assert.strictEquals(UnhandledError.is(syncDefaultFail.error), true);
  assert.strictEquals(syncDefaultFail.error.cause, 42);

  const syncMappedFail = tryCatchSync(
    () => {
      throw new Error("oops");
    },
    (e) => new DomainErr({ detail: (e as Error).message }),
  );
  assert.strictEquals(DomainErr.is(syncMappedFail.error), true);

  assert.throws(
    () =>
      tryCatchSync(() => {
        throw new Panic("sync fatal");
      }),
    Panic,
  );

  // Returning a Promise from tryCatchSync must throw Panic without leaking an unhandled rejection.
  assert.throws(
    () =>
      tryCatchSync((() => Promise.reject(new Error("late rejection"))) as unknown as () => number),
    Panic,
  );
  await Promise.resolve();
});

test("gen() sync & async, step(), TaggedError yield, deterministic cleanup, and invariant Panics", async () => {
  // Helper generator using exported `step`.
  function* helperStep(n: number) {
    const val = yield* step(n > 0 ? ok(n * 2) : fail(new SecondaryErr()));
    return val + 1;
  }

  const syncCleanup: string[] = [];
  const syncOkRes = gen(function* ($) {
    using _res = {
      [Symbol.dispose]() {
        syncCleanup.push("using");
      },
    };
    const a = yield* $(ok(10));
    const b = yield* helperStep(5);
    return ok(a + b);
  });
  assert.strictEquals(syncOkRes.value, 21);
  assert.equals(syncCleanup, ["using"]);

  // Short-circuit via Fail and directly via TaggedError triggers finally & using deterministically.
  const shortCircuitEvents: string[] = [];
  const shortRes = gen(function* ($) {
    using _d = {
      [Symbol.dispose]() {
        shortCircuitEvents.push("disposed");
      },
    };
    try {
      const a = yield* $(ok(5));
      assert.strictEquals(a, 5);
      yield* $(new DomainErr({ detail: "early" }));
      shortCircuitEvents.push("unreachable");
      return ok(0);
    } finally {
      shortCircuitEvents.push("finally");
    }
  });
  if (!isFail(shortRes)) assert.fail("expected Fail");
  assert.strictEquals(DomainErr.is(shortRes.error), true);
  assert.strictEquals(shortRes.error.detail, "early");
  assert.equals(shortCircuitEvents, ["finally", "disposed"]);

  // Async gen with Promise<Result>, await using, and finally cleanup on short-circuit.
  const asyncEvents: string[] = [];
  const asyncRes = await gen(async function* ($) {
    await using _asyncRes = {
      async [Symbol.asyncDispose]() {
        await Promise.resolve();
        asyncEvents.push("asyncDispose");
      },
    };
    try {
      const first = yield* $(Promise.resolve(ok(20)));
      assert.strictEquals(first, 20);
      yield* $(Promise.resolve(fail(new SecondaryErr({ message: "async-fail" }))));
      asyncEvents.push("unreachable");
      return ok("done");
    } finally {
      asyncEvents.push("finally");
    }
  });
  assert.strictEquals(isFail(asyncRes), true);
  assert.strictEquals(SecondaryErr.is(asyncRes.error), true);
  assert.equals(asyncEvents, ["finally", "asyncDispose"]);

  // Bare `yield fail(e)` without `$` triggers cleanup and throws Panic.
  let bareCleaned = false;
  const bareErr = assert.throws(
    () =>
      gen(function* () {
        try {
          yield fail("raw") as unknown as never;
          return ok(1);
        } finally {
          bareCleaned = true;
        }
      }),
    Panic,
  );
  assert.strictEquals(bareCleaned, true);
  assert.strictEquals(isPanic(bareErr), true);

  let asyncBareCleaned = false;
  await assert.rejects(
    () =>
      gen(async function* () {
        try {
          yield fail("raw-async") as unknown as never;
          return ok(1);
        } finally {
          asyncBareCleaned = true;
        }
      }),
    Panic,
  );
  assert.strictEquals(asyncBareCleaned, true);

  // Returning a non-Result throws/rejects Panic.
  assert.throws(
    () => gen((function* () {
      return 42;
    }) as unknown as () => Generator<never, ResultType<number, never>, unknown>),
    Panic,
  );
  await assert.rejects(
    () =>
      gen((async function* () {
        return "not-a-result";
      }) as unknown as () => AsyncGenerator<never, ResultType<string, never>, unknown>),
    Panic,
  );
});

test("allSync, allSettledSync, and partitionSync handle tuples, iterables, records, and short-circuiting", () => {
  const tupleOk = allSync([ok(1), ok("two"), ok(true)] as const);
  assert.equals(tupleOk.value, [1, "two", true]);

  const iterOk = allSync(new Set([ok(10), ok(20)]));
  assert.equals(iterOk.value, [10, 20]);

  const recOk = allSync({ a: ok(1), b: ok("x") });
  assert.equals(recOk.value, { a: 1, b: "x" });

  const emptyRec = allSync({});
  assert.equals(emptyRec.value, {});

  const tupleFail = allSync([ok(1), fail("first-err"), fail("second-err")] as const);
  assert.strictEquals(tupleFail.error, "first-err");

  const recFail = allSync({ a: ok(1), b: fail("rec-err"), c: ok(3) });
  assert.strictEquals(recFail.error, "rec-err");

  const mixed = [ok(1), fail("e1"), ok(2), fail("e2")];
  const settled = allSettledSync(mixed);
  assert.strictEquals(settled.length, 4);
  assert.strictEquals(settled[0].value, 1);
  assert.strictEquals(settled[1].error, "e1");
  assert.strictEquals(settled[2].value, 2);
  assert.strictEquals(settled[3].error, "e2");

  const partitioned = partitionSync(mixed);
  assert.equals(partitioned.ok, [1, 2]);
  assert.equals(partitioned.errors, ["e1", "e2"]);
});

test("all, allSettled, and partition handle lazy tasks, concurrency bounds, pre-started promises, and sibling cancellation", async () => {
  // Bounded concurrency on lazy tasks.
  let inFlight = 0;
  let maxObserved = 0;
  const tasks = [1, 2, 3, 4, 5].map(
    (n) => async (_signal: CancellationSignal) => {
      inFlight += 1;
      if (inFlight > maxObserved) maxObserved = inFlight;
      await Promise.resolve();
      await Promise.resolve();
      inFlight -= 1;
      return ok(n * 10);
    },
  );
  const boundedRes = await all(tasks, { concurrency: 2 });
  assert.equals(boundedRes.value, [10, 20, 30, 40, 50]);
  assert.ok(maxObserved <= 2, `expected <= 2 in flight, got ${maxObserved}`);

  // Record & tuple forms.
  const recRes = await all({
    user: async () => ok({ name: "ada" }),
    count: async () => ok(7),
  });
  assert.equals(recRes.value, { user: { name: "ada" }, count: 7 });

  const tupleRes = await all([async () => ok(1), async () => ok("a")] as const);
  assert.equals(tupleRes.value, [1, "a"]);

  const emptyRecRes = await all({});
  assert.equals(emptyRecRes.value, {});

  // Fail-fast cancels sibling task signals.
  let siblingAborted = false;
  const failFastRes = await all([
    async (signal) => {
      signal.onCancel(() => {
        siblingAborted = true;
      });
      await Promise.resolve();
      await Promise.resolve();
      return ok("slow");
    },
    async () => fail("fast-fail"),
  ]);
  assert.strictEquals(failFastRes.error, "fast-fail");
  assert.strictEquals(siblingAborted, true);

  // Pre-started promises work without concurrency and reject concurrency option with TypeError.
  const preTuple = await all([Promise.resolve(ok(1)), Promise.resolve(ok("b"))] as const);
  assert.equals(preTuple.value, [1, "b"]);

  await assert.rejects(
    () =>
      all(
        [Promise.resolve(ok(1)), Promise.resolve(ok(2))],
        { concurrency: 1 } as unknown as { readonly signal?: AbortSignalLike },
      ),
    TypeError,
  );

  // allSettled and partition.
  const settledAsync = await allSettled([
    async () => ok(10),
    async () => fail("bad-1"),
    async () => ok(20),
  ]);
  assert.strictEquals(settledAsync.length, 3);
  assert.strictEquals(settledAsync[0].value, 10);
  assert.strictEquals(settledAsync[1].error, "bad-1");
  assert.strictEquals(settledAsync[2].value, 20);

  const partAsync = await partition([
    Promise.resolve(ok("x")),
    Promise.resolve(fail(1)),
    Promise.resolve(ok("y")),
    Promise.resolve(fail(2)),
  ]);
  assert.equals(partAsync.ok, ["x", "y"]);
  assert.equals(partAsync.errors, [1, 2]);
});
