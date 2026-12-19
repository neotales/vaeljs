//! Runtime permission wiring on the QuickJS engine: the `Vael.permissions`
//! facade, paired `vael:*`/`node:*` `env` and `fs` enforcement in Rust,
//! revocation, sealing, and worker propagation.
//!
//! The V8 twin of this suite is `vaeljs-core/tests/permissions.rs`;
//! both drive the same guest scripts against a scoped
//! `PermissionEngine` built through the public embedder API.
//! Tests that import feature-gated modules (`vael:os/env`, `vael:fs`,
//! `node:*`) are gated on the exact features they need so this suite
//! still compiles and its feature-independent `Vael.permissions` tests
//! (seal/lock, default fast path, descriptor parity) run under
//! `--no-default-features`.

use std::path::{Path, PathBuf};

use vaeljs_lite_core::permissions::{
    PermissionEngine, PermissionPolicy, parse_cli_permission_flag,
};
use vaeljs_lite_core::{Runtime, RuntimeOptions};

/// Canonical tempdir root with any Windows verbatim (`\\?\`) prefix
/// stripped. Canonicalizing expands 8.3 short components in the
/// temp root (for example `RUNNER~1` on Windows CI runners) and
/// symlinked roots (for example `/var` -> `/private/var` on macOS)
/// before the path anchors permission selectors or guest `ROOT`
/// strings; guest-supplied selectors keep their short-name rejection.
fn canonical_temp_root(dir: &tempfile::TempDir) -> PathBuf {
    let canonical = std::fs::canonicalize(dir.path()).expect("canonical temp dir");
    let Some(text) = canonical.to_str() else {
        return canonical;
    };
    for (verbatim, unc) in [(r"\\?\UNC\", r"\\"), ("//?/UNC/", "//")] {
        if let Some(rest) = text.strip_prefix(verbatim) {
            return PathBuf::from(format!("{unc}{rest}"));
        }
    }
    for verbatim in [r"\\?\", "//?/"] {
        if let Some(rest) = text.strip_prefix(verbatim) {
            if rest.len() >= 3
                && rest.as_bytes()[0].is_ascii_alphabetic()
                && rest.as_bytes()[1] == b':'
                && matches!(rest.as_bytes()[2], b'\\' | b'/')
            {
                return PathBuf::from(rest);
            }
            return canonical;
        }
    }
    canonical
}

fn scoped_engine(flags: &[String], base: &Path) -> PermissionEngine {
    let mut policy = PermissionPolicy::deny_all();
    for flag in flags {
        let rule = parse_cli_permission_flag(flag, base).expect("valid permission flag");
        policy = policy.with_rule(rule).expect("rule within bounds");
    }
    PermissionEngine::builder(policy)
        .with_revocation(true)
        .build()
}

/// Whether checked filesystem operations can succeed on this platform.
/// Windows checked mode fails closed for every operation until Phase 6
/// handle-relative opens land (`vaeljs-std/src/fs/checked.rs`), so mixed
/// env/fs scripts branch on this placeholder: granted-tree successes on
/// Unix, explicit fail-closed denials on Windows. Pure env/permission
/// assertions stay unconditional on both.
#[cfg(feature = "node-compat")]
fn checked_fs_ok() -> &'static str {
    if cfg!(unix) { "true" } else { "false" }
}

fn run_scoped(source: &str, flags: &[String], base: &Path) {
    let engine = scoped_engine(flags, base);
    // `with_worker_host` exists only with `node-compat` (non-wasm); the
    // feature-independent tests using this helper must still compile
    // under `--no-default-features`.
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    let options = RuntimeOptions::new()
        .with_permissions(engine)
        .with_worker_host(true);
    #[cfg(not(all(feature = "node-compat", not(target_arch = "wasm32"))))]
    let options = RuntimeOptions::new().with_permissions(engine);
    let mut runtime = Runtime::with_options(options).expect("runtime with scoped permissions");
    runtime
        .run_source("permissions-test.js", source)
        .expect("permission script succeeds");
}

#[cfg(all(feature = "vael-env", feature = "vael-fs", feature = "node-compat"))]
fn tree_flags(dir: &Path) -> Vec<String> {
    vec![
        "--allow-env=read@glob:VAEL_PERM_*".to_owned(),
        "--allow-env=write,remove@key:VAEL_PERM_WRITABLE".to_owned(),
        "--deny-env=read@key:VAEL_PERM_PRIVATE".to_owned(),
        format!(
            "--allow-fs=read,list,write,remove,metadata@tree:{}",
            dir.join("in").display()
        ),
        format!(
            "--allow-fs=read,list,write,remove,metadata@tree:{}",
            dir.join("out").display()
        ),
    ]
}

#[cfg(all(feature = "vael-env", feature = "vael-fs", feature = "node-compat"))]
const API_AND_ENFORCEMENT_SCRIPT: &str = r#"
import { get as vaelGet, has as vaelHas, set as vaelSet, remove as vaelRemove, toObject } from "vael:os/env";
import * as vfs from "vael:fs";
import * as nfs from "node:fs";
import * as nfsp from "node:fs/promises";
import process from "node:process";

const ROOT = __ROOT__;
const CHECKED_FS_OK = __CHECKED_FS_OK__;
function assert(cond, msg) { if (!cond) throw new Error("assertion failed: " + msg); }
function throwsCode(fn, code, msg) {
  try { fn(); } catch (e) { assert(e.code === code, msg + " (got " + e.code + ")"); return; }
  throw new Error("expected throw: " + msg);
}
async function rejectsCode(fn, code, msg) {
  try { await fn(); } catch (e) { assert(e.code === code, msg + " (got " + e.code + ")"); return; }
  throw new Error("expected rejection: " + msg);
}

// --- Vael.permissions API surface -------------------------------------------
const perms = Vael.permissions;
assert(Object.isFrozen(perms), "permissions object frozen");
assert(Object.isFrozen(Vael), "Vael object frozen");
assert(perms.status === perms.querySync, "status aliases querySync");
assert(perms.isLocked() === true, "guest starts locked");
assert(perms.isSealed() === false, "scoped engine starts unsealed");

const granted = perms.querySync({ domain: "env", verb: "read", target: "key:VAEL_PERM_X" });
assert(granted.state === "granted", "query granted: " + granted.state);
assert(granted.locked === true && granted.sealed === false, "snapshot flags");
assert(typeof granted.revision === "string", "revision is a string");
assert(Object.isFrozen(granted) && Object.isFrozen(granted.descriptor), "snapshot deeply frozen");
assert(granted.descriptor.domain === "env" && granted.descriptor.verb === "read", "descriptor echo");
const deniedQ = perms.querySync({ domain: "env", verb: "read", target: "key:VAEL_PERM_PRIVATE" });
assert(deniedQ.state === "denied", "query denied for vetoed key");
const asyncQ = await perms.query({ domain: "env", verb: "read", target: "key:VAEL_PERM_X" });
assert(asyncQ.state === "granted" && Object.isFrozen(asyncQ), "async query snapshot");

for (const bad of [
  null, undefined, 42, "env", [], { domain: 7 }, { verb: "read" },
  { domain: "env", verb: "bogus" }, { domain: "env", extra: 1 },
  { domain: "env", verb: 3 }, { domain: "bogus" },
  Object.create({ domain: "env" }),
  new Proxy({}, {}),
]) {
  throwsCode(() => perms.querySync(bad), "VAEL_PERMISSION_INVALID", "invalid descriptor " + String(bad));
}
let getterCalled = false;
const getterDesc = {};
Object.defineProperty(getterDesc, "domain", { enumerable: true, get() { getterCalled = true; return "env"; } });
let getterThrew = false;
try { perms.querySync(getterDesc); } catch (e) { getterThrew = e.name === "TypeError"; }
assert(getterThrew && !getterCalled, "getter descriptor rejected without invoking getter");
try { perms.on("env:read", () => true); throw new Error("on should throw"); }
catch (e) { assert(e.code === "VAEL_PERMISSIONS_LOCKED", "on locked: " + e.code); }
try { perms.once("env:read", () => true); throw new Error("once should throw"); }
catch (e) { assert(e.code === "VAEL_PERMISSIONS_LOCKED", "once locked: " + e.code); }

