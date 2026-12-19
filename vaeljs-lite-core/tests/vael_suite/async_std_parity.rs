//! Integration tests covering Phase 1 `vaeljs-std` async parity (`vael:fetch`,
//! `vael:archive`, `vael:crypto`, `vael:exec`), `AbortSignal` cancellation,
//! `Runtime::drop` mid-flight cleanup, and `virtual-fs` confinement.

#[cfg(feature = "vael-crypto")]
#[test]
fn crypto_async_helpers_promise_all_and_pending_job_budget() {
    use vaeljs_lite_core::Runtime;

    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "crypto-async.js",
            r#"
import {
    hashAsync,
    hmacAsync,
    pbkdf2Async,
    bcryptHashAsync,
    bcryptVerifyAsync,
    shamirSplitAsync,
    shamirCombineAsync,
    pbkdf2,
    randomBytes,
} from "vael:crypto";

function encodeAscii(str) {
    const out = new Uint8Array(str.length);
    for (let i = 0; i < str.length; i += 1) out[i] = str.charCodeAt(i);
    return out;
}

const payload = encodeAscii("vael-lite-async-crypto");
const key = new Uint8Array(32).fill(0x42);
const salt = new Uint8Array(16).fill(0x11);

const [digest, tag, derived, hashed, shares] = await Promise.all([
    hashAsync("sha256", payload),
    hmacAsync("sha256", key, payload),
    pbkdf2Async("sha256", "pw", salt, 1000, 32),
    bcryptHashAsync("secret", 4),
    shamirSplitAsync(new Uint8Array([1, 2, 3, 4, 5]), 2, 3),
]);

if (!(digest instanceof Uint8Array) || digest.byteLength !== 32) throw new Error("hashAsync len");
if (!(tag instanceof Uint8Array) || tag.byteLength !== 32) throw new Error("hmacAsync len");
const syncDerived = pbkdf2("sha256", "pw", salt, 1000, 32);
if (derived.join(",") !== syncDerived.join(",")) {
    throw new Error("pbkdf2Async mismatch");
}
const verified = await bcryptVerifyAsync("secret", hashed);
if (verified !== true) throw new Error("bcryptVerifyAsync mismatch");
const wrongVerified = await bcryptVerifyAsync("wrong", hashed);
if (wrongVerified !== false) throw new Error("bcryptVerifyAsync negative");
if (!Array.isArray(shares) || shares.length !== 3) throw new Error("shamirSplitAsync count");
const recovered = await shamirCombineAsync([shares[0], shares[2]]);
if (recovered.join(",") !== "1,2,3,4,5") throw new Error("shamirCombineAsync mismatch");

// Exceed MAX_PENDING_ASYNC_JOBS (64) synchronously in one turn -> VAEL_CRYPTO_BUSY.
const pending = [];
let busyCode = null;
for (let i = 0; i < 80; i += 1) {
    const p = pbkdf2Async("sha256", "pw", randomBytes(16), 200000, 32);
    pending.push(p.catch((err) => {
        if (busyCode === null && err && err.code) busyCode = err.code;
        return null;
    }));
}
await Promise.all(pending);
if (busyCode !== "VAEL_CRYPTO_BUSY") {
    throw new Error(`expected VAEL_CRYPTO_BUSY when exceeding 64 jobs, got ${busyCode}`);
}
"#,
        )
        .expect("crypto async parity");
}

