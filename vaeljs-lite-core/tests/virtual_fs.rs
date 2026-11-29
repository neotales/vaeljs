//! Integration tests for `vaeljs-lite-core` sandbox bounds, stderr sink,
//! TTY override, and opt-in `virtual-fs` (`vael:fs` virtual module + loader).

use std::sync::{Arc, Mutex};

use vaeljs_lite_core::{Runtime, RuntimeOptions};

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
        Runtime::with_options(RuntimeOptions::new().with_interrupt_budget(1_000)).expect("rt");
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
        b"import { add } from '../shared/math.ts'; console.log(add(20, 22));".to_vec(),
    );
    files.insert(
        "/shared/math.ts".to_owned(),
        b"export function add(a: number, b: number): number { return a + b; }".to_vec(),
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
    assert_eq!(
        String::from_utf8(stdout.lock().unwrap().clone()).unwrap(),
        "42\n"
    );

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

#[cfg(all(
    feature = "virtual-fs",
    not(feature = "vael-fs"),
    feature = "vael-assert"
))]
#[test]
fn virtual_vael_fs_surface_and_hardening() {
    use std::collections::BTreeMap;

    let mut files = BTreeMap::new();
    files.insert(
        "/main.js".to_owned(),
        br#"
import * as fs from "vael:fs";
import assert from "vael:assert";

assert(Vael.getBuiltInModulesList().includes("vael:fs"));
const reg = Vael.getBuiltInModule("vael:fs");
assert(Object.isFrozen(reg));
assert(reg.readTextFile === fs.readTextFile);
assert(fs.cwd() === "/");

fs.mkdir("/a/b", { recursive: true });
fs.writeTextFile("/a/b/one.txt", "alpha");
fs.appendFile("/a/b/one.txt", "-beta");
fs.writeFileAtomic("/a/b/two.bin", new Uint8Array([1, 2, 3]));
fs.copyFile("/a/b/one.txt", "/a/b/copy.txt");
fs.rename("/a/b/copy.txt", "/a/b/moved.txt");

assert(fs.readTextFile("/a/b/moved.txt") === "alpha-beta");
assert(fs.readFile("/a/b/two.bin").byteLength === 3);
assert(fs.stat("/a/b").isDirectory === true);
assert(fs.stat("/a/b/moved.txt").size === 10);
assert(fs.readDir("/a/b").map((e) => e.name).join(",") === "moved.txt,one.txt,two.bin");

fs.remove("/a/b/two.bin");
assert(!fs.exists("/a/b/two.bin"));

for (const bad of ["", "/a\0b", "../secret", "/a/../b"]) {
    let errCode = "";
    try {
        fs.readTextFile(bad);
    } catch (err) {
        assert(err instanceof fs.FsError);
        errCode = err.code;
    }
    assert(errCode === "VAEL_FS_INVALID_PATH", `expected VAEL_FS_INVALID_PATH for ${JSON.stringify(bad)}, got ${errCode}`);
}

let missingCode = "";
try {
    fs.readTextFile("/does-not-exist");
} catch (err) {
    assert(err instanceof fs.FsError);
    missingCode = err.code;
}
assert(missingCode === "VAEL_FS_NOT_FOUND");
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