// --- env enforcement (paired) ------------------------------------------------
assert(vaelGet("VAEL_PERM_X") === "xval", "vael env get allowed");
assert(process.env.VAEL_PERM_X === "xval", "node env get allowed");
throwsCode(() => vaelGet("VAEL_PERM_PRIVATE"), "VAEL_PERMISSION_DENIED", "vael env get denied");
throwsCode(() => { process.env.VAEL_PERM_PRIVATE; }, "ERR_ACCESS_DENIED", "node env get denied");
throwsCode(() => vaelHas("VAEL_PERM_PRIVATE"), "VAEL_PERMISSION_DENIED", "vael env has denied");
throwsCode(() => { "VAEL_PERM_PRIVATE" in process.env; }, "ERR_ACCESS_DENIED", "node env has denied");
const snapshotObj = toObject();
assert(snapshotObj.VAEL_PERM_X === "xval", "toObject contains allowed");
assert(snapshotObj.VAEL_PERM_KEEP === "keepval", "toObject contains kept key");
assert(!("VAEL_PERM_PRIVATE" in snapshotObj), "toObject excludes denied value");
const nodeKeys = Object.keys(process.env);
assert(nodeKeys.includes("VAEL_PERM_X"), "node keys contains allowed");
assert(nodeKeys.includes("VAEL_PERM_KEEP"), "node keys contains kept key");
assert(!nodeKeys.includes("VAEL_PERM_PRIVATE"), "node keys excludes denied");
// Writes: writable key allowed on both surfaces, others denied.
vaelSet("VAEL_PERM_WRITABLE", "w1");
assert(process.env.VAEL_PERM_WRITABLE === "w1", "node sees vael write");
process.env.VAEL_PERM_WRITABLE = "w2";
assert(vaelGet("VAEL_PERM_WRITABLE") === "w2", "vael sees node write");
throwsCode(() => vaelSet("VAEL_PERM_X", "nope"), "VAEL_PERMISSION_DENIED", "vael env set denied");
throwsCode(() => { process.env.VAEL_PERM_X = "nope"; }, "ERR_ACCESS_DENIED", "node env set denied");
vaelRemove("VAEL_PERM_WRITABLE");
assert(vaelGet("VAEL_PERM_WRITABLE") === undefined, "vael remove allowed");
throwsCode(() => vaelRemove("VAEL_PERM_X"), "VAEL_PERMISSION_DENIED", "vael env remove denied");

// --- fs enforcement (paired) -------------------------------------------------
const inFile = ROOT + "/in/a.txt";
const secretFile = ROOT + "/secret/b.txt";
// Non-vacuous grant proof (all platforms, before any fail-closed branch):
// exact `path:` queries against the granted trees are "granted" and the
// ungranted secret tree is "denied". A `tree:` scope query is only
// "conditional" by design (see policy `selector_is_exact`), so the exact
// path queries are what make the Windows fail-closed assertions below
// non-vacuous -- they cannot pass merely because a grant is missing.
assert(Vael.permissions.querySync({ domain: "fs", verb: "read", target: "path:" + ROOT + "/in/a.txt" }).state === "granted", "fs read granted for in tree");
assert(Vael.permissions.querySync({ domain: "fs", verb: "write", target: "path:" + ROOT + "/out/new.txt" }).state === "granted", "fs write granted for out tree");
assert(Vael.permissions.querySync({ domain: "fs", verb: "read", target: "path:" + ROOT + "/secret/b.txt" }).state === "denied", "fs read denied for secret tree");
assert(Vael.permissions.querySync({ domain: "fs", verb: "read", target: "tree:" + ROOT + "/in" }).state !== "denied", "fs read tree scope not denied for in tree");
assert(Vael.permissions.querySync({ domain: "fs", verb: "write", target: "tree:" + ROOT + "/out" }).state !== "denied", "fs write tree scope not denied for out tree");
assert(Vael.permissions.querySync({ domain: "fs", verb: "read", target: "tree:" + ROOT + "/secret" }).state === "denied", "fs read tree scope denied for secret tree");
if (CHECKED_FS_OK) {
  assert(vfs.readTextFileSync(inFile) === "hello\n", "vael fs read allowed tree");
  assert(nfs.readFileSync(inFile, "utf8") === "hello\n", "node fs read allowed tree");
  assert(vfs.statSync(inFile).size === 6, "vael stat allowed");
} else {
  // Windows checked mode fails closed even inside granted trees.
  throwsCode(() => vfs.readTextFileSync(inFile), "VAEL_PERMISSION_DENIED", "vael fs read windows fail-closed");
  throwsCode(() => nfs.readFileSync(inFile, "utf8"), "ERR_ACCESS_DENIED", "node fs read windows fail-closed");
  throwsCode(() => vfs.statSync(inFile), "VAEL_PERMISSION_DENIED", "vael stat windows fail-closed");
}
throwsCode(() => vfs.readTextFileSync(secretFile), "VAEL_PERMISSION_DENIED", "vael fs read denied sibling");
throwsCode(() => nfs.readFileSync(secretFile, "utf8"), "ERR_ACCESS_DENIED", "node fs read denied sibling");
await rejectsCode(() => nfsp.readFile(secretFile, "utf8"), "ERR_ACCESS_DENIED", "node promises read denied");
throwsCode(() => vfs.statSync(secretFile), "VAEL_PERMISSION_DENIED", "vael stat denied");
throwsCode(() => nfs.statSync(secretFile), "ERR_ACCESS_DENIED", "node stat denied");

const outNew = ROOT + "/out/new.txt";
const secretNew = ROOT + "/secret/new.txt";
if (CHECKED_FS_OK) {
  vfs.writeTextFileSync(outNew, "data");
  assert(nfs.readFileSync(outNew, "utf8") === "data", "vael write visible to node");
} else {
  throwsCode(() => vfs.writeTextFileSync(outNew, "data"), "VAEL_PERMISSION_DENIED", "vael write windows fail-closed");
  throwsCode(() => nfs.writeFileSync(outNew, "data"), "ERR_ACCESS_DENIED", "node write windows fail-closed");
}
throwsCode(() => vfs.writeTextFileSync(secretNew, "data"), "VAEL_PERMISSION_DENIED", "vael write denied");
throwsCode(() => nfs.writeFileSync(secretNew, "data"), "ERR_ACCESS_DENIED", "node write denied");
await rejectsCode(() => nfsp.writeFile(secretNew, "data"), "ERR_ACCESS_DENIED", "node promises write denied");
throwsCode(() => vfs.mkdirSync(ROOT + "/secret/sub"), "VAEL_PERMISSION_DENIED", "vael mkdir denied");
throwsCode(() => nfs.mkdirSync(ROOT + "/secret/sub"), "ERR_ACCESS_DENIED", "node mkdir denied");
throwsCode(() => vfs.renameSync(outNew, secretNew), "VAEL_PERMISSION_DENIED", "vael rename to denied denied");

// --- revoke takes effect immediately on both surfaces ------------------------
const before = perms.querySync({ domain: "env", verb: "read", target: "key:VAEL_PERM_X" });
const revoked = perms.revokeSync({ domain: "env", verb: "read", target: "key:VAEL_PERM_X" });
assert(revoked.state === "denied", "revoke returns denied snapshot");
assert(Number(revoked.revision) === Number(before.revision) + 1, "revision increments on change");
const again = perms.revokeSync({ domain: "env", verb: "read", target: "key:VAEL_PERM_X" });
assert(again.revision === revoked.revision, "identical revoke is idempotent");
throwsCode(() => vaelGet("VAEL_PERM_X"), "VAEL_PERMISSION_DENIED", "vael get denied after revoke");
throwsCode(() => { process.env.VAEL_PERM_X; }, "ERR_ACCESS_DENIED", "node get denied after revoke");
// VAEL_PERM_KEEP stays listable, so enumeration still has a permitted
// candidate: zero-listable enumeration intentionally fails closed, and
// this assertion must not depend on ambient keys from parallel tests.
const keysAfterRevoke = Object.keys(process.env);
assert(!keysAfterRevoke.includes("VAEL_PERM_X"), "node list reflects env:read revocation of list");
assert(keysAfterRevoke.includes("VAEL_PERM_KEEP"), "node list still contains kept key after revoke");
const listState = perms.querySync({ domain: "env", verb: "list", target: "key:VAEL_PERM_X" });
assert(listState.state === "denied", "env:read revoke also revokes list");

// fs revoke: narrowing the out tree denies subsequent writes on both surfaces.
assert(Vael.permissions.querySync({ domain: "fs", verb: "write", target: "path:" + ROOT + "/out/after.txt" }).state === "granted", "fs write granted for out tree before revoke");
assert(Vael.permissions.querySync({ domain: "fs", verb: "write", target: "tree:" + ROOT + "/out" }).state !== "denied", "fs write tree scope not denied before revoke");
perms.revokeSync({ domain: "fs", verb: "write", target: "tree:" + ROOT + "/out" });
assert(Vael.permissions.querySync({ domain: "fs", verb: "write", target: "tree:" + ROOT + "/out" }).state === "denied", "fs write tree denied after revoke");
assert(Vael.permissions.querySync({ domain: "fs", verb: "write", target: "path:" + ROOT + "/out/after.txt" }).state === "denied", "fs write denied for out tree after revoke");
throwsCode(() => vfs.writeTextFileSync(ROOT + "/out/after.txt", "x"), "VAEL_PERMISSION_DENIED", "vael write denied after fs revoke");
throwsCode(() => nfs.writeFileSync(ROOT + "/out/after.txt", "x"), "ERR_ACCESS_DENIED", "node write denied after fs revoke");
await rejectsCode(() => perms.revoke({ domain: "env", bogus: true }), "VAEL_PERMISSION_INVALID", "async revoke invalid descriptor rejects");
console.log("permissions acceptance script passed");
"#;