#[cfg(feature = "vael-archive")]
#[test]
fn archive_async_create_list_read_entry_and_extract() {
    use std::fs;
    use tempfile::tempdir;
    use vaeljs_lite_core::Runtime;

    let dir = tempdir().expect("tempdir");
    let src_dir = dir.path().join("src");
    let out_dir = dir.path().join("out");
    let archive_path = dir.path().join("bundle.tar.gz");
    fs::create_dir_all(&src_dir).expect("src_dir");
    fs::write(src_dir.join("hello.txt"), b"hello-async-archive").expect("write hello");
    fs::write(src_dir.join("data.bin"), b"\x00\x01\x02\x03").expect("write data");

    let src_js = serde_json::to_string(src_dir.to_str().expect("utf8")).unwrap();
    let out_js = serde_json::to_string(out_dir.to_str().expect("utf8")).unwrap();
    let arch_js = serde_json::to_string(archive_path.to_str().expect("utf8")).unwrap();

    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "archive-async.js",
            &format!(
                r#"
import {{ create, list, readEntry, extract, ArchiveError }} from "vael:archive";

function decodeAscii(bytes) {{
    let out = "";
    for (let i = 0; i < bytes.length; i += 1) out += String.fromCharCode(bytes[i]);
    return out;
}}

await create({arch_js}, [{src_js}]);
const entries = await list({arch_js});
const helloEntry = entries.find((e) => e.path.endsWith("hello.txt"));
if (!helloEntry) {{
    throw new Error(`hello.txt missing from entries: ${{JSON.stringify(entries)}}`);
}}
const [entries2, helloBytes] = await Promise.all([
    list({arch_js}),
    readEntry({arch_js}, helloEntry.path),
]);
if (!Array.isArray(entries2) || entries2.length < 2) {{
    throw new Error(`unexpected entries: ${{JSON.stringify(entries2)}}`);
}}
const decoded = decodeAscii(helloBytes);
if (decoded !== "hello-async-archive") {{
    throw new Error(`readEntry mismatch: ${{decoded}}`);
}}
await extract({arch_js}, {out_js});

let missingErr = null;
try {{
    await readEntry({arch_js}, "does-not-exist.txt");
}} catch (err) {{
    missingErr = err;
}}
if (!(missingErr instanceof ArchiveError)) {{
    throw new Error(`expected ArchiveError, got ${{missingErr}}`);
}}
"#,
            ),
        )
        .expect("archive async parity");

    let mut extracted_hello = out_dir.join("src").join("hello.txt");
    if !extracted_hello.exists() {
        extracted_hello = out_dir.join("hello.txt");
    }
    assert_eq!(
        fs::read(&extracted_hello).expect("extracted hello"),
        b"hello-async-archive"
    );
    let mut extracted_data = out_dir.join("src").join("data.bin");
    if !extracted_data.exists() {
        extracted_data = out_dir.join("data.bin");
    }
    assert_eq!(
        fs::read(&extracted_data).expect("extracted data"),
        b"\x00\x01\x02\x03"
    );
}

