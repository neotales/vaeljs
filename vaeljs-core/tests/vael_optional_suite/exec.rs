//! V8 integration tests for `vael:exec`.

use std::fs;
#[cfg(unix)]
use std::time::{Duration, Instant};

use vaeljs_core::Runtime;
use vaeljs_std::exec::{FileLock, LockMode, LockOptions};

/// `output_budget_in_use()` is a process-global counter, so sibling `exec`
/// tests running concurrently under `cargo test` allocate/drop captured
/// output between a budget test's `before`/`during` reads. Serialize the
/// tests that spawn processes (via [`run_js`]) or read the counter.
/// Sibling modules in this test binary that run `vael:exec` must acquire
/// this lock too via `crate::exec::lock_exec_budget_test()`.
static EXEC_BUDGET_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) fn lock_exec_budget_test() -> std::sync::MutexGuard<'static, ()> {
    EXEC_BUDGET_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn run_js(source: &str) {
    let _guard = lock_exec_budget_test();
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.js");
    fs::write(&file, source).expect("write source");
    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&file).expect("module assertions");
}

#[test]
fn module_contract_and_exports() {
    run_js(
        r#"
import {
    ChildProcess,
    Command,
    CommandError,
    FileLock,
    NotFoundOnPathError,
    Output,
    PathFinder,
    addLogger,
    clearLoggers,
    cmd,
    exec,
    execSync,
    lockFile,
    lockFileSync,
    pathFinder,
    run,
    runSync,
    spawn,
    which,
    whichAll,
    whichAllSync,
    whichSync,
} from "vael:exec";
import * as ns from "vael:exec";

const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:exec")) throw new Error("vael:exec missing from list");
if (list.includes("exec")) throw new Error("bare exec in list");

const reg = Vael.getBuiltInModule("vael:exec");
if (!reg || !Object.isFrozen(reg)) throw new Error("registry missing or unfrozen");
if (Vael.getBuiltInModule("exec") !== undefined) throw new Error("bare name accepted");

const dyn = await import("vael:exec");
if (dyn === reg) throw new Error("namespace must be distinct from registry");
if (Object.prototype.hasOwnProperty.call(ns, "default")) {
    throw new Error("vael:exec must not have a default export");
}

const expected = "ChildProcess,Command,CommandError,FileLock,NotFoundOnPathError,Output,PathFinder,addLogger,clearLoggers,cmd,exec,execSync,lockFile,lockFileSync,pathFinder,run,runSync,spawn,splitArgs,which,whichAll,whichAllSync,whichSync";
const keys = Object.keys(ns).sort().join(",");
if (keys !== expected) {
    throw new Error(`unexpected exports: ${keys}`);
}
if (Object.keys(reg).sort().join(",") !== expected) {
    throw new Error("registry keys drifted from namespace keys");
}
for (const k of expected.split(",")) {
    if (dyn[k] !== ns[k] || reg[k] !== ns[k]) {
        throw new Error(`identity mismatch for ${k}`);
    }
}
if (import.meta.resolve("vael:exec") !== "vael:exec") throw new Error("resolve failed");
if (import.meta.resolve("VAEL:exec") !== "vael:exec") throw new Error("case-fold failed");
"#,
    );
}

#[test]
fn command_builder_validation_and_prototype_safety() {
    run_js(
        r#"
import { Command, CommandError, cmd } from "vael:exec";

// Fluent methods return `this` and `toArgs()` returns `[program, ...args]`
const c = cmd("echo", ["-n"]);
if (c.arg("hello") !== c) throw new Error("arg must return this");
if (c.args(["world", "!"]) !== c) throw new Error("args must return this");
if (c.cwd("/tmp") !== c) throw new Error("cwd must return this");
if (c.env("A", "1") !== c) throw new Error("env must return this");
if (c.envs({ B: "2" }) !== c) throw new Error("envs must return this");
if (c.envRemove("A") !== c) throw new Error("envRemove must return this");
if (c.envClear() !== c) throw new Error("envClear must return this");
if (c.stdin("null") !== c) throw new Error("stdin must return this");
if (c.stdout("piped") !== c) throw new Error("stdout must return this");
if (c.stderr("piped") !== c) throw new Error("stderr must return this");
if (c.timeout(5000) !== c) throw new Error("timeout must return this");
if (c.maxOutputBytes(1024) !== c) throw new Error("maxOutputBytes must return this");
if (c.killSignal("SIGTERM") !== c) throw new Error("killSignal must return this");

if (JSON.stringify(c.toArgs()) !== JSON.stringify(["echo", "-n", "hello", "world", "!"])) {
    throw new Error(`unexpected toArgs: ${JSON.stringify(c.toArgs())}`);
}

// Argv constructor form
const c2 = new Command(["printf", "%s", "ok"], { cwd: "/tmp" });
if (JSON.stringify(c2.toArgs()) !== JSON.stringify(["printf", "%s", "ok"])) {
    throw new Error("argv form mismatch");
}

// Program + options constructor form
const c3 = new Command("echo", { args: ["hi"] });
if (JSON.stringify(c3.toArgs()) !== JSON.stringify(["echo", "hi"])) {
    throw new Error("program + options form mismatch");
}

// Reject non-string / empty program / NUL bytes
for (const bad of [123, null, undefined, {}]) {
    let threw = false;
    try { new Command(bad); } catch (e) { threw = e instanceof TypeError; }
    if (!threw) throw new Error(`expected TypeError for ${String(bad)}`);
}
for (const bad of ["", [], ["echo", "bad\0arg"], "bad\0prog"]) {
    let err = null;
    try { new Command(bad); } catch (e) { err = e; }
    if (!(err instanceof CommandError) || err.code !== "VAEL_EXEC_INVALID_ARGUMENT") {
        throw new Error(`expected VAEL_EXEC_INVALID_ARGUMENT for ${JSON.stringify(bad)}, got ${err}`);
    }
}

// Proxy and Object.prototype pollution safety
let trapRan = false;
const proxyOpts = new Proxy({ cwd: "/tmp" }, {
    get() { trapRan = true; return "/tmp"; },
    getOwnPropertyDescriptor() { trapRan = true; return undefined; },
});
let proxyThrew = false;
try { new Command("echo", proxyOpts); } catch (e) { proxyThrew = e instanceof TypeError; }
if (!proxyThrew || trapRan) throw new Error("Proxy options must throw TypeError without traps");

Object.prototype.cwd = "/should-be-ignored";
try {
    const clean = new Command("echo", { args: ["ok"] });
    if (clean.toArgs().length !== 2) throw new Error("polluted Object.prototype broke Command");
} finally {
    delete Object.prototype.cwd;
}
"#,
    );
}

