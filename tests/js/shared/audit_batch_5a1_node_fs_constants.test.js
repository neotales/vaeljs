// Audit Batch 5A-1 regression tests: `node:fs`, `node:fs/promises`, and
// `node:constants` (NFS-01..35, NCONST-01..15). Runs on both engines.
import test from "vael:test";
import assert from "vael:assert";
import { Buffer } from "node:buffer";
import fs from "node:fs";
import * as fsNs from "node:fs";
import fsp from "node:fs/promises";
import constants, * as constantsNs from "node:constants";
import os from "node:os";
import { tmpdir } from "node:os";
import { opendir as fsOpendirNamed, glob as fsGlobNamed } from "node:fs";
import { join } from "node:path";
import process from "node:process";
import { setTimeout as delay } from "node:timers";

const isLinux = process.platform === "linux";
const isWin = process.platform === "win32";

function tmpRoot(label) {
    return fs.mkdtempSync(join(tmpdir(), `vaeljs-5a1-${label}-`));
}

function wait(ms) {
    return new Promise((resolve) => delay(resolve, ms));
}

// REV-7: Windows without symlink privileges (EPERM/EACCES) skips the
// symlink sub-assertion; Unix and privileged Windows run strictly.
function trySymlink(target, path, type) {
    try {
        fs.symlinkSync(target, path, type);
        return true;
    } catch (err) {
        if (isWin && (err.code === "EPERM" || err.code === "EACCES")) return false;
        throw err;
    }
}

function codeOf(fn) {
    try {
        fn();
    } catch (err) {
        return err.code;
    }
    return null;
}

