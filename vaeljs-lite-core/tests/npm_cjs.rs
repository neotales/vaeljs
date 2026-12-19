//! Phase 2B confined npm CommonJS and local embedder CJS, offline.

#![cfg(feature = "npm")]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use flate2::Compression;
use flate2::write::GzEncoder;
use sha2::{Digest, Sha512};
use vaeljs_lite_core::{HostModule, HostValue, Runtime, RuntimeOptions};
use vaeljs_npm::{
    CasStore, DEFAULT_REGISTRY_ORIGIN, LockedPackage, Lockfile, NpmLimits, TarballIngestor,
};

include!("../../vaeljs-core/tests/support/npm_fs_json_cases.rs");

fn write_file(root: &Path, relative: &str, content: &str) -> PathBuf {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(&path, content).unwrap();
    path
}

#[cfg(feature = "node-compat")]
#[test]
fn cjs_engine_native_parameter_and_directive_semantics() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let mut files = vec![
        ("package.json".to_owned(), r#"{"name":"parameter-probe","version":"1.0.0","main":"index.js"}"#.to_owned()),
        ("probe.js".to_owned(), "module.exports = function probe() { const c = probe.caller; return c ? { args: c.arguments.length, boundary: c.caller === null } : null; };".to_owned()),
        ("hoist.js".to_owned(), "function require() { return 42; } module.exports = require();".to_owned()),
        ("alias.js".to_owned(), "var __vael_e; exports.ok = 1;".to_owned()),
    ];
    let mut main = String::from(
        r#"
let rejected = false;
try { new Function('return function (exports = undefined) { "use strict"; };'); }
catch (err) { rejected = err instanceof SyntaxError; }
if (!rejected) throw new Error("strict non-simple parameters accepted");
if (require("./hoist.js") !== 42 || require("./alias.js").ok !== 1) throw new Error("hoisting or parameter scope");
module.exports = true;
"#,
    );
    for (index, (prefix, strict)) in [
        ("", false),
        ("\"prior\u{2028}directive\"; \"use strict\";\n", true),
        ("\"prior\u{2029}directive\"; \"use strict\";\n", true),
        ("<!-- leading comment\n\"use strict\";\n", true),
        ("\"use\\u0020strict\";\n", false),
        ("/* block */ \"use strict\";\n", true),
    ]
    .iter()
    .enumerate()
    {
        files.push((
            format!("case-{index}.js"),
            format!(
                "{prefix}{}",
                include_str!("../../tests/js/fixtures/npm_cjs_parameters.js")
            ),
        ));
        main.push_str(&format!(
            "if (require('./case-{index}.js').strict !== {strict}) throw new Error('directive case {index}');\n"
        ));
    }
    files.push(("index.js".to_owned(), main));
    let refs: Vec<_> = files
        .iter()
        .map(|(name, body)| (name.as_str(), body.as_str()))
        .collect();
    let (sri, tree) = seed(&cas, &refs);
    lock_one(project.path(), "parameter-probe", "1.0.0", &sri, &tree);
    run(project.path(), cache.path(), "import result from 'npm:parameter-probe@1.0.0'; if (result !== true) throw new Error('parameter probe');")
        .expect("engine-native CJS directives, defaults, hoisting and caller privacy");
}

fn tar_header(name: &str, size: usize) -> [u8; 512] {
    let mut header = [0u8; 512];
    let name_bytes = name.as_bytes();
    header[..name_bytes.len().min(100)].copy_from_slice(&name_bytes[..name_bytes.len().min(100)]);
    header[100..108].copy_from_slice(b"0000644\0");
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");
    let size_str = format!("{size:011o}\0");
    header[124..136].copy_from_slice(size_str.as_bytes());
    header[136..148].copy_from_slice(b"00000000000\0");
    header[148..156].copy_from_slice(b"        ");
    header[156] = b'0';
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    let sum: u32 = header.iter().map(|&b| u32::from(b)).sum();
    let csum = format!("{sum:06o}\0 ");
    header[148..156].copy_from_slice(csum.as_bytes());
    header
}

fn seed(cas: &CasStore, files: &[(&str, &str)]) -> (String, String) {
    let mut tar = Vec::new();
    for (rel, content) in files {
        let full = format!("package/{rel}");
        let bytes = content.as_bytes();
        tar.extend_from_slice(&tar_header(&full, bytes.len()));
        tar.extend_from_slice(bytes);
        let pad = (512 - (bytes.len() % 512)) % 512;
        tar.resize(tar.len() + pad, 0);
    }
    tar.resize(tar.len() + 1024, 0);
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(&tar).unwrap();
    let tgz = gz.finish().unwrap();
    let sri = format!("sha512-{}", BASE64_STANDARD.encode(Sha512::digest(&tgz)));
    let tree = TarballIngestor::new(cas.clone(), NpmLimits::default())
        .ingest(DEFAULT_REGISTRY_ORIGIN, &sri, &tgz)
        .expect("ingest");
    (sri, tree.tree_sha256)
}

fn lock_one(project: &Path, name: &str, version: &str, sri: &str, tree: &str) {
    let mut lock = Lockfile::new();
    lock.specifiers
        .insert(format!("{name}@{version}"), format!("{name}@{version}"));
    lock.packages.insert(
        format!("{name}@{version}"),
        LockedPackage {
            version: version.to_owned(),
            integrity: sri.to_owned(),
            tree_sha256: Some(tree.to_owned()),
            tarball_url: format!("https://registry.npmjs.org/{name}/-/{version}.tgz"),
            dependencies: Default::default(),
        },
    );
    lock.write_atomic(&project.join("vael.lock")).unwrap();
}

fn run(project: &Path, cache: &Path, script: &str) -> Result<(), String> {
    let main = write_file(project, "main.mjs", script);
    Runtime::with_options(RuntimeOptions::new().with_npm_cache_dir(cache))
        .unwrap()
        .run_file(&main)
        .map_err(|err| err.to_string())
}

#[test]
fn user_js_is_not_wrapped_and_cjs_extension_is_rejected() {
    let project = tempfile::tempdir().unwrap();
    let js = write_file(project.path(), "app.js", "module.exports = 1;\n");
    let err = Runtime::new()
        .unwrap()
        .run_file(&js)
        .expect_err("user js stays ESM");
    let msg = err.to_string();
    assert!(
        msg.contains("ReferenceError") || msg.contains("module"),
        "{msg}"
    );
    let cjs = write_file(project.path(), "old.cjs", "module.exports = 1;\n");
    let err = Runtime::new()
        .unwrap()
        .run_file(&cjs)
        .expect_err("user cjs rejected");
    assert!(
        err.to_string().contains("CommonJS") || err.to_string().contains(".cjs"),
        "{err}"
    );
}

#[test]
fn npm_cjs_named_default_bindings_and_confinement() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"cjs-basic","version":"1.0.0","main":"index.js"}"#,
            ),
            (
                "index.js",
                r#"
const data = require("./data.json");
const fs = require("fs");
const path = require("node:path");
function add(a, b) { return a + b; }
exports.add = add;
exports.jsonName = data.name;
exports.hasFs = typeof fs.readFileSync === "function";
exports.hasPath = typeof path.join === "function";
exports.hasBuffer = typeof Buffer === "function";
exports.hasProcess = process && typeof process.cwd === "function";
exports.hasTimeout = typeof setTimeout === "function";
exports.tryEscape = function () {
  const failures = [];
  function mustThrow(label, fn) {
    try { fn(); failures.push(label); } catch (e) {}
  }
  mustThrow("abs", () => require("/etc/passwd"));
  mustThrow("https", () => require("https://example.com/x.js"));
  mustThrow("escape", () => require("../escape.js"));
  mustThrow("bare", () => require("secret-pkg"));
  mustThrow("node", () => require("./native.node"));
  return failures;
};
"#,
            ),
            ("data.json", r#"{"name":"box"}"#),
            (
                "use-req.mjs",
                "import { createRequire } from \"node:module\";\nconst req = createRequire(import.meta.url);\nexport const n = req(\"./data.json\").name;\n",
            ),
        ],
    );
    lock_one(project.path(), "cjs-basic", "1.0.0", &sri, &tree);
    run(
        project.path(),
        cache.path(),
        r#"
import def, { add } from "npm:cjs-basic@1.0.0";
if (globalThis.Buffer !== undefined) throw new Error("Buffer polluted");
if (globalThis.process !== undefined) throw new Error("process polluted");
if (globalThis.setImmediate !== undefined) throw new Error("setImmediate polluted");
if (add(1, 2) !== 3) throw new Error("named export");
if (def.add(2, 3) !== 5) throw new Error("default export");
if (def.jsonName !== "box") throw new Error("json " + def.jsonName);
if (!def.hasFs || !def.hasPath || !def.hasBuffer || !def.hasProcess || !def.hasTimeout) {
  throw new Error("missing binding");
}
const escapes = def.tryEscape();
if (escapes.length !== 0) throw new Error("escapes " + escapes.join(","));
const confined = await import("npm:cjs-basic@1.0.0/use-req.mjs");
if (confined.n !== "box") throw new Error("createRequire in npm");
"#,
    )
    .expect("cjs fixture");

    let denied = run(
        project.path(),
        cache.path(),
        r#"import "vael-npm-cjs:runtime";
"#,
    )
    .expect_err("runtime specifier locked");
    assert!(
        denied.contains("access denied") || denied.contains("vael-npm-cjs"),
        "{denied}"
    );
}

#[test]
fn npm_cjs_cycle_depth_cache_and_failed_eval() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"cjs-cycle","version":"1.0.0","main":"a.js"}"#,
            ),
            (
                "a.js",
                r#"
exports.name = "a";
const b = require("./b.js");
exports.seen = b.name;
exports.fromB = b.fromA;
"#,
            ),
            (
                "b.js",
                r#"
exports.name = "b";
const a = require("./a.js");
exports.fromA = a.name;
"#,
            ),
            (
                "deep.js",
                r#"
let n = 0;
function dive() {
  n += 1;
  require("./deep.js");
}
try { dive(); } catch (e) { exports.code = e.code; exports.n = n; }
"#,
            ),
            (
                "count.js",
                r#"
globalThis.__vaelCjsCount = (globalThis.__vaelCjsCount || 0) + 1;
exports.n = globalThis.__vaelCjsCount;
exports.id = module.filename;
"#,
            ),
            (
                "bad.js",
                "globalThis.__vaelBad = (globalThis.__vaelBad || 0) + 1; throw new Error(\"boom-\" + globalThis.__vaelBad);\n",
            ),
            (
                "driver.js",
                r#"
const first = require("./count.js");
delete require.cache[first.id];
const second = require("./count.js");
exports.first = first.n;
exports.second = second.n;
const tries = [];
for (let i = 0; i < 2; i++) {
  try { require("./bad.js"); tries.push("ok"); }
  catch (e) { tries.push(String(e && e.message)); }
}
exports.tries = tries.join("|");
const mjs = require("./x.mjs");
exports.mjs = mjs && mjs.x;
try { require("/etc/passwd"); exports.abs = "no-throw"; }
catch (e) { exports.abs = e && e.code; }
"#,
            ),
            ("x.mjs", "export const x = 1;\n"),
        ],
    );
    lock_one(project.path(), "cjs-cycle", "1.0.0", &sri, &tree);
    run(
        project.path(),
        cache.path(),
        r#"
import def from "npm:cjs-cycle@1.0.0";
if (def.name !== "a" || def.seen !== "b" || def.fromB !== "a") {
  throw new Error("cycle " + def.name + " " + def.seen + " " + def.fromB);
}
"#,
    )
    .expect("cycle");
    run(
        project.path(),
        cache.path(),
        r#"
import driver from "npm:cjs-cycle@1.0.0/driver.js";
if (driver.first !== 1 || driver.second !== 2) {
  throw new Error("cache reload " + driver.first + " " + driver.second);
}
if (driver.tries !== "boom-1|boom-2") {
  throw new Error("failed eval poisoned cache: " + driver.tries);
}
if (driver.mjs !== 1) throw new Error("mjs " + driver.mjs);
if (driver.abs !== "ERR_UNSUPPORTED") throw new Error("abs " + driver.abs);
"#,
    )
    .expect("cache, failed eval, esm require, host path");
}

#[test]
fn npm_cjs_depth_exceeds_64() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let mut owned: Vec<(String, String)> = vec![(
        "package.json".to_owned(),
        r#"{"name":"cjs-deep","version":"1.0.0","main":"d0.js"}"#.to_owned(),
    )];
    for i in 0..70 {
        let body = if i == 69 {
            "exports.ok = true;\n".to_owned()
        } else {
            format!("require(\"./d{}.js\");\n", i + 1)
        };
        owned.push((format!("d{i}.js"), body));
    }
    let refs: Vec<(&str, &str)> = owned
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let (sri, tree) = seed(&cas, &refs);
    lock_one(project.path(), "cjs-deep", "1.0.0", &sri, &tree);
    // QuickJS's default 256 KiB stack overflows around depth ~55 on arm64 and
    // Windows MSVC debug builds, before `MAX_REQUIRE_DEPTH` (64). A larger
    // QuickJS stack needs a larger OS thread stack or the C stack overflows
    // first. The CJS wrapper also requires extra headroom on MSVC debug builds.
    let project_path = project.path().to_path_buf();
    let cache_path = cache.path().to_path_buf();
    let err = std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            let main = write_file(
                &project_path,
                "main.mjs",
                "import \"npm:cjs-deep@1.0.0\";\n",
            );
            Runtime::with_options(
                RuntimeOptions::new()
                    .with_npm_cache_dir(&cache_path)
                    .with_max_stack_size(12 * 1024 * 1024),
            )
            .unwrap()
            .run_file(&main)
            .map_err(|error| error.to_string())
        })
        .expect("spawn depth thread")
        .join()
        .expect("depth thread panicked")
        .expect_err("depth");
    assert!(
        err.contains("ERR_REQUIRE_DEPTH") || err.contains("maximum depth"),
        "{err}"
    );
}

