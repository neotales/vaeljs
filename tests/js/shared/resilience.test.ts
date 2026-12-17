import test from "vael:test";
import assert from "vael:assert";
import { CancelledError, TimeoutError } from "vael:error";
import { isFail, isOk, fail, ok, type Result } from "vael:results";
import { CancellationSource, Deferred, sleep } from "vael:concurrency";
import * as resilienceNs from "vael:resilience";
import * as resilienceHttpNs from "vael:resilience/http";
import {
  Bulkhead,
  CircuitBreaker,
  Delay,
  ManualClock,
  Pipeline,
  Policy,
  RateLimiter,
  ResilienceError,
  SystemClock,
  outcomeToResult,
  retry,
  retrySync,
  type Outcome,
  type ResilienceEvent,
} from "vael:resilience";
import { mayRetryMethod, retryAfter, retryStatus } from "vael:resilience/http";

const EXPECTED_RESILIENCE_EXPORTS = [
  "Bulkhead",
  "CircuitBreaker",
  "Delay",
  "ManualClock",
  "Pipeline",
  "Policy",
  "RateLimiter",
  "ResilienceError",
  "SystemClock",
  "outcomeToResult",
  "retry",
  "retrySync",
] as const;

const EXPECTED_HTTP_EXPORTS = ["mayRetryMethod", "retryAfter", "retryStatus"] as const;

test("vael:resilience and vael:resilience/http export exact symbols and match frozen registries", () => {
  const resKeys = Object.keys(resilienceNs).sort();
  assert.equals(resKeys, [...EXPECTED_RESILIENCE_EXPORTS].sort());
  assert.strictEquals(resKeys.length, 12);
  assert.strictEquals("default" in resilienceNs, false);

  const resReg = Vael.getBuiltInModule("vael:resilience");
  assert.strictEquals(Object.isFrozen(resReg), true);
  assert.equals(Object.keys(resReg).sort(), [...EXPECTED_RESILIENCE_EXPORTS].sort());
  assert.strictEquals(Pipeline, resReg.Pipeline);
  assert.strictEquals(Policy, resReg.Policy);
  assert.strictEquals(CircuitBreaker, resReg.CircuitBreaker);
  assert.strictEquals(retry, resReg.retry);

  const httpKeys = Object.keys(resilienceHttpNs).sort();
  assert.equals(httpKeys, [...EXPECTED_HTTP_EXPORTS].sort());
  assert.strictEquals(httpKeys.length, 3);
  assert.strictEquals("default" in resilienceHttpNs, false);

  const httpReg = Vael.getBuiltInModule("vael:resilience/http");
  assert.strictEquals(Object.isFrozen(httpReg), true);
  assert.equals(Object.keys(httpReg).sort(), [...EXPECTED_HTTP_EXPORTS].sort());
  assert.strictEquals(retryStatus, httpReg.retryStatus);
  assert.strictEquals(mayRetryMethod, httpReg.mayRetryMethod);
  assert.strictEquals(retryAfter, httpReg.retryAfter);
});

test("SystemClock is monotonic and ManualClock supports initialMs, advance, set, and validation", () => {
  const t1 = SystemClock.nowMs();
  const t2 = SystemClock.nowMs();
  assert.strictEquals(typeof t1, "number");
  assert.ok(t1 >= 0);
  assert.ok(t2 >= t1);

  const clock = new ManualClock(100);
  assert.strictEquals(clock.nowMs(), 100);
  clock.advance(25);
  assert.strictEquals(clock.nowMs(), 125);
  clock.set(500);
  assert.strictEquals(clock.nowMs(), 500);

  assert.throws(() => new ManualClock(-1), RangeError);
  assert.throws(() => new ManualClock(Number.NaN), RangeError);
  assert.throws(() => new ManualClock(Number.POSITIVE_INFINITY), RangeError);
  assert.throws(() => clock.advance(-5), RangeError);
  assert.throws(() => clock.advance(Number.NaN), RangeError);
  assert.throws(() => clock.set(-1), RangeError);
  assert.throws(() => clock.set(Number.NaN), RangeError);
});

test("Delay builders validate policies and produce deterministic delays including jitteredExponential", () => {
  const fixed = Delay.fixed(25);
  assert.equals(fixed, { kind: "fixed", ms: 25 });

  const exp = Delay.exponential({ baseMs: 10, maxMs: 35 });
  assert.equals(exp, { kind: "exponential", baseMs: 10, maxMs: 35 });

  const jitter = Delay.jitteredExponential({
    baseMs: 10,
    maxMs: 100,
    random: () => 0.5,
  });
  assert.strictEquals(jitter.kind, "jittered_exponential");

  // Verify exact backoff sequences via retrySync + custom sync sleeper + onRetry.
  const expDelays: number[] = [];
  retrySync(() => fail("err"), {
    maxAttempts: 4,
    delay: exp,
    sleeper: () => {},
    onRetry: (_attempt, delayMs) => expDelays.push(delayMs),
  });
  assert.equals(expDelays, [10, 20, 35]);

  // jitteredExponential: min(maxMs, base + (ceiling - base) * 0.5)
  // attempt 1: ceiling=30 -> 10 + (30-10)*0.5 = 20
  // attempt 2: ceiling=20*3=60 -> 10 + (60-10)*0.5 = 35
  // attempt 3: ceiling=35*3=105 -> min(100, 10 + (105-10)*0.5 = 57.5) = 57.5
  const jitterDelays: number[] = [];
  retrySync(() => fail("err"), {
    maxAttempts: 4,
    delay: jitter,
    sleeper: () => {},
    onRetry: (_attempt, delayMs) => jitterDelays.push(delayMs),
  });
  assert.equals(jitterDelays, [20, 35, 57.5]);

  const invalidFixed = assert.throws(() => Delay.fixed(-1), ResilienceError);
  assert.strictEquals(invalidFixed.code, "VAEL_RESILIENCE_INVALID_POLICY");
  assert.throws(() => Delay.exponential({ baseMs: -1, maxMs: 10 }), ResilienceError);
  assert.throws(
    () =>
      Delay.jitteredExponential({
        baseMs: 10,
        maxMs: 20,
        random: "not-fn" as unknown as () => number,
      }),
    ResilienceError,
  );
});

