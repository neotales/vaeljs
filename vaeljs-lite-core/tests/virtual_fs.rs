//! Integration tests for `vaeljs-lite-core` sandbox bounds, stderr sink,
//! TTY override, and opt-in `virtual-fs` (`vael:fs` virtual module + loader).

use std::sync::{Arc, Mutex};

use vaeljs_lite_core::{Runtime, RuntimeOptions};

#[cfg(feature = "virtual-fs")]
#[test]
fn virtual_fs_shared_surface_and_inode_lifetime() {
    Runtime::with_options(
        RuntimeOptions::new().with_virtual_fs(std::collections::BTreeMap::new()),
    )
    .unwrap()
    .run_source(
        "/parity.js",
        r#"
import * as fs from "vael:fs";
function check(ok) { if (!ok) throw new Error("VFS contract"); }
const registry = Vael.getBuiltInModule("vael:fs");
check(Object.keys(fs).length === 87 && Object.isFrozen(registry));
const expected = "AlreadyExistsError NotFoundError SubdirectoryMoveError WalkError chmod chmodSync chown chownSync copyFile copyFileSync cp cpSync create createSync cwd emptyDir emptyDirSync ensureDir ensureDirSync ensureFile ensureFileSync ensureLink ensureLinkSync ensureSymlink ensureSymlinkSync expandGlob expandGlobSync gid isAlreadyExistsError isNotFoundError isPermissionDeniedError isDir isDirSync isFile isFileSync link linkSync lstat lstatSync mkdir mkdirSync mkdtemp mkdtempSync mktemp mktempSync move moveSync open openSync readFile readFileSync readJson readJsonSync readTextFile readTextFileLines readTextFileLinesSync readTextFileSync readdir readdirSync readlink readlinkSync realpath realpathSync rename renameSync rm rmSync stat statSync symlink symlinkSync truncate truncateSync uid umask utimes utimesSync walk walkSync writeFile writeFileAtomic writeFileAtomicSync writeFileSync writeJson writeJsonSync writeTextFile writeTextFileSync".split(" ").sort();
check(JSON.stringify(Object.keys(fs).sort()) === JSON.stringify(expected));
for (const name of Object.keys(fs)) check(fs[name] === registry[name]);
for (const name of ["exists", "remove", "readDir", "copy", "copySync", "utime", "utimeSync", "isdir", "isdirSync", "isfile", "isfileSync"]) check(!(name in fs));
fs.writeTextFileSync("/file", "old");
const handle = fs.openSync("/file", { read: true, write: true });
fs.renameSync("/file", "/renamed");
const first = new Uint8Array(1);
check(handle.readSync(first) === 1 && first[0] === 111);
check(handle.statSync().ino === fs.statSync("/renamed").ino);
fs.rmSync("/renamed");
fs.writeTextFileSync("/renamed", "new");
const bytes = new Uint8Array(2);
check(handle.readSync(bytes) === 2 && bytes[0] === 108);
check(handle.writeSync(new Uint8Array([33])) === 1);
check(handle.statSync().size === 4 && handle.statSync().nlink === 0);
check(fs.readTextFileSync("/renamed") === "new");
handle.close();
check(await fs.readTextFile("/renamed") === "new");
const disposable = fs.openSync("/renamed");
disposable[Symbol.dispose]();
let disposed = false;
try { disposable.statSync(); } catch(e) { disposed = e.code === "VAEL_FS_BAD_RESOURCE"; }
check(disposed);
"#,
    )
    .unwrap();
}

#[cfg(feature = "virtual-fs")]
fn run_vfs(source: &str) {
    Runtime::with_options(RuntimeOptions::new().with_virtual_fs(std::collections::BTreeMap::new()))
        .unwrap()
        .run_source("/contract.js", source)
        .unwrap();
}

#[cfg(feature = "virtual-fs")]
#[test]
fn virtual_fs_inode_and_resource_quotas_reclaim_only_after_close() {
    run_vfs(
        r#"
import * as fs from "vael:fs";
function check(ok, message) { if (!ok) throw new Error(message); }
function limited(fn) { try { fn(); } catch (e) { check(e.code === "VAEL_FS_TOO_LARGE", e.code); return; } throw new Error("quota bypass"); }
for (let i = 0; i < 128; i++) fs.writeTextFileSync("/f" + i, "");
const retained = fs.openSync("/f0");
fs.rmSync("/f0");
limited(() => fs.writeTextFileSync("/new", ""));
limited(() => fs.writeFileAtomicSync("/f1", "replacement"));
check(fs.readTextFileSync("/f1") === "", "atomic inode failure corrupted target");
retained.close();
fs.writeTextFileSync("/new", "");
const handles = Array.from({length: 256}, () => fs.openSync("/f1"));
fs.rmSync("/new");
limited(() => fs.createSync("/not-created"));
check(!fs.isFileSync("/not-created"), "failed open mutated namespace");
limited(() => fs.readdirSync("/").next());
try { await fs.readdir("/").next(); throw new Error("async cursor quota bypass"); }
catch (e) { check(e.code === "VAEL_FS_TOO_LARGE", e.code); }
limited(() => fs.mktempSync());
check(!fs.isDirSync("/tmp"), "failed mktemp mutated namespace");
handles[0].close();
limited(() => fs.copyFileSync("/f1", "/copy"));
check([...fs.readdirSync("/")].length > 0, "cursor quota did not recover");
const replacement = fs.createSync("/not-created");
let stale = false;
try { handles[0].statSync(); } catch (e) { stale = e.code === "VAEL_FS_BAD_RESOURCE"; }
check(stale && replacement.statSync().size === 0, "stale handle reused");
replacement.close();
for (const handle of handles) handle.close();
"#,
    );
}

#[cfg(feature = "virtual-fs")]
#[test]
fn virtual_fs_byte_quotas_and_atomic_publication() {
    run_vfs(
        r#"
import * as fs from "vael:fs";
function check(ok, message) { if (!ok) throw new Error(message); }
function limited(fn) { try { fn(); } catch (e) { check(e.code === "VAEL_FS_TOO_LARGE", e.code); return; } throw new Error("quota bypass"); }
const mib = 1024 * 1024;
fs.writeTextFileSync("/target", "x");
for (const name of ["/a", "/b", "/c"]) fs.writeFileSync(name, new Uint8Array(mib));
fs.writeFileSync("/d", new Uint8Array(mib - 2));
limited(() => fs.writeFileAtomicSync("/target", "changed"));
check(fs.readTextFileSync("/target") === "x", "atomic failure corrupted target");
const retained = fs.openSync("/a", {read: true, write: true});
fs.rmSync("/a");
limited(() => fs.writeTextFileSync("/new", "y"));
check(retained.statSync().size === mib, "unlink lost data");
limited(() => retained.writeSync(new Uint8Array(mib + 1)));
limited(() => retained.truncateSync(mib + 1));
check(retained.statSync().size === mib, "failed truncate changed data");
fs.renameSync("/b", "/renamed");
check(fs.statSync("/renamed").size === mib, "rename double-counted bytes");
retained.close();
fs.writeFileSync("/new", new Uint8Array(mib));
fs.rmSync("/new");
const old = fs.openSync("/target");
const oldIno = old.statSync().ino;
fs.writeFileAtomicSync("/target", "changed");
check(fs.statSync("/target").ino !== oldIno && old.statSync().nlink === 0, "atomic write reused inode");
const byte = new Uint8Array(1);
check(old.readSync(byte) === 1 && byte[0] === 120, "atomic write modified open inode");
old.close();
"#,
    );
}