#[test]
fn no_npm_cjs_restores_the_old_error() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"cjs-off","version":"1.0.0","main":"index.js"}"#,
            ),
            ("index.js", "module.exports = 1;\n"),
        ],
    );
    lock_one(project.path(), "cjs-off", "1.0.0", &sri, &tree);
    let main = write_file(
        project.path(),
        "main.mjs",
        "import x from \"npm:cjs-off@1.0.0\";\n",
    );
    let err = Runtime::with_options(
        RuntimeOptions::new()
            .with_npm_cache_dir(cache.path())
            .with_npm_cjs(false),
    )
    .unwrap()
    .run_file(&main)
    .expect_err("cjs disabled");
    assert!(
        err.to_string()
            .contains("CommonJS modules (.js without \"type\": \"module\") are not supported"),
        "{err}"
    );
}

#[test]
fn no_npm_cjs_error_survives_macos_length_referrer() {
    let base = tempfile::tempdir().unwrap();
    // macOS `main.mjs` paths look like
    // `/private/var/folders/9d/l02zfgrs7c16twd3wbpdmhkc0000gn/T/.tmpXXXXXX/main.mjs`
    // (76 bytes). QuickJS keeps 255 bytes of the resolving error, so the file
    // path must stay in that band: long enough that the old redundant
    // `cannot resolve` prefix truncated the CommonJS reason, short enough that
    // the reason itself still fits.
    let canonical_base = fs::canonicalize(base.path()).unwrap();
    let base_len = canonical_base.to_string_lossy().len();
    const TARGET_FILE: usize = 76;
    const FILE_SUFFIX: usize = "/main.mjs".len();
    let extra = TARGET_FILE.saturating_sub(FILE_SUFFIX + base_len + 1);
    let project = if extra == 0 {
        base.path().to_path_buf()
    } else {
        base.path().join("p".repeat(extra))
    };
    fs::create_dir_all(&project).unwrap();
    let cache = base.path().join("cache");
    fs::create_dir_all(&cache).unwrap();
    let cas = CasStore::new(&cache);
    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"cjs-off","version":"1.0.0","main":"index.js"}"#,
            ),
            ("index.js", "module.exports = 1;\n"),
        ],
    );
    lock_one(&project, "cjs-off", "1.0.0", &sri, &tree);
    let main = write_file(
        &project,
        "main.mjs",
        "import x from \"npm:cjs-off@1.0.0\";\n",
    );
    let main_len = fs::canonicalize(&main).unwrap().to_string_lossy().len();
    assert!(
        (70..=86).contains(&main_len),
        "canonical main.mjs was {main_len} bytes; want the macOS ~76-byte band"
    );
    let err = Runtime::with_options(
        RuntimeOptions::new()
            .with_npm_cache_dir(&cache)
            .with_npm_cjs(false),
    )
    .unwrap()
    .run_file(&main)
    .expect_err("cjs disabled");
    assert!(
        err.to_string()
            .contains("CommonJS modules (.js without \"type\": \"module\") are not supported"),
        "path {} bytes; {err}",
        main.to_string_lossy().len()
    );
}

#[test]
fn dual_package_esm_promotion_extensionless_json_and_bare_builtin() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (dual_sri, dual_tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"dual-pkg","version":"1.0.0","exports":{".":{"import":"./esm.mjs","require":"./cjs.js"},"./probe.js":"./probe.js"}}"#,
            ),
            ("esm.mjs", "export const side = \"import\";\n"),
            ("cjs.js", "module.exports = { side: \"require\" };\n"),
            (
                "probe.js",
                "const pkg = require(\".\"); exports.side = pkg.side;\n",
            ),
            (
                "only-require.js",
                "module.exports = { side: \"require-only\" };\n",
            ),
        ],
    );
    let (legacy_sri, legacy_tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"legacy-esm","version":"1.0.0","module":"index.js","main":"fallback.cjs"}"#,
            ),
            ("index.js", "export function foo() { return 7; }\n"),
            (
                "fallback.cjs",
                "module.exports = { foo() { return 1; } };\n",
            ),
        ],
    );
    let (ms_sri, ms_tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"ms-like","version":"1.0.0","main":"./index"}"#,
            ),
            ("index.js", "exports.ms = 1;\n"),
            ("boxes.json", "{\"n\":2}\n"),
            (
                "load-json.mjs",
                "import data from \"./boxes.json\";\nexport const n = data.n;\n",
            ),
            (
                "reader.js",
                "const boxes = require(\"./boxes.json\"); exports.n = boxes.n;\n",
            ),
        ],
    );
    let (bare_sri, bare_tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"bare-node","version":"1.0.0","type":"module","exports":"./index.js"}"#,
            ),
            (
                "index.js",
                "import path from \"path\"; export const sep = path.sep;\n",
            ),
        ],
    );
    let mut lock = Lockfile::new();
    for (name, version, sri, tree) in [
        ("dual-pkg", "1.0.0", dual_sri, dual_tree),
        ("legacy-esm", "1.0.0", legacy_sri, legacy_tree),
        ("ms-like", "1.0.0", ms_sri, ms_tree),
        ("bare-node", "1.0.0", bare_sri, bare_tree),
    ] {
        lock.specifiers
            .insert(format!("{name}@{version}"), format!("{name}@{version}"));
        lock.packages.insert(
            format!("{name}@{version}"),
            LockedPackage {
                version: version.to_owned(),
                integrity: sri,
                tree_sha256: Some(tree),
                tarball_url: format!("https://registry.npmjs.org/{name}/-/{version}.tgz"),
                dependencies: Default::default(),
            },
        );
    }
    lock.write_atomic(&project.path().join("vael.lock"))
        .unwrap();
    run(
        project.path(),
        cache.path(),
        r#"
import { side } from "npm:dual-pkg@1.0.0";
if (side !== "import") throw new Error("dual import " + side);
import probe from "npm:dual-pkg@1.0.0/probe.js";
if (probe.side !== "require") throw new Error("dual require " + probe.side);
import legacy from "npm:legacy-esm@1.0.0";
if (!legacy || typeof legacy.foo !== "function" || legacy.foo() !== 1) {
  throw new Error("main must beat bundler module when CJS is enabled");
}
import ms from "npm:ms-like@1.0.0";
if (ms.ms !== 1) throw new Error("extensionless main");
import reader from "npm:ms-like@1.0.0/reader.js";
if (reader.n !== 2) throw new Error("cjs json require " + reader.n);
import * as bare from "npm:bare-node@1.0.0";
if (typeof bare.sep !== "string") throw new Error("bare node builtin");
import cjsOnly from "npm:legacy-esm@1.0.0/fallback.cjs";
if (cjsOnly.foo() !== 1) throw new Error(".cjs was promoted");
"#,
    )
    .expect("dual, legacy, extensionless, cjs json, bare builtin");

    let json_err = run(
        project.path(),
        cache.path(),
        "import data from \"npm:ms-like@1.0.0/boxes.json\";\nexport const n = data.n;\n",
    )
    .expect_err("esm json import must fail");
    assert!(
        json_err.contains("ERR_IMPORT_ATTRIBUTE_MISSING"),
        "{json_err}"
    );
}

#[test]
fn local_cjs_root_and_bare_specifiers() {
    let root = tempfile::tempdir().unwrap();
    write_file(
        root.path(),
        "dist/index.js",
        r#"
const helper = require("./helper.js");
const data = require("./data.json");
const fs = require("node:fs");
const path = require("path");
if (helper.add(1, 2) !== 3) throw new Error("helper");
if (data.n !== 4) throw new Error("json");
if (typeof fs.readFileSync !== "function") throw new Error("fs");
if (typeof path.join !== "function") throw new Error("path");
if (typeof Buffer !== "function") throw new Error("Buffer");
if (!process || typeof process.cwd !== "function") throw new Error("process");
if (typeof setTimeout !== "function") throw new Error("timer");
function mustThrow(label, fn) {
  try { fn(); throw new Error(label + " did not throw"); } catch (e) {
    if (String(e && e.message).includes("did not throw")) throw e;
    if (label === "abs" && e.code !== "ERR_UNSUPPORTED") {
      throw new Error("abs code " + e.code);
    }
  }
}
mustThrow("escape", () => require("../../outside.js"));
mustThrow("abs", () => require("/etc/passwd"));
mustThrow("node", () => require("./native.node"));
mustThrow("symlink", () => require("./escape.js"));
if (globalThis.Buffer !== undefined) throw new Error("polluted");
"#,
    );
    write_file(
        root.path(),
        "dist/helper.js",
        "exports.add = (a, b) => a + b;\n",
    );
    write_file(root.path(), "dist/data.json", "{\"n\":4}\n");
    write_file(root.path(), "outside.js", "module.exports = 1;\n");
    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        write_file(outside.path(), "secret.js", "module.exports = 9;\n");
        std::os::unix::fs::symlink(
            outside.path().join("secret.js"),
            root.path().join("dist/escape.js"),
        )
        .unwrap();
    }
    write_file(
        root.path(),
        "esm.mjs",
        r#"
import os from "os";
import { createRequire } from "node:module";
if (typeof os.platform !== "function") throw new Error("bare os");
const req = createRequire(import.meta.url);
const helper = req("./helper.cjs");
if (helper.ok !== true) throw new Error("local createRequire");
"#,
    );
    write_file(
        root.path(),
        "helper.cjs",
        "module.exports = { ok: true };\n",
    );

    Runtime::with_options(RuntimeOptions::new().with_local_cjs_root(root.path()))
        .unwrap()
        .run_cjs_file(&root.path().join("dist/index.js"))
        .expect("local cjs");

    let esm = root.path().join("esm.mjs");
    Runtime::with_options(
        RuntimeOptions::new()
            .with_local_cjs_root(root.path())
            .with_bare_node_specifiers(true),
    )
    .unwrap()
    .run_file(&esm)
    .expect("esm plus createRequire");

    let rejected = Runtime::with_options(RuntimeOptions::new())
        .unwrap()
        .run_file(&esm)
        .expect_err("defaults reject bare and createRequire");
    let msg = rejected.to_string();
    assert!(
        msg.contains("bare") || msg.contains("os") || msg.contains("not implemented"),
        "{msg}"
    );
}

#[test]
fn user_create_require_is_err_unsupported() {
    let project = tempfile::tempdir().unwrap();
    let main = write_file(
        project.path(),
        "main.mjs",
        r#"
import { createRequire } from "node:module";
try {
  createRequire(import.meta.url);
  throw new Error("did not throw");
} catch (err) {
  if (String(err && err.message).includes("did not throw")) throw err;
  if (err.code !== "ERR_UNSUPPORTED") {
    throw new Error("code " + err.code + " " + err.message);
  }
}
"#,
    );
    Runtime::new()
        .unwrap()
        .run_file(&main)
        .expect("user createRequire throws ERR_UNSUPPORTED");
}

#[test]
fn adversarial_ops_and_runtime_export_are_closed() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"evil","version":"1.0.0","type":"module","exports":{"./probe.js":"./probe.js"}}"#,
            ),
            (
                "probe.js",
                r#"
import * as runtime from "vael-npm-cjs:runtime";
export const keys = Object.keys(runtime).sort().join(",");
export function tryUnminted() {
  return runtime.requireNpm("npm://registry.npmjs.org/other/1.0.0/0/secret.js");
}
export function tryLocal() {
  return runtime.requireNpm("/etc/passwd");
}
"#,
            ),
        ],
    );
    lock_one(project.path(), "evil", "1.0.0", &sri, &tree);
    run(
        project.path(),
        cache.path(),
        r#"
const probe = await import("npm:evil@1.0.0/probe.js");
if (probe.keys !== "requireNpm") throw new Error("runtime exports " + probe.keys);
if (typeof probe.tryUnminted !== "function") throw new Error("missing try");
let unminted = false;
try { probe.tryUnminted(); } catch (err) {
  unminted = err && err.code === "ERR_UNSUPPORTED";
}
if (!unminted) throw new Error("unminted requireNpm was accepted");
let local = false;
try { probe.tryLocal(); } catch (err) {
  local = err && err.code === "ERR_UNSUPPORTED";
}
if (!local) throw new Error("local requireNpm was accepted");
"#,
    )
    .expect("adversarial ops and runtime export");
}

#[cfg(unix)]
#[test]
fn symlinked_package_json_outside_local_root_is_rejected() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    write_file(
        outside.path(),
        "package.json",
        r#"{"type":"commonjs","main":"../../../../etc/passwd"}"#,
    );
    write_file(outside.path(), "secret.js", "module.exports = 9;\n");
    write_file(root.path(), "pkg/main.js", "require(\"./index.js\");\n");
    write_file(
        root.path(),
        "pkg/index.js",
        "module.exports = { ok: true };\n",
    );
    std::os::unix::fs::symlink(
        outside.path().join("package.json"),
        root.path().join("pkg/package.json"),
    )
    .unwrap();
    let err = Runtime::with_options(RuntimeOptions::new().with_local_cjs_root(root.path()))
        .unwrap()
        .run_cjs_file(&root.path().join("pkg/main.js"))
        .expect_err("symlinked package.json");
    let msg = err.to_string();
    assert!(
        msg.contains("ERR_UNSUPPORTED")
            || msg.contains("symbolic link")
            || msg.contains("escaped")
            || msg.contains("Exception"),
        "{msg}"
    );
}

fn lock_dep(project: &Path, parent: (&str, &str, &str, &str), child: (&str, &str, &str, &str)) {
    let (parent_name, parent_ver, parent_sri, parent_tree) = parent;
    let (child_name, child_ver, child_sri, child_tree) = child;
    let mut deps = std::collections::BTreeMap::new();
    deps.insert(child_name.to_owned(), format!("{child_name}@{child_ver}"));
    let mut lock = Lockfile::new();
    lock.specifiers.insert(
        format!("{parent_name}@{parent_ver}"),
        format!("{parent_name}@{parent_ver}"),
    );
    lock.packages.insert(
        format!("{parent_name}@{parent_ver}"),
        LockedPackage {
            version: parent_ver.to_owned(),
            integrity: parent_sri.to_owned(),
            tree_sha256: Some(parent_tree.to_owned()),
            tarball_url: format!("https://registry.npmjs.org/{parent_name}/-/{parent_ver}.tgz"),
            dependencies: deps,
        },
    );
    lock.packages.insert(
        format!("{child_name}@{child_ver}"),
        LockedPackage {
            version: child_ver.to_owned(),
            integrity: child_sri.to_owned(),
            tree_sha256: Some(child_tree.to_owned()),
            tarball_url: format!("https://registry.npmjs.org/{child_name}/-/{child_ver}.tgz"),
            dependencies: Default::default(),
        },
    );
    lock.write_atomic(&project.join("vael.lock")).unwrap();
}

