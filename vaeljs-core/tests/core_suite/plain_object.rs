//! Post-validation plain-object probe regressions (R10, item 9):
//! the structured-clone brand probe runs only AFTER own-key
//! allowlist + accessor rejection, and a plain top-level object
//! holding a valid non-cloneable field is accepted as plain.

#![cfg(all(
    feature = "vael-linux",
    feature = "vael-freebsd",
    feature = "vael-win32",
    feature = "vael-win32-pe"
))]

use std::fs;

use vaeljs_core::Runtime;

fn run_js(source: &str) {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.js");
    fs::write(&file, source).expect("write source");
    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&file).expect("module assertions");
}

#[test]
fn plain_object_post_validate_probe_semantics() {
    run_js(
        r#"
import * as linuxLibsecret from "vael:linux/libsecret";
import * as win32Cred from "vael:win32/cred";
import * as win32Pe from "vael:win32/pe";
import * as freebsdRc from "vael:freebsd/rc";
import * as darwinPlist from "vael:darwin/plist";

function expectPlainRejection(fn, label) {
  let err;
  try {
    fn();
  } catch (e) {
    err = e;
  }
  if (!(err instanceof Error)) throw new Error(`${label}: expected rejection`);
  if (!(err instanceof TypeError || /plain object/i.test(err.message ?? ""))) {
    throw new Error(`${label}: expected plain-object TypeError, got ${err.code} (${err.message})`);
  }
}

// Null-prototype string iterators are REJECTED (post-validate
// serializer probe), both empty and carrying an allowed field.
for (const withTimeout of [false, true]) {
  const iter = Object.setPrototypeOf("abc"[Symbol.iterator](), null);
  if (withTimeout) iter.timeoutMs = 1;
  expectPlainRejection(
    () => linuxLibsecret.getSecretSync("svc", "acct", iter),
    `string-iterator timeoutMs=${withTimeout} (linux)`,
  );
  expectPlainRejection(
    () => win32Cred.getSecretSync(iter),
    `string-iterator timeoutMs=${withTimeout} (win32)`,
  );
  expectPlainRejection(
    () => win32Pe.verifySignatureSync("C:\\nope.exe", iter),
    `string-iterator timeoutMs=${withTimeout} (win32-pe)`,
  );
}

// A getter is rejected BEFORE it runs (accessor rejection precedes
// the serializer probe): ran must stay 0.
let ran = 0;
const getterOpts = {};
Object.defineProperty(getterOpts, "timeoutMs", {
  enumerable: true,
  get() {
    ran += 1;
    return 1;
  },
});
expectPlainRejection(
  () => linuxLibsecret.getSecretSync("svc", "acct", getterOpts),
  "getter options (linux)",
);
if (ran !== 0) throw new Error(`getter ran ${ran} time(s) during validation`);

// A plain object with a valid non-cloneable field (AbortSignal)
// is ACCEPTED as plain (write_header emitted the BeginJSObject
// tag before the nested rejection): use an API that actually
// PARSES `options.signal` — freebsd/rc `start` (async + sync) —
// NOT `isActive`, which takes no options at all. Failure must be
// command/platform-class only, never "options must be a plain
// object".
for (const opts of [
  { signal: new AbortController().signal },
  { timeoutMs: 10, signal: new AbortController().signal },
]) {
  let err;
  try {
    await freebsdRc.start("sshd", opts);
  } catch (e) {
    err = e;
  }
  if (
    err instanceof TypeError &&
    (/plain object/i.test(err.message ?? "") ||
      (err.message ?? "").includes("options must be a plain object"))
  ) {
    throw new Error(`signal options wrongly plain-rejected: ${err.message}`);
  }
  let syncErr;
  try {
    freebsdRc.startSync("sshd", opts);
  } catch (e) {
    syncErr = e;
  }
  if (
    syncErr instanceof TypeError &&
    (/plain object/i.test(syncErr.message ?? "") ||
      (syncErr.message ?? "").includes("options must be a plain object"))
  ) {
    throw new Error(`sync signal options wrongly plain-rejected: ${syncErr.message}`);
  }
}

// Plist array with a named enumerable getter beyond the indices
// must be REJECTED and the getter must never run.
{
  let ran = 0;
  const a = [1];
  Object.defineProperty(a, "evil", {
    enumerable: true,
    get() {
      ran += 1;
      return 1;
    },
  });
  let err;
  try {
    darwinPlist.stringifyXml(a);
  } catch (e) {
    err = e;
  }
  if (!(err instanceof Error)) throw new Error("plist array evil getter: expected rejection");
  if (ran !== 0) throw new Error(`plist array evil getter ran ${ran} time(s)`);
}
"#,
    );
}