#[cfg(feature = "virtual-fs")]
#[test]
fn virtual_fs_namespace_quotas_preflight_without_partial_mutation() {
    run_vfs(
        r#"
import * as fs from "vael:fs";
function expect(code, fn) { try { fn(); } catch(e) { if (e.code === code) return; throw e; } throw new Error("quota bypass"); }
for (let i = 0; i < 127; i++) fs.mkdirSync("/d" + i);
expect("VAEL_FS_TOO_LARGE", () => fs.mkdirSync("/extra/sub", {recursive: true}));
expect("VAEL_FS_TOO_LARGE", () => fs.mkdtempSync());
if (fs.isDirSync("/extra") || fs.isDirSync("/tmp")) throw new Error("directory quota partially committed");
fs.rmSync("/d0");
fs.mkdirSync("/extra");
fs.rmSync("/extra");
fs.mkdirSync("/tmp");
const temp = fs.mktempSync();
if (!temp.startsWith("/tmp/")) throw new Error("virtual tmp");
"#,
    );
    run_vfs(
        r#"
import * as fs from "vael:fs";
function expect(code, fn) { try { fn(); } catch(e) { if (e.code === code) return; throw e; } throw new Error("quota bypass"); }
const depth = "/d".repeat(32);
fs.mkdirSync(depth, {recursive: true});
expect("VAEL_FS_INVALID_PATH", () => fs.mkdirSync(depth + "/too-deep"));
fs.ensureFileSync("/src/sub/file");
const inode = fs.statSync("/src/sub").ino;
const long = "/" + "x".repeat(1019);
expect("VAEL_FS_INVALID_PATH", () => fs.renameSync("/src", long));
expect("VAEL_FS_INVALID_PATH", () => fs.renameSync("/src", depth + "/dest"));
if (!fs.isFileSync("/src/sub/file") || fs.isDirSync(long)) throw new Error("rename partially committed");
fs.utimesSync("/src/sub", 3, 4);
fs.renameSync("/src", "/dest");
if (fs.statSync("/dest/sub").ino !== inode || fs.statSync("/dest/sub").mtime.getTime() !== 4000) throw new Error("directory inode lost on rename");
const max = "/" + "é".repeat(511) + "x";
fs.writeTextFileSync(max, "ok");
expect("VAEL_FS_INVALID_PATH", () => fs.writeTextFileSync("/" + "é".repeat(512), "bad"));
if (fs.readTextFileSync(max) !== "ok") throw new Error("normalized UTF-8 path bounds");
"#,
    );
}

#[cfg(feature = "virtual-fs")]
#[test]
fn virtual_fs_copy_refuses_an_existing_root_without_mutation() {
    run_vfs(
        r#"
import * as fs from "vael:fs";
fs.mkdirSync("/src");
fs.mkdirSync("/empty");
fs.ensureFileSync("/occupied/old");
fs.writeTextFileSync("/file", "old");
function noOverwrite(destination) {
    const before = fs.statSync(destination);
    try { fs.cpSync("/src", destination); }
    catch (e) {
        if (!(e instanceof fs.AlreadyExistsError)) throw e;
        const after = fs.statSync(destination);
        if (after.ino !== before.ino || after.mtime.getTime() !== before.mtime.getTime()) {
            throw new Error("copy changed destination metadata");
        }
        return;
    }
    throw new Error("copy accepted an existing root");
}
for (const destination of ["/empty", "/occupied", "/file"]) noOverwrite(destination);
fs.writeTextFileSync("/src/new", "new");
for (const destination of ["/empty", "/occupied", "/file"]) noOverwrite(destination);
if ([...fs.readdirSync("/empty")].length || [...fs.readdirSync("/occupied")].length !== 1 ||
    fs.readTextFileSync("/file") !== "old") throw new Error("copy changed destination contents");
fs.cpSync("/src", "/occupied", {overwrite: true});
if (!fs.isFileSync("/occupied/old") || fs.readTextFileSync("/occupied/new") !== "new") {
    throw new Error("explicit overwrite did not merge directories");
}
"#,
    );
}

#[cfg(feature = "virtual-fs")]
#[test]
fn virtual_fs_local_streams_and_handle_streams_without_web_globals() {
    run_vfs(
        r#"
import * as fs from "vael:fs";
function check(ok, message) { if (!ok) throw new Error(message); }
check(typeof globalThis.URL === "function" && typeof globalThis.URLSearchParams === "function", "missing native URL globals");
for (const name of ["ReadableStream", "WritableStream", "AbortSignal", "AbortController"]) {
    check(globalThis[name] === undefined, "unexpected global: " + name);
}
const seed = fs.createSync("/seed");
seed.close();
const inputStream = fs.openSync("/seed");
const ReadableStream = inputStream.readable.constructor;
inputStream.close();
const chunks = new ReadableStream({start(c) { c.enqueue(new Uint8Array([65])); c.enqueue(new Uint8Array([66])); c.close(); }});
const promise = fs.writeFile("/stream", chunks);
check(promise instanceof Promise, "not local Promise");
await promise;
check(await fs.readTextFile("/stream") === "AB", "stream write");
await fs.writeTextFile("/text", new ReadableStream({start(c) { c.enqueue("hello"); c.close(); }}));
check(fs.readTextFileSync("/text") === "hello", "text stream");
const output = fs.createSync("/output");
const writer = output.writable.getWriter();
await writer.write(new Uint8Array([88, 89]));
await writer.close();
output.close();
const input = fs.openSync("/output");
const reader = input.readable.getReader();
const read = await reader.read();
check(read.value[0] === 88 && read.value[1] === 89, "handle stream read");
await reader.cancel();
input.close();
"#,
    );
}

