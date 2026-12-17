import test from "vael:test";
import assert from "vael:assert";
import { platform } from "vael:os";
import * as fs from "vael:fs";
import { pathToFileURL } from "node:url";

const EXPORTS = [
    "AlreadyExistsError", "NotFoundError", "SubdirectoryMoveError", "WalkError",
    "chmod", "chmodSync", "chown", "chownSync", "copyFile", "copyFileSync", "cp", "cpSync",
    "create", "createSync", "cwd", "emptyDir", "emptyDirSync", "ensureDir",
    "ensureDirSync", "ensureFile", "ensureFileSync", "ensureLink", "ensureLinkSync",
    "ensureSymlink", "ensureSymlinkSync", "expandGlob", "expandGlobSync", "gid",
    "isAlreadyExistsError", "isDir", "isDirSync", "isFile", "isFileSync", "isNotFoundError",
    "isPermissionDeniedError", "link", "linkSync", "lstat", "lstatSync",
    "mkdir", "mkdirSync", "mkdtemp", "mkdtempSync", "mktemp", "mktempSync", "move",
    "moveSync", "open", "openSync", "readFile", "readFileSync", "readJson", "readJsonSync",
    "readTextFile", "readTextFileLines", "readTextFileLinesSync", "readTextFileSync",
    "readdir", "readdirSync", "readlink", "readlinkSync", "realpath",
    "realpathSync", "rename", "renameSync", "rm", "rmSync", "stat", "statSync", "symlink",
    "symlinkSync", "truncate", "truncateSync", "uid", "umask", "utimes", "utimesSync", "walk",
    "walkSync", "writeFile", "writeFileAtomic", "writeFileAtomicSync", "writeFileSync",
    "writeJson", "writeJsonSync", "writeTextFile", "writeTextFileSync",
];

const sep = platform === "windows" ? "\\" : "/";
const join = (a, ...parts) => [a, ...parts.map((part) => (platform === "windows" ? part.replaceAll("/", "\\") : part))].join(sep);

async function withTempDir(fn) {
    const dir = fs.mkdtempSync();
    try {
        await fn(dir);
    } finally {
        fs.rmSync(dir, { recursive: true });
    }
}

test("vael:fs registry and module inventory", async () => {
    const registry = Vael.getBuiltInModule("vael:fs");
    const dynamic = await import("vael:fs");
    assert.strictEquals(EXPORTS.length, 87);
    assert.equals(Object.keys(fs).sort(), EXPORTS);
    assert.equals(Object.keys(registry).sort(), EXPORTS);
    assert.strictEquals(Object.isFrozen(registry), true);
    assert.strictEquals(dynamic, fs);
    for (const name of EXPORTS) {
        assert.strictEquals(typeof fs[name], "function");
        assert.strictEquals(fs[name], registry[name]);
        assert.strictEquals(dynamic[name], registry[name]);
    }
    for (const name of ["default", "exists", "existsSync", "remove", "readDir", "copy", "copySync", "utime", "utimeSync", "isdir", "isdirSync", "isfile", "isfileSync"]) {
        assert.strictEquals(name in fs, false);
    }
});

test("sync and async file operations", async () => {
    await withTempDir(async (dir) => {
        const file = join(dir, "file");
        fs.writeFileSync(file, new Uint8Array([0, 1, 255]));
        assert.equals(Array.from(await fs.readFile(file)), [0, 1, 255]);
        await fs.writeTextFile(file, "\ufeffhello");
        assert.strictEquals(fs.readTextFileSync(file), "\ufeffhello");
        assert.strictEquals(await fs.readTextFile(file, { maxBytes: 8 }), "\ufeffhello");
        assert.throws(() => fs.readTextFileSync(file, { maxBytes: 7 }));
        await assert.rejects(() => fs.readTextFile(file, { maxBytes: 7 }));
        fs.writeFileAtomicSync(file, "atomic");
        await assert.rejects(() => fs.writeFileAtomic(file, "no", { overwrite: false }));
        assert.strictEquals(await fs.readTextFile(file), "atomic");
        await fs.writeFileAtomic(file, new Uint8Array([65, 66]));
        assert.equals(Array.from(fs.readFileSync(file)), [65, 66]);
        fs.writeFileSync(file, new Uint8Array([255]));
        assert.throws(() => fs.readTextFileSync(file));
        await assert.rejects(() => fs.readTextFile(file));
    });
});