test("CircuitBreaker consecutive & rate modes, single half_open probe, isolate/reset, and cancellation", async () => {
  const clock = new ManualClock(1000);
  const breaker = new CircuitBreaker({ threshold: 2, breakForMs: 500, clock });
  assert.strictEquals(breaker.state, "closed");

  // Caller cancellation must never trip the breaker.
  const cancelSrc = new CancellationSource();
  cancelSrc.cancel("abort");
  const cancelledOut = breaker.executeSync(() => fail("ignored"), { signal: cancelSrc.signal });
  assert.strictEquals(cancelledOut.kind, "cancelled");
  assert.strictEquals(breaker.state, "closed");

  // 2 handled failures trip to open.
  assert.strictEquals(breaker.executeSync(() => fail("e1")).kind, "failure");
  assert.strictEquals(breaker.state, "closed");
  assert.strictEquals(breaker.executeSync(() => fail("e2")).kind, "failure");
  assert.strictEquals(breaker.state, "open");

  const openReject = breaker.executeSync(() => ok(1));
  assert.equals(openReject, { kind: "rejected", reason: "breaker_open", attempt: 0 });

  // Advance clock -> single half_open probe admitted; concurrent second call rejected breaker_open.
  clock.advance(500);
  const probeEntered = new Deferred<void>();
  const probeGate = new Deferred<void>();
  const probePromise = breaker.execute(async () => {
    probeEntered.resolve();
    await probeGate.promise;
    return ok("probe-ok");
  });
  await probeEntered.promise;
  assert.strictEquals(breaker.state, "half_open");

  const concurrentWhileProbing = await breaker.execute(async () => ok("blocked"));
  assert.equals(concurrentWhileProbing, {
    kind: "rejected",
    reason: "breaker_open",
    attempt: 0,
  });

  probeGate.resolve();
  const probeResult = await probePromise;
  assert.strictEquals(probeResult.kind, "success");
  assert.strictEquals(breaker.state, "closed");

  // Re-open on failed half_open probe.
  breaker.executeSync(() => fail("a"));
  breaker.executeSync(() => fail("b"));
  assert.strictEquals(breaker.state, "open");
  clock.advance(500);
  const failedProbe = breaker.executeSync(() => fail("probe-fail"));
  assert.strictEquals(failedProbe.kind, "failure");
  assert.strictEquals(breaker.state, "open");

  // isolate() stays open regardless of clock advancement until reset().
  breaker.reset();
  assert.strictEquals(breaker.state, "closed");
  breaker.isolate();
  assert.strictEquals(breaker.state, "open");
  clock.advance(100_000);
  assert.strictEquals(breaker.executeSync(() => ok(1)).kind, "rejected");
  breaker.reset();
  assert.strictEquals(breaker.state, "closed");
  assert.strictEquals(breaker.executeSync(() => ok(1)).kind, "success");

  // Rate mode: minimumCalls=4, windowSize=4, failureRateThreshold=0.5.
  const rateBreaker = new CircuitBreaker({
    mode: "rate",
    failureRateThreshold: 0.5,
    minimumCalls: 4,
    windowSize: 4,
    breakForMs: 100,
    clock,
  });
  assert.strictEquals(rateBreaker.executeSync(() => ok(1)).kind, "success");
  assert.strictEquals(rateBreaker.executeSync(() => fail("f1")).kind, "failure");
  assert.strictEquals(rateBreaker.executeSync(() => ok(2)).kind, "success");
  assert.strictEquals(rateBreaker.state, "closed");
  // 4th call fails -> 2/4 = 0.5 >= 0.5 -> opens!
  assert.strictEquals(rateBreaker.executeSync(() => fail("f2")).kind, "failure");
  assert.strictEquals(rateBreaker.state, "open");
});

test("Bulkhead enforces maxInFlight, FIFO maxQueue, cancellation, bulkhead_full, and executeSync", async () => {
  const bulkhead = new Bulkhead({ maxInFlight: 1, maxQueue: 1 });
  assert.strictEquals(bulkhead.maxInFlight, 1);
  assert.strictEquals(bulkhead.maxQueue, 1);

  const p1 = bulkhead.tryAcquire();
  assert(p1 !== null);
  assert.strictEquals(bulkhead.inFlight, 1);
  assert.strictEquals(bulkhead.tryAcquire(), null);
  assert.strictEquals(bulkhead.executeSync(() => ok(1)).kind, "rejected");

  // Queued waiter #1 takes the single queue slot.
  let queuedResolved = false;
  const queuedP = bulkhead.acquire().then((p) => {
    queuedResolved = true;
    return p;
  });
  assert.strictEquals(bulkhead.queued, 1);

  // Queue is now full -> immediate rejection with VAEL_RESILIENCE_REJECTED / bulkhead_full.
  const fullErr = await assert.rejects(() => bulkhead.acquire(), ResilienceError);
  assert.strictEquals(fullErr.code, "VAEL_RESILIENCE_REJECTED");
  assert.strictEquals(fullErr.reason, "bulkhead_full");

  const execFull = await bulkhead.execute(async () => ok(1));
  assert.equals(execFull, { kind: "rejected", reason: "bulkhead_full", attempt: 0 });

  // Release p1 -> queued waiter acquires; cancel queued test.
  assert.strictEquals(queuedResolved, false);
  p1.release();
  const p2 = await queuedP;
  assert.strictEquals(queuedResolved, true);

  const cancelSrc = new CancellationSource();
  const cancelledWait = bulkhead.acquire({ signal: cancelSrc.signal });
  cancelSrc.cancel("abort-bh");
  await assert.rejects(() => cancelledWait, CancelledError);

  p2.release();
  assert.strictEquals(bulkhead.inFlight, 0);
  assert.strictEquals(bulkhead.queued, 0);

  const okExec = await bulkhead.execute(async () => ok("done"));
  assert.equals(okExec, { kind: "success", value: "done", attempt: 1 });
});