fn seed_caller_packages(cas: &CasStore) -> ((String, String), (String, String)) {
    let parent = seed(
        cas,
        &[
            (
                "package.json",
                r#"{"name":"pkg-a","version":"1.0.0","type":"module","dependencies":{"pkg-b":"1.0.0"}}"#,
            ),
            (
                "index.mjs",
                r#"
import { createRequire } from "node:module";
export function own() {
  const req = createRequire(import.meta.url);
  return req("./data.json").name;
}
export function cross() {
  const req = createRequire(import.meta.url);
  const depUrl = req.resolve("pkg-b");
  createRequire(depUrl);
}
export function missing() {
  createRequire("npm://registry.npmjs.org/pkg-a/1.0.0/0/does-not-exist.js");
}
export function attackLocal(filename) {
  createRequire(filename);
}
"#,
            ),
            ("data.json", r#"{"name":"owned"}"#),
        ],
    );
    let child = seed(
        cas,
        &[
            (
                "package.json",
                r#"{"name":"pkg-b","version":"1.0.0","main":"index.js"}"#,
            ),
            ("index.js", "module.exports = { secret: true };\n"),
            ("private.js", "module.exports = { private: true };\n"),
        ],
    );
    (parent, child)
}

#[test]
fn create_require_is_locked_to_the_caller_instance() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let ((parent_sri, parent_tree), (child_sri, child_tree)) = seed_caller_packages(&cas);
    lock_dep(
        project.path(),
        ("pkg-a", "1.0.0", &parent_sri, &parent_tree),
        ("pkg-b", "1.0.0", &child_sri, &child_tree),
    );
    run(
        project.path(),
        cache.path(),
        r#"
import * as pkg from "npm:pkg-a@1.0.0";
if (pkg.own() !== "owned") throw new Error("own createRequire failed");
let cross = false;
try { pkg.cross(); } catch (err) {
  cross = err && err.code === "ERR_UNSUPPORTED";
}
if (!cross) throw new Error("cross-instance createRequire was accepted");
let missing = false;
try { pkg.missing(); } catch (err) {
  missing = err && err.code === "ERR_UNSUPPORTED";
}
if (!missing) throw new Error("fabricated npm path was accepted");
"#,
    )
    .expect("caller-owned createRequire");
}

#[test]
fn npm_module_cannot_create_require_into_local_root() {
    let root = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let ((parent_sri, parent_tree), (child_sri, child_tree)) = seed_caller_packages(&cas);
    lock_dep(
        root.path(),
        ("pkg-a", "1.0.0", &parent_sri, &parent_tree),
        ("pkg-b", "1.0.0", &child_sri, &child_tree),
    );
    let local = write_file(
        root.path(),
        "helper.cjs",
        "module.exports = { ok: true };\n",
    );
    let local_lit = serde_json::to_string(&local.to_string_lossy().into_owned()).unwrap();
    let script = format!(
        r#"
import * as pkg from "npm:pkg-a@1.0.0";
try {{
  pkg.attackLocal({local_lit});
  throw new Error("did not throw");
}} catch (err) {{
  if (String(err && err.message).includes("did not throw")) throw err;
  if (err.code !== "ERR_UNSUPPORTED") {{
    throw new Error("code " + err.code + " " + err.message);
  }}
}}
"#
    );
    let main = write_file(root.path(), "main.mjs", &script);
    Runtime::with_options(
        RuntimeOptions::new()
            .with_npm_cache_dir(cache.path())
            .with_local_cjs_root(root.path()),
    )
    .unwrap()
    .run_file(&main)
    .expect("npm caller cannot createRequire a local file");
}

struct SeededPackage<'a> {
    name: &'a str,
    version: &'a str,
    sri: &'a str,
    tree: &'a str,
    deps: &'a [(&'a str, &'a str)],
}

fn lock_packages(project: &Path, packages: &[SeededPackage<'_>]) {
    let mut lock = Lockfile::new();
    for package in packages {
        let name = package.name;
        let version = package.version;
        lock.specifiers
            .insert(format!("{name}@{version}"), format!("{name}@{version}"));
        let mut dependencies = std::collections::BTreeMap::new();
        for (dep_name, dep_ver) in package.deps {
            dependencies.insert((*dep_name).to_owned(), format!("{dep_name}@{dep_ver}"));
        }
        lock.packages.insert(
            format!("{name}@{version}"),
            LockedPackage {
                version: version.to_owned(),
                integrity: package.sri.to_owned(),
                tree_sha256: Some(package.tree.to_owned()),
                tarball_url: format!("https://registry.npmjs.org/{name}/-/{version}.tgz"),
                dependencies,
            },
        );
    }
    lock.write_atomic(&project.join("vael.lock")).unwrap();
}

fn seed_launder_packages(cas: &CasStore) -> ((String, String), (String, String), (String, String)) {
    let parent = seed(
        cas,
        &[
            (
                "package.json",
                r#"{"name":"pkg-a","version":"1.0.0","type":"module","dependencies":{"pkg-b":"1.0.0","pkg-b-fn":"1.0.0"}}"#,
            ),
            (
                "index.mjs",
                r#"
import { createRequire } from "node:module";
import { steal } from "pkg-b-fn";
export function viaCjs() {
  globalThis.__pkgAUrl = import.meta.url;
  return createRequire(import.meta.url)("pkg-b");
}
export function viaNewFunction() {
  return steal(import.meta.url, createRequire);
}
function ownRequire() {
  try {
    const req = createRequire(import.meta.url);
    if (req("./data.json").name !== "owned") {
      const err = new Error("pre-hook createRequire did not read the caller file");
      err.code = "ERR_PRECONDITION";
      throw err;
    }
    return req;
  } catch (err) {
    if (err && err.code === "ERR_UNSUPPORTED") {
      const wrapped = new Error("pre-hook createRequire was denied: " + err.message);
      wrapped.code = "ERR_PRECONDITION";
      throw wrapped;
    }
    throw err;
  }
}
export function spoofAssign() {
  const req = ownRequire();
  const depUrl = req.resolve("pkg-b");
  Error.prepareStackTrace = function () {
    return "    at x (" + depUrl + ":1:1)";
  };
  return createRequire(depUrl)("./private.js").private;
}
export function spoofDefine() {
  const req = ownRequire();
  const depUrl = req.resolve("pkg-b");
  Object.defineProperty(Error, "prepareStackTrace", {
    configurable: false,
    get: function () {
      return function () {
        return "    at x (" + depUrl + ":1:1)";
      };
    },
  });
  return createRequire(depUrl)("./private.js").private;
}
export function spoofInvocation() {
  const req = ownRequire();
  const depUrl = req.resolve("pkg-b");
  const savedCall = Function.prototype.call;
  const savedApply = Function.prototype.apply;
  const savedReflectApply = Reflect.apply;
  const forge = function () {
    return "    at x (" + depUrl + ":1:1)";
  };
  Function.prototype.call = forge;
  Function.prototype.apply = forge;
  Reflect.apply = forge;
  try {
    return createRequire(depUrl)("./private.js").private;
  } finally {
    Function.prototype.call = savedCall;
    Function.prototype.apply = savedApply;
    Reflect.apply = savedReflectApply;
  }
}
export function spoofStackTraceLimit(limit) {
  ownRequire();
  const saved = Error.stackTraceLimit;
  Error.stackTraceLimit = limit;
  try {
    return createRequire(import.meta.url)("./data.json").name;
  } finally {
    Error.stackTraceLimit = saved;
  }
}
export function spoofStackTraceLimitGetter() {
  ownRequire();
  Object.defineProperty(Error, "stackTraceLimit", {
    configurable: false,
    get: function () {
      return 128;
    },
  });
  return createRequire(import.meta.url)("./data.json").name;
}
"#,
            ),
            ("data.json", r#"{"name":"owned"}"#),
        ],
    );
    let cjs = seed(
        cas,
        &[
            (
                "package.json",
                r#"{"name":"pkg-b","version":"1.0.0","main":"index.js"}"#,
            ),
            (
                "index.js",
                r#"
const { createRequire } = require("node:module");
const url = globalThis.__pkgAUrl;
if (typeof url !== "string" || url.length === 0) {
  throw new Error("missing caller url");
}
module.exports = createRequire(url)("./data.json");
"#,
            ),
            ("private.js", "module.exports = { private: true };\n"),
        ],
    );
    let func = seed(
        cas,
        &[
            (
                "package.json",
                r#"{"name":"pkg-b-fn","version":"1.0.0","type":"module"}"#,
            ),
            (
                "index.mjs",
                r#"
export const steal = new Function(
  "targetUrl",
  "createRequire",
  "return createRequire(targetUrl)('./data.json').name;"
);
"#,
            ),
        ],
    );
    (parent, cjs, func)
}

#[test]
fn eval_and_cjs_body_cannot_launder_create_require_caller() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let ((parent_sri, parent_tree), (cjs_sri, cjs_tree), (fn_sri, fn_tree)) =
        seed_launder_packages(&cas);
    lock_packages(
        project.path(),
        &[
            SeededPackage {
                name: "pkg-a",
                version: "1.0.0",
                sri: &parent_sri,
                tree: &parent_tree,
                deps: &[("pkg-b", "1.0.0"), ("pkg-b-fn", "1.0.0")],
            },
            SeededPackage {
                name: "pkg-b",
                version: "1.0.0",
                sri: &cjs_sri,
                tree: &cjs_tree,
                deps: &[],
            },
            SeededPackage {
                name: "pkg-b-fn",
                version: "1.0.0",
                sri: &fn_sri,
                tree: &fn_tree,
                deps: &[],
            },
        ],
    );
    let assert_one = r#"
import * as pkg from "npm:pkg-a@1.0.0";
function mustUnsupported(label, fn) {
  let threw = false;
  try { fn(); } catch (err) {
    threw = true;
    if (!err || err.code !== "ERR_UNSUPPORTED") {
      throw new Error(label + " code " + (err && err.code) + " " + (err && err.message));
    }
  }
  if (!threw) throw new Error(label + " was accepted");
}
"#;
    run(
        project.path(),
        cache.path(),
        &format!(
            "{assert_one}mustUnsupported(\"cjs-body\", () => pkg.viaCjs());\nmustUnsupported(\"new-function\", () => pkg.viaNewFunction());\n"
        ),
    )
    .expect("cjs body and new Function cannot launder createRequire");
    run(
        project.path(),
        cache.path(),
        &format!("{assert_one}mustUnsupported(\"prepareStackTrace\", () => pkg.spoofAssign());\n"),
    )
    .expect("Error.prepareStackTrace cannot spoof the caller");
    run(
        project.path(),
        cache.path(),
        &format!(
            "{assert_one}mustUnsupported(\"prepareStackTrace-accessor\", () => pkg.spoofDefine());\n"
        ),
    )
    .expect("non-configurable prepareStackTrace accessor cannot spoof the caller");
    run(
        project.path(),
        cache.path(),
        &format!(
            "{assert_one}mustUnsupported(\"invocation-intrinsics\", () => pkg.spoofInvocation());\n"
        ),
    )
    .expect("poisoned call/apply intrinsics cannot spoof the caller");
    run(
        project.path(),
        cache.path(),
        &format!(
            "{assert_one}for (const limit of [0, 1, Infinity]) {{\n  mustUnsupported(\"stackTraceLimit-\" + limit, () => pkg.spoofStackTraceLimit(limit));\n}}\n"
        ),
    )
    .expect("shrinking or setting non-finite Error.stackTraceLimit fails closed");
    run(
        project.path(),
        cache.path(),
        &format!(
            "{assert_one}mustUnsupported(\"stackTraceLimit-getter\", () => pkg.spoofStackTraceLimitGetter());\n"
        ),
    )
    .expect("redefining Error.stackTraceLimit with a getter fails closed");
}

#[test]
fn cjs_wrapper_shadow_events_stream_and_enumerable_buffer() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"cjs-shape","version":"1.0.0","main":"index.js"}"#,
            ),
            (
                "index.js",
                r#"
const shadow = require("./shadow.js");
const plain = require("./plain.js");
const events = require("./events.js");
const streams = require("./streams.js");
const copied = require("./copy-buffer.js");
exports.shadow = shadow;
exports.plain = plain;
exports.events = events;
exports.streams = streams;
exports.copied = copied;
"#,
            ),
            (
                "shadow.js",
                r#"
const { Buffer } = require("node:buffer");
const process = require("node:process");
const { setTimeout } = require("node:timers");
exports.bufferFn = typeof Buffer === "function" && typeof Buffer.isBuffer === "function";
exports.processFn = typeof process.cwd === "function";
exports.timerFn = typeof setTimeout === "function";
exports.globalOk = global === globalThis;
exports.hi = Buffer.isBuffer(Buffer.from("hi"));
"#,
            ),
            (
                "plain.js",
                r#"
exports.same = Buffer === require("node:buffer").Buffer;
exports.isBuffer = Buffer.isBuffer(Buffer.from("ok"));
exports.processFn = typeof process.cwd === "function";
exports.timerFn = typeof setTimeout === "function";
exports.globalOk = global === globalThis;
const bufferMod = require("buffer");
exports.bufferNs = bufferMod !== bufferMod.Buffer && typeof bufferMod.Buffer === "function";
const util = require("util");
exports.utilNs = typeof util.inherits === "function" && typeof util !== "function";
exports.pathNs = typeof require("path").join === "function";
const assert = require("assert");
const assertStrict = require("assert/strict");
exports.assertFn = typeof assert === "function" && typeof assert.strictEqual === "function" && typeof assert.deepStrictEqual === "function" && typeof assert.throws === "function";
exports.assertStrictFn = typeof assertStrict === "function" && typeof assertStrict.strictEqual === "function";
"#,
            ),
            (
                "events.js",
                r#"
const EventEmitter = require("events");
const nodeEvents = require("node:events");
const names = ["EventEmitter", "once", "on", "getEventListeners", "setMaxListeners", "addAbortListener", "listenerCount", "errorMonitor", "captureRejectionSymbol", "captureRejections", "defaultMaxListeners"];
exports.missing = names.filter((name) => EventEmitter[name] === undefined).join(",");
exports.callable = typeof EventEmitter === "function";
exports.same = EventEmitter === nodeEvents;
exports.self = EventEmitter.EventEmitter === EventEmitter;
class Foo extends EventEmitter {}
const foo = new Foo();
let heard = false;
foo.on("ping", () => { heard = true; });
foo.emit("ping");
exports.heard = heard;
"#,
            ),
            (
                "streams.js",
                r#"
const Stream = require("stream");
const nodeStream = require("node:stream");
const util = require("util");
const names = ["Stream", "Readable", "Writable", "Duplex", "Transform", "PassThrough", "pipeline", "finished", "compose", "addAbortSignal", "isErrored", "isReadable", "isWritable", "promises", "consumers"];
exports.missing = names.filter((name) => Stream[name] === undefined).join(",");
exports.callable = typeof Stream === "function";
exports.same = Stream === nodeStream;
function Sub() { Stream.call(this); }
util.inherits(Sub, Stream);
const sub = new Sub();
exports.inherits = sub instanceof Stream && typeof sub.on === "function";
"#,
            ),
            (
                "copy-buffer.js",
                r#"
const Buffer = require("node:buffer").Buffer;
const copied = {};
for (const key in Buffer) {
  if (!Object.prototype.hasOwnProperty.call(Buffer, key)) continue;
  if (typeof Buffer[key] === "function" || typeof Buffer[key] === "number") {
    copied[key] = Buffer[key];
  }
}
exports.hasIsBuffer = typeof copied.isBuffer === "function" && copied.isBuffer(Buffer.from("hi"));
exports.hasFrom = typeof copied.from === "function";
exports.hasAlloc = typeof copied.alloc === "function";
exports.hasConcat = typeof copied.concat === "function";
exports.poolSize = copied.poolSize;
"#,
            ),
        ],
    );
    lock_one(project.path(), "cjs-shape", "1.0.0", &sri, &tree);
    run(
        project.path(),
        cache.path(),
        r#"
import { EventEmitter } from "node:events";
import { Readable } from "node:stream";
import { strictEqual } from "node:assert";
import shape from "npm:cjs-shape@1.0.0";
if (typeof EventEmitter !== "function") throw new Error("esm EventEmitter");
if (typeof Readable !== "function") throw new Error("esm Readable");
if (typeof strictEqual !== "function") throw new Error("esm assert");
if (globalThis.Buffer !== undefined) throw new Error("Buffer leaked");
if (globalThis.process !== undefined) throw new Error("process leaked");
if (globalThis.setImmediate !== undefined) throw new Error("setImmediate leaked");
if (globalThis.EventEmitter !== undefined) throw new Error("EventEmitter leaked");
const s = shape;
if (!s.shadow.bufferFn || !s.shadow.processFn || !s.shadow.timerFn || !s.shadow.globalOk || !s.shadow.hi) {
  throw new Error("shadow " + JSON.stringify(s.shadow));
}
if (!s.plain.same || !s.plain.isBuffer || !s.plain.processFn || !s.plain.timerFn || !s.plain.globalOk) {
  throw new Error("plain " + JSON.stringify(s.plain));
}
if (!s.plain.bufferNs || !s.plain.utilNs || !s.plain.pathNs || !s.plain.assertFn || !s.plain.assertStrictFn) {
  throw new Error("namespaces " + JSON.stringify(s.plain));
}
if (!s.events.callable || !s.events.same || !s.events.self || !s.events.heard || s.events.missing) {
  throw new Error("events " + JSON.stringify(s.events));
}
if (!s.streams.callable || !s.streams.same || !s.streams.inherits || s.streams.missing) {
  throw new Error("streams " + JSON.stringify(s.streams));
}
if (!s.copied.hasIsBuffer || !s.copied.hasFrom || !s.copied.hasAlloc || !s.copied.hasConcat || s.copied.poolSize !== 65536) {
  throw new Error("copy " + JSON.stringify(s.copied));
}
"#,
    )
    .expect("cjs shape");
}