#[cfg(feature = "vael-exec")]
#[test]
fn exec_async_commands_spawn_child_process_lock_file_and_runtime_drop() {
    let _guard = crate::exec::lock_exec_budget_test();
    use std::fs;
    use tempfile::tempdir;
    use vaeljs_lite_core::Runtime;

    let dir = tempdir().expect("tempdir");
    let lock_path = dir.path().join("async.lock");
    let pid_file = dir.path().join("spawned.pid");
    let bin_dir = dir.path().join("bin");
    fs::create_dir_all(&bin_dir).expect("bin dir");

    #[cfg(windows)]
    let helper_bin = bin_dir.join("vael-test-helper.exe");
    #[cfg(not(windows))]
    let helper_bin = bin_dir.join("vael-test-helper");
    #[cfg(windows)]
    {
        let system_root = std::env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
        let cmd_exe = system_root.join("System32").join("cmd.exe");
        fs::copy(&cmd_exe, &helper_bin).expect("copy cmd.exe to vael-test-helper.exe");
    }
    #[cfg(not(windows))]
    {
        fs::write(&helper_bin, "#!/bin/sh\necho helper-ok\n").expect("write helper");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mut perms = fs::metadata(&helper_bin).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&helper_bin, perms).unwrap();
        }
    }

    #[cfg(windows)]
    let json_helper = bin_dir.join("vael-json-helper.cmd");
    #[cfg(windows)]
    fs::write(&json_helper, "@echo {\"k\":7}\r\n").expect("write json helper");
    #[cfg(windows)]
    let pipe_helper = bin_dir.join("vael-pipe-helper.cmd");
    #[cfg(windows)]
    fs::write(
        &pipe_helper,
        "@echo off\r\nset /p line=\r\necho out:%line%\r\necho err:%line%>&2\r\n",
    )
    .expect("write pipe helper");

    let lock_js = serde_json::to_string(lock_path.to_str().unwrap()).unwrap();
    let bin_dir_js = serde_json::to_string(bin_dir.to_str().unwrap()).unwrap();

    #[cfg(windows)]
    let (
        shell_js,
        exec_args_js,
        run_args_js,
        text_args_js,
        lines_args_js,
        json_cmd_js,
        json_args_js,
        pipe_cmd_js,
        pipe_args_js,
        sleeper_cmd_js,
        sleeper_args_js,
        kill_call,
        expected_suffix_js,
    ) = (
        serde_json::to_string("cmd").unwrap(),
        serde_json::to_string(&["/C", "echo async-exec"]).unwrap(),
        serde_json::to_string(&["/C", "exit /b 0"]).unwrap(),
        serde_json::to_string(&["/C", "echo hello-text"]).unwrap(),
        serde_json::to_string(&["/C", "echo a& echo b"]).unwrap(),
        serde_json::to_string("cmd").unwrap(),
        serde_json::to_string(&["/D", "/C", ".\\vael-json-helper.cmd"]).unwrap(),
        serde_json::to_string("cmd").unwrap(),
        serde_json::to_string(&["/D", "/C", ".\\vael-pipe-helper.cmd"]).unwrap(),
        serde_json::to_string("ping").unwrap(),
        serde_json::to_string(&["-n", "31", "127.0.0.1"]).unwrap(),
        "sleeper.kill();",
        serde_json::to_string("vael-test-helper.exe").unwrap(),
    );

    #[cfg(not(windows))]
    let (
        shell_js,
        exec_args_js,
        run_args_js,
        text_args_js,
        lines_args_js,
        json_cmd_js,
        json_args_js,
        pipe_cmd_js,
        pipe_args_js,
        sleeper_cmd_js,
        sleeper_args_js,
        kill_call,
        expected_suffix_js,
    ) = (
        serde_json::to_string("sh").unwrap(),
        serde_json::to_string(&["-c", "printf 'async-exec'"]).unwrap(),
        serde_json::to_string(&["-c", "exit 0"]).unwrap(),
        serde_json::to_string(&["-c", "printf 'hello-text'"]).unwrap(),
        serde_json::to_string(&["-c", "printf 'a\\nb\\n'"]).unwrap(),
        serde_json::to_string("sh").unwrap(),
        serde_json::to_string(&["-c", "printf '{\"k\":7}'"]).unwrap(),
        serde_json::to_string("sh").unwrap(),
        serde_json::to_string(&[
            "-c",
            "read line; echo \"out:$line\"; echo \"err:$line\" >&2",
        ])
        .unwrap(),
        serde_json::to_string("sh").unwrap(),
        serde_json::to_string(&["-c", "sleep 30"]).unwrap(),
        "sleeper.kill(\"SIGTERM\");",
        serde_json::to_string("vael-test-helper").unwrap(),
    );

    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "exec-async.js",
            &format!(
                r#"
import {{
    ChildProcess,
    cmd,
    exec,
    run,
    spawn,
    which,
    whichAll,
    lockFile,
    PathFinder,
}} from "vael:exec";

const [out, status, foundOne, foundAll, textOut, linesOut, jsonOut] = await Promise.all([
    exec({shell_js}, {exec_args_js}),
    run({shell_js}, {run_args_js}),
    which("vael-test-helper", {{ prependPath: {bin_dir_js} }}),
    whichAll("vael-test-helper", {{ prependPath: {bin_dir_js} }}),
    cmd({shell_js}, {text_args_js}).text(),
    cmd({shell_js}, {lines_args_js}).lines(),
    cmd({json_cmd_js}, {json_args_js}).cwd({bin_dir_js}).json(),
]);
if (out.text().trim() !== "async-exec" || !out.success) throw new Error("exec() mismatch");
if (!status.success || status.code !== 0) throw new Error("run() mismatch");
if (!foundOne || !foundOne.toLowerCase().endsWith({expected_suffix_js})) {{
    throw new Error(`which() mismatch: ${{foundOne}}`);
}}
if (!Array.isArray(foundAll) || foundAll.length < 1) throw new Error("whichAll() mismatch");
if (textOut.trim() !== "hello-text") throw new Error("cmd().text() mismatch");
if (linesOut.join(",") !== "a,b") throw new Error("cmd().lines() mismatch");
if (jsonOut.k !== 7) throw new Error("cmd().json() mismatch");

const pf = new PathFinder();
pf.set({shell_js}, {{ name: {shell_js}, executable: {shell_js} }});
const foundShell = await pf.findExe({shell_js});
if (typeof foundShell !== "string" || foundShell.length === 0) throw new Error("PathFinder.findExe");

{{
    await using lock = await lockFile({lock_js}, {{ create: true, mode: "exclusive" }});
    if (!lock.locked || lock.mode !== "exclusive") throw new Error("lockFile state");
}}

// Spawn ChildProcess with piped stdio and verify read/write/waitWithOutput/kill/[Symbol.asyncDispose].
const child = spawn({pipe_cmd_js}, {pipe_args_js}, {{
    cwd: {bin_dir_js},
    stdin: "piped",
    stdout: "piped",
    stderr: "piped",
}});
if (!(child instanceof ChildProcess) || typeof child.pid !== "number" || child.pid <= 0) {{
    throw new Error("spawn did not return ChildProcess");
}}
if (child.tryWait() !== null) throw new Error("running child tryWait should be null");
await child.writeStdin("ping\n");
child.closeStdin();
function decodeAscii(bytes) {{
    let out = "";
    for (let i = 0; i < bytes.length; i += 1) out += String.fromCharCode(bytes[i]);
    return out;
}}
const chunkOut = decodeAscii(await child.readStdout(64));
const chunkErr = decodeAscii(await child.readStderr(64));
if (!chunkOut.includes("out:ping") || !chunkErr.includes("err:ping")) {{
    throw new Error(`pipe read mismatch: ${{chunkOut}} / ${{chunkErr}}`);
}}
const finalStatus = await child.wait();
if (!finalStatus.success || finalStatus.code !== 0) throw new Error("child.wait() failed");
await child[Symbol.asyncDispose]();

// Spawned child waitWithOutput & kill + await using cleanup
{{
    await using sleeper = spawn({sleeper_cmd_js}, {sleeper_args_js}, {{ stdout: "piped", stderr: "piped" }});
    {kill_call}
    const killedOut = await sleeper.output();
    if (killedOut.success) throw new Error("killed sleeper should not succeed");
}}
"#,
            ),
        )
        .expect("exec async parity");

    // Verify Runtime::drop kills and reaps any undisposed live ChildProcess.
    #[cfg(windows)]
    let (drop_cmd_js, drop_args_js) = (
        serde_json::to_string("ping").unwrap(),
        serde_json::to_string(&["-n", "60", "127.0.0.1"]).unwrap(),
    );
    #[cfg(not(windows))]
    let (drop_cmd_js, drop_args_js) = (
        serde_json::to_string("sleep").unwrap(),
        serde_json::to_string(&["60"]).unwrap(),
    );
    let pid_file_js = serde_json::to_string(pid_file.to_str().unwrap()).unwrap();
    {
        let mut drop_rt = Runtime::new().expect("drop runtime");
        drop_rt
            .run_source(
                "exec-drop.js",
                &format!(
                    r#"
import {{ spawn }} from "vael:exec";
import {{ writeTextFileSync as writeTextFile }} from "vael:fs";
const c = spawn({drop_cmd_js}, {drop_args_js}, {{ stdout: "null", stderr: "null" }});
if (!Number.isInteger(c.pid) || c.pid <= 0) {{
    throw new Error(`invalid child pid: ${{c.pid}}`);
}}
writeTextFile({pid_file_js}, String(c.pid));
globalThis.__keptChild = c;
"#,
                ),
            )
            .expect("spawn kept child");
    }
    let pid_text = fs::read_to_string(&pid_file).expect("pid file");
    let pid_num: i32 = pid_text.trim().parse().expect("pid int");
    // Give the kernel a brief moment if needed, though ChildInner::dispose_blocking waits synchronously.
    #[cfg(target_os = "linux")]
    assert!(
        !std::path::Path::new(&format!("/proc/{pid_num}")).exists()
            || fs::read_to_string(format!("/proc/{pid_num}/stat"))
                .map(|s| s.contains(" Z "))
                .unwrap_or(true),
        "spawned child {pid_num} was not killed & reaped on Runtime::drop"
    );
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        let alive = std::process::Command::new("kill")
            .args(["-0", &pid_num.to_string()])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        assert!(
            !alive,
            "spawned child {pid_num} was not killed & reaped on Runtime::drop"
        );
    }
    #[cfg(windows)]
    {
        let out = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid_num}"), "/NH"])
            .output()
            .expect("tasklist");
        let listing = String::from_utf8_lossy(&out.stdout);
        assert!(
            !listing.contains(&pid_num.to_string()),
            "spawned child {pid_num} was not killed & reaped on Runtime::drop: {listing}"
        );
    }
}

