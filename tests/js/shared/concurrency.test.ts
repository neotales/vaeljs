import test from "vael:test";
import assert from "vael:assert";
import { CancelledError, TimeoutError } from "vael:error";
import { isFail, isOk } from "vael:results";
import * as concurrencyNs from "vael:concurrency";
import {
  CancellationSignal,
  CancellationSource,
  ConcurrencyError,
  Deferred,
  Latch,
  Mutex,
  Queue,
  Scope,
  Semaphore,
  all,
  allSettled,
  hasTimers,
  linkSignals,
  map,
  race,
  raceOk,
  scoped,
  sleep,
  timeout,
  type AbortSignalLike,
} from "vael:concurrency";

const EXPECTED_EXPORTS = [
  "CancellationSignal",
  "CancellationSource",
  "ConcurrencyError",
  "Deferred",
  "Latch",
  "Mutex",
  "Queue",
  "Scope",
  "Semaphore",
  "all",
  "allSettled",
  "hasTimers",
  "linkSignals",
  "map",
  "race",
  "raceOk",
  "scoped",
  "sleep",
  "timeout",
] as const;

test("vael:concurrency exports all 19 symbols, matches frozen registry, and reports hasTimers === true", () => {
  const nsKeys = Object.keys(concurrencyNs).sort();
  assert.equals(nsKeys, [...EXPECTED_EXPORTS].sort());
  assert.strictEquals(nsKeys.length, 19);
  assert.strictEquals("default" in concurrencyNs, false);

  assert.strictEquals(hasTimers, true);

  const registry = Vael.getBuiltInModule("vael:concurrency");
  assert.strictEquals(Object.isFrozen(registry), true);
  assert.equals(Object.keys(registry).sort(), [...EXPECTED_EXPORTS].sort());
  assert.strictEquals(CancellationSignal, registry.CancellationSignal);
  assert.strictEquals(CancellationSource, registry.CancellationSource);
  assert.strictEquals(Scope, registry.Scope);
  assert.strictEquals(scoped, registry.scoped);
  assert.strictEquals(sleep, registry.sleep);
  assert.strictEquals(timeout, registry.timeout);
  assert.strictEquals(hasTimers, registry.hasTimers);
});

