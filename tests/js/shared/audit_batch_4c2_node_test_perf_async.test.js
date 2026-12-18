import test from "vael:test";
import assert from "node:assert/strict";
import processModule from "node:process";
import nodeTestDefault, {
    mock,
    run,
    snapshot,
    getTestContext,
} from "node:test";
import { tap, junit, lcov, dot } from "node:test/reporters";
import perfDefault, {
    Performance,
    PerformanceEntry,
    PerformanceMark,
    PerformanceMeasure,
    PerformanceObserver,
    PerformanceObserverEntryList,
    PerformanceResourceTiming,
    constants as perfConstants,
    createHistogram,
    createSlidingWindowHistogram,
    eventLoopUtilization,
    importHistogram,
    monitorEventLoopDelay,
    performance,
    timerify,
} from "node:perf_hooks";
import {
    AsyncLocalStorage,
    AsyncResource,
    executionAsyncId,
    triggerAsyncId,
    executionAsyncResource,
    asyncWrapProviders,
    createHook,
} from "node:async_hooks";
import * as asyncHooksNs from "node:async_hooks";
import { setImmediate } from "node:timers";
import { spawnSync } from "node:child_process";
import { mkdtempSync, writeFileSync, readFileSync, rmSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const isLite = Vael.engine === "vael-lite";
const tickImmediate = () => new Promise((resolve) => setImmediate(resolve));

function runScript(source, options = {}) {
    const dir = mkdtempSync(join(tmpdir(), "vael-batch4c2-"));
    try {
        const file = join(dir, "case.mjs");
        writeFileSync(file, source, "utf8");
        const result = spawnSync(processModule.execPath, [file], {
            encoding: "utf8",
            timeout: 30000,
            cwd: options.cwd ?? dir,
            env: options.env ? { ...processModule.env, ...options.env } : processModule.env,
        });
        return {
            status: result.status,
            stdout: result.stdout ?? "",
            stderr: result.stderr ?? "",
            dir,
            file,
            keep: options.keep === true,
        };
    } catch (err) {
        rmSync(dir, { recursive: true, force: true });
        throw err;
    }
}

function cleanup(result) {
    if (result && result.dir && !result.keep) {
        try { rmSync(result.dir, { recursive: true, force: true }); } catch { /* best-effort */ }
    }
}

async function collectReporter(reporter, events) {
    let out = "";
    for await (const chunk of reporter(events)) out += chunk;
    return out;
}

// ===========================================================================
// node:test — runner semantics via child processes (standalone TAP mode)
// ===========================================================================

test("NTEST-10/19: beforeEach/afterEach run once per test; root hooks run with all skipped", async () => {
    const result = runScript(`
        import test, { describe, before, after, beforeEach, afterEach } from "node:test";
        let be = 0, ae = 0, rootBeforeCtx = "", rootAfterCtx = "";
        before((t) => { rootBeforeCtx = t.name; });
        after((t) => { rootAfterCtx = t.name; });
        beforeEach(() => { be++; });
        afterEach(() => { ae++; });
        describe("outer", () => {
            describe("inner", () => {
                test("leaf", () => {});
            });
        });
        test("skipped-only", { skip: true }, () => {});
        test("report", () => {
            console.log(JSON.stringify({ be, ae, rootBeforeCtx, rootAfterCtx }));
        });
    `);
    try {
        assert.equal(result.status, 0, result.stdout + result.stderr);
        // Root before printed via console.log inside a test is captured as a
        // TAP comment (# … JSON …); extract the counters either way.
        const match = result.stdout.match(/"be":(\d+),"ae":(\d+),"rootBeforeCtx":"([^"]*)","rootAfterCtx":"([^"]*)"/);
        assert.ok(match, result.stdout);
        // beforeEach ran for leaf + report (2); afterEach for report itself
        // has not run yet while its body executes (1).
        assert.equal(Number(match[1]), 2);
        assert.equal(Number(match[2]), 1);
        assert.equal(match[3], "<root>");
    } finally { cleanup(result); }

    const skippedOnly = runScript(`
        import test, { before, after } from "node:test";
        const seen = [];
        before(() => seen.push("BEFORE"));
        after(() => seen.push("AFTER"));
        test("only-skipped", { skip: true }, () => {});
        test("probe", () => { seen.push("probe:" + seen.join(",")); });
    `);
    try {
        assert.equal(skippedOnly.status, 0, skippedOnly.stdout + skippedOnly.stderr);
        assert.match(skippedOnly.stdout, /# skipped 1/);
    } finally { cleanup(skippedOnly); }

    const hooksOnly = runScript(`
        import { before, after } from "node:test";
        before(() => console.log("HOOK_BEFORE_RAN"));
        after(() => console.log("HOOK_AFTER_RAN"));
    `);
    try {
        assert.equal(hooksOnly.status, 0, hooksOnly.stdout + hooksOnly.stderr);
        assert.match(hooksOnly.stdout, /HOOK_BEFORE_RAN/);
        assert.match(hooksOnly.stdout, /HOOK_AFTER_RAN/);
        assert.match(hooksOnly.stdout, /# tests 0/);
    } finally { cleanup(hooksOnly); }
});

test("NTEST-01: Array.prototype.push tampering cannot drop failing tests", async () => {
    const result = runScript(`
        import test from "node:test";
        Array.prototype.push = function () { return this.length; };
        test("silently-dropped", () => { throw new Error("must be reported"); });
        setTimeout(() => { delete Array.prototype.push; }, 30);
    `);
    try {
        assert.equal(result.status, 1, result.stdout);
        assert.match(result.stdout, /not ok 1 - silently-dropped/);
        assert.match(result.stdout, /# fail 1/);
    } finally { cleanup(result); }
});

test("NTEST-11: late registration merges into a single TAP document", async () => {
    const result = runScript(`
        import test from "node:test";
        test("first", () => {});
        setTimeout(() => { test("late", () => { throw new Error("late boom"); }); }, 50);
    `);
    try {
        assert.equal(result.status, 1, result.stdout);
        assert.equal(result.stdout.split("TAP version 13").length - 1, 1, result.stdout);
        assert.match(result.stdout, /# tests 2/);
        assert.match(result.stdout, /# fail 1/);
        assert.match(result.stdout, /not ok 2 - late/);
    } finally { cleanup(result); }
});

test("NTEST-12: module-level test() inside a running test becomes a subtest", async () => {
    const result = runScript(`
        import test from "node:test";
        test("outer", () => {
            test("inner-fails", () => { throw new Error("inner boom"); });
        });
    `);
    try {
        assert.equal(result.status, 1, result.stdout);
        assert.match(result.stdout, /not ok 1 - outer/);
        assert.match(result.stdout, /# tests 2/);
        assert.match(result.stdout, /# fail 2/);
    } finally { cleanup(result); }
});

test("NTEST-16/07: counters include subtests; only-filtered tests are omitted", async () => {
    const counts = runScript(`
        import test from "node:test";
        test("parent", async (t) => {
            await t.test("a", () => {});
            await t.test("b", () => {});
        });
    `);
    try {
        assert.equal(counts.status, 0, counts.stdout);
        assert.match(counts.stdout, /# tests 3/);
        assert.match(counts.stdout, /# pass 3/);
        assert.match(counts.stdout, /# suites 0/);
        assert.match(counts.stdout, /# cancelled 0/);
        assert.match(counts.stdout, /# duration_ms/);
    } finally { cleanup(counts); }

    const only = runScript(`
        import test from "node:test";
        test.only("chosen", () => {});
        test("other", () => { throw new Error("must not run"); });
    `);
    try {
        assert.equal(only.status, 0, only.stdout);
        assert.match(only.stdout, /ok 1 - chosen/);
        assert.doesNotMatch(only.stdout, /other/);
        assert.match(only.stdout, /# tests 1/);
    } finally { cleanup(only); }
});

test("NTEST-15/22/23/26/27: timeout forms, plan-once, options.plan/expectFailure, no-fn, falsy directives", async () => {
    const result = runScript(`
        import test from "node:test";
        test("timeout-zero-sync", { timeout: 0 }, () => {});
        test("timeout-inf", { timeout: Infinity }, () => {});
        test("no-fn");
        test("falsy-skip", { skip: "" }, () => { throw new Error("must not surface"); });
        test("falsy-todo", { todo: "" }, () => {});
        test("options-plan-fails", { plan: 2 }, (t) => { t.assert.ok(true); });
        test("expect-failure-ok", { expectFailure: true }, () => { throw new Error("expected"); });
        test("plan-twice", (t) => {
            t.plan(1);
            t.assert.ok(true);
            try { t.plan(1); console.log("PLAN_TWICE_ACCEPTED"); }
            catch (e) { console.log("PLAN_TWICE:" + e.code); }
        });
    `);
    try {
        assert.equal(result.status, 1, result.stdout);
        assert.match(result.stdout, /ok 1 - timeout-zero-sync/);
        assert.match(result.stdout, /ok 2 - timeout-inf/);
        assert.match(result.stdout, /ok 3 - no-fn\n/);
        assert.match(result.stdout, /# SKIP/);
        assert.match(result.stdout, /ok 5 - falsy-todo # TODO/);
        assert.match(result.stdout, /not ok 6 - options-plan-fails/);
        assert.match(result.stdout, /ok 7 - expect-failure-ok/);
        assert.match(result.stdout, /PLAN_TWICE:ERR_TEST_FAILURE/);
        assert.doesNotMatch(result.stdout, /PLAN_TWICE_ACCEPTED/);
    } finally { cleanup(result); }

    const timedOut = runScript(`
        import test from "node:test";
        test("slow", { timeout: 5 }, async () => {
            await new Promise((r) => setTimeout(r, 60));
        });
    `);
    try {
        assert.equal(timedOut.status, 1, timedOut.stdout);
        assert.match(timedOut.stdout, /not ok 1 - slow/);
        assert.match(timedOut.stdout, /# cancelled 1/);
    } finally { cleanup(timedOut); }
});

test("NTEST-17/28: async suites are awaited and describe returns a promise", async () => {
    const result = runScript(`
        import test, { describe } from "node:test";
        const pending = describe("async suite", async () => {
            await new Promise((r) => setTimeout(r, 5));
            test("late child", () => {});
        });
        console.log("DESCRIBE_THEN:" + (pending && typeof pending.then));
    `);
    try {
        assert.equal(result.status, 0, result.stdout + result.stderr);
        assert.match(result.stdout, /DESCRIBE_THEN:function/);
        assert.match(result.stdout, /ok 1 - late child/);
        assert.match(result.stdout, /# suites 1/);
    } finally { cleanup(result); }
});

test("NTEST-05/21/18: signal brand check, context surface, hook/suite contexts", async () => {
    const result = runScript(`
        import test, { describe, getTestContext } from "node:test";
        // Duck-typed fake signal must be rejected at registration.
        try {
            test("fake-signal", { signal: { addEventListener() {}, removeEventListener() {}, aborted: false } }, () => {});
            console.log("FAKE_SIGNAL_ACCEPTED");
        } catch (e) {
            console.log("FAKE_SIGNAL:" + e.code);
        }
        describe("ctxsuite", (ctx) => {
            console.log("SUITE_SIGNAL:" + (ctx.signal instanceof AbortSignal) + ":" + ctx.name);
        });
        test("ctxprobe", (t) => {
            const problems = [];
            if (typeof t.runOnly !== "function") problems.push("runOnly");
            if (typeof t.log !== "function") problems.push("log");
            if (t.error !== null) problems.push("error");
            if (typeof t.passed !== "boolean") problems.push("passed");
            if (t.attempt !== 0) problems.push("attempt");
            if (!Array.isArray(t.tags)) problems.push("tags");
            if (t.workerId !== undefined) problems.push("workerId");
            if (typeof t.fullName !== "string") problems.push("fullName");
            if (typeof t.filePath !== "string") problems.push("filePath");
            if (getTestContext() !== t) problems.push("getTestContext");
            t.log("hello-log");
            console.log("CTX_PROBLEMS:" + (problems.join(",") || "none"));
        });
    `);
    try {
        assert.equal(result.status, 0, result.stdout + result.stderr);
        assert.match(result.stdout, /FAKE_SIGNAL:ERR_INVALID_ARG_TYPE/);
        assert.doesNotMatch(result.stdout, /FAKE_SIGNAL_ACCEPTED/);
        assert.match(result.stdout, /SUITE_SIGNAL:true:ctxsuite/);
        assert.match(result.stdout, /CTX_PROBLEMS:none/);
        assert.match(result.stdout, /# hello-log/);
    } finally { cleanup(result); }
});

test("NTEST-06: test stdout cannot forge TAP result lines", async () => {
    const result = runScript(`
        import test from "node:test";
        test("noisy", () => {
            console.log("not ok 99 - forged");
            console.log("Bail out!");
        });
    `);
    try {
        assert.equal(result.status, 0, result.stdout + result.stderr);
        assert.match(result.stdout, /# not ok 99 - forged/);
        assert.doesNotMatch(result.stdout, /^not ok 99 - forged$/m);
        assert.match(result.stdout, /# pass 1/);
        assert.match(result.stdout, /# fail 0/);
    } finally { cleanup(result); }
});

test("NTEST-20/24/25/04: mock value helpers, options-only fn, method getter, timers, restore isolation", async () => {
    const result = runScript(`
        import test, { mock } from "node:test";
        test("mockapi", (t) => {
            // options-only fn
            const limited = mock.fn({ times: 2 });
            limited(); limited();
            t.assert.equal(limited.mock.callCount(), 2);
            // value helpers
            const f = mock.fn(() => 1);
            f.mock.mockReturnValue(7);
            t.assert.equal(f(), 7);
            const g = mock.fn(async () => 1);
            g.mock.mockResolvedValue(9);
            const obj = { get x() { return 1; } };
            const gm = mock.method(obj, "x", undefined, { getter: true });
            t.assert.equal(obj.x, 1);
            gm.mock.restore();
            // property
            const target = { v: 1 };
            mock.property(target, "v", 5);
            t.assert.equal(target.v, 5);
            mock.restoreAll();
            t.assert.equal(target.v, 1);
            // timers
            t.assert.equal(typeof mock.timers.tick, "function");
            mock.timers.enable({ apis: ["setTimeout", "clearTimeout"] });
            let fired = 0;
            setTimeout(() => { fired++; }, 10);
            mock.timers.tick(10);
            mock.timers.reset();
            t.assert.equal(fired, 1);
        });
        test("restore-isolation", (t) => {
            const target = { a: () => 1, b: () => 2 };
            t.mock.method(target, "a", () => 10);
            t.mock.method(target, "b", () => 20);
            Object.freeze(target);
        });
        test("after-restore-throw", (t) => {
            // The frozen-target restore failure from the previous test must
            // not leak the mock of "a" into this test. The target object is
            // out of scope here; instead verify a fresh tracker is clean.
            const fresh = { v: () => 3 };
            t.assert.equal(fresh.v(), 3);
        });
    `);
    try {
        // The restore-isolation test freezes its target, so its own restore
        // fails and that test is reported failed — but the run must still
        // complete and report the following test.
        assert.match(result.stdout, /ok 1 - mockapi/);
        assert.match(result.stdout, /ok 3 - after-restore-throw/);
    } finally { cleanup(result); }

    const freezeCase = runScript(`
        import test from "node:test";
        const target = { a: () => 1, b: () => 2 };
        test("freeze-restore", (t) => {
            t.mock.method(target, "a", () => 10);
            t.mock.method(target, "b", () => 20);
            // Only a becomes non-configurable/non-writable after mocking;
            // b stays fully restorable.
            Object.defineProperty(target, "a", { configurable: false, writable: false });
        });
        test("observe", (t) => {
            // b IS restored despite the a restore failure, and a
            // remains mocked because its restore was rejected.
            t.assert.equal(target.b(), 2);
            t.assert.equal(target.a(), 10);
        });
    `);
    try {
        // The failure on a is reported for freeze-restore (exit 1),
        // while b was still restored (observe passes).
        assert.equal(freezeCase.status, 1, freezeCase.stdout);
        assert.match(freezeCase.stdout, /not ok 1 - freeze-restore/);
        assert.match(freezeCase.stdout, /ok 2 - observe/);
    } finally { cleanup(freezeCase); }
});

test("NTEST-13/29: run() programmatic stream and concurrency:true width", async () => {
    const result = runScript(`
        import { run } from "node:test";
        const events = [];
        for await (const event of run({ files: [] })) events.push(event);
        const summary = events.find((e) => e.type === "test:summary");
        console.log("RUN_SUMMARY:" + JSON.stringify(summary && summary.data.counts));
        let header = "";
        for await (const chunk of run({ files: [], reporter: "tap" })) header += chunk;
        console.log("RUN_TAP:" + header.startsWith("TAP version 13"));
    `);
    try {
        assert.equal(result.status, 0, result.stdout + result.stderr);
        assert.match(result.stdout, /RUN_SUMMARY:/);
        assert.match(result.stdout, /"tests":0/);
        assert.match(result.stdout, /RUN_TAP:true/);
    } finally { cleanup(result); }

    const conc = runScript(`
        import test from "node:test";
        let active = 0, peak = 0;
        test("wide", { concurrency: true }, async (t) => {
            const jobs = [];
            for (let i = 0; i < 40; i++) {
                jobs.push(t.test("s" + i, async () => {
                    active++;
                    if (active > peak) peak = active;
                    await new Promise((r) => setTimeout(r, 15));
                    active--;
                }));
            }
            await Promise.all(jobs);
        });
        test("report-peak", () => { console.log("PEAK:" + peak); });
    `);
    try {
        assert.equal(conc.status, 0, conc.stdout + conc.stderr);
        const m = conc.stdout.match(/PEAK:(\d+)/);
        assert.ok(m, conc.stdout);
        assert.ok(Number(m[1]) > 32, `peak=${m[1]} must exceed the old 32 cap`);
    } finally { cleanup(conc); }
});

test("NTEST-14: snapshot update, match, and mismatch", async () => {
    const dir = mkdtempSync(join(tmpdir(), "vael-batch4c2-snap-"));
    try {
        const file = join(dir, "snapcase.mjs");
        const make = (value) => `
            import test from "node:test";
            test("snap", (t) => { t.assert.snapshot(${value}); });
        `;
        writeFileSync(file, make("{ a: 1 }"), "utf8");
        const updateEnv = { ...processModule.env, VAEL_TEST_UPDATE_SNAPSHOTS: "1" };
        let r = spawnSync(processModule.execPath, [file], { encoding: "utf8", timeout: 30000, env: updateEnv, cwd: dir });
        assert.equal(r.status, 0, (r.stdout ?? "") + (r.stderr ?? ""));
        assert.ok(existsSync(file + ".snapshot"), "snapshot file written");

        r = spawnSync(processModule.execPath, [file], { encoding: "utf8", timeout: 30000, cwd: dir });
        assert.equal(r.status, 0, (r.stdout ?? "") + (r.stderr ?? ""));

        writeFileSync(file, make("{ a: 2 }"), "utf8");
        r = spawnSync(processModule.execPath, [file], { encoding: "utf8", timeout: 30000, cwd: dir });
        assert.equal(r.status, 1, (r.stdout ?? "") + (r.stderr ?? ""));
        assert.match((r.stdout ?? "") + (r.stderr ?? ""), /[Ss]napshot mismatch/);

        // Windows-path regression: a spaced absolute path must round-trip
        // through stack capture (snapshot sibling) and through
        // `run({ files })` file:// conversion cleanly. On POSIX the same
        // assertions prove the path stays untouched (no %20 mangling, no
        // leading-slash stripping beyond the file:// scheme).
        const spacedFile = join(dir, "snap case.mjs");
        writeFileSync(spacedFile, make("{ a: 1 }"), "utf8");
        r = spawnSync(processModule.execPath, [spacedFile], { encoding: "utf8", timeout: 30000, env: updateEnv, cwd: dir });
        assert.equal(r.status, 0, (r.stdout ?? "") + (r.stderr ?? ""));
        assert.ok(existsSync(spacedFile + ".snapshot"), "spaced snapshot file written next to the spaced source");

        const runnerFile = join(dir, "run-files.mjs");
        writeFileSync(runnerFile, `
            import { run } from "node:test";
            let summary = null;
            for await (const event of run({ files: [${JSON.stringify(spacedFile)}] })) {
                if (event.type === "test:summary") summary = event.data;
            }
            console.log("RUN_FILES_OK:" + summary.success + ":" + summary.counts.passed + ":" + summary.counts.failed);
        `, "utf8");
        r = spawnSync(processModule.execPath, [runnerFile], { encoding: "utf8", timeout: 30000, cwd: dir });
        assert.equal(r.status, 0, (r.stdout ?? "") + (r.stderr ?? ""));
        assert.match((r.stdout ?? "") + (r.stderr ?? ""), /RUN_FILES_OK:true:1:0/);
    } finally {
        rmSync(dir, { recursive: true, force: true });
    }
});

test("NTEST-14b: Windows drive, extended-prefix, and UNC path helpers", () => {
    // Reviewer R1 regression: the extended-prefix literal in test.js must
    // match the 4-character runtime prefix `\\?\` (two backslashes, `?`,
    // backslash — JS source "\\\\?\\"), not `\?\`. The helpers are internal
    // closures, so extract them verbatim from the embedded source (the
    // same technique as tests/js/fixtures/local_message_channel.js) and
    // exercise them with bootstrap shims; the string logic is
    // platform-independent, so these assertions hold on POSIX too.
    const source = readFileSync(fileURLToPath(new URL(
        "../../../vaeljs-node-core/src/js/test.js", import.meta.url,
    )), "utf8");
    const start = source.indexOf("const windowsDriveAbsoluteRe");
    const end = source.indexOf("function captureFilePath()");
    assert.ok(start !== -1 && end > start, "path helper segment found in test.js");
    const segment = source.slice(start, end);
    const bindings = {
        bootProtos: { regExpTest: (re, s) => re.test(s) },
        bootDecodeURIComponent: (s) => decodeURIComponent(s),
        stringStartsWith: (s, prefix) => s.startsWith(prefix),
        stringEndsWith: (s, suffix) => s.endsWith(suffix),
        stringSlice: (s, from, to) => s.slice(from, to),
        stringIndexOf: (s, needle) => s.indexOf(needle),
        stringReplace: (s, pattern, replacement) => s.replace(pattern, replacement),
        stringToLowerCase: (s) => s.toLowerCase(),
        stringCoerce: (value) => String(value),
        processMod: { platform: processModule.platform },
        osMeta: { platform: processModule.platform },
    };
    const helpers = new Function(
        ...Object.keys(bindings),
        segment + "\nreturn { pathToFileUrl, normalizeCapturedStackPath, stripWindowsExtendedPrefix };",
    )(...Object.values(bindings));
    const { pathToFileUrl, stripWindowsExtendedPrefix } = helpers;
    const normalizeFilePath = helpers.normalizeCapturedStackPath;

    assert.equal(pathToFileUrl("\\\\?\\C:\\foo bar.mjs", "C:\\cwd"), "file:///C:/foo%20bar.mjs");
    assert.equal(pathToFileUrl("\\\\?\\C:\\foo.mjs", "C:/cwd"), "file:///C:/foo.mjs");
    assert.equal(pathToFileUrl("\\\\?\\UNC\\server\\share\\foo.mjs", "C:\\cwd"), "file://server/share/foo.mjs");
    assert.equal(pathToFileUrl("\\\\server\\share\\foo.mjs", "C:\\cwd"), "file://server/share/foo.mjs");
    assert.equal(pathToFileUrl("C:\\Users\\a b\\case.test.mjs", "D:\\repo"), "file:///C:/Users/a%20b/case.test.mjs");
    assert.equal(pathToFileUrl("/tmp/a\\b.mjs", "/"), "file:///tmp/a%5Cb.mjs");
    // Extended UNC with forward slashes normalizes to the backslash form
    // on every platform, so it stays UNC even on POSIX.
    assert.equal(pathToFileUrl("//?/UNC/server/share/a.test.js", "/"), "file://server/share/a.test.js");
    assert.equal(pathToFileUrl("//?\\UNC\\server\\share\\a.test.js", "/"), "file://server/share/a.test.js");
    assert.equal(stripWindowsExtendedPrefix("//?/UNC/server/share/a.test.js"), "\\\\server/share/a.test.js");
    assert.equal(stripWindowsExtendedPrefix("//?\\UNC\\server\\share\\a.test.js"), "\\\\server\\share\\a.test.js");
    assert.equal(normalizeFilePath("file:///tmp/a%5Cb.mjs"), "/tmp/a\\b.mjs");
    if (processModule.platform === "win32") {
        assert.equal(pathToFileUrl("//server/share/a.test.js", "C:\\cwd"), "file://server/share/a.test.js");
    } else {
        // POSIX: a leading "//" is an ordinary absolute path, not a UNC
        // host. Node's pathToFileURL("//tmp/a.mjs").href collapses the
        // redundant leading slashes, and the result round-trips.
        assert.equal(pathToFileUrl("//tmp/a.mjs", "/"), "file:///tmp/a.mjs");
        assert.equal(pathToFileUrl("//server/share/a.test.js", "/"), "file:///server/share/a.test.js");
        assert.equal(fileURLToPath(pathToFileUrl("//tmp/a.mjs", "/")), "/tmp/a.mjs");
        assert.equal(fileURLToPath("file:///tmp/a%5Cb.mjs"), "/tmp/a\\b.mjs");
    }
    assert.equal(normalizeFilePath("file:///C:/Users/a%20b/snap.mjs"), "C:/Users/a b/snap.mjs");
    assert.equal(normalizeFilePath("\\\\?\\C:\\Users\\a b\\snap.mjs"), "C:\\Users\\a b\\snap.mjs");
    assert.equal(normalizeFilePath("\\\\?\\UNC\\server\\share\\snap.mjs"), "\\\\server\\share\\snap.mjs");
    assert.equal(stripWindowsExtendedPrefix("\\\\?\\C:\\foo.mjs"), "C:\\foo.mjs");
    assert.equal(stripWindowsExtendedPrefix("\\\\?\\UNC\\server\\share\\foo.mjs"), "\\\\server\\share\\foo.mjs");
});

test("NTEST-02/30/31: reporter escaping survives String.prototype.replace tampering; junit time validated", async () => {
    // Direct reporter checks (in-process).
    const tampered = await (async () => {
        const original = String.prototype.replace;
        try {
            String.prototype.replace = function () { return String(this); };
            return await collectReporter(tap, [
                { type: "test:pass", data: { name: "victim\nnot ok 99 - forged", testNumber: 1 } },
            ]);
        } finally {
            String.prototype.replace = original;
        }
    })();
    assert.doesNotMatch(tampered, /^not ok 99 - forged$/m);
    assert.match(tampered, /ok 1 - victim not ok 99 - forged/);

    const junitOut = await collectReporter(junit, [
        { type: "test:fail", data: { name: "x", testNumber: 1, details: { error: "boom", duration_ms: NaN } } },
        { type: "test:pass", data: { name: "y", testNumber: 2, details: { duration_ms: -5 } } },
        { type: "test:pass", data: { name: "z", todo: "later", testNumber: 3, details: { duration_ms: Infinity } } },
    ]);
    assert.match(junitOut, /time="0"/);
    assert.doesNotMatch(junitOut, /NaN|Infinity/);
    assert.match(junitOut, /tests="3"/);
    assert.match(junitOut, /type="todo"/);

    const dotOut = await collectReporter(dot, [
        { type: "test:pass", data: { name: "a", testNumber: 1 } },
        { type: "test:pass", data: { name: "b", skip: true, testNumber: 2 } },
        { type: "test:fail", data: { name: "c", testNumber: 3 } },
    ]);
    assert.equal(dotOut, ".X\n");

    const lcovOut = await collectReporter(lcov, [{
        type: "test:coverage",
        data: { summary: { files: [{ path: "src/x.js", lines: [{ line: 1, count: 2 }], branches: [{ line: 1, branch: 0, count: 1 }] }] } },
    }]);
    assert.match(lcovOut, /LF:1/);
    assert.match(lcovOut, /BRF:1/);
    assert.match(lcovOut, /end_of_record/);
});

test("NTEST exports surface: run/snapshot/getTestContext/assert/skip/todo/only/expectFailure", () => {
    assert.equal(typeof run, "function");
    assert.equal(typeof snapshot.setDefaultSnapshotSerializers, "function");
    assert.equal(typeof snapshot.setResolveSnapshotPath, "function");
    assert.equal(typeof getTestContext, "function");
    assert.equal(getTestContext(), undefined);
    assert.equal(typeof nodeTestDefault.skip, "function");
    assert.equal(typeof nodeTestDefault.todo, "function");
    assert.equal(typeof nodeTestDefault.only, "function");
    assert.ok(nodeTestDefault.assert !== undefined);
    assert.equal(nodeTestDefault.run, run);
    assert.equal(nodeTestDefault.snapshot, snapshot);
});

// ===========================================================================
// node:perf_hooks
// ===========================================================================

test("NPERF-01: perf internals survive Array/Set/global tampering", async () => {
    const originalPush = Array.prototype.push;
    try {
        Array.prototype.push = function () { return this.length; };
        const name = "tamper-mark-" + String(performance.now());
        performance.mark(name);
        assert.equal(performance.getEntriesByName(name, "mark").length, 1);
    } finally {
        Array.prototype.push = originalPush;
    }
    performance.clearMarks("tamper-mark-" + String(performance.now()));

    let iteratorCalled = false;
    const originalIterator = Set.prototype[Symbol.iterator];
    try {
        Set.prototype[Symbol.iterator] = function () {
            iteratorCalled = true;
            throw new Error("tampered observer dispatched");
        };
        performance.mark("tamper-iter-mark");
        assert.equal(iteratorCalled, false);
        assert.equal(performance.getEntriesByName("tamper-iter-mark", "mark").length, 1);
    } finally {
        Set.prototype[Symbol.iterator] = originalIterator;
        performance.clearMarks("tamper-iter-mark");
    }
});

test("NPERF-03: timerify records nothing without an observer and never enters the timeline", async () => {
    performance.clearMarks();
    performance.clearMeasures();
    const fn = timerify(function bar() { return 1; });
    fn(); fn(); fn();
    assert.equal(performance.getEntriesByType("function").length, 0);

    const delivered = [];
    const obs = new PerformanceObserver((list) => {
        for (const e of list.getEntries()) delivered.push(e);
    });
    obs.observe({ entryTypes: ["function"] });
    try {
        performance.mark("timerify-start");
        fn(); fn();
        await tickImmediate();
        await tickImmediate();
        assert.equal(delivered.length, 2);
        assert.equal(delivered[0].name, "bar");
        assert.equal(performance.getEntriesByType("function").length, 0);
        // Marks are not evicted by timerify traffic: measure still resolves.
        const span = performance.measure("timerify-span", "timerify-start");
        assert.ok(span.duration >= 0);
    } finally {
        obs.disconnect();
        performance.clearMarks("timerify-start");
        performance.clearMeasures("timerify-span");
    }
});

test("NPERF-04/08/10: numeric monotonic clock, ELU deltas, worker timeOrigin alignment", async () => {
    const a = performance.now();
    const b = performance.now();
    assert.ok(typeof a === "number" && Number.isFinite(a));
    assert.ok(b >= a);

    const first = eventLoopUtilization();
    assert.ok(first.idle >= 0 && first.active >= 0);
    assert.ok(first.utilization >= 0 && first.utilization <= 1);
    const busyEnd = performance.now() + 25;
    while (performance.now() < busyEnd) { /* busy */ }
    await new Promise((resolve) => setTimeout(resolve, 15));
    const delta = eventLoopUtilization(first);
    assert.ok(delta.idle + delta.active > 0, JSON.stringify(delta));
    assert.ok(delta.utilization >= 0 && delta.utilization <= 1);
    assert.ok(Number.isFinite(performance.timeOrigin) && performance.timeOrigin > 0);
    assert.ok(Math.abs(Date.now() - (performance.timeOrigin + performance.now())) < 5000);

    const result = runScript(`
        import { Worker } from "node:worker_threads";
        import { writeFileSync, mkdirSync } from "node:fs";
        import { join } from "node:path";
        import { tmpdir } from "node:os";
        import process from "node:process";
        const dir = join(tmpdir(), "vael-batch4c2-worker-" + process.pid);
        mkdirSync(dir, { recursive: true });
        const workerFile = join(dir, "w.mjs");
        writeFileSync(workerFile, "import { parentPort } from 'node:worker_threads'; parentPort.postMessage({ now: performance.now(), timeOrigin: performance.timeOrigin });");
        await new Promise((r) => setTimeout(r, 100));
        const main = { now: performance.now(), timeOrigin: performance.timeOrigin };
        const worker = new Worker(workerFile);
        const msg = await new Promise((resolve) => worker.once("message", resolve));
        await worker.terminate();
        console.log("WORKER_DIFF_TO:" + Math.abs(msg.timeOrigin - main.timeOrigin));
        console.log("WORKER_DIFF_NOW:" + Math.abs(msg.now - main.now));
    `);
    try {
        assert.equal(result.status, 0, result.stdout + result.stderr);
        const to = Number(result.stdout.match(/WORKER_DIFF_TO:(\d+(?:\.\d+)?)/)?.[1]);
        const nw = Number(result.stdout.match(/WORKER_DIFF_NOW:(\d+(?:\.\d+)?)/)?.[1]);
        assert.ok(Number.isFinite(to) && to < 5, `timeOrigin diff=${to}`);
        assert.ok(Number.isFinite(nw) && nw < 500, `now diff=${nw} (worker boot latency; must not reset to ~0)`);
    } finally { cleanup(result); }
});

test("NPERF-05/09/14/20/21: monitor records full intervals; histogram percentiles cover full population privately", async () => {
    assert.equal(typeof monitorEventLoopDelay, "function");
    assert.equal(typeof perfDefault.monitorEventLoopDelay, "function");
    const monitor = monitorEventLoopDelay({ resolution: 10 });
    assert.equal(Object.getOwnPropertyNames(monitor).length, 0);
    assert.doesNotThrow(() => JSON.stringify(monitor));
    monitor.enable();
    await new Promise((resolve) => setTimeout(resolve, 250));
    monitor.disable();
    assert.ok(monitor.count >= 3, `count=${monitor.count}`);
    assert.ok(monitor.mean > 4e6 && monitor.mean < 200e6, `mean=${monitor.mean} should be ~resolution in ns`);
    assert.deepEqual([...monitor.percentiles.keys()], [0, 50, 75, 100]);
    // Node reports bucket-quantized percentile(100), which may differ from
    // the exact max slightly (bucket representative, either side).
    assert.ok(monitor.percentiles.get(100) > monitor.max * 0.5 && monitor.percentiles.get(100) < monitor.max * 1.5 + 1000000);

    const hist = createHistogram();
    for (let i = 0; i < 10000; i++) hist.record(i);
    assert.equal(hist.count, 10000);
    assert.equal(hist.mean, 4999.5);
    const p99 = hist.percentile(99);
    assert.ok(p99 >= 9000 && p99 <= 10000, `p99=${p99}`);
    assert.deepEqual([...hist.percentiles.keys()], [0, 50, 75, 87.5, 100]);
    assert.deepEqual(Object.getOwnPropertyNames(hist), []);
    assert.doesNotThrow(() => JSON.stringify(hist));
    assert.throws(() => hist.record(0.5), (e) => e.code === "ERR_OUT_OF_RANGE");
    assert.throws(() => hist.record(-1), (e) => e.code === "ERR_OUT_OF_RANGE");
    assert.throws(() => hist.percentile(0), (e) => e.code === "ERR_OUT_OF_RANGE");

    const roundtrip = importHistogram(hist.export());
    assert.equal(roundtrip.count, 10000);
    assert.equal(roundtrip.mean, 4999.5);

    const sliding = createSlidingWindowHistogram({ chunks: 2, recordsPerChunk: 3 });
    sliding.record(5); sliding.record(50); sliding.record(7);
    const snap = sliding.snapshot();
    assert.equal(snap.count, 3);
    assert.equal(snap.min, 5);
});

test("NPERF-06/07/11/12: clear compaction, bounded observer buffer, check-phase delivery, chronological order", async () => {
    for (let i = 0; i < 50; i++) {
        performance.mark("mix-m");
        performance.measure("mix-meas", "mix-m");
    }
    performance.clearMarks("mix-m");
    assert.equal(performance.getEntriesByType("mark").filter((e) => e.name === "mix-m").length, 0);
    assert.ok(performance.getEntriesByType("measure").filter((e) => e.name === "mix-meas").length > 0);
    performance.clearMeasures("mix-meas");

    const seen = [];
    const obs = new PerformanceObserver((list) => {
        for (const e of list.getEntries()) seen.push(e.name);
    });
    obs.observe({ type: "mark" });
    performance.mark("delivery-order-check");
    await Promise.resolve();
    assert.equal(seen.includes("delivery-order-check"), false, "callback must not run in a microtask");
    await tickImmediate();
    assert.equal(seen.includes("delivery-order-check"), true);
    obs.disconnect();

    const burst = new PerformanceObserver(() => {});
    burst.observe({ entryTypes: ["mark"] });
    for (let i = 0; i < 20000; i++) performance.mark("burst");
    const pending = burst.takeRecords();
    assert.ok(pending.length <= 10000, `pending=${pending.length} must be bounded`);
    burst.disconnect();
    performance.clearMarks("burst");
    performance.clearMarks("delivery-order-check");

    performance.mark("ord-late", { startTime: 100 });
    performance.mark("ord-early", { startTime: 1 });
    const names = performance.getEntriesByType("mark").map((e) => e.name);
    assert.ok(names.indexOf("ord-early") < names.indexOf("ord-late"), names.join(","));
    performance.clearMarks("ord-late");
    performance.clearMarks("ord-early");
});

test("NPERF-13/15/16/17/18: entry immutability, exports, measure/mark validation, constants, toJSON", () => {
    assert.equal(typeof Performance, "function");
    assert.equal(typeof PerformanceObserverEntryList, "function");
    assert.equal(typeof PerformanceResourceTiming, "function");
    assert.equal(typeof createHistogram, "function");
    assert.equal(typeof createSlidingWindowHistogram, "function");
    assert.equal(typeof eventLoopUtilization, "function");
    assert.equal(typeof importHistogram, "function");
    assert.equal(typeof timerify, "function");
    assert.equal(perfDefault.timerify, timerify);
    assert.equal(perfDefault.createHistogram, createHistogram);

    assert.equal(perfConstants.NODE_PERFORMANCE_GC_MINOR_MARK_SWEEP, 2);
    assert.ok(PerformanceObserver.supportedEntryTypes.includes("resource"));
    assert.ok(PerformanceObserver.supportedEntryTypes.includes("quic"));

    assert.throws(() => new PerformanceEntry("a", "b", 1, 2), (e) => e.code === "ERR_ILLEGAL_CONSTRUCTOR");
    assert.throws(() => new Performance(), (e) => e.code === "ERR_ILLEGAL_CONSTRUCTOR");
    assert.throws(() => new PerformanceObserverEntryList([]), (e) => e.code === "ERR_ILLEGAL_CONSTRUCTOR");
    assert.throws(() => new PerformanceResourceTiming(), (e) => e.code === "ERR_ILLEGAL_CONSTRUCTOR");

    const mark = performance.mark("nperf-immutable", { startTime: 42 });
    assert.equal(mark.detail, null);
    assert.equal(Object.keys(mark).length, 0);
    let assigned = false;
    try { mark.startTime = 999; assigned = mark.startTime === 999; } catch { assigned = false; }
    assert.equal(assigned, false);
    assert.equal(mark.startTime, 42);
    assert.equal(performance.getEntriesByName("nperf-immutable", "mark")[0].startTime, 42);
    performance.clearMarks("nperf-immutable");

    // performance object itself stays patchable like Node.
    const originalNow = performance.now;
    try {
        performance.now = () => 4242;
        assert.equal(performance.now(), 4242);
    } finally {
        delete performance.now;
    }
    assert.equal(performance.now, originalNow);
    assert.equal(performance instanceof Performance, true);
    assert.equal(Object.keys(performance).length, 0);

    assert.throws(() => performance.mark("neg-mark", { startTime: -5 }), (e) => e.code === "ERR_PERFORMANCE_INVALID_TIMESTAMP");
    const nanMark = performance.mark("nan-mark", { startTime: NaN });
    assert.ok(Number.isNaN(nanMark.startTime));
    performance.clearMarks("nan-mark");

    const durationOnly = performance.measure("nperf-dur-only", { duration: 5 });
    assert.equal(durationOnly.startTime, 0);
    assert.ok(durationOnly.duration >= 0);
    const emptyOpts = performance.measure("nperf-empty-opts", {});
    assert.equal(emptyOpts.startTime, 0);
    assert.throws(() => performance.measure("neg-dur", { start: 10, duration: -5 }), (e) => e.code === "ERR_PERFORMANCE_INVALID_TIMESTAMP");
    assert.throws(
        () => performance.measure("missing-mark", "nope-not-a-mark"),
        (e) => e.constructor.name === "DOMException" && e.code === 12 && e.name === "SyntaxError",
    );
    performance.clearMeasures("nperf-dur-only");
    performance.clearMeasures("nperf-empty-opts");

    const resource = performance.markResourceTiming({ name: "res-1", initiatorType: "fetch", startTime: 5, duration: 7 });
    assert.equal(resource.entryType, "resource");
    assert.equal(resource.initiatorType, "fetch");
    assert.equal(performance.getEntriesByType("resource").length, 1);
    performance.setResourceTimingBufferSize(0);
    assert.equal(performance.getEntriesByType("resource").length, 0);
    performance.setResourceTimingBufferSize(100);
    assert.equal(performance.onresourcetimingbufferfull, null);

    const json = performance.toJSON();
    assert.ok(json.nodeTiming && json.nodeTiming.entryType === "node");
    assert.ok(json.eventLoopUtilization && typeof json.eventLoopUtilization.utilization === "number");
    assert.ok(typeof json.timeOrigin === "number");
});

// ===========================================================================
// node:async_hooks
// ===========================================================================

test("NASYNC-01: AsyncLocalStorage ignores globalThis.Map tampering", () => {
    const als = new AsyncLocalStorage();
    als.run("SECRET", () => assert.equal(als.getStore(), "SECRET"));
    const RealMap = globalThis.Map;
    try {
        globalThis.Map = class {
            set() { return this; }
            has() { return false; }
            get() { return "FORGED"; }
        };
        als.run("SECRET2", () => assert.equal(als.getStore(), "SECRET2"));
    } finally {
        globalThis.Map = RealMap;
    }
});

test("NASYNC-02/09/16: enterWith does not leak across async tasks; disable gates captured snapshots; emitDestroy releases", async () => {
    const als = new AsyncLocalStorage({ defaultValue: "DEFAULT" });
    let bAfter = "unset";
    const taskA = (async () => {
        await Promise.resolve();
        als.enterWith({ tenant: "A" });
    })();
    const taskB = (async () => {
        await Promise.resolve();
        await Promise.resolve();
        bAfter = als.getStore();
    })();
    await Promise.all([taskA, taskB]);
    assert.notEqual(bAfter && bAfter.tenant, "A", `request B observed A's store: ${JSON.stringify(bAfter)}`);

    // disable() must gate stores captured in snapshots (NASYNC-09).
    const als2 = new AsyncLocalStorage({ defaultValue: "D" });
    let resource;
    als2.run("captured", () => { resource = new AsyncResource("CAPTURE_TEST"); });
    als2.disable();
    resource.runInAsyncScope(() => {
        assert.equal(als2.getStore(), "D");
    });
    als2.run("again", () => assert.equal(als2.getStore(), "again"));

    // REV-6 (Node v26 verified): emitDestroy marks destroyed and emits
    // `destroy` once WITHOUT clearing the captured snapshot; a later
    // runInAsyncScope() still observes the captured store.
    const als3 = new AsyncLocalStorage();
    let res2;
    als3.run("held", () => { res2 = new AsyncResource("RELEASE_TEST"); });
    res2.emitDestroy();
    res2.runInAsyncScope(() => {
        assert.equal(als3.getStore(), "held");
    });
});

test("NASYNC-03: BroadcastChannel delivers in creation context, not publisher's", async () => {
    const { BroadcastChannel } = await import("node:worker_threads");
    const als = new AsyncLocalStorage();
    const sender = new BroadcastChannel("batch4c2-bc");
    const receiver = new BroadcastChannel("batch4c2-bc");
    try {
        const seen = await new Promise((resolve) => {
            receiver.onmessage = (e) => resolve([e.data, als.getStore()]);
            als.run("publisher-store", () => sender.postMessage("hello"));
            setTimeout(() => resolve(["timeout", als.getStore()]), 2000).unref?.();
        });
        assert.equal(seen[0], "hello");
        assert.equal(seen[1], undefined);
    } finally {
        sender.close();
        receiver.close();
    }
});

test("NASYNC-12/15/16/17: createHook emission + validation, executionAsyncResource, providers, withScope", () => {
    const als = new AsyncLocalStorage({ defaultValue: "D" });
    const events = [];
    const hook = createHook({
        init(id, type) { events.push(`init:${type}`); },
        before(id) { events.push(`before:${id}`); },
        after(id) { events.push(`after:${id}`); },
        destroy(id) { events.push(`destroy:${id}`); },
    });
    const pre = new AsyncResource("PreEnable");
    assert.equal(events.length, 0, "hooks start disabled");
    hook.enable();
    const resource = new AsyncResource("HOOK_TEST");
    assert.ok(events.includes("init:HOOK_TEST"), events.join(","));
    resource.runInAsyncScope(() => {
        assert.equal(executionAsyncResource(), resource);
        assert.equal(executionAsyncId(), resource.asyncId());
    });
    resource.emitDestroy();
    assert.ok(events.some((e) => e.startsWith("destroy:")), events.join(","));
    hook.disable();
    void pre;

    assert.equal(typeof executionAsyncResource, "function");
    assert.equal(asyncWrapProviders.PROMISE, 28);
    assert.equal(asyncWrapProviders.MESSAGEPORT, 23);
    assert.ok(Object.keys(executionAsyncResource()).length === 0 || typeof executionAsyncResource() === "object");

    // Validation table (NASYNC-16).
    new AsyncResource("");
    assert.throws(() => new AsyncResource("T", { triggerAsyncId: "abc" }), (e) => e.code === "ERR_INVALID_ASYNC_ID");
    assert.throws(() => new AsyncResource("T", { triggerAsyncId: 1.5 }), (e) => e.code === "ERR_INVALID_ASYNC_ID");
    assert.throws(() => new AsyncResource("T", { triggerAsyncId: -5 }), (e) => e.code === "ERR_INVALID_ASYNC_ID");
    assert.throws(() => createHook({ init: 1 }), (e) => e.code === "ERR_ASYNC_CALLBACK");
    assert.equal(typeof createHook([]), "object");
    const proto = { defaultValue: "INHERITED" };
    assert.equal(new AsyncLocalStorage(Object.create(proto)).getStore(), "INHERITED");
    const disabled = new AsyncLocalStorage({ defaultValue: "D" });
    disabled.disable();
    assert.equal(disabled.getStore(), "D"); // NASYNC-16/17: Node runtime returns the default.
    assert.equal("asyncResource" in AsyncResource.bind(() => {}), false);
    // NASYNC-17: top-level executionAsyncId() is 1, never the documented 0.
    assert.ok(executionAsyncId() >= 1);
});

test("NASYNC-13/14/07: queueMicrotask and nextTick propagate; await propagation matches engine capability", async () => {
    const als = new AsyncLocalStorage();
    let microSeen = "unset";
    als.run("QM", () => {
        queueMicrotask(() => { microSeen = als.getStore(); });
    });
    await tickImmediate();
    assert.equal(microSeen, "QM");

    let nextTickSeen = "unset";
    als.run("NT", () => {
        processModule.nextTick(() => { nextTickSeen = als.getStore(); });
    });
    await tickImmediate();
    assert.equal(nextTickSeen, "NT");

    let afterAwait = "unset";
    let afterThen = "unset";
    let afterTimer = "unset";
    await als.run("AW", async () => {
        await Promise.resolve();
        afterAwait = als.getStore();
    });
    await als.run("TH", () => Promise.resolve().then(() => { afterThen = als.getStore(); }));
    als.run("TM", () => {
        setTimeout(() => { afterTimer = als.getStore(); }, 0);
    });
    await tickImmediate();
    await tickImmediate();
    await new Promise((r) => setTimeout(r, 30));
    if (!isLite) {
        // V8: the native async-context hook must preserve the store across
        // a bare `await Promise.resolve()` — asserted strictly, never
        // tautologically.
        assert.equal(afterAwait, "AW");
    } else {
        // UP-QJS-09: QuickJS-NG lacks a C promise-hook API for bare
        // `await` continuations, so the store may be lost after a bare
        // native await on Lite. The observable mechanisms (`.then`,
        // queueMicrotask, nextTick, timers — asserted here and above)
        // must still preserve it; a third, wrong value is never allowed.
        assert.ok(afterAwait === undefined || afterAwait === "AW",
            `Lite bare await produced unexpected store ${JSON.stringify(afterAwait)}`);
    }
    assert.equal(afterThen, "TH");
    assert.equal(afterTimer, "TM");

    // withScope / RunScope (NASYNC-15).
    const als2 = new AsyncLocalStorage();
    const scope = als2.withScope("SCOPED");
    assert.equal(als2.getStore(), "SCOPED");
    scope.dispose();
    assert.equal(als2.getStore(), undefined);
    scope.dispose(); // idempotent
});

test("NASYNC-06: many live ALS instances stay correct through nested runs", () => {
    const instances = [];
    for (let i = 0; i < 100; i++) instances.push(new AsyncLocalStorage());
    const checks = [];
    instances[50].run("mid", () => {
        instances[99].run("last", () => {
            checks.push(instances[50].getStore(), instances[99].getStore(), instances[0].getStore());
        });
    });
    assert.deepEqual(checks, ["mid", "last", undefined]);
    for (const inst of instances) inst.disable();
});

// ===========================================================================
// Round 2 regressions (SEC-H1..H7, SEC-M8..M13, SEC-L14/L15, REV-1..13)
// ===========================================================================

test("R2 SEC-H1/H2/H3: no public async internals; brand checks; liveAlsCount cannot underflow", () => {
    assert.equal("__vaelNapiHooks" in asyncHooksNs, false);
    assert.equal(Object.getOwnPropertyNames(asyncHooksNs).includes("__vaelNapiHooks"), false);

    const als = new AsyncLocalStorage({ defaultValue: "D", name: "named" });
    assert.deepEqual(Object.keys(als), []);
    assert.equal(als._enabled, undefined);
    assert.equal(als._snapshot, undefined);
    assert.equal(als.name, "named");
    assert.throws(() => AsyncLocalStorage.prototype.disable.call({ _enabled: true }), TypeError);
    assert.throws(() => AsyncLocalStorage.prototype.getStore.call({}), TypeError);
    assert.throws(() => Object.getOwnPropertyDescriptor(AsyncLocalStorage.prototype, "name").get.call({}), TypeError);
    // Repeated/fake disables never underflow the live counter: the real
    // instance keeps working afterwards.
    als.disable();
    als.disable();
    assert.equal(als.getStore(), "D");
    als.run("live-again", () => assert.equal(als.getStore(), "live-again"));

    const resource = new AsyncResource("R2_PRIVATE");
    assert.deepEqual(Object.getOwnPropertyNames(resource), []);
    assert.equal(resource._snapshot, undefined);
    assert.equal(resource._asyncId, undefined);
    assert.equal(typeof resource.asyncId(), "number");
    assert.throws(() => AsyncResource.prototype.asyncId.call({}), TypeError);
    assert.throws(() => AsyncResource.prototype.runInAsyncScope.call({}, () => {}), TypeError);
});

test("R2 SEC-H4: BroadcastChannel/MessagePort created before ALS never leak sender store", async () => {
    const wt = await import("node:worker_threads");
    const als = new AsyncLocalStorage();
    // Created before any `als.run(...)` in this test: creation context has
    // no entry for `als`, so delivery must restore that empty context even
    // though the sender posts from inside `als.run("tenantSecret", ...)`.
    const sender = new wt.BroadcastChannel("batch4c2-r2-bc");
    const receiver = new wt.BroadcastChannel("batch4c2-r2-bc");
    try {
        const seen = await new Promise((resolve) => {
            receiver.onmessage = (e) => resolve([e.data, als.getStore()]);
            als.run("tenantSecret", () => sender.postMessage("hello-r2"));
            setTimeout(() => resolve(["timeout", als.getStore()]), 3000).unref?.();
        });
        assert.equal(seen[0], "hello-r2");
        assert.equal(seen[1], undefined);
    } finally {
        sender.close();
        receiver.close();
    }

    assert.equal(typeof globalThis.MessageChannel, "function");
    const channel = new globalThis.MessageChannel();
    try {
        const seenPort = await new Promise((resolve) => {
            channel.port2.onmessage = (e) => resolve([e.data, als.getStore()]);
            channel.port2.start();
            als.run("tenantSecret", () => channel.port1.postMessage("port-r2"));
            setTimeout(() => resolve(["timeout", als.getStore()]), 3000).unref?.();
        });
        assert.equal(seenPort[0], "port-r2");
        assert.equal(seenPort[1], undefined);
    } finally {
        channel.port1.close();
        channel.port2.close();
    }
});

test("R2 SEC-H6: iterator/race tampering cannot break timed tests", async () => {
    const result = runScript(`
        import test from "node:test";
        Promise.race = () => { throw new Error("race tampered"); };
        const origIter = Array.prototype[Symbol.iterator];
        let iterCount = 0;
        test("install-counter", () => {
            Array.prototype[Symbol.iterator] = function () { iterCount++; return origIter.call(this); };
        });
        test("timed-ok", { timeout: 5000 }, () => {
            console.log("ITER_COUNT:" + iterCount);
            Array.prototype[Symbol.iterator] = origIter;
        });
        test("timed-out", { timeout: 5 }, async () => {
            await new Promise((r) => setTimeout(r, 60));
        });
    `);
    try {
        assert.equal(result.status, 1, result.stdout + result.stderr);
        assert.match(result.stdout, /ok 1 - install-counter/);
        assert.match(result.stdout, /ITER_COUNT:0/);
        assert.match(result.stdout, /ok 2 - timed-ok/);
        assert.match(result.stdout, /not ok 3 - timed-out/);
        assert.doesNotMatch(result.stdout, /race tampered/);
    } finally { cleanup(result); }
});

test("R2 SEC-H7: PerformanceObserver exposes no underscored dispatch helpers", async () => {
    assert.equal(typeof PerformanceObserver.prototype._observes, "undefined");
    assert.equal(typeof PerformanceObserver.prototype._syncFunctionCount, "undefined");
    assert.equal(typeof PerformanceObserver.prototype._enqueue, "undefined");
    const delivered = [];
    const obs = new PerformanceObserver((list) => {
        for (const e of list.getEntries()) delivered.push(e.name);
    });
    assert.throws(() => obs._enqueue({}), TypeError);
    assert.throws(() => obs._observes("mark"), TypeError);
    obs.observe({ type: "mark" });
    try {
        performance.mark("r2-sec-h7-mark");
        await tickImmediate();
        await tickImmediate();
        assert.deepEqual(delivered, ["r2-sec-h7-mark"]);
    } finally {
        obs.disconnect();
        // Double disconnect must not underflow the function-observer count.
        obs.disconnect();
        performance.clearMarks("r2-sec-h7-mark");
    }
    const fn = timerify(function r2h7() { return 1; });
    assert.equal(fn(), 1);
    assert.equal(performance.getEntriesByType("function").length, 0);
});

test("R2 REV-1/REV-2: run() load failures fail summary; data-only and concurrent runs work", async () => {
    const missing = runScript(`
        import { run } from "node:test";
        let summary = null;
        for await (const event of run({ files: ["./does-not-exist-4c2.mjs"] })) {
            if (event.type === "test:summary") summary = event.data;
        }
        console.log("RUN_MISSING:" + JSON.stringify(summary));
    `);
    try {
        assert.match(missing.stdout, /"success":false/);
        assert.match(missing.stdout, /"failed":[1-9]/);
    } finally { cleanup(missing); }

    const dataOnly = runScript(`
        import { run } from "node:test";
        const s = run({ files: [] });
        let dataCount = 0;
        let namedSummary = null;
        s.on("data", () => { dataCount++; });
        s.on("test:summary", (d) => { namedSummary = d; });
        await new Promise((resolve, reject) => { s.on("end", resolve); s.on("error", reject); });
        console.log("DATA_ONLY:" + dataCount + ":" + (namedSummary && namedSummary.success) + ":" + typeof s.compose);
        let composedCount = 0;
        for await (const item of run({ files: [] }).compose((chunk) => chunk)) composedCount++;
        console.log("COMPOSE_OK:" + (composedCount > 0));
        const collect = async (stream) => {
            let summaryData = null;
            for await (const event of stream) {
                if (event.type === "test:summary") summaryData = event.data;
            }
            return summaryData;
        };
        const both = await Promise.all([collect(run({ files: [] })), collect(run({ files: [] }))]);
        console.log("CONCURRENT_OK:" + both[0].success + ":" + both[1].success + ":" + both[0].counts.tests + ":" + both[1].counts.tests);
    `);
    try {
        assert.equal(dataOnly.status, 0, dataOnly.stdout + dataOnly.stderr);
        const m = dataOnly.stdout.match(/DATA_ONLY:(\d+):true:function/);
        assert.ok(m, dataOnly.stdout);
        assert.ok(Number(m[1]) > 0);
        assert.match(dataOnly.stdout, /COMPOSE_OK:true/);
        assert.match(dataOnly.stdout, /CONCURRENT_OK:true:true:0:0/);
    } finally { cleanup(dataOnly); }
});

test("R2 REV-4: createHook enable/disable isolation and promiseResolve emission", async () => {
    const events = [];
    const hook = createHook({
        init(id, type) { events.push("init:" + type); },
        before(id) { events.push("before:" + id); },
        after(id) { events.push("after:" + id); },
        destroy(id) { events.push("destroy:" + id); },
        promiseResolve(id) { events.push("promiseResolve:" + id); },
    });
    // Disabled hooks retain nothing and fire nothing.
    const pre = new AsyncResource("R2_PRE_ENABLE");
    pre.runInAsyncScope(() => {});
    pre.emitDestroy();
    assert.equal(events.length, 0, events.join(","));
    hook.enable();
    await Promise.resolve(1).then(() => {});
    await tickImmediate();
    await tickImmediate();
    assert.ok(events.some((e) => e.startsWith("promiseResolve:")), events.join(","));
    const resource = new AsyncResource("R2_HOOKED");
    assert.ok(events.includes("init:R2_HOOKED"), events.join(","));
    resource.runInAsyncScope(() => {});
    resource.emitDestroy();
    assert.ok(events.some((e) => e.startsWith("destroy:")), events.join(","));
    hook.disable();
    hook.disable();
    const settledCount = events.length;
    const after = new AsyncResource("R2_AFTER_DISABLE");
    after.runInAsyncScope(() => {});
    after.emitDestroy();
    assert.equal(events.length, settledCount, events.join(","));
});

test("R2 REV-5: standalone stdout wrappers restored only when untouched", async () => {
    const result = runScript(`
        import process from "node:process";
        const origWrite = process.stdout.write;
        const origLog = console.log;
        const testMod = await import("node:test");
        const test = testMod.default;
        test("wrapper-probe", () => { console.log("INSIDE_MARKER"); });
        setTimeout(() => {
            process.stdout.write("RESTORED:" + (process.stdout.write === origWrite) + ":" + (console.log === origLog) + "\\n");
        }, 900);
    `);
    try {
        assert.equal(result.status, 0, result.stdout + result.stderr);
        assert.match(result.stdout, /RESTORED:true:true/);
    } finally { cleanup(result); }

    const kept = runScript(`
        import process from "node:process";
        const origWrite = process.stdout.write;
        const testMod = await import("node:test");
        const test = testMod.default;
        test("wrapper-probe-2", () => {});
        setTimeout(() => { process.stdout.write = () => true; }, 200);
        setTimeout(() => {
            Reflect.apply(origWrite, process.stdout, ["KEPT_MINE:" + (process.stdout.write !== origWrite) + "\\n"]);
        }, 700);
    `);
    try {
        assert.equal(kept.status, 0, kept.stdout + kept.stderr);
        assert.match(kept.stdout, /KEPT_MINE:true/);
    } finally { cleanup(kept); }
});

test("R2 REV-7: timerify defers async recording and supports histogram option", async () => {
    const delivered = [];
    const obs = new PerformanceObserver((list) => {
        for (const e of list.getEntries()) delivered.push(e);
    });
    obs.observe({ entryTypes: ["function"] });
    try {
        const hist = createHistogram();
        async function r2async() {
            await new Promise((r) => setTimeout(r, 25));
            return 7;
        }
        const timedAsync = timerify(r2async, { histogram: hist });
        const pending = timedAsync();
        assert.equal(delivered.length, 0);
        assert.equal(await pending, 7);
        await tickImmediate();
        await tickImmediate();
        assert.equal(delivered.length, 1);
        assert.equal(delivered[0].name, "r2async");
        assert.ok(delivered[0].duration >= 15, `duration=${delivered[0].duration}`);
        assert.equal(hist.count, 1);
        assert.ok(hist.min > 10000000, `hist.min=${hist.min} (ns)`);

        function r2sync() { return 3; }
        const timedSync = timerify(r2sync, { histogram: hist });
        assert.equal(timedSync(), 3);
        assert.equal(hist.count, 2);

        // Thenables settle through the same deferred path.
        function r2thenable() {
            return { then(res) { setTimeout(() => res(9), 15); } };
        }
        const timedThenable = timerify(r2thenable, { histogram: hist });
        assert.equal(await timedThenable(), 9);
        await tickImmediate();
        assert.equal(hist.count, 3);

        // Async rejection still records at settlement; sync throw does not.
        async function r2reject() { throw new Error("r2-reject"); }
        await assert.rejects(timedAsyncReject(), /r2-reject/);
        async function timedAsyncReject() { return timerify(r2reject, { histogram: hist })(); }
        await tickImmediate();
        assert.equal(hist.count, 4);
        function r2throw() { throw new Error("r2-sync-throw"); }
        assert.throws(() => timerify(r2throw, { histogram: hist })(), /r2-sync-throw/);
        assert.equal(hist.count, 4);

        assert.throws(() => timerify(() => 1, { histogram: {} }), (e) => e.code === "ERR_INVALID_ARG_TYPE");
        assert.throws(() => timerify(() => 1, { histogram: hist.snapshot() }), (e) => e.code === "ERR_INVALID_ARG_TYPE");
        assert.throws(() => timerify(42), (e) => e.code === "ERR_INVALID_ARG_TYPE");
    } finally {
        obs.disconnect();
    }
});

test("R2 REV-8/SEC-M11: histogram bounds, BigInt record, integer percentileBigInt, import caps", () => {
    assert.throws(() => createHistogram({ figures: 0 }), (e) => e.code === "ERR_OUT_OF_RANGE");
    assert.throws(() => createHistogram({ figures: 6 }), (e) => e.code === "ERR_OUT_OF_RANGE");
    assert.throws(() => createHistogram({ figures: 2.5 }), (e) => e.code === "ERR_OUT_OF_RANGE");
    assert.throws(() => createHistogram({ figures: "2" }), (e) => e.code === "ERR_INVALID_ARG_TYPE");
    assert.throws(() => createHistogram({ min: -1 }), (e) => e.code === "ERR_OUT_OF_RANGE");
    assert.throws(() => createHistogram({ min: 1.5 }), (e) => e.code === "ERR_OUT_OF_RANGE");
    assert.throws(() => createHistogram({ min: 10, max: 5 }), (e) => e.code === "ERR_OUT_OF_RANGE");
    assert.throws(() => createHistogram({ max: Number.MAX_SAFE_INTEGER + 1 }), (e) => e.code === "ERR_OUT_OF_RANGE");
    assert.doesNotThrow(() => createHistogram({ min: 0, max: 100000, figures: 3 }));

    const hist = createHistogram({ min: 0, max: 100000 });
    hist.record(0);
    hist.record(1n);
    hist.record(8);
    hist.record(10n);
    assert.equal(hist.count, 4);
    for (const p of [50, 99, 100]) {
        assert.ok(Number.isInteger(hist.percentile(p)), `percentile(${p})=${hist.percentile(p)}`);
        assert.equal(typeof hist.percentileBigInt(p), "bigint");
    }
    assert.equal(hist.percentileBigInt(100), 10n);
    assert.equal(createHistogram().percentileBigInt(50), 0n);
    assert.throws(() => hist.record(-1), (e) => e.code === "ERR_OUT_OF_RANGE");
    assert.throws(() => hist.record(-1n), (e) => e.code === "ERR_OUT_OF_RANGE");
    assert.throws(() => hist.record(1.5), (e) => e.code === "ERR_OUT_OF_RANGE");
    assert.throws(() => hist.record(9007199254740992n), (e) => e.code === "ERR_OUT_OF_RANGE");
    assert.throws(() => hist.record("1"), (e) => e.code === "ERR_INVALID_ARG_TYPE");

    // Sliding window: chunk cap and ring rotation.
    assert.throws(() => createSlidingWindowHistogram({ chunks: 4097, recordsPerChunk: 1 }),
        (e) => e.code === "ERR_OUT_OF_RANGE");
    const sliding = createSlidingWindowHistogram({ chunks: 2, recordsPerChunk: 2 });
    for (let i = 0; i < 10; i++) sliding.record(i);
    // Windows keep only the last 2 rotated chunks plus the live chunk.
    assert.ok(sliding.snapshot().count <= 6, `count=${sliding.snapshot().count}`);
    sliding.record(3n);
    assert.ok(sliding.snapshot().count >= 1);

    // Corrupt imports are rejected with ERR_INVALID_ARG_VALUE.
    const corrupt = (obj) => new TextEncoder().encode(JSON.stringify(obj));
    assert.throws(() => importHistogram(corrupt({ buckets: [[-1, 1]], count: 1 })),
        (e) => e.code === "ERR_INVALID_ARG_VALUE");
    assert.throws(() => importHistogram(corrupt({ buckets: [[0, 1.5]], count: 1 })),
        (e) => e.code === "ERR_INVALID_ARG_VALUE");
    assert.throws(() => importHistogram(corrupt({ buckets: [[0, 1]], count: -3 })),
        (e) => e.code === "ERR_INVALID_ARG_VALUE");
    assert.throws(() => importHistogram(new Uint8Array(1024 * 1024 + 1)),
        (e) => e.code === "ERR_INVALID_ARG_VALUE");
    assert.throws(() => importHistogram(new Uint8Array([65, 66])),
        (e) => e.code === "ERR_INVALID_ARG_VALUE");
    const roundtrip = importHistogram(hist.export());
    assert.equal(roundtrip.count, 4);
});

test("R2 REV-9: eventLoopUtilization is monotonic with zero background timers", async () => {
    const u1 = eventLoopUtilization();
    assert.ok(u1.idle >= 0 && u1.active >= 0);
    assert.ok(u1.utilization >= 0 && u1.utilization <= 1);
    await new Promise((r) => setTimeout(r, 25));
    const u2 = eventLoopUtilization(u1);
    assert.ok(u2.idle >= 0 && u2.active >= 0, JSON.stringify(u2));
    assert.ok(u2.utilization >= 0 && u2.utilization <= 1);
    assert.ok(u2.active > 0, `delta active should accrue elapsed time: ${JSON.stringify(u2)}`);
    const u3 = eventLoopUtilization();
    assert.ok(u3.active >= u1.active && u3.idle >= u1.idle);
    assert.throws(() => eventLoopUtilization({ idle: -1, active: 0 }), (e) => e.code === "ERR_OUT_OF_RANGE");
    assert.throws(() => eventLoopUtilization(42), (e) => e.code === "ERR_INVALID_ARG_TYPE");

    const exits = runScript(`
        import { eventLoopUtilization } from "node:perf_hooks";
        const u = eventLoopUtilization();
        console.log("ELU_EXIT:" + JSON.stringify(u));
    `);
    try {
        assert.equal(exits.status, 0, exits.stdout + exits.stderr);
        assert.match(exits.stdout, /ELU_EXIT:/);
    } finally { cleanup(exits); }
});

test("R2 REV-10: mark/measure structured-clone detail and reject non-cloneable values", () => {
    const detail = { a: 1, nested: { b: 2 } };
    const mark = performance.mark("r2-clone-mark", { detail });
    detail.a = 99;
    detail.nested.b = 99;
    assert.equal(mark.detail.a, 1);
    assert.equal(mark.detail.nested.b, 2);
    assert.notEqual(mark.detail, detail);
    assert.throws(() => performance.mark("r2-bad-detail", { detail: () => {} }),
        (e) => e.name === "DataCloneError");
    assert.throws(() => performance.measure("r2-bad-measure", { detail: Symbol("s") }),
        (e) => e.name === "DataCloneError");
    const measDetail = { x: 1 };
    const meas = performance.measure("r2-clone-measure", { detail: measDetail });
    measDetail.x = 42;
    assert.equal(meas.detail.x, 1);
    performance.clearMarks("r2-clone-mark");
    performance.clearMeasures("r2-clone-measure");
});

test("R2 REV-11: private mock restore survives tampering; reset() also resets timers", async () => {
    const obj = { m: () => 1 };
    const wrapper = mock.method(obj, "m", () => 2);
    assert.equal(obj.m(), 2);
    wrapper.mock.restore = () => {};
    mock.reset();
    assert.equal(obj.m(), 1);

    let fired = 0;
    mock.timers.enable({ apis: ["setTimeout", "clearTimeout"] });
    setTimeout(() => { fired += 100; }, 5);
    mock.reset();
    await new Promise((r) => setTimeout(() => { fired += 1; r(); }, 10));
    assert.equal(fired, 1);
});

test("R2 REV-13/SEC-M8/SEC-M11: TAP escaping, junit fixed formatting, null-prototype safety", async () => {
    const escaped = await collectReporter(tap, [
        { type: "test:pass", data: { name: "a#b\\c", testNumber: 1 } },
    ]);
    assert.match(escaped, /ok 1 - a\\#b\\\\c/);

    const junitOut = await collectReporter(junit, [
        { type: "test:pass", data: { name: "timed", testNumber: 1, details: { duration_ms: 1500 } } },
        { type: "test:pass", data: { name: "bad", testNumber: 2, details: { duration_ms: NaN } } },
    ]);
    assert.match(junitOut, /time="1\.5"/);
    assert.match(junitOut, /time="0"/);
    assert.doesNotMatch(junitOut, /NaN|Infinity|undefined/);

    // An uncoercible thrown value must not crash reporters.
    const nullProto = Object.create(null);
    const tapOut = await collectReporter(tap, [
        { type: "test:fail", data: { name: nullProto, testNumber: 3, details: { error: nullProto } } },
        { type: "test:diagnostic", data: { message: nullProto } },
    ]);
    assert.match(tapOut, /not ok 3 - \[Object: null prototype\]/);
    assert.match(tapOut, /# \[Object: null prototype\]/);
    const junitNullProto = await collectReporter(junit, [
        { type: "test:fail", data: { name: nullProto, testNumber: 1, details: { error: nullProto } } },
    ]);
    assert.match(junitNullProto, /null prototype/);
});

test("R2 SEC-M11: diagnostics/once queues are bounded", async () => {
    const fn = mock.fn(() => 1);
    assert.throws(() => {
        for (let i = 0; i < 20000; i++) fn.mock.mockImplementationOnce(() => 2, 1000000 + i);
    }, RangeError);
    mock.reset();

    const result = runScript(`
        import test from "node:test";
        test("diag-flood", (t) => {
            for (let i = 0; i < 20000; i++) t.diagnostic("diag-flood");
        });
    `);
    try {
        assert.equal(result.status, 0, result.stdout.slice(-500));
        const lines = result.stdout.split("\n").filter((l) => l.includes("diag-flood")).length;
        assert.ok(lines <= 10001, `diagnostic lines=${lines} must be capped`);
        assert.ok(lines >= 9000, `diagnostic lines=${lines} should reach the cap`);
    } finally { cleanup(result); }
});

// ===========================================================================
// Round 3 polish (security-auditor R2 0C/0H/1M/3L + reviewer R2)
// ===========================================================================

test("R3 SEC-M1: mark detail clone cannot pollute prototype or fire Object.prototype setters", () => {
    const protoDesc = Object.getOwnPropertyDescriptor(Object.prototype, "__proto__");
    let setterCalls = 0;
    try {
        Object.defineProperty(Object.prototype, "__proto__", {
            configurable: true,
            enumerable: false,
            get() { return Object.prototype; },
            set() { setterCalls++; },
        });
        const detail = JSON.parse('{"__proto__":{"polluted":1},"x":2}');
        const mark = performance.mark("r3-proto-mark", { detail });
        assert.equal(setterCalls, 0, "clone must not invoke the __proto__ setter");
        assert.equal({}.polluted, undefined);
        assert.equal(Object.prototype.polluted, undefined);
        assert.equal(Object.hasOwn(mark.detail, "__proto__"), true);
        assert.deepEqual(mark.detail.__proto__, { polluted: 1 });
        assert.equal(mark.detail.x, 2);
        assert.equal(Object.getPrototypeOf(mark.detail), Object.prototype);
        detail.x = 99;
        assert.equal(mark.detail.x, 2, "detail must be a clean copy");
    } finally {
        if (protoDesc) Object.defineProperty(Object.prototype, "__proto__", protoDesc);
        performance.clearMarks("r3-proto-mark");
    }
    assert.equal({}.polluted, undefined);
});

test("R3 SEC-L1: importHistogram rejects oversized bucket keys and count mismatches", () => {
    const corrupt = (obj) => new TextEncoder().encode(JSON.stringify(obj));
    assert.throws(() => importHistogram(corrupt({ buckets: [[500, 1]], count: 1 })),
        (e) => e.code === "ERR_INVALID_ARG_VALUE");
    assert.throws(() => importHistogram(corrupt({ buckets: [[9000, 1]], count: 1 })),
        (e) => e.code === "ERR_INVALID_ARG_VALUE");
    assert.throws(() => importHistogram(corrupt({ buckets: [], count: 1 })),
        (e) => e.code === "ERR_INVALID_ARG_VALUE");
    assert.throws(() => importHistogram(corrupt({ buckets: [[431, 1]], count: 2 })),
        (e) => e.code === "ERR_INVALID_ARG_VALUE");
    const ok = importHistogram(corrupt({ buckets: [[431, 1]], count: 1 }));
    assert.equal(ok.count, 1);
    assert.ok(Number.isInteger(ok.percentile(100)));
    assert.equal(typeof ok.percentileBigInt(100), "bigint");
});

test("R3 SEC-L2/REV-2: timerify is native-promise-only, uses private histogram core, keeps unhandledRejection", async () => {
    // Custom thenable: never read/called by timerify, returned unchanged,
    // recorded synchronously (Node v26 behaviour).
    const hist = createHistogram();
    let calls = 0;
    const thenable = { then(res) { calls++; res(42); } };
    const timedThenable = timerify(() => thenable, { histogram: hist });
    const outThenable = timedThenable();
    assert.equal(outThenable, thenable);
    assert.equal(calls, 0);
    assert.equal(hist.count, 1);
    assert.equal(await outThenable, 42);
    assert.equal(calls, 1);
    assert.equal(hist.count, 1);

    // Hijacking the public `record` must not break timerify: recording
    // goes to the private HistogramCore captured at createHistogram time.
    const hist2 = createHistogram();
    hist2.record = () => { throw new Error("hijack"); };
    const timedSync = timerify(() => 123, { histogram: hist2 });
    assert.equal(timedSync(), 123);
    assert.equal(hist2.count, 1);

    // Promise[Symbol.species] poison must not affect async timerify: the
    // reaction is attached by the species-free host op, so the species
    // getter is consulted ZERO times by the timerify call itself (the
    // caller's own later `await` is userland semantics and is measured
    // after restoring the descriptor).
    class SubPromise extends Promise {}
    let resolveSub;
    const subPromise = new SubPromise((resolve) => { resolveSub = resolve; });
    const speciesDesc = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
    let speciesCalls = 0;
    let pendingSub;
    try {
        Object.defineProperty(Promise, Symbol.species, {
            configurable: true,
            get() { speciesCalls++; return Promise; },
        });
        const timedSub = timerify(() => subPromise, { histogram: hist });
        pendingSub = timedSub();
        assert.equal(speciesCalls, 0, "timerify attach must not consult Promise[Symbol.species]");
        resolveSub(9);
    } finally {
        if (speciesDesc) Object.defineProperty(Promise, Symbol.species, speciesDesc);
        else delete Promise[Symbol.species];
    }
    assert.equal(await pendingSub, 9);

    // Native rejection: a caught derived promise records + propagates
    // cleanly (exit 0, no unhandled event); an ignored derived promise
    // surfaces as a fatal unhandled rejection (exactly like a plain
    // ignored promise on this runtime) instead of being swallowed by a
    // fire-and-forget settle reaction. Subprocess probes.
    const caught = runScript(`
        import { timerify } from "node:perf_hooks";
        import process from "node:process";
        const seen = [];
        process.on("unhandledRejection", (reason) => { seen.push(String(reason && reason.message || reason)); });
        async function boom() { throw new Error("r3-rej"); }
        const wf = timerify(boom);
        try { await wf(); } catch (err) { console.log("caught:" + err.message); }
        await new Promise((r) => setTimeout(r, 60));
        console.log("afterCaught:" + seen.length);
    `);
    try {
        assert.equal(caught.status, 0, caught.stdout + caught.stderr);
        assert.match(caught.stdout, /caught:r3-rej/);
        assert.match(caught.stdout, /afterCaught:0/);
    } finally { cleanup(caught); }

    const ignored = runScript(`
        import { timerify } from "node:perf_hooks";
        async function boom() { throw new Error("r3-rej"); }
        const wf = timerify(boom);
        wf();
        await new Promise((r) => setTimeout(r, 150));
        console.log("afterIgnoreSurvived");
    `);
    try {
        const text = ignored.stdout + ignored.stderr;
        assert.notEqual(ignored.status, 0, `ignored derived rejection must surface, not be swallowed: ${text}`);
        assert.match(text, /r3-rej/, text);
        assert.doesNotMatch(text, /afterIgnore:r3-rej,r3-rej/, text);
    } finally { cleanup(ignored); }
});

test("R3 SEC-L3/REV-3: TestsStream compose(tap/generator/duplex), private state, concurrent isolation", async () => {
    // Zero `_`-prefixed own properties on the stream instance.
    const probe = run({ files: [] });
    assert.deepEqual(Object.getOwnPropertyNames(probe).filter((n) => n.startsWith("_")), []);
    const probeEvents = [];
    for await (const ev of probe) probeEvents.push(ev);
    assert.ok(probeEvents.some((e) => e.type === "test:summary"));

    const tapCase = runScript(`
        import { run } from "node:test";
        import { tap } from "node:test/reporters";
        import { mkdtempSync, writeFileSync } from "node:fs";
        import { join } from "node:path";
        import { tmpdir } from "node:os";
        const dir = mkdtempSync(join(tmpdir(), "vael-r3-compose-"));
        const file = join(dir, "case.test.mjs");
        writeFileSync(file, 'import { test } from "node:test"; test("alpha-r3", () => {});');
        const composed = run({ files: [file] }).compose(tap);
        let out = "";
        composed.on("data", (chunk) => { out += chunk; });
        await new Promise((resolve, reject) => { composed.on("end", resolve); composed.on("error", reject); });
        console.log("TAP_HAS_HEADER:" + out.includes("TAP version 13"));
        console.log("TAP_HAS_OK:" + out.includes("ok 1 - alpha-r3"));
        let genFinished = false;
        const types = [];
        const genStream = run({ files: [file] }).compose(async function* (src) {
            for await (const ev of src) yield ev.type;
            genFinished = true;
        });
        for await (const t of genStream) types.push(t);
        console.log("GEN_TYPES:" + types.includes("test:summary") + ":" + genFinished + ":" + types.length);
        const collect = async (stream) => {
            const evs = [];
            for await (const ev of stream) evs.push(ev);
            return evs;
        };
        const fileB = join(dir, "other.test.mjs");
        writeFileSync(fileB, 'import { test } from "node:test"; test("beta-r3", () => {});');
        const fileA2 = join(dir, "conc-a.test.mjs");
        writeFileSync(fileA2, 'import { test } from "node:test"; test("alpha-r3", () => {});');
        const [evA, evB] = await Promise.all([collect(run({ files: [fileA2] })), collect(run({ files: [fileB] }))]);
        const names = (evs) => evs.map((e) => e.data && e.data.name).filter(Boolean).join(",");
        const summaryOf = (evs) => evs.find((e) => e.type === "test:summary");
        console.log("CONC_A:" + names(evA) + ":" + JSON.stringify(summaryOf(evA).data.counts));
        console.log("CONC_B:" + names(evB) + ":" + JSON.stringify(summaryOf(evB).data.counts));
    `);
    try {
        assert.equal(tapCase.status, 0, tapCase.stdout + tapCase.stderr);
        assert.match(tapCase.stdout, /TAP_HAS_HEADER:true/);
        assert.match(tapCase.stdout, /TAP_HAS_OK:true/);
        assert.match(tapCase.stdout, /GEN_TYPES:true:true:\d+/);
        assert.match(tapCase.stdout, /CONC_A:[^:\n]*alpha-r3/);
        assert.match(tapCase.stdout, /CONC_B:[^:\n]*beta-r3/);
        assert.doesNotMatch(tapCase.stdout, /CONC_A:[^\n]*beta-r3/);
        assert.doesNotMatch(tapCase.stdout, /CONC_B:[^\n]*alpha-r3/);
    } finally { cleanup(tapCase); }

    const copyCase = runScript(`
        import { run } from "node:test";
        import { mkdtempSync, writeFileSync } from "node:fs";
        import { join } from "node:path";
        import { tmpdir } from "node:os";
        const dir = mkdtempSync(join(tmpdir(), "vael-r3-copy-"));
        const file = join(dir, "copy.test.mjs");
        writeFileSync(file, 'import { test } from "node:test"; test("copy-probe", () => {});');
        const files = [file];
        const stream = run({ files });
        files.length = 0;
        files.push("./missing-after-run.mjs");
        let summary = null;
        for await (const ev of stream) { if (ev.type === "test:summary") summary = ev.data; }
        console.log("COPY_OK:" + summary.success + ":" + summary.counts.passed + ":" + summary.counts.failed);
    `);
    try {
        assert.equal(copyCase.status, 0, copyCase.stdout + copyCase.stderr);
        assert.match(copyCase.stdout, /COPY_OK:true:1:0/);
    } finally { cleanup(copyCase); }
});

test("R3 REV-1: eventLoopUtilization reports real host idle and leaves zero timers", async () => {
    const u1 = performance.eventLoopUtilization();
    await new Promise((resolve) => setTimeout(resolve, 120));
    const delta = performance.eventLoopUtilization(u1);
    assert.ok(delta.idle >= 50, `idle=${delta.idle} must prove genuine idle accounting: ${JSON.stringify(delta)}`);
    assert.ok(delta.utilization < 0.6, `utilization=${delta.utilization} must not be ~1.0 for an idle wait`);
    assert.ok(delta.active >= 0 && delta.idle + delta.active >= 50, JSON.stringify(delta));

    const exits = runScript(`
        import { eventLoopUtilization } from "node:perf_hooks";
        const u = eventLoopUtilization();
        console.log("ELU_EXIT:" + u.idle + ":" + u.active + ":" + u.utilization);
    `);
    try {
        assert.equal(exits.status, 0, exits.stdout + exits.stderr);
        assert.match(exits.stdout, /ELU_EXIT:/);
    } finally { cleanup(exits); }
});

// ===========================================================================
// Round 4 regressions (REV R3 must-fix + SEC R3 1-line notes)
// ===========================================================================

test("R4 REV: TestsStream.compose(duplex) streams incrementally before source completes", async () => {
    const result = runScript(`
        import { run } from "node:test";
        let releaseGate = null;
        const gate = new Promise((resolve) => { releaseGate = resolve; });
        let sourceCompleted = false;
        const srcGen = async function* () {
            yield "first";
            await gate;
            yield "second";
            sourceCompleted = true;
        };
        class EchoDuplex {
            constructor() { this.q = []; this.waiters = []; this.ended = false; this.written = []; }
            write(chunk) { this.written.push(chunk); this.pushChunk(chunk); return true; }
            pushChunk(chunk) {
                if (this.waiters.length > 0) this.waiters.shift()({ value: chunk, done: false });
                else this.q.push(chunk);
            }
            end() {
                this.ended = true;
                while (this.waiters.length > 0) this.waiters.shift()({ value: undefined, done: true });
            }
            [Symbol.asyncIterator]() {
                const self = this;
                return {
                    next() {
                        if (self.q.length > 0) return Promise.resolve({ value: self.q.shift(), done: false });
                        if (self.ended) return Promise.resolve({ value: undefined, done: true });
                        return new Promise((resolve) => self.waiters.push(resolve));
                    },
                    return() {
                        self.ended = true;
                        while (self.waiters.length > 0) self.waiters.shift()({ value: undefined, done: true });
                        return Promise.resolve({ value: undefined, done: true });
                    },
                };
            }
        }
        const duplex = new EchoDuplex();
        const composed = run({ files: [] }).compose(srcGen, duplex);
        const iter = composed[Symbol.asyncIterator]();
        let timer = null;
        const timeoutP = new Promise((resolve) => { timer = setTimeout(() => resolve("TIMEOUT"), 2000); });
        const first = await Promise.race([iter.next(), timeoutP]);
        clearTimeout(timer);
        console.log("FIRSTVAL:" + (first && first.value) + ":FIRSTDONE:" + (first && first.done) + ":SRC_DONE:" + sourceCompleted);
        releaseGate();
        const rest = [];
        while (true) {
            const step = await iter.next();
            if (step.done) break;
            rest.push(step.value);
        }
        console.log("REST:" + rest.join(",") + ":SRC_DONE:" + sourceCompleted + ":WRITTEN:" + duplex.written.join(","));
    `);
    try {
        assert.equal(result.status, 0, result.stdout + result.stderr);
        assert.match(result.stdout, /FIRSTVAL:first:FIRSTDONE:false:SRC_DONE:false/);
        assert.match(result.stdout, /REST:second:SRC_DONE:true:WRITTEN:first,second/);
    } finally { cleanup(result); }
});

test("R4 REV: TestsStream.compose(duplex) honours write()===false drain backpressure", async () => {
    const result = runScript(`
        import { run } from "node:test";
        const listeners = {};
        const on = (ev, cb) => { if (!listeners[ev]) listeners[ev] = []; listeners[ev].push(cb); };
        const off = (ev, cb) => { const l = listeners[ev] || []; const i = l.indexOf(cb); if (i >= 0) l.splice(i, 1); };
        const once = (ev, cb) => { const w = (...a) => { off(ev, w); cb(...a); }; on(ev, w); };
        const emit = (ev, ...args) => { const l = (listeners[ev] || []).slice(); for (const cb of l) cb(...args); };
        let produced = 0;
        const producedAtDrain = [];
        const order = [];
        const gen = async function* () {
            produced++; yield 1;
            produced++; yield 2;
            produced++; yield 3;
        };
        const fake = {
            on, once, off, removeListener: off,
            write(chunk) {
                order.push("write:" + chunk);
                emit("data", chunk);
                setTimeout(() => {
                    producedAtDrain.push(produced);
                    order.push("drain:" + produced);
                    emit("drain");
                }, 20);
                return false;
            },
            end() { order.push("end"); emit("end"); },
        };
        const composed = run({ files: [] }).compose(gen, fake);
        const out = [];
        for await (const x of composed) out.push(x);
        console.log("OUT:" + out.join(","));
        console.log("AT_DRAIN:" + producedAtDrain.join(","));
        console.log("ORDER:" + order.join("|"));
    `);
    try {
        assert.equal(result.status, 0, result.stdout + result.stderr);
        assert.match(result.stdout, /OUT:1,2,3/);
        // Source consumption paused at each write()===false until drain:
        // only 1 item had been produced at the first drain, 2 at the next.
        assert.match(result.stdout, /AT_DRAIN:1,2,3/);
        assert.match(result.stdout, /ORDER:write:1\|drain:1\|write:2\|drain:2\|write:3\|drain:3\|end/);
    } finally { cleanup(result); }
});

test("R4 REV: TestsStream.compose(duplex) propagates Duplex transform errors", async () => {
    const result = runScript(`
        import { run } from "node:test";
        const listeners = {};
        const on = (ev, cb) => { if (!listeners[ev]) listeners[ev] = []; listeners[ev].push(cb); };
        const off = (ev, cb) => { const l = listeners[ev] || []; const i = l.indexOf(cb); if (i >= 0) l.splice(i, 1); };
        const once = (ev, cb) => { const w = (...a) => { off(ev, w); cb(...a); }; on(ev, w); };
        const emit = (ev, ...args) => { const l = (listeners[ev] || []).slice(); for (const cb of l) cb(...args); };
        const gen = async function* () { yield "a"; yield "b"; };
        const fake = {
            on, once, off, removeListener: off,
            write(chunk) { void chunk; emit("error", new Error("duplex-boom")); return true; },
            end() { emit("end"); },
        };
        const composed = run({ files: [] }).compose(gen, fake);
        const out = [];
        try {
            for await (const x of composed) out.push(x);
            console.log("NO_ERROR:" + out.join(","));
        } catch (err) {
            console.log("CAUGHT:" + err.message + ":OUT:" + out.join(","));
        }
    `);
    try {
        assert.equal(result.status, 0, result.stdout + result.stderr);
        assert.match(result.stdout, /CAUGHT:duplex-boom/);
        assert.doesNotMatch(result.stdout, /NO_ERROR/);
    } finally { cleanup(result); }
});

test("R4 SEC: importHistogram with min:null derives min from lowest populated bucket", () => {
    const hist = createHistogram();
    hist.record(5);
    hist.record(50);
    hist.record(7);
    // `export()` returns a Uint8Array of JSON text; decode, null out
    // `min`, and re-encode for `importHistogram`.
    const data = JSON.parse(new TextDecoder().decode(hist.export()));
    const encode = (obj) => new TextEncoder().encode(JSON.stringify(obj));
    const withNull = { ...data, min: null };
    const importedNull = importHistogram(encode(withNull));
    assert.equal(importedNull.min, 5);
    assert.equal(importedNull.minBigInt, 5n);
    assert.equal(importedNull.count, 3);
    const omitted = { ...data };
    delete omitted.min;
    const importedOmitted = importHistogram(encode(omitted));
    assert.equal(importedOmitted.min, 5);
    assert.equal(importedOmitted.minBigInt, 5n);
});

// ===========================================================================
// Round 4 reviewer reproductions: Duplex compose() races / cancellation
// ===========================================================================

test("R4 REV: async-iterable Duplex error while next() is pending rejects promptly and cleans up", async () => {
    const result = runScript(`
        import { run } from "node:test";
        import process from "node:process";
        const unhandled = [];
        process.on("unhandledRejection", (reason) => { unhandled.push(String(reason && reason.message || reason)); });
        const listeners = {};
        const on = (ev, cb) => { if (!listeners[ev]) listeners[ev] = []; listeners[ev].push(cb); };
        const off = (ev, cb) => { const l = listeners[ev] || []; const i = l.indexOf(cb); if (i >= 0) l.splice(i, 1); };
        const once = (ev, cb) => { const w = (...a) => { off(ev, w); cb(...a); }; on(ev, w); };
        const emit = (ev, ...args) => { const l = (listeners[ev] || []).slice(); for (const cb of l) cb(...args); };
        let pendingReject = null;
        let readerReturned = false;
        let readerCreated = false;
        const fake = {
            on, once, off, removeListener: off,
            write(chunk) { void chunk; return true; },
            end() {},
            destroy(err) { void err; },
            [Symbol.asyncIterator]() {
                readerCreated = true;
                return {
                    next() {
                        return new Promise((resolve, reject) => { pendingReject = reject; void resolve; });
                    },
                    return() {
                        readerReturned = true;
                        return Promise.resolve({ value: undefined, done: true });
                    },
                };
            },
        };
        setTimeout(() => { emit("error", new Error("duplex-pending-error")); }, 30);
        const composed = run({ files: [] }).compose(fake);
        let outcome = "pending";
        const consume = (async () => {
            try {
                for await (const x of composed) { void x; }
                outcome = "clean";
            } catch (err) {
                outcome = "caught:" + err.message;
            }
        })();
        let timer = null;
        const timeoutP = new Promise((resolve) => { timer = setTimeout(() => resolve("TIMEOUT"), 2000); });
        const raced = await Promise.race([consume.then(() => "done"), timeoutP]);
        clearTimeout(timer);
        console.log("RACED:" + raced + ":" + outcome + ":RETURNED:" + readerReturned + ":CREATED:" + readerCreated);
        if (pendingReject) pendingReject(new Error("dangling-late"));
        await new Promise((resolve) => setTimeout(resolve, 80));
        console.log("UNHANDLED:" + unhandled.length + ":" + unhandled.join(","));
    `);
    try {
        assert.equal(result.status, 0, result.stdout + result.stderr);
        assert.match(result.stdout, /RACED:done:caught:duplex-pending-error:RETURNED:true:CREATED:true/);
        assert.match(result.stdout, /UNHANDLED:0:/);
    } finally { cleanup(result); }
});

test("R4 REV: on('data')-only Duplex delivers incrementally and delayed output after end()", async () => {
    const result = runScript(`
        import { run } from "node:test";
        const listeners = {};
        const on = (ev, cb) => { if (!listeners[ev]) listeners[ev] = []; listeners[ev].push(cb); };
        const off = (ev, cb) => { const l = listeners[ev] || []; const i = l.indexOf(cb); if (i >= 0) l.splice(i, 1); };
        const once = (ev, cb) => { const w = (...a) => { off(ev, w); cb(...a); }; on(ev, w); };
        const emit = (ev, ...args) => { const l = (listeners[ev] || []).slice(); for (const cb of l) cb(...args); };
        let releaseGate = null;
        const gate = new Promise((resolve) => { releaseGate = resolve; });
        let sourceCompleted = false;
        const srcGen = async function* () {
            yield "first";
            await gate;
            yield "second";
            sourceCompleted = true;
        };
        const fake = {
            on, once, off, removeListener: off,
            write(chunk) { emit("data", "w-" + chunk); return true; },
            end() {
                setTimeout(() => {
                    emit("data", "late");
                    emit("end");
                }, 60);
            },
        };
        const composed = run({ files: [] }).compose(srcGen, fake);
        const iter = composed[Symbol.asyncIterator]();
        let timer = null;
        const timeoutP = new Promise((resolve) => { timer = setTimeout(() => resolve("TIMEOUT"), 2000); });
        const first = await Promise.race([iter.next(), timeoutP]);
        clearTimeout(timer);
        console.log("FIRSTVAL:" + (first && first.value) + ":FIRSTDONE:" + (first && first.done) + ":SRC_DONE:" + sourceCompleted);
        releaseGate();
        const rest = [];
        while (true) {
            const step = await iter.next();
            if (step.done) break;
            rest.push(step.value);
        }
        console.log("REST:" + rest.join(",") + ":SRC_DONE:" + sourceCompleted);
    `);
    try {
        assert.equal(result.status, 0, result.stdout + result.stderr);
        assert.match(result.stdout, /FIRSTVAL:w-first:FIRSTDONE:false:SRC_DONE:false/);
        assert.match(result.stdout, /REST:w-second,late:SRC_DONE:true/);
    } finally { cleanup(result); }
});

test("R4 REV: on('data')-only Duplex exceeding the cap fails explicitly with RangeError", async () => {
    const result = runScript(`
        import { run } from "node:test";
        const listeners = {};
        const on = (ev, cb) => { if (!listeners[ev]) listeners[ev] = []; listeners[ev].push(cb); };
        const off = (ev, cb) => { const l = listeners[ev] || []; const i = l.indexOf(cb); if (i >= 0) l.splice(i, 1); };
        const once = (ev, cb) => { const w = (...a) => { off(ev, w); cb(...a); }; on(ev, w); };
        const emit = (ev, ...args) => { const l = (listeners[ev] || []).slice(); for (const cb of l) cb(...args); };
        let destroyedMsg = "";
        const fake = {
            on, once, off, removeListener: off,
            write(chunk) {
                void chunk;
                for (let i = 0; i < 100005; i++) emit("data", "x");
                return true;
            },
            end() { emit("end"); },
            destroy(err) { if (err) destroyedMsg = err.message; },
        };
        const gen = async function* () { yield "burst"; };
        const composed = run({ files: [] }).compose(gen, fake);
        let count = 0;
        let outcome = "clean";
        try {
            for await (const x of composed) { void x; count++; }
        } catch (err) {
            outcome = "caught:" + err.constructor.name + ":" + err.message;
        }
        console.log("OUTCOME:" + outcome + ":COUNT:" + count + ":DESTROYED:" + destroyedMsg);
    `);
    try {
        assert.equal(result.status, 0, result.stdout + result.stderr);
        assert.match(result.stdout, /OUTCOME:caught:RangeError:Composed stream buffer limit exceeded/);
        assert.match(result.stdout, /DESTROYED:Composed stream buffer limit exceeded/);
    } finally { cleanup(result); }
});

test("R4 REV: on('data')-only Duplex applies pause()/resume() backpressure", async () => {
    const result = runScript(`
        import { run } from "node:test";
        const listeners = {};
        const on = (ev, cb) => { if (!listeners[ev]) listeners[ev] = []; listeners[ev].push(cb); };
        const off = (ev, cb) => { const l = listeners[ev] || []; const i = l.indexOf(cb); if (i >= 0) l.splice(i, 1); };
        const once = (ev, cb) => { const w = (...a) => { off(ev, w); cb(...a); }; on(ev, w); };
        const emit = (ev, ...args) => { const l = (listeners[ev] || []).slice(); for (const cb of l) cb(...args); };
        let pauseCalls = 0;
        let resumeCalls = 0;
        const fake = {
            on, once, off, removeListener: off,
            write(chunk) {
                void chunk;
                for (let i = 0; i < 300; i++) emit("data", "i" + i);
                return true;
            },
            end() { emit("end"); },
            pause() { pauseCalls++; },
            resume() { resumeCalls++; },
        };
        const gen = async function* () { yield "go"; };
        const composed = run({ files: [] }).compose(gen, fake);
        const out = [];
        for await (const x of composed) out.push(x);
        console.log("PAUSE:" + pauseCalls + ":RESUME:" + resumeCalls + ":LEN:" + out.length + ":FIRST:" + out[0] + ":LAST:" + out[out.length - 1]);
    `);
    try {
        assert.equal(result.status, 0, result.stdout + result.stderr);
        const m = result.stdout.match(/PAUSE:(\d+):RESUME:(\d+):LEN:(\d+):FIRST:i0:LAST:i299/);
        assert.ok(m, result.stdout);
        assert.ok(Number(m[1]) >= 1, "pauseCalls=" + m[1]);
        assert.ok(Number(m[2]) >= 1, "resumeCalls=" + m[2]);
        assert.equal(Number(m[3]), 300);
    } finally { cleanup(result); }
});

test("R4 REV: breaking early out of compose(duplex) cancels pump and tears down the Duplex", async () => {
    const result = runScript(`
        import { run } from "node:test";
        import process from "node:process";
        const unhandled = [];
        process.on("unhandledRejection", (reason) => { unhandled.push(String(reason && reason.message || reason)); });
        const listeners = {};
        const on = (ev, cb) => { if (!listeners[ev]) listeners[ev] = []; listeners[ev].push(cb); };
        const off = (ev, cb) => { const l = listeners[ev] || []; const i = l.indexOf(cb); if (i >= 0) l.splice(i, 1); };
        const once = (ev, cb) => { const w = (...a) => { off(ev, w); cb(...a); }; on(ev, w); };
        const listenerCount = () => {
            let n = 0;
            for (const k of Object.keys(listeners)) n += listeners[k].length;
            return n;
        };
        const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
        let releaseGate = null;
        const gate = new Promise((resolve) => { releaseGate = resolve; });
        const srcGen = async function* () {
            yield "first";
            await gate;
            yield "second";
        };
        let destroyed = false;
        let readerReturned = false;
        let endFired = false;
        const fake = {
            q: [],
            waiters: [],
            ended: false,
            on, once, off, removeListener: off,
            write(chunk) {
                if (this.waiters.length > 0) this.waiters.shift()({ value: chunk, done: false });
                else this.q.push(chunk);
                return true;
            },
            end() {
                this.ended = true;
                while (this.waiters.length > 0) this.waiters.shift()({ value: undefined, done: true });
            },
            destroy() { destroyed = true; },
            [Symbol.asyncIterator]() {
                const self = this;
                return {
                    next() {
                        if (self.q.length > 0) return Promise.resolve({ value: self.q.shift(), done: false });
                        if (self.ended) return Promise.resolve({ value: undefined, done: true });
                        return new Promise((resolve) => self.waiters.push(resolve));
                    },
                    return() {
                        readerReturned = true;
                        self.ended = true;
                        while (self.waiters.length > 0) self.waiters.shift()({ value: undefined, done: true });
                        return Promise.resolve({ value: undefined, done: true });
                    },
                };
            },
        };
        const composed = run({ files: [] }).compose(srcGen, fake);
        composed.on("end", () => { endFired = true; });
        const out = [];
        for await (const x of composed) {
            out.push(x);
            break;
        }
        await sleep(80);
        console.log("PHASE1:OUT:" + out.join(",") + ":DESTROYED:" + destroyed + ":LISTENERS:" + listenerCount());
        releaseGate();
        await sleep(80);
        console.log("PHASE2:READER_RETURNED:" + readerReturned + ":LISTENERS:" + listenerCount() + ":END:" + endFired + ":DESTROYED:" + destroyed);
        console.log("UNHANDLED:" + unhandled.length + ":" + unhandled.join(","));
    `);
    try {
        assert.equal(result.status, 0, result.stdout + result.stderr);
        assert.match(result.stdout, /PHASE1:OUT:first:DESTROYED:true:LISTENERS:0/);
        assert.match(result.stdout, /PHASE2:READER_RETURNED:true:LISTENERS:0:END:true:DESTROYED:true/);
        assert.match(result.stdout, /UNHANDLED:0:/);
    } finally { cleanup(result); }
});

// ===========================================================================
// Round 5: writer-done early break + never-settling source next()
// ===========================================================================

test("R5 REV: compose(duplex) destroys Duplex on early break after writer done", async () => {
    const result = runScript(`
        import { run } from "node:test";
        import process from "node:process";
        const unhandled = [];
        process.on("unhandledRejection", (reason) => { unhandled.push(String(reason && reason.message || reason)); });
        const listeners = {};
        const on = (ev, cb) => { if (!listeners[ev]) listeners[ev] = []; listeners[ev].push(cb); };
        const off = (ev, cb) => { const l = listeners[ev] || []; const i = l.indexOf(cb); if (i >= 0) l.splice(i, 1); };
        const once = (ev, cb) => { const w = (...a) => { off(ev, w); cb(...a); }; on(ev, w); };
        const listenerCount = () => {
            let n = 0;
            for (const k of Object.keys(listeners)) n += listeners[k].length;
            return n;
        };
        const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
        // Source finishes immediately: writer pump writes both items,
        // calls end(), and is done long before the delayed readable
        // output arrives. Consumer still breaks after the first item,
        // leaving unread/delayed output on the duplex.
        const srcGen = async function* () {
            yield "first";
            yield "second";
        };
        let destroyed = false;
        let destroyCalls = 0;
        let readerReturned = false;
        let endFired = false;
        let writerEndAtBreak = false;
        const fake = {
            q: [],
            waiters: [],
            ended: false,
            endCalled: false,
            destroyed: false,
            on, once, off, removeListener: off,
            pushChunk(chunk) {
                if (this.waiters.length > 0) this.waiters.shift()({ value: chunk, done: false });
                else this.q.push(chunk);
            },
            wakeDone() {
                while (this.waiters.length > 0) this.waiters.shift()({ value: undefined, done: true });
            },
            write(chunk) {
                this.pushChunk("w-" + chunk);
                return true;
            },
            end() {
                this.endCalled = true;
                setTimeout(() => {
                    if (this.destroyed) return;
                    this.pushChunk("late");
                    this.ended = true;
                    this.wakeDone();
                }, 80);
            },
            destroy() {
                destroyed = true;
                destroyCalls++;
                this.destroyed = true;
                this.wakeDone();
            },
            [Symbol.asyncIterator]() {
                const self = this;
                return {
                    next() {
                        if (self.q.length > 0) return Promise.resolve({ value: self.q.shift(), done: false });
                        if (self.ended) return Promise.resolve({ value: undefined, done: true });
                        return new Promise((resolve) => self.waiters.push(resolve));
                    },
                    return() {
                        readerReturned = true;
                        self.ended = true;
                        self.wakeDone();
                        return Promise.resolve({ value: undefined, done: true });
                    },
                };
            },
        };
        const composed = run({ files: [] }).compose(srcGen, fake);
        composed.on("end", () => { endFired = true; });
        const out = [];
        for await (const x of composed) {
            out.push(x);
            // Let the writer pump run to completion (end() called,
            // writerDone === true) while the late chunk is pending.
            await sleep(40);
            writerEndAtBreak = fake.endCalled;
            break;
        }
        await sleep(140);
        console.log("OUT:" + out.join(",") + ":WRITER_END_AT_BREAK:" + writerEndAtBreak + ":DESTROYED:" + destroyed + ":DESTROY_CALLS:" + destroyCalls + ":LISTENERS:" + listenerCount() + ":READER_RETURNED:" + readerReturned + ":END:" + endFired);
        console.log("UNHANDLED:" + unhandled.length + ":" + unhandled.join(","));
    `);
    try {
        assert.equal(result.status, 0, result.stdout + result.stderr);
        assert.match(result.stdout, /OUT:w-first:WRITER_END_AT_BREAK:true:DESTROYED:true:DESTROY_CALLS:[1-9]/);
        assert.match(result.stdout, /LISTENERS:0:READER_RETURNED:true:END:true/);
        assert.match(result.stdout, /UNHANDLED:0:/);
    } finally { cleanup(result); }
});

test("R5 REV: compose(duplex) settles promptly when source next() never settles", async () => {
    const result = runScript(`
        import { run } from "node:test";
        import process from "node:process";
        const unhandled = [];
        process.on("unhandledRejection", (reason) => { unhandled.push(String(reason && reason.message || reason)); });
        const listeners = {};
        const on = (ev, cb) => { if (!listeners[ev]) listeners[ev] = []; listeners[ev].push(cb); };
        const off = (ev, cb) => { const l = listeners[ev] || []; const i = l.indexOf(cb); if (i >= 0) l.splice(i, 1); };
        const once = (ev, cb) => { const w = (...a) => { off(ev, w); cb(...a); }; on(ev, w); };
        const listenerCount = () => {
            let n = 0;
            for (const k of Object.keys(listeners)) n += listeners[k].length;
            return n;
        };
        const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
        // Custom source whose second next() NEVER settles (gate never
        // released), and whose return() promise rejects only later.
        let sourceNextCalls = 0;
        let sourceReturnCalls = 0;
        let pendingSourceReject = null;
        const source = {
            [Symbol.asyncIterator]() {
                return {
                    next() {
                        sourceNextCalls++;
                        if (sourceNextCalls === 1) return Promise.resolve({ value: "first", done: false });
                        return new Promise((resolve, reject) => { pendingSourceReject = reject; void resolve; });
                    },
                    return() {
                        sourceReturnCalls++;
                        return new Promise((resolve, reject) => {
                            void resolve;
                            setTimeout(() => reject(new Error("source-return-late")), 60);
                        });
                    },
                };
            },
        };
        let destroyed = false;
        let readerReturned = false;
        let endFired = false;
        const fake = {
            q: [],
            waiters: [],
            ended: false,
            destroyed: false,
            on, once, off, removeListener: off,
            write(chunk) {
                if (this.waiters.length > 0) this.waiters.shift()({ value: chunk, done: false });
                else this.q.push(chunk);
                return true;
            },
            end() {
                this.ended = true;
                while (this.waiters.length > 0) this.waiters.shift()({ value: undefined, done: true });
            },
            destroy() {
                destroyed = true;
                this.destroyed = true;
                while (this.waiters.length > 0) this.waiters.shift()({ value: undefined, done: true });
            },
            [Symbol.asyncIterator]() {
                const self = this;
                return {
                    next() {
                        if (self.q.length > 0) return Promise.resolve({ value: self.q.shift(), done: false });
                        if (self.ended) return Promise.resolve({ value: undefined, done: true });
                        return new Promise((resolve) => self.waiters.push(resolve));
                    },
                    return() {
                        readerReturned = true;
                        self.ended = true;
                        while (self.waiters.length > 0) self.waiters.shift()({ value: undefined, done: true });
                        return new Promise((resolve, reject) => {
                            void resolve;
                            setTimeout(() => reject(new Error("reader-return-late")), 60);
                        });
                    },
                };
            },
        };
        const composed = run({ files: [] }).compose(() => source, fake);
        composed.on("end", () => { endFired = true; });
        const out = [];
        let outcome = "pending";
        const consume = (async () => {
            try {
                for await (const x of composed) {
                    out.push(x);
                    break;
                }
                outcome = "broken";
            } catch (err) {
                outcome = "caught:" + err.message;
            }
        })();
        let timer = null;
        const timeoutP = new Promise((resolve) => { timer = setTimeout(() => resolve("TIMEOUT"), 2000); });
        const raced = await Promise.race([consume.then(() => "done"), timeoutP]);
        clearTimeout(timer);
        console.log("RACED:" + raced + ":" + outcome + ":OUT:" + out.join(","));
        await sleep(40);
        console.log("CLEANUP:DESTROYED:" + destroyed + ":LISTENERS:" + listenerCount() + ":END:" + endFired + ":SOURCE_RETURN:" + sourceReturnCalls + ":READER_RETURNED:" + readerReturned);
        // Reject the dangling source next() only after cleanup settled:
        // a no-op handler must already be attached, so this stays handled.
        if (pendingSourceReject) pendingSourceReject(new Error("dangling-source-late"));
        await sleep(140);
        console.log("FINAL:DESTROYED:" + destroyed + ":LISTENERS:" + listenerCount() + ":END:" + endFired);
        console.log("UNHANDLED:" + unhandled.length + ":" + unhandled.join(","));
    `);
    try {
        assert.equal(result.status, 0, result.stdout + result.stderr);
        assert.match(result.stdout, /RACED:done:broken:OUT:first/);
        assert.match(result.stdout, /CLEANUP:DESTROYED:true:LISTENERS:0:END:true:SOURCE_RETURN:[1-9]:READER_RETURNED:true/);
        assert.match(result.stdout, /FINAL:DESTROYED:true:LISTENERS:0:END:true/);
        assert.match(result.stdout, /UNHANDLED:0:/);
    } finally { cleanup(result); }
});
