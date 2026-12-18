import test from "vael:test";
import vaelAssert from "vael:assert";
import { writeTextFile, mkdir, rm } from "vael:fs";
import { join } from "vael:path";
import { tempDir } from "vael:os/dirs";
import { v4 } from "vael:uuid";

import dcDefault, {
    Channel,
    TracingChannel,
    channel,
    hasSubscribers,
    subscribe,
    unsubscribe,
    tracingChannel,
} from "node:diagnostics_channel";
import perfDefault, {
    PerformanceEntry,
    PerformanceMark,
    PerformanceMeasure,
    PerformanceObserver,
    constants as perfConstants,
    performance,
} from "node:perf_hooks";
import ttyDefault, { isatty } from "node:tty";
import modDefault, {
    builtinModules,
    createRequire,
    findPackageJSON,
    isBuiltin,
    syncBuiltinESMExports,
} from "node:module";
import nodeConsoleDefault, {
    Console,
    log as nodeConsoleLog,
    assert as nodeConsoleAssert,
    count as nodeConsoleCount,
    countReset as nodeConsoleCountReset,
    time as nodeConsoleTime,
    timeLog as nodeConsoleTimeLog,
    timeEnd as nodeConsoleTimeEnd,
} from "node:console";

test("default Web globals present while opt-in Node and Tier 2 globals stay absent", () => {
    const expectedWebGlobals = [
        "performance",
        "PerformanceEntry",
        "PerformanceMark",
        "PerformanceMeasure",
        "PerformanceObserver",
        "URL",
        "setTimeout",
        "setInterval",
        "TextEncoder",
        "TextDecoder",
        "ReadableStream",
        "WritableStream",
        "TransformStream",
        "Blob",
        "crypto",
    ];
    for (const key of expectedWebGlobals) {
        vaelAssert.ok(
            globalThis[key] !== undefined,
            `globalThis.${key} must be defined by default`,
        );
    }

    const forbiddenGlobals = [
        "Channel",
        "TracingChannel",
        "require",
        "process",
        "Buffer",
        "global",
        "setImmediate",
        "clearImmediate",
        "Deno",
    ];
    for (const key of forbiddenGlobals) {
        vaelAssert.strictEquals(
            globalThis[key],
            undefined,
            `globalThis.${key} must remain undefined`,
        );
    }
});

test("node:diagnostics_channel Channel, subscribe/unsubscribe, and TracingChannel", async () => {
    vaelAssert.strictEquals(typeof Channel, "function");
    vaelAssert.strictEquals(typeof TracingChannel, "function");
    vaelAssert.strictEquals(dcDefault.channel, channel);

    const name = "vael:shared-tier2-dc";
    vaelAssert.strictEquals(hasSubscribers(name), false);

    const received = [];
    const listener = (message, chName) => {
        received.push({ message, chName });
    };
    subscribe(name, listener);
    vaelAssert.strictEquals(hasSubscribers(name), true);

    const ch = channel(name);
    ch.publish({ ok: true, count: 7 });
    vaelAssert.strictEquals(received.length, 1);
    vaelAssert.strictEquals(received[0].message.ok, true);
    vaelAssert.strictEquals(received[0].message.count, 7);
    vaelAssert.strictEquals(received[0].chName, name);

    vaelAssert.strictEquals(unsubscribe(name, listener), true);
    vaelAssert.strictEquals(unsubscribe(name, listener), false);
    vaelAssert.strictEquals(hasSubscribers(name), false);

    const tc = tracingChannel("vael:shared-tier2-trace");
    const traceEvents = [];
    const subs = {
        start: (ctx) => traceEvents.push(["start", ctx.op]),
        end: (ctx) => traceEvents.push(["end", ctx.result]),
        asyncStart: (ctx) => traceEvents.push(["asyncStart", ctx.result]),
        asyncEnd: (ctx) => traceEvents.push(["asyncEnd", ctx.result]),
        error: (ctx) => traceEvents.push(["error", ctx.error?.message]),
    };
    tc.subscribe(subs);

    const syncVal = tc.traceSync((a, b) => a * b, { op: "mul" }, null, 6, 7);
    vaelAssert.strictEquals(syncVal, 42);

    const asyncVal = await tc.tracePromise(async (x) => x + 1, { op: "inc" }, null, 9);
    vaelAssert.strictEquals(asyncVal, 10);

    vaelAssert.ok(traceEvents.some((e) => e[0] === "start" && e[1] === "mul"));
    vaelAssert.ok(traceEvents.some((e) => e[0] === "end" && e[1] === 42));
    vaelAssert.ok(traceEvents.some((e) => e[0] === "asyncEnd" && e[1] === 10));
    vaelAssert.strictEquals(tc.unsubscribe(subs), true);
});