#[cfg(all(feature = "vael-env", feature = "vael-fs", feature = "node-compat"))]
#[test]
fn env_and_fs_enforcement_paired_with_revoke() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = canonical_temp_root(&dir);
    std::fs::create_dir_all(root.join("in")).unwrap();
    std::fs::create_dir_all(root.join("out")).unwrap();
    std::fs::create_dir_all(root.join("secret")).unwrap();
    std::fs::write(root.join("in/a.txt"), "hello\n").unwrap();
    std::fs::write(root.join("secret/b.txt"), "top\n").unwrap();
    // SAFETY: this test binary's tests use disjoint VAEL_PERM_* keys and
    // set them before building any runtime; no other thread reads them.
    unsafe { std::env::set_var("VAEL_PERM_X", "xval") };
    unsafe { std::env::set_var("VAEL_PERM_PRIVATE", "secretval") };
    // A second glob-allowed key that is never revoked: after
    // VAEL_PERM_X is revoked (and VAEL_PERM_WRITABLE removed, PRIVATE
    // denied) enumeration must still have a listable candidate, in
    // isolation and in the full suite alike. Without it the outcome
    // depended on ambient VAEL_PERM_* keys left by parallel tests.
    unsafe { std::env::set_var("VAEL_PERM_KEEP", "keepval") };
    let source = API_AND_ENFORCEMENT_SCRIPT
        .replace(
            "__ROOT__",
            &serde_json::to_string(root.to_str().expect("utf8 temp path")).expect("path json"),
        )
        .replace("__CHECKED_FS_OK__", checked_fs_ok());
    run_scoped(&source, &tree_flags(&root), &root);
    // Denied writes must never have created, truncated, or mutated files.
    assert!(
        !root.join("secret/new.txt").exists(),
        "vael/node denied write created a file"
    );
    assert!(
        !root.join("secret/sub").exists(),
        "denied mkdir created a directory"
    );
    assert!(
        !root.join("out/after.txt").exists(),
        "post-revoke write created a file"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("secret/b.txt")).unwrap(),
        "top\n"
    );
}

#[test]
fn seal_and_lock_semantics() {
    let dir = tempfile::tempdir().expect("temp dir");
    // SAFETY: disjoint VAEL_PERM_* test keys, set before runtime creation.
    unsafe { std::env::set_var("VAEL_PERM_X", "xval") };
    let flags = vec!["--allow-env=read,write@key:VAEL_PERM_X".to_owned()];
    run_scoped(
        r#"
        const p = Vael.permissions;
        p.lock(); p.lock();
        if (!p.isLocked() || p.isSealed()) throw new Error("lock state");
        const r = p.revokeSync({ domain: "env", verb: "read", target: "key:VAEL_PERM_X" });
        if (r.state !== "denied") throw new Error("revoke before seal");
        p.seal(); p.seal();
        if (!p.isSealed()) throw new Error("sealed state");
        let code = null;
        try { p.revokeSync({ domain: "env", verb: "write", target: "key:VAEL_PERM_X" }); }
        catch (e) { code = e.code; }
        if (code !== "VAEL_PERMISSIONS_SEALED") throw new Error("sealed revoke: " + code);
        let asyncCode = null;
        try { await p.revoke({ domain: "env", verb: "write", target: "key:VAEL_PERM_X" }); }
        catch (e) { asyncCode = e.code; }
        if (asyncCode !== "VAEL_PERMISSIONS_SEALED") throw new Error("async sealed revoke: " + asyncCode);
        "#,
        &flags,
        &canonical_temp_root(&dir),
    );
}

#[test]
fn default_runtime_is_sealed_allow_all_fast_path() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut runtime = Runtime::new().expect("default runtime");
    // The query target must be an absolute path in the host flavor:
    // `tree:/anywhere` is Unix-only spelling and is rejected on Windows.
    let source = r#"
            const p = Vael.permissions;
            const ANYWHERE = "tree:" + __ROOT__ + "/anywhere";
            if (!p.isSealed() || !p.isLocked()) throw new Error("default engine must start sealed+locked");
            const s = p.querySync({ domain: "fs", verb: "write", target: ANYWHERE });
            if (s.state !== "granted") throw new Error("allow-all query must grant");
            let code = null;
            try { p.revokeSync({ domain: "fs", verb: "write", target: ANYWHERE }); }
            catch (e) { code = e.code; }
            if (code !== "VAEL_PERMISSIONS_SEALED") throw new Error("sealed fast path revoke: " + code);
            "#
    .replace(
        "__ROOT__",
        &serde_json::to_string(canonical_temp_root(&dir).to_str().expect("utf8 temp path")).expect("path json"),
    );
    runtime
        .run_source("permissions-default.js", &source)
        .expect("default allow-all script succeeds");
}

#[cfg(all(feature = "vael-env", feature = "node-compat"))]
#[test]
fn worker_inherits_parent_engine_and_parent_revoke_narrows_child() {
    let dir = tempfile::tempdir().expect("temp dir");
    // SAFETY: disjoint VAEL_PERM_* test keys, set before runtime creation.
    unsafe { std::env::set_var("VAEL_PERM_W_X", "wxval") };
    let flags = vec!["--allow-env=read@key:VAEL_PERM_W_X".to_owned()];
    run_scoped(
        r#"
        import { Worker } from "node:worker_threads";
        const workerCode = `
          import { parentPort } from "node:worker_threads";
          import { get } from "vael:os/env";
          function probe(label) {
            try { parentPort.postMessage([label, "OK", get("VAEL_PERM_W_X")]); }
            catch (e) { parentPort.postMessage([label, "ERR", e.code]); }
          }
          parentPort.on("message", (m) => { if (m === "probe") probe("probe"); });
          probe("initial");
        `;
        const worker = new Worker(workerCode, { eval: true });
        const seen = [];
        const waitFor = (label) => new Promise((resolve, reject) => {
          const timer = setTimeout(() => reject(new Error("timeout waiting for " + label)), 10000);
          worker.on("message", (m) => {
            seen.push(m);
            if (m[0] === label) { clearTimeout(timer); resolve(m); }
          });
        });
        const initial = await waitFor("initial");
        if (initial[1] !== "OK" || initial[2] !== "wxval") throw new Error("child initial probe: " + initial.join(":"));
        Vael.permissions.revokeSync({ domain: "env", verb: "read", target: "key:VAEL_PERM_W_X" });
        const probePromise = waitFor("probe");
        worker.postMessage("probe");
        const after = await probePromise;
        if (after[1] !== "ERR" || after[2] !== "VAEL_PERMISSION_DENIED") {
          throw new Error("child probe after parent revoke: " + after.join(":"));
        }
        await worker.terminate();
        "#,
        &flags,
        &canonical_temp_root(&dir),
    );
}

#[cfg(all(unix, feature = "vael-fs", feature = "node-compat"))]
#[test]
fn anchored_symlink_dotdot_chdir_and_retained_handles() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = canonical_temp_root(&dir);
    std::fs::create_dir_all(root.join("in/sub")).unwrap();
    std::fs::create_dir_all(root.join("secret")).unwrap();
    std::fs::write(root.join("in/a.txt"), "hello\n").unwrap();
    std::fs::write(root.join("in/denied.txt"), "denied\n").unwrap();
    std::fs::write(root.join("secret/b.txt"), "top\n").unwrap();
    std::os::unix::fs::symlink(root.join("secret/b.txt"), root.join("in/linkfile.txt")).unwrap();
    std::os::unix::fs::symlink(root.join("secret"), root.join("in/linkdir")).unwrap();
    let flags = vec![
        format!(
            "--allow-fs=read,list,write,remove,metadata@tree:{}",
            root.join("in").display()
        ),
        format!(
            "--deny-fs=read,list,write,remove,metadata@path:{}",
            root.join("in/denied.txt").display()
        ),
    ];
    let source = r#"