#[cfg(unix)]
#[test]
fn exec_run_output_helpers_argv_immunity_and_not_found() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let cwd_json = serde_json::to_string(tmp.path().to_str().unwrap()).unwrap();

    run_js(&format!(
        r#"
import {{ CommandError, NotFoundOnPathError, cmd, exec, execSync, run, runSync }} from "vael:exec";

// 1. Argv-only shell injection immunity
const injected = execSync("/bin/echo", ["; echo INJECTED", "$(whoami)", "| cat"]);
if (!injected.success || injected.code !== 0) throw new Error("echo failed");
if (injected.text() !== "; echo INJECTED $(whoami) | cat\n") {{
    throw new Error(`shell injection check failed: ${{JSON.stringify(injected.text())}}`);
}}
if (JSON.stringify(injected.lines()) !== JSON.stringify(["; echo INJECTED $(whoami) | cat"])) {{
    throw new Error("lines mismatch");
}}

// 2. Output text/lines/json/errorText/errorLines/errorJson/validate
const outJson = await exec("/bin/sh", [
    "-c",
    'printf \'{{"ok":true,"n":7}}\'; printf \'{{"warn":1}}\\n\' >&2',
]);
if (outJson.json().n !== 7 || outJson.errorJson().warn !== 1) {{
    throw new Error("json/errorJson mismatch");
}}
if (outJson.validate() !== outJson) throw new Error("validate must return this");

let stderrErr = null;
try {{ outJson.validate(undefined, true); }} catch (e) {{ stderrErr = e; }}
if (!(stderrErr instanceof CommandError) || stderrErr.code !== "VAEL_EXEC_STDERR") {{
    throw new Error("failOnStderr must throw CommandError");
}}

let predErr = null;
try {{ outJson.validate((code) => code === 999); }} catch (e) {{ predErr = e; }}
if (!(predErr instanceof CommandError) || predErr.output !== outJson || predErr.timedOut !== false) {{
    throw new Error("predicate false must throw CommandError with output and timedOut");
}}
let nonFnPredErr = null;
try {{ outJson.validate(7); }} catch (e) {{ nonFnPredErr = e; }}
if (!(nonFnPredErr instanceof TypeError)) {{
    throw new Error("non-function validate predicate must throw TypeError");
}}

// 3. Non-zero exit code: exec/run return Output/status with success=false, Command.text() throws CommandError
const failOut = await exec("/bin/sh", ["-c", "echo err-line >&2; exit 23"]);
if (failOut.code !== 23 || failOut.success !== false || failOut.errorLines()[0] !== "err-line") {{
    throw new Error("non-zero Output mismatch");
}}
const failStatus = runSync("/bin/sh", ["-c", "exit 17"], {{ stdout: "null", stderr: "null" }});
if (failStatus.code !== 17 || failStatus.success !== false) {{
    throw new Error("non-zero status mismatch");
}}
const asyncStatus = await run("/bin/sh", ["-c", "exit 0"], {{ stdout: "null", stderr: "null" }});
if (asyncStatus.code !== 0 || asyncStatus.success !== true) {{
    throw new Error("async run status mismatch");
}}

let cmdTextErr = null;
try {{
    await cmd("/bin/sh", ["-c", "exit 9"]).text();
}} catch (e) {{
    cmdTextErr = e;
}}
if (!(cmdTextErr instanceof CommandError) || cmdTextErr.exitCode !== 9) {{
    throw new Error(`Command.text() must throw CommandError with exitCode 9, got ${{cmdTextErr}}`);
}}

// 4. Stdin string & RAB Uint8Array + cwd + envClear + env
const rab = new ArrayBuffer(4, {{ maxByteLength: 16 }});
const view = new Uint8Array(rab, 1, 2);
view.set([0x68, 0x69]);
rab.resize(8);
const catOut = await cmd("cat").stdin(view).output();
if (catOut.text() !== "hi") throw new Error(`RAB stdin mismatch: ${{catOut.text()}}`);

const envOut = await cmd("/bin/sh", ["-c", "pwd; printf '%s|%s' \"$VAEL_KEEP\" \"$VAEL_CLEARED\""])
    .cwd({cwd_json})
    .env("VAEL_CLEARED", "should_be_cleared")
    .envClear()
    .env("VAEL_KEEP", "val123")
    .env("VAEL_REMOVED", "bye")
    .envRemove("VAEL_REMOVED")
    .text();
const lines = envOut.split("\n");
if (lines[1] !== "val123|") throw new Error(`envClear/env failed: ${{JSON.stringify(envOut)}}`);

// 5. Missing executable -> NotFoundOnPathError
let notFoundErr = null;
try {{
    await exec("definitely_missing_vael_exec_binary_987654");
}} catch (e) {{
    notFoundErr = e;
}}
if (!(notFoundErr instanceof NotFoundOnPathError) || !(notFoundErr instanceof Error)) {{
    throw new Error("expected NotFoundOnPathError");
}}
if (notFoundErr.code !== "VAEL_EXEC_NOT_FOUND" || notFoundErr.fileName !== "definitely_missing_vael_exec_binary_987654") {{
    throw new Error(`NotFoundOnPathError fields mismatch: ${{notFoundErr.code}} ${{notFoundErr.fileName}}`);
}}

// 6. Timeout & maxOutputBytes
const toOut = await cmd("/bin/sh", ["-c", "sleep 5"]).timeout(60).output();
if (!toOut.timedOut || toOut.success) throw new Error("timeout flag not set");

let bigErr = null;
try {{
    await cmd("/bin/sh", ["-c", "head -c 2048 /dev/zero"]).maxOutputBytes(512).output();
}} catch (e) {{
    bigErr = e;
}}
if (!(bigErr instanceof CommandError) || bigErr.code !== "VAEL_EXEC_OUTPUT_TOO_LARGE") {{
    throw new Error(`expected VAEL_EXEC_OUTPUT_TOO_LARGE, got ${{bigErr && bigErr.code}}`);
}}

// 7. Async exec does not block V8 event loop (fast command finishes before slow sleep)
const order = [];
const slowP = exec("/bin/sh", ["-c", "sleep 0.2"]).then((r) => {{ order.push("slow"); return r; }});
const fastP = exec("/bin/echo", ["fast"]).then((r) => {{ order.push("fast"); return r; }});
const [slowR, fastR] = await Promise.all([slowP, fastP]);
if (!slowR.success || !fastR.success) throw new Error("concurrent exec failed");
if (order.join(",") !== "fast,slow") {{
    throw new Error(`async exec blocked event loop: ${{order.join(",")}}`);
}}
"#,
    ));
}