#[cfg(all(feature = "vael-fetch", feature = "vael-test", feature = "timers"))]
#[test]
fn fetch_async_promise_all_progress_abort_signal_and_runtime_drop() {
    use std::fs;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};
    use tempfile::tempdir;
    use vaeljs_lite_core::Runtime;

    let dir = tempdir().expect("tempdir");
    let dl1 = dir.path().join("dl1.bin");
    let dl2 = dir.path().join("dl2.bin");
    let dl_abort = dir.path().join("dl-abort.bin");

    // Server answering fast requests + holding stalled connections until test teardown.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let srv_thread = thread::spawn(move || {
        listener.set_nonblocking(true).ok();
        let mut held = Vec::new();
        while stop_rx.try_recv().is_err() {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    // Read request headers up to the header terminator. Bounded
                    // and short-timeout so a client that never finishes headers
                    // cannot stall the mock, and so Windows does not RST a
                    // half-read request while the response is still being written.
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                    let mut buf = [0u8; 1024];
                    let mut filled = 0usize;
                    let deadline = Instant::now() + Duration::from_millis(400);
                    loop {
                        if filled >= 4 && buf[..filled].windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                        if filled == buf.len() || Instant::now() >= deadline {
                            break;
                        }
                        match stream.read(&mut buf[filled..]) {
                            Ok(0) => break,
                            Ok(n) => filled += n,
                            Err(error)
                                if error.kind() == std::io::ErrorKind::WouldBlock
                                    || error.kind() == std::io::ErrorKind::TimedOut
                                    || error.kind() == std::io::ErrorKind::Interrupted =>
                            {
                                if Instant::now() >= deadline {
                                    break;
                                }
                                thread::sleep(Duration::from_millis(5));
                            }
                            Err(_) => break,
                        }
                    }
                    let req = String::from_utf8_lossy(&buf[..filled]);
                    if req.contains("/stall") {
                        // Send headers without a full body so download/fetch stays mid-flight.
                        let _ = stream.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 10000\r\nConnection: close\r\n\r\nhi",
                        );
                        let _ = stream.flush();
                        held.push(stream);
                    } else {
                        let body = b"async-fetch-payload";
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.write_all(body);
                        let _ = stream.flush();
                        // Half-close the write side before drop so Windows does not
                        // emit a TCP RST while the client is still reading or pooling.
                        let _ = stream.shutdown(std::net::Shutdown::Write);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    let ok_url = serde_json::to_string(&format!("http://{addr}/ok")).unwrap();
    let stall_url = serde_json::to_string(&format!("http://{addr}/stall")).unwrap();
    let dl1_js = serde_json::to_string(dl1.to_str().unwrap()).unwrap();
    let dl2_js = serde_json::to_string(dl2.to_str().unwrap()).unwrap();
    let dl_abort_js = serde_json::to_string(dl_abort.to_str().unwrap()).unwrap();

    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "fetch-async.js",
            &format!(
                r#"
import {{ fetch, download, FetchError }} from "vael:fetch";
import {{ CancellationSignal, sleep }} from "vael:concurrency";

function makeSignal(preAborted = false) {{
    const listeners = [];
    const sig = {{
        aborted: preAborted,
        addEventListener(type, cb) {{
            if (type === "abort") listeners.push(cb);
        }},
    }};
    return {{
        signal: sig,
        abort() {{
            if (!sig.aborted) {{
                sig.aborted = true;
                for (const cb of listeners) cb();
            }}
        }},
    }};
}}

let progressCount = 0;
const [r1, d1, d2] = await Promise.all([
    fetch({ok_url}, {{ allowPrivateIps: true }}),
    download({ok_url}, {dl1_js}, {{
        allowPrivateIps: true,
        onProgress(progress) {{
            progressCount += 1;
            if (typeof progress.bytesWritten !== "number" || progress.totalBytes !== 19) {{
                throw new Error(`unexpected progress: ${{progress.bytesWritten}} / ${{progress.totalBytes}}`);
            }}
        }},
    }}),
    download({ok_url}, {dl2_js}, {{ allowPrivateIps: true }}),
]);
if (r1.text() !== "async-fetch-payload") throw new Error("fetch() body mismatch");
if (d1.bytesWritten !== 19 || d2.bytesWritten !== 19 || progressCount < 1) {{
    throw new Error("download() mismatch");
}}

// Pre-aborted signal rejects immediately with VAEL_FETCH_ABORTED.
const pre = makeSignal(true);
let preErr = null;
try {{
    await fetch({ok_url}, {{ allowPrivateIps: true, signal: pre.signal }});
}} catch (err) {{
    preErr = err;
}}
if (!(preErr instanceof FetchError) || preErr.code !== "VAEL_FETCH_ABORTED") {{
    throw new Error(`expected VAEL_FETCH_ABORTED, got ${{preErr && preErr.code}}`);
}}

// Mid-flight signal abort cancels stalled download promptly.
const mid = makeSignal(false);
const dlPromise = download({stall_url}, {dl_abort_js}, {{
    allowPrivateIps: true,
    timeoutMs: 60000,
    signal: mid.signal,
}});
await sleep(25);
mid.abort();
let midErr = null;
try {{
    await dlPromise;
}} catch (err) {{
    midErr = err;
}}
if (!(midErr instanceof FetchError) || midErr.code !== "VAEL_FETCH_ABORTED") {{
    throw new Error(`expected mid-flight VAEL_FETCH_ABORTED, got ${{midErr && midErr.code}}`);
}}
"#,
            ),
        )
        .expect("fetch async parity");

    assert_eq!(fs::read(&dl1).unwrap(), b"async-fetch-payload");
    assert_eq!(fs::read(&dl2).unwrap(), b"async-fetch-payload");
    assert!(!dl_abort.exists());

    // Runtime::drop mid-flight on a stalled fetch must return promptly without waiting for 60s.
    let started = Instant::now();
    {
        let mut drop_rt = Runtime::new().expect("drop runtime");
        drop_rt
            .run_source(
                "fetch-drop.js",
                &format!(
                    r#"
import {{ fetch }} from "vael:fetch";
import test from "vael:test";
test("stalled fetch left running", () => {{
    fetch({stall_url}, {{ allowPrivateIps: true, timeoutMs: 60000 }}).catch(() => {{}});
}});
"#,
                ),
            )
            .expect("run_source");
        let report = drop_rt.run_tests().expect("run_tests");
        assert_eq!(report.unsettled, 1, "{report:?}");
    }
    // Debug MSVC runs include slower runtime startup and teardown on CI.
    let ceiling = if cfg!(all(windows, debug_assertions)) {
        Duration::from_secs(15)
    } else {
        Duration::from_secs(5)
    };
    let elapsed = started.elapsed();
    let _ = stop_tx.send(());
    let _ = srv_thread.join();
    assert!(
        elapsed < ceiling,
        "runtime drop took {elapsed:?} (ceiling: {ceiling:?})"
    );
}

