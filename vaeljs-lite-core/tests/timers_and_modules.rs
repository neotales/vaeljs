//! Integration tests for `vael:error`, `vael:results`, `vael:concurrency`,
//! `vael:resilience`, `vael:resilience/http`, and the zero-Tokio native `TimerQueue`.

#[cfg(all(
    feature = "vael-concurrency",
    feature = "timers",
    not(target_arch = "wasm32")
))]
use std::time::{Duration, Instant};

#[cfg(all(
    feature = "vael-concurrency",
    feature = "timers",
    not(target_arch = "wasm32")
))]
use vaeljs_lite_core::Error;
#[cfg(any(feature = "vael-concurrency", feature = "vael-resilience"))]
use vaeljs_lite_core::Runtime;

#[cfg(all(
    feature = "vael-concurrency",
    feature = "timers",
    not(target_arch = "wasm32")
))]
#[test]
fn sleep_fires_in_order_with_fifo_tie_breaking() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "timers-order.js",
            r#"
import assert from "vael:assert";
import { hasTimers, sleep, scoped } from "vael:concurrency";

assert(hasTimers === true);

const order = [];
await scoped(async (scope) => {
    scope.spawn(async () => { await sleep(80); order.push("80"); });
    scope.spawn(async () => { await sleep(25); order.push("25-a"); });
    scope.spawn(async () => { await sleep(25); order.push("25-b"); });
    scope.spawn(async () => { await sleep(0); order.push("0-a"); });
    scope.spawn(async () => { await sleep(0); order.push("0-b"); });
});
assert.equals(order, ["0-a", "0-b", "25-a", "25-b", "80"]);
"#,
        )
        .expect("sleep ordering");
}

#[cfg(all(
    feature = "vael-concurrency",
    feature = "timers",
    not(target_arch = "wasm32")
))]
#[test]
fn equal_deadline_timer_drains_microtasks_and_cancels_sibling_before_next_timer() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "timers-microtask-cancel-sibling.js",
            r#"
import assert from "vael:assert";
import { sleep, CancellationSource } from "vael:concurrency";
import { CancelledError } from "vael:error";

for (const delay of [0, 5]) {
    const events = [];
    const src = new CancellationSource();

    const first = sleep(delay).then(() => {
        events.push("first-then");
        queueMicrotask(() => events.push("first-microtask"));
        src.cancel("cancelled-by-first");
    });

    const second = sleep(delay, { signal: src.signal }).then(
        () => {
            events.push("second-resolved");
            throw new Error("second timer should have been cancelled");
        },
        (err) => {
            assert(err instanceof CancelledError);
            assert(err.message.includes("cancelled-by-first"));
            events.push("second-cancelled");
        },
    );

    const third = sleep(delay).then(() => {
        events.push("third-then");
    });

    await Promise.all([first, second, third]);
    assert.equals(events, [
        "first-then",
        "first-microtask",
        "second-cancelled",
        "third-then",
    ]);
}
"#,
        )
        .expect("equal-deadline microtask drain and sibling cancellation");
}

#[cfg(all(
    feature = "vael-concurrency",
    feature = "timers",
    not(target_arch = "wasm32")
))]
#[test]
fn cancelled_long_timer_exits_fast_without_hanging() {
    let start = Instant::now();
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "timers-cancel.js",
            r#"
import assert from "vael:assert";
import { sleep, CancellationSource } from "vael:concurrency";
import { CancelledError } from "vael:error";

const src = new CancellationSource();
const p = sleep(60_000, { signal: src.signal });
queueMicrotask(() => src.cancel("abort-now"));

let caught = null;
try {
    await p;
} catch (err) {
    caught = err;
}
assert(caught instanceof CancelledError);
"#,
        )
        .expect("cancelled timer");
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "cancelled 60s timer took {:?}",
        start.elapsed()
    );
}

#[cfg(all(
    feature = "vael-concurrency",
    feature = "timers",
    not(target_arch = "wasm32")
))]
#[test]
fn timeout_resolves_before_deadline_and_rejects_after_deadline() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "timers-timeout.js",
            r#"
import assert from "vael:assert";
import { sleep, timeout } from "vael:concurrency";
import { TimeoutError } from "vael:error";

const fast = await timeout(async () => {
    await sleep(5);
    return "fast-ok";
}, 500);
assert(fast === "fast-ok");

