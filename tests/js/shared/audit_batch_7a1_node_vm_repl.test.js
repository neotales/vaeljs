// Audit Batch 7A-1 regression tests: node:vm (NVM-01..13) and
// node:repl (NREPL-01..35) on both engines (vjs = V8, vjs-lite = QuickJS).
// Engine-specific expectations branch on whether vm.createContext works
// (QuickJS realms) or throws ERR_NOT_IMPLEMENTED (V8 main-realm only).
import test from "vael:test";
import vaelAssert from "vael:assert";
import nodeAssertStrict from "node:assert/strict";
import { PassThrough } from "node:stream";
import { spawn } from "node:child_process";
import * as fsSync from "node:fs";
import process from "node:process";
import vm from "node:vm";
import { EventEmitter } from "node:events";
import { createInterface } from "node:readline";
import {
    REPLServer,
    REPL_MODE_STRICT,
    isValidSyntax,
    start,
    writer,
} from "node:repl";
import { mkdirSync, readTextFileSync, rmSync, symlinkSync, writeTextFileSync } from "vael:fs";
import { join } from "vael:path";
import { tempDir } from "vael:os/dirs";
import { v4 } from "vael:uuid";

const isLite = globalThis.Vael && globalThis.Vael.engine === "vael-lite";
const hasRealms = (() => {
    try {
        vm.createContext({});
        return true;
    } catch (error) {
        return error && error.code === "ERR_NOT_IMPLEMENTED" ? false : true;
    }
})();

function createReplHarness(options = {}) {
    const input = new PassThrough();
    const output = new PassThrough();
    let text = "";
    output.on("data", (chunk) => { text += chunk.toString(); });
    const server = start({ input, output, terminal: false, ...options });
    return { input, output, server, text: () => text };
}

async function waitFor(predicate, label, attempts = 600) {
    for (let attempt = 0; attempt < attempts; attempt++) {
        if (predicate()) return;
        await new Promise((resolve) => setTimeout(resolve, 5));
    }
    throw new Error(`timed out waiting for ${label}`);
}

async function closeServer(server) {
    if (server.closed) return;
    const exited = new Promise((resolve) => server.once("exit", resolve));
    server.close();
    await exited;
}

