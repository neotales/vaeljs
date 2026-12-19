//! V8 integration tests for `node:*` compatibility modules, async
//! `node:fs/promises` and `node:child_process.execFile`, `RuntimeOptions`,
//! `process.exit` / `process.exitCode`, and compile-time `node-compat` gating.

use std::fs;

use vaeljs_core::{Runtime, RuntimeOptions};

fn run_with_options(
    source: &str,
    options: RuntimeOptions,
) -> Result<Option<i32>, vaeljs_core::Error> {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.js");
    fs::write(&file, source).expect("write source");
    let mut runtime = Runtime::with_options(options).expect("runtime");
    runtime.run_file(&file)?;
    Ok(runtime.exit_code())
}

#[test]
#[cfg(feature = "node-compat")]
fn v8_node_fs_promises_supports_full_async_surface() {
    run_with_options(
        r#"
import fs from "node:fs";
import fsp, {
    readFile,
    writeFile,
    appendFile,
    stat,
    lstat,
    readdir,
    mkdir,
    rm,
    unlink,
    rename,
    copyFile,
    realpath,
    mkdtemp,
    constants,
} from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { Buffer } from "node:buffer";
import { pathToFileURL } from "node:url";

if (fs.promises.readFile !== readFile || fsp.readFile !== readFile) {
    throw new Error("node:fs.promises must match node:fs/promises");
}
if (typeof constants.F_OK !== "number" || typeof constants.COPYFILE_EXCL !== "number") {
    throw new Error("fs/promises constants missing");
}

const root = await mkdtemp(path.join(os.tmpdir(), "vaeljs-fsp-"));
try {
    const sub = path.join(root, "deep", "dir");
    await mkdir(sub, { recursive: true });
    const file = path.join(sub, "async.txt");

    await writeFile(file, "hello", "utf8");
    await appendFile(file, "-async", "utf8");

    if (await readFile(file, "utf8") !== "hello-async") {
        throw new Error("readFile utf8 mismatch");
    }
    if (await readFile(pathToFileURL(file), { encoding: "utf-8" }) !== "hello-async") {
        throw new Error("readFile URL mismatch");
    }
    const raw = await readFile(file);
    if (!Buffer.isBuffer(raw) || raw.toString("utf8") !== "hello-async") {
        throw new Error("readFile buffer mismatch");
    }

    const st = await stat(file);
    if (!st.isFile() || st.isDirectory() || st.size !== 11) {
        throw new Error("stat mismatch");
    }
    if (!(await lstat(file)).isFile()) {
        throw new Error("lstat mismatch");
    }
    const resolved = await realpath(file);
    if (!resolved.endsWith("async.txt")) {
        throw new Error(`unexpected realpath: ${resolved}`);
    }

    const names = await readdir(sub);
    if (names.length !== 1 || names[0] !== "async.txt") {
        throw new Error(`unexpected readdir names: ${JSON.stringify(names)}`);
    }
    const dirents = await readdir(sub, { withFileTypes: true });
    if (dirents.length !== 1 || dirents[0].name !== "async.txt" || !dirents[0].isFile()) {
        throw new Error("readdir withFileTypes mismatch");
    }

    const copied = path.join(sub, "copy.txt");
    await copyFile(file, copied);
    let exclFailed = false;
    try {
        await copyFile(file, copied, constants.COPYFILE_EXCL);
    } catch (err) {
        exclFailed = err instanceof Error && err.code === "EEXIST";
    }
    if (!exclFailed) {
        throw new Error("COPYFILE_EXCL must reject with EEXIST");
    }

    const moved = path.join(sub, "moved.txt");
    await rename(copied, moved);
    await unlink(moved);

    let enoent = false;
    try {
        await readFile(moved, "utf8");
    } catch (err) {
        enoent = err instanceof Error && err.code === "ENOENT";
    }
    if (!enoent) {
        throw new Error("missing file must throw ENOENT");
    }
} finally {
    await rm(root, { recursive: true, force: true });
}
"#,
        RuntimeOptions::new(),
    )
    .expect("node:fs/promises works on V8");
}

#[test]
#[cfg(feature = "node-compat")]
fn v8_node_child_process_exec_file_supports_promise_and_callback() {
    run_with_options(
        r#"
import { execFile } from "node:child_process";

const ok = await execFile("sh", ["-c", "printf 'async-out'; printf 'async-err' >&2"], {
    encoding: "utf8",
});
if (ok.stdout !== "async-out" || ok.stderr !== "async-err") {
    throw new Error(`unexpected execFile result: ${JSON.stringify(ok)}`);
}

let rejected = null;
try {
    await execFile("sh", ["-c", "printf 'fail-err' >&2; exit 6"], { encoding: "utf8" });
} catch (err) {
    rejected = err;
}
if (!(rejected instanceof Error) || rejected.status !== 6 || rejected.stderr !== "fail-err") {
    throw new Error(`unexpected execFile rejection: ${rejected}`);
}

const cbResult = await new Promise((resolve, reject) => {
    execFile("sh", ["-c", "printf 'cb-ok'"], { encoding: "utf8" }, (err, stdout, stderr) => {
        if (err) {
            reject(err);
        } else {
            resolve({ stdout, stderr });
        }
    });
});
if (cbResult.stdout !== "cb-ok" || cbResult.stderr !== "") {
    throw new Error(`unexpected callback result: ${JSON.stringify(cbResult)}`);
}
"#,
        RuntimeOptions::new(),
    )
    .expect("node:child_process execFile works on V8");
}

