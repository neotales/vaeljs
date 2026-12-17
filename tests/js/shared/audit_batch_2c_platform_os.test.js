// Batch 2C platform-OS audit regression tests (LINUX-01..19,
// DARWIN-01..22, FREEBSD-01..16, WIN32-01..22 portable subset).
// Runs identically on `vjs` and `vjs-lite`; live-host assertions are
// guarded by isAvailable()/host checks.
import test from "vael:test";
import assert from "vael:assert";

import { LINUX } from "vael:os";
import * as linuxKeyring from "vael:linux/keyring";
import * as linuxLibsecret from "vael:linux/libsecret";
import * as linuxMounts from "vael:linux/mounts";
import * as linuxSystemd from "vael:linux/systemd";
import * as darwinKeychain from "vael:darwin/keychain";
import * as darwinPlist from "vael:darwin/plist";
import * as darwinLaunchd from "vael:darwin/launchd";
import * as freebsdJails from "vael:freebsd/jails";
import * as freebsdRc from "vael:freebsd/rc";
import * as win32Cred from "vael:win32/cred";
import * as win32Pe from "vael:win32/pe";
import * as win32Scheduler from "vael:win32/scheduler";

function assertThrowsCode(fn, expectedCodes) {
  let err;
  try {
    fn();
  } catch (e) {
    err = e;
  }
  assert.ok(err instanceof Error, `expected throw, got ${String(err)}`);
  const code = err.code;
  assert.ok(
    expectedCodes.includes(code),
    `expected code one of ${expectedCodes.join(",")}, got ${String(code)} (${err.message})`,
  );
  return err;
}

async function assertRejectsCode(fn, expectedCodes) {
  let err;
  try {
    await fn();
  } catch (e) {
    err = e;
  }
  assert.ok(err instanceof Error, `expected rejection, got ${String(err)}`);
  const code = err.code;
  assert.ok(
    expectedCodes.includes(code),
    `expected code one of ${expectedCodes.join(",")}, got ${String(code)} (${err.message})`,
  );
  return err;
}

function assertNotCode(err, unexpected) {
  assert.ok(err instanceof Error, `expected Error, got ${String(err)}`);
  assert.strictEquals(err.code === unexpected, false, `did not expect code ${unexpected}`);
}

function bplistWithIntObject(marker, payload) {
  const obj = new Uint8Array([marker, ...payload]);
  const offsetTableOffset = 8 + obj.length;
  const bytes = new Uint8Array(offsetTableOffset + 1 + 32);
  bytes.set(new TextEncoder().encode("bplist00"), 0);
  bytes.set(obj, 8);
  bytes[offsetTableOffset] = 8;
  const trailer = bytes.subarray(bytes.length - 32);
  trailer[6] = 1; // offset int size
  trailer[7] = 1; // object ref size
  const dv = new DataView(trailer.buffer, trailer.byteOffset, 32);
  dv.setBigUint64(8, 1n);
  dv.setBigUint64(16, 0n);
  dv.setBigUint64(24, BigInt(offsetTableOffset));
  return bytes;
}