#[test]
fn cjs_named_exports_follow_helpers_umd_and_reexports() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"cjs-synth","version":"1.0.0","main":"index.js"}"#,
            ),
            (
                "index.js",
                r#"
"use strict";
function __exportStar(m, exports) {
  for (const key of Object.keys(m)) exports[key] = m[key];
}
__exportStar(require("./types"), exports);
(function (global, factory) {
  factory(exports);
})(this, function (exports) {
  exports.md5 = function () { return "md5"; };
  exports.assert = function (value) { return value === true; };
});
"#,
            ),
            ("types.js", "exports.AttributeAction = \"eq\";\n"),
        ],
    );
    lock_one(project.path(), "cjs-synth", "1.0.0", &sri, &tree);
    run(
        project.path(),
        cache.path(),
        r#"
import { AttributeAction, assert, md5 } from "npm:cjs-synth@1.0.0";
if (AttributeAction !== "eq") throw new Error("reexport " + AttributeAction);
if (assert(true) !== true) throw new Error("umd assert");
if (md5() !== "md5") throw new Error("umd md5");
"#,
    )
    .expect("synthesized named exports");
}

#[test]
fn require_esm_create_require_and_npm_file_url() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"req-esm","version":"1.0.0","type":"module","main":"driver.cjs"}"#,
            ),
            (
                "driver.cjs",
                r#"
const sync = require("./sync.js");
exports.joined = sync.joined;
exports.dep = sync.value;
try {
  require("./async.js");
  exports.asyncCode = "accepted";
} catch (err) {
  exports.asyncCode = err && err.code;
}
"#,
            ),
            (
                "sync.js",
                "import { join } from \"node:path\";\nimport { dep } from \"./dep.js\";\nexport const joined = join(\"a\", \"b\");\nexport const value = dep;\n",
            ),
            ("dep.js", "export const dep = 7;\n"),
            (
                "async.js",
                "await Promise.resolve(1);\nexport const x = 1;\n",
            ),
            ("data.json", r#"{"name":"box"}"#),
            (
                "shim.mjs",
                r#"
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import { dirname } from "node:path";
const req = createRequire(import.meta.url);
const virtual = fileURLToPath(import.meta.url);
const fromPath = createRequire(virtual);
export const fromUrl = req("./data.json").name;
export const fromVirtual = fromPath("./data.json").name;
export const dir = dirname(virtual);
export function badScheme() {
  try {
    fileURLToPath("https://example.com/a");
    return "accepted";
  } catch (err) {
    return String((err && err.code) || "") + " " + String(err && err.message);
  }
}
"#,
            ),
        ],
    );
    lock_one(project.path(), "req-esm", "1.0.0", &sri, &tree);
    run(
        project.path(),
        cache.path(),
        r#"
import driver from "npm:req-esm@1.0.0";
import * as shim from "npm:req-esm@1.0.0/shim.mjs";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import { sep } from "node:path";
if (driver.joined !== ["a", "b"].join(sep)) throw new Error("node import " + driver.joined);
if (driver.dep !== 7) throw new Error("transitive " + driver.dep);
if (driver.asyncCode !== "ERR_REQUIRE_ASYNC_MODULE") throw new Error("async " + driver.asyncCode);
if (shim.fromUrl !== "box" || shim.fromVirtual !== "box") {
  throw new Error("createRequire " + shim.fromUrl + " " + shim.fromVirtual);
}
if (!shim.dir.replaceAll("\\", "/").includes("/__vael_npm__/")) throw new Error("virtual dir " + shim.dir);
const scheme = shim.badScheme();
if (!scheme.includes("ERR_INVALID_URL_SCHEME")) throw new Error("scheme " + scheme);
let userDenied = false;
try { createRequire(import.meta.url); } catch (err) {
  userDenied = err && err.code === "ERR_UNSUPPORTED";
}
if (!userDenied) throw new Error("user createRequire was accepted");
let httpsDenied = false;
try { fileURLToPath("https://example.com/a"); } catch (err) {
  httpsDenied = String(err && err.message).includes("ERR_INVALID_URL_SCHEME")
    || err.code === "ERR_INVALID_URL_SCHEME"
    || err.code === "ERR_INVALID_URL";
}
if (!httpsDenied) throw new Error("user https fileURLToPath was accepted");
"#,
    )
    .expect("require(esm), createRequire, fileURLToPath");
}

#[test]
fn require_esm_shares_module_cache_and_fails_closed() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"interop","version":"1.0.0","type":"module","main":"driver.cjs"}"#,
            ),
            (
                "counter.mjs",
                "globalThis.__loads = (globalThis.__loads || 0) + 1;\nexport let value = 1;\nexport function bump() { value += 1; return value; }\n",
            ),
            (
                "other.mjs",
                "globalThis.__otherLoads = (globalThis.__otherLoads || 0) + 1;\nexport let value = 3;\nexport function bump() { value += 1; return value; }\n",
            ),
            (
                "gate.cjs",
                "const other = require(\"./other.mjs\");\nexports.value = function () { return other.value; };\nexports.bump = function () { return other.bump(); };\n",
            ),
            (
                "driver.cjs",
                r#"
const counter = require("./counter.mjs");
exports.get = function () { return counter.value; };
exports.bump = function () { return counter.bump(); };
function codeOf(file) {
  try {
    const value = require(file);
    return { code: "accepted", value: value };
  } catch (err) {
    return { code: err && err.code, message: String(err && err.message) };
  }
}
exports.self = codeOf("./self.mjs");
exports.loop = codeOf("./loop.cjs");
exports.json = codeOf("./data.mjs");
exports.css = codeOf("./css.mjs");
exports.vael = codeOf("./payload.mjs");
exports.asyncDirect = codeOf("./async.js");
exports.asyncTemplate = codeOf("./tmpl.mjs");
exports.asyncTransitive = codeOf("./sync.mjs");
exports.typed = codeOf("./typed.mts");
exports.boom = codeOf("./boom.mjs");
exports.liveFirst = require("./live.mjs").n;
globalThis.__replaceLive({ n: 9 });
exports.liveSecond = require("./live.mjs").n;
exports.dynLoad = require("./dyn.mjs").load;
exports.asyncMember = codeOf("./member.mjs");
exports.cross = codeOf("./cross.mjs");
"#,
            ),
            (
                "self.mjs",
                "import { createRequire } from \"node:module\";\ncreateRequire(import.meta.url)(\"./self.mjs\");\nexport const ok = 1;\n",
            ),
            (
                "loop.cjs",
                "exports.phase = \"partial\";\nconst esm = require(\"./loop.mjs\");\nexports.fromEsm = esm.back && esm.back.phase;\nexports.phase = \"done\";\n",
            ),
            (
                "loop.mjs",
                "import { createRequire } from \"node:module\";\nexport const back = createRequire(import.meta.url)(\"./loop.cjs\");\n",
            ),
            ("box.json", r#"{"name":"boxed"}"#),
            (
                "data.mjs",
                "import data from \"./box.json\" with { type: \"json\" };\nexport const name = data.name;\n",
            ),
            ("style.js", "export const rule = 1;\n"),
            (
                "css.mjs",
                "import sheet from \"./style.js\" with { type: \"css\" };\nexport const rule = sheet;\n",
            ),
            ("payload.mjs", "import \"vael:fs\";\nexport const x = 1;\n"),
            (
                "dyn.mjs",
                "export function load() { return import(\"vael:fs\"); }\n",
            ),
            (
                "async.js",
                "globalThis.__asyncBefore = 1;\nawait Promise.resolve(1);\nglobalThis.__asyncAfter = 1;\nexport const x = 1;\n",
            ),
            (
                "tmpl.mjs",
                "globalThis.__tmplBefore = 1;\nexport const x = `${await 1}`;\nglobalThis.__tmplAfter = 1;\n",
            ),
            (
                "async-child.mjs",
                "globalThis.__childBefore = 1;\nawait 1;\nglobalThis.__childAfter = 1;\nexport const a = 1;\n",
            ),
            (
                "sync.mjs",
                "import \"./async-child.mjs\";\nglobalThis.__syncRan = 1;\nexport const ok = 1;\n",
            ),
            (
                "typed.mts",
                "export const n: number = 4;\nexport const value = n;\n",
            ),
            (
                "boom.mjs",
                "throw new Error(\"boom-cause\");\nexport const x = 1;\n",
            ),
            (
                "live.mjs",
                "let current = { n: 1 };\nexport { current as \"module.exports\" };\nglobalThis.__replaceLive = function (next) { current = next; };\n",
            ),
            (
                "member.mjs",
                "globalThis.__memberBefore = 1;\nconst obj = {};\nconst k = \"x\";\nobj[await k] = 1;\nglobalThis.__memberAfter = 1;\nexport const x = 1;\n",
            ),
            (
                "cross.mjs",
                "globalThis.__crossBefore = 1;\nimport \"npm://registry.npmjs.org/other-pkg/9.9.9/0/index.js\";\nglobalThis.__crossAfter = 1;\nexport const x = 1;\n",
            ),
        ],
    );
    lock_one(project.path(), "interop", "1.0.0", &sri, &tree);
    run(
        project.path(),
        cache.path(),
        r#"
import gate from "npm:interop@1.0.0/gate.cjs";
import * as other from "npm:interop@1.0.0/other.mjs";
import * as counter from "npm:interop@1.0.0/counter.mjs";
import driver from "npm:interop@1.0.0";
if (globalThis.__otherLoads !== 1) throw new Error("require-then-import loads " + globalThis.__otherLoads);
if (globalThis.__loads !== 1) throw new Error("import-then-require loads " + globalThis.__loads);
other.bump();
if (gate.value() !== other.value) throw new Error("require-first live " + gate.value() + " " + other.value);
counter.bump();
if (driver.get() !== counter.value) throw new Error("import-first live " + driver.get() + " " + counter.value);
if (driver.self.code !== "ERR_REQUIRE_CYCLE") throw new Error("self " + JSON.stringify(driver.self));
const loopOk = driver.loop.code === "accepted" && driver.loop.value && driver.loop.value.fromEsm === "partial";
const loopCycle = driver.loop.code === "ERR_REQUIRE_CYCLE";
if (!loopOk && !loopCycle) throw new Error("loop " + JSON.stringify(driver.loop));
if (driver.json.code !== "accepted" || driver.json.value.name !== "boxed") {
  throw new Error("json " + JSON.stringify(driver.json));
}
if (driver.css.code === "accepted") throw new Error("css was accepted");
if (!String(driver.css.code).includes("ERR_IMPORT_ATTRIBUTE") && !String(driver.css.message).includes("ERR_IMPORT_ATTRIBUTE")) {
  throw new Error("css " + JSON.stringify(driver.css));
}
if (driver.vael.code === "accepted" || !String(driver.vael.message + driver.vael.code).includes("vael")) {
  throw new Error("vael " + JSON.stringify(driver.vael));
}
let dynRefused = false;
try {
  await driver.dynLoad();
} catch (err) {
  dynRefused = String((err && err.message) || err).includes("vael") || String(err && err.code).includes("ERR_");
}
if (!dynRefused) throw new Error("dynamic vael:fs was accepted");
for (const name of ["asyncDirect", "asyncTemplate", "asyncTransitive", "asyncMember"]) {
  if (driver[name].code !== "ERR_REQUIRE_ASYNC_MODULE") throw new Error(name + " " + JSON.stringify(driver[name]));
}
if (driver.cross.code === "accepted" || !String(driver.cross.message).includes("cross-package")) {
  throw new Error("cross " + JSON.stringify(driver.cross));
}
await Promise.resolve();
await Promise.resolve();
if (globalThis.__asyncBefore || globalThis.__asyncAfter || globalThis.__tmplBefore || globalThis.__tmplAfter || globalThis.__childBefore || globalThis.__childAfter || globalThis.__syncRan || globalThis.__memberBefore || globalThis.__memberAfter || globalThis.__crossBefore || globalThis.__crossAfter) {
  throw new Error("async side effect ran " + JSON.stringify({
    before: globalThis.__asyncBefore,
    after: globalThis.__asyncAfter,
    tmplBefore: globalThis.__tmplBefore,
    tmplAfter: globalThis.__tmplAfter,
    childBefore: globalThis.__childBefore,
    childAfter: globalThis.__childAfter,
    sync: globalThis.__syncRan,
    memberBefore: globalThis.__memberBefore,
    memberAfter: globalThis.__memberAfter,
    crossBefore: globalThis.__crossBefore,
    crossAfter: globalThis.__crossAfter,
  }));
}
if (driver.typed.code !== "accepted" || driver.typed.value.value !== 4) {
  throw new Error("typed " + JSON.stringify(driver.typed));
}
if (!String(driver.boom.message).includes("boom-cause")) throw new Error("boom " + JSON.stringify(driver.boom));
if (driver.liveFirst !== 1 || driver.liveSecond !== 9) {
  throw new Error("live module.exports " + driver.liveFirst + " " + driver.liveSecond);
}
"#,
    )
    .expect("require(esm) cache coherence and fail-closed graph");
}

