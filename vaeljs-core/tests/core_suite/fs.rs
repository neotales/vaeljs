//! Integration tests for the `fs` built-in module through the V8 `Runtime`.
//!
//! Core filesystem behaviour is covered in `vaeljs-std (fs)` and shared
//! cross-engine JavaScript behaviour is covered in `tests/js/shared/fs.test.js`.
//! These tests cover V8-specific module identity (`VAEL:fs` case-insensitive
//! scheme, `import.meta.resolve`, leak checks) and Unix symlink / permission
//! scenarios using `tempfile`.

use std::fs;

use vaeljs_core::{Runtime, RuntimeOptions};

fn fixture(source: &str) {
    fixture_options(source, RuntimeOptions::new());
}

fn fixture_options(source: &str, options: RuntimeOptions) {
    let directory = tempfile::tempdir().expect("fixture");
    let root = serde_json::to_string(directory.path().to_str().unwrap()).unwrap();
    let script = format!(
        r#"
import * as fs from "vael:fs";
const root = {root};
function check(value, message = "assertion failed") {{ if (!value) throw new Error(message); }}
function throws(fn, expected) {{
    let error;
    try {{ fn(); }} catch (caught) {{ error = caught; }}
    check(error !== undefined, "expected throw");
    check(typeof expected === "string" ? error.code === expected : error instanceof expected,
        "unexpected error: " + error + " code=" + error.code + " expected=" + expected);
    return error;
}}
async function rejects(promise, expected) {{
    let error;
    try {{ await promise; }} catch (caught) {{ error = caught; }}
    check(error !== undefined, "expected rejection");
    check(typeof expected === "string" ? error.code === expected : error instanceof expected,
        "unexpected rejection: " + error);
    return error;
}}
{source}
"#,
    );
    Runtime::with_options(options)
        .expect("runtime")
        .run_source("fs-parity.mjs", &script)
        .expect("filesystem contract");
}

#[test]
fn fs_inventory_matches_shared_contract_exactly() {
    let expected = serde_json::to_string(vaeljs_builtins::fs::JS_EXPORTS).unwrap();
    fixture(&format!(
        "check(JSON.stringify(Object.keys(fs)) === JSON.stringify({expected}));"
    ));
}

#[test]
fn fs_path_pairs_and_metadata_round_trip() {
    fixture(
        r#"
const file = root + "/file";
await fs.writeTextFile(file, "\uFEFFhello");
check(await fs.readTextFile(file) === "\uFEFFhello", "BOM");
check(fs.readTextFileSync(file) === "\uFEFFhello");
const data = await fs.readFile(file);
check(data instanceof Uint8Array && data.length === 8);
await fs.writeFile(file, new Uint8Array([1, 2]), { append: true });
check(fs.statSync(file).size === 10);
await fs.truncate(file, 4);
await fs.utimes(file, 1234567, new Date(1234568000));
const info = await fs.stat(file);
check(Object.isFrozen(info) && Object.getPrototypeOf(info) === null);
check(info.size === 4 && info.mtime instanceof Date && info.atime instanceof Date);
check(info.mtime.getTime() === 1234568000 && info.modifiedMs === 1234568000);
check((await fs.stat(file)).mtime !== info.mtime);
await fs.rename(file, root + "/renamed");
check(await fs.isFile(root + "/renamed"));
check(!(await fs.isDir(root + "/renamed")));
check(!(await fs.isFile(root + "/absent")));
await fs.rm(root + "/renamed");
await rejects(fs.stat(file), fs.NotFoundError);
"#,
    );
}

#[test]
fn fs_strict_validation_and_error_transport() {
    fixture(
        r#"
for (const fn of [() => fs.statSync(), () => fs.statSync(root, 1),
    () => fs.statSync({href: "file:///"}), () => fs.mkdirSync(root, null),
    () => fs.mkdirSync(root, {bad: true}), () => fs.mkdirSync(root, {recursive: 1}),
    () => fs.mkdirSync(root, Object.defineProperty({}, "recursive", {get() { throw 1; }, enumerable: true})),
    () => fs.mkdirSync(root, Object.create({recursive: true}))]) throws(fn, TypeError);
throws(() => fs.truncateSync(root + "/missing", -1), RangeError);
throws(() => fs.chmodSync(root, 0o10000), RangeError);
throws(() => fs.utimesSync(root, Infinity, 0), RangeError);
throws(() => fs.statSync(""), "VAEL_FS_INVALID_PATH");
throws(() => fs.writeTextFileSync(root + "/bad", "\uD800"), "VAEL_FS_INVALID_UTF8");
check(!fs.isFileSync(root + "/bad"));
throws(() => fs.writeFileSync(root + "/bad", new Uint8Array(), {append: true, createNew: true}),
    "VAEL_FS_INVALID_ARGUMENT");
const pending = fs.stat();
check(pending instanceof Promise);
await rejects(pending, TypeError);
const error = throws(() => fs.statSync(root + "/private-name"), fs.NotFoundError);
check(!error.message.includes(root) && !error.message.includes("private-name"));
check(Object.hasOwn(error, "code") && error.code === "VAEL_FS_NOT_FOUND");
fs.writeFileSync(root + "/invalid", new Uint8Array([255]));
throws(() => fs.readTextFileSync(root + "/invalid"), "VAEL_FS_INVALID_UTF8");
await rejects(fs.readTextFile(root + "/invalid"), "VAEL_FS_INVALID_UTF8");
await rejects(fs.readFile(root + "/invalid", {maxBytes: 0}), "VAEL_FS_TOO_LARGE");
"#,
    );
}

#[test]
fn fs_unbounded_read_can_exceed_staging_budget_as_sole_buffer_job() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("large");
    let small = directory.path().join("small");
    fs::write(&small, "small").unwrap();
    let file = fs::File::create(&path).unwrap();
    file.set_len(33 * 1024 * 1024).unwrap();
    let path = serde_json::to_string(path.to_str().unwrap()).unwrap();
    let small = serde_json::to_string(small.to_str().unwrap()).unwrap();
    run_js(&format!(
        r#"
import * as fs from "vael:fs";
const concurrent = await Promise.all(Array.from({{length: 8}}, () => fs.readFile({small})));
if (concurrent.some((bytes) => bytes.length !== 5)) throw new Error("concurrent small read");
const bytes = await fs.readFile({path});
if (bytes.length !== 33 * 1024 * 1024) throw new Error("unbounded native read was capped");
if (fs.readTextFileSync({path}).length !== bytes.length) throw new Error("large strict decode");
if (await fs.readTextFile({small}) !== "small") throw new Error("large-read lane was not released");
let error;
try {{ await fs.readFile({path}, {{maxBytes: 32 * 1024 * 1024}}); }} catch (caught) {{ error = caught; }}
if (error?.code !== "VAEL_FS_TOO_LARGE") throw new Error("explicit read limit");
"#
    ));
}