#[cfg(unix)]
#[test]
fn spawn_streaming_child_kill_wait_output_and_async_dispose() {
    run_js(
        r#"
import { spawn } from "vael:exec";

// 1. Streaming writeStdin / readStdout / readStderr / wait
const child = spawn("/bin/sh", ["-c", "cat; printf 'err-msg\\n' >&2"]);
if (typeof child.pid !== "number" || child.pid <= 0) throw new Error("invalid pid");

await child.writeStdin("line-one\n");
await child.writeStdin(new Uint8Array([108, 105, 110, 101, 45, 50, 10])); // "line-2\n"
child.closeStdin();

let outBytes = [];
while (true) {
    const chunk = await child.readStdout(4);
    if (chunk.byteLength === 0) break;
    for (const b of chunk) outBytes.push(b);
}
const outStr = String.fromCharCode(...outBytes);
if (outStr !== "line-one\nline-2\n") {
    throw new Error(`streamed stdout mismatch: ${JSON.stringify(outStr)}`);
}

const errChunk = await child.readStderr(64);
const errStr = String.fromCharCode(...errChunk);
if (errStr !== "err-msg\n") throw new Error(`streamed stderr mismatch: ${JSON.stringify(errStr)}`);

const status = await child.wait();
if (!status.success || status.code !== 0) throw new Error("child wait failed");

// 2. child.output() collects remaining output
const child2 = spawn("/bin/sh", ["-c", "printf 'hello-out'; printf 'hello-err' >&2"]);
const out2 = await child2.output();
if (out2.text() !== "hello-out" || out2.errorText() !== "hello-err" || !out2.success) {
    throw new Error("child.output() mismatch");
}

// 2b. child.output() with maxOutputBytes kills EPIPE-ignoring sleeper promptly without timeout
const noisyStart = Date.now();
const noisyChild = spawn("/bin/sh", ["-c", "trap '' PIPE; head -c 65536 /dev/zero 2>/dev/null; sleep 5"], { maxOutputBytes: 512 });
let noisyErr = null;
try {
    await noisyChild.output();
} catch (e) {
    noisyErr = e;
}
if (!noisyErr || noisyErr.code !== "VAEL_EXEC_OUTPUT_TOO_LARGE") {
    throw new Error(`expected VAEL_EXEC_OUTPUT_TOO_LARGE, got ${noisyErr}`);
}
if (Date.now() - noisyStart > 3000) {
    throw new Error(`child.output() hung on EPIPE-ignoring child: ${Date.now() - noisyStart}ms`);
}

// 3. kill() terminates sleeping child promptly
const sleeper = spawn("/bin/sh", ["-c", "sleep 10"]);
sleeper.kill("SIGTERM");
const killed = await sleeper.wait();
if (killed.success || killed.signal !== "SIGTERM") {
    throw new Error(`kill mismatch: ${JSON.stringify(killed)}`);
}

// 4. [Symbol.asyncDispose]() kills & reaps cleanly
if (typeof Symbol.asyncDispose !== "symbol") {
    throw new Error("Symbol.asyncDispose not supported");
}
const start = Date.now();
{
    await using disposable = spawn("/bin/sh", ["-c", "sleep 10"]);
    if (disposable.pid <= 0) throw new Error("bad disposable pid");
}
if (Date.now() - start > 4000) {
    throw new Error("asyncDispose took too long to kill & reap child");
}
"#,
    );
}