#[cfg(all(feature = "virtual-fs", feature = "vael-crypto"))]
#[test]
fn virtual_fs_disables_host_io_modules_and_runs_crypto_async_inline() {
    let _guard = crate::exec::lock_exec_budget_test();
    use std::collections::BTreeMap;
    use vaeljs_lite_core::{Runtime, RuntimeOptions};

    let mut files = BTreeMap::new();
    files.insert(
        "/app/main.js".to_string(),
        br#"
import { hashAsync, pbkdf2Async } from "vael:crypto";

for (const spec of ["vael:fetch", "vael:ssh", "vael:archive", "vael:exec"]) {
    if (Vael.getBuiltInModule(spec) !== undefined) {
        throw new Error(`${spec} leaked inside virtual-fs`);
    }
    let failed = false;
    try {
        await import(spec);
    } catch {
        failed = true;
    }
    if (!failed) throw new Error(`import(${spec}) succeeded inside virtual-fs`);
}

const [h, d] = await Promise.all([
    hashAsync("sha256", "vfs-inline"),
    pbkdf2Async("sha256", "pw", new Uint8Array(16).fill(1), 500, 16),
]);
if (!(h instanceof Uint8Array) || h.byteLength !== 32) throw new Error("vfs hashAsync");
if (!(d instanceof Uint8Array) || d.byteLength !== 16) throw new Error("vfs pbkdf2Async");
"#
        .to_vec(),
    );
    let mut rt =
        Runtime::with_options(RuntimeOptions::new().with_virtual_fs(files)).expect("vfs runtime");
    rt.run_file("/app/main.js").expect("vfs async inline");
}