let timedOut = null;
let innerAborted = false;
try {
    await timeout(async (signal) => {
        signal.addEventListener("abort", () => { innerAborted = true; });
        await sleep(60_000, { signal });
        return "never";
    }, 15);
} catch (err) {
    timedOut = err;
}
assert(timedOut instanceof TimeoutError);
assert(timedOut.code === "VAEL_TIMEOUT");
assert(innerAborted === true);
"#,
        )
        .expect("timeout behavior");
}

#[cfg(all(
    feature = "vael-concurrency",
    feature = "timers",
    not(target_arch = "wasm32")
))]
#[test]
fn max_active_timers_4096_throws_range_error_and_cancels_cleanly() {
    let start = Instant::now();
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "timers-limit.js",
            r#"
import assert from "vael:assert";
import { sleep, CancellationSource } from "vael:concurrency";

const src = new CancellationSource();
const pending = [];
for (let i = 0; i < 4096; i++) {
    pending.push(sleep(60_000, { signal: src.signal }).catch(() => {}));
}

let overflowErr = null;
try {
    await sleep(60_000, { signal: src.signal });
} catch (err) {
    overflowErr = err;
}
assert(overflowErr instanceof RangeError, `expected RangeError, got ${overflowErr}`);
assert(String(overflowErr.message).includes("4096"));

src.cancel("cleanup");
await Promise.all(pending);

// Slot is available again after cancellation.
await sleep(1);
"#,
        )
        .expect("max active timers limit");
    assert!(
        start.elapsed() < Duration::from_secs(15),
        "4096 timer test took {:?}",
        start.elapsed()
    );
}

#[cfg(all(
    feature = "vael-concurrency",
    feature = "timers",
    not(target_arch = "wasm32")
))]
#[test]
fn runtime_drop_with_active_uncancelled_timers_cleans_up_without_crashing() {
    let mut runtime = Runtime::new().expect("runtime");
    let err = runtime
        .run_source(
            "timers-drop.js",
            r#"
import { sleep } from "vael:concurrency";

void sleep(60_000);
void sleep(60_000);
throw new Error("boom while timers armed");
"#,
        )
        .expect_err("entry throws");
    assert!(matches!(err, Error::Module { .. }), "{err:?}");
    drop(runtime);
}

#[cfg(all(
    feature = "vael-resilience",
    feature = "timers",
    not(target_arch = "wasm32")
))]
#[test]
fn resilience_delayed_retry_timeout_hedge_and_rate_limiter_run_natively() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "resilience-timers.js",
            r#"
import assert from "vael:assert";
import { ok, fail } from "vael:results";
import { sleep } from "vael:concurrency";
import { Delay, Pipeline, Policy, RateLimiter, retry } from "vael:resilience";
import { mayRetryMethod, retryAfter, retryStatus } from "vael:resilience/http";

// 1. Delayed retry() without custom sleeper
let attempts = 0;
const retryRes = await retry(
    async () => {
        attempts += 1;
        return attempts < 3 ? fail("transient") : ok("retried-ok");
    },
    { maxAttempts: 3, delay: Delay.fixed(5) },
);
assert(retryRes.ok && retryRes.value === "retried-ok" && attempts === 3);

// 2. Policy.timeout()
const timeoutPipe = new Pipeline([Policy.timeout(15)]);
const timedOut = await timeoutPipe.execute(async (signal) => {
    await sleep(60_000, { signal });
    return ok("late");
});
assert(timedOut.kind === "timed_out");

// 3. Policy.hedge()
let hedgeCalls = 0;
const hedgePipe = new Pipeline([Policy.hedge({ maxHedges: 2, delayMs: 5 })]);
const hedged = await hedgePipe.execute(
    async (signal) => {
        hedgeCalls += 1;
        if (hedgeCalls === 1) {
            await sleep(60_000, { signal });
            return ok("slow-primary");
        }
        return ok("fast-hedge");
    },
    { idempotent: true },
);
assert(hedged.kind === "success" && hedged.value === "fast-hedge");

// 4. RateLimiter.acquire() waiting natively
const limiter = RateLimiter.tokenBucket({ capacity: 1, refill: 1, intervalMs: 10 });
assert(limiter.tryAcquire() === true);
assert(limiter.tryAcquire() === false);
await limiter.acquire();