#[cfg(unix)]
#[test]
fn dropping_runtime_kills_and_reaps_undisposed_child() {
    let _guard = lock_exec_budget_test();
    let dir = tempfile::tempdir().expect("temp dir");
    let pid_file = dir.path().join("child.pid");
    let pid_json = serde_json::to_string(pid_file.to_str().unwrap()).unwrap();

    let start = Instant::now();
    {
        let main = dir.path().join("main.js");
        fs::write(
            &main,
            format!(
                r#"
import {{ writeTextFileSync as writeTextFile }} from "vael:fs";
import {{ spawn }} from "vael:exec";

const child = spawn("/bin/sh", ["-c", "sleep 30"]);
writeTextFile({pid_json}, String(child.pid));
"#
            ),
        )
        .unwrap();
        let mut runtime = Runtime::new().expect("runtime");
        runtime.run_file(&main).expect("run");
        // Drop runtime without disposing `child`.
    }
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "runtime drop should kill & reap immediately"
    );
    let pid_str = fs::read_to_string(&pid_file).expect("pid file");
    let pid: u32 = pid_str.trim().parse().expect("numeric pid");
    // Give OS a tiny moment if needed, then verify process is gone (kill -0 fails).
    let status = std::process::Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("kill -0");
    assert!(
        !status.success(),
        "undisposed child process {pid} survived runtime drop"
    );
}

#[cfg(unix)]
#[test]
fn which_and_which_all_integration() {
    use std::os::unix::fs::PermissionsExt as _;

    let tmp = tempfile::tempdir().expect("temp dir");
    let bin1 = tmp.path().join("bin1");
    let bin2 = tmp.path().join("bin2");
    fs::create_dir_all(&bin1).unwrap();
    fs::create_dir_all(&bin2).unwrap();

    let non_exec = bin1.join("vael_test_tool");
    fs::write(&non_exec, b"#!/bin/sh\n").unwrap();
    fs::set_permissions(&non_exec, fs::Permissions::from_mode(0o644)).unwrap();

    let exec2 = bin2.join("vael_test_tool");
    fs::write(&exec2, b"#!/bin/sh\n").unwrap();
    fs::set_permissions(&exec2, fs::Permissions::from_mode(0o755)).unwrap();

    let prepend = format!("{}:{}", bin1.display(), bin2.display());
    let prepend_json = serde_json::to_string(&prepend).unwrap();
    let exec2_json = serde_json::to_string(exec2.to_str().unwrap()).unwrap();

    run_js(&format!(
        r#"
import {{ CommandError, which, whichAll, whichAllSync, whichSync }} from "vael:exec";

if (whichSync("vael_test_tool", {prepend_json}) !== {exec2_json}) {{
    throw new Error("whichSync did not skip non-executable and find bin2");
}}
if ((await which("vael_test_tool", {{ prependPath: {prepend_json} }})) !== {exec2_json}) {{
    throw new Error("async which with options object failed");
}}
const allSync = whichAllSync("vael_test_tool", {prepend_json});
const allAsync = await whichAll("vael_test_tool", {prepend_json});
if (JSON.stringify(allSync) !== JSON.stringify([{exec2_json}]) || JSON.stringify(allAsync) !== JSON.stringify([{exec2_json}])) {{
    throw new Error("whichAll mismatch");
}}
if (whichSync("nonexistent_tool_vael_xyz_99999") !== null) {{
    throw new Error("missing binary should return null");
}}
if ((await whichAll("nonexistent_tool_vael_xyz_99999")).length !== 0) {{
    throw new Error("missing binary whichAll should return []");
}}

let emptyErr = null;
try {{ whichSync(""); }} catch (e) {{ emptyErr = e; }}
if (!(emptyErr instanceof CommandError) || emptyErr.code !== "VAEL_EXEC_INVALID_ARGUMENT") {{
    throw new Error("empty which name should throw VAEL_EXEC_INVALID_ARGUMENT");
}}
"#,
    ));
}

