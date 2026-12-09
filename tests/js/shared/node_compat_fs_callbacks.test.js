import test from "vael:test";
import assert from "vael:assert";
import { Buffer } from "node:buffer";
import fs, {
    access,
    accessSync,
    appendFile,
    copyFile,
    lstat,
    mkdir,
    mkdtemp,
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