test("CancellationSource & CancellationSignal handle idempotent cancel, listeners, unlinking, and static factories", async () => {
  const src = new CancellationSource();
  const sig = src.signal;
  assert.strictEquals(sig.aborted, false);
  assert.strictEquals(sig.reason, undefined);
  sig.throwIfAborted();

  let unsubCalls = 0;
  const unsub = sig.onCancel(() => {
    unsubCalls += 1;
  });
  unsub();

  let abortEvents = 0;
  const onAbortEvent = () => {
    abortEvents += 1;
  };
  sig.addEventListener("abort", onAbortEvent);

  const cancelReasons: unknown[] = [];
  sig.onCancel((r) => cancelReasons.push(r));

  src.cancel("first-reason");
  src.cancel("second-reason");

  assert.strictEquals(sig.aborted, true);
  assert.strictEquals(sig.reason, "first-reason");
  assert.strictEquals(unsubCalls, 0);
  assert.strictEquals(abortEvents, 1);
  assert.equals(cancelReasons, ["first-reason"]);

  const thrownStr = assert.throws(() => sig.throwIfAborted(), CancelledError);
  assert.strictEquals(thrownStr.reason, "first-reason");

  // Subscribing to already-aborted signal fires synchronously.
  const immediate: unknown[] = [];
  const noopUnsub = sig.onCancel((r) => immediate.push(r));
  noopUnsub();
  assert.equals(immediate, ["first-reason"]);

  // Error reason is rethrown directly by throwIfAborted().
  const customErr = new RangeError("stop");
  const abortedErrSig = CancellationSignal.aborted(customErr);
  assert.strictEquals(abortedErrSig.aborted, true);
  assert.strictEquals(assert.throws(() => abortedErrSig.throwIfAborted(), RangeError), customErr);

  // removeEventListener prevents listener invocation.
  const srcRemove = new CancellationSource();
  let removedFired = 0;
  const removable = () => {
    removedFired += 1;
  };
  srcRemove.signal.addEventListener("abort", removable);
  srcRemove.signal.removeEventListener("abort", removable);
  srcRemove.cancel();
  assert.strictEquals(removedFired, 0);

  // Parent signal unlinking on cancel() and `using` [Symbol.dispose]().
  let addCount = 0;
  let removeCount = 0;
  const fakeParent: AbortSignalLike = {
    aborted: false,
    reason: undefined,
    addEventListener(_type, _listener) {
      addCount += 1;
    },
    removeEventListener(_type, _listener) {
      removeCount += 1;
    },
  };
  const child1 = new CancellationSource({ signal: fakeParent });
  assert.strictEquals(addCount, 1);
  child1.cancel("done");
  assert.strictEquals(removeCount, 1);

  {
    using child2 = new CancellationSource({ signal: fakeParent });
    assert.strictEquals(addCount, 2);
    assert.strictEquals(child2.signal.aborted, false);
  }
  assert.strictEquals(removeCount, 2);

  // Throwing abort listener isolation: all listeners execute and AggregateError is raised.
  const isoSrc = new CancellationSource();
  let thirdRan = false;
  isoSrc.signal.addEventListener("abort", () => {
    throw new Error("boom-1");
  });
  isoSrc.signal.onCancel(() => {
    throw new Error("boom-2");
  });
  isoSrc.signal.onCancel(() => {
    thirdRan = true;
  });
  const agg = assert.throws(() => isoSrc.cancel("iso"), AggregateError);
  assert.strictEquals(thirdRan, true);
  assert.strictEquals(agg.errors.length, 2);

  // linkSignals and CancellationSignal.any unlink non-winning parents.
  const pA = new CancellationSource();
  const pB = new CancellationSource();
  const linked = linkSignals([pA.signal, pB.signal]);
  pA.cancel("winner-a");
  assert.strictEquals(linked.signal.aborted, true);
  assert.strictEquals(linked.signal.reason, "winner-a");

  const anySig = CancellationSignal.any([new CancellationSource().signal, pB.signal]);
  pB.cancel("winner-b");
  assert.strictEquals(anySig.aborted, true);
  assert.strictEquals(anySig.reason, "winner-b");

  // CancellationSignal.timeout fires with TimeoutError.
  const timedSig = CancellationSignal.timeout(5);
  const timedDone = new Deferred<unknown>();
  timedSig.onCancel((r) => timedDone.resolve(r));
  const timedReason = await timedDone.promise;
  assert.strictEquals(TimeoutError.is(timedReason), true);
});

test("Deferred resolves/rejects idempotently and reports settled state", async () => {
  const d1 = new Deferred<number>();
  assert.strictEquals(d1.settled, false);
  assert.strictEquals(d1.resolve(42), true);
  assert.strictEquals(d1.settled, true);
  assert.strictEquals(d1.resolve(99), false);
  assert.strictEquals(d1.reject(new Error("late")), false);
  assert.strictEquals(await d1.promise, 42);

  const d2 = new Deferred<string>();
  const boom = new Error("rejected");
  assert.strictEquals(d2.reject(boom), true);
  assert.strictEquals(d2.settled, true);
  assert.strictEquals(d2.resolve("late"), false);
  const caught = await assert.rejects(() => d2.promise, Error);
  assert.strictEquals(caught, boom);
});

