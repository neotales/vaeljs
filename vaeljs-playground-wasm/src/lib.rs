//! In-browser WebAssembly runtime entrypoint for the VaelJS playground.
//!
//! Exposes [`playground_info`] and [`run_playground`] over `wasm-bindgen` using
//! `vaeljs-lite-core` with the bounded in-memory `virtual-fs` module and no
//! host filesystem, process, or network access.

use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use vaeljs_lite_core::{Runtime, RuntimeOptions};
use wasm_bindgen::prelude::*;

const MAX_REQUEST_BYTES: usize = 4 * 1024 * 1024;
const MAX_FILES: usize = 128;
const MAX_PLAYGROUND_TS_FILE_BYTES: usize = 64 * 1024;
const MAX_STREAM_BYTES: usize = 512 * 1024;
const MIN_MEMORY_BYTES: usize = 1024 * 1024;
const DEFAULT_MEMORY_BYTES: usize = 16 * 1024 * 1024;
const MAX_MEMORY_BYTES: usize = 32 * 1024 * 1024;
const STACK_SIZE_BYTES: usize = 256 * 1024;
const MIN_INTERRUPT_BUDGET: u64 = 10;
const DEFAULT_INTERRUPT_BUDGET: u64 = 5_000;
const MAX_INTERRUPT_BUDGET: u64 = 50_000;

fn is_typescript_source_path(path: &str) -> bool {
    let p = std::path::Path::new(path);
    let Some(file_name) = p.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let lower_name = file_name.to_ascii_lowercase();
    if lower_name.ends_with(".d.ts")
        || lower_name.ends_with(".d.mts")
        || lower_name.ends_with(".d.vts")
        || lower_name.ends_with(".d.cts")
    {
        return false;
    }
    matches!(
        p.extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("ts" | "mts" | "vts")
    )
}

/// Host microsecond clock symbol imported by `rquickjs` / `vaeljs-lite-core`
/// on `wasm32-unknown-unknown` to avoid `std::time::SystemTime::now()` traps.
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
#[unsafe(no_mangle)]
pub extern "C" fn __rquickjs_host_now_us() -> f64 {
    js_sys::Date::now() * 1000.0
}

#[derive(Debug)]
struct CappedBuffer {
    cap: usize,
    bytes: Vec<u8>,
    truncated: bool,
}

impl CappedBuffer {
    fn new(cap: usize) -> Self {
        Self {
            cap,
            bytes: Vec::new(),
            truncated: false,
        }
    }

    fn into_string(self) -> String {
        let mut out = String::from_utf8_lossy(&self.bytes).into_owned();
        if self.truncated {
            if !out.ends_with('\n') && !out.is_empty() {
                out.push('\n');
            }
            out.push_str("[output truncated at 512 KiB]\n");
        }
        out
    }
}