import * as vfs from "vael:fs";
import * as nfs from "node:fs";
import { Buffer } from "node:buffer";
import process from "node:process";
const ROOT = __ROOT__;
function assert(cond, msg) { if (!cond) throw new Error("assertion failed: " + msg); }
function throwsCode(fn, code, msg) {
  try { fn(); } catch (e) { assert(e.code === code, msg + " (got " + e.code + ")"); return; }
  throw new Error("expected throw: " + msg);
}
assert(vfs.readTextFileSync(ROOT + "/in/a.txt") === "hello\n", "allowed read");
assert(nfs.readFileSync(ROOT + "/in/a.txt", "utf8") === "hello\n", "allowed node read");
// `..` traversal and symlink escapes are denied on both surfaces.
throwsCode(() => vfs.readTextFileSync(ROOT + "/in/../secret/b.txt"), "VAEL_PERMISSION_DENIED", "vael dotdot");
throwsCode(() => nfs.readFileSync(ROOT + "/in/../secret/b.txt", "utf8"), "ERR_ACCESS_DENIED", "node dotdot");
throwsCode(() => vfs.readTextFileSync(ROOT + "/in/linkfile.txt"), "VAEL_PERMISSION_DENIED", "vael symlink file");
throwsCode(() => nfs.readFileSync(ROOT + "/in/linkfile.txt", "utf8"), "ERR_ACCESS_DENIED", "node symlink file");
throwsCode(() => vfs.readTextFileSync(ROOT + "/in/linkdir/b.txt"), "VAEL_PERMISSION_DENIED", "vael symlink dir");
throwsCode(() => nfs.readFileSync(ROOT + "/in/linkdir/b.txt", "utf8"), "ERR_ACCESS_DENIED", "node symlink dir");
// Denied children are filtered out of listings, never disclosed.
const nodeNames = nfs.readdirSync(ROOT + "/in");
assert(nodeNames.includes("a.txt"), "node readdir includes allowed");
assert(!nodeNames.includes("denied.txt"), "node readdir filters denied child");
assert(!nodeNames.includes("linkfile.txt"), "node readdir filters symlink child");
const walkPaths = [];
for (const step of [{ next: null }]) {}
{
  const it = vfs.walkSync(ROOT + "/in");
  let s;
  while (!(s = it.next()).done) walkPaths.push(s.value.path);
}
assert(walkPaths.some((p) => p.endsWith("/in/a.txt")), "walk includes allowed");
assert(!walkPaths.some((p) => p.endsWith("denied.txt")), "walk filters denied child");
// `process.chdir` is a privileged control effect in checked mode.
throwsCode(() => process.chdir(ROOT + "/secret"), "ERR_ACCESS_DENIED", "chdir denied");
// Retained handles/cursors: open everything before revocation.
const handle = await vfs.open(ROOT + "/in/a.txt");
const hbuf = new Uint8Array(16);
assert((await handle.read(hbuf)) === 6, "vael handle read before");
const fd = nfs.openSync(ROOT + "/in/a.txt", "r");
assert(nfs.readSync(fd, Buffer.alloc(16), 0, 16, 0) === 6, "node fd read before");
const walkIt = vfs.walk(ROOT + "/in")[Symbol.asyncIterator]();
const first = await walkIt.next();
assert(first.done === false, "walk first entry before revoke");
Vael.permissions.revokeSync({ domain: "fs", verb: "read", target: "tree:" + ROOT + "/in" });
throwsCode(() => handle.readSync(hbuf), "VAEL_PERMISSION_DENIED", "vael handle denied after revoke");
throwsCode(() => nfs.readSync(fd, Buffer.alloc(16), 0, 16, 0), "ERR_ACCESS_DENIED", "node fd denied after revoke");
let walkErr = null;
try { await walkIt.next(); } catch (e) { walkErr = e; }
assert(walkErr !== null, "walk denies after revoke");
assert(
  walkErr.code === "VAEL_PERMISSION_DENIED" || (walkErr.cause && walkErr.cause.code === "VAEL_PERMISSION_DENIED"),
  "walk denial cause code: " + walkErr.code + "/" + (walkErr.cause && walkErr.cause.code),
);
// Close stays unconditional after revocation.
handle.close();
nfs.closeSync(fd);
"#;
    let source = source.replace(
        "__ROOT__",
        &serde_json::to_string(root.to_str().expect("utf8 temp path")).expect("path json"),
    );
    run_scoped(&source, &flags, &root);
}

#[cfg(all(feature = "vael-env", feature = "vael-fs", feature = "node-compat"))]
#[test]
fn env_convenience_list_defineproperty_and_unwired_modules_fail_closed() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = canonical_temp_root(&dir);
    std::fs::create_dir_all(root.join("in")).unwrap();
    std::fs::create_dir_all(root.join("secret")).unwrap();
    std::fs::write(root.join("in/a.txt"), "hello\n").unwrap();
    std::fs::write(root.join("secret/b.txt"), "top\n").unwrap();
    // No env (or sys) grants at all: every convenience surface denies.
    let flags = vec![format!(
        "--allow-fs=read,list,metadata@tree:{}",
        root.join("in").display()
    )];
    let source = r#"
import { home, user, path as envPath, setPath, prependPath, appendPath, hasPath, splitPath, toObject } from "vael:os/env";
import process from "node:process";
const ROOT = __ROOT__;
function assert(cond, msg) { if (!cond) throw new Error("assertion failed: " + msg); }
function throwsCode(fn, code, msg) {
  try { fn(); } catch (e) { assert(e.code === code, msg + " (got " + e.code + ")"); return; }
  throw new Error("expected throw: " + msg);
}
throwsCode(() => home(), "VAEL_PERMISSION_DENIED", "home gated");
throwsCode(() => user(), "VAEL_PERMISSION_DENIED", "user gated");
throwsCode(() => envPath(), "VAEL_PERMISSION_DENIED", "path gated");
throwsCode(() => setPath("/tmp"), "VAEL_PERMISSION_DENIED", "setPath gated");
throwsCode(() => prependPath("/tmp"), "VAEL_PERMISSION_DENIED", "prependPath gated");
throwsCode(() => appendPath("/tmp"), "VAEL_PERMISSION_DENIED", "appendPath gated");
throwsCode(() => hasPath("/tmp"), "VAEL_PERMISSION_DENIED", "hasPath gated");
throwsCode(() => splitPath(), "VAEL_PERMISSION_DENIED", "splitPath() gated");
// A pure string split with an explicit argument needs no env access.
splitPath("/a:/b");
// Zero env:list permission throws instead of returning an empty snapshot.
throwsCode(() => toObject(), "VAEL_PERMISSION_DENIED", "toObject env:list denied throws");
throwsCode(() => Object.keys(process.env), "ERR_ACCESS_DENIED", "process.env keys env:list denied throws");
throwsCode(
  () => Object.defineProperty(process.env, "VAEL_PERM_DEFINE", { value: "x" }),
  "ERR_ACCESS_DENIED",
  "process.env defineProperty gated",
);
// Unwired host modules fail closed outside the granted tree.
const acl = Vael.getBuiltInModule("vael:fs/acl");
throwsCode(() => acl.getModeSync(ROOT + "/secret/b.txt"), "VAEL_PERMISSION_DENIED", "fs/acl denied outside tree");
const { DatabaseSync } = await import("node:sqlite");
throwsCode(() => new DatabaseSync(ROOT + "/secret/db.sqlite"), "ERR_ACCESS_DENIED", "sqlite file denied");
const mem = new DatabaseSync(":memory:");
mem.close();
"#;
    let source = source.replace(
        "__ROOT__",
        &serde_json::to_string(root.to_str().expect("utf8 temp path")).expect("path json"),
    );
    run_scoped(&source, &flags, &root);
    assert!(
        !root.join("secret/db.sqlite").exists(),
        "denied sqlite open created a file"
    );
}

#[test]
fn descriptor_parity_pollution_undefined_symbol_surrogate_and_null_prototype() {
    let dir = tempfile::tempdir().expect("temp dir");
    // SAFETY: disjoint VAEL_PERM_* test keys, set before runtime creation.
    unsafe { std::env::set_var("VAEL_PERM_X", "xval") };
    let flags = vec!["--allow-env=read@key:VAEL_PERM_X".to_owned()];
    run_scoped(
        r#"
        const p = Vael.permissions;
        function assert(cond, msg) { if (!cond) throw new Error("assertion failed: " + msg); }
        function throwsInvalid(fn, msg) {
          try { fn(); } catch (e) { assert(e.name === "TypeError" && e.code === "VAEL_PERMISSION_INVALID", msg + " (got " + e.name + "/" + e.code + ")"); return; }
          throw new Error("expected invalid descriptor: " + msg);
        }
        // Object.prototype pollution must not affect descriptor parsing.
        Object.prototype.get = () => { throw new Error("polluted getter"); };
        try {
          const s = p.querySync({ domain: "env", verb: "read", target: "key:VAEL_PERM_X" });
          assert(s.state === "granted", "polluted prototype query granted");
          assert(Object.getPrototypeOf(s) === null, "status snapshot null prototype");
          assert(Object.getPrototypeOf(s.descriptor) === null, "descriptor snapshot null prototype");
        } finally {
          delete Object.prototype.get;
        }
        // Explicit undefined verb/target is accepted as omitted.
        const undef = p.querySync({ domain: "env", verb: undefined, target: undefined });
        assert(undef.state === "conditional", "undefined verb/target accepted: " + undef.state);
        // Symbol keys are rejected.
        throwsInvalid(() => p.querySync({ domain: "env", [Symbol("x")]: 1 }), "symbol key");
        // Lone UTF-16 surrogates are rejected.
        throwsInvalid(() => p.querySync({ domain: "env", verb: "read", target: "key:\uD800" }), "lone surrogate");
        "#,
        &flags,
        &canonical_temp_root(&dir),
    );
}

#[cfg(all(feature = "vael-env", feature = "vael-fs", feature = "node-compat"))]
const UNWIRED_AND_RECURSIVE_SCRIPT: &str = r#"
import * as vfs from "vael:fs";
import * as nfs from "node:fs";
import * as nfsp from "node:fs/promises";
import { os as envOs, set as envSet } from "vael:os/env";
const ROOT = __ROOT__;
const CHECKED_FS_OK = __CHECKED_FS_OK__;
function assert(cond, msg) { if (!cond) throw new Error("assertion failed: " + msg); }
function throwsCode(fn, code, msg) {
  try { fn(); } catch (e) { assert(e.code === code, msg + " (got " + e.code + ": " + e.message + ")"); return; }
  throw new Error("expected throw: " + msg);
}
async function rejectsCode(fn, code, msg) {
  try { await fn(); } catch (e) { assert(e.code === code, msg + " (got " + e.code + ": " + e.message + ")"); return; }
  throw new Error("expected rejection: " + msg);
}

// --- env.os() candidate authorization -------------------------------------
// OS read is denied, OSTYPE read is granted: os() must return the OSTYPE
// value, never the denied OS value.
envSet("OS", "Windows_NT");
envSet("OSTYPE", "linux-gnu-test");
assert(envOs() === "linux-gnu-test", "env.os() returned denied OS value: " + envOs());