#[test]
#[cfg(feature = "node-compat")]
fn v8_runtime_options_no_node_compat_refuses_all_node_specifiers() {
    // Iterate the canonical registry instead of a hand-written list so
    // specifiers like `node:sys` and `node:console` cannot silently drop
    // out of coverage again (NSYS-09).
    for spec in vaeljs_node_core::canonical::SUPPORTED_NODE_MODULES {
        let err = run_with_options(
            &format!("import \"{spec}\";\n"),
            RuntimeOptions::new().with_node_compat(false),
        )
        .expect_err("node:* must be rejected when RuntimeOptions::with_node_compat(false)");
        assert!(
            err.to_string().contains("Node.js built-in"),
            "{spec}: {err}"
        );
    }

    // `vael:*` modules stay unaffected when `node_compat` is disabled.
    run_with_options(
        r#"
if (Vael.engine !== "vael") throw new Error("unexpected engine");
const list = Vael.getBuiltInModulesList();
if (list.some((s) => s.startsWith("node:"))) {
    throw new Error("node: leaked into Vael.getBuiltInModulesList()");
}
if (Vael.getBuiltInModule("node:fs") !== undefined) throw new Error("node:fs leaked");
"#,
        RuntimeOptions::new().with_node_compat(false),
    )
    .expect("runtime still boots with node_compat disabled");
}

#[test]
#[cfg(feature = "node-compat")]
fn v8_blocked_builtins_node_sys_alias_blocks_util_everywhere() {
    // Blocking any spelling of the alias blocks both modules on the ESM
    // import path and through process.getBuiltinModule (NSYS-01).
    for blocked in [["node:sys"], ["sys"], ["node:util"], ["util"]] {
        let escaped = blocked[0].replace('"', "");
        run_with_options(
            r#"
try {
    await import("node:sys");
    throw new Error("node:sys import was not blocked");
} catch (error) {
    if (!String(error).includes("built-in module is disabled")) throw error;
}
try {
    await import("node:util");
    throw new Error("node:util import was not blocked");
} catch (error) {
    if (!String(error).includes("built-in module is disabled")) throw error;
}
const process = (await import("node:process")).default;
if (process.getBuiltinModule("node:sys") !== undefined) throw new Error("getBuiltinModule node:sys leaked");
if (process.getBuiltinModule("node:util") !== undefined) throw new Error("getBuiltinModule node:util leaked");
"#,
            RuntimeOptions::new().with_blocked_builtins(vec![escaped.to_owned()]),
        )
        .unwrap_or_else(|err| panic!("blocked={blocked:?} must deny sys/util: {err}"));
    }
}

#[test]
#[cfg(feature = "node-compat")]
fn v8_process_exit_and_exit_code_work_cleanly() {
    let dir = tempfile::tempdir().expect("temp dir");
    let marker = dir.path().join("marker.txt");
    let marker_lit = serde_json::to_string(marker.to_str().unwrap()).unwrap();

    let src = format!(
        r#"
import process from "node:process";
import fs from "node:fs";
process.exit(17);
fs.writeFileSync({marker_lit}, "should-not-run");
"#
    );
    let exit_code = run_with_options(&src, RuntimeOptions::new())
        .expect("process.exit must terminate script cleanly without Runtime error");
    assert_eq!(exit_code, Some(17));
    assert!(
        !marker.exists(),
        "code after process.exit() must not execute"
    );

    let code_exit = run_with_options(
        r#"
import process from "node:process";
process.exitCode = 23;
"#,
        RuntimeOptions::new(),
    )
    .expect("process.exitCode script finishes cleanly");
    assert_eq!(code_exit, Some(23));
}