test("directories, metadata, copies and moves", async () => {
    await withTempDir(async (dir) => {
        const sub = join(dir, "sub");
        await fs.mkdir(sub, { recursive: true });
        const a = join(sub, "a");
        const b = join(sub, "b");
        fs.writeTextFileSync(a, "hello");
        await fs.copyFile(a, b);
        assert.throws(() => fs.copyFileSync(a, b));
        fs.copyFileSync(a, b, { overwrite: true });
        const info = await fs.stat(a);
        assert.strictEquals(info.isFile, true);
        assert.strictEquals(Object.isFrozen(info), true);
        for (const key of ["mtime", "atime", "birthtime"]) {
            assert.ok(info[key] === null || info[key] instanceof Date);
        }
        assert.strictEquals(fs.lstatSync(a).size, 5);
        assert.equals([...fs.readdirSync(sub)].map((entry) => entry.name), ["a", "b"]);
        const entries = [];
        for await (const entry of fs.readdir(sub)) entries.push(entry.name);
        assert.equals(entries, ["a", "b"]);
        assert.strictEquals(await fs.isFile(a), true);
        assert.strictEquals(fs.isDirSync(sub), true);
        assert.strictEquals(fs.isFileSync(join(sub, "missing")), false);
        await fs.rename(b, join(sub, "c"));
        fs.rmSync(join(sub, "c"));
        await fs.rm(sub, { recursive: true });
    });
});

test("ensureFile does not truncate and error predicates classify real errors", async () => {
    await withTempDir(async (dir) => {
        const nested = join(dir, "nested");
        await fs.ensureDir(nested);
        const file = join(nested, "file");
        fs.ensureFileSync(file);
        await fs.writeTextFile(file, "keep");
        await fs.ensureFile(file);
        assert.strictEquals(fs.readTextFileSync(file), "keep");
        let error;
        try {
            fs.readFileSync(join(dir, "missing"));
        } catch (caught) {
            error = caught;
        }
        assert.ok(error instanceof fs.NotFoundError);
        assert.strictEquals(fs.isNotFoundError(error), true);
        assert.strictEquals(fs.isNotFoundError(null), false);
        await fs.emptyDir(nested);
        assert.equals([...fs.readdirSync(nested)], []);
    });
});

test("FsFile operations, busy refusal and disposal", async () => {
    await withTempDir(async (dir) => {
        const path = join(dir, "resource");
        const file = fs.createSync(path);
        assert.strictEquals(file.writeSync(new Uint8Array([65, 66])), 2);
        await file.sync();
        file.syncDataSync();
        assert.strictEquals((await file.stat()).size, 2);
        assert.strictEquals(file.isTerminal(), false);
        let unsupported;
        try { file.setRaw(true); } catch (error) { unsupported = error; }
        assert.strictEquals(unsupported.code, "VAEL_FS_UNSUPPORTED");
        const pending = file.stat();
        assert.throws(() => file.statSync());
        await pending;
        file.close();
        file.close();
        const reader = await fs.open(path);
        const buffer = new Uint8Array(4);
        assert.strictEquals(await reader.read(buffer), 2);
        assert.equals(Array.from(buffer.subarray(0, 2)), [65, 66]);
        assert.strictEquals(reader.readSync(buffer), null);
        reader[Symbol.dispose]();
    });
});

test("temporary names and aborted writes", async () => {
    await withTempDir(async (dir) => {
        const temp = fs.mktempSync({ dir, prefix: "prefix-", suffix: ".txt" });
        assert.ok(temp.includes("prefix-") && temp.endsWith(".txt"));
        const child = await fs.mkdtemp({ dir, prefix: "dir-" });
        assert.strictEquals(fs.isDirSync(child), true);
        assert.throws(() => fs.mktempSync({ dir, prefix: "bad/name" }));
        const target = join(dir, "aborted");
        const controller = new AbortController();
        controller.abort();
        await assert.rejects(() => fs.writeTextFile(target, "no", { signal: controller.signal }));
        assert.strictEquals(fs.isFileSync(target), false);
        assert.throws(() => fs.writeTextFileSync(target, "no", { signal: controller.signal }));
    });
});