// --- vael:keepass host-file backends fail closed ---------------------------
const kp = await import("vael:keepass");
throwsCode(() => kp.openFileSync(ROOT + "/in/vault.kdbx", { password: "x" }), "VAEL_PERMISSION_DENIED", "keepass openFileSync denied");
await rejectsCode(() => kp.openFile(ROOT + "/in/vault.kdbx", { password: "x" }), "VAEL_PERMISSION_DENIED", "keepass openFile denied");
throwsCode(() => kp.openSync(new Uint8Array([1, 2, 3]), { password: "x", keyFilePath: ROOT + "/in/key.key" }), "VAEL_PERMISSION_DENIED", "keepass keyFilePath denied");
const createdDb = kp.create();
throwsCode(() => createdDb.saveAsSync(ROOT + "/out/saved.kdbx"), "VAEL_PERMISSION_DENIED", "keepass saveAsSync denied");
await rejectsCode(() => createdDb.saveAs(ROOT + "/out/saved.kdbx"), "VAEL_PERMISSION_DENIED", "keepass saveAs denied");
throwsCode(() => createdDb.saveSync(), "VAEL_PERMISSION_DENIED", "keepass saveSync denied");
assert(createdDb.toBytesSync({ password: "pw" }).length > 0, "keepass in-memory toBytesSync remains allowed");
assert(!nfs.existsSync(ROOT + "/out/saved.kdbx"), "denied keepass saveAsSync created no file");

// --- vael:http static files fail closed (when the module is compiled in) --
let httpMod = null;
try { httpMod = Vael.getBuiltInModule("vael:http"); } catch { httpMod = null; }
if (httpMod && typeof httpMod.createRouter === "function") {
  throwsCode(() => httpMod.createRouter().static("/assets", ROOT + "/in"), "VAEL_PERMISSION_DENIED", "http static open denied");
}

// --- vael:db/migrate host-file loading fails closed (when compiled in) ----
let migrateMod = null;
try { migrateMod = Vael.getBuiltInModule("vael:db/migrate"); } catch { migrateMod = null; }
if (migrateMod && typeof migrateMod.loadMigrations === "function") {
  await rejectsCode(() => migrateMod.loadMigrations(ROOT + "/in/migrations"), "VAEL_PERMISSION_DENIED", "migrate load dir denied");
  await rejectsCode(
    () => migrateMod.flatten({ driver: "sqlite", database: ":memory:" }, { migrations: [], baseline: ROOT + "/in/baseline.sql" }),
    "VAEL_PERMISSION_DENIED",
    "migrate baseline file denied",
  );
}

// --- recursive rename/rm with a denied descendant --------------------------
// Non-vacuous proof: the granted in/out trees query as granted (exact
// paths) while the denied descendant queries as denied, so the denials
// below (on every platform, Windows included) stem from the denied
// descendant, not from a missing grant.
assert(Vael.permissions.querySync({ domain: "fs", verb: "read", target: "path:" + ROOT + "/in/tree/child.txt" }).state === "granted", "recursive: read granted for in tree child");
assert(Vael.permissions.querySync({ domain: "fs", verb: "read", target: "path:" + ROOT + "/in/tree/secret.txt" }).state === "denied", "recursive: read denied for secret descendant");
assert(Vael.permissions.querySync({ domain: "fs", verb: "write", target: "path:" + ROOT + "/out/tree2" }).state === "granted", "recursive: write granted for out tree");
assert(Vael.permissions.querySync({ domain: "fs", verb: "read", target: "path:" + ROOT + "/in/vault.kdbx" }).state === "granted", "unwired backends: read granted for in tree");
assert(Vael.permissions.querySync({ domain: "fs", verb: "write", target: "path:" + ROOT + "/out/saved.kdbx" }).state === "granted", "unwired backends: write granted for out tree");
throwsCode(() => vfs.renameSync(ROOT + "/in/tree", ROOT + "/out/tree2"), "VAEL_PERMISSION_DENIED", "vael rename dir with denied child");
throwsCode(() => nfs.renameSync(ROOT + "/in/tree", ROOT + "/out/tree2"), "ERR_ACCESS_DENIED", "node renameSync dir with denied child");
await rejectsCode(() => nfsp.rename(ROOT + "/in/tree", ROOT + "/out/tree2"), "ERR_ACCESS_DENIED", "node promises rename dir with denied child");
throwsCode(() => vfs.rmSync(ROOT + "/in/tree", { recursive: true }), "VAEL_PERMISSION_DENIED", "vael rmSync recursive with denied child");
throwsCode(() => nfs.rmSync(ROOT + "/in/tree", { recursive: true }), "ERR_ACCESS_DENIED", "node rmSync recursive with denied child");
await rejectsCode(() => nfsp.rm(ROOT + "/in/tree", { recursive: true }), "ERR_ACCESS_DENIED", "node promises rm recursive with denied child");
if (CHECKED_FS_OK) {
  // On Windows every checked stat fails closed, so `existsSync` is
  // false for existing files too; host-side assertions in Rust still
  // verify the tree is intact there.
  assert(nfs.existsSync(ROOT + "/in/tree/child.txt"), "denied recursive ops left the tree intact");
  assert(!nfs.existsSync(ROOT + "/out/tree2"), "denied rename created no destination");
}

// --- node:fs openSync / promises.open outside the granted tree -------------
throwsCode(() => nfs.openSync(ROOT + "/secret/b.txt", "r"), "ERR_ACCESS_DENIED", "node openSync denied");
await rejectsCode(() => nfsp.open(ROOT + "/secret/b.txt", "r"), "ERR_ACCESS_DENIED", "node promises open denied");

// --- watch: create denied outside tree; poll denied after revoke -----------
throwsCode(() => nfs.watch(ROOT + "/secret", {}), "ERR_ACCESS_DENIED", "node watch create denied");
// `fs.watch` is policy-checked but not a `vaeljs-std` checked op: off
// Linux it uses the polling-snapshot fallback, so in-tree creation and
// the post-revoke poll denial behave the same on Windows.
const watcher = nfs.watch(ROOT + "/in", { recursive: false });
const watchErrPromise = new Promise((resolve) => watcher.on("error", resolve));
Vael.permissions.revokeSync({ domain: "fs", verb: "watch", target: "tree:" + ROOT + "/in" });
const watchErr = await Promise.race([
  watchErrPromise,
  new Promise((resolve) => setTimeout(() => resolve(null), 8000)),
]);
assert(watchErr && watchErr.code === "ERR_ACCESS_DENIED", "watch denied after revoke, got: " + (watchErr && watchErr.code));
watcher.close();

// --- retained fd + promises handle writes denied after revoke --------------
// Grant proof before the Windows fail-closed branch: the out tree exact
// write query is granted, so the open denials below are not vacuous.
assert(Vael.permissions.querySync({ domain: "fs", verb: "write", target: "path:" + ROOT + "/out/fd.txt" }).state === "granted", "retained fd: write granted for out tree");
assert(Vael.permissions.querySync({ domain: "fs", verb: "write", target: "path:" + ROOT + "/out/tw.txt" }).state === "granted", "retained fd: write granted for out tw file");
assert(Vael.permissions.querySync({ domain: "fs", verb: "read", target: "path:" + ROOT + "/in/a.txt" }).state === "granted", "retained fd: read granted for in tree");
if (CHECKED_FS_OK) {
  const wfd = nfs.openSync(ROOT + "/out/fd.txt", "w");
  nfs.writeSync(wfd, "hello");
  const twHandle = await nfsp.open(ROOT + "/out/tw.txt", "w");
  await twHandle.write("a");
  Vael.permissions.revokeSync({ domain: "fs", verb: "write", target: "tree:" + ROOT + "/out" });
  assert(Vael.permissions.querySync({ domain: "fs", verb: "write", target: "path:" + ROOT + "/out/fd.txt" }).state === "denied", "retained fd: write denied for out fd file after revoke");
  assert(Vael.permissions.querySync({ domain: "fs", verb: "write", target: "path:" + ROOT + "/out/tw.txt" }).state === "denied", "retained fd: write denied for out tw file after revoke");
  throwsCode(() => nfs.writeSync(wfd, "more"), "ERR_ACCESS_DENIED", "node fd writeSync denied after revoke");
  await rejectsCode(() => twHandle.write("b"), "ERR_ACCESS_DENIED", "node promises handle write denied after revoke");
  await twHandle.close();
  nfs.closeSync(wfd);
} else {
  throwsCode(() => nfs.openSync(ROOT + "/out/fd.txt", "w"), "ERR_ACCESS_DENIED", "node openSync windows fail-closed");
  await rejectsCode(() => nfsp.open(ROOT + "/out/tw.txt", "w"), "ERR_ACCESS_DENIED", "node promises open windows fail-closed");
}

// --- mkstemp descriptor denied after revoke --------------------------------
// Grant proof before the Windows fail-closed branch: write inside the
// granted in tree queries as granted, so the mkstemp denial is not vacuous.
assert(Vael.permissions.querySync({ domain: "fs", verb: "write", target: "path:" + ROOT + "/in/tmp-probe" }).state === "granted", "mkstemp: write granted for in tree");
if (CHECKED_FS_OK) {
  const mk = nfs.mkstempSync(ROOT + "/in/tmp-");
  const mkfd = Array.isArray(mk) ? mk[0] : mk.fd;
  assert(typeof mkfd === "number", "mkstempSync returned an fd");
  nfs.writeSync(mkfd, "t");
  Vael.permissions.revokeSync({ domain: "fs", verb: "write", target: "tree:" + ROOT + "/in" });
  assert(Vael.permissions.querySync({ domain: "fs", verb: "write", target: "path:" + ROOT + "/in/tmp-probe" }).state === "denied", "mkstemp: write denied for in tree after revoke");
  throwsCode(() => nfs.writeSync(mkfd, "more"), "ERR_ACCESS_DENIED", "mkstemp fd writeSync denied after revoke");
  nfs.closeSync(mkfd);
} else {
  throwsCode(() => nfs.mkstempSync(ROOT + "/in/tmp-"), "ERR_ACCESS_DENIED", "mkstempSync windows fail-closed");
}
console.log("unwired backends + recursive prewalk acceptance passed");
"#;

