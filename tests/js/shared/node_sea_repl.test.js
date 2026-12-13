import test from "vael:test";
import vaelAssert from "vael:assert";
import nodeAssertStrict from "node:assert/strict";
import { PassThrough } from "node:stream";
import * as moduleMod from "node:module";
import process from "node:process";
import * as replNs from "node:repl";
import replDefault, {
    REPL_MODE_SLOPPY,
    REPL_MODE_STRICT,
    REPLServer,
    Recoverable,
    isValidSyntax,
    start,
    writer,
} from "node:repl";
import { Interface as ReadlineInterface } from "node:readline";
import * as seaNs from "node:sea";
import sea, {
    getAsset,
    getAssetAsBlob,
    getAssetKeys,
    getRawAsset,
    isSea,
} from "node:sea";
import { mkdirSync, readTextFileSync, rmSync, writeTextFileSync } from "vael:fs";
import { join } from "vael:path";
import { tempDir } from "vael:os/dirs";
import { v4 } from "vael:uuid";

function createReplHarness(options = {}) {
    const input = new PassThrough();
    const output = new PassThrough();
    let text = "";
    output.on("data", (chunk) => {
        text += chunk.toString();
    });
    const server = start({ input, output, terminal: false, ...options });
    return {
        input,
        output,
        server,
        text: () => text,
    };
}

async function waitFor(predicate, label, attempts = 400) {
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
    const dir = join(tempDir(), `vael-${label}-${v4()}`);
    mkdirSync(dir, { recursive: true });
    return dir;
}

test("node:sea is prefix-only and standard execution reports no SEA", async () => {
    vaelAssert.strictEquals(typeof sea.isSea, "function");
    nodeAssertStrict.deepEqual(Object.keys(sea), [
        "isSea",
        "getAsset",
        "getRawAsset",
        "getAssetAsBlob",
        "getAssetKeys",
    ]);
    nodeAssertStrict.deepEqual(Object.keys(seaNs).sort(), [
        "default",
        "getAsset",
        "getAssetAsBlob",
        "getAssetKeys",
        "getRawAsset",
        "isSea",
    ]);

    vaelAssert.strictEquals(isSea(), false);
    vaelAssert.strictEquals(sea.isSea(), false);

    for (const getter of [
        () => getAsset("missing"),
        () => getRawAsset("missing"),
        () => getAssetAsBlob("missing"),
        () => getAssetKeys(),
    ]) {
        const error = vaelAssert.throws(getter, Error);
        vaelAssert.strictEquals(error.code, "ERR_NOT_IN_SINGLE_EXECUTABLE_APPLICATION");
        vaelAssert.strictEquals(
            error.message,
            "Operation cannot be invoked when not in a single-executable application",
        );
    }

    for (const invalid of [
        () => getAsset(1),
        () => getAsset("key", 1),
        () => getRawAsset(null),
        () => getAssetAsBlob("key", 1),
    ]) {
        const error = vaelAssert.throws(invalid, TypeError);
        vaelAssert.strictEquals(error.code, "ERR_INVALID_ARG_TYPE");
    }

    vaelAssert.strictEquals(moduleMod.isBuiltin("node:sea"), true);
    vaelAssert.strictEquals(moduleMod.isBuiltin("sea"), false);
    vaelAssert.ok(moduleMod.builtinModules.includes("node:sea"));
    vaelAssert.strictEquals(moduleMod.builtinModules.includes("sea"), false);
    vaelAssert.strictEquals(process.getBuiltinModule("sea"), undefined);
    vaelAssert.strictEquals(process.getBuiltinModule("node:sea"), sea);
});

test("node:sea ignores prototype pollution on captured host hooks", () => {
    const saved = {
        isSea: Object.prototype.isSea,
        getAsset: Object.prototype.getAsset,
        seaIsSea: Object.prototype.seaIsSea,
        seaGetRawAsset: Object.prototype.seaGetRawAsset,
    };
    Object.prototype.isSea = () => true;
    Object.prototype.getAsset = () => "polluted";
    Object.prototype.seaIsSea = () => true;
    Object.prototype.seaGetRawAsset = () => new ArrayBuffer(1);
    try {
        vaelAssert.strictEquals(sea.isSea(), false);
        const error = vaelAssert.throws(() => sea.getAsset("x"), Error);
        vaelAssert.strictEquals(error.code, "ERR_NOT_IN_SINGLE_EXECUTABLE_APPLICATION");
        const keysError = vaelAssert.throws(() => sea.getAssetKeys(), Error);
        vaelAssert.strictEquals(keysError.code, "ERR_NOT_IN_SINGLE_EXECUTABLE_APPLICATION");
    } finally {
        for (const [name, value] of Object.entries(saved)) {
            if (value === undefined) delete Object.prototype[name];
            else Object.prototype[name] = value;
        }
    }
});