// 5. vael:resilience/http helpers
assert(mayRetryMethod("GET") && !mayRetryMethod("POST"));
assert(retryStatus(503) && !retryStatus(404));
assert(retryAfter("1") === 1000);
"#,
        )
        .expect("native resilience timers");
}

#[cfg(all(feature = "vael-concurrency", not(feature = "timers")))]
#[test]
fn concurrency_without_timers_reports_has_timers_false_and_rejects_sleep_timeout() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "no-timers.js",
            r#"
import { hasTimers, sleep, timeout, ConcurrencyError } from "vael:concurrency";

if (hasTimers !== false) throw new Error(`expected hasTimers === false, got ${hasTimers}`);

let sleepErr = null;
try {
    await sleep(10);
} catch (err) {
    sleepErr = err;
}
if (!(sleepErr instanceof ConcurrencyError) || sleepErr.code !== "VAEL_CONCURRENCY_NO_TIMER") {
    throw new Error(`unexpected sleep error: ${sleepErr}`);
}

let timeoutErr = null;
try {
    await timeout(Promise.resolve(1), 10);
} catch (err) {
    timeoutErr = err;
}
if (!(timeoutErr instanceof ConcurrencyError) || timeoutErr.code !== "VAEL_CONCURRENCY_NO_TIMER") {
    throw new Error(`unexpected timeout error: ${timeoutErr}`);
}
"#,
        )
        .expect("no-timers explicit error");
}

#[cfg(all(
    feature = "vael-test",
    feature = "vael-concurrency",
    feature = "timers",
    not(target_arch = "wasm32")
))]
#[test]
fn vael_test_awaits_sleep_and_catches_leaked_timer_as_unsettled_without_hanging() {
    let start = Instant::now();
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "test-timers.js",
            r#"
import test from "vael:test";
import { sleep } from "vael:concurrency";

test("awaited sleep settles cleanly", async () => {
    await sleep(5);
});

test("leaked timer is flagged as unsettled", () => {
    void sleep(60_000);
});
"#,
        )
        .expect("run test registration");
    let report = runtime.run_tests().expect("run tests");
    assert_eq!(report.total, 2);
    assert_eq!(report.passed, 2);
    assert_eq!(report.failed, 0);
    assert_eq!(report.unsettled, 1);
    assert!(!report.all_passed());
    assert!(
        report
            .failures
            .iter()
            .any(|line| line.contains("unsettled work")),
        "{:?}",
        report.failures
    );
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "leaked timer in vael:test took {:?}",
        start.elapsed()
    );
}

#[cfg(all(
    feature = "vael-concurrency",
    feature = "timers",
    not(target_arch = "wasm32")
))]
#[test]
fn unrefed_cancellation_signal_timeout_does_not_hang_exit() {
    let start = Instant::now();
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "unref-signal-timeout.js",
            r#"
import assert from "vael:assert";
import { CancellationSignal } from "vael:concurrency";

const sig = CancellationSignal.timeout(60_000);
assert(sig.aborted === false);
"#,
        )
        .expect("unrefed CancellationSignal.timeout");
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "unrefed CancellationSignal.timeout(60_000) took {:?}",
        start.elapsed()
    );
}

#[cfg(all(
    feature = "vael-test",
    feature = "vael-concurrency",
    feature = "timers",
    not(target_arch = "wasm32")
))]
#[test]
fn vael_test_does_not_flag_unrefed_cancellation_signal_timeout_as_unsettled() {
    let start = Instant::now();
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "test-unref-signal-timeout.js",
            r#"
import test from "vael:test";
import assert from "vael:assert";
import { CancellationSignal } from "vael:concurrency";

test("unrefed CancellationSignal.timeout does not block test runner", () => {
    const sig = CancellationSignal.timeout(60_000);
    assert(sig.aborted === false);
});
"#,
        )
        .expect("run test registration");
    let report = runtime.run_tests().expect("run tests");
    assert!(report.all_passed(), "{report:?}");
    assert_eq!(report.unsettled, 0);
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[cfg(all(
    feature = "vael-resilience",
    feature = "timers",
    not(target_arch = "wasm32")
))]
#[test]
fn sub_ms_sleep_and_rate_limiter_acquire_do_not_spin_zero() {
    let start = Instant::now();
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "sub-ms-timers.js",
            r#"
import assert from "vael:assert";
import { sleep } from "vael:concurrency";
import { RateLimiter } from "vael:resilience";

await sleep(0.5);

// Sub-ms interval (0.5ms): if TimerQueue truncated <1ms to 0ms, acquire() would
// spin sleep(0) until wall-clock caught up. With sub-ms Duration::from_secs_f64,
// a single wait suffices.
const limiter = RateLimiter.tokenBucket({ capacity: 1, refill: 1, intervalMs: 0.5 });
assert(limiter.tryAcquire() === true);
assert(limiter.tryAcquire() === false);
await limiter.acquire();
"#,
        )
        .expect("sub-ms sleep and RateLimiter.acquire");
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "sub-ms test took {:?}",
        start.elapsed()
    );
}