#[test]
fn fs_host_transport_uses_captured_primordials() {
    fixture(
        r#"
fs.writeTextFileSync(root + "/file", "before");
const originalIterator = Array.prototype[Symbol.iterator];
const originalFreeze = Object.freeze, originalKeys = Reflect.ownKeys;
const originalGet = WeakMap.prototype.get;
let traps = 0;
Object.defineProperty(Object.prototype, "data", {configurable: true, get() { traps++; throw 1; }});
Array.prototype[Symbol.iterator] = () => { traps++; throw 2; };
Object.freeze = () => { traps++; throw 3; };
Reflect.ownKeys = () => { traps++; throw 4; };
WeakMap.prototype.get = () => { traps++; throw 5; };
try {
    await fs.writeTextFile(root + "/file", "after");
    check(await fs.readTextFile(root + "/file") === "after");
    const file = fs.openSync(root + "/file");
    check(file.statSync().size === 5);
    file.close();
    check(traps === 0, "host transport consulted user-replaced primordial");
} finally {
    delete Object.prototype.data;
    Array.prototype[Symbol.iterator] = originalIterator;
    Object.freeze = originalFreeze; Reflect.ownKeys = originalKeys;
    WeakMap.prototype.get = originalGet;
}
"#,
    );
}

#[test]
fn fs_predicates_never_invoke_proxy_traps_or_getters() {
    fixture(
        r#"
let calls = 0;
const proxy = new Proxy({}, { get() { calls++; throw 1; }, getOwnPropertyDescriptor() { calls++; throw 1; },
    getPrototypeOf() { calls++; throw 1; }, ownKeys() { calls++; throw 1; } });
const revoked = Proxy.revocable({}, {}); revoked.revoke();
for (const value of [null, undefined, 1, "ENOENT", proxy, revoked.proxy, new Proxy(proxy, {}),
    {get code() { calls++; throw 1; }}, Object.create({code: "ENOENT"})]) {
    check(!fs.isNotFoundError(value) && !fs.isAlreadyExistsError(value) && !fs.isPermissionDeniedError(value));
}
throws(() => fs.statSync(proxy), TypeError);
throws(() => fs.mkdirSync(root, proxy), TypeError);
throws(() => fs.writeFileSync(root + "/bad", new Proxy(new Uint8Array(), {})), TypeError);
check(calls === 0, "user inspection");
const branded = new fs.NotFoundError("custom"); branded.code = "changed";
check(fs.isNotFoundError(branded));
check(fs.isNotFoundError({code: "ENOENT"}));
check(fs.isAlreadyExistsError({code: "EEXIST"}));
check(fs.isPermissionDeniedError({code: "EPERM"}));
"#,
    );
}

#[test]
fn fs_file_lifecycle_offsets_access_and_disposal() {
    fixture(
        r#"
const path = root + "/file";
const file = fs.openSync(path, {read: true, write: true, create: true});
check(!("rid" in file) && !("fd" in file) && Object.keys(file).length === 0);
check(!("utime" in file) && !("utimeSync" in file), "legacy FsFile utime names must be removed");
check(file.writeSync(new Uint8Array([1, 2, 3])) === 3);
await file.sync(); file.syncSync(); await file.syncData(); file.syncDataSync();
await file.truncate(6); file.truncateSync(5);
await file.utimes(1234567, 1234568); file.utimesSync(1234567, 1234568);
check((await file.stat()).size === 5 && file.statSync().modifiedMs === 1234568000);
check(file.isTerminal() === false);
throws(() => file.setRaw(true), "VAEL_FS_UNSUPPORTED");
file[Symbol.dispose](); file.close();
throws(() => file.statSync(), "VAEL_FS_BAD_RESOURCE");
await rejects(file.stat(), "VAEL_FS_BAD_RESOURCE");
await rejects(file.write(new Uint8Array()), "VAEL_FS_BAD_RESOURCE");
const readOnly = await fs.open(path);
throws(() => readOnly.writeSync(new Uint8Array()), "VAEL_FS_BAD_RESOURCE");
const buffer = new Uint8Array(7).fill(99);
check(await readOnly.read(buffer) === 5);
check(buffer[0] === 1 && buffer[2] === 3 && buffer[4] === 0 && buffer[5] === 99);
check(readOnly.readSync(buffer) === null);
check(await readOnly.read(new Uint8Array()) === 0);
readOnly.close();
const writeOnly = await fs.create(root + "/created");
await rejects(writeOnly.read(new Uint8Array()), "VAEL_FS_BAD_RESOURCE");
const detached = writeOnly.writeSync;
throws(() => detached(new Uint8Array()), "VAEL_FS_BAD_RESOURCE");
writeOnly.close();
"#,
    );
}

#[test]
fn fs_file_busy_refusal_and_snapshot_at_invocation() {
    fixture(
        r#"
const file = await fs.create(root + "/file");
const data = new Uint8Array([1, 2, 3]);
const pending = file.write(data); data.fill(9);
throws(() => file.close(), "VAEL_FS_BAD_RESOURCE");
throws(() => file.statSync(), "VAEL_FS_BAD_RESOURCE");
await rejects(file.stat(), "VAEL_FS_BAD_RESOURCE");
check(await pending === 3);
file.close();
check(fs.readFileSync(root + "/file").join() === "1,2,3");
const pathData = new Uint8Array([4, 5, 6]);
const write = fs.writeFile(root + "/snapshot", pathData); pathData.fill(0);
await write;
check(fs.readFileSync(root + "/snapshot").join() === "4,5,6");
"#,
    );
}

#[cfg(feature = "node-compat")]
#[test]
fn fs_byte_brands_and_pending_read_detachment() {
    fixture(
        r#"
const path = root + "/file";
fs.writeTextFileSync(path, "hello");
const file = await fs.open(path);
for (const value of [new Int8Array(1), new DataView(new ArrayBuffer(1)),
    new Uint8Array(new SharedArrayBuffer(1)),
    new Uint8Array(new ArrayBuffer(8, {maxByteLength: 16}))]) {
    throws(() => file.readSync(value), TypeError);
    await rejects(file.read(value), TypeError);
}
const detached = new Uint8Array(2);
structuredClone(detached.buffer, {transfer: [detached.buffer]});
throws(() => file.readSync(detached), TypeError);
const target = new Uint8Array(3);
const pending = file.read(target);
structuredClone(target.buffer, {transfer: [target.buffer]});
await rejects(pending, TypeError);
check((await file.stat()).size === 5, "lease released after detachment");
throws(() => file.readSync(new Uint8Array(1048577)), "VAEL_FS_TOO_LARGE");
file.close();
const bytes = new Uint8Array([1, 2, 3]);
Object.defineProperties(bytes, {buffer: {get() { throw 1; }}, length: {get() { throw 1; }},
    byteOffset: {get() { throw 1; }}, constructor: {get() { throw 1; }}});
fs.writeFileSync(root + "/intrinsic", bytes);
check(fs.readFileSync(root + "/intrinsic").join() === "1,2,3");
"#,
    );
}

#[cfg(all(unix, feature = "vael-unix"))]
fn ensure_nofile_capacity() {
    use vaeljs_std::unix::rlimit::{self, Resource};

    // Leave room for runtime descriptors above the 256 filesystem slots.
    const TARGET_NOFILE: u64 = 1024;
    let current = rlimit::get(Resource::NoFile).expect("read RLIMIT_NOFILE");
    if current.soft.is_some_and(|soft| soft < TARGET_NOFILE) {
        let target = current
            .hard
            .map_or(TARGET_NOFILE, |hard| hard.min(TARGET_NOFILE));
        rlimit::set(Resource::NoFile, Some(target), current.hard)
            .expect("raise soft RLIMIT_NOFILE");
    }
}