// Capture errors explicitly so every negative case also checks its stable code.
async function expectError(fn, code, ErrorClass) {
    let caught;
    try { await fn(); } catch (error) { caught = error; }
    assert.ok(caught instanceof Error, "operation must fail");
    if (code !== undefined) assert.strictEquals(caught.code, code);
    if (ErrorClass !== undefined) assert.ok(caught instanceof ErrorClass);
    return caught;
}

async function collect(iterable) {
    const entries = [];
    for await (const entry of iterable) entries.push(entry);
    return entries;
}

function chunks(values) {
    return new ReadableStream({
        start(controller) {
            for (const value of values) controller.enqueue(value);
            controller.close();
        },
    });
}

// Windows symlinks require Developer Mode or a privilege not guaranteed on CI.
// Only that specific platform permission failure may omit symlink assertions.
async function canSymlink(dir) {
    const probe = join(dir, "symlink-probe");
    try {
        await fs.symlink(dir, probe, { type: "dir" });
        fs.rmSync(probe);
        return true;
    } catch (error) {
        if (platform === "windows" && fs.isPermissionDeniedError(error)) return false;
        throw error;
    }
}

for (const suffix of ["Sync", ""]) {
    const label = suffix || "async";
    const op = (name, ...args) => fs[name + suffix](...args);

    test(`${label}: defensive paths, options, limits and atomic cleanup`, async () => {
        await withTempDir(async (dir) => {
            const file = join(dir, "sentinel");
            fs.writeTextFileSync(file, "keep");
            for (const bad of ["", "bad\0path", "lone\ud800"]) {
                for (const name of ["readFile", "stat", "isFile", "isDir"]) {
                    await expectError(() => op(name, bad), "VAEL_FS_INVALID_PATH");
                }
            }
            assert.strictEquals(fs.readTextFileSync(file), "keep");
            let getters = 0;
            const accessor = { get maxBytes() { getters++; return 4; } };
            for (const opts of [
                null, [], new Map(), Object.create({ maxBytes: 4 }), new Proxy({}, {}),
                { unknown: true }, accessor, { [Symbol("option")]: true },
                Object.defineProperty({}, "maxBytes", { value: 4 }),
            ]) {
                await expectError(() => op("readFile", file, opts), undefined, TypeError);
            }
            assert.strictEquals(getters, 0);
            const nullOptions = Object.create(null);
            nullOptions.maxBytes = undefined;
            assert.strictEquals(await op("readTextFile", file, nullOptions), "keep");
            for (const maxBytes of [-1, 1.5, NaN, Infinity]) {
                await expectError(() => op("readFile", file, { maxBytes }), undefined, RangeError);
            }
            for (const name of ["readFile", "readTextFile"]) {
                await expectError(() => op(name, file, { maxBytes: 3 }), "VAEL_FS_TOO_LARGE");
            }
            for (const [name, data] of [["writeFile", new Uint8Array([1, 2])], ["writeTextFile", "é"]]) {
                await expectError(() => op(name, file, data, { maxBytes: 1 }), "VAEL_FS_TOO_LARGE");
                await expectError(() => op(name, file, data, { createNew: true, append: true }), "VAEL_FS_INVALID_ARGUMENT");
                await expectError(() => op(name, file, data, { createNew: true }), "VAEL_FS_ALREADY_EXISTS", fs.AlreadyExistsError);
                assert.strictEquals(fs.readTextFileSync(file), "keep");
            }
            await expectError(() => op("writeTextFile", join(dir, "missing"), "x", { create: false }), "VAEL_FS_NOT_FOUND");
            await op("writeFileAtomic", file, "atomic", { sync: false });
            await expectError(() => op("writeFileAtomic", file, "lost", { overwrite: false }), "VAEL_FS_ALREADY_EXISTS");
            assert.strictEquals(fs.readTextFileSync(file), "atomic");
            await op("writeFileAtomic", join(dir, "fresh"), "new", { overwrite: false });
            assert.equals([...fs.readdirSync(dir)].map(e => e.name), ["fresh", "sentinel"]);
            for (const entry of await collect(op("readdir", dir))) assert.ok(Object.isFrozen(entry));
            for (const name of ["stat", "lstat"]) assert.ok(Object.isFrozen(await op(name, file)));
            fs.writeFileSync(file, new Uint8Array([255]));
            await expectError(() => op("readTextFile", file), "VAEL_FS_INVALID_UTF8");
            const view = new Uint8Array([0, 20, 30, 0]).subarray(1, 3);
            await op("writeFile", file, view);
            assert.equals(Array.from(await op("readFile", file, { maxBytes: 2 })), [20, 30]);
        });
    });

    for (const name of ["rm", "lstat"]) {
        test(`${label}: ${name} refuses a trailing-dot path`, async () => {
            await withTempDir(async (dir) => {
                const file = join(dir, "sentinel");
                fs.writeTextFileSync(file, "keep");
                await expectError(() => op(name, join(dir, ".")), "VAEL_FS_INVALID_PATH");
                assert.strictEquals(fs.readTextFileSync(file), "keep");
            });
        });
    }

    test(`${label}: file URLs and path predicates`, async () => {
        await withTempDir(async (dir) => {
            const file = join(dir, "space #é.txt");
            const url = pathToFileURL(file);
            await op("writeTextFile", url, "URL");
            assert.strictEquals(await op("readTextFile", url), "URL");
            assert.strictEquals((await op("stat", url)).size, 3);
            assert.strictEquals(await op("isFile", url), true);
            assert.strictEquals(await op("isDir", pathToFileURL(dir)), true);
            assert.strictEquals(await op("realpath", url), fs.realpathSync(file));
            for (const name of ["isFile", "isDir"]) {
                assert.strictEquals(await op(name, join(dir, "missing")), false);
                assert.strictEquals(await op(name, join(file, "child")), false);
                await expectError(() => op(name, ""), "VAEL_FS_INVALID_PATH");
            }
            await expectError(() => op("readFile", new URL("https://example.invalid/file")), "VAEL_FS_INVALID_PATH");
            await op("rm", url);
            assert.strictEquals(fs.isFileSync(file), false);
        });
    });

    test(`${label}: walk filters, depth, errors and ancestor cycles`, async () => {
        await withTempDir(async (dir) => {
            const sub = join(dir, "sub");
            fs.mkdirSync(sub);
            fs.writeTextFileSync(join(dir, "a.txt"), "a");
            fs.writeTextFileSync(join(sub, "b.txt"), "b");
            fs.writeTextFileSync(join(sub, "c.js"), "c");
            const paths = async (opts) => (await collect(op("walk", dir, opts))).map(e => e.path);
            assert.equals(await paths({ maxDepth: 0 }), [dir]);
            assert.equals(await paths({ maxDepth: 1 }), [dir, join(dir, "a.txt"), sub]);
            assert.equals(await paths({ exts: ["txt"] }), [join(dir, "a.txt"), join(sub, "b.txt")]);
            assert.equals(await paths({ match: [/b\.txt$/g] }), [join(sub, "b.txt")]);
            assert.equals(await paths({ skip: [/[/\\]sub$/] }), [dir, join(dir, "a.txt")]);
            assert.equals(await paths({ includeFiles: false }), [dir, sub]);
            assert.equals(await paths({ includeDirs: false }), [join(dir, "a.txt"), join(sub, "b.txt"), join(sub, "c.js")]);
            const missing = join(dir, "missing");
            const error = await expectError(() => collect(op("walk", missing)), "VAEL_FS_NOT_FOUND", fs.WalkError);
            assert.strictEquals(error.root, missing);
            assert.ok(error.cause instanceof fs.NotFoundError);
            // Root can bypass mode bits; do not claim unreadability in that case.
            if (platform !== "windows" && fs.uid() !== 0) {
                fs.chmodSync(sub, 0);
                try {
                    const denied = await expectError(() => collect(op("walk", sub)), "VAEL_FS_PERMISSION_DENIED", fs.WalkError);
                    assert.strictEquals(denied.root, sub);
                    assert.ok(fs.isPermissionDeniedError(denied.cause));
                } finally { fs.chmodSync(sub, 0o700); }
            }
            if (await canSymlink(dir)) {
                const cycle = join(sub, "ancestor");
                await op("symlink", dir, cycle, { type: "dir" });
                const links = await collect(op("walk", dir, { includeFiles: false, includeDirs: false }));
                assert.equals(links.map(e => e.path), [cycle]);
                assert.equals(await paths({ includeFiles: false, includeDirs: false, includeSymlinks: false }), []);
                // With canonicalization disabled a cycle would reach the depth
                // ceiling (or fail) without identity-based ancestor protection.
                const followed = await paths({ followSymlinks: true, canonicalize: false, maxDepth: Infinity });
                assert.equals(followed, [dir, join(dir, "a.txt"), sub, cycle, join(sub, "b.txt"), join(sub, "c.js")]);
                const canonical = fs.realpathSync(dir);
                assert.equals(await paths({ followSymlinks: true }), [
                    canonical,
                    join(canonical, "a.txt"),
                    join(canonical, "sub"),
                    join(canonical, "sub", "b.txt"),
                    join(canonical, "sub", "c.js"),
                ]);
            }
        });
    });

    test(`${label}: glob roots, exclusions, sorting and directory patterns`, async () => {
        await withTempDir(async (dir) => {
            fs.mkdirSync(join(dir, "sub"));
            fs.mkdirSync(join(dir, "sub/deep"));
            for (const name of ["z.txt", "A.TXT", "sub/b.txt", "sub/deep/c.txt"]) fs.writeTextFileSync(join(dir, name), name);
            const paths = async (pattern, opts = {}) =>
                (await collect(op("expandGlob", pattern, { root: dir, ...opts }))).map(e => e.path);
            assert.equals(await paths("**/*.txt"), [join(dir, "sub/b.txt"), join(dir, "sub/deep/c.txt"), join(dir, "z.txt")]);
            assert.equals(await paths("**/*.txt", { exclude: ["sub/**"] }), [join(dir, "z.txt")]);
            assert.equals(await paths("**/*.txt", { globstar: false }), [join(dir, "sub/b.txt")]);
            assert.equals(await paths("*.txt", { caseInsensitive: true }), [join(dir, "A.TXT"), join(dir, "z.txt")]);
            assert.equals(await paths("*/"), [join(dir, "sub")]);
            assert.equals(await paths("*/", { includeDirs: false }), []);
            const all = await paths("**/*", { includeDirs: false });
            assert.equals(all, [...new Set(all)].sort());
            assert.strictEquals(all.length, 4);
            assert.equals(await paths("{z,z}.txt", { extended: true }), [join(dir, "z.txt")]);
            assert.equals(await paths("missing*"), []);
        });
    });

    test(`${label}: metadata, hard links, timestamps and truncation`, async () => {
        await withTempDir(async (dir) => {
            const file = join(dir, "file");
            fs.writeTextFileSync(file, "abcdef");
            if (platform !== "windows") {
                await op("chmod", file, 0o640);
                assert.strictEquals((await op("stat", file)).mode & 0o777, 0o640);
                await op("chown", file, null, null);
                assert.strictEquals((await op("stat", file)).uid, fs.uid());
            }
            await op("link", file, join(dir, "hard"));
            fs.writeTextFileSync(file, "linked");
            assert.strictEquals(fs.readTextFileSync(join(dir, "hard")), "linked");
            await op("truncate", file, 2);
            assert.strictEquals(fs.readTextFileSync(file), "li");
            await op("truncate", file, 4);
            assert.equals(Array.from(fs.readFileSync(file)), [108, 105, 0, 0]);
            for (const value of [1_600_000_000, new Date(1_610_000_000_000)]) {
                await op("utimes", file, value, value);
                const ms = typeof value === "number" ? value * 1000 : value.getTime();
                const info = await op("stat", file);
                assert.ok(Math.abs(info.mtime.getTime() - ms) < 2000);
                assert.ok(Math.abs(info.atime.getTime() - ms) < 2000);
            }
            await op("truncate", file);
            assert.strictEquals(fs.statSync(file).size, 0);
            if (await canSymlink(dir)) {
                const link = join(dir, "symbolic");
                await op("symlink", file, link, { type: "file" });
                assert.strictEquals(await op("readlink", link), file);
                assert.strictEquals((await op("lstat", link)).isSymlink, true);
                assert.strictEquals((await op("stat", link)).isFile, true);
            }
        });
    });

    test(`${label}: ensure helpers and emptyDir are idempotent, not destructive`, async () => {
        await withTempDir(async (dir) => {
            const nested = join(dir, "nested/deep");
            await op("ensureDir", nested);
            await op("ensureDir", nested);
            const file = join(nested, "file");
            await op("ensureFile", file);
            fs.writeTextFileSync(file, "keep");
            await op("ensureFile", file);
            assert.strictEquals(fs.readTextFileSync(file), "keep");
            await expectError(() => op("ensureFile", nested));
            const hard = join(dir, "links/hard");
            await op("ensureLink", file, hard);
            await op("ensureLink", file, hard);
            fs.writeTextFileSync(file, "shared");
            assert.strictEquals(fs.readTextFileSync(hard), "shared");
            const other = join(dir, "other");
            fs.writeTextFileSync(other, "other");
            await expectError(() => op("ensureLink", other, hard), "VAEL_FS_ALREADY_EXISTS");
            if (await canSymlink(dir)) {
                const link = join(dir, "symbols/link");
                await op("ensureSymlink", file, link);
                await op("ensureSymlink", file, link);
                assert.strictEquals(fs.readlinkSync(link), file);
                await expectError(() => op("ensureSymlink", other, link), "VAEL_FS_ALREADY_EXISTS");
                await expectError(() => op("ensureFile", link));
            }
            const empty = join(dir, "empty");
            await op("emptyDir", empty);
            fs.mkdirSync(join(empty, "child"));
            fs.writeTextFileSync(join(empty, "child/file"), "x");
            await op("emptyDir", empty);
            assert.ok(fs.isDirSync(empty));
            assert.equals([...fs.readdirSync(empty)], []);
        });
    });

    test(`${label}: recursive copy and move enforce overwrite and descendant guards`, async () => {
        await withTempDir(async (dir) => {
            const source = join(dir, "source");
            fs.mkdirSync(source);
            const file = join(source, "file");
            fs.writeTextFileSync(file, "source");
            fs.utimesSync(file, 1_600_000_000, 1_600_000_000);
            const copy = join(dir, "copy");
            await op("cp", source, copy, { preserveTimestamps: true });
            assert.strictEquals(fs.readTextFileSync(join(copy, "file")), "source");
            assert.ok(Math.abs(fs.statSync(join(copy, "file")).mtime.getTime() - 1_600_000_000_000) < 2000);
            await expectError(() => op("cp", source, copy, { overwrite: false }), "VAEL_FS_ALREADY_EXISTS");
            fs.writeTextFileSync(join(copy, "file"), "old");
            await op("cp", source, copy, { overwrite: true });
            assert.strictEquals(fs.readTextFileSync(join(copy, "file")), "source");
            await expectError(() => op("cp", source, join(source, "child")));
            await expectError(() => op("move", source, join(source, "child")), "VAEL_FS_INVALID_ARGUMENT", fs.SubdirectoryMoveError);
            const destination = join(dir, "destination");
            fs.writeTextFileSync(destination, "old");
            await expectError(() => op("move", join(copy, "file"), destination, { overwrite: false }), "VAEL_FS_ALREADY_EXISTS");
            assert.strictEquals(fs.readTextFileSync(destination), "old");
            await op("move", join(copy, "file"), destination, { overwrite: true });
            assert.strictEquals(fs.readTextFileSync(destination), "source");
            assert.strictEquals(fs.isFileSync(join(copy, "file")), false);
            // Windows deliberately refuses no-clobber moves when no safe native
            // exclusive-rename primitive is available.
            if (platform !== "windows") {
                await op("move", source, join(dir, "moved"));
                assert.strictEquals(fs.isDirSync(source), false);
                assert.strictEquals(fs.readTextFileSync(join(dir, "moved/file")), "source");
            }
        });
    });

    test(`${label}: FsFile full resource surface and stream ownership`, async () => {
        await withTempDir(async (dir) => {
            const path = join(dir, "resource-full");
            const file = await op("create", path);
            const call = (name, ...args) => file[name + suffix](...args);
            try {
                assert.strictEquals(await call("write", new Uint8Array([65, 66, 67])), 3);
                await call("sync");
                await call("syncData");
                assert.strictEquals((await call("stat")).size, 3);
                await call("truncate", 2);
                assert.strictEquals((await call("stat")).size, 2);
                await call("utimes", new Date(1_600_000_000_000), 1_600_000_000);
                assert.ok(Math.abs((await call("stat")).mtime.getTime() - 1_600_000_000_000) < 2000);
                await call("lock");
                await call("unlock");
                assert.strictEquals(file.isTerminal(), false);
                await expectError(() => file.setRaw(true), "VAEL_FS_UNSUPPORTED");
                const pending = file.stat();
                await expectError(() => file.statSync(), "VAEL_FS_BAD_RESOURCE");
                await pending;
            } finally { file.close(); }
            file.close();
            await expectError(() => call("stat"), "VAEL_FS_BAD_RESOURCE");
            const reader = await op("open", path);
            try {
                const buffer = new Uint8Array(4);
                assert.strictEquals(await reader["read" + suffix](new Uint8Array(0)), 0);
                assert.strictEquals(await reader["read" + suffix](buffer), 2);
                assert.equals(Array.from(buffer.subarray(0, 2)), [65, 66]);
                assert.strictEquals(await reader["read" + suffix](buffer), null);
            } finally { reader[Symbol.dispose](); }
            reader.close();
            const writer = await op("open", path, { read: false, write: true, truncate: true });
            try {
                const stream = writer.writable;
                assert.strictEquals(stream, writer.writable);
                await expectError(() => writer.writeSync(new Uint8Array([0])), "VAEL_FS_BAD_RESOURCE");
                const sink = stream.getWriter();
                try {
                    await sink.write(new Uint8Array([88, 89]));
                    await sink.close();
                } finally { sink.releaseLock(); }
                // Streams have autoClose:false semantics: stream completion
                // releases its direction, but the caller still owns the file.
                assert.strictEquals(writer.statSync().size, 2);
            } finally { writer.close(); }
            const streamReader = await op("open", path);
            try {
                const stream = streamReader.readable;
                await expectError(() => streamReader.readSync(new Uint8Array(1)), "VAEL_FS_BAD_RESOURCE");
                const values = [];
                for await (const chunk of stream) values.push(...chunk);
                assert.equals(values, [88, 89]);
                assert.strictEquals(streamReader.statSync().size, 2);
            } finally { streamReader.close(); }
        });
    });
}