#[cfg(feature = "virtual-fs")]
#[test]
fn virtual_fs_traversal_helpers_metadata_and_capability_refusals() {
    run_vfs(
        r#"
import * as fs from "vael:fs";
function check(ok, message) { if (!ok) throw new Error(message); }
fs.ensureFileSync("/tree/sub/a.txt");
await fs.writeTextFile("/tree/sub/a.txt", "abc", {mode: 0o600});
fs.mkdirSync("/other", {mode: 0o700});
fs.copyFileSync("/tree/sub/a.txt", "/other/copy");
let collision = false;
try { await fs.copyFile("/tree/sub/a.txt", "/other/copy"); } catch(e) { collision = e instanceof fs.AlreadyExistsError && fs.isAlreadyExistsError(e); }
check(collision, "copy overwrote by default");
await fs.cp("/tree", "/clone", {preserveTimestamps: true});
await fs.move("/clone", "/moved");
let descendant = false;
try { await fs.move("/moved", "/moved/child"); } catch(e) { descendant = e instanceof fs.SubdirectoryMoveError; }
check(descendant && fs.isDirSync("/moved"), "descendant move");
const sync = [...fs.walkSync("/tree")].map(e => e.path);
const asyncEntries = [];
for await (const entry of fs.walk("/tree")) asyncEntries.push(entry.path);
check(JSON.stringify(sync) === JSON.stringify(asyncEntries) && sync.length === 3, "walk mismatch");
const shallow = [...fs.walkSync("/tree", { maxDepth: 1 })].map(e => e.path);
check(shallow.some(p => p === "/tree" || p.endsWith("/sub") || p === "/tree/sub"), "maxDepth 1 dropped immediate child");
check(!shallow.some(p => p.includes("a.txt")), "maxDepth 1 returned a grandchild: " + shallow.join(","));
for (const raw of ["/tree/../other", "tree/../other"]) {
    const invalidRoot = e => e instanceof fs.WalkError && e.root === raw && e.code === "VAEL_FS_INVALID_PATH";
    let rejected = false;
    try { fs.walkSync(raw).next(); } catch (e) { rejected = invalidRoot(e); }
    check(rejected, "sync walk accepted parent segment");
    rejected = false;
    try { await fs.walk(raw).next(); } catch (e) { rejected = invalidRoot(e); }
    check(rejected, "async walk accepted parent segment");
}
const glob = [...fs.expandGlobSync("**/*.txt", {root: "/tree"})];
check(glob.length === 1 && glob[0].path === "/tree/sub/a.txt", "sync glob");
const asyncGlob = [];
for await (const entry of fs.expandGlob("**/*.txt", {root: "/tree"})) asyncGlob.push(entry.path);
check(asyncGlob.length === 1, "async glob");
let walkedError = false;
try { [...fs.walkSync("/missing")]; } catch(e) { walkedError = e instanceof fs.WalkError; }
check(walkedError, "WalkError");
fs.utimesSync("/tree/sub/a.txt", 10, 20);
const file = await fs.open("/tree/sub/a.txt", {read: true, write: true, mode: 0o600});
check(file.statSync().atime.getTime() === 10000 && file.statSync().mtime.getTime() === 20000, "timestamps");
await file.truncate(2);
await file.utimes(30, 40);
await file.sync(); await file.syncData();
check(file.statSync().size === 2 && file.statSync().birthtime instanceof Date && !file.isTerminal(), "metadata");
const calls = [
    ["chmod", ["/tree", 0o600]], ["chown", ["/tree", null, null]],
    ["link", ["/tree", "/link"]], ["ensureLink", ["/tree", "/link"]],
    ["symlink", ["/tree", "/link"]], ["ensureSymlink", ["/tree", "/link"]],
    ["readlink", ["/tree"]],
];
for (const [name, args] of calls) {
    let unsupported = false;
    try { fs[name + "Sync"](...args); } catch(e) { unsupported = e.code === "VAEL_FS_UNSUPPORTED"; }
    check(unsupported, name + "Sync");
    unsupported = false;
    try { await fs[name](...args); } catch(e) { unsupported = e.code === "VAEL_FS_UNSUPPORTED"; }
    check(unsupported, name);
}
for (const name of ["lock", "unlock"]) {
    let unsupported = false;
    try { file[name + "Sync"](); } catch(e) { unsupported = e.code === "VAEL_FS_UNSUPPORTED"; }
    check(unsupported, name + "Sync");
    unsupported = false;
    try { await file[name](); } catch(e) { unsupported = e.code === "VAEL_FS_UNSUPPORTED"; }
    check(unsupported, name);
}
let unsupported = false;
try { file.setRaw(true); } catch(e) { unsupported = e.code === "VAEL_FS_UNSUPPORTED"; }
check(unsupported, "setRaw");
unsupported = false;
try { fs.umask(); } catch(e) { unsupported = e.code === "VAEL_FS_UNSUPPORTED"; }
check(unsupported && fs.uid() === null && fs.gid() === null && fs.cwd() === "/", "identity/umask");
let validated = false;
try { fs.chmodSync("/tree", "bad"); } catch(e) { validated = e instanceof TypeError && e.code === undefined; }
check(validated, "validation before capability");
file.close();
await fs.emptyDir("/moved");
check([...fs.readdirSync("/moved")].length === 0, "emptyDir");
const tmp = await fs.mktemp({prefix: "p-", suffix: ".txt"});
const dir = fs.mkdtempSync();
check(tmp.startsWith("/tmp/p-") && tmp.endsWith(".txt") && dir.startsWith("/tmp/"), "virtual temp");
check(fs.isFileSync(tmp) && fs.isDirSync(dir), "temp type");
let invalid = false;
try { fs.writeTextFileSync("/tree/../no", "no"); } catch(e) { invalid = e.code === "VAEL_FS_INVALID_PATH"; }
check(invalid, "VFS traversal accepted");
"#,
    );
}

#[cfg(feature = "virtual-fs")]
#[test]
fn virtual_fs_never_writes_host_paths_or_host_temp_directory() {
    let host = tempfile::tempdir().unwrap();
    let target = host.path().join("vfs-only");
    let quoted = serde_json::to_string(target.to_str().unwrap()).unwrap();
    let mut runtime = Runtime::with_options(
        RuntimeOptions::new().with_virtual_fs(std::collections::BTreeMap::new()),
    )
    .unwrap();
    runtime
        .run_source(
            "/isolation.js",
            &format!(
                r#"
import * as fs from "vael:fs";
fs.ensureFileSync({quoted});
fs.writeTextFileSync({quoted}, "virtual");
const temporary = fs.mktempSync();
if (!temporary.startsWith("/tmp/")) throw new Error("host temp escape");
"#
            ),
        )
        .unwrap();
    assert!(!target.exists());
    assert_eq!(std::fs::read_dir(host.path()).unwrap().count(), 0);
    assert_eq!(
        runtime.virtual_fs_snapshot().unwrap()[target.to_str().unwrap()],
        b"virtual"
    );
}

#[test]
fn stderr_sink_captures_console_error_without_affecting_stdout() {
    let stdout = Arc::new(Mutex::new(Vec::<u8>::new()));
    let stderr = Arc::new(Mutex::new(Vec::<u8>::new()));
    let mut runtime = Runtime::with_options(
        RuntimeOptions::new()
            .with_stdout(Arc::clone(&stdout))
            .with_stderr(Arc::clone(&stderr)),
    )
    .expect("runtime");
    runtime
        .run_source(
            "streams.js",
            r#"
console.log("out-1");
console.error("err-1");
"#,
        )
        .expect("run_source");
    assert_eq!(
        String::from_utf8(stdout.lock().unwrap().clone()).unwrap(),
        "out-1\n"
    );
    assert_eq!(
        String::from_utf8(stderr.lock().unwrap().clone()).unwrap(),
        "err-1\n"
    );
}

#[test]
fn interrupt_budget_and_memory_and_stack_bounds_abort_cleanly() {
    let mut inf_rt =
        Runtime::with_options(RuntimeOptions::new().with_interrupt_budget(5)).expect("rt");
    let err = inf_rt
        .run_source("loop.js", "while (true) {}")
        .expect_err("infinite loop should abort");
    assert!(
        err.to_string().contains("interrupted") || err.to_string().contains("cannot evaluate"),
        "{err}"
    );

    let mut stack_rt =
        Runtime::with_options(RuntimeOptions::new().with_max_stack_size(256 * 1024)).expect("rt");
    let err = stack_rt
        .run_source("rec.js", "function f(n) { return f(n + 1) + 1; } f(0);")
        .expect_err("deep recursion should throw");
    assert!(!err.to_string().is_empty());

    let mut zero_stack_rt =
        Runtime::with_options(RuntimeOptions::new().with_max_stack_size(0)).expect("rt");
    let err = zero_stack_rt
        .run_source("rec.js", "function f(n) { return f(n + 1) + 1; } f(0);")
        .expect_err("deep recursion should throw");
    assert!(
        err.to_string().contains("Maximum call stack size exceeded"),
        "{err}"
    );

    let mut mem_rt =
        Runtime::with_options(RuntimeOptions::new().with_memory_limit(8 * 1024 * 1024))
            .expect("rt");
    let err = mem_rt
        .run_source(
            "oom.js",
            "const a = []; while (true) { a.push(new Uint8Array(65536)); }",
        )
        .expect_err("memory limit should abort");
    assert!(!err.to_string().is_empty());

    // Zero must not silently disable memory/stack enforcement.
    let zero_mem_err = Runtime::with_options(RuntimeOptions::new().with_memory_limit(0));
    assert!(zero_mem_err.is_err());
}

#[cfg(feature = "vael-ansi")]
#[test]
fn force_tty_overrides_is_stdout_tty_even_with_captured_stdout() {
    let stdout = Arc::new(Mutex::new(Vec::<u8>::new()));
    let mut runtime = Runtime::with_options(
        RuntimeOptions::new()
            .with_stdout(Arc::clone(&stdout))
            .with_force_tty(false),
    )
    .expect("runtime");
    runtime
        .run_source(
            "tty_off.js",
            r#"
import { isColorEnabled } from "vael:ansi";
console.log(isColorEnabled());
"#,
        )
        .expect("run_source");
    if std::env::var_os("FORCE_COLOR").is_none() {
        assert_eq!(
            String::from_utf8(stdout.lock().unwrap().clone()).unwrap(),
            "false\n"
        );
    }
}