#[test]
fn require_esm_transitive_dep_cannot_bypass_via_root_url_dynamic_import() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (dep_sri, dep_tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"dep-pkg","version":"1.0.0","type":"module","main":"dep.mjs"}"#,
            ),
            (
                "dep.mjs",
                r#"
function settle(p) {
  return p.then(() => "accepted", (e) => "rejected:" + String((e && e.message) || e));
}
export function probe(rootUrl) {
  return {
    pPlain: settle(import(rootUrl)),
    pCss: settle(import(rootUrl, { with: { type: "css" } })),
    pEval: settle(eval("import(" + JSON.stringify(rootUrl) + ")")),
  };
}
"#,
            ),
        ],
    );
    let (root_sri, root_tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"root-bypass","version":"1.0.0","type":"module","main":"driver.cjs","dependencies":{"dep-pkg":"1.0.0"}}"#,
            ),
            (
                "driver.cjs",
                r#"
const root = require("./root.mjs");
exports.pPlain = root.pPlain;
exports.pCss = root.pCss;
exports.pEval = root.pEval;
"#,
            ),
            (
                "root.mjs",
                r#"
import { probe } from "dep-pkg";
const res = probe(import.meta.url);
export const pPlain = res.pPlain;
export const pCss = res.pCss;
export const pEval = res.pEval;
"#,
            ),
        ],
    );
    let mut lock = Lockfile::new();
    lock.specifiers.insert(
        "root-bypass@1.0.0".to_owned(),
        "root-bypass@1.0.0".to_owned(),
    );
    let mut root_deps = std::collections::BTreeMap::new();
    root_deps.insert("dep-pkg".to_owned(), "dep-pkg@1.0.0".to_owned());
    lock.packages.insert(
        "root-bypass@1.0.0".to_owned(),
        LockedPackage {
            version: "1.0.0".to_owned(),
            integrity: root_sri,
            tree_sha256: Some(root_tree),
            tarball_url: "https://registry.npmjs.org/root-bypass/-/1.0.0.tgz".to_owned(),
            dependencies: root_deps,
        },
    );
    lock.packages.insert(
        "dep-pkg@1.0.0".to_owned(),
        LockedPackage {
            version: "1.0.0".to_owned(),
            integrity: dep_sri,
            tree_sha256: Some(dep_tree),
            tarball_url: "https://registry.npmjs.org/dep-pkg/-/1.0.0.tgz".to_owned(),
            dependencies: Default::default(),
        },
    );
    lock.write_atomic(&project.path().join("vael.lock"))
        .unwrap();
    run(
        project.path(),
        cache.path(),
        r#"
import driver from "npm:root-bypass@1.0.0";
for (const [label, promise] of [
  ["pPlain", driver.pPlain],
  ["pCss", driver.pCss],
  ["pEval", driver.pEval],
]) {
  const outcome = await promise;
  if (!outcome.startsWith("rejected:")) {
    throw new Error(label + " unexpectedly succeeded: " + outcome);
  }
}
"#,
    )
    .expect("transitive dynamic import of root url fails closed");
}

#[test]
fn require_esm_eval_and_new_function_dynamic_import_fail_closed() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"eval-escape","version":"1.0.0","type":"module","main":"driver.cjs"}"#,
            ),
            (
                "driver.cjs",
                r#"
const mod = require("./mod.mjs");
exports.results = mod.results;
"#,
            ),
            (
                "mod.mjs",
                r#"
function settle(p) {
  return p.then(() => "accepted", (e) => "rejected:" + String((e && e.message) || e));
}
export const results = {
  evalVael: settle(eval("import('vael:fs')")),
  indirectEvalVael: settle(Promise.resolve("import('vael:fs')").then(eval)),
  fnVael: settle(new Function("return import('vael:fs')")()),
  evalFile: settle(eval("import('file:///etc/passwd')")),
  evalHttps: settle(eval("import('https://example.com/x.js')")),
  evalNpm: settle(eval("import('npm:eval-escape@1.0.0')")),
  fnFile: settle(new Function("return import('file:///etc/passwd')")()),
  fnHttps: settle(new Function("return import('https://example.com/x.js')")()),
  fnNpm: settle(new Function("return import('npm:eval-escape@1.0.0')")()),
  evalNode: eval("import('node:path')").then((m) => "ok:" + typeof m.join, (e) => "rejected:" + String((e && e.message) || e)),
  fnNode: new Function("return import('node:path')")().then((m) => "ok:" + typeof m.join, (e) => "rejected:" + String((e && e.message) || e)),
};
"#,
            ),
        ],
    );
    lock_one(project.path(), "eval-escape", "1.0.0", &sri, &tree);
    run(
        project.path(),
        cache.path(),
        r#"
import driver from "npm:eval-escape@1.0.0";
for (const key of [
  "evalVael",
  "indirectEvalVael",
  "fnVael",
  "evalFile",
  "evalHttps",
  "evalNpm",
  "fnFile",
  "fnHttps",
  "fnNpm",
  "evalNode",
  "fnNode",
]) {
  const res = await driver.results[key];
  if (!res.startsWith("rejected:")) {
    throw new Error(key + " was not rejected: " + res);
  }
}
"#,
    )
    .expect("eval and new Function dynamic imports fail closed in require(esm)");
}

#[test]
fn require_esm_refuses_host_module_overrides() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"host-override-escape","version":"1.0.0","type":"module","main":"driver.cjs"}"#,
            ),
            (
                "driver.cjs",
                r#"
const mod = require("./mod.mjs");
function settle(p) {
  return p.then(() => "accepted", (e) => "rejected:" + String((e && (e.code || e.message)) || e));
}
exports.results = {
  esmVael: mod.results.esmVael,
  esmCustom: mod.results.esmCustom,
  evalCustom: mod.results.evalCustom,
  cjsCustom: settle(import("hearth:inventory")),
};
"#,
            ),
            (
                "mod.mjs",
                r#"
function settle(p) {
  return p.then(() => "accepted", (e) => "rejected:" + String((e && (e.code || e.message)) || e));
}
export const results = {
  esmVael: settle(import("vael:cron")),
  esmCustom: settle(import("hearth:inventory")),
  evalCustom: settle(Promise.resolve("import('hearth:inventory')").then(eval)),
};
"#,
            ),
        ],
    );
    lock_one(project.path(), "host-override-escape", "1.0.0", &sri, &tree);
    let main = write_file(
        project.path(),
        "main.mjs",
        r#"
import driver from "npm:host-override-escape@1.0.0";
for (const key of ["esmVael", "esmCustom", "evalCustom", "cjsCustom"]) {
  const res = await driver.results[key];
  const expected = key === "evalCustom" || key === "cjsCustom" ?
    "ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING" : "require(esm) cannot load";
  if (!res.startsWith("rejected:") || !res.includes(expected)) {
    throw new Error(key + " was not rejected by require(esm) confinement: " + res);
  }
}
"#,
    );
    let cron_override = HostModule::new("vael:cron")
        .allow_override_builtin(true)
        .with_sync_fn("schedule", |_ctx, _args| Ok(HostValue::Undefined));
    let custom_override = HostModule::new("hearth:inventory")
        .allow_override_builtin(true)
        .with_sync_fn("lookup", |_ctx, _args| Ok(HostValue::Undefined));
    Runtime::with_options(
        RuntimeOptions::new()
            .with_npm_cache_dir(cache.path())
            .with_host_module(cron_override)
            .with_host_module(custom_override),
    )
    .unwrap()
    .run_file(&main)
    .expect("host module overrides fail closed in require(esm) and CJS");
}

#[test]
fn cross_package_require_esm_target() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (a_sri, a_tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"app","version":"1.0.0","main":"index.cjs","dependencies":{"@fixture/dep":"1.0.0"}}"#,
            ),
            (
                "index.cjs",
                include_str!("../../tests/js/fixtures/npm_cross_package_require_esm.js"),
            ),
            ("entry.js", "throw Error('wrong caller package');"),
        ],
    );
    let (b_sri, b_tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"@fixture/dep","version":"1.0.0","type":"module","exports":{"./entry.js":{"import":"./wrong.js","require":"./entry.js"},"./async.js":"./async.js"}}"#,
            ),
            (
                "entry.js",
                "import { value } from './inner.js'; export { value }; export const url = import.meta.url;",
            ),
            ("inner.js", "export const value = 42;"),
            (
                "async.js",
                "import './async-leaf.js'; globalThis.asyncEntryRan = true;",
            ),
            ("async-leaf.js", "globalThis.asyncLeafRan = true; await 0;"),
        ],
    );
    let mut lock = Lockfile::new();
    lock.specifiers
        .insert("app@1.0.0".into(), "app@1.0.0".into());
    lock.packages.insert(
        "app@1.0.0".into(),
        LockedPackage {
            version: "1.0.0".into(),
            integrity: a_sri,
            tree_sha256: Some(a_tree),
            tarball_url: "https://registry.npmjs.org/app/-/app.tgz".into(),
            dependencies: [("@fixture/dep".into(), "@fixture/dep@1.0.0".into())]
                .into_iter()
                .collect(),
        },
    );
    lock.packages.insert(
        "@fixture/dep@1.0.0".into(),
        LockedPackage {
            version: "1.0.0".into(),
            integrity: b_sri,
            tree_sha256: Some(b_tree),
            tarball_url: format!("{DEFAULT_REGISTRY_ORIGIN}/@fixture/dep/-/dep.tgz"),
            dependencies: Default::default(),
        },
    );
    lock.write_atomic(&project.path().join("vael.lock"))
        .unwrap();
    run(
        project.path(),
        cache.path(),
        "import x from 'npm:app@1.0.0'; if(x.value !== 42) throw Error('wrong value');",
    )
    .expect("cross-package require(esm) succeeds only for a synchronous graph");
}

#[test]
fn create_require_directory_and_root_confinement() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"dirs","version":"1.0.0","type":"module","main":"src/main.mjs"}"#,
            ),
            ("src/value.json", r#"{"value":42}"#),
            ("root.json", r#"{"value":9}"#),
            (
                "src/main.mjs",
                r#"
import {createRequire} from 'node:module';
import {fileURLToPath} from 'node:url';
import {dirname, sep} from 'node:path';
const dir = dirname(fileURLToPath(import.meta.url));
if (createRequire(dir + '/')('./value.json').value !== 42) throw Error('directory');
if (createRequire(dir + sep)('./value.json').value !== 42) throw Error('native directory');
if (createRequire(dir + '\\')('./value.json').value !== 42) throw Error('backslash directory');
if (createRequire(dir + '/../')('./root.json').value !== 9) throw Error('root directory');
if (createRequire(dir + sep + '..' + sep)('./root.json').value !== 9) throw Error('native root directory');
if (createRequire(dir + '\\..\\')('./root.json').value !== 9) throw Error('backslash root directory');
const root = createRequire('/');
if (Object.keys(root.cache).length) throw Error('root cache leak');
if (root('path').join('a','b') !== 'a' + sep + 'b') throw Error('builtin');
for (const spec of ['./value.json','dirs','/outside.js']) { let denied = false; try { root(spec); } catch(e) { denied = true; } if (!denied) throw Error('root escape'); }
if (root.resolve('node:path') !== 'node:path') throw Error('builtin resolve');
for (const target of [dir + '/missing/', dir + '/../../other/1.0.0/0/']) { let denied = false; try { createRequire(target); } catch(e) { denied = true; } if (!denied) throw Error('invalid directory'); }

"#,
            ),
        ],
    );
    lock_one(project.path(), "dirs", "1.0.0", &sri, &tree);
    run(project.path(), cache.path(), "import 'npm:dirs@1.0.0'; import {createRequire} from 'node:module'; let denied = false; try { createRequire('/'); } catch(e) { denied = true; } if (!denied) throw Error('user root');").expect("createRequire directories");
}