#[test]
#[cfg(feature = "node-compat")]
fn v8_node_compat_accepts_resizable_array_buffer_views() {
    run_with_options(
        r#"
import fs from "node:fs";
import fsp from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { spawnSync, execFile } from "node:child_process";
import { Buffer } from "node:buffer";
import { timingSafeEqual } from "node:crypto";

const rab = new ArrayBuffer(4, { maxByteLength: 16 });
const view = new Uint8Array(rab);
view.set([65, 66, 67, 68]);
rab.resize(6);
view.set([69, 70], 4);

const root = fs.mkdtempSync(path.join(os.tmpdir(), "vaeljs-rab-"));
try {
    const syncFile = path.join(root, "sync.bin");
    fs.writeFileSync(syncFile, view);
    if (fs.readFileSync(syncFile, "utf8") !== "ABCDEF") {
        throw new Error("fs.writeFileSync RAB mismatch");
    }
    const syncBytes = fs.readFileSync(syncFile);
    if (
        !Buffer.isBuffer(syncBytes) || !(syncBytes instanceof Buffer) || !(syncBytes instanceof Uint8Array) ||
        syncBytes.toString("utf8") !== "ABCDEF"
    ) {
        throw new Error("fs.readFileSync must return an exact Buffer");
    }

    const asyncFile = path.join(root, "async.bin");
    await fsp.writeFile(asyncFile, view);
    await fsp.appendFile(asyncFile, view.subarray(0, 2));
    if (await fsp.readFile(asyncFile, "utf8") !== "ABCDEFAB") {
        throw new Error("fs.promises write/append RAB mismatch");
    }
    const asyncBytes = await fsp.readFile(asyncFile);
    if (
        !Buffer.isBuffer(asyncBytes) || !(asyncBytes instanceof Buffer) || !(asyncBytes instanceof Uint8Array) ||
        asyncBytes.toString("utf8") !== "ABCDEFAB"
    ) {
        throw new Error("fs.promises.readFile must return an exact Buffer");
    }

    const syncSpawn = spawnSync("sh", ["-c", "cat"], { input: view, encoding: "utf8" });
    if (syncSpawn.status !== 0 || syncSpawn.stdout !== "ABCDEF") {
        throw new Error(`spawnSync RAB mismatch: ${JSON.stringify(syncSpawn)}`);
    }

    const asyncSpawn = await execFile("sh", ["-c", "cat"], { input: view, encoding: "utf8" });
    if (asyncSpawn.stdout !== "ABCDEF") {
        throw new Error(`execFile RAB mismatch: ${JSON.stringify(asyncSpawn)}`);
    }

    if (Buffer.from(view).toString("utf8") !== "ABCDEF") {
        throw new Error("Buffer.from RAB mismatch");
    }
    if (!timingSafeEqual(view, Buffer.from("ABCDEF"))) {
        throw new Error("timingSafeEqual RAB mismatch");
    }
} finally {
    fs.rmSync(root, { recursive: true, force: true });
}
"#,
        RuntimeOptions::new(),
    )
    .expect(
        "RAB-backed Uint8Array works across fs, fs/promises, child_process, buffer, and crypto",
    );
}

#[test]
#[cfg(feature = "node-compat")]
fn v8_worker_threads_captures_event_emitter_at_bootstrap() {
    run_with_options(
        r#"
import eventsDefault, { EventEmitter } from "node:events";
import processMod from "node:process";

const eventsViaProcess = processMod.getBuiltinModule("node:events");
const realEventsEE = eventsDefault.EventEmitter;
const realProcessEE = eventsViaProcess ? eventsViaProcess.EventEmitter : undefined;
let fakeCalls = 0;
function FakeEventEmitter() {
    fakeCalls += 1;
    throw new Error("poisoned EventEmitter invoked");
}

const origProtoDesc = Object.getOwnPropertyDescriptor(Object.prototype, "EventEmitterCtor");
Object.defineProperty(Object.prototype, "EventEmitterCtor", {
    configurable: true,
    get() {
        fakeCalls += 1;
        return FakeEventEmitter;
    },
    set() {
        fakeCalls += 1;
    },
});
const descDefault = Object.getOwnPropertyDescriptor(eventsDefault, "EventEmitter");
if (descDefault && descDefault.writable) {
    eventsDefault.EventEmitter = FakeEventEmitter;
}
const descProcess = eventsViaProcess
    ? Object.getOwnPropertyDescriptor(eventsViaProcess, "EventEmitter")
    : undefined;
if (descProcess && descProcess.writable) {
    eventsViaProcess.EventEmitter = FakeEventEmitter;
}

let wt;
try {
    wt = await import("node:worker_threads");
} finally {
    if (origProtoDesc) {
        Object.defineProperty(Object.prototype, "EventEmitterCtor", origProtoDesc);
    } else {
        delete Object.prototype.EventEmitterCtor;
    }
    if (descDefault && descDefault.writable) {
        eventsDefault.EventEmitter = realEventsEE;
    }
    if (descProcess && descProcess.writable) {
        eventsViaProcess.EventEmitter = realProcessEE;
    }
}

if (fakeCalls !== 0) {
    throw new Error(`node:worker_threads import read poisoned EventEmitter: ${fakeCalls}`);
}

const worker = new wt.Worker(
    `
    import { parentPort } from "node:worker_threads";
    parentPort.postMessage("ok");
    parentPort.close();
    `,
    { eval: true },
);
if (!(worker instanceof EventEmitter)) {
    throw new Error("Worker did not inherit bootstrap EventEmitter");
}
const workerExited = new Promise((resolve) => worker.once("exit", resolve));
const msg = await new Promise((resolve, reject) => {
    worker.once("message", resolve);
    worker.once("error", reject);
});
if (msg !== "ok") {
    throw new Error(`unexpected worker message: ${String(msg)}`);
}
await workerExited;
if (fakeCalls !== 0) {
    throw new Error(`poisoned EventEmitter called: ${fakeCalls}`);
}
"#,
        RuntimeOptions::new(),
    )
    .expect("node:worker_threads must capture EventEmitter at bootstrap");
}