impl io::Write for CappedBuffer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let remaining = self.cap.saturating_sub(self.bytes.len());
        if remaining == 0 {
            if !buf.is_empty() {
                self.truncated = true;
            }
            return Ok(buf.len());
        }
        let take = buf.len().min(remaining);
        self.bytes.extend_from_slice(&buf[..take]);
        if take < buf.len() {
            self.truncated = true;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum RunMode {
    #[default]
    Run,
    Test,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PlaygroundRequest {
    entry: String,
    files: BTreeMap<String, String>,
    #[serde(default)]
    mode: RunMode,
    #[serde(default = "default_color")]
    color: bool,
    memory_limit_bytes: Option<usize>,
    interrupt_budget: Option<u64>,
}

const fn default_color() -> bool {
    true
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PlaygroundTestReport {
    passed: u32,
    failed: u32,
    pending: u32,
    unhandled: u32,
    unsettled: u32,
    total: u32,
    results: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PlaygroundResponse {
    ok: bool,
    stdout: String,
    stderr: String,
    error: Option<String>,
    test_report: Option<PlaygroundTestReport>,
    files: BTreeMap<String, String>,
    binary_files: Vec<String>,
}

#[derive(Debug, Serialize)]
struct PlaygroundInfo {
    engine: &'static str,
    target: &'static str,
    modules: Vec<String>,
}

fn serialize_error_response(message: impl Into<String>) -> String {
    let resp = PlaygroundResponse {
        ok: false,
        stdout: String::new(),
        stderr: String::new(),
        error: Some(message.into()),
        test_report: None,
        files: BTreeMap::new(),
        binary_files: Vec::new(),
    };
    serde_json::to_string(&resp).unwrap_or_else(|_| {
        r#"{"ok":false,"stdout":"","stderr":"","error":"serialization failed","testReport":null,"files":{},"binaryFiles":[]}"#
            .to_owned()
    })
}

fn take_buffer_text(buf: Arc<Mutex<CappedBuffer>>) -> String {
    match Arc::try_unwrap(buf) {
        Ok(mutex) => mutex
            .into_inner()
            .unwrap_or_else(|poison| poison.into_inner())
            .into_string(),
        Err(arc) => {
            let guard = arc.lock().unwrap_or_else(|poison| poison.into_inner());
            let mut copy = CappedBuffer::new(guard.cap);
            copy.bytes.clone_from(&guard.bytes);
            copy.truncated = guard.truncated;
            copy.into_string()
        }
    }
}

fn snapshot_utf8_files(runtime: &Runtime) -> (BTreeMap<String, String>, Vec<String>) {
    let Some(snapshot) = runtime.virtual_fs_snapshot() else {
        return (BTreeMap::new(), Vec::new());
    };
    let mut text_files = BTreeMap::new();
    let mut binary_files = Vec::new();
    for (path, bytes) in snapshot {
        match String::from_utf8(bytes) {
            Ok(text) => {
                text_files.insert(path, text);
            }
            Err(_) => {
                binary_files.push(path);
            }
        }
    }
    (text_files, binary_files)
}

/// Returns JSON metadata describing the playground runtime engine, compilation
/// target, and registered built-in module specifiers.
#[wasm_bindgen]
pub fn playground_info() -> String {
    let stdout = Arc::new(Mutex::new(CappedBuffer::new(MAX_STREAM_BYTES)));
    let opts = RuntimeOptions::new()
        .with_virtual_fs(BTreeMap::new())
        .with_stdout(Arc::clone(&stdout));
    let modules: Vec<String> = match Runtime::with_options(opts) {
        Ok(mut runtime) => {
            let ran = runtime.run_source(
                "/__playground_info.js",
                "console.log(JSON.stringify(Vael.getBuiltInModulesList()));",
            );
            drop(runtime);
            if ran.is_ok() {
                let text = take_buffer_text(stdout);
                serde_json::from_str(text.trim()).unwrap_or_default()
            } else {
                Vec::new()
            }
        }
        Err(_) => Vec::new(),
    };
    let info = PlaygroundInfo {
        engine: "vael-lite",
        target: if cfg!(target_arch = "wasm32") {
            "wasm32-unknown-unknown"
        } else {
            std::env::consts::ARCH
        },
        modules,
    };
    serde_json::to_string(&info).unwrap_or_else(|_| {
        r#"{"engine":"vael-lite","target":"wasm32-unknown-unknown","modules":[]}"#.to_owned()
    })
}

/// Executes a bounded TypeScript/JavaScript program or test suite inside an
/// isolated in-memory virtual filesystem and returns a JSON response payload.
#[wasm_bindgen]
pub fn run_playground(request_json: &str) -> String {
    if request_json.len() > MAX_REQUEST_BYTES {
        return serialize_error_response(format!(
            "request exceeds maximum size of {MAX_REQUEST_BYTES} bytes"
        ));
    }
    let req: PlaygroundRequest = match serde_json::from_str(request_json) {
        Ok(parsed) => parsed,
        Err(err) => return serialize_error_response(format!("invalid request JSON: {err}")),
    };
    if req.files.len() > MAX_FILES {
        return serialize_error_response(format!(
            "request exceeds maximum of {MAX_FILES} virtual files"
        ));
    }
    for (path, content) in &req.files {
        if is_typescript_source_path(path) && content.len() > MAX_PLAYGROUND_TS_FILE_BYTES {
            return serialize_error_response(format!(
                "TypeScript file `{path}` exceeds maximum playground size of {MAX_PLAYGROUND_TS_FILE_BYTES} bytes ({} bytes); use .js or split into smaller modules",
                content.len()
            ));
        }
    }

    let memory_limit = req
        .memory_limit_bytes
        .unwrap_or(DEFAULT_MEMORY_BYTES)
        .clamp(MIN_MEMORY_BYTES, MAX_MEMORY_BYTES);
    let interrupt_budget = req
        .interrupt_budget
        .unwrap_or(DEFAULT_INTERRUPT_BUDGET)
        .clamp(MIN_INTERRUPT_BUDGET, MAX_INTERRUPT_BUDGET);

    let vfs_files: BTreeMap<String, Vec<u8>> = req
        .files
        .into_iter()
        .map(|(path, content)| (path, content.into_bytes()))
        .collect();

    let stdout_buf = Arc::new(Mutex::new(CappedBuffer::new(MAX_STREAM_BYTES)));
    let stderr_buf = Arc::new(Mutex::new(CappedBuffer::new(MAX_STREAM_BYTES)));

    let options = RuntimeOptions::new()
        .with_stdout(Arc::clone(&stdout_buf))
        .with_stderr(Arc::clone(&stderr_buf))
        .with_force_tty(req.color)
        .with_memory_limit(memory_limit)
        .with_max_stack_size(STACK_SIZE_BYTES)
        .with_interrupt_budget(interrupt_budget)
        .with_max_ts_file_bytes(MAX_PLAYGROUND_TS_FILE_BYTES)
        .with_virtual_fs(vfs_files);

    let mut runtime = match Runtime::with_options(options) {
        Ok(rt) => rt,
        Err(err) => return serialize_error_response(err.to_string()),
    };

    let run_result = runtime.run_virtual_file(&req.entry);
    let (ok, error, test_report) = match run_result {
        Err(err) => (false, Some(err.to_string()), None),
        Ok(()) => match req.mode {
            RunMode::Run => (true, None, None),
            RunMode::Test => match runtime.run_tests() {
                Ok(report) => {
                    let passed_all = report.all_passed();
                    let failure_count =
                        report.failed + report.pending + report.unhandled + report.unsettled;
                    let error = if passed_all {
                        None
                    } else {
                        Some(format!("{failure_count} test(s) failed"))
                    };
                    (
                        passed_all,
                        error,
                        Some(PlaygroundTestReport {
                            passed: report.passed,
                            failed: report.failed,
                            pending: report.pending,
                            unhandled: report.unhandled,
                            unsettled: report.unsettled,
                            total: report.total,
                            results: report.failures,
                        }),
                    )
                }
                Err(err) => (false, Some(err.to_string()), None),
            },
        },
    };

    let (files, binary_files) = snapshot_utf8_files(&runtime);
    drop(runtime);

    let stdout = take_buffer_text(stdout_buf);
    let stderr = take_buffer_text(stderr_buf);

    let response = PlaygroundResponse {
        ok,
        stdout,
        stderr,
        error,
        test_report,
        files,
        binary_files,
    };
    serde_json::to_string(&response)
        .unwrap_or_else(|err| serialize_error_response(format!("failed to encode response: {err}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn run_req(payload: Value) -> Value {
        let raw = run_playground(&payload.to_string());
        serde_json::from_str(&raw).expect("valid playground JSON response")
    }

    #[test]
    fn info_lists_expected_modules_and_virtual_fs() {
        let info: Value = serde_json::from_str(&playground_info()).expect("info JSON");
        assert_eq!(info["engine"], "vael-lite");
        let modules = info["modules"].as_array().expect("modules array");
        for expected in [
            "vael:ansi",
            "vael:assert",
            "vael:concurrency",
            "vael:crypto",
            "vael:darwin/plist",
            "vael:dotenv",
            "vael:error",
            "vael:fmt",
            "vael:fs",
            "vael:html",
            "vael:os",
            "vael:os/dirs",
            "vael:os/env",
            "vael:resilience",
            "vael:resilience/http",
            "vael:results",
            "vael:template",
            "vael:test",
            "vael:uuid",
            "vael:win32/pe",
        ] {
            assert!(
                modules.iter().any(|m| m == expected),
                "missing module {expected} in {modules:?}"
            );
        }
        for absent in [
            "vael:os/proc",
            "vael:os/release",
            "vael:os/signals",
            "vael:os/sysinfo",
            "vael:os/user",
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
        ] {
            assert!(
                !modules.iter().any(|m| m == absent),
                "native-only module {absent} must not be exposed in wasm/virtual-fs: {modules:?}"
            );
        }
    }

    #[test]
    fn node_sea_is_wasm_available_and_node_repl_is_excluded_with_node_vm() {
        use vaeljs_lite_core::is_node_module_wasm_excluded;

        assert!(
            !is_node_module_wasm_excluded("node:sea"),
            "node:sea must remain available on wasm32"
        );
        assert!(
            is_node_module_wasm_excluded("node:repl"),
            "node:repl must be excluded on wasm32"
        );
        assert!(
            is_node_module_wasm_excluded("node:vm"),
            "node:repl exclusion must follow node:vm"
        );
        assert!(
            vaeljs_lite_core::WASM_EXCLUDED_NODE_MODULES
                .iter()
                .all(|specifier| *specifier != "node:sea")
        );
    }

    #[test]
    fn error_results_concurrency_and_resilience_work_without_timers() {
        let resp = run_req(serde_json::json!({
            "entry": "/main.ts",
            "files": {
                "/main.ts": r#"
import assert from "vael:assert";
import { TaggedError, hasCode } from "vael:error";
import { ok, fail, gen } from "vael:results";
import { hasTimers, sleep, timeout, scoped, Queue, ConcurrencyError } from "vael:concurrency";
import { Delay, ManualClock, Pipeline, Policy, retry } from "vael:resilience";
import { mayRetryMethod, retryStatus, retryAfter } from "vael:resilience/http";

class NotFoundError extends TaggedError("NotFoundError", { code: "E_NOT_FOUND" })<{ id: string }> {}

assert(hasTimers === false, "wasm playground must report hasTimers === false");

const err = new NotFoundError({ id: "u1" });
assert(hasCode(err, "E_NOT_FOUND"));

const g = gen(function* ($) {
    const a = yield* $(ok(20));
    const b = yield* $(ok(22));
    return ok(a + b);
});
assert(g.ok && g.value === 42);

const f = fail(err);
assert(f.failed);

const queue = new Queue<number>({ capacity: 4 });
await scoped(async (scope) => {
    scope.spawn(async () => {
        await queue.push(7);
        queue.close();
    });
    const item = await queue.take();
    assert(item === 7);
});

let sleepCode = "";
try {
    await sleep(10);
} catch (e) {
    assert(e instanceof ConcurrencyError);
    sleepCode = e.code;
}
assert(sleepCode === "VAEL_CONCURRENCY_NO_TIMER", `got ${sleepCode}`);

let timeoutCode = "";
try {
    await timeout(Promise.resolve(1), 10);
} catch (e) {
    assert(e instanceof ConcurrencyError);
    timeoutCode = e.code;
}
assert(timeoutCode === "VAEL_CONCURRENCY_NO_TIMER", `got ${timeoutCode}`);

let policyTimeoutCode = "";
try {
    await new Pipeline([Policy.timeout(10)]).execute(async () => ok(1));
} catch (e) {
    assert(e instanceof ConcurrencyError);
    policyTimeoutCode = e.code;
}
assert(policyTimeoutCode === "VAEL_CONCURRENCY_NO_TIMER", `got ${policyTimeoutCode}`);

let policyHedgeCode = "";
try {
    await new Pipeline([Policy.hedge({ maxHedges: 2, delayMs: 10 })]).execute(async () => ok(1), { idempotent: true });
} catch (e) {
    assert(e instanceof ConcurrencyError);
    policyHedgeCode = e.code;
}
assert(policyHedgeCode === "VAEL_CONCURRENCY_NO_TIMER", `got ${policyHedgeCode}`);

const clock = new ManualClock(100);
const sleeper = async (ms: number) => { clock.advance(ms); };
let attempts = 0;
const retried = await retry(
    async () => {
        attempts += 1;
        return attempts < 3 ? fail("transient") : ok("done");
    },
    { maxAttempts: 3, delay: Delay.fixed(25), clock, sleeper },
);
assert(retried.ok && retried.value === "done" && attempts === 3 && clock.nowMs() === 150);

const pipe = new Pipeline([
    Policy.retry({ maxAttempts: 2, delay: Delay.fixed(10) }),
    Policy.fallback(() => Promise.resolve("fallback")),
]);
const pipeOutcome = await pipe.execute(async () => fail("boom"), { idempotent: true, sleeper });
assert(pipeOutcome.kind === "success" && pipeOutcome.value === "fallback");

assert(mayRetryMethod("GET") === true);
assert(mayRetryMethod("POST") === false);
assert(retryStatus(503) === true);
assert(retryAfter("2") === 2000);

console.log("playground-wave3-ok");
"#
            }
        }));
        assert_eq!(resp["ok"], true, "{resp}");
        assert_eq!(resp["stdout"], "playground-wave3-ok\n");
    }

    #[test]
    fn multi_file_typescript_import_executes() {
        let resp = run_req(serde_json::json!({
            "entry": "main.ts",
            "files": {
                "main.ts": "import { greet } from './helper.ts'; console.log(greet('Vael'));",
                "helper.ts": "export function greet(name: string): string { return `Hello, ${name}!`; }"
            }
        }));
        assert_eq!(resp["ok"], true, "{resp}");
        assert_eq!(resp["stdout"], "Hello, Vael!\n");
        assert_eq!(resp["stderr"], "");
        assert!(resp["error"].is_null());
    }

    #[test]
    fn ansi_and_fmt_honor_color_flag_and_stderr_is_captured() {
        let resp = run_req(serde_json::json!({
            "entry": "/main.ts",
            "color": true,
            "files": {
                "/main.ts": "import { red, rgb24, ColorLevel, detectColorLevel } from 'vael:ansi'; import { printf } from 'vael:fmt/printf'; printf('%s|%s|%d\\n', red('hi'), rgb24(1, 2, 3, 'tc'), detectColorLevel()); console.error('err-line');"
            }
        }));
        assert_eq!(resp["ok"], true, "{resp}");
        let stdout = resp["stdout"].as_str().unwrap();
        assert!(
            stdout.contains("\u{1b}[31mhi\u{1b}[39m"),
            "stdout={stdout:?}"
        );
        assert!(
            stdout.contains("\u{1b}[38;2;1;2;3mtc\u{1b}[39m"),
            "stdout={stdout:?}"
        );
        assert_eq!(resp["stderr"], "err-line\n");

        let no_color = run_req(serde_json::json!({
            "entry": "/main.ts",
            "color": false,
            "files": {
                "/main.ts": "import { isColorEnabled } from 'vael:ansi'; console.log(isColorEnabled());"
            }
        }));
        assert_eq!(no_color["ok"], true, "{no_color}");
        if std::env::var_os("FORCE_COLOR").is_none() {
            assert_eq!(no_color["stdout"], "false\n");
        }
    }

    #[test]
    fn template_sprig_renders_hermetically() {
        let resp = run_req(serde_json::json!({
            "entry": "/main.ts",
            "files": {
                "/main.ts": "import { render } from 'vael:template'; console.log(render('{{ upper .name }}', { name: 'vael' }));"
            }
        }));
        assert_eq!(resp["ok"], true, "{resp}");
        assert_eq!(resp["stdout"], "VAEL\n");
    }

    #[test]
    fn env_and_dotenv_are_isolated_and_reject_commands_on_wasm() {
        let resp = run_req(serde_json::json!({
            "entry": "/main.ts",
            "files": {
                "/main.ts": r#"
import assert from "vael:assert";
import * as env from "vael:os/env";
import * as dotenv from "vael:dotenv";

const initial = env.toObject();
assert.strictEquals(Object.prototype.hasOwnProperty.call(initial, "PATH"), false);
assert.strictEquals(Object.prototype.hasOwnProperty.call(initial, "HOME"), false);
assert.strictEquals(env.get("PATH"), undefined);
assert.strictEquals(env.get("HOME"), undefined);

env.set("APP_ENV", "playground");
assert.strictEquals(env.get("APP_ENV"), "playground");
assert.strictEquals(env.proxy.APP_ENV, "playground");
env.prependPath("/opt/bin");
assert.ok(env.hasPath("/opt/bin"));

const loaded = dotenv.load("GREETING=hello\nMSG=${GREETING}-world\n");
assert.strictEquals(loaded.MSG, "hello-world");
assert.strictEquals(env.get("MSG"), "hello-world");

let caughtCode = "";
try {
    env.expand("$(echo hi)", { commands: true });
} catch (err) {
    caughtCode = err.code;
}
assert.strictEquals(caughtCode, "VAEL_UNSUPPORTED_PLATFORM");
console.log("env-dotenv-playground-ok");
"#
            }
        }));
        assert_eq!(resp["ok"], true, "{resp}");
        assert_eq!(resp["stdout"], "env-dotenv-playground-ok\n");
    }

    #[test]
    fn crypto_and_uuid_work_together() {
        let resp = run_req(serde_json::json!({
            "entry": "/main.ts",
            "files": {
                "/main.ts": r#"
import { blake3, createHash, encrypt, decrypt, generateEnvelopeKey } from "vael:crypto";
import { v4, v7 } from "vael:uuid";
const b3 = blake3(new Uint8Array([97, 98, 99]));
const sha = createHash("sha256").update("abc").digest("hex");
const key = generateEnvelopeKey();
const pt = new Uint8Array([115, 101, 99]);
const sealed = encrypt(key, pt);
const opened = decrypt(key, sealed);
console.log(b3.byteLength, sha.length, opened.join(","), v4().length, v7().length);
"#
            }
        }));
        assert_eq!(resp["ok"], true, "{resp}");
        assert_eq!(resp["stdout"], "32 64 115,101,99 36 36\n");
    }

    #[test]
    fn virtual_fs_operations_and_traversal_rejection() {
        let resp = run_req(serde_json::json!({
            "entry": "/main.ts",
            "files": {
                "/main.ts": r#"
import * as fs from "vael:fs";
for (const name of ["exists", "remove", "readDir"]) if (name in fs) throw new Error("obsolete export");
import assert from "vael:assert";
fs.mkdirSync("/data");
fs.writeTextFileSync("/data/note.txt", "hello");
fs.writeTextFileSync("/data/note.txt", " world", { append: true });
fs.writeFileSync("/data/raw.bin", new Uint8Array([0xff, 0x00, 0xfe]));
assert(fs.statSync("/data/note.txt").isFile);
assert(fs.readTextFileSync("/data/note.txt") === "hello world");
assert(fs.lstatSync("/data/note.txt").size === 11);
assert(fs.realpathSync("./data/note.txt") === "/data/note.txt");
const entries = [...fs.readdirSync("/data")];
assert(entries.length === 2 && entries[0].name === "note.txt" && entries[1].name === "raw.bin");
let caughtCode = "";
try {
    fs.readTextFileSync("../etc/passwd");
} catch (err) {
    caughtCode = err.code;
}
assert(caughtCode === "VAEL_FS_INVALID_PATH");
try {
    fs.readTextFileSync("/data/note.txt", Object.assign(Object.create({ maxBytes: 1 }), {}));
    throw new Error("expected polluted options rejection");
} catch (err) {
    assert(err instanceof TypeError);
}
console.log("vfs-ok");
"#
            }
        }));
        assert_eq!(resp["ok"], true, "{resp}");
        assert_eq!(resp["stdout"], "vfs-ok\n");
        assert_eq!(resp["files"]["/data/note.txt"], "hello world");
        assert_eq!(resp["binaryFiles"], serde_json::json!(["/data/raw.bin"]));
    }

    #[test]
    fn test_mode_returns_accurate_test_report() {
        let resp = run_req(serde_json::json!({
            "entry": "/suite.test.ts",
            "mode": "test",
            "files": {
                "/suite.test.ts": r#"
import { test } from "vael:test";
import assert from "vael:assert";
test("passes", () => { assert(1 + 1 === 2); });
test("fails", () => { assert(false, "boom"); });
"#
            }
        }));
        assert_eq!(resp["ok"], false, "{resp}");
        assert_eq!(resp["testReport"]["total"], 2);
        assert_eq!(resp["testReport"]["passed"], 1);
        assert_eq!(resp["testReport"]["failed"], 1);
        assert_eq!(resp["testReport"]["results"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn adversarial_dos_loops_recursion_memory_and_stdout_cap_abort_cleanly() {
        // 0. Unknown request fields are rejected cleanly.
        let bad_req = run_req(serde_json::json!({
            "entry": "/ok.js",
            "files": { "/ok.js": "1;" },
            "unexpectedField": true
        }));
        assert_eq!(bad_req["ok"], false, "{bad_req}");

        // 1. Infinite loop aborted by interrupt budget.
        let inf = run_req(serde_json::json!({
            "entry": "/loop.js",
            "interruptBudget": 10,
            "files": { "/loop.js": "while (true) {}" }
        }));
        assert_eq!(inf["ok"], false, "{inf}");
        assert!(inf["error"].is_string());

        // 2. Deep recursion throws RangeError cleanly.
        let rec = run_req(serde_json::json!({
            "entry": "/rec.js",
            "files": { "/rec.js": "function f(n) { return f(n + 1) + 1; } f(0);" }
        }));
        assert_eq!(rec["ok"], false, "{rec}");
        assert!(rec["error"].is_string());

        // 3. Memory allocation bomb aborted by memory limit.
        let oom = run_req(serde_json::json!({
            "entry": "/oom.js",
            "memoryLimitBytes": 1048576,
            "files": { "/oom.js": "const a = []; while (true) { a.push(new Uint8Array(65536)); }" }
        }));
        assert_eq!(oom["ok"], false, "{oom}");
        assert!(oom["error"].is_string());

        // 4. Stdout cap truncates cleanly at 512 KiB.
        let flood = run_req(serde_json::json!({
            "entry": "/flood.js",
            "interruptBudget": 50000,
            "files": {
                "/flood.js": "const chunk = 'x'.repeat(1024); for (let i = 0; i < 700; i++) console.log(chunk);"
            }
        }));
        assert_eq!(flood["ok"], true, "{flood}");
        let stdout = flood["stdout"].as_str().unwrap();
        assert!(stdout.contains("[output truncated at 512 KiB]"));

        // 5. Subsequent valid call works normally.
        let ok = run_req(serde_json::json!({
            "entry": "/ok.js",
            "files": { "/ok.js": "console.log('recovered');" }
        }));
        assert_eq!(ok["ok"], true, "{ok}");
        assert_eq!(ok["stdout"], "recovered\n");
    }

    #[test]
    fn typescript_per_file_cap_enforced_without_false_positives_on_valid_syntax() {
        // 1. Oversized .ts and .mts files (> 64 KiB) are rejected cleanly preflight.
        let big_ts = format!("const x: number = 1;\n{}", "// a\n".repeat(16_500));
        assert!(big_ts.len() > MAX_PLAYGROUND_TS_FILE_BYTES);
        for name in ["/big.ts", "/big.mts"] {
            let resp = run_req(serde_json::json!({
                "entry": name,
                "files": { name: big_ts }
            }));
            assert_eq!(resp["ok"], false, "{resp}");
            let err = resp["error"].as_str().unwrap();
            assert!(err.contains("65536"), "{err}");
        }

        // 2. Oversized .js files (> 64 KiB, <= VFS limit) still execute normally.
        let big_js = format!("{}console.log('js-big-ok');", "// comment\n".repeat(8_000));
        assert!(big_js.len() > MAX_PLAYGROUND_TS_FILE_BYTES);
        let js_resp = run_req(serde_json::json!({
            "entry": "/big.js",
            "files": { "/big.js": big_js }
        }));
        assert_eq!(js_resp["ok"], true, "{js_resp}");
        assert_eq!(js_resp["stdout"], "js-big-ok\n");

        // 3. Runtime vael:fs write + dynamic import of oversized .ts is also rejected cleanly.
        let dyn_resp = run_req(serde_json::json!({
            "entry": "/main.js",
            "files": {
                "/main.js": r#"
import { writeTextFileSync } from "vael:fs";
writeTextFileSync("/gen.ts", "(".repeat(70000));
await import("/gen.ts");
"#
            }
        }));
        assert_eq!(dyn_resp["ok"], false, "{dyn_resp}");
        assert!(
            dyn_resp["error"].as_str().unwrap().contains("65536"),
            "{dyn_resp}"
        );

        // 4. Valid complex TypeScript snippets execute cleanly with zero false positives.
        let mut iface = String::from("interface Api {\n");
        for i in 1..=150 {
            use std::fmt::Write as _;
            let _ = writeln!(iface, "  m{i:03}: () => Promise<void>;");
        }
        iface.push_str("}\nconst ok: keyof Api = 'm001';\nconsole.log(ok);\n");
        let iface_resp = run_req(serde_json::json!({
            "entry": "/iface.ts",
            "files": { "/iface.ts": iface }
        }));
        assert_eq!(iface_resp["ok"], true, "{iface_resp}");
        assert_eq!(iface_resp["stdout"], "m001\n");

        let mut cmp_arr = String::from("const a = 0, b = 3; const flags: boolean[] = [");
        for i in 0..80 {
            use std::fmt::Write as _;
            let _ = write!(cmp_arr, "a < {i}, ");
        }
        cmp_arr.push_str("];\nconsole.log(flags.length);\n");
        let cmp_resp = run_req(serde_json::json!({
            "entry": "/cmp.ts",
            "files": { "/cmp.ts": cmp_arr }
        }));
        assert_eq!(cmp_resp["ok"], true, "{cmp_resp}");
        assert_eq!(cmp_resp["stdout"], "80\n");

        let re_tpl_resp = run_req(serde_json::json!({
            "entry": "/re.ts",
            "files": { "/re.ts": "const re: RegExp = /`/;\nconst s: string = `${1 + 2}`;\nconsole.log(re.test('`'), s);" }
        }));
        assert_eq!(re_tpl_resp["ok"], true, "{re_tpl_resp}");
        assert_eq!(re_tpl_resp["stdout"], "true 3\n");
    }

    #[test]
    fn win32_pe_parses_synthetic_pe_in_playground_while_host_win32_modules_stay_absent() {
        let resp = run_req(serde_json::json!({
            "entry": "/main.ts",
            "files": {
                "/main.ts": r#"
import assert from "vael:assert";
import * as pe from "vael:win32/pe";

assert(pe.isAvailable() === false, "wasm playground must report pe.isAvailable() === false");

function wU16(buf: Uint8Array, off: number, val: number) {
    buf[off] = val & 0xff;
    buf[off + 1] = (val >>> 8) & 0xff;
}
function wU32(buf: Uint8Array, off: number, val: number) {
    buf[off] = val & 0xff;
    buf[off + 1] = (val >>> 8) & 0xff;
    buf[off + 2] = (val >>> 16) & 0xff;
    buf[off + 3] = (val >>> 24) & 0xff;
}
function utf16(s: string): Uint8Array {
    const out = new Uint8Array((s.length + 1) * 2);
    for (let i = 0; i < s.length; i++) wU16(out, i * 2, s.charCodeAt(i));
    return out;
}
function align4(n: number): number { return (n + 3) & ~3; }
function verBlock(key: string, val: Uint8Array, isText: boolean, children: Uint8Array[]): Uint8Array {
    const keyBytes = utf16(key);
    const hdr = 6 + keyBytes.length;
    const valOff = align4(hdr);
    let len = valOff + val.length;
    if (children.length > 0) len = align4(len);
    const childOffs: number[] = [];
    for (const c of children) {
        len = align4(len);
        childOffs.push(len);
        len += c.length;
    }
    const out = new Uint8Array(len);
    wU16(out, 0, len);
    wU16(out, 2, isText ? Math.floor(val.length / 2) : val.length);
    wU16(out, 4, isText ? 1 : 0);
    out.set(keyBytes, 6);
    out.set(val, valOff);
    for (let i = 0; i < children.length; i++) out.set(children[i], childOffs[i]);
    return out;
}
function strEntry(k: string, v: string): Uint8Array {
    return verBlock(k, utf16(v), true, []);
}

const fixed = new Uint8Array(52);
wU32(fixed, 0, 0xFEEF04BD);
wU32(fixed, 8, (1 << 16) | 2);
wU32(fixed, 12, (3 << 16) | 4);
wU32(fixed, 16, (1 << 16) | 2);
wU32(fixed, 20, (3 << 16) | 4);
const st = verBlock("040904B0", new Uint8Array(0), true, [
    strEntry("ProductVersion", "1.2.3.4"),
    strEntry("CompanyName", "Vael Labs"),
]);
const sfi = verBlock("StringFileInfo", new Uint8Array(0), true, [st]);
const vsVer = verBlock("VS_VERSION_INFO", fixed, false, [sfi]);

const rsrcSize = 0x60 + vsVer.length;
const image = new Uint8Array(0x400 + rsrcSize);
image[0] = 0x4d; image[1] = 0x5a;
wU32(image, 0x3c, 0x80);
image[0x80] = 0x50; image[0x81] = 0x45;
wU16(image, 0x84, 0x8664);
wU16(image, 0x86, 1);
wU16(image, 0x94, 240);
const opt = 0x98;
wU16(image, opt, 0x020b);
wU16(image, opt + 68, 3);
wU32(image, opt + 108, 16);
const dirOff = opt + 112 + 16;
wU32(image, dirOff, 0x2000);
wU32(image, dirOff + 4, rsrcSize);
const sec = opt + 240;
image.set([0x2e, 0x72, 0x73, 0x72, 0x63], sec);
wU32(image, sec + 8, rsrcSize);
wU32(image, sec + 12, 0x2000);
wU32(image, sec + 16, rsrcSize);
wU32(image, sec + 20, 0x400);
const rb = 0x400;
wU16(image, rb + 14, 1);
wU32(image, rb + 16, 16);
wU32(image, rb + 20, 0x80000018);
wU16(image, rb + 24 + 14, 1);
wU32(image, rb + 40, 1);
wU32(image, rb + 44, 0x80000030);
wU16(image, rb + 48 + 14, 1);
wU32(image, rb + 64, 0x0409);
wU32(image, rb + 68, 0x48);
wU32(image, rb + 72, 0x2000 + 0x60);
wU32(image, rb + 76, vsVer.length);
image.set(vsVer, rb + 0x60);

const info = pe.parseVersionInfo(image);
assert(info !== null && info.machineArch === "amd64", "machineArch mismatch");
assert(info.fixed?.fileVersion === "1.2.3.4", "fileVersion mismatch");
assert(info.fixed?.productVersion === "1.2.3.4", "productVersion mismatch");
assert(info.strings.ProductVersion === "1.2.3.4", "strings.ProductVersion mismatch");
assert(info.strings.CompanyName === "Vael Labs", "strings.CompanyName mismatch");

for (const fn of [
    () => pe.readVersionInfo("app.exe"),
    () => pe.verifySignature("app.exe"),
]) {
    let code = "";
    try {
        await fn();
    } catch (e) {
        code = e?.code ?? "";
    }
    assert(code === "VAEL_UNSUPPORTED_PLATFORM", `expected VAEL_UNSUPPORTED_PLATFORM, got ${code}`);
}

for (const hostSpec of [
    "vael:win32/accounts",
    "vael:win32/cred",
    "vael:win32/env",
    "vael:win32/registry",
    "vael:win32/scheduler",
    "vael:win32/service",
    "vael:win32/shortcut",
]) {
    let failed = false;
    try {
        await import(hostSpec);
    } catch {
        failed = true;
    }
    assert(failed, `${hostSpec} must fail to import in playground`);
}
console.log("wasm-win32-pe-ok");
"#
            }
        }));
        assert_eq!(resp["ok"], true, "{resp}");
        assert_eq!(resp["stdout"], "wasm-win32-pe-ok\n");
    }

    #[test]
    fn darwin_plist_parses_xml_and_binary_in_playground_while_host_os_modules_stay_absent() {
        let resp = run_req(serde_json::json!({
            "entry": "/main.ts",
            "files": {
                "/main.ts": r#"
import assert from "vael:assert";
import * as plist from "vael:darwin/plist";

assert(plist.isAvailable() === true, "wasm playground must report plist.isAvailable() === true");

const input = {
    Label: "com.vaeljs.wasm.test",
    Count: 42,
    Ratio: 3.5,
    Enabled: true,
    Raw: new Uint8Array([1, 2, 3, 255]),
    Items: ["alpha", "beta"],
};
const xml = plist.stringifyXml(input);
const fromXml = plist.parse(xml) as any;
assert(fromXml.Label === "com.vaeljs.wasm.test");
assert(fromXml.Count === 42);
assert(fromXml.Enabled === true);
assert(fromXml.Raw instanceof Uint8Array && fromXml.Raw.length === 4 && fromXml.Raw[3] === 255);

const bin = plist.encodeBinary(input);
assert(bin[0] === 0x62 && bin[1] === 0x70, "expected bplist00 magic");
const fromBin = plist.parseBinary(bin) as any;
assert(fromBin.Label === "com.vaeljs.wasm.test");
assert(fromBin.Count === 42);
assert(fromBin.Items.length === 2 && fromBin.Items[1] === "beta");

for (const syncFn of [
    () => plist.readFileSync("/etc/hosts"),
    () => plist.writeXmlFileSync("/tmp/a.plist", input),
    () => plist.writeBinaryFileSync("/tmp/a.bplist", input),
]) {
    let code = "";
    try { syncFn(); } catch (e: any) { code = e?.code ?? ""; }
    assert(code === "VAEL_UNSUPPORTED_PLATFORM", `expected VAEL_UNSUPPORTED_PLATFORM, got ${code}`);
}

for (const asyncFn of [
    () => plist.readFile("/etc/hosts"),
    () => plist.writeXmlFile("/tmp/a.plist", input),
    () => plist.writeBinaryFile("/tmp/a.bplist", input),
]) {
    let code = "";
    try { await asyncFn(); } catch (e: any) { code = e?.code ?? ""; }
    assert(code === "VAEL_UNSUPPORTED_PLATFORM", `expected VAEL_UNSUPPORTED_PLATFORM, got ${code}`);
}

for (const absentSpec of [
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
]) {
    let failed = false;
    try {
        await import(absentSpec);
    } catch {
        failed = true;
    }
    assert(failed, `${absentSpec} must fail to import in playground`);
}
console.log("wasm-darwin-plist-ok");
"#
            }
        }));
        assert_eq!(resp["ok"], true, "{resp}");
        assert_eq!(resp["stdout"], "wasm-darwin-plist-ok\n");
    }

    #[test]
    fn html_scrapes_resolves_urls_and_disposes_in_playground() {
        let resp = run_req(serde_json::json!({
            "entry": "/main.ts",
            "files": {
                "/main.ts": r#"
import assert from "vael:assert";
import { parse, HtmlDocument, HtmlElement, HtmlError } from "vael:html";

const info = { disposed: false };
let captured: HtmlDocument | null = null;
{
    using doc = parse(
        `<!DOCTYPE html>
        <html>
          <head><base href="/packages/vpack/" /></head>
          <body>
            <ul>
              <li class="item"><div class="ver">0.4.2 <span>latest</span></div><a href="v0.4.2.tar.zst">dl</a></li>
              <li class="item"><div class="ver">0.4.1 <span>old</span></div><a href="https://cdn.example.com/v0.4.1.tar.zst">dl</a></li>
            </ul>
          </body>
        </html>`,
        { baseUrl: "https://registry.vaeljs.dev/index.html" },
    );
    captured = doc;
    assert(doc instanceof HtmlDocument);
    const links = doc.querySelectorAll("li.item a");
    assert(Array.isArray(links) && links.length === 2);
    assert(links[0] instanceof HtmlElement);
    assert(links[0].resolveUrl() === "https://registry.vaeljs.dev/packages/vpack/v0.4.2.tar.zst");
    assert(links[1].resolveUrl() === "https://cdn.example.com/v0.4.1.tar.zst");

    const vers = doc.querySelectorAll("li.item .ver");
    assert(vers[0].ownText.trim() === "0.4.2");
    assert(vers[1].ownText.trim() === "0.4.1");
}
info.disposed = captured!.disposed;
assert(info.disposed === true);
captured!.dispose(); // idempotent

let code = "";
try {
    captured!.querySelector("a");
} catch (err: any) {
    assert(err instanceof HtmlError);
    code = err.code;
}
assert(code === "VAEL_HTML_DISPOSED");
console.log("wasm-html-ok");
"#
            }
        }));
        assert_eq!(resp["ok"], true, "{resp}");
        assert_eq!(resp["stdout"], "wasm-html-ok\n");
    }

    #[test]
    fn runs_vjs_and_vts_modules_with_cross_imports_and_rejects_oversized_vts() {
        // 1. .vts entry importing .vjs helper and .ts module
        let vts_resp = run_req(serde_json::json!({
            "entry": "/main.vts",
            "files": {
                "/main.vts": r#"
import type { Ignored } from "./types.d.vts";
import { mul } from "./helper.vjs";
interface Input { a: number; b: number; }
const input: Input = { a: 6, b: 7 };
console.log(mul(input.a, input.b));
"#,
                "/helper.vjs": "export const mul = (a, b) => a * b;\n",
                "/types.d.vts": "export declare const x: number;\n",
            }
        }));
        assert_eq!(vts_resp["ok"], true, "{vts_resp}");
        assert_eq!(vts_resp["stdout"], "42\n");

        // 2. .vjs entry importing .vts helper
        let vjs_resp = run_req(serde_json::json!({
            "entry": "/main.vjs",
            "files": {
                "/main.vjs": r#"
import { greet } from "./greet.vts";
console.log(greet("wasm"));
"#,
                "/greet.vts": "export const greet = (name: string): string => `hi:${name}`;\n",
            }
        }));
        assert_eq!(vjs_resp["ok"], true, "{vjs_resp}");
        assert_eq!(vjs_resp["stdout"], "hi:wasm\n");

        // 3. Oversized .vts (> 64 KiB) rejected cleanly; .d.vts is not treated as oversized TS source by preflight
        //    and fails as a declaration file at runtime.
        let big_vts = format!("const x: number = 1;\n{}", "// a\n".repeat(16_500));
        assert!(big_vts.len() > MAX_PLAYGROUND_TS_FILE_BYTES);
        let big_resp = run_req(serde_json::json!({
            "entry": "/big.vts",
            "files": { "/big.vts": big_vts }
        }));
        assert_eq!(big_resp["ok"], false, "{big_resp}");
        assert!(
            big_resp["error"]
                .as_str()
                .is_some_and(|e| e.contains("65536")),
            "{big_resp}"
        );

        assert!(is_typescript_source_path("/a.vts"));
        assert!(is_typescript_source_path("/A.VTS"));
        assert!(!is_typescript_source_path("/types.d.vts"));
        assert!(!is_typescript_source_path("/a.vjs"));

        let decl_resp = run_req(serde_json::json!({
            "entry": "/types.d.vts",
            "files": { "/types.d.vts": "export declare const x: number;\n" }
        }));
        assert_eq!(decl_resp["ok"], false, "{decl_resp}");
        assert!(
            decl_resp["error"]
                .as_str()
                .is_some_and(|e| e.contains("declaration files")),
            "{decl_resp}"
        );
    }

    #[test]
    fn native_web_platform_url_text_and_crypto_work_in_playground() {
        let resp = run_req(serde_json::json!({
            "entry": "/main.ts",
            "files": {
                "/main.ts": r#"
import assert from "vael:assert";
import * as fs from "vael:fs";

const bytes = new TextEncoder().encode("héllo");
assert(new TextDecoder().decode(bytes) === "héllo");

const u = new URL("https://example.com/dir/page?b=2&a=1#frag");
u.searchParams.set("a", "9");
u.searchParams.sort();
assert(u.search === "?a=9&b=2", `unexpected search: ${u.search}`);
assert(URL.canParse("https://example.com/ok") === true);
assert(URL.parse("not valid") === null);

let errCode = "";
try { new URL("https://example.com/\0"); } catch (e: any) { errCode = e.code; }
assert(errCode === "ERR_INVALID_URL");

fs.mkdirSync("/data");
fs.writeTextFileSync("/data/note.txt", "vfs-url-ok");
const fileUrl = new URL("file:///data/note.txt");
const OrigURL = URL;
delete (globalThis as any).URL;
assert(fs.readTextFileSync(fileUrl) === "vfs-url-ok");
let traps = 0;
const proxied = new Proxy(fileUrl, { get() { traps++; throw new Error("trap"); } });
let rejectedProxy = false;
try { fs.readTextFileSync(proxied as any); } catch (e) { rejectedProxy = e instanceof TypeError; }
assert(rejectedProxy && traps === 0);
assert(typeof OrigURL === "function");
assert(typeof (globalThis as any).fetch === "undefined");
console.log("wasm-web-platform-ok");
"#
            }
        }));
        assert_eq!(resp["ok"], true, "{resp}");
        assert_eq!(resp["stdout"], "wasm-web-platform-ok\n");
    }
}