#[cfg(all(
    feature = "vael-crypto",
    feature = "vael-exec",
    feature = "vael-archive",
    feature = "vael-fs"
))]
#[test]
fn cross_module_promise_all_concurrent_dispatch() {
    let _guard = crate::exec::lock_exec_budget_test();
    use std::fs;
    use tempfile::tempdir;
    use vaeljs_lite_core::Runtime;

    let dir = tempdir().expect("tempdir");
    let src_dir = dir.path().join("src");
    fs::create_dir_all(&src_dir).expect("src_dir");
    fs::write(src_dir.join("note.txt"), b"cross-module-payload").expect("write note");
    let archive_path = dir.path().join("cross.tar.gz");
    let fs_file = dir.path().join("fs_async.txt");

    let src_js = serde_json::to_string(src_dir.to_str().expect("utf8")).unwrap();
    let arch_js = serde_json::to_string(archive_path.to_str().expect("utf8")).unwrap();
    let fs_js = serde_json::to_string(fs_file.to_str().expect("utf8")).unwrap();

    let mut rt = Runtime::new().expect("runtime");
    rt.run_source(
        "cross_module_promise_all.js",
        &format!(
            r#"
import {{ hashAsync }} from "vael:crypto";
import {{ exec }} from "vael:exec";
import {{ create, list }} from "vael:archive";
import {{ writeTextFile, readTextFile }} from "vael:fs";

await create({arch_js}, [{src_js}]);
const [digest, execOut, archiveEntries, _written] = await Promise.all([
    hashAsync("sha256", new Uint8Array([1, 2, 3, 4])),
    exec("sh", ["-c", "printf 'parallel-exec'"]),
    list({arch_js}),
    writeTextFile({fs_js}, "fs-parallel-ok"),
]);

if (!(digest instanceof Uint8Array) || digest.byteLength !== 32) {{
    throw new Error("cross-module hashAsync failed");
}}
if (!execOut.success || execOut.text() !== "parallel-exec") {{
    throw new Error("cross-module exec failed");
}}
if (!archiveEntries.some((e) => e.path.endsWith("note.txt"))) {{
    throw new Error("cross-module archive list failed");
}}
if (await readTextFile({fs_js}) !== "fs-parallel-ok") {{
    throw new Error("cross-module fs write/read failed");
}}
"#
        ),
    )
    .expect("cross-module Promise.all");
}