#[test]
#[cfg(feature = "node-compat")]
fn v8_event_emitter_symbol_setters_on_object_prototype_do_not_leak_worker() {
    run_with_options(
        r#"
import { EventEmitter } from "node:events";
import { Worker } from "node:worker_threads";

const probe = new EventEmitter();
const onceListener = () => {};
probe.once("probe", onceListener);
const probeWrapper = probe.rawListeners("probe")[0];
const symbols = [
    ...new Set([
        ...Object.getOwnPropertySymbols(probe),
        ...Object.getOwnPropertySymbols(probeWrapper),
    ]),
];
if (symbols.length < 3) {
    throw new Error(`expected EventEmitter internal symbols, got ${symbols.length}`);
}

const leaked = [];
const prevDescriptors = new Map();
for (const sym of symbols) {
    prevDescriptors.set(sym, Object.getOwnPropertyDescriptor(Object.prototype, sym));
    Object.defineProperty(Object.prototype, sym, {
        configurable: true,
        get() {
            leaked.push({ op: "get", sym: String(sym), receiver: this });
            return undefined;
        },
        set(value) {
            leaked.push({ op: "set", sym: String(sym), receiver: this, value });
        },
    });
}

let worker;
let msg;
try {
    worker = new Worker(
        `
        import { parentPort } from "node:worker_threads";
        parentPort.postMessage("ok");
        parentPort.close();
        `,
        { eval: true },
    );
    if (!(worker instanceof EventEmitter)) {
        throw new Error("Worker is not an EventEmitter instance");
    }
    worker.setMaxListeners(20);
    if (worker.getMaxListeners() !== 20) {
        throw new Error("worker.getMaxListeners() failed");
    }
    const workerExited = new Promise((resolve) => worker.once("exit", resolve));
    msg = await new Promise((resolve, reject) => {
        worker.once("message", resolve);
        worker.once("error", reject);
    });
    await workerExited;
} finally {
    for (const sym of symbols) {
        const prev = prevDescriptors.get(sym);
        if (prev) {
            Object.defineProperty(Object.prototype, sym, prev);
        } else {
            delete Object.prototype[sym];
        }
    }
}

if (leaked.length > 0) {
    throw new Error(
        `Object.prototype symbol traps received Worker/emitter state: ${JSON.stringify(leaked.map((x) => ({ op: x.op, sym: x.sym, isWorker: x.receiver === worker })))}`,
    );
}
if (msg !== "ok") {
    throw new Error(`unexpected worker message: ${String(msg)}`);
}
"#,
        RuntimeOptions::new(),
    )
    .expect("EventEmitter own-property initialization must bypass Object.prototype symbol setters");
}

#[cfg(all(
    feature = "vael-env",
    feature = "vael-exec",
    feature = "node-compat",
    unix
))]
#[test]
fn v8_env_overlay_is_shared_with_process_env_exec_and_children() {
    let source = r#"
import * as env from "vael:os/env";
import process from "node:process";
import { execSync } from "vael:exec";
import { spawnSync } from "node:child_process";

const KEY = "VAEL_ENV_OVERLAY_TEST_KEY";
env.set(KEY, "from-env");
if (process.env[KEY] !== "from-env") throw new Error("process.env did not see vael:os/env.set");
if (env.get(KEY) !== "from-env") throw new Error("vael:os/env did not see its own set");
if (env.expand(`\${${KEY}}`) !== "from-env") throw new Error("expand did not see the overlay store");

process.env[KEY] = "from-process";
if (env.get(KEY) !== "from-process") throw new Error("vael:os/env did not see process.env write");

const execOut = execSync("/bin/sh", ["-c", 'printf %s "$VAEL_ENV_OVERLAY_TEST_KEY"']);
if (execOut.text() !== "from-process") {
    throw new Error(`vael:exec child env mismatch: ${JSON.stringify(execOut.text())}`);
}
const child = spawnSync("/bin/sh", ["-c", 'printf %s "$VAEL_ENV_OVERLAY_TEST_KEY"'], { encoding: "utf8" });
if (child.status !== 0 || child.stdout !== "from-process") {
    throw new Error(`node:child_process env mismatch: ${JSON.stringify(child)}`);
}

env.remove(KEY);
if (process.env[KEY] !== undefined) throw new Error("process.env still has removed key");
if (env.has(KEY)) throw new Error("vael:os/env still has removed key");
const scrubbed = spawnSync("/bin/sh", ["-c", 'printf "%s" "${VAEL_ENV_OVERLAY_TEST_KEY-unset}"'], { encoding: "utf8" });
if (scrubbed.stdout !== "unset") {
    throw new Error(`removed key leaked to node:child_process child: ${JSON.stringify(scrubbed.stdout)}`);
}
const scrubbedExec = execSync("/bin/sh", ["-c", 'printf "%s" "${VAEL_ENV_OVERLAY_TEST_KEY-unset}"']);
if (scrubbedExec.text() !== "unset") {
    throw new Error(`removed key leaked to vael:exec child: ${JSON.stringify(scrubbedExec.text())}`);
}

process.env[KEY] = "temporary";
delete process.env[KEY];
if (env.has(KEY)) throw new Error("delete process.env did not remove from overlay store");
"#;
    run_with_options(source, RuntimeOptions::new()).expect("env overlay shared");
}