test("node:perf_hooks marks, measures, constants, and PerformanceObserver", async () => {
    vaelAssert.strictEquals(typeof PerformanceEntry, "function");
    vaelAssert.strictEquals(typeof PerformanceMark, "function");
    vaelAssert.strictEquals(typeof PerformanceMeasure, "function");
    vaelAssert.strictEquals(typeof PerformanceObserver, "function");
    vaelAssert.strictEquals(perfDefault.performance, performance);
    vaelAssert.ok(typeof performance.timeOrigin === "number" && performance.timeOrigin > 0);
    vaelAssert.ok(perfConstants.NODE_PERFORMANCE_GC_MAJOR > 0);

    // `monitorEventLoopDelay` is available on both engines now (NPERF-14).
    vaelAssert.strictEquals(typeof perfDefault.monitorEventLoopDelay, "function");

    const recorded = [];
    const observer = new PerformanceObserver((list) => {
        for (const entry of list.getEntries()) {
            recorded.push(entry.name);
        }
    });
    observer.observe({ entryTypes: ["mark", "measure"] });

    const mStart = performance.mark("tier2-start", { detail: { id: 1 } });
    vaelAssert.strictEquals(mStart.entryType, "mark");
    vaelAssert.strictEquals(mStart.duration, 0);
    const mEnd = performance.mark("tier2-end");
    vaelAssert.ok(mEnd.startTime >= mStart.startTime);

    const meas = performance.measure("tier2-span", "tier2-start", "tier2-end");
    vaelAssert.strictEquals(meas.entryType, "measure");
    vaelAssert.ok(meas.duration >= 0);

    vaelAssert.strictEquals(performance.getEntriesByName("tier2-start", "mark").length, 1);
    performance.clearMarks("tier2-start");
    performance.clearMarks("tier2-end");
    performance.clearMeasures("tier2-span");
    vaelAssert.strictEquals(performance.getEntriesByName("tier2-span", "measure").length, 0);

    // Node delivers observer callbacks from the check phase (NPERF-11).
    const { setImmediate } = await import("node:timers");
    await new Promise((resolve) => setImmediate(resolve));
    await new Promise((resolve) => setImmediate(resolve));
    vaelAssert.ok(recorded.includes("tier2-start"));
    vaelAssert.ok(recorded.includes("tier2-span"));
    observer.disconnect();
});

test("node:tty isatty returns boolean for stdio and false for invalid fds", () => {
    vaelAssert.strictEquals(ttyDefault.isatty, isatty);
    vaelAssert.strictEquals(isatty(-1), false);
    vaelAssert.strictEquals(isatty(99999), false);
    vaelAssert.strictEquals(typeof isatty(0), "boolean");
    vaelAssert.strictEquals(typeof isatty(1), "boolean");
    vaelAssert.strictEquals(typeof isatty(2), "boolean");

    if (Vael.engine === "vael-lite") {
        vaelAssert.strictEquals(ttyDefault.ReadStream, undefined);
        vaelAssert.strictEquals(typeof ttyDefault.WriteStream, "function");
    } else {
        vaelAssert.strictEquals(typeof ttyDefault.ReadStream, "function");
        vaelAssert.strictEquals(typeof ttyDefault.WriteStream, "function");
    }
});

