import * as fs from "node:fs";
import * as promises from "node:fs/promises";
import pathMod, { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import processMod, { platform } from "node:process";

const root = import.meta.dirname ?? dirname(fileURLToPath(import.meta.url));
const asset = join(root, "data", "nested", "message.txt");
const backslashes = asset.replaceAll("/", "\\");
const manifest = join(root, "package.json");
const slashRoot = root.replaceAll("\\", "/");
const slashAsset = asset.replaceAll("\\", "/");
// On Windows `slashRoot` is `D:/__vael_npm__/...`; strip the drive
// letter before building rooted `/./...` paths so no `:` is sliced
// into the middle of the path (`/./:/__vael_npm__/...` is invalid).
const virtualNoDrive = slashRoot.replace(/^[A-Za-z]:/, "");
const missing = `${slashRoot}/../0/data/nested/message.txt`;
const callback = (fn, ...args) => new Promise((resolve, reject) => {
    fn(...args, (error, value) => error ? reject(error) : resolve(value));
});
function check(condition, label) {
    if (!condition) throw new Error(label);
}
async function rejects(code, operation) {
    try {
        await operation();
    } catch (error) {
        if (error.code === code) return;
        throw error;
    }
    throw new Error(`expected ${code}`);
}

check(fs.readFileSync(backslashes, "utf8") === "hello", "sync read");
check(fs.readFileSync(new URL("./data/nested/message.txt", import.meta.url), "utf8") === "hello", "URL read");
check(await callback(fs.readFile, asset, "utf8") === "hello", "callback read");
check(await promises.readFile(`${slashRoot}/data/../data/./nested/message.txt`, "utf8") === "hello", "promise read");
const stat = fs.statSync(asset);
check(stat.isFile() && stat.size === 5 && (stat.mode & 0o777) === 0o444, "file stat");
const dir = await callback(fs.lstat, join(root, "data"));
check(dir.isDirectory() && !dir.isSymbolicLink() && (dir.mode & 0o777) === 0o555, "directory stat");
check((await promises.stat(root)).isDirectory(), "package root stat");
check(fs.existsSync(manifest) && !fs.existsSync(missing), "exists");
await rejects("ENOENT", () => promises.stat(missing));
await rejects("ENOENT", () => promises.readFile("/__vael_npm__"));
await rejects("ENOENT", () => promises.stat(`/./${virtualNoDrive.slice(1)}/package.json`));
await rejects("ENOENT", () => promises.readFile(slashRoot.replace(/\/0$/, "/p00000000000000000000000000000000") + "/package.json"));
await rejects("ENOENT", () => promises.readFile(`${slashRoot}/not-present`));
for (const suffix of ["/.", "/child"]) {
    await rejects("ENOTDIR", () => fs.statSync(slashAsset + suffix));
    await rejects("ENOTDIR", () => promises.stat(slashAsset + suffix));
}
fs.accessSync(asset, fs.constants.R_OK);
await callback(fs.access, root, fs.constants.X_OK);
await rejects("EACCES", () => fs.accessSync(asset, fs.constants.X_OK));
await rejects("EACCES", () => promises.access(manifest, fs.constants.W_OK));
const names = fs.readdirSync(root);
check(names.join(",") === "check.cjs,data,index.mjs,package.json", "direct sorted readdir");
const entries = await callback(fs.readdir, root, { recursive: true, withFileTypes: true });
check(entries.map(e => e.name).join(",") === "check.cjs,data,nested,message.txt,index.mjs,package.json", "recursive sorted readdir");
check(entries[2].isDirectory() && entries[3].isFile() && entries[3].parentPath.replaceAll("\\", "/").endsWith("/data/nested"), "recursive dirents");
check((await promises.readdir(`${slashRoot}/data`, { recursive: true })).join(",").replaceAll("\\", "/") === "nested,nested/message.txt", "recursive relative names");
const canonical = fileURLToPath(new URL("./data/nested/message.txt", import.meta.url));
const realpath = await callback(fs.realpath, `${slashRoot}/./data/nested/message.txt`);
check(realpath.replaceAll("\\", "/") === canonical.replaceAll("\\", "/"), "canonical realpath");
if (platform === "win32") {
    check(/^[A-Za-z]:\\__vael_npm__\\/.test(realpath), "windows canonical realpath is drive-qualified");
    check(/^[A-Za-z]:\\__vael_npm__\\/.test(entries[3].parentPath), "windows parentPath is drive-qualified");
} else {
    check(realpath.startsWith("/__vael_npm__/"), "posix canonical realpath");
}
// Hijack resistance: mutating the exported `node:path` object or
// `process.cwd` must not change virtual canonicalization or readdir
// `parentPath` (the fs factory captured the separator/host cwd at
// initialization, before user code ran).
{
    const savedResolve = pathMod.resolve;
    const savedSep = pathMod.sep;
    const savedCwd = processMod.cwd;
    try {
        pathMod.resolve = () => "hijacked";
        pathMod.sep = "X";
        processMod.cwd = () => "Z:\\evil";
        const mutatedRealpath = fs.realpathSync(asset);
        check(mutatedRealpath.replaceAll("\\", "/") === canonical.replaceAll("\\", "/"), "realpath ignores mutated path.resolve/process.cwd");
        const mutatedEntries = fs.readdirSync(root, { recursive: true, withFileTypes: true });
        const mutatedEntry = mutatedEntries.find((e) => e.name === "message.txt");
        check(mutatedEntry.parentPath.replaceAll("\\", "/").endsWith("/data/nested"), "readdir parentPath ignores mutated path.sep");
        if (platform === "win32") {
            check(/^[A-Za-z]:\\__vael_npm__\\/.test(mutatedRealpath), "windows mutated realpath keeps host drive");
            check(/^[A-Za-z]:\\__vael_npm__\\/.test(mutatedEntry.parentPath), "windows mutated parentPath keeps host drive");
            check(!mutatedRealpath.startsWith("Z:\\evil") && !mutatedEntry.parentPath.startsWith("Z:\\evil"), "windows mutated cwd is not consulted");
        }
    } finally {
        pathMod.resolve = savedResolve;
        pathMod.sep = savedSep;
        processMod.cwd = savedCwd;
    }
}
const bytes = new Uint8Array(3);
const fd = fs.openSync(asset, "r");
try {
    check(fs.fstatSync(fd).size === 5, "fstat");
    check(fs.readSync(fd, bytes) === 3 && String.fromCharCode(...bytes) === "hel", "fd cursor first read");
    check(fs.readSync(fd, bytes, 0, 2, 0) === 2 && String.fromCharCode(...bytes) === "hel", "positional read");
    check(fs.readSync(fd, bytes) === 2 && String.fromCharCode(...bytes) === "lol", "positional read did not move cursor");
    await rejects("EROFS", () => fs.writeSync(fd, "no"));
} finally {
    fs.closeSync(fd);
}
await rejects("EBADF", () => fs.fstatSync(fd));
const callbackFd = await callback(fs.open, asset, "r");
try {
    const read = promisify(fs.read);
    check((await callback(fs.fstat, callbackFd)).size === 5, "callback virtual fstat");
    const first = await read(callbackFd, { buffer: new Uint8Array(2) });
    check(first.bytesRead === 2 && String.fromCharCode(...first.buffer) === "he", "callback virtual first read");
    const positioned = await read(callbackFd, { buffer: new Uint8Array(2), position: 0n });
    check(positioned.bytesRead === 2 && String.fromCharCode(...positioned.buffer) === "he", "callback virtual positional read");
    const tail = await read(callbackFd, { position: -1 });
    check(tail.bytesRead === 3 && tail.buffer.toString("utf8", 0, 3) === "llo", "callback virtual cursor unchanged");
    check((await read(callbackFd)).bytesRead === 0, "callback virtual EOF");
    await callback(fs.fsync, callbackFd);
    await rejects("EROFS", () => callback(fs.write, callbackFd, "no"));
    await rejects("EROFS", () => callback(fs.ftruncate, callbackFd));
} finally {
    await callback(fs.close, callbackFd);
}
await new Promise((resolve, reject) => {
    let returned = false;
    fs.read(callbackFd, bytes, (error, count, original) => {
        try {
            check(returned && error?.code === "EBADF", "closed issued fd reports async EBADF");
            check(count === 0 && original === bytes, "closed issued fd preserves callback arguments");
            resolve();
        } catch (failure) {
            reject(failure);
        }
    });
    returned = true;
});
const noCallbackFd = fs.openSync(asset);
check(fs.close(noCallbackFd) === undefined, "close without callback");
await rejects("EBADF", () => callback(fs.fstat, noCallbackFd));
const handle = await promises.open(asset, 0); // O_RDONLY
try {
    check((await handle.stat()).isFile() && await handle.readFile("utf8") === "hello", "promise FileHandle read");
    await rejects("EROFS", () => handle.truncate(0));
} finally {
    await handle.close();
}
let intercepted = false;
Object.defineProperty(Object.prototype, "then", {
    configurable: true,
    value(resolve) {
        if (this instanceof Uint8Array) {
            intercepted = true;
            const replacement = Uint8Array.of(0, 0, 0, 0, 0);
            Object.defineProperty(replacement, "then", { value: undefined });
            resolve(replacement);
        } else {
            resolve(undefined);
        }
    },
});
let snapshot;
try {
    snapshot = await promises.open(asset);
    for (const recursive of [false, true]) {
        const listing = await callback(fs.readdir, join(root, "data"), { recursive });
        check(listing?.join(",")?.replaceAll("\\", "/") === (recursive ? "nested,nested/message.txt" : "nested"),
            "async npm readdir ignores inherited then");
    }
} finally {
    delete Object.prototype.then;
}
try {
    check(!intercepted && await snapshot.readFile("utf8") === "hello", "async open verified snapshot");
} finally {
    await snapshot.close();
}
for (const operation of [
    () => fs.writeFileSync(asset, "changed"),
    () => callback(fs.appendFile, asset, "changed"),
    () => promises.mkdir(`${slashRoot}/new`),
    () => promises.rm(`${slashRoot}/missing`, { force: true }),
    () => fs.rmdirSync(root),
    () => promises.unlink(asset),
    () => callback(fs.rename, manifest, `${slashRoot}/moved`),
    () => promises.copyFile("missing-source", missing),
    () => promises.cp("missing-source", missing),
    () => promises.cp(asset, missing, { filter: () => { throw new Error("filter ran"); } }),
    () => callback(fs.cp, asset, missing, { filter: () => { throw new Error("filter ran"); } }),
    () => fs.truncateSync(asset),
    () => callback(fs.truncate, asset),
    () => promises.chmod(asset, 0o777),
    () => callback(fs.chmod, asset, 0o777),
    () => callback(fs.utimes, asset, 0, 0),
    () => promises.symlink("target", missing),
    () => callback(fs.symlink, "target", missing),
    () => fs.openSync(asset, "r+"),
    () => callback(fs.open, missing, fs.constants.O_CREAT), // O_CREAT
    () => promises.open(asset, "a"),
]) await rejects("EROFS", operation);
await rejects("EINVAL", () => callback(fs.readlink, asset));
check(await promises.readFile(asset, "utf8") === "hello", "mutations left content intact");
