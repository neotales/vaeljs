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

fn write_file(root: &Path, relative: &str, content: &str) -> PathBuf {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(&path, content).unwrap();
    path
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
if (globalThis.setTimeout !== undefined) throw new Error("timer polluted");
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
    // first and the depth error never fires.
    let project_path = project.path().to_path_buf();
    let cache_path = cache.path().to_path_buf();
    let err = std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            let main = write_file(
                &project_path,
                "main.mjs",
                "import \"npm:cjs-deep@1.0.0\";\n",
            );
            Runtime::with_options(
                RuntimeOptions::new()
                    .with_npm_cache_dir(&cache_path)
                    .with_max_stack_size(4 * 1024 * 1024),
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
if (globalThis.setTimeout !== undefined) throw new Error("timer leaked");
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
if (!s.copied.hasIsBuffer || !s.copied.hasFrom || !s.copied.hasAlloc || !s.copied.hasConcat || s.copied.poolSize !== 8192) {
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
if (!shim.dir.includes("/__vael_npm__/")) throw new Error("virtual dir " + shim.dir);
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
]) {
  const res = await driver.results[key];
  if (!res.startsWith("rejected:")) {
    throw new Error(key + " was not rejected: " + res);
  }
}
for (const key of ["evalNode", "fnNode"]) {
  const res = await driver.results[key];
  if (res !== "ok:function") {
    throw new Error(key + " node builtin failed: " + res);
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
  return p.then(() => "accepted", (e) => "rejected:" + String((e && e.message) || e));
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
  return p.then(() => "accepted", (e) => "rejected:" + String((e && e.message) || e));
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
  if (!res.startsWith("rejected:") || !res.includes("require(esm) cannot load")) {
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