test("node:module builtinModules, isBuiltin, findPackageJSON, and createRequire", async () => {
    vaelAssert.strictEquals(modDefault.builtinModules, builtinModules);
    vaelAssert.strictEquals(Object.isFrozen(builtinModules), true);

    for (const sharedMod of [
        "fs",
        "fs/promises",
        "path",
        "console",
        "diagnostics_channel",
        "perf_hooks",
        "tty",
        "module",
        "timers",
        "timers/promises",
        "worker_threads",
    ]) {
        vaelAssert.ok(builtinModules.includes(sharedMod), `builtinModules missing ${sharedMod}`);
        vaelAssert.strictEquals(isBuiltin(sharedMod), true);
        vaelAssert.strictEquals(isBuiltin(`node:${sharedMod}`), true);
    }

    if (Vael.engine === "vael-lite") {
        vaelAssert.strictEquals(builtinModules.length, 54);
        vaelAssert.strictEquals(isBuiltin("node:quic"), true);
        vaelAssert.strictEquals(isBuiltin("node:http"), true);
        vaelAssert.strictEquals(isBuiltin("node:http2"), true);
        vaelAssert.strictEquals(isBuiltin("node:net"), true);
        vaelAssert.strictEquals(isBuiltin("node:sqlite"), true);
        vaelAssert.strictEquals(isBuiltin("node:async_hooks"), true);
        vaelAssert.strictEquals(isBuiltin("node:readline"), true);
        vaelAssert.strictEquals(isBuiltin("node:readline/promises"), true);
    } else {
        vaelAssert.strictEquals(builtinModules.length, 54);
        vaelAssert.strictEquals(isBuiltin("node:quic"), true);
        vaelAssert.strictEquals(isBuiltin("node:http"), true);
        vaelAssert.strictEquals(isBuiltin("node:http2"), true);
        vaelAssert.strictEquals(isBuiltin("node:net"), true);
        vaelAssert.strictEquals(isBuiltin("node:sqlite"), true);
    }
    vaelAssert.strictEquals(isBuiltin("node:sea"), true);
    vaelAssert.strictEquals(isBuiltin("sea"), false);
    vaelAssert.strictEquals(builtinModules.includes("node:sea"), true);
    vaelAssert.strictEquals(builtinModules.includes("sea"), false);
    vaelAssert.strictEquals(isBuiltin("node:ffi"), true);
    vaelAssert.strictEquals(isBuiltin("ffi"), false);
    vaelAssert.strictEquals(builtinModules.includes("node:ffi"), true);
    vaelAssert.strictEquals(builtinModules.includes("ffi"), false);
    vaelAssert.strictEquals(isBuiltin("node:repl"), true);
    vaelAssert.strictEquals(isBuiltin("repl"), true);
    vaelAssert.strictEquals(builtinModules.includes("repl"), true);
    vaelAssert.strictEquals(isBuiltin("node:inspector"), false);
    vaelAssert.strictEquals(isBuiltin("inspector"), false);

    const createReqErr = vaelAssert.throws(
        () => createRequire(import.meta.url),
        Error,
    );
    vaelAssert.strictEquals(createReqErr.code, "ERR_UNSUPPORTED");
    vaelAssert.strictEquals(syncBuiltinESMExports(), undefined);

    const root = join(tempDir(), `vael-tier2-mod-${v4()}`);
    const nested = join(root, "a", "b");
    await mkdir(nested, { recursive: true });
    const pkgPath = join(root, "package.json");
    const entryPath = join(nested, "entry.js");
    await writeTextFile(pkgPath, '{"name":"vael-tier2-pkg","version":"0.1.0"}');
    await writeTextFile(entryPath, "// entry\n");
    try {
        vaelAssert.strictEquals(findPackageJSON(".", entryPath), pkgPath);
    } finally {
        await rm(root, { recursive: true });
    }
});

test("node:console Console class and named logging helpers", () => {
    vaelAssert.strictEquals(nodeConsoleDefault.Console, Console);
    vaelAssert.strictEquals(typeof nodeConsoleLog, "function");
    vaelAssert.strictEquals(typeof nodeConsoleAssert, "function");
    vaelAssert.strictEquals(typeof nodeConsoleCount, "function");
    vaelAssert.strictEquals(typeof nodeConsoleCountReset, "function");
    vaelAssert.strictEquals(typeof nodeConsoleTime, "function");
    vaelAssert.strictEquals(typeof nodeConsoleTimeLog, "function");
    vaelAssert.strictEquals(typeof nodeConsoleTimeEnd, "function");

    const stdoutChunks = [];
    const stderrChunks = [];
    const custom = new Console({
        stdout: { write: (s) => { stdoutChunks.push(s); return true; } },
        stderr: { write: (s) => { stderrChunks.push(s); return true; } },
        colorMode: false,
    });

    custom.log("alpha", 1);
    custom.info("beta");
    custom.debug("gamma");
    custom.warn("warn-msg");
    custom.error("err-msg");
    custom.assert(false, "bad-state");
    custom.count("req");
    custom.count("req");
    custom.countReset("req");
    custom.group("grp");
    custom.log("indented");
    custom.groupEnd();
    custom.time("op");
    custom.timeLog("op", "step");
    custom.timeEnd("op");
    custom.table([{ a: 1, b: 2 }]);
    custom.dir({ nested: [1, 2] });
    custom.trace("stack");

    const out = stdoutChunks.join("");
    const err = stderrChunks.join("");
    vaelAssert.ok(out.includes("alpha 1"));
    vaelAssert.ok(out.includes("beta"));
    vaelAssert.ok(out.includes("gamma"));
    vaelAssert.ok(out.includes("req: 1"));
    vaelAssert.ok(out.includes("req: 2"));
    vaelAssert.ok(out.includes("  indented"));
    vaelAssert.ok(out.includes("op:"));
    vaelAssert.ok(err.includes("warn-msg"));
    vaelAssert.ok(err.includes("err-msg"));
    vaelAssert.ok(err.includes("Assertion failed: bad-state"));
    vaelAssert.ok(err.includes("Trace: stack"));
});