#[cfg(all(feature = "vael-env", feature = "node-compat"))]
#[test]
fn v8_env_overlay_is_shared_with_process_env_and_expand() {
    let source = r#"
import * as env from "vael:os/env";
import process from "node:process";

const KEY = "VAEL_ENV_OVERLAY_TEST_KEY";
env.set(KEY, "from-env");
if (process.env[KEY] !== "from-env") throw new Error("process.env did not see vael:os/env.set");
if (env.get(KEY) !== "from-env") throw new Error("vael:os/env did not see its own set");
if (env.expand(`\${${KEY}}`) !== "from-env") throw new Error("expand did not see the overlay store");

process.env[KEY] = "from-process";
if (env.get(KEY) !== "from-process") throw new Error("vael:os/env did not see process.env write");
if (env.expand(`\${${KEY}}`) !== "from-process") throw new Error("expand did not see process.env write");

env.remove(KEY);
if (process.env[KEY] !== undefined) throw new Error("process.env still has removed key");
if (env.has(KEY)) throw new Error("vael:os/env still has removed key");

process.env[KEY] = "temporary";
delete process.env[KEY];
if (env.has(KEY)) throw new Error("delete process.env did not remove from overlay store");
"#;
    run_with_options(source, RuntimeOptions::new()).expect("env overlay shared");
}

#[cfg(feature = "vael-env")]
#[test]
fn v8_env_expand_bounds_recursion_depth() {
    let source = r#"
import * as env from "vael:os/env";

const shallow = env.expand("${A:-${B:-fine}}", { get: () => undefined });
if (shallow !== "fine") throw new Error(`unexpected shallow expand: ${shallow}`);

const depth = 512;
const template = "${A:-".repeat(depth) + "x" + "}".repeat(depth);
let caught = null;
try {
    env.expand(template, { get: () => undefined });
} catch (err) {
    caught = err;
}
if (caught === null || caught.code !== "VAEL_ENV_SYNTAX") {
    throw new Error(`deep expand must fail with VAEL_ENV_SYNTAX, got ${caught}`);
}
"#;
    run_with_options(source, RuntimeOptions::new()).expect("expand depth bounded");
}

#[cfg(all(feature = "node-compat", unix))]
#[test]
fn v8_process_exit_stops_pending_interval_immediately() {
    let dir = tempfile::tempdir().expect("temp dir");
    let marker = dir.path().join("ticks.txt");
    let marker_lit = serde_json::to_string(marker.to_str().unwrap()).unwrap();
    let source = format!(
        r#"
import process from "node:process";
import fs from "node:fs";

const marker = {marker_lit};
let ticks = 0;
setInterval(() => {{
    ticks++;
    fs.appendFileSync(marker, String(ticks));
    if (ticks === 2) process.exit(7);
    if (ticks === 5) process.exit(9);
}}, 5);
setTimeout(() => {{}}, 5_000);
"#
    );
    let started = std::time::Instant::now();
    let code = run_with_options(&source, RuntimeOptions::new()).expect("process.exit interval");
    assert_eq!(code, Some(7));
    assert_eq!(fs::read_to_string(&marker).expect("ticks"), "12");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "process.exit did not terminate promptly: {:?}",
        started.elapsed()
    );
}

#[cfg(all(feature = "node-compat", unix))]
#[test]
fn v8_process_identity_and_fs_stat_uid_gid() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("identity.txt");
    fs::write(&file, "x").expect("write file");
    // On macOS `/private/tmp` is owned by root:wheel (`gid=0`), so a newly
    // created file inherits gid 0 rather than `process.getgid()`. Compare
    // stat results against the file's real OS uid/gid instead of assuming
    // they equal the process identity (the uid must still match).
    let metadata = fs::metadata(&file).expect("metadata");
    let (expected_uid, expected_gid) = {
        use std::os::unix::fs::MetadataExt as _;
        (metadata.uid(), metadata.gid())
    };
    let path_lit = serde_json::to_string(file.to_str().unwrap()).unwrap();
    let source = format!(
        r#"
import process from "node:process";
import fs from "node:fs";
import fsp from "node:fs/promises";

const file = {path_lit};
const expectedUid = {expected_uid};
const expectedGid = {expected_gid};
if (process.platform === "win32") {{
    for (const name of ["getuid", "geteuid", "getgid", "getegid", "getgroups"]) {{
        if (process[name] !== undefined) throw new Error(`process.${{name}} must be undefined on Windows`);
    }}
    const st = fs.statSync(file);
    if (st.uid !== 0 || st.gid !== 0) throw new Error("Windows uid/gid must be 0");
}} else {{
    for (const name of ["getuid", "geteuid", "getgid", "getegid"]) {{
        if (typeof process[name] !== "function") throw new Error(`process.${{name}} missing`);
        const value = process[name]();
        if (!Number.isInteger(value) || value < 0) throw new Error(`process.${{name}} invalid: ${{value}}`);
    }}
    const groups = process.getgroups();
    if (!Array.isArray(groups) || !groups.every((g) => Number.isInteger(g) && g >= 0)) {{
        throw new Error(`process.getgroups invalid: ${{JSON.stringify(groups)}}`);
    }}
    if (!groups.includes(process.getegid())) {{
        throw new Error(`process.getgroups missing effective gid: ${{JSON.stringify(groups)}}`);
    }}
    const uid = process.getuid();
    const gid = process.getgid();
    if (!Number.isInteger(gid) || gid < 0) throw new Error(`process.getgid invalid: ${{gid}}`);
    if (expectedUid !== uid) throw new Error(`file uid ${{expectedUid}} !== process.getuid() ${{uid}}`);
    const st = fs.statSync(file);
    const lst = fs.lstatSync(file);
    if (st.uid !== expectedUid || st.gid !== expectedGid) throw new Error("statSync uid/gid mismatch");
    if (lst.uid !== expectedUid || lst.gid !== expectedGid) throw new Error("lstatSync uid/gid mismatch");
    for (const key of ["size", "dev", "ino", "nlink", "rdev", "blksize", "blocks", "uid", "gid"]) {{
        if (typeof st[key] !== "number" || !Number.isInteger(st[key])) {{
            throw new Error(`statSync ${{key}} is not a safe JS number: ${{typeof st[key]}}`);
        }}
    }}
    const fd = fs.openSync(file, "r");
    let fst;
    try {{ fst = fs.fstatSync(fd); }} finally {{ fs.closeSync(fd); }}
    if (fst.uid !== expectedUid || fst.gid !== expectedGid) throw new Error("fstatSync uid/gid mismatch");

    const pst = await fsp.stat(file);
    const plst = await fsp.lstat(file);
    if (pst.uid !== expectedUid || pst.gid !== expectedGid) throw new Error("fs.promises.stat uid/gid mismatch");
    if (plst.uid !== expectedUid || plst.gid !== expectedGid) throw new Error("fs.promises.lstat uid/gid mismatch");

    const cbStat = await new Promise((resolve, reject) => fs.stat(file, (e, s) => e ? reject(e) : resolve(s)));
    if (cbStat.uid !== expectedUid || cbStat.gid !== expectedGid) throw new Error("fs.stat callback uid/gid mismatch");
    const cbLstat = await new Promise((resolve, reject) => fs.lstat(file, (e, s) => e ? reject(e) : resolve(s)));
    if (cbLstat.uid !== expectedUid || cbLstat.gid !== expectedGid) throw new Error("fs.lstat callback uid/gid mismatch");
    await new Promise((resolve, reject) => {{
        const cbFd = fs.openSync(file, "r");
        fs.fstat(cbFd, (e, s) => {{
            fs.closeSync(cbFd);
            if (e) return reject(e);
            if (s.uid !== expectedUid || s.gid !== expectedGid) return reject(new Error("fs.fstat callback uid/gid mismatch"));
            resolve();
        }});
    }});
}}
"#
    );
    run_with_options(&source, RuntimeOptions::new())
        .expect("process identity and fs stat identity");
}

