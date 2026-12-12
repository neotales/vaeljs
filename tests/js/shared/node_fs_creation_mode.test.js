import test from "vael:test";
import assert from "vael:assert";
import fs, { open } from "node:fs";
import * as fsp from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { platform } from "node:process";
import { setTimeout as delay, clearTimeout } from "node:timers";
import { AsyncLocalStorage } from "node:async_hooks";

function callbackValue(fn, ...args) {
    return new Promise((resolve, reject) => {
        fn(...args, (err, value) => {
            if (err) reject(err);
            else resolve(value);
        });
    });
}

test("node:fs applies mode at creation in sync, callback, and promise APIs", async () => {
    const root = fs.mkdtempSync(join(tmpdir(), "vaeljs-creation-mode-"));
    const at = (...parts) => join(root, ...parts);
    const mode = (path, expected) => {
        if (platform !== "win32") assert.strictEquals(fs.statSync(path).mode & 0o777, expected);
    };
    try {
        fs.mkdirSync(at("sync"), { mode: 0o700 });
        fs.mkdirSync(at("numeric"), 0o700);
        await callbackValue(fs.mkdir, at("callback", "nested"), { mode: "700", recursive: true });
        await fsp.mkdir(at("promise", "nested"), { mode: "0700", recursive: true });
        for (const path of [
            at("sync"), at("numeric"), at("callback"), at("callback", "nested"),
            at("promise"), at("promise", "nested"),
        ]) mode(path, 0o700);

        fs.writeFileSync(at("write-sync"), "x", { mode: "600" });
        fs.appendFileSync(at("append-sync"), "x", { mode: 0o600 });
        fs.closeSync(fs.openSync(at("open-sync"), "wx", "0600"));
        await callbackValue(fs.writeFile, at("write-callback"), "x", { mode: "0600" });
        await callbackValue(fs.appendFile, at("append-callback"), "x", { mode: 0o600 });
        fs.closeSync(await callbackValue(open, at("open-callback"), "wx", "600"));
        fs.closeSync(await callbackValue(open, at("open-callback")));
        fs.closeSync(await callbackValue(open, at("open-callback"), "r"));
        await fsp.writeFile(at("write-promise"), "x", { mode: "600" });
        await fsp.appendFile(at("append-promise"), "x", { mode: 0o600 });
        await (await fsp.open(at("open-promise"), "wx", 0o600)).close();

        for (const api of ["write", "append", "open"]) {
            for (const variant of ["sync", "callback", "promise"]) {
                mode(at(`${api}-${variant}`), 0o600);
            }
        }

        const existing = at("write-sync");
        if (platform !== "win32") fs.chmodSync(existing, 0o644);
        fs.writeFileSync(existing, "first", { mode: 0o600 });
        mode(existing, 0o644);
        fs.appendFileSync(existing, "second", { mode: 0o600 });
        mode(existing, 0o644);
        assert.strictEquals(fs.readFileSync(existing, "utf8"), "firstsecond");
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

for (const [api, copy] of [["cpSync", fs.cpSync], ["promises.cp", fsp.cp]]) {
    for (const replace of [false, true]) {
        test(`node:fs ${api} copies a filtered directory ${replace ? "over a file" : "to an absent destination"}`, async () => {
            const root = fs.mkdtempSync(join(tmpdir(), "vaeljs-filtered-copy-"));
            try {
                const src = join(root, "src");
                const dest = join(root, "dest");
                fs.mkdirSync(src);
                if (replace) fs.writeFileSync(dest, "replace me");
                await copy(src, dest, { recursive: true, force: true, filter: () => true });
                const stat = fs.statSync(dest);
                assert.strictEquals(stat.isDirectory(), true);
                assert.strictEquals(fs.readdirSync(dest).length, 0);
                if (platform !== "win32") {
                    assert.strictEquals(stat.mode & 0o777, fs.statSync(src).mode & 0o777);
                }
            } finally {
                fs.rmSync(root, { recursive: true, force: true });
            }
        });
    }
}

test("node:fs rejects invalid modes before creating files or directories", async () => {
    const root = fs.mkdtempSync(join(tmpdir(), "vaeljs-creation-validation-"));
    const target = join(root, "invalid");
    let callbackCalls = 0;
    try {
        for (const [mode, code] of [
            [NaN, "ERR_OUT_OF_RANGE"],
            [-1, "ERR_OUT_OF_RANGE"],
            [1.5, "ERR_OUT_OF_RANGE"],
            [0x100000000, "ERR_OUT_OF_RANGE"],
            ["40000000000", "ERR_OUT_OF_RANGE"],
            ["600x", "ERR_INVALID_ARG_VALUE"],
            ["600\n", "ERR_INVALID_ARG_VALUE"],
            [true, "ERR_INVALID_ARG_TYPE"],
        ]) {
            for (const action of [
                () => fs.mkdirSync(target, { mode }),
                () => fs.writeFileSync(target, "x", { mode }),
                () => fs.openSync(target, "wx", mode),
                () => callbackValue(fs.appendFile, target, "x", { mode }),
                () => fsp.mkdir(target, { mode }),
                () => fsp.writeFile(target, "x", { mode }),
                () => fsp.open(target, "wx", mode),
            ]) {
                let error;
                try { await action(); } catch (caught) { error = caught; }
                assert.strictEquals(error?.code, code);
                assert.strictEquals(fs.existsSync(target), false);
            }
            let error;
            try {
                open(target, "wx", mode, () => { callbackCalls++; });
            } catch (caught) {
                error = caught;
            }
            assert.strictEquals(error?.code, code, "open must throw synchronously");
            assert.strictEquals(fs.existsSync(target), false);
        }
        await new Promise((resolve) => delay(resolve, 0));
        assert.strictEquals(callbackCalls, 0);
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

async function checkOpenOwnership(api, hook) {
    const root = fs.mkdtempSync(join(tmpdir(), "vaeljs-open-intrinsics-"));
    const target = join(root, "file");
    const storage = new AsyncLocalStorage();
    const context = {};
    const promiseProto = Promise.prototype;
    const constructor = Object.getOwnPropertyDescriptor(promiseProto, "constructor");
    const species = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
    const originalThen = promiseProto.then;
    const originalQueue = globalThis.queueMicrotask;
    const originalOpenSync = fs.openSync;
    const originalBoolean = globalThis.Boolean;
    const metadataKey = hook === "object then" ? "then" : Symbol.for("Deno.core.internalPromiseId");
    const metadataProto = hook === "promise metadata" ? promiseProto :
        hook === "object metadata" || hook === "object then" ? Object.prototype : null;
    const metadata = metadataProto && Object.getOwnPropertyDescriptor(metadataProto, metadataKey);
    const unexpected = () => { throw new Error("FS consulted a mutable intrinsic"); };
    const restore = () => {
        Object.defineProperty(promiseProto, "constructor", constructor);
        Object.defineProperty(Promise, Symbol.species, species);
        promiseProto.then = originalThen;
        globalThis.queueMicrotask = originalQueue;
        fs.openSync = originalOpenSync;
        globalThis.Boolean = originalBoolean;
        if (metadataProto) {
            if (metadata) Object.defineProperty(metadataProto, metadataKey, metadata);
            else delete metadataProto[metadataKey];
        }
    };
    let calls = 0;
    try {
        const opened = new Promise((resolve, reject) => {
            // Let the runner subscribe to this test before modifying the realm.
            delay(() => {
                let synchronous = true;
                const watchdog = delay(() => {
                    restore();
                    reject(new Error(`${api} did not deliver a descriptor`));
                }, 2000);
                try {
                    promiseProto.then = unexpected;
                    if (hook === "constructor") {
                        Object.defineProperty(promiseProto, "constructor", { configurable: true, get: unexpected });
                    } else if (hook === "species") {
                        Object.defineProperty(Promise, Symbol.species, { configurable: true, get: unexpected });
                    }
                    if (metadataProto) {
                        Object.defineProperty(metadataProto, metadataKey, {
                            __proto__: null,
                            configurable: true,
                            get: unexpected,
                            set: unexpected,
                        });
                    }
                    globalThis.queueMicrotask = unexpected;
                    fs.openSync = unexpected;
                    globalThis.Boolean = unexpected;
                    fs.mkdirSync(join(root, "parent", "child"), { recursive: true });
                    const deliver = (err, result) => {
                        restore();
                        clearTimeout(watchdog);
                        calls++;
                        if (err) reject(err);
                        else if (synchronous || storage.getStore() !== context) {
                            fs.closeSync(api === "open" ? result : result.fd);
                            reject(new Error(`${api} ran synchronously or lost its async context`));
                        } else resolve(result);
                    };
                    storage.run(context, () => {
                        if (api === "open") {
                            open(target, "wx", "600", deliver);
                        } else {
                            const pending = fsp.open(target, "wx", "600");
                            // Subscribe without consulting the same hooks
                            // installed to test the implementation.
                            Object.defineProperty(pending, "constructor", { __proto__: null, value: undefined });
                            originalThen.call(pending, (handle) => deliver(null, handle), deliver);
                        }
                    });
                    synchronous = false;
                } catch (error) {
                    restore();
                    clearTimeout(watchdog);
                    reject(error);
                }
            }, 0);
        });
        const result = await opened;
        if (api === "open") {
            try {
                assert.strictEquals(fs.writeSync(result, "x"), 1);
            } finally {
                fs.closeSync(result);
            }
        } else {
            try {
                assert.strictEquals((await result.write("x")).bytesWritten, 1);
            } finally {
                await result.close();
            }
        }
        await new Promise((resolve) => delay(resolve, 0));
        assert.strictEquals(calls, 1);
        assert.strictEquals(fs.readFileSync(target, "utf8"), "x");
        // Virtual fd numbers increase monotonically, so testing the next
        // number alone cannot detect a leak. Check that all slots are free.
        assertAllFdSlotsAvailable(target);
    } finally {
        restore();
        fs.rmSync(root, { recursive: true, force: true });
    }
}

for (const api of ["open", "promises.open"]) {
    for (const hook of ["then", "constructor", "species", "promise metadata", "object metadata", "object then"]) {
        test(`node:fs ${api} delivers its descriptor with mutated ${hook}`, () => checkOpenOwnership(api, hook));
    }
}

function assertAllFdSlotsAvailable(target) {
    const held = [];
    try {
        for (let i = 0; i < 256; i++) held.push(fs.openSync(target));
    } finally {
        for (const fd of held) fs.closeSync(fd);
    }
}

function waitForStreamOpen(stream) {
    if (!stream?.pending) return;
    return new Promise((resolve, reject) => {
        let poll;
        const watchdog = delay(() => {
            clearTimeout(poll);
            reject(new Error("stream open did not settle"));
        }, 2000);
        const check = () => {
            if (stream.pending) poll = delay(check, 1);
            else {
                clearTimeout(watchdog);
                resolve();
            }
        };
        check();
    });
}

async function checkStreamOwnership(create, setterKey) {
    const root = fs.mkdtempSync(join(tmpdir(), "vaeljs-stream-ownership-"));
    const target = join(root, "file");
    try {
        fs.writeFileSync(target, "x");
        const previous = setterKey && Object.getOwnPropertyDescriptor(Object.prototype, setterKey);
        let stream;
        let interrupted;
        let constructionError;
        try {
            if (setterKey) {
                Object.defineProperty(Object.prototype, setterKey, {
                    __proto__: null,
                    configurable: true,
                    set() {
                        interrupted = this;
                        throw new Error(`stream assigned to inherited ${setterKey} setter`);
                    },
                });
            }
            stream = create(target);
        } catch (error) {
            constructionError = error;
        } finally {
            if (previous) Object.defineProperty(Object.prototype, setterKey, previous);
            else if (setterKey) delete Object.prototype[setterKey];
        }

        try {
            if (constructionError) {
                // Check capacity after any open queued by the failed constructor.
                await waitForStreamOpen(interrupted);
                assertAllFdSlotsAvailable(target);
                throw constructionError;
            }
            assert.strictEquals(stream.pending, true);
            assert.strictEquals(Object.hasOwn(stream, "destroyed"), false);
            for (const key of ["_fd", "pending", "_ownsFd", "_closed"]) {
                const descriptor = Object.getOwnPropertyDescriptor(stream, key);
                assert.strictEquals(descriptor.writable && descriptor.enumerable && descriptor.configurable, true);
            }

            let opens = 0;
            const closed = new Promise((resolve, reject) => {
                stream.once("error", reject);
                stream.once("close", resolve);
                stream.once("open", () => {
                    opens++;
                    if (setterKey) stream.destroy();
                });
            });
            if (!setterKey) stream.destroy();
            await closed;
            // Destroy can emit close before the host open has completed.
            await waitForStreamOpen(stream);
            assert.strictEquals(stream.destroyed, true);
            assert.strictEquals(stream.closed, true);
            assert.strictEquals(opens, setterKey ? 1 : 0);
            assertAllFdSlotsAvailable(target);
        } finally {
            if (stream) stream.destroy();
            else if (typeof interrupted?._fd === "number") fs.closeSync(interrupted._fd);
        }
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
}

for (const api of ["createReadStream", "createWriteStream"]) {
    for (const key of ["_fd", "_openPromise"]) {
        test(`node:fs ${api} closes with an inherited ${key} setter`, () => checkStreamOwnership(fs[api], key));
    }
    test(`node:fs ${api} releases its descriptor when destroyed before open`, () => checkStreamOwnership(fs[api]));
}

async function checkStreamFdHandoff(create, configurable) {
    const root = fs.mkdtempSync(join(tmpdir(), "vaeljs-stream-handoff-"));
    const target = join(root, "file");
    let watchdog;
    try {
        fs.writeFileSync(target, "x");
        const stream = create(target);
        assert.strictEquals(stream.pending, true);
        let setterCalls = 0;
        let getterCalls = 0;
        Object.defineProperty(stream, "_fd", {
            configurable,
            get() { getterCalls++; return null; },
            set() { setterCalls++; },
        });

        const errors = [];
        const opened = [];
        stream.on("error", (err) => errors.push(err));
        stream.on("open", (fd) => {
            opened.push({ fd, descriptor: Object.getOwnPropertyDescriptor(stream, "_fd") });
            stream.destroy();
        });
        await new Promise((resolve, reject) => {
            watchdog = delay(() => reject(new Error("stream did not close after open handoff")), 2000);
            stream.once("close", resolve);
        });
        // The stream can emit close before the destroy callback emits error.
        await new Promise((resolve) => delay(resolve, 0));

        assertAllFdSlotsAvailable(target);
        assert.strictEquals(stream.pending, false);
        assert.strictEquals(stream.destroyed, true);
        assert.strictEquals(stream.closed, true);
        assert.strictEquals(setterCalls, 0);
        assert.strictEquals(getterCalls, 0);
        if (configurable) {
            assert.strictEquals(errors.length, 0);
            assert.strictEquals(opened.length, 1);
            const { fd, descriptor } = opened[0];
            assert.strictEquals(typeof fd, "number");
            assert.strictEquals(descriptor.value, fd);
            assert.strictEquals(descriptor.writable && descriptor.enumerable && descriptor.configurable, true);
        } else {
            assert.strictEquals(opened.length, 0);
            assert.strictEquals(errors.length, 1);
            assert.strictEquals(errors[0].name, "TypeError");
        }
    } finally {
        clearTimeout(watchdog);
        fs.rmSync(root, { recursive: true, force: true });
    }
}

async function checkStreamLockedDataHandoff(create) {
    const root = fs.mkdtempSync(join(tmpdir(), "vaeljs-stream-locked-fields-"));
    const target = join(root, "file");
    let stream;
    let watchdog;
    try {
        fs.writeFileSync(target, "x");
        stream = create(target);
        assert.strictEquals(stream.pending, true);
        for (const key of ["_fd", "pending"]) {
            Object.defineProperty(stream, key, { writable: true, enumerable: false, configurable: false });
        }

        let opened;
        await new Promise((resolve, reject) => {
            watchdog = delay(() => reject(new Error("stream did not close after open")), 2000);
            stream.once("error", reject);
            stream.once("open", (fd) => {
                opened = { fd, currentFd: stream._fd, pending: stream.pending };
                stream.destroy();
            });
            // Destroy can emit close before it emits error.
            stream.once("close", () => delay(resolve, 0));
        });

        assert.strictEquals(typeof opened?.fd, "number");
        assert.strictEquals(opened.currentFd, opened.fd);
        assert.strictEquals(opened.pending, false);
        assert.strictEquals(stream.closed, true);
        assert.strictEquals(stream.destroyed, true);
        for (const [key, value] of [["_fd", null], ["pending", false]]) {
            const descriptor = Object.getOwnPropertyDescriptor(stream, key);
            assert.strictEquals(descriptor.value, value);
            assert.strictEquals(descriptor.writable, true);
            assert.strictEquals(descriptor.enumerable, false);
            assert.strictEquals(descriptor.configurable, false);
        }
        assertAllFdSlotsAvailable(target);
    } finally {
        clearTimeout(watchdog);
        stream?.destroy();
        fs.rmSync(root, { recursive: true, force: true });
    }
}

for (const [api, keys] of [
    ["createReadStream", ["flags", "mode", "autoClose", "emitClose", "start", "end", "fd"]],
    ["createWriteStream", ["flags", "mode", "autoClose", "emitClose", "flush", "start", "fd"]],
]) {
    for (const configurable of [true, false]) {
        test(`node:fs ${api} hands off its descriptor with a ${configurable ? "configurable" : "non-configurable"} _fd accessor`,
            () => checkStreamFdHandoff(fs[api], configurable));
    }
    test(`node:fs ${api} hands off its descriptor with non-configurable writable fields`,
        () => checkStreamLockedDataHandoff(fs[api]));
    test(`node:fs ${api} reads constructor options in order`, () => {
        const reads = [];
        const options = {};
        const stop = new Error("stop before open");
        for (const key of ["highWaterMark", "encoding", ...keys]) {
            Object.defineProperty(options, key, {
                get() {
                    reads.push(key);
                    if (key === "fd") throw stop;
                },
            });
        }
        let error;
        try { fs[api]("unused", options); } catch (caught) { error = caught; }
        assert.strictEquals(error, stop);
        assert.strictEquals(reads.join(","), ["highWaterMark", "encoding", "autoClose", "emitClose", ...keys].join(","));
    });
}
