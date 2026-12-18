//! Tests for the embedding API, driven through `Runtime` rather than the binary.

use std::fs;

use vaeljs_lite_core::{Error, Runtime};

fn write(dir: &tempfile::TempDir, name: &str, source: &str) -> std::path::PathBuf {
    let path = dir.path().join(name);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create module directory");
    }
    fs::write(&path, source).expect("write source");
    path
}

#[test]
fn embedded_runtime_runs_a_module_file() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = write(
        &dir,
        "main.js",
        r#"
const value = "embedded";
if (value !== "embedded") throw new Error("value changed");
console.log(value);
"#,
    );

    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&file).expect("run file");
}

#[test]
fn regexp_v_accepts_hyphen_outside_sets() {
    Runtime::new()
        .unwrap()
        .run_source(
            "regexp-hyphen.js",
            r#"
if (!/-256(?:color)?$/iv.test("x-256color")) throw Error("literal hyphen");
if (!new RegExp("-256(?:color)?$", "iv").test("x-256COLOR")) {
    throw Error("constructor hyphen");
}
"#,
        )
        .unwrap();
}

#[test]
fn regexp_v_accepts_doubled_punctuation_outside_sets() {
    Runtime::new()
        .unwrap()
        .run_source(
            "regexp-punctuation.js",
            r#"if (!/^!!$/v.test("!!")) throw Error("literal !!");"#,
        )
        .unwrap();
}

#[test]
fn regexp_v_still_enforces_class_rules_and_leaves_u_unchanged() {
    Runtime::new()
        .unwrap()
        .run_source(
            "regexp-classes.js",
            r#"
for (const source of ["[!!]", "[-]"]) {
    try {
        new RegExp(source, "v");
        throw Error(`accepted invalid /${source}/v`);
    } catch (error) {
        if (!(error instanceof SyntaxError)) throw error;
    }
}
const subtraction = /^[\p{ASCII}--[0-9]]$/v;
const intersection = /^[[a-z]&&[aeiou]]$/v;
if (!subtraction.test("A") || subtraction.test("5") || subtraction.test("é")) {
    throw Error("set subtraction");
}
if (!intersection.test("a") || intersection.test("b") || intersection.test("A")) {
    throw Error("set intersection");
}
if (!/[\-]/v.test("-")) throw Error("escaped class hyphen");
if (!/[-!!]/u.test("-") || !/[!!]/u.test("!") || !/^-!!$/u.test("-!!")) {
    throw Error("changed Unicode-mode parsing");
}
"#,
        )
        .unwrap();
}

#[test]
fn console_handles_lone_surrogates_in_all_feature_builds() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "surrogate.js",
            r#"
console.log("a\uD800b");
console.error("x\uDFFFy");
"#,
        )
        .expect("lone surrogate console output must succeed");
}