#[cfg(all(
    feature = "timers",
    feature = "node-compat",
    not(target_arch = "wasm32")
))]
#[test]
fn lite_timer_turns_reset_job_budget_across_parks() {
    let mut runtime = vaeljs_lite_core::Runtime::new().expect("runtime");
    runtime
        .run_source(
            "timers-long-running.js",
            r#"
import { setImmediate, setTimeout } from "node:timers";

const batch = 4_000;
const batches = 26;
let ran = 0;
let startedBatches = 0;
await new Promise((resolve) => {
    function scheduleBatch() {
        startedBatches++;
        setTimeout(() => {
            let remaining = batch;
            for (let i = 0; i < batch; i++) {
                setImmediate(() => {
                    ran++;
                    if (--remaining === 0) {
                        if (startedBatches >= batches) resolve();
                        else scheduleBatch();
                    }
                });
            }
        }, 10);
    }
    scheduleBatch();
});
if (ran !== batch * batches) {
    throw new Error(`expected ${batch * batches} callbacks, ran ${ran}`);
}
"#,
        )
        .expect("long-running batched timer work must not exhaust the job budget");
}

#[cfg(all(
    feature = "timers",
    feature = "node-compat",
    not(target_arch = "wasm32")
))]
#[test]
fn lite_immediates_do_not_starve_interval_timers() {
    let start = std::time::Instant::now();
    let mut runtime = vaeljs_lite_core::Runtime::new().expect("runtime");
    runtime
        .run_source(
            "timers-immediate-fairness.js",
            r#"
import { clearInterval, setImmediate, setInterval } from "node:timers";

let ticks = 0;
const result = await new Promise((resolve) => {
    const handle = setInterval(() => {
        ticks++;
        if (ticks >= 3) {
            clearInterval(handle);
            resolve(ticks);
        }
    }, 1);
    function loop() {
        if (ticks >= 3) return;
        setImmediate(loop);
    }
    loop();
});
if (result !== 3) throw new Error(`expected 3 interval ticks, got ${result}`);
"#,
        )
        .expect("setImmediate loops must not starve interval timers");
    assert!(
        start.elapsed() < std::time::Duration::from_secs(3),
        "immediate/timer fairness test took {:?}",
        start.elapsed()
    );
}

#[cfg(all(
    feature = "timers",
    feature = "node-compat",
    not(target_arch = "wasm32")
))]
#[test]
fn lite_clear_immediate_during_batch_cancels_queued_sibling() {
    let mut runtime = vaeljs_lite_core::Runtime::new().expect("runtime");
    runtime
        .run_source(
            "timers-clear-immediate-batch.js",
            r#"
import { clearImmediate, setImmediate } from "node:timers";

const events = [];
await new Promise((resolve) => {
    let second;
    setImmediate(() => {
        events.push("first");
        clearImmediate(second);
    });
    second = setImmediate(() => {
        events.push("second");
        throw new Error("cancelled immediate ran");
    });
    setImmediate(() => {
        events.push("third");
        resolve();
    });
});
if (events.join(",") !== "first,third") {
    throw new Error(`unexpected immediate order: ${events.join(",")}`);
}
"#,
        )
        .expect("clearImmediate must cancel a queued sibling in the same batch");
}