test("LINUX-01/04/05: keyring user scope round-trips and caps apply", async () => {
  if (!LINUX || !linuxKeyring.isAvailable()) return;
  const suffix = `${Date.now()}-${Math.floor(Math.random() * 1e9)}`;
  const svc = `vael-batch2c-${suffix}`;
  // User scope: save/get/remove/timeout must all succeed (was write-only).
  try {
    await linuxKeyring.saveSecret("user", svc, "acct", "user-secret");
    assert.strictEquals(await linuxKeyring.getSecretString("user", svc, "acct"), "user-secret");
    await linuxKeyring.setKeyTimeout("user", svc, "acct", 0);
    assert.strictEquals(await linuxKeyring.removeSecret("user", svc, "acct"), true);
    assert.strictEquals(await linuxKeyring.getSecretString("user", svc, "acct"), null);
  } catch (err) {
    // A host without a session keyring cannot create user keys via the
    // session route; that must surface as UNAVAILABLE, not data loss.
    assert.ok(
      ["VAEL_LINUX_UNAVAILABLE", "VAEL_LINUX_PERMISSION_DENIED"].includes(err.code),
      `user-scope failure must be availability-class, got ${err.code}`,
    );
  }
  // Process scope round-trips: the kernel process keyring is
  // materialized per-thread-credentials, so async process-scope ops
  // execute synchronously on the isolate thread and share the exact
  // same credentials/keyring as the Sync variants. The full async
  // save -> get -> timeout -> remove round-trip must work, as must
  // mixed sync/async round-trips in both directions.
  linuxKeyring.saveSecretSync("process", svc, "acct", "proc-secret");
  assert.strictEquals(linuxKeyring.getSecretStringSync("process", svc, "acct"), "proc-secret");
  assert.strictEquals(await linuxKeyring.getSecretString("process", svc, "acct"), "proc-secret");
  assert.strictEquals(linuxKeyring.removeSecretSync("process", svc, "acct"), true);

  await linuxKeyring.saveSecret("process", svc, "acct", "proc-async");
  assert.strictEquals(await linuxKeyring.getSecretString("process", svc, "acct"), "proc-async");
  assert.strictEquals(linuxKeyring.getSecretStringSync("process", svc, "acct"), "proc-async");
  await linuxKeyring.setKeyTimeout("process", svc, "acct", 0);
  assert.strictEquals(await linuxKeyring.removeSecret("process", svc, "acct"), true);
  assert.strictEquals(await linuxKeyring.getSecretString("process", svc, "acct"), null);

  linuxKeyring.saveSecretSync("process", svc, "acct", "proc-mixed");
  assert.strictEquals(await linuxKeyring.getSecretString("process", svc, "acct"), "proc-mixed");
  assert.strictEquals(await linuxKeyring.removeSecret("process", svc, "acct"), true);
  // LINUX-04: kernel "user" key cap is 32 767 bytes; empty payload rejected.
  await assertRejectsCode(
    () => linuxKeyring.saveSecret("process", svc, "big", new Uint8Array(40_000)),
    ["VAEL_LINUX_LIMIT_EXCEEDED"],
  );
  assertThrowsCode(
    () => linuxKeyring.saveSecretSync("process", svc, "empty", ""),
    ["VAEL_LINUX_INVALID_INPUT"],
  );
});

test("LINUX-02/10/17: libsecret probe, deadline, label and lookup options", async () => {
  assert.strictEquals(typeof linuxLibsecret.probe, "function");
  assert.strictEquals(typeof linuxLibsecret.isAvailableAsync, "function");
  assert.strictEquals(typeof linuxLibsecret.probe(), "boolean");
  assert.strictEquals(typeof (await linuxLibsecret.isAvailableAsync()), "boolean");
  if (!LINUX || !linuxLibsecret.isAvailable()) return;
  const suffix = `${Date.now()}-${Math.floor(Math.random() * 1e9)}`;
  const svc = `vael-batch2c-${suffix}`;
  // Empty label is a valid display string (LINUX-17); any failure here
  // must be availability-class (e.g. no writable collection), never
  // INVALID_INPUT for the empty label.
  try {
    await linuxLibsecret.saveSecret(svc, "acct", "v", { label: "" });
  } catch (err) {
    assertNotCode(err, "VAEL_LINUX_INVALID_INPUT");
  }
  // Lookup options are accepted symmetrically (collection/timeoutMs).
  try {
    await linuxLibsecret.getSecret(svc, "acct", { collection: "login", timeoutMs: 5000 });
  } catch (err) {
    assertNotCode(err, undefined);
    assert.ok(err instanceof Error);
    assert.strictEquals(err.message.includes("unknown property"), false);
  }
  try {
    await linuxLibsecret.removeSecret(svc, "acct", { timeoutMs: 5000 });
  } catch (err) {
    assert.ok(err instanceof Error);
    assert.strictEquals(err.message.includes("unknown property"), false);
  }
});

