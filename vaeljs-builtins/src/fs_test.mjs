import test from "node:test";
import assert from "node:assert/strict";
import { lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { types } from "node:util";
import { posix, win32 } from "node:path";

const source = name => readFileSync(new URL(name, import.meta.url), "utf8");
const install = Function(source("fs_glob.js") + "\n" + source("fs.js") + "\nreturn installFs;")();
const inventory = [...source("fs.rs").split("pub const JS_EXPORTS")[1].split("];")[0].matchAll(/"(\w+)"/g)].map(match => match[1]);
const encoder = new TextEncoder();
const encode = value => encoder.encode(value);
const code = name => Object.assign(new Error("Fake backend failure"), { code: "VAEL_FS_" + name });
const coded = name => error => error.code === "VAEL_FS_" + name;
const metadata = (kind, identity = "1", size = 0) => ({
    isFile: kind === "file", isDirectory: kind === "dir", isSymlink: kind === "link",
    size, dev: 0, ino: 1, mode: null, nlink: 1, uid: null, gid: null,
    rdev: null, blksize: null, blocks: null, isBlockDevice: false,
    isCharDevice: false, isFifo: false, isSocket: false, readonly: false,
    modifiedMs: 1000, accessedMs: 2000, createdMs: 3000, identity,
});
const urlGetters = Object.fromEntries(["protocol", "username", "password", "hostname", "port", "pathname", "search", "hash"].map(
    name => [name, Object.getOwnPropertyDescriptor(URL.prototype, name).get],
));
const abortedGetter = Object.getOwnPropertyDescriptor(AbortSignal.prototype, "aborted").get;
const reasonGetter = Object.getOwnPropertyDescriptor(AbortSignal.prototype, "reason").get;
const dateGetter = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, "byteLength").get;
const typedPrototype = Object.getPrototypeOf(Uint8Array.prototype);
const typedBuffer = Object.getOwnPropertyDescriptor(typedPrototype, "buffer").get;
const typedOffset = Object.getOwnPropertyDescriptor(typedPrototype, "byteOffset").get;
const typedLength = Object.getOwnPropertyDescriptor(typedPrototype, "byteLength").get;
const sizeOf = Function.prototype.call.bind(typedLength);
const typedSet = Function.prototype.call.bind(Uint8Array.prototype.set);
test("native paths preserve symlink parent components in sync and async operations", async () => {
    for (const suffix of ["Sync", ""]) {
        const f = fixture();
        f.file("marker", "ok");
        for (const raw of ["alias/../marker", "/root/alias/../marker"]) {
            for (const op of ["readTextFile", "rm", "move", "writeFile"]) {
                const args = op === "move" ? [raw, raw + "-dest"] :
                    op === "writeFile" ? [raw, encode("ok")] : [raw];
                await f.fs[op + suffix](...args);
                const request = f.effects.filter(([name]) => name === op).at(-1)[1];
                const expected = suffix || raw.startsWith("/") ? raw : "/root/" + raw;
                assert.equal(request.path, expected);
                if (op === "move") assert.equal(request.to, expected + "-dest");
            }
        }
    }
});
test("native async path anchoring preserves Windows drive and UNC suffixes", async () => {
    const f = fixture();
    let cwd = "C:\\root";
    const fs = install({
        ...f.host, isWindows: true, path: { ...win32, stripTrailing: f.host.path.stripTrailing },
        sync: () => cwd,
        async(op, request) { f.effects.push([op, request]); },
    });
    for (const [raw, expected] of [
        ["C:/alias/../marker", "C:/alias/../marker"],
        ["\\\\server\\share\\alias\\..\\marker", "\\\\server\\share\\alias\\..\\marker"],
        ["c:alias/../marker", "C:\\root\\alias/../marker"],
        ["D:alias/../marker", "D:\\alias/../marker"],
        ["\\alias/../marker", "C:\\alias/../marker"],
        ["alias/../marker", "C:\\root\\alias/../marker"],
    ]) {
        await fs.move(raw, raw + "-dest");
        const [, request] = f.effects.at(-1);
        assert.equal(request.path, expected);
        assert.equal(request.to, expected + "-dest");
    }
    cwd = "\\\\server\\share\\root";
    await fs.symlink("alias/../marker", "\\new-link");
    const [, request] = f.effects.at(-1);
    assert.equal(request.path, "alias/../marker");
    assert.equal(request.to, "\\\\server\\share\\new-link");
});
test("walk validates raw roots before lexical normalization", async () => {
    for (const raw of ["../root", "a/../root"]) {
        const f = fixture();
        const sync = f.host.sync;
        f.host.sync = (op, request) => {
            if (op === "lstat" && /(?:^|\/)\.\.(?:\/|$)/.test(request.path)) throw code("INVALID_PATH");
            return sync(op, request);
        };
        f.host.async = async (op, request) => f.host.sync(op, request);
        assert.throws(() => f.fs.walkSync(raw).next(), coded("INVALID_PATH"));
        await assert.rejects(f.fs.walk(raw).next(), coded("INVALID_PATH"));
    }
});
test("walk enumerates and emits native symlink-parent paths", { skip: process.platform === "win32" }, async () => {
    const base = mkdtempSync(posix.join(tmpdir(), "vael-walk-"));
    try {
        for (const dir of ["sub/target", "other/deep", "other/target"]) {
            mkdirSync(base + "/" + dir, { recursive: true });
        }
        symlinkSync("../other/deep", base + "/sub/link");
        writeFileSync(base + "/sub/target/from_lexical.txt", "lexical");
        writeFileSync(base + "/other/target/from_real.txt", "real");
        const f = fixture();
        const lookups = [];
        let cwd = base;
        function sync(op, request) {
            switch (op) {
                case "cwd": return cwd;
                case "lstat": {
                    lookups.push(request.path);
                    let info;
                    try { info = lstatSync(request.path); }
                    catch (error) { if (error.code === "ENOENT") throw code("NOT_FOUND"); throw error; }
                    return metadata(info.isDirectory() ? "dir" : "file");
                }
                case "directoryOpen": return readdirSync(request.path, { withFileTypes: true });
                case "directoryRead": return request.cursor.splice(0, request.limit).map(entry => ({
                    name: entry.name, ...metadata(entry.isDirectory() ? "dir" : "file"),
                }));
                case "directoryClose": return;
                case "readTextFile": return readFileSync(request.path);
                default: throw Error("Unexpected operation: " + op);
            }
        }
        const fs = install({ ...f.host, sync, async: async (op, request) => sync(op, request) });
        const root = base + "/sub/link/../target";
        const child = root + "/from_real.txt";
        for (const isSync of [true, false]) {
            lookups.length = 0;
            const absolute = isSync ? [...fs.walkSync(root + "//")] : await collect(fs.walk(root + "//"));
            assert.deepEqual(paths(absolute), [root, child]);
            assert.deepEqual(lookups, [root + "//", root + "//from_real.txt"]);
            assert.equal(fs.readTextFileSync(absolute[1].path), "real");

            // Construction is lazy; changes after the first advance must not retarget children.
            cwd = base + "/sub";
            const relative = isSync ? fs.walkSync("sub/link/../target") : fs.walk("sub/link/../target");
            cwd = base;
            assert.equal((await relative.next()).value.path, "sub/link/../target");
            cwd = base + "/sub";
            const tail = isSync ? [...relative] : await collect(relative);
            assert.deepEqual(paths(tail), ["sub/link/../target/from_real.txt"]);

            const missing = base + "/sub/link/../missing";
            const walkError = error => error instanceof fs.WalkError &&
                error.root === missing && error.cause instanceof fs.NotFoundError && coded("NOT_FOUND")(error);
            if (isSync) assert.throws(() => fs.walkSync(missing).next(), walkError);
            else await assert.rejects(fs.walk(missing).next(), walkError);
        }
    } finally { rmSync(base, { recursive: true, force: true }); }
});
test("options reject re-prototyped exotics without consulting toStringTag", () => {
    const f = fixture();
    for (const value of [[], new Date(), /x/, new Map(), new Set(), new Error(), Promise.resolve(), new Number(1), new ArrayBuffer(0)]) {
        Object.setPrototypeOf(value, Object.prototype);
        assert.throws(() => f.fs.openSync("x", value), TypeError);
    }
    let touched = 0;
    const value = Object.create(null, { [Symbol.toStringTag]: { get() { touched++; throw new Error(); } } });
    assert.throws(() => f.fs.openSync("x", value), TypeError);
    assert.equal(touched, 0);
});
test("glob rejects oversized UTF-16 before encoding", () => {
    let encoded = false;
    const compile = Function(source("fs_glob.js") + "\nreturn createFsGlob;")()(
        code, () => { encoded = true; throw new Error("must not encode"); }, false);
    assert.throws(() => compile("x".repeat(16385), {}, { work: 0 }), coded("TOO_LARGE"));
    assert.equal(encoded, false);
    const compileUtf8 = Function(source("fs_glob.js") + "\nreturn createFsGlob;")()(code, encode, false);
    assert.throws(() => compileUtf8("é".repeat(8193), {}, { work: 0 }), coded("TOO_LARGE"));
});
function fixture() {
    const nodes = new Map([["/", { kind: "dir" }], ["/root", { kind: "dir" }]]);
    const effects = [];
    const resources = new Set();
    const cursors = new Set();
    let beforeAsync = async () => {};
    let afterAsync = async () => {};
    let subscriptions = 0;
    let acquiredReaders = 0;
    let partial = 3;
    const normalize = (...values) => posix.resolve("/root", ...values);
    function node(pathname, follow = false, seen = new Set()) {
        const key = normalize(pathname);
        let entry = nodes.get(key);
        if (!entry) {
            // Resolve ancestor links even for lstat (terminal link is preserved).
            let parent = posix.dirname(key);
            while (parent !== "/") {
                const ancestor = nodes.get(parent);
                if (ancestor?.kind === "link") {
                    if (seen.has(parent)) throw code("IO");
                    seen.add(parent);
                    return node(posix.join(ancestor.target, posix.relative(parent, key)), follow, seen);
                }
                parent = posix.dirname(parent);
            }
        }
        if (!entry) throw code("NOT_FOUND");
        if (entry.error) throw code(entry.error);
        if (entry.kind === "link" && follow) {
            if (seen.has(key)) throw code("IO");
            seen.add(key);
            return node(entry.target, true, seen);
        }
        return [key, entry];
    }
    function buildWalk(rootKey, requestPath, options) {
        const maxDepth = Math.min(Number(options.maxDepth ?? 64), 64);
        const follow = !!options.followSymlinks;
        const canonicalize = follow && options.canonicalize !== false;
        const out = [];
        let count = 0;
        const prefixOf = parent => parent.endsWith("/") ? parent : parent + "/";
        function visit(key, display, depth, seen) {
            count += 1;
            if (count > 65536) throw code("TOO_LARGE");
            const entry = nodes.get(key);
            if (!entry) return;
            const isLink = entry.kind === "link";
            const isDir = entry.kind === "dir";
            out.push({
                path: display,
                name: posix.basename(display.replace(/\/+$/, "")) || display,
                isFile: entry.kind === "file",
                isDirectory: isDir,
                isSymlink: isLink && !follow,
            });
            if (depth >= maxDepth) return;
            if (isLink && follow) {
                const targetKey = node(entry.target, true)[0];
                if (seen.has(targetKey)) {
                    if (!canonicalize) {
                        out[out.length - 1] = {
                            path: display,
                            name: posix.basename(display) || display,
                            isFile: false,
                            isDirectory: false,
                            isSymlink: true,
                        };
                    } else {
                        out.pop();
                    }
                    return;
                }
                seen.add(targetKey);
                if (canonicalize) out[out.length - 1].path = targetKey;
                const target = nodes.get(targetKey);
                if (target?.kind === "dir" && depth < maxDepth) {
                    const children = [];
                    for (const name of nodes.keys()) {
                        if (posix.dirname(name) === targetKey) children.push(name);
                    }
                    children.sort();
                    const childDisplay = canonicalize ? targetKey : display;
                    for (const child of children) {
                        visit(child, prefixOf(childDisplay) + posix.basename(child), depth + 1, seen);
                    }
                }
                return;
            }
            if (!isDir) return;
            const children = [];
            for (const name of nodes.keys()) {
                if (posix.dirname(name) === key) children.push(name);
            }
            children.sort();
            for (const child of children) {
                visit(child, prefixOf(display) + posix.basename(child), depth + 1, seen);
            }
        }
        visit(rootKey, requestPath, 0, new Set());
        return out;
    }
    function sync(op, request) {
        effects.push([op, request]);
        if (op === "cwd") return "/root";
        if (op === "uid" || op === "gid") return null;
        if (op === "umask") return 0o22;
        if (op === "directoryOpen") {
            const [key, entry] = node(request.path, true);
            if (entry.kind !== "dir") throw code("NOT_A_DIRECTORY");
            const cursor = { entries: [], offset: 0 };
            for (const [name, child] of nodes) {
                if (name !== key && posix.dirname(name) === key) {
                    if (cursor.entries.length >= request.limit) throw code("TOO_LARGE");
                    cursor.entries.push({ name: posix.basename(name), ...metadata(child.kind, name) });
                }
            }
            cursors.add(cursor);
            return cursor;
        }
        if (op === "directoryRead") {
            const cursor = request.cursor;
            if (request.limit === 0 && cursor.offset < cursor.entries.length) throw code("TOO_LARGE");
            const entries = cursor.entries.slice(cursor.offset, cursor.offset + request.limit);
            cursor.offset += entries.length;
            return entries;
        }
        if (op === "directoryClose") { cursors.delete(request.cursor); return; }
        if (op === "stat" || op === "lstat") {
            const [key, entry] = node(request.path, op === "stat");
            return metadata(entry.kind, key, entry.data?.length ?? 0);
        }
        if (op === "realpath") return node(request.path, true)[0];
        if (op === "open" || op === "create") {
            const pathname = normalize(request.path);
            let entry = nodes.get(pathname);
            if (!entry) {
                if (!request.options.create && !request.options.createNew) throw code("NOT_FOUND");
                entry = { kind: "file", data: new Uint8Array() }; nodes.set(pathname, entry);
            } else if (request.options.createNew) throw code("ALREADY_EXISTS");
            if (entry.kind === "dir") throw code("IS_A_DIRECTORY");
            if (request.options.truncate) entry.data = new Uint8Array();
            const token = { entry, offset: request.options.append ? sizeOf(entry.data) : 0, options: request.options };
            resources.add(token);
            return token;
        }
        if (op === "readFile" || op === "readTextFile") {
            const data = node(request.path, true)[1].data;
            if (sizeOf(data) > (request.options.maxBytes ?? Infinity)) throw code("TOO_LARGE");
            return data.slice();
        }
        if (op === "writeFile" || op === "writeTextFile" || op === "writeFileAtomic") {
            nodes.set(normalize(request.path), { kind: "file", data: request.data.slice() }); return;
        }
        if (op === "isDir" || op === "isFile") {
            try { return node(request.path, true)[1].kind === (op === "isDir" ? "dir" : "file"); }
            catch (error) { if (["VAEL_FS_NOT_FOUND", "VAEL_FS_NOT_A_DIRECTORY"].includes(error.code)) return false; throw error; }
        }
        if (op === "readlink") return node(request.path)[1].target;
        return undefined;
    }
    function resourceSync(token, op, request) {
        if (!resources.has(token)) throw code("BAD_RESOURCE");
        effects.push(["resource:" + op, request]);
        if (op === "close") { resources.delete(token); return; }
        if (op === "read") {
            const data = token.entry.data;
            if (!request.length) return new Uint8Array();
            if (token.offset === sizeOf(data)) return null;
            const chunk = data.slice(token.offset, token.offset + request.length);
            token.offset += sizeOf(chunk);
            return chunk;
        }
        if (op === "write") {
            const length = Math.min(partial, sizeOf(request.data));
            const data = new Uint8Array(Math.max(sizeOf(token.entry.data), token.offset + length));
            data.set(token.entry.data);
            data.set(request.data.subarray(0, length), token.offset);
            token.entry.data = data;
            token.offset += length;
            return length;
        }
        if (op === "stat") return metadata("file", "1", token.entry.data.length);
        if (op === "isTerminal") return false;
        return undefined;
    }
    const host = {
        isProxy: types.isProxy,
        isOrdinaryObject: value => !types.isProxy(value) && !Array.isArray(value) &&
            !ArrayBuffer.isView(value) && !types.isDate(value) && !types.isRegExp(value) &&
            !types.isMap(value) && !types.isSet(value) && !types.isNativeError(value) &&
            !types.isPromise(value) && !types.isBoxedPrimitive(value) &&
            !types.isAnyArrayBuffer(value),
        isWindows: false,
        path: { ...posix, resolve: normalize, stripTrailing: value => value === "/" ? value : value.replace(/\/+$/, "") },
        ReadableStream, WritableStream, disposeSymbol: Symbol.dispose,
        asyncDisposeSymbol: typeof Symbol.asyncDispose === "symbol" ? Symbol.asyncDispose : null,
        urlParts(value) {
            try { return Object.fromEntries(Object.entries(urlGetters).map(([key, getter]) => [key, Reflect.apply(getter, value, [])])); }
            catch { return null; }
        },
        signalState(value) {
            try { return { aborted: Reflect.apply(abortedGetter, value, []), reason: Reflect.apply(reasonGetter, value, []) }; }
            catch { return null; }
        },
        subscribe(signal, callback) {
            subscriptions++;
            EventTarget.prototype.addEventListener.call(signal, "abort", callback);
            return () => {
                subscriptions--;
                EventTarget.prototype.removeEventListener.call(signal, "abort", callback);
            };
        },
        bytes(value, copy) {
            if (types.isProxy(value) || !types.isUint8Array(value)) throw new TypeError("Expected private bytes");
            const buffer = Reflect.apply(typedBuffer, value, []);
            if (types.isSharedArrayBuffer(buffer)) throw new TypeError("Shared buffer");
            Reflect.apply(dateGetter, buffer, []);
            if (buffer.resizable) throw new TypeError("Resizable buffer");
            // Intrinsic construction rejects detached buffers, including empty.
            const alias = new Uint8Array(buffer, Reflect.apply(typedOffset, value, []), Reflect.apply(typedLength, value, []));
            if (!copy) return alias;
            const snapshot = new Uint8Array(Reflect.apply(typedLength, alias, []));
            typedSet(snapshot, alias);
            return snapshot;
        },
        streamReader(value, acquire) {
            // Prototype's locked getter brands, never user properties.
            try { Reflect.apply(Object.getOwnPropertyDescriptor(ReadableStream.prototype, "locked").get, value, []); }
            catch { return null; }
            if (!acquire) return true;
            acquiredReaders++;
            const reader = ReadableStream.prototype.getReader.call(value);
            return {
                read: reader.read.bind(reader), cancel: reader.cancel.bind(reader),
                releaseLock: reader.releaseLock.bind(reader),
            };
        },
        encode,
        decode(value) {
            try { return new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(value); }
            catch { throw code("INVALID_UTF8"); }
        },
        sync,
        async: async (op, request, cancel) => {
            await beforeAsync(op, request, cancel);
            const result = sync(op, request);
            await afterAsync(op, request, cancel);
            return result;
        },
        resourceSync,
        resourceAsync: async (token, op, request, cancel) => {
            await beforeAsync("resource:" + op, request, cancel);
            const result = resourceSync(token, op, request);
            await afterAsync("resource:" + op, request, cancel);
            return result;
        },
        registerResource() {},
    };
    const fs = install(host);
    return {
        fs, nodes, effects, resources, cursors, host,
        file(name, value = name) { nodes.set(normalize(name), { kind: "file", data: typeof value === "string" ? encode(value) : value }); },
        dir(name) { nodes.set(normalize(name), { kind: "dir" }); },
        link(name, target) { nodes.set(normalize(name), { kind: "link", target: normalize(target) }); },
        get subscriptions() { return subscriptions; },
        get acquiredReaders() { return acquiredReaders; },
        set before(value) { beforeAsync = value; },
        set after(value) { afterAsync = value; },
        set partial(value) { partial = value; },
    };
}
const collect = async iterable => { const result = []; for await (const value of iterable) result.push(value); return result; };
const paths = entries => entries.map(entry => entry.path);
const stream = chunks => new ReadableStream({ start(controller) { for (const chunk of chunks) controller.enqueue(chunk); controller.close(); } });