test("Semaphore enforces strict head-of-line FIFO, cancellation, idempotent release, and using", async () => {
  const invalidErr = assert.throws(() => new Semaphore(0), ConcurrencyError);
  assert.strictEquals(invalidErr.code, "VAEL_CONCURRENCY_INVALID_ARGUMENT");

  const sem = new Semaphore(3);
  assert.strictEquals(sem.maxPermits, 3);
  assert.strictEquals(sem.available, 3);
  assert.strictEquals(sem.waiting, 0);

  // Hold 2 permits leaving 1 available.
  const initial = sem.tryAcquire(2);
  assert(initial !== null);
  assert.strictEquals(sem.available, 1);

  // Strict head-of-line FIFO: waiter requesting 3 permits blocks while 1 is free, and subsequent
  // 1-permit waiter must NOT jump ahead even though 1 permit is currently free.
  const order: string[] = [];
  let waiter1Resolved = false;
  const pThree = sem.acquire({ permits: 3 }).then((permit) => {
    order.push("waiter-3");
    return permit;
  });
  const pOne = sem.acquire({ permits: 1 }).then((permit) => {
    waiter1Resolved = true;
    order.push("waiter-1");
    return permit;
  });
  await Promise.resolve();
  assert.strictEquals(waiter1Resolved, false);
  assert.strictEquals(sem.waiting, 2);
  assert.strictEquals(sem.tryAcquire(1), null);

  // Cancellable waiter removes itself cleanly without blocking later waiters.
  const cancelSrc = new CancellationSource();
  const cancelledWait = sem.acquire({ permits: 1, signal: cancelSrc.signal });
  assert.strictEquals(sem.waiting, 3);
  cancelSrc.cancel("abort-wait");
  await assert.rejects(() => cancelledWait, CancelledError);
  assert.strictEquals(sem.waiting, 2);

  // Idempotent release of initial 2 permits makes 3 available -> wakes waiter-3 only; waiter-1 waits.
  initial.release();
  initial.release();
  assert.strictEquals(initial.released, true);

  const permit3 = await pThree;
  assert.equals(order, ["waiter-3"]);
  assert.strictEquals(waiter1Resolved, false);
  permit3.release();
  const permit1 = await pOne;
  assert.equals(order, ["waiter-3", "waiter-1"]);
  permit1.release();
  assert.strictEquals(sem.available, 3);

  // `using` disposes permit automatically even on throw.
  assert.throws(() => {
    using held = sem.tryAcquire(2)!;
    assert.strictEquals(sem.available, 1);
    assert.strictEquals(held.released, false);
    throw new Error("inside using");
  }, Error);
  assert.strictEquals(sem.available, 3);

  // withPermit releases on completion.
  const res = await sem.withPermit(async () => {
    assert.strictEquals(sem.available, 1);
    return "ok";
  }, { permits: 2 });
  assert.strictEquals(res, "ok");
  assert.strictEquals(sem.available, 3);
});

test("Mutex enforces FIFO mutual exclusion via tryAcquire, acquire, and withLock", async () => {
  const mutex = new Mutex();
  assert.strictEquals(mutex.locked, false);

  const first = mutex.tryAcquire();
  assert(first !== null);
  assert.strictEquals(mutex.locked, true);
  assert.strictEquals(mutex.tryAcquire(), null);

  const seq: number[] = [];
  const secondP = mutex.withLock(async () => {
    seq.push(2);
    await Promise.resolve();
    seq.push(3);
    return "second";
  });
  const thirdP = mutex.acquire().then((p) => {
    seq.push(4);
    p.release();
    return "third";
  });

  seq.push(1);
  first.release();
  assert.strictEquals(await secondP, "second");
  assert.strictEquals(await thirdP, "third");
  assert.equals(seq, [1, 2, 3, 4]);
  assert.strictEquals(mutex.locked, false);
});

test("Latch supports initialOpen, open, close, release, and cancellable wait", async () => {
  const initiallyOpen = new Latch(true);
  assert.strictEquals(initiallyOpen.isOpen, true);
  await initiallyOpen.wait();
  initiallyOpen.close();
  assert.strictEquals(initiallyOpen.isOpen, false);

  // release() wakes current waiters without leaving the latch open.
  const woke: string[] = [];
  const w1 = initiallyOpen.wait().then(() => woke.push("w1"));
  const w2 = initiallyOpen.wait().then(() => woke.push("w2"));
  initiallyOpen.release();
  await Promise.all([w1, w2]);
  assert.equals(woke, ["w1", "w2"]);
  assert.strictEquals(initiallyOpen.isOpen, false);

  // Cancellable wait.
  const src = new CancellationSource();
  const cancelledWait = initiallyOpen.wait({ signal: src.signal });
  src.cancel("latch-abort");
  await assert.rejects(() => cancelledWait, CancelledError);

  // open() wakes waiters and stays open.
  const w3 = initiallyOpen.wait().then(() => woke.push("w3"));
  initiallyOpen.open();
  await w3;
  assert.strictEquals(initiallyOpen.isOpen, true);
  assert.equals(woke, ["w1", "w2", "w3"]);
});