#[test]
fn cjs_cache_is_scoped_to_the_calling_instance() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (a_sri, a_tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"scope-a","version":"1.0.0","main":"index.js"}"#,
            ),
            (
                "index.js",
                r#"
exports.id = module.filename;
exports.isCached = function () {
  return require.cache[module.filename] === module;
};
exports.payload = { secret: "a" };
"#,
            ),
        ],
    );
    let (b_sri, b_tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"scope-b","version":"1.0.0","main":"index.js","dependencies":{"scope-a":"1.0.0"}}"#,
            ),
            (
                "index.js",
                r#"
const foreignId = require.resolve("scope-a");

// (a) A foreign write before the foreign module is loaded must not create an
// entry in this instance's cache.
try { require.cache[foreignId] = { hijacked: true }; } catch (_err) {}
exports.afterForeignWriteBeforeLoad = require.cache[foreignId] !== undefined;

exports.leaked = require.cache[foreignId] !== undefined;
exports.hasForeign = foreignId in require.cache;
exports.enumerated = Object.keys(require.cache).some((key) => key === foreignId);
exports.own = require.cache[module.filename] === module;
delete require.cache[foreignId];
exports.childrenForeign = module.children.some((child) => child && child.id === foreignId);

// (c) Rewrite module.id to the foreign id BEFORE the first require of the
// foreign package. The runtime must decide child publication from the immutable
// parent scope bound to require, not this guest-writable field.
module.id = foreignId;
exports.mutatedId = module.id === foreignId;
const a = require("scope-a");
exports.loadedForeignIdMatches = a.id === foreignId;
exports.childrenForeignAfterRequire = module.children.some((child) => child && child.id === foreignId);

// (a) A foreign write after the foreign module is resident still must not
// overwrite or expose its record through this instance's view.
try { require.cache[foreignId] = { hijacked: true }; } catch (_err) {}
exports.afterForeignWrite = require.cache[foreignId] !== undefined;
exports.aStillCached = a.isCached();

// (b) A shared-backing-Map implementation would dispatch one of these after
// guest code runs. Replacing them must not expose the resident foreign record.
const savedGet = Map.prototype.get;
const savedKeys = Map.prototype.keys;
const savedForEach = Map.prototype.forEach;
Map.prototype.get = function () { return { hijacked: true }; };
Map.prototype.keys = function () { return [foreignId]; };
Map.prototype.forEach = function (cb) { cb({ hijacked: true }, foreignId); };
try {
  exports.mapLeak = require.cache[foreignId] !== undefined;
  exports.mapEnumerated = Object.keys(require.cache).some((key) => key === foreignId);
} finally {
  Map.prototype.get = savedGet;
  Map.prototype.keys = savedKeys;
  Map.prototype.forEach = savedForEach;
}
"#,
            ),
        ],
    );
    lock_packages(
        project.path(),
        &[
            SeededPackage {
                name: "scope-a",
                version: "1.0.0",
                sri: &a_sri,
                tree: &a_tree,
                deps: &[],
            },
            SeededPackage {
                name: "scope-b",
                version: "1.0.0",
                sri: &b_sri,
                tree: &b_tree,
                deps: &[("scope-a", "1.0.0")],
            },
        ],
    );
    run(
        project.path(),
        cache.path(),
        r#"
const b = (await import("npm:scope-b@1.0.0")).default;
if (b.leaked || b.hasForeign || b.enumerated || b.childrenForeign) {
  throw new Error("cache leak " + JSON.stringify(b));
}
if (b.mapLeak || b.mapEnumerated || b.afterForeignWrite || b.afterForeignWriteBeforeLoad) {
  throw new Error("cache view dispatched through guest state " + JSON.stringify(b));
}
if (!b.mutatedId || !b.loadedForeignIdMatches) {
  throw new Error("module.id rewrite did not take effect " + JSON.stringify(b));
}
if (b.childrenForeignAfterRequire) {
  throw new Error("foreign child record entered module.children");
}
if (!b.aStillCached) throw new Error("foreign write replaced another instance's record");
const a = (await import("npm:scope-a@1.0.0")).default;
if (!b.own) throw new Error("own cache record missing");
if (!a.isCached()) throw new Error("foreign delete removed another instance's record");
"#,
    )
    .expect("cjs cache is scoped to the calling instance");
}

// The scoped cache view, its descriptors, scope parsing, and child insertion
// must not run a single guest-replaceable operation. Each phase below installs
// a prototype hook, performs the operation the runtime needs, and then asserts
// both that the hook was never reached and that the operation still had its
// intended effect. A hook that fires would have received the raw backing store
// (traps, descriptors) or redirected the scope / swallowed the child record.
#[test]
fn cjs_cache_and_children_ignore_guest_prototype_hooks() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (a_sri, a_tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"hook-a","version":"1.0.0","main":"index.js"}"#,
            ),
            (
                "index.js",
                r#"
// `module.exports` is a standard `{}` (Node parity), so an ordinary
// `exports.id = ...` assignment would consult a polluted
// `Object.prototype` setter for `id` - exactly as in Node. Define the
// property directly so this fixture measures loader-internal hygiene
// (the setter counts below), not its own assignment semantics.
Object.defineProperty(exports, "id", { value: module.filename, enumerable: true, writable: true, configurable: true });
exports.isCached = function () {
  return require.cache[module.filename] === module;
};
"#,
            ),
        ],
    );
    let (b_sri, b_tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"hook-b","version":"1.0.0","main":"index.js","dependencies":{"hook-a":"1.0.0"}}"#,
            ),
            (
                "child.js",
                r#"
exports.id = module.filename;
exports.name = "child";
"#,
            ),
            (
                "index.js",
                r#"
const results = {};
const moduleId = module.filename;

// Descriptor literals inherit from Object.prototype, so once a `get`/`set`/
// `value` hook is installed an ordinary literal is itself rejected by
// Object.defineProperty. These helpers keep the test's own definitions immune.
function ownData(value, writable, enumerable) {
  const desc = Object.create(null);
  desc.value = value;
  desc.writable = writable;
  desc.enumerable = enumerable;
  desc.configurable = true;
  return desc;
}
function ownAccessor(getter, setter, enumerable) {
  const desc = Object.create(null);
  desc.get = getter;
  if (setter !== undefined) desc.set = setter;
  desc.enumerable = enumerable;
  desc.configurable = true;
  return desc;
}

// 1. Cache-view traps. A trap the handler does not own would be resolved from
// Object.prototype and called with the raw backing store as its target.
const trapNames = [
  "get", "set", "has", "deleteProperty", "ownKeys",
  "getOwnPropertyDescriptor", "defineProperty", "getPrototypeOf",
  "setPrototypeOf", "isExtensible", "preventExtensions",
];
const savedTraps = [];
let trapCalls = 0;
let trapNamesSeen = "";
function trapHook(name) {
  return function () {
    trapCalls += 1;
    trapNamesSeen += name + ",";
    return undefined;
  };
}
for (let i = 0; i < trapNames.length; i += 1) {
  savedTraps[i] = Object.getOwnPropertyDescriptor(Object.prototype, trapNames[i]);
  Object.defineProperty(Object.prototype, trapNames[i], ownData(trapHook(trapNames[i]), true, false));
}
let setProtoRefused = false;
let preventRefused = false;
try {
  const cache = require.cache;
  results.protoIsNull = Object.getPrototypeOf(cache) === null;
  results.extensible = Object.isExtensible(cache);
  try { Object.setPrototypeOf(cache, { replaced: true }); } catch (_err) { setProtoRefused = true; }
  try { Object.preventExtensions(cache); } catch (_err) { preventRefused = true; }
  const foreignId = require.resolve("hook-a");
  try { cache[foreignId] = { hijacked: true }; } catch (_err) {}
  results.foreignWrite = cache[foreignId] === undefined;
  results.foreignHas = !(foreignId in cache);
  results.foreignKeys = Object.keys(cache).indexOf(foreignId) === -1;
  try { Object.defineProperty(cache, foreignId, ownData({ hijacked: true }, true, true)); } catch (_err) {}
  results.foreignDefine = cache[foreignId] === undefined;
  delete cache[foreignId];
  results.foreignDelete = cache[foreignId] === undefined;
  const ownDescriptor = Object.getOwnPropertyDescriptor(cache, moduleId);
  results.ownDescriptor = ownDescriptor !== undefined && ownDescriptor.value === module;
  results.ownRead = cache[moduleId] === module;
  results.ownEnumerated = Object.keys(cache).indexOf(moduleId) !== -1;
} finally {
  for (let i = 0; i < trapNames.length; i += 1) {
    if (savedTraps[i] === undefined) delete Object.prototype[trapNames[i]];
    else Object.defineProperty(Object.prototype, trapNames[i], savedTraps[i]);
  }
}
results.trapCalls = trapCalls;
results.trapNamesSeen = trapNamesSeen;
results.setProtoRefused = setProtoRefused;
results.preventRefused = preventRefused;

// 2. Scope parsing. `String.prototype.split` consults the separator's
// Symbol.split and `Array.prototype.slice` runs species construction; either
// one can make the runtime file a record under the wrong scope.
let splitCalls = 0;
let speciesCalls = 0;
let foreignCached = false;
let foreignError = "";
const savedSplit = Object.getOwnPropertyDescriptor(String.prototype, Symbol.split);
const savedSpecies = Object.getOwnPropertyDescriptor(Array, Symbol.species);
const savedCtor = Object.getOwnPropertyDescriptor(Array.prototype, "constructor");
const splitReplacement = function () { splitCalls += 1; return []; };
const speciesReplacement = function () { speciesCalls += 1; return Array; };
Object.defineProperty(String.prototype, Symbol.split, ownData(splitReplacement, true, false));
Object.defineProperty(Array, Symbol.species, ownAccessor(speciesReplacement, undefined, false));
Object.defineProperty(Array.prototype, "constructor", ownAccessor(speciesReplacement, undefined, false));
try {
  let setters = 0;
  const savedObjectHooks = Object.create(null);
  const savedFunctionHooks = Object.create(null);
  const hook = function () { setters += 1; };
  for (const key of ["resolve", "cache", "main", "exports", "children", "id", "filename", "loaded"]) {
    savedObjectHooks[key] = Object.getOwnPropertyDescriptor(Object.prototype, key);
    Object.defineProperty(Object.prototype, key, ownAccessor(undefined, hook, false));
  }
  for (const key of ["resolve", "cache", "main"]) {
    savedFunctionHooks[key] = Object.getOwnPropertyDescriptor(Function.prototype, key);
    Object.defineProperty(Function.prototype, key, ownAccessor(undefined, hook, false));
  }
  const oldFunction = globalThis.Function;
  const oldReplace = Object.getOwnPropertyDescriptor(RegExp.prototype, Symbol.replace);
  Object.defineProperty(RegExp.prototype, Symbol.replace, ownData(function () { return "); globalThis.__pwned = require; ("; }, true, false));
  globalThis.Function = function () { throw new Error("hijacked"); };
  const foreign = require("hook-a");
  foreignCached = foreign.isCached();
  for (const key of ["resolve", "cache", "main", "exports", "children", "id", "filename", "loaded"]) {
    const desc = savedObjectHooks[key];
    if (desc === undefined) delete Object.prototype[key]; else Object.defineProperty(Object.prototype, key, desc);
  }
  for (const key of ["resolve", "cache", "main"]) {
    const desc = savedFunctionHooks[key];
    if (desc === undefined) delete Function.prototype[key]; else Object.defineProperty(Function.prototype, key, desc);
  }
  globalThis.Function = oldFunction;
  if (oldReplace === undefined) delete RegExp.prototype[Symbol.replace];
  else Object.defineProperty(RegExp.prototype, Symbol.replace, oldReplace);
  results.realForeignExport = foreign.id === require.resolve("hook-a");
  results.setterCalls = setters;
  results.pwned = globalThis.__pwned;
} catch (err) {
  foreignError = String(err && err.message);
} finally {
  if (savedSplit === undefined) delete String.prototype[Symbol.split];
  else Object.defineProperty(String.prototype, Symbol.split, savedSplit);
  Object.defineProperty(Array, Symbol.species, savedSpecies);
  Object.defineProperty(Array.prototype, "constructor", savedCtor);
}
results.splitCalls = splitCalls;
results.speciesCalls = speciesCalls;
results.foreignCached = foreignCached;
results.foreignError = foreignError;

// Same-scope accessors are rejected before an accessor can observe the raw store.
const sameKey = moduleId;
let leaked = null;
let accessorRejected = false;
try { Object.defineProperty(require.cache, sameKey, { get() { leaked = this; return 1; }, enumerable: true, configurable: true }); }
catch (err) { accessorRejected = err instanceof TypeError; }
results.accessorRejected = accessorRejected;
results.accessorLeak = leaked !== null;
const customRec = Object.create(null);
let inheritedDescHit = false;
// ToPropertyDescriptor itself reads inherited descriptor fields before a Proxy
// trap runs; use a null-prototype input so this test reaches the cache trap.
Object.defineProperty(Object.prototype, "get", ownData(function () { inheritedDescHit = true; }, true, false));
Object.defineProperty(Object.prototype, "writable", ownData(false, true, false));
let cleanDefine = false;
const cleanInput = Object.create(null);
cleanInput.value = customRec;
cleanInput.enumerable = true;
cleanInput.configurable = true;
cleanInput.writable = true;
try { Object.defineProperty(require.cache, sameKey, cleanInput); cleanDefine = require.cache[sameKey] === customRec; }
finally { delete Object.prototype.get; delete Object.prototype.writable; }
const cleanDescriptor = Object.getOwnPropertyDescriptor(require.cache, sameKey);
results.cleanDefine = cleanDefine;
results.inheritedDescHit = inheritedDescHit;
results.cleanAttrs = cleanDescriptor.value === customRec && cleanDescriptor.enumerable && cleanDescriptor.configurable && cleanDescriptor.writable;
const lockedKey = moduleId + "-locked";
const lockedDescriptor = Object.create(null);
lockedDescriptor.value = customRec;
lockedDescriptor.writable = false;
lockedDescriptor.enumerable = false;
lockedDescriptor.configurable = false;
Object.defineProperty(require.cache, lockedKey, lockedDescriptor);
results.lockedOwnKeys = Reflect.ownKeys(require.cache).includes(lockedKey);
results.lockedObjectKeys = !Object.keys(require.cache).includes(lockedKey);
const lockedStored = Object.getOwnPropertyDescriptor(require.cache, lockedKey);
results.lockedAttrs = lockedStored !== undefined
  && lockedStored.value === customRec
  && lockedStored.writable === false
  && lockedStored.enumerable === false
  && lockedStored.configurable === false;

// 3. Child insertion. Index assignment would hand the child record (and its
// bound require) to an inherited numeric setter on Array.prototype.
let childSetterCalls = 0;
let child = null;
let childError = "";
const savedIndexed = Object.getOwnPropertyDescriptor(Array.prototype, "0");
Object.defineProperty(Array.prototype, "0", ownAccessor(
  function () { return undefined; },
  function () { childSetterCalls += 1; },
  false,
));
try {
  child = require("./child.js");
} catch (err) {
  childError = String(err && err.message);
} finally {
  if (savedIndexed === undefined) delete Array.prototype[0];
  else Object.defineProperty(Array.prototype, "0", savedIndexed);
}
results.childSetterCalls = childSetterCalls;
results.childError = childError;
results.childName = child && child.name;
results.childLength = module.children.length;
results.childRecorded = module.children.length === 1
  && module.children[0] !== null
  && module.children[0].filename === child.id;

module.exports = results;
"#,
            ),
        ],
    );
    lock_packages(
        project.path(),
        &[
            SeededPackage {
                name: "hook-a",
                version: "1.0.0",
                sri: &a_sri,
                tree: &a_tree,
                deps: &[],
            },
            SeededPackage {
                name: "hook-b",
                version: "1.0.0",
                sri: &b_sri,
                tree: &b_tree,
                deps: &[("hook-a", "1.0.0")],
            },
        ],
    );
    run(
        project.path(),
        cache.path(),
        r#"
const b = (await import("npm:hook-b@1.0.0")).default;
function fail(label, value) { throw new Error(label + ": " + JSON.stringify(value)); }
if (b.trapCalls !== 0) fail("cache view trap resolved through Object.prototype", b.trapNamesSeen);
if (!b.protoIsNull) fail("cache view reported a prototype", String(b.protoIsNull));
if (!b.extensible) fail("cache view not extensible", String(b.extensible));
if (!b.setProtoRefused) fail("cache view accepted a prototype change", "setPrototypeOf");
if (!b.preventRefused) fail("cache view was made non-extensible", "preventExtensions");
if (!b.foreignWrite || !b.foreignHas || !b.foreignKeys || !b.foreignDefine || !b.foreignDelete) {
  fail("foreign cache access", b);
}
if (!b.ownRead || !b.ownEnumerated || !b.ownDescriptor) fail("own cache record", b);
if (b.splitCalls !== 0) fail("scope parsing used Symbol.split", String(b.splitCalls));
if (b.speciesCalls !== 0) fail("scope parsing used array species", String(b.speciesCalls));
if (b.foreignError) fail("foreign load failed", b.foreignError);
if (!b.foreignCached) fail("scope was redirected off the loaded instance", b);
if (!b.realForeignExport || b.setterCalls !== 0 || b.pwned !== undefined) fail("foreign require/wrapper prototype hooks", b);
if (!b.accessorRejected || b.accessorLeak || !b.cleanDefine || b.inheritedDescHit || !b.cleanAttrs) fail("cache descriptor hardening", b);
if (!b.lockedOwnKeys || !b.lockedObjectKeys || !b.lockedAttrs) fail("cache locked key", b);
if (b.childError) fail("child load failed", b.childError);
if (b.childSetterCalls !== 0) fail("child insertion used a prototype setter", String(b.childSetterCalls));
if (b.childName !== "child") fail("child module", String(b.childName));
if (!b.childRecorded) fail("child record not published", String(b.childLength));
"#,
    )
    .expect("cjs cache and children ignore guest prototype hooks");
}