test("inventory: 87 sorted frozen own values, 24 type-only names, ESM identity", async () => {
    const { fs } = fixture();
    assert.equal(inventory.length, 87);
    assert.deepEqual(Object.keys(fs), inventory);
    assert.ok(Object.isFrozen(fs));
    for (const name of ["default", "FsFile", "exists", "existsSync", "remove", "readDir", "copy", "copySync", "utime", "utimeSync", "isdir", "isdirSync", "isfile", "isfileSync"]) assert.equal(name in fs, false);
    const typesList = [...source("fs.rs").split("pub const TYPE_EXPORTS")[1].split("];")[0].matchAll(/"(\w+)"/g)];
    assert.equal(typesList.length, 24);
    globalThis.Vael = { getBuiltInModule: () => fs };
    try {
        const namespace = await import(new URL("fs.esm.js", import.meta.url).href);
        assert.deepEqual(Object.keys(namespace), inventory);
        for (const name of inventory) assert.equal(namespace[name], fs[name]);
    } finally { delete globalThis.Vael; }
});
test("predicates: primitives, own foreign codes, inherited getters, proxies and revoked proxies", () => {
    const { fs } = fixture();
    let traps = 0;
    const handler = { get() { traps++; }, getOwnPropertyDescriptor() { traps++; }, getPrototypeOf() { traps++; } };
    const revoked = Proxy.revocable({}, handler); revoked.revoke();
    const inherited = Object.create({ get code() { traps++; throw Error("trap"); } });
    const getter = { get code() { traps++; throw Error("trap"); } };
    for (const predicate of [fs.isNotFoundError, fs.isAlreadyExistsError, fs.isPermissionDeniedError]) {
        for (const value of [null, undefined, false, 1, "ENOENT", Symbol(), inherited, getter, new Proxy({}, handler), new Proxy(new Proxy({}, handler), handler), revoked.proxy]) {
            assert.equal(predicate(value), false);
        }
    }
    for (const [name, values] of [["isNotFoundError", ["ENOENT", "VAEL_FS_NOT_FOUND"]],
        ["isAlreadyExistsError", ["EEXIST", "VAEL_FS_ALREADY_EXISTS"]],
        ["isPermissionDeniedError", ["EACCES", "EPERM", "VAEL_FS_PERMISSION_DENIED"]]]) {
        for (const value of values) assert.equal(fs[name](Object.assign(new Error(), { code: value })), true);
    }
    assert.equal(traps, 0);
});
test("classes: private brands survive code/prototype mutation and hostile hasInstance", () => {
    const { fs } = fixture();
    for (const [Class, predicate, expected] of [[fs.NotFoundError, fs.isNotFoundError, "VAEL_FS_NOT_FOUND"],
        [fs.AlreadyExistsError, fs.isAlreadyExistsError, "VAEL_FS_ALREADY_EXISTS"]]) {
        const cause = new Error();
        class Child extends Class {}
        const error = new Child("message", cause);
        assert.equal(error.code, expected);
        assert.equal(error.cause, cause);
        assert.ok(error instanceof Error);
        error.code = "changed"; Object.setPrototypeOf(error, null);
        Object.defineProperty(Class, Symbol.hasInstance, { configurable: true, value() { throw Error("trap"); } });
        assert.equal(predicate(error), true);
        assert.equal(predicate(Object.create(Class.prototype)), false);
        delete Class[Symbol.hasInstance];
    }
    const wrapped = new fs.WalkError({ code: "VAEL_FS_NOT_FOUND" }, "/root");
    assert.ok(fs.isNotFoundError(wrapped));
    assert.ok(!(wrapped instanceof fs.NotFoundError));
    assert.equal(new fs.WalkError({ code: "ENOENT" }, "/root").code, "VAEL_FS_IO");
    assert.equal(new fs.SubdirectoryMoveError("src", "dest").code, "VAEL_FS_INVALID_ARGUMENT");
});
test("host failures: realm NotFoundError and AlreadyExistsError", async () => {
    const { fs, file } = fixture(); file("a");
    assert.throws(() => fs.statSync("missing"), fs.NotFoundError);
    await assert.rejects(fs.stat("missing"), fs.NotFoundError);
    assert.throws(() => fs.openSync("a", { write: true, createNew: true }), fs.AlreadyExistsError);
});
test("strict options: rejects every hostile descriptor without executing traps", async () => {
    const f = fixture(); let traps = 0;
    const invalid = [null, [], new Date(), () => {}, { unknown: true },
        Object.defineProperty({}, "maxBytes", { value: 1 }),
        { get maxBytes() { traps++; return 1; } }, { [Symbol()]: 1 },
        new Proxy({}, { getPrototypeOf() { traps++; }, ownKeys() { traps++; } }),
        Object.create({})];
    for (const options of invalid) {
        assert.throws(() => f.fs.readFileSync("a", options), TypeError);
        let pending;
        assert.doesNotThrow(() => { pending = f.fs.readFile("a", options); });
        await assert.rejects(pending, TypeError);
    }
    assert.equal(traps, 0);
    assert.equal(f.effects.length, 0);
    const opts = Object.freeze(Object.assign(Object.create(null), { maxBytes: undefined }));
    f.file("a"); f.fs.readFileSync("a", opts);
    assert.equal(opts.maxBytes, undefined);
});
test("paths: branded URLs without public global URL; strict local file policy", async () => {
    const f = fixture(); f.file("a");
    const valid = new URL("file://localhost/root/a");
    const invalid = ["https://example.invalid/a", "file://remote/a", "file:///a?x", "file:///a#x", "file:///a%2fb", "file:///a%5Cb", "file:///a%00", "file:///a%ff", "file:///a%"];
    const urls = invalid.map(value => new URL(value));
    const saved = globalThis.URL;
    try {
        globalThis.URL = undefined;
        assert.equal(f.fs.readTextFileSync(valid), "a");
        assert.equal(await f.fs.readTextFile(valid), "a");
        for (const url of urls) assert.throws(() => f.fs.statSync(url), coded("INVALID_PATH"));
        for (const value of [{ href: "file:///root/a" }, new Proxy(valid, {}), 1]) assert.throws(() => f.fs.statSync(value), TypeError);
    } finally { globalThis.URL = saved; }
    for (const path of ["", "\0", "\ud800", "\udc00"]) assert.throws(() => f.fs.statSync(path), coded("INVALID_PATH"));
});
test("paths: no-follow stripping and terminal-dot refusal", () => {
    const f = fixture(); f.file("a");
    f.fs.lstatSync("a///");
    assert.equal(f.effects.at(-1)[1].path, "a");
    for (const op of ["rmSync", "lstatSync"]) assert.throws(() => f.fs[op]("a/."), coded("INVALID_PATH"));
    for (const path of ["a/", "a/."]) assert.throws(() => f.fs.writeFileAtomicSync(path, "text"), coded("INVALID_PATH"));
    f.file("backslash\\.");
    assert.equal(f.fs.lstatSync("backslash\\.").isFile, true);
    assert.doesNotThrow(() => f.fs.writeFileAtomicSync("backslash\\", "text"));
});
test("numeric and semantic validation: ranges, contradictory flags, strict arity", async () => {
    const f = fixture();
    for (const value of [-1, Infinity, NaN, 1.5, 2 ** 53]) assert.throws(() => f.fs.truncateSync("a", value), RangeError);
    assert.throws(() => f.fs.chmodSync("a", "1"), TypeError);
    assert.throws(() => f.fs.chownSync("a", 0xffffffff, null), RangeError);
    assert.throws(() => f.fs.utimesSync("a", new Date(NaN), 0), RangeError);
    assert.throws(() => f.fs.utimesSync("a", 1e11 + 1, 0), RangeError);
    f.fs.utimesSync("a", new Date(2500), 3);
    assert.equal(f.effects.at(-1)[1].atime, 2.5);
    for (const opts of [{ read: false }, { truncate: true }, { create: true }, { append: true, createNew: true }, { write: true, append: true, truncate: true }]) {
        assert.throws(() => f.fs.openSync("a", opts), coded("INVALID_ARGUMENT"));
    }
    assert.throws(() => f.fs.writeFileSync("a", new Uint8Array(), { append: true, createNew: true }), coded("INVALID_ARGUMENT"));
    await assert.rejects(f.fs.stat(), TypeError);
    assert.throws(() => f.fs.statSync("a", 1), TypeError);
});
test("metadata: frozen rich snapshots and fresh real Dates", async () => {
    const f = fixture(); f.file("a");
    const a = f.fs.statSync("a"), b = await f.fs.lstat("a");
    assert.ok(Object.isFrozen(a));
    assert.equal(Object.keys(a).length, 22);
    assert.ok(a.mtime instanceof Date);
    assert.equal(a.mtime.getTime(), 1000);
    assert.equal(a.atime.getTime(), 2000);
    assert.equal(a.birthtime.getTime(), 3000);
    assert.notEqual(a.mtime, b.mtime);
    for (const name of ["dev", "ino", "mode", "nlink", "uid", "gid", "rdev", "blksize", "blocks", "isBlockDevice", "isCharDevice", "isFifo", "isSocket", "modifiedMs", "readonly"]) assert.ok(Object.hasOwn(a, name));
});
test("text: strict UTF-8 and surrogates, BOM preservation, scalar snapshots/maxBytes", async () => {
    const f = fixture(); f.file("a", new Uint8Array([0xef, 0xbb, 0xbf, 0x61]));
    assert.equal(f.fs.readTextFileSync("a"), "\ufeffa");
    f.file("bad", new Uint8Array([0xff]));
    assert.throws(() => f.fs.readTextFileSync("bad"), coded("INVALID_UTF8"));
    await assert.rejects(f.fs.writeTextFile("new", "\ud800"), coded("INVALID_UTF8"));
    assert.equal(f.nodes.has("/root/new"), false);
    for (const method of ["writeTextFile", "writeTextFileSync"]) {
        if (method.endsWith("Sync")) assert.throws(() => f.fs[method]("x", new Uint8Array()), TypeError);
        else await assert.rejects(f.fs[method]("x", new Uint8Array()), TypeError);
    }
    const bytes = new Uint8Array([1, 2]);
    const pending = f.fs.writeFile("snapshot", bytes); bytes[0] = 9; await pending;
    assert.equal(f.nodes.get("/root/snapshot").data[0], 1);
    await assert.rejects(f.fs.writeTextFile("limit", "€", { maxBytes: 2 }), coded("TOO_LARGE"));
    await assert.rejects(f.fs.readFile("a", { maxBytes: 3 }), coded("TOO_LARGE"));
});
test("signals: pre-aborted zero effects/reader acquisition, sync refusal", async () => {
    const f = fixture(); const controller = new AbortController(); const reason = {};
    controller.abort(reason);
    for (const name of ["readFile", "readTextFile", "writeFile", "writeTextFile", "writeFileAtomic"]) {
        const args = name.startsWith("read") ? ["a", { signal: controller.signal }] :
            ["a", name === "writeTextFile" ? stream(["text"]) : name === "writeFileAtomic" ? "text" : stream([new Uint8Array([1])]), { signal: controller.signal }];
        await assert.rejects(f.fs[name](...args), error => error.code === "VAEL_FS_ABORTED" && error.cause === reason && error.name === "AbortError");
        const syncArgs = name.startsWith("read") ? ["a", { signal: controller.signal }] : ["a", name === "writeFile" ? new Uint8Array() : "", { signal: controller.signal }];
        assert.throws(() => f.fs[name + "Sync"](...syncArgs), coded("INVALID_ARGUMENT"));
    }
    assert.equal(f.effects.length, 0); assert.equal(f.acquiredReaders, 0); assert.equal(f.subscriptions, 0);
});
test("signals: branding, post-operation abort and listener cleanup", async () => {
    const f = fixture(); f.file("a");
    await assert.rejects(f.fs.readFile("a", { signal: { aborted: false } }), TypeError);
    const controller = new AbortController(); const reason = Symbol();
    f.after = async () => controller.abort(reason);
    await assert.rejects(f.fs.readFile("a", { signal: controller.signal }), error => error.code === "VAEL_FS_ABORTED" && error.cause === reason);
    assert.equal(f.subscriptions, 0);
});
test("streams: byte partial writes, 64 KiB slicing, backpressure and auto cleanup", async () => {
    const f = fixture(); f.partial = 17000;
    const data = new Uint8Array(140000).fill(23);
    const input = stream([data, new Uint8Array([42])]);
    await f.fs.writeFile("out", input);
    assert.deepEqual(f.nodes.get("/root/out").data, new Uint8Array([...data, 42]));
    assert.ok(f.effects.filter(([op]) => op === "resource:write").every(([, request]) => request.data.length <= 65536));
    assert.equal(input.locked, false); assert.equal(f.resources.size, 0);
    assert.equal(f.effects.filter(([op]) => op === "open").length, 1);
});
test("streams: only the pending read retains its abort subscription", async () => {
    const f = fixture();
    const signal = new AbortController().signal;
    const active = new Set();
    const subscribe = f.host.subscribe;
    let peak = 0;
    f.host.subscribe = (observed, callback) => {
        const id = {};
        const detach = subscribe(observed, callback);
        active.add(id);
        peak = Math.max(peak, active.size);
        return () => { active.delete(id); detach(); };
    };
    const acquire = f.host.streamReader;
    const readListeners = new Set();
    let readListener;
    f.host.streamReader = (value, lock) => {
        const reader = acquire(value, lock);
        if (!lock) return reader;
        const read = reader.read;
        reader.read = () => {
            assert.equal(active.size, 1);
            [readListener] = active;
            readListeners.add(readListener);
            return read();
        };
        return reader;
    };
    f.before = async op => {
        if (op === "resource:write") assert.equal(active.has(readListener), false);
    };
    await f.fs.writeFile("out", stream(Array.from({ length: 100 }, () => new Uint8Array([1]))), { signal });
    assert.equal(readListeners.size, 101); // Includes the EOF read.
    assert.equal(peak, 1);
    assert.equal(active.size, 0);
});
test("typed-array bounds ignore polluted length and byteLength getters", async () => {
    const f = fixture();
    const payload = encode("abc");
    const input = stream([payload]);
    const text = stream(["abc"]);
    const target = new Uint8Array(3);
    let traps = 0;
    try {
        for (const name of ["length", "byteLength"]) {
            Object.defineProperty(Uint8Array.prototype, name, {
                configurable: true, get() { traps++; throw new Error("typed-array length trap"); },
            });
        }
        assert.throws(() => f.fs.writeFileSync("out", payload, { maxBytes: 2 }), coded("TOO_LARGE"));
        f.fs.writeFileSync("out", payload, { maxBytes: 3 });
        await f.fs.writeTextFile("out", "abc", { maxBytes: 3 });
        await f.fs.writeFile("out", input, { maxBytes: 3 });
        await f.fs.writeTextFile("out", text, { maxBytes: 3 });
        const file = f.fs.openSync("out");
        try { assert.equal(await file.read(target), 3); }
        finally { file.close(); }
    } finally {
        delete Uint8Array.prototype.length;
        delete Uint8Array.prototype.byteLength;
    }
    assert.equal(traps, 0);
    assert.deepEqual(target, payload);
});
test("streams: split surrogate pairs and empty chunks", async () => {
    const f = fixture();
    await f.fs.writeTextFile("out", stream(["a\ud83d", "", "\ude00b"]));
    assert.equal(f.host.decode(f.nodes.get("/root/out").data), "a😀b");
    for (const chunks of [["\ud83d"], ["\ud83d", "x"], ["\udc00"]]) await assert.rejects(f.fs.writeTextFile("bad", stream(chunks)), coded("INVALID_UTF8"));
    assert.equal(f.resources.size, 0);
});
test("streams: maxBytes preflight, oversized/wrong chunks and zero progress", async () => {
    const f = fixture();
    for (const [input, opts, type] of [[stream([new Uint8Array([1]), new Uint8Array([2, 3])]), { maxBytes: 2 }, "TOO_LARGE"],
        [stream([new Uint8Array(1048577)]), {}, "TOO_LARGE"],
        [stream(["wrong"]), {}, null]]) {
        await assert.rejects(f.fs.writeFile("out", input, opts), type ? coded(type) : TypeError);
        assert.equal(input.locked, false); assert.equal(f.resources.size, 0);
    }
    f.partial = 0;
    await assert.rejects(f.fs.writeFile("out", stream([new Uint8Array([1])])), coded("IO"));
});
test("streams: abort while waiting for input, uncooperative cancel, cleanup", async () => {
    const f = fixture(); const controller = new AbortController(); const reason = {};
    let pulling;
    const pulled = new Promise(resolve => { pulling = resolve; });
    const input = new ReadableStream({ pull() { pulling(); }, cancel() { return new Promise(() => {}); } });
    const pending = f.fs.writeFile("out", input, { signal: controller.signal });
    await pulled; await Promise.resolve();
    controller.abort(reason);
    await assert.rejects(pending, error => error.code === "VAEL_FS_ABORTED" && error.cause === reason);
    assert.equal(input.locked, false); assert.equal(f.resources.size, 0); assert.equal(f.subscriptions, 0);
});
test("streams: locked input rejected without leaking temporary resource", async () => {
    const f = fixture(); const input = stream([]); const reader = input.getReader();
    await assert.rejects(f.fs.writeFile("out", input), TypeError);
    reader.releaseLock(); assert.equal(f.resources.size, 0);
});
test("FsFile: brand, closed state, idempotent disposal and no exposed token", async () => {
    const f = fixture(); f.file("a");
    const file = f.fs.openSync("a");
    assert.deepEqual(Object.keys(file), []);
    assert.throws(() => file.readSync.call({}, new Uint8Array()), coded("BAD_RESOURCE"));
    await assert.rejects(file.read.call({}, new Uint8Array()), coded("BAD_RESOURCE"));
    assert.equal(file.isTerminal(), false);
    assert.throws(() => file.setRaw(true), coded("UNSUPPORTED"));
    assert.throws(() => file.setRaw("true"), TypeError);
    file[Symbol.dispose](); file.close();
    assert.throws(() => file.statSync(), coded("BAD_RESOURCE"));
    await assert.rejects(file.stat(), coded("BAD_RESOURCE"));
    assert.equal(f.resources.size, 0);
});
test("FsFile: busy lease acquired at invocation, close/dispose refusal, release", async () => {
    const f = fixture(); f.file("a");
    const file = f.fs.openSync("a");
    let release; f.before = () => new Promise(resolve => { release = resolve; });
    const pending = file.stat();
    assert.throws(() => file.close(), coded("BAD_RESOURCE"));
    assert.throws(() => file[Symbol.dispose](), coded("BAD_RESOURCE"));
    assert.throws(() => file.statSync(), coded("BAD_RESOURCE"));
    await assert.rejects(file.stat(), coded("BAD_RESOURCE"));
    release(); await pending; file.close();
});
test("FsFile: read prefix, zero length, EOF, write snapshots and permissions", async () => {
    const f = fixture(); f.file("a", "abc");
    const file = await f.fs.open("a", { write: true });
    const buffer = new Uint8Array(5).fill(99);
    assert.equal(await file.read(buffer), 3);
    assert.deepEqual([...buffer], [97, 98, 99, 99, 99]);
    assert.equal(file.readSync(new Uint8Array()), 0);
    assert.equal(file.readSync(buffer), null);
    const value = new Uint8Array([12]); const pending = file.write(value); value[0] = 13; await pending;
    assert.equal(f.nodes.get("/root/a").data[3], 12);
    file.close();
    const readonly = f.fs.openSync("a");
    await assert.rejects(readonly.write(new Uint8Array()), coded("BAD_RESOURCE")); readonly.close();
});
test("FsFile: shared, detached, resizable, forged and oversized byte inputs", async () => {
    const f = fixture(); f.file("a");
    const file = f.fs.openSync("a", { write: true });
    const detached = new Uint8Array(1); structuredClone(detached.buffer, { transfer: [detached.buffer] });
    for (const value of [detached, new Uint8Array(new SharedArrayBuffer(1)), new Uint16Array(1), new Proxy(new Uint8Array(1), {})]) {
        assert.throws(() => file.readSync(value), TypeError);
        await assert.rejects(file.write(value), TypeError);
    }
    if (typeof ArrayBuffer.prototype.resize === "function") assert.throws(() => file.readSync(new Uint8Array(Reflect.construct(ArrayBuffer, [1, { maxByteLength: 2 }]))), TypeError);
    assert.throws(() => file.readSync(new Uint8Array(1048577)), coded("TOO_LARGE"));
    file.close();
});
test("FsFile: pending read detachment rejects and releases busy state", async () => {
    const f = fixture(); f.file("a");
    const file = f.fs.openSync("a"); const buffer = new Uint8Array(5);
    let release; f.before = () => new Promise(resolve => { release = resolve; });
    const pending = file.read(buffer);
    structuredClone(buffer.buffer, { transfer: [buffer.buffer] }); release();
    await assert.rejects(pending, TypeError); file.close();
});
test("FsFile: lazy cached streams, direction ownership, EOF/close autoClose false", async () => {
    const f = fixture(); f.file("a", "abc");
    const file = f.fs.openSync("a", { write: true });
    const readable = file.readable;
    assert.equal(file.readable, readable);
    assert.throws(() => file.readSync(new Uint8Array(1)), coded("BAD_RESOURCE"));
    const reader = readable.getReader();
    assert.equal(new TextDecoder().decode((await reader.read()).value), "abc");
    assert.equal((await reader.read()).done, true); reader.releaseLock();
    assert.equal(file.readSync(new Uint8Array()), 0);
    const writable = file.writable; assert.equal(file.writable, writable);
    await assert.rejects(file.write(new Uint8Array()), coded("BAD_RESOURCE"));
    const writer = writable.getWriter(); await writer.write(new Uint8Array([42, 43])); await writer.close();
    assert.equal(f.resources.size, 1); assert.equal(file.isTerminal(), false); file.close();
});
test("FsFile: stream cancel/abort retain file, explicit close errors live streams", async () => {
    const f = fixture(); f.file("a");
    const file = f.fs.openSync("a", { write: true });
    await file.readable.cancel(); await file.writable.abort();
    assert.equal(f.resources.size, 1); await file.write(new Uint8Array([1])); file.close();
    const second = f.fs.openSync("a"); const reader = second.readable.getReader(); second.close();
    await assert.rejects(reader.read(), coded("BAD_RESOURCE"));
});
test("FsFile: complete method inventory dispatches with canonical units/options", async () => {
    const f = fixture(); f.file("a"); const file = f.fs.openSync("a", { write: true });
    for (const name of ["stat", "sync", "syncData", "truncate", "utimes", "lock", "unlock"]) {
        const args = name === "utimes" ? [new Date(2000), 3] : [];
        file[name + "Sync"](...args); await file[name](...args);
    }
    assert.ok(f.effects.some(([name, request]) => name === "resource:utimes" && request.atime === 2 && request.mtime === 3));
    assert.ok(f.effects.some(([name, request]) => name === "resource:lock" && request.exclusive === true));
    file.close();
});
test("readdir: deferred single-pass sorted frozen snapshots; UTF-8 not UTF-16 order", async () => {
    const f = fixture(); f.file("z"); f.file("a"); f.file("\ue000"); f.file("😀");
    const iterator = f.fs.readdirSync(".");
    assert.equal(f.effects.length, 0);
    const entries = [...iterator];
    assert.deepEqual(entries.map(entry => entry.name), ["a", "z", "\ue000", "😀"]);
    assert.ok(entries.every(entry => Object.isFrozen(entry) && Object.keys(entry).length === 4));
    assert.deepEqual([...iterator], []);
    assert.deepEqual(await collect(f.fs.readdir(".")), entries);
    assert.equal(f.cursors.size, 0);
});
test("walk: DFS root/depth/order/defaults and async parity", async () => {
    const f = fixture(); f.dir("d"); f.file("d/b"); f.file("a"); f.link("link", "a");
    const entries = [...f.fs.walkSync("/root")];
    assert.deepEqual(paths(entries), ["/root", "/root/a", "/root/d", "/root/d/b", "/root/link"]);
    assert.deepEqual(await collect(f.fs.walk("/root")), entries);
    assert.deepEqual(paths([...f.fs.walkSync(".", { maxDepth: 0 })]), ["."]);
    assert.deepEqual(paths([...f.fs.walkSync("/root", { maxDepth: 1 })]), ["/root", "/root/a", "/root/d", "/root/link"]);
    assert.ok(entries.every(Object.isFrozen));
});
test("walk: filters AND, extensions literal, skip prunes, snapshots regex state", () => {
    const f = fixture(); f.dir("d"); f.file("d/a.js"); f.file("b.js"); f.file("c.txt");
    const match = /\.js$/g; match.lastIndex = 100;
    assert.deepEqual(paths([...f.fs.walkSync("/root", { exts: ["js"], match: [match] })]), ["/root/b.js", "/root/d/a.js"]);
    assert.equal(match.lastIndex, 100);
    assert.deepEqual(paths([...f.fs.walkSync("/root", { skip: [/\/d$/], includeDirs: false })]), ["/root/b.js", "/root/c.txt"]);
    for (const opts of [{ exts: [] }, { match: [] }]) assert.deepEqual([...f.fs.walkSync("/root", opts)], []);
    const hostile = /x/; hostile.exec = () => { throw Error("trap"); };
    assert.doesNotThrow(() => [...f.fs.walkSync("/root", { match: [hostile] })]);
});
test("walk: followed cycles, logical aliases, canonical dedup", async () => {
    const f = fixture(); f.dir("d"); f.file("d/a"); f.link("d/up", "/root"); f.link("alias", "d");
    // Fake backend enumerates resolved names and full-width identity strings.
    const logical = paths([...f.fs.walkSync("/root", { followSymlinks: true, canonicalize: false })]);
    assert.ok(logical.length < 12); assert.ok(logical.includes("/root/alias"));
    const canonical = paths(await collect(f.fs.walk("/root", { followSymlinks: true })));
    assert.equal(new Set(canonical).size, canonical.length);
    assert.ok(canonical.length < 12);
});
test("walk: canonical directory dedup through a symlinked root ancestor", async () => {
    const f = fixture();
    f.link("/var", "/private/var");
    f.dir("/private/var/root");
    f.dir("/private/var/root/sub");
    f.link("/private/var/root/sub/loop", "/private/var/root");

    const root = "/var/root";
    const opts = { followSymlinks: true, maxDepth: 2 };
    const expected = [root, root + "/sub"];
    assert.deepEqual(paths([...f.fs.walkSync(root, opts)]), expected);
    assert.deepEqual(paths(await collect(f.fs.walk(root, opts))), expected);
    assert.deepEqual(paths([...f.fs.walkSync(root, { ...opts, match: [/^\/private\//] })]),
        ["/private/var/root"]);
    assert.deepEqual(paths([...f.fs.walkSync(root, { followSymlinks: true, canonicalize: false })]),
        [...expected, root + "/sub/loop"]);
});
test("walk: WalkError once with root/cause, dangling link and validation unwrapped", async () => {
    const f = fixture(); f.link("bad", "missing");
    assert.throws(() => [...f.fs.walkSync("/root", { followSymlinks: true })], error =>
        error instanceof f.fs.WalkError && error.root === "/root" && error.cause instanceof f.fs.NotFoundError && f.fs.isNotFoundError(error));
    await assert.rejects(collect(f.fs.walk("/missing")), error => error instanceof f.fs.WalkError && error.root === "/missing");
    assert.throws(() => [...f.fs.walkSync("/root", { maxDepth: -1 })], RangeError);
    assert.throws(() => [...f.fs.walkSync("/root", { match: [{}] })], TypeError);
});
test("walk: options snapshot at first next, early return and serialized async next", async () => {
    const f = fixture(); f.file("a"); f.file("b");
    const opts = { includeFiles: true }; const iterator = f.fs.walk("/root", opts);
    const [first, second] = await Promise.all([iterator.next(), iterator.next()]);
    assert.equal(first.value.path, "/root"); assert.equal(second.value.path, "/root/a");
    opts.includeFiles = false;
    assert.equal((await iterator.next()).value.path, "/root/b");
    await iterator.return(); assert.equal((await iterator.next()).done, true);
    assert.equal(f.cursors.size, 0);
});
test("walk: hard depth and directory/global acquisition budgets before storage", () => {
    const f = fixture(); let path = "/root";
    for (let i = 0; i < 66; i++) { path += "/d"; f.dir(path); }
    // FS-09: maxDepth above 64 is clamped, not a hard error.
    assert.equal([...f.fs.walkSync("/root", { maxDepth: Infinity })].length, 65);
    assert.equal([...f.fs.walkSync("/root", { maxDepth: 2 })].length, 3);
    assert.equal(f.cursors.size, 0);
    const cycle = fixture(); let ancestor = "/root";
    for (let i = 0; i < 63; i++) { ancestor += "/d"; cycle.dir(ancestor); }
    cycle.link(ancestor + "/up", "/root");
    assert.doesNotThrow(() => [...cycle.fs.walkSync("/root", { maxDepth: Infinity, followSymlinks: true })]);
    const g = fixture();
    for (let i = 0; i < 65536; i++) g.file("f" + i, "");
    assert.throws(() => [...g.fs.walkSync("/root")], error => error.code === "VAEL_FS_TOO_LARGE");
    assert.equal(g.cursors.size, 0);
});
test("glob: sync/async absolute globally sorted results, excludes, dirs, literal/missing", async () => {
    const f = fixture(); f.dir("d"); f.file("z.js"); f.file("d/a.js"); f.file(".hidden.js"); f.file("x.txt");
    const expected = ["/root/.hidden.js", "/root/d/a.js", "/root/z.js"];
    assert.deepEqual(paths([...f.fs.expandGlobSync("**/*.js")]), expected);
    assert.deepEqual(paths(await collect(f.fs.expandGlob("**/*.js"))), expected);
    assert.deepEqual(paths([...f.fs.expandGlobSync("**/*.js", { exclude: ["d"] })]), ["/root/.hidden.js", "/root/z.js"]);
    assert.deepEqual(paths([...f.fs.expandGlobSync("*/")]), ["/root/d"]);
    assert.deepEqual(paths([...f.fs.expandGlobSync("z.js")]), ["/root/z.js"]);
    assert.deepEqual([...f.fs.expandGlobSync("missing")], []);
    assert.deepEqual([...f.fs.expandGlobSync("*.none")], []);
    assert.deepEqual(paths([...f.fs.expandGlobSync("/root/z.js", { root: "/other" })]), ["/root/z.js"]);
    f.file("UPPER.JS"); f.dir("Dir"); f.file("Dir/INNER.JS");
    assert.deepEqual(paths([...f.fs.expandGlobSync("upper.js", { caseInsensitive: true })]), ["/root/UPPER.JS"]);
    assert.deepEqual(paths(await collect(f.fs.expandGlob("dir/*.js", { caseInsensitive: true }))), ["/root/Dir/INNER.JS"]);
});
const vectors = [
    ["*.js", "a.js", true], ["?.js", "ab.js", false], ["?.js", "😀.js", false],
    ["??.js", "😀.js", true], ["[a-c].js", "b.js", true], ["[!a-c].js", "z.js", true],
    ["[!a-c].js", "b.js", false], ["[[:digit:]abc]", "8", true], ["[[:digit:]abc]", "c", true],
    ["{a,b}.js", "b.js", true], ["{1..3}", "2", false], ["{1..3}", "1..3", true],
    ["?(a|b).js", ".js", true], ["?(a|b).js", "a.js", true], ["@(a|b).js", ".js", false],
    ["@(a|b).js", "b.js", true], ["*(a|b).js", "abba.js", true], ["+(a|b).js", ".js", false],
    ["+(a|b).js", "abba.js", true], ["!(foo).js", "bar.js", true],
    ["!(foo).js", "foobar.js", false], ["!(foo).js", "foo.js", false],
    ["a\\*.js", "a*.js", true], ["a\\?.js", "ab.js", false],
    ["[abc", "[abc", true], ["*(abc", "*(abc", true], ["abc\\", "abc\\", true],
    ["{a,{b,c}}", "c", true], ["x**y", "xabcy", true], ["**/a", "a", true],
    ["**/a", "d/e/a", true], ["a//b/", "a/b", true],
    ["{a,b}", "b", true, { extended: false }], ["@(a|b)", "@(a|b)", true, { extended: false }],
    ["?.js", "x.js", true, { extended: false }], ["**/a", "a", false, { globstar: false }],
    ["A.JS", "a.js", true, { caseInsensitive: true }], ["A.JS", "a.js", false],
    ["[a-z]", "B", true, { caseInsensitive: true }], ["k", "K", false, { caseInsensitive: true }],
    ["s", "ſ", false, { caseInsensitive: true }], ["é", "É", true, { caseInsensitive: true }],
    ["?", "\n", false], ["*", "\n", true], ["[[:space:]]", "\u00a0", true],
    ["[[:space:]]", "\ufeff", true], ["[[:punct:]]", "`", false], ["[[:punct:]]", "‘", true],
    ["*", "", true], ["?(a|b)", "", true], ["a/**", "a", false],
    ["a/**", "a/", true], ["a/**", "a/b", true], ["*.js", "a.js\n", false],
];
test("glob compiler: 54 fixed upstream grammar/UTF-16/case/reference vectors", () => {
    const compiler = Function(source("fs_glob.js") + "\nreturn createFsGlob;")()(code, encode, false);
    assert.equal(vectors.length, 54);
    for (const [pattern, path, expected, opts = {}] of vectors) assert.equal(compiler(pattern, opts, { work: 0 })(path, true), expected, `${pattern} -> ${path}`);
});
test("glob compiler: all 14 POSIX classes", () => {
    const compiler = Function(source("fs_glob.js") + "\nreturn createFsGlob;")()(code, encode, false);
    for (const [name, good, bad] of [
        ["alnum", "9", "!"], ["alpha", "a", "9"], ["ascii", "a", "é"], ["blank", "\t", "\n"],
        ["cntrl", "\0", "a"], ["digit", "9", "a"], ["graph", "!", " "], ["lower", "a", "A"],
        ["print", " ", "\t"], ["punct", "!", "a"], ["space", "\n", "a"], ["upper", "A", "a"],
        ["word", "_", "!"], ["xdigit", "F", "g"],
    ]) {
        const match = compiler(`[[:${name}:]]`, {}, { work: 0 });
        assert.equal(match(good, false), true, name); assert.equal(match(bad, false), false, name);
    }
});
test("glob compiler: Windows separators/backtick and bounded adversarial patterns", () => {
    const make = Function(source("fs_glob.js") + "\nreturn createFsGlob;")();
    const windows = make(code, encode, true);
    assert.equal(windows("C:\\root\\a`*.js", {}, { work: 0 })("C:/root/a*.js", false), true);
    const compiler = make(code, encode, false);
    assert.throws(() => compiler("x".repeat(16385), {}, { work: 0 }), coded("TOO_LARGE"));
    assert.throws(() => compiler("a/".repeat(257), {}, { work: 0 }), coded("TOO_LARGE"));
    assert.throws(() => compiler("{".repeat(17) + "a" + "}".repeat(17), {}, { work: 0 }), coded("TOO_LARGE"));
    assert.throws(() => compiler("{" + Array(1026).fill("a").join(",") + "}", {}, { work: 0 }), coded("TOO_LARGE"));
    assert.throws(() => compiler("{a,b}".repeat(11), {}, { work: 0 }), coded("TOO_LARGE"));
    assert.throws(() => compiler("[z-a]", {}, { work: 0 }), coded("INVALID_ARGUMENT"));
    assert.throws(() => compiler("*a".repeat(100), {}, { work: 0 })("a".repeat(1000), false), coded("TOO_LARGE"));
});
test("glob: missing suppression does not swallow permission/wrong-root/limit failures", async () => {
    const f = fixture(); f.nodes.set("/root/denied", { kind: "dir", error: "PERMISSION_DENIED" }); f.file("a");
    assert.throws(() => [...f.fs.expandGlobSync("denied/*")], error => error.code === "VAEL_FS_PERMISSION_DENIED");
    await assert.rejects(collect(f.fs.expandGlob("a/*")), error => error.code === "VAEL_FS_NOT_A_DIRECTORY");
    await assert.rejects(collect(f.fs.expandGlob("missing", { root: "/root/a" })), error => error.code === "VAEL_FS_NOT_A_DIRECTORY");
    assert.throws(() => [...f.fs.expandGlobSync("")], coded("INVALID_PATH"));
    assert.throws(() => [...f.fs.expandGlobSync("[z-a]")], coded("INVALID_ARGUMENT"));
    assert.throws(() => [...f.fs.expandGlobSync("*", { exclude: ["bad\0"] })], coded("INVALID_PATH"));
});
test("glob: unrelated directories are pruned before enumeration", () => {
    const f = fixture(); f.dir("other"); f.file("good.js"); f.file("other/hidden");
    assert.deepEqual(paths([...f.fs.expandGlobSync("*.js")]), ["/root/good.js"]);
    assert.equal(f.effects.some(([op, req]) => op === "directoryOpen" && req.path === "/root/other"), false);
});
test("all path pairs: 32 operation pairs exist, validation rejects without backend effects", async () => {
    const f = fixture();
    const ops = ["chmod", "chown", "copyFile", "cp", "create", "emptyDir", "ensureDir", "ensureFile",
        "ensureLink", "ensureSymlink", "isDir", "isFile", "link", "lstat", "mkdir", "mkdtemp", "mktemp",
        "move", "open", "readFile", "readTextFile", "readlink", "realpath", "rename", "rm", "stat",
        "symlink", "truncate", "utimes", "writeFile", "writeFileAtomic", "writeTextFile"];
    assert.equal(ops.length, 32);
    for (const op of ops) {
        const args = ["mktemp", "mkdtemp"].includes(op) ? [null] : [];
        assert.throws(() => f.fs[op + "Sync"](...args), TypeError, op);
        await assert.rejects(f.fs[op](...args), TypeError, op);
    }
    assert.equal(f.effects.length, 0);
});
test("hardened primordials: predicates, classes and options ignore polluted methods", () => {
    const f = fixture();
    const changes = [
        [Array.prototype, "includes"], [Array.prototype, "push"],
        [String.prototype, "charCodeAt"], [String.prototype, "includes"],
        [WeakSet.prototype, "has"], [Set.prototype, "has"],
        [Object, "getOwnPropertyDescriptor"], [Object, "defineProperty"],
        [RegExp.prototype, "exec"], [Array.prototype, Symbol.iterator],
    ];
    const saved = changes.map(([target, key]) => Object.getOwnPropertyDescriptor(target, key));
    const define = Object.defineProperty;
    let traps = 0, classified, invalidPath, invalidOptions, brand;
    try {
        for (let i = 0; i < changes.length; i++) define(changes[i][0], changes[i][1], {
            ...saved[i], value() { traps++; throw Error("polluted intrinsic"); },
        });
        const error = new f.fs.NotFoundError("message");
        classified = f.fs.isNotFoundError({ code: "ENOENT" });
        brand = f.fs.isNotFoundError(error);
        try { f.fs.statSync(""); } catch (error) { invalidPath = error.code; }
        try { f.fs.readFileSync("a", { unknown: true }); } catch (error) { invalidOptions = error.name; }
    } finally {
        for (let i = 0; i < changes.length; i++) define(changes[i][0], changes[i][1], saved[i]);
    }
    assert.equal(traps, 0); assert.equal(classified, true); assert.equal(brand, true);
    assert.equal(invalidPath, "VAEL_FS_INVALID_PATH"); assert.equal(invalidOptions, "TypeError");
});
test("hardened matcher: captured Map/Set/String/Array operations survive pollution", () => {
    const compile = Function(source("fs_glob.js") + "\nreturn createFsGlob;")()(code, encode, false);
    const changes = [[Map.prototype, "has"], [Map.prototype, "get"], [Map.prototype, "set"],
        [Set.prototype, "has"], [Set.prototype, "add"], [Set.prototype, "forEach"],
        [String.prototype, "toUpperCase"], [Array.prototype, "map"], [Array.prototype, "some"],
        [Array.prototype, "push"], [Array.prototype, Symbol.iterator]];
    const saved = changes.map(([target, key]) => Object.getOwnPropertyDescriptor(target, key));
    let result, traps = 0;
    try {
        for (let i = 0; i < changes.length; i++) Object.defineProperty(changes[i][0], changes[i][1], {
            ...saved[i], value() { traps++; throw Error("polluted matcher primitive"); },
        });
        result = compile("+(a|b)[[:digit:]]", { caseInsensitive: true }, { work: 0 })("AB1", false);
    } finally {
        for (let i = 0; i < changes.length; i++) Object.defineProperty(changes[i][0], changes[i][1], saved[i]);
    }
    assert.equal(traps, 0); assert.equal(result, true);
});
test("stream abort: collect issued write, stop scheduling next slice, keep original reason", async () => {
    const f = fixture(); const controller = new AbortController(); const reason = {};
    f.partial = 65536;
    f.after = async op => { if (op === "resource:write") controller.abort(reason); };
    const input = stream([new Uint8Array(140000)]);
    await assert.rejects(f.fs.writeFile("out", input, { signal: controller.signal }), error =>
        error.code === "VAEL_FS_ABORTED" && error.cause === reason);
    assert.equal(f.effects.filter(([op]) => op === "resource:write").length, 1);
    assert.equal(f.nodes.get("/root/out").data.length, 65536);
    assert.equal(f.resources.size, 0); assert.equal(f.subscriptions, 0); assert.equal(input.locked, false);
});
test("stream maxBytes: entire oversized next chunk refused before any of its bytes", async () => {
    const f = fixture();
    await assert.rejects(f.fs.writeFile("out", stream([new Uint8Array([1]), new Uint8Array([2, 3])]), { maxBytes: 2 }), coded("TOO_LARGE"));
    assert.deepEqual([...f.nodes.get("/root/out").data], [1]);
});
test("cleanup: stream close failure reported on success, not over primary write failure", async () => {
    const f = fixture(); const resourceSync = f.host.resourceSync;
    f.host.resourceSync = (token, op, request) => {
        const result = resourceSync(token, op, request);
        if (op === "close") throw code("IO");
        return result;
    };
    await assert.rejects(f.fs.writeFile("out", stream([])), coded("IO"));
    await assert.rejects(f.fs.writeFile("out", stream(["wrong"])), TypeError);
    assert.equal(f.resources.size, 0);
});
test("cleanup: directory failure retained when cursor close also fails", () => {
    const f = fixture(); const sync = f.host.sync;
    f.host.sync = (op, request) => {
        if (op === "directoryRead") throw code("PERMISSION_DENIED");
        const result = sync(op, request);
        if (op === "directoryClose") throw code("IO");
        return result;
    };
    assert.throws(() => [...f.fs.walkSync("/root")], error =>
        error instanceof f.fs.WalkError && error.code === "VAEL_FS_PERMISSION_DENIED");
    assert.equal(f.cursors.size, 0);
});
test("glob: followed literal aliases match logical names then return canonical paths", async () => {
    const f = fixture(); f.file("target"); f.link("alias", "target");
    assert.deepEqual(paths([...f.fs.expandGlobSync("alias", { followSymlinks: true })]), ["/root/target"]);
    assert.deepEqual(paths(await collect(f.fs.expandGlob("alias", { followSymlinks: true, canonicalize: false }))), ["/root/alias"]);
    f.dir("d"); f.file("d/child.js"); f.link("diralias", "d");
    assert.deepEqual(paths([...f.fs.expandGlobSync("diralias/*.js", { followSymlinks: true })]), ["/root/d/child.js"]);
    assert.deepEqual(paths(await collect(f.fs.expandGlob("diralias/*.js", { followSymlinks: true, canonicalize: false }))), ["/root/diralias/child.js"]);
    assert.deepEqual(paths([...f.fs.walkSync("/root/diralias", { followSymlinks: true })]), ["/root/d", "/root/d/child.js"]);
});
test("operation snapshots: cwd captured before async dispatch, relative symlink target retained", async () => {
    const f = fixture(); f.file("a");
    const pending = f.fs.stat("a");
    f.host.path.resolve = value => posix.resolve("/changed", value);
    await pending;
    assert.equal(f.effects.at(-1)[1].path, "/root/a");
    await f.fs.symlink("relative", "/root/link");
    assert.equal(f.effects.at(-1)[1].path, "relative");
    assert.equal(f.effects.at(-1)[1].to, "/root/link");
});
test("defaults: cp no-clobber, atomic private DTO and create resource flags", () => {
    const f = fixture();
    f.fs.copyFileSync("a", "b");
    assert.equal(f.effects.at(-1)[1].options.overwrite, false);
    f.fs.cpSync("a", "b");
    assert.equal(f.effects.at(-1)[1].options.preserveTimestamps, false);
    f.fs.writeFileAtomicSync("a", "data");
    assert.deepEqual({ ...f.effects.at(-1)[1].options }, { sync: true, overwrite: true });
    const file = f.fs.createSync("created");
    assert.throws(() => file.readSync(new Uint8Array()), coded("BAD_RESOURCE"));
    assert.equal(file.writeSync(new Uint8Array([1])), 1); file.close();
});
test("readable cancel: active lease collected before releasing directional ownership", async () => {
    const f = fixture(); f.file("a");
    const file = f.fs.openSync("a"); const reader = file.readable.getReader();
    let release, entered;
    const started = new Promise(resolve => { entered = resolve; });
    f.before = () => new Promise(resolve => { release = resolve; entered(); });
    const pending = reader.read(); await started;
    const cancelled = reader.cancel();
    assert.throws(() => file.close(), coded("BAD_RESOURCE"));
    release(); await cancelled; await pending;
    file.close(); assert.equal(f.resources.size, 0);
});
test("byte inspection: own Uint8Array getters never execute", async () => {
    const f = fixture(); f.file("a");
    const bytes = new Uint8Array([1, 2, 3]);
    let traps = 0;
    for (const key of ["buffer", "length", "byteLength", "byteOffset"]) Object.defineProperty(bytes, key, {
        get() { traps++; throw Error("typed view trap"); },
    });
    await f.fs.writeFile("out", bytes);
    const file = f.fs.openSync("a");
    file.readSync(bytes); file.close();
    assert.equal(traps, 0);
    assert.deepEqual([...f.nodes.get("/root/out").data], [1, 2, 3]);
});
test("FsFile stream sources: inherited Web stream dictionary accessors never execute", () => {
    const f = fixture(); f.file("a");
    const file = f.fs.openSync("a", { write: true });
    const names = ["type", "size", "start", "pull", "cancel", "write", "close", "abort"];
    let traps = 0, readable, writable;
    try {
        for (const name of names) Object.defineProperty(Object.prototype, name, {
            configurable: true, get() { traps++; throw Error("stream dictionary trap"); },
        });
        readable = file.readable; writable = file.writable;
    } finally { for (const name of names) delete Object.prototype[name]; }
    assert.equal(traps, 0); assert.ok(readable); assert.ok(writable); file.close();
});
test("typed slices: no user species constructor during path streaming", async () => {
    const f = fixture(); let traps = 0, written = 0;
    f.host.resourceAsync = async (_token, op, request) => {
        assert.equal(op, "write"); written += request.data.length; return request.data.length;
    };
    const d = Object.getOwnPropertyDescriptor(Uint8Array.prototype, "constructor");
    try {
        Object.defineProperty(Uint8Array.prototype, "constructor", {
            configurable: true, get() { traps++; throw Error("species trap"); },
        });
        await f.fs.writeFile("out", stream([new Uint8Array(70000)]));
    } finally { Object.defineProperty(Uint8Array.prototype, "constructor", d); }
    assert.equal(traps, 0); assert.equal(written, 70000); assert.equal(f.resources.size, 0);
});
test("Windows facade: intrinsic local file URLs and no-follow terminal-dot policy", () => {
    const f = fixture(); const requests = [];
    const host = {
        ...f.host, isWindows: true,
        path: { ...win32, resolve: (...values) => win32.resolve("C:\\root", ...values),
            stripTrailing: value => value.replace(/[/\\]+$/, "") },
        sync(op, request) {
            requests.push([op, request]);
            if (op === "cwd") return "C:\\root";
            return metadata(request.path === "C:\\root" ? "dir" : "file");
        },
    };
    const fs = install(host);
    fs.statSync(new URL("file:///C:/root/a"));
    assert.equal(requests.at(-1)[1].path, "C:/root/a");
    fs.statSync("file:///a");
    assert.equal(requests.at(-1)[1].path, "file:///a");
    assert.throws(() => fs.lstatSync("C:\\root\\a\\."), coded("INVALID_PATH"));
    assert.throws(() => fs.statSync(new URL("file://remote/a")), coded("INVALID_PATH"));
    assert.deepEqual(paths([...fs.expandGlobSync("C:child.js")]), ["C:\\root\\child.js"]);
});
test("async path validation precedes resolution on POSIX and Windows", async () => {
    for (const windows of [false, true]) {
        const f = fixture();
        const fs = windows ? install({
            ...f.host, isWindows: true,
            path: { ...win32, resolve: (...values) => win32.resolve("C:\\root", ...values),
                stripTrailing: value => value.replace(/[/\\]+$/, "") },
        }) : f.fs;
        for (const value of windows ? ["dir\\.", "dir/.", "dir\\./\\"] : ["dir/.", "dir/.///"]) {
            await assert.rejects(() => fs.rm(value), coded("INVALID_PATH"));
            await assert.rejects(() => fs.lstat(value), coded("INVALID_PATH"));
            await assert.rejects(() => fs.writeFileAtomic(value, "data"), coded("INVALID_PATH"));
        }
        for (const value of windows ? [".", "dir\\", "dir/"] : [".", "dir/"]) {
            await assert.rejects(() => fs.writeFileAtomic(value, "data"), coded("INVALID_PATH"));
        }
    }
});