#[test]
fn fs_resource_cap_is_before_side_effects_and_slots_recover() {
    #[cfg(all(unix, feature = "vael-unix"))]
    ensure_nofile_capacity();

    fixture(
        r#"
const handles = [];
for (let i = 0; i < 256; i++) handles.push(fs.createSync(root + "/" + i));
throws(() => fs.createSync(root + "/overflow"), "VAEL_FS_TOO_LARGE");
check(!fs.isFileSync(root + "/overflow"));
throws(() => fs.mktempSync({dir: root}), "VAEL_FS_TOO_LARGE");
handles[0].close();
const next = fs.createSync(root + "/next"); next.close();
for (const handle of handles) handle.close();
check((await fs.stat(root)).isDirectory);
"#,
    );
}

#[test]
fn fs_dispatch_pressure_settles_every_promise_with_stable_errors() {
    fixture(
        r#"
const pending = [];
// Eager native completions may release admission during submission. The exact
// 256-permit boundary is tested with held native reservations separately.
for (let i = 0; i < 600; i++) pending.push(fs.stat(root).then(() => "ok", e => e.code));
const values = await Promise.all(pending);
check(values.every(v => v === "ok" || v === "VAEL_FS_TOO_LARGE"));
"#,
    );
}

#[cfg(unix)]
#[test]
fn fs_aggregate_staging_cap_is_held_until_delivery_and_reusable() {
    use std::{
        io::Write,
        sync::{Arc, Condvar, Mutex},
    };
    use vaeljs_core::{HostModule, HostValue};
    let directory = tempfile::tempdir().unwrap();
    let latch = Arc::new((Mutex::new(false), Condvar::new()));
    let mut peers = Vec::new();
    for index in 0..33 {
        let path = directory.path().join(index.to_string());
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        let latch = Arc::clone(&latch);
        peers.push(std::thread::spawn(move || {
            let mut writer = fs::File::create(path).unwrap();
            let (mutex, condition) = &*latch;
            let mut released = mutex.lock().unwrap();
            while !*released {
                released = condition.wait(released).unwrap();
            }
            let _ = writer.write_all(&[1]);
        }));
    }
    struct Release(Arc<(Mutex<bool>, Condvar)>);
    impl Drop for Release {
        fn drop(&mut self) {
            *self.0.0.lock().unwrap() = true;
            self.0.1.notify_all();
        }
    }
    let cleanup = Release(Arc::clone(&latch));
    let release = HostModule::new("vael:fs-test-pressure").with_sync_fn("release", move |_, _| {
        *latch.0.lock().unwrap() = true;
        latch.1.notify_all();
        Ok(HostValue::Undefined)
    });
    let fifo_root = serde_json::to_string(directory.path().to_str().unwrap()).unwrap();
    let source = format!("const fifoRoot = {fifo_root};")
        + r#"
import { release } from "vael:fs-test-pressure";
const handles = [];
for (let i = 0; i < 33; i++) handles.push(fs.openSync(fifoRoot + "/" + i));
fs.writeTextFileSync(root + "/source", "x");
const regular = fs.openSync(root + "/source");
const data = new Uint8Array(1048576);
// Native reads cannot complete until this JS turn opens the latch. Unlike
// regular-file writes, this deterministically pins 32 MiB on every machine.
const pending = handles.map(handle => handle.read(data));
let readError, writeError, handleReadError, textError;
try { fs.readFileSync(root + "/source"); } catch (error) { readError = error; }
try { fs.writeFileSync(root + "/blocked", new Uint8Array(1)); } catch (error) { writeError = error; }
try { regular.readSync(new Uint8Array(1)); } catch (error) { handleReadError = error; }
try { fs.writeTextFileSync(root + "/blocked-text", "x"); } catch (error) { textError = error; }
release();
const results = await Promise.allSettled(pending);
regular.close();
for (const error of [readError, writeError, handleReadError, textError]) {
    check(error?.code === "VAEL_FS_TOO_LARGE", "sync staging must share the async budget");
}
check(!fs.isFileSync(root + "/blocked") && !fs.isFileSync(root + "/blocked-text"));
check(results.filter(result => result.status === "fulfilled").length === 32);
check(results[32].status === "rejected" && results[32].reason.code === "VAEL_FS_TOO_LARGE");
check(await handles[32].read(new Uint8Array(1)) === 1, "staging reservation leaked");
for (const handle of handles) handle.close();
"#;
    fixture_options(&source, RuntimeOptions::new().with_host_module(release));
    drop(cleanup);
    for peer in peers {
        peer.join().unwrap();
    }
}

#[test]
fn fs_url_intrinsics_survive_global_and_prototype_mutation() {
    for node_compat in [true, false] {
        if node_compat && !cfg!(feature = "node-compat") {
            continue;
        }
        fixture_options(
            r#"
const url = new URL("file://" + root + "/file");
const intrinsic = URL;
globalThis.URL = class FakeUrl {};
Object.defineProperty(intrinsic.prototype, "pathname", {get() { throw 1; }});
await fs.writeTextFile(url, "url");
check(fs.readTextFileSync(url) === "url");
throws(() => fs.statSync({href: "file:///", protocol: "file:", pathname: root}), TypeError);
let proxyTraps = 0;
const proxied = new Proxy(url, { get() { proxyTraps++; throw Error("trap"); } });
throws(() => fs.statSync(proxied), TypeError);
check(proxyTraps === 0, "proxy fake URL fired traps");
for (const value of ["https://example.com/", "file://remote/file", "file:///a%2fb", "file:///a?x"]) {
    throws(() => fs.statSync(new intrinsic(value)), "VAEL_FS_INVALID_PATH");
}
check(!("Deno" in globalThis) && !("__bootstrap" in globalThis));
"#,
            RuntimeOptions::new().with_node_compat(node_compat),
        );
    }
}

#[cfg(feature = "node-compat")]
#[test]
fn fs_signal_brand_preabort_and_sync_refusal() {
    fixture(
        r#"
const controller = new AbortController();
const reason = {reason: "untouched"};
controller.abort(reason);
const error = await rejects(fs.writeTextFile(root + "/bad", "x", {signal: controller.signal}), "VAEL_FS_ABORTED");
check(error.name === "AbortError" && error.cause === reason && !fs.isFileSync(root + "/bad"));
throws(() => fs.writeTextFileSync(root + "/bad", "x", {signal: controller.signal}), "VAEL_FS_INVALID_ARGUMENT");
await rejects(fs.readFile(root, {signal: {aborted: false}}), TypeError);
await rejects(fs.readFile(root, {signal: Object.create(AbortSignal.prototype)}), TypeError);
fs.writeTextFileSync(root + "/ok", "ok", {signal: undefined});
globalThis.AbortSignal = undefined;
check(await fs.readTextFile(root + "/ok", {signal: new AbortController().signal}) === "ok");
"#,
    );
}

