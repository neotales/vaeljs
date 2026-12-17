import test from "vael:test";
import assert from "vael:assert";
import * as env from "vael:os/env";
import {
    DotenvDocument,
    expand,
    load,
    parse,
    parseDocument,
    stringify,
    stringifyDocument,
} from "vael:dotenv";
import {
    MAX_BYTES,
    Readable,
    StdioError,
    Writable,
    stderr,
    stdin,
    stdout,
} from "vael:stdio";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import process from "node:process";

function runChild(source, options = {}) {
    const result = spawnSync(process.execPath, ["-e", source], {
        encoding: "utf8",
        timeout: 20000,
        ...options,
    });
    if (result.error) throw result.error;
    return result;
}

function expectChildOk(source, options) {
    const result = runChild(source, options);
    assert.strictEquals(
        result.status,
        0,
        `child failed: status=${result.status}\nstdout:\n${result.stdout}\nstderr:\n${result.stderr}`,
    );
    return result;
}

function cleanupEnv(keys) {
    for (const key of keys) {
        try {
            env.remove(key);
        } catch {
            // ignore
        }
    }
}

test("audit 1C console formats typed values deterministically and bounds output", () => {
    const script = `
import "vael:console";
console.log({ a: 1 });
console.log(-0, NaN, Infinity, -Infinity);
console.log(new Date("2020-01-02T03:04:05.000Z"));
console.log(new RegExp("a", "gi"));
console.log(new ArrayBuffer(4));
console.log(new DataView(new ArrayBuffer(4)));
console.log(new BigInt64Array([1n, 2n]));
console.log(new Error("boom"));
console.log(new Map([["a", 1]]));
console.log(new Set([1, 2]));
let getterReads = 0;
const withGetter = { get secret() { getterReads += 1; return "S3CRET"; } };
console.log(withGetter);
console.log("getterReads=" + getterReads);
Object.prototype.toJSON = () => "SPOOFED";
console.log({ user: "admin", role: "root" });
delete Object.prototype.toJSON;
console.log("a\\uD800b");
console.log("names=" + [console.log.name, console.debug.name, console.info.name, console.warn.name, console.error.name].join(","));
console.log("keys=" + Object.keys(console).sort().join(","));
`;
    const result = expectChildOk(script);
    const out = result.stdout;
    assert.ok(out.includes("{ a: 1 }"), out);
    assert.ok(out.includes("0 NaN Infinity -Infinity"), out);
    assert.ok(out.includes("2020-01-02T03:04:05.000Z"), out);
    assert.ok(out.includes("/a/gi"), out);
    assert.ok(out.includes("ArrayBuffer(4)"), out);
    assert.ok(out.includes("DataView(4)"), out);
    assert.ok(out.includes("BigInt64Array(2) [1n, 2n]"), out);
    assert.ok(out.includes("Error: boom"), out);
    assert.ok(out.includes("Map(1)"), out);
    assert.ok(out.includes("'a' => 1"), out);
    assert.ok(out.includes("Set(2)"), out);
    assert.ok(!out.includes("S3CRET"), `getter was invoked: ${out}`);
    assert.ok(out.includes("[Getter]"), out);
    assert.ok(out.includes("getterReads=0"), out);
    assert.ok(out.includes("{ user: 'admin', role: 'root' }"), out);
    assert.ok(!out.includes("SPOOFED"), `toJSON was invoked: ${out}`);
    assert.ok(out.includes("a\uFFFDb"), `lone surrogate mismatch: ${JSON.stringify(out)}`);
    assert.ok(!out.includes("a\uFFFD\uFFFD\uFFFDb"), "lone surrogate produced three replacements");
    assert.ok(out.includes("names=log,debug,info,warn,error"), out);
    assert.ok(out.includes("keys=debug,error,info,log,warn"), out);
});