test("stream writes preserve bytes and split Unicode, enforce limits and abort mid-stream", async () => {
    await withTempDir(async (dir) => {
        for (const [name, values, expected] of [
            ["writeFile", [new Uint8Array([65]), new Uint8Array([66, 67])], "ABC"],
            ["writeTextFile", ["A", "\ud83d", "\ude00", "é"], "A😀é"],
        ]) {
            const file = join(dir, name);
            await fs[name](file, chunks(values));
            assert.strictEquals(fs.readTextFileSync(file), expected);
            await expectError(() => fs[name](file, chunks(values), { maxBytes: 1 }), "VAEL_FS_TOO_LARGE");
            assert.ok(fs.statSync(file).size <= 1);
            const controller = new AbortController();
            const reason = { marker: "custom abort" };
            let pulls = 0;
            let cancelled = false;
            const stream = new ReadableStream({
                pull(sink) {
                    pulls++;
                    if (pulls === 1) sink.enqueue(values[0]);
                    else {
                        // A pending second read must be interruptible. The
                        // timer only aborts after the first chunk hit disk.
                        assert.strictEquals(fs.statSync(file).size, 1);
                        setTimeout(() => controller.abort(reason), 0);
                        return new Promise(() => {});
                    }
                },
                cancel() { cancelled = true; },
            }, { highWaterMark: 0 });
            const error = await expectError(() => fs[name](file, stream, { signal: controller.signal }), "VAEL_FS_ABORTED");
            assert.strictEquals(error.cause, reason);
            assert.strictEquals(pulls, 2);
            assert.strictEquals(cancelled, true);
            assert.strictEquals(fs.readTextFileSync(file), "A");
            assert.strictEquals(stream.locked, false);
        }
    });
});