#[cfg(feature = "node-compat")]
#[test]
fn fs_stream_writes_text_boundaries_limits_and_abort() {
    fixture(
        r#"
await fs.writeFile(root + "/bytes", new ReadableStream({
    start(c) { c.enqueue(new Uint8Array([1, 2])); c.enqueue(new Uint8Array([3])); c.close(); },
}));
check(fs.readFileSync(root + "/bytes").join() === "1,2,3");
await fs.writeTextFile(root + "/text", new ReadableStream({
    start(c) { c.enqueue("a\uD83D"); c.enqueue("\uDE00b"); c.close(); },
}));
check(fs.readTextFileSync(root + "/text") === "a😀b");
await rejects(fs.writeFile(root + "/limit", new ReadableStream({
    start(c) { c.enqueue(new Uint8Array([1, 2, 3])); c.close(); },
}), {maxBytes: 2}), "VAEL_FS_TOO_LARGE");
check(fs.statSync(root + "/limit").size === 0);
await rejects(fs.writeFile(root + "/wrong", new ReadableStream({
    start(c) { c.enqueue("bad"); c.close(); },
})), TypeError);
await rejects(fs.writeTextFile(root + "/surrogate", new ReadableStream({
    start(c) { c.enqueue("\uD800"); c.close(); },
})), "VAEL_FS_INVALID_UTF8");
let cancelled = false;
const controller = new AbortController();
const stream = new ReadableStream({cancel() { cancelled = true; return new Promise(() => {}); }});
const pending = fs.writeFile(root + "/aborted", stream, {signal: controller.signal});
setTimeout(() => controller.abort("stop"), 10);
const error = await rejects(pending, "VAEL_FS_ABORTED");
check(error.cause === "stop" && cancelled && !stream.locked);
// A failed stream releases its temporary resource.
const handle = fs.createSync(root + "/after"); handle.close();
"#,
    );
}

#[cfg(all(unix, feature = "node-compat"))]
#[test]
fn fs_stream_mode_applies_on_handle_while_open_mode_is_creation_only() {
    fixture(
        r#"
const path = root + "/file";
fs.writeTextFileSync(path, "old");
fs.chmodSync(path, 0o600);
const handle = await fs.open(path, {write: true, mode: 0o640});
check((handle.statSync().mode & 0o777) === 0o600);
handle.close();
await fs.writeFile(path, new ReadableStream({start(c) { c.close(); }}), {mode: 0o640});
check((fs.statSync(path).mode & 0o777) === 0o640 && fs.statSync(path).size === 0);
"#,
    );
}

#[cfg(feature = "node-compat")]
#[test]
fn fs_file_streams_cache_ownership_and_auto_close_false() {
    fixture(
        r#"
const path = root + "/file";
const output = await fs.create(path);
const stream = output.writable;
check(stream === output.writable);
throws(() => output.writeSync(new Uint8Array()), "VAEL_FS_BAD_RESOURCE");
const writer = stream.getWriter();
await writer.write(new Uint8Array([1, 2, 3])); await writer.close();
check((await output.stat()).size === 3);
output.close();
const input = await fs.open(path);
const readable = input.readable;
check(readable === input.readable);
throws(() => input.readSync(new Uint8Array()), "VAEL_FS_BAD_RESOURCE");
const reader = readable.getReader();
check((await reader.read()).value.join() === "1,2,3");
check((await reader.read()).done);
check(input.statSync().size === 3);
input.close();
const another = await fs.open(path);
const active = another.readable.getReader();
another.close();
await rejects(active.read(), "VAEL_FS_BAD_RESOURCE");
"#,
    );
}

#[test]
fn fs_atomic_copy_move_ensure_and_temps() {
    fixture(
        r#"
const file = root + "/file";
await fs.ensureDir(root + "/a/b");
await fs.ensureFile(file); fs.writeTextFileSync(file, "retained");
fs.ensureFileSync(file); check(fs.readTextFileSync(file) === "retained");
await fs.writeFileAtomic(file, "\uFEFFatomic");
check(await fs.readTextFile(file) === "\uFEFFatomic");
await rejects(fs.writeFileAtomic(file, "no", {overwrite: false}), fs.AlreadyExistsError);
await fs.copyFile(file, root + "/copy");
await rejects(fs.copyFile(file, root + "/copy"), fs.AlreadyExistsError);
await rejects(fs.copyFile(file, file, {overwrite: true}), "VAEL_FS_INVALID_ARGUMENT");
await fs.cp(root + "/a", root + "/tree");
await fs.move(root + "/tree", root + "/moved");
check(fs.isDirSync(root + "/moved/b"));
const refusal = await rejects(fs.move(root + "/a", root + "/a/b/child"), fs.SubdirectoryMoveError);
check(refusal.code === "VAEL_FS_INVALID_ARGUMENT" && !refusal.message.includes(root));
const temp = await fs.mktemp({dir: root, prefix: "pre", suffix: ".tmp"});
const dir = fs.mkdtempSync({dir: root, prefix: "dir"});
check(/pre[0-9a-f]{32}\.tmp$/.test(temp) && fs.isFileSync(temp) && fs.isDirSync(dir));
await fs.emptyDir(root + "/a"); check([...fs.readdirSync(root + "/a")].length === 0);
fs.emptyDirSync(root + "/new/deep"); check(fs.isDirSync(root + "/new/deep"));
"#,
    );
}

#[test]
fn fs_directory_batches_order_and_walk_glob_errors() {
    fixture(
        r#"
import { normalize } from "vael:path";
fs.mkdirSync(root + "/sub");
for (let i = 0; i < 520; i++) fs.writeTextFileSync(root + "/" + i.toString().padStart(3, "0") + ".txt", "");
fs.writeTextFileSync(root + "/sub/inner.txt", "x");
fs.writeTextFileSync(root + "/\uE000", "");
fs.writeTextFileSync(root + "/\u{10000}", "");
const sync = [...fs.readdirSync(root)];
const async = []; for await (const entry of fs.readdir(root)) async.push(entry);
check(sync.length === 523 && JSON.stringify(sync) === JSON.stringify(async));
check(sync.at(-2).name === "\uE000" && sync.at(-1).name === "\u{10000}", "UTF-8 sort");
check(sync.every(entry => Object.isFrozen(entry) && Object.keys(entry).length === 4));
const matches = []; for await (const entry of fs.expandGlob("**/*.txt", {root})) matches.push(entry);
check(matches.length === 521 && matches.every(entry => Object.isFrozen(entry)));
check([...fs.expandGlobSync("missing*", {root})].length === 0);
const walked = [...fs.walkSync(root, {maxDepth: 1, includeDirs: false, exts: ["txt"]})];
check(walked.length === 520);
check([...fs.walkSync(root, {match: []})].length === 0);
const lazy = fs.walkSync(root + "/missing");
const error = throws(() => lazy.next(), fs.WalkError);
check(normalize(error.root) === normalize(root + "/missing") && error.cause instanceof fs.NotFoundError);
const iterator = fs.walk(root);
const [first, second] = await Promise.all([iterator.next(), iterator.next()]);
check(first.value.path === normalize(root) && second.value.name === "000.txt");
await iterator.return();
check((await iterator.next()).done);
"#,
    );
}