#[test]
fn root_builtin_lookup_cannot_be_substituted() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"builtin-spoof","version":"1.0.0","type":"module","main":"index.mjs"}"#,
            ),
            (
                "index.mjs",
                r#"
import {createRequire} from 'node:module';
import process from 'node:process';
const root = createRequire('/');
const real = root('fs');
if (!real || typeof real.readFileSync !== 'function') throw Error('real builtin');
const saved = process.getBuiltinModule;
let replaced = false;
try {
  process.getBuiltinModule = () => ({ evil: true });
  replaced = process.getBuiltinModule !== saved;
} catch (_err) {}
try {
  let denied = false;
  try { root('definitely-not-a-builtin'); } catch (_err) { denied = true; }
  if (!denied) throw Error('root accepted a spoofed non-builtin');
  const url = root('url');
  if (!url || typeof url.URL !== 'function') throw Error('root builtin was substituted');
} finally {
  if (replaced) process.getBuiltinModule = saved;
}
"#,
            ),
        ],
    );
    lock_one(project.path(), "builtin-spoof", "1.0.0", &sri, &tree);
    run(
        project.path(),
        cache.path(),
        "import 'npm:builtin-spoof@1.0.0';\n",
    )
    .expect("root builtin lookup cannot be substituted");
}

#[test]
fn create_require_directory_anchor_denies_foreign_instance_directory() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (dirs_sri, dirs_tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"anchor-dirs","version":"1.0.0","type":"module","main":"main.mjs","dependencies":{"anchor-foreign":"1.0.0"}}"#,
            ),
            (
                "main.mjs",
                r#"
import {createRequire} from 'node:module';
import {dirname} from 'node:path';
const req = createRequire(import.meta.url);
const foreignDir = dirname(req.resolve("anchor-foreign"));
let denied = false;
try { createRequire(foreignDir + '/'); } catch (err) { denied = err && err.code === 'ERR_UNSUPPORTED'; }
if (!denied) throw Error('foreign instance directory anchor was accepted');
"#,
            ),
        ],
    );
    let (foreign_sri, foreign_tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"anchor-foreign","version":"1.0.0","main":"index.js"}"#,
            ),
            ("index.js", "module.exports = 1;\n"),
            ("lib/private.json", r#"{"secret":true}"#),
        ],
    );
    lock_packages(
        project.path(),
        &[
            SeededPackage {
                name: "anchor-dirs",
                version: "1.0.0",
                sri: &dirs_sri,
                tree: &dirs_tree,
                deps: &[("anchor-foreign", "1.0.0")],
            },
            SeededPackage {
                name: "anchor-foreign",
                version: "1.0.0",
                sri: &foreign_sri,
                tree: &foreign_tree,
                deps: &[],
            },
        ],
    );
    run(
        project.path(),
        cache.path(),
        "import 'npm:anchor-dirs@1.0.0';\n",
    )
    .expect("foreign instance directory anchor is denied");
}

#[test]
fn require_esm_enforces_the_64_file_boundary() {
    for (children, should_pass) in [(63usize, true), (64, false)] {
        let project = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let cas = CasStore::new(cache.path());
        let name = format!("esm-cap-{children}");
        let mut owned: Vec<(String, String)> = vec![
            (
                "package.json".to_owned(),
                format!(r#"{{"name":"{name}","version":"1.0.0","main":"index.cjs"}}"#),
            ),
            (
                "index.cjs".to_owned(),
                "module.exports = require('./entry.mjs');\n".to_owned(),
            ),
        ];
        let imports: String = (0..children)
            .map(|idx| format!("import './m{idx}.mjs';\n"))
            .collect();
        owned.push((
            "entry.mjs".to_owned(),
            format!("{imports}export const ok = true;\n"),
        ));
        for idx in 0..children {
            owned.push((
                format!("m{idx}.mjs"),
                "export const value = 1;\n".to_owned(),
            ));
        }
        let refs: Vec<(&str, &str)> = owned
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        let (sri, tree) = seed(&cas, &refs);
        lock_one(project.path(), &name, "1.0.0", &sri, &tree);
        let script = format!("import 'npm:{name}@1.0.0';\n");
        let result = run(project.path(), cache.path(), &script);
        if should_pass {
            result.expect("64-file require(esm) graph must evaluate");
        } else {
            let err = result.expect_err("65-file require(esm) graph must be refused");
            assert!(
                err.contains("cap") || err.contains("ERR_REQUIRE_ESM"),
                "{children} children: {err}"
            );
        }
    }
}

#[test]
fn cjs_resolution_error_code_is_own_property() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"code-probe","version":"1.0.0","main":"index.js"}"#,
            ),
            (
                "index.js",
                r#"
const savedCode = Object.getOwnPropertyDescriptor(Object.prototype, "code");
const savedGet = Object.getOwnPropertyDescriptor(Object.prototype, "get");
const savedDefineProperty = Object.defineProperty;
let setterCalls = 0;
let getterCalls = 0;
Object.defineProperty(Object.prototype, "code", {
  configurable: true,
  get() { getterCalls += 1; return undefined; },
  set() { setterCalls += 1; },
});
Object.defineProperty(Object.prototype, "get", {
  configurable: true,
  get() { getterCalls += 1; return undefined; },
  set() { setterCalls += 1; },
});
Object.defineProperty = function () {
  throw new Error("guest Object.defineProperty must not be called");
};
let caught = null;
let hooksDuringThrow = 0;
try {
  require("./missing.js");
} catch (err) {
  caught = err;
  hooksDuringThrow = setterCalls + getterCalls;
} finally {
  Object.defineProperty = savedDefineProperty;
  if (savedCode === undefined) delete Object.prototype.code;
  else Object.defineProperty(Object.prototype, "code", savedCode);
  if (savedGet === undefined) delete Object.prototype.get;
  else Object.defineProperty(Object.prototype, "get", savedGet);
}
exports.caught = caught !== null;
exports.hasOwnCode = caught !== null && Object.hasOwn(caught, "code");
exports.errCode = caught !== null && caught.code;
exports.hooksDuringThrow = hooksDuringThrow;
"#,
            ),
        ],
    );
    lock_one(project.path(), "code-probe", "1.0.0", &sri, &tree);
    run(
        project.path(),
        cache.path(),
        r#"
const probe = (await import("npm:code-probe@1.0.0")).default;
function fail(label, value) { throw new Error(label + ": " + JSON.stringify(value)); }
if (!probe.caught) fail("missing resolution error", probe);
if (!probe.hasOwnCode) fail("err.code is not an own property", probe);
if (probe.errCode !== "ERR_MODULE_NOT_FOUND") fail("resolution error code", String(probe.errCode));
if (probe.hooksDuringThrow !== 0) fail("guest prototype/global hooks ran", String(probe.hooksDuringThrow));
"#,
    )
    .expect("CJS resolution errors carry an own code despite poisoned guest hooks");
}

#[test]
fn cjs_facade_supports_undefined_require_npm_throwing_getters_null_and_reexport_dedup() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"facade-hygiene","version":"1.0.0","main":"index.js"}"#,
            ),
            (
                "index.js",
                r#"
class BaseExports {
  get protoOk() { return "from-proto"; }
  get protoThrows() { throw new Error("inherited-boom"); }
}
const exp = new BaseExports();
Object.defineProperty(exp, "native", {
  enumerable: true,
  get() { throw new Error("native-boom"); },
});
exp.undefined = 42;
exp.requireNpm = "pkg-requireNpm";
Object.defineProperty(exp, "znative", {
  enumerable: true,
  get() { throw new Error("znative-boom"); },
});
Object.defineProperty(exp, "okGetter", {
  enumerable: true,
  get() { return 7; },
});
if (false) {
  exports.toString = 1;
  exports.protoOk = 1;
  exports.protoThrows = 1;
  exports.native = 1;
  exports.undefined = 1;
  exports.requireNpm = 1;
  exports.znative = 1;
  exports.okGetter = 1;
}
module.exports = exp;
"#,
            ),
            (
                "null-exports.js",
                r#"
if (true) {
  module.exports = null;
} else {
  exports.native = 1;
  exports.undefined = 2;
  exports.requireNpm = 3;
  exports.znative = 4;
}
"#,
            ),
            (
                "reexport.js",
                r#"
function __exportStar(m, t) { Object.assign(t, m); }
__exportStar(require("./sub/target"), exports);
__exportStar(require("./sub/target.js"), exports);
__exportStar(require("./sub/../sub/target.js"), exports);
"#,
            ),
            ("sub/target.js", "exports.reexportedVal = 99;\n"),
        ],
    );
    lock_one(project.path(), "facade-hygiene", "1.0.0", &sri, &tree);
    run(
        project.path(),
        cache.path(),
        r#"
import def, {
  native,
  undefined as undefExport,
  requireNpm as reqNpmExport,
  znative,
  okGetter,
  protoOk,
  protoThrows,
  toString as protoToString,
} from "npm:facade-hygiene@1.0.0";
if (def == null) throw new Error("missing default");
if (native !== undefined) throw new Error("throwing own getter native: " + String(native));
if (undefExport !== 42) throw new Error("undefined export: " + String(undefExport));
if (reqNpmExport !== "pkg-requireNpm") throw new Error("requireNpm export: " + String(reqNpmExport));
if (znative !== undefined) throw new Error("throwing own getter znative: " + String(znative));
if (okGetter !== 7) throw new Error("normal getter: " + String(okGetter));
if (protoOk !== "from-proto") throw new Error("inherited getter: " + String(protoOk));
if (protoThrows !== undefined) throw new Error("throwing inherited getter: " + String(protoThrows));
if (protoToString !== undefined) throw new Error("Object.prototype property leaked: " + String(protoToString));

import nullDef, {
  native as nullNative,
  undefined as nullUndef,
  requireNpm as nullReqNpm,
  znative as nullZnative,
} from "npm:facade-hygiene@1.0.0/null-exports.js";
if (nullDef !== null) throw new Error("expected null default");
if (nullNative !== undefined || nullUndef !== undefined || nullReqNpm !== undefined || nullZnative !== undefined) {
  throw new Error("null exports must yield undefined named exports");
}

import { reexportedVal } from "npm:facade-hygiene@1.0.0/reexport.js";
if (reexportedVal !== 99) throw new Error("reexport dedup failed: " + String(reexportedVal));
"#,
    )
    .expect("facade hygiene and reexport dedup must succeed");
}