test("RateLimiter supports tokenBucket and fixedWindow with ManualClock, custom sleeper, real timers, and validation", async () => {
  const clock = new ManualClock(0);
  const tb = RateLimiter.tokenBucket({
    capacity: 3,
    refill: 2,
    intervalMs: 100,
    clock,
  });

  assert.strictEquals(tb.tryAcquire(2), true);
  assert.strictEquals(tb.tryAcquire(2), false);
  assert.strictEquals(tb.tryAcquire(1), true);
  assert.strictEquals(tb.tryAcquire(1), false);

  // Acquire with ManualClock + custom sleeper advancing clock.
  const sleeps: number[] = [];
  await tb.acquire({
    cost: 2,
    sleeper: async (ms) => {
      sleeps.push(ms);
      clock.advance(ms);
    },
  });
  assert.equals(sleeps, [100]);

  // Fixed window.
  const fw = RateLimiter.fixedWindow({ limit: 2, windowMs: 100, clock });
  assert.strictEquals(fw.tryAcquire(1), true);
  assert.strictEquals(fw.tryAcquire(1), true);
  assert.strictEquals(fw.tryAcquire(1), false);
  clock.advance(100);
  assert.strictEquals(fw.tryAcquire(2), true);

  // Real timer wait on tokenBucket.
  const realTb = RateLimiter.tokenBucket({ capacity: 1, refill: 1, intervalMs: 5 });
  assert.strictEquals(realTb.tryAcquire(1), true);
  await realTb.acquire({ cost: 1 });

  // Validation errors.
  const badCost = assert.throws(() => tb.tryAcquire(4), ResilienceError);
  assert.strictEquals(badCost.code, "VAEL_RESILIENCE_INVALID_POLICY");
  assert.throws(() => tb.tryAcquire(0), ResilienceError);
});