#[cfg(all(feature = "vael-env", feature = "vael-fs", feature = "node-compat"))]
#[test]
fn unwired_backends_and_recursive_ops_fail_closed() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = canonical_temp_root(&dir);
    std::fs::create_dir_all(root.join("in/tree")).unwrap();
    std::fs::create_dir_all(root.join("in/migrations")).unwrap();
    std::fs::create_dir_all(root.join("out")).unwrap();
    std::fs::create_dir_all(root.join("secret")).unwrap();
    std::fs::write(root.join("in/a.txt"), "hello\n").unwrap();
    std::fs::write(root.join("in/tree/child.txt"), "child\n").unwrap();
    std::fs::write(root.join("in/tree/secret.txt"), "secret\n").unwrap();
    std::fs::write(root.join("in/migrations/001_init.sql"), "SELECT 1;\n").unwrap();
    std::fs::write(root.join("in/baseline.sql"), "SELECT 1;\n").unwrap();
    std::fs::write(root.join("secret/b.txt"), "top\n").unwrap();
    let flags = vec![
        "--allow-env=read@key:OSTYPE".to_owned(),
        "--deny-env=read@key:OS".to_owned(),
        "--allow-env=write@key:OS".to_owned(),
        "--allow-env=write@key:OSTYPE".to_owned(),
        format!(
            "--allow-fs=read,list,write,remove,metadata,watch@tree:{}",
            root.join("in").display()
        ),
        format!(
            "--allow-fs=read,list,write,remove,metadata,watch@tree:{}",
            root.join("out").display()
        ),
        format!(
            "--deny-fs=read,list,write,remove,metadata,watch@path:{}",
            root.join("in/tree/secret.txt").display()
        ),
    ];
    let source = UNWIRED_AND_RECURSIVE_SCRIPT
        .replace(
            "__ROOT__",
            &serde_json::to_string(root.to_str().expect("utf8 temp path")).expect("path json"),
        )
        .replace("__CHECKED_FS_OK__", checked_fs_ok());
    run_scoped(&source, &flags, &root);
    assert!(
        root.join("in/tree/secret.txt").exists(),
        "denied recursive op removed the denied child"
    );
    assert!(
        !root.join("out/saved.kdbx").exists(),
        "denied keepass saveAsSync created a file"
    );
    assert!(
        !root.join("out/tree2").exists(),
        "denied rename created the destination tree"
    );
}

#[cfg(feature = "node-compat")]
#[test]
fn env_read_only_without_list_resolves_direct_key() {
    let dir = tempfile::tempdir().expect("temp dir");
    // SAFETY: disjoint VAEL_PERM_* test keys, set before runtime creation.
    unsafe { std::env::set_var("VAEL_PERM_ONLY_READ", "expected-read-value") };
    // Zero effective `env:list`: `env=read` is shorthand for
    // read+list in the policy rule builder, so list is explicitly
    // denied for every key. The filtered snapshot cache therefore
    // cannot serve the key; only the direct per-key read can.
    let flags = vec![
        "--allow-env=read@key:VAEL_PERM_ONLY_READ".to_owned(),
        "--deny-env=list@glob:*".to_owned(),
    ];
    run_scoped(
        r#"
        import process from "node:process";
        function assert(cond, msg) { if (!cond) throw new Error("assertion failed: " + msg); }
        assert(process.env.VAEL_PERM_ONLY_READ === "expected-read-value", "direct read resolves without list: " + process.env.VAEL_PERM_ONLY_READ);
        assert(("VAEL_PERM_ONLY_READ" in process.env) === true, "has resolves without list");
        const desc = Object.getOwnPropertyDescriptor(process.env, "VAEL_PERM_ONLY_READ");
        assert(desc && desc.value === "expected-read-value", "descriptor resolves without list");
        let threw = null;
        try { Object.keys(process.env); } catch (e) { threw = e; }
        assert(threw && threw.code === "ERR_ACCESS_DENIED", "keys without list throws: " + (threw && threw.code));
        "#,
        &flags,
        &canonical_temp_root(&dir),
    );
}

#[cfg(feature = "node-compat")]
#[test]
fn watchfile_denial_surfaces_and_stops_polling() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = canonical_temp_root(&dir);
    std::fs::create_dir_all(root.join("in")).unwrap();
    std::fs::create_dir_all(root.join("secret")).unwrap();
    std::fs::write(root.join("in/a.txt"), "hello\n").unwrap();
    std::fs::write(root.join("secret/b.txt"), "top\n").unwrap();
    let flags = vec![format!(
        "--allow-fs=read,list,metadata@tree:{}",
        root.join("in").display()
    )];
    let source = r#"
import * as nfs from "node:fs";
const ROOT = __ROOT__;
const CHECKED_FS_OK = __CHECKED_FS_OK__;
function assert(cond, msg) { if (!cond) throw new Error("assertion failed: " + msg); }
function throwsCode(fn, code, msg) {
  try { fn(); } catch (e) { assert(e.code === code, msg + " (got " + e.code + ")"); return; }
  throw new Error("expected throw: " + msg);
}
// A denied path surfaces the denial synchronously; it is never
// converted into zeroed missing-file stats and polling.
// Grant proof (all platforms): the in tree exact read queries as granted
// and the secret tree as denied, so the Windows fail-closed watchFile
// assertion below cannot pass vacuously for lack of a grant.
assert(Vael.permissions.querySync({ domain: "fs", verb: "read", target: "path:" + ROOT + "/in/a.txt" }).state === "granted", "watchFile: read granted for in tree");
assert(Vael.permissions.querySync({ domain: "fs", verb: "read", target: "path:" + ROOT + "/secret/b.txt" }).state === "denied", "watchFile: read denied for secret tree");
let calls = 0;
throwsCode(
  () => nfs.watchFile(ROOT + "/secret/b.txt", { interval: 25 }, () => { calls++; }),
  "ERR_ACCESS_DENIED",
  "watchFile denied path throws",
);
await new Promise((resolve) => setTimeout(resolve, 120));
assert(calls === 0, "watchFile denied path emitted no callbacks");
if (CHECKED_FS_OK) {
  // Revoking read mid-watch stops the watcher with an `error` event and
  // no further (zeroed) change callbacks.
  let changes = 0;
  let zeroStats = 0;
  const watcher = nfs.watchFile(ROOT + "/in/a.txt", { interval: 25 }, (curr) => {
    changes++;
    if (curr.size === 0 && curr.mtimeMs === 0) zeroStats++;
  });
  const errorPromise = new Promise((resolve) => watcher.on("error", resolve));
  Vael.permissions.revokeSync({ domain: "fs", verb: "read", target: "tree:" + ROOT + "/in" });
  assert(Vael.permissions.querySync({ domain: "fs", verb: "read", target: "tree:" + ROOT + "/in" }).state === "denied", "watchFile: read tree denied after revoke");
  assert(Vael.permissions.querySync({ domain: "fs", verb: "read", target: "path:" + ROOT + "/in/a.txt" }).state === "denied", "watchFile: read denied for in tree after revoke");
  const err = await Promise.race([
    errorPromise,
    new Promise((resolve) => setTimeout(() => resolve(null), 8000)),
  ]);
  assert(err && err.code === "ERR_ACCESS_DENIED", "watchFile poll denial surfaces as error event: " + (err && err.code));
  await new Promise((resolve) => setTimeout(resolve, 150));
  assert(changes === 0 && zeroStats === 0, "no zeroed stats after denial (changes=" + changes + ")");
  try { watcher.stop(); } catch {}
} else {
  // Windows checked mode fails closed at watch creation, even for an
  // in-tree path: the denial is synchronous and no callbacks fire.
  let winCalls = 0;
  throwsCode(
    () => nfs.watchFile(ROOT + "/in/a.txt", { interval: 25 }, () => { winCalls++; }),
    "ERR_ACCESS_DENIED",
    "watchFile windows fail-closed at creation",
  );
  await new Promise((resolve) => setTimeout(resolve, 120));
  assert(winCalls === 0, "watchFile windows fail-closed emitted no callbacks");
}
"#;
    let source = source
        .replace(
            "__ROOT__",
            &serde_json::to_string(root.to_str().expect("utf8 temp path")).expect("path json"),
        )
        .replace("__CHECKED_FS_OK__", checked_fs_ok());
    run_scoped(&source, &flags, &root);
}

