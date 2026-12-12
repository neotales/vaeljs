import test from "vael:test";
import assert from "vael:assert";
import { Buffer } from "node:buffer";
import * as fsNamespace from "node:fs";
import fs, {
    access,
    accessSync,
    appendFile,
    copyFile,
    lstat,
    mkdir,
    mkdtemp,
    read,
    readFile,
    readdir,
    readdirSync,
    readFileSync,
    realpath,
    rename,
    rm,
    stat,
    statSync,
    unlink,
    utimes,
    utimesSync,
    writeFile,
    writeFileSync,
} from "node:fs";
import fsp from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, sep } from "node:path";
import process from "node:process";
import { clearTimeout, setTimeout as delay } from "node:timers";
import { promisify } from "node:util";

function expectCode(err, code) {
    assert.ok(err, `expected error ${code}`);
    assert.strictEquals(err.code, code);
}

function callbackValue(fn, args) {
    return new Promise((resolve, reject) => {
        fn(...args, (err, value) => {
            if (err) reject(err);
            else resolve(value);
        });
    });
}

function callbackArgs(fn, ...args) {
    return new Promise((resolve, reject) => {
        let returned = false;
        const result = fn(...args, (...values) => {
            if (!returned) reject(new Error("callback ran synchronously"));
            else {
                Object.defineProperty(values, "then", { __proto__: null, value: undefined });
                resolve(values);
            }
        });
        returned = true;
        assert.strictEquals(result, undefined);
    });
}

function assertMissingCallback(fn) {
    let threw = false;
    try {
        fn();
    } catch (err) {
        threw = true;
        expectCode(err, "ERR_INVALID_ARG_TYPE");
    }
    assert.strictEquals(threw, true);
}