test("LINUX-07/16/18: systemd unit escapes, notify guard, mounts NUL", () => {
  if (!LINUX) return;
  // Escaped unit names produced by systemd-escape are valid input and
  // must not be rejected as INVALID_INPUT (host may lack systemd, so
  // any other outcome is acceptable).
  try {
    linuxSystemd.isActiveSync("system", "mnt-my\\x20disk.mount");
  } catch (err) {
    assertNotCode(err, "VAEL_LINUX_INVALID_INPUT");
  }
  // LINUX-18: notify() rejects non KEY=VALUE / injection lines;
  // notifyRaw is the explicit escape hatch.
  assertThrowsCode(() => linuxSystemd.notifySync("STATUS=a\nREADY=1"), [
    "VAEL_LINUX_INVALID_INPUT",
  ]);
  assertThrowsCode(() => linuxSystemd.notifySync("not a kv line"), [
    "VAEL_LINUX_INVALID_INPUT",
  ]);
  assert.strictEquals(typeof linuxSystemd.notifyRawSync("READY=1"), "boolean");
  // LINUX-16: NUL in findMount path is INVALID_INPUT, not SYSTEM.
  assertThrowsCode(() => linuxMounts.findMountSync("/tmp/a\u0000b"), [
    "VAEL_LINUX_INVALID_INPUT",
  ]);
});

test("LINUX-09: parseMountinfo accepts >2 MiB and <=8 MiB on both runtimes", () => {
  const line = `1 0 8:1 / / rw,relatime - ext4 /dev/sda1 rw,${"x".repeat(180)}\n`;
  const text = line.repeat(11_000);
  assert.ok(text.length > 2 * 1024 * 1024 && text.length < 8 * 1024 * 1024);
  const entries = linuxMounts.parseMountinfo(text);
  assert.strictEquals(entries.length, 11_000);
  assertThrowsCode(() => linuxMounts.parseMountinfo(" ".repeat(9 * 1024 * 1024)), [
    "VAEL_LINUX_LIMIT_EXCEEDED",
  ]);
});

test("DARWIN-04/05/06/07/16/17/21: plist codec correctness subset", () => {
  // Narrow bplist integers are UNSIGNED per Apple's CFBinaryPList
  // spec; negatives are always 8-byte signed (0x13) on encode.
  assert.strictEquals(darwinPlist.parseBinary(bplistWithIntObject(0x10, [0xff])), 255);
  assert.strictEquals(darwinPlist.parseBinary(bplistWithIntObject(0x10, [0x80])), 128);
  assert.strictEquals(darwinPlist.parseBinary(bplistWithIntObject(0x11, [0xff, 0x7f])), 65407);
  for (const v of [-1, -128, -32768, 0, 127, 128, 255, 32768, 65535, 2147483648, 4294967295]) {
    assert.strictEquals(darwinPlist.parseBinary(darwinPlist.encodeBinary(v)), v);
  }
  // Non-finite reals rejected by parsers and serializers.
  assertThrowsCode(
    () => darwinPlist.parseXml('<plist version="1.0"><real>NaN</real></plist>'),
    ["VAEL_DARWIN_INVALID_FORMAT"],
  );
  assertThrowsCode(
    () => darwinPlist.parseXml('<plist version="1.0"><real>inf</real></plist>'),
    ["VAEL_DARWIN_INVALID_FORMAT"],
  );
  assertThrowsCode(() => darwinPlist.stringifyXml(Number.NaN), ["VAEL_DARWIN_INVALID_FORMAT"]);
  assertThrowsCode(() => darwinPlist.encodeBinary(Number.POSITIVE_INFINITY), [
    "VAEL_DARWIN_INVALID_FORMAT",
  ]);
  // Calendar validation + fractional seconds.
  assertThrowsCode(
    () => darwinPlist.parseXml('<plist version="1.0"><date>2025-02-31T00:00:00Z</date></plist>'),
    ["VAEL_DARWIN_INVALID_FORMAT"],
  );
  const frac = darwinPlist.parseXml(
    '<plist version="1.0"><date>2025-01-01T00:00:00.5Z</date></plist>',
  );
  assert.ok(frac instanceof Date);
  assert.strictEquals(frac.getUTCMilliseconds(), 500);
  // XML-1.0 forbidden controls are rejected in character references
  // at parse time and cannot be serialized either.
  assertThrowsCode(
    () => darwinPlist.parseXml('<plist version="1.0"><string>a&#1;b</string></plist>'),
    ["VAEL_DARWIN_INVALID_FORMAT"],
  );
  assertThrowsCode(() => darwinPlist.stringifyXml("a\u0001b"), ["VAEL_DARWIN_INVALID_FORMAT"]);
  // Fractional seconds survive XML serialization.
  const fracXml = darwinPlist.stringifyXml(new Date("2026-01-02T03:04:05.125Z"));
  assert.ok(fracXml.includes("2026-01-02T03:04:05.125Z"), fracXml);
  // Trailing content and raw '<' rejected.
  assertThrowsCode(
    () => darwinPlist.parseXml('<plist version="1.0"><string>x</string></plist><junk/>'),
    ["VAEL_DARWIN_INVALID_FORMAT"],
  );
  assertThrowsCode(
    () => darwinPlist.parseXml('<plist version="1.0"><string>a<b</string></plist>'),
    ["VAEL_DARWIN_INVALID_FORMAT"],
  );
  // Genuine depth 64: 63 nested arrays + leaf parses; 64 + leaf exceeds.
  const nest = (n) =>
    `<plist version="1.0">${"<array>".repeat(n)}<string>x</string>${"</array>".repeat(n)}</plist>`;
  darwinPlist.parseXml(nest(63));
  assertThrowsCode(() => darwinPlist.parseXml(nest(64)), ["VAEL_DARWIN_LIMIT_EXCEEDED"]);
  // Safe-integer boundary.
  assert.strictEquals(
    darwinPlist.parseXml('<plist version="1.0"><integer>9007199254740991</integer></plist>'),
    9007199254740991,
  );
  assertThrowsCode(
    () => darwinPlist.parseXml('<plist version="1.0"><integer>9007199254740993</integer></plist>'),
    ["VAEL_DARWIN_INVALID_FORMAT"],
  );
});