#[cfg(all(feature = "virtual-fs", feature = "typescript"))]
#[test]
fn virtual_fs_runs_multi_file_typescript_via_run_virtual_file_and_run_file() {
    use std::collections::BTreeMap;

    let mut files = BTreeMap::new();
    files.insert(
        "app/main.ts".to_owned(),
        b"import { add } from '../shared/math.ts'; import { special } from 'file:///special%20dir/q%3F%23.ts'; console.log(add(20, 22), special);".to_vec(),
    );
    files.insert(
        "/shared/math.ts".to_owned(),
        b"export function add(a: number, b: number): number { return a + b; }".to_vec(),
    );
    files.insert(
        "/special dir/q?#.ts".to_owned(),
        b"export const special: string = import.meta.url;".to_vec(),
    );

    let stdout = Arc::new(Mutex::new(Vec::<u8>::new()));
    let mut runtime = Runtime::with_options(
        RuntimeOptions::new()
            .with_stdout(Arc::clone(&stdout))
            .with_virtual_fs(files),
    )
    .expect("runtime");
    runtime
        .run_virtual_file("app/main.ts")
        .expect("run_virtual_file");
    let out = String::from_utf8(stdout.lock().unwrap().clone()).unwrap();
    assert_eq!(out, "42 file:///special%20dir/q%3F%23.ts\n");

    // `run_file` also dispatches to VirtualFs when configured.
    let mut files2 = BTreeMap::new();
    files2.insert(
        "/entry.ts".to_owned(),
        b"const x: string = 'via-run-file'; console.log(x);".to_vec(),
    );
    let stdout2 = Arc::new(Mutex::new(Vec::<u8>::new()));
    let mut runtime2 = Runtime::with_options(
        RuntimeOptions::new()
            .with_stdout(Arc::clone(&stdout2))
            .with_virtual_fs(files2),
    )
    .expect("runtime2");
    runtime2.run_file("/entry.ts").expect("run_file");
    assert_eq!(
        String::from_utf8(stdout2.lock().unwrap().clone()).unwrap(),
        "via-run-file\n"
    );
}

#[cfg(all(feature = "virtual-fs", feature = "vael-assert"))]
#[test]
fn virtual_vael_fs_surface_isolation_and_hardening() {
    use std::collections::BTreeMap;

    let mut files = BTreeMap::new();
    files.insert(
        "/main.js".to_owned(),
        br#"
import * as fs from "vael:fs";
import assert from "vael:assert";

const list = Vael.getBuiltInModulesList();
assert(list.includes("vael:fs"));
assert(!list.includes("vael:fs/acl"));
assert(Vael.getBuiltInModule("vael:fs/acl") === undefined);

const reg = Vael.getBuiltInModule("vael:fs");
assert(Object.isFrozen(reg));
assert(Object.keys(reg).length === 87);
assert(JSON.stringify(Object.keys(reg).sort()) === JSON.stringify(Object.keys(fs).sort()));
assert(reg.readTextFile === fs.readTextFile);
assert(reg.lstat === fs.lstat);
assert(reg.realpath === fs.realpath);

fs.mkdirSync("/a/b", { recursive: true });
fs.writeTextFileSync("/a/b/one.txt", "alpha");
fs.writeTextFileSync("/a/b/one.txt", "-beta", { append: true });
fs.writeFileAtomicSync("/a/b/two.bin", new Uint8Array([1, 2, 3]));
fs.copyFileSync("/a/b/one.txt", "/a/b/copy.txt");
fs.renameSync("/a/b/copy.txt", "/a/b/moved.txt");

assert(fs.readTextFileSync("/a/b/moved.txt") === "alpha-beta");
assert(fs.readFileSync("/a/b/two.bin").byteLength === 3);
assert(fs.statSync("/a/b").isDirectory === true);
assert(fs.lstatSync("/a/b").isDirectory === true);
assert(fs.statSync("/a/b/moved.txt").size === 10);
assert(fs.lstatSync("/a/b/moved.txt").size === 10);
assert(fs.realpathSync("./a/b/moved.txt") === "/a/b/moved.txt");
assert([...fs.readdirSync("/a/b")].map((e) => e.name).join(",") === "moved.txt,one.txt,two.bin");

fs.rmSync("/a/b/two.bin");
assert(!fs.isFileSync("/a/b/two.bin"));

// Reject trailing '/' and '/.' on file targets.
for (const badFileTarget of ["/a/b/moved.txt/", "/a/b/moved.txt/.", "/a/b/moved.txt/./"]) {
    for (const op of [
        () => fs.readTextFileSync(badFileTarget),
        () => fs.writeTextFileSync(badFileTarget, "x"),
        () => fs.writeFileAtomicSync(badFileTarget, "x"),
        () => fs.statSync(badFileTarget),
        () => fs.realpathSync(badFileTarget),
    ]) {
        let code = "";
        try {
            op();
        } catch (err) {
            code = err.code;
        }
        assert(code === "VAEL_FS_INVALID_PATH", `expected VAEL_FS_INVALID_PATH for ${badFileTarget}, got ${code}`);
    }
}

// Prototype-polluted Error.prototype / Object.prototype setters must not hijack errors.
let setterTriggered = false;
Object.defineProperty(Error.prototype, "code", {
    configurable: true,
    set() { setterTriggered = true; },
});
try {
    for (const bad of ["", "/a\0b", "../secret", "/a/../b"]) {
        let errCode = "";
        try {
            fs.readTextFileSync(bad);
        } catch (err) {
            errCode = err.code;
        }
        assert(errCode === "VAEL_FS_INVALID_PATH", `expected VAEL_FS_INVALID_PATH for ${JSON.stringify(bad)}, got ${errCode}`);
    }
    let missingCode = "";
    try {
        fs.readTextFileSync("/does-not-exist");
    } catch (err) {
        missingCode = err.code;
    }
    assert(missingCode === "VAEL_FS_NOT_FOUND");
    assert(!setterTriggered, "Error.prototype.code setter must never execute");
} finally {
    delete Error.prototype.code;
}
"#
        .to_vec(),
    );

    let mut runtime =
        Runtime::with_options(RuntimeOptions::new().with_virtual_fs(files)).expect("runtime");
    runtime
        .run_virtual_file("/main.js")
        .expect("run_virtual_file");

    let snap = runtime.virtual_fs_snapshot().expect("snapshot");
    assert_eq!(snap.get("/a/b/moved.txt").unwrap(), b"alpha-beta");
    assert!(!snap.contains_key("/a/b/two.bin"));
}