test("pre-aborted operations preserve custom reasons and leave disk untouched", async () => {
    await withTempDir(async (dir) => {
        const file = join(dir, "existing");
        fs.writeTextFileSync(file, "keep");
        const controller = new AbortController();
        const reason = new Error("test cancellation");
        controller.abort(reason);
        for (const [name, args] of [
            ["readFile", []], ["readTextFile", []],
            ["writeFile", [new Uint8Array([1])]], ["writeTextFile", ["lost"]],
            ["writeFileAtomic", ["lost"]],
        ]) {
            const error = await expectError(() => fs[name](file, ...args, { signal: controller.signal }), "VAEL_FS_ABORTED");
            assert.strictEquals(error.cause, reason);
            await expectError(() => fs[name + "Sync"](file, ...args, { signal: controller.signal }), "VAEL_FS_INVALID_ARGUMENT");
            assert.strictEquals(fs.readTextFileSync(file), "keep");
        }
        const absent = join(dir, "absent");
        await expectError(() => fs.writeFile(absent, chunks([new Uint8Array([1])]), { signal: controller.signal }), "VAEL_FS_ABORTED");
        assert.equals([...fs.readdirSync(dir)].map(e => e.name), ["existing"]);
    });
});

test("error classes preserve causes and predicates never invoke getters or proxy traps", async () => {
    const cause = new Error("cause");
    for (const [ErrorClass, code] of [[fs.NotFoundError, "VAEL_FS_NOT_FOUND"], [fs.AlreadyExistsError, "VAEL_FS_ALREADY_EXISTS"]]) {
        const error = new ErrorClass("test", cause);
        assert.ok(error instanceof Error);
        assert.strictEquals(error.cause, cause);
        assert.strictEquals(error.code, code);
    }
    const wrapped = new fs.WalkError(cause, "root");
    assert.strictEquals(wrapped.cause, cause);
    assert.strictEquals(wrapped.root, "root");
    assert.strictEquals(wrapped.code, "VAEL_FS_IO");
    let traps = 0;
    const getter = { get code() { traps++; throw new Error("getter invoked"); } };
    const proxy = new Proxy({}, {
        get() { traps++; throw new Error("get trap"); },
        getOwnPropertyDescriptor() { traps++; throw new Error("descriptor trap"); },
        getPrototypeOf() { traps++; throw new Error("prototype trap"); },
        ownKeys() { traps++; throw new Error("keys trap"); },
    });
    const revoked = Proxy.revocable({}, {});
    revoked.revoke();
    for (const predicate of [fs.isNotFoundError, fs.isAlreadyExistsError, fs.isPermissionDeniedError]) {
        for (const value of [null, undefined, 0, "", true, 1n, Symbol("error"), getter, Object.create(getter), proxy, revoked.proxy]) {
            assert.strictEquals(predicate(value), false);
        }
    }
    for (const [predicate, codes] of [
        [fs.isNotFoundError, ["ENOENT", "VAEL_FS_NOT_FOUND"]],
        [fs.isAlreadyExistsError, ["EEXIST", "VAEL_FS_ALREADY_EXISTS"]],
        [fs.isPermissionDeniedError, ["EACCES", "EPERM", "VAEL_FS_PERMISSION_DENIED"]],
    ]) {
        for (const code of codes) {
            assert.strictEquals(predicate({ code }), true);
            assert.strictEquals(predicate(Object.create({ code })), false);
        }
        assert.strictEquals(predicate({ code: "OTHER" }), false);
    }
    assert.strictEquals(traps, 0);
});

test("process filesystem context queries do not change umask", () => {
    assert.strictEquals(fs.isDirSync(fs.cwd()), true);
    if (platform !== "windows") {
        assert.ok(Number.isInteger(fs.uid()) && fs.uid() >= 0);
        assert.ok(Number.isInteger(fs.gid()) && fs.gid() >= 0);
        const mask = fs.umask();
        assert.ok(Number.isInteger(mask) && mask >= 0 && mask <= 0o777);
        assert.strictEquals(fs.umask(), mask);
    }
});

test("async filesystem work allows timer progress before completion", async () => {
    await withTempDir(async (dir) => {
        const file = join(dir, "progress");
        fs.writeFileSync(file, new Uint8Array(1024 * 1024));
        let completed = false;
        let progressed = false;
        const timer = new Promise(resolve => setTimeout(() => {
            progressed = !completed;
            resolve();
        }, 0));
        try {
            // A bounded chain keeps disk work outstanding long enough for a
            // timer turn, without relying on one read being slow on this host.
            for (let i = 0; i < 64; i++) await fs.readFile(file);
            completed = true;
            await timer;
            assert.strictEquals(progressed, true);
        } finally { await timer; }
    });
});