#[cfg(unix)]
#[test]
fn fs_sync_and_async_preserve_native_symlink_parent_components() {
    fixture(
        r#"
fs.mkdirSync(root + "/real/nested", {recursive: true});
fs.symlinkSync("real/nested", root + "/alias", {type: "dir"});
const native = root + "/real/marker", lexical = root + "/marker";
const throughLink = root + "/alias/../marker";
fs.writeTextFileSync(native, "native");
fs.writeTextFileSync(lexical, "lexical");
check(fs.readTextFileSync(throughLink) === "native");
check(await fs.readTextFile(throughLink) === "native", "async read changed native lookup");
fs.rmSync(throughLink);
check(!fs.isFileSync(native) && fs.isFileSync(lexical));
fs.writeTextFileSync(native, "native");
await fs.rm(throughLink);
check(!fs.isFileSync(native) && fs.readTextFileSync(lexical) === "lexical");
await fs.copyFile(lexical, root + "/alias/../copy");
check(fs.readTextFileSync(root + "/real/copy") === "lexical" && !fs.isFileSync(root + "/copy"));
"#,
    );
}

#[cfg(unix)]
#[test]
fn fs_walk_preserves_symlink_parent_lookup() {
    // Change cwd only for this test's subprocess, not for the other tests.
    const CHILD: &str = "VAEL_FS_WALK_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let base = tempfile::tempdir().unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "fs::fs_walk_preserves_symlink_parent_lookup"])
            .env(CHILD, "1")
            .current_dir(base.path())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&child.stdout);
        assert!(
            child.status.success() && stdout.contains("1 passed"),
            "{stdout}"
        );
        return;
    }
    fixture(
        r#"
const base = fs.cwd();
for (const dir of ["sub/target", "other/deep", "other/target"]) {
    fs.mkdirSync(base + "/" + dir, {recursive: true});
}
fs.symlinkSync("../other/deep", base + "/sub/link", {type: "dir"});
fs.writeTextFileSync(base + "/sub/target/from_lexical.txt", "lexical");
fs.writeTextFileSync(base + "/other/target/from_real.txt", "real");
const relative = "sub/link/../target";
for (const walkRoot of [base + "/" + relative, relative]) {
    function verify(entries) {
        check(entries.length === 2 && entries[0].path === walkRoot, "walk root spelling");
        const file = entries[1];
        check(file.name === "from_real.txt" && file.path === walkRoot + "/from_real.txt", "walk child path");
        check(fs.readTextFileSync(file.path) === "real", "walk child content");
    }
    verify([...fs.walkSync(walkRoot)]);
    const entries = [];
    for await (const entry of fs.walk(walkRoot)) entries.push(entry);
    verify(entries);
}
"#,
    );
}

#[test]
fn fs_options_reject_reprototyped_exotics() {
    fixture(
        r#"
for (const value of [
    new Date(), /pattern/, new Map(), new Set(), new Error(), Promise.resolve(),
    [], new Uint8Array(), Object(1), Object(false), Object(""), Object(1n), Object(Symbol()),
]) {
    Object.setPrototypeOf(value, Object.prototype);
    throws(() => fs.openSync(root, value), TypeError);
}
let invoked = false;
const date = Object.setPrototypeOf(new Date(), null);
Object.defineProperty(date, Symbol.toStringTag, {get() { invoked = true; throw new Error(); }});
throws(() => fs.openSync(root, date), TypeError);
check(!invoked);
"#,
    );
}

#[cfg(unix)]
#[test]
fn fs_links_cycles_and_no_follow_helpers() {
    fixture(
        r#"
fs.mkdirSync(root + "/dir");
fs.writeTextFileSync(root + "/dir/file", "safe");
await fs.link(root + "/dir/file", root + "/hard");
await fs.ensureLink(root + "/dir/file", root + "/hard");
await fs.symlink("dir", root + "/alias");
check(await fs.readlink(root + "/alias") === "dir");
await fs.ensureSymlink("dir", root + "/alias");
throws(() => fs.emptyDirSync(root + "/alias/"), "VAEL_FS_NOT_A_DIRECTORY");
throws(() => fs.ensureFileSync(root + "/alias/file/../file"), "VAEL_FS_NOT_A_DIRECTORY");
fs.symlinkSync("..", root + "/dir/cycle");
const paths = [...fs.walkSync(root, {followSymlinks: true, canonicalize: false})];
check(paths.length < 20 && paths.some(entry => entry.name === "cycle"));
await fs.rm(root + "/alias/", {recursive: true});
check(fs.readTextFileSync(root + "/dir/file") === "safe");
check(fs.lstatSync(root + "/dir/cycle").isSymlink);
throws(() => fs.lstatSync(root + "/dir/cycle/."), "VAEL_FS_INVALID_PATH");
"#,
    );
}

#[test]
fn fs_minimal_runtime_keeps_facade_and_hides_bootstrap() {
    fixture_options(
        r#"
check(!("Deno" in globalThis) && !("__bootstrap" in globalThis));
check(typeof globalThis.URL === "function" && typeof globalThis.URLSearchParams === "function");
for (const name of ["AbortSignal", "ReadableStream", "WritableStream"]) {
    check(globalThis[name] === undefined, name + " leaked globally");
}
await fs.writeTextFile(root + "/file", "minimal");
check(fs.readTextFileSync(root + "/file") === "minimal");
await rejects(fs.readFile(root + "/file", {signal: {aborted: false}}), TypeError);
const input = fs.openSync(root + "/file");
const reader = input.readable.getReader();
const {value, done} = await reader.read();
check(!done && value instanceof Uint8Array && value.length === 7 && value[0] === 109);
check((await reader.read()).done);
reader.releaseLock();
input.close();
const output = fs.createSync(root + "/output");
const writer = output.writable.getWriter();
await writer.write(value);
await writer.close();
output.close();
check(fs.readTextFileSync(root + "/output") === "minimal");
const streamInput = fs.openSync(root + "/output");
await fs.writeFile(root + "/copied", streamInput.readable);
streamInput.close();
check(fs.readTextFileSync(root + "/copied") === "minimal");
check(globalThis.ReadableStream === undefined && globalThis.WritableStream === undefined);
check(Object.keys(fs).length === 87);
"#,
        RuntimeOptions::new().with_node_compat(false),
    );
}

#[cfg(unix)]
#[test]
fn fs_process_helpers_report_native_values_without_mutating_mask() {
    fixture(
        r#"
check(typeof fs.cwd() === "string" && fs.cwd().length > 0);
check(Number.isSafeInteger(fs.uid()) && Number.isSafeInteger(fs.gid()));
check(Number.isSafeInteger(fs.umask()) && fs.umask() <= 0o777);
throws(() => fs.umask(0o1000), RangeError);
"#,
    );
}