#[cfg(all(
    feature = "virtual-fs",
    feature = "vael-path",
    feature = "vael-os",
    feature = "vael-template",
    feature = "vael-assert"
))]
#[test]
fn virtual_fs_isolates_path_os_and_template_from_host() {
    use std::collections::BTreeMap;

    let mut files = BTreeMap::new();
    let has_plist = cfg!(feature = "vael-darwin-plist");
    let has_pe = cfg!(feature = "vael-win32-pe");
    let js_prefix = br#"
import * as path from "vael:path";
import * as os from "vael:os";
import { homeDir, tempDir, xdgDirs } from "vael:os/dirs";
import { render } from "vael:template";
import assert from "vael:assert";

assert(path.resolve(".") === "/");
assert(typeof os.platform === "string" && typeof os.arch === "string");
assert(typeof os.WINDOWS === "boolean" && typeof os.EOL === "string");
assert(!("release" in os));
assert(!Vael.getBuiltInModulesList().includes("vael:os/proc"));
assert(!Vael.getBuiltInModulesList().includes("vael:os/release"));
assert(!Vael.getBuiltInModulesList().includes("vael:os/signals"));
assert(!Vael.getBuiltInModulesList().includes("vael:os/sysinfo"));
assert(!Vael.getBuiltInModulesList().includes("vael:os/user"));
for (const hostSpec of [
    "vael:darwin/keychain",
    "vael:darwin/launchd",
    "vael:freebsd/jails",
    "vael:freebsd/rc",
    "vael:linux/keyring",
    "vael:linux/libsecret",
    "vael:linux/mounts",
    "vael:linux/systemd",
    "vael:os/keyring",
    "vael:os/service",
    "vael:unix/rlimit",
    "vael:unix/signals",
    "vael:unix/user",
    "vael:win32/accounts",
    "vael:win32/cred",
    "vael:win32/env",
    "vael:win32/registry",
    "vael:win32/scheduler",
    "vael:win32/service",
    "vael:win32/shortcut",
]) {
    assert(!Vael.getBuiltInModulesList().includes(hostSpec));
    assert(Vael.getBuiltInModule(hostSpec) === undefined);
}
"#;
    let js_suffix = br#"
assert(Vael.getBuiltInModule("vael:os/proc") === undefined);
assert(Vael.getBuiltInModule("vael:os/release") === undefined);
assert(Vael.getBuiltInModule("vael:os/signals") === undefined);
assert(Vael.getBuiltInModule("vael:os/sysinfo") === undefined);
assert(Vael.getBuiltInModule("vael:os/user") === undefined);

for (const blocked of [
    "vael:os/proc",
    "VAEL:os/proc",
    "vael:os/release",
    "VAEL:os/release",
    "vael:os/signals",
    "VAEL:os/signals",
    "vael:os/sysinfo",
    "VAEL:os/sysinfo",
    "vael:os/user",
    "VAEL:os/user",
    "vael:darwin/keychain",
    "VAEL:darwin/keychain",
    "vael:darwin/launchd",
    "VAEL:darwin/launchd",
    "vael:freebsd/jails",
    "VAEL:freebsd/jails",
    "vael:freebsd/rc",
    "VAEL:freebsd/rc",
    "vael:linux/keyring",
    "VAEL:linux/keyring",
    "vael:linux/libsecret",
    "VAEL:linux/libsecret",
    "vael:linux/mounts",
    "VAEL:linux/mounts",
    "vael:linux/systemd",
    "VAEL:linux/systemd",
    "vael:os/keyring",
    "VAEL:os/keyring",
    "vael:os/service",
    "VAEL:os/service",
    "vael:unix/rlimit",
    "VAEL:unix/rlimit",
    "vael:unix/signals",
    "VAEL:unix/signals",
    "vael:unix/user",
    "VAEL:unix/user",
    "vael:win32/accounts",
    "VAEL:win32/accounts",
    "vael:win32/cred",
    "VAEL:win32/cred",
    "vael:win32/env",
    "VAEL:win32/env",
    "vael:win32/registry",
    "VAEL:win32/registry",
    "vael:win32/scheduler",
    "VAEL:win32/scheduler",
    "vael:win32/service",
    "VAEL:win32/service",
    "vael:win32/shortcut",
    "VAEL:win32/shortcut",
]) {
    let errMsg = "";
    try {
        await import(blocked);
    } catch (err) {
        errMsg = String(err && err.message ? err.message : err);
    }
    assert(
        errMsg.includes("not available in virtual-fs mode"),
        `${blocked} must be rejected at resolve time in virtual-fs mode, got: ${errMsg}`,
    );
}

assert(homeDir() === null);
assert(tempDir() === "/tmp");
assert(xdgDirs().configHome === null);

// Non-hermetic template mode and excessive ceilings are rejected in VFS mode.
let hermeticErr = "";
try {
    render("{{ now }}", {}, { hermetic: false });
} catch (err) {
    hermeticErr = err.code;
}
assert(hermeticErr === "INVALID_DATA");

let rangeErr = false;
try {
    render("hi", {}, { maxSourceLength: 300000 });
} catch (err) {
    rangeErr = err instanceof RangeError && err.code === "INVALID_DATA";
}
assert(rangeErr);

const peMod = Vael.getBuiltInModule("vael:win32/pe");
if (peMod) {
    let parseErr = "";
    try {
        peMod.parseVersionInfo(new Uint8Array([1, 2, 3]));
    } catch (err) {
        parseErr = err?.code ?? "";
    }
    assert(parseErr === "VAEL_WIN32_INVALID_ARGUMENT", `expected VAEL_WIN32_INVALID_ARGUMENT, got ${parseErr}`);
    for (const syncCall of [
        () => peMod.readVersionInfoSync("/app.exe"),
        () => peMod.verifySignatureSync("/app.exe"),
    ]) {
        let code = "";
        try {
            syncCall();
        } catch (err) {
            code = err?.code ?? "";
        }
        assert(code === "VAEL_UNSUPPORTED_PLATFORM", `expected VAEL_UNSUPPORTED_PLATFORM, got ${code}`);
    }
    for (const asyncCall of [
        () => peMod.readVersionInfo("/app.exe"),
        () => peMod.verifySignature("/app.exe"),
    ]) {
        let code = "";
        try {
            await asyncCall();
        } catch (err) {
            code = err?.code ?? "";
        }
        assert(code === "VAEL_UNSUPPORTED_PLATFORM", `expected VAEL_UNSUPPORTED_PLATFORM, got ${code}`);
    }
}

const plistMod = Vael.getBuiltInModule("vael:darwin/plist");
if (plistMod) {
    const sample = { ok: true, count: 7, name: "vfs" };
    const xml = plistMod.stringifyXml(sample);
    const decoded = plistMod.parse(xml);
    assert(decoded.ok === true && decoded.count === 7 && decoded.name === "vfs");
    const bin = plistMod.encodeBinary(sample);
    const decodedBin = plistMod.parseBinary(bin);
    assert(decodedBin.ok === true && decodedBin.count === 7 && decodedBin.name === "vfs");
    for (const syncCall of [
        () => plistMod.readFileSync("/a.plist"),
        () => plistMod.writeXmlFileSync("/a.plist", sample),
        () => plistMod.writeBinaryFileSync("/a.bplist", sample),
    ]) {
        let code = "";
        try { syncCall(); } catch (err) { code = err?.code ?? ""; }
        assert(code === "VAEL_UNSUPPORTED_PLATFORM", `expected VAEL_UNSUPPORTED_PLATFORM, got ${code}`);
    }
    for (const asyncCall of [
        () => plistMod.readFile("/a.plist"),
        () => plistMod.writeXmlFile("/a.plist", sample),
        () => plistMod.writeBinaryFile("/a.bplist", sample),
    ]) {
        let code = "";
        try { await asyncCall(); } catch (err) { code = err?.code ?? ""; }
        assert(code === "VAEL_UNSUPPORTED_PLATFORM", `expected VAEL_UNSUPPORTED_PLATFORM, got ${code}`);
    }
}
"#;
    files.insert(
        "/main.js".to_owned(),
        format!(
            r#"{}const hasPlist = {has_plist}; const hasPe = {has_pe};
// plist/pe are feature-gated (`vael-darwin-plist` / `vael-win32-pe`, in the
// default set but not minimal feature sets); compile-time `cfg!` gates the
// assertions below so a feature-enabled build missing them fails loudly.
if (hasPlist) {{
    assert(Vael.getBuiltInModulesList().includes("vael:darwin/plist"));
    assert(Vael.getBuiltInModule("vael:darwin/plist")?.isAvailable() === true);
}} else {{
    assert(!Vael.getBuiltInModulesList().includes("vael:darwin/plist"));
    assert(Vael.getBuiltInModule("vael:darwin/plist") === undefined);
}}
if (hasPe) {{
    assert(Vael.getBuiltInModulesList().includes("vael:win32/pe"));
    assert(Vael.getBuiltInModule("vael:win32/pe")?.isAvailable() === false);
}} else {{
    assert(!Vael.getBuiltInModulesList().includes("vael:win32/pe"));
    assert(Vael.getBuiltInModule("vael:win32/pe") === undefined);
}}
{}"#,
            std::str::from_utf8(js_prefix).expect("js prefix must be utf8"),
            std::str::from_utf8(js_suffix).expect("js suffix must be utf8"),
        )
        .into_bytes(),
    );

    let mut runtime =
        Runtime::with_options(RuntimeOptions::new().with_virtual_fs(files)).expect("runtime");
    runtime
        .run_virtual_file("/main.js")
        .expect("run_virtual_file");
}