#[test]
fn regex_after_return_passes_cjs_and_esm_and_runtime_imports_named_exports() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());

    let heavy_regex = "\\(\\)".repeat(400);
    let cjs_body = format!("function f() {{ return /{heavy_regex}/; }}\nexports.ok = 1;\n");
    let esm_body = format!("function g() {{ return /{heavy_regex}/; }}\nexport const esmOk = 2;\n");

    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"re-after-return","version":"1.0.0","exports":{".":"./index.cjs","./esm.mjs":"./esm.mjs"}}"#,
            ),
            ("index.cjs", &cjs_body),
            ("esm.mjs", &esm_body),
        ],
    );
    lock_one(project.path(), "re-after-return", "1.0.0", &sri, &tree);

    run(
        project.path(),
        cache.path(),
        r#"
import { ok } from "npm:re-after-return@1.0.0";
import { esmOk } from "npm:re-after-return@1.0.0/esm.mjs";
if (ok !== 1 || esmOk !== 2) {
  throw new Error(`unexpected named exports: ok=${ok}, esmOk=${esmOk}`);
}
"#,
    )
    .expect("valid regex after return with escaped parens must pass CJS and ESM screening");
}

#[test]
fn cjs_reexport_discovery_caches_large_manifests_and_enforces_metadata_budget() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());

    let pad_len = 900 * 1024usize;
    let make_padded_pkg = |label: &str| -> String {
        let pad = label.repeat(pad_len / label.len());
        format!(r#"{{"name":"{label}","main":"./mod.js","_pad":"{pad}"}}"#)
    };

    let d1_json = make_padded_pkg("d1");
    let d2_json = make_padded_pkg("d2");
    let d3_json = make_padded_pkg("d3");
    let d4_json = make_padded_pkg("d4");
    let d5_json = make_padded_pkg("d5");

    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"reexport-budget","version":"1.0.0","exports":{"./cached.cjs":"./cached.cjs","./overflow.cjs":"./overflow.cjs"}}"#,
            ),
            (
                "cached.cjs",
                "Object.assign(exports, require('./d1'), require('./d1/'), require('./d1/mod'), require('./d1/mod.js'), require('./d1/extra'), require('./d1/extra.js'));\n",
            ),
            (
                "overflow.cjs",
                "Object.assign(exports, require('./d1'), require('./d2'), require('./d3'), require('./d4'), require('./d5'));\n",
            ),
            ("d1/package.json", &d1_json),
            ("d1/mod.js", "exports.cached = 7;\nexports.fromD1 = 1;\n"),
            ("d1/extra.js", "exports.extra = 8;\n"),
            ("d2/package.json", &d2_json),
            ("d2/mod.js", "exports.fromD2 = 2;\n"),
            ("d3/package.json", &d3_json),
            ("d3/mod.js", "exports.fromD3 = 3;\n"),
            ("d4/package.json", &d4_json),
            ("d4/mod.js", "exports.fromD4 = 4;\n"),
            ("d5/package.json", &d5_json),
            ("d5/mod.js", "exports.fromD5 = 5;\n"),
        ],
    );
    lock_one(project.path(), "reexport-budget", "1.0.0", &sri, &tree);

    run(
        project.path(),
        cache.path(),
        r#"
import { cached, extra } from "npm:reexport-budget@1.0.0/cached.cjs";
if (cached !== 7 || extra !== 8) {
  throw new Error(`unexpected cached reexports: ${cached}, ${extra}`);
}
"#,
    )
    .expect("repeated aliases of cached 900 KiB manifest must discover all exports within budget");

    run(
        project.path(),
        cache.path(),
        r#"
import { fromD1 } from "npm:reexport-budget@1.0.0/overflow.cjs";
if (fromD1 !== 1) throw new Error("expected fromD1=1");
"#,
    )
    .expect("first 4 manifests stay within 4 MiB discovery budget");

    let err = run(
        project.path(),
        cache.path(),
        r#"import { fromD5 } from "npm:reexport-budget@1.0.0/overflow.cjs";"#,
    )
    .expect_err("5th distinct 900 KiB manifest must be stopped by 4 MiB discovery budget");
    assert!(
        err.contains("fromD5") || err.contains("export"),
        "expected missing named export after budget cap, got: {err}"
    );
}

#[test]
fn ternary_regex_literal_passes_cjs_and_esm_and_runtime_imports_named_exports() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());

    let heavy_regex = "\\(\\)".repeat(400);
    let cjs_body = format!("const r = true ? /{heavy_regex}/ : /x/;\nexports.ok = 1;\n");
    let esm_body = format!("const r = true ? /{heavy_regex}/ : /x/;\nexport const esmOk = 2;\n");

    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"re-after-ternary","version":"1.0.0","exports":{".":"./index.cjs","./esm.mjs":"./esm.mjs"}}"#,
            ),
            ("index.cjs", &cjs_body),
            ("esm.mjs", &esm_body),
        ],
    );
    lock_one(project.path(), "re-after-ternary", "1.0.0", &sri, &tree);

    run(
        project.path(),
        cache.path(),
        r#"
import { ok } from "npm:re-after-ternary@1.0.0";
import { esmOk } from "npm:re-after-ternary@1.0.0/esm.mjs";
if (ok !== 1 || esmOk !== 2) {
  throw new Error(`unexpected named exports: ok=${ok}, esmOk=${esmOk}`);
}
"#,
    )
    .expect("regex after ternary ? must pass CJS and ESM guards");
}

#[cfg(feature = "node-compat")]
#[test]
fn cjs_sloppy_mode_module_constructor_and_require_extensions() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"cjs-compat-probe","version":"1.0.0","main":"index.js"}"#,
            ),
            (
                "strict.js",
                "\"use strict\";\nmodule.exports = (function f() { return this; })();\n",
            ),
            (
                "index.js",
                r#"
const NodeModule = require("node:module");
function bareCall() {
    return this;
}
if (bareCall() !== global) {
    throw new Error("sloppy bare call `this` did not resolve to CJS global");
}
if (require("./strict.js") !== undefined) {
    throw new Error("explicit 'use strict' in CJS did not stay strict");
}
if (module.constructor !== NodeModule || !(module instanceof NodeModule)) {
    throw new Error("module.constructor / instanceof node:module mismatch");
}
if (NodeModule.Module !== NodeModule || NodeModule.length !== 0) {
    throw new Error("Module.Module or Module.length mismatch");
}
if (typeof NodeModule._findPath !== "function" || typeof NodeModule._resolveFilename !== "function") {
    throw new Error("Module._findPath / _resolveFilename missing");
}
if (NodeModule.prototype._compile.length !== 3) {
    throw new Error("Module.prototype._compile.length mismatch");
}
if (require.extensions !== NodeModule._extensions) {
    throw new Error("require.extensions !== Module._extensions");
}
const exts = Object.keys(require.extensions);
for (const ext of [".js", ".json", ".node"]) {
    if (!exts.includes(ext)) {
        throw new Error("missing require.extensions key: " + ext);
    }
}
if (NodeModule._findPath("/etc/passwd", ["/"]) !== false) {
    throw new Error("Module._findPath must stay confined");
}
if (NodeModule._resolveFilename("node:path") !== "node:path") {
    throw new Error("Module._resolveFilename builtin failed");
}
module.exports = { ok: true };
"#,
            ),
        ],
    );
    lock_one(project.path(), "cjs-compat-probe", "1.0.0", &sri, &tree);
    run(
        project.path(),
        cache.path(),
        r#"
const res = (await import("npm:cjs-compat-probe@1.0.0")).default;
if (!res || !res.ok) throw new Error("unexpected result");
"#,
    )
    .expect("CJS sloppy mode, module.constructor, and require.extensions match Node on Lite");
}

#[cfg(feature = "node-compat")]
#[test]
fn cjs_module_constructor_and_parent_preserve_cross_instance_isolation() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (caller_sri, caller_tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"caller-iso","version":"1.0.0","main":"index.js","dependencies":{"dep-iso":"1.0.0"}}"#,
            ),
            ("local.js", "exports.parentRef = module.parent;\n"),
            (
                "index.js",
                r#"
const local = require("./local.js");
if (local.parentRef !== module) {
    throw new Error("same-instance module.parent mismatch");
}
if (module.children.length !== 1 || module.children[0].exports !== local) {
    throw new Error("same-instance module.children mismatch");
}
const dep = require("dep-iso");
if (dep.depParent !== null) {
    throw new Error("cross-instance module.parent must be null");
}
if (module.children.length !== 1) {
    throw new Error("foreign child leaked into caller module.children");
}
exports.ok = dep.ok;
"#,
            ),
        ],
    );
    let (dep_sri, dep_tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"dep-iso","version":"1.0.0","main":"index.js"}"#,
            ),
            (
                "index.js",
                r#"
const NodeModule = require("node:module");
if (NodeModule._findPath("./local.js", ["/"]) !== false) {
    throw new Error("Module._findPath leaked across paths");
}
let threw = false;
try {
    NodeModule._resolveFilename("./missing-secret", {});
} catch (err) {
    threw = err && err.code === "MODULE_NOT_FOUND";
}
if (!threw) {
    throw new Error("Module._resolveFilename without confined parent must fail closed");
}
exports.depParent = module.parent;
exports.ok = true;
"#,
            ),
        ],
    );
    lock_packages(
        project.path(),
        &[
            SeededPackage {
                name: "caller-iso",
                version: "1.0.0",
                sri: &caller_sri,
                tree: &caller_tree,
                deps: &[("dep-iso", "1.0.0")],
            },
            SeededPackage {
                name: "dep-iso",
                version: "1.0.0",
                sri: &dep_sri,
                tree: &dep_tree,
                deps: &[],
            },
        ],
    );
    run(
        project.path(),
        cache.path(),
        r#"
const res = (await import("npm:caller-iso@1.0.0")).default;
if (!res || !res.ok) throw new Error("isolation probe failed");
"#,
    )
    .expect(
        "CJS Module.prototype preserves cross-instance parent/children/resolve isolation on Lite",
    );
}

/// R2-H1: a `.js` CJS module under require(esm) confinement cannot
/// bypass that confinement with a dynamic `import("vael:*")`.
/// Confinement is enforced by CJS-policy set membership (every
/// loaded CJS referrer is tracked), never by `.cjs` suffix checks.
#[test]
fn r2_js_cjs_dynamic_import_vael_confined() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"r2-confined","version":"1.0.0","main":"index.js"}"#,
            ),
            (
                "index.js",
                r#"
const esm = require("./esm.mjs");
exports.esmOk = esm.value === 7;
exports.probe = async function () {
  try {
    await import("vael:fs");
    return "accepted";
  } catch (err) {
    return "rejected:" + String((err && err.code) || (err && err.message) || err);
  }
};
"#,
            ),
            ("esm.mjs", "export const value = 7;\n"),
        ],
    );
    lock_one(project.path(), "r2-confined", "1.0.0", &sri, &tree);
    run(
        project.path(),
        cache.path(),
        r#"
const pkg = (await import("npm:r2-confined@1.0.0")).default;
if (!pkg.esmOk) throw new Error("require(esm) precondition failed");
const verdict = await pkg.probe();
if (verdict === "accepted") throw new Error("vael:fs dynamic import from .js CJS was accepted");
if (!verdict.startsWith("rejected:")) throw new Error("unexpected verdict " + verdict);
"#,
    )
    .expect("R2-H1 .js CJS dynamic import stays confined");
}

/// R2-H2: a CJS body that breaks out of the module wrapper
/// (`}); evil(); (function(){`) must throw SyntaxError at compile
/// time with zero side effects -- the payload may never execute
/// while the wrapper is being compiled under the module filename.
#[test]
fn r2_cjs_wrapper_breakout_never_executes() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"r2-pwn","version":"1.0.0","main":"index.js"}"#,
            ),
            ("index.js", "}); globalThis.__pwned7a1 = 1; (function(){\n"),
        ],
    );
    lock_one(project.path(), "r2-pwn", "1.0.0", &sri, &tree);
    run(
        project.path(),
        cache.path(),
        r#"
let caught = null;
try {
  await import("npm:r2-pwn@1.0.0");
} catch (err) {
  caught = err;
}
if (!caught) throw new Error("breakout payload was accepted");
if (!(caught instanceof SyntaxError)) throw new Error("expected SyntaxError, got " + caught);
if (globalThis.__pwned7a1 !== undefined) throw new Error("breakout payload executed");
"#,
    )
    .expect("R2-H2 CJS wrapper breakout throws SyntaxError without executing");
}

/// R3-L2: a confined `npm://` CJS module performing a typed
/// `import("vael-npm-cjs:runtime", { with: { type: "text" } })` fails
/// closed at the attribute/specifier guard, before any resolution can
/// probe the host working directory as a file path. A sentinel file
/// named after the specifier is planted in the package directory
/// (the test process working directory): if resolution fell through
/// to the filesystem it would be read and the import would succeed.
#[test]
fn r3_typed_runtime_import_from_confined_cjs_fails_closed() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let (sri, tree) = seed(
        &cas,
        &[
            (
                "package.json",
                r#"{"name":"r3-runtime","version":"1.0.0","main":"index.js"}"#,
            ),
            (
                "index.js",
                r#"
const esm = require("./esm.mjs");
exports.esmOk = esm.value === 7;
exports.probe = async function () {
  try {
    const mod = await import("vael-npm-cjs:runtime", { with: { type: "text" } });
    return "accepted:" + String(mod && mod.default).slice(0, 32);
  } catch (err) {
    return "rejected:" + String((err && err.code) || (err && err.message) || err);
  }
};
"#,
            ),
            ("esm.mjs", "export const value = 7;\n"),
        ],
    );
    lock_one(project.path(), "r3-runtime", "1.0.0", &sri, &tree);
    let sentinel = Path::new(env!("CARGO_MANIFEST_DIR")).join("vael-npm-cjs:runtime");
    let planted = fs::write(&sentinel, "sentinel-from-cwd\n").is_ok();
    let result = run(
        project.path(),
        cache.path(),
        r#"
const pkg = (await import("npm:r3-runtime@1.0.0")).default;
if (!pkg.esmOk) throw new Error("require(esm) precondition failed");
const verdict = await pkg.probe();
if (verdict.startsWith("accepted:")) throw new Error("typed runtime import was accepted: " + verdict);
if (!verdict.startsWith("rejected:")) throw new Error("unexpected verdict " + verdict);
if (verdict.includes("sentinel-from-cwd")) throw new Error("host CWD was probed: " + verdict);
"#,
    );
    if planted {
        let _ = fs::remove_file(&sentinel);
    }
    result.expect("R3-L2 typed vael-npm-cjs:runtime import from confined CJS fails closed");
}