test("audit 1C console ignores a closed stdout pipe and throws a real Error otherwise", () => {
    if (process.platform === "win32") return;
    const code = `import "vael:console"; console.log("x".repeat(1000)); for (let i = 0; i < 200; i++) console.log("y".repeat(1000));`;
    const escaped = process.execPath.replace(/'/g, "'\\''");
    const result = spawnSync(
        "sh",
        ["-c", `'${escaped}' -e '${code}' | head -c 10 >/dev/null`],
        { encoding: "utf8", timeout: 20000 },
    );
    assert.strictEquals(
        result.status,
        0,
        `closed-pipe console failed: ${result.stderr}`,
    );
});

test("audit 1C node:console default export is the installed console with Console attached", async () => {
    const nodeConsole = await import("node:console");
    assert.strictEquals(nodeConsole.default, globalThis.console);
    assert.strictEquals(nodeConsole.default.Console, nodeConsole.Console);
    assert.strictEquals(Object.keys(globalThis.console).sort().join(","), "debug,error,info,log,warn");
});

test("audit 1C stdio exposes StdioError, zero-copy from, readAll/readLine, and bounds targets", () => {
    assert.strictEquals(typeof StdioError, "function");
    let caught;
    try {
        new Readable(new Uint8Array(0)).readSync(new Uint8Array(0));
    } catch (error) {
        caught = error;
    }
    assert.ok(caught instanceof StdioError, `expected StdioError, got ${caught}`);
    assert.ok(caught instanceof Error);
    assert.strictEquals(caught.code, "VAEL_STDIO_ARGUMENT");

    const live = new Uint8Array([1, 2, 3]);
    const reader = Readable.from(live);
    live[0] = 9;
    const target = new Uint8Array(3);
    assert.strictEquals(reader.readSync(target), 3);
    assert.equals(Array.from(target), [9, 2, 3]);
    reader.close();

    const text = new TextEncoder().encode("line one\r\nline two");
    const lines = new Readable(text);
    assert.strictEquals(lines.readLine(), "line one");
    assert.strictEquals(lines.readLine(), "line two");
    assert.strictEquals(lines.readLine(), null);

    const all = Readable.from(Uint8Array.from([4, 5, 6])).readAll();
    assert.equals(Array.from(all), [4, 5, 6]);

    const oversizedTarget = new Uint8Array(MAX_BYTES + 1);
    let limitError;
    try {
        new Readable(new Uint8Array(0)).readSync(oversizedTarget);
    } catch (error) {
        limitError = error;
    }
    assert.ok(limitError instanceof StdioError);
    assert.strictEquals(limitError.code, "VAEL_STDIO_LIMIT");
    assert.ok(stdin !== null && stdout.kind === "stdout" && stderr.kind === "stderr");
    assert.strictEquals(typeof stdin.readAll, "function");
    assert.strictEquals(typeof stdin.readLine, "function");

    const hostWrite = expectChildOk(`
import { stdout } from "vael:stdio";
const bytes = new Uint8Array([65, 66, 10]);
if (stdout.writeSync(bytes) !== 3) throw new Error("short host write");
`);
    assert.strictEquals(hostWrite.stdout, "AB\n");
});

test("audit 1C stdio handles resizable and shared buffer views consistently", () => {
    const rab = new ArrayBuffer(8, { maxByteLength: 16 });
    const oob = new Uint8Array(rab, 0, 4);
    const readerBefore = new Readable(new Uint8Array(rab, 0, 4));
    rab.resize(0);
    assert.strictEquals(readerBefore.remaining, 4);
    const oobReader = new Readable(oob);
    assert.strictEquals(oobReader.remaining, 0);
    const bytes = oobReader.readAll();
    assert.strictEquals(bytes.length, 0);
    assert.strictEquals(oobReader.readSync(new Uint8Array(1)), 0);
    let argError;
    try {
        const normal = new Readable(new Uint8Array([1]));
        normal.readSync(oob);
    } catch (error) {
        argError = error;
    }
    assert.strictEquals(argError && argError.code, "VAEL_STDIO_ARGUMENT");

    if (typeof SharedArrayBuffer === "function") {
        const sab = new SharedArrayBuffer(4);
        const view = new Uint8Array(sab);
        view.set([7, 8, 9, 10]);
        const sharedReader = new Readable(view);
        const out = new Uint8Array(4);
        assert.strictEquals(sharedReader.readSync(out), 4);
        assert.equals(Array.from(out), [7, 8, 9, 10]);
    }
});

test("audit 1C test runner skips/todos, context, this binding, escaping, and budgets", () => {
    const result = expectChildOk(`
import test, { run } from "vael:test";
let ran = false;
test.skip("skipped body", () => { throw new Error("skip body ran"); });
test.todo("todo case");
test("option skip", () => { throw new Error("option skip ran"); }, { skip: "reason" });
test("this and context", function (context) {
    if (this !== undefined) throw new Error("this leaked");
    if (context.name !== "this and context") throw new Error("bad context name");
    if (context.signal.aborted !== false) throw new Error("signal started aborted");
    context.diagnostic("diagnostic line");
});
test("passes", () => { ran = true; });
const report = await run({ throwOnFailure: false });
if (!ran) throw new Error("body did not run");
if (report.passed !== 2 || report.skipped !== 3) {
    throw new Error("unexpected report: " + JSON.stringify(report));
}
console.log("REPORT=" + JSON.stringify({ passed: report.passed, skipped: report.skipped, failed: report.failed }));
`);
    assert.ok(result.stdout.includes('"passed":2'), result.stdout);
    assert.ok(result.stdout.includes('"skipped":3'), result.stdout);
    assert.ok(result.stdout.includes("# SKIP"), result.stdout);
    assert.ok(result.stdout.includes("# TODO"), result.stdout);
});

test("audit 1C test runner escapes labels, caps error fields and failure lists", () => {
    const escaped = expectChildOk(`
import test, { run } from "vael:test";
test("evil\\x1b[31m # SKIP", () => { throw new Error("fail"); });
await run({ throwOnFailure: false });
`);
    assert.ok(!escaped.stdout.includes("\x1b"), "terminal escape leaked into output");
    assert.ok(escaped.stdout.includes("\\# SKIP"), escaped.stdout);
    assert.ok(escaped.stdout.includes("not ok 1 - evil [31m \\# SKIP"), escaped.stdout);

    const capped = expectChildOk(`
import test, { run } from "vael:test";
test("bad name", () => {
    const error = new Error("x".repeat(10000));
    error.name = "A".repeat(10000);
    error.code = "C".repeat(10000);
    throw error;
});
for (let i = 0; i < 1100; i += 1) {
    test("fail " + i, () => { throw new Error("boom"); });
}
const report = await run({ throwOnFailure: false });
console.log("SUMMARY=" + JSON.stringify({ failed: report.failed, lines: report.failures.length, suppressed: report.suppressed }));
`);
    assert.ok(capped.stdout.includes('"failed":1101'), capped.stdout);
    assert.ok(!capped.stdout.includes("A".repeat(200)), "error name was not capped");
    const summaryLine = capped.stdout.split("\n").find((line) => line.includes("SUMMARY="));
    const summary = JSON.parse(summaryLine.slice(summaryLine.indexOf("SUMMARY=") + 8));
    assert.strictEquals(summary.lines, 1000);
    assert.ok(summary.suppressed > 0);
});

test("audit 1C test runner caps unhandled rejection reporting and preserves exact counts", () => {
    const result = expectChildOk(`
import test, { run } from "vael:test";
test("many rejections", () => {
    for (let i = 0; i < 700; i += 1) Promise.reject(new Error("reject " + i));
});
const report = await run({ throwOnFailure: false });
console.log("UNHANDLED=" + JSON.stringify({ count: report.unhandled, lines: report.failures.length, overflow: report.unhandledOverflow || 0 }));
`);
    const line = result.stdout.split("\n").find((entry) => entry.includes("UNHANDLED="));
    const parsed = JSON.parse(line.slice(line.indexOf("UNHANDLED=") + 10));
    if (parsed.overflow === 1) {
        assert.strictEquals(parsed.count, 512);
    } else {
        assert.strictEquals(parsed.count, 700);
    }
    assert.ok(parsed.lines <= 101, `unhandled failure lines were not capped: ${parsed.lines}`);
});

test("audit 1C test runner counts synchronous detached rejections on the non-settle path", () => {
    // Regression: on V8 the non-settle drain must cross a host event-loop
    // turn so `deno_core` dispatches queued rejections before the summary
    // is snapshotted; a microtask-only drain reported 0 here.
    const result = expectChildOk(`
import test, { run } from "vael:test";
test("detached sync rejections", () => {
    for (let i = 0; i < 700; i += 1) Promise.reject(new Error("reject " + i));
});
const report = await run({ throwOnFailure: false });
console.log("UNHANDLED=" + JSON.stringify({ count: report.unhandled, overflow: report.unhandledOverflow || 0 }));
`);
    const line = result.stdout.split("\n").find((entry) => entry.includes("UNHANDLED="));
    const parsed = JSON.parse(line.slice(line.indexOf("UNHANDLED=") + 10));
    if (parsed.overflow === 1) {
        assert.strictEquals(parsed.count, 512);
    } else {
        assert.strictEquals(parsed.count, 700);
    }

    // A rejection caught synchronously on the same tick is handled and
    // must NOT be reported as unhandled (late-handler semantics).
    const caught = expectChildOk(`
import test, { run } from "vael:test";
test("caught sync rejections", () => {
    for (let i = 0; i < 25; i += 1) Promise.reject(new Error("caught " + i)).catch(() => {});
    const late = Promise.reject(new Error("late same tick"));
    late.catch(() => {});
});
const report = await run({ throwOnFailure: false });
console.log("UNHANDLED=" + JSON.stringify({ count: report.unhandled, overflow: report.unhandledOverflow || 0 }));
`);
    const caughtLine = caught.stdout.split("\n").find((entry) => entry.includes("UNHANDLED="));
    const caughtParsed = JSON.parse(caughtLine.slice(caughtLine.indexOf("UNHANDLED=") + 10));
    assert.strictEquals(caughtParsed.count, 0);
    assert.strictEquals(caughtParsed.overflow, 0);
});

test("audit 1C test runner counts rejections after a busy-loop delay before awaiting run", () => {
    // Regression: a 10ms busy loop after `run()` expires the drain's
    // Timer #1 before the first Tick Step 2b (`deno_core` timers +
    // microtask checkpoint), which runs BEFORE Step 2e
    // (`dispatch_rejections`). A single timer would finish there and
    // snapshot 0; the chained second timer defers the finish to Tick
    // #2, after Step 2e has dispatched all queued rejections.
    const result = expectChildOk(`
import test, { run } from "vael:test";
test("many rejections delayed await", () => {
    for (let i = 0; i < 700; i += 1) Promise.reject(new Error("reject " + i));
});
const p = run({ throwOnFailure: false });
const t0 = Date.now(); while (Date.now() - t0 < 10) {}
const report = await p;
console.log("UNHANDLED=" + JSON.stringify({ count: report.unhandled, overflow: report.unhandledOverflow || 0 }));
`);
    const line = result.stdout.split("\n").find((entry) => entry.includes("UNHANDLED="));
    const parsed = JSON.parse(line.slice(line.indexOf("UNHANDLED=") + 10));
    if (Vael.engine === "vael-lite") {
        assert.ok(
            (parsed.overflow === 1 && parsed.count === 512) ||
                (parsed.overflow === 0 && parsed.count === 700),
            `vael-lite unhandled mismatch: ${JSON.stringify(parsed)}`,
        );
    } else {
        assert.strictEquals(parsed.overflow, 0, `non-lite unhandled overflow mismatch: ${JSON.stringify(parsed)}`);
        assert.strictEquals(parsed.count, 700, `non-lite unhandled count mismatch: ${JSON.stringify(parsed)}`);
    }
});

test("audit 1C test runner captures intrinsics at bootstrap and keeps monotonic run numbering", () => {
    const result = expectChildOk(`
Object.defineProperty = function () { return {}; };
const originalToString = Object.prototype.toString;
Object.prototype.toString = function () { return "[object Object]"; };
let ran = false;
const mod = await import("vael:test");
mod.test("still runs", () => { ran = true; });
let generatorRejected = false;
try {
    mod.test("generator", function* () { yield 1; });
} catch (error) {
    generatorRejected = error && error.code === "VAEL_TEST_UNSUPPORTED";
}
if (!generatorRejected) throw new Error("generator was not rejected");
await mod.run({ throwOnFailure: false });
mod.test("second batch", () => {});
const report = await mod.run({ throwOnFailure: false });
console.log("RESULT=" + JSON.stringify({ ran, passed: report.passed, failed: report.failed }));
Object.prototype.toString = originalToString;
`);
    assert.ok(result.stdout.includes('"ran":true'), result.stdout);
    assert.ok(result.stdout.includes('"passed":2'), result.stdout);
    assert.ok(result.stdout.includes('"failed":0'), result.stdout);
    assert.ok(result.stdout.includes("ok 1 - still runs"), result.stdout);
    assert.ok(result.stdout.includes("ok 2 - second batch"), result.stdout);
});

test("audit 1C test runner gives all-skipped suites a non-zero CLI exit", () => {
    const dir = mkdtempSync(join(tmpdir(), "vael-audit-skip-"));
    try {
        const file = join(dir, "all.test.js");
        writeFileSync(
            file,
            `import test from "vael:test"; test.skip("not run", () => { throw new Error("ran"); }); test.todo("later");\n`,
        );
        const result = spawnSync(process.execPath, ["test", file], {
            encoding: "utf8",
            timeout: 20000,
        });
        assert.ok(result.status !== 0, result.stdout);
        assert.ok(result.stderr.includes("no tests ran"), result.stderr);
    } finally {
        rmSync(dir, { recursive: true, force: true });
    }
});

test("audit 1C test runner supports --filter substring selection", () => {
    const dir = mkdtempSync(join(tmpdir(), "vael-audit-filter-"));
    try {
        const file = join(dir, "filter.test.js");
        writeFileSync(
            file,
            `import test from "vael:test";
test("keep this", () => {});
test("drop that", () => { throw new Error("filtered test ran"); });
`,
        );
        const result = spawnSync(process.execPath, ["test", "--filter", "keep", file], {
            encoding: "utf8",
            timeout: 20000,
        });
        assert.strictEquals(result.status, 0, `${result.stdout}\n${result.stderr}`);
        assert.ok(result.stdout.includes("keep this"), result.stdout);
        assert.ok(result.stdout.includes("# SKIP filter"), result.stdout);
    } finally {
        rmSync(dir, { recursive: true, force: true });
    }
});

test("audit 1C test runner supports settle opt-out and context", () => {
    const result = expectChildOk(`
import test, { run } from "vael:test";
test("intentional refed work", () => {
    setTimeout(() => {}, 50);
}, { settle: false });
const report = await run({ throwOnFailure: false, settle: { ms: 2 } });
console.log("UNSETTLED=" + report.unsettled + " passed=" + report.passed);
`);
    assert.ok(result.stdout.includes("UNSETTLED=0 passed=1"), result.stdout);
});

test("audit 1C dotenv parse/expand/load correctness and safety", () => {
    const parsed = parse("A=p#ss\nURL=http://x/#f # trailing\n");
    assert.strictEquals(parsed.A, "p#ss");
    assert.strictEquals(parsed.URL, "http://x/#f");
    const bom = parse("\uFEFFA=1\n");
    assert.strictEquals(bom.A, "1");
    assert.equals(parseDocument("\uFEFFK=v\n").keys(), ["K"]);
    assert.strictEquals(parse("A=\uD800").A, "\uFFFD");
    assert.strictEquals(stringifyDocument(parseDocument("A=1\r\n")), "A=1\n");
    const doc = parseDocument("A=1\n");
    assert.strictEquals(doc.at(-1), undefined);
    const span = doc.at(0).span;
    assert.strictEquals(span.endColumn, 4);
    doc.close();
    doc.close();
    assert.strictEquals(doc.closed, true);
    assert.throws(() => doc.toString(), TypeError);

    const order = expand({ A: "${B}", B: "${C}", C: "x" });
    assert.equals(order, { A: "x", B: "x", C: "x" });
    let cycleError;
    try {
        expand({ A: "${B}", B: "${A}" });
    } catch (error) {
        cycleError = error;
    }
    assert.strictEquals(cycleError && cycleError.code, "VAEL_DOTENV_EXPAND_CYCLE");

    let limitError;
    try {
        expand({ BASE: "y".repeat(50000), DERIVED: Array(30).fill("${BASE}").join("") });
    } catch (error) {
        limitError = error;
    }
    assert.strictEquals(limitError && limitError.code, "VAEL_DOTENV_LIMIT");

    assert.throws(() => stringify({ "A\nEVIL": "1" }), TypeError);
    assert.throws(() => stringify(new Map([["A", "1"]])), TypeError);
    assert.throws(() => stringify(new Date()), TypeError);
    assert.throws(() => new DotenvDocument().set("BAD KEY", "1"), TypeError);
    assert.throws(() => new DotenvDocument().addVariable("A\nEVIL", "1"), TypeError);

    const filled = Object.create(null);
    filled.OK = "yes";
    assert.strictEquals(stringify(filled), "OK=yes");
});

test("audit 1C dotenv load filters keys, stays atomic, preserves quotes, and reports invalids", () => {
    const keys = [
        "VAEL_AUDIT_ORDER_A",
        "VAEL_AUDIT_ORDER_B",
        "VAEL_AUDIT_ORDER_C",
        "VAEL_AUDIT_QUOTE",
        "VAEL_AUDIT_TOK",
        "VAEL_AUDIT_OK",
        "VAEL_AUDIT_DENY",
    ];
    cleanupEnv(keys);
    try {
        load(
            "VAEL_AUDIT_ORDER_A=${VAEL_AUDIT_ORDER_B}\nVAEL_AUDIT_ORDER_B=${VAEL_AUDIT_ORDER_C}\nVAEL_AUDIT_ORDER_C=x\n",
        );
        assert.strictEquals(env.get("VAEL_AUDIT_ORDER_A"), "x");
        assert.strictEquals(env.get("VAEL_AUDIT_ORDER_B"), "x");
        assert.strictEquals(env.get("VAEL_AUDIT_ORDER_C"), "x");

        load("VAEL_AUDIT_QUOTE='$100'\nVAEL_AUDIT_TOK='${HOME}'\n");
        assert.strictEquals(env.get("VAEL_AUDIT_QUOTE"), "$100");
        assert.strictEquals(env.get("VAEL_AUDIT_TOK"), "${HOME}");

        let refused;
        try {
            load("VAEL_AUDIT_DENY=1\n", { deny: ["VAEL_AUDIT_DENY"] });
        } catch (error) {
            refused = error;
        }
        assert.strictEquals(refused && refused.code, "VAEL_DOTENV_KEY_REFUSED");
        assert.strictEquals(env.has("VAEL_AUDIT_DENY"), false);

        let defaultRefused;
        try {
            load("LD_PRELOAD=/tmp/evil.so\n");
        } catch (error) {
            defaultRefused = error;
        }
        assert.strictEquals(defaultRefused && defaultRefused.code, "VAEL_DOTENV_KEY_REFUSED");

        let commandsRefused;
        try {
            load("VAEL_AUDIT_OK=$(echo hi)\n", { expand: { commands: true } });
        } catch (error) {
            commandsRefused = error;
        }
        assert.strictEquals(
            commandsRefused && commandsRefused.code,
            "VAEL_DOTENV_COMMANDS_REQUIRE_ALLOWLIST",
        );
        assert.strictEquals(env.has("VAEL_AUDIT_OK"), false);

        let syntax;
        try {
            load("VAEL_AUDIT_OK=1\nbad line\n", { strict: true });
        } catch (error) {
            syntax = error;
        }
        assert.strictEquals(syntax && syntax.code, "VAEL_DOTENV_SYNTAX");
        assert.strictEquals(env.has("VAEL_AUDIT_OK"), false);

        const invalids = [];
        load("VAEL_AUDIT_OK=1\nbad line\n", { onInvalid: (entry) => invalids.push(entry) });
        assert.strictEquals(invalids.length, 1);
        assert.strictEquals(env.get("VAEL_AUDIT_OK"), "1");
        cleanupEnv(["VAEL_AUDIT_OK"]);

        let atomicType;
        try {
            load({ VAEL_AUDIT_OK: "1", "BAD KEY": "2" });
        } catch (error) {
            atomicType = error;
        }
        assert.ok(atomicType instanceof TypeError);
        assert.strictEquals(env.has("VAEL_AUDIT_OK"), false);

        let atomicNul;
        try {
            load({ VAEL_AUDIT_OK: "1", VAEL_AUDIT_DENY: "a\0b" });
        } catch (error) {
            atomicNul = error;
        }
        assert.strictEquals(atomicNul && atomicNul.code, "VAEL_ENV_NUL_VALUE");
        assert.strictEquals(env.has("VAEL_AUDIT_OK"), false);
    } finally {
        cleanupEnv(keys);
    }
});

test("audit 1C dotenv enforces document handle limits and parses large records linearly", () => {
    const docs = [];
    let limitError;
    try {
        for (let i = 0; i < 4097; i += 1) {
            docs.push(new DotenvDocument());
        }
    } catch (error) {
        limitError = error;
    }
    assert.ok(limitError instanceof RangeError, `expected RangeError, got ${limitError}`);
    for (const doc of docs) doc.close();
    const replacement = new DotenvDocument();
    replacement.close();

    const lines = [];
    for (let i = 0; i < 4000; i += 1) {
        lines.push(`K${i}=v${i}`);
    }
    const raw = lines.join("\n");
    const started = Date.now();
    const parsed = parse(raw);
    const serialized = stringify(parsed);
    const elapsed = Date.now() - started;
    assert.strictEquals(Object.keys(parsed).length, 4000);
    assert.strictEquals(serialized.split("\n").length, 4000);
    assert.ok(elapsed < 5000, `parse/stringify took ${elapsed}ms`);
});

test("audit 1C console ignores Array.prototype numeric setters and proxies", () => {
    const seen = [];
    const original = Object.getOwnPropertyDescriptor(Array.prototype, "0");
    Object.defineProperty(Array.prototype, "0", {
        configurable: true,
        set(value) {
            seen.push(value);
        },
    });
    try {
        console.log({ a: 1 });
        console.log([1, 2]);
    } finally {
        if (original) Object.defineProperty(Array.prototype, "0", original);
        else delete Array.prototype[0];
    }
    assert.strictEquals(seen.length, 0);
    const proxy = new Proxy({ secret: true }, {
        ownKeys() {
            throw new Error("ownKeys");
        },
        get() {
            throw new Error("get");
        },
        getOwnPropertyDescriptor() {
            throw new Error("getOwnPropertyDescriptor");
        },
    });
    console.log(proxy);
});

test("audit 1C Readable.from reads a short line from a buffer past the line cap", () => {
    const prefix = new TextEncoder().encode("ok\n");
    const huge = new Uint8Array(MAX_BYTES + 8);
    huge.set(prefix, 0);
    const reader = Readable.from(huge);
    assert.strictEquals(reader.readLine(), "ok");
});

test("audit 1C test.skip(name) registers a skip and settle opt-out does not hide another leak", () => {
    const skip = expectChildOk(`
import test, { run } from "vael:test";
test.skip("named only");
const report = await run({ throwOnFailure: false, settle: false });
console.log("SKIPPED=" + report.skipped + " FAILED=" + report.failed);
`);
    assert.ok(skip.stdout.includes("SKIPPED=1"), skip.stdout);
    assert.ok(skip.stdout.includes("FAILED=0"), skip.stdout);

    const mixed = expectChildOk(`
import test, { run } from "vael:test";
test("leaks", () => { setTimeout(() => {}, 1000); });
test("opt out", () => { setTimeout(() => {}, 1000); }, { settle: false });
const report = await run({ throwOnFailure: false, settle: { ms: 5 } });
console.log("UNSETTLED=" + report.unsettled);
`);
    assert.ok(mixed.stdout.includes("UNSETTLED=1"), mixed.stdout + mixed.stderr);
});

test("audit 1C test runner ignores mutated Promise.prototype constructor and then", () => {
    const result = expectChildOk(`
import test, { run } from "vael:test";
const capturedThen = Function.prototype.call.bind(Promise.prototype.then);
const originalThen = Promise.prototype.then;
const originalConstructor = Object.getOwnPropertyDescriptor(Promise.prototype, "constructor");
Promise.prototype.then = function () { throw new Error("hijacked then"); };
Object.defineProperty(Promise.prototype, "constructor", { configurable: true, get() { return function Hijack() {}; } });
test("still passes", async () => {});
const pending = run({ throwOnFailure: false, settle: false });
const done = capturedThen(pending, (report) => {
  console.log("PASSED=" + report.passed + " FAILED=" + report.failed);
});
Promise.prototype.then = originalThen;
if (originalConstructor) Object.defineProperty(Promise.prototype, "constructor", originalConstructor);
await done;
`);
    assert.ok(result.stdout.includes("PASSED=1"), result.stdout + result.stderr);
    assert.ok(result.stdout.includes("FAILED=0"), result.stdout);
});

test("audit 1C cron fixes day rule, error details, job handles, and onEvent reads", async () => {
    if (Vael.engine !== "vael") return;
    const cronMod = await import("vael:cron");
    const { cron, next, activeJobs, CronError } = cronMod;

    const after = new Date("2024-05-14T01:00:00.000Z");
    assert.strictEquals(
        next("0 0 */1 * MON", after).toISOString(),
        next("0 0 * * MON", after).toISOString(),
    );
    assert.strictEquals(
        next("0 0 1-31 * MON", after).toISOString(),
        next("0 0 * * MON", after).toISOString(),
    );

    let lengthError;
    try {
        next("x".repeat(100000));
    } catch (error) {
        lengthError = error;
    }
    assert.ok(lengthError instanceof CronError);
    assert.strictEquals(lengthError.code, "VAEL_CRON_EXPRESSION_LENGTH");

    let rangeError;
    try {
        next("* * * * *", 8640000000000001);
    } catch (error) {
        rangeError = error;
    }
    assert.ok(rangeError instanceof RangeError);

    let extendedError;
    try {
        next("0 0 L * *");
    } catch (error) {
        extendedError = error;
    }
    assert.ok(extendedError instanceof CronError);
    assert.ok(extendedError.message.includes("extended cron syntax"), extendedError.message);

    let fieldError;
    try {
        next("91 * * * *");
    } catch (error) {
        fieldError = error;
    }
    assert.ok(fieldError instanceof CronError);
    assert.ok(fieldError.message.includes("cron field 1 (minute)"), fieldError.message);
    assert.ok(fieldError.message.includes("out of range"), fieldError.message);

    let reads = 0;
    let job;
    const observer = () => {};
    job = cron("* * * * *", () => {}, {
        get onEvent() {
            reads += 1;
            return observer;
        },
    });
    assert.strictEquals(reads, 1);
    assert.strictEquals(job.expression, "* * * * *");
    assert.strictEquals(job.disposed, false);
    assert.strictEquals(job.active, true);
    assert.strictEquals(job.unref(), job);
    assert.strictEquals(job.ref(), job);
    const nextOccurrence = job.next(new Date("2024-01-01T00:00:00Z"));
    assert.ok(nextOccurrence instanceof Date);
    assert.strictEquals(nextOccurrence.toISOString(), "2024-01-01T00:01:00.000Z");
    if (typeof Symbol.dispose === "symbol") {
        assert.strictEquals(job[Symbol.dispose], job.dispose);
    }
    const activeBefore = activeJobs();
    job.dispose();
    assert.strictEquals(job.disposed, true);
    assert.strictEquals(job.active, false);
    assert.strictEquals(activeJobs(), activeBefore - 1);

    // A throw without onEvent is reported as a diagnostic and does not kill
    // the schedule; verified through the scheduler module's error path in a
    // child process with an immediate invalid wait token is covered by Rust
    // tests. Here verify the job cap and active count.
    const jobs = [];
    try {
        for (let i = 0; i < 1024; i += 1) {
            jobs.push(cron("0 0 1 1 *", () => {}));
        }
        let capError;
        try {
            cron("0 0 1 1 *", () => {});
        } catch (error) {
            capError = error;
        }
        assert.ok(capError instanceof CronError);
        assert.strictEquals(capError.code, "VAEL_CRON_LIMIT");
        assert.strictEquals(activeJobs(), 1024);
    } finally {
        for (const handle of jobs) handle.dispose();
    }
    assert.strictEquals(activeJobs(), 0);
});

test("audit 1C console escapes C0, DEL, C1, line separators, and bidi as hex", () => {
    const result = expectChildOk(`
import "vael:console";
console.log("\\x00\\x1b\\x7f\\u0085\\u2028\\u2029\\u202e");
`);
    const line = result.stdout;
    assert.ok(line.includes("\\x00"), line);
    assert.ok(line.includes("\\x1B"), line);
    assert.ok(line.includes("\\x7F"), line);
    assert.ok(line.includes("\\x85"), line);
    assert.ok(line.includes("\\u2028"), line);
    assert.ok(line.includes("\\u2029"), line);
    assert.ok(line.includes("\\u202E"), line);
});

test("audit 1C strict leak is detected in either order relative to settle:false", () => {
    const before = expectChildOk(`
import test, { run } from "vael:test";
test("strict leak", () => { setTimeout(() => {}, 1000); });
test("opt out", () => { setTimeout(() => {}, 1000); }, { settle: false });
const report = await run({ throwOnFailure: false, settle: { ms: 20 } });
console.log("UNSETTLED=" + report.unsettled);
`);
    assert.ok(before.stdout.includes("UNSETTLED=1"), before.stdout + before.stderr);

    const after = expectChildOk(`
import test, { run } from "vael:test";
test("opt out", () => { setTimeout(() => {}, 1000); }, { settle: false });
test("strict leak", () => { setTimeout(() => {}, 1000); });
const report = await run({ throwOnFailure: false, settle: { ms: 20 } });
console.log("UNSETTLED=" + report.unsettled);
`);
    assert.ok(after.stdout.includes("UNSETTLED=1"), after.stdout + after.stderr);

    const clean = expectChildOk(`
import test, { run } from "vael:test";
test("opt out", () => { setTimeout(() => {}, 1000); }, { settle: false });
test("clean", () => {});
const report = await run({ throwOnFailure: false, settle: { ms: 20 } });
console.log("UNSETTLED=" + report.unsettled + " FAILED=" + report.failed);
`);
    assert.ok(clean.stdout.includes("UNSETTLED=0"), clean.stdout + clean.stderr);
    assert.ok(clean.stdout.includes("FAILED=0"), clean.stdout + clean.stderr);
});

test("audit 1C test runner ignores Promise.prototype.then, constructor, and Promise.resolve together", () => {
    const result = expectChildOk(`
import test, { run } from "vael:test";
const capturedThen = Function.prototype.call.bind(Promise.prototype.then);
const originalThen = Promise.prototype.then;
const originalResolve = Promise.resolve;
const originalConstructor = Object.getOwnPropertyDescriptor(Promise.prototype, "constructor");
Promise.prototype.then = function () { throw new Error("hijacked then"); };
Object.defineProperty(Promise.prototype, "constructor", {
  configurable: true,
  get() { return function Hijack() {}; },
});
Promise.resolve = function () { throw new Error("hijacked resolve"); };
test("still passes", async () => {});
const pending = run({ throwOnFailure: false, settle: false });
const done = capturedThen(pending, (report) => {
  console.log("PASSED=" + report.passed + " FAILED=" + report.failed);
});
Promise.prototype.then = originalThen;
Promise.resolve = originalResolve;
if (originalConstructor) Object.defineProperty(Promise.prototype, "constructor", originalConstructor);
await done;
`);
    assert.ok(result.stdout.includes("PASSED=1"), result.stdout + result.stderr);
    assert.ok(result.stdout.includes("FAILED=0"), result.stdout + result.stderr);
});

test("audit 1C console includes numeric own keys and does not walk a proxy prototype", () => {
    const result = expectChildOk(`
import "vael:console";
console.log({ 0: "value", a: 1 });
const poisoned = Object.setPrototypeOf({}, new Proxy({}, {
  getPrototypeOf() { throw new Error("trap"); },
}));
console.log(poisoned);
console.log("PROXY_OK");
`);
    assert.ok(result.stdout.includes("0: 'value'"), result.stdout + result.stderr);
    assert.ok(result.stdout.includes("a: 1"), result.stdout + result.stderr);
    assert.ok(result.stdout.includes("PROXY_OK"), result.stdout + result.stderr);
    assert.ok(!result.stderr.includes("trap"), result.stderr);
});

test("audit 1C falsy throws fail the test", () => {
    const result = expectChildOk(`
import test, { run } from "vael:test";
test("zero", () => { throw 0; });
test("empty", () => { throw ""; });
test("undef", () => { throw undefined; });
const report = await run({ throwOnFailure: false, settle: false });
console.log("FAILED=" + report.failed + " PASSED=" + report.passed);
`);
    assert.ok(result.stdout.includes("FAILED=3"), result.stdout + result.stderr);
    assert.ok(result.stdout.includes("PASSED=0"), result.stdout + result.stderr);
});

test("audit 1C equal-count timer replacement is unsettled", () => {
    const result = expectChildOk(`
import test, { run } from "vael:test";
let timerA;
test("opt out", () => { timerA = setTimeout(() => {}, 1000); }, { settle: false });
test("replace", () => {
  clearTimeout(timerA);
  setTimeout(() => {}, 1000);
});
const report = await run({ throwOnFailure: false, settle: { ms: 20 } });
console.log("UNSETTLED=" + report.unsettled);
`);
    assert.ok(result.stdout.includes("UNSETTLED=1"), result.stdout + result.stderr);
});

test("audit 1C dotenv preserves caller RangeError and snapshots expand options", () => {
    const key = "VAEL_DOTENV_CALLER_RANGE_" + process.pid;
    cleanupEnv([key]);
    let reads = 0;
    const commands = {
        enabled: false,
        get allowed() {
            reads += 1;
            return ["echo"];
        },
    };
    assert.throws(() => expand({ A: "x" }, { commands }), TypeError);
    assert.strictEquals(reads, 0);
    const caller = assert.throws(
        () =>
            expand(
                { A: "${B}" },
                {
                    get() {
                        throw new RangeError("caller range");
                    },
                },
            ),
        RangeError,
    );
    assert.strictEquals(caller.message, "caller range");
    assert.notStrictEquals(caller.code, "VAEL_DOTENV_LIMIT");
    const forged = Object.assign(new RangeError("x"), { code: "VAEL_ENV_EXPAND_LIMIT" });
    const spoofed = assert.throws(
        () =>
            expand({ A: "${B}" }, {
                get() {
                    throw forged;
                },
            }),
        RangeError,
    );
    assert.strictEquals(spoofed, forged);
    assert.strictEquals(spoofed.message, "x");
    assert.strictEquals(spoofed.code, "VAEL_ENV_EXPAND_LIMIT");
    assert.notStrictEquals(spoofed.code, "VAEL_DOTENV_LIMIT");
    cleanupEnv([key]);
});

test("audit 1C split surrogate pairs count as 4 UTF-8 bytes", () => {
    assert.strictEquals(
        env.expand("${A}${B}", {
            byteBudget: 4,
            get(key) {
                if (key === "A") return "\uD800";
                if (key === "B") return "\uDC00";
                return undefined;
            },
        }),
        "\uD800\uDC00",
    );
    assert.throws(
        () =>
            env.expand("${A}${B}", {
                byteBudget: 3,
                get(key) {
                    if (key === "A") return "\uD800";
                    if (key === "B") return "\uDC00";
                    return undefined;
                },
            }),
        RangeError,
    );
});

test("audit 1C nested split surrogate pair fits a 4-byte budget", async () => {
    const high = "\uD800";
    const low = "\uDC00";
    const pair = high + low;
    const get = (key) => {
        if (key === "A") return high;
        if (key === "B") return low;
        return undefined;
    };
    // The high half is parent output; the low half is the first chunk of a
    // nested operand. A literal surrogate in the template cannot cross the
    // host parser, so both halves come from options.get.
    const adjacent = "${A}${UNSET:-${B}}";
    const deeper = "${A}${UNSET:-${MISSING:-${B}}}";
    assert.strictEquals(env.expand(adjacent, { byteBudget: 4, get }), pair);
    assert.strictEquals(env.expand(deeper, { byteBudget: 4, get }), pair);
    assert.strictEquals(await env.expandAsync(adjacent, { byteBudget: 4, get }), pair);
    assert.strictEquals(await env.expandAsync(deeper, { byteBudget: 4, get }), pair);
    const syncOver = assert.throws(() => env.expand(adjacent, { byteBudget: 3, get }), RangeError);
    assert.strictEquals(syncOver.code, "VAEL_ENV_EXPAND_LIMIT");
    const asyncOver = await assert.rejects(
        () => env.expandAsync(deeper, { byteBudget: 3, get }),
        RangeError,
    );
    assert.strictEquals(asyncOver.code, "VAEL_ENV_EXPAND_LIMIT");
});

test("audit 1C env.expand enforces a UTF-8 byte budget before assignment", async () => {
    let setCalls = 0;
    const limited = assert.throws(
        () =>
            env.expand("${FRESH_BUDGET:=hello}", {
                byteBudget: 1,
                get() {
                    return undefined;
                },
                set() {
                    setCalls += 1;
                },
            }),
        RangeError,
    );
    assert.strictEquals(limited.code, "VAEL_ENV_EXPAND_LIMIT");
    assert.strictEquals(setCalls, 0);
    assert.strictEquals(env.expand("\uD800\uDC00", { byteBudget: 4 }), "\uD800\uDC00");
    const surrogate = assert.throws(() => env.expand("\uD800\uDC00", { byteBudget: 3 }), RangeError);
    assert.strictEquals(surrogate.code, "VAEL_ENV_EXPAND_LIMIT");
    const asyncLimited = await assert.rejects(
        () => env.expandAsync("hello", { byteBudget: 1 }),
        RangeError,
    );
    assert.strictEquals(asyncLimited.code, "VAEL_ENV_EXPAND_LIMIT");
    assert.throws(() => env.expand("a", { byteBudget: -1 }), RangeError);
    assert.throws(() => env.expand("a", { byteBudget: 1.5 }), RangeError);
});
