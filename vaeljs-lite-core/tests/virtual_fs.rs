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

const expectedExports = [
    "copyFile",
    "exists",
    "lstat",
    "mkdir",
    "readDir",
    "readFile",
    "readTextFile",
    "realpath",
    "remove",
    "rename",
    "stat",
    "writeFile",
    "writeFileAtomic",
    "writeTextFile",
];
const list = Vael.getBuiltInModulesList();
assert(list.includes("vael:fs"));
assert(!list.includes("vael:fs/acl"));
assert(Vael.getBuiltInModule("vael:fs/acl") === undefined);

const reg = Vael.getBuiltInModule("vael:fs");
assert(Object.isFrozen(reg));
assert(JSON.stringify(Object.keys(reg).sort()) === JSON.stringify(expectedExports));
assert(reg.readTextFile === fs.readTextFile);
assert(reg.lstat === fs.lstat);
assert(reg.realpath === fs.realpath);

fs.mkdir("/a/b", { recursive: true });
fs.writeTextFile("/a/b/one.txt", "alpha");
fs.writeTextFile("/a/b/one.txt", "-beta", { append: true });
fs.writeFileAtomic("/a/b/two.bin", new Uint8Array([1, 2, 3]));
fs.copyFile("/a/b/one.txt", "/a/b/copy.txt");
fs.rename("/a/b/copy.txt", "/a/b/moved.txt");

assert(fs.readTextFile("/a/b/moved.txt") === "alpha-beta");
assert(fs.readFile("/a/b/two.bin").byteLength === 3);
assert(fs.stat("/a/b").isDirectory === true);
assert(fs.lstat("/a/b").isDirectory === true);
assert(fs.stat("/a/b/moved.txt").size === 10);
assert(fs.lstat("/a/b/moved.txt").size === 10);
assert(fs.realpath("./a/b/moved.txt") === "/a/b/moved.txt");
assert(fs.readDir("/a/b").map((e) => e.name).join(",") === "moved.txt,one.txt,two.bin");

fs.remove("/a/b/two.bin");
assert(!fs.exists("/a/b/two.bin"));

// Reject trailing '/' and '/.' on file targets.
for (const badFileTarget of ["/a/b/moved.txt/", "/a/b/moved.txt/.", "/a/b/moved.txt/./"]) {
    for (const op of [
        () => fs.readTextFile(badFileTarget),
        () => fs.writeTextFile(badFileTarget, "x"),
        () => fs.writeFileAtomic(badFileTarget, "x"),
        () => fs.stat(badFileTarget),
        () => fs.lstat(badFileTarget),
        () => fs.realpath(badFileTarget),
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
            fs.readTextFile(bad);
        } catch (err) {
            errCode = err.code;
        }
        assert(errCode === "VAEL_FS_INVALID_PATH", `expected VAEL_FS_INVALID_PATH for ${JSON.stringify(bad)}, got ${errCode}`);
    }
    let missingCode = "";
    try {
        fs.readTextFile("/does-not-exist");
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
    files.insert(
        "/main.js".to_owned(),
        br#"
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
assert(Vael.getBuiltInModulesList().includes("vael:darwin/plist"));
assert(Vael.getBuiltInModule("vael:darwin/plist")?.isAvailable() === true);
assert(Vael.getBuiltInModulesList().includes("vael:win32/pe"));
assert(Vael.getBuiltInModule("vael:win32/pe")?.isAvailable() === false);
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
"#
        .to_vec(),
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
assert(vfs && vfs.readTextFile("/probe.txt") === "vfs-only");
assert(typeof process === "undefined", "node:process global must stay disabled in virtual-fs mode");

const ansi = Vael.getBuiltInModule("vael:ansi");
if (ansi) {
    assert(ansi.isColorEnabled() === false, "stdout TTY detection must stay false in virtual-fs mode when unforced");
}

for (const spec of [
    "vael:archive",
    "vael:exec",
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
import * as env from "vael:env";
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
        matches!(err, vaeljs_lite_core::Error::TypeScript { ref reason, .. } if reason.contains("enum is not supported")),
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