test("node:fs callback APIs, Buffer paths, recursive readdir, and utimes", async () => {
    assert.strictEquals(typeof fs.readFile, "function");
    assert.strictEquals(typeof fs.utimesSync, "function");
    assert.strictEquals(typeof fsp.utimes, "function");
    assert.strictEquals(fs.readFile, readFile);

    const root = fs.mkdtempSync(join(tmpdir(), "vaeljs-fs-cb-"));
    try {
        const file = join(root, "note.txt");
        writeFileSync(file, "alpha", "utf8");

        assertMissingCallback(() => readFile(file));
        assertMissingCallback(() => writeFile(file, "x"));
        assertMissingCallback(() => appendFile(file, "x"));
        assertMissingCallback(() => stat(file));
        assertMissingCallback(() => lstat(file));
        assertMissingCallback(() => mkdir(join(root, "missing-cb")));
        assertMissingCallback(() => readdir(root));
        assertMissingCallback(() => access(file));
        assertMissingCallback(() => mkdtemp(join(root, "tmp-")));
        assertMissingCallback(() => rm(file));
        assertMissingCallback(() => unlink(file));
        assertMissingCallback(() => rename(file, join(root, "other.txt")));
        assertMissingCallback(() => copyFile(file, join(root, "copy.txt")));
        assertMissingCallback(() => realpath(file));
        assertMissingCallback(() => utimes(file, 1, 1));

        assert.strictEquals(await callbackValue(readFile, [file, "utf8"]), "alpha");
        const raw = await callbackValue(readFile, [file]);
        assert.strictEquals(Buffer.isBuffer(raw), true);
        assert.strictEquals(raw.toString("utf8"), "alpha");

        await callbackValue(writeFile, [file, "-mid", "utf8"]);
        assert.strictEquals(readFileSync(file, "utf8"), "-mid");
        await callbackValue(appendFile, [file, "-end"]);
        assert.strictEquals(readFileSync(file, "utf8"), "-mid-end");

        const st = await callbackValue(stat, [file]);
        assert.strictEquals(st.isFile(), true);
        const stOpts = await callbackValue(stat, [file, {}]);
        assert.strictEquals(stOpts.isFile(), true);
        const lst = await callbackValue(lstat, [file]);
        assert.strictEquals(lst.isSymbolicLink(), false);

        const nested = join(root, "sub", "leaf");
        await callbackValue(mkdir, [nested, { recursive: true }]);
        await callbackValue(mkdir, [join(root, "plain")]);
        writeFileSync(join(root, "sub", "c.txt"), "c");
        writeFileSync(join(nested, "d.txt"), "d");
        writeFileSync(join(root, "a.txt"), "a");

        const names = readdirSync(root);
        assert.ok(names.includes("note.txt"));
        assert.ok(names.includes("sub"));
        assert.ok(!names.some((name) => name.includes(sep) || name.includes("/")));

        const recursive = readdirSync(root, { recursive: true });
        assert.ok(recursive.includes("a.txt"));
        assert.ok(recursive.includes("sub"));
        assert.ok(recursive.includes(join("sub", "c.txt")));
        assert.ok(recursive.includes(join("sub", "leaf", "d.txt")));
        const subIndex = recursive.indexOf("sub");
        const childIndex = recursive.indexOf(join("sub", "c.txt"));
        assert.ok(subIndex >= 0 && childIndex > subIndex);

        const dirents = readdirSync(root, { recursive: true, withFileTypes: true });
        const child = dirents.find((entry) => entry.name === "c.txt");
        assert.ok(child);
        assert.strictEquals(child.parentPath, join(root, "sub"));
        assert.strictEquals(child.path, child.parentPath);
        assert.strictEquals(child.isFile(), true);

        const asyncRecursive = await callbackValue(readdir, [root, { recursive: true }]);
        assert.ok(asyncRecursive.includes(join("sub", "c.txt")));
        const promiseRecursive = await fsp.readdir(root, { recursive: true, withFileTypes: true });
        const promiseChild = promiseRecursive.find((entry) => entry.name === "d.txt");
        assert.ok(promiseChild);
        assert.strictEquals(promiseChild.parentPath, join(root, "sub", "leaf"));
        assert.strictEquals(promiseChild.path, promiseChild.parentPath);

        let symlinkSkipped = false;
        try {
            fs.symlinkSync(root, join(root, "loop"), "dir");
        } catch (err) {
            if (err && (err.code === "EACCES" || err.code === "EPERM")) symlinkSkipped = true;
            else throw err;
        }
        if (!symlinkSkipped) {
            const withLink = readdirSync(root, { recursive: true });
            assert.ok(withLink.includes("loop"));
            assert.ok(!withLink.some((name) => name === join("loop", "a.txt") || name.startsWith(`loop${sep}`)));
            const linkDirent = readdirSync(root, { withFileTypes: true }).find((entry) => entry.name === "loop");
            assert.ok(linkDirent && linkDirent.isSymbolicLink());
        }

        await new Promise((resolve, reject) => {
            readFile(join(root, "missing.txt"), (err) => {
                try {
                    expectCode(err, "ENOENT");
                    resolve();
                } catch (e) {
                    reject(e);
                }
            });
        });

        const readPromised = promisify(readFile);
        const writePromised = promisify(writeFile);
        const statPromised = promisify(stat);
        await writePromised(file, "promised", "utf8");
        assert.strictEquals(await readPromised(file, "utf8"), "promised");
        assert.strictEquals((await statPromised(file)).isFile(), true);

        const asBuffer = Buffer.from(file);
        const asBytes = new Uint8Array(asBuffer.buffer, asBuffer.byteOffset, asBuffer.byteLength);
        assert.strictEquals(readFileSync(asBuffer, "utf8"), "promised");
        assert.strictEquals(statSync(asBytes).isFile(), true);
        await callbackValue(writeFile, [asBuffer, "bytes", "utf8"]);
        assert.strictEquals(readFileSync(file, "utf8"), "bytes");

        let badView = false;
        try {
            readFileSync(new Uint16Array([1, 2]));
        } catch (err) {
            badView = true;
            expectCode(err, "ERR_INVALID_ARG_TYPE");
        }
        assert.strictEquals(badView, true);
        if (typeof SharedArrayBuffer === "function") {
            const shared = new Uint8Array(new SharedArrayBuffer(4));
            let sharedThrew = false;
            try {
                readFileSync(shared);
            } catch (err) {
                sharedThrew = true;
                expectCode(err, "ERR_INVALID_ARG_TYPE");
            }
            assert.strictEquals(sharedThrew, true);
        }

        const stamp = 1_700_000_000;
        utimesSync(file, new Date(stamp * 1000), String(stamp));
        const afterSync = statSync(file).mtimeMs;
        assert.ok(Math.abs(afterSync - stamp * 1000) < 2000, `sync mtime ${afterSync}`);

        await callbackValue(utimes, [file, stamp + 10, stamp + 11]);
        const afterCb = statSync(file).mtimeMs;
        assert.ok(Math.abs(afterCb - (stamp + 11) * 1000) < 2000, `callback mtime ${afterCb}`);

        await fsp.utimes(file, stamp + 20, new Date((stamp + 21) * 1000));
        const afterPromise = statSync(file).mtimeMs;
        assert.ok(Math.abs(afterPromise - (stamp + 21) * 1000) < 2000, `promise mtime ${afterPromise}`);

        const copied = join(root, "copied.txt");
        await callbackValue(copyFile, [file, copied, 0]);
        assert.strictEquals(readFileSync(copied, "utf8"), "bytes");
        const renamed = join(root, "renamed.txt");
        await callbackValue(rename, [copied, renamed]);
        assert.strictEquals(fs.existsSync(copied), false);
        await callbackValue(access, [renamed]);
        await callbackValue(access, [renamed, fs.constants.F_OK]);
        const temp = await callbackValue(mkdtemp, [join(root, "td-")]);
        assert.strictEquals(statSync(temp).isDirectory(), true);
        const resolved = await callbackValue(realpath, [renamed]);
        assert.ok(resolved.endsWith("renamed.txt"));
        await callbackValue(unlink, [renamed]);
        assert.strictEquals(fs.existsSync(renamed), false);
        await callbackValue(rm, [temp, { recursive: true, force: true }]);
        assert.strictEquals(fs.existsSync(temp), false);
        accessSync(file);
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

function assertSyncThrow(fn) {
    let called = false;
    let err;
    try {
        fn(() => {
            called = true;
        });
    } catch (caught) {
        err = caught;
    }
    assert.ok(err, "expected a synchronous throw");
    assert.strictEquals(called, false, "callback must not run after a synchronous path error");
    return err;
}

test("node:fs rejects invalid UTF-8 and NUL buffer paths before use", () => {
    const invalidUtf8 = new Uint8Array([0xff, 0xfe]);
    const nulBytes = new Uint8Array([0x61, 0x00, 0x62]);

    let utf8Sync;
    try {
        readFileSync(invalidUtf8);
    } catch (err) {
        utf8Sync = err;
    }
    assert.ok(utf8Sync instanceof TypeError);
    assert.strictEquals(utf8Sync.code, "ERR_INVALID_ARG_VALUE");
    assert.strictEquals(utf8Sync.message, "path buffer contains invalid UTF-8 bytes");

    let nulSync;
    try {
        readFileSync(nulBytes);
    } catch (err) {
        nulSync = err;
    }
    assert.ok(nulSync instanceof TypeError);
    assert.strictEquals(nulSync.code, "ERR_INVALID_ARG_VALUE");
    assert.ok(String(nulSync.message).includes("NUL"));

    const utf8Cb = assertSyncThrow((cb) => readFile(invalidUtf8, cb));
    assert.ok(utf8Cb instanceof TypeError);
    assert.strictEquals(utf8Cb.code, "ERR_INVALID_ARG_VALUE");
    assert.strictEquals(utf8Cb.message, "path buffer contains invalid UTF-8 bytes");
    const nulCb = assertSyncThrow((cb) => readFile(nulBytes, cb));
    assert.ok(nulCb instanceof TypeError);
    assert.strictEquals(nulCb.code, "ERR_INVALID_ARG_VALUE");
    assert.ok(String(nulCb.message).includes("NUL"));

    let bufferErr;
    try {
        statSync(Buffer.from(invalidUtf8));
    } catch (err) {
        bufferErr = err;
    }
    assert.ok(bufferErr instanceof TypeError);
    assert.strictEquals(bufferErr.code, "ERR_INVALID_ARG_VALUE");

    let stringNul;
    try {
        readFileSync("a\0b");
    } catch (err) {
        stringNul = err;
    }
    assert.ok(stringNul);
    assert.strictEquals(stringNul.code, "EINVAL");
    assert.ok(!String(stringNul.message).includes("a\0b"));
});

test("node:fs callback APIs reject bad path types synchronously", () => {
    const badPaths = [1, null, new Uint16Array([1, 2])];
    const singlePath = [
        (path, cb) => readFile(path, cb),
        (path, cb) => writeFile(path, "x", cb),
        (path, cb) => appendFile(path, "x", cb),
        (path, cb) => stat(path, cb),
        (path, cb) => lstat(path, cb),
        (path, cb) => mkdir(path, cb),
        (path, cb) => readdir(path, cb),
        (path, cb) => access(path, cb),
        (path, cb) => rm(path, cb),
        (path, cb) => unlink(path, cb),
        (path, cb) => realpath(path, cb),
        (path, cb) => utimes(path, 1, 1, cb),
    ];
    for (const path of badPaths) {
        for (const fn of singlePath) {
            const err = assertSyncThrow((cb) => fn(path, cb));
            assert.ok(
                err.code === "ERR_INVALID_ARG_TYPE" || err.code === "ERR_INVALID_ARG_VALUE",
                `expected a path type error, got ${err && err.code}: ${err && err.message}`,
            );
        }
        const renameOld = assertSyncThrow((cb) => rename(path, "dest", cb));
        assert.strictEquals(renameOld.code, "ERR_INVALID_ARG_TYPE");
        const renameNew = assertSyncThrow((cb) => rename("src", path, cb));
        assert.strictEquals(renameNew.code, "ERR_INVALID_ARG_TYPE");
        const copySrc = assertSyncThrow((cb) => copyFile(path, "dest", cb));
        assert.strictEquals(copySrc.code, "ERR_INVALID_ARG_TYPE");
        const copyDest = assertSyncThrow((cb) => copyFile("src", path, cb));
        assert.strictEquals(copyDest.code, "ERR_INVALID_ARG_TYPE");
    }
    const prefixErr = assertSyncThrow((cb) => mkdtemp(123, cb));
    assert.ok(prefixErr instanceof TypeError);
});

test("node:fs mkdir callback is invoked with a single argument", async () => {
    const root = fs.mkdtempSync(join(tmpdir(), "vaeljs-fs-mkdir-"));
    try {
        await new Promise((resolve, reject) => {
            mkdir(join(root, "plain"), function onPlain(err) {
                try {
                    assert.strictEquals(err, null);
                    assert.strictEquals(arguments.length, 1);
                    resolve();
                } catch (e) {
                    reject(e);
                }
            });
        });
        await new Promise((resolve, reject) => {
            mkdir(join(root, "nested", "leaf"), { recursive: true }, function onRecursive(err) {
                try {
                    assert.strictEquals(err, null);
                    assert.strictEquals(arguments.length, 1);
                    resolve();
                } catch (e) {
                    reject(e);
                }
            });
        });
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("node:fs callback throw is not delivered again as an fs error", async () => {
    const root = fs.mkdtempSync(join(tmpdir(), "vaeljs-fs-throw-"));
    const file = join(root, "note.txt");
    writeFileSync(file, "alpha", "utf8");
    const previous = globalThis.queueMicrotask;
    const escaped = [];
    const wrapped = (task) => {
        previous(() => {
            try {
                task();
            } catch (err) {
                escaped.push(err);
            }
        });
    };
    let patched = false;
    try {
        globalThis.queueMicrotask = wrapped;
        patched = globalThis.queueMicrotask === wrapped;
    } catch {
        patched = false;
    }
    if (!patched) {
        globalThis.queueMicrotask = previous;
        fs.rmSync(root, { recursive: true, force: true });
        throw new Error("queueMicrotask is not patchable");
    }
    try {
        const successCalls = [];
        await new Promise((resolve, reject) => {
            const timer = delay(() => reject(new Error("success callback did not run")), 2000);
            readFile(file, "utf8", function onSuccess(err, value) {
                successCalls.push({ err, value, argc: arguments.length });
                delay(() => {
                    clearTimeout(timer);
                    resolve();
                }, 30);
                throw new Error("user-callback-throw");
            });
        });
        assert.strictEquals(successCalls.length, 1);
        assert.strictEquals(successCalls[0].err, null);
        assert.strictEquals(successCalls[0].value, "alpha");
        assert.strictEquals(escaped.length, 1);
        assert.strictEquals(escaped[0].message, "user-callback-throw");
        assert.ok(!successCalls.some((call) => call.err && call.err.message === "user-callback-throw"));

        escaped.length = 0;
        const errorCalls = [];
        await new Promise((resolve, reject) => {
            const timer = delay(() => reject(new Error("error callback did not run")), 2000);
            readFile(join(root, "missing.txt"), function onMissing(err) {
                errorCalls.push({ err, argc: arguments.length });
                delay(() => {
                    clearTimeout(timer);
                    resolve();
                }, 30);
                throw new Error("user-callback-throw");
            });
        });
        assert.strictEquals(errorCalls.length, 1);
        assert.strictEquals(errorCalls[0].err && errorCalls[0].err.code, "ENOENT");
        assert.strictEquals(escaped.length, 1);
        assert.strictEquals(escaped[0].message, "user-callback-throw");
        assert.ok(!errorCalls.some((call) => call.err && call.err.message === "user-callback-throw"));
    } finally {
        globalThis.queueMicrotask = previous;
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("node:fs callback read overloads, byte views, and descriptor cursor", async () => {
    for (const mod of [fs, Vael.getBuiltInModule("node:fs"), process.getBuiltinModule("node:fs")]) {
        for (const name of ["read", "write", "close", "fstat", "fsync", "ftruncate",
            "truncate", "symlink", "readlink", "chmod", "cp"]) {
            assert.strictEquals(typeof fsNamespace[name], "function", name);
            assert.strictEquals(mod[name], fsNamespace[name], name);
        }
    }
    assert.strictEquals(read, fs.read);
    assert.strictEquals(typeof read[promisify.custom], "function");
    const root = fs.mkdtempSync(join(tmpdir(), "vaeljs-fs-read-"));
    try {
        const path = join(root, "data");
        fs.writeFileSync(path, "abcdefghi");
        const fd = fs.openSync(path, "r");
        const buffer = Buffer.alloc(4);
        try {
            const [err, n, same] = await callbackArgs(read, fd, buffer, 1, 2, null);
            assert.strictEquals(err, null);
            assert.strictEquals(n, 2);
            assert.strictEquals(same, buffer);
            assert.strictEquals(buffer.toString(), "\0ab\0");

            const backing = new Uint8Array(6).fill(0x2e);
            const view = new DataView(backing.buffer, 1, 4);
            const positional = await callbackArgs(read, fd, view, { offset: 1, length: 2, position: 4n });
            assert.strictEquals(positional[0], null);
            assert.strictEquals(positional[1], 2);
            assert.strictEquals(positional[2], view);
            assert.strictEquals(Buffer.from(backing).toString(), "..ef..");

            // The read path must use the boot intrinsic, not a guest global.
            const originalBigInt = globalThis.BigInt;
            try {
                globalThis.BigInt = () => { throw new Error("guest BigInt called"); };
                const [error, count] = await callbackArgs(read, fd, buffer, 0, 1, 1n);
                assert.strictEquals(error, null);
                assert.strictEquals(count, 1);
                assert.strictEquals(buffer[0], 0x62);
            } finally {
                globalThis.BigInt = originalBigInt;
            }

            const typed = new Uint16Array(2);
            const sequential = await callbackArgs(read, fd, { buffer: typed, length: 2, position: -1n });
            assert.strictEquals(sequential[0], null);
            assert.strictEquals(sequential[1], 2);
            assert.strictEquals(sequential[2], typed);
            assert.strictEquals(Buffer.from(typed.buffer).toString(), "cd\0\0");

            const defaulted = await callbackArgs(read, fd, { position: 0, length: 1 });
            assert.strictEquals(defaulted[0], null);
            assert.strictEquals(defaulted[1], 1);
            assert.strictEquals(defaulted[2].length, 16384);
            assert.strictEquals(defaulted[2][0], 0x61);

            const far = await callbackArgs(read, fd, buffer, { position: 9007199254740993n });
            assert.strictEquals(far[0], null);
            assert.strictEquals(far[1], 0);
            assert.strictEquals((await callbackArgs(read, fd, buffer, { length: 0 }))[1], 0);
            assert.strictEquals((await callbackArgs(read, fd, Buffer.alloc(1)))[2][0], 0x65);
            const tail = await callbackArgs(read, fd);
            assert.strictEquals(tail[0], null);
            assert.strictEquals(tail[1], 4);
            assert.ok(Buffer.isBuffer(tail[2]));
            assert.strictEquals(tail[2].length, 16384);
            assert.strictEquals(tail[2].toString("utf8", 0, 4), "fghi");
            assert.strictEquals((await callbackArgs(read, fd))[1], 0);

            const result = await promisify(read)(fd, buffer, { position: 0, length: 3 });
            assert.strictEquals(result.bytesRead, 3);
            assert.strictEquals(result.buffer, buffer);
            assert.strictEquals(buffer.toString("utf8", 0, 3), "abc");

            if (typeof SharedArrayBuffer === "function") {
                const shared = new Uint8Array(new SharedArrayBuffer(2));
                const [error, count, original] = await callbackArgs(read, fd, shared, { position: 0 });
                assert.strictEquals(error, null);
                assert.strictEquals(count, 2);
                assert.strictEquals(original, shared);
                assert.strictEquals(shared[1], 0x62);
            }

            const badReads = [
                ["ERR_INVALID_ARG_TYPE", () => read(fd, buffer, {}, false)],
                ["ERR_INVALID_ARG_TYPE", (cb) => read("3", cb)],
                ["ERR_INVALID_ARG_TYPE", (cb) => read(fd, { buffer: new ArrayBuffer(4) }, cb)],
                ["ERR_OUT_OF_RANGE", (cb) => read(-1, cb)],
                ["ERR_OUT_OF_RANGE", (cb) => read(1.5, cb)],
                ["ERR_OUT_OF_RANGE", (cb) => read(fd, buffer, 5, 1, null, cb)],
                ["ERR_OUT_OF_RANGE", (cb) => read(fd, buffer, { offset: 1, length: 4 }, cb)],
                ["ERR_OUT_OF_RANGE", (cb) => read(fd, buffer, { length: -1 }, cb)],
                ["ERR_OUT_OF_RANGE", (cb) => read(fd, buffer, { position: 2n ** 63n }, cb)],
                ["ERR_OUT_OF_RANGE", (cb) => read(fd, buffer, { position: (1n << 63n) - 1n, length: 1 }, cb)],
                ["ERR_OUT_OF_RANGE", (cb) => read(fd, buffer, { position: Number.MAX_SAFE_INTEGER + 1 }, cb)],
                ["ERR_INVALID_ARG_TYPE", (cb) => read(fd, buffer, { position: "0" }, cb)],
            ];
            for (const [code, run] of badReads) expectCode(assertSyncThrow(run), code);
        } finally {
            await callbackValue(fs.close, [fd]);
        }
        const [error, count, original] = await callbackArgs(read, fd, buffer);
        expectCode(error, "EBADF");
        assert.strictEquals(count, 0);
        assert.strictEquals(original, buffer);
        expectCode((await callbackArgs(fs.close, fd))[0], "EBADF");
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("node:fs read coerces length without consuming bytes on zero-length reads", async () => {
    const root = fs.mkdtempSync(join(tmpdir(), "vaeljs-fs-read-length-"));
    const path = join(root, "data");
    try {
        fs.writeFileSync(path, "abcdef");
        const fd = fs.openSync(path, "r");
        const view = new Uint8Array(2);
        try {
            for (const args of [
                [view, 0, undefined, null],
                [{ buffer: view, length: null }],
                [view, view.byteLength, 0, null],
                [view, view.byteLength + 1, 0, null],
            ]) {
                const [error, count, original] = await callbackArgs(read, fd, ...args);
                assert.strictEquals(error, null);
                assert.strictEquals(count, 0);
                assert.strictEquals(original, view);
                assert.strictEquals(Buffer.from(view).toString(), "\0\0");
            }

            const [defaultError, defaultCount] =
                await callbackArgs(read, fd, { buffer: view, length: undefined });
            assert.strictEquals(defaultError, null);
            assert.strictEquals(defaultCount, 2);
            assert.strictEquals(Buffer.from(view).toString(), "ab");

            const [coercedError, coercedCount] = await callbackArgs(read, fd, view, 0, "1", null);
            assert.strictEquals(coercedError, null);
            assert.strictEquals(coercedCount, 1);
            assert.strictEquals(Buffer.from(view).toString(), "cb");

            const empty = assertSyncThrow((cb) => read(fd, new Uint8Array(0), 0, 1, null, cb));
            assert.ok(empty instanceof TypeError);
            expectCode(empty, "ERR_INVALID_ARG_VALUE");
            const invalidPosition = assertSyncThrow((cb) => read(fd, view, 0, 0, "bad", cb));
            assert.ok(invalidPosition instanceof TypeError);
            expectCode(invalidPosition, "ERR_INVALID_ARG_TYPE");
            const invalidOffset = assertSyncThrow((cb) => read(fd, view, -1, 0, null, cb));
            assert.ok(invalidOffset instanceof RangeError);
            expectCode(invalidOffset, "ERR_OUT_OF_RANGE");
            assert.strictEquals((await callbackArgs(read, fd, view, 0, 1, null))[1], 1);
            assert.strictEquals(view[0], 0x64);
        } finally {
            fs.closeSync(fd);
        }

        const unissued = assertSyncThrow((cb) => read(2 ** 40, cb));
        assert.ok(unissued instanceof RangeError);
        expectCode(unissued, "ERR_OUT_OF_RANGE");
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("node:fs sibling callbacks dispatch native operations and preserve arguments", async () => {
    const root = fs.mkdtempSync(join(tmpdir(), "vaeljs-fs-siblings-"));
    try {
        const path = join(root, "data");
        const fd = fs.openSync(path, "w+");
        const input = Buffer.from("_BC_");
        try {
            assert.strictEquals(typeof fs.write[promisify.custom], "function");
            assert.strictEquals((await callbackArgs(fs.write, fd, "a"))[1], 1);
            const positioned = await callbackArgs(fs.write, fd, input, { offset: 1, length: 2, position: 2 });
            assert.strictEquals(positioned[0], null);
            assert.strictEquals(positioned[1], 2);
            assert.strictEquals(positioned[2], input);
            assert.strictEquals((await callbackArgs(fs.write, fd, Buffer.from("!")))[1], 1);
            assert.strictEquals((await callbackArgs(fs.write, fd, input, 1, 1, 4))[1], 1);
            assert.strictEquals((await callbackArgs(fs.write, fd, input, 1))[1], 3);
            assert.strictEquals((await callbackArgs(fs.write, fd, input, 1, 1))[1], 1);
            assert.strictEquals((await callbackArgs(fs.write, fd, "z", 3))[1], 1);
            const result = await promisify(fs.write)(fd, "7879", 4, "hex");
            assert.strictEquals(result.bytesWritten, 2);
            assert.strictEquals(result.buffer, "7879");
            assert.strictEquals(fs.readFileSync(path, "utf8"), "a!Bzxy");
            const viewResult = await promisify(fs.write)(fd, input, { offset: 1, length: 1, position: 0 });
            assert.strictEquals(viewResult.bytesWritten, 1);
            assert.strictEquals(viewResult.buffer, input);
            assert.strictEquals(fs.readFileSync(path, "utf8"), "B!Bzxy");
            assert.strictEquals((await callbackArgs(fs.fsync, fd)).length, 1);
            assert.strictEquals((await callbackValue(fs.fstat, [fd, {}])).size, 6);
            assert.strictEquals((await callbackValue(fs.fstat, [fd, { bigint: false }])).size, 6);
            for (const run of [
                (cb) => fs.fstat(fd, { bigint: true }, cb),
                () => fs.fstatSync(fd, { bigint: true }),
            ]) {
                const error = assertSyncThrow(run);
                assert.ok(error instanceof TypeError);
                expectCode(error, "ERR_NOT_IMPLEMENTED");
            }
            await callbackValue(fs.ftruncate, [fd, 2]);
            assert.strictEquals((await callbackValue(fs.fstat, [fd])).size, 2);
            await callbackValue(fs.ftruncate, [fd]);
            assert.strictEquals(fs.fstatSync(fd).size, 0);
        } finally {
            await callbackValue(fs.close, [fd]);
        }
        const [err, count, original] = await callbackArgs(fs.write, fd, input);
        expectCode(err, "EBADF");
        assert.strictEquals(count, 0);
        assert.strictEquals(original, input);
        expectCode((await callbackArgs(fs.fstat, fd))[0], "EBADF");

        fs.writeFileSync(path, "abcd");
        const copy = join(root, "copy");
        const filtered = join(root, "filtered");
        await callbackValue(fs.cp, [path, copy]);
        let filterCalled = false;
        await callbackValue(fs.cp, [path, filtered, { async filter(src, dest) {
            filterCalled = true;
            return src === path && dest === filtered;
        } }]);
        assert.strictEquals(filterCalled, true);
        assert.strictEquals(fs.readFileSync(copy, "utf8"), "abcd");
        assert.strictEquals(fs.readFileSync(filtered, "utf8"), "abcd");
        const skipped = join(root, "skipped");
        await callbackValue(fs.cp, [path, skipped, { filter: async () => false }]);
        const invalidFilter = assertSyncThrow(() => fs.cpSync(path, skipped, { filter: async () => false }));
        assert.ok(invalidFilter instanceof TypeError);
        expectCode(invalidFilter, "ERR_INVALID_RETURN_VALUE");
        assert.strictEquals(fs.existsSync(skipped), false);
        await callbackValue(fs.truncate, [copy, 2]);
        assert.strictEquals(fs.readFileSync(copy, "utf8"), "ab");
        await callbackValue(fs.truncate, [copy]);
        assert.strictEquals(fs.statSync(copy).size, 0);
        await callbackValue(fs.chmod, [path, "600"]);
        if (process.platform !== "win32") assert.strictEquals(fs.statSync(path).mode & 0o777, 0o600);

        const link = join(root, "link");
        try {
            await callbackValue(fs.symlink, [path, link, "file"]);
            assert.strictEquals(await callbackValue(fs.readlink, [link]), path);
            const raw = await callbackValue(fs.readlink, [link, { encoding: "buffer" }]);
            assert.ok(Buffer.isBuffer(raw));
            assert.strictEquals(raw.toString(), path);
        } catch (error) {
            // Windows may require developer mode or elevation to create links.
            if (process.platform !== "win32" || !["EPERM", "EACCES"].includes(error.code)) throw error;
        }
        for (const run of [
            () => fs.fstat(fd), () => fs.fsync(fd), () => fs.ftruncate(fd),
            () => fs.truncate(path), () => fs.symlink(path, link),
            () => fs.readlink(link), () => fs.chmod(path, 0o600), () => fs.cp(path, copy),
        ]) assertMissingCallback(run);
        expectCode(assertSyncThrow((cb) => fs.ftruncate(fd, "2", cb)), "ERR_INVALID_ARG_TYPE");
        expectCode(assertSyncThrow((cb) => fs.symlink(path, link, "bad", cb)), "ERR_INVALID_ARG_VALUE");
        expectCode(assertSyncThrow((cb) => fs.readlink(link, "invalid-encoding", cb)), "ERR_UNKNOWN_ENCODING");
        expectCode(assertSyncThrow((cb) => fs.cp(path, copy, { filter: true }, cb)), "ERR_INVALID_ARG_TYPE");
        expectCode(assertSyncThrow((cb) => fs.cp(path, copy, { recursive: "yes" }, cb)), "ERR_INVALID_ARG_TYPE");
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("node:fs callback options and results ignore inherited properties", async () => {
    const root = fs.mkdtempSync(join(tmpdir(), "vaeljs-fs-options-"));
    try {
        const path = join(root, "data");
        fs.writeFileSync(path, "fixture");
        const tree = join(root, "tree");
        const copy = join(root, "copy");
        fs.mkdirSync(tree);
        fs.writeFileSync(join(tree, "entry"), "copy me");
        const fd = fs.openSync(path, "r");
        const readAsync = promisify(read);
        let touched = false;
        const inherited = () => {
            touched = true;
            throw new Error("inherited property consulted");
        };
        try {
            Object.defineProperty(Object.prototype, "offset", { configurable: true, get: inherited });
            Object.defineProperty(Object.prototype, "then", { configurable: true, get: inherited });
            Object.defineProperty(Object.prototype, "size", { configurable: true, set: inherited });
            Object.defineProperty(Object.prototype, "force", { configurable: true, get: inherited });
            const result = await readAsync(fd, Buffer.alloc(2), { length: 2 });
            assert.strictEquals(result.buffer.toString(), "fi");
            assert.strictEquals(result.bytesRead, 2);
            const [err, stats] = await callbackArgs(fs.fstat, fd);
            assert.strictEquals(err, null);
            assert.strictEquals(stats.size, 7);
            assert.strictEquals((await fsp.stat(path)).size, 7);
            for (const recursive of [false, true]) {
                const [listError, names] = await callbackArgs(fs.readdir, tree, { recursive });
                assert.strictEquals(listError, null);
                assert.strictEquals(names.join(","), "entry");
            }
            const [copyError] = await callbackArgs(fs.cp, tree, copy, { recursive: true, filter: () => true });
            assert.strictEquals(copyError, null);
        } finally {
            delete Object.prototype.offset;
            delete Object.prototype.then;
            delete Object.prototype.size;
            delete Object.prototype.force;
            fs.closeSync(fd);
        }
        assert.strictEquals(touched, false);
        assert.strictEquals(fs.readFileSync(join(copy, "entry"), "utf8"), "copy me");
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});
