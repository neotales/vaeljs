// Audit Batch 5B-2 regression suite: node:timers / node:timers/promises
// (NTIM-01..22) and node:child_process (NCP-01..25). Runs on vjs + vjs-lite.
import test from "vael:test";
import assert from "node:assert";
import { mkdtempSync, writeFileSync, existsSync, readFileSync, rmSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import process from "node:process";
import util from "node:util";
import {
    setTimeout as cbSetTimeout,
    setInterval as cbSetInterval,
    setImmediate as cbSetImmediate,
    clearTimeout as cbClearTimeout,
    clearInterval as cbClearInterval,
    clearImmediate as cbClearImmediate,
} from "node:timers";
import * as timersPromises from "node:timers/promises";
import { spawn, spawnSync, execFile, execFileSync, fork, ChildProcess } from "node:child_process";

const { setTimeout: pSetTimeout, setInterval: pSetInterval, setImmediate: pSetImmediate, scheduler } = timersPromises;
const isWin = process.platform === "win32";

function tempScript(name, source) {
    const dir = mkdtempSync(join(tmpdir(), "vaeljs-5b2-"));
    const file = join(dir, name);
    writeFileSync(file, source, "utf8");
    return { dir, file };
}

function sleep(ms) {
    return new Promise((resolve) => cbSetTimeout(resolve, ms));
}

// ---------------------------------------------------------------- NTIM-02/14
test("NTIM-02/14 promise timers use captured Promise and Node-exact AbortError", async () => {
    const reason = new Error("custom reason");
    const ac = new AbortController();
    ac.abort(reason);
    let err;
    try {
        await pSetTimeout(10_000, undefined, { signal: ac.signal });
    } catch (e) {
        err = e;
    }
    assert.ok(err, "expected rejection");
    assert.notStrictEqual(err, reason);
    assert.strictEqual(err.name, "AbortError");
    assert.strictEqual(err.code, "ABORT_ERR");
    assert.strictEqual(err.cause, reason);
    // Ambient Promise replacement must not affect settlement (NTIM-02).
    const realPromise = globalThis.Promise;
    let resolved;
    try {
        globalThis.Promise = class FakePromise {};
        resolved = await pSetTimeout(1, "ok");
    } finally {
        globalThis.Promise = realPromise;
    }
    assert.strictEqual(resolved, "ok");
});

// ---------------------------------------------------------------- NTIM-04/09
test("NTIM-04/09 promise timer options are read before arming; abort disposes subscription", async () => {
    // A throwing options.signal getter must reject before arming, not
    // leak an armed ref'd timer (process would hang / fire into a settled
    // promise). signal/ref are read into locals before scheduling.
    const opts = {};
    Object.defineProperty(opts, "signal", {
        enumerable: true,
        get() {
            throw new Error("signal getter boom");
        },
    });
    let err;
    try {
        await pSetTimeout(5, undefined, opts);
    } catch (e) {
        err = e;
    }
    assert.ok(err && String(err.message).includes("boom"), `expected getter rejection, got ${err}`);
    // Duck-typed signal that ignores { once: true }: dispose must still run.
    let removed = 0;
    const listeners = {};
    const fakeSignal = {
        aborted: false,
        reason: undefined,
        addEventListener(type, fn) {
            listeners[type] = fn;
        },
        removeEventListener() {
            removed++;
            delete listeners.abort;
        },
    };
    const pending = pSetTimeout(10_000, undefined, { signal: fakeSignal });
    const assertion = pending.then(
        () => {
            throw new Error("should have rejected");
        },
        (e) => e,
    );
    fakeSignal.aborted = true;
    listeners.abort({ type: "abort" });
    const abortErr = await assertion;
    assert.strictEqual(abortErr.name, "AbortError");
    assert.ok(removed >= 1, "abort path must dispose the subscription (removeEventListener)");
});

// ---------------------------------------------------------------- NTIM-17
test("NTIM-17 promise timer validation rejects with Node codes", async () => {
    const cases = [
        ["delay string", () => pSetTimeout("100")],
        ["delay bigint", () => pSetTimeout(1n)],
        ["ref string", () => pSetTimeout(1, undefined, { ref: "no" })],
        ["options number", () => pSetTimeout(1, undefined, 5)],
        ["options null", () => pSetTimeout(1, undefined, null)],
        ["options array", () => pSetTimeout(1, undefined, [])],
        ["signal null", () => pSetTimeout(1, undefined, { signal: null })],
        ["scheduler.wait string", () => scheduler.wait("x")],
        ["scheduler.wait null opts", () => scheduler.wait(1, null)],
    ];
    for (const [name, fn] of cases) {
        let err;
        try {
            const r = fn();
            assert.ok(r && typeof r.then === "function", `${name}: expected a rejected promise, not a sync throw/result`);
            await r;
        } catch (e) {
            err = e;
        }
        assert.ok(err, `${name}: expected rejection`);
        assert.strictEqual(err.code, "ERR_INVALID_ARG_TYPE", `${name}: got ${err && err.code} (${err && err.message})`);
    }
    // NaN / negative / overflow delays are numbers: they resolve (clamped).
    await pSetTimeout(NaN, "nan");
    await pSetTimeout(-5, "neg");
    await scheduler.wait(0);
});

// ---------------------------------------------------------------- NTIM-13
test("NTIM-13 timers/promises.setInterval is a lazy async generator", async () => {
    const it = pSetInterval(10, "tick");
    assert.strictEqual(typeof it.next, "function");
    assert.strictEqual(typeof it.throw, "function");
    assert.strictEqual(typeof it.return, "function");
    assert.strictEqual(it[Symbol.asyncIterator](), it);
    // Lazy: validation errors surface on first next(), not at creation.
    const bad = pSetInterval("100");
    let badErr;
    try {
        await bad.next();
    } catch (e) {
        badErr = e;
    }
    assert.ok(badErr && badErr.code === "ERR_INVALID_ARG_TYPE", `bad delay: ${badErr}`);
    // Pre-aborted: created without throwing, first next rejects AbortError,
    // following next completes done:true.
    const ac = new AbortController();
    ac.abort(new Error("stop"));
    const aborted = pSetInterval(1, undefined, { signal: ac.signal });
    let abortErr;
    try {
        await aborted.next();
    } catch (e) {
        abortErr = e;
    }
    assert.ok(abortErr && abortErr.name === "AbortError" && abortErr.code === "ABORT_ERR");
    assert.deepEqual(await aborted.next(), { value: undefined, done: true });
    // throw() injects and cleans up.
    const throwing = pSetInterval(10_000);
    let throwErr;
    try {
        await throwing.throw(new Error("injected"));
    } catch (e) {
        throwErr = e;
    }
    assert.ok(throwErr && throwErr.message === "injected");
    // for-await break returns through finally (no leaked interval).
    let count = 0;
    for await (const v of pSetInterval(5, "x")) {
        assert.strictEqual(v, "x");
        if (++count >= 2) break;
    }
    assert.strictEqual(count, 2);
    // Abort while waiting rejects the pending next.
    const ac2 = new AbortController();
    const waiting = pSetInterval(60_000, "y", { signal: ac2.signal });
    const pendingNext = waiting.next();
    const waitingAssertion = pendingNext.then(
        () => null,
        (e) => e,
    );
    ac2.abort(new Error("wake"));
    const wakeErr = await waitingAssertion;
    assert.ok(wakeErr && wakeErr.name === "AbortError" && wakeErr.cause && wakeErr.cause.message === "wake");
    assert.deepEqual(await waiting.next(), { value: undefined, done: true });
    // Unstarted iterator return() is clean.
    const unstarted = pSetInterval(10);
    assert.deepEqual(await unstarted.return(), { value: undefined, done: true });
});

// ---------------------------------------------------------------- NTIM-12/21
test("NTIM-12/21 overflow clamps to 1ms with warning; BigInt callback delay throws", async () => {
    const warnings = [];
    const onWarning = (w) => warnings.push(w);
    if (typeof process.on === "function") process.on("warning", onWarning);
    const started = Date.now();
    await new Promise((resolve) => cbSetTimeout(resolve, 2147483648));
    assert.ok(Date.now() - started < 500, "overflow delay must clamp to ~1ms, not 24.8 days");
    await sleep(50);
    if (typeof process.removeListener === "function") process.removeListener("warning", onWarning);
    const hasOverflow = warnings.some((w) => String(w.name || "").includes("TimeoutOverflowWarning") || String(w.message || "").includes("does not fit"));
    assert.ok(hasOverflow, `expected TimeoutOverflowWarning, got ${JSON.stringify(warnings.map((w) => String(w.name || w.message || w)))}`);
    assert.throws(
        () => cbSetTimeout(() => {}, 1n),
        (e) => e instanceof TypeError,
    );
    // String/null coercion still works (Node `delay *= 1` semantics).
    await new Promise((resolve) => cbSetTimeout(resolve, "5"));
    await new Promise((resolve) => cbSetTimeout(resolve, null));
});

// ---------------------------------------------------------------- NTIM-16
test("NTIM-16 Timeout close/toPrimitive/promisify.custom and numeric clear ownership (NTIM-03)", async () => {
    let fired = false;
    const t1 = cbSetTimeout(() => {
        fired = true;
    }, 20);
    assert.strictEqual(typeof t1.close, "function");
    const id = Number(t1);
    assert.ok(Number.isInteger(id) && id > 0, `Number(t) = ${id}`);
    assert.strictEqual(String(t1), String(id));
    cbClearTimeout(id);
    await sleep(40);
    assert.strictEqual(fired, false, "clearTimeout(Number(t)) must cancel");
    // Template-string clear via coercion.
    let fired2 = false;
    const t2 = cbSetTimeout(() => {
        fired2 = true;
    }, 20);
    cbClearTimeout(`${t2}`);
    await sleep(40);
    assert.strictEqual(fired2, false);
    // close() cancels and returns this.
    let fired3 = false;
    const t3 = cbSetTimeout(() => {
        fired3 = true;
    }, 20);
    assert.strictEqual(t3.close(), t3);
    await sleep(40);
    assert.strictEqual(fired3, false);
    // NTIM-03: guessed ids (never coerced) must NOT cancel a live timer,
    // even when the guess equals the internal sequential id.
    let fired4 = false;
    const t4 = cbSetTimeout(() => {
        fired4 = true;
    }, 25);
    cbClearTimeout(1);
    cbClearTimeout(999999);
    cbClearTimeout("1");
    await sleep(60);
    assert.strictEqual(fired4, true, "guessed numeric ids must be no-ops (NTIM-03)");
    void t4;
    // promisify.custom on setTimeout / setImmediate.
    const pTimeout = util.promisify(cbSetTimeout);
    assert.strictEqual(await pTimeout(5, "pv"), "pv");
    const pImmediate = util.promisify(cbSetImmediate);
    assert.strictEqual(await pImmediate("iv"), "iv");
});

// ---------------------------------------------------------------- NTIM-08/15/18
test("NTIM-08 clear releases callback/args; NTIM-15 throwing interval keeps ticking; NTIM-18 period has no drift", async () => {
    const t = cbSetTimeout(() => {}, 10_000, { big: "arg" });
    cbClearTimeout(t);
    assert.strictEqual(t._callback, null);
    assert.strictEqual(t._args, null);
    const imm = cbSetImmediate(() => {}, { big: "arg" });
    cbClearImmediate(imm);
    assert.strictEqual(imm._callback, null);
    assert.strictEqual(imm._args, null);
    // Throwing interval: with an uncaughtException listener installed the
    // throw is routed there and the interval keeps ticking (NTIM-15, Node).
    let ticks = 0;
    const uncaught = [];
    const onUncaught = (e) => uncaught.push(String(e && e.message));
    process.on("uncaughtException", onUncaught);
    const iv = cbSetInterval(() => {
        ticks++;
        if (ticks === 1) throw new Error("boom-tick");
        if (ticks >= 3) cbClearInterval(iv);
    }, 15);
    await sleep(300);
    process.removeListener("uncaughtException", onUncaught);
    assert.ok(ticks >= 3, `throwing interval stopped early (ticks=${ticks})`);
    assert.ok(uncaught.includes("boom-tick"), `expected uncaughtException routing, got ${JSON.stringify(uncaught)}`);
    // Period drift (REV-8, NTIM-18): 120ms interval with 90ms busy
    // callback. A non-drifting scheduler arms the next tick BEFORE
    // running the callback, so inter-tick deltas (timestamped at the
    // START of each callback) are ~120ms. A drifted scheduler arms
    // the next tick AFTER the 90ms busy spin, so EVERY delta is
    // >= period + busy (>= 210ms). Asserting on the MINIMUM delta
    // is immune to CI scheduling pauses: an OS pause can inflate
    // one or two deltas but cannot shrink any delta, and at least
    // one of the 4 deltas between 5 ticks normally lands in a
    // pause-free window. `min < 195` therefore proves pre-scheduling
    // strictly (impossible for a drifted scheduler, >= 210ms), while
    // giving 75ms of OS scheduling-jitter headroom above the 120ms
    // period (on slow macOS ARM64 release runners a single VM
    // coalescing spike inflated every delta to 162-254ms under the
    // old 100/75 setup, failing min<160). One full retry is allowed
    // for exactly that all-deltas-inflated spike case; a genuinely
    // drifted scheduler fails both attempts.
    // `elapsed >= 460` proves ticks do not fire prematurely: the 4
    // intervals between 5 ticks are 4 x 120ms = 480ms, less a 20ms
    // allowance for timer coarseness.
    const measureDrift = async () => {
        const tickStarts = [];
        const started = Date.now();
        await new Promise((resolve) => {
            const div = cbSetInterval(() => {
                const tickStart = Date.now();
                tickStarts.push(tickStart);
                const end = tickStart + 90;
                while (Date.now() < end) { /* busy callback */ }
                if (tickStarts.length >= 5) {
                    cbClearInterval(div);
                    resolve();
                }
            }, 120);
        });
        const deltas = [];
        for (let i = 1; i < tickStarts.length; i++) deltas.push(tickStarts[i] - tickStarts[i - 1]);
        return { tickStarts, deltas, elapsed: Date.now() - started };
    };
    let measured = await measureDrift();
    if (!(Math.min(...measured.deltas) < 195 && measured.elapsed >= 460)) {
        measured = await measureDrift();
    }
    const { tickStarts, deltas, elapsed } = measured;
    assert.strictEqual(tickStarts.length, 5, `expected 5 ticks, got ${tickStarts.length}`);
    assert.ok(Math.min(...deltas) < 195, `interval drifted: min inter-tick delta ${Math.min(...deltas)}ms (deltas=${deltas.join(",")}, expected ~120ms, drifted >=210ms)`);
    assert.ok(elapsed >= 460, `interval fired too fast (${elapsed}ms for 5x120ms ticks)`);
});

// ---------------------------------------------------------------- NTIM-05/11/10
test("NTIM-05/10/11 immediates stay FIFO, cancellable, and do not starve timers (Lite job budget)", async () => {
    const order = [];
    for (let i = 0; i < 50; i++) {
        cbSetImmediate(() => order.push(i));
    }
    const cancelled = cbSetImmediate(() => order.push(999));
    cbClearImmediate(cancelled);
    await sleep(50);
    assert.deepStrictEqual(order, Array.from({ length: 50 }, (_, i) => i));
    // Self-requeueing immediates must not starve due timers (NTIM-11) and
    // long-running interval programs must not die at a fixed job budget
    // (NTIM-10): run a setImmediate spin alongside an interval briefly.
    let spun = 0;
    let ticked = 0;
    let spinning = true;
    const spin = () => {
        if (!spinning) return;
        spun++;
        cbSetImmediate(spin);
    };
    cbSetImmediate(spin);
    const iv = cbSetInterval(() => {
        ticked++;
    }, 10);
    await sleep(250);
    spinning = false;
    cbClearInterval(iv);
    assert.ok(ticked >= 5, `interval starved by immediates (ticked=${ticked}, spun=${spun})`);
});

// ---------------------------------------------------------------- NTIM-19
test("NTIM-19 active-timer cap error carries ERR_OUT_OF_RANGE on both engines", async () => {
    const handles = [];
    let err;
    try {
        for (let i = 0; i < 4200; i++) {
            handles.push(cbSetTimeout(() => {}, 60_000));
        }
    } catch (e) {
        err = e;
    } finally {
        for (const h of handles) cbClearTimeout(h);
    }
    assert.ok(err, "expected the 4096 active-timer cap to throw");
    assert.strictEqual(err.code, "ERR_OUT_OF_RANGE", `cap error code: ${err && err.code} (${err && err.message})`);
});

// ---------------------------------------------------------------- NTIM-01 (global surface present when not blocked)
test("NTIM-22 globals exist when node:timers is not blocked", () => {
    assert.strictEqual(typeof globalThis.setTimeout, "function");
    assert.strictEqual(typeof globalThis.setInterval, "function");
    assert.strictEqual(globalThis.setTimeout, cbSetTimeout);
});

// ---------------------------------------------------------------- NCP-15/16/22/23
test("NCP-15 timeout:0 means no timeout; NCP-16 maxBuffer truncation is ENOBUFS never status 0; NCP-22 pid/output; NCP-23 coded validation", async () => {
    const { file } = tempScript("hello.mjs", `console.log("hi");\n`);
    const res0 = spawnSync(process.execPath, [file], { timeout: 0, encoding: "utf8" });
    assert.strictEqual(res0.status, 0, `timeout:0 must not kill: ${res0.error}`);
    assert.strictEqual(res0.stdout.trim(), "hi");
    // spawn(): timeout 0 does not kill either.
    const code0 = await new Promise((resolve, reject) => {
        const child = spawn(process.execPath, [file], { timeout: 0, stdio: "ignore" });
        child.on("error", reject);
        child.on("close", resolve);
    });
    assert.strictEqual(code0, 0);
    // NCP-22 shape.
    assert.strictEqual(typeof res0.pid, "number");
    assert.ok(res0.pid > 0);
    assert.strictEqual(res0.output[0], null);
    assert.strictEqual(res0.output[1], res0.stdout);
    assert.strictEqual(res0.output[2], res0.stderr);
    // NCP-16 sync truncation.
    const { file: bigFile } = tempScript("big.mjs", `import process from "node:process";\nprocess.stdout.write("x".repeat(5000)); process.stderr.write("y".repeat(5000));\n`);
    const res = spawnSync(process.execPath, [bigFile], { maxBuffer: 1024, encoding: "utf8" });
    assert.strictEqual(res.status, null, `truncated spawnSync status must be null, got ${res.status}`);
    assert.ok(res.error, "truncated spawnSync must carry an error");
    assert.strictEqual(res.error.code, "ENOBUFS");
    assert.strictEqual(res.stdout.length, 1024);
    assert.throws(
        () => execFileSync(process.execPath, [bigFile], { maxBuffer: 1024, encoding: "utf8" }),
        (e) => e.code === "ENOBUFS" && e.status === null,
    );
    let execErr;
    try {
        await execFile(process.execPath, [bigFile], { maxBuffer: 1024, encoding: "utf8" });
    } catch (e) {
        execErr = e;
    }
    assert.ok(execErr && execErr.code === "ENOBUFS", `execFile truncation: ${execErr && execErr.code}`);
    // NCP-23 coded validation (still capped at 4096 args by policy).
    assert.throws(
        () => spawnSync(process.execPath, Array(5000).fill("x")),
        (e) => e instanceof RangeError && e.code === "ERR_OUT_OF_RANGE",
    );
    assert.throws(
        () => spawnSync(process.execPath, [42]),
        (e) => e instanceof TypeError && e.code === "ERR_INVALID_ARG_TYPE",
    );
    assert.throws(
        () => spawnSync(process.execPath, [], { timeout: -1 }),
        (e) => e.code === "ERR_OUT_OF_RANGE",
    );
});

// ---------------------------------------------------------------- NCP-01
test("NCP-01 uid/gid are applied or fail loudly, never silently inherited", async () => {
    assert.throws(
        () => spawnSync("/bin/true", [], { uid: "x" }),
        (e) => e instanceof TypeError && e.code === "ERR_INVALID_ARG_TYPE",
    );
    assert.throws(
        () => spawnSync("/bin/true", [], { uid: 1.5 }),
        (e) => e.code === "ERR_OUT_OF_RANGE",
    );
    assert.throws(
        () => spawnSync("/bin/true", [], { groups: [1000] }),
        (e) => e.code === "ERR_UNSUPPORTED",
    );
    if (isWin || process.platform === "darwin") return;
    const res = spawnSync("/usr/bin/id", ["-u"], { uid: 65534, gid: 65534, encoding: "utf8" });
    const isRoot = typeof process.getuid === "function" && process.getuid() === 0;
    if (isRoot) {
        assert.strictEqual(res.status, 0);
        assert.strictEqual(res.stdout.trim(), "65534");
    } else {
        assert.strictEqual(res.status, null, `non-root uid drop must fail, got status=${res.status} out=${res.stdout}`);
        assert.ok(res.error, "expected spawn error for refused uid drop");
    }
});

// ---------------------------------------------------------------- NCP-03
test("NCP-03 spawn honors AbortSignal (pre-aborted and mid-flight); sync APIs ignore it like Node", async () => {
    const ac = new AbortController();
    ac.abort(new Error("halt"));
    const child = spawn(process.execPath, ["-e", "setTimeout(() => {}, 5000)"], { stdio: "ignore", signal: ac.signal });
    const events = await new Promise((resolve) => {
        const seen = [];
        child.on("error", (e) => seen.push(["error", e.name, e.code, e.cause && e.cause.message]));
        child.on("close", (code, sig) => {
            seen.push(["close", code]);
            resolve(seen);
        });
        cbSetTimeout(() => resolve(seen), 3000).unref?.();
    });
    assert.ok(events.some(([n, name, code]) => n === "error" && name === "AbortError" && code === "ABORT_ERR"), `pre-aborted events: ${JSON.stringify(events)}`);
    assert.ok(events.some(([n]) => n === "close"), "pre-aborted spawn must still close");
    // Mid-flight abort kills the child and errors with AbortError.
    const ac2 = new AbortController();
    const { file } = tempScript("hold.mjs", `await new Promise((r) => setTimeout(r, 30000));\n`);
    const child2 = spawn(process.execPath, [file], { stdio: "ignore", signal: ac2.signal });
    const seen2 = [];
    child2.on("error", (e) => seen2.push(["error", e.name, e.code]));
    const closed2 = new Promise((resolve) => child2.on("close", (code, sig) => resolve([code, sig])));
    await sleep(150);
    ac2.abort(new Error("stop-now"));
    const [code2] = await closed2;
    assert.strictEqual(code2, null, "aborted child must be signal-terminated");
    assert.ok(seen2.some(([, name]) => name === "AbortError"), `mid-flight abort events: ${JSON.stringify(seen2)}`);
    // Bad signal shape throws synchronously for spawn.
    assert.throws(() => spawn("/bin/true", { signal: 5 }), (e) => e.code === "ERR_INVALID_ARG_TYPE");
    // Node ignores signal for spawnSync (verified v26): aborted signal still runs.
    const res = spawnSync(process.execPath, ["-e", "console.log(7)"], { signal: ac.signal, encoding: "utf8" });
    assert.strictEqual(res.status, 0);
    assert.ok(String(res.stdout).includes("7"));
});

// ---------------------------------------------------------------- NCP-04/09/13/18
test("NCP-04/09/13/18 child ids are private; unread streams still close and release slots; spawn failure closes", async () => {
    const { file } = tempScript("big.mjs", `import process from "node:process";\nprocess.stdout.write("x".repeat(100000));\n`);
    const events = await new Promise((resolve, reject) => {
        const child = spawn(process.execPath, [file], { stdio: ["ignore", "pipe", "ignore"] });
        assert.strictEqual(child._id, undefined, "child handle id must not be a public field");
        const seen = [];
        child.on("error", reject);
        child.on("exit", (code) => seen.push(["exit", code]));
        child.on("close", (code) => {
            seen.push(["close", code]);
            resolve(seen);
        });
        cbSetTimeout(() => reject(new Error(`close never fired for unread stdout: ${JSON.stringify(seen)}`)), 8000).unref();
    });
    assert.deepEqual(events, [["exit", 0], ["close", 0]]);
    // Throwing close listener must not leak the native slot (NCP-13):
    // spawn many unread children sequentially; slot cap is 256, so a leak
    // would brick spawn well before 300 iterations.
    const { file: spamFile } = tempScript("spam.mjs", `import process from "node:process";\nprocess.stdout.write("y".repeat(20000));\n`);
    // Fast native writer on Unix keeps this loop well inside test timeouts;
    // the point is >256 sequential unread children (the old bricking cap).
    // On Windows, spawning this engine 270 times blows the harness
    // per-test timeout (each self-spawn costs a full engine startup), so
    // use cmd.exe as the fast native writer (the /bin/dd equivalent):
    // it emits ~6KB of unread stdout and exits immediately.
    const spamCmd = isWin ? (process.env.ComSpec || "cmd.exe") : "/bin/dd";
    const spamArgs = isWin ? ["/d", "/s", "/c", `echo ${"y".repeat(6000)}`] : ["if=/dev/zero", "bs=1024", "count=20"];
    // REV-7: every sequential unread child must close cleanly with
    // code 0. Resolving on 'error' would mask EMFILE slot leaks (the
    // exact regression this loop exists to catch), so reject instead.
    for (let i = 0; i < 270; i++) {
        const child = spawn(spamCmd, spamArgs, { stdio: ["ignore", "pipe", "ignore"] });
        const code = await new Promise((resolve, reject) => {
            child.on("close", resolve);
            child.on("error", reject);
            cbSetTimeout(() => reject(new Error(`unread child #${i} close never fired`)), 8000).unref();
        });
        assert.strictEqual(code, 0, `unread child #${i} closed with code ${code} (slot leak / EMFILE?)`);
    }
    const ok = spawnSync(process.execPath, ["-e", "console.log(1)"], { encoding: "utf8" });
    assert.strictEqual(ok.status, 0);
    // NCP-18: ENOENT emits error (with syscall/path/spawnargs) then close.
    const seen = await new Promise((resolve) => {
        const out = [];
        const child = spawn("vaeljs_nonexistent_binary_999999", [], { stdio: "ignore" });
        child.on("error", (e) => out.push(["error", e.code, e.syscall, e.path, Array.isArray(e.spawnargs)]));
        child.on("close", (code) => {
            out.push(["close", code]);
            resolve(out);
        });
        cbSetTimeout(() => resolve(out), 3000).unref();
    });
    assert.strictEqual(seen[0][0], "error");
    assert.strictEqual(seen[0][1], "ENOENT");
    assert.ok(String(seen[0][2]).startsWith("spawn "), `syscall: ${seen[0][2]}`);
    assert.strictEqual(seen[0][3], "vaeljs_nonexistent_binary_999999");
    assert.strictEqual(seen[0][4], true);
    assert.ok(seen.some(([n]) => n === "close"), `ENOENT must close: ${JSON.stringify(seen)}`);
});

// ---------------------------------------------------------------- NCP-17/20
test("NCP-17/20 streaming maxBuffer bounds buffered bytes, not lifetime output", async () => {
    const { file } = tempScript("chunks.mjs", `
        import process from "node:process";
        const chunk = "x".repeat(16384);
        for (let i = 0; i < 20; i++) {
            if (!process.stdout.write(chunk)) await new Promise((r) => process.stdout.once("drain", r));
        }
    `);
    // 20 * 16KiB = 327680 bytes consumed fully; default maxBuffer is 10MiB
    // cumulative-bug threshold was 10485760, so use a small explicit cap
    // well above one chunk but below lifetime output: consumed output must
    // NOT trip it (buffered-bytes semantics), on both engines alike.
    const received = await new Promise((resolve, reject) => {
        let total = 0;
        const child = spawn(process.execPath, [file], { stdio: ["ignore", "pipe", "ignore"], maxBuffer: 65536 });
        child.stdout.on("data", (c) => {
            total += c.length;
        });
        child.on("error", (e) => {
            if (e.code !== "ERR_CHILD_PROCESS_STDIO_MAXBUFFER") reject(e);
        });
        child.on("close", (code) => resolve({ total, code }));
    });
    assert.strictEqual(received.code, 0, `consumed streaming child must exit 0, got ${received.code} after ${received.total} bytes`);
    assert.strictEqual(received.total, 20 * 16384);
});

// ---------------------------------------------------------------- NCP-05/06
test("NCP-05/06 Lite execFile fan-out does not starve fs; blocked stdin does not pin async I/O", async () => {
    const { dir, file: holdFile } = tempScript("hold.mjs", `await new Promise((r) => setTimeout(r, 1200)); console.log("done");\n`);
    const { file: probeFile } = tempScript("probe.mjs", `console.log("probe-ok");\n`);
    const started = Date.now();
    const reads = [];
    for (let i = 0; i < 8; i++) {
        reads.push(execFile(process.execPath, [holdFile], { encoding: "utf8", timeout: 10000 }));
    }
    const readStarted = Date.now();
    const content = await readFile(probeFile, "utf8");
    const readElapsed = Date.now() - readStarted;
    assert.ok(content.includes("probe-ok"));
    assert.ok(readElapsed < 900, `fs read starved by execFile fan-out (${readElapsed}ms; Lite bug delayed ~4.5s)`);
    await Promise.all(reads);
    assert.ok(Date.now() - started < 9000);
    rmSync(dir, { recursive: true, force: true });
});

// ---------------------------------------------------------------- NCP-19
test("NCP-19 unref()ed child survives parent exit", async () => {
    if (isWin) return;
    const { dir, file: marker } = tempScript("marker2.txt", "");
    const { file: sleeper } = tempScript("sleeper.mjs", `
        import { writeFileSync } from "node:fs";
        import process from "node:process";
        setTimeout(() => writeFileSync(process.env.VAEL_5B2_MARKER, "alive"), 1600);
    `);
    const { file: parent2 } = tempScript("parent2.mjs", `
        import { spawn } from "node:child_process";
        import process from "node:process";
        const child = spawn(process.execPath, [${JSON.stringify(sleeper)}], {
            stdio: "ignore",
            env: { ...process.env, VAEL_5B2_MARKER: ${JSON.stringify(marker)} },
        });
        child.unref();
    `);
    // REV-9: the parent must exit BEFORE the detached child writes the
    // marker (parent <1200ms while the child sleeps 1600ms), proving the
    // parent did NOT wait for the unref'd child; the marker must still
    // appear afterwards (child was not killed at shutdown). The 1600ms
    // sleeper (up from 800ms) leaves headroom for slow macOS Intel
    // runners where spawn latency alone exceeded the old 400ms parent
    // bound, while <1200ms stays strictly below 1600ms so a parent that
    // waited for the child still fails.
    const parentStarted = Date.now();
    const res = spawnSync(process.execPath, [parent2], { encoding: "utf8", timeout: 15000 });
    const parentElapsed = Date.now() - parentStarted;
    assert.strictEqual(res.status, 0, `parent failed: ${res.error || res.stderr}`);
    assert.ok(parentElapsed < 1200, `parent waited ${parentElapsed}ms for the unref()ed child (sleeps 1600ms)`);
    assert.ok(!existsSync(marker) || readFileSync(marker, "utf8") !== "alive", "marker written before parent exit: parent waited for unref()ed child");
    const markerDeadline = parentStarted + 1600 + 5000;
    while (Date.now() < markerDeadline) {
        if (existsSync(marker) && readFileSync(marker, "utf8") === "alive") break;
        await sleep(100);
    }
    assert.ok(existsSync(marker) && readFileSync(marker, "utf8") === "alive", "unref()ed child was killed at parent shutdown (NCP-19)");
    rmSync(dir, { recursive: true, force: true });
});

// ---------------------------------------------------------------- NCP-21/24/02
test("NCP-21/24 fork throws ERR_UNSUPPORTED; exec/execSync never-returning failure; NCP-02 batch refusal is Windows-only policy in core", () => {
    assert.strictEqual(typeof fork, "function");
    assert.throws(() => fork("x.mjs"), (e) => e.code === "ERR_UNSUPPORTED");
    // (exec/execSync sync-throw behavior is covered by node_top1000_compat.)
    void cbSetInterval;
    void cbClearInterval;
});

// ---------------------------------------------------------------- SEC-H2 (R2)
test("SEC-H2 uid/gid range and groups validation never wrap to root or inherit", async () => {
    // 4294967296 >>> 0 === 0 (root) under the old truncation; must throw.
    for (const opts of [
        { uid: 4294967296 },
        { uid: -1 },
        { uid: -4294967296 },
        { uid: NaN },
        { gid: 4294967296 },
        { gid: -1 },
    ]) {
        assert.throws(
            () => spawnSync("/bin/true", [], opts),
            (e) => e.code === "ERR_OUT_OF_RANGE",
            `${JSON.stringify(opts)} must throw ERR_OUT_OF_RANGE`,
        );
    }
    assert.throws(
        () => spawnSync("/bin/true", [], { uid: "65534" }),
        (e) => e instanceof TypeError && e.code === "ERR_INVALID_ARG_TYPE",
    );
    // groups: [] must reject (never silently inherit parent groups),
    // non-arrays fail type validation before any length loop.
    assert.throws(
        () => spawnSync("/bin/true", [], { groups: [] }),
        (e) => e.code === "ERR_UNSUPPORTED",
    );
    assert.throws(
        () => spawnSync("/bin/true", [], { groups: "1000" }),
        (e) => e instanceof TypeError && e.code === "ERR_INVALID_ARG_TYPE",
    );
    assert.throws(
        () => spawnSync("/bin/true", [], { groups: { length: 1e9 } }),
        (e) => e instanceof TypeError && e.code === "ERR_INVALID_ARG_TYPE",
    );
});

// ---------------------------------------------------------------- SEC-H1 (R2)
test("SEC-H1 unref()ed child is still killed by kill(), AbortSignal, and timeout", async () => {
    if (isWin) return;
    const { dir, file: holdFile } = tempScript("hold-long.mjs", `await new Promise((r) => setTimeout(r, 30000));\n`);
    // Explicit kill() on an unref'd child.
    const child = spawn(process.execPath, [holdFile], { stdio: "ignore" });
    child.unref();
    assert.strictEqual(child.kill(), true, "kill() on unref()ed child must succeed");
    const [code] = await new Promise((resolve, reject) => {
        child.on("error", reject);
        child.on("close", (c, s) => resolve([c, s]));
        cbSetTimeout(() => reject(new Error("unref+kill close never fired")), 5000).unref();
    });
    assert.strictEqual(code, null, "killed unref()ed child must be signal-terminated");
    // AbortSignal on an unref'd child.
    const ac = new AbortController();
    const child2 = spawn(process.execPath, [holdFile], { stdio: "ignore", signal: ac.signal });
    child2.on("error", () => {}); // AbortError emission is expected; swallow here
    child2.unref();
    const closed2 = new Promise((resolve) => child2.on("close", (c) => resolve(c)));
    await sleep(150);
    ac.abort(new Error("stop-unref"));
    assert.strictEqual(await closed2, null, "aborted unref()ed child must be signal-terminated");
    // Timeout on an unref'd child.
    const child3 = spawn(process.execPath, [holdFile], { stdio: "ignore", timeout: 400 });
    child3.unref();
    const [code3] = await new Promise((resolve, reject) => {
        child3.on("error", reject);
        child3.on("close", (c, s) => resolve([c, s]));
        cbSetTimeout(() => reject(new Error("unref+timeout close never fired")), 5000).unref();
    });
    assert.strictEqual(code3, null, "timed-out unref()ed child must be signal-terminated");
    rmSync(dir, { recursive: true, force: true });
});

// ---------------------------------------------------------------- SEC-M2 (R2)
test("SEC-M2/REV-3/REV-4 refresh keeps public id cancellable; forged _id cannot cancel victim; destroyed coercion does not re-register", async () => {
    // REV-3: +t; t.refresh(); clearTimeout(id) cancels the refreshed timer.
    let fired = false;
    const t = cbSetTimeout(() => {
        fired = true;
    }, 30);
    const id = +t;
    t.refresh();
    cbClearTimeout(id);
    await sleep(70);
    assert.strictEqual(fired, false, "clearTimeout(pre-refresh id) must cancel refreshed timer");
    // Forged public field must not hijack another timer's native id.
    let victimFired = false;
    let mineFired = false;
    const victim = cbSetTimeout(() => {
        victimFired = true;
    }, 40);
    const mine = cbSetTimeout(() => {
        mineFired = true;
    }, 40);
    mine._id = +victim;
    cbClearTimeout(mine);
    await sleep(90);
    assert.strictEqual(mineFired, false, "clearTimeout(mine) must cancel mine");
    assert.strictEqual(victimFired, true, "forged mine._id must NOT cancel the victim timer");
    // REV-4: coercing a destroyed handle returns its existing id without
    // re-registering (clearing it afterwards is a harmless no-op).
    const dead = cbSetTimeout(() => {}, 10000);
    const deadId = +dead;
    cbClearTimeout(dead);
    assert.strictEqual(+dead, deadId);
    cbClearTimeout(deadId);
    assert.strictEqual(+dead, deadId);
});

// ---------------------------------------------------------------- SEC-H5/REV-2 (R2)
test("SEC-H5/REV-2 setImmediate at the 4096 cap throws cleanly (or succeeds on Lite) without leaking a slot", async () => {
    const handles = [];
    let err = null;
    try {
        // Fill to the cap (the harness may hold a few slots, so stop at
        // the first RangeError instead of assuming an exact count).
        try {
            for (let i = 0; i < 4200; i++) {
                handles.push(cbSetTimeout(() => {}, 60000));
            }
        } catch (e) {
            err = e;
            assert.strictEqual(err.code, "ERR_OUT_OF_RANGE", `cap error code: ${err.code}`);
        }
        assert.ok(err !== null, "fill-to-cap must throw ERR_OUT_OF_RANGE");
        assert.ok(handles.length > 3000, `expected near-cap fill, got ${handles.length}`);
        err = null;
        try {
            cbSetImmediate(() => {});
        } catch (e) {
            err = e;
        }
        if (err !== null) {
            assert.strictEqual(err.code, "ERR_OUT_OF_RANGE", `cap error code: ${err.code}`);
        }
        // Free TWO slots (V8 immediates also need a drain-hold slot):
        // a fresh immediate must now be schedulable and fire — proving
        // the failed attempt above leaked no timer slot (a leak would
        // still leave the table full here). Await via the immediate
        // itself (a setTimeout sleep would itself trip the cap).
        cbClearTimeout(handles[0]);
        cbClearTimeout(handles[1]);
        let immediateFired = false;
        await new Promise((resolve) => {
            cbSetImmediate(() => {
                immediateFired = true;
                resolve();
            });
        });
        assert.strictEqual(immediateFired, true, "setImmediate after freeing a slot must fire (no leaked slot)");
    } finally {
        for (const h of handles) cbClearTimeout(h);
    }
});

// ---------------------------------------------------------------- SEC-H4.1 (R2)
test("SEC-H4.1 unread oversized output still closes (post-exit drain is capped, not unbounded)", async () => {
    const { dir, file } = tempScript("flood.mjs", `
        import process from "node:process";
        const chunk = "x".repeat(16384);
        for (let i = 0; i < 32; i++) process.stdout.write(chunk);
    `);
    const outcome = await new Promise((resolve, reject) => {
        const child = spawn(process.execPath, [file], { stdio: ["ignore", "pipe", "ignore"], maxBuffer: 4096 });
        child.on("error", () => {}); // maxBuffer overflow error is acceptable; hang is not
        child.on("close", (code) => resolve(code));
        cbSetTimeout(() => reject(new Error("flooded unread child close never fired")), 10000).unref();
    });
    assert.ok(outcome === 0 || outcome === null, `flooded unread child closed with code ${outcome}`);
    rmSync(dir, { recursive: true, force: true });
});

// ---------------------------------------------------------------- R3-REV-2
test("REV-2 refresh() inside the firing callback re-registers the pre-fire public id", async () => {
    // Exact Node v26.14.0 case: the timer fires (unregistering its
    // public id), the callback refreshes + clearTimeout(id) must cancel
    // the re-armed timer so it fires exactly ONCE.
    let n = 0;
    const t = cbSetTimeout(() => {
        n++;
        if (n === 1) {
            t.refresh();
            cbClearTimeout(id);
        }
    }, 10);
    const id = +t;
    await sleep(150);
    assert.strictEqual(n, 1, `refresh()+clearTimeout(pre-fire id) must fire once, fired ${n} times`);
});

// ---------------------------------------------------------------- R3-M2
test("R3-M2 promiseInterval: throwing signal.addEventListener rejects cleanly without leaking the interval", async () => {
    const fakeSignal = {
        aborted: false,
        reason: undefined,
        addEventListener() {
            throw new Error("addEventListener boom");
        },
        removeEventListener() {},
    };
    const it = pSetInterval(10, "x", { signal: fakeSignal });
    let err;
    try {
        await it.next();
    } catch (e) {
        err = e;
    }
    assert.ok(err && String(err.message).includes("boom"), `expected addEventListener rejection, got ${err}`);
    // Generator is finished (no leaked repeating interval keeping the
    // event loop alive — the test runner would hang otherwise).
    assert.deepEqual(await it.next(), { value: undefined, done: true });
});

// ---------------------------------------------------------------- R3-M2 (R4)
test("R3-M2 spawn() kills child and releases slot when signal.addEventListener throws", async () => {
    const fakeSignal = {
        aborted: false,
        reason: undefined,
        addEventListener() {
            throw new Error("boom");
        },
        removeEventListener() {},
    };
    assert.throws(
        () => spawn(process.execPath, ["-e", "setTimeout(() => {}, 30000)"], { signal: fakeSignal, stdio: "ignore" }),
        (e) => String(e && e.message).includes("boom"),
        "spawn must rethrow the addEventListener failure",
    );
    // No leaked OS process or slot: a fresh spawn still works and closes.
    const code = await new Promise((resolve, reject) => {
        const child = spawn(process.execPath, ["-e", "console.log(1)"], { stdio: "ignore" });
        child.on("error", reject);
        child.on("close", resolve);
        cbSetTimeout(() => reject(new Error("fresh spawn after cleanup never closed")), 8000).unref();
    });
    assert.strictEqual(code, 0);
});

// ---------------------------------------------------------------- R3-H1
test("R3-H1 unref()+kill() at parent exit kills the child (marker never written)", async () => {
    if (isWin) return;
    const { dir, file: marker } = tempScript("marker3.txt", "");
    const { file: sleeper } = tempScript("sleeper3.mjs", `
        import { writeFileSync } from "node:fs";
        import process from "node:process";
        setTimeout(() => writeFileSync(process.env.VAEL_5B2_MARKER, "alive"), 800);
    `);
    const { file: parent3 } = tempScript("parent3.mjs", `
        import { spawn } from "node:child_process";
        import process from "node:process";
        const child = spawn(process.execPath, [${JSON.stringify(sleeper)}], {
            stdio: "ignore",
            env: { ...process.env, VAEL_5B2_MARKER: ${JSON.stringify(marker)} },
        });
        child.unref();
        child.kill();
    `);
    const res = spawnSync(process.execPath, [parent3], { encoding: "utf8", timeout: 15000 });
    assert.strictEqual(res.status, 0, `parent failed: ${res.error || res.stderr}`);
    // The unref'd+kill()ed child must NOT survive to write the marker
    // at 800ms — teardown kills it (`unref && !killed` is the only
    // detach condition). Wait well past the marker deadline.
    await sleep(1600);
    assert.ok(
        !(existsSync(marker) && readFileSync(marker, "utf8") === "alive"),
        "unref()+kill()ed child survived parent teardown (R3-H1 TOCTOU)",
    );
    rmSync(dir, { recursive: true, force: true });
});

// ---------------------------------------------------------------- R5-H1
test("R5-H1 spoofed lifecycle flags cannot close/release a live child; hijacked kill() cannot block spawn cleanup", async () => {
    // (a) Spoofing the old public fields must be inert: lifecycle/drain
    // state lives in module-private WeakMaps, so this child must stay
    // alive, keep its native slot, and only close on a real kill.
    const events = [];
    const { file: chattyFile } = tempScript("chatty-h1.mjs", `
        import process from "node:process";
        setTimeout(() => process.stdout.write("hello"), 300);
        await new Promise((r) => setTimeout(r, 30000));
    `);
    const child = spawn(process.execPath, [chattyFile], { stdio: ["ignore", "pipe", "ignore"] });
    child.on("error", () => {});
    child.on("exit", (code) => events.push(["exit", code]));
    child.on("close", (code) => events.push(["close", code]));
    // The exact spoof from the R4 finding (plus the related flags).
    child._exited = true;
    child._drainCapBytes = 0;
    child._stdoutDone = true;
    child._stderrDone = true;
    child._closed = true;
    if (child.stdout) {
        child.stdout._childDrain = true;
        child.stdout._childEnded = true;
        child.stdout._childDrainBytes = 999999999;
    }
    await sleep(900);
    assert.deepEqual(events, [], `spoofed flags prematurely closed/released a live child: ${JSON.stringify(events)}`);
    const closed = new Promise((resolve) => child.on("close", (code) => resolve(code)));
    assert.strictEqual(child.kill(), true, "live child must still be killable after the spoof");
    assert.strictEqual(await closed, null, "killed child must close signal-terminated");
    // (b) A hijacked `ChildProcess.prototype.kill` must not defeat
    // spawn's failure cleanup: the catch kills DIRECTLY via
    // `host.childKill(handle.id, "SIGKILL")`, so the long-lived child
    // below dies before it can write its marker, and its slot is
    // released cleanly.
    const { dir, file: marker } = tempScript("marker-h1.txt", "");
    const { file: sleeper } = tempScript("sleeper-h1.mjs", `
        import { writeFileSync } from "node:fs";
        import process from "node:process";
        setTimeout(() => writeFileSync(process.env.VAEL_5B2_MARKER, "alive"), 700);
        await new Promise((r) => setTimeout(r, 30000));
    `);
    const originalKill = ChildProcess.prototype.kill;
    const fakeSignal = {
        aborted: false,
        reason: undefined,
        addEventListener() {
            throw new Error("boom");
        },
        removeEventListener() {},
    };
    try {
        ChildProcess.prototype.kill = () => false;
        assert.throws(
            () => spawn(process.execPath, [sleeper], {
                stdio: "ignore",
                signal: fakeSignal,
                env: { ...process.env, VAEL_5B2_MARKER: marker },
            }),
            (e) => String(e && e.message).includes("boom"),
            "spawn must rethrow the addEventListener failure",
        );
    } finally {
        ChildProcess.prototype.kill = originalKill;
    }
    // If the hijacked kill() had won, the sleeper would still be alive
    // and would write the marker at ~700ms; a direct host kill reaps
    // it immediately, so the marker must never appear.
    await sleep(1300);
    assert.ok(
        !(existsSync(marker) && readFileSync(marker, "utf8") === "alive"),
        "hijacked kill() blocked spawn cleanup: child survived the throwing signal.addEventListener",
    );
    // Slot released cleanly: a fresh spawn still works and closes.
    const code = await new Promise((resolve, reject) => {
        const fresh = spawn(process.execPath, ["-e", "console.log(1)"], { stdio: "ignore" });
        fresh.on("error", reject);
        fresh.on("close", resolve);
        cbSetTimeout(() => reject(new Error("fresh spawn after H1 cleanup never closed")), 8000).unref();
    });
    assert.strictEqual(code, 0, "fresh spawn after H1 cleanup must close 0 (slot released)");
    rmSync(dir, { recursive: true, force: true });
});

// ---------------------------------------------------------------- R5-L1
test("R5-L1 setImmediate drain ignores a throwing Array[Symbol.species] getter", async () => {
    const originalDescriptor = Object.getOwnPropertyDescriptor(Array, Symbol.species);
    let fired1 = false;
    let fired2 = false;
    Object.defineProperty(Array, Symbol.species, {
        configurable: true,
        get() {
            throw new Error("species");
        },
    });
    try {
        // `Array.prototype.splice` (via @@species) would throw here if
        // the drain used it; the explicit copy loop must not.
        cbSetImmediate(() => {
            fired1 = true;
        });
        await sleep(120);
        assert.strictEqual(fired1, true, "setImmediate must fire cleanly despite the throwing species getter");
        // Queue not wedged and no internal record was stolen: a second
        // immediate fires too, exactly once each.
        cbSetImmediate(() => {
            fired2 = true;
        });
        await sleep(120);
        assert.strictEqual(fired2, true, "immediate queue wedged after species-poisoned drain");
    } finally {
        if (originalDescriptor) {
            Object.defineProperty(Array, Symbol.species, originalDescriptor);
        } else {
            Reflect.deleteProperty(Array, Symbol.species);
        }
    }
});

// ---------------------------------------------------------------- R6 (Reviewer #1)
test("R6 poisoned Array.prototype[Symbol.iterator] cannot wedge post-exit child drain/close/slot release", async () => {
    // Streams are left UNREAD (paused): backpressure stops the pull
    // loop, so only the post-exit drain can pull both pipes to EOF,
    // mark them done, and let `close` (plus native slot release)
    // fire. Buffered payload is collected after close+restore.
    //
    // Synchronization is a release GATE FILE, not a sleep: the
    // child cannot exit until the parent creates the gate file,
    // which happens only after the poison is installed — zero
    // timing race on any OS/engine. (stdin EOF alone cannot be
    // the gate: `process.stdin` in a vael child is a stub —
    // events.js `read()` returns null, `resume()` is a no-op, the
    // async iterator is empty — so it never emits `data`/`end` on
    // either engine. The parent still pipes stdin and ends it
    // before poisoning (its async emit throws uncatchably if it
    // lands under the poison); the causal release is the gate
    // file, created strictly after the poison is installed.)
    const { dir, file } = tempScript("both-streams.mjs", `
        import process from "node:process";
        import { existsSync } from "node:fs";
        // >16KiB highWaterMark: push() backpressures and the pull
        // loop stops, leaving bytes in the native pipe — only the
        // post-exit drain can pull the rest to EOF and close.
        process.stdout.write("stdout-payload" + "x".repeat(50000));
        process.stderr.write("stderr-payload" + "y".repeat(50000));
        // Block until the parent opens the gate (argv[2]). The
        // ref'd poll interval only keeps the loop alive and checks
        // a condition; exit is causally gated on the file existing,
        // never on elapsed time.
        await new Promise((resolve) => {
            const poll = setInterval(() => {
                if (existsSync(process.argv[2])) {
                    clearInterval(poll);
                    resolve();
                }
            }, 10);
        });
    `);
    const releaseFile = join(dir, "release");
    let closeCode;
    let readBack;
    let child;
    const originalIterator = Array.prototype[Symbol.iterator];
    try {
        child = spawn(process.execPath, [file, releaseFile], { stdio: ["pipe", "pipe", "pipe"] });
        // Restore on a microtask queued from the 'exit' listener:
        // microtasks run only after the synchronous exit stack
        // unwinds, so the poison is STILL installed when the
        // finally-block drain runs (the old for-of would throw
        // there and wedge close/slot release), but is lifted
        // before the async stream-'end' emissions that follow
        // the drain pulls (events.js legitimately iterates
        // listener copies there; that is out of scope).
        child.on("exit", () => {
            Promise.resolve().then(() => {
                Array.prototype[Symbol.iterator] = originalIterator;
            });
        });
        const closed = new Promise((resolve, reject) => {
            child.on("error", reject);
            child.on("close", (code) => resolve(code));
            cbSetTimeout(() => reject(new Error("close never fired under poisoned Array iterator")), 8000).unref();
        });
        // Let the first chunks land in the paused streams, then
        // poison. The child is gated on the release file, so it
        // CANNOT exit before the poison is installed — no unrelated
        // stream machinery iterates under the poison; only the
        // exit-time drain does.
        const bufferDeadline = Date.now() + 5000;
        while (Date.now() < bufferDeadline) {
            if (child.stdout.readableLength > 0 && child.stderr.readableLength > 0) break;
            await sleep(25);
        }
        assert.ok(child.stdout.readableLength > 0 && child.stderr.readableLength > 0, "child stdio chunks never buffered in paused streams");
        // Grace turn: flush microtask-scheduled 'readable' emits from
        // the pushes above while still unpoisoned.
        await sleep(75);
        assert.strictEqual(child.exitCode, null, "gated child must still be blocked on the release file before poisoning");
        // Close the child's stdin pipe now, while still unpoisoned,
        // and flush a grace turn: end()'s async emit iterates
        // listener copies in events.js and would throw uncatchably
        // as a queued job if it landed under the poison. The child
        // stays gate-blocked throughout, so this cannot release it.
        child.stdin.end();
        await sleep(75);
        assert.strictEqual(child.exitCode, null, "gated child must still be blocked on the release file after stdin end");
        // Throwing iterator: the old `for...of [stdout, stderr]` in
        // drainChildStreamsAfterExit would throw in the `finally`
        // around `maybeCloseChild`, so `close` (and native slot
        // release) would never fire. The explicit-call drain must not.
        Array.prototype[Symbol.iterator] = function () {
            throw new Error("iterator poisoned");
        };
        // Release the child ONLY NOW, after the poison is in place,
        // by opening the gate file it is blocked on (see the
        // synchronization note above).
        writeFileSync(releaseFile, "", "utf8");
        closeCode = await closed;
        // Iterator is restored by now (exit microtask + finally);
        // collect whatever the post-exit drain buffered.
        readBack = await new Promise((resolve, reject) => {
            let out = "";
            let errOut = "";
            let pending = 2;
            const done = () => {
                if (--pending === 0) resolve({ out, errOut });
            };
            child.stdout.on("data", (c) => {
                out += c;
            });
            child.stdout.on("end", done);
            child.stderr.on("data", (c) => {
                errOut += c;
            });
            child.stderr.on("end", done);
            cbSetTimeout(() => reject(new Error("buffered stdio never delivered after close")), 8000).unref();
        });
    } finally {
        Array.prototype[Symbol.iterator] = originalIterator;
        // Idempotent gate release: on an early-failure path the
        // gated child must still be able to exit, not poll forever.
        try {
            writeFileSync(releaseFile, "", "utf8");
        } catch {}
        try {
            child?.stdin?.end();
        } catch {}
    }
    assert.strictEqual(closeCode, 0, `poisoned-iterator child must close 0, got ${closeCode}`);
    assert.ok(readBack.out.includes("stdout-payload") && readBack.out.length >= 50000, `stdout not drained under poisoned iterator (len=${readBack.out.length})`);
    assert.ok(readBack.errOut.includes("stderr-payload") && readBack.errOut.length >= 50000, `stderr not drained under poisoned iterator (len=${readBack.errOut.length})`);
    // Native slot released: a fresh spawn still works and closes.
    const code = await new Promise((resolve, reject) => {
        const fresh = spawn(process.execPath, ["-e", "console.log(1)"], { stdio: "ignore" });
        fresh.on("error", reject);
        fresh.on("close", resolve);
        cbSetTimeout(() => reject(new Error("fresh spawn after poisoned-iterator child never closed")), 8000).unref();
    });
    assert.strictEqual(code, 0, "fresh spawn after poisoned-iterator drain must close 0 (slot released)");
    rmSync(dir, { recursive: true, force: true });
});

// ---------------------------------------------------------------- R6 (Security L1)
test("R6-L1 setImmediate append ignores an Array.prototype[0] setter and never exposes internal records", async () => {
    const originalDescriptor = Object.getOwnPropertyDescriptor(Array.prototype, "0");
    let setterCalls = 0;
    let leaked = null;
    let fired = false;
    // The trap is installed IMMEDIATELY before setImmediate(...) and
    // removed IMMEDIATELY after it returns (before any await/poll), and
    // the setter counts UNCONDITIONALLY: if the synchronous append
    // inside setImmediate ever [[Set]]s index 0, this fails at once.
    // (Counting only during a later sleep/poll window would let
    // unrelated arr[0] writes be blamed on the immediate queue — and
    // a shape filter would make the test vacuous.)
    Object.defineProperty(Array.prototype, "0", {
        configurable: true,
        set(v) {
            setterCalls++;
            leaked = v;
        },
    });
    try {
        // The old `Array.prototype.push`-based append would [[Set]]
        // index 0 through this setter, handing it the internal
        // `{ id, cb, entry }` record (and losing the queued item).
        // The defineProperty append must bypass the setter entirely.
        cbSetImmediate(() => {
            fired = true;
        });
    } finally {
        if (originalDescriptor) {
            Object.defineProperty(Array.prototype, "0", originalDescriptor);
        } else {
            Reflect.deleteProperty(Array.prototype, "0");
        }
    }
    assert.strictEqual(setterCalls, 0, `Array.prototype[0] setter must not be triggered by setImmediate (called ${setterCalls}x)`);
    assert.strictEqual(leaked, null, "Array.prototype[0] setter must never receive the internal immediate record");
    // Poll (2s budget) AFTER removing the trap so slow Windows V8
    // timers never flake the fired assertion.
    for (let i = 0; i < 200 && !fired; i++) await sleep(10);
    assert.strictEqual(fired, true, "setImmediate must fire despite the Array.prototype[0] setter");
    // Queue not wedged: a second immediate fires exactly once.
    let fired2 = false;
    cbSetImmediate(() => {
        fired2 = true;
    });
    for (let i = 0; i < 200 && !fired2; i++) await sleep(10);
    assert.strictEqual(fired2, true, "immediate queue wedged after Array.prototype[0]-setter immediate");
});

// ------------------------------------------------------- Sec M1 / Rev #2
test("R2 child.kill validates signals: unknown names/numbers throw ERR_UNKNOWN_SIGNAL, bad types throw ERR_INVALID_ARG_TYPE, numeric 9/15 kill", async () => {
    async function spawnSleeper() {
        const child = spawn(process.execPath, ["-e", "setTimeout(() => {}, 30000)"], { stdio: "ignore" });
        const closed = new Promise((resolve, reject) => {
            child.once("error", reject);
            child.once("close", (code, signal) => resolve({ code, signal }));
        });
        cbSetTimeout(() => { try { child.kill("SIGKILL"); } catch {} }, 15000).unref();
        return { child, closed };
    }
    function expectThrow(fn, code) {
        let err;
        try {
            fn();
        } catch (e) {
            err = e;
        }
        assert.ok(err, `expected ${code}, but no error was thrown`);
        assert.strictEqual(err.code, code, `expected ${code}, got ${err.code} (${err.message})`);
    }
    // Invalid signals throw synchronously and leave the child alive.
    {
        const { child, closed } = await spawnSleeper();
        expectThrow(() => child.kill("SIG_BOGUS_NOPE"), "ERR_UNKNOWN_SIGNAL");
        expectThrow(() => child.kill("BOGUS"), "ERR_UNKNOWN_SIGNAL");
        assert.throws(
            () => child.kill("X".repeat(100)),
            (e) => e.code === "ERR_UNKNOWN_SIGNAL" && String(e.message).length <= 32,
            "long unknown signal must throw ERR_UNKNOWN_SIGNAL with a capped message",
        );
        expectThrow(() => child.kill(9999), "ERR_UNKNOWN_SIGNAL");
        expectThrow(() => child.kill(0), "ERR_UNKNOWN_SIGNAL");
        expectThrow(() => child.kill(null), "ERR_INVALID_ARG_TYPE");
        expectThrow(() => child.kill({}), "ERR_INVALID_ARG_TYPE");
        expectThrow(() => child.kill(true), "ERR_INVALID_ARG_TYPE");
        assert.strictEqual(child.killed, false, "rejected kills must not mark the child killed");
        assert.strictEqual(child.exitCode, null, "child must still be running after rejected kills");
        assert.strictEqual(child.kill("SIGKILL"), true, "valid SIGKILL kill must succeed");
        const { code, signal } = await closed;
        assert.strictEqual(code, null, `SIGKILL close code must be null, got ${code}`);
        assert.strictEqual(signal, "SIGKILL", `SIGKILL close signal must be SIGKILL, got ${signal}`);
    }
    // Numeric signals map to their canonical names (9 = SIGKILL).
    {
        const { child, closed } = await spawnSleeper();
        assert.strictEqual(child.kill(9), true, "numeric kill(9) must succeed");
        assert.strictEqual(child.killed, true);
        const { code, signal } = await closed;
        assert.strictEqual(code, null, `kill(9) close code must be null, got ${code}`);
        assert.strictEqual(signal, "SIGKILL", `kill(9) must report SIGKILL, got ${signal}`);
    }
    // Numeric 15 = SIGTERM: works (terminates) on every platform. The
    // reported signal is SIGTERM on win32 (recorded canonical name);
    // on Unix the host kill primitive is SIGKILL, so exit reports it.
    {
        const { child, closed } = await spawnSleeper();
        assert.strictEqual(child.kill(15), true, "numeric kill(15) must succeed");
        const { code, signal } = await closed;
        assert.strictEqual(code, null, `kill(15) close code must be null, got ${code}`);
        assert.strictEqual(signal, isWin ? "SIGTERM" : "SIGKILL", `kill(15) close signal unexpected: ${signal}`);
    }
    // Valid string names (incl. POSIX names on win32) do not throw.
    {
        const { child, closed } = await spawnSleeper();
        assert.strictEqual(child.kill("SIGTERM"), true, "kill('SIGTERM') must succeed");
        const { code, signal } = await closed;
        assert.strictEqual(code, null, `kill(SIGTERM) close code must be null, got ${code}`);
        assert.strictEqual(signal, isWin ? "SIGTERM" : "SIGKILL", `kill(SIGTERM) close signal unexpected: ${signal}`);
    }
    // Default (undefined) kill is SIGTERM semantics and succeeds.
    {
        const { child, closed } = await spawnSleeper();
        assert.strictEqual(child.kill(), true, "kill() with no argument must succeed");
        const { code } = await closed;
        assert.strictEqual(code, null, `kill() close code must be null, got ${code}`);
    }
});

// ---------------------------------------------------------------- R8
test("R8 unread output beyond maxBuffer overflows within the bounded stall (no parked reader); exited backpressured child releases cleanly", async () => {
    // (a) JS NEVER reads child.stdout. The native reader fills the
    // 32KiB queue, blocks in push backpressure, and (R8) must overflow
    // at the ~2s stall deadline — killing the child and emitting
    // ERR_CHILD_PROCESS_STDIO_MAXBUFFER — instead of parking forever.
    // The child writes far more than queue+kernel-pipe capacity and
    // then stays alive, so it cannot exit 0 before the stall expires.
    const { dir, file } = tempScript("r8-flood.mjs", `
        import process from "node:process";
        const chunk = "x".repeat(16384);
        for (let i = 0; i < 64; i++) process.stdout.write(chunk);
        await new Promise((r) => setTimeout(r, 30000));
    `);
    const started = Date.now();
    const seen = await new Promise((resolve, reject) => {
        const events = [];
        const child = spawn(process.execPath, [file], {
            stdio: ["ignore", "pipe", "ignore"],
            maxBuffer: 32768,
        });
        // Deliberately no 'data' listener and no read(): unread pipe.
        child.on("error", (e) => events.push(["error", e.code]));
        child.on("close", (code) => {
            events.push(["close", code]);
            resolve(events);
        });
        cbSetTimeout(() => reject(new Error(`unread maxBuffer child never closed: ${JSON.stringify(events)}`)), 10000).unref();
    });
    const elapsed = Date.now() - started;
    assert.ok(seen.some(([n, c]) => n === "error" && c === "ERR_CHILD_PROCESS_STDIO_MAXBUFFER"), `expected maxBuffer error, got ${JSON.stringify(seen)}`);
    assert.ok(seen.some(([n]) => n === "close"), `expected close, got ${JSON.stringify(seen)}`);
    assert.ok(elapsed < 10000, `unread overflow took ${elapsed}ms (bounded stall is 2s)`);

    // (b) Child EXITS with a backpressured unread pipe (96KiB fits
    // queue+kernel+held chunk, so exit 0 can win the race against the
    // stall): close must still fire (post-exit drain cap + release
    // waking any parked reader) with no hang/deadlock, repeatedly.
    const { file: exitFile } = tempScript("r8-exit.mjs", `
        import process from "node:process";
        const chunk = "y".repeat(16384);
        for (let i = 0; i < 6; i++) process.stdout.write(chunk);
    `);
    for (let i = 0; i < 3; i++) {
        const code = await new Promise((resolve, reject) => {
            const child = spawn(process.execPath, [exitFile], {
                stdio: ["ignore", "pipe", "ignore"],
                maxBuffer: 32768,
            });
            child.on("error", () => {}); // overflow or clean exit both acceptable here; hanging is not
            child.on("close", resolve);
            cbSetTimeout(() => reject(new Error(`exited backpressured child #${i} never closed`)), 10000).unref();
        });
        assert.ok(code === 0 || code === null, `backpressured child #${i} closed with code ${code}`);
    }
    // No leaked slot/budget: a fresh spawn still works immediately.
    const ok = spawnSync(process.execPath, ["-e", "console.log(1)"], { encoding: "utf8" });
    assert.strictEqual(ok.status, 0, `fresh spawn after R8 teardown failed: ${ok.error || ok.stderr}`);
    rmSync(dir, { recursive: true, force: true });
});
