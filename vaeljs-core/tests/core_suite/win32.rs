//! Integration tests for all 8 `vael:win32/*` modules on V8 (`vaeljs-core`).

#![cfg(feature = "vael-win32")]

use std::fs;

use vaeljs_core::Runtime;

fn run_ts(source: &str) {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.ts");
    fs::write(&file, source).expect("write source");
    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&file).expect("run win32 test");
}

#[test]
fn win32_modules_surface_and_cross_platform_contracts() {
    run_ts(
        r#"
import * as cred from "vael:win32/cred";
import * as registry from "vael:win32/registry";
import * as env from "vael:win32/env";
import * as pe from "vael:win32/pe";
import * as accounts from "vael:win32/accounts";
import * as shortcut from "vael:win32/shortcut";
import * as service from "vael:win32/service";
import * as scheduler from "vael:win32/scheduler";

const specs = [
  ["vael:win32/cred", cred],
  ["vael:win32/registry", registry],
  ["vael:win32/env", env],
  ["vael:win32/pe", pe],
  ["vael:win32/accounts", accounts],
  ["vael:win32/shortcut", shortcut],
  ["vael:win32/service", service],
  ["vael:win32/scheduler", scheduler],
] as const;

for (const [spec, ns] of specs) {
  const reg = Vael.getBuiltInModule(spec);
  if (!reg || Object.getPrototypeOf(reg) !== null || !Object.isFrozen(reg)) {
    throw new Error(`${spec} must be frozen null-prototype`);
  }
  if (ns === reg) {
    throw new Error(`${spec} namespace must be distinct from registry object`);
  }
  const alias = await import(spec.replace("vael:", "VAEL:"));
  if (alias !== ns) {
    throw new Error(`${spec} case-insensitive scheme must alias`);
  }
  if (typeof ns.isAvailable() !== "boolean") {
    throw new Error(`${spec}.isAvailable() must return boolean`);
  }
}

// Pure helpers on all OSes:
const parsed = registry.parseRegistryPath("HKEY_LOCAL_MACHINE\\Software\\Vael\\Test");
if (parsed.root !== "HKLM" || parsed.subkey !== "Software\\Vael\\Test") {
  throw new Error("parseRegistryPath failed");
}

const xml = scheduler.buildTaskXml({
  name: "\\Vael\\Unit",
  command: "C:\\Tools\\vjs.exe",
  trigger: { kind: "at-startup" },
});
const taskInfo = scheduler.parseTaskXml("\\Vael\\Unit", xml);
if (taskInfo.name !== "\\Vael\\Unit" || taskInfo.command !== "C:\\Tools\\vjs.exe") {
  throw new Error("scheduler XML roundtrip failed");
}

// Proxy & Function rejection on options:
const proxy = new Proxy({}, {});
const fnOpt = () => {};
let rejectedProxy = 0;
for (const bad of [proxy, fnOpt]) {
  try {
    cred.getSecretSync(bad as any);
  } catch (e) {
    if (e instanceof TypeError) rejectedProxy += 1;
  }
  try {
    await pe.verifySignature("C:\\Windows\\notepad.exe", bad as any);
  } catch (e) {
    if (e instanceof TypeError) rejectedProxy += 1;
  }
}
if (rejectedProxy !== 4) {
  throw new Error(`expected 4 TypeErrors for Proxy/Function, got ${rejectedProxy}`);
}

if (!cred.isAvailable()) {
  const assertUnsupportedSync = (fn: () => unknown, label: string) => {
    try {
      fn();
      throw new Error(`${label} did not throw`);
    } catch (e: any) {
      if (!e || e.code !== "VAEL_UNSUPPORTED_PLATFORM") {
        throw new Error(`${label} wrong code: ${e?.code}`);
      }
      const desc = Object.getOwnPropertyDescriptor(e, "code");
      if (!desc || desc.enumerable !== true) {
        throw new Error(`${label} .code must be enumerable`);
      }
    }
  };
  const assertUnsupportedAsync = async (p: Promise<unknown>, label: string) => {
    try {
      await p;
      throw new Error(`${label} did not reject`);
    } catch (e: any) {
      if (!e || e.code !== "VAEL_UNSUPPORTED_PLATFORM") {
        throw new Error(`${label} wrong async code: ${e?.code}`);
      }
      const desc = Object.getOwnPropertyDescriptor(e, "code");
      if (!desc || desc.enumerable !== true) {
        throw new Error(`${label} async .code must be enumerable`);
      }
    }
  };

  assertUnsupportedSync(() => cred.getSecretSync({ targetName: "vael/test" }), "credSync");
  await assertUnsupportedAsync(cred.getSecret({ targetName: "vael/test" }), "credAsync");
  assertUnsupportedSync(() => registry.openKeySync("HKCU", "Environment"), "regOpenSync");
  await assertUnsupportedAsync(registry.openKey("HKCU", "Environment"), "regOpenAsync");
  assertUnsupportedSync(() => env.getSync("user", "Path"), "envSync");
  await assertUnsupportedAsync(env.broadcastChange(100), "envBroadcast");
  assertUnsupportedSync(() => pe.verifySignatureSync("sample.exe"), "peVerifySync");
  await assertUnsupportedAsync(pe.verifySignature("sample.exe"), "peVerify");
  assertUnsupportedSync(() => accounts.listUsersSync(), "acctSync");
  await assertUnsupportedAsync(accounts.listUsers(), "acctAsync");
  assertUnsupportedSync(() => shortcut.readSync("a.lnk"), "shortcutSync");
  await assertUnsupportedAsync(shortcut.read("a.lnk"), "shortcutAsync");
  assertUnsupportedSync(() => service.listSync(), "svcSync");
  await assertUnsupportedAsync(service.list(), "svcAsync");
  assertUnsupportedSync(() => scheduler.listSync(), "schedSync");
  await assertUnsupportedAsync(scheduler.list(), "schedAsync");
}
"#,
    );
}