test("Queue supports default capacity 64, overflow modes, undefined payloads, close drain, fail, and cancellation", async () => {
  const defaultQueue = new Queue<number>();
  assert.strictEquals(defaultQueue.capacity, 64);
  assert.strictEquals(defaultQueue.size, 0);
  assert.strictEquals(defaultQueue.closed, false);

  // Distinguish { ok: true, value: undefined } from { ok: false } on tryTake.
  const undefQueue = new Queue<undefined>();
  assert.equals(undefQueue.tryTake(), { ok: false });
  assert.strictEquals(undefQueue.tryPush(undefined), true);
  assert.equals(undefQueue.tryTake(), { ok: true, value: undefined });
  assert.equals(undefQueue.tryTake(), { ok: false });

  // Backpressure ("block").
  const blockQ = new Queue<number>({ capacity: 2, overflow: "block" });
  assert.strictEquals(await blockQ.push(1), true);
  assert.strictEquals(await blockQ.push(2), true);
  assert.strictEquals(blockQ.tryPush(3), false);

  let thirdPushed = false;
  const pendingPush = blockQ.push(3).then((okPush) => {
    thirdPushed = okPush;
    return okPush;
  });
  await Promise.resolve();
  assert.strictEquals(thirdPushed, false);
  assert.strictEquals(await blockQ.take(), 1);
  assert.strictEquals(await pendingPush, true);
  assert.strictEquals(await blockQ.take(), 2);
  assert.strictEquals(await blockQ.take(), 3);

  // Overflow: drop-newest, drop-oldest, reject.
  const dropNewest = new Queue<string>({ capacity: 2, overflow: "drop-newest" });
  assert.strictEquals(await dropNewest.push("a"), true);
  assert.strictEquals(await dropNewest.push("b"), true);
  assert.strictEquals(await dropNewest.push("c"), false);
  dropNewest.close();
  const collectedNewest: string[] = [];
  for await (const item of dropNewest) {
    collectedNewest.push(item);
  }
  assert.equals(collectedNewest, ["a", "b"]);

  const dropOldest = new Queue<string>({ capacity: 2, overflow: "drop-oldest" });
  assert.strictEquals(await dropOldest.push("a"), true);
  assert.strictEquals(await dropOldest.push("b"), true);
  assert.strictEquals(await dropOldest.push("c"), true);
  dropOldest.close();
  const collectedOldest: string[] = [];
  for await (const item of dropOldest) {
    collectedOldest.push(item);
  }
  assert.equals(collectedOldest, ["b", "c"]);

  const rejectQ = new Queue<number>({ capacity: 1, overflow: "reject" });
  assert.strictEquals(await rejectQ.push(1), true);
  const fullErr = await assert.rejects(() => rejectQ.push(2), ConcurrencyError);
  assert.strictEquals(fullErr.code, "VAEL_CONCURRENCY_INVALID_ARGUMENT");

  // Closed queue throws VAEL_CONCURRENCY_CLOSED on tryPush and drains buffered items on take.
  const closeQ = new Queue<number>({ capacity: 4 });
  closeQ.tryPush(10);
  closeQ.tryPush(20);
  closeQ.close();
  assert.strictEquals(closeQ.closed, true);
  const closedErr = assert.throws(() => closeQ.tryPush(30), ConcurrencyError);
  assert.strictEquals(closedErr.code, "VAEL_CONCURRENCY_CLOSED");
  assert.strictEquals(await closeQ.take(), 10);
  assert.strictEquals(await closeQ.take(), 20);
  const drainedErr = await assert.rejects(() => closeQ.take(), ConcurrencyError);
  assert.strictEquals(drainedErr.code, "VAEL_CONCURRENCY_CLOSED");

  // fail(err) propagates error to take, tryTake, and for-await once drained.
  const failQ = new Queue<number>();
  failQ.tryPush(7);
  const queueBoom = new RangeError("queue broken");
  failQ.fail(queueBoom);
  const iterErr = await assert.rejects(async () => {
    const got: number[] = [];
    for await (const x of failQ) {
      got.push(x);
    }
    return got;
  }, RangeError);
  assert.strictEquals(iterErr, queueBoom);
  assert.throws(() => failQ.tryTake(), RangeError);

  // Cancellable push & take.
  const cancelQ = new Queue<number>({ capacity: 1 });
  await cancelQ.push(1);
  const pushCancelSrc = new CancellationSource();
  const blockedPush = cancelQ.push(2, { signal: pushCancelSrc.signal });
  pushCancelSrc.cancel("stop-push");
  await assert.rejects(() => blockedPush, CancelledError);

  await cancelQ.take();
  const takeCancelSrc = new CancellationSource();
  const blockedTake = cancelQ.take({ signal: takeCancelSrc.signal });
  takeCancelSrc.cancel("stop-take");
  await assert.rejects(() => blockedTake, CancelledError);
});