test("Pipeline enforces outermost-first ordering, idempotency, classify, events, fallback, hedge, timeout, and executeSync", async () => {
  const clock = new ManualClock(0);
  const breaker = new CircuitBreaker({ threshold: 5, breakForMs: 1000, clock });
  const bulkhead = new Bulkhead({ maxInFlight: 2 });
  const limiter = RateLimiter.tokenBucket({ capacity: 10, refill: 10, intervalMs: 1000, clock });

  const events: ResilienceEvent[] = [];
  const fullPipeline = new Pipeline([
    Policy.fallback(() => ok("fallback-val")),
    Policy.timeout(5000),
    Policy.retry({ maxAttempts: 3, delay: Delay.fixed(1) }),
    Policy.breaker(breaker),
    Policy.bulkhead(bulkhead),
    Policy.rateLimit(limiter),
  ]);

  // Outermost-first ordering: Policy.fallback before Policy.retry lets retry run first,
  // whereas placing Policy.fallback inside Policy.retry intercepts attempt 1 immediately.
  let innerFallbackAttempts = 0;
  const innerFallbackPipe = new Pipeline([
    Policy.retry({ maxAttempts: 3, delay: Delay.fixed(1) }),
    Policy.fallback(() => ok("inner-fallback")),
  ]);
  const innerFallbackOut = await innerFallbackPipe.execute(
    async () => {
      innerFallbackAttempts += 1;
      return fail("transient");
    },
    { idempotent: true },
  );
  assert.strictEquals(innerFallbackAttempts, 1);
  assert.equals(innerFallbackOut, { kind: "success", value: "inner-fallback", attempt: 1 });

  // Idempotency gate rejects without invoking operation; outermost fallback converts handled rejection.
  let invoked = false;
  const noFallbackRetryPipe = new Pipeline([
    Policy.timeout(5000),
    Policy.retry({ maxAttempts: 3, delay: Delay.fixed(1) }),
    Policy.breaker(breaker),
    Policy.bulkhead(bulkhead),
    Policy.rateLimit(limiter),
  ]);
  const nonIdem = await noFallbackRetryPipe.execute(async () => {
    invoked = true;
    return ok("never");
  });
  assert.strictEquals(invoked, false);
  assert.equals(nonIdem, { kind: "rejected", reason: "not_idempotent", attempt: 0 });

  // Retry succeeds on 2nd attempt; fallback is not triggered on success; throwing observer is isolated.
  let attempts = 0;
  const retrySuccess = await fullPipeline.execute(
    async () => {
      attempts += 1;
      return attempts < 2 ? fail("transient") : ok("recovered");
    },
    {
      idempotent: true,
      clock,
      onEvent: (ev) => {
        events.push(ev);
        if (ev.reason === "retry") {
          throw new Error("observer bug ignored");
        }
      },
    },
  );
  assert.equals(retrySuccess, { kind: "success", value: "recovered", attempt: 2 });
  assert.strictEquals(events.some((e) => e.reason === "retry"), true);
  assert.strictEquals(events.some((e) => e.reason === "completed"), true);

  // classify: "unhandled" bypasses retry and fallback.
  let unhandledAttempts = 0;
  const unhandledOut = await fullPipeline.execute(
    async () => {
      unhandledAttempts += 1;
      return fail("fatal-domain");
    },
    {
      idempotent: true,
      clock,
      classify: (item) =>
        item.kind === "failure" && item.error === "fatal-domain" ? "unhandled" : "handled",
    },
  );
  assert.strictEquals(unhandledAttempts, 1);
  assert.equals(unhandledOut, {
    kind: "failure",
    error: "fatal-domain",
    class: "unhandled",
    attempt: 1,
  });

  // Policy.fallback: sync & async, raw value vs Result, never called on success or cancelled.
  let fbCalled = false;
  const rawFallbackPipe = new Pipeline([
    Policy.fallback(async (out) => {
      fbCalled = true;
      return `raw:${out.kind}`;
    }),
  ]);
  const fbOk = await rawFallbackPipe.execute(async () => ok("direct"));
  assert.strictEquals(fbCalled, false);
  assert.strictEquals(fbOk.kind, "success");

  const cancelSrc = new CancellationSource();
  cancelSrc.cancel("caller-stop");
  const fbCancelled = await rawFallbackPipe.execute(async () => fail("e"), {
    signal: cancelSrc.signal,
  });
  assert.strictEquals(fbCalled, false);
  assert.strictEquals(fbCancelled.kind, "cancelled");

  const fbTriggered = await rawFallbackPipe.execute(async () => fail("boom"));
  assert.strictEquals(fbCalled, true);
  assert.equals(fbTriggered, { kind: "success", value: "raw:failure", attempt: 1 });

  const failFallbackPipe = new Pipeline([
    Policy.fallback(() => fail("fallback-err")),
  ]);
  const fbFailOut = failFallbackPipe.executeSync(() => fail("orig-err"));
  assert.equals(fbFailOut, {
    kind: "failure",
    error: "fallback-err",
    class: "handled",
    attempt: 1,
  });

  // Policy.hedge: async winner cancels loser; executeSync returns rejected: async_only.
  const hedgePipe = new Pipeline([Policy.hedge({ maxHedges: 2, delayMs: 1 })]);
  let firstHedgeCancelled = false;
  const firstHedgeCleaned = new Deferred<void>();
  let hedgeIdx = 0;
  const hedgeOut = await hedgePipe.execute(
    async (signal) => {
      hedgeIdx += 1;
      if (hedgeIdx === 1) {
        signal.onCancel(() => {
          firstHedgeCancelled = true;
          firstHedgeCleaned.resolve();
        });
        await sleep(60_000, { signal });
        return ok("slow");
      }
      return ok("fast-hedge");
    },
    { idempotent: true },
  );
  await firstHedgeCleaned.promise;
  assert.strictEquals(firstHedgeCancelled, true);
  assert.strictEquals(hedgeOut.kind, "success");
  if (hedgeOut.kind === "success") {
    assert.strictEquals(hedgeOut.value, "fast-hedge");
  }

  const syncHedgeOut = (
    hedgePipe as unknown as {
      executeSync: (op: () => Result<number, string>) => Outcome<number, string>;
    }
  ).executeSync(() => ok(1));
  assert.equals(syncHedgeOut, { kind: "rejected", reason: "async_only", attempt: 0 });

  // Policy.timeout with real timer and with ManualClock + custom sleeper.
  const realTimeoutPipe = new Pipeline([Policy.timeout(10)]);
  const realTimedOut = await realTimeoutPipe.execute(async (signal) => {
    await sleep(60_000, { signal });
    return ok("never");
  });
  assert.equals(realTimedOut, { kind: "timed_out", timeoutMs: 10, attempt: 1 });

  const manualTimeoutClock = new ManualClock(0);
  const manualTimeoutPipe = new Pipeline([Policy.timeout(50)]);
  const manualTimedOut = await manualTimeoutPipe.execute(
    async (signal) => {
      const d = new Deferred<Result<string, never>>();
      signal.onCancel(() => d.resolve(ok("aborted")));
      return d.promise;
    },
    {
      clock: manualTimeoutClock,
      sleeper: async (ms) => {
        manualTimeoutClock.advance(ms);
      },
    },
  );
  assert.equals(manualTimedOut, { kind: "timed_out", timeoutMs: 50, attempt: 1 });

  // executeSync with sync sleeper and missing sync sleeper error.
  const syncRetryPipe = new Pipeline([
    Policy.retry({ maxAttempts: 3, delay: Delay.fixed(15) }),
  ]);
  assert.throws(
    () => syncRetryPipe.executeSync(() => fail("e"), { idempotent: true }),
    ResilienceError,
  );
  let syncAttempts = 0;
  const syncSlept: number[] = [];
  const syncRes = syncRetryPipe.executeSync(
    () => {
      syncAttempts += 1;
      return syncAttempts < 3 ? fail("e") : ok("sync-ok");
    },
    {
      idempotent: true,
      sleeper: (ms) => syncSlept.push(ms),
    },
  );
  assert.equals(syncRes, { kind: "success", value: "sync-ok", attempt: 3 });
  assert.equals(syncSlept, [15, 15]);
});