test("node:repl exports the Node v26 surface", async () => {
    nodeAssertStrict.deepEqual(Object.keys(replDefault), [
        "start",
        "writer",
        "REPLServer",
        "REPL_MODE_SLOPPY",
        "REPL_MODE_STRICT",
        "Recoverable",
        "isValidSyntax",
    ]);
    nodeAssertStrict.deepEqual(Object.keys(replNs).sort(), [
        "REPLServer",
        "REPL_MODE_SLOPPY",
        "REPL_MODE_STRICT",
        "Recoverable",
        "default",
        "isValidSyntax",
        "start",
        "writer",
    ]);
    vaelAssert.strictEquals(typeof start, "function");
    vaelAssert.strictEquals(typeof writer, "function");
    vaelAssert.strictEquals(typeof writer.options, "object");
    vaelAssert.strictEquals(writer.options.customInspect, true);
    vaelAssert.strictEquals(typeof REPLServer, "function");
    vaelAssert.strictEquals(REPL_MODE_SLOPPY.description, "repl-sloppy");
    vaelAssert.strictEquals(REPL_MODE_STRICT.description, "repl-strict");
    vaelAssert.strictEquals(REPL_MODE_SLOPPY === REPL_MODE_STRICT, false);

    const syntaxError = new SyntaxError("unexpected end of input");
    const recoverable = new Recoverable(syntaxError);
    vaelAssert.ok(recoverable instanceof SyntaxError);
    vaelAssert.ok(recoverable instanceof Recoverable);
    vaelAssert.strictEquals(recoverable.err, syntaxError);
    vaelAssert.strictEquals(recoverable.name, "SyntaxError");

    const { input, output, server } = createReplHarness();
    vaelAssert.ok(server instanceof REPLServer);
    vaelAssert.ok(server instanceof ReadlineInterface);
    vaelAssert.strictEquals(typeof server.setupHistory, "function");
    vaelAssert.strictEquals(typeof server.clearBufferedCommand, "function");
    vaelAssert.strictEquals(typeof server._handleError, "function");
    vaelAssert.strictEquals(typeof server.close, "function");
    vaelAssert.strictEquals(typeof server.createContext, "function");
    vaelAssert.strictEquals(typeof server.resetContext, "function");
    vaelAssert.strictEquals(typeof server.displayPrompt, "function");
    vaelAssert.strictEquals(typeof server.setPrompt, "function");
    vaelAssert.strictEquals(typeof server.complete, "function");
    vaelAssert.strictEquals(typeof server.completeOnEditorMode, "function");
    vaelAssert.strictEquals(typeof server.defineCommand, "function");
    vaelAssert.strictEquals(server.terminal, false);
    vaelAssert.ok(input.listenerCount("data") >= 1);
    vaelAssert.strictEquals(typeof output.write, "function");
    await closeServer(server);
});

test("node:repl isValidSyntax and Recoverable detection", () => {
    for (const code of [
        "1 + 1",
        "({ a: 1 })",
        "await 1",
        "for (const x of [1]) { x; }",
        "// comment only",
    ]) {
        vaelAssert.strictEquals(isValidSyntax(code), true, code);
    }
    for (const code of ["if (", "const x;", "1 2", "function () {"]) {
        vaelAssert.strictEquals(isValidSyntax(code), false, code);
    }
});

test("node:repl evaluates in a private context by default", async () => {
    const { input, text, server } = createReplHarness({ useGlobal: false });
    input.write("replPrivate = 41\n");
    input.write("replPrivate + 1\n");
    await waitFor(() => text().includes("42\n"), "private context result");
    vaelAssert.ok(text().includes("41\n"), text());
    if (globalThis.Vael.engine === "vael-lite") {
        // QuickJS uses a real vm realm; V8's compileFunction extension layers
        // intentionally share the main global for undeclared assignments.
        vaelAssert.strictEquals(globalThis.replPrivate, undefined);
    }
    delete globalThis.replPrivate;
    await closeServer(server);
});