#[cfg(all(
    feature = "virtual-fs",
    feature = "vael-template",
    feature = "vael-assert"
))]
#[test]
fn virtual_fs_enforces_template_data_byte_budget() {
    use std::collections::BTreeMap;

    let mut files = BTreeMap::new();
    files.insert(
        "/main.js".to_owned(),
        br#"
import { render } from "vael:template";
import assert from "vael:assert";

assert(render("{{ len .items }}", { items: new Array(10).fill("abc") }) === "10");

// Exceeding the 1 MiB sandboxed data budget via repeated references or huge keys
// must fail cleanly with INVALID_DATA.
const bigChunk = "a".repeat(1024);
let arrErr = "";
try {
    render("{{ len .items }}", { items: new Array(2000).fill(bigChunk) });
} catch (err) {
    arrErr = err.code;
}
assert(arrErr === "INVALID_DATA", `expected INVALID_DATA, got ${arrErr}`);

let keyErr = "";
try {
    const obj = {};
    for (let i = 0; i < 1200; i++) {
        obj[`k_${i}_` + "x".repeat(1000)] = 1;
    }
    render("{{ .missing }}", obj);
} catch (err) {
    keyErr = err.code;
}
assert(keyErr === "INVALID_DATA", `expected key INVALID_DATA, got ${keyErr}`);
"#
        .to_vec(),
    );

    let mut runtime =
        Runtime::with_options(RuntimeOptions::new().with_virtual_fs(files)).expect("runtime");
    runtime
        .run_virtual_file("/main.js")
        .expect("run_virtual_file");
}

#[cfg(all(feature = "virtual-fs", feature = "vael-assert"))]
#[test]
fn virtual_fs_dynamically_blocks_all_host_io_and_node_compat_modules() {
    use std::collections::BTreeMap;

    let mut files = BTreeMap::new();
    files.insert("/probe.txt".to_owned(), b"vfs-only".to_vec());
    files.insert(
        "/main.js".to_owned(),
        br#"
import assert from "vael:assert";

const builtins = Vael.getBuiltInModulesList();
assert(builtins.includes("vael:fs"), "expected virtual vael:fs in builtins list");
for (const forbidden of [
    "vael:archive",
    "vael:exec",
    "vael:exec/script",
    "vael:exec/bash",
    "vael:fetch",
    "vael:fs/acl",
    "vael:os/proc",
    "vael:os/release",
    "vael:os/signals",
    "vael:os/sysinfo",
    "vael:os/user",
    "vael:ssh",
    "vael:darwin/keychain",
    "vael:darwin/launchd",
    "vael:freebsd/jails",
    "vael:freebsd/rc",
    "vael:linux/keyring",
    "vael:linux/libsecret",
    "vael:linux/mounts",
    "vael:linux/systemd",
    "vael:os/keyring",
    "vael:os/service",
    "vael:unix/rlimit",
    "vael:unix/signals",
    "vael:unix/user",
    "vael:win32/accounts",
    "vael:win32/cred",
    "vael:win32/env",
    "vael:win32/registry",
    "vael:win32/scheduler",
    "vael:win32/service",
    "vael:win32/shortcut",
]) {
    assert(!builtins.includes(forbidden), `${forbidden} must be omitted from builtins list`);
    assert(
        Vael.getBuiltInModule(forbidden) === undefined,
        `Vael.getBuiltInModule(${forbidden}) must return undefined in virtual-fs mode`,
    );
}

const vfs = Vael.getBuiltInModule("vael:fs");
assert(vfs && vfs.readTextFileSync("/probe.txt") === "vfs-only");
assert(typeof process === "undefined", "node:process global must stay disabled in virtual-fs mode");

const ansi = Vael.getBuiltInModule("vael:ansi");
if (ansi) {
    assert(ansi.isColorEnabled() === false, "stdout TTY detection must stay false in virtual-fs mode when unforced");
}

for (const spec of [
    "vael:archive",
    "vael:exec",
    "vael:exec/script",
    "vael:exec/bash",
    "VAEL:exec/script",
    "vael:fetch",
    "vael:fs/acl",
    "vael:os/proc",
    "VAEL:os/proc",
    "vael:os/release",
    "VAEL:os/release",
    "vael:os/signals",
    "VAEL:os/signals",
    "vael:os/sysinfo",
    "VAEL:os/sysinfo",
    "vael:os/user",
    "VAEL:os/user",
    "vael:ssh",
    "VAEL:ssh",
    "vael:darwin/keychain",
    "VAEL:darwin/keychain",
    "vael:darwin/launchd",
    "VAEL:darwin/launchd",
    "vael:freebsd/jails",
    "VAEL:freebsd/jails",
    "vael:freebsd/rc",
    "VAEL:freebsd/rc",
    "vael:linux/keyring",
    "VAEL:linux/keyring",
    "vael:linux/libsecret",
    "VAEL:linux/libsecret",
    "vael:linux/mounts",
    "VAEL:linux/mounts",
    "vael:linux/systemd",
    "VAEL:linux/systemd",
    "vael:os/keyring",
    "VAEL:os/keyring",
    "vael:os/service",
    "VAEL:os/service",
    "vael:unix/rlimit",
    "VAEL:unix/rlimit",
    "vael:unix/signals",
    "VAEL:unix/signals",
    "vael:unix/user",
    "VAEL:unix/user",
    "vael:win32/accounts",
    "VAEL:win32/accounts",
    "vael:win32/cred",
    "VAEL:win32/cred",
    "vael:win32/env",
    "VAEL:win32/env",
    "vael:win32/registry",
    "VAEL:win32/registry",
    "vael:win32/scheduler",
    "VAEL:win32/scheduler",
    "vael:win32/service",
    "VAEL:win32/service",
    "vael:win32/shortcut",
    "VAEL:win32/shortcut",
    "node:fs",
    "node:process",
    "node:child_process",
]) {
    let failed = false;
    try {
        await import(spec);
    } catch (_err) {
        failed = true;
    }
    assert(failed, `expected dynamic import(${spec}) to be rejected in virtual-fs mode`);
}
"#
        .to_vec(),
    );

    let mut runtime = Runtime::with_options(
        RuntimeOptions::new()
            .with_node_compat(true)
            .with_virtual_fs(files),
    )
    .expect("runtime");
    runtime
        .run_virtual_file("/main.js")
        .expect("run_virtual_file");
}

#[cfg(all(
    feature = "virtual-fs",
    feature = "vael-env",
    feature = "vael-dotenv",
    feature = "vael-assert"
))]
#[test]
fn virtual_fs_isolates_env_and_dotenv_from_host() {
    use std::collections::BTreeMap;

    let mut files = BTreeMap::new();
    files.insert(
        "/main.js".to_owned(),
        br#"
import * as env from "vael:os/env";
import * as dotenv from "vael:dotenv";
import assert from "vael:assert";

const initial = env.toObject();
assert(!Object.prototype.hasOwnProperty.call(initial, "PATH"), "host PATH must not leak into virtual-fs env");
assert(!Object.prototype.hasOwnProperty.call(initial, "HOME"), "host HOME must not leak into virtual-fs env");
assert(env.get("PATH") === undefined);
assert(env.get("HOME") === undefined);

const loaded = dotenv.load("GREETING=hello\nMSG=${GREETING}-vfs\n");
assert(loaded.MSG === "hello-vfs");
assert(env.get("MSG") === "hello-vfs");

let syncCode = "";
try {
    env.expand("$(echo hi)", { commands: true });
} catch (err) {
    syncCode = err.code;
}
assert(syncCode === "VAEL_UNSUPPORTED_PLATFORM", `expected VAEL_UNSUPPORTED_PLATFORM, got ${syncCode}`);

let asyncCode = "";
try {
    await env.expandAsync("$(echo hi)", { commands: true });
} catch (err) {
    asyncCode = err.code;
}
assert(asyncCode === "VAEL_UNSUPPORTED_PLATFORM", `expected VAEL_UNSUPPORTED_PLATFORM, got ${asyncCode}`);
"#
        .to_vec(),
    );

    let mut runtime =
        Runtime::with_options(RuntimeOptions::new().with_virtual_fs(files)).expect("runtime");
    runtime
        .run_virtual_file("/main.js")
        .expect("run_virtual_file");
}