test("standalone retry, retrySync, and outcomeToResult handle budgets, cancellation, and all 5 outcome kinds", async () => {
  // Standalone retry needs no idempotent flag, supports real timers + custom sleeper + budgetMs.
  let count = 0;
  const resReal = await retry(
    async ({ attempt }) => {
      count += 1;
      assert.strictEquals(attempt, count);
      return attempt < 2 ? fail("again") : ok("yay");
    },
    { maxAttempts: 3, delay: Delay.fixed(2) },
  );
  assert.strictEquals(resReal.value, "yay");

  // budgetMs stops further retries once elapsed >= budgetMs.
  const clock = new ManualClock(0);
  let budgetCalls = 0;
  const budgetRes = await retry(
    async () => {
      budgetCalls += 1;
      return fail(`fail-${budgetCalls}`);
    },
    {
      maxAttempts: 5,
      delay: Delay.fixed(10),
      budgetMs: 15,
      clock,
      sleeper: async (ms) => {
        clock.advance(ms);
      },
    },
  );
  // attempt 1 (elapsed 0 < 15) -> sleep 10 (0 + 10 < 15 fits) -> attempt 2 (elapsed 10 < 15) ->
  // next delay 10 would end at 20 >= 15, so the fits gate stops before the second sleep!
  assert.strictEquals(budgetCalls, 2);
  assert.strictEquals(budgetRes.error, "fail-2");

  // shouldRetry + cancellation in retry.
  let shouldCalls = 0;
  const filteredRes = retrySync(
    () => {
      shouldCalls += 1;
      return fail(shouldCalls === 1 ? "retryable" : "fatal");
    },
    {
      maxAttempts: 5,
      delay: Delay.fixed(0),
      shouldRetry: (err) => err === "retryable",
    },
  );
  assert.strictEquals(shouldCalls, 2);
  assert.strictEquals(filteredRes.error, "fatal");

  const cancelSrc = new CancellationSource();
  cancelSrc.cancel("stop-retry");
  const cancelledErr = await assert.rejects(
    () =>
      retry(
        async () => ok("never"),
        { maxAttempts: 3, delay: Delay.fixed(10), signal: cancelSrc.signal },
      ),
    CancelledError,
  );
  assert.strictEquals(cancelledErr.reason, "stop-retry");

  // Cancelling during a long backoff sleep settles promptly without hanging.
  const midSleepCancel = new CancellationSource();
  const tStart = Date.now();
  const midSleepErr = await assert.rejects(
    () =>
      retry(
        async () => fail("retry-me"),
        {
          maxAttempts: 3,
          delay: Delay.fixed(60_000),
          signal: midSleepCancel.signal,
          onRetry: () => {
            midSleepCancel.cancel("abort-backoff");
          },
        },
      ),
    CancelledError,
  );
  assert.strictEquals(midSleepErr.reason, "abort-backoff");
  assert.ok(Date.now() - tStart < 5000);

  // outcomeToResult covers all 5 Outcome kinds.
  const rSuccess = outcomeToResult<number, string>({ kind: "success", value: 7, attempt: 1 });
  assert.strictEquals(isOk(rSuccess), true);
  assert.strictEquals(rSuccess.value, 7);

  const rFail = outcomeToResult<number, string>({
    kind: "failure",
    error: "bad",
    class: "handled",
    attempt: 1,
  });
  assert.strictEquals(isFail(rFail), true);
  assert.strictEquals(rFail.error, "bad");

  const rTimedOut = outcomeToResult<number, string>({
    kind: "timed_out",
    timeoutMs: 42,
    attempt: 1,
  });
  assert.strictEquals(isFail(rTimedOut), true);
  assert.strictEquals(TimeoutError.is(rTimedOut.error), true);

  const rCancelled = outcomeToResult<number, string>({
    kind: "cancelled",
    reason: "user",
    attempt: 1,
  });
  assert.strictEquals(isFail(rCancelled), true);
  assert.strictEquals(CancelledError.is(rCancelled.error), true);

  const rRejected = outcomeToResult<number, string>({
    kind: "rejected",
    reason: "rate_limited",
    attempt: 0,
  });
  assert.strictEquals(isFail(rRejected), true);
  assert.strictEquals(rRejected.error instanceof ResilienceError, true);
  if (rRejected.error instanceof ResilienceError) {
    assert.strictEquals(rRejected.error.code, "VAEL_RESILIENCE_REJECTED");
    assert.strictEquals(rRejected.error.reason, "rate_limited");
  }
});