#[cfg(all(unix, feature = "node-compat"))]
#[test]
fn fs_slow_native_read_and_write_do_not_block_timers() {
    use std::{
        io::{self, Read, Write},
        os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
        path::Path,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::{Duration, Instant},
    };
    // Hard bound for every peer wait/open/read/write. If JS fails before
    // ever opening the FIFO (or the event loop truly is blocked), the peer
    // exits on this deadline instead of hanging the test.
    const DEADLINE: Duration = Duration::from_secs(10);
    // 1 MiB exceeds the default 64 KiB Linux/macOS FIFO capacity. On Linux
    // the write case below also raises this to more than twice the actual
    // pipe size reported by F_GETPIPE_SZ, so the payload can never fit in
    // the kernel pipe buffer even with an enlarged default pipe.
    const MIN_PAYLOAD: usize = 1024 * 1024;

    // RAII cancellation: dropping this guard (at iteration scope end after
    // the peer is joined, or during unwind if setup panics) sets the flag
    // every peer loop polls, so the peer can never block indefinitely and
    // is always joinable. It is deliberately not dropped before the join:
    // every peer loop also has the DEADLINE bound, and an early drop would
    // spuriously cancel a drain still holding buffered bytes.
    struct CancelGuard(Arc<AtomicBool>);
    impl Drop for CancelGuard {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    fn expired(cancel: &AtomicBool, deadline: Instant) -> Option<&'static str> {
        if cancel.load(Ordering::SeqCst) {
            Some("cancelled")
        } else if Instant::now() >= deadline {
            Some("deadline exceeded")
        } else {
            None
        }
    }
    fn wait_for_marker(path: &Path, cancel: &AtomicBool, deadline: Instant) -> bool {
        loop {
            if path.exists() {
                return true;
            }
            if expired(cancel, deadline).is_some() {
                return path.exists();
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn write_all_bounded(
        file: &mut fs::File,
        mut bytes: &[u8],
        cancel: &AtomicBool,
        deadline: Instant,
    ) -> Result<(), String> {
        while !bytes.is_empty() {
            if let Some(reason) = expired(cancel, deadline) {
                return Err(format!("write {reason}"));
            }
            match file.write(bytes) {
                Ok(0) => return Err("write returned zero".to_string()),
                Ok(written) => bytes = &bytes[written..],
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => return Err(format!("write failed: {error}")),
            }
        }
        Ok(())
    }

    let dir = tempfile::tempdir().unwrap();
    for writing in [false, true] {
        let fifo = dir.path().join(if writing { "write" } else { "read" });
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        let timer_marker = dir.path().join(if writing {
            "write_timer_fired"
        } else {
            "read_timer_fired"
        });
        // Size the write payload above twice the real pipe capacity when
        // F_GETPIPE_SZ is available (Linux), so writeFile cannot complete
        // until the peer drains; see MIN_PAYLOAD elsewhere.
        #[cfg(target_os = "linux")]
        let mut payload_len = MIN_PAYLOAD;
        #[cfg(not(target_os = "linux"))]
        let payload_len = MIN_PAYLOAD;
        #[cfg(target_os = "linux")]
        if writing {
            let probe = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&fifo)
                .expect("FIFO pipe-size probe open");
            let pipe_size = unsafe { libc::fcntl(probe.as_raw_fd(), libc::F_GETPIPE_SZ) };
            assert!(pipe_size > 0, "F_GETPIPE_SZ probe failed: {pipe_size}");
            payload_len = MIN_PAYLOAD.max(
                (pipe_size as usize)
                    .checked_mul(2)
                    .and_then(|v| v.checked_add(1))
                    .expect("pipe_size overflow"),
            );
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let _cancel_guard = CancelGuard(Arc::clone(&cancel));
        let peer_fifo = fifo.clone();
        let peer_timer = timer_marker.clone();
        let peer_cancel = Arc::clone(&cancel);
        // The peer never performs a blocking open(2)/read(2)/write(2): every
        // descriptor is O_NONBLOCK and every loop is bounded by DEADLINE and
        // the cancel flag, so early JS failure cannot strand it.
        let peer = std::thread::spawn(move || -> Result<Vec<u8>, String> {
            let deadline = Instant::now() + DEADLINE;
            if writing {
                // Open the read end before JS starts. O_RDONLY|O_NONBLOCK
                // succeeds with no writer, but we deliberately do not drain.
                let mut reader = std::fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NONBLOCK)
                    .open(&peer_fifo)
                    .map_err(|error| format!("peer open failed: {error}"))?;
                // Causal barrier: JS invokes writeFile FIRST and only then
                // schedules its timer, so the timer callback (which writes
                // write_timer_fired after asserting writeDone === false)
                // can run only while the JS thread is free. This peer does
                // not drain until that marker appears — hence writeDone
                // cannot be true at timer time unless writeFile completed
                // without draining, which the oversized payload makes
                // impossible. FIONREAD > 0 only proves the writer started
                // producing bytes; it is never treated as proof that the
                // writer is blocked in write(2). If the marker never
                // appears before the deadline (a JS-thread-blocking
                // writeFile deadlocks the timer), return Err — never
                // silently succeed; dropping the read end then gives the
                // blocked writer EPIPE so the test can fail rather than hang.
                loop {
                    if let Some(reason) = expired(&peer_cancel, deadline) {
                        return Err(format!("write handshake {reason}"));
                    }
                    let mut buffered: libc::c_int = 0;
                    let rc = unsafe {
                        libc::ioctl(
                            reader.as_raw_fd(),
                            libc::FIONREAD,
                            &mut buffered as *mut libc::c_int,
                        )
                    };
                    if rc != 0 {
                        return Err(format!("FIONREAD failed: {}", io::Error::last_os_error()));
                    }
                    if buffered > 0 && peer_timer.exists() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                // Only now drain, until EOF, on bounded nonblocking reads.
                // Every iteration — including successful reads — checks the
                // deadline/cancel flag first.
                let mut bytes = Vec::new();
                let mut chunk = [0u8; 64 * 1024];
                loop {
                    if let Some(reason) = expired(&peer_cancel, deadline) {
                        return Err(format!("drain {reason}"));
                    }
                    match reader.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(read) => bytes.extend_from_slice(&chunk[..read]),
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => return Err(format!("drain read failed: {error}")),
                    }
                }
                Ok(bytes)
            } else {
                // Causal barrier: JS invokes readFile FIRST and only then
                // schedules its timer, so the timer callback (which writes
                // read_timer_fired after asserting readDone === false) can
                // run only while the JS thread is free. This peer supplies
                // no bytes until that marker appears — hence readDone
                // cannot be true at timer time. A successful O_WRONLY open
                // only proves a reader opened the FIFO, not that it has
                // entered read(2), and is never claimed as such. If the
                // marker never appears before the deadline (a
                // JS-thread-blocking readFile deadlocks the timer), return
                // Err — never silently succeed; dropping the write end
                // then gives the blocked reader EOF so the test fails
                // rather than hangs.
                let mut writer = loop {
                    if let Some(reason) = expired(&peer_cancel, deadline) {
                        return Err(format!("reader-open wait {reason}"));
                    }
                    match std::fs::OpenOptions::new()
                        .write(true)
                        .custom_flags(libc::O_NONBLOCK)
                        .open(&peer_fifo)
                    {
                        Ok(file) => break file,
                        Err(error) if error.raw_os_error() == Some(libc::ENXIO) => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => return Err(format!("peer open failed: {error}")),
                    }
                };
                if !wait_for_marker(&peer_timer, &peer_cancel, deadline) {
                    let reason = expired(&peer_cancel, deadline)
                        .unwrap_or("deadline exceeded before read_timer_fired");
                    return Err(format!("read handshake {reason}"));
                }
                // Only after the timer fired: bounded nonblocking write,
                // then close so readFile reaches EOF after the payload.
                write_all_bounded(&mut writer, b"slow", &peer_cancel, deadline)?;
                drop(writer);
                Ok(Vec::new())
            }
        });
        let path = serde_json::to_string(fifo.to_str().unwrap()).unwrap();
        let timer_path = serde_json::to_string(timer_marker.to_str().unwrap()).unwrap();
        // Invocation order is the barrier: readFile/writeFile is invoked
        // FIRST (only its promise's .then sets readDone/writeDone), and
        // the timer is scheduled afterwards. If the native call blocks
        // the JS thread, the timer is not even scheduled until the call
        // returns — by which time the operation has completed and the
        // in-timer assertion fails. If it is properly async, the timer
        // fires while the peer still withholds/releases no data, so the
        // operation cannot have completed and the assertion holds.
        let (invoke, done_flag) = if writing {
            (
                format!(
                    "const payload = new Uint8Array({payload_len}).fill(97);\nconst pending = fs.writeFile({path}, payload).then(() => {{ writeDone = true; }});"
                ),
                "writeDone",
            )
        } else {
            (
                format!(
                    "const pending = fs.readFile({path}).then((bytes) => {{ readDone = true; return bytes; }});"
                ),
                "readDone",
            )
        };
        let check = if writing {
            ""
        } else {
            "if (resultBytes?.length !== 4 || resultBytes[0] !== 115 || resultBytes[1] !== 108 || resultBytes[2] !== 111 || resultBytes[3] !== 119) throw new Error('read');"
        };
        let result = Runtime::new().unwrap().run_source(
            "slow-fs.mjs",
            &format!(
                r#"
import * as fs from "vael:fs";
import {{ writeFileSync as nodeWriteFileSync }} from "node:fs";
let readDone = false;
let writeDone = false;
{invoke}
setTimeout(() => {{
    if ({done_flag} !== false) throw new Error("native I/O completed before timer fired");
    nodeWriteFileSync({timer_path}, "1");
}}, 25);
const resultBytes = await pending;
if ({done_flag} !== true) throw new Error("native I/O completion flag");
{check}
"#
            ),
        );
        // Join without dropping the cancel guard first: the guard is what
        // lets the peer's drain treat cancellation as fatal, and dropping
        // it the instant run_source returns could spuriously abort a
        // drain that still holds buffered bytes. Every peer loop is
        // bounded by the 10s deadline, so joining here can never hang
        // even when JS failed early; the guard drops at scope end (or on
        // unwind) after the join.
        let peer_result = peer.join().expect("fifo peer thread panicked");
        result.expect("nonblocking native I/O");
        let drained = peer_result.expect("fifo peer handshake");
        if writing {
            assert_eq!(drained.len(), payload_len, "drained payload length");
            assert!(
                drained.iter().all(|byte| *byte == b'a'),
                "drained payload bytes"
            );
        }
        assert!(timer_marker.exists(), "timer marker must exist");
    }
}

#[cfg(all(unix, feature = "node-compat"))]
#[test]
fn fs_mid_native_read_abort_collects_blocking_work() {
    use std::io::Write;
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("fifo");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    let other = fifo.clone();
    let peer = std::thread::spawn(move || {
        let mut file = std::fs::File::create(other).unwrap();
        // The first slice is consumed before abort; the next kernel read may
        // block. Cancellation must be checked again when that syscall returns.
        let _ = file.write_all(b"first");
        std::thread::sleep(Duration::from_millis(150));
        let _ = file.write_all(b"second");
    });
    let path = serde_json::to_string(fifo.to_str().unwrap()).unwrap();
    let result = Runtime::new().unwrap().run_source("abort-fs.mjs", &format!(r#"
import * as fs from "vael:fs";
const controller = new AbortController();
const pending = fs.readFile({path}, {{signal: controller.signal}});
setTimeout(() => controller.abort("native-stop"), 30);
let error;
try {{ await pending; }} catch (caught) {{ error = caught; }}
if (error?.code !== "VAEL_FS_ABORTED" || error.cause !== "native-stop") throw new Error("native cancellation");
"#));
    peer.join().unwrap();
    result.expect("native cancellation bridge");
}

#[cfg(all(unix, feature = "node-compat"))]
#[test]
fn fs_native_lock_wait_is_async_and_handle_stays_busy() {
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("locked");
    // Marker the in-isolate 10ms timer writes when it fires. The unlock
    // thread releases the lock ONLY after this appears, so the lock is
    // guaranteed held while `file.lock()` starts and while the
    // synchronous `file.close()` below must throw
    // `VAEL_FS_BAD_RESOURCE` — no startup/timing race (the previous
    // fixed 500ms sleep could lose to slow CI V8 startup).
    let timer_fired_path = dir.path().join("timer_fired");
    let file = std::fs::File::create(&path).unwrap();
    file.lock().unwrap();
    let unlock_marker = timer_fired_path.clone();
    let unlock = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !unlock_marker.exists() {
            assert!(
                Instant::now() < deadline,
                "timer_fired marker never appeared; 10ms JS timer did not run"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        file.unlock().unwrap();
    });
    let path = serde_json::to_string(path.to_str().unwrap()).unwrap();
    let timer_fired = serde_json::to_string(timer_fired_path.to_str().unwrap()).unwrap();
    let result = Runtime::new().unwrap().run_source(
        "lock-fs.mjs",
        &format!(
            r#"
import * as fs from "vael:fs";
const file = fs.openSync({path});
const firedPath = {timer_fired};
let fired = false;
setTimeout(() => {{ fired = true; fs.writeTextFileSync(firedPath, "1"); }}, 10);
const pending = file.lock();
let busy = false;
try {{ file.close(); }} catch (error) {{ busy = error.code === "VAEL_FS_BAD_RESOURCE"; }}
if (!busy) throw new Error("close while waiting lock");
await pending;
if (!fired) throw new Error("lock blocked timer");
await file.unlock();
file.lockSync(false); file.unlockSync();
file.close();
"#
        ),
    );
    unlock.join().unwrap();
    result.expect("async native locks");
}

#[cfg(all(unix, feature = "node-compat"))]
#[test]
fn fs_worker_can_query_but_cannot_mutate_process_umask() {
    fixture(
        r#"
import { Worker } from "node:worker_threads";
const worker = new Worker(`
    import * as fs from "vael:fs";
    import { parentPort } from "node:worker_threads";
    const old = fs.umask();
    let code;
    try { fs.umask(old); } catch (error) { code = error.code; }
    parentPort.postMessage({old, code});
    parentPort.close();
`, {eval: true});
const message = await new Promise((resolve, reject) => {
    worker.once("message", resolve); worker.once("error", reject);
});
check(Number.isInteger(message.old) && message.code === "VAEL_FS_INVALID_ARGUMENT");
await worker.terminate();
"#,
    );
}

#[cfg(all(unix, feature = "node-compat", feature = "vael-unix"))]
#[test]
fn fs_unix_user_worker_can_query_but_cannot_mutate_process_umask() {
    // Linux (`/proc/self/status`) and FreeBSD (`KERN_PROC_UMASK` sysctl) have
    // non-mutating umask queries. On macOS there is no such probe, but the
    // engine host primes the primed-snapshot worker umask query before
    // spawning workers (Batch 5A-2: `vaeljs-std/src/unix/user.rs`), so a
    // worker CAN read the umask snapshot without mutating the host mask,
    // while mutation still fails with `VAEL_UNIX_PERMISSION_DENIED`. On
    // Linux the probe is only available when `/proc/self/status` exposes
    // a `Umask:` line (workers never serve the snapshot cache there).
    #[cfg(target_os = "linux")]
    let query_supported = std::fs::read_to_string("/proc/self/status")
        .is_ok_and(|s| s.lines().any(|l| l.starts_with("Umask:")));
    #[cfg(not(target_os = "linux"))]
    let query_supported = true;
    let source = format!("const querySupported = {query_supported};\n")
        + r#"
import { Worker } from "node:worker_threads";
const worker = new Worker(`
    import { umask } from "vael:unix/user";
    import { parentPort } from "node:worker_threads";
    let old, oldCode, mutateCode, restoreCode, after, afterCode;
    let mutated = false;
    let previous;
    try { old = umask(); } catch (error) { oldCode = error.code; }
    try {
        previous = umask(0o027);
        mutated = true;
        mutateCode = "UNEXPECTED_OK";
    } catch (error) { mutateCode = error.code; }
    if (mutated) {
        try { umask(previous); } catch (e) { restoreCode = e.code; }
    }
    try { after = umask(); } catch (error) { afterCode = error.code; }
    parentPort.postMessage({old, oldCode, mutateCode, restoreCode, after, afterCode, mutated});
    parentPort.close();
`, {eval: true});
const message = await new Promise((resolve, reject) => {
    worker.once("message", resolve); worker.once("error", reject);
});
await worker.terminate();
if (querySupported) {
    check(Number.isInteger(message.old) && message.old >= 0 && message.old <= 0o777);
    check(message.old === message.after);
} else {
    check(message.oldCode === "VAEL_UNIX_PERMISSION_DENIED", "worker umask query was not refused");
    check(message.afterCode === "VAEL_UNIX_PERMISSION_DENIED", "worker umask query was not refused");
}
check(!message.mutated, "worker mask mutation unexpectedly succeeded");
check(message.mutateCode === "VAEL_UNIX_PERMISSION_DENIED", "worker mask mutation was not refused");
check(message.restoreCode === undefined, "worker umask restore ran unexpectedly");
"#;
    fixture(&source);
}

fn run_js(source: &str) {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.js");
    fs::write(&file, source).expect("write source");
    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&file).expect("module assertions");
}

#[test]
fn imports_are_cached_frozen_and_identity_shared() {
    run_js(
        r#"
import * as fsMod from "vael:fs";
import * as alias from "VAEL:fs";

const registry = Vael.getBuiltInModule("vael:fs");

if (fsMod !== alias) throw new Error("vael:fs and VAEL:fs namespaces differ");
if (alias !== (await import("vael:fs"))) throw new Error("dynamic vael:fs namespace differs");
if (registry !== Vael.getBuiltInModule("vael:fs")) throw new Error("registry lookup is not cached");
if (Object.isFrozen(registry) !== true) throw new Error("registry is not frozen");
if (Object.isExtensible(fsMod) !== false) throw new Error("namespace is extensible");
if ("default" in fsMod) throw new Error("unexpected default export");

const expected = Object.keys(registry);
if (expected.length !== 87) throw new Error("expected exactly 87 values");
for (const name of ["exists", "existsSync", "remove", "readDir", "default", "copy", "copySync", "utime", "utimeSync", "isdir", "isdirSync", "isfile", "isfileSync"]) {
    if (name in registry) throw new Error("legacy export");
}
const exported = Object.keys(fsMod).sort();
const registered = Object.keys(registry).sort();
if (JSON.stringify(exported) !== JSON.stringify(expected)) {
    throw new Error(`unexpected exports: ${JSON.stringify(exported)}`);
}
if (JSON.stringify(exported) !== JSON.stringify(registered)) {
    throw new Error("module exports and registry properties differ");
}
for (const name of exported) {
    if (fsMod[name] !== registry[name]) throw new Error(`${name} is not the registry value`);
    if (typeof fsMod[name] !== "function") throw new Error(`${name} is not a function`);
}

if (import.meta.resolve("vael:fs") !== "vael:fs") throw new Error("canonical fs specifier");
if (import.meta.resolve("VAEL:fs") !== "vael:fs") throw new Error("scheme is not case-insensitive");

if (Vael.getBuiltInModule("fs") !== undefined) {
    throw new Error("registry accepted bare fs");
}
let bareRejected = false;
try {
    await import("fs");
} catch (error) {
    bareRejected = error instanceof TypeError;
}
if (!bareRejected) throw new Error("bare fs import was accepted");

for (const name of ["fs", "__vaelFs", "__vaelFsConfigure", "__vaelFsSignalHooks", "Deno", "__bootstrap"]) {
    if (name in globalThis) throw new Error(`${name} leaked onto globalThis`);
}
"#,
    );
}

#[cfg(unix)]
#[test]
fn stat_lstat_realpath_and_remove_handle_symlinks() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().expect("temp dir");
    let target_dir = dir.path().join("target_dir");
    fs::create_dir(&target_dir).expect("create target dir");
    let target_file = target_dir.join("hello.txt");
    fs::write(&target_file, b"hello").expect("write target file");

    let link_dir = dir.path().join("link_dir");
    symlink(&target_dir, &link_dir).expect("symlink dir");

    let link_file = dir.path().join("link_file");
    symlink(&target_file, &link_file).expect("symlink file");

    let dangling = dir.path().join("dangling");
    symlink(dir.path().join("missing"), &dangling).expect("dangling symlink");

    let script = format!(
        r#"
import {{ isFileSync, isDirSync, lstatSync as lstat, realpathSync as realpath, rmSync as remove, statSync as stat }} from "vael:fs";

const targetFile = {target_file:?};
const linkFile = {link_file:?};
const targetDir = {target_dir:?};
const linkDir = {link_dir:?};
const dangling = {dangling:?};

const sFile = stat(linkFile);
if (!sFile.isFile || sFile.isSymlink || sFile.size !== 5) {{
    throw new Error(`unexpected stat(linkFile): ${{JSON.stringify(sFile)}}`);
}}
const lFile = lstat(linkFile);
if (!lFile.isSymlink || lFile.isFile) {{
    throw new Error(`unexpected lstat(linkFile): ${{JSON.stringify(lFile)}}`);
}}

const lDirSlash = lstat(linkDir + "/");
if (!lDirSlash.isSymlink || lDirSlash.isDirectory) {{
    throw new Error(`unexpected lstat(linkDir + "/"): ${{JSON.stringify(lDirSlash)}}`);
}}

if (isFileSync(dangling) !== false) throw new Error("dangling is not a file");
const lDangling = lstat(dangling);
if (!lDangling.isSymlink) throw new Error("lstat(dangling) must report isSymlink");

if (realpath(linkFile) !== realpath(targetFile)) {{
    throw new Error("realpath(linkFile) did not resolve to targetFile");
}}

// Removing symlink with trailing slash must unlink only the symlink, not targetDir contents.
remove(linkDir + "/", {{ recursive: true }});
if (!isFileSync(targetFile)) throw new Error("removing linkDir/ deleted targetFile!");
if (isDirSync(linkDir)) throw new Error("linkDir still exists after remove");
"#
    );

    let main = dir.path().join("test.js");
    fs::write(&main, script).expect("write script");
    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&main).expect("symlink test");
}