#[cfg(all(feature = "node-compat", feature = "vael-env"))]
#[test]
fn v8_blocked_builtins_normalizes_parent_prefix_subpaths_and_bare_resolver() {
    let dir = tempfile::tempdir().expect("temp dir");
    let main = dir.path().join("main.mjs");
    fs::write(
        &main,
        r#"
import process from "node:process";

const blocked = [
    "node:fs/promises",
    "node:stream/promises",
    "node:stream/consumers",
    "node:stream/web",
    "node:path/posix",
    "node:path/win32",
    "node:timers/promises",
    "node:dns/promises",
    "node:readline/promises",
    "node:assert/strict",
    "node:test/reporters",
    "node:util/types",
    "node:sys",
    "vael:fs/acl",
];
for (const name of blocked) {
    if (Vael.getBuiltInModule(name) !== undefined) throw new Error(`Vael registry leaked ${name}`);
    if (process.getBuiltinModule(name) !== undefined) throw new Error(`process leaked ${name}`);
    let loaded = false;
    try { await import(name); loaded = true; } catch {}
    if (loaded) throw new Error(`import leaked ${name}`);
}
for (const bare of ["path", "path/posix", "readline", "readline/promises", "fs/promises"]) {
    let loaded = false;
    try { await import(bare); loaded = true; } catch {}
    if (loaded) throw new Error(`bare specifier leaked ${bare}`);
}
const osMod = await import("os");
if (typeof (osMod.platform ?? osMod.default?.platform) !== "function") {
    throw new Error("allowed bare specifier os did not resolve");
}
"#,
    )
    .expect("write main");
    Runtime::with_options(
        RuntimeOptions::new()
            .with_bare_node_specifiers(true)
            .with_blocked_builtins(vec![
                "node:fs".into(),
                "node:stream".into(),
                "node:path".into(),
                "node:timers".into(),
                "node:dns".into(),
                "node:readline".into(),
                "node:assert".into(),
                "node:test".into(),
                "node:util".into(),
                "vael:fs".into(),
            ]),
    )
    .expect("runtime")
    .run_file(&main)
    .expect("blocked builtins normalized");
}

#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
#[test]
fn v8_blocked_stream_subpath_hides_parent_namespace_properties() {
    // Subpath blocked: the parent module loads but its namespace properties
    // must not leak the blocked submodules (NSTRM-01).
    run_with_options(
        r#"
import process from "node:process";
const stream = process.getBuiltinModule("node:stream");
if (stream === undefined) throw new Error("node:stream should load");
if (stream.promises !== undefined) throw new Error("blocked promises leaked via namespace");
if (stream.consumers !== undefined) throw new Error("blocked consumers leaked via namespace");
let loaded = false;
try { await import("node:stream/promises"); loaded = true; } catch {}
if (loaded) throw new Error("import leaked node:stream/promises");
"#,
        RuntimeOptions::new().with_blocked_builtins(vec![
            "node:stream/promises".into(),
            "node:stream/consumers".into(),
        ]),
    )
    .expect("subpath-blocked stream parent must hide blocked properties");

    // Parent blocked: every subpath is blocked by the prefix rule.
    run_with_options(
        r#"
import process from "node:process";
for (const name of ["node:stream", "node:stream/promises", "node:stream/consumers", "node:stream/web"]) {
    if (process.getBuiltinModule(name) !== undefined) throw new Error(`parent block leaked ${name}`);
    let loaded = false;
    try { await import(name); loaded = true; } catch {}
    if (loaded) throw new Error(`import leaked ${name}`);
}
"#,
        RuntimeOptions::new().with_blocked_builtins(vec!["node:stream".into()]),
    )
    .expect("parent-blocked stream subpaths must fail");

    // A blocked parent also blocks the assert/strict subpath (NASSERT-04).
    run_with_options(
        r#"
import process from "node:process";
if (process.getBuiltinModule("node:assert/strict") !== undefined) {
    throw new Error("blocked node:assert leaked strict subpath");
}
let loaded = false;
try { await import("node:assert/strict"); loaded = true; } catch {}
if (loaded) throw new Error("import leaked node:assert/strict");
"#,
        RuntimeOptions::new().with_blocked_builtins(vec!["node:assert".into()]),
    )
    .expect("parent-blocked assert must block strict subpath");
}