#[cfg(all(unix, feature = "vael-fs", feature = "node-compat"))]
#[test]
fn root_stat_sync_and_async_in_checked_mode() {
    let dir = tempfile::tempdir().expect("temp dir");
    let flags = vec!["--allow-fs=read,list@path:/".to_owned()];
    run_scoped(
        r#"
        import * as vfs from "vael:fs";
        import * as nfs from "node:fs";
        import * as nfsp from "node:fs/promises";
        function assert(cond, msg) { if (!cond) throw new Error("assertion failed: " + msg); }
        assert(vfs.statSync("/").isDirectory === true, "vael root stat sync");
        assert(vfs.lstatSync("/").isDirectory === true, "vael root lstat sync");
        assert(nfs.statSync("/").isDirectory(), "node root stat sync");
        const asyncStat = await nfsp.stat("/");
        assert(asyncStat.isDirectory(), "node promises root stat async");
        const names = nfs.readdirSync("/");
        assert(Array.isArray(names), "node root readdir sync lists");
        const asyncNames = await nfsp.readdir("/");
        assert(Array.isArray(asyncNames), "node promises root readdir async lists");
        "#,
        &flags,
        &canonical_temp_root(&dir),
    );
}

// Windows checked filesystem operations fail closed until Phase 6
// handle-relative opens land, so the pinned mutation round-trip is
// Unix-only (like the symlink/root-stat tests above). Windows
// fail-closed behavior is asserted by the mixed tests and by
// `vaeljs-std`'s checked unit tests.
#[cfg(all(unix, feature = "vael-fs", feature = "node-compat"))]
#[test]
fn checked_mutations_pinned_round_trip() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = canonical_temp_root(&dir);
    std::fs::create_dir_all(root.join("in/tree")).unwrap();
    std::fs::create_dir_all(root.join("out")).unwrap();
    std::fs::write(root.join("in/tree/child.txt"), "child\n").unwrap();
    let flags = vec![
        format!(
            "--allow-fs=read,list,write,remove,metadata@tree:{}",
            root.join("in").display()
        ),
        format!(
            "--allow-fs=read,list,write,remove,metadata@tree:{}",
            root.join("out").display()
        ),
    ];
    let source = r#"
import * as vfs from "vael:fs";
import * as nfs from "node:fs";
const ROOT = __ROOT__;
function assert(cond, msg) { if (!cond) throw new Error("assertion failed: " + msg); }
vfs.writeTextFileSync(ROOT + "/out/new.txt", "data");
vfs.chmodSync(ROOT + "/out/new.txt", 0o600);
nfs.chmodSync(ROOT + "/out/new.txt", 0o644);
vfs.utimesSync(ROOT + "/out/new.txt", 1700000000, 1700000000);
nfs.utimesSync(ROOT + "/out/new.txt", 1700000000, 1700000000);
nfs.truncateSync(ROOT + "/out/new.txt", 2);
assert(nfs.readFileSync(ROOT + "/out/new.txt", "utf8") === "da", "truncate checked");
vfs.copyFileSync(ROOT + "/out/new.txt", ROOT + "/out/copy.txt");
nfs.copyFileSync(ROOT + "/out/new.txt", ROOT + "/out/copy2.txt");
vfs.writeFileAtomicSync(ROOT + "/out/atomic.txt", "atomic");
assert(nfs.readFileSync(ROOT + "/out/atomic.txt", "utf8") === "atomic", "atomic checked");
vfs.mkdirSync(ROOT + "/out/sub/deep", { recursive: true });
nfs.mkdirSync(ROOT + "/out/sub2", { recursive: true });
vfs.renameSync(ROOT + "/out/copy.txt", ROOT + "/out/renamed.txt");
assert(nfs.existsSync(ROOT + "/out/renamed.txt"), "vael rename checked");
vfs.cpSync(ROOT + "/in/tree", ROOT + "/out/tree-copy");
assert(nfs.existsSync(ROOT + "/out/tree-copy/child.txt"), "vael cp checked");
nfs.cpSync(ROOT + "/in/tree", ROOT + "/out/tree-node", { recursive: true });
assert(nfs.existsSync(ROOT + "/out/tree-node/child.txt"), "node cp checked");
vfs.rmSync(ROOT + "/out/tree-copy", { recursive: true });
assert(!nfs.existsSync(ROOT + "/out/tree-copy"), "vael recursive rm checked");
nfs.rmSync(ROOT + "/out/tree-node", { recursive: true });
assert(!nfs.existsSync(ROOT + "/out/tree-node"), "node recursive rm checked");
vfs.moveSync(ROOT + "/out/copy2.txt", ROOT + "/out/moved.txt");
assert(nfs.existsSync(ROOT + "/out/moved.txt"), "vael move checked");
"#;
    let source = source.replace(
        "__ROOT__",
        &serde_json::to_string(root.to_str().expect("utf8 temp path")).expect("path json"),
    );
    run_scoped(&source, &flags, &root);
}

#[cfg(all(feature = "vael-env", feature = "node-compat"))]
#[test]
fn numeric_open_modes_dir_read_channels_and_env_defineproperty() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = canonical_temp_root(&dir);
    std::fs::create_dir_all(root.join("in")).unwrap();
    std::fs::create_dir_all(root.join("readonly")).unwrap();
    std::fs::create_dir_all(root.join("writeonly")).unwrap();
    std::fs::create_dir_all(root.join("dirtree")).unwrap();
    std::fs::write(root.join("in/rw.txt"), "rw\n").unwrap();
    std::fs::write(root.join("readonly/ro.txt"), "ro\n").unwrap();
    std::fs::write(root.join("writeonly/wo.txt"), "wo\n").unwrap();
    std::fs::write(root.join("dirtree/a.txt"), "a\n").unwrap();
    std::fs::write(root.join("dirtree/b.txt"), "b\n").unwrap();
    // SAFETY: disjoint VAEL_PERM_* test key, set before runtime creation.
    unsafe { std::env::set_var("VAEL_PERM_DEFINE_OK", "before") };
    let flags = vec![
        "--allow-env=read,write,remove@key:VAEL_PERM_DEFINE_OK".to_owned(),
        format!(
            "--allow-fs=read,list,write,remove,metadata,link@tree:{}",
            root.join("in").display()
        ),
        format!(
            "--allow-fs=read,list@tree:{}",
            root.join("readonly").display()
        ),
        format!("--allow-fs=write@tree:{}", root.join("writeonly").display()),
        format!(
            "--allow-fs=read,list@tree:{}",
            root.join("dirtree").display()
        ),
    ];
    let source = r#"
