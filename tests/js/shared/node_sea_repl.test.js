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
import { mkdirSync, readTextFileSync, rmSync, statSync, symlinkSync, writeTextFileSync } from "vael:fs";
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
    ]) {
        const error = vaelAssert.throws(invalid, TypeError);
        vaelAssert.strictEquals(error.code, "ERR_INVALID_ARG_TYPE");
    }

    // NSEA-07: the asset is resolved before `options` is converted, so a
    // non-SEA process reports ERR_NOT_IN_SINGLE_EXECUTABLE_APPLICATION
    // even for malformed options (matching Node), and null options are a
    // legal empty dictionary.
    for (const options of [1, null]) {
        const error = vaelAssert.throws(() => getAssetAsBlob("key", options), Error);
        vaelAssert.strictEquals(error.code, "ERR_NOT_IN_SINGLE_EXECUTABLE_APPLICATION");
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

test("node:repl setupHistory treats a missing file as empty history", async () => {
    const dir = tempRoot("repl-history-enoent");
    try {
        const historyPath = join(dir, "missing-history");
        const { input, text, server } = createReplHarness();
        let callbackError = "unset";
        let loaded = false;
        server.setupHistory({ filePath: historyPath, size: 10 }, (error, repl) => {
            callbackError = error;
            loaded = repl === server;
        });
        await waitFor(() => loaded, "setupHistory ENOENT callback");
        vaelAssert.strictEquals(callbackError, null);
        vaelAssert.strictEquals(server.history.length, 0);

        input.write("noEntValue = 5\n");
        await waitFor(() => text().includes("5\n"), "evaluation after ENOENT");
        await waitFor(
            () => {
                try {
                    return readTextFileSync(historyPath).includes("noEntValue = 5");
                } catch (_) {
                    return false;
                }
            },
            "history file created after ENOENT",
        );
        await closeServer(server);
    } finally {
        rmSync(dir, { recursive: true });
    }
});

test("node:repl setupHistory never clobbers an oversized file", async () => {
    const dir = tempRoot("repl-history-oversize");
    try {
        const historyPath = join(dir, "oversize-history");
        const oversize = "MARKER\n" + "x".repeat(8 * 1024 * 1024 + 1);
        writeTextFileSync(historyPath, oversize);
        const { input, text, server } = createReplHarness();
        let callbackError = null;
        let loaded = false;
        server.setupHistory(historyPath, (error) => {
            callbackError = error;
            loaded = true;
        });
        await waitFor(() => loaded, "setupHistory oversize callback");
        vaelAssert.ok(callbackError instanceof Error);
        vaelAssert.ok(String(callbackError.code || "").length > 0);
        vaelAssert.strictEquals(server.history.length, 0);

        input.write("oversizeValue = 1\n");
        await waitFor(() => text().includes("1\n"), "evaluation after oversized history");
        const after = readTextFileSync(historyPath);
        vaelAssert.strictEquals(after.length, oversize.length);
        vaelAssert.strictEquals(after.startsWith("MARKER\n"), true);
        await closeServer(server);
    } finally {
        rmSync(dir, { recursive: true });
    }
});

test("node:repl setupHistory refuses symlinks and size 0 without writing", async () => {
    const dir = tempRoot("repl-history-guards");
    try {
        const targetPath = join(dir, "real-history");
        const linkPath = join(dir, "link-history");
        writeTextFileSync(targetPath, "real line\n");
        let canSymlink = true;
        try {
            symlinkSync(targetPath, linkPath);
        } catch (_) {
            canSymlink = false;
        }
        if (canSymlink) {
            const linked = createReplHarness();
            let linkError = null;
            let linkLoaded = false;
            linked.server.setupHistory({ filePath: linkPath, size: 10 }, (error) => {
                linkError = error;
                linkLoaded = true;
            });
            await waitFor(() => linkLoaded, "symlink history callback");
            vaelAssert.ok(linkError instanceof Error);
            linked.input.write("linkValue = 2\n");
            await waitFor(() => linked.text().includes("2\n"), "evaluation after symlink history");
            vaelAssert.strictEquals(readTextFileSync(targetPath), "real line\n");
            await closeServer(linked.server);
        }

        const zeroPath = join(dir, "zero-history");
        writeTextFileSync(zeroPath, "keep me\n");
        const zero = createReplHarness();
        let zeroLoaded = false;
        zero.server.setupHistory({ filePath: zeroPath, size: 0 }, () => {
            zeroLoaded = true;
        });
        await waitFor(() => zeroLoaded, "size 0 history callback");
        zero.input.write("zeroValue = 3\n");
        await waitFor(() => zero.text().includes("3\n"), "evaluation with size 0");
        vaelAssert.strictEquals(readTextFileSync(zeroPath), "keep me\n");
        await closeServer(zero.server);
    } finally {
        rmSync(dir, { recursive: true });
    }
});

test("node:repl setupHistory rejects a non-string filePath", () => {
    const { server } = createReplHarness();
    nodeAssertStrict.throws(() => server.setupHistory({ filePath: 42 }), (error) => {
        vaelAssert.strictEquals(error.code, "ERR_INVALID_ARG_TYPE");
        return true;
    });
    nodeAssertStrict.throws(() => server.setupHistory({ filePath: null }), (error) => {
        vaelAssert.strictEquals(error.code, "ERR_INVALID_ARG_TYPE");
        return true;
    });
});

test("node:repl setupHistory honors removeHistoryDuplicates", async () => {
    const dir = tempRoot("repl-history-dedupe");
    try {
        const historyPath = join(dir, "dedupe-history");
        writeTextFileSync(historyPath, "loaded line\n");
        const { input, text, server } = createReplHarness();
        let loaded = false;
        server.setupHistory(
            { filePath: historyPath, size: 10, removeHistoryDuplicates: true },
            () => {
                loaded = true;
            },
        );
        await waitFor(() => loaded, "dedupe history callback");
        vaelAssert.strictEquals(server.removeHistoryDuplicates, true);

        input.write("duplicateLine = 1\n");
        await waitFor(() => text().includes("1\n"), "first duplicate line");
        input.write("otherLine = 2\n");
        await waitFor(() => text().includes("2\n"), "second line");
        input.write("duplicateLine = 1\n");
        await waitFor(
            () => server.history.length >= 1 && server.history[0] === "duplicateLine = 1",
            "third line recorded",
        );
        let duplicates = 0;
        for (const line of server.history) {
            if (line === "duplicateLine = 1") duplicates++;
        }
        vaelAssert.strictEquals(duplicates, 1);
        vaelAssert.ok(server.history.includes("otherLine = 2"));
        await closeServer(server);
    } finally {
        rmSync(dir, { recursive: true });
    }
});

test("node:repl setupHistory caps multi-byte UTF-8 history at 8 MiB", async () => {
    const dir = tempRoot("repl-history-utf8");
    try {
        const historyPath = join(dir, "utf8-history");
        // `useGlobal` keeps the file assertions independent of a VM context,
        // which vjs-lite caps per process.
        const { input, text, server } = createReplHarness({ useGlobal: true });
        let setupError = "unset";
        let setupLoaded = false;
        server.setupHistory({ filePath: historyPath, size: 100 }, (error) => {
            setupError = error;
            setupLoaded = true;
        });
        await waitFor(() => setupLoaded, "utf8 history setup");
        vaelAssert.strictEquals(setupError, null);

        // 50 lines of 60000 `€` are ~3.0M UTF-16 code units but ~9.0M UTF-8
        // bytes: the flush must cap the file by encoded size, not char count.
        const bytesPerLine = 3 * 60000;
        const line = "€".repeat(60000);
        const seeded = [];
        for (let index = 0; index < 50; index++) seeded.push(line);
        server.history = seeded;

        input.write("utf8HistoryValue = 11\n");
        await waitFor(() => text().includes("11\n"), "utf8 history eval");
        await waitFor(() => {
            try {
                return readTextFileSync(historyPath).includes("utf8HistoryValue = 11");
            } catch (_) {
                return false;
            }
        }, "utf8 history flush");
        const size = statSync(historyPath).size;
        vaelAssert.ok(
            size <= 8 * 1024 * 1024,
            `history file grew to ${size} bytes for ${bytesPerLine}-byte lines`,
        );
        await closeServer(server);

        // The capped file must still be a valid, reloadable history file.
        const reload = createReplHarness({ useGlobal: true });
        let reloadError = "unset";
        let reloaded = false;
        reload.server.setupHistory({ filePath: historyPath, size: 100 }, (error) => {
            reloadError = error;
            reloaded = true;
        });
        await waitFor(() => reloaded, "utf8 history reload");
        vaelAssert.strictEquals(reloadError, null);
        vaelAssert.ok(reload.server.history.length > 0);
        await closeServer(reload.server);
    } finally {
        rmSync(dir, { recursive: true });
    }
});

test("node:repl setupHistory(\"\") disables a previous history file", async () => {
    const dir = tempRoot("repl-history-disable");
    try {
        const historyPath = join(dir, "disable-history");
        const { input, text, server } = createReplHarness({ useGlobal: true });
        let setupLoaded = false;
        server.setupHistory({ filePath: historyPath, size: 10 }, () => {
            setupLoaded = true;
        });
        await waitFor(() => setupLoaded, "history setup before disable");
        input.write("beforeDisable = 1\n");
        await waitFor(() => text().includes("1\n"), "history eval before disable");
        await waitFor(() => {
            try {
                return readTextFileSync(historyPath).includes("beforeDisable = 1");
            } catch (_) {
                return false;
            }
        }, "history flush before disable");

        let disableLoaded = false;
        server.setupHistory("", (error, repl) => {
            vaelAssert.strictEquals(error, null);
            disableLoaded = repl === server;
        });
        await waitFor(() => disableLoaded, "setupHistory(\"\") callback");
        vaelAssert.strictEquals(server._historyListener, null);
        vaelAssert.strictEquals(server._historyOptions, null);
        const frozen = readTextFileSync(historyPath);

        input.write("afterDisable = 2\n");
        await waitFor(() => text().includes("2\n"), "history eval after disable");
        await new Promise((resolve) => setTimeout(resolve, 30));
        vaelAssert.strictEquals(readTextFileSync(historyPath), frozen);
        vaelAssert.strictEquals(frozen.includes("afterDisable = 2"), false);
        await closeServer(server);
    } finally {
        rmSync(dir, { recursive: true });
    }
});

test("node:repl reports '{ } + *' as a SyntaxError instead of continuing", async () => {
    const { input, text, server } = createReplHarness();
    input.write("{ } + *\n");
    await waitFor(() => text().includes("Uncaught"), "syntax error output");
    vaelAssert.strictEquals(text().includes("| "), false);
    vaelAssert.strictEquals(server._bufferedCommand, "");
    input.write("1 + 1\n");
    await waitFor(() => text().includes("2\n"), "evaluation after syntax error");
    await closeServer(server);
});

test("node:repl ignores Object.prototype option pollution", async () => {
    const saved = {
        breakEvalOnSigint: Object.prototype.breakEvalOnSigint,
        terminal: Object.prototype.terminal,
        useColors: Object.prototype.useColors,
        prompt: Object.prototype.prompt,
        handleError: Object.prototype.handleError,
        writer: Object.prototype.writer,
        allowBlockingCompletions: Object.prototype.allowBlockingCompletions,
    };
    Object.prototype.breakEvalOnSigint = true;
    Object.prototype.terminal = true;
    Object.prototype.useColors = true;
    Object.prototype.prompt = "POLLUTED> ";
    Object.prototype.allowBlockingCompletions = true;
    Object.prototype.handleError = () => "ignore";
    Object.prototype.writer = () => "polluted writer";
    try {
        const input = new PassThrough();
        const output = new PassThrough();
        let text = "";
        output.on("data", (chunk) => {
            text += chunk.toString();
        });
        const server = start({ input, output, useGlobal: false });
        try {
            await waitFor(() => text.length > 0, "initial prompt");
            vaelAssert.strictEquals(server.breakEvalOnSigint, false);
            vaelAssert.strictEquals(server.terminal, false);
            vaelAssert.strictEquals(server.useColors, false);
            vaelAssert.strictEquals(server.allowBlockingCompletions, false);
            vaelAssert.strictEquals(text.startsWith("> "), true);
            input.write("pollutionValue = 7\n");
            await waitFor(() => text.includes("7\n"), "evaluation under option pollution");
            vaelAssert.strictEquals(text.includes("polluted writer"), false);
        } finally {
            await closeServer(server);
        }
    } finally {
        for (const [name, value] of Object.entries(saved)) {
            if (value === undefined) delete Object.prototype[name];
            else Object.prototype[name] = value;
        }
    }
});

test("node:sea accessors do not iterate polluted arrays or read polluted options", () => {
    const savedIterator = Array.prototype[Symbol.iterator];
    const savedFatal = Object.prototype.fatal;
    const savedType = Object.prototype.type;
    Array.prototype[Symbol.iterator] = function pollutedIterator() {
        throw new Error("polluted Array.prototype iterator");
    };
    Object.prototype.fatal = true;
    Object.prototype.type = "text/polluted";
    try {
        let rawError = null;
        try {
            getRawAsset("x");
        } catch (error) {
            rawError = error;
        }
        vaelAssert.strictEquals(rawError && rawError.code, "ERR_NOT_IN_SINGLE_EXECUTABLE_APPLICATION");

        let blobError = null;
        try {
            getAssetAsBlob("x", { type: "text/plain" });
        } catch (error) {
            blobError = error;
        }
        vaelAssert.strictEquals(blobError && blobError.code, "ERR_NOT_IN_SINGLE_EXECUTABLE_APPLICATION");

        let assetError = null;
        try {
            getAsset("x", "utf-8");
        } catch (error) {
            assetError = error;
        }
        vaelAssert.strictEquals(assetError && assetError.code, "ERR_NOT_IN_SINGLE_EXECUTABLE_APPLICATION");
    } finally {
        Array.prototype[Symbol.iterator] = savedIterator;
        if (savedFatal === undefined) delete Object.prototype.fatal;
        else Object.prototype.fatal = savedFatal;
        if (savedType === undefined) delete Object.prototype.type;
        else Object.prototype.type = savedType;
    }
});

test("node:repl resolves input and output defaults independently", async () => {
    const input = new PassThrough();
    const output = new PassThrough();
    let text = "";
    output.on("data", (chunk) => {
        text += chunk.toString();
    });
    // Only `input` is explicit; `output` comes from the legacy duplex stream.
    const fromInput = start({ input, stream: { stdout: output }, terminal: false });
    try {
        vaelAssert.strictEquals(fromInput.input, input);
        vaelAssert.strictEquals(fromInput.output, output);
        input.write("independentInputValue = 11\n");
        await waitFor(() => text.includes("11\n"), "independent input default");
    } finally {
        await closeServer(fromInput);
    }

    const inputTwo = new PassThrough();
    const outputTwo = new PassThrough();
    let textTwo = "";
    outputTwo.on("data", (chunk) => {
        textTwo += chunk.toString();
    });
    // Only `output` is explicit; `input` comes from the legacy duplex stream.
    const fromOutput = start({ output: outputTwo, stream: { stdin: inputTwo }, terminal: false });
    try {
        vaelAssert.strictEquals(fromOutput.input, inputTwo);
        vaelAssert.strictEquals(fromOutput.output, outputTwo);
        inputTwo.write("independentOutputValue = 13\n");
        await waitFor(() => textTwo.includes("13\n"), "independent output default");
    } finally {
        await closeServer(fromOutput);
    }
});

test("node:repl .load never executes a trailing dot command without a newline", async () => {
    const dir = tempRoot("repl-load-newline");
    try {
        const plainPath = join(dir, "plain.js");
        writeTextFileSync(plainPath, "loadedNoNewline = 41");
        const plain = createReplHarness();
        plain.input.write(`.load ${plainPath}\n`);
        await waitFor(() => plain.text().includes("41\n"), "load without trailing newline");
        vaelAssert.strictEquals(plain.server.closed, false);
        vaelAssert.strictEquals(plain.server.editorMode, false);
        await closeServer(plain.server);

        const exitPath = join(dir, "exit.js");
        writeTextFileSync(exitPath, ".exit");
        const exit = createReplHarness();
        exit.input.write(`.load ${exitPath}\n`);
        await waitFor(() => exit.text().includes("Uncaught"), "trailing dot command rejected");
        vaelAssert.strictEquals(exit.server.closed, false);
        vaelAssert.strictEquals(exit.server.editorMode, false);
        vaelAssert.strictEquals(exit.text().includes("| "), false);
        exit.input.write("1 + 2\n");
        await waitFor(() => exit.text().includes("3\n"), "REPL still usable after rejected .exit");
        await closeServer(exit.server);
    } finally {
        rmSync(dir, { recursive: true });
    }
});

test("node:repl .load buffers editor escapes and dot commands in file source", async () => {
    const dir = tempRoot("repl-load-editor-tokens");
    try {
        const loadPath = join(dir, "tokens.js");
        writeTextFileSync(
            loadPath,
            "loadedTemplate = `alpha\n.finish\n\x03\n\x04\n.exit\nomega`;\n" +
                "loadedTemplateLength = loadedTemplate.split(\"\\n\").length;\n",
        );
        const { input, text, server } = createReplHarness({ useGlobal: true });
        input.write(`.load ${loadPath}\n`);
        input.write("loadedTemplateLength\n");
        await waitFor(
            () => text().includes("6\n"),
            ".load evaluates source containing .finish and editor escapes",
        );
        vaelAssert.strictEquals(server.closed, false);
        vaelAssert.strictEquals(server.editorMode, false);
        vaelAssert.strictEquals(text().includes("| "), false);
        input.write("loadedTemplateLength + 1\n");
        await waitFor(() => text().includes("7\n"), "REPL usable after .load with dot commands");
        await closeServer(server);
    } finally {
        rmSync(dir, { recursive: true });
    }
});

test("node:repl .editor exits cleanly on Ctrl+D, Ctrl+C, and .finish", async () => {
    const ctrlD = createReplHarness({ terminal: true });
    ctrlD.input.write(".editor\n");
    await waitFor(() => ctrlD.text().includes("Entering editor mode"), "editor prompt");
    vaelAssert.strictEquals(ctrlD.server.editorMode, true);
    ctrlD.input.write("editorValue = 21\n");
    await new Promise((resolve) => setTimeout(resolve, 20));
    vaelAssert.strictEquals(ctrlD.text().includes("21\n"), false);
    ctrlD.input.write("\x04\n");
    await waitFor(() => ctrlD.text().includes("21\n"), "Ctrl+D finishes editor");
    vaelAssert.strictEquals(ctrlD.server.editorMode, false);
    ctrlD.input.write("editorValue + 1\n");
    await waitFor(() => ctrlD.text().includes("22\n"), "context usable after Ctrl+D");
    await closeServer(ctrlD.server);

    const ctrlC = createReplHarness({ terminal: true });
    ctrlC.input.write(".editor\n");
    await waitFor(() => ctrlC.text().includes("Entering editor mode"), "editor prompt for Ctrl+C");
    ctrlC.input.write("cancelValue = 99\n");
    await new Promise((resolve) => setTimeout(resolve, 20));
    ctrlC.input.write("\x03\n");
    await waitFor(() => ctrlC.server.editorMode === false, "Ctrl+C cancels editor");
    vaelAssert.strictEquals(ctrlC.text().includes("99\n"), false);
    ctrlC.input.write("1 + 1\n");
    await waitFor(() => ctrlC.text().includes("2\n"), "REPL usable after Ctrl+C");
    await closeServer(ctrlC.server);

    const finish = createReplHarness({ terminal: true });
    finish.input.write(".editor\n");
    await waitFor(() => finish.text().includes("Entering editor mode"), "editor prompt for .finish");
    finish.input.write("finishValue = 5\n");
    finish.input.write(".finish\n");
    await waitFor(() => finish.text().includes("5\n"), ".finish evaluates editor buffer");
    vaelAssert.strictEquals(finish.server.editorMode, false);
    await closeServer(finish.server);
});