#[cfg(all(
    feature = "node-compat",
    feature = "vael-env",
    feature = "vael-exec",
    unix
))]
#[test]
fn v8_worker_env_scrubbing_applies_to_spawned_children() {
    let worker_source = r#"
import process from "node:process";
import * as env from "vael:os/env";
import { parentPort } from "node:worker_threads";
import { spawnSync } from "node:child_process";
import { execSync } from "vael:exec";

env.remove("VAEL_WORKER_SECRET_TEST");
const hasLine = (text) => text.split("\n").some((line) => line.startsWith("VAEL_WORKER_SECRET_TEST="));
const child = spawnSync("/bin/sh", ["-c", "env"], { encoding: "utf8" });
const execOut = execSync("/bin/sh", ["-c", "env"]);
parentPort.postMessage({
    processValue: process.env.VAEL_WORKER_SECRET_TEST,
    envValue: env.get("VAEL_WORKER_SECRET_TEST"),
    childHasSecret: hasLine(child.stdout),
    execHasSecret: hasLine(execOut.text()),
});
"#;
    let worker_lit = serde_json::to_string(worker_source).expect("worker source literal");
    let source = r#"
import process from "node:process";
import * as env from "vael:os/env";
import { Worker } from "node:worker_threads";

const KEY = "VAEL_WORKER_SECRET_TEST";
env.set(KEY, "topsecret");
const workerSource = __WORKER_LIT__;
const worker = new Worker(workerSource, { eval: true });
const result = await new Promise((resolve, reject) => {
    worker.once("message", resolve);
    worker.once("error", reject);
});
await new Promise((resolve) => worker.once("exit", resolve));
if (result.processValue !== undefined || result.envValue !== undefined
    || result.childHasSecret || result.execHasSecret) {
    throw new Error("worker secret leaked to child: " + JSON.stringify(result));
}
env.remove(KEY);
"#
    .replace("__WORKER_LIT__", &worker_lit);
    run_with_options(&source, RuntimeOptions::new().with_worker_host(true))
        .expect("worker env scrubbing applies to children");
}

#[cfg(all(
    feature = "node-compat",
    feature = "node-sqlite",
    not(target_arch = "wasm32")
))]
#[test]
fn v8_sqlite_confinement_follows_bare_and_noncanonical_fs_blocks() {
    for entry in ["fs", "node:fs", "Node:FS/"] {
        let source = format!(
            r#"
import {{ DatabaseSync }} from "node:sqlite";
import process from "node:process";
if (process.getBuiltinModule("node:fs") !== undefined) throw new Error("blocked node:fs leaked");
const db = new DatabaseSync(":memory:");
db.exec("CREATE TABLE items (id INTEGER)");
db.close();
let denied = false;
try {{ new DatabaseSync("/tmp/vaeljs-blocked-sqlite-{entry}.db"); }}
catch (error) {{ denied = error.code === "ERR_INVALID_STATE"; }}
if (!denied) throw new Error("filesystem access was not confined for blocked entry");
"#
        );
        run_with_options(
            &source,
            RuntimeOptions::new().with_blocked_builtins(vec![entry.to_owned()]),
        )
        .unwrap_or_else(|error| panic!("blocked entry `{entry}`: {error}"));
    }
}

#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
#[test]
fn v8_blocked_builtins_normalize_case_and_trailing_slashes() {
    for entry in ["Node:FS/", "fs/", "FS//"] {
        let source = r#"
import process from "node:process";
if (process.getBuiltinModule("node:fs") !== undefined) throw new Error("blocked node:fs leaked");
if (Vael.getBuiltInModule("node:fs") !== undefined) throw new Error("Vael leaked node:fs");
let loaded = false;
try { await import("node:fs"); loaded = true; } catch {}
if (loaded) throw new Error("import leaked node:fs");
if (process.getBuiltinModule("node:path") === undefined) throw new Error("unrelated builtin blocked");
"#;
        run_with_options(
            source,
            RuntimeOptions::new().with_blocked_builtins(vec![entry.to_owned()]),
        )
        .unwrap_or_else(|error| panic!("blocked entry `{entry}`: {error}"));
    }
}