test("DARWIN-01: cumulative plist byte budget bounds JS->plist amplification", () => {
  const shared = "x".repeat(100 * 1024);
  const bomb = new Array(300).fill(shared);
  assertThrowsCode(() => darwinPlist.stringifyXml(bomb), ["VAEL_DARWIN_LIMIT_EXCEEDED"]);
  assertThrowsCode(() => darwinPlist.encodeBinary(bomb), ["VAEL_DARWIN_LIMIT_EXCEEDED"]);
});

test("DARWIN-09/10/13/14/18: keychain and launchd binding behavior", async () => {
  // Oversize save secret uses the Darwin code on both runtimes.
  const oversize = "x".repeat(1024 * 1024 + 1);
  assertThrowsCode(() => darwinKeychain.saveSecretSync("svc", "acct", oversize), [
    "VAEL_DARWIN_LIMIT_EXCEEDED",
  ]);
  await assertRejectsCode(() => darwinKeychain.saveSecret("svc", "acct", oversize), [
    "VAEL_DARWIN_LIMIT_EXCEEDED",
  ]);
  // label on lookup is rejected, not silently ignored (DARWIN-10).
  assertThrowsCode(() => darwinKeychain.getSecretSync("svc", "acct", { label: "Prod" }), [
    "VAEL_DARWIN_INVALID_INPUT",
  ]);
  // Malformed and overlong domains share one code (DARWIN-13/14).
  assertThrowsCode(() => darwinLaunchd.listSync("bogus"), ["VAEL_DARWIN_INVALID_INPUT"]);
  assertThrowsCode(() => darwinLaunchd.listSync("x".repeat(65)), [
    "VAEL_DARWIN_INVALID_INPUT",
  ]);
  // Only top-level launchctl print properties are collected (DARWIN-18).
  const fixture = [
    "gui/501/com.example = {",
    "\tstate = running",
    "\tpath = /top.plist",
    "\tenvironment = {",
    "\t\tpath = /nested",
    "\t\tstate = bogus",
    "\t}",
    "}",
    "",
  ].join("\n");
  const status = darwinLaunchd.parseLaunchctlPrint("com.example", fixture);
  assert.strictEquals(status.state, "running");
  assert.strictEquals(status.properties.path, "/top.plist");
  assert.strictEquals(status.properties.environment, undefined);
});