#[cfg(all(
    feature = "timers",
    feature = "node-compat",
    not(target_arch = "wasm32")
))]
#[test]
fn lite_continuously_ready_async_turns_reset_job_budget_without_parking() {
    const ROUNDS: usize = 420;
    const PER_ROUND: usize = 250;
    let mut runtime = vaeljs_lite_core::Runtime::new().expect("runtime");
    runtime
        .run_source(
            "timers-continuously-ready-budget.js",
            &format!(
                r#"
import {{ setImmediate, setTimeout }} from "node:timers";

const rounds = {ROUNDS};
const perRound = {PER_ROUND};
let immediates = 0;
let timers = 0;

await new Promise((resolve) => {{
    function round(remaining) {{
        timers++;
        for (let i = 0; i < perRound; i++) {{
            setImmediate(() => {{
                immediates++;
            }});
        }}
        if (remaining > 1) {{
            setTimeout(() => round(remaining - 1), 0);
        }} else {{
            setTimeout(() => resolve(), 0);
        }}
    }}
    round(rounds);
}});

if (immediates !== rounds * perRound) {{
    throw new Error(`unexpected immediate count: ${{immediates}}`);
}}
if (timers !== rounds) {{
    throw new Error(`unexpected timer count: ${{timers}}`);
}}
"#
            ),
        )
        .expect("continuously ready async callbacks must not exhaust the job budget");
}

#[cfg(all(
    feature = "timers",
    feature = "node-compat",
    not(target_arch = "wasm32")
))]
#[test]
fn lite_synchronous_promise_chain_still_hits_non_converging_jobs() {
    let mut runtime = vaeljs_lite_core::Runtime::new().expect("runtime");
    let error = runtime
        .run_source(
            "timers-sync-job-budget.js",
            "function again() { Promise.resolve().then(again); } again();",
        )
        .expect_err("synchronous microtask chain must fail closed");
    assert!(
        matches!(
            error,
            vaeljs_lite_core::Error::NonConvergingJobs { jobs, .. } if jobs == 100_000
        ),
        "{error:?}"
    );
}

#[cfg(all(
    feature = "timers",
    feature = "node-compat",
    not(target_arch = "wasm32")
))]
#[test]
fn lite_reactor_completion_batch_resets_job_budget_per_completion() {
    const COMPLETIONS: usize = 200;
    const MICROTASKS_PER_COMPLETION: usize = 1_500;
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("batch.txt");
    std::fs::write(&file, "batch").expect("write fixture");
    let file_json = serde_json::to_string(file.to_str().expect("utf8 path")).expect("json path");
    let mut runtime = vaeljs_lite_core::Runtime::new().expect("runtime");
    runtime
        .run_source(
            "reactor-completion-batch-budget.js",
            &format!(
                r#"
import fsp from "node:fs/promises";

const file = {file_json};
const completions = {COMPLETIONS};
const microtasksPerCompletion = {MICROTASKS_PER_COMPLETION};
let completed = 0;

const work = [];
for (let i = 0; i < completions; i++) {{
    work.push(
        fsp.readFile(file).then(() => {{
            completed++;
            return new Promise((resolve) => {{
                let remaining = microtasksPerCompletion;
                function tick() {{
                    if (--remaining <= 0) resolve();
                    else Promise.resolve().then(tick);
                }}
                Promise.resolve().then(tick);
            }});
        }}),
    );
}}

// Keep the JS thread busy while the host pool finishes every read so all
// completions land in one reactor batch before the first settlement drains.
const until = Date.now() + 250;
while (Date.now() < until) {{}}

await Promise.all(work);
if (completed !== completions) {{
    throw new Error(`expected ${{completions}} completions, got ${{completed}}`);
}}
"#
            ),
        )
        .expect("each reactor completion must get its own microtask turn budget");
}

#[cfg(all(
    feature = "timers",
    feature = "node-compat",
    not(target_arch = "wasm32")
))]
#[test]
fn lite_reactor_single_completion_infinite_microtask_chain_fails_closed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("single.txt");
    std::fs::write(&file, "single").expect("write fixture");
    let file_json = serde_json::to_string(file.to_str().expect("utf8 path")).expect("json path");
    let mut runtime = vaeljs_lite_core::Runtime::new().expect("runtime");
    let error = runtime
        .run_source(
            "reactor-completion-infinite-chain.js",
            &format!(
                r#"
import fsp from "node:fs/promises";

const file = {file_json};
function again() {{
    Promise.resolve().then(again);
}}
const never = new Promise(() => {{}});
await fsp.readFile(file).then(() => {{
    again();
    return never;
}});
"#
            ),
        )
        .expect_err("a single completion spawning an infinite chain must fail closed");
    assert!(
        matches!(
            error,
            vaeljs_lite_core::Error::NonConvergingJobs { jobs, .. } if jobs == 100_000
        ),
        "{error:?}"
    );
}