test("Scope & scoped enforce anti-Thenable tasks, LIFO cleanups, sibling cancellation, SuppressedError, and concurrency cap", async () => {
  // LIFO defer & use order, anti-Thenable Task, join/result/cancel, await using task.
  const events: string[] = [];
  const out = await scoped(async (scope) => {
    scope.defer(() => {
      events.push("defer-1");
    });
    scope.use({
      [Symbol.dispose]() {
        events.push("use-sync");
      },
    });
    scope.defer(async () => {
      await Promise.resolve();
      events.push("defer-2-async");
    });

    const t1 = scope.spawn(async () => {
      await Promise.resolve();
      return "hello";
    });
    assert.strictEquals("then" in t1, false);
    assert.strictEquals(await t1.join(), "hello");
    assert.strictEquals(t1.status, "succeeded");

    const tFailHandled = scope.spawn(async () => {
      throw new RangeError("handled via result");
    });
    const res = await tFailHandled.result();
    assert.strictEquals(isFail(res), true);
    assert.strictEquals(tFailHandled.status, "failed");

    const tCancel = scope.spawn(async (signal) => {
      const done = new Deferred<void>();
      signal.onCancel(() => done.resolve());
      await done.promise;
      signal.throwIfAborted();
      return 0;
    });
    tCancel.cancel("manual-cancel");
    await assert.rejects(() => tCancel.join(), CancelledError);
    assert.strictEquals(tCancel.status, "cancelled");

    let disposedTaskCleaned = false;
    {
      await using scopedTask = scope.spawn(async (signal) => {
        const done = new Deferred<void>();
        signal.onCancel(() => {
          disposedTaskCleaned = true;
          done.resolve();
        });
        await done.promise;
      });
      assert.strictEquals(scopedTask.status, "running");
    }
    assert.strictEquals(disposedTaskCleaned, true);

    return "scoped-ok";
  });
  assert.strictEquals(out, "scoped-ok");
  assert.equals(events, ["defer-2-async", "use-sync", "defer-1"]);

  // Fail-fast sibling cancellation on unobserved task failure.
  let siblingCancelled = false;
  const siblingFailure = new RangeError("task-boom");
  const caughtSibling = await assert.rejects(
    () =>
      scoped(async (scope) => {
        scope.spawn(async (signal) => {
          const wait = new Deferred<void>();
          signal.onCancel(() => {
            siblingCancelled = true;
            wait.resolve();
          });
          await wait.promise;
        });
        scope.spawn(async () => {
          await Promise.resolve();
          throw siblingFailure;
        });
      }),
    RangeError,
  );
  assert.strictEquals(caughtSibling, siblingFailure);
  assert.strictEquals(siblingCancelled, true);

  // Primary body error preserved ahead of cleanup failure via SuppressedError.
  const primaryErr = new Error("primary body failure");
  const cleanupErr = new Error("cleanup failure");
  const SuppressedCtor = (
    globalThis as unknown as {
      SuppressedError: new (...args: unknown[]) => Error & {
        error: unknown;
        suppressed: unknown;
      };
    }
  ).SuppressedError;

  const combined = await assert.rejects(
    () =>
      scoped(async (scope) => {
        scope.defer(() => {
          throw cleanupErr;
        });
        throw primaryErr;
      }),
    SuppressedCtor,
  );
  assert.strictEquals(combined.error, cleanupErr);
  assert.strictEquals(combined.suppressed, primaryErr);

  // Scope closed rejects spawn/defer/use with VAEL_CONCURRENCY_SCOPE_CLOSED.
  const closedScope = new Scope();
  await closedScope.close();
  assert.strictEquals(closedScope.closed, true);
  assert.strictEquals(
    assert.throws(() => closedScope.spawn(() => 1), ConcurrencyError).code,
    "VAEL_CONCURRENCY_SCOPE_CLOSED",
  );
  assert.strictEquals(
    assert.throws(() => closedScope.defer(() => {}), ConcurrencyError).code,
    "VAEL_CONCURRENCY_SCOPE_CLOSED",
  );
  assert.strictEquals(
    assert.throws(
      () => closedScope.use({ [Symbol.dispose]() {} }),
      ConcurrencyError,
    ).code,
    "VAEL_CONCURRENCY_SCOPE_CLOSED",
  );

  // Scoped concurrency cap.
  let active = 0;
  let maxActive = 0;
  const cappedVals = await scoped(
    async (scope) => {
      const handles = [1, 2, 3, 4].map((n) =>
        scope.spawn(async () => {
          active += 1;
          if (active > maxActive) maxActive = active;
          await Promise.resolve();
          await Promise.resolve();
          active -= 1;
          return n * 2;
        }),
      );
      return Promise.all(handles.map((h) => h.join()));
    },
    { concurrency: 2 },
  );
  assert.equals(cappedVals, [2, 4, 6, 8]);
  assert.ok(maxActive <= 2, `expected <= 2 active tasks, got ${maxActive}`);
});