#[cfg(all(feature = "virtual-fs", feature = "vael-html", feature = "vael-assert"))]
#[test]
fn virtual_fs_supports_vael_html_fully() {
    use std::collections::BTreeMap;

    let mut files = BTreeMap::new();
    files.insert(
        "/main.ts".to_owned(),
        br#"
import assert from "vael:assert";
import { parse, parseFragment, HtmlDocument, HtmlElement, ClassList, HtmlError } from "vael:html";

assert(Vael.getBuiltInModulesList().includes("vael:html"));
const reg = Vael.getBuiltInModule("vael:html");
assert(reg && reg.parse === parse);

let disposedDoc: HtmlDocument | null = null;
{
    using doc = parse(
        `<base href="/releases/"><main><table><tr><td class="ver">0.4.2 <span>latest</span></td><td><a class="dl" href="v0.4.2.tar.zst">dl</a></td></tr></table></main>`,
        { baseUrl: "https://example.com/pkg/" },
    );
    disposedDoc = doc;
    assert(doc instanceof HtmlDocument);
    assert(doc.disposed === false);
    assert(doc.baseURI === "https://example.com/releases/");
    const td = doc.querySelector("td.ver")!;
    assert(td instanceof HtmlElement);
    assert(td.ownText.trim() === "0.4.2");
    assert(td.classList instanceof ClassList);
    assert([...td.classList].join(",") === "ver");
    const link = doc.querySelector("a.dl")!;
    assert(link.resolveUrl() === "https://example.com/releases/v0.4.2.tar.zst");
}
assert(disposedDoc !== null && disposedDoc.disposed === true);

let errCode = "";
try {
    disposedDoc!.querySelector("a");
} catch (err) {
    assert(err instanceof HtmlError);
    errCode = err.code;
}
assert(errCode === "VAEL_HTML_DISPOSED");

using frag = parseFragment('<li class="row">1</li><li class="row">2</li>');
assert(frag.querySelectorAll("li.row").length === 2);
"#
        .to_vec(),
    );

    let mut runtime =
        Runtime::with_options(RuntimeOptions::new().with_virtual_fs(files)).expect("runtime");
    runtime
        .run_virtual_file("/main.ts")
        .expect("run_virtual_file");
}

#[cfg(all(feature = "virtual-fs", feature = "typescript"))]
#[test]
fn virtual_fs_runs_vjs_and_vts_modules_and_rejects_non_erasable_or_declarations() {
    use std::collections::BTreeMap;

    let mut files = BTreeMap::new();
    files.insert(
        "/app/entry.vts".to_owned(),
        br#"
import type { Never } from "./types.d.vts";
import { mul } from "./util.vjs";
interface Pair { a: number; b: number; }
const p: Pair = { a: 6, b: 7 };
const dyn = await import("./util.vjs");
console.log(mul(p.a, p.b), dyn.mul(2, 3));
"#
        .to_vec(),
    );
    files.insert(
        "/app/util.vjs".to_owned(),
        b"export const mul = (a, b) => a * b;\n".to_vec(),
    );
    files.insert(
        "/app/types.d.vts".to_owned(),
        b"export declare const x: number;\n".to_vec(),
    );
    files.insert("/app/bad.vts".to_owned(), b"enum E { A }\n".to_vec());

    let stdout = Arc::new(Mutex::new(Vec::<u8>::new()));
    let mut rt = Runtime::with_options(
        RuntimeOptions::new()
            .with_stdout(Arc::clone(&stdout))
            .with_virtual_fs(files.clone()),
    )
    .expect("runtime");
    rt.run_virtual_file("/app/entry.vts")
        .expect("virtual-fs .vts -> .vjs");
    assert_eq!(
        String::from_utf8(stdout.lock().unwrap().clone()).unwrap(),
        "42 6\n"
    );

    let mut rt_bad = Runtime::with_options(RuntimeOptions::new().with_virtual_fs(files.clone()))
        .expect("runtime");
    let err = rt_bad
        .run_virtual_file("/app/bad.vts")
        .expect_err("non-erasable .vts must fail");
    assert!(
        matches!(err, vaeljs_lite_core::Error::TypeScript { ref reason, .. } if reason.contains("Unsupported syntax")),
        "{err:?}"
    );

    let mut rt_decl =
        Runtime::with_options(RuntimeOptions::new().with_virtual_fs(files)).expect("runtime");
    let err = rt_decl
        .run_virtual_file("/app/types.d.vts")
        .expect_err(".d.vts must fail");
    assert!(
        matches!(err, vaeljs_lite_core::Error::UnsupportedEntry { ref reason, .. } if reason.contains("declaration files")),
        "{err:?}"
    );
}

#[cfg(feature = "virtual-fs")]
#[test]
fn virtual_fs_import_attributes_json_text_and_bytes() {
    use std::collections::BTreeMap;

    let mut files = BTreeMap::new();
    files.insert(
        "/main.js".to_owned(),
        br#"
import data from "./data.json" with { type: "json" };
import again from "./data.json" with { type: "json" };
import note from "./note.txt" with { type: "text" };
import bytes from "./blob.bin" with { type: "bytes" };
import * as js from "./mod.js";
import text from "./mod.js" with { type: "text" };
if (data !== again || data.n !== 4) throw new Error("json");
if (!Object.hasOwn(data, "__proto__")) throw new Error("proto");
if (Object.getPrototypeOf(data) !== Object.prototype) throw new Error("chain");
if (note !== "virtual") throw new Error("text");
if (!(bytes instanceof Uint8Array) || bytes[0] !== 0 || bytes[1] !== 255) throw new Error("bytes");
if (js.value !== 1) throw new Error("js");
if (!text.includes("export const value")) throw new Error("text of js");
const dynamic = await import("./data.json", { with: { type: "json" } });
if (dynamic.default !== data) throw new Error("dynamic identity");
"#
        .to_vec(),
    );
    files.insert(
        "/data.json".to_owned(),
        b"{\"n\":4,\"__proto__\":{\"admin\":true}}\n".to_vec(),
    );
    files.insert("/note.txt".to_owned(), b"virtual".to_vec());
    files.insert("/blob.bin".to_owned(), vec![0x00, 0xff, 0x80]);
    files.insert("/mod.js".to_owned(), b"export const value = 1;\n".to_vec());

    Runtime::with_options(RuntimeOptions::new().with_virtual_fs(files))
        .expect("runtime")
        .run_virtual_file("/main.js")
        .expect("virtual-fs import attributes");
}