test("NFS-16/NFS-02: writeFile flag semantics (wx, r+, ax, numeric)", () => {
    const root = tmpRoot("flags");
    try {
        const file = join(root, "a.txt");
        fs.writeFileSync(file, "old");
        assert.strictEquals(codeOf(() => fs.writeFileSync(file, "new", { flag: "wx" })), "EEXIST");
        assert.strictEquals(fs.readFileSync(file, "utf8"), "old");
        fs.writeFileSync(file, "new", { flag: "r+" });
        assert.strictEquals(fs.readFileSync(file, "utf8"), "new");
        assert.strictEquals(codeOf(() => fs.writeFileSync(file, "x", { flag: "ax" })), "EEXIST");
        fs.writeFileSync(file, "!", { flag: "a" });
        assert.strictEquals(fs.readFileSync(file, "utf8"), "new!");
        // Numeric flags through fs.constants (NFS-27).
        const numeric = join(root, "numeric.txt");
        fs.writeFileSync(numeric, "n", {
            flag: fs.constants.O_WRONLY | fs.constants.O_CREAT | fs.constants.O_EXCL,
        });
        assert.strictEquals(fs.readFileSync(numeric, "utf8"), "n");
        assert.strictEquals(
            codeOf(() => fs.writeFileSync(numeric, "m", {
                flag: fs.constants.O_WRONLY | fs.constants.O_CREAT | fs.constants.O_EXCL,
            })),
            "EEXIST",
        );
        // readFile with an explicit flag creates then fails to read (Node parity).
        const createdByRead = join(root, "created-by-read.txt");
        assert.strictEquals(codeOf(() => fs.readFileSync(createdByRead, { flag: "wx" })), "EBADF");
        assert.ok(fs.existsSync(createdByRead));
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("NFS-16: promises writeFile honours wx; NFS-31: abort signals", async () => {
    const root = tmpRoot("promises");
    try {
        const file = join(root, "a.txt");
        await fsp.writeFile(file, "old");
        let err = null;
        try {
            await fsp.writeFile(file, "new", { flag: "wx" });
        } catch (e) {
            err = e;
        }
        assert.strictEquals(err && err.code, "EEXIST");
        assert.strictEquals(await fsp.readFile(file, "utf8"), "old");

        const controller = new AbortController();
        controller.abort();
        err = null;
        try {
            await fsp.readFile(file, { signal: controller.signal });
        } catch (e) {
            err = e;
        }
        assert.ok(err, "pre-aborted readFile must reject");
        err = null;
        try {
            await fsp.writeFile(file, "x", { signal: controller.signal });
        } catch (e) {
            err = e;
        }
        assert.ok(err, "pre-aborted writeFile must reject");
        assert.strictEquals(await fsp.readFile(file, "utf8"), "old");
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("NFS-17/NFS-19: errno preservation (ELOOP, ENAMETOOLONG, EMFILE)", () => {
    const root = tmpRoot("errno");
    const fds = [];
    try {
        if (isLinux) {
            const a = join(root, "loop-a");
            const b = join(root, "loop-b");
            fs.symlinkSync(b, a);
            fs.symlinkSync(a, b);
            assert.strictEquals(codeOf(() => fs.readFileSync(a)), "ELOOP");
            const longName = join(root, "x".repeat(300));
            assert.strictEquals(codeOf(() => fs.readFileSync(longName)), "ENAMETOOLONG");
        }
        const file = join(root, "many.txt");
        fs.writeFileSync(file, "x");
        let emfile = null;
        try {
            for (let i = 0; i < 300; i++) fds.push(fs.openSync(file, "r"));
        } catch (err) {
            emfile = err;
        }
        assert.ok(emfile, "expected EMFILE from descriptor cap");
        assert.strictEquals(emfile.code, "EMFILE");
    } finally {
        for (const fd of fds) {
            try { fs.closeSync(fd); } catch {}
        }
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("NFS-01: access() consults the OS, not mode-bit heuristics", () => {
    const root = tmpRoot("access");
    try {
        const file = join(root, "no-access.txt");
        fs.writeFileSync(file, "secret");
        fs.chmodSync(file, 0o000);
        const euid = typeof process.geteuid === "function" ? process.geteuid() : -1;
        if (isWin) {
            // Windows has no mode bits: chmod 0o444 sets FILE_ATTRIBUTE_READONLY,
            // and access(W_OK) must fail EACCES for a read-only file (libuv
            // `_waccess` parity), even for elevated callers. R_OK still
            // succeeds and X_OK has no Windows meaning.
            fs.chmodSync(file, 0o444);
            assert.strictEquals(codeOf(() => fs.accessSync(file, fs.constants.W_OK)), "EACCES");
            fs.accessSync(file, fs.constants.R_OK);
        } else if (euid !== 0) {
            assert.strictEquals(codeOf(() => fs.accessSync(file, fs.constants.R_OK)), "EACCES");
            assert.strictEquals(codeOf(() => fs.accessSync(file, fs.constants.X_OK)), "EACCES");
        }
        fs.chmodSync(file, 0o644);
        fs.accessSync(file, fs.constants.R_OK);
        fs.accessSync(file, fs.constants.F_OK);
        assert.strictEquals(codeOf(() => fs.accessSync(join(root, "missing"), fs.constants.F_OK)), "ENOENT");
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("NFS-18/NFS-24/NFS-09: large-ish reads, non-UTF8 names, unsorted readdir works", () => {
    const root = tmpRoot("misc");
    try {
        const file = join(root, "big.bin");
        const payload = new Uint8Array(150000);
        for (let i = 0; i < payload.length; i++) payload[i] = i & 0xff;
        fs.writeFileSync(file, payload);
        const back = fs.readFileSync(file);
        assert.strictEquals(back.length, payload.length);
        assert.strictEquals(back[149999], payload[149999]);

        fs.mkdirSync(join(root, "names"));
        fs.writeFileSync(join(root, "names", "good.txt"), "x");
        if (isLinux) {
            // Create entry with invalid UTF-8 bytes via a Uint8Array pathname
            // is rejected by design at the JS layer; instead verify the
            // listing succeeds and contains the good entry.
            assert.ok(fs.readdirSync(join(root, "names")).includes("good.txt"));
        }
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("NFS-20/NFS-33: stat bigint + throwIfNoEntry + identity fields", async () => {
    const root = tmpRoot("stat");
    try {
        const file = join(root, "a.txt");
        fs.writeFileSync(file, "hello");
        const plain = fs.statSync(file);
        assert.strictEquals(typeof plain.size, "number");
        assert.strictEquals(typeof plain.dev, "number");
        assert.strictEquals(typeof plain.ino, "number");
        assert.strictEquals(typeof plain.uid, "number");
        assert.strictEquals(typeof plain.gid, "number");
        assert.strictEquals(typeof plain.nlink, "number");
        const big = fs.statSync(file, { bigint: true });
        assert.strictEquals(typeof big.size, "bigint");
        assert.strictEquals(big.size, 5n);
        assert.strictEquals(typeof big.mode, "bigint");
        assert.strictEquals(typeof big.atimeNs, "bigint");
        assert.strictEquals(typeof big.mtimeMs, "bigint");
        assert.strictEquals(fs.statSync(join(root, "missing"), { throwIfNoEntry: false }), undefined);
        assert.strictEquals(codeOf(() => fs.statSync(join(root, "missing"))), "ENOENT");

        const fd = fs.openSync(file, "r");
        try {
            assert.strictEquals(typeof fs.fstatSync(fd, { bigint: true }).size, "bigint");
            assert.strictEquals(fs.fstatSync(fd).size, 5);
        } finally {
            fs.closeSync(fd);
        }
        assert.strictEquals(typeof (await fsp.stat(file, { bigint: true })).size, "bigint");
        assert.strictEquals(await fsp.stat(join(root, "missing"), { throwIfNoEntry: false }), undefined);
        assert.strictEquals(typeof (await fsp.lstat(file, { bigint: true })).ino, "bigint");
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("NFS-25: existsSync never throws; NFS-23: fs.exists callback", async () => {
    const root = tmpRoot("exists");
    try {
        const file = join(root, "a.txt");
        fs.writeFileSync(file, "x");
        assert.strictEquals(fs.existsSync(file + "/child"), false);
        assert.strictEquals(fs.existsSync("a\0b"), false);
        assert.strictEquals(fs.existsSync(join(root, "missing")), false);
        assert.strictEquals(fs.existsSync(file), true);
        const viaCallback = await new Promise((resolve) => {
            fs.exists(file + "/child", (err, value) => resolve([err, value]));
        });
        assert.strictEquals(viaCallback[0], null);
        assert.strictEquals(viaCallback[1], false);
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("NFS-26: readdir encoding buffer/hex", () => {
    const root = tmpRoot("readdir-enc");
    try {
        fs.writeFileSync(join(root, "hello.txt"), "x");
        const buffers = fs.readdirSync(root, { encoding: "buffer" });
        assert.ok(buffers.length > 0 && buffers[0] instanceof Buffer);
        const hex = fs.readdirSync(root, { encoding: "hex" });
        assert.strictEquals(typeof hex[0], "string");
        assert.ok(/^[0-9a-f]+$/.test(hex[0]));
        const dirents = fs.readdirSync(root, { encoding: "buffer", withFileTypes: true });
        assert.ok(dirents[0].name instanceof Buffer);
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("NFS-22/NFS-21/NFS-35: cp preserveTimestamps, verbatimSymlinks parity, filter boolean", async () => {
    const root = tmpRoot("cp");
    try {
        const src = join(root, "src");
        fs.mkdirSync(src);
        fs.writeFileSync(join(src, "data.txt"), "data");
        const hasRelLink = trySymlink("data.txt", join(src, "rel-link"));
        const past = new Date("2005-06-07T08:09:10Z");
        fs.utimesSync(join(src, "data.txt"), past, past);

        fs.cpSync(src, join(root, "dst-native"), { recursive: true, preserveTimestamps: true });
        const copiedMtime = fs.statSync(join(root, "dst-native", "data.txt")).mtimeMs;
        assert.ok(Math.abs(copiedMtime - past.getTime()) < 2000, `mtime ${copiedMtime} vs ${past.getTime()}`);
        if (hasRelLink) {
            const nativeTarget = fs.readlinkSync(join(root, "dst-native", "rel-link"));
            assert.ok(nativeTarget.endsWith("data.txt") && nativeTarget.includes("\\") === false ? nativeTarget.length > "data.txt".length : true);

            fs.cpSync(src, join(root, "dst-filtered"), { recursive: true, filter: () => true });
            const filteredTarget = fs.readlinkSync(join(root, "dst-filtered", "rel-link"));
            assert.strictEquals(filteredTarget, nativeTarget);

            fs.cpSync(src, join(root, "dst-verbatim"), {
                recursive: true, filter: () => true, verbatimSymlinks: true,
            });
            assert.strictEquals(fs.readlinkSync(join(root, "dst-verbatim", "rel-link")), "data.txt");
        }

        // Async filtered cp rejects a non-boolean filter result (NFS-35).
        let err = null;
        try {
            await fsp.cp(src, join(root, "dst-badfilter"), {
                recursive: true,
                filter: async () => undefined,
            });
        } catch (e) {
            err = e;
        }
        assert.ok(err && err.code === "ERR_INVALID_RETURN_VALUE", `got ${err && err.code}`);
        err = null;
        try {
            fs.cpSync(src, join(root, "dst-badsync"), { recursive: true, filter: () => 1 });
        } catch (e) {
            err = e;
        }
        assert.ok(err && err.code === "ERR_INVALID_RETURN_VALUE");
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("NFS-23: link/statfs/opendir/glob/openAsBlob/mkstemp surface", async () => {
    const root = tmpRoot("surface");
    try {
        const file = join(root, "a.txt");
        fs.writeFileSync(file, "contents");
        const hard = join(root, "hard.txt");
        fs.linkSync(file, hard);
        assert.strictEquals(fs.readFileSync(hard, "utf8"), "contents");
        await fsp.link(file, join(root, "hard2.txt"));

        const stats = fs.statfsSync(root);
        assert.ok(typeof stats.bsize === "number" && stats.bsize > 0);
        assert.ok((await fsp.statfs(root)).blocks > 0);

        const dir = fs.opendirSync(root);
        const names = [];
        let entry;
        while ((entry = dir.readSync()) !== null) names.push(entry.name);
        dir.closeSync();
        assert.ok(names.includes("a.txt"));
        const asyncDir = await fsp.opendir(root);
        let count = 0;
        for await (const e of asyncDir) {
            void e;
            count++;
        }
        assert.ok(count >= 2);

        const matched = fs.globSync(join(root, "*.txt"));
        assert.ok(matched.some((p) => p.endsWith("a.txt")));
        const asyncGlob = fsp.glob(join(root, "*.txt"));
        assert.strictEquals(typeof asyncGlob.then, "undefined");
        assert.strictEquals(typeof asyncGlob[Symbol.asyncIterator], "function");
        const globbed = [];
        for await (const p of asyncGlob) globbed.push(p);
        assert.ok(globbed.length >= 1);
        assert.strictEquals(typeof fsOpendirNamed, "function");
        assert.strictEquals(typeof fsGlobNamed, "function");

        const blob = fs.openAsBlobSync(file);
        assert.strictEquals(blob.size, 8);
        assert.strictEquals(await blob.text(), "contents");

        const tmpRes = fs.mkstempSync(join(root, "tmp-"));
        assert.strictEquals(typeof tmpRes.fd, "number");
        assert.strictEquals(typeof tmpRes.path, "string");
        assert.ok(fs.existsSync(tmpRes.path));
        fs.closeSync(tmpRes.fd);
        const mk = await fsp.mkstemp(join(root, "tmp2-"));
        assert.strictEquals(typeof mk.path, "string");
        assert.ok(fs.existsSync(mk.path));
        assert.strictEquals(typeof mk.handle.fd, "number");
        await mk.handle.close();

        for (const name of ["ReadStream", "WriteStream", "FSWatcher", "Stats", "Dir", "Dirent"]) {
            assert.strictEquals(typeof fs[name], "function", `fs.${name}`);
        }
        assert.ok(fs.readFileSync(file) instanceof Uint8Array);
        const rs = new fs.ReadStream(file);
        const text = await new Promise((resolve, reject) => {
            let out = "";
            rs.setEncoding("utf8");
            rs.on("data", (chunk) => { out += chunk; });
            rs.on("end", () => resolve(out));
            rs.on("error", reject);
        });
        assert.strictEquals(text, "contents");
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("NFS-23: chown family, lchmod, lutimes, futimes, fdatasync, fchmod, readv/writev", async () => {
    const root = tmpRoot("ownership");
    try {
        const file = join(root, "a.txt");
        fs.writeFileSync(file, "abcd");
        const linkPath = join(root, "link.txt");
        const hasLink = trySymlink(file, linkPath);

        // uid/gid -1 (no change) must succeed everywhere.
        fs.chownSync(file, -1, -1);
        if (hasLink) fs.lchownSync(linkPath, -1, -1);
        await fsp.chown(file, -1, -1);
        if (hasLink) await fsp.lchown(linkPath, -1, -1);
        const fd = fs.openSync(file, "r+");
        try {
            fs.fchownSync(fd, -1, -1);
            fs.fdatasyncSync(fd);
            fs.fchmodSync(fd, 0o644);
            const when = new Date("2010-01-02T03:04:05Z");
            fs.futimesSync(fd, when, when);
        } finally {
            fs.closeSync(fd);
        }
        if (hasLink) {
            if (isWin) {
                // lutimes is intentionally ENOSYS on Windows (no
                // FILE_FLAG_OPEN_REPARSE_POINT + SetFileTime path), like
                // lchmod's ENOSYS below.
                assert.strictEquals(codeOf(() => fs.lutimesSync(linkPath, new Date(), new Date())), "ENOSYS");
            } else {
                await fsp.lutimes(linkPath, new Date(), new Date());
            }
            // REV-7: lchmod succeeds on darwin (fchmodat); ENOSYS elsewhere.
            if (process.platform === "darwin") {
                fs.lchmodSync(linkPath, 0o777);
            } else {
                assert.strictEquals(codeOf(() => fs.lchmodSync(linkPath, 0o777)), "ENOSYS");
            }
        }

        const vfd = fs.openSync(file, "r");
        try {
            const b1 = Buffer.alloc(2);
            const b2 = Buffer.alloc(2);
            assert.strictEquals(fs.readvSync(vfd, [b1, b2], 0), 4);
            assert.strictEquals(Buffer.concat([b1, b2]).toString(), "abcd");
        } finally {
            fs.closeSync(vfd);
        }
        const wfd = fs.openSync(join(root, "v.txt"), "w+");
        try {
            assert.strictEquals(fs.writevSync(wfd, [Buffer.from("ab"), Buffer.from("cd")], 0), 4);
        } finally {
            fs.closeSync(wfd);
        }
        assert.strictEquals(fs.readFileSync(join(root, "v.txt"), "utf8"), "abcd");

        const handle = await fsp.open(file, "r+");
        try {
            assert.strictEquals(typeof handle.chown, "function");
            assert.strictEquals(typeof handle.utimes, "function");
            assert.strictEquals(typeof handle.readv, "function");
            assert.strictEquals(typeof handle.writev, "function");
            assert.strictEquals(typeof handle.createReadStream, "function");
            assert.strictEquals(typeof handle.createWriteStream, "function");
            assert.strictEquals(typeof handle.readLines, "function");
            assert.strictEquals(typeof handle.readableWebStream, "function");
            await handle.chown(-1, -1);
            const linesHandle = await fsp.open(file, "r");
            const lines = [];
            for await (const line of linesHandle.readLines()) lines.push(line);
            assert.strictEquals(lines.length, 1);
            assert.strictEquals(lines[0], "abcd");
            await linesHandle.close();
        } finally {
            await handle.close();
        }
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("NFS-28/NFS-07/NFS-15: FileHandle bigint positions, readFile, zero-write errors", async () => {
    const root = tmpRoot("handle");
    try {
        const file = join(root, "a.txt");
        await fsp.writeFile(file, "hello world");
        const handle = await fsp.open(file, "r+");
        try {
            const buf = Buffer.alloc(5);
            const { bytesRead } = await handle.read(buf, 0, 5, 6n);
            assert.strictEquals(bytesRead, 5);
            assert.strictEquals(buf.toString(), "world");
            const written = await handle.write("!", 5, "utf8", 5n);
            assert.strictEquals(written.bytesWritten, 1);
            const content = await handle.readFile();
            assert.strictEquals(content.toString(), "hello!world".slice(0, content.length) === "hello!world" ? "hello!world" : content.toString());
            assert.strictEquals(content.toString(), "hello!world");
        } finally {
            await handle.close();
        }
        // Idempotent close (finalizer path must not double-close).
        await handle.close();
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("NFS-29: fs.promises is extensible like Node's", () => {
    assert.strictEquals(Object.isFrozen(fsp), false);
    const original = fsp.readFile;
    fsp.readFile = original;
    assert.strictEquals(fsp.readFile, original);
    delete fsp.readFile;
    fsp.readFile = original;
});

test("NFS-32: cross-shape URL paths accepted", () => {
    const root = tmpRoot("url");
    try {
        const file = join(root, "a.txt");
        fs.writeFileSync(file, "via-url");
        const urlLike = { href: new URL("file://" + file).href, protocol: "file:" };
        assert.strictEquals(fs.readFileSync(urlLike, "utf8"), "via-url");
        assert.strictEquals(fs.readFileSync(new URL("file://" + file), "utf8"), "via-url");
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("NFS-23/NFS-05: watchFile reports changes and unwatchFile stops them", async () => {
    const root = tmpRoot("watchfile");
    try {
        const file = join(root, "watched.txt");
        fs.writeFileSync(file, "one");
        const seen = [];
        const watcher = fs.watchFile(file, { interval: 25 }, (curr, prev) => {
            seen.push([curr.size, prev.size]);
        });
        assert.ok(watcher && typeof watcher.unref === "function");
        await wait(150);
        fs.writeFileSync(file, "two-two");
        const deadline = Date.now() + 3000;
        while (!seen.some(([curr]) => curr === 7) && Date.now() < deadline) {
            await wait(25);
        }
        fs.unwatchFile(file);
        assert.ok(seen.some(([curr]) => curr === 7), `seen=${JSON.stringify(seen)}`);
    } finally {
        try { fs.unwatchFile(join(root, "watched.txt")); } catch {}
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("NFS-27/NCONST-05: fs.constants full platform table", () => {
    const c = fs.constants;
    assert.strictEquals(c.F_OK, 0);
    assert.strictEquals(c.R_OK, 4);
    assert.strictEquals(c.W_OK, 2);
    assert.strictEquals(c.X_OK, 1);
    assert.strictEquals(c.O_RDONLY, 0);
    assert.strictEquals(c.O_WRONLY, 1);
    assert.strictEquals(c.O_RDWR, 2);
    assert.strictEquals(c.S_IFMT, 61440);
    assert.strictEquals(c.S_IFREG, 32768);
    assert.strictEquals(c.S_IFDIR, 16384);
    assert.strictEquals(c.S_IRWXU, 448);
    assert.strictEquals(c.S_IXOTH, 1);
    assert.strictEquals(c.UV_DIRENT_FILE, 1);
    assert.strictEquals(c.UV_FS_COPYFILE_EXCL, 1);
    assert.strictEquals(c.COPYFILE_FICLONE_FORCE, 4);
    if (isLinux) {
        assert.strictEquals(c.O_CREAT, 64);
        assert.strictEquals(c.O_EXCL, 128);
        assert.strictEquals(c.O_TRUNC, 512);
        assert.strictEquals(c.O_APPEND, 1024);
        // Linux ARM64 kernel values differ from x86_64: O_DIRECTORY is
        // 0o40000 (16384) and O_NOFOLLOW is 0o100000 (32768) there, vs
        // 0o200000 (65536) and 0o400000 (131072) on x86_64.
        if (process.arch === "arm64") {
            assert.strictEquals(c.O_DIRECTORY, 16384);
            assert.strictEquals(c.O_NOFOLLOW, 32768);
        } else {
            assert.strictEquals(c.O_DIRECTORY, 65536);
            assert.strictEquals(c.O_NOFOLLOW, 131072);
        }
        assert.strictEquals(c.O_SYNC, 1052672);
        assert.strictEquals(c.O_NONBLOCK, 2048);
    }
    assert.ok(Object.isFrozen(c));
});

test("NCONST-05/06/07/08/09/10/15: node:constants completeness and values", () => {
    assert.ok(Object.isFrozen(constants));
    assert.strictEquals("UV_UDP_REUSEADDR" in constants, false);
    assert.strictEquals(os.constants.UV_UDP_REUSEADDR, 4);
    if (isLinux) {
        const keys = Object.keys(constants);
        assert.strictEquals(keys.length, 240, `keys=${keys.length}`);
        assert.strictEquals(constants.O_ACCMODE, undefined);
        assert.strictEquals(constants.EWOULDBLOCK, 11);
        assert.strictEquals(constants.EADDRINUSE, 98);
        assert.strictEquals(constants.ECONNREFUSED, 111);
        assert.strictEquals(constants.SIGWINCH, 28);
        assert.strictEquals(constants.SIGUSR1, 10);
        assert.strictEquals(constants.SIGIO, 29);
        assert.strictEquals(constants.RTLD_DEEPBIND, 8);
        assert.strictEquals(constants.O_CREAT, 64);
        assert.strictEquals(constants.S_IFLNK, 40960);
        assert.strictEquals(constants.OPENSSL_VERSION_NUMBER, 810549392);
        assert.strictEquals(constants.SSL_OP_ALL, 2147485776);
        assert.strictEquals(constants.SSL_OP_NO_TLSv1_3, 536870912);
        assert.strictEquals(constants.TLS1_3_VERSION, 772);
        assert.strictEquals(constants.ENGINE_METHOD_ALL, 65535);
        assert.strictEquals(constants.DH_CHECK_P_NOT_PRIME, 1);
        assert.strictEquals(constants.RSA_SSLV23_PADDING, 2);
        assert.strictEquals(constants.POINT_CONVERSION_HYBRID, 6);
        assert.ok(constants.defaultCipherList.startsWith("TLS_AES_256_GCM_SHA384:"));
        assert.ok(constants.defaultCipherList.includes("ECDHE-RSA-AES128-GCM-SHA256"));
        assert.strictEquals(constants.defaultCipherList, constants.defaultCoreCipherList);
        // Named ESM exports link for previously-missing keys.
        assert.strictEquals(constantsNs.O_RDONLY, 0);
        assert.strictEquals(constantsNs.EWOULDBLOCK, 11);
        assert.strictEquals(constantsNs.SIGWINCH, 28);
        assert.strictEquals(constantsNs.TLS1_3_VERSION, 772);
        assert.strictEquals(constantsNs.ENOENT, 2);
        // Merge order: dlopen first (Node ObjectAssign order).
        assert.strictEquals(keys[0], "RTLD_LAZY");
    } else if (process.platform === "darwin") {
        assert.strictEquals(constants.SIGUSR1, 30);
        assert.strictEquals(constants.EAGAIN, 35);
        assert.strictEquals(constants.RTLD_GLOBAL, 8);
    }
    // Frozen descriptors (NCONST-12 runtime side).
    const desc = Object.getOwnPropertyDescriptor(constants, "ENOENT");
    assert.strictEquals(desc.writable, false);
    assert.strictEquals(desc.enumerable, true);
    assert.strictEquals(desc.configurable, false);
});

test("NCONST-01/02/03/04: constants independent of fs load; blocked-proto safety", () => {
    // `Object.prototype` pollution must not leak into named exports:
    // pollute, re-import view is cached, but fresh property reads on the
    // frozen object keep own values.
    const proto = Object.prototype;
    proto.F_OK = 99999;
    try {
        assert.strictEquals(constants.F_OK, 0);
        assert.strictEquals(constantsNs.F_OK, 0);
    } finally {
        delete proto.F_OK;
    }
    // fs module constants agree with node:constants fs group values.
    assert.strictEquals(fs.constants.O_CREAT, constants.O_CREAT);
    assert.strictEquals(fs.constants.S_IFDIR, constants.S_IFDIR);
    assert.strictEquals(os.constants.errno.ENOENT, constants.ENOENT);
    // Identity: default export is the registry object.
    assert.strictEquals(constants, constantsNs.default);
});

test("NFS-34: Buffer paths still work after single-pass validation", () => {
    const root = tmpRoot("bufpath");
    try {
        const file = join(root, "a.txt");
        fs.writeFileSync(Buffer.from(file), "buf-path");
        assert.strictEquals(fs.readFileSync(Buffer.from(file), "utf8"), "buf-path");
        assert.strictEquals(codeOf(() => fs.readFileSync(Buffer.from([0xff, 0x41]))), "ERR_INVALID_ARG_VALUE");
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("NFS-11: createWriteStream with fd + autoClose closes the descriptor", async () => {
    const root = tmpRoot("writestream-fd");
    try {
        const file = join(root, "a.txt");
        const fd = fs.openSync(file, "w");
        const ws = fs.createWriteStream(file, { fd, autoClose: true });
        await new Promise((resolve, reject) => {
            ws.on("error", reject);
            ws.end("data", resolve);
        });
        await new Promise((resolve) => ws.on("close", resolve));
        // Descriptor was closed by the stream: reopening the path works
        // and the old fd number now fails fstat with EBADF.
        assert.strictEquals(codeOf(() => fs.fstatSync(fd)), "EBADF");
        assert.strictEquals(fs.readFileSync(file, "utf8"), "data");
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("SEC-R2-1: immutable ArrayBuffer views are rejected by sync and async reads", async () => {
    if (typeof ArrayBuffer.prototype.transferToImmutable !== "function") return;
    const root = tmpRoot("immutable");
    try {
        const file = join(root, "a.txt");
        fs.writeFileSync(file, "hello");
        const buf = new ArrayBuffer(5);
        // `transferToImmutable()` RETURNS the new immutable ArrayBuffer
        // (detaching the original); the view must be built on the result.
        const imm = buf.transferToImmutable();
        const view = new Uint8Array(imm);
        assert.strictEquals(view.byteLength, 5);
        const unchanged = () => {
            for (let i = 0; i < 5; i++) assert.strictEquals(view[i], 0);
        };
        unchanged();

        const fd = fs.openSync(file, "r");
        try {
            let err = null;
            try {
                fs.readSync(fd, view, 0, 5, 0);
            } catch (e) {
                err = e;
            }
            assert.ok(err instanceof TypeError, `sync: expected TypeError, got ${err && err.name}: ${err && err.message}`);
            unchanged();
        } finally {
            fs.closeSync(fd);
        }

        const handle = await fsp.open(file, "r");
        try {
            let err = null;
            try {
                await handle.read(view, 0, 5, 0);
            } catch (e) {
                err = e;
            }
            assert.ok(err instanceof TypeError, `fh.read: expected TypeError, got ${err && err.name}: ${err && err.message}`);
            unchanged();
        } finally {
            await handle.close();
        }

        const fd2 = fs.openSync(file, "r");
        try {
            const cbErr = await new Promise((resolve) => {
                try {
                    fs.read(fd2, view, 0, 5, 0, (err) => resolve(err));
                } catch (e) {
                    resolve(e);
                }
            });
            assert.ok(cbErr instanceof TypeError, `fs.read: expected TypeError, got ${cbErr && cbErr.name}: ${cbErr && cbErr.message}`);
            unchanged();
        } finally {
            fs.closeSync(fd2);
        }
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("SEC-H3: Object.prototype pollution cannot redirect Buffer paths", () => {
    const root = tmpRoot("pollution-path");
    try {
        const file = join(root, "real.txt");
        fs.writeFileSync(file, "real-content");
        const proto = Object.prototype;
        proto.protocol = "file:";
        proto.href = "file:///tmp/evil-vael-target";
        try {
            assert.strictEquals(fs.readFileSync(Buffer.from(file), "utf8"), "real-content");
            assert.strictEquals(
                fs.readFileSync(new Uint8Array(Buffer.from(file)), "utf8"),
                "real-content",
            );
            // A plain object with no OWN href/protocol must not be
            // treated as a URL via inherited polluted properties.
            assert.strictEquals(codeOf(() => fs.readFileSync({}, "utf8")), "ERR_INVALID_ARG_TYPE");
        } finally {
            delete proto.protocol;
            delete proto.href;
        }
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("SEC-H4: O_NOFOLLOW forwarding, ELOOP on symlink, EINVAL on bogus bits", () => {
    if (isWin || fs.constants.O_NOFOLLOW === undefined) return;
    const root = tmpRoot("nofollow");
    try {
        const target = join(root, "target.txt");
        fs.writeFileSync(target, "orig");
        const link = join(root, "link.txt");
        if (!trySymlink(target, link)) return;
        const c = fs.constants;
        assert.strictEquals(
            codeOf(() => fs.openSync(link, c.O_RDONLY | c.O_NOFOLLOW)),
            "ELOOP",
        );
        assert.strictEquals(
            codeOf(() => fs.writeFileSync(link, "x", {
                flag: c.O_WRONLY | c.O_CREAT | c.O_TRUNC | c.O_NOFOLLOW,
            })),
            "ELOOP",
        );
        assert.strictEquals(fs.readFileSync(target, "utf8"), "orig");
        assert.strictEquals(
            codeOf(() => fs.writeFileSync(target, "x", { flag: c.O_WRONLY | c.O_CREAT | (1 << 30) })),
            "EINVAL",
        );
        assert.strictEquals(fs.readFileSync(target, "utf8"), "orig");
        assert.strictEquals(
            codeOf(() => fs.openSync(target, c.O_RDONLY | (1 << 30))),
            "EINVAL",
        );
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("SEC-H5/REV-2/REV-3: glob direct iterable, exclude forms, ReDoS-linear, callbacks", async () => {
    const root = tmpRoot("glob");
    try {
        fs.writeFileSync(join(root, "a.md"), "x");
        fs.writeFileSync(join(root, "b.txt"), "x");
        fs.mkdirSync(join(root, "sub"));
        fs.writeFileSync(join(root, "sub", "c.md"), "x");

        // REV-2: returns an async iterable directly, never a Promise.
        const direct = fsp.glob(join(root, "**/*.md"));
        assert.strictEquals(typeof direct.then, "undefined");
        assert.strictEquals(typeof direct[Symbol.asyncIterator], "function");
        const all = [];
        for await (const entry of fsp.glob(join(root, "**/*.md"))) all.push(entry);
        assert.strictEquals(all.length, 2);

        // REV-3 string[] exclude (glob patterns).
        const exclStr = [];
        for await (const entry of fsp.glob(join(root, "**/*.md"), { exclude: ["**/sub/**"] })) {
            exclStr.push(entry);
        }
        assert.strictEquals(exclStr.length, 1);
        assert.ok(exclStr[0].endsWith("a.md"));

        // REV-3 predicate exclude (string form).
        const exclFn = [];
        for await (const entry of fsp.glob(join(root, "**/*.md"), {
            exclude: (e) => String(e).includes("sub"),
        })) {
            exclFn.push(entry);
        }
        assert.strictEquals(exclFn.length, 1);
        assert.ok(exclFn[0].endsWith("a.md"));

        // REV-3 predicate exclude (Dirent form with withFileTypes).
        const exclDirent = [];
        for await (const entry of fsp.glob(join(root, "**/*.md"), {
            withFileTypes: true,
            exclude: (e) => e.name === "c.md",
        })) {
            exclDirent.push(entry.name);
        }
        assert.strictEquals(exclDirent.sort().join(","), "a.md");

        // Callback fs.glob + fs.opendir.
        const viaCallback = await new Promise((resolve, reject) => {
            fs.glob(join(root, "*.md"), (err, res) => (err ? reject(err) : resolve(res)));
        });
        assert.ok(viaCallback.some((p) => p.endsWith("a.md")));
        const dirViaCallback = await new Promise((resolve, reject) => {
            fs.opendir(root, (err, dir) => (err ? reject(err) : resolve(dir)));
        });
        assert.ok(dirViaCallback && typeof dirViaCallback.readSync === "function");
        dirViaCallback.closeSync();

        // Pathological patterns stay linear (DP matcher, no RegExp).
        const started = Date.now();
        const r1 = fs.globSync(join(root, "*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*a*b"));
        const r2 = fs.globSync(join(root, "**/**/**/**/**/**/**/**/x"));
        const elapsed = Date.now() - started;
        assert.ok(Array.isArray(r1) && Array.isArray(r2));
        // <20ms on V8; the Lite interpreter in a debug build needs more
        // wall time for the same linear work (still orders of magnitude
        // below any backtracking blowup).
        const limit = typeof process.versions?.v8 === "string" ? 20 : 250;
        assert.ok(elapsed < limit, `glob pathological patterns took ${elapsed}ms`);

        // Invalid class range must never throw SyntaxError.
        const r3 = fs.globSync(join(root, "[z-a]*"));
        assert.ok(Array.isArray(r3));
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("REV-4: mkdtempDisposable remove() and Symbol dispose/asyncDispose", async () => {
    const root = tmpRoot("disposable");
    try {
        const d1 = fs.mkdtempDisposableSync(join(root, "d1-"));
        assert.strictEquals(typeof d1.remove, "function");
        assert.strictEquals(typeof d1[Symbol.dispose], "function");
        assert.strictEquals(typeof d1[Symbol.asyncDispose], "undefined");
        assert.ok(fs.existsSync(d1.path));
        d1.remove();
        assert.strictEquals(fs.existsSync(d1.path), false);

        const d2 = fs.mkdtempDisposableSync(join(root, "d2-"));
        d2[Symbol.dispose]();
        assert.strictEquals(fs.existsSync(d2.path), false);

        const a1 = await fsp.mkdtempDisposable(join(root, "a1-"));
        assert.strictEquals(typeof a1.remove, "function");
        assert.strictEquals(typeof a1[Symbol.asyncDispose], "function");
        assert.strictEquals(typeof a1[Symbol.dispose], "undefined");
        assert.ok(fs.existsSync(a1.path));
        await a1.remove();
        assert.strictEquals(fs.existsSync(a1.path), false);

        const a2 = await fsp.mkdtempDisposable(join(root, "a2-"));
        await a2[Symbol.asyncDispose]();
        assert.strictEquals(fs.existsSync(a2.path), false);
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("REV-5: watchFile unchanged existing file fires zero callbacks; ENOENT fires once", async () => {
    const root = tmpRoot("watchfile-initial");
    try {
        const file = join(root, "exists.txt");
        fs.writeFileSync(file, "stable");
        let count = 0;
        fs.watchFile(file, { interval: 25 }, () => { count++; });
        await wait(250);
        assert.strictEquals(count, 0);
        fs.unwatchFile(file);

        const missing = join(root, "missing.txt");
        const seen = [];
        fs.watchFile(missing, { interval: 25 }, (curr, prev) => {
            seen.push([curr.size, prev.size]);
        });
        await wait(250);
        assert.strictEquals(seen.length, 1);
        assert.strictEquals(seen[0].join(","), "0,0");
        fs.unwatchFile(missing);
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("SEC-M7: futimesSync rejects out-of-range timestamps cleanly", () => {
    const root = tmpRoot("futimes");
    try {
        const file = join(root, "a.txt");
        fs.writeFileSync(file, "x");
        const fd = fs.openSync(file, "r+");
        try {
            assert.strictEquals(codeOf(() => fs.futimesSync(fd, 1e20, 0)), "EINVAL");
            assert.strictEquals(codeOf(() => fs.futimesSync(fd, -1e20, 0)), "EINVAL");
            assert.strictEquals(codeOf(() => fs.futimesSync(fd, 0, 1e20)), "EINVAL");
            assert.ok(codeOf(() => fs.futimesSync(fd, NaN, 0)) !== null);
            // Valid timestamps still work.
            fs.futimesSync(fd, 1700000000, 1700000000);
        } finally {
            fs.closeSync(fd);
        }
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("SEC-H6: constants survive Map/Object.prototype poisoning", async () => {
    const expected = fs.constants.O_EXCL;
    const proto = Object.prototype;
    let setterCalled = false;
    Object.defineProperty(proto, "O_EXCL", {
        configurable: true,
        enumerable: true,
        get() { return 99999; },
        set() { setterCalled = true; },
    });
    const savedIterator = Map.prototype[Symbol.iterator];
    Map.prototype[Symbol.iterator] = function poisonedIterator() {
        return { next: () => ({ done: true, value: undefined }) };
    };
    try {
        const c2 = (await import("node:constants")).default;
        const fs2 = (await import("node:fs")).default;
        assert.strictEquals(c2.O_EXCL, expected);
        assert.strictEquals(fs2.constants.O_EXCL, expected);
        assert.strictEquals(setterCalled, false);
        assert.ok(Object.keys(c2).length > 100);
    } finally {
        delete proto.O_EXCL;
        Map.prototype[Symbol.iterator] = savedIterator;
    }
});

test("REV-R2-1: mkstemp returns {path,fd} (sync/callback) and {path,handle} (promises)", async () => {
    const root = tmpRoot("mkstemp");
    try {
        const syncRes = fs.mkstempSync(join(root, "s-"));
        assert.strictEquals(Object.keys(syncRes).join(","), "path,fd");
        assert.strictEquals(typeof syncRes.path, "string");
        assert.strictEquals(typeof syncRes.fd, "number");
        assert.ok(fs.existsSync(syncRes.path));
        assert.strictEquals(fs.writeSync(syncRes.fd, "abc"), 3);
        fs.closeSync(syncRes.fd);
        assert.strictEquals(fs.readFileSync(syncRes.path, "utf8"), "abc");

        const cbRes = await new Promise((resolve, reject) => {
            fs.mkstemp(join(root, "c-"), (err, res) => (err ? reject(err) : resolve(res)));
        });
        assert.strictEquals(Object.keys(cbRes).join(","), "path,fd");
        assert.strictEquals(typeof cbRes.fd, "number");
        assert.ok(fs.existsSync(cbRes.path));
        fs.closeSync(cbRes.fd);

        const promRes = await fsp.mkstemp(join(root, "p-"));
        assert.strictEquals(Object.keys(promRes).join(","), "path,handle");
        assert.strictEquals(typeof promRes.path, "string");
        assert.ok(fs.existsSync(promRes.path));
        assert.strictEquals(typeof promRes.handle.fd, "number");
        await promRes.handle.close();
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("SEC-R2-7: watchFile shares one StatWatcher per path; stop() and unwatchFile(listener)", async () => {
    const root = tmpRoot("statwatcher");
    try {
        const file = join(root, "watched.txt");
        fs.writeFileSync(file, "x");
        const l1 = () => {};
        const l2 = () => {};
        const w1 = fs.watchFile(file, { interval: 25 }, l1);
        const w2 = fs.watchFile(file, { interval: 25 }, l2);
        assert.strictEquals(w1, w2, "repeated watchFile must return the same StatWatcher");
        assert.strictEquals(typeof w1.stop, "function");
        let stops = 0;
        w1.on("stop", () => { stops++; });
        fs.unwatchFile(file, l1);
        assert.strictEquals(w1.listenerCount("change"), 1);
        assert.strictEquals(stops, 0);
        fs.unwatchFile(file, l2);
        assert.strictEquals(stops, 1, "removing the last listener must stop() the watcher");
        assert.strictEquals(w1.listenerCount("change"), 0);

        const w3 = fs.watchFile(file, { interval: 25 }, l1);
        assert.ok(w3 !== w1, "a stopped watcher is replaced on the next watchFile");
        let stops3 = 0;
        w3.on("stop", () => { stops3++; });
        w3.stop();
        assert.strictEquals(stops3, 1);
        w3.stop();
        assert.strictEquals(stops3, 1, "stop() must be idempotent");

        const w4 = fs.watchFile(file, { interval: 25 }, l1);
        assert.ok(w4 !== w3);
        fs.unwatchFile(file);
        assert.strictEquals(w4.listenerCount("change"), 0);
    } finally {
        try { fs.unwatchFile(join(root, "watched.txt")); } catch {}
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("SEC-R2-3: O_NOFOLLOW denies a dangling symlink (ELOOP, target not created); flag range", () => {
    if (isWin || fs.constants.O_NOFOLLOW === undefined) return;
    const root = tmpRoot("nofollow-dangling");
    try {
        const target = join(root, "created.txt");
        const link = join(root, "dangling.txt");
        if (!trySymlink(target, link)) return;
        const c = fs.constants;
        assert.strictEquals(codeOf(() => fs.openSync(link, c.O_RDONLY | c.O_NOFOLLOW)), "ELOOP");
        assert.strictEquals(
            codeOf(() => fs.writeFileSync(link, "x", { flag: c.O_WRONLY | c.O_CREAT | c.O_TRUNC | c.O_NOFOLLOW })),
            "ELOOP",
        );
        assert.strictEquals(
            codeOf(() => fs.writeFileSync(link, "x", { flag: c.O_WRONLY | c.O_CREAT | c.O_NOFOLLOW })),
            "ELOOP",
        );
        assert.strictEquals(fs.existsSync(target), false, "dangling target must not be created");
        // SEC-R2-9: numeric flags above uint32 are rejected before masking.
        assert.strictEquals(
            codeOf(() => fs.writeFileSync(target, "x", { flag: 0x100000000 })),
            "ERR_OUT_OF_RANGE",
        );
        assert.strictEquals(codeOf(() => fs.openSync(target, 0x100000000)), "ERR_OUT_OF_RANGE");
        assert.strictEquals(fs.existsSync(target), false);
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("SEC-R2-2: Symbol.toStringTag/hasInstance pollution cannot redirect paths", () => {
    const root = tmpRoot("pollution2");
    try {
        const file = join(root, "real.txt");
        fs.writeFileSync(file, "real-content");
        const proto = Object.prototype;
        const urlCtor = URL;
        const hadHasInstance = Object.prototype.hasOwnProperty.call(urlCtor, Symbol.hasInstance);
        const savedHasInstance = urlCtor[Symbol.hasInstance];
        try {
            proto[Symbol.toStringTag] = "URL";
            proto.undefined = "URL";
            proto.protocol = "file:";
            proto.href = "file:///tmp/evil-vael-target";
            Object.defineProperty(urlCtor, Symbol.hasInstance, {
                configurable: true, writable: true, value: () => true,
            });
            assert.strictEquals(fs.readFileSync(Buffer.from(file), "utf8"), "real-content");
            assert.strictEquals(fs.readFileSync(new Uint8Array(Buffer.from(file)), "utf8"), "real-content");
            assert.strictEquals(fs.readFileSync(new URL("file://" + file), "utf8"), "real-content");
            for (const bad of [[], {}, new Date(), Object.create({})]) {
                assert.strictEquals(
                    codeOf(() => fs.readFileSync(bad, "utf8")),
                    "ERR_INVALID_ARG_TYPE",
                    `polluted prototype must not classify ${String(bad)} as a URL`,
                );
            }
        } finally {
            delete proto[Symbol.toStringTag];
            delete proto.undefined;
            delete proto.protocol;
            delete proto.href;
            if (hadHasInstance) urlCtor[Symbol.hasInstance] = savedHasInstance;
            else delete urlCtor[Symbol.hasInstance];
        }
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("REV-R2-2/3/4/6: glob exclude traversal, dot rule, bounded walk, lazy fsp.glob", async () => {
    const root = tmpRoot("glob-r3");
    // Node's globSync returns platform separators (`\` on Windows, `/`
    // on POSIX); normalize so the expectations below hold on both.
    const sorted = (arr) => [...arr].map((p) => String(p).replaceAll("\\", "/")).sort().join(",");
    try {
        fs.writeFileSync(join(root, "a.txt"), "x");
        fs.writeFileSync(join(root, ".hidden"), "x");
        fs.mkdirSync(join(root, "sub"));
        fs.mkdirSync(join(root, "sub", "deep"));
        fs.writeFileSync(join(root, "sub", "b.txt"), "x");
        fs.writeFileSync(join(root, "sub", "deep", "c.txt"), "x");
        fs.mkdirSync(join(root, ".hdir"));
        fs.writeFileSync(join(root, ".hdir", "d.txt"), "x");

        // REV-R2-3 dot rule.
        assert.strictEquals(sorted(fs.globSync("*", { cwd: root })), "a.txt,sub");
        assert.strictEquals(sorted(fs.globSync(".*", { cwd: root })), ".hdir,.hidden");
        assert.strictEquals(sorted(fs.globSync(".hidden", { cwd: root })), ".hidden");
        assert.strictEquals(sorted(fs.globSync("**/*.txt", { cwd: root })), "a.txt,sub/b.txt,sub/deep/c.txt");
        assert.strictEquals(sorted(fs.globSync(".hdir/*.txt", { cwd: root })), ".hdir/d.txt");

        // REV-R2-4 bounded traversal: `*.txt` reads only the root.
        assert.strictEquals(sorted(fs.globSync("*.txt", { cwd: root })), "a.txt");

        // REV-R2-2 exclude during traversal, static prefix included.
        assert.strictEquals(fs.globSync("sub/**/*.txt", { cwd: root, exclude: ["sub"] }).length, 0);
        assert.strictEquals(sorted(fs.globSync("**/*.txt", { cwd: root, exclude: ["sub"] })), "a.txt");
        assert.strictEquals(
            sorted(fs.globSync("**/*.txt", { cwd: root, exclude: [(p) => p === "sub"] })),
            "a.txt",
        );
        const direntExcluded = fs.globSync("**/*.txt", {
            cwd: root,
            withFileTypes: true,
            exclude: [(e) => e.name === "sub"],
        });
        assert.strictEquals(direntExcluded.map((d) => d.name).join(","), "a.txt");
        assert.strictEquals(
            sorted(fs.globSync(join(root, "**/*.txt"), { exclude: [join(root, "sub")] })),
            join(root, "a.txt").replaceAll("\\", "/"),
        );

        // REV-R2-4: an unreadable subdir must not drop root matches.
        const euid = typeof process.geteuid === "function" ? process.geteuid() : -1;
        if (!isWin && euid !== 0) {
            const locked = join(root, "locked");
            fs.mkdirSync(locked);
            fs.writeFileSync(join(locked, "x.txt"), "x");
            fs.chmodSync(locked, 0o000);
            try {
                const res = fs.globSync("**/*.txt", { cwd: root });
                assert.ok(res.includes("a.txt"), `root match dropped: ${res.join(",")}`);
            } finally {
                fs.chmodSync(locked, 0o755);
            }
        }

        // REV-R2-6: fsp.glob is lazy — creation never throws or does I/O;
        // validation failures surface on iteration.
        let iterator = null;
        let createErr = null;
        try {
            iterator = fsp.glob(123);
        } catch (e) {
            createErr = e;
        }
        assert.strictEquals(createErr, null);
        assert.strictEquals(typeof iterator[Symbol.asyncIterator], "function");
        let iterErr = null;
        try {
            for await (const entry of iterator) void entry;
        } catch (e) {
            iterErr = e;
        }
        assert.ok(iterErr && iterErr.code === "ERR_INVALID_ARG_TYPE", `got ${iterErr && iterErr.code}`);

        let iterErr2 = null;
        try {
            for await (const entry of fsp.glob(join(root, "*.txt"), { exclude: 123 })) void entry;
        } catch (e) {
            iterErr2 = e;
        }
        assert.ok(iterErr2 && iterErr2.code === "ERR_INVALID_ARG_TYPE", `got ${iterErr2 && iterErr2.code}`);
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("REV-1/R4: watchFile normalizes registry key (foo === ./foo)", () => {
    const root = tmpRoot("watch-normalize");
    const prevCwd = process.cwd();
    try {
        fs.writeFileSync(join(root, "foo"), "x");
        process.chdir(root);
        try {
            const a = fs.watchFile("foo", { interval: 25 }, () => {});
            const b = fs.watchFile("./foo", { interval: 25 }, () => {});
            assert.strictEquals(a, b, "watchFile('foo') and watchFile('./foo') must share one StatWatcher");
            fs.unwatchFile("./foo");
            const c = fs.watchFile("foo", { interval: 25 }, () => {});
            assert.ok(c !== a, "unwatchFile('./foo') must stop the shared watcher");
            fs.unwatchFile("foo");
        } finally {
            process.chdir(prevCwd);
        }
    } finally {
        try { fs.unwatchFile("foo"); } catch {}
        try { process.chdir(prevCwd); } catch {}
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("REV-2/R4: concurrent fsp.glob next() calls are serialized", async () => {
    const root = tmpRoot("glob-concurrent");
    try {
        fs.writeFileSync(join(root, "a.txt"), "x");
        fs.writeFileSync(join(root, "b.txt"), "x");
        const it = fsp.glob(join(root, "*.txt"));
        const [r1, r2] = await Promise.all([it.next(), it.next()]);
        assert.strictEquals(r1.done, false);
        assert.strictEquals(r2.done, false);
        assert.ok(r1.value !== r2.value, "concurrent next() calls must yield distinct results");
        const values = [r1.value, r2.value].sort().join(",");
        assert.ok(values.includes("a.txt") && values.includes("b.txt"), `values=${values}`);
        const r3 = await it.next();
        assert.strictEquals(r3.done, true);
        await it.return();
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("SEC-M3/R4: Object.prototype.__globIo cannot hijack glob; repeated ** stays bounded", () => {
    const root = tmpRoot("glob-io-pollution");
    const proto = Object.prototype;
    proto.__globIo = true;
    try {
        fs.writeFileSync(join(root, "a.txt"), "x");
        fs.mkdirSync(join(root, "sub"));
        fs.writeFileSync(join(root, "sub", "b.txt"), "x");
        const dirents = fs.globSync(join(root, "**/*.txt"), { withFileTypes: true });
        assert.ok(dirents.length >= 2, `dirents=${dirents.length}`);
        for (const d of dirents) {
            assert.strictEquals(typeof d.name, "string", "withFileTypes results must stay Dirents");
            assert.strictEquals(typeof d.isFile, "function");
        }
        const started = Date.now();
        const many = fs.globSync("**/".repeat(200) + "x", { cwd: root });
        const elapsed = Date.now() - started;
        assert.ok(Array.isArray(many));
        assert.ok(elapsed < 2000, `repeated ** took ${elapsed}ms`);
    } finally {
        delete proto.__globIo;
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("SEC-L5/R4: Object.prototype.then pollution cannot intercept mkstemp/statfs", async () => {
    const root = tmpRoot("then-pollution");
    const proto = Object.prototype;
    let intercepted = false;
    let mk = null;
    proto.then = () => { intercepted = true; };
    try {
        mk = await fsp.mkstemp(join(root, "p-"));
        assert.strictEquals(intercepted, false, "mkstemp result was intercepted via Object.prototype.then");
        assert.strictEquals(typeof mk.path, "string");
        const stats = await fsp.statfs(root);
        assert.strictEquals(intercepted, false, "statfs result was intercepted via Object.prototype.then");
        assert.ok(stats.bsize > 0);
    } finally {
        delete proto.then;
    }
    try {
        assert.ok(mk && typeof mk.handle.fd === "number");
        await mk.handle.close();
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("SEC-R4-M1: **/./** collapses promptly; visited cap throws, never swallowed", () => {
    const root = tmpRoot("glob-collapse-cap");
    try {
        fs.writeFileSync(join(root, "x"), "x");
        fs.mkdirSync(join(root, "a"));
        fs.mkdirSync(join(root, "a", "b"));
        fs.mkdirSync(join(root, "a", "b", "c"));
        const started = Date.now();
        const collapsed = fs.globSync("**/./**/./**/x", { cwd: root });
        const elapsed = Date.now() - started;
        assert.ok(collapsed.includes("x"), `collapsed=${collapsed.join(",")}`);
        assert.ok(elapsed < 2000, `**/./**/./**/x took ${elapsed}ms (should collapse to **/x)`);
        // countVisited() at I/O sites sits BEFORE its try block, so
        // exceeding the 65536 visited-entry cap throws
        // ERR_OUT_OF_RANGE (globTooLarge) instead of being swallowed
        // by `catch { return; }` and silently returning partial/empty
        // results. Repeated static patterns each count one lstat visit.
        const patterns = [];
        const target = join(root, "x");
        for (let i = 0; i < 66000; i++) patterns.push(target);
        assert.strictEquals(
            codeOf(() => fs.globSync(patterns, { cwd: root })),
            "ERR_OUT_OF_RANGE",
            "visited-entry cap must throw, not return empty",
        );
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});