test("FREEBSD-03/06/08/11: jails parser parity, exitCode, nested raw", () => {
  // Empty root object is an empty jail list.
  assert.strictEquals(freebsdJails.parseJlsJson("{}").length, 0);
  // Object-form addresses are extracted; nested raw is compact JSON.
  const parsed = freebsdJails.parseJlsJson(
    '{"jail-information":{"jail":[{"jid":1,"name":"db","ip4.addr":[{"addr":"10.0.0.1","netmask":"255.255.255.0"}]}]}}',
  );
  assert.strictEquals(parsed.length, 1);
  assert.strictEquals(parsed[0].ipv4.length, 1);
  assert.strictEquals(parsed[0].ipv4[0], "10.0.0.1");
  assert.ok(
    parsed[0].raw["ip4.addr"].includes("10.0.0.1") &&
      !parsed[0].raw["ip4.addr"].includes("[object]"),
    `raw must preserve nested structure, got ${parsed[0].raw["ip4.addr"]}`,
  );
  // 3 MiB payload parses on both runtimes (4 MiB cap); >4 MiB rejects.
  const big = `{"jail-information":{"jail":[{"jid":1,"name":"${"a".repeat(3 * 1024 * 1024)}"}]}}`;
  assert.strictEquals(freebsdJails.parseJlsJson(big).length, 1);
  assertThrowsCode(
    () => freebsdJails.parseJlsJson(`{"jail-information":{"jail":[]}}${" ".repeat(5 * 1024 * 1024)}`),
    ["VAEL_FREEBSD_LIMIT_EXCEEDED"],
  );
  // exitCode distinguishes probe failure from clean stop (FREEBSD-06).
  const st = freebsdRc.parseServiceStatus("sshd", 1, "sshd is not running.", "");
  assert.strictEquals(st.running, false);
  assert.strictEquals(st.exitCode, 1);
  assert.strictEquals(typeof freebsdRc.isActive, "function");
  assert.strictEquals(typeof freebsdRc.isEnabledSync, "function");
});

test("R4-16: async results are shielded from Object.prototype.then pollution", async () => {
  if (!LINUX || !linuxKeyring.isAvailable()) return;
  let invoked = 0;
  const evil = function () {
    invoked += 1;
  };
  Object.prototype.then = evil;
  Uint8Array.prototype.then = evil;
  try {
    const suffix = `${Date.now()}-${Math.floor(Math.random() * 1e9)}`;
    const svc = `vael-batch2c-shield-${suffix}`;
    await linuxKeyring.saveSecret("process", svc, "acct", "shielded-secret");
    const bytes = await linuxKeyring.getSecret("process", svc, "acct");
    assert.ok(bytes instanceof Uint8Array, "secret must resolve as Uint8Array");
    assert.strictEquals(new TextDecoder().decode(bytes), "shielded-secret");
    const mounts = await linuxMounts.list();
    assert.ok(Array.isArray(mounts), "mounts must resolve as an array");
    assert.strictEquals(await linuxKeyring.removeSecret("process", svc, "acct"), true);
    assert.strictEquals(invoked, 0, "inherited .then must never be invoked");
  } finally {
    delete Object.prototype.then;
    delete Uint8Array.prototype.then;
  }
});

test("WIN32-13/22: surrogate rejection parity and canVerifySignature", () => {
  assert.strictEquals(typeof win32Pe.canVerifySignature, "function");
  assert.strictEquals(typeof win32Pe.canVerifySignature(), "boolean");
  // buildTaskXml is a pure validator available on all platforms; an
  // unpaired surrogate must surface VAEL_WIN32_INVALID_ARGUMENT.
  assertThrowsCode(
    () =>
      win32Scheduler.buildTaskXml({
        name: "\\VaelBatch2c",
        command: "bad\uD800value",
        trigger: { kind: "logon" },
      }),
    ["VAEL_WIN32_INVALID_ARGUMENT"],
  );
});