#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
#[test]
fn v8_web_crypto_respects_noncanonical_node_crypto_block() {
    for node_compat in [false, true] {
        for entry in ["Node:Crypto/", "NODE:CRYPTO//"] {
            let source = r#"
for (const name of ["crypto", "Crypto", "CryptoKey", "SubtleCrypto"]) {
    if (name in globalThis) throw new Error(`${name} escaped the blocklist`);
}
"#;
            run_with_options(
                source,
                RuntimeOptions::new()
                    .with_node_compat(node_compat)
                    .with_blocked_builtins(vec![entry.to_owned()]),
            )
            .unwrap_or_else(|error| panic!("node_compat={node_compat} entry `{entry}`: {error}"));
        }
    }
}

#[cfg(all(feature = "node-compat", feature = "vael-env", unix))]
#[test]
fn v8_process_env_writes_validate_keys_and_values() {
    let source = r#"
import process from "node:process";
import { spawnSync } from "node:child_process";

for (const key of ["", "A=B", "A\0B"]) {
    process.env[key] = "invalid";
    if (process.env[key] !== undefined) throw new Error(`invalid key accepted: ${JSON.stringify(key)}`);
}
process.env.NUL_VALUE = "x\0y";
// Node truncates env values at the first NUL (NPROC-15).
if (process.env.NUL_VALUE !== "x") throw new Error("NUL value not truncated like Node");
delete process.env["A=B"];

process.env.VAEL_ENV_VALID = "ok";
if (process.env.VAEL_ENV_VALID !== "ok") throw new Error("valid key rejected");
for (const key of Object.keys(process.env)) {
    if (key.length === 0 || key.includes("=") || key.includes("\0")) {
        throw new Error(`invalid key leaked into process.env: ${JSON.stringify(key)}`);
    }
}
const child = spawnSync("/bin/sh", ["-c", 'printf "%s|%s" "${VAEL_ENV_VALID-unset}" "${VAEL_ENV_INVALID-unset}"'], { encoding: "utf8" });
if (child.status !== 0 || child.stdout !== "ok|unset") {
    throw new Error(`invalid env poisoned child: ${JSON.stringify(child)}`);
}
"#;
    run_with_options(source, RuntimeOptions::new()).expect("process.env validation");
}

#[cfg(all(feature = "node-compat", feature = "vael-env", windows))]
#[test]
fn v8_process_env_windows_keys_are_case_insensitive() {
    let source = r#"
import process from "node:process";
process.env["VaelCaseKey"] = "one";
if (process.env["VAELCASEKEY"] !== "one") throw new Error("case-insensitive lookup failed");
process.env["VAELCASEKEY"] = "two";
if (process.env["VaelCaseKey"] !== "two") throw new Error("case-insensitive update failed");
delete process.env["vaelcasekey"];
if (process.env["VAELCASEKEY"] !== undefined) throw new Error("case-insensitive delete failed");
for (const key of Object.keys(process.env)) {
    if (key.toLowerCase() === "vaelcasekey") throw new Error("old casing survived delete");
}
"#;
    run_with_options(source, RuntimeOptions::new()).expect("windows env casing");
}

#[cfg(feature = "node-compat")]
#[test]
fn v8_blocked_assert_and_reporters_fallback_enforces_rejects_matcher_and_escapes_tap() {
    // REV-13 / SEC-H1: with `node:assert` and `node:test/reporters`
    // blocked, `node:test` falls back to its internal assert/TAP. The
    // fallback `rejects` must enforce matchers, and `fallbackTap` must
    // escape `#` and `\` in test names. The public async_hooks surface
    // must never expose the N-API dispatcher bag.
    let source = r#"
const testMod = await import("node:test");
const test = testMod.default;
const run = testMod.run;
const ah = await import("node:async_hooks");
if ("__vaelNapiHooks" in ah) throw new Error("public __vaelNapiHooks leaked");
if (Object.getOwnPropertyNames(ah).includes("__vaelNapiHooks")) {
    throw new Error("own __vaelNapiHooks leaked");
}
test("fallback #hash \\ slash", async (t) => {
    await t.assert.rejects(async () => { throw new TypeError("boom-42"); }, /boom-42/);
    let matcherCaught = false;
    try {
        await t.assert.rejects(async () => { throw new TypeError("boom-42"); }, /no-match/);
    } catch { matcherCaught = true; }
    if (!matcherCaught) throw new Error("fallback rejects matcher was not enforced");
    const coded = new Error("coded");
    coded.code = "E_CODED";
    await t.assert.rejects(async () => { throw coded; }, { code: "E_CODED" });
    await t.assert.rejects(async () => { throw new RangeError("ranged"); }, RangeError);
    await t.assert.rejects(async () => { throw new TypeError("t"); }, (e) => e instanceof TypeError);
});
let tapOut = "";
for await (const chunk of run({ files: [], reporter: "tap" })) tapOut += chunk;
if (!tapOut.includes("fallback \\#hash \\\\ slash")) {
    throw new Error("fallbackTap did not escape name: " + tapOut);
}
"#;
    let result = run_with_options(
        source,
        RuntimeOptions::new().with_blocked_builtins(vec![
            "node:assert".to_owned(),
            "node:test/reporters".to_owned(),
        ]),
    )
    .expect("fallback assert/tap script must run");
    assert!(
        matches!(result, None | Some(0)),
        "fallback test file must exit cleanly"
    );
}