#[cfg(feature = "virtual-fs")]
#[test]
fn virtual_fs_attribute_modules_ignore_hijacked_intrinsics() {
    use std::collections::BTreeMap;

    let mut files = BTreeMap::new();
    files.insert(
        "/main.js".to_owned(),
        br#"
const OriginalUint8Array = Uint8Array;
globalThis.JSON.parse = () => ({ hijacked: true });
globalThis.Uint8Array = function () { throw new Error("hijacked"); };
String.prototype.charCodeAt = () => 0;
const json = await import("./data.json", { with: { type: "json" } });
const bytes = await import("./blob.bin", { with: { type: "bytes" } });
if (json.default.n !== 4 || json.default.hijacked === true) throw new Error("json hijacked");
if (!Object.hasOwn(json.default, "__proto__")) throw new Error("proto own");
if (Object.getPrototypeOf(json.default) !== Object.prototype) throw new Error("proto chain");
if (!(bytes.default instanceof OriginalUint8Array)) throw new Error("not native bytes");
if (bytes.default[0] !== 0 || bytes.default[1] !== 255) throw new Error("bytes hijacked");
"#
        .to_vec(),
    );
    files.insert(
        "/data.json".to_owned(),
        b"{\"n\":4,\"__proto__\":{\"admin\":true}}\n".to_vec(),
    );
    files.insert("/blob.bin".to_owned(), vec![0x00, 0xff]);

    Runtime::with_options(RuntimeOptions::new().with_virtual_fs(files))
        .expect("runtime")
        .run_virtual_file("/main.js")
        .expect("virtual-fs hijack resistance");
}

#[cfg(all(
    feature = "virtual-fs",
    feature = "vael-config",
    feature = "config-json",
    feature = "config-env",
    feature = "config-dotenv"
))]
#[test]
fn virtual_fs_config_reads_only_virtual_files_and_env() {
    let host_dir = std::env::temp_dir().join(format!(
        "vael-lite-config-host-escape-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&host_dir).expect("host dir");
    let host_file = host_dir.join("app.json");
    std::fs::write(&host_file, r#"{"from":"host"}"#).expect("host file");
    let host_path = host_file.display().to_string().replace('\\', "\\\\");
    let mut files = std::collections::BTreeMap::new();
    files.insert(
        "/cfg/app.json".to_string(),
        br#"{"from":"vfs","n":7}"#.to_vec(),
    );
    files.insert(
        "/cfg/app.env".to_string(),
        b"NAME=vfs\nDERIVED=${NAME}-x\n".to_vec(),
    );
    let source = format!(
        r##"
import {{ buildConfig, buildConfigSync, jsonFile, dotenvFile, env }} from "vael:config";
function check(ok, message) {{ if (!ok) throw new Error(message); }}
const cfg = buildConfigSync({{ sources: [
  jsonFile({{ name: "json", path: "/cfg/app.json" }}),
  dotenvFile({{ name: "dotenv", path: "/cfg/app.env" }}),
] }});
check(cfg.get("from") === "vfs", "virtual json not read: " + cfg.get("from"));
check(cfg.getNumber("n") === 7, "virtual json number");
check(cfg.get("NAME") === "vfs", "virtual dotenv not read");
check(cfg.get("DERIVED") === "vfs-x", "dotenv interpolation against file scope");
// Host escape: a real host file must be invisible in virtual-fs mode.
let code;
try {{ buildConfigSync({{ sources: [jsonFile({{ name: "host", path: "{host_path}" }})] }}); }} catch (e) {{ code = e.code; }}
check(code === "VAEL_CONFIG_NOT_FOUND", "host file leaked into virtual-fs config: " + code);
// Environment isolation: the virtual-fs runtime env store starts empty;
// PATH exists in the host process but must never fall back to it.
const envCfg = buildConfigSync({{ sources: [env({{ name: "env" }})] }});
check(envCfg.has("PATH") === false, "host PATH leaked into isolated config env");
// Async loading dispatches the captured VFS snapshot off-thread (no
// synchronous JS-thread fallback, no hang).
const asyncCfg = await buildConfig({{ sources: [jsonFile({{ name: "asyncjson", path: "/cfg/app.json" }})] }});
check(asyncCfg.get("from") === "vfs", "async virtual json not read");
"##
    );
    let result = Runtime::with_options(RuntimeOptions::new().with_virtual_fs(files))
        .expect("runtime")
        .run_source("/config.js", &source);
    let _ = std::fs::remove_dir_all(&host_dir);
    result.expect("virtual-fs config isolation");
}

#[cfg(all(
    feature = "virtual-fs",
    feature = "vael-log",
    not(target_arch = "wasm32")
))]
#[test]
fn virtual_fs_log_file_fails_closed_with_unsupported() {
    let result = Runtime::with_options(
        RuntimeOptions::new().with_virtual_fs(std::collections::BTreeMap::new()),
    )
    .unwrap()
    .run_source(
        "/log-file-unsupported.js",
        r#"
import { FileProvider } from "vael:log/file";
import { TelemetryError } from "vael:log";
let caught = null;
try {
    new FileProvider({ path: "/virtual.log" });
} catch (err) {
    caught = err;
}
if (!(caught instanceof TelemetryError)) {
    throw new Error(`expected TelemetryError, got ${caught}`);
}
if (caught.code !== "VAEL_LOG_FILE_UNSUPPORTED") {
    throw new Error(`expected VAEL_LOG_FILE_UNSUPPORTED, got ${caught.code}`);
}
"#,
    );
    result.expect("virtual-fs vael:log/file must fail closed");
}

#[cfg(all(
    feature = "virtual-fs",
    feature = "vael-log",
    not(target_arch = "wasm32")
))]
#[test]
fn virtual_fs_telemetry_env_never_seeds_from_host() {
    const CHILD_MARKER: &str = "VAEL_VIRTUAL_FS_TELEMETRY_TEST_CHILD";
    if std::env::var_os(CHILD_MARKER).is_some() {
        let result = Runtime::with_options(
            RuntimeOptions::new().with_virtual_fs(std::collections::BTreeMap::new()),
        )
        .unwrap()
        .run_source(
            "/telemetry-env.js",
            r#"
import * as log from "vael:log";
const provider = new log.ConsoleProvider();
if (provider.level !== "info") {
    throw new Error(`virtual-fs telemetry env leaked host VAEL_LOG: ${provider.level}`);
}
"#,
        );
        result.expect("virtual-fs telemetry env isolated");
        return;
    }
    let exe = std::env::current_exe().expect("current test executable");
    let output = std::process::Command::new(exe)
        .args([
            "--exact",
            "virtual_fs_telemetry_env_never_seeds_from_host",
            "--nocapture",
        ])
        .env(CHILD_MARKER, "1")
        .env("VAEL_LOG", "debug")
        .output()
        .expect("run child test process");
    assert!(
        output.status.success(),
        "child telemetry isolation check failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(all(feature = "virtual-fs", feature = "vael-keepass"))]
#[test]
fn virtual_fs_keepass_save_refuses_key_file_path_without_host_read() {
    // Regression (Audit H1): `saveBoundSync` and credential parsing must
    // refuse a `keyFilePath` in virtual-fs mode BEFORE any host
    // filesystem read (`/etc/passwd` must never be resolved as a key
    // file), surfacing `VAEL_KEEPASS_UNSUPPORTED` from both the throwing
    // and the `try*` forms.
    run_vfs(
        r#"
import { Database } from "vael:keepass";
function check(ok, message) { if (!ok) throw new Error(message); }
const db = new Database();
let syncCode = "";
try {
    db.saveSync({ keyFilePath: "/etc/passwd" });
} catch (e) {
    syncCode = e && e.code;
}
check(syncCode === "VAEL_KEEPASS_UNSUPPORTED", "saveSync keyFilePath in virtual-fs must refuse VAEL_KEEPASS_UNSUPPORTED, got " + syncCode);
const failed = db.trySaveSync({ keyFilePath: "/etc/passwd" });
check(failed.ok === false && failed.failed === true, "trySaveSync keyFilePath in virtual-fs must Fail");
check(failed.error && failed.error.code === "VAEL_KEEPASS_UNSUPPORTED", "trySaveSync Fail must carry VAEL_KEEPASS_UNSUPPORTED, got " + (failed.error && failed.error.code));
const failedAsync = await db.trySave({ keyFilePath: "/etc/passwd" });
check(failedAsync.ok === false && failedAsync.error && failedAsync.error.code === "VAEL_KEEPASS_UNSUPPORTED", "trySave keyFilePath in virtual-fs must Fail VAEL_KEEPASS_UNSUPPORTED");
db.close();
"#,
    );
}