// R10 plain-object post-validation: the structured-clone probe
// runs ONLY after allowlist/accessor rejection, and a plain
// top-level object holding a valid non-cloneable field is
// accepted as plain (nested values are validated separately).
test("plain-object post-validate: iterator-with-timeout, getter, signal", async () => {
  // Null-prototype string iterator WITH an allowed own field is
  // still rejected as a non-plain object (post-validate probe).
  const iterWithTimeout = Object.setPrototypeOf("abc"[Symbol.iterator](), null);
  iterWithTimeout.timeoutMs = 1;
  let err;
  try {
    linuxLibsecret.getSecretSync("svc", "acct", iterWithTimeout);
  } catch (e) {
    err = e;
  }
  assert.ok(err instanceof Error, "expected rejection for iterator options");
  assert.ok(
    err instanceof TypeError || /plain object/i.test(err.message ?? ""),
    `expected plain-object rejection, got ${err.code} (${err.message})`,
  );
  // A getter property is rejected BEFORE the getter runs: the
  // accessor check precedes any serializer probe.
  let ran = 0;
  const getterOpts = {};
  Object.defineProperty(getterOpts, "timeoutMs", {
    enumerable: true,
    get() {
      ran += 1;
      return 1;
    },
  });
  err = undefined;
  try {
    linuxLibsecret.getSecretSync("svc", "acct", getterOpts);
  } catch (e) {
    err = e;
  }
  assert.ok(err instanceof Error, "expected rejection for getter options");
  assert.strictEquals(ran, 0, "getter must never run during validation");
  // A plain object with a valid non-cloneable `signal` field is
  // ACCEPTED as plain: use an API that actually PARSES
  // `options.signal` — freebsd/rc `start` (async + sync) — NOT
  // `isActive`, which takes no options at all. Any failure must be
  // platform/command-class, never "options must be a plain object".
  for (const attempt of [
    () =>
      freebsdRc.start("sshd", {
        timeoutMs: 10,
        signal: new AbortController().signal,
      }),
    () =>
      freebsdRc.startSync("sshd", {
        signal: new AbortController().signal,
      }),
  ]) {
    try {
      await attempt();
    } catch (e) {
      assert.ok(
        !(
          e instanceof TypeError &&
          (/plain object/i.test(e.message ?? "") ||
            (e.message ?? "").includes("options must be a plain object"))
        ),
        `signal options must not be plain-object rejected, got ${e.code} (${e.message})`,
      );
    }
  }
  // Plist array with a named enumerable getter beyond the indices
  // must be REJECTED and the getter must never run.
  let evilRan = 0;
  const evilArr = [1];
  Object.defineProperty(evilArr, "evil", {
    enumerable: true,
    get() {
      evilRan += 1;
      return 1;
    },
  });
  let plistErr;
  try {
    darwinPlist.stringifyXml(evilArr);
  } catch (e) {
    plistErr = e;
  }
  assert.ok(plistErr instanceof Error, "plist array with evil getter must be rejected");
  assert.strictEquals(evilRan, 0, "evil getter must never run during plist conversion");
});

// Exotic-option rejection parity: an array/string iterator whose
// prototype was replaced with `null` is still NOT a plain object
// in any of the three V8 options parsers (platform_os, win32,
// win32_pe) — nor in Lite.
test("exotic options: null-prototype iterators rejected everywhere", () => {
  const iterators = [
    Object.setPrototypeOf([][Symbol.iterator](), null),
    Object.setPrototypeOf("ab"[Symbol.iterator](), null),
    // String iterators share the "Object" constructor name in V8
    // even after a null-prototype swap; the structured-clone brand
    // probe in is_plain_object_v8 must still reject this (R9-08).
    Object.setPrototypeOf("abc"[Symbol.iterator](), null),
    Object.setPrototypeOf(new Map().entries(), null),
    Object.setPrototypeOf("a1".matchAll(/a/g), null),
  ];
  const attempts = [
    (iter) => linuxLibsecret.getSecretSync("svc", "acct", iter),
    (iter) => win32Cred.getSecretSync(iter),
    (iter) => win32Pe.verifySignatureSync("C:\\nope.exe", iter),
  ];
  for (const iter of iterators) {
    for (const attempt of attempts) {
      let err;
      try {
        attempt(iter);
      } catch (e) {
        err = e;
      }
      assert.ok(err instanceof Error, `expected rejection, got ${String(err)}`);
      assert.ok(
        err instanceof TypeError || /plain object/i.test(err.message ?? ""),
        `expected plain-object TypeError, got ${err.code} (${err.message})`,
      );
    }
  }
});