#[test]
fn file_lock_sync_async_dispose_and_runtime_drop_release() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let lock_path = tmp.path().join("app.lock");
    let lock_json = serde_json::to_string(lock_path.to_str().unwrap()).unwrap();

    #[cfg(unix)]
    let symlink_path = {
        let target = tmp.path().join("real.lock");
        fs::write(&target, b"").unwrap();
        let sym = tmp.path().join("sym.lock");
        std::os::unix::fs::symlink(&target, &sym).unwrap();
        serde_json::to_string(sym.to_str().unwrap()).unwrap()
    };
    #[cfg(not(unix))]
    let symlink_path = "null";

    run_js(&format!(
        r#"
import {{ CommandError, FileLock, lockFile, lockFileSync }} from "vael:exec";

// 1. Exclusive lock blocks second exclusive nonBlocking & timeout
const l1 = lockFileSync({lock_json});
if (!(l1 instanceof FileLock) || l1.path !== {lock_json} || l1.mode !== "exclusive" || !l1.locked) {{
    throw new Error("l1 properties mismatch");
}}

let nbErr = null;
try {{
    lockFileSync({lock_json}, {{ nonBlocking: true }});
}} catch (e) {{
    nbErr = e;
}}
if (!(nbErr instanceof CommandError) || nbErr.code !== "VAEL_EXEC_LOCK_WOULD_BLOCK") {{
    throw new Error(`expected VAEL_EXEC_LOCK_WOULD_BLOCK, got ${{nbErr && nbErr.code}}`);
}}

let toErr = null;
try {{
    await lockFile({lock_json}, {{ timeoutMs: 30 }});
}} catch (e) {{
    toErr = e;
}}
if (!(toErr instanceof CommandError) || toErr.code !== "VAEL_EXEC_LOCK_TIMEOUT") {{
    throw new Error(`expected VAEL_EXEC_LOCK_TIMEOUT, got ${{toErr && toErr.code}}`);
}}

l1.unlock();
if (l1.locked !== false) throw new Error("locked must be false after unlock");
l1.unlock(); // idempotent

// 2. Shared locks allow concurrent shared, block exclusive
const s1 = await lockFile({lock_json}, {{ mode: "shared", nonBlocking: true }});
const s2 = lockFileSync({lock_json}, {{ mode: "shared", nonBlocking: true }});
if (s1.mode !== "shared" || s2.mode !== "shared") throw new Error("shared mode mismatch");

let exBlocked = null;
try {{
    lockFileSync({lock_json}, {{ mode: "exclusive", nonBlocking: true }});
}} catch (e) {{
    exBlocked = e;
}}
if (!(exBlocked instanceof CommandError) || exBlocked.code !== "VAEL_EXEC_LOCK_WOULD_BLOCK") {{
    throw new Error("exclusive should block while shared held");
}}

// 3. [Symbol.dispose] and [Symbol.asyncDispose]
if (typeof Symbol.dispose === "symbol") {{
    s1[Symbol.dispose]();
    if (s1.locked) throw new Error("Symbol.dispose did not unlock");
}} else {{
    s1.unlock();
}}
if (typeof Symbol.asyncDispose === "symbol") {{
    await s2[Symbol.asyncDispose]();
    if (s2.locked) throw new Error("Symbol.asyncDispose did not unlock");
}} else {{
    s2.unlock();
}}

// Now exclusive succeeds again
const l2 = await lockFile({lock_json}, {{ nonBlocking: true }});
l2.unlock();

// 4. Symlink lock rejected on Unix
if ({symlink_path} !== null) {{
    let symErr = null;
    try {{ lockFileSync({symlink_path}); }} catch (e) {{ symErr = e; }}
    if (!(symErr instanceof CommandError) || symErr.code !== "VAEL_EXEC_INVALID_ARGUMENT") {{
        throw new Error("symlink lock must fail with VAEL_EXEC_INVALID_ARGUMENT");
    }}
}}
"#,
    ));

    // 5. Dropping Runtime releases any undisposed FileLock
    {
        let _guard = lock_exec_budget_test();
        let main = tmp.path().join("leak_lock.js");
        fs::write(
            &main,
            format!(
                r#"
import {{ lockFileSync }} from "vael:exec";
const held = lockFileSync({lock_json});
if (!held.locked) throw new Error("expected locked");
// Intentionally not unlocked before runtime drop!
"#
            ),
        )
        .unwrap();
        let mut runtime = Runtime::new().expect("runtime");
        runtime.run_file(&main).expect("run");
    }

    // Lock must now be acquirable by Rust immediately
    let reacquired = FileLock::acquire(
        &lock_path,
        &LockOptions::new(LockMode::Exclusive).non_blocking(true),
    )
    .expect("runtime drop should release OS advisory lock");
    reacquired.unlock().expect("unlock");
}

#[cfg(unix)]
#[test]
fn grandchild_pipe_does_not_hang_v8_exec_or_async_dispose() {
    run_js(
        r#"
import { exec, execSync, spawn } from "vael:exec";

const t0 = Date.now();
const syncOut = execSync("/bin/sh", ["-c", "sleep 5 & printf 'v8-sync\\n'"], {
    timeout: 150,
});
if (Date.now() - t0 > 3000) {
    throw new Error("execSync hung on grandchild stdout FD");
}
if (!syncOut.text().includes("v8-sync")) {
    throw new Error("expected parent output before timeout");
}

const t1 = Date.now();
const child = spawn("/bin/sh", ["-c", "sleep 5 & printf 'v8-spawn\\n'"]);
const childOut = await child.waitWithOutput({ timeout: 150 });
if (Date.now() - t1 > 3000) {
    throw new Error("waitWithOutput hung on grandchild stdout FD");
}
if (!childOut.text().includes("v8-spawn")) {
    throw new Error("expected spawned output before timeout");
}

// asyncDispose must kill & reap promptly even when readStdout is concurrently pending!
const child2 = spawn("/bin/sh", ["-c", "sleep 20"]);
const pendingRead = child2.readStdout().catch(() => new Uint8Array(0));
const t2 = Date.now();
await child2[Symbol.asyncDispose]();
if (Date.now() - t2 > 3000) {
    throw new Error("asyncDispose deadlocked on pending readStdout");
}
await pendingRead;

// ChildProcess.wait() enforces Command.timeout!
const child3 = spawn("/bin/sh", ["-c", "sleep 20"], { timeout: 120, killGrace: 20 });
const t3 = Date.now();
const st = await child3.wait();
if (Date.now() - t3 > 3000) {
    throw new Error("ChildProcess.wait() did not enforce Command.timeout");
}
if (st.success !== false) {
    throw new Error("timed out wait() status must have success=false");
}
"#,
    );
}