test("all, map, allSettled, race, and raceOk handle concurrency, ordering, and error semantics", async () => {
  const tupleRes = await all([
    async () => 1,
    async () => "two",
    async () => true,
  ] as const);
  assert.equals(tupleRes, [1, "two", true]);

  let inFlight = 0;
  let peak = 0;
  const iterRes = await all(
    [1, 2, 3, 4].map((n) => async () => {
      inFlight += 1;
      if (inFlight > peak) peak = inFlight;
      await Promise.resolve();
      await Promise.resolve();
      inFlight -= 1;
      return n + 10;
    }),
    { concurrency: 2 },
  );
  assert.equals(iterRes, [11, 12, 13, 14]);
  assert.ok(peak <= 2);

  // Fail-fast in all & map.
  let allLoserCancelled = false;
  await assert.rejects(
    () =>
      all([
        async (signal) => {
          const d = new Deferred<void>();
          signal.onCancel(() => {
            allLoserCancelled = true;
            d.resolve();
          });
          await d.promise;
          return 1;
        },
        async () => {
          throw new RangeError("all-boom");
        },
      ]),
    RangeError,
  );
  assert.strictEquals(allLoserCancelled, true);

  // map preserves input order and defaults concurrency to 16.
  const mapped = await map([10, 20, 30], async (item, idx) => {
    if (idx === 0) {
      await Promise.resolve();
      await Promise.resolve();
    }
    return `${idx}:${item}`;
  });
  assert.equals(mapped, ["0:10", "1:20", "2:30"]);

  // allSettled returns Result[].
  const settled = await allSettled([
    async () => "ok",
    async () => {
      throw new RangeError("settled-fail");
    },
  ]);
  assert.strictEquals(settled.length, 2);
  assert.strictEquals(isOk(settled[0]), true);
  assert.strictEquals(settled[0].value, "ok");
  assert.strictEquals(isFail(settled[1]), true);
  assert.strictEquals(settled[1].error instanceof RangeError, true);

  // race: empty throws VAEL_CONCURRENCY_INVALID_ARGUMENT, winner cancels loser.
  const emptyRaceErr = await assert.rejects(() => race([]), ConcurrencyError);
  assert.strictEquals(emptyRaceErr.code, "VAEL_CONCURRENCY_INVALID_ARGUMENT");

  let raceLoserCancelled = false;
  const raceWinner = await race([
    async (signal) => {
      const d = new Deferred<void>();
      signal.onCancel(() => {
        raceLoserCancelled = true;
        d.resolve();
      });
      await d.promise;
      return "loser";
    },
    async () => "winner",
  ]);
  assert.strictEquals(raceWinner, "winner");
  assert.strictEquals(raceLoserCancelled, true);

  // raceOk: empty throws VAEL_CONCURRENCY_INVALID_ARGUMENT; winner cancels losers; all fail -> AggregateError.
  const emptyRaceOkErr = await assert.rejects(() => raceOk([]), ConcurrencyError);
  assert.strictEquals(emptyRaceOkErr.code, "VAEL_CONCURRENCY_INVALID_ARGUMENT");

  let raceOkLoserCancelled = false;
  const raceOkWinner = await raceOk([
    async () => {
      throw new Error("first-fail");
    },
    async (signal) => {
      const d = new Deferred<void>();
      signal.onCancel(() => {
        raceOkLoserCancelled = true;
        d.resolve();
      });
      await d.promise;
      return "slow-loser";
    },
    async () => {
      await Promise.resolve();
      return "fast-ok";
    },
  ]);
  assert.strictEquals(raceOkWinner, "fast-ok");
  assert.strictEquals(raceOkLoserCancelled, true);

  const allFailedRaceOk = await assert.rejects(
    () =>
      raceOk([
        async () => {
          throw new Error("e1");
        },
        async () => {
          throw new Error("e2");
        },
      ]),
    AggregateError,
  );
  assert.strictEquals(allFailedRaceOk.errors.length, 2);
});