#[cfg(feature = "vael-chars")]
fn expected_list() -> (String, usize) {
    let mut entries = Vec::new();
    if cfg!(feature = "vael-ansi") {
        entries.push(r#""vael:ansi""#);
    }
    if cfg!(feature = "vael-archive") {
        entries.push(r#""vael:archive""#);
    }
    if cfg!(feature = "vael-assert") {
        entries.push(r#""vael:assert""#);
    }
    if cfg!(feature = "vael-chars") {
        entries.push(r#""vael:chars""#);
    }
    if cfg!(feature = "vael-concurrency") {
        entries.push(r#""vael:concurrency""#);
    }
    if cfg!(all(
        feature = "vael-config",
        feature = "config-keepass",
        not(target_arch = "wasm32")
    )) {
        entries.push(r#""vael:config""#);
        entries.push(r#""vael:config/dotenv""#);
        entries.push(r#""vael:config/env""#);
        entries.push(r#""vael:config/json""#);
        entries.push(r#""vael:config/jsonc""#);
        entries.push(r#""vael:config/keepass""#);
        entries.push(r#""vael:config/map""#);
        entries.push(r#""vael:config/toml""#);
        entries.push(r#""vael:config/yaml""#);
    } else if cfg!(feature = "vael-config") {
        entries.push(r#""vael:config""#);
        entries.push(r#""vael:config/dotenv""#);
        entries.push(r#""vael:config/env""#);
        entries.push(r#""vael:config/json""#);
        entries.push(r#""vael:config/jsonc""#);
        entries.push(r#""vael:config/map""#);
        entries.push(r#""vael:config/toml""#);
        entries.push(r#""vael:config/yaml""#);
    }
    if cfg!(feature = "vael-console") {
        entries.push(r#""vael:console""#);
    }
    if cfg!(feature = "vael-crypto") {
        entries.push(r#""vael:crypto""#);
    }
    if cfg!(all(feature = "vael-darwin", not(target_arch = "wasm32"))) {
        entries.push(r#""vael:darwin/keychain""#);
        entries.push(r#""vael:darwin/launchd""#);
    }
    if cfg!(any(feature = "vael-darwin", feature = "vael-darwin-plist")) {
        entries.push(r#""vael:darwin/plist""#);
    }
    if cfg!(feature = "vael-db") {
        entries.push(r#""vael:db""#);
        entries.push(r#""vael:db/migrate""#);
    }
    if cfg!(feature = "vael-dotenv") {
        entries.push(r#""vael:dotenv""#);
    }
    if cfg!(feature = "vael-error") {
        entries.push(r#""vael:error""#);
    }
    if cfg!(feature = "vael-exec") {
        entries.push(r#""vael:exec""#);
        entries.push(r#""vael:exec/script""#);
        entries.push(r#""vael:exec/sh""#);
        entries.push(r#""vael:exec/bash""#);
        entries.push(r#""vael:exec/pwsh""#);
        entries.push(r#""vael:exec/powershell""#);
        entries.push(r#""vael:exec/cmd""#);
        entries.push(r#""vael:exec/python""#);
        entries.push(r#""vael:exec/uv""#);
        entries.push(r#""vael:exec/node""#);
        entries.push(r#""vael:exec/deno""#);
        entries.push(r#""vael:exec/bun""#);
        entries.push(r#""vael:exec/go""#);
        entries.push(r#""vael:exec/dotnet""#);
        entries.push(r#""vael:exec/ruby""#);
    }
    if cfg!(feature = "vael-fetch") {
        entries.push(r#""vael:fetch""#);
    }
    if cfg!(feature = "vael-fmt") {
        entries.push(r#""vael:fmt""#);
        entries.push(r#""vael:fmt/bytes""#);
        entries.push(r#""vael:fmt/duration""#);
        entries.push(r#""vael:fmt/inspect""#);
        entries.push(r#""vael:fmt/printf""#);
        entries.push(r#""vael:fmt/strip-ansi-code""#);
    }
    if cfg!(all(feature = "vael-freebsd", not(target_arch = "wasm32"))) {
        entries.push(r#""vael:freebsd/jails""#);
        entries.push(r#""vael:freebsd/rc""#);
    }
    if cfg!(feature = "vael-fs") {
        entries.push(r#""vael:fs""#);
        entries.push(r#""vael:fs/acl""#);
    }
    if cfg!(feature = "vael-html") {
        entries.push(r#""vael:html""#);
    }
    // Registered only off wasm32, matching `vael.rs` list construction.
    if cfg!(all(feature = "vael-keepass", not(target_arch = "wasm32"))) {
        entries.push(r#""vael:keepass""#);
    }
    if cfg!(all(feature = "vael-linux", not(target_arch = "wasm32"))) {
        entries.push(r#""vael:linux/keyring""#);
        entries.push(r#""vael:linux/libsecret""#);
        entries.push(r#""vael:linux/mounts""#);
        entries.push(r#""vael:linux/systemd""#);
    }
    if cfg!(feature = "vael-log") {
        entries.push(r#""vael:log""#);
    }
    if cfg!(all(feature = "vael-log", not(target_arch = "wasm32"))) {
        entries.push(r#""vael:log/file""#);
    }
    if cfg!(feature = "vael-log") {
        entries.push(r#""vael:log/json""#);
    }
    if cfg!(feature = "vael-metrics") {
        entries.push(r#""vael:metrics""#);
    }
    if cfg!(feature = "vael-os") {
        entries.push(r#""vael:os""#);
        entries.push(r#""vael:os/dirs""#);
        if cfg!(feature = "vael-env") {
            entries.push(r#""vael:os/env""#);
        }
        if cfg!(all(
            feature = "vael-os-facades",
            not(target_arch = "wasm32")
        )) {
            entries.push(r#""vael:os/keyring""#);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            entries.push(r#""vael:os/proc""#);
            entries.push(r#""vael:os/release""#);
            if cfg!(feature = "vael-os-facades") {
                entries.push(r#""vael:os/service""#);
            }
            entries.push(r#""vael:os/signals""#);
            entries.push(r#""vael:os/sysinfo""#);
            entries.push(r#""vael:os/user""#);
        }
    } else {
        if cfg!(feature = "vael-env") {
            entries.push(r#""vael:os/env""#);
        }
        if cfg!(all(
            feature = "vael-os-facades",
            not(target_arch = "wasm32")
        )) {
            entries.push(r#""vael:os/keyring""#);
            entries.push(r#""vael:os/service""#);
        }
    }
    if cfg!(all(feature = "vael-otel", not(target_arch = "wasm32"))) {
        entries.push(r#""vael:otel""#);
    }
    if cfg!(feature = "vael-path") {
        entries.push(r#""vael:path""#);
    }
    if cfg!(feature = "vael-resilience") {
        entries.push(r#""vael:resilience""#);
        entries.push(r#""vael:resilience/http""#);
    }
    if cfg!(feature = "vael-results") {
        entries.push(r#""vael:results""#);
    }
    if cfg!(feature = "vael-s3") {
        entries.push(r#""vael:s3""#);
    }
    if cfg!(feature = "vael-slices") {
        entries.push(r#""vael:slices""#);
    }
    if cfg!(feature = "vael-ssh") {
        entries.push(r#""vael:ssh""#);
    }
    if cfg!(all(feature = "vael-stdio", not(target_arch = "wasm32"))) {
        entries.push(r#""vael:stdio""#);
    }
    if cfg!(feature = "vael-strings") {
        entries.push(r#""vael:strings""#);
    }
    if cfg!(feature = "vael-template") {
        entries.push(r#""vael:template""#);
    }
    if cfg!(feature = "vael-test") {
        entries.push(r#""vael:test""#);
    }
    if cfg!(feature = "vael-trace") {
        entries.push(r#""vael:trace""#);
    }
    if cfg!(all(feature = "vael-unix", not(target_arch = "wasm32"))) {
        entries.push(r#""vael:unix/rlimit""#);
        entries.push(r#""vael:unix/signals""#);
        entries.push(r#""vael:unix/user""#);
    }
    if cfg!(feature = "vael-uuid") {
        entries.push(r#""vael:uuid""#);
        entries.push(r#""vael:uuid/v4""#);
        entries.push(r#""vael:uuid/v7""#);
    }
    if cfg!(all(feature = "vael-win32", not(target_arch = "wasm32"))) {
        entries.push(r#""vael:win32/accounts""#);
        entries.push(r#""vael:win32/cred""#);
        entries.push(r#""vael:win32/env""#);
    }
    if cfg!(any(feature = "vael-win32", feature = "vael-win32-pe")) {
        entries.push(r#""vael:win32/pe""#);
    }
    if cfg!(all(feature = "vael-win32", not(target_arch = "wasm32"))) {
        entries.push(r#""vael:win32/registry""#);
        entries.push(r#""vael:win32/scheduler""#);
        entries.push(r#""vael:win32/service""#);
        entries.push(r#""vael:win32/shortcut""#);
    }
    (format!("[{}]", entries.join(", ")), entries.len())
}

#[cfg(feature = "vael-chars")]
#[test]
fn vael_reports_the_lite_engine_and_the_canonical_shared_module() {
    let mut runtime = Runtime::new().expect("runtime");
    let source = r#"
const list = Vael.getBuiltInModulesList();
if (Vael.engine !== "vael-lite") throw new Error(`engine: ${Vael.engine}`);
if (!Array.isArray(list)) throw new Error("module list is not an array");
if (JSON.stringify(list.filter((s) => !s.startsWith("node:"))) !== JSON.stringify(__EXPECTED_LIST__)) {
    throw new Error(`unexpected module list: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModulesList() !== list) {
    throw new Error("repeated calls returned different arrays");
}
if (Object.isFrozen(list) !== true) throw new Error("module list is not frozen");
if (Object.isExtensible(list) !== false) throw new Error("module list is extensible");
if (Object.isFrozen(Vael) !== true) throw new Error("Vael is not frozen");

const chars = Vael.getBuiltInModule("vael:chars");
if (chars === undefined || typeof chars !== "object") {
    throw new Error("the canonical chars module is missing");
}
if (Object.isFrozen(chars) !== true) throw new Error("chars is not frozen");
if (Vael.getBuiltInModule("vael:chars") !== chars) {
    throw new Error("repeated chars lookups returned different objects");
}

for (const name of [
    "age", "ansi", "assert", "chars", "console", "cron", "crypto", "fmt",
    "fmt/bytes", "fmt/duration", "fmt/inspect", "fmt/printf",
    "fmt/strip-ansi-code", "os", "path", "slices", "ssh", "stdio", "strings",
    "test", "uuid", "uuid/v4", "uuid/v7", "vael:age", "vael:cron",
    "vael:fmt/unknown", "node:unknown", "NODE:fs", "fs", "", "__proto__",
    "constructor", "vael:ansi?x", "vael:ansi#x", "vael:chars?x", "vael:chars#x",
    "vael:fmt?x", "vael:fmt#x",
]) {
    if (Vael.getBuiltInModule(name) !== undefined) {
        throw new Error(`Vael claimed ${name}`);
    }
}
let badNameThrew = false;
try {
    Vael.getBuiltInModule(1);
} catch (error) {
    badNameThrew = error instanceof TypeError;
}
if (!badNameThrew) throw new Error("a non-string name did not throw TypeError");

const descriptor = Object.getOwnPropertyDescriptor(globalThis, "Vael");
if (!descriptor) throw new Error("Vael is not an own global property");
if (descriptor.writable !== false) throw new Error("Vael is writable");
if (descriptor.enumerable !== false) throw new Error("Vael is enumerable");
if (descriptor.configurable !== false) throw new Error("Vael is configurable");
const engine = Object.getOwnPropertyDescriptor(Vael, "engine");
if (!engine) throw new Error("engine is not an own property");
if (engine.writable !== false) throw new Error("engine is writable");
if (engine.configurable !== false) throw new Error("engine is configurable");

let mutationThrew = false;
try {
    list.push("age");
} catch (error) {
    mutationThrew = error instanceof TypeError;
}
if (!mutationThrew) throw new Error("a list mutation did not throw TypeError");
if (list.filter((s) => !s.startsWith("node:")).length !== __EXPECTED_LENGTH__) {
    throw new Error("the module list changed");
}
"#;
    let (list_json, list_len) = expected_list();
    let source = source
        .replace("__EXPECTED_LIST__", &list_json)
        .replace("__EXPECTED_LENGTH__", &list_len.to_string());
    runtime
        .run_source("memory.js", &source)
        .expect("Vael introspection");
}

#[test]
fn vael_lookup_uses_the_intrinsic_type_error_after_a_global_replacement() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "memory.js",
            r#"
const IntrinsicTypeError = TypeError;
let substitutedCalls = 0;
globalThis.TypeError = function (...args) {
    substitutedCalls += 1;
    return new IntrinsicTypeError(`substituted:${args.length}`);
};

let caught;
try {
    Vael.getBuiltInModule(1);
} catch (error) {
    caught = error;
}

if (substitutedCalls !== 0) throw new Error("the substituted TypeError ran");
if (!(caught instanceof IntrinsicTypeError)) throw new Error("not the intrinsic TypeError");
if (caught.message !== "module name must be a string") {
    throw new Error(`message: ${caught.message}`);
}
"#,
        )
        .expect("intrinsic TypeError");
}

#[test]
fn relative_static_imports_resolve_from_the_entry_file() {
    let dir = tempfile::tempdir().expect("temp dir");
    write(
        &dir,
        "greet.js",
        "export function greet(name) { return `hello, ${name}`; }\n",
    );
    let main = write(
        &dir,
        "nested/main.js",
        r#"
import { greet } from "../greet.js";

if (greet("world") !== "hello, world") throw new Error(greet("world"));
"#,
    );

    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&main).expect("relative import");
}

#[test]
fn dynamic_imports_use_the_same_loader() {
    let dir = tempfile::tempdir().expect("temp dir");
    write(&dir, "value.js", "export default 41;\n");
    let main = write(
        &dir,
        "main.js",
        r#"
const value = (await import("./value.js")).default;
if (value !== 41) throw new Error(`dynamic import returned ${value}`);
"#,
    );

    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&main).expect("dynamic import");
}

#[test]
fn top_level_await_settles_from_the_job_queue() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = write(
        &dir,
        "main.js",
        r#"
const value = await Promise.resolve(7);
if (value !== 7) throw new Error(`await returned ${value}`);
"#,
    );

    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&file).expect("top-level await");
}

#[test]
fn queued_jobs_run_after_the_entry_settles() {
    let mut runtime = Runtime::new().expect("runtime");
    let error = runtime
        .run_source(
            "memory.js",
            r#"
Promise.resolve().then(() => {
    Promise.reject(new Error("queued job ran"));
});
"#,
        )
        .expect_err("queued rejection");
    let Error::UnhandledRejection { details, .. } = error else {
        panic!("expected an unhandled rejection, got {error:?}");
    };
    assert!(details.contains("queued job ran"), "{details}");
}

#[test]
fn unawaited_dynamic_import_is_drained() {
    let dir = tempfile::tempdir().expect("temp dir");
    write(&dir, "child.js", "throw new Error('dynamic child ran');\n");
    let main = write(&dir, "main.js", "import('./child.js');\n");

    let mut runtime = Runtime::new().expect("runtime");
    let error = runtime.run_file(&main).expect_err("import rejection");
    let Error::UnhandledRejection { details, .. } = error else {
        panic!("expected an unhandled rejection, got {error:?}");
    };
    assert!(details.contains("dynamic child ran"), "{details}");
}

#[test]
fn unhandled_rejections_are_reported_with_their_cause() {
    let mut runtime = Runtime::new().expect("runtime");
    let error = runtime
        .run_source("memory.js", "Promise.reject(new Error('not handled'));\n")
        .expect_err("unhandled rejection");
    let Error::UnhandledRejection { count, details, .. } = error else {
        panic!("expected an unhandled rejection, got {error:?}");
    };
    assert_eq!(count, 1);
    assert!(details.contains("not handled"), "{details}");
}

#[test]
fn a_rejection_handled_later_is_not_reported() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "memory.js",
            r#"
const rejected = Promise.reject(new Error("handled later"));
Promise.resolve().then(() => rejected.catch(() => {}));
"#,
        )
        .expect("late handler");
}

#[test]
fn a_nonconverging_job_queue_fails_closed() {
    let mut runtime = Runtime::new().expect("runtime");
    let error = runtime
        .run_source(
            "memory.js",
            r#"
function again() {
    Promise.resolve().then(again);
}
again();
"#,
        )
        .expect_err("nonconverging queue");
    assert!(
        matches!(error, Error::NonConvergingJobs { jobs, .. } if jobs == 100_000),
        "{error:?}"
    );
}

#[cfg(feature = "node-compat")]
#[test]
fn a_throwing_queued_job_fails() {
    let mut runtime = Runtime::new().expect("runtime");
    let error = runtime
        .run_source(
            "memory.js",
            "queueMicrotask(() => { throw new Error('microtask boom'); });\n",
        )
        .expect_err("throwing job");
    let Error::Module { message, .. } = error else {
        panic!("expected a module error, got {error:?}");
    };
    assert!(
        message.contains("uncaught exception in queued job"),
        "{message}"
    );
    assert!(message.contains("microtask boom"), "{message}");
}

#[test]
fn run_source_resolves_relative_imports_from_an_absolute_identity() {
    let dir = tempfile::tempdir().expect("temp dir");
    write(&dir, "child.js", "console.log('child loaded');\n");
    let identity = dir.path().join("memory.js");
    let identity = identity.to_str().expect("UTF-8 path");

    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(identity, "import './child.js';\n")
        .expect("relative import from in-memory entry");
}

#[test]
fn javascript_errors_are_reported() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = write(&dir, "main.js", "throw new Error('boom');\n");

    let mut runtime = Runtime::new().expect("runtime");
    let error = runtime.run_file(&file).expect_err("throwing module");
    let Error::Module { message, .. } = error else {
        panic!("expected a module error, got {error:?}");
    };
    assert!(message.contains("boom"), "{message}");
}

#[test]
fn missing_files_are_reported_before_evaluation() {
    let dir = tempfile::tempdir().expect("temp dir");
    let missing = dir.path().join("missing.js");

    let mut runtime = Runtime::new().expect("runtime");
    let error = runtime.run_file(&missing).expect_err("missing file");
    assert!(matches!(error, Error::Entry { .. }), "{error:?}");

    // A preflight failure does not consume the runtime.
    let file = write(&dir, "main.js", "export default 1;\n");
    runtime.run_file(&file).expect("runtime still usable");
}

#[test]
fn commonjs_entries_are_rejected_with_the_shared_reason() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = write(&dir, "old.cjs", "module.exports = 1;\n");

    let mut runtime = Runtime::new().expect("runtime");
    let error = runtime.run_file(&file).expect_err("commonjs");
    let Error::UnsupportedEntry { reason, .. } = error else {
        panic!("expected an unsupported entry, got {error:?}");
    };
    assert!(
        reason.contains(".cjs extension is not supported"),
        "{reason}"
    );
}

#[cfg(not(feature = "typescript"))]
#[test]
fn typescript_entries_are_rejected_when_feature_is_disabled() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = write(&dir, "main.ts", "const value: number = 1;\n");

    let mut runtime = Runtime::new().expect("runtime");
    let error = runtime.run_file(&file).expect_err("typescript");
    let Error::UnsupportedEntry { reason, .. } = error else {
        panic!("expected an unsupported entry, got {error:?}");
    };
    assert!(
        reason.contains("TypeScript is not enabled in this build"),
        "{reason}"
    );
}

#[cfg(not(feature = "typescript"))]
#[test]
fn imported_typescript_is_rejected_when_feature_is_disabled() {
    let dir = tempfile::tempdir().expect("temp dir");
    write(&dir, "value.ts", "export default 1;\n");
    let main = write(&dir, "main.js", "import value from './value.ts';\n");

    let mut runtime = Runtime::new().expect("runtime");
    let error = runtime.run_file(&main).expect_err("typescript import");
    let Error::Module { message, .. } = error else {
        panic!("expected a module error, got {error:?}");
    };
    assert!(
        message.contains("TypeScript is not enabled in this build"),
        "{message}"
    );
}

#[cfg(feature = "typescript")]
#[test]
fn runs_erasable_typescript() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = write(
        &dir,
        "main.ts",
        r#"
interface Point {
    x: number;
    y: number;
}

type Pair<T> = [T, T];

class Counter {
    #count: number = 0;
    step(by: number): number {
        this.#count += by;
        return this.#count;
    }
}

function sum(values: number[]): number {
    return values.reduce((total, value) => total + value, 0);
}

function pick(value: number): number;
function pick(value: string): string;
function pick(value: unknown): unknown {
    return value;
}

const identity = <T,>(value: T): T => value;
const point: Point = { x: 1, y: 2 };
const pair: Pair<number> = [point.x, point.y];
const upper = ("value" as string satisfies string).toUpperCase();
const maybe: number | undefined = pair[0];
const definite: number = maybe! + sum(pair);
const optional = (value?: string): string => value ?? "none";

if (upper !== "VALUE") throw new Error("as/satisfies failed");
if (definite !== 4) throw new Error(`non-null or sum failed: ${definite}`);
if (optional() !== "none") throw new Error("optional parameter failed");
if (identity(7) !== 7) throw new Error("generic arrow failed");
if (pick("x") !== "x") throw new Error("overload failed");
if (new Counter().step(2) !== 2) throw new Error("class field types failed");
const loaded = await Promise.resolve(identity("done"));
if (loaded !== "done") throw new Error("top-level await failed");
"#,
    );

    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&file).expect("erasable TypeScript");
}

#[cfg(feature = "typescript")]
#[test]
fn typescript_is_not_type_checked() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = write(
        &dir,
        "unchecked.ts",
        r#"
const value: number = "text";
const missing = undefined as unknown as string;
if (typeof value !== "string") throw new Error("the value changed");
if (missing !== undefined) throw new Error("the cast added a value");
"#,
    );

    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_file(&file)
        .expect("a type error must not stop the program");
}

#[cfg(feature = "typescript")]
#[test]
fn rejects_typescript_that_needs_a_transform() {
    let dir = tempfile::tempdir().expect("temp dir");
    let cases = [
        ("enum.ts", "enum Color { Red }\n", "Unsupported syntax"),
        (
            "namespace.ts",
            "namespace N { export const x = 1; }\n",
            "Unsupported syntax",
        ),
        (
            "parameter.ts",
            "class A { constructor(private x: number) {} }\n",
            "Unsupported syntax",
        ),
        (
            "equals.ts",
            "import value = require(\"./value.js\");\n",
            "Unsupported syntax",
        ),
        ("assignment.ts", "export = 1;\n", "Unsupported syntax"),
        (
            "angle.ts",
            "const value = <number>1;\n",
            "Unsupported syntax",
        ),
        (
            "decorator.ts",
            "function dec() {}\n@dec class A {}\n",
            "valid TypeScript",
        ),
    ];

    for (name, source, expected) in cases {
        let file = write(&dir, name, source);
        let mut runtime = Runtime::new().expect("runtime");
        let error = runtime
            .run_file(&file)
            .expect_err("construct must be refused");
        match error {
            Error::TypeScript {
                path: error_path,
                reason,
            } => {
                assert_eq!(error_path, file);
                assert!(reason.contains(expected), "{name}: {reason}");
            }
            other => panic!("{name}: unexpected error: {other:?}"),
        }
    }
}

#[cfg(feature = "typescript")]
#[test]
fn reports_invalid_typescript_with_a_position() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = write(&dir, "invalid.ts", "const value: = 1;\n");

    let mut runtime = Runtime::new().expect("runtime");
    let error = runtime
        .run_file(&file)
        .expect_err("invalid syntax must fail");

    match error {
        Error::TypeScript { path, reason } => {
            assert_eq!(path, file);
            assert!(reason.contains("SyntaxError"), "{reason}");
            assert!(reason.contains("invalid.ts:1:"), "{reason}");
            assert!(reason.contains("const value: = 1;"), "{reason}");
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[cfg(feature = "typescript")]
#[test]
fn a_typescript_strip_error_leaves_the_runtime_unused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let broken = write(&dir, "broken.ts", "enum E { A }\n");
    let valid = write(&dir, "valid.js", "console.log(\"valid\");\n");

    let mut runtime = Runtime::new().expect("runtime");
    let error = runtime
        .run_file(&broken)
        .expect_err("unsupported TypeScript must fail");
    assert!(matches!(error, Error::TypeScript { .. }), "{error:?}");

    runtime
        .run_file(&valid)
        .expect("the runtime is usable after a strip failure");
}

#[test]
fn rejects_jsx_commonjs_typescript_and_declarations() {
    let dir = tempfile::tempdir().expect("temp dir");
    let cases = [
        ("view.tsx", "export const x = <div />;\n", "JSX and TSX"),
        ("view.jsx", "export const x = <div />;\n", "JSX and TSX"),
        (
            "old.cts",
            "export = 1;\n",
            "CommonJS TypeScript (.cts) is not supported",
        ),
        (
            "types.d.ts",
            "export declare const x: number;\n",
            "declaration files",
        ),
        (
            "types.d.mts",
            "export declare const x: number;\n",
            "declaration files",
        ),
        (
            "types.d.cts",
            "export declare const x: number;\n",
            "declaration files",
        ),
        (
            "types.d.vts",
            "export declare const x: number;\n",
            "declaration files",
        ),
    ];

    for (name, source, expected) in cases {
        let path = write(&dir, name, source);
        let mut runtime = Runtime::new().expect("runtime");
        let error = runtime.run_file(&path).expect_err("file must be refused");
        match error {
            Error::UnsupportedEntry { reason, .. } => {
                assert!(reason.contains(expected), "{name}: {reason}");
            }
            other => panic!("{name}: unexpected error: {other:?}"),
        }
    }
}

#[cfg(feature = "typescript")]
#[test]
fn imports_mix_typescript_and_javascript() {
    let dir = tempfile::tempdir().expect("temp dir");
    write(&dir, "lib/offset.mjs", "export const OFFSET = 3;\n");
    write(
        &dir,
        "lib/shapes.ts",
        r#"
import { OFFSET } from "./offset.mjs";
export interface Circle {
    radius: number;
}
export function area(radius: number): number {
    return radius * radius + OFFSET;
}
"#,
    );
    write(
        &dir,
        "lib/dynamic.mts",
        r#"
export const twice = (n: number): number => n * 2;
export const label: string = "mts";
"#,
    );
    let ts_main = write(
        &dir,
        "main.ts",
        r#"
import type { Circle } from "./lib/shapes.ts";
import type { NeverLoaded } from "./missing.d.ts";
import { area } from "./lib/shapes.ts";
const dynamic = await import("./lib/dynamic.mts");
const c: Circle = { radius: 3 };
const check = area(c.radius) + dynamic.twice(21);
if (check !== 54 || dynamic.label !== "mts") {
    throw new Error(`unexpected result: ${check} ${dynamic.label}`);
}
"#,
    );
    let js_main = write(
        &dir,
        "entry.js",
        r#"
import { area } from "./lib/shapes.ts";
const dynamic = await import("./lib/dynamic.mts");
if (area(4) !== 19 || dynamic.twice(5) !== 10) {
    throw new Error("JS -> TS/MTS import failed");
}
"#,
    );

    let mut ts_runtime = Runtime::new().expect("runtime");
    ts_runtime
        .run_file(&ts_main)
        .expect("TS -> TS/MJS/MTS imports");

    let mut js_runtime = Runtime::new().expect("runtime");
    js_runtime.run_file(&js_main).expect("JS -> TS/MTS imports");
}

#[cfg(feature = "typescript")]
#[test]
fn an_imported_typescript_error_names_the_module() {
    let dir = tempfile::tempdir().expect("temp dir");
    write(&dir, "bad.ts", "export enum Color { Red }\n");
    let main = write(&dir, "main.js", "import { Color } from './bad.ts';\n");

    let mut runtime = Runtime::new().expect("runtime");
    let error = runtime
        .run_file(&main)
        .expect_err("an import that cannot be stripped must fail");
    let Error::Module { message, .. } = error else {
        panic!("expected Error::Module, got {error:?}");
    };
    assert!(message.contains("Unsupported syntax"), "{message}");
    assert!(message.contains("bad.ts"), "{message}");
}

#[cfg(feature = "typescript")]
#[test]
fn typescript_stack_traces_preserve_line_and_column_numbers() {
    let dir = tempfile::tempdir().expect("temp dir");
    let ts_file = write(
        &dir,
        "trace.ts",
        concat!(
            "interface Ignored {\n",
            "    id: string;\n",
            "}\n",
            "function fail(input: Ignored): never {\n",
            "    const tag: string = input.id; throw new Error(`boom:${tag}`);\n",
            "}\n",
            "const item: Ignored = { id: 'x' };\n",
            "try {\n",
            "    fail(item);\n",
            "} catch (error: unknown) {\n",
            "    const stack = (error as Error).stack ?? '';\n",
            "    if (!stack.includes('trace.ts:5:') || !stack.includes('trace.ts:9:')) {\n",
            "        throw new Error(`unexpected stack: ${stack}`);\n",
            "    }\n",
            "    // `: string` before `throw new Error(...)` must remain spaces so the column stays >= 40.\n",
            "    const match = /trace\\.ts:5:(\\d+)/.exec(stack);\n",
            "    if (!match || Number(match[1]) < 40) {\n",
            "        throw new Error(`column shifted in stack: ${stack}`);\n",
            "    }\n",
            "}\n",
        ),
    );

    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_file(&ts_file)
        .expect("stack trace line and column numbers must be preserved");
}

#[test]
fn bare_specifiers_are_rejected() {
    let dir = tempfile::tempdir().expect("temp dir");
    let main = write(&dir, "main.js", "import value from 'lodash';\n");

    let mut runtime = Runtime::new().expect("runtime");
    let error = runtime.run_file(&main).expect_err("bare specifier");
    let Error::Module { message, .. } = error else {
        panic!("expected a module error, got {error:?}");
    };
    assert!(message.contains("bare module specifiers"), "{message}");
}

#[test]
fn a_runtime_runs_one_entry() {
    let dir = tempfile::tempdir().expect("temp dir");
    let first = write(&dir, "first.js", "export default 1;\n");
    let second = write(&dir, "second.js", "export default 2;\n");

    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&first).expect("first entry");
    let error = runtime.run_file(&second).expect_err("second entry");
    assert!(matches!(error, Error::RuntimeConsumed), "{error:?}");
}

#[test]
fn run_source_accepts_in_memory_modules() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source("memory.js", "export default 1;\n")
        .expect("in-memory module");
}

#[cfg(all(feature = "vael-assert", feature = "vael-test"))]
#[test]
fn run_tests_reports_sync_async_failure_pending_and_unhandled() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "memory.js",
            r#"
import test from "vael:test";
import assert from "vael:assert";

test("sync pass", () => assert.equals(1 + 1, 2));
test("async pass", async () => {
    await Promise.resolve();
    assert.equals(2 + 2, 4);
});
test("sync fail", () => assert.equals(1, 2));
test("pending case");
test("unhandled", () => {
    Promise.reject(new Error("unhandled in lite test"));
});
"#,
        )
        .expect("run source");
    let report = runtime.run_tests().expect("run tests");
    assert_eq!(report.total, 5);
    assert_eq!(report.passed, 3);
    assert_eq!(report.failed, 1);
    assert_eq!(report.pending, 1);
    assert_eq!(report.unhandled, 1);
    assert_eq!(report.unsettled, 0);
    assert!(!report.all_passed());
    assert!(
        report
            .failures
            .iter()
            .any(|line| line.contains("unhandled in lite test")),
        "{:?}",
        report.failures
    );
}

#[cfg(feature = "vael-test")]
#[test]
fn test_drain_failure_rejects_with_vael_test_drain_failed() {
    // Load-bearing regression test for the fail-closed drain: when the
    // host timer creation fails (simulated V8 timer failure) and there
    // is no `flushUnhandledRejections` hook to synchronously deliver
    // queued rejections, neither the `testDrain` path nor the
    // `testSettle` path may silently finish and report success. Both
    // must reject with `VAEL_TEST_DRAIN_FAILED`. With no flush hook,
    // the non-settle `testDrain` chains two timers: `settle: false`
    // fails on the 1st `createTimer` call (Timer #1 in `testDrain`)
    // and, separately, on the 2nd (Timer #2 scheduled synchronously
    // inside Timer #1's callback). The settle path keeps its exact
    // single 1 ms timer per round (`twoTick === false`): `settle: true`
    // lets Timer #1 in the first settle round succeed and fails on
    // the 2nd (inside `testSettle`'s idle probe, which already chains
    // a second host-timer turn after that drain), proving the settle
    // guard itself is exercised rather than short-circuited by the
    // drain. The mock's `Promise.resolve().then(callback)` dispatch
    // crosses both chained timers cleanly as microtasks.
    //
    // The mock host matches the exact contract used in
    // `vaeljs-core/src/builtins.rs` for `vael:test`: a frozen
    // null-prototype `makeBag` host carrying `isNativePromise`,
    // `observePromise`, `print`, `createTimer`, `cancelTimer`,
    // `setUnhandledRejectionHandler`, `eventLoopHasMoreWork`,
    // `activeWorkIds`, and `flushUnhandledRejections: undefined`,
    // plus a second `testIntrinsics` argument (here `undefined`, so the
    // factory captures the realm globals through its fallback path).
    let mut runtime = Runtime::new().expect("runtime");
    let mut source = String::from("const factory = ");
    source.push_str(vaeljs_builtins::test::FACTORY_SOURCE);
    source.push_str(
        r#";
function makeBag(src) {
    const out = Object.create(null);
    for (const k of Object.keys(src)) out[k] = src[k];
    return Object.freeze(out);
}
function makeHarness(failOnCall) {
    let timerCalls = 0;
    const delays = [];
    const host = makeBag({
        __proto__: null,
        isNativePromise: (value) => value instanceof Promise,
        observePromise: (promise, onFulfilled, onRejected) => {
            promise.then(onFulfilled, onRejected);
        },
        print: () => {},
        createTimer: (callback, delay) => {
            timerCalls += 1;
            delays.push(delay);
            if (timerCalls === failOnCall) {
                throw new Error("simulated V8 timer failure");
            }
            Promise.resolve().then(callback);
            return timerCalls;
        },
        cancelTimer: () => {},
        setUnhandledRejectionHandler: () => {},
        eventLoopHasMoreWork: () => false,
        activeWorkIds: () => [],
        flushUnhandledRejections: undefined,
    });
    const harness = factory(host, undefined);
    harness.timerCalls = () => timerCalls;
    harness.timerDelays = () => delays.slice();
    return harness;
}
async function expectDrainFailed(settle, failOnCall, expectedTimerCalls, expectedSecondDelay) {
    const harness = makeHarness(failOnCall);
    const mod = harness.module;
    mod.test("passes", () => {});
    let caught;
    try {
        await mod.run({ throwOnFailure: false, settle });
    } catch (error) {
        caught = error;
    }
    if (caught === undefined) {
        throw new Error(`run({ settle: ${settle} }) did not reject`);
    }
    if (caught.code !== "VAEL_TEST_DRAIN_FAILED") {
        throw new Error(
            `run({ settle: ${settle} }) rejected with ${caught && caught.code}: ${caught && caught.message}`,
        );
    }
    if (harness.timerCalls() !== expectedTimerCalls) {
        throw new Error(
            `run({ settle: ${settle} }) made ${harness.timerCalls()} createTimer calls, expected ${expectedTimerCalls}`,
        );
    }
    if (expectedSecondDelay !== undefined && harness.timerDelays()[1] !== expectedSecondDelay) {
        throw new Error(
            `run({ settle: ${settle} }) call #2 delay was ${harness.timerDelays()[1]}, expected ${expectedSecondDelay}`,
        );
    }
}
await expectDrainFailed(false, 1, 1);
await expectDrainFailed(false, 2, 2, 1);
await expectDrainFailed(true, 2, 2, 0);
"#,
    );
    runtime
        .run_source("memory.js", &source)
        .expect("VAEL_TEST_DRAIN_FAILED regression");
}

#[cfg(all(feature = "vael-test", not(feature = "timers")))]
#[test]
fn run_tests_rejects_timeout_option_explicitly_without_timers() {
    let mut runtime = Runtime::new().expect("runtime");
    let error = runtime
        .run_source(
            "memory.js",
            r#"
import test from "vael:test";
test("with timeout", () => {}, { timeout: 50 });
"#,
        )
        .expect_err("timeout option must fail");
    let vaeljs_lite_core::Error::Module { message, .. } = error else {
        panic!("expected module error, got {error:?}");
    };
    assert!(message.contains("timeout"), "{message}");
    assert!(
        message.contains("timer support is unavailable"),
        "{message}"
    );
}

#[cfg(all(feature = "vael-test", feature = "timers", not(target_arch = "wasm32")))]
#[test]
fn run_tests_enforces_timeout_option_pass_and_failure() {
    let start = std::time::Instant::now();
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "memory.js",
            r#"
import test from "vael:test";
import { sleep } from "vael:concurrency";

test("fast test passes within timeout", async () => {
    await sleep(5);
}, { timeout: 500 });

test("slow test fails on timeout", async () => {
    await sleep(60_000);
}, { timeout: 25 });
"#,
        )
        .expect("register tests");
    let report = runtime.run_tests().expect("run tests");
    assert_eq!(report.total, 2);
    assert_eq!(report.passed, 1);
    assert_eq!(report.failed, 1);
    assert!(
        report
            .failures
            .iter()
            .any(|line| line.contains("did not settle within 25 ms")),
        "{:?}",
        report.failures
    );
    assert!(
        start.elapsed() < std::time::Duration::from_secs(3),
        "timed-out test took {:?}",
        start.elapsed()
    );
}

#[cfg(feature = "vael-test")]
#[test]
fn run_tests_reports_empty_when_test_module_is_unused() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source("memory.js", "const x = 1 + 1;\n")
        .expect("run source");
    let report = runtime.run_tests().expect("run tests");
    assert_eq!(report, vaeljs_lite_core::TestReport::default());
    assert!(report.all_passed());
}

#[cfg(feature = "vael-assert")]
#[test]
fn assert_observes_native_promises_without_consulting_then_or_species() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "memory.js",
            r#"
import assert from "vael:assert";

let touched = 0;
class EvilPromise extends Promise {
    static get [Symbol.species]() {
        touched += 1;
        throw new Error("species touched");
    }
    then() {
        touched += 1;
        throw new Error("then touched");
    }
}

const fulfilled = new EvilPromise((resolve) => resolve("ok"));
if (await assert.doesNotReject(() => fulfilled) !== "ok") {
    throw new Error("lost fulfilled subclass value");
}

const rejected = new EvilPromise((_, reject) => reject(new RangeError("bad")));
const reason = await assert.rejects(() => rejected, RangeError);
if (!(reason instanceof RangeError) || reason.message !== "bad") {
    throw new Error("lost rejected subclass reason");
}

if (touched !== 0) {
    throw new Error(`overridden then or species ran ${touched} times`);
}
"#,
        )
        .expect("native promise observation");
}

#[cfg(all(feature = "vael-test", not(feature = "timers")))]
#[test]
fn run_tests_reports_unsettled_for_long_microtask_chain() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "memory.js",
            r#"
import test from "vael:test";

test("long microtask chain", () => {
    let remaining = 150;
    function step() {
        if (remaining > 0) {
            remaining -= 1;
            Promise.resolve().then(step);
        }
    }
    Promise.resolve().then(step);
});
"#,
        )
        .expect("run source");
    let report = runtime.run_tests().expect("run tests");
    assert_eq!(report.total, 1);
    assert_eq!(report.passed, 1);
    assert_eq!(report.unsettled, 1);
    assert!(!report.all_passed());
    assert!(
        report
            .failures
            .iter()
            .any(|line| line.contains("unsettled work")),
        "{:?}",
        report.failures
    );
}

#[cfg(all(feature = "vael-test", not(feature = "timers")))]
#[test]
fn run_tests_reports_unsettled_for_non_converging_microtask_loop() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "memory.js",
            r#"
import test from "vael:test";

test("infinite microtask loop", () => {
    function spin() {
        Promise.resolve().then(spin);
    }
    Promise.resolve().then(spin);
});
"#,
        )
        .expect("run source");
    let report = runtime.run_tests().expect("run tests");
    assert_eq!(report.total, 1);
    assert_eq!(report.passed, 1);
    assert_eq!(report.unsettled, 1);
    assert!(!report.all_passed());
    assert!(
        report
            .failures
            .iter()
            .any(|line| line.contains("unsettled work")),
        "{:?}",
        report.failures
    );
}

#[cfg(feature = "vael-test")]
#[test]
fn run_tests_handles_lone_surrogates_in_failure_lines() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "memory.js",
            r#"
import test from "vael:test";

test("lone \ud800 name", () => {
    throw new Error("lone \ud800 message");
});
"#,
        )
        .expect("run source");
    let report = runtime.run_tests().expect("run tests");
    assert_eq!(report.total, 1);
    assert_eq!(report.failed, 1);
    assert_eq!(report.failures.len(), 1);
    assert!(
        report.failures[0].contains("lone "),
        "{:?}",
        report.failures
    );
    assert!(
        report.failures[0].contains("message"),
        "{:?}",
        report.failures
    );
}

#[cfg(all(feature = "vael-test", not(feature = "timers")))]
#[test]
fn run_tests_fails_clearly_for_unresolved_promise() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "memory.js",
            r#"
import test from "vael:test";

test("unresolved", () => new Promise(() => {}));
"#,
        )
        .expect("run source");
    let error = runtime
        .run_tests()
        .expect_err("unresolved promise must fail run_tests");
    let Error::TestRunner(message) = error else {
        panic!("expected Error::TestRunner, got {error:?}");
    };
    assert!(message.contains("test runner did not settle"), "{message}");
    assert!(!message.contains("top-level await"), "{message}");
}

#[cfg(feature = "vael-test")]
#[test]
fn run_tests_handles_hostile_promises_thenables_cycles_and_chains() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "memory.js",
            r#"
import test from "vael:test";

class EvilPromise extends Promise {}
Object.defineProperty(EvilPromise, Symbol.species, {
    get() { throw new Error("species touched"); },
});
Object.defineProperty(EvilPromise.prototype, "constructor", {
    get() { throw new Error("constructor touched"); },
});
Object.defineProperty(EvilPromise.prototype, "then", {
    get() { throw new Error("then touched"); },
});

Promise.prototype.then = function (fulfilled) {
    if (typeof fulfilled === "function") fulfilled("fake");
    return this;
};

test("fulfilled subclass", () => new EvilPromise((resolve) => resolve("ok")));
test("rejected subclass", () => new EvilPromise((_, reject) => {
    reject(new Error("real subclass rejection"));
}));

const cycle = { then(resolve) { resolve(cycle); } };
test("cyclic thenable", () => cycle);

test("deep thenable chain", () => {
    let value = 1;
    for (let i = 0; i < 1001; i += 1) {
        const next = value;
        value = { then(resolve) { resolve(next); } };
    }
    return value;
});
"#,
        )
        .expect("run source");
    let report = runtime.run_tests().expect("run tests");
    assert_eq!(report.total, 4);
    assert_eq!(report.passed, 1);
    assert_eq!(report.failed, 3);
    assert!(!report.all_passed());
    assert!(
        report
            .failures
            .iter()
            .any(|line| line.contains("real subclass rejection")),
        "{:?}",
        report.failures
    );
    assert!(
        report
            .failures
            .iter()
            .any(|line| line.contains("VAEL_TEST_CYCLE")),
        "{:?}",
        report.failures
    );
    assert!(
        report
            .failures
            .iter()
            .any(|line| line.contains("VAEL_TEST_CHAIN")),
        "{:?}",
        report.failures
    );
    assert!(
        !report.failures.iter().any(|line| line.contains("touched")),
        "{:?}",
        report.failures
    );
}

#[cfg(feature = "vael-os")]
#[test]
fn os_release_and_dirs_work_end_to_end() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "os_dirs.js",
            r#"
import { arch, platform, WINDOWS, UNIX, EOL, DIR_SEP } from "vael:os";
import { release, parseOsRelease } from "vael:os/release";
import { current, groups, isElevated } from "vael:os/user";
import * as dirs from "vael:os/dirs";

if (typeof arch !== "string" || typeof platform !== "string" || typeof WINDOWS !== "boolean" || typeof UNIX !== "boolean") {
    throw new Error("arch/platform/WINDOWS/UNIX types invalid");
}
if (typeof EOL !== "string" || typeof DIR_SEP !== "string") {
    throw new Error("EOL/DIR_SEP must be strings");
}
const rel = release();
if (!Object.isFrozen(rel)) throw new Error("release() must return a frozen object");
if (!Array.isArray(rel.idLike) || !Object.isFrozen(rel.idLike)) {
    throw new Error("release().idLike must be frozen array");
}
for (const key of ["id", "name", "prettyName", "version", "versionId", "displayVersion", "codename", "build", "ubr", "edition", "variant", "kernelVersion", "architecture"]) {
    if (typeof rel[key] !== "string") throw new Error(`release.${key} must be a string`);
}
if (!["desktop", "server", "domain-controller", "unknown"].includes(rel.variant)) {
    throw new Error(`unexpected variant: ${rel.variant}`);
}
const parsed = parseOsRelease("ID=alpine\nID_LIKE=busybox\nVERSION_ID=3.20\n", "6.6.0");
if (parsed.id !== "alpine" || parsed.idLike[0] !== "busybox" || parsed.kernelVersion !== "6.6.0") {
    throw new Error("parseOsRelease mismatch");
}
const cur = current();
if (!Object.isFrozen(cur) || typeof cur.username !== "string" || cur.username.length === 0) {
    throw new Error("current() invalid");
}
if (!Array.isArray(groups()) || typeof isElevated() !== "boolean") {
    throw new Error("groups/isElevated invalid");
}

if (typeof dirs.tempDir() !== "string" || dirs.tempDir().length === 0) {
    throw new Error("tempDir() must return a non-empty string");
}
for (const fnName of [
    "homeDir", "configDir", "dataDir", "localDataDir", "cacheDir",
    "stateDir", "runtimeDir", "desktopDir", "documentsDir", "downloadsDir", "picturesDir",
]) {
    const val = dirs[fnName]();
    if (val !== null && typeof val !== "string") {
        throw new Error(`${fnName}() must return string | null`);
    }
}

const xdg = dirs.xdgDirs();
if (!Object.isFrozen(xdg) || !Object.isFrozen(xdg.dataDirs) || !Object.isFrozen(xdg.configDirs)) {
    throw new Error("xdgDirs() and its arrays must be frozen");
}
for (const k of ["configHome", "dataHome", "cacheHome", "stateHome", "runtimeDir"]) {
    if (xdg[k] !== null && typeof xdg[k] !== "string") {
        throw new Error(`xdgDirs().${k} must be string | null`);
    }
}

if (dirs.specialFolder("Temp") !== dirs.tempDir()) {
    throw new Error("specialFolder('Temp') must match tempDir()");
}
if (dirs.specialFolder("user-profile") !== dirs.homeDir()) {
    throw new Error("specialFolder('user-profile') must match homeDir()");
}

for (const bad of [123, null, undefined, {}, "NotARealSpecialFolder"]) {
    let threwType = false;
    try {
        dirs.specialFolder(bad);
    } catch (err) {
        threwType = err instanceof TypeError;
    }
    if (!threwType) throw new Error(`specialFolder(${String(bad)}) did not throw TypeError`);
}
"#,
        )
        .expect("os release and dirs");
}

#[cfg(feature = "vael-archive")]
#[test]
fn archive_roundtrip_limits_zip_bomb_and_primordial_safety() {
    let dir = tempfile::tempdir().expect("temp dir");
    let dir_str = dir.path().to_str().expect("utf8").replace('\\', "\\\\");
    let mut runtime = Runtime::new().expect("runtime");
    let source = format!(
        r#"
import {{
    ArchiveError,
    createSync,
    detectFormat,
    extractSync,
    listSync,
    packBytesSync,
    readEntrySync,
    unpackBytesSync,
}} from "vael:archive";

function decodeAscii(bytes) {{
    let out = "";
    for (let i = 0; i < bytes.length; i += 1) out += String.fromCharCode(bytes[i]);
    return out;
}}

if (detectFormat("bundle.tar.gz") !== "tar.gz") throw new Error("detectFormat .tar.gz");
if (detectFormat("bundle.tzst") !== "tar.zst") throw new Error("detectFormat .tzst");
if (detectFormat("bundle.txz") !== "tar.xz") throw new Error("detectFormat .txz");
if (detectFormat("bundle.tar.bz") !== "tar.bz2") throw new Error("detectFormat .tar.bz");
if (detectFormat("bundle.zip") !== "zip") throw new Error("detectFormat .zip");
if (detectFormat("notes.txt") !== null) throw new Error("detectFormat unknown");

for (const fmt of ["tar", "tar.gz", "tar.zst", "tar.xz", "tar.bz2", "zip"]) {{
    const packed = packBytesSync(
        [
            {{ path: "pkg", isDir: true }},
            {{ path: "pkg/hello.txt", data: "hello " + fmt, mode: 0o644 }},
        ],
        {{ format: fmt }},
    );
    if (detectFormat(packed) !== fmt) throw new Error(`magic detect failed for ${{fmt}}`);
    const unpacked = unpackBytesSync(packed);
    if (unpacked.length !== 2 || !unpacked[0].isDir || unpacked[1].path !== "pkg/hello.txt") {{
        throw new Error(`unpack mismatch for ${{fmt}}`);
    }}
    if (decodeAscii(unpacked[1].data) !== "hello " + fmt) {{
        throw new Error(`payload mismatch for ${{fmt}}`);
    }}
}}

// Zip bomb detection maps to VAEL_ARCHIVE_ZIP_BOMB
const zeros = new Uint8Array(1200 * 1024);
const bomb = packBytesSync([{{ path: "zeros.bin", data: zeros }}], {{ format: "tar.gz" }});
let bombCode = null;
try {{
    unpackBytesSync(bomb, {{ limits: {{ maxCompressionRatio: 5 }} }});
}} catch (err) {{
    if (!(err instanceof ArchiveError) || !(err instanceof Error) || err.name !== "ArchiveError") {{
        throw new Error("bomb error must be ArchiveError");
    }}
    bombCode = err.code;
}}
if (bombCode !== "VAEL_ARCHIVE_ZIP_BOMB") {{
    throw new Error(`expected VAEL_ARCHIVE_ZIP_BOMB, got ${{bombCode}}`);
}}

// Traversal rejection
let traversalCode = null;
try {{
    packBytesSync([{{ path: "../evil.txt", data: "x" }}], {{ format: "tar" }});
}} catch (err) {{
    traversalCode = err instanceof ArchiveError ? err.code : null;
}}
if (traversalCode !== "VAEL_ARCHIVE_UNSAFE_PATH") {{
    throw new Error(`expected VAEL_ARCHIVE_UNSAFE_PATH, got ${{traversalCode}}`);
}}

// Strict plain-object option validation
for (const badOpts of [null, [], "tar", {{ format: "tar", unknownKey: 1 }}, {{ get format() {{ return "tar"; }} }}]) {{
    let threwType = false;
    try {{
        packBytesSync([{{ path: "a.txt", data: "a" }}], badOpts);
    }} catch (err) {{
        threwType = err instanceof TypeError;
    }}
    if (!threwType) throw new Error("bad pack options did not throw TypeError");
}}

// Disk createSync / listSync / readEntrySync / extractSync
const root = "{dir_str}";
const srcFile = `${{root}}/src.txt`;
// Create a zip from a directory containing src_sub/hello.txt via extractSync first or write via createSync
const archivePath = `${{root}}/out.tar.zst`;
const created = createSync(
    archivePath,
    [{{ path: `${{root}}`, archivePath: "empty_root" }}],
    {{ format: "tar.zst", overwrite: false }},
);
if (created.path !== archivePath || created.entriesWritten < 1 || created.archiveBytes === 0) {{
    throw new Error(`unexpected createSync result: ${{JSON.stringify(created)}}`);
}}

const listed = listSync(archivePath);
if (!Array.isArray(listed) || listed.length === 0) throw new Error("listSync failed");

const extractDir = `${{root}}/extracted`;
const extRes = extractSync(archivePath, extractDir, {{ overwrite: true }});
if (extRes.dirsCreated < 1) throw new Error("extractSync dirsCreated mismatch");

let missingCode = null;
try {{
    readEntrySync(archivePath, "does-not-exist.txt");
}} catch (err) {{
    missingCode = err instanceof ArchiveError ? err.code : null;
}}
if (missingCode !== "VAEL_ARCHIVE_ENTRY_NOT_FOUND") {{
    throw new Error(`expected VAEL_ARCHIVE_ENTRY_NOT_FOUND, got ${{missingCode}}`);
}}

// Verify ArchiveError survives global Error poisoning
const OrigArchiveError = ArchiveError;
globalThis.Error = function () {{ throw new Error("poisoned Error"); }};
try {{
    unpackBytesSync(new Uint8Array([1, 2, 3]), {{ format: "zip" }});
    throw new Error("expected invalid archive error");
}} catch (err) {{
    if (!(err instanceof OrigArchiveError) || err.code !== "VAEL_ARCHIVE_INVALID_ARCHIVE") {{
        throw new Error(`poisoned ArchiveError check failed: ${{err}}`);
    }}
}}
let existsCode = null;
try {{
    createSync(archivePath, [{{ path: `${{root}}`, archivePath: "dup" }}], {{ format: "tar.zst" }});
}} catch (err) {{
    existsCode = err instanceof OrigArchiveError ? err.code : null;
}}
if (existsCode !== "VAEL_ARCHIVE_ALREADY_EXISTS") {{
    throw new Error(`expected VAEL_ARCHIVE_ALREADY_EXISTS, got ${{existsCode}}`);
}}
const _unusedSrc = srcFile;
"#
    );
    runtime
        .run_source("archive_e2e.js", &source)
        .expect("archive e2e");
}

#[cfg(feature = "vael-fs")]
#[test]
fn fs_acl_mode_acl_and_xattr_work_end_to_end() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file_path = dir.path().join("target.txt");
    fs::write(&file_path, b"acl-test").expect("write target");
    let file_str = file_path.to_str().expect("utf8").replace('\\', "\\\\");
    let missing_str = dir
        .path()
        .join("missing.txt")
        .to_str()
        .expect("utf8")
        .replace('\\', "\\\\");

    let mut runtime = Runtime::new().expect("runtime");
    let source = format!(
        r#"
import {{
    AclError,
    capabilities,
    getAclSync,
    getModeSync,
    getXattrSync,
    listXattrsSync,
    removeXattrSync,
    setAclSync,
    setModeSync,
    setXattrSync,
}} from "vael:fs/acl";

function decodeAscii(bytes) {{
    let out = "";
    for (let i = 0; i < bytes.length; i += 1) out += String.fromCharCode(bytes[i]);
    return out;
}}

const caps = capabilities();
if (!Object.isFrozen(caps) || typeof caps.platform !== "string" || typeof caps.posixMode !== "boolean") {{
    throw new Error("capabilities() contract mismatch");
}}

const target = "{file_str}";
setModeSync(target, 0o640);
const m = getModeSync(target);
if (!Object.isFrozen(m)) throw new Error("getModeSync must return frozen object");
if (caps.posixMode && m.permissions !== 0o640) {{
    throw new Error(`expected 0o640, got ${{m.permissions}}`);
}}

const acl = getAclSync(target);
if (!Object.isFrozen(acl) || !Array.isArray(acl.entries) || acl.entries.length === 0) {{
    throw new Error("getAclSync contract mismatch");
}}
if (caps.posixMode) {{
    setAclSync(target, [
        {{ principal: "owner", allow: true, read: true, write: true, execute: false }},
        {{ principal: "group", allow: true, read: true, write: false, execute: false }},
        {{ principal: "other", allow: true, read: false, write: false, execute: false }},
    ]);
}}

// Missing file throws AclError with VAEL_FS_ACL_NOT_FOUND
let notFoundCode = null;
try {{
    getModeSync("{missing_str}");
}} catch (err) {{
    if (!(err instanceof AclError) || !(err instanceof Error) || err.name !== "AclError") {{
        throw new Error("expected AclError");
    }}
    notFoundCode = err.code;
}}
if (notFoundCode !== "VAEL_FS_ACL_NOT_FOUND") {{
    throw new Error(`expected VAEL_FS_ACL_NOT_FOUND, got ${{notFoundCode}}`);
}}

// Strict option validation
for (const bad of [null, [], {{ unknown: true }}, {{ followSymlinks: "yes" }}]) {{
    let threwType = false;
    try {{
        getModeSync(target, bad);
    }} catch (err) {{
        threwType = err instanceof TypeError;
    }}
    if (!threwType) throw new Error("bad acl options did not throw TypeError");
}}

// Xattr check (handles ENOTSUP/EOPNOTSUPP cleanly if tmpfs disallows user.* xattrs)
if (caps.xattr) {{
    try {{
        setXattrSync(target, "user.vael_test", "hello-xattr");
        const list = listXattrsSync(target);
        if (!list.includes("user.vael_test")) throw new Error("xattr missing after set");
        const val = getXattrSync(target, "user.vael_test");
        if (!(val instanceof Uint8Array) || decodeAscii(val) !== "hello-xattr") {{
            throw new Error("xattr value mismatch");
        }}
        removeXattrSync(target, "user.vael_test");
        if (getXattrSync(target, "user.vael_test") !== null) {{
            throw new Error("xattr still present after remove");
        }}
    }} catch (err) {{
        if (!(err instanceof AclError) || err.code !== "VAEL_FS_ACL_UNSUPPORTED") {{
            throw err;
        }}
    }}
}}
"#
    );
    runtime.run_source("acl_e2e.js", &source).expect("acl e2e");
}

#[cfg(feature = "vael-crypto")]
#[test]
fn crypto_blake2_and_blake3_vectors_and_validation() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "blake.js",
            r#"
import {
    blake2b,
    blake2s,
    blake3,
    blake3DeriveKey,
    blake3Keyed,
} from "vael:crypto";

function toHex(bytes) {
    let out = "";
    for (let i = 0; i < bytes.length; i += 1) {
        out += bytes[i].toString(16).padStart(2, "0");
    }
    return out;
}

// Official BLAKE3 empty string vector (32 bytes)
const b3Empty = blake3("");
if (!(b3Empty instanceof Uint8Array) || b3Empty.length !== 32) {
    throw new Error("blake3 default output length must be 32");
}
if (toHex(b3Empty) !== "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262") {
    throw new Error(`blake3 empty vector mismatch: ${toHex(b3Empty)}`);
}
const b3Xof = blake3(new Uint8Array(0), { outputLength: 64 });
if (b3Xof.length !== 64 || !toHex(b3Xof).startsWith(toHex(b3Empty))) {
    throw new Error("blake3 XOF prefix mismatch");
}

// Keyed BLAKE3 empty input with official test key
const keyStr = "whats the Elvish word for friend";
const key32 = new Uint8Array(keyStr.length);
for (let i = 0; i < keyStr.length; i += 1) key32[i] = keyStr.charCodeAt(i);
const b3Keyed = blake3Keyed(key32, "");
if (toHex(b3Keyed) !== "92b2b75604ed3c761f9d6f62392c8a9227ad0ea3f09573e783f1498a4ed60d26") {
    throw new Error(`blake3Keyed mismatch: ${toHex(b3Keyed)}`);
}

// BLAKE3 deriveKey with official test context
const b3Derived = blake3DeriveKey("BLAKE3 2019-12-27 16:29:52 test vectors context", "");
if (toHex(b3Derived) !== "2cc39783c223154fea8dfb7c1b1660f2ac2dcbd1c1de8277b0b0dd39b7e50d7d") {
    throw new Error(`blake3DeriveKey mismatch: ${toHex(b3Derived)}`);
}

// Official RFC 7693 BLAKE2b("abc") and BLAKE2s("abc")
const b2bAbc = blake2b("abc");
if (b2bAbc.length !== 64 || toHex(b2bAbc) !== "ba80a53f981c4d0d6a2797b69f12f6e94c212f14685ac4b74b12bb6fdbffa2d17d87c5392aab792dc252d5de4533cc9518d38aa8dbf1925ab92386edd4009923") {
    throw new Error(`blake2b('abc') mismatch: ${toHex(b2bAbc)}`);
}
const b2sAbc = blake2s("abc");
if (b2sAbc.length !== 32 || toHex(b2sAbc) !== "508c5e8c327c14e2e1a72ba34eeb452f37458b209ed63a294d999b4c86675982") {
    throw new Error(`blake2s('abc') mismatch: ${toHex(b2sAbc)}`);
}

// Keyed BLAKE2b / BLAKE2s & empty key equivalence
const k16 = new Uint8Array(16).fill(7);
if (blake2b("data", { key: k16, outputLength: 32 }).length !== 32) {
    throw new Error("blake2b keyed length mismatch");
}
if (toHex(blake2s("abc", { key: new Uint8Array(0) })) !== toHex(b2sAbc)) {
    throw new Error("blake2s empty key must match unkeyed");
}

// Bad key length throws VAEL_CRYPTO_KEY
let keyErrCode = null;
try {
    blake3Keyed(new Uint8Array(31), "x");
} catch (err) {
    keyErrCode = err.code;
}
if (keyErrCode !== "VAEL_CRYPTO_KEY") {
    throw new Error(`expected VAEL_CRYPTO_KEY, got ${keyErrCode}`);
}

// Out-of-range outputLength throws RangeError; bad options throw TypeError
for (const badLen of [0, 65]) {
    let threwRange = false;
    try {
        blake2b("x", { outputLength: badLen });
    } catch (err) {
        threwRange = err instanceof RangeError;
    }
    if (!threwRange) throw new Error(`blake2b outputLength ${badLen} did not throw RangeError`);
}
for (const badOpts of [null, [], { extra: 1 }, { outputLength: "32" }]) {
    let threwType = false;
    try {
        blake3("x", badOpts);
    } catch (err) {
        threwType = err instanceof TypeError;
    }
    if (!threwType) throw new Error("blake3 bad options did not throw TypeError");
}
"#,
        )
        .expect("crypto blake2/3");
}

#[cfg(feature = "vael-crypto")]
#[test]
fn crypto_vael_cipher_and_hash_size_boundaries() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "crypto-boundaries.js",
            r#"
import { createEncryptor, createHash } from "vael:crypto";

// Cipher: exactly 8 MiB is accepted; the next byte is rejected.
const key = new Uint8Array(32);
const iv = new Uint8Array(16);
const atLimit = createEncryptor("aes-256-cbc", key, iv);
atLimit.update(new Uint8Array(8 * 1024 * 1024));
let cipherCode = null;
try {
    atLimit.update(new Uint8Array(1));
} catch (error) {
    cipherCode = error.code;
}
if (cipherCode !== "VAEL_CRYPTO_LIMIT") {
    throw new Error(`cipher over-limit code: ${cipherCode}`);
}
atLimit.close();

// Hash: exactly 16 MiB is accepted; one byte over, and an over-aggregate
// update, are rejected atomically (no partial update).
const MAX = 16 * 1024 * 1024;
if (createHash("sha256").update(new Uint8Array(MAX)).digest("hex").length !== 64) {
    throw new Error("hash at limit");
}
let hashCode = null;
try {
    createHash("sha256").update(new Uint8Array(MAX + 1));
} catch (error) {
    hashCode = error.code;
}
if (hashCode !== "VAEL_CRYPTO_LIMIT") {
    throw new Error(`hash over-limit code: ${hashCode}`);
}
const half = new Uint8Array(MAX / 2);
const state = createHash("sha256").update(half);
let aggCode = null;
try {
    state.update(new Uint8Array(MAX / 2 + 1));
} catch (error) {
    aggCode = error.code;
}
if (aggCode !== "VAEL_CRYPTO_LIMIT") {
    throw new Error(`hash over-aggregate code: ${aggCode}`);
}
const expected = createHash("sha256").update(half).digest("hex");
if (state.digest("hex") !== expected) throw new Error("partial update changed the digest");
"#,
        )
        .expect("crypto vael cipher/hash boundaries");
}

#[cfg(all(unix, feature = "vael-os"))]
#[test]
fn os_signals_on_listener_exception_does_not_create_unhandled_rejection() {
    let mut runtime = Runtime::new().expect("runtime");
    let error = runtime
        .run_source(
            "signal-throw.js",
            r#"
import { on, send } from "vael:os/signals";
import { current } from "vael:os/proc";

on("SIGUSR1", () => {
    throw new Error("listener boom");
});
send(current().pid, "SIGUSR1");
"#,
        )
        .expect_err("throwing listener must surface error");
    let Error::Module { message, .. } = error else {
        panic!("expected Error::Module (not UnhandledRejection), got {error:?}");
    };
    assert!(
        message.contains("uncaught exception in queued job"),
        "{message}"
    );
    assert!(message.contains("listener boom"), "{message}");
}

#[cfg(feature = "vael-win32")]
#[test]
fn win32_modules_and_host_reactor_async_behavior_work() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "win32-check.js",
            r#"
import * as accounts from "vael:win32/accounts";
import * as cred from "vael:win32/cred";
import * as env from "vael:win32/env";
import * as pe from "vael:win32/pe";
import * as registry from "vael:win32/registry";
import * as scheduler from "vael:win32/scheduler";
import * as service from "vael:win32/service";
import * as shortcut from "vael:win32/shortcut";

for (const [spec, mod] of [
    ["vael:win32/accounts", accounts],
    ["vael:win32/cred", cred],
    ["vael:win32/env", env],
    ["vael:win32/pe", pe],
    ["vael:win32/registry", registry],
    ["vael:win32/scheduler", scheduler],
    ["vael:win32/service", service],
    ["vael:win32/shortcut", shortcut],
]) {
    if (Object.isExtensible(mod) || !Object.isFrozen(Vael.getBuiltInModule(spec))) {
        throw new Error(`${spec} module surface must be non-extensible and frozen in registry`);
    }
}

const parsed = registry.parseRegistryPath("HKLM\\SOFTWARE\\Microsoft\\Windows NT");
if (parsed.root !== "HKLM" || parsed.subkey !== "SOFTWARE\\Microsoft\\Windows NT") {
    throw new Error("parseRegistryPath failed");
}

const xml = scheduler.buildTaskXml({
    name: "\\Vael\\Test",
    command: "C:\\App\\bin.exe",
    trigger: { kind: "at-startup" },
});
const task = scheduler.parseTaskXml("\\Vael\\Test", xml);
if (task.command !== "C:\\App\\bin.exe" || task.name !== "\\Vael\\Test") {
    throw new Error("scheduler XML roundtrip failed");
}

let proxyErr = false;
try {
    await pe.verifySignature("dummy.exe", new Proxy({}, {}));
} catch (err) {
    proxyErr = err instanceof TypeError;
}
if (!proxyErr) {
    throw new Error("Proxy options must throw TypeError");
}

    if (!pe.isAvailable()) {
        let code = null;
        try {
            await pe.verifySignature("dummy.exe");
        } catch (err) {
            code = err?.code;
        }
        if (code !== "VAEL_UNSUPPORTED_PLATFORM") {
            throw new Error(`expected VAEL_UNSUPPORTED_PLATFORM from HostReactor async op, got ${code}`);
        }
    }
    "#,
        )
        .expect("win32 runtime checks");
}

#[cfg(not(feature = "typescript"))]
#[test]
fn vts_rejected_and_vjs_accepted_when_typescript_feature_is_disabled() {
    let dir = tempfile::tempdir().expect("temp dir");
    let vts_entry = write(&dir, "entry.vts", "const value: number = 1;\n");
    let vjs_entry = write(
        &dir,
        "entry.vjs",
        "import { add } from './dep.vjs'; if (add(2, 3) !== 5) throw new Error('vjs');\n",
    );
    write(&dir, "dep.vjs", "export const add = (a, b) => a + b;\n");

    let mut rt_vts = Runtime::new().expect("runtime");
    let err = rt_vts.run_file(&vts_entry).expect_err(".vts must fail");
    assert!(
        matches!(err, Error::UnsupportedEntry { ref reason, .. } if reason.contains("TypeScript is not enabled in this build")),
        "{err:?}"
    );

    let mut rt_src_vts = Runtime::new().expect("runtime");
    let src_err = rt_src_vts
        .run_source("inline.vts", "const x: number = 1;\n")
        .expect_err("run_source .vts must fail");
    assert!(
        matches!(src_err, Error::UnsupportedEntry { ref reason, .. } if reason.contains("TypeScript is not enabled in this build")),
        "{src_err:?}"
    );

    let mut rt_vjs = Runtime::new().expect("runtime");
    rt_vjs
        .run_file(&vjs_entry)
        .expect(".vjs entry & import must succeed without typescript");

    let mut rt_src_vjs = Runtime::new().expect("runtime");
    rt_src_vjs
        .run_source(
            "inline.vjs",
            "const x = 1; if (x !== 1) throw new Error('vjs');\n",
        )
        .expect("run_source .vjs must succeed without typescript");
}

#[cfg(feature = "typescript")]
#[test]
fn runs_vjs_and_vts_modules_across_entry_session_and_source() {
    let dir = tempfile::tempdir().expect("temp dir");

    write(&dir, "types.d.vts", "export declare const nope: number;\n");
    write(&dir, "helper.js", "export const fromJs = (n) => n + 1;\n");
    write(
        &dir,
        "helper.ts",
        "export const fromTs = (n: number): number => n * 2;\n",
    );
    write(
        &dir,
        "shared.vjs",
        r#"
import { fromJs } from "./helper.js";
import { fromTs } from "./helper.ts";
export function computeFromVjs(n) {
    return fromTs(fromJs(n));
}
"#,
    );
    let vts_entry = write(
        &dir,
        "entry.vts",
        r#"
import type { Box } from "./types.d.vts";
import { computeFromVjs } from "./shared.vjs";
interface Input { value: number; }
const input: Input = { value: 4 as number satisfies number };
const dyn = await import("./shared.vjs");
if (computeFromVjs(input.value) !== 10 || dyn.computeFromVjs(input.value) !== 10) {
    throw new Error("cross-import .vts <-> .vjs <-> .ts <-> .js failed");
}
export function greet(name: string): string {
    return `hi:${name}:${computeFromVjs(3)}`;
}
"#,
    );
    let vjs_entry = write(
        &dir,
        "entry.vjs",
        r#"
import { greet } from "./entry.vts";
const dyn = await import("./helper.ts");
if (greet("vael") !== "hi:vael:8" || dyn.fromTs(5) !== 10) {
    throw new Error(".vjs cross-import failed");
}
"#,
    );

    // 1. run_file on .vts and .vjs entries
    let mut rt_vts = Runtime::new().expect("runtime");
    rt_vts.run_file(&vts_entry).expect("run_file .vts");

    let mut rt_vjs = Runtime::new().expect("runtime");
    rt_vjs.run_file(&vjs_entry).expect("run_file .vjs");

    // 2. load_file + call_export on .vts and .vjs
    let mut rt_session = Runtime::new().expect("runtime");
    let loaded_vts = rt_session.load_file(&vts_entry).expect("load_file .vts");
    let loaded_vjs = rt_session.load_file(&vjs_entry).expect("load_file .vjs");
    let out = rt_session
        .call_export(
            &loaded_vts,
            "greet",
            vec![vaeljs_lite_core::HostValue::String("session".to_owned())],
        )
        .expect("call_export on .vts");
    assert_eq!(
        out,
        vaeljs_lite_core::HostValue::String("hi:session:8".to_owned())
    );
    drop(loaded_vjs);

    // 3. run_source with .vts and .vjs virtual names (case-insensitive too)
    let mut rt_src_vts = Runtime::new().expect("runtime");
    rt_src_vts
        .run_source(
            "inline.VTS",
            "const n: number = 42 as number; if (n !== 42) throw new Error('vts');\n",
        )
        .expect("run_source .VTS");

    let mut rt_src_vjs = Runtime::new().expect("runtime");
    rt_src_vjs
        .run_source(
            "inline.vjs",
            "const n = 42; if (n !== 42) throw new Error('vjs');\n",
        )
        .expect("run_source .vjs");

    // 4. Reject non-erasable TypeScript in .vts and reject .d.vts
    let non_erasable = write(&dir, "bad.vts", "enum Color { Red }\n");
    let mut rt_bad = Runtime::new().expect("runtime");
    let err = rt_bad
        .run_file(&non_erasable)
        .expect_err("non-erasable .vts must fail");
    assert!(
        matches!(err, Error::TypeScript { ref reason, .. } if reason.contains("Unsupported syntax")),
        "{err:?}"
    );

    let decl_vts = dir.path().join("types.d.vts");
    let mut rt_decl = Runtime::new().expect("runtime");
    let err = rt_decl.run_file(&decl_vts).expect_err(".d.vts must fail");
    assert!(
        matches!(err, Error::UnsupportedEntry { ref reason, .. } if reason.contains("declaration files")),
        "{err:?}"
    );
}

#[cfg(all(feature = "typescript", feature = "vael-test", feature = "vael-assert"))]
#[test]
fn run_tests_executes_vjs_and_vts_test_files() {
    let dir = tempfile::tempdir().expect("temp dir");
    write(&dir, "math.vjs", "export const add = (a, b) => a + b;\n");
    let vts_test = write(
        &dir,
        "sample.test.vts",
        r#"
import test from "vael:test";
import assert from "vael:assert";
import { add } from "./math.vjs";
test("vts test", () => {
    const sum: number = add(20, 22);
    assert.equals(sum, 42);
});
"#,
    );
    let vjs_test = write(
        &dir,
        "sample.test.vjs",
        r#"
import test from "vael:test";
import assert from "vael:assert";
import { add } from "./math.vjs";
test("vjs test", () => {
    assert.equals(add(2, 3), 5);
});
"#,
    );

    let mut rt_vts = Runtime::new().expect("runtime");
    rt_vts.run_file(&vts_test).expect("load .test.vts");
    let report = rt_vts.run_tests().expect("run_tests .vts");
    assert!(report.all_passed(), "{report:?}");
    assert_eq!(report.passed, 1);

    let mut rt_vjs = Runtime::new().expect("runtime");
    rt_vjs.run_file(&vjs_test).expect("load .test.vjs");
    let report = rt_vjs.run_tests().expect("run_tests .vjs");
    assert!(report.all_passed(), "{report:?}");
    assert_eq!(report.passed, 1);
}

#[cfg(feature = "node-compat")]
#[test]
fn tty_supports_color_and_process_brand() {
    let source = include_str!("../../../tests/js/shared/node_tty_supports_color.mjs");
    for force_tty in [false, true] {
        Runtime::with_options(vaeljs_lite_core::RuntimeOptions::new().with_force_tty(force_tty))
            .expect("runtime")
            .run_source(
                "node-tty-supports-color.mjs",
                &format!("{source}\ncheckTty({force_tty});"),
            )
            .expect("terminal color methods");
    }
}

#[test]
fn depd_prepare_stack_trace_receives_call_sites() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "depd-stack.js",
            r#"
Error.prepareStackTrace = function (_err, stack) { return stack; };
function callSiteLocation() {
  const err = new Error();
  const stack = err.stack;
  if (!Array.isArray(stack)) throw new Error("stack is not an array: " + typeof stack);
  const site = stack[0];
  if (typeof site.isEval !== "function") throw new Error("isEval missing");
  if (typeof site.getFileName !== "function") throw new Error("getFileName missing");
  if (typeof site.getLineNumber !== "function") throw new Error("getLineNumber missing");
  if (typeof site.getColumnNumber !== "function") throw new Error("getColumnNumber missing");
  if (site.isEval() !== false && site.isEval() !== true) throw new Error("isEval not boolean");
  if (typeof site.getLineNumber() !== "number") throw new Error("line " + site.getLineNumber());
  if (String(site.getFileName()).indexOf("depd-stack") === -1) {
    throw new Error("file " + site.getFileName());
  }
}
callSiteLocation();
Error.prepareStackTrace = undefined;
const plain = new Error("plain").stack;
if (typeof plain !== "string" || plain.indexOf("depd-stack") === -1) {
  throw new Error("plain stack regressed: " + typeof plain);
}
"#,
        )
        .expect("depd prepareStackTrace");
}

#[test]
fn error_capture_stack_trace_runs_prepare_stack_trace_lazily() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "capture-stack.js",
            r#"
Error.prepareStackTrace = function (_err, stack) { return stack; };
const target = {};
Error.captureStackTrace(target);
if (!Array.isArray(target.stack)) {
    throw new Error("captureStackTrace did not run prepareStackTrace");
}
const site = target.stack[0];
if (typeof site.getFileName !== "function" || typeof site.isEval !== "function") {
    throw new Error("call sites missing");
}
function userCallSite() {
    const captured = {};
    Error.captureStackTrace(captured);
    if (captured.stack[0].getFunctionName() !== "userCallSite") {
        throw new Error("shim frame was not trimmed: " + captured.stack[0].getFunctionName());
    }
}
userCallSite();
for (const invalid of [null, 1, "x", true]) {
    let threw = false;
    try { Error.captureStackTrace(invalid); } catch (error) { threw = error instanceof TypeError; }
    if (!threw) throw new Error("invalid capture target must throw TypeError");
}

function inner() {
    const holder = {};
    Error.captureStackTrace(holder, inner);
    const names = holder.stack.map((entry) => entry.getFunctionName()).filter(Boolean);
    if (names.indexOf("inner") !== -1) {
        throw new Error("constructorOpt did not trim: " + names.join(","));
    }
}
function outer() { inner(); }
outer();

// Missing function identities trim the whole stack; a non-function is ignored.
const missing = {};
Error.captureStackTrace(missing, function notOnStack() {});
if (missing.stack.length !== 0) throw new Error("missing constructorOpt was ignored");
function nonFunctionOpt() {
    const captured = {};
    Error.captureStackTrace(captured, 42);
    if (captured.stack[0].getFunctionName() !== "nonFunctionOpt") throw new Error("shim frame leaked");
}
nonFunctionOpt();

const lazy = Object.defineProperty({}, "other", { value: 17 });
let calls = 0;
Error.prepareStackTrace = () => { throw new Error("old hook ran"); };
Error.captureStackTrace(lazy);
const marker = {};
Error.prepareStackTrace = (error, sites) => {
    if (error !== lazy || !Array.isArray(sites)) throw new Error("wrong hook arguments");
    calls++;
    return marker;
};
if (calls !== 0 || lazy.stack !== marker || lazy.stack !== marker || calls !== 1) {
    throw new Error("capture did not use the current hook exactly once");
}
const other = Object.getOwnPropertyDescriptor(lazy, "other");
if (other.configurable || other.writable || other.enumerable || other.value !== 17) {
    throw new Error("unrelated descriptor changed");
}
const locked = Object.defineProperty({}, "stack", { value: "locked" });
let refused = false;
try { Error.captureStackTrace(locked); } catch (error) { refused = error instanceof TypeError; }
if (!refused || locked.stack !== "locked") throw new Error("nonconfigurable stack was changed");

const retry = {};
Error.captureStackTrace(retry);
Error.prepareStackTrace = () => { throw marker; };
let thrown;
try { void retry.stack; } catch (error) { thrown = error; }
if (thrown !== marker) throw new Error("hook exception was swallowed");
Error.prepareStackTrace = () => undefined;
if (retry.stack !== undefined) throw new Error("hook could not be retried");

Error.prepareStackTrace = undefined;
const plain = {};
Error.captureStackTrace(plain);
if (typeof plain.stack !== "string" || plain.stack.indexOf("capture-stack") === -1) {
    throw new Error("raw string stack missing");
}
"#,
        )
        .expect("Error.captureStackTrace honors prepareStackTrace");
}

#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
#[test]
fn depd_capture_stack_trace_preserves_indexed_cjs_caller() {
    let dir = tempfile::tempdir().expect("temp dir");
    write(
        &dir,
        "capture.cjs",
        r#"
function getStack() {
  var limit = Error.stackTraceLimit
  var obj = {}
  var prep = Error.prepareStackTrace

  Error.prepareStackTrace = prepareObjectStackTrace
  Error.stackTraceLimit = Math.max(10, limit)

  Error.captureStackTrace(obj)
  var stack = obj.stack.slice(1)

  Error.prepareStackTrace = prep
  Error.stackTraceLimit = limit
  return stack
}

function prepareObjectStackTrace(obj, stack) {
  return stack
}

module.exports = function depd() {
  const stack = getStack()
  if (stack[0]?.getFunctionName() !== "depd") throw new Error("wrong capture prefix")
  const caller = stack[1]
  return [caller.getFileName(), caller.getLineNumber(), caller.getColumnNumber()]
}
"#,
    );
    write(
        &dir,
        "consumer.cjs",
        r#"
const depd = require("./capture.cjs")
function cjsCaller() { return depd() }
module.exports = cjsCaller()
"#,
    );
    let entry = write(
        &dir,
        "entry.mjs",
        r#"
import { createRequire } from "node:module";
const [file, line, column] = createRequire(import.meta.url)("./consumer.cjs");
if (typeof file !== "string" || !file || !(line > 0) || !(column > 0)) {
  throw new Error(`missing CJS location: ${file}:${line}:${column}`);
}
const limit = Object.getOwnPropertyDescriptor(Error, "stackTraceLimit");
if (typeof limit?.value !== "number" || !limit.writable || limit.enumerable) {
  throw new Error("stackTraceLimit must remain a public data property");
}
"#,
    );
    Runtime::with_options(vaeljs_lite_core::RuntimeOptions::new().with_local_cjs_root(dir.path()))
        .expect("runtime with confined CJS")
        .run_file(&entry)
        .expect("depd-style capture preserves the CJS caller");
}

#[test]
fn error_capture_stack_trace_assignment_preserves_accessor() {
    Runtime::new()
        .expect("runtime")
        .run_source(
            "capture-stack-assignment.js",
            r#"
let calls = 0;
Error.prepareStackTrace = () => { calls++; };
for (const frozen of [false, true]) {
    const target = {};
    Error.captureStackTrace(target);
    if (frozen) Object.freeze(target);
    const before = Object.getOwnPropertyDescriptor(target, "stack");
    target.stack = 42;
    const after = Object.getOwnPropertyDescriptor(target, "stack");
    if (target.stack !== 42 || calls !== 0) {
        throw new Error("assignment before first read invoked prepareStackTrace or lost the value");
    }
    if (typeof before.get !== "function" || typeof before.set !== "function" ||
        after.get !== before.get || after.set !== before.set ||
        after.configurable !== !frozen || after.enumerable) {
        throw new Error("assignment changed the stack accessor");
    }
    target.stack = undefined;
    if (target.stack !== undefined || calls !== 0) throw new Error("assignment was not cached");
}
"#,
        )
        .expect("captured stack setter works without replacing the accessor");
}

#[test]
fn error_capture_stack_trace_applies_limit_after_trimming_at_capture_time() {
    Runtime::new()
        .expect("runtime")
        .run_source(
            "capture-stack-limit.js",
            r#"
Error.prepareStackTrace = (_, frames) => frames.map(frame => frame.getFunctionName());
function capture() {
    const target = {};
    Error.captureStackTrace(target, capture);
    return target;
}
function caller() { return capture(); }

Error.stackTraceLimit = 0;
const empty = caller();
Error.stackTraceLimit = 1;
const one = caller();
Error.stackTraceLimit = 10;
if (empty.stack.length !== 0) throw new Error("expected zero captured frames");
if (one.stack.length !== 1 || one.stack[0] !== "caller") {
    throw new Error("expected one frame after trimming: " + one.stack.join(","));
}

const many = caller();
Error.stackTraceLimit = 0;
if (many.stack.length <= 1 || many.stack[0] !== "caller") {
    throw new Error("reading the stack used the new limit: " + many.stack.join(","));
}
"#,
        )
        .expect("captureStackTrace snapshots the numeric limit after trimming");
}

#[cfg(feature = "intl-segmenter")]
#[test]
fn intl_segmenter_grapheme_word_sentence_and_utf16_indices() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "intl-segmenter.js",
            r#"
if (typeof Intl !== "object" || typeof Intl.Segmenter !== "function") {
    throw new Error("Intl.Segmenter missing");
}

function pairs(segmenter, input) {
    return Array.from(segmenter.segment(input), (entry) => [entry.segment, entry.index]);
}

const graphemes = new Intl.Segmenter(undefined, { granularity: "grapheme" });
const ascii = pairs(graphemes, "a😀b");
if (JSON.stringify(ascii) !== JSON.stringify([["a", 0], ["😀", 1], ["b", 3]])) {
    throw new Error("astral graphemes: " + JSON.stringify(ascii));
}

const family = "👨‍👩‍👧‍👦";
const familySegments = Array.from(graphemes.segment(family));
if (familySegments.length !== 1 || familySegments[0].index !== 0 || familySegments[0].segment !== family) {
    throw new Error("ZWJ family was split");
}
const flag = pairs(graphemes, "🇺🇸");
if (flag.length !== 1 || flag[0][0] !== "🇺🇸" || flag[0][1] !== 0) {
    throw new Error("flag was split: " + JSON.stringify(flag));
}
const accented = pairs(graphemes, "café");
if (JSON.stringify(accented.map((entry) => entry[0])) !== JSON.stringify(["c", "a", "f", "é"])) {
    throw new Error("accented graphemes: " + JSON.stringify(accented));
}

const segments = graphemes.segment("a😀b");
if (segments.containing(0).segment !== "a") throw new Error("containing(0)");
if (segments.containing(1).segment !== "😀") throw new Error("containing(1)");
if (segments.containing(2).segment !== "😀") throw new Error("containing(2) surrogate");
if (segments.containing(3).segment !== "b") throw new Error("containing(3)");
if (segments.containing(4) !== undefined) throw new Error("containing out of range");
if (segments.containing(-1) !== undefined) throw new Error("containing negative");

const words = new Intl.Segmenter("en-US", { granularity: "word" });
const wordSegments = Array.from(words.segment("Hello, world!"));
const wordText = wordSegments.map((entry) => entry.segment).join("");
if (wordText !== "Hello, world!") throw new Error("word segmentation lost input");
for (const entry of wordSegments) {
    if (typeof entry.isWordLike !== "boolean") throw new Error("isWordLike missing");
}
const hello = wordSegments.find((entry) => entry.segment === "Hello");
const comma = wordSegments.find((entry) => entry.segment === ",");
if (!hello || hello.isWordLike !== true) throw new Error("Hello not word-like");
if (!comma || comma.isWordLike !== false) throw new Error("comma is word-like");

const sentences = new Intl.Segmenter(undefined, { granularity: "sentence" });
const sentenceSegments = Array.from(sentences.segment("One. Two!"));
if (sentenceSegments.map((entry) => entry.segment).join("") !== "One. Two!") {
    throw new Error("sentence segmentation lost input");
}
if (sentenceSegments.length < 2) throw new Error("sentence boundaries missing");

const resolved = words.resolvedOptions();
if (resolved.granularity !== "word" || resolved.locale !== "en-US") {
    throw new Error("resolvedOptions: " + JSON.stringify(resolved));
}
if (Intl.Segmenter.supportedLocalesOf(["en-US"]).length !== 1) {
    throw new Error("supportedLocalesOf");
}
let threw = false;
try {
    new Intl.Segmenter(undefined, { granularity: "graphemes" });
} catch (err) {
    threw = err instanceof RangeError;
}
if (!threw) throw new Error("invalid granularity accepted");
threw = false;
try {
    Intl.Segmenter();
} catch (err) {
    threw = err instanceof TypeError;
}
if (!threw) throw new Error("Segmenter.call accepted");
"#,
        )
        .expect("Intl.Segmenter grapheme/word/sentence and UTF-16 indices");
}

#[cfg(not(feature = "intl-segmenter"))]
#[test]
fn intl_segmenter_is_absent_without_feature() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "intl-absent.js",
            r#"
if (typeof Intl !== "undefined" && Intl !== null && typeof Intl.Segmenter === "function") {
    throw new Error("Intl.Segmenter installed without the feature");
}
"#,
        )
        .expect("Intl.Segmenter is absent without the feature");
}

#[test]
fn prepare_stack_trace_accessor_cannot_recurse() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "stack-reentry.js",
            r#"
let depth = 0;
Object.defineProperty(Error, "prepareStackTrace", {
  configurable: true,
  get() {
    depth += 1;
    if (depth > 4) throw new Error("prepareStackTrace accessor recursed");
    const inner = new Error("inner");
    const stack = inner.stack;
    return function () { return stack; };
  }
});
const outer = new Error("outer");
const stack = outer.stack;
if (depth > 4) throw new Error("recursed " + depth);
if (typeof stack !== "string" && typeof stack !== "function" && stack == null) {
  throw new Error("stack missing");
}
"#,
        )
        .expect("prepareStackTrace accessor does not recurse");
}

#[test]
fn run_source_and_load_source_reject_declaration_files() {
    for name in ["types.d.vts", "TYPES.D.VTS", "types.d.ts"] {
        let mut rt_run = Runtime::new().expect("runtime");
        let run_err = rt_run
            .run_source(name, "export declare const x: number;\n")
            .expect_err("run_source must reject declaration file");
        assert!(
            matches!(run_err, Error::UnsupportedEntry { ref reason, .. } if reason.contains("declaration files")),
            "{name}: {run_err:?}"
        );

        let mut rt_load = Runtime::new().expect("runtime");
        let load_err = rt_load
            .load_source(name, "export declare const x: number;\n")
            .expect_err("load_source must reject declaration file");
        assert!(
            matches!(load_err, Error::UnsupportedEntry { ref reason, .. } if reason.contains("declaration files")),
            "{name}: {load_err:?}"
        );
    }
}

#[test]
fn lazy_native_capability_tables_ignore_object_prototype_setters() {
    let mut specs: Vec<&str> = Vec::new();
    if cfg!(feature = "vael-ansi") {
        specs.push("vael:ansi");
    }
    if cfg!(feature = "vael-archive") {
        specs.push("vael:archive");
    }
    if cfg!(feature = "vael-assert") {
        specs.push("vael:assert");
    }
    if cfg!(feature = "vael-chars") {
        specs.push("vael:chars");
    }
    if cfg!(feature = "vael-db") {
        specs.push("vael:db");
        specs.push("vael:db/migrate");
    }
    if cfg!(feature = "vael-config") {
        specs.push("vael:config");
        specs.push("vael:config/dotenv");
        specs.push("vael:config/env");
        specs.push("vael:config/json");
        specs.push("vael:config/jsonc");
        if cfg!(all(feature = "config-keepass", not(target_arch = "wasm32"))) {
            specs.push("vael:config/keepass");
        }
        specs.push("vael:config/map");
        specs.push("vael:config/toml");
        specs.push("vael:config/yaml");
    }
    if cfg!(feature = "vael-dotenv") {
        specs.push("vael:dotenv");
    }
    if cfg!(feature = "vael-exec") {
        specs.push("vael:exec");
        specs.push("vael:exec/script");
        specs.push("vael:exec/sh");
        specs.push("vael:exec/bash");
        specs.push("vael:exec/pwsh");
        specs.push("vael:exec/powershell");
        specs.push("vael:exec/cmd");
        specs.push("vael:exec/python");
        specs.push("vael:exec/uv");
        specs.push("vael:exec/node");
        specs.push("vael:exec/deno");
        specs.push("vael:exec/bun");
        specs.push("vael:exec/go");
        specs.push("vael:exec/dotnet");
        specs.push("vael:exec/ruby");
    }
    if cfg!(feature = "vael-fetch") {
        specs.push("vael:fetch");
    }
    if cfg!(feature = "vael-fs") {
        specs.push("vael:fs");
        specs.push("vael:fs/acl");
    }
    if cfg!(all(feature = "vael-keepass", not(target_arch = "wasm32"))) {
        specs.push("vael:keepass");
    }
    if cfg!(feature = "vael-os") {
        specs.push("vael:os");
        specs.push("vael:os/dirs");
    }
    if cfg!(feature = "vael-env") {
        specs.push("vael:os/env");
    }
    if cfg!(feature = "vael-results") {
        specs.push("vael:results");
    }
    if cfg!(feature = "vael-slices") {
        specs.push("vael:slices");
    }
    if cfg!(feature = "vael-s3") {
        specs.push("vael:s3");
    }
    if cfg!(feature = "vael-ssh") {
        specs.push("vael:ssh");
    }
    if cfg!(all(feature = "vael-stdio", not(target_arch = "wasm32"))) {
        specs.push("vael:stdio");
    }
    if cfg!(feature = "vael-strings") {
        specs.push("vael:strings");
    }
    if cfg!(feature = "vael-template") {
        specs.push("vael:template");
    }
    if cfg!(feature = "vael-test") {
        specs.push("vael:test");
    }
    if cfg!(feature = "vael-uuid") {
        specs.push("vael:uuid");
    }

    if specs.is_empty() {
        return;
    }

    let specs_json = format!(
        "[{}]",
        specs
            .iter()
            .map(|s| format!("\"{s}\""))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let source = format!(
        r#"
const keys = [
    "fetchSync",
    "fetchAsync",
    "cancel",
    "cancelOp",
    "execSync",
    "spawn",
    "kill",
    "wait",
    "isStdoutTty",
    "isStderrTty",
    "noColorEnv",
    "forceColorEnv",
    "op_vael_db_open",
    "op_vael_db_open_sqlite",
    "open",
    "getEnv",
    "setEnv",
    "deleteEnv",
    "allEnv",
    "hasEnv",
    "expandEnv",
    "readFile",
    "writeFile",
    "connect",
    "call",
    "get",
    "set",
    "capabilities",
    "detectFormat",
    "parse",
    "create",
    "createFixture",
    "render",
    "format",
    "v4",
    "ok",
    "partition",
];
const hits = [];
for (const key of keys) {{
    Object.defineProperty(Object.prototype, key, {{
        configurable: true,
        set(val) {{
            hits.push(`${{key}}:${{typeof val}}`);
        }},
    }});
}}
try {{
    for (const spec of {specs_json}) {{
        const mod = await import(spec);
        if (!mod || typeof mod !== "object") {{
            throw new Error(`failed to import ${{spec}}`);
        }}
    }}
}} finally {{
    for (const key of keys) {{
        delete Object.prototype[key];
    }}
}}
if (hits.length > 0) {{
    throw new Error(`Object.prototype setter invoked on lazy module init: ${{JSON.stringify(hits)}}`);
}}
"#
    );

    let mut rt = Runtime::new().expect("runtime");
    rt.run_source("object-proto-setter-test.mjs", &source)
        .expect("lazy native capability tables must ignore Object.prototype setters");
}

#[cfg(feature = "vael-env")]
#[test]
fn env_captures_bootstrap_json_parse_and_object_freeze() {
    let mut rt = Runtime::new().expect("runtime");
    rt.run_source(
        "env-bootstrap-intrinsics.mjs",
        r#"
let parseCalls = 0;
let stringifyCalls = 0;
let freezeCalls = 0;
const realParse = JSON.parse;
const realStringify = JSON.stringify;
const realFreeze = Object.freeze;

JSON.parse = (...args) => {
    parseCalls += 1;
    return realParse(...args);
};
JSON.stringify = (...args) => {
    stringifyCalls += 1;
    return realStringify(...args);
};
Object.freeze = (value) => {
    freezeCalls += 1;
    return value;
};

let env;
try {
    env = await import("vael:os/env");
} finally {
    JSON.parse = realParse;
    JSON.stringify = realStringify;
    Object.freeze = realFreeze;
}

if (parseCalls !== 0 || stringifyCalls !== 0 || freezeCalls !== 0) {
    throw new Error(
        `vael:os/env import invoked poisoned globals: parse=${parseCalls}, stringify=${stringifyCalls}, freeze=${freezeCalls}`,
    );
}
const reg = Vael.getBuiltInModule("vael:os/env");
if (
    !Object.isFrozen(reg) ||
    !Object.isFrozen(env.EnvDiff) ||
    !Object.isFrozen(env.EnvDiff.prototype) ||
    !Object.isFrozen(env.UnpermittedCommandError)
) {
    throw new Error("vael:os/env module exports must be frozen by bootstrap Object.freeze");
}

JSON.parse = () => {
    parseCalls += 1;
    throw new Error("poisoned JSON.parse reached");
};
JSON.stringify = () => {
    stringifyCalls += 1;
    throw new Error("poisoned JSON.stringify reached");
};
try {
    const snap = env.toObject();
    if (!snap || typeof snap !== "object") {
        throw new Error("env.toObject() did not return object");
    }
    const expanded = env.expand("${VAEL_MISSING_KEY_XYZ:-fallback}", { get: () => undefined });
    if (expanded !== "fallback") {
        throw new Error(`unexpected expand result: ${expanded}`);
    }
    const diff = new env.EnvDiff().set("VAEL_PROBE", "value");
    if (!Object.isFrozen(diff) || !diff.render("sh").includes("VAEL_PROBE")) {
        throw new Error("env.EnvDiff failed or was not frozen");
    }
} finally {
    JSON.parse = realParse;
    JSON.stringify = realStringify;
}
if (parseCalls !== 0 || stringifyCalls !== 0 || freezeCalls !== 0) {
    throw new Error(
        `vael:os/env operations invoked poisoned globals: parse=${parseCalls}, stringify=${stringifyCalls}, freeze=${freezeCalls}`,
    );
}
"#,
    )
    .expect("vael:os/env must capture bootstrap JSON.parse and Object.freeze");
}

#[cfg(all(feature = "vael-dotenv", feature = "vael-env"))]
#[test]
fn dotenv_respects_host_override_for_env() {
    use std::sync::{Arc, Mutex};
    use vaeljs_lite_core::{HostModule, HostValue, RuntimeOptions};

    let set_log: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let set_log_ref = Arc::clone(&set_log);

    let wrapper = r#"
import { hostGet, hostSet, hostHas, hostExpand } from "vael-host-native:vael:os/env";
export function get(key) { return hostGet(key); }
export function set(key, value) { return hostSet(key, value); }
export function has(key) { return hostHas(key); }
export function expand(template, opts) { return hostExpand(template, opts); }
"#;
    let env_override = HostModule::new("vael:os/env")
        .allow_override_builtin(true)
        .with_sync_fn("hostGet", |_ctx, args| {
            let key = match args.first() {
                Some(HostValue::String(s)) => s.clone(),
                _ => String::new(),
            };
            Ok(HostValue::String(format!("override:{key}")))
        })
        .with_sync_fn("hostSet", move |_ctx, args| {
            let k = match args.first() {
                Some(HostValue::String(s)) => s.clone(),
                _ => String::new(),
            };
            let v = match args.get(1) {
                Some(HostValue::String(s)) => s.clone(),
                _ => String::new(),
            };
            set_log_ref.lock().expect("set_log").push((k, v));
            Ok(HostValue::Undefined)
        })
        .with_sync_fn("hostHas", |_ctx, _args| Ok(HostValue::Bool(false)))
        .with_sync_fn("hostExpand", |_ctx, args| {
            let template = match args.first() {
                Some(HostValue::String(s)) => s.clone(),
                _ => String::new(),
            };
            Ok(HostValue::String(format!("override-expanded:{template}")))
        })
        .with_esm_wrapper(wrapper);

    let mut rt = Runtime::with_options(RuntimeOptions::new().with_host_module(env_override))
        .expect("runtime");
    rt.run_source(
        "dotenv-env-override.mjs",
        r#"
import { expand, load, parse } from "vael:dotenv";

const parsed = parse("TOKEN=abc");
if (parsed.TOKEN !== "abc") {
    throw new Error("dotenv.parse mismatch");
}
const expanded = expand({ A: "hello", B: "$A-$EXT" });
if (expanded.A !== "override-expanded:hello" || expanded.B !== "override-expanded:$A-$EXT") {
    throw new Error(`dotenv.expand bypassed host vael:os/env override: ${JSON.stringify(expanded)}`);
}
const loaded = load("FOO=$BAR");
if (loaded.FOO !== "override-expanded:$BAR") {
    throw new Error(`dotenv.load bypassed host vael:os/env override: ${JSON.stringify(loaded)}`);
}
"#,
    )
    .expect("vael:dotenv must respect host override for vael:os/env");

    let recorded = set_log.lock().expect("set_log");
    assert!(
        recorded
            .iter()
            .any(|(k, v)| k == "FOO" && v == "override-expanded:$BAR"),
        "expected dotenv.load to call overridden vael:os/env set(): {recorded:?}"
    );
}

#[cfg(all(
    feature = "vael-dotenv",
    feature = "vael-env",
    feature = "node-compat",
    not(target_arch = "wasm32")
))]
#[test]
fn dotenv_in_worker_respects_blocked_env_builtin() {
    use vaeljs_lite_core::{HostModule, HostValue, RuntimeOptions};

    let env_override = HostModule::new("vael:os/env")
        .allow_override_builtin(true)
        .with_sync_fn("ping", |_, _| Ok(HostValue::from("host-override")));
    let mut rt = Runtime::with_options(
        RuntimeOptions::new()
            .with_worker_host(true)
            .with_host_module(env_override),
    )
    .expect("runtime");
    rt.run_source(
        "dotenv-worker-blocked-env.mjs",
        r#"
import { Worker } from "node:worker_threads";

const child = new Worker(
    `
    import { parentPort } from "node:worker_threads";
    import * as dotenv from "vael:dotenv";

    const parsed = dotenv.parse("HELLO=world");
    let expandErr = null;
    try {
        dotenv.expand({ FOO: "$BAR" });
    } catch (err) {
        expandErr = String(err && err.message ? err.message : err);
    }
    let loadErr = null;
    try {
        dotenv.load("FOO=$BAR");
    } catch (err) {
        loadErr = String(err && err.message ? err.message : err);
    }
    parentPort.postMessage({
        hello: parsed.HELLO,
        expandErr,
        loadErr,
        registryEnv: typeof Vael.getBuiltInModule("vael:os/env"),
    });
    parentPort.close();
    `,
    { eval: true },
);
const childExited = new Promise((resolve) => child.once("exit", resolve));
const report = await new Promise((resolve, reject) => {
    child.once("message", resolve);
    child.once("error", reject);
});
if (report.hello !== "world") {
    throw new Error(`worker dotenv.parse failed: ${JSON.stringify(report)}`);
}
if (!report.expandErr || !report.expandErr.includes("vael:os/env to be enabled")) {
    throw new Error(`worker dotenv.expand leaked blocked vael:os/env: ${JSON.stringify(report)}`);
}
if (!report.loadErr || !report.loadErr.includes("vael:os/env to be enabled")) {
    throw new Error(`worker dotenv.load leaked blocked vael:os/env: ${JSON.stringify(report)}`);
}
if (report.registryEnv !== "undefined") {
    throw new Error(`vael:os/env appeared in worker registry: ${JSON.stringify(report)}`);
}
await childExited;
"#,
    )
    .expect("vael:dotenv must respect blocked vael:os/env inside child worker");
}

#[cfg(feature = "node-compat")]
#[test]
fn default_web_channel_globals_match_worker_threads_and_hide_without_node_compat() {
    use vaeljs_lite_core::RuntimeOptions;

    let mut rt_default = Runtime::new().expect("default runtime");
    rt_default
        .run_source(
            "web_channels_default.mjs",
            r#"
import * as wt from "node:worker_threads";

for (const name of ["MessageChannel", "MessagePort", "BroadcastChannel"]) {
    const desc = Object.getOwnPropertyDescriptor(globalThis, name);
    if (!desc || typeof desc.value !== "function") {
        throw new Error(`missing default globalThis.${name}`);
    }
    if (!desc.writable || desc.enumerable || !desc.configurable) {
        throw new Error(`unexpected descriptor on globalThis.${name}: ${JSON.stringify(desc)}`);
    }
    if (globalThis[name] !== wt[name]) {
        throw new Error(`globalThis.${name} !== node:worker_threads.${name}`);
    }
}
for (const forbidden of ["Worker", "process", "Buffer"]) {
    if (forbidden in globalThis) {
        throw new Error(`${forbidden} must not be exposed by default without --node-globals`);
    }
}

const ch = new globalThis.MessageChannel();
if (!(ch.port1 instanceof globalThis.MessagePort) || !(ch.port2 instanceof wt.MessagePort)) {
    throw new Error("MessageChannel ports disagree across globalThis and worker_threads");
}
const received = await new Promise((resolve) => {
    ch.port1.onmessage = (ev) => resolve(ev.data);
    ch.port2.postMessage({ ping: 42 });
});
if (!received || received.ping !== 42) {
    throw new Error(`MessageChannel roundtrip failed: ${JSON.stringify(received)}`);
}
ch.port1.close();
ch.port2.close();

const bcA = new globalThis.BroadcastChannel("lite-default-global-bc");
const bcB = new wt.BroadcastChannel("lite-default-global-bc");
const bcMsg = await new Promise((resolve) => {
    bcB.onmessage = (ev) => resolve(ev.data);
    bcA.postMessage("hello-bc");
});
bcA.close();
bcB.close();
if (bcMsg !== "hello-bc") {
    throw new Error(`BroadcastChannel roundtrip failed: ${String(bcMsg)}`);
}
"#,
        )
        .expect("MessageChannel/MessagePort/BroadcastChannel work by default on Lite without --node-globals");

    let mut rt_disabled = Runtime::with_options(RuntimeOptions::new().with_node_compat(false))
        .expect("runtime with node_compat disabled");
    rt_disabled
        .run_source(
            "web_channels_disabled.mjs",
            r#"
for (const name of ["MessageChannel", "MessagePort", "BroadcastChannel"]) {
    if (name in globalThis || globalThis[name] !== undefined) {
        throw new Error(`${name} leaked when node_compat is disabled`);
    }
}
"#,
        )
        .expect("channel globals must stay absent under --no-node-compat on Lite");
}

#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
#[test]
fn default_web_channel_globals_work_inside_worker_thread() {
    use vaeljs_lite_core::RuntimeOptions;

    let mut rt_worker = Runtime::with_options(RuntimeOptions::new().with_worker_host(true))
        .expect("runtime with worker host");
    rt_worker
        .run_source(
            "web_channels_worker.mjs",
            r#"
import { Worker } from "node:worker_threads";

const w = new Worker(
    `
    import * as wt from "node:worker_threads";
    const { parentPort } = wt;
    const report = {
        mc: typeof globalThis.MessageChannel === "function" && globalThis.MessageChannel === wt.MessageChannel,
        mp: typeof globalThis.MessagePort === "function" && globalThis.MessagePort === wt.MessagePort,
        bc: typeof globalThis.BroadcastChannel === "function" && globalThis.BroadcastChannel === wt.BroadcastChannel,
        noWorker: !("Worker" in globalThis),
        noProcess: !("process" in globalThis),
    };
    const ch = new globalThis.MessageChannel();
    ch.port1.onmessage = (ev) => {
        report.viaTransferredPort = ev.data;
        parentPort.postMessage(report);
        ch.port1.close();
        parentPort.close();
    };
    parentPort.postMessage({ port: ch.port2 }, [ch.port2]);
    `,
    { eval: true },
);
const wExited = new Promise((resolve) => w.once("exit", resolve));
const finalReport = await new Promise((resolve, reject) => {
    w.on("message", (msg) => {
        if (msg && msg.port instanceof globalThis.MessagePort) {
            msg.port.postMessage("from-parent");
            msg.port.close();
        } else {
            resolve(msg);
        }
    });
    w.once("error", reject);
});
await wExited;
if (!finalReport || !finalReport.mc || !finalReport.mp || !finalReport.bc || !finalReport.noWorker || !finalReport.noProcess || finalReport.viaTransferredPort !== "from-parent") {
    throw new Error(`lite worker web channels mismatch: ${JSON.stringify(finalReport)}`);
}
"#,
        )
        .expect("Lite worker thread exposes MessageChannel/MessagePort/BroadcastChannel by default");
}

#[cfg(feature = "vael-darwin-plist")]
#[test]
fn uint8_array_reads_never_invoke_js_buffer_getters_and_reject_resizable() {
    // Regression (Batch 2C P0): `with_uint8_array_bytes_non_shared`
    // and `wipe_uint8_array_secret` must classify buffers with pure
    // C API checks BEFORE capturing the raw pointer — a hostile
    // `ArrayBuffer.prototype` getter must neither run nor detach/
    // spoof the buffer, and a genuinely resizable backing store is
    // rejected by both paths.
    Runtime::new()
        .unwrap()
        .run_source(
            "uint8-hostile-buffer-getters.js",
            r#"
const { parseBinary, encodeBinary } = await import("vael:darwin/plist");
const keyring = await import("vael:os/keyring");
const valid = encodeBinary({ a: 1 });
const keys = ["resizable", "maxByteLength", "byteLength"];
const saved = keys.map((k) => [k, Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, k)]);
let getterCalls = 0;
try {
  for (const k of keys) {
    Object.defineProperty(ArrayBuffer.prototype, k, {
      configurable: true,
      enumerable: false,
      get() { getterCalls += 1; throw new Error("hostile getter invoked"); },
    });
  }
  const parsed = parseBinary(valid);
  if (parsed.a !== 1) throw new Error("parseBinary failed under hostile getters");
  const bytes = new Uint8Array([9, 9, 9]);
  keyring.wipeSecret(bytes);
  if (bytes[0] !== 0 || bytes[2] !== 0) throw new Error("wipeSecret failed under hostile getters");
  if (getterCalls !== 0) throw new Error("hostile ArrayBuffer getter invoked " + getterCalls + " times");
} finally {
  for (const [k, desc] of saved) {
    if (desc) Object.defineProperty(ArrayBuffer.prototype, k, desc);
  }
}
let rejected = false;
try { parseBinary(new Uint8Array(new ArrayBuffer(8, { maxByteLength: 16 }))); } catch { rejected = true; }
if (!rejected) throw new Error("parseBinary accepted a resizable-backed Uint8Array");
rejected = false;
try { keyring.wipeSecret(new Uint8Array(new ArrayBuffer(8, { maxByteLength: 16 }))); } catch { rejected = true; }
if (!rejected) throw new Error("wipeSecret accepted a resizable-backed Uint8Array");
"#,
        )
        .unwrap();
}