import * as nfs from "node:fs";
import process from "node:process";
import { get as vaelGet } from "vael:os/env";
const ROOT = __ROOT__;
const CHECKED_FS_OK = __CHECKED_FS_OK__;
function assert(cond, msg) { if (!cond) throw new Error("assertion failed: " + msg); }
function throwsCode(fn, code, msg) {
  try { fn(); } catch (e) { assert(e.code === code, msg + " (got " + e.code + ")"); return; }
  throw new Error("expected throw: " + msg);
}
// --- Numeric access modes (O_ACCMODE is internal-only, not published) ---
const C = nfs.constants;
assert(C.O_RDONLY === 0 && C.O_WRONLY === 1 && C.O_RDWR === 2, "access-mode constants");
assert(C.O_ACCMODE === undefined, "O_ACCMODE not published (Node parity)");
function openClose(path, flags) { const fd = nfs.openSync(path, flags); nfs.closeSync(fd); }
// Non-vacuous grant proof (all platforms, before any Windows fail-closed
// branch): exact read/write queries reflect each tree's grant shape, so
// the fail-closed open assertions below cannot pass due to missing grants.
assert(Vael.permissions.querySync({ domain: "fs", verb: "read", target: "path:" + ROOT + "/readonly/ro.txt" }).state === "granted", "numeric modes: read granted for readonly tree");
assert(Vael.permissions.querySync({ domain: "fs", verb: "write", target: "path:" + ROOT + "/readonly/ro.txt" }).state === "denied", "numeric modes: write denied for readonly tree");
assert(Vael.permissions.querySync({ domain: "fs", verb: "write", target: "path:" + ROOT + "/writeonly/wo.txt" }).state === "granted", "numeric modes: write granted for writeonly tree");
assert(Vael.permissions.querySync({ domain: "fs", verb: "read", target: "path:" + ROOT + "/writeonly/wo.txt" }).state === "denied", "numeric modes: read denied for writeonly tree");
assert(Vael.permissions.querySync({ domain: "fs", verb: "read", target: "path:" + ROOT + "/in/rw.txt" }).state === "granted", "numeric modes: read granted for in tree");
assert(Vael.permissions.querySync({ domain: "fs", verb: "write", target: "path:" + ROOT + "/in/rw.txt" }).state === "granted", "numeric modes: write granted for in tree");
if (CHECKED_FS_OK) {
  openClose(ROOT + "/readonly/ro.txt", C.O_RDONLY);
  throwsCode(() => nfs.openSync(ROOT + "/readonly/ro.txt", C.O_WRONLY), "ERR_ACCESS_DENIED", "O_WRONLY needs write");
  throwsCode(() => nfs.openSync(ROOT + "/readonly/ro.txt", C.O_RDWR), "ERR_ACCESS_DENIED", "O_RDWR needs write");
  openClose(ROOT + "/writeonly/wo.txt", C.O_WRONLY);
  throwsCode(() => nfs.openSync(ROOT + "/writeonly/wo.txt", C.O_RDONLY), "ERR_ACCESS_DENIED", "O_RDONLY needs read");
  throwsCode(() => nfs.openSync(ROOT + "/writeonly/wo.txt", C.O_RDWR), "ERR_ACCESS_DENIED", "O_RDWR needs read");
  openClose(ROOT + "/in/rw.txt", C.O_RDONLY);
  openClose(ROOT + "/in/rw.txt", C.O_WRONLY);
  openClose(ROOT + "/in/rw.txt", C.O_RDWR);
} else {
  // Windows checked mode fails closed for every access mode.
  throwsCode(() => nfs.openSync(ROOT + "/readonly/ro.txt", C.O_RDONLY), "ERR_ACCESS_DENIED", "O_RDONLY windows fail-closed");
  throwsCode(() => nfs.openSync(ROOT + "/readonly/ro.txt", C.O_WRONLY), "ERR_ACCESS_DENIED", "O_WRONLY windows fail-closed");
  throwsCode(() => nfs.openSync(ROOT + "/readonly/ro.txt", C.O_RDWR), "ERR_ACCESS_DENIED", "O_RDWR windows fail-closed");
  throwsCode(() => nfs.openSync(ROOT + "/writeonly/wo.txt", C.O_WRONLY), "ERR_ACCESS_DENIED", "writeonly windows fail-closed");
  throwsCode(() => nfs.openSync(ROOT + "/in/rw.txt", C.O_RDWR), "ERR_ACCESS_DENIED", "O_RDWR windows fail-closed");
}
// --- Dir.read error channels after revocation --------------------------------
// Grant proof before the Windows fail-closed opendir branch.
assert(Vael.permissions.querySync({ domain: "fs", verb: "read", target: "path:" + ROOT + "/dirtree/a.txt" }).state === "granted", "dirtree: read granted before opendir");
assert(Vael.permissions.querySync({ domain: "fs", verb: "list", target: "path:" + ROOT + "/dirtree" }).state === "granted", "dirtree: list granted before opendir");
if (CHECKED_FS_OK) {
  const dir = nfs.opendirSync(ROOT + "/dirtree");
  const first = dir.readSync();
  assert(first && typeof first.name === "string", "dir readSync before revoke");
  Vael.permissions.revokeSync({ domain: "fs", verb: "read", target: "tree:" + ROOT + "/dirtree" });
  assert(Vael.permissions.querySync({ domain: "fs", verb: "read", target: "path:" + ROOT + "/dirtree/a.txt" }).state === "denied", "dirtree: read denied for dirtree file after revoke");
  throwsCode(() => dir.readSync(), "ERR_ACCESS_DENIED", "readSync throws after revoke");
  let cbCalled = false;
  let cbErr = null;
  let cbSyncThrew = false;
  try {
    dir.read((err) => { cbCalled = true; cbErr = err; });
  } catch (e) { cbSyncThrew = true; }
  assert(cbSyncThrew === false, "Dir.read(callback) must not throw synchronously");
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert(cbCalled && cbErr && cbErr.code === "ERR_ACCESS_DENIED", "Dir.read(callback) delivers cb(err): " + (cbErr && cbErr.code));
  let promiseSyncThrew = false;
  let pending = null;
  try { pending = dir.read(); } catch (e) { promiseSyncThrew = true; }
  assert(promiseSyncThrew === false && pending && typeof pending.then === "function", "Dir.read() returns a promise, never throws sync");
  let rejected = null;
  try { await pending; } catch (e) { rejected = e; }
  assert(rejected && rejected.code === "ERR_ACCESS_DENIED", "Dir.read() promise rejects: " + (rejected && rejected.code));
} else {
  throwsCode(() => nfs.opendirSync(ROOT + "/dirtree"), "ERR_ACCESS_DENIED", "opendirSync windows fail-closed");
}
// --- process.env defineProperty pre-validation -------------------------------
function defineBad(descriptor, msg) {
  let threw = null;
  try { Object.defineProperty(process.env, "VAEL_PERM_DEFINE_OK", descriptor); } catch (e) { threw = e; }
  assert(threw && threw.name === "TypeError", msg + " throws TypeError (got " + (threw && threw.name) + ")");
  assert(process.env.VAEL_PERM_DEFINE_OK === "before" && vaelGet("VAEL_PERM_DEFINE_OK") === "before", msg + " leaves env unchanged");
}
defineBad({ value: "x", configurable: false, enumerable: true, writable: true }, "configurable:false");
defineBad({ value: "x", configurable: true, enumerable: false, writable: true }, "enumerable:false");
defineBad({ value: "x", configurable: true, enumerable: true, writable: false }, "writable:false");
defineBad({ get() { return "x"; }, configurable: true, enumerable: true }, "accessor get");
defineBad({ set(v) {}, configurable: true, enumerable: true }, "accessor set");
Object.defineProperty(process.env, "VAEL_PERM_DEFINE_OK", { value: "after", configurable: true, enumerable: true, writable: true });
assert(vaelGet("VAEL_PERM_DEFINE_OK") === "after", "valid defineProperty applies (got " + vaelGet("VAEL_PERM_DEFINE_OK") + ")");
delete process.env.VAEL_PERM_DEFINE_OK;
assert(vaelGet("VAEL_PERM_DEFINE_OK") === undefined, "env key deleted");
"#;
    let source = source
        .replace(
            "__ROOT__",
            &serde_json::to_string(root.to_str().expect("utf8 temp path")).expect("path json"),
        )
        .replace("__CHECKED_FS_OK__", checked_fs_ok());
    run_scoped(&source, &flags, &root);
    // SAFETY: same disjoint test key; remove the guest-written value.
    unsafe { std::env::remove_var("VAEL_PERM_DEFINE_OK") };
}

#[cfg(feature = "node-compat")]
#[test]
fn array_iterator_poison_before_lazy_node_fs_import_still_enforces_gates() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = canonical_temp_root(&dir);
    std::fs::create_dir_all(root.join("in")).unwrap();
    std::fs::create_dir_all(root.join("secret")).unwrap();
    std::fs::write(root.join("in/a.txt"), "hello\n").unwrap();
    std::fs::write(root.join("secret/b.txt"), "top\n").unwrap();
    let flags = vec![format!(
        "--allow-fs=read,list,metadata@tree:{}",
        root.join("in").display()
    )];
    let source = r#"
// Poison the array iterator before the first (lazy) load of node:fs:
// the fs factory must not consult it while copying the host bag or
// installing the permission/open/fd gates.
let iteratorCalled = false;
Array.prototype[Symbol.iterator] = () => { iteratorCalled = true; return { next: () => ({ done: true }) }; };
const nfs = await import("node:fs");
const ROOT = __ROOT__;
const CHECKED_FS_OK = __CHECKED_FS_OK__;
function assert(cond, msg) { if (!cond) throw new Error("assertion failed: " + msg); }
function throwsCode(fn, code, msg) {
  try { fn(); } catch (e) { assert(e.code === code, msg + " (got " + e.code + ")"); return; }
  throw new Error("expected throw: " + msg);
}
assert(!iteratorCalled, "lazy node:fs factory never consults Array.prototype[Symbol.iterator]");
assert(typeof nfs.readFileSync === "function", "node:fs initializes under poisoned iterator");
assert(typeof nfs.openSync === "function" && typeof nfs.fstatSync === "function", "node:fs open/fstat present under poisoned iterator");
assert(Vael.permissions.querySync({ domain: "fs", verb: "read", target: "path:" + ROOT + "/in/a.txt" }).state === "granted", "poison: read granted for in tree");
assert(Vael.permissions.querySync({ domain: "fs", verb: "read", target: "path:" + ROOT + "/secret/b.txt" }).state === "denied", "poison: read denied for secret tree");
// Single-path, open, and metadata gates all survive the poison.
throwsCode(() => nfs.readFileSync(ROOT + "/secret/b.txt", "utf8"), "ERR_ACCESS_DENIED", "poison: readFileSync denied");
throwsCode(() => nfs.statSync(ROOT + "/secret/b.txt"), "ERR_ACCESS_DENIED", "poison: statSync denied");
throwsCode(() => nfs.openSync(ROOT + "/secret/b.txt", "r"), "ERR_ACCESS_DENIED", "poison: openSync denied");
if (CHECKED_FS_OK) {
  assert(nfs.readFileSync(ROOT + "/in/a.txt", "utf8") === "hello\n", "poison: allowed read succeeds");
  const fd = nfs.openSync(ROOT + "/in/a.txt", "r");
  assert(nfs.fstatSync(fd).size === 6, "poison: fd fstat before revoke");
  Vael.permissions.revokeSync({ domain: "fs", verb: "read", target: "tree:" + ROOT + "/in" });
  throwsCode(() => nfs.fstatSync(fd), "ERR_ACCESS_DENIED", "poison: fd gate denied after revoke");
  nfs.closeSync(fd);
} else {
  throwsCode(() => nfs.readFileSync(ROOT + "/in/a.txt", "utf8"), "ERR_ACCESS_DENIED", "poison: windows fail-closed read");
}
"#;
    let source = source
        .replace(
            "__ROOT__",
            &serde_json::to_string(root.to_str().expect("utf8 temp path")).expect("path json"),
        )
        .replace("__CHECKED_FS_OK__", checked_fs_ok());
    run_scoped(&source, &flags, &root);
    assert_eq!(
        std::fs::read_to_string(root.join("secret/b.txt")).unwrap(),
        "top\n"
    );
}