test("vael:resilience/http covers retryStatus, mayRetryMethod, and RFC-compliant retryAfter", () => {
  // retryStatus
  assert.strictEquals(retryStatus(200), false);
  assert.strictEquals(retryStatus(404), false);
  assert.strictEquals(retryStatus(408), true);
  assert.strictEquals(retryStatus(429), true);
  assert.strictEquals(retryStatus(500), true);
  assert.strictEquals(retryStatus(503), true);
  assert.strictEquals(retryStatus(599), true);
  assert.strictEquals(retryStatus(600), false);
  assert.strictEquals(retryStatus(Number.NaN), false);

  // mayRetryMethod
  assert.strictEquals(mayRetryMethod("GET"), true);
  assert.strictEquals(mayRetryMethod(" head "), true);
  assert.strictEquals(mayRetryMethod("Options"), true);
  assert.strictEquals(mayRetryMethod("TRACE"), true);
  assert.strictEquals(mayRetryMethod("PUT"), false);
  assert.strictEquals(mayRetryMethod("PUT", true), true);
  assert.strictEquals(mayRetryMethod("delete", false), false);
  assert.strictEquals(mayRetryMethod("delete", true), true);
  assert.strictEquals(mayRetryMethod("POST", true), false);
  assert.strictEquals(mayRetryMethod("PATCH", true), false);

  // retryAfter: delta-seconds, IMF-fixdate, RFC 850, asctime, past date, maxMs, null/invalid.
  assert.strictEquals(retryAfter(null), null);
  assert.strictEquals(retryAfter(undefined), null);
  assert.strictEquals(retryAfter(""), null);
  assert.strictEquals(retryAfter("not-a-date"), null);
  assert.strictEquals(retryAfter("-5"), null);

  assert.strictEquals(retryAfter("120"), 120_000);
  assert.strictEquals(retryAfter("  120  ", { maxMs: 30_000 }), 30_000);
  assert.strictEquals(retryAfter("0"), 0);

  // Reference: Sun, 06 Nov 1994 08:49:37 GMT
  const baseMs = Date.UTC(1994, 10, 6, 8, 49, 27);
  assert.strictEquals(
    retryAfter("Sun, 06 Nov 1994 08:49:37 GMT", { nowMs: baseMs }),
    10_000,
  );
  assert.strictEquals(
    retryAfter("Sunday, 06-Nov-94 08:49:37 GMT", { nowMs: baseMs }),
    10_000,
  );
  assert.strictEquals(
    retryAfter("Sun Nov  6 08:49:37 1994", { nowMs: baseMs }),
    10_000,
  );
  assert.strictEquals(
    retryAfter("Sun, 06 Nov 1994 08:49:37 GMT", { nowMs: baseMs, maxMs: 4000 }),
    4000,
  );
  // Past date -> null
  assert.strictEquals(
    retryAfter("Sun, 06 Nov 1994 08:49:37 GMT", { nowMs: baseMs + 20_000 }),
    null,
  );
});