function tempRoot(label) {
    const dir = join(tempDir(), `vael-7a1-${label}-${v4()}`);
    mkdirSync(dir, { recursive: true });
    return dir;
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// ---------------------------------------------------------------------------
// node:vm
// ---------------------------------------------------------------------------

test("NVM-01/NVM-02 inherited data options are honored, accessors not invoked", () => {
    // Inherited timeout applies (would loop forever if dropped).
    nodeAssertStrict.throws(
        () => vm.runInThisContext("for (;;) {}", Object.create({ timeout: 30 })),
        { code: "ERR_SCRIPT_EXECUTION_TIMEOUT" },
    );
    // Inherited accessor is never invoked (existing codified behavior).
    vaelAssert.strictEquals(
        vm.runInThisContext("2", Object.create({ get timeout() { throw new Error("invoked"); } })),
        2,
    );
    // Inherited breakOnSigint is accepted and validated like own data.
    vaelAssert.strictEquals(vm.runInThisContext("2", Object.create({ breakOnSigint: true })), 2);
    nodeAssertStrict.throws(
        () => vm.runInThisContext("2", Object.create({ breakOnSigint: "x" })),
        { code: "ERR_INVALID_ARG_TYPE" },
    );
    // Inherited codeGeneration restriction is not silently bypassed.
    nodeAssertStrict.throws(
        () => vm.createContext({}, Object.create({ codeGeneration: { strings: false } })),
        { code: "ERR_NOT_IMPLEMENTED" },
    );
    nodeAssertStrict.throws(
        () => vm.createContext({}, Object.create({ microtaskMode: "afterEvaluate" })),
        { code: "ERR_NOT_IMPLEMENTED" },
    );
    if (hasRealms) {
        // Inherited parsingContext compiles in the guest realm, not main.
        const sandbox = vm.createContext({ inheritedX: 41 });
        const options = Object.create({ parsingContext: sandbox });
        const fn = vm.compileFunction("return [typeof process, inheritedX]", [], options);
        const [processType, inheritedValue] = fn();
        vaelAssert.strictEquals(processType, "undefined");
        vaelAssert.strictEquals(inheritedValue, 41);
    } else {
        nodeAssertStrict.throws(
            () => vm.compileFunction("return 1", [], { parsingContext: {} }),
            { code: "ERR_NOT_IMPLEMENTED" },
        );
    }
});

test("NVM-08 functions are rejected as objects; NVM-09 measureMemory exists", async () => {
    nodeAssertStrict.throws(() => vm.isContext(() => {}), { code: "ERR_INVALID_ARG_TYPE" });
    nodeAssertStrict.throws(() => vm.createContext(() => {}), { code: "ERR_INVALID_ARG_TYPE" });
    nodeAssertStrict.throws(() => new vm.Script("1", () => {}), { code: "ERR_INVALID_ARG_TYPE" });
    nodeAssertStrict.throws(() => vm.runInThisContext("1", () => {}), { code: "ERR_INVALID_ARG_TYPE" });
    nodeAssertStrict.throws(
        () => vm.compileFunction("return 1", [], { contextExtensions: [function () {}] }),
        { code: "ERR_INVALID_ARG_TYPE" },
    );
    vaelAssert.strictEquals(typeof vm.measureMemory, "function");
    await nodeAssertStrict.rejects(vm.measureMemory(), { code: "ERR_NOT_IMPLEMENTED" });
});

test("NVM-05 V8 guest-realm contract is honest; Lite realms isolate", () => {
    if (!hasRealms) {
        nodeAssertStrict.throws(() => vm.createContext({}), { code: "ERR_NOT_IMPLEMENTED" });
        nodeAssertStrict.throws(() => vm.runInContext("1", {}), { code: "ERR_NOT_IMPLEMENTED" });
        nodeAssertStrict.throws(() => vm.runInNewContext("1"), { code: "ERR_NOT_IMPLEMENTED" });
        vaelAssert.strictEquals(vm.isContext({}), false);
        vaelAssert.strictEquals(vm.runInThisContext("1 + 1"), 2);
        return;
    }
    const sandbox = vm.createContext({ guestN: 40 });
    vaelAssert.strictEquals(vm.isContext(sandbox), true);
    vaelAssert.strictEquals(vm.runInContext("guestN + 2", sandbox), 42);
    vaelAssert.strictEquals(vm.runInContext("typeof process", sandbox), "undefined");
    vaelAssert.strictEquals(vm.runInNewContext("guestN + 1", { guestN: 41 }), 42);
});

test("NVM-12 Lite contextName labels script origins", () => {
    if (!hasRealms) return;
    const sandbox = vm.createContext({}, { name: "mylabel" });
    let caught = null;
    try {
        vm.runInContext("throw new Error('labelled')", sandbox);
    } catch (error) {
        caught = error;
    }
    vaelAssert.ok(caught, "expected throw");
    vaelAssert.ok(String(caught.stack).includes("mylabel"),
        `expected realm label in stack: ${caught.stack}`);
});

test("NVM-03/NVM-11 watchdog stress leaves the runtime usable", () => {
    for (let i = 0; i < 30; i++) {
        try {
            vm.runInThisContext("1 + 1", { timeout: 1 });
        } catch (error) {
            vaelAssert.strictEquals(error.code, "ERR_SCRIPT_EXECUTION_TIMEOUT");
        }
        vaelAssert.strictEquals(vm.runInThisContext("1 + 1"), 2);
    }
    vaelAssert.strictEquals(vm.runInThisContext("2 + 2", { timeout: 1000 }), 4);
});

test("NVM-10 one-shot helpers execute exactly once", () => {
    globalThis.__vmOnceCount = 0;
    try {
        vaelAssert.strictEquals(vm.runInThisContext("globalThis.__vmOnceCount++"), 0);
        vaelAssert.strictEquals(globalThis.__vmOnceCount, 1);
        vaelAssert.strictEquals(vm.runInThisContext("globalThis.__vmOnceCount++"), 1);
        vaelAssert.strictEquals(globalThis.__vmOnceCount, 2);
    } finally {
        delete globalThis.__vmOnceCount;
    }
});

test("NVM-06 VM dynamic import stays confined; host/CJS import works", async () => {
    const blocked = { code: "ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING" };
    await nodeAssertStrict.rejects(
        vm.runInThisContext("eval(\"import('node:path')\")"), blocked);
    await nodeAssertStrict.rejects(
        vm.runInThisContext("Function(\"return import('node:path')\")")(), blocked);
    await nodeAssertStrict.rejects(
        vm.compileFunction("return import('node:path')")(), blocked);
    if (isLite) {
        // R2-C1: QuickJS names every eval/Function-created script
        // `<input>`, which the Lite loader now always denies. That
        // covers deferred escapes the old run-depth wrapper missed:
        // returned closures, microtasks, and every *Function
        // constructor reached through intrinsics.
        const closureFn = vm.runInThisContext("() => eval(\"import('node:path')\")");
        await nodeAssertStrict.rejects(closureFn(), blocked);
        await nodeAssertStrict.rejects(
            vm.runInThisContext("Promise.resolve().then(() => eval(\"import('node:path')\"))"),
            blocked);
        const asyncFn = vm.runInThisContext("(async function () {}).constructor");
        await nodeAssertStrict.rejects(asyncFn("return import('node:path')")(), blocked);
        const genFn = vm.runInThisContext("(function* () {}).constructor");
        await nodeAssertStrict.rejects((async () => {
            for await (const ignored of genFn("yield import('node:path')")()) { /* drain */ }
        })(), blocked);
        const foundCtor = vm.runInThisContext("Function.prototype.constructor");
        await nodeAssertStrict.rejects(foundCtor("return import('node:path')")(), blocked);
        // Host eval/Function on Lite are `<input>` scripts and are
        // denied too; legitimate Lite code carries module filenames.
        await nodeAssertStrict.rejects(eval("import('node:path')"), blocked);
        await nodeAssertStrict.rejects(
            new Function("return import('node:path')")(), blocked);
    } else {
        // Host eval / Function in the main realm may dynamically import.
        const viaEval = await eval("import('node:path')");
        vaelAssert.ok(typeof viaEval.join === "function");
        const viaFunction = await new Function("return import('node:path')")();
        vaelAssert.ok(typeof viaFunction.join === "function");
    }
    // CJS module-body dynamic import is covered by the Rust
    // local-CJS-root tests in both engines' node_vm suites (the JS
    // test runner intentionally rejects user createRequire).
});

test("R2-H2 compileFunction wrapper breakout throws SyntaxError with no side effects", () => {
    delete globalThis.__pwned7a1;
    let caught = null;
    try {
        vm.compileFunction("}); globalThis.__pwned7a1 = 1; (function(){");
    } catch (error) {
        caught = error;
    }
    vaelAssert.ok(caught instanceof SyntaxError, `expected SyntaxError, got ${caught}`);
    vaelAssert.strictEquals(globalThis.__pwned7a1, undefined);
    vaelAssert.strictEquals(vm.compileFunction("return x + 1", ["x"])(41), 42);
});

test("R3-H1 all compileFunction wrapper breakout forms throw SyntaxError with no side effects", () => {
    const bodies = [
        "} + (globalThis.__pwned = 1) && function(){",
        "} - (globalThis.__pwned = 1) || function(){",
        "}); (globalThis.__pwned = 1); (function(){",
        "}, (globalThis.__pwned = 1), (function(){",
    ];
    for (const body of bodies) {
        delete globalThis.__pwned;
        let caught = null;
        try {
            vm.compileFunction(body, ["x"]);
        } catch (error) {
            caught = error;
        }
        vaelAssert.ok(caught instanceof SyntaxError,
            `expected SyntaxError for ${JSON.stringify(body)}, got ${caught}`);
        vaelAssert.strictEquals(globalThis.__pwned, undefined,
            `breakout executed for ${JSON.stringify(body)}`);
    }
    delete globalThis.__pwned;
    // Valid complex bodies still compile and run cleanly.
    vaelAssert.strictEquals(vm.compileFunction("return \"}\";")(), "}");
    vaelAssert.strictEquals(vm.compileFunction("return `v${x}}`;", ["x"])(7), "v7}");
    vaelAssert.strictEquals(vm.compileFunction("return /\\}/.test('}');")(), true);
    vaelAssert.strictEquals(vm.compileFunction("// }\n/* } */ return 3;")(), 3);
    vaelAssert.strictEquals(vm.compileFunction("\"use strict\"; return x + 1;", ["x"])(41), 42);
    vaelAssert.strictEquals(
        vm.compileFunction("const f = (a) => a + x; return f(1);", ["x"])(41), 42);
    vaelAssert.strictEquals(vm.compileFunction("return () => x;", ["x"])(9)(), 9);
});

test("R2-M1 Object.prototype options pollution ignored; extension accessors not invoked", () => {
    Object.prototype.displayErrors = false;
    try {
        let caught = null;
        try {
            vm.runInThisContext("throw new Error('m1-probe')", {});
        } catch (error) {
            caught = error;
        }
        vaelAssert.ok(caught, "expected throw");
        vaelAssert.ok(caught.vmLocation !== undefined,
            "displayErrors inherited from Object.prototype must be ignored");
    } finally {
        delete Object.prototype.displayErrors;
    }
    let invoked = false;
    const extensions = [];
    Object.defineProperty(extensions, "0", {
        configurable: true,
        enumerable: true,
        get() { invoked = true; return {}; },
    });
    Object.defineProperty(extensions, "length", { value: 1 });
    nodeAssertStrict.throws(
        () => vm.compileFunction("return 1", [], { contextExtensions: extensions }),
        { code: "ERR_INVALID_ARG_TYPE" },
    );
    vaelAssert.strictEquals(invoked, false);
});

// ---------------------------------------------------------------------------
// node:repl
// ---------------------------------------------------------------------------

test("NREPL-01/NREPL-17 declarations persist and servers stay isolated", async () => {
    const a = createReplHarness({ useGlobal: false });
    const b = createReplHarness({ useGlobal: false });
    try {
        a.input.write("const declConst = 41\n");
        a.input.write("var declVar = 1\n");
        a.input.write("let declLet = 2\n");
        a.input.write("function declFn() { return 3; }\n");
        a.input.write("undeclaredA = 9\n");
        a.input.write("declConst + 1\n");
        a.input.write("declVar + declLet + declFn()\n");
        a.input.write("undeclaredA\n");
        await waitFor(() => a.text().includes("42\n"), "A const result");
        await waitFor(() => a.text().includes("6\n"), "A var/let/fn result");
        await waitFor(() => a.text().includes("> 9\n") || a.text().endsWith("9\n> "), "A undeclared result");
        if (!isLite) {
            // V8 epilogue stores declarations on the context object.
            vaelAssert.strictEquals(a.server.context.declConst, 41);
        }
        b.input.write("typeof declConst\n");
        b.input.write("typeof undeclaredA\n");
        await waitFor(() => (b.text().match(/undefined/g) || []).length >= 2, "B isolation");
        vaelAssert.strictEquals(globalThis.declConst, undefined);
        vaelAssert.strictEquals(globalThis.undeclaredA, undefined);
    } finally {
        delete globalThis.declConst;
        delete globalThis.undeclaredA;
        await closeServer(a.server);
        await closeServer(b.server);
    }
});

test("NREPL-18 top-level await declarations persist on both modes", async () => {
    for (const useGlobal of [false, true]) {
        const h = createReplHarness({ useGlobal });
        try {
            // TLA lines settle asynchronously; wait for each declaration
            // line's `undefined` result before submitting the next line
            // (rapid-fire lines would race the async evaluation, as in
            // Node's REPL where each turn is awaited).
            const undefinedCount = () => h.text().split("undefined\n").length - 1;
            h.input.write("let tlaLet = await Promise.resolve(5)\n");
            await waitFor(() => undefinedCount() >= 1, "first TLA declaration settled");
            h.input.write("var tlaVar = await Promise.resolve(6)\n");
            await waitFor(() => undefinedCount() >= 2, "second TLA declaration settled");
            h.input.write("const tlaConst = await Promise.resolve(7)\n");
            await waitFor(() => undefinedCount() >= 3, "third TLA declaration settled");
            h.input.write("tlaLet + tlaVar + tlaConst\n");
            await waitFor(() => h.text().includes("18\n"), `TLA sum useGlobal=${useGlobal}`);
        } finally {
            await closeServer(h.server);
        }
    }
});

test("NREPL-02 runtime SyntaxError containing await does not re-execute", async () => {
    const h = createReplHarness({ useGlobal: false });
    try {
        h.input.write("var dblCount = 0\n");
        h.input.write("dblCount += 1; throw new SyntaxError('await is here')\n");
        await waitFor(() => h.text().includes("Uncaught SyntaxError"), "runtime SyntaxError");
        h.input.write("dblCount\n");
        await waitFor(() => h.text().includes("> 1\n") || h.text().endsWith("1\n> "), "count is 1");
        vaelAssert.ok(!h.text().includes("> 2\n"), h.text());
    } finally {
        await closeServer(h.server);
    }
});

test("NREPL-22 object-literal runtime throw keeps the real error", async () => {
    const h = createReplHarness({ useGlobal: false });
    try {
        h.input.write("{a:1}.b.c\n");
        await waitFor(() => h.text().includes("Uncaught TypeError"), "TypeError preserved");
        vaelAssert.ok(!h.text().includes("Uncaught SyntaxError"), h.text());
    } finally {
        await closeServer(h.server);
    }
});

test("NREPL-20 hard syntax errors are not swallowed as recoverable", async () => {
    const h = createReplHarness({ useGlobal: false });
    try {
        h.input.write("if (\n");
        await waitFor(() => h.text().includes("| "), "continuation prompt");
        h.input.write("1 2\n");
        await waitFor(() => h.text().includes("Uncaught SyntaxError"), "hard error reported");
        h.input.write("1 + 1\n");
        await waitFor(() => h.text().includes("2\n"), "recovered after hard error");
    } finally {
        await closeServer(h.server);
    }
});

test("NREPL-03/NREPL-19/NREPL-35 error output is escaped, headed, frame-free", async () => {
    const h = createReplHarness({ useGlobal: false });
    try {
        vaelAssert.ok(!writer("A\x1b]52;c;ZWJj\x07B").includes("\x1b"),
            "writer must escape ESC");
        vaelAssert.ok(writer("A\x1b]52;c;ZWJj\x07B").includes("\\x1B"),
            writer("A\x1b]52;c;ZWJj\x07B"));
        h.input.write("throw new Error('boom')\n");
        await waitFor(() => h.text().includes("Uncaught Error: boom"), "error header");
        vaelAssert.ok(!h.text().includes("<anonymous>"), h.text());
        vaelAssert.ok(!h.text().includes("eval_script"), h.text());
        vaelAssert.ok(!h.text().includes("vael-vm:"), h.text());
    } finally {
        await closeServer(h.server);
    }
});

test("NREPL-25/NREPL-26 getters are not invoked and .err is not unwrapped", async () => {
    const h = createReplHarness({ useGlobal: false });
    try {
        h.input.write("var getterObj = { get boom() { throw new Error('x'); } };\n");
        h.input.write("getterObj\n");
        await waitFor(() => h.text().includes("[Getter]"), "getter placeholder");
        h.input.write("throw { err: 42 }\n");
        await waitFor(() => h.text().includes("Uncaught { err: 42 }"), "err object as value");
        h.input.write("throw { get err() { throw new Error('x'); } }\n");
        await waitFor(() => h.text().includes("Uncaught { err: [Getter] }"), "getter err as value");
        h.input.write("1 + 1\n");
        await waitFor(() => h.text().includes("2\n"), "prompt recovered");
    } finally {
        await closeServer(h.server);
    }
});

test("NREPL-34 throwing writer and invalid handleError surface visibly", async () => {
    const h = createReplHarness({
        useGlobal: false,
        writer(value) {
            if (value === 13) throw new Error("writer-boom");
            return String(value);
        },
    });
    try {
        h.input.write("13\n");
        await waitFor(() => h.text().includes("writer-boom"), "writer failure shown");
        vaelAssert.strictEquals(h.server.closed, false);
        h.server.write("1 + 1\n");
        await waitFor(() => h.text().includes("2\n"), "recovered after writer failure");
    } finally {
        await closeServer(h.server);
    }
    const bad = createReplHarness({
        useGlobal: false,
        handleError() { return "bogus"; },
    });
    try {
        bad.input.write("throw new Error('x')\n");
        await waitFor(
            () => bad.text().includes("ERR_INVALID_STATE")
                || bad.text().includes("External REPL error handler"),
            "invalid handler surfaced",
        );
    } finally {
        await closeServer(bad.server);
    }
});

test("NREPL-28/NREPL-29/NREPL-30/NREPL-31/NREPL-12 syntax, ctor, commands, completer", async () => {
    vaelAssert.strictEquals(isValidSyntax("await"), false);
    vaelAssert.strictEquals(isValidSyntax("await 1"), true);
    vaelAssert.strictEquals(isValidSyntax(), true);
    vaelAssert.strictEquals(isValidSyntax(123), true);
    vaelAssert.strictEquals(isValidSyntax("1 2"), false);
    nodeAssertStrict.throws(
        () => REPLServer({ terminal: false }),
        (error) => error instanceof TypeError && /cannot be invoked without 'new'/.test(error.message),
    );
    const h = createReplHarness({ useGlobal: false });
    try {
        h.server.defineCommand(".dotcmd", {
            action() { this.output.write("pongdot\n"); },
        });
        h.input.write("..dotcmd\n");
        await waitFor(() => h.text().includes("pongdot"), "leading-dot command");
        let emptyHits = null;
        h.server.complete("", (_err, result) => { emptyHits = result && result[0]; });
        vaelAssert.ok(Array.isArray(emptyHits) && emptyHits.length > 40,
            `empty completion should be broad, got ${emptyHits && emptyHits.length}`);
        vaelAssert.strictEquals(new Set(emptyHits).size, emptyHits.length);
        let conHits = null;
        h.server.complete("con", (_err, result) => { conHits = result && result[0]; });
        vaelAssert.ok(conHits.includes("console"), String(conHits));
    } finally {
        await closeServer(h.server);
    }
});

test("NREPL-33 close is synchronous; NREPL-32 history size validation", async () => {
    const dir = tempRoot("history-size");
    try {
        const h = createReplHarness({ useGlobal: false });
        nodeAssertStrict.throws(
            () => h.server.setupHistory({ filePath: join(dir, "h"), size: -1 }),
            (error) => error.code === "ERR_OUT_OF_RANGE" && /Received -1/.test(error.message),
        );
        let loaded = false;
        let loadError = "unset";
        h.server.setupHistory({ filePath: join(dir, "h"), size: 1e9 }, (error) => {
            loadError = error;
            loaded = true;
        });
        await waitFor(() => loaded, "huge size accepted");
        vaelAssert.strictEquals(loadError, null);
        const exited = new Promise((resolve) => h.server.once("exit", resolve));
        h.server.close();
        vaelAssert.strictEquals(h.server.closed, true);
        await exited;
    } finally {
        rmSync(dir, { recursive: true });
    }
});

test("NREPL-04/NREPL-05/NREPL-16 history fd, 0600 mode, streaming load", async () => {
    const dir = tempRoot("history-fd");
    try {
        // Streaming load: many empty lines, only first `size` kept.
        const scanPath = join(dir, "scan-history");
        writeTextFileSync(scanPath, "\n".repeat(20000) + "first1\nsecond1\nthird1\n");
        const scan = createReplHarness({ useGlobal: false });
        let scanLoaded = false;
        scan.server.setupHistory({ filePath: scanPath, size: 2 }, () => { scanLoaded = true; });
        await waitFor(() => scanLoaded, "scan load callback");
        vaelAssert.strictEquals(scan.server.history[0], "first1");
        vaelAssert.strictEquals(scan.server.history[1], "second1");
        await closeServer(scan.server);

        // Symlink planted after setup must not be followed (held fd).
        const victim = join(dir, "victim.txt");
        const historyPath = join(dir, "history");
        writeTextFileSync(victim, "victim-secret\n");
        writeTextFileSync(historyPath, "");
        const h = createReplHarness({ useGlobal: false });
        let loaded = false;
        h.server.setupHistory({ filePath: historyPath, size: 10 }, () => { loaded = true; });
        await waitFor(() => loaded, "history load callback");
        fsSync.rmSync(historyPath);
        let canSymlink = true;
        try {
            symlinkSync(victim, historyPath);
        } catch (_) {
            canSymlink = false;
        }
        h.input.write("symlinkFlush7a1 = 1\n");
        await sleep(150);
        await closeServer(h.server);
        if (canSymlink) {
            vaelAssert.strictEquals(readTextFileSync(victim), "victim-secret\n");
        }

        // Fresh history files are created 0600 on POSIX.
        if (process.platform !== "win32") {
            const modePath = join(dir, "mode-history");
            const m = createReplHarness({ useGlobal: false });
            let modeLoaded = false;
            m.server.setupHistory({ filePath: modePath, size: 10 }, () => { modeLoaded = true; });
            await waitFor(() => modeLoaded, "mode load callback");
            m.input.write("modeLine7a1 = 1\n");
            await waitFor(() => m.text().includes("1\n"), "mode line evaluated");
            await closeServer(m.server);
            const mode = fsSync.statSync(modePath).mode & 0o777;
            vaelAssert.strictEquals(mode, 0o600);
        }
    } finally {
        rmSync(dir, { recursive: true });
    }
});

test("NREPL-09 history flush is debounced, not per-line synchronous", async () => {
    const dir = tempRoot("history-perf");
    try {
        const historyPath = join(dir, "big-history");
        const fatLine = "€".repeat(60000);
        writeTextFileSync(historyPath, Array.from({ length: 40 }, () => fatLine).join("\n") + "\n");
        const h = createReplHarness({ useGlobal: false });
        let loaded = false;
        h.server.setupHistory({ filePath: historyPath, size: 100 }, () => { loaded = true; });
        await waitFor(() => loaded, "big history loaded");
        const started = Date.now();
        h.input.write("perfLine7a1 = 1\n");
        const elapsed = Date.now() - started;
        vaelAssert.ok(elapsed < 400, `line write blocked for ${elapsed}ms`);
        await waitFor(() => h.text().includes("1\n"), "perf line evaluated");
        await closeServer(h.server);
    } finally {
        rmSync(dir, { recursive: true });
    }
});

test("NREPL-06 over-long line does not abort the process or REPL", async () => {
    const h = createReplHarness({ useGlobal: false });
    try {
        h.input.write("x".repeat(1100000) + "\n");
        await waitFor(
            () => h.text().includes("exceeds") || h.text().includes("Uncaught"),
            "long line reported",
        );
        vaelAssert.strictEquals(h.server.closed, false);
        h.input.write(".break\n");
        h.input.write("1 + 1\n");
        await waitFor(() => h.text().includes("2\n"), "recovered after long line");
    } finally {
        await closeServer(h.server);
    }
});

test("NREPL-07 .load/.save policy: disabled and root-confined", async () => {
    const dir = tempRoot("filecmd-root");
    const outside = tempRoot("filecmd-outside");
    try {
        const payload = join(dir, "payload.js");
        writeTextFileSync(payload, "policyLoaded = 5;\n");
        const disabled = createReplHarness({ useGlobal: false, allowFileCommands: false });
        try {
            disabled.input.write(`.load ${payload}\n`);
            await waitFor(() => disabled.text().includes("Failed to load:"), "load disabled");
            const savePath = join(dir, "session.txt");
            disabled.input.write(`.save ${savePath}\n`);
            await waitFor(() => disabled.text().includes("Failed to save:"), "save disabled");
            vaelAssert.strictEquals(fsSync.existsSync(savePath), false);
        } finally {
            await closeServer(disabled.server);
        }
        const confined = createReplHarness({ useGlobal: false, fileCommandRoot: dir });
        try {
            confined.input.write(`.load ${payload}\n`);
            confined.input.write("policyLoaded\n");
            await waitFor(() => confined.text().includes("5\n"), "load inside root");
            const outsidePath = join(outside, "escaped.txt");
            confined.input.write(`.save ${outsidePath}\n`);
            await waitFor(() => confined.text().includes("Failed to save:"), "save outside root");
            vaelAssert.strictEquals(fsSync.existsSync(outsidePath), false);
        } finally {
            await closeServer(confined.server);
        }
    } finally {
        rmSync(dir, { recursive: true });
        rmSync(outside, { recursive: true });
    }
});

test("NREPL-23 .load at exactly the VM byte limit evaluates", async () => {
    const dir = tempRoot("load-boundary");
    try {
        const base = "boundaryValue7a1 = 41\n";
        const max = 1048576;
        const content = base + "//" + "x".repeat(max - base.length - 3) + "\n";
        vaelAssert.strictEquals(content.length, max);
        const payload = join(dir, "boundary.js");
        writeTextFileSync(payload, content);
        const h = createReplHarness({ useGlobal: false });
        try {
            h.input.write(`.load ${payload}\n`);
            h.input.write("boundaryValue7a1\n");
            await waitFor(() => h.text().includes("41\n"), "boundary value loaded");
        } finally {
            await closeServer(h.server);
        }
    } finally {
        rmSync(dir, { recursive: true });
    }
});

test("NREPL-24 terminal Ctrl+D/Ctrl+C and arrow history without newlines", async () => {
    const h = createReplHarness({ useGlobal: false, terminal: true });
    try {
        h.input.write(".editor\n");
        await waitFor(() => h.text().includes("Entering editor mode"), "editor entered");
        h.input.write("termValue7a1 = 21\n");
        h.input.write("\x04");
        await waitFor(() => h.text().includes("21\n"), "Ctrl+D finished editor");
        vaelAssert.strictEquals(h.server.closed, false);
        h.input.write("histVal7a1 = 7\n");
        await waitFor(() => h.text().includes("7\n"), "history line evaluated");
        h.input.write("\x1b[A");
        h.input.write("\n");
        await waitFor(
            () => h.text().split("7\n").length >= 3,
            "arrow-up recalled history line",
        );
        h.input.write(".editor\n");
        await waitFor(() => h.server.editorMode === true, "editor re-entered");
        h.input.write("\x03");
        await waitFor(() => h.server.editorMode === false, "Ctrl+C cancelled editor");
        h.input.write("1 + 1\n");
        await waitFor(() => h.text().includes("2\n"), "recovered after Ctrl+C");
    } finally {
        await closeServer(h.server);
    }
});

test("NREPL-27 writer options are honored", () => {
    const saved = { ...writer.options };
    try {
        writer.options = { ...saved, breakLength: 5, compact: false };
        const broken = writer({ a: 1, b: 2, c: 3 });
        vaelAssert.ok(broken.includes("\n"), `breakLength/compact: ${broken}`);
        writer.options = { ...saved, getters: true };
        const withGetter = writer({ get x() { return 3; } });
        vaelAssert.ok(withGetter.includes("[Getter: 3]"), withGetter);
        writer.options = { ...saved, colors: true };
        vaelAssert.ok(writer({ a: 1 }).includes("\x1b["), "colors applied");
        writer.options = { ...saved, numericSeparator: true };
        vaelAssert.ok(writer(1000).includes("1_000"), writer(1000));
    } finally {
        writer.options = saved;
    }
});

test("NREPL-10/NREPL-14 editor buffering is line-array based and byte-bounded", async () => {
    const h = createReplHarness({ useGlobal: false, terminal: true });
    try {
        h.input.write(".editor\n");
        await waitFor(() => h.server.editorMode === true, "editor entered");
        const started = Date.now();
        for (let i = 0; i < 40; i++) {
            h.input.write("y".repeat(100000) + "\n");
        }
        const elapsed = Date.now() - started;
        // Generous debug-VM budget: appends are line-array O(1) and
        // bracket counting is native indexOf, so anything near this
        // bound still indicates a quadratic regression, while slow
        // shared debug VMs must not flake.
        vaelAssert.ok(elapsed < 10000, `editor appends blocked for ${elapsed}ms`);
        // Push the .save buffer past its byte budget with more editor
        // lines, then cancel; retained lines must stay bounded.
        for (let i = 0; i < 6; i++) {
            h.input.write("z".repeat(900000) + "\n");
        }
        let total = 0;
        for (const line of h.server.lines) total += line.length;
        vaelAssert.ok(total <= 8 * 1024 * 1024, `lines retained ${total} chars`);
        h.input.write("\x03\n");
        await waitFor(() => h.server.editorMode === false, "editor cancelled");
    } finally {
        await closeServer(h.server);
    }
});

test("NREPL-21 breakEvalOnSigint interrupts a looping line (subprocess)", async () => {
    if (process.platform === "win32") {
        // Windows has no POSIX process.kill(pid, "SIGINT") delivery
        // to another process; assert construction + clean evaluation
        // with breakEvalOnSigint instead of the kill step.
        const h = createReplHarness({ useGlobal: false, breakEvalOnSigint: true });
        try {
            h.input.write("40 + 2\n");
            await waitFor(() => h.text().includes("42"), "win32 breakEvalOnSigint evaluation");
        } finally {
            await closeServer(h.server);
        }
        return;
    }
    const dir = tempRoot("repl-sigint");
    try {
        const childPath = join(dir, "child.mjs");
        writeTextFileSync(childPath, [
            'import process from "node:process";',
            'import { PassThrough } from "node:stream";',
            'import { start } from "node:repl";',
            "const input = new PassThrough();",
            "const output = new PassThrough();",
            "output.on('data', (d) => process.stdout.write(d));",
            "const server = start({ input, output, terminal: false, breakEvalOnSigint: true });",
            "console.log('ARMING');",
            "input.write('while (true) {}\\n');",
            "console.log('AFTER_LOOP');",
            "input.write('40 + 2\\n');",
            "process.exit(0);",
            "",
        ].join("\n"));
        const child = spawn(process.execPath, [childPath], {
            stdio: ["ignore", "pipe", "pipe"],
        });
        let out = "";
        let errText = "";
        child.stdout.on("data", (d) => { out += d; });
        child.stderr.on("data", (d) => { errText += d; });
        await waitFor(() => out.includes("ARMING"), "child armed", 2000);
        await sleep(200);
        // NOTE: child.kill("SIGINT") currently does not deliver SIGINT
        // in this runtime's child_process implementation (noted as a
        // separate module issue); process.kill delivers it reliably.
        process.kill(child.pid, "SIGINT");
        const code = await new Promise((resolve) => {
            const timer = setTimeout(() => {
                process.kill(child.pid, "SIGKILL");
                resolve(-1);
            }, 15000);
            child.once("exit", (exitCode) => {
                clearTimeout(timer);
                resolve(exitCode);
            });
        });
        vaelAssert.strictEquals(code, 0, `child exit ${code}\n${out}\n${errText}`);
        vaelAssert.ok(out.includes("interrupted by"), out + errText);
        vaelAssert.ok(out.includes("AFTER_LOOP"), out + errText);
        vaelAssert.ok(out.includes("42"), out + errText);
    } finally {
        rmSync(dir, { recursive: true });
    }
});

test("R2-H3/H4 .load/.save and history reject symlinks, enforce 0600, no stat oracle", async () => {
    const dir = tempRoot("r2-filecmd");
    const outside = tempRoot("r2-filecmd-out");
    try {
        let canSymlink = true;
        try {
            writeTextFileSync(join(outside, "secret.js"), "leakedVal7a1 = 99;\n");
            symlinkSync(outside, join(dir, "linkdir"));
            symlinkSync(join(outside, "newfile.txt"), join(dir, "dangling.txt"));
        } catch (_) {
            canSymlink = false;
        }
        if (canSymlink) {
            const h = createReplHarness({ useGlobal: false, fileCommandRoot: dir });
            try {
                // Dangling final symlink: O_NOFOLLOW/ancestor walk deny.
                h.input.write(`.save ${join(dir, "dangling.txt")}\n`);
                await waitFor(() => h.text().includes("Failed to save:"), "dangling save denied");
                vaelAssert.strictEquals(fsSync.existsSync(join(outside, "newfile.txt")), false);
                // Symlinked parent directory.
                h.input.write(`.load ${join(dir, "linkdir", "secret.js")}\n`);
                await waitFor(() => h.text().includes("Failed to load:"), "linkdir load denied");
                vaelAssert.strictEquals(globalThis.leakedVal7a1, undefined);
                // Double-missing subdir under the symlink must not
                // slip past the walk (symlink is met first).
                h.input.write(`.save ${join(dir, "linkdir", "sub", "deep.txt")}\n`);
                await waitFor(
                    () => (h.text().match(/Failed to save:/g) || []).length >= 2,
                    "double-missing save denied",
                );
                vaelAssert.strictEquals(fsSync.existsSync(join(outside, "sub", "deep.txt")), false);
            } finally {
                await closeServer(h.server);
            }
            // History file that is a symlink inside the root.
            const victim = join(dir, "hist-victim.txt");
            writeTextFileSync(victim, "victim-lines\n");
            symlinkSync(victim, join(dir, "hist-link"));
            const hh = createReplHarness({ useGlobal: false, fileCommandRoot: dir });
            let histErr = "unset";
            hh.server.setupHistory({ filePath: join(dir, "hist-link"), size: 10 }, (error) => { histErr = error; });
            await waitFor(() => histErr !== "unset", "history symlink callback");
            vaelAssert.ok(
                histErr && (histErr.code === "ERR_ACCESS_DENIED" || histErr.code === "ERR_INVALID_ARG_VALUE"),
                `history symlink error code ${histErr && histErr.code}`,
            );
            hh.input.write("histSymlinkLine7a1 = 1\n");
            await sleep(120);
            await closeServer(hh.server);
            vaelAssert.strictEquals(readTextFileSync(victim), "victim-lines\n");
        }
        // Pre-existing 0644 history file is forced to 0600 on Unix.
        if (process.platform !== "win32") {
            const modePath = join(dir, "hist-mode");
            writeTextFileSync(modePath, "oldline\n");
            fsSync.chmodSync(modePath, 0o644);
            const mh = createReplHarness({ useGlobal: false, fileCommandRoot: dir });
            let modeLoaded = "unset";
            mh.server.setupHistory({ filePath: modePath, size: 10 }, (error) => { modeLoaded = error; });
            await waitFor(() => modeLoaded !== "unset", "history mode callback");
            vaelAssert.strictEquals(modeLoaded, null);
            vaelAssert.strictEquals(fsSync.statSync(modePath).mode & 0o777, 0o600);
            vaelAssert.strictEquals(mh.server.history[0], "oldline");
            await closeServer(mh.server);
        }
        // Outside-root history: generic error, no path leak, no load.
        const outsideHist = join(outside, "outside-history");
        writeTextFileSync(outsideHist, "outside-secret-line\n");
        const oh = createReplHarness({ useGlobal: false, fileCommandRoot: dir });
        let outsideErr = "unset";
        oh.server.setupHistory({ filePath: outsideHist, size: 10 }, (error) => { outsideErr = error; });
        await waitFor(() => outsideErr !== "unset", "history outside callback");
        vaelAssert.strictEquals(outsideErr && outsideErr.code, "ERR_ACCESS_DENIED");
        vaelAssert.ok(!String(outsideErr.message).includes(outsideHist), "error must not leak the outside path");
        vaelAssert.strictEquals(oh.server.history.length, 0);
        oh.input.write("outsideHistLine7a1 = 1\n");
        await sleep(120);
        await closeServer(oh.server);
        vaelAssert.strictEquals(readTextFileSync(outsideHist), "outside-secret-line\n");
        delete globalThis.leakedVal7a1;
    } finally {
        rmSync(dir, { recursive: true });
        rmSync(outside, { recursive: true });
    }
});

test("R2-H6 readline raw editing: mid-chunk/split escapes, cursor insert, backspace, oversized discard", async () => {
    // Mid-chunk escape (16 KB of ordinary text then ArrowUp in one
    // chunk) must be handled in linear time, not prefix re-feeding.
    {
        const input = new PassThrough();
        const iface = createInterface({ input, output: new PassThrough(), terminal: true });
        const lines = [];
        iface.on("line", (line) => lines.push(line));
        input.write("arrowHistCmd\n");
        const started = Date.now();
        input.write("a".repeat(16384) + "\x1b[A");
        const elapsed = Date.now() - started;
        vaelAssert.ok(elapsed < 2000, `mid-chunk escape took ${elapsed}ms`);
        input.write("\n");
        await waitFor(() => lines.length >= 2, "arrow-up recall");
        vaelAssert.strictEquals(lines[1], "arrowHistCmd");
        iface.close();
    }
    // Escape sequence split across chunks.
    {
        const input = new PassThrough();
        const iface = createInterface({ input, output: new PassThrough(), terminal: true });
        const lines = [];
        iface.on("line", (line) => lines.push(line));
        input.write("splitHistCmd\n");
        input.write("zz\x1b");
        input.write("[A");
        input.write("\n");
        await waitFor(() => lines.length >= 2, "split escape recall");
        vaelAssert.strictEquals(lines[1], "splitHistCmd");
        iface.close();
    }
    // Cursor insertion and backspace on the raw path.
    {
        const input = new PassThrough();
        const iface = createInterface({ input, output: new PassThrough(), terminal: true });
        const lines = [];
        iface.on("line", (line) => lines.push(line));
        input.write("ac");
        input.write("\x1b[D");
        input.write("b");
        input.write("\n");
        input.write("abx");
        input.write("\x7f");
        input.write("\n");
        input.write("aby");
        input.write("\x08");
        input.write("\n");
        await waitFor(() => lines.length >= 3, "cursor/backspace lines");
        vaelAssert.strictEquals(JSON.stringify(lines), JSON.stringify(["abc", "ab", "ab"]));
        iface.close();
    }
    // Oversized line: explicit ERR_OUT_OF_RANGE, whole line
    // discarded, and the following line executes normally (the
    // truncated tail is never emitted as a program).
    {
        const fake = new EventEmitter();
        const iface = createInterface({ input: fake, output: new PassThrough(), terminal: false });
        const lines = [];
        const errs = [];
        iface.on("line", (line) => lines.push(line));
        iface.on("error", (error) => errs.push(error));
        fake.emit("data", "x".repeat(64 * 1024 * 1024 + 1));
        vaelAssert.strictEquals(errs.length, 1);
        vaelAssert.strictEquals(errs[0].code, "ERR_OUT_OF_RANGE");
        fake.emit("data", "\n");
        fake.emit("data", "okLine\n");
        vaelAssert.strictEquals(JSON.stringify(lines), JSON.stringify(["okLine"]));
        iface.close();
    }
});

test("R2-H7 poisoned Array/String/Number primordials do not affect repl internals", async () => {
    const dir = tempRoot("r2-poison");
    try {
        const historyPath = join(dir, "poison-history");
        const h = createReplHarness({ useGlobal: false });
        let loaded = false;
        h.server.setupHistory({ filePath: historyPath, size: 10 }, () => { loaded = true; });
        await waitFor(() => loaded, "poison history loaded");
        const origJoin = Array.prototype.join;
        const origSort = Array.prototype.sort;
        const origToUpperCase = String.prototype.toUpperCase;
        const origRepeat = String.prototype.repeat;
        const origNumberToString = Number.prototype.toString;
        try {
            Array.prototype.join = function () { throw new Error("join poisoned"); };
            Array.prototype.sort = function () { throw new Error("sort poisoned"); };
            String.prototype.toUpperCase = function () { throw new Error("upper poisoned"); };
            String.prototype.repeat = function () { throw new Error("repeat poisoned"); };
            Number.prototype.toString = function () { throw new Error("number poisoned"); };
            const rendered = writer("A\x01\x1bB");
            vaelAssert.ok(rendered.includes("\\x01") && rendered.includes("\\x1B"), rendered);
            let hits = null;
            h.server.complete("con", (_err, result) => { hits = result && result[0]; });
            vaelAssert.ok(hits && hits.includes("console"), "completer hits must include console");
            h.input.write("poisonLine7a1 = 7\n");
            await waitFor(() => h.text().includes("7\n"), "poison line evaluated");
        } finally {
            Array.prototype.join = origJoin;
            Array.prototype.sort = origSort;
            String.prototype.toUpperCase = origToUpperCase;
            String.prototype.repeat = origRepeat;
            Number.prototype.toString = origNumberToString;
        }
        await closeServer(h.server);
        vaelAssert.ok(readTextFileSync(historyPath).includes("poisonLine7a1 = 7"),
            "history flush must use the captured join intrinsic");
    } finally {
        rmSync(dir, { recursive: true });
    }
});

test("R2-M2 declaration filtering, strict TLA breakout, and 260 persisted bindings", async () => {
    // Destructuring defaults contribute no binding names.
    {
        const h = createReplHarness({ useGlobal: false });
        try {
            h.input.write("const [patA7a1 = new Date()] = []\n");
            h.input.write("typeof patA7a1\n");
            await waitFor(() => h.text().includes("'object'"), "pattern default typeof");
            vaelAssert.ok(!h.text().includes("Uncaught SyntaxError"), h.text());
            const marker = h.text().length;
            h.input.write("typeof Date\n");
            await waitFor(() => h.text().slice(marker).includes("'function'"), "Date intact");
        } finally {
            await closeServer(h.server);
        }
    }
    // `__proto__` is never persisted as a context binding.
    {
        const h = createReplHarness({ useGlobal: false });
        try {
            const protoBefore = Object.getPrototypeOf(h.server.context);
            h.input.write("var __proto__ = 123\n");
            h.input.write("1 + 1\n");
            await waitFor(() => h.text().includes("2\n"), "repl works after __proto__ line");
            vaelAssert.strictEquals(Object.getPrototypeOf(h.server.context), protoBefore);
        } finally {
            await closeServer(h.server);
        }
    }
    delete globalThis.breakoutSloppy7a1;
    delete globalThis.strictUndecl7a1;
    // Strict mode: plain undeclared assignment throws, and a TLA
    // comma/paren breakout cannot escape into sloppy code.
    {
        const h = createReplHarness({ useGlobal: false, replMode: REPL_MODE_STRICT });
        try {
            h.input.write("strictUndecl7a1 = 1\n");
            await waitFor(() => h.text().includes("Uncaught ReferenceError"), "strict undeclared");
            vaelAssert.strictEquals(globalThis.strictUndecl7a1, undefined);
            h.input.write("await 1); breakoutSloppy7a1 = 1; (async () => { return (await 1\n");
            await waitFor(
                () => (h.text().match(/Uncaught/g) || []).length >= 2,
                "strict TLA breakout reported",
            );
            await sleep(50);
            vaelAssert.strictEquals(globalThis.breakoutSloppy7a1, undefined);
        } finally {
            await closeServer(h.server);
        }
    }
    // Lexical closure identity: Lite realms keep true identity
    // (later reassignment is observed); V8's documented limitation
    // is the stale turn-local value (see repl.d.ts).
    {
        const h = createReplHarness({ useGlobal: false });
        try {
            h.input.write("let closX7a1 = 1\n");
            h.input.write("function closF7a1() { return closX7a1; }\n");
            h.input.write("closX7a1 = 2\n");
            h.input.write("closF7a1()\n");
            await waitFor(
                () => h.text().includes(isLite ? "> 2\n" : "> 1\n"),
                "closure identity",
            );
        } finally {
            await closeServer(h.server);
        }
    }
    // More than 255 persisted declarations remain usable (V8 falls
    // back to context-extension resolution instead of dropping them).
    {
        const h = createReplHarness({ useGlobal: false });
        try {
            let bulk = "";
            for (let i = 0; i < 260; i++) bulk += `var bulkV7a1_${i} = ${i}\n`;
            h.input.write(bulk);
            h.input.write("bulkV7a1_0 + bulkV7a1_259\n");
            await waitFor(() => h.text().includes("259\n"), "260th binding usable");
        } finally {
            await closeServer(h.server);
        }
    }
});

test("R2-M4/L1 control escaping in errors/help/filenames; completer honors allowBlockingCompletions", async () => {
    const dir = tempRoot("r2-escape");
    try {
        const h = createReplHarness({ useGlobal: false, allowBlockingCompletions: false });
        try {
            vaelAssert.strictEquals(h.server.allowBlockingCompletions, false);
            let hits = null;
            h.server.complete("con", (_err, result) => { hits = result && result[0]; });
            vaelAssert.ok(hits && hits.includes("console"), "completer hits must include console");
            h.input.write("throw new Error('a\\u202eb')\n");
            await waitFor(() => h.text().includes("Uncaught"), "unicode error");
            vaelAssert.ok(!h.text().includes("\u202e"), "raw U+202E must not reach the terminal");
            vaelAssert.ok(h.text().includes("\\u202E"), h.text());
            h.server.defineCommand("evilcmd7a1", {
                help: "bad\x1bhelp",
                action() { this.output.write("x\n"); },
            });
            const marker = h.text().length;
            h.input.write(".help\n");
            await waitFor(() => h.text().length > marker + 40, "help output");
            const helpOut = h.text().slice(marker);
            vaelAssert.ok(!helpOut.includes("\x1b"), "raw ESC must not reach help output");
            vaelAssert.ok(helpOut.includes("\\x1B"), helpOut);
            // U+202E is valid in filenames on POSIX and NTFS, so the
            // save succeeds on every platform; only its reporting
            // must escape the raw bidi control.
            const bidiSaveMarker = h.text().length;
            h.input.write(`.save ${join(dir, "bad\u202ename.txt")}\n`);
            await waitFor(() => h.text().slice(bidiSaveMarker).includes("Session saved to:"), "bidi save output");
            const bidiSaveOut = h.text().slice(bidiSaveMarker);
            vaelAssert.ok(!bidiSaveOut.includes("\u202e"), "raw U+202E must not reach save output");
            vaelAssert.ok(bidiSaveOut.includes("\\u202E"), bidiSaveOut);
            // \x1b (0x1B) is illegal in NTFS filenames (0x00..0x1F),
            // so on Windows the save fails instead of succeeding;
            // either path must escape the raw ESC in its reporting.
            const saveMarker = h.text().length;
            h.input.write(`.save ${join(dir, "bad\x1bname.txt")}\n`);
            if (process.platform === "win32") {
                await waitFor(() => h.text().slice(saveMarker).includes("Failed to save:"), "save output");
            } else {
                await waitFor(() => h.text().slice(saveMarker).includes("Session saved to:"), "save output");
            }
            const saveOut = h.text().slice(saveMarker);
            vaelAssert.ok(!saveOut.includes("\x1b"), "raw ESC must not reach save output");
            vaelAssert.ok(saveOut.includes("\\x1B"), saveOut);
        } finally {
            await closeServer(h.server);
        }
    } finally {
        rmSync(dir, { recursive: true });
    }
});

test("R4-1 editing keys during oversized-line discard cannot restore history", async () => {
    const fake = new EventEmitter();
    const iface = createInterface({ input: fake, output: new PassThrough(), terminal: true });
    const lines = [];
    const errs = [];
    iface.on("line", (line) => lines.push(line));
    iface.on("error", (error) => errs.push(error));
    try {
        fake.emit("data", "histR4Cmd\n");
        vaelAssert.strictEquals(JSON.stringify(lines), JSON.stringify(["histR4Cmd"]));
        // Oversized line, then Up-arrow, then the delimiter, then a
        // fresh line -- all in one chunk. The Up-arrow must be
        // ignored while discarding, and the delimiter must clear
        // editor state, so ONLY "1+1" is emitted next (never
        // "histR4Cmd1+1").
        fake.emit("data", "x".repeat(64 * 1024 * 1024 + 1) + "\x1b[A" + "\n" + "1+1\n");
        vaelAssert.strictEquals(errs.length, 1);
        vaelAssert.strictEquals(errs[0].code, "ERR_OUT_OF_RANGE");
        vaelAssert.strictEquals(
            JSON.stringify(lines),
            JSON.stringify(["histR4Cmd", "1+1"]),
        );
    } finally {
        iface.close();
    }
});

test("R4-2 terminal escape scan is linear (no quadratic suffix rescans)", async () => {
    const fake = new EventEmitter();
    const iface = createInterface({ input: fake, output: new PassThrough(), terminal: true });
    const lines = [];
    iface.on("line", (line) => lines.push(line));
    try {
        // Thousands of right-arrow sequences and no Ctrl+C/Ctrl+D:
        // cached next-occurrence positions keep this O(N) (budget
        // 3000ms for slow debug VMs); rescanning the suffix for
        // \x03/\x04 on every escape was quadratic.
        const chunk = "\x1b[C".repeat(10000);
        const started = Date.now();
        fake.emit("data", chunk);
        const elapsed = Date.now() - started;
        vaelAssert.ok(elapsed < 3000, `escape-heavy chunk took ${elapsed}ms`);
        fake.emit("data", "\n");
        vaelAssert.strictEquals(JSON.stringify(lines), JSON.stringify([""]));
        // Thousands of backspace bytes in one chunk and no line
        // terminators: cached terminator positions keep this O(N)
        // (budget 3000ms for slow debug VMs); rescanning the suffix
        // for \n/\r/\u2028/\u2029 on every backspace was quadratic.
        const backspaces = "\x7f".repeat(10000);
        const backspaceStarted = Date.now();
        fake.emit("data", backspaces);
        const backspaceElapsed = Date.now() - backspaceStarted;
        vaelAssert.ok(backspaceElapsed < 3000, `backspace-heavy chunk took ${backspaceElapsed}ms`);
        vaelAssert.strictEquals(JSON.stringify(lines), JSON.stringify([""]));
        fake.emit("data", "\n");
        vaelAssert.strictEquals(JSON.stringify(lines), JSON.stringify(["", ""]));
        // Thousands of newlines in one chunk: cached positions for
        // the absent \r/\u2028/\u2029/\x7f/\x08 stay -1, keeping this
        // O(N) (budget 3000ms for slow debug VMs) instead of
        // rescanning the suffix each line.
        const newlines = "\n".repeat(10000);
        const newlineStarted = Date.now();
        fake.emit("data", newlines);
        const newlineElapsed = Date.now() - newlineStarted;
        vaelAssert.ok(newlineElapsed < 3000, `newline-heavy chunk took ${newlineElapsed}ms`);
        vaelAssert.strictEquals(lines.length, 10002);
        vaelAssert.ok(lines.every((line) => line === ""));
    } finally {
        iface.close();
    }
});

// Kept last: exhausting the Lite realm budget must not starve earlier
// tests in this process.
test("NVM-07 Lite realm cap raised above the old lifetime 32", () => {
    if (!hasRealms) {
        nodeAssertStrict.throws(() => vm.createContext({}), { code: "ERR_NOT_IMPLEMENTED" });
        return;
    }
    const keeper = vm.createContext({ kept: 7 });
    let created = 0;
    let limitError = null;
    try {
        for (;;) {
            vm.createContext({});
            created++;
            if (created > 200) break;
        }
    } catch (error) {
        limitError = error;
    }
    vaelAssert.ok(created >= 60, `expected at least 60 further contexts, got ${created}`);
    vaelAssert.ok(limitError && limitError.code === "ERR_VM_CONTEXT_LIMIT",
        `expected ERR_VM_CONTEXT_LIMIT, got ${limitError && limitError.code}`);
    vaelAssert.strictEquals(vm.runInContext("kept", keeper), 7);
    vaelAssert.strictEquals(vm.createContext(keeper), keeper);
});