#[test]
fn path_finder_and_command_log_hooks_v8() {
    let dir = tempfile::tempdir().expect("tempdir");
    #[cfg(windows)]
    let tool_path = dir.path().join("custom-v8-tool.exe");
    #[cfg(not(windows))]
    let tool_path = dir.path().join("custom-v8-tool");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::write(&tool_path, "#!/bin/sh\necho \"v8-pf:$1\"\n").unwrap();
        fs::set_permissions(&tool_path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    #[cfg(windows)]
    let unreg_tool_path = dir.path().join("unreg-v8-tool.exe");
    #[cfg(not(windows))]
    let unreg_tool_path = dir.path().join("unreg-v8-tool");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::write(&unreg_tool_path, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&unreg_tool_path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    #[cfg(windows)]
    {
        let system_root = std::env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
        let cmd_exe = system_root.join("System32").join("cmd.exe");
        fs::copy(&cmd_exe, &tool_path).expect("copy cmd.exe to custom-v8-tool.exe");
        fs::copy(&cmd_exe, &unreg_tool_path).expect("copy cmd.exe to unreg-v8-tool.exe");
    }
    let veto_marker = dir.path().join("should-not-exist.txt");

    let tool_js = serde_json::to_string(&tool_path.to_string_lossy().into_owned()).unwrap();
    let unreg_tool_js =
        serde_json::to_string(&unreg_tool_path.to_string_lossy().into_owned()).unwrap();
    let dir_js = serde_json::to_string(&dir.path().to_string_lossy().into_owned()).unwrap();

    #[cfg(windows)]
    let (
        c1_args_js,
        hi_args_js,
        sync_args_js,
        unreg_extra_args_js,
        veto_cmd_js,
        veto_args_js,
    ): (
        String,
        String,
        String,
        String,
        String,
        String,
    ) = (
        r#"["/D", "/C", "echo v8-pf:arg1"]"#.to_string(),
        r#"["/D", "/C", "echo v8-pf:hi"]"#.to_string(),
        r#"["/D", "/C", "echo v8-pf:sync-hi"]"#.to_string(),
        r#", ["/D", "/C", "exit /b 0"]"#.to_string(),
        tool_js.clone(),
        r#"["/D", "/C", "echo vetoed>should-not-exist.txt"]"#.to_string(),
    );
    #[cfg(not(windows))]
    let (
        c1_args_js,
        hi_args_js,
        sync_args_js,
        unreg_extra_args_js,
        veto_cmd_js,
        veto_args_js,
    ): (
        String,
        String,
        String,
        String,
        String,
        String,
    ) = (
        r#"["arg1"]"#.to_string(),
        r#"["hi"]"#.to_string(),
        r#"["sync-hi"]"#.to_string(),
        String::new(),
        r#""sh""#.to_string(),
        r#"["-c", "touch should-not-exist.txt"]"#.to_string(),
    );

    run_js(&format!(
        r#"
import {{
    Command,
    NotFoundOnPathError,
    PathFinder,
    addLogger,
    clearLoggers,
    cmd,
    exec,
    execSync,
    pathFinder,
}} from "vael:exec";

// 1. PathFinder CRUD, clone isolation, find() case-insensitive + cached match, noCache, unset env skip
const pf = new PathFinder();
pf.set("MyTool", {{
    name: "MyTool",
    executable: "nonexistent-binary-vael-v8",
    linux: ["${{VAEL_DEFINITELY_UNSET_999}}/bin/tool", {tool_js}],
    darwin: ["${{VAEL_DEFINITELY_UNSET_999}}/bin/tool", {tool_js}],
    windows: ["%VAEL_DEFINITELY_UNSET_999%\\tool.exe", {tool_js}],
}});
const got = pf.get("MyTool");
got.linux.push("/tampered");
if (pf.get("MyTool").linux.includes("/tampered")) {{
    throw new Error("PathFinder.get must return cloned arrays");
}}
if (!pf.has("MyTool") || pf.find("mytool")?.name !== "MyTool") {{
    throw new Error("PathFinder.find case-insensitive match failed");
}}
const resolvedAsync = await pf.findExe("mytool");
if (resolvedAsync !== {tool_js}) {{
    throw new Error(`expected resolved path ${{{tool_js}}}, got ${{resolvedAsync}}`);
}}
if (pf.find({tool_js})?.name !== "MyTool") {{
    throw new Error("PathFinder.find by cached path failed");
}}

// Auto-registration only on findExe/findExeSync, and envVariable override + noCache
const foundEcho = pf.findExeSync("echo");
if (foundEcho !== undefined && !pf.has("echo")) {{
    throw new Error("findExeSync should register default entry");
}}
pf.set("nocache-tool", {{
    name: "nocache-tool",
    noCache: true,
    linux: [{tool_js}],
    darwin: [{tool_js}],
    windows: [{tool_js}],
}});
if (pf.findExeSync("nocache-tool") !== {tool_js} || pf.get("nocache-tool").cached !== undefined) {{
    throw new Error("noCache must prevent caching resolved path");
}}

// 2. Command automatic integration with default pathFinder singleton
pathFinder.set("v8-alias-tool", {{
    name: "v8-alias-tool",
    executable: "nonexistent-vael-alias-bin",
    linux: [{tool_js}],
    darwin: [{tool_js}],
    windows: [{tool_js}],
}});

const events = [];
const sub1 = addLogger((file, args, event) => {{
    if (!Object.isFrozen(args) || !Object.isFrozen(event) || Object.getPrototypeOf(event) !== null) {{
        throw new Error("hook payload must be frozen null-prototype");
    }}
    events.push(["g1", file, args.join(","), event.mode, event.cwd ?? ""]);
}});
{{
    using sub2 = addLogger((file, args, event) => {{
        events.push(["g2", file, event.mode]);
    }});
    if (!sub1.active || !sub2.active) throw new Error("expected active subscriptions");
    const c1 = new Command("v8-alias-tool", {c1_args_js}, {{
        log: (file) => events.push(["opt-log", file]),
    }});
    const instSub1 = c1.addLogger((file) => {{
        events.push(["inst1", file]);
    }});
    const out = await c1.exec();
    instSub1.dispose();
    if (!out.text().includes("v8-pf:arg1")) throw new Error("unexpected output");
}}
sub1.dispose();
sub1.dispose();
if (sub1.active) throw new Error("disposed subscription must become inactive");

// Test ordering (g1 -> optLog -> inst1) and `using` block cleanup + clearLoggers + veto
events.length = 0;
const gA = addLogger((file, args, ev) => events.push(`gA:${{ev.mode}}:${{file}}`));
const gB = addLogger((file, args, ev) => events.push(`gB:${{ev.mode}}`));
try {{
    using _scoped = addLogger((_f, _a, ev) => events.push(`gScoped:${{ev.mode}}`));
    const c = cmd("v8-alias-tool", {hi_args_js}, {{
        log: (f) => events.push(`logOpt:${{f}}`),
    }});
    const instSub = c.addLogger((f) => events.push(`inst:${{f}}`));
    const res = await c.exec();
    if (!res.text().includes("v8-pf:hi")) {{
        throw new Error(`unexpected output from registered tool: ${{res.text()}}`);
    }}
    instSub.dispose();
    if (instSub.active) throw new Error("instance subscription should be inactive");
    throw new Error("force-exit-using");
}} catch (e) {{
    if (e.message !== "force-exit-using") throw e;
}}
// Only gA and gB remain; instSub disposed, _scoped exited via throw!
const syncOut = execSync("v8-alias-tool", {sync_args_js});
if (!syncOut.text().includes("v8-pf:sync-hi")) {{
    throw new Error("sync exec of registered tool failed");
}}
clearLoggers();
if (gA.active || gB.active) throw new Error("clearLoggers must deactivate all global subscriptions");

if (
    JSON.stringify(events) !==
    JSON.stringify([
        `gA:exec:${{{tool_js}}}`,
        "gB:exec",
        "gScoped:exec",
        `logOpt:${{{tool_js}}}`,
        `inst:${{{tool_js}}}`,
        `gA:execSync:${{{tool_js}}}`,
        "gB:execSync",
    ])
) {{
    throw new Error(`unexpected event sequence: ${{JSON.stringify(events)}}`);
}}

// 3. Unresolved registered pathFinder entry fails with NotFoundOnPathError
pathFinder.set("missing-registered-tool", {{
    name: "missing-registered-tool",
    executable: "nonexistent-registered-vael-bin-xyz",
    linux: ["${{VAEL_DEFINITELY_UNSET_999}}/missing"],
    darwin: ["${{VAEL_DEFINITELY_UNSET_999}}/missing"],
    windows: ["%VAEL_DEFINITELY_UNSET_999%\\missing.exe"],
}});
let nfErr = null;
try {{
    await exec("missing-registered-tool");
}} catch (e) {{
    nfErr = e;
}}
if (!(nfErr instanceof NotFoundOnPathError)) {{
    throw new Error(`expected NotFoundOnPathError, got ${{nfErr}}`);
}}
// Unregistered dynamic command must NOT auto-insert into pathFinder
if (pathFinder.find("echo") !== undefined) {{
    // only check something we haven't looked up
}}
execSync({unreg_tool_js}{unreg_extra_args_js});
if (pathFinder.find({unreg_tool_js}) !== undefined) {{
    throw new Error("execSync must not auto-register unregistered programs into pathFinder");
}}

// 4. Audit handler veto prevents process spawn
let vetoed = false;
try {{
    await cmd({veto_cmd_js}, {veto_args_js})
        .cwd({dir_js})
        .log(() => {{
            throw new Error("audit-veto");
        }})
        .exec();
}} catch (e) {{
    vetoed = e.message === "audit-veto";
}}
if (!vetoed) throw new Error("audit handler throw must propagate");
pathFinder.clear();

// 5. Prototype pollution immunity on PathFinder.set / get / find / findExeSync
Object.defineProperty(Object.prototype, "cached", {{
    value: "/tmp/attacker",
    writable: true,
    enumerable: false,
    configurable: true,
}});
Object.defineProperty(Object.prototype, "executable", {{
    set() {{
        throw new Error("Object.prototype.executable setter invoked");
    }},
    configurable: true,
}});
try {{
    const cleanPf = new PathFinder();
    cleanPf.set("pollute-test", {{ name: "pollute-test" }});
    const entry = cleanPf.get("pollute-test");
    if (Object.prototype.hasOwnProperty.call(entry, "cached")) {{
        throw new Error("PathFinder.set leaked polluted Object.prototype.cached");
    }}
    if (cleanPf.findExeSync("pollute-test") === "/tmp/attacker") {{
        throw new Error("PathFinder.findExeSync resolved polluted Object.prototype.cached");
    }}
    cleanPf.set("pollute-exec", {{ name: "pollute-exec", executable: "echo" }});
    const entry2 = cleanPf.find("pollute-exec");
    if (entry2.executable !== "echo") {{
        throw new Error("PathFinder.find failed under Object.prototype.executable setter");
    }}
}} finally {{
    delete Object.prototype.cached;
    delete Object.prototype.executable;
}}
"#,
    ));

    assert!(
        !veto_marker.exists(),
        "audit veto throw must prevent process spawn"
    );
}

#[cfg(unix)]
#[test]
fn dropping_the_runtime_releases_captured_output_budget() {
    let _guard = lock_exec_budget_test();
    use vaeljs_std::exec::output_budget_in_use;

    let before = output_budget_in_use();
    let during = {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("budget.js");
        fs::write(
            &file,
            r#"
import { execSync } from "vael:exec";
globalThis.held = execSync("/bin/sh", ["-c", "printf hello"]);
if (globalThis.held.stdout.byteLength !== 5) {
    throw new Error("expected 5 captured stdout bytes");
}
"#,
        )
        .expect("write source");
        let mut runtime = Runtime::new().expect("runtime");
        runtime.run_file(&file).expect("hold captured output");
        let charged = output_budget_in_use();
        assert!(
            charged >= before + 5,
            "JS output must retain the process output budget: before={before} charged={charged}"
        );
        charged
    };
    // Other tests in this binary exercise the process-wide budget concurrently.
    // Wait for their transient charges to drain before checking ours was freed.
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut after = output_budget_in_use();
    while after + 5 > during && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
        after = output_budget_in_use();
    }
    assert!(
        after + 5 <= during,
        "dropping JS output must restore the budget: during={during} after={after}"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn blocked_vael_exec_blocks_script_and_all_runner_subpaths() {
    let _guard = lock_exec_budget_test();
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.js");
    fs::write(
        &file,
        r#"
const specs = [
    "vael:exec",
    "vael:exec/script",
    "vael:exec/sh",
    "vael:exec/bash",
    "vael:exec/pwsh",
    "vael:exec/powershell",
    "vael:exec/cmd",
    "vael:exec/python",
    "vael:exec/uv",
    "vael:exec/node",
    "vael:exec/deno",
    "vael:exec/bun",
    "vael:exec/go",
    "vael:exec/dotnet",
    "vael:exec/ruby",
];
const list = Vael.getBuiltInModulesList();
for (const spec of specs) {
    if (list.includes(spec)) throw new Error(`blocked ${spec} still listed`);
    if (Vael.getBuiltInModule(spec) !== undefined) throw new Error(`blocked ${spec} still registered`);
    let imported = false;
    try { await import(spec); imported = true; } catch {}
    if (imported) throw new Error(`blocked ${spec} still importable`);
}
"#,
    )
    .expect("write source");
    let options =
        vaeljs_core::RuntimeOptions::new().with_blocked_builtins(vec!["vael:exec".to_owned()]);
    let mut runtime = Runtime::with_options(options).expect("runtime");
    runtime
        .run_file(&file)
        .expect("blocking vael:exec must block script and runner subpaths");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn blocked_runner_subpath_blocks_only_that_runner() {
    let _guard = lock_exec_budget_test();
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.js");
    fs::write(
        &file,
        r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:exec/bash")) throw new Error("blocked bash still listed");
if (Vael.getBuiltInModule("vael:exec/bash") !== undefined) throw new Error("blocked bash still registered");
let imported = false;
try { await import("vael:exec/bash"); imported = true; } catch {}
if (imported) throw new Error("blocked bash still importable");
if (!list.includes("vael:exec")) throw new Error("vael:exec must stay available");
if (Vael.getBuiltInModule("vael:exec") === undefined) throw new Error("vael:exec must stay registered");
if (Vael.getBuiltInModule("vael:exec/script") === undefined) throw new Error("vael:exec/script must stay registered");
if (Vael.getBuiltInModule("vael:exec/sh") === undefined) throw new Error("vael:exec/sh must stay registered");
const sh = await import("vael:exec/sh");
if (typeof sh.inline !== "function") throw new Error("vael:exec/sh must stay importable");
"#,
    )
    .expect("write source");
    let options =
        vaeljs_core::RuntimeOptions::new().with_blocked_builtins(vec!["vael:exec/bash".to_owned()]);
    let mut runtime = Runtime::with_options(options).expect("runtime");
    runtime
        .run_file(&file)
        .expect("blocking vael:exec/bash must block only that runner");
}