test("Wave 6 regressions: Policy.hedge abort/events/deadlines, CircuitBreaker epochs/stale/rate wraparound, timeout clock/bounds, Delay overflow, ManualClock.set monotonic, and branding", async () => {
  // 1. Policy.hedge abort during delayMs after attempt 1 fails settles immediately (no hang).
  const hedgeAbortSrc = new CancellationSource();
  const hedgeGate = new Deferred<void>();
  const hedgeAbortPipe = new Pipeline([Policy.hedge({ maxHedges: 2, delayMs: 60_000 })]);
  let hedgeAttemptCount = 0;
  const startAbort = Date.now();
  const hedgeAbortOut = await hedgeAbortPipe.execute(
    async () => {
      hedgeAttemptCount += 1;
      hedgeGate.resolve();
      return fail("handled-first");
    },
    {
      idempotent: true,
      signal: hedgeAbortSrc.signal,
      sleeper: async (_ms, sig) => {
        hedgeAbortSrc.cancel("abort-during-hedge-delay");
        await new Promise<void>((_resolve, reject) => {
          if (sig.aborted) {
            reject(sig.reason);
            return;
          }
          sig.addEventListener("abort", () => reject(sig.reason), { once: true });
        });
      },
    },
  );
  await hedgeGate.promise;
  assert.strictEquals(hedgeAttemptCount, 1);
  assert.strictEquals(hedgeAbortOut.kind, "cancelled");
  assert.ok(Date.now() - startAbort < 2000);

  // 2. Policy.hedge does NOT emit "hedge" event when attempt 1 wins immediately.
  const winEvents: ResilienceEvent[] = [];
  const immediateHedgePipe = new Pipeline([Policy.hedge({ maxHedges: 2, delayMs: 50 })]);
  const winOut = await immediateHedgePipe.execute(
    async () => ok("fast-win"),
    {
      idempotent: true,
      onEvent: (ev) => winEvents.push(ev),
    },
  );
  assert.strictEquals(winOut.kind, "success");
  assert.strictEquals(
    winEvents.some((e) => e.reason === "hedge"),
    false,
  );

  // 3. Policy.hedge + Policy.timeout + Policy.retry per-branch deadline isolation.
  const branchClock = new ManualClock(0);
  const isolatedPipe = new Pipeline([
    Policy.hedge({ maxHedges: 2, delayMs: 1 }),
    Policy.timeout(100),
    Policy.retry({ maxAttempts: 2, delay: Delay.fixed(0) }),
  ]);
  let branchCalls = 0;
  const isoOut = await isolatedPipe.execute(
    async (signal) => {
      branchCalls += 1;
      if (branchCalls === 1) {
        await new Promise<void>((resolve) => {
          signal.onCancel(() => resolve());
        });
        return fail("slow-1");
      }
      return ok("branch-2-ok");
    },
    {
      idempotent: true,
      clock: branchClock,
      sleeper: async (ms, sig) => {
        if (ms === 1) return;
        await new Promise<void>((_r, reject) => {
          if (sig.aborted) {
            reject(sig.reason);
            return;
          }
          sig.addEventListener("abort", () => reject(sig.reason), { once: true });
        });
      },
    },
  );
  assert.strictEquals(isoOut.kind, "success");

  // 4. CircuitBreaker stale pre-open success does NOT close an open breaker.
  const staleBreaker = new CircuitBreaker({ threshold: 1, breakForMs: 500 });
  const b1Entered = new Deferred<void>();
  const b1Release = new Deferred<void>();
  const b2Done = new Deferred<void>();
  const call1 = staleBreaker.execute(async () => {
    b1Entered.resolve();
    await b1Release.promise;
    return ok("stale-success");
  });
  await b1Entered.promise;
  const call2 = staleBreaker.execute(async () => {
    b2Done.resolve();
    return fail("trip-open");
  });
  await call2;
  assert.strictEquals(staleBreaker.state, "open");
  b1Release.resolve();
  await call1;
  assert.strictEquals(staleBreaker.state, "open");

  // 5. CircuitBreaker reset() epoch isolation, half_open probe throw releasing lock, and rate mode ring-buffer wraparound.
  const epochClock = new ManualClock(0);
  const epochBreaker = new CircuitBreaker({ threshold: 1, breakForMs: 100, clock: epochClock });
  epochBreaker.executeSync(() => fail("trip"));
  assert.strictEquals(epochBreaker.state, "open");
  epochClock.advance(100);
  const probeStarted = new Deferred<void>();
  const probeRelease = new Deferred<void>();
  const oldProbe = epochBreaker.execute(async () => {
    probeStarted.resolve();
    await probeRelease.promise;
    return fail("old-probe-fail");
  });
  await probeStarted.promise;
  assert.strictEquals(epochBreaker.state, "half_open");
  epochBreaker.reset();
  assert.strictEquals(epochBreaker.state, "closed");
  probeRelease.resolve();
  await oldProbe;
  assert.strictEquals(epochBreaker.state, "closed");

  // Throwing probe in half_open releases probe lock cleanly.
  epochBreaker.executeSync(() => fail("trip-2"));
  epochClock.advance(100);
  await assert.rejects(
    () =>
      epochBreaker.execute(async () => {
        throw new Error("probe-threw");
      }),
    Error,
  );
  const nextProbe = epochBreaker.executeSync(() => ok("recovered"));
  assert.strictEquals(nextProbe.kind, "success");
  assert.strictEquals(epochBreaker.state, "closed");

  // Rate mode ring-buffer wraparound (> windowSize calls).
  const wrapBreaker = new CircuitBreaker({
    mode: "rate",
    failureRateThreshold: 0.5,
    minimumCalls: 3,
    windowSize: 3,
    breakForMs: 100,
    clock: epochClock,
  });
  // First 3 calls: [fail, ok, ok] -> 1/3 < 0.5 (closed)
  assert.strictEquals(wrapBreaker.executeSync(() => fail("f1")).kind, "failure");
  assert.strictEquals(wrapBreaker.executeSync(() => ok(1)).kind, "success");
  assert.strictEquals(wrapBreaker.executeSync(() => ok(2)).kind, "success");
  assert.strictEquals(wrapBreaker.state, "closed");
  // Next 2 calls: [ok, fail] -> window is [ok, ok, fail] -> 1/3 < 0.5 (closed)
  assert.strictEquals(wrapBreaker.executeSync(() => ok(3)).kind, "success");
  assert.strictEquals(wrapBreaker.executeSync(() => fail("f2")).kind, "failure");
  assert.strictEquals(wrapBreaker.state, "closed");
  // Next call: fail -> window is [ok, fail, fail] -> 2/3 >= 0.5 -> opens!
  assert.strictEquals(wrapBreaker.executeSync(() => fail("f3")).kind, "failure");
  assert.strictEquals(wrapBreaker.state, "open");

  // 6. Policy.timeout + Policy.retry({ clock: ManualClock }) has no clock epoch mismatch.
  const retryClock = new ManualClock(1_000_000);
  const mixClockPipe = new Pipeline([
    Policy.timeout(50),
    Policy.retry({ maxAttempts: 2, delay: Delay.fixed(0), clock: retryClock }),
  ]);
  let mixAttempts = 0;
  const mixOut = await mixClockPipe.execute(
    async () => {
      mixAttempts += 1;
      return mixAttempts < 2 ? fail("first") : ok("second-ok");
    },
    { idempotent: true },
  );
  assert.strictEquals(mixOut.kind, "success");
  assert.strictEquals(mixAttempts, 2);

  // 7. Policy.timeout > 2_147_483_647 and CircuitBreaker windowSize > 100_000 rejected.
  const tooBigTimeout = assert.throws(() => Policy.timeout(3_000_000_000), ResilienceError);
  assert.strictEquals(tooBigTimeout.code, "VAEL_RESILIENCE_INVALID_POLICY");

  const tooBigWin = assert.throws(
    () =>
      new CircuitBreaker({
        mode: "rate",
        failureRateThreshold: 0.5,
        minimumCalls: 1,
        windowSize: 100_001,
        breakForMs: 100,
      }),
    ResilienceError,
  );
  assert.strictEquals(tooBigWin.code, "VAEL_RESILIENCE_INVALID_POLICY");

  // 8. ManualClock.set backwards throws RangeError.
  const monoClock = new ManualClock(100);
  monoClock.set(200);
  assert.throws(() => monoClock.set(150), RangeError);

  // 9. Delay values beyond the timer contract are rejected at construction.
  const hugeDelay = assert.throws(
    () =>
      Delay.jitteredExponential({
        baseMs: Number.MAX_VALUE / 2,
        maxMs: Number.MAX_VALUE,
        random: () => 0,
      }),
    ResilienceError,
  );
  assert.strictEquals(hugeDelay.code, "VAEL_RESILIENCE_INVALID_POLICY");
  const overTimerDelay = assert.throws(() => Delay.fixed(3_000_000_000), ResilienceError);
  assert.strictEquals(overTimerDelay.code, "VAEL_RESILIENCE_INVALID_POLICY");

  // 10. Forged Policy.breaker / bulkhead / rateLimit objects are rejected.
  const forgedBreaker = Object.create(CircuitBreaker.prototype) as CircuitBreaker;
  assert.throws(() => Policy.breaker(forgedBreaker), ResilienceError);
  assert.throws(() => Policy.breaker({} as unknown as CircuitBreaker), ResilienceError);
  assert.throws(() => Policy.bulkhead({} as unknown as Bulkhead), ResilienceError);
  assert.throws(() => Policy.rateLimit({} as unknown as RateLimiter), ResilienceError);

  // 11. Object.prototype.then poisoning does not break executeSync / retrySync returning Result.
  const origThen = (Object.prototype as unknown as { then?: unknown }).then;
  try {
    (Object.prototype as unknown as { then: unknown }).then = () => {};
    const syncOut = new Pipeline([]).executeSync(() => ok(123));
    assert.equals(syncOut, { kind: "success", value: 123, attempt: 1 });
    const syncRetried = retrySync(() => ok("ok"), {
      maxAttempts: 1,
      delay: Delay.fixed(0),
    });
    assert.strictEquals(syncRetried.value, "ok");
  } finally {
    if (origThen === undefined) {
      delete (Object.prototype as unknown as { then?: unknown }).then;
    } else {
      (Object.prototype as unknown as { then?: unknown }).then = origThen;
    }
  }
});