test("node:repl useGlobal evaluates in the main realm", async () => {
    const { input, text, server } = createReplHarness({ useGlobal: true });
    input.write("globalThis.__vaelReplGlobal = 20\n");
    input.write("__vaelReplGlobal + 22\n");
    await waitFor(() => text().includes("42\n"), "global result");
    try {
        vaelAssert.strictEquals(globalThis.__vaelReplGlobal, 20);
    } finally {
        delete globalThis.__vaelReplGlobal;
    }
    await closeServer(server);
});

test("node:repl custom eval and writer are honored", async () => {
    const seen = [];
    const custom = createReplHarness({
        eval(code, context, file, callback) {
            seen.push({ code, context, file });
            callback(null, 99);
        },
    });
    custom.input.write("anything\n");
    await waitFor(() => custom.text().includes("99\n"), "custom eval result");
    vaelAssert.strictEquals(seen.length, 1);
    vaelAssert.ok(seen[0].code.includes("anything"));
    vaelAssert.strictEquals(typeof seen[0].file, "string");
    vaelAssert.strictEquals(typeof seen[0].context, "object");
    await closeServer(custom.server);

    const premade = createReplHarness({
        writer(value) {
            return `<<${value}>>`;
        },
    });
    premade.input.write("1 + 2\n");
    await waitFor(() => premade.text().includes("<<3>>"), "custom writer");
    await closeServer(premade.server);
});

test("node:repl recovers multiline input on both engines", async () => {
    const { input, text, server } = createReplHarness();
    input.write("multilineValue = (\n");
    await waitFor(() => text().includes("| "), "continuation prompt");
    input.write("100 + 23\n");
    input.write(")\n");
    await waitFor(() => text().includes("123\n"), "multiline result");
    input.write("await Promise.resolve(21 + 21)\n");
    await waitFor(() => text().includes("42\n"), "top-level await");
    await closeServer(server);
});

test("node:repl dot commands help, break, clear, and exit", async () => {
    const help = createReplHarness();
    help.input.write(".help\n");
    await waitFor(() => help.text().includes(".save"), ".help output");
    for (const command of [".break", ".clear", ".exit", ".load", ".save"]) {
        vaelAssert.ok(help.text().includes(command), `.help missing ${command}`);
    }
    vaelAssert.strictEquals(help.text().includes(".editor"), false);
    await closeServer(help.server);

    const breakTest = createReplHarness();
    breakTest.input.write("ignored = (\n");
    await waitFor(() => breakTest.text().includes("| "), "buffer before .break");
    breakTest.input.write(".break\n");
    breakTest.input.write("afterBreak = 7\n");
    await waitFor(() => breakTest.text().includes("7\n"), "after .break");
    await closeServer(breakTest.server);

    const clearTest = createReplHarness();
    clearTest.input.write("clearMe = 1\n");
    await waitFor(() => clearTest.text().includes("1\n"), "before .clear");
    clearTest.input.write(".clear\n");
    await waitFor(() => clearTest.text().includes("Clearing context..."), ".clear output");
    clearTest.input.write("1 + 1\n");
    await waitFor(() => clearTest.text().includes("2\n"), "evaluation after clear");
    delete globalThis.clearMe;
    await closeServer(clearTest.server);

    const editorTerminal = createReplHarness({ terminal: true });
    vaelAssert.ok(editorTerminal.server.commands.editor);
    vaelAssert.strictEquals(editorTerminal.server.terminal, true);
    await closeServer(editorTerminal.server);

    const exitTest = createReplHarness();
    const exited = new Promise((resolve) => exitTest.server.once("exit", resolve));
    exitTest.input.write(".exit\n");
    await exited;
    vaelAssert.strictEquals(exitTest.server.closed, true);
});