test("sleep and timeout use real host timers cleanly with cancellation and no unhandled rejections", async () => {
  // sleep(0) yields a turn; sleep(ms) resolves; cancelled 60_000ms sleep settles promptly.
  await sleep(0);
  await sleep(5);

  const startMs = Date.now();
  const sleepCancel = new CancellationSource();
  const longSleep = sleep(60_000, { signal: sleepCancel.signal });
  sleepCancel.cancel("cancel-sleep");
  await assert.rejects(() => longSleep, CancelledError);
  const elapsedMs = Date.now() - startMs;
  assert.ok(elapsedMs < 5000, `cancelled sleep took too long: ${elapsedMs}ms`);

  await assert.rejects(() => sleep(-1), RangeError);
  await assert.rejects(() => sleep(Number.NaN), RangeError);

  // timeout(fn, ms) resolves when fast.
  const fast = await timeout(async () => {
    await sleep(1);
    return "fast-done";
  }, 5000);
  assert.strictEquals(fast, "fast-done");

  // timeout(fn, ms) cancels signal and rejects with TimeoutError when slow.
  let taskSignalAborted = false;
  const doneCleanup = new Deferred<void>();
  const timedOutErr = await assert.rejects(
    () =>
      timeout(async (signal) => {
        signal.onCancel(() => {
          taskSignalAborted = true;
          doneCleanup.resolve();
        });
        await sleep(60_000, { signal });
        return "never";
      }, 10),
    TimeoutError,
  );
  await doneCleanup.promise;
  assert.strictEquals(timedOutErr.code, "VAEL_TIMEOUT");
  assert.strictEquals(timedOutErr.timeoutMs, 10);
  assert.strictEquals(taskSignalAborted, true);

  // timeout(preStartedPromise, ms) observes late rejection cleanly (no unhandled rejection).
  const lateReject = new Deferred<string>();
  const preTimeoutErr = await assert.rejects(() => timeout(lateReject.promise, 10), TimeoutError);
  assert.strictEquals(preTimeoutErr.code, "VAEL_TIMEOUT");
  lateReject.reject(new Error("late rejection after timeout"));
  await sleep(5);
});