test("breaker and hedge transitions emit kind transition, and retry fits gate stops before an over-budget wait", async () => {
  // Async breaker pipeline: settlement to open, half-open probe admission,
  // and settlement to closed are all `kind: "transition"` events.
  const clock = new ManualClock(0);
  const breaker = new CircuitBreaker({ threshold: 1, breakForMs: 100, clock });
  const events: ResilienceEvent[] = [];
  const onEvent = (ev: ResilienceEvent) => {
    events.push(ev);
  };
  const pipe = new Pipeline([Policy.breaker(breaker)]);
  const tripped = await pipe.execute(async () => fail("e1"), { clock, onEvent });
  assert.strictEquals(tripped.kind, "failure");
  assert.strictEquals(breaker.state, "open");
  assert.ok(
    events.some(
      (e) => e.kind === "transition" && e.reason === "breaker_open" && e.attempt === 1,
    ),
    JSON.stringify(events),
  );

  clock.advance(100);
  const probed = await pipe.execute(async () => ok("probe-ok"), { clock, onEvent });
  assert.strictEquals(probed.kind, "success");
  assert.strictEquals(breaker.state, "closed");
  assert.ok(
    events.some(
      (e) => e.kind === "transition" && e.reason === "breaker_half_open" && e.attempt === 0,
    ),
    JSON.stringify(events),
  );
  assert.ok(
    events.some(
      (e) => e.kind === "transition" && e.reason === "breaker_closed" && e.attempt === 1,
    ),
    JSON.stringify(events),
  );

  // Sync breaker pipeline emits the same transition kinds.
  const syncClock = new ManualClock(0);
  const syncBreaker = new CircuitBreaker({ threshold: 1, breakForMs: 100, clock: syncClock });
  const syncEvents: ResilienceEvent[] = [];
  const syncPipe = new Pipeline([Policy.breaker(syncBreaker)]);
  const syncOpts = {
    clock: syncClock,
    onEvent: (ev: ResilienceEvent) => {
      syncEvents.push(ev);
    },
  };
  assert.strictEquals(syncPipe.executeSync(() => fail("s1"), syncOpts).kind, "failure");
  syncClock.advance(100);
  assert.strictEquals(syncPipe.executeSync(() => ok("s-ok"), syncOpts).kind, "success");
  assert.ok(
    syncEvents.some((e) => e.kind === "transition" && e.reason === "breaker_open"),
    JSON.stringify(syncEvents),
  );
  assert.ok(
    syncEvents.some((e) => e.kind === "transition" && e.reason === "breaker_half_open"),
    JSON.stringify(syncEvents),
  );
  assert.ok(
    syncEvents.some((e) => e.kind === "transition" && e.reason === "breaker_closed"),
    JSON.stringify(syncEvents),
  );

  // Hedge launch is a transition, not a failure.
  const hedgeEvents: ResilienceEvent[] = [];
  const hedgePipe = new Pipeline([Policy.hedge({ maxHedges: 2, delayMs: 1 })]);
  const firstHedgeCleaned = new Deferred<void>();
  let hedgeIdx = 0;
  const hedgeOut = await hedgePipe.execute(
    async (signal) => {
      hedgeIdx += 1;
      if (hedgeIdx === 1) {
        signal.onCancel(() => {
          firstHedgeCleaned.resolve();
        });
        await sleep(60_000, { signal });
        return ok("slow");
      }
      return ok("fast-hedge");
    },
    {
      idempotent: true,
      onEvent: (ev: ResilienceEvent) => {
        hedgeEvents.push(ev);
      },
    },
  );
  await firstHedgeCleaned.promise;
  assert.strictEquals(hedgeOut.kind, "success");
  assert.ok(
    hedgeEvents.some((e) => e.kind === "transition" && e.reason === "hedge"),
    JSON.stringify(hedgeEvents),
  );
  assert.strictEquals(
    hedgeEvents.some((e) => e.kind === "failure" && e.reason === "hedge"),
    false,
  );

  // Retry fits gate: a wait that would end at or past budgetMs is never
  // scheduled, even when elapsed time is still below the budget.
  const fitsClock = new ManualClock(0);
  const fitsSleeps: number[] = [];
  let fitsCalls = 0;
  const fitsRes = await retry(
    async () => {
      fitsCalls += 1;
      return fail(`fits-${fitsCalls}`);
    },
    {
      maxAttempts: 5,
      delay: Delay.fixed(10),
      budgetMs: 10,
      clock: fitsClock,
      sleeper: async (ms) => {
        fitsSleeps.push(ms);
        fitsClock.advance(ms);
      },
    },
  );
  assert.strictEquals(fitsCalls, 1);
  assert.equals(fitsSleeps, []);
  assert.strictEquals(fitsRes.error, "fits-1");
});