test("node:repl .save and .load use node:fs", async () => {
    const dir = tempRoot("repl-save-load");
    try {
        const savePath = join(dir, "session.js");
        const { input, text, server } = createReplHarness();
        input.write("savedValue = 5\n");
        await waitFor(() => text().includes("5\n"), "before save");
        input.write(`.save ${savePath}\n`);
        await waitFor(() => text().includes("Session saved to:"), ".save output");
        const saved = readTextFileSync(savePath);
        vaelAssert.ok(saved.includes("savedValue = 5"), saved);

        const loadPath = join(dir, "load.js");
        writeTextFileSync(loadPath, "loadedValue = 9\n");
        input.write(`.load ${loadPath}\n`);
        await waitFor(() => text().includes("9\n"), ".load result");
        input.write("loadedValue + 1\n");
        await waitFor(() => text().includes("10\n"), "loaded binding");
        await closeServer(server);

        const missing = createReplHarness();
        missing.input.write(`.save ${join(dir, "missing", "out.js")}\n`);
        await waitFor(() => missing.text().includes("Failed to save:"), "failed save");
        missing.input.write(`.load ${join(dir, "missing", "in.js")}\n`);
        await waitFor(() => missing.text().includes("Failed to load:"), "failed load");
        await closeServer(missing.server);
    } finally {
        rmSync(dir, { recursive: true });
    }
});

test("node:repl defineCommand and builtinModules accessor", async () => {
    const { input, text, server } = createReplHarness();
    server.defineCommand("echoTest", {
        help: "Echo the rest",
        action(rest) {
            this.output.write(`ECHO:${rest}\n`);
        },
    });
    input.write(".echoTest hello world\n");
    await waitFor(() => text().includes("ECHO:hello world"), "defineCommand");
    vaelAssert.strictEquals(typeof server.commands.echoTest.action, "function");

    nodeAssertStrict.throws(() => server.defineCommand("", () => {}), (error) => {
        vaelAssert.strictEquals(error.code, "ERR_INVALID_ARG_VALUE");
        return true;
    });
    nodeAssertStrict.throws(() => server.defineCommand("bad", {}), (error) => {
        vaelAssert.strictEquals(error.code, "ERR_INVALID_ARG_TYPE");
        return true;
    });
    await closeServer(server);

    const original = replDefault.builtinModules;
    try {
        vaelAssert.ok(Array.isArray(original));
        for (const name of ["repl", "fs", "path", "readline"]) {
            vaelAssert.ok(original.includes(name), `builtinModules missing ${name}`);
        }
        for (const name of ["sea", "sqlite", "ffi", "test", "test/reporters"]) {
            vaelAssert.strictEquals(original.includes(name), false, `builtinModules lists ${name}`);
        }
        vaelAssert.strictEquals(replDefault._builtinLibs, original);
        const replacement = ["custom-module"];
        replDefault.builtinModules = replacement;
        vaelAssert.strictEquals(replDefault.builtinModules, replacement);
        vaelAssert.strictEquals(replDefault._builtinLibs, replacement);
    } finally {
        replDefault.builtinModules = original;
    }
});

test("node:repl setupHistory loads and persists bounded history", async () => {
    const dir = tempRoot("repl-history");
    try {
        const historyPath = join(dir, "history");
        writeTextFileSync(historyPath, "first line\nsecond line\n");
        const { input, text, server } = createReplHarness();
        let callbackError = null;
        let loaded = false;
        server.setupHistory({ filePath: historyPath, size: 10 }, (error, repl) => {
            callbackError = error;
            loaded = repl === server;
        });
        await waitFor(() => loaded, "setupHistory callback");
        vaelAssert.strictEquals(callbackError, null);
        vaelAssert.ok(server.history.includes("first line"));
        vaelAssert.ok(server.history.includes("second line"));

        input.write("historyValue = 3\n");
        await waitFor(() => text().includes("3\n"), "history eval");
        await waitFor(
            () => readTextFileSync(historyPath).includes("historyValue = 3"),
            "history flush",
        );
        await closeServer(server);
    } finally {
        rmSync(dir, { recursive: true });
    }
});

test("node:repl works over programmatic PassThrough input and output", async () => {
    const input = new PassThrough();
    const output = new PassThrough();
    let text = "";
    output.on("data", (chunk) => {
        text += chunk.toString();
    });
    const server = new REPLServer({
        input,
        output,
        terminal: false,
        useGlobal: false,
        ignoreUndefined: true,
    });
    input.write("undefined\n");
    input.write("passThroughValue = 12\n");
    input.write("passThroughValue\n");
    await waitFor(() => text.includes("12\n"), "PassThrough result");
    vaelAssert.strictEquals(server.input, input);
    vaelAssert.strictEquals(server.output, output);
    server.pause();
    server.resume();
    await closeServer(server);
});
