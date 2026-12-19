import test from "vael:test";
import assert from "vael:assert";
import { sleep } from "vael:concurrency";

import { spawn, whichSync } from "vael:exec";
import process from "node:process";
import { isNotFoundError, statSync, mkdirSync, readTextFileSync, rmSync } from "vael:fs";
/** Return whether a path exists; propagate other filesystem errors. */
function pathExists(path: string): boolean {
    try {
        statSync(path);
        return true;
    } catch (error) {
        if (isNotFoundError(error)) return false;
        throw error;
    }
}
import { DARWIN, FREEBSD, LINUX, UNIX } from "vael:os";
import { tempDir } from "vael:os/dirs";
import { join } from "vael:path";
import { v4 } from "vael:uuid";

import * as unixUser from "vael:unix/user";
import * as unixSignals from "vael:unix/signals";
import * as unixRlimit from "vael:unix/rlimit";
import * as linuxLibsecret from "vael:linux/libsecret";
import * as linuxKeyring from "vael:linux/keyring";
import * as linuxSystemd from "vael:linux/systemd";
import * as linuxMounts from "vael:linux/mounts";
import * as darwinKeychain from "vael:darwin/keychain";
import * as darwinPlist from "vael:darwin/plist";
import * as darwinLaunchd from "vael:darwin/launchd";
import * as freebsdJails from "vael:freebsd/jails";
import * as freebsdRc from "vael:freebsd/rc";
import * as osService from "vael:os/service";
import * as osKeyring from "vael:os/keyring";

const ALL_MODULES: ReadonlyArray<[string, Record<string, unknown>]> = [
  ["vael:unix/user", unixUser],
  ["vael:unix/signals", unixSignals],
  ["vael:unix/rlimit", unixRlimit],
  ["vael:linux/libsecret", linuxLibsecret],
  ["vael:linux/keyring", linuxKeyring],
  ["vael:linux/systemd", linuxSystemd],
  ["vael:linux/mounts", linuxMounts],
  ["vael:darwin/keychain", darwinKeychain],
  ["vael:darwin/plist", darwinPlist],
  ["vael:darwin/launchd", darwinLaunchd],
  ["vael:freebsd/jails", freebsdJails],
  ["vael:freebsd/rc", freebsdRc],
  ["vael:os/service", osService],
  ["vael:os/keyring", osKeyring],
];

function assertErrorCode(err: unknown, expectedCodes: readonly string[]): void {
  assert.ok(err instanceof Error, `expected Error, got ${String(err)}`);
  const code = (err as { code?: unknown }).code;
  assert.strictEquals(typeof code, "string", "error.code must be a string");
  assert.strictEquals(
    Object.prototype.propertyIsEnumerable.call(err, "code"),
    true,
    "error.code must be enumerable",
  );
  assert.ok(
    expectedCodes.includes(code as string),
    `unexpected error.code=${String(code)}, expected one of ${expectedCodes.join(",")}`,
  );
}

function assertThrowsCode(fn: () => unknown, expectedCodes: readonly string[]): void {
  let caught: unknown = null;
  let threw = false;
  try {
    fn();
  } catch (err) {
    threw = true;
    caught = err;
  }
  assert.strictEquals(threw, true, "expected function to throw");
  assertErrorCode(caught, expectedCodes);
}

async function assertRejectsCode(
  fn: () => Promise<unknown>,
  expectedCodes: readonly string[],
): Promise<void> {
  let caught: unknown = null;
  let rejected = false;
  try {
    await fn();
  } catch (err) {
    rejected = true;
    caught = err;
  }
  assert.strictEquals(rejected, true, "expected promise to reject");
  assertErrorCode(caught, expectedCodes);
}

test("all 14 platform OS modules expose frozen null-prototype registry objects", async () => {
  const builtins = Vael.getBuiltInModulesList();
  for (const [spec, ns] of ALL_MODULES) {
    assert.ok(builtins.includes(spec), `missing built-in ${spec}`);
    const reg = Vael.getBuiltInModule(spec);
    assert.ok(reg !== undefined && typeof reg === "object", `${spec} registry missing`);
    assert.strictEquals(Object.isFrozen(reg), true, `${spec} registry must be frozen`);
    assert.strictEquals(Object.getPrototypeOf(reg), null, `${spec} must have null prototype`);
    assert.strictEquals(Object.isExtensible(ns), false, `${spec} namespace must not be extensible`);
    assert.strictEquals(await import(spec), ns);
    assert.strictEquals(typeof ns.isAvailable, "function", `${spec}.isAvailable missing`);
  }

  assert.strictEquals(unixUser.isAvailable(), UNIX);
  assert.strictEquals(unixSignals.isAvailable(), UNIX);
  assert.strictEquals(unixRlimit.isAvailable(), UNIX);
  assert.strictEquals(linuxMounts.isAvailable(), LINUX);
  assert.strictEquals(darwinPlist.isAvailable(), true);
  assert.strictEquals(freebsdJails.isAvailable(), FREEBSD);
  assert.strictEquals(typeof linuxLibsecret.isAvailable(), "boolean");
  assert.strictEquals(typeof linuxKeyring.isAvailable(), "boolean");
  assert.strictEquals(typeof linuxSystemd.isAvailable(), "boolean");
  assert.strictEquals(typeof darwinKeychain.isAvailable(), "boolean");
  assert.strictEquals(typeof darwinLaunchd.isAvailable(), "boolean");
  assert.strictEquals(typeof freebsdRc.isAvailable(), "boolean");
  assert.strictEquals(typeof osService.isAvailable(), "boolean");
  assert.strictEquals(typeof osKeyring.isAvailable(), "boolean");
});

test("unsupported platform operations fail closed with VAEL_UNSUPPORTED_PLATFORM", async () => {
  if (!UNIX) {
    assertThrowsCode(() => unixUser.uid(), ["VAEL_UNSUPPORTED_PLATFORM"]);
    assertThrowsCode(() => unixSignals.signalNumber("SIGTERM"), ["VAEL_UNSUPPORTED_PLATFORM"]);
    assertThrowsCode(() => unixRlimit.get("nofile"), ["VAEL_UNSUPPORTED_PLATFORM"]);
  }

  if (!LINUX) {
    assert.strictEquals(linuxMounts.isAvailable(), false);
    assertThrowsCode(() => linuxMounts.listSync(), ["VAEL_UNSUPPORTED_PLATFORM"]);
    await assertRejectsCode(() => linuxLibsecret.getSecret("svc", "acct"), [
      "VAEL_UNSUPPORTED_PLATFORM",
    ]);
    await assertRejectsCode(() => linuxKeyring.listKeys("session"), [
      "VAEL_UNSUPPORTED_PLATFORM",
    ]);
    await assertRejectsCode(() => linuxSystemd.list("system"), [
      "VAEL_UNSUPPORTED_PLATFORM",
    ]);
  }

  if (!DARWIN) {
    assert.strictEquals(darwinKeychain.isAvailable(), false);
    assert.strictEquals(darwinLaunchd.isAvailable(), false);
    assertThrowsCode(
      () => darwinKeychain.getSecretSync("svc", "acct"),
      ["VAEL_UNSUPPORTED_PLATFORM"],
    );
    await assertRejectsCode(() => darwinKeychain.listAccounts("svc"), [
      "VAEL_UNSUPPORTED_PLATFORM",
    ]);
    assertThrowsCode(() => darwinLaunchd.listSync(), ["VAEL_UNSUPPORTED_PLATFORM"]);
    await assertRejectsCode(() => darwinLaunchd.list(), ["VAEL_UNSUPPORTED_PLATFORM"]);
  }

  if (!FREEBSD) {
    assert.strictEquals(freebsdJails.isAvailable(), false);
    assert.strictEquals(freebsdRc.isAvailable(), false);
    assertThrowsCode(() => freebsdJails.listSync(), ["VAEL_UNSUPPORTED_PLATFORM"]);
    await assertRejectsCode(() => freebsdJails.list(), ["VAEL_UNSUPPORTED_PLATFORM"]);
    assertThrowsCode(() => freebsdRc.listSync(), ["VAEL_UNSUPPORTED_PLATFORM"]);
    await assertRejectsCode(() => freebsdRc.list(), ["VAEL_UNSUPPORTED_PLATFORM"]);
  }
});

test("pure-Rust parsers work identically on all platforms", () => {
  const mounts = linuxMounts.parseMountinfo(
    "27 1 259:2 / / rw,relatime shared:1 - ext4 /dev/nvme0n1p2 rw\n",
  );
  assert.strictEquals(mounts.length, 1);
  assert.strictEquals(mounts[0].mountPoint, "/");
  assert.strictEquals(mounts[0].fsType, "ext4");

  const unit = linuxSystemd.parseSystemctlShow(
    "Id=app.service\nLoadState=loaded\nActiveState=active\nSubState=running\nMainPID=42\n",
  );
  assert.strictEquals(unit.id, "app.service");
  assert.strictEquals(unit.activeState, "active");
  assert.strictEquals(unit.mainPid, 42);

  const units = linuxSystemd.parseSystemctlList(
    "sshd.service loaded active running OpenSSH Daemon\n",
  );
  assert.strictEquals(units.length, 1);
  assert.strictEquals(units[0].unit, "sshd.service");

  const launchdXml = darwinLaunchd.renderPlist({
    label: "com.example.worker",
    programArguments: ["/usr/local/bin/vjs", "run"],
    runAtLoad: true,
  });
  assert.ok(launchdXml instanceof Uint8Array);
  const parsedLaunchdPlist = darwinPlist.parse(launchdXml) as Record<string, unknown>;
  assert.strictEquals(parsedLaunchdPlist.Label, "com.example.worker");

  const jobs = darwinLaunchd.parseLaunchctlList("PID\tStatus\tLabel\n123\t0\tcom.example.app\n");
  assert.strictEquals(jobs.length, 1);
  assert.strictEquals(jobs[0].pid, 123);
  assert.strictEquals(jobs[0].label, "com.example.app");

  const printStatus = darwinLaunchd.parseLaunchctlPrint(
    "com.example.app",
    "\tstate = running\n\tpid = 42\n",
  );
  assert.strictEquals(printStatus.label, "com.example.app");
  assert.strictEquals(printStatus.pid, 42);

  const jails = freebsdJails.parseJlsJson(
    '{"jail-information":{"jail":[{"jid":7,"name":"web","path":"/jails/web"}]}}',
  );
  assert.strictEquals(jails.length, 1);
  assert.strictEquals(jails[0].jid, 7);
  assert.strictEquals(jails[0].name, "web");

  assert.equals(freebsdRc.parseServiceList("sshd\npf\n"), ["sshd", "pf"]);
  const rcSt = freebsdRc.parseServiceStatus("sshd", 0, "sshd is running as pid 42.\n", "");
  assert.strictEquals(rcSt.running, true);
  assert.strictEquals(rcSt.pid, 42);
  const rcVars = freebsdRc.parseRcvar('sshd_enable="YES"\n# (default: "NO")\n');
  assert.strictEquals(rcVars.length, 1);
  assert.strictEquals(rcVars[0].name, "sshd_enable");
  assert.strictEquals(rcVars[0].value, "YES");
});

test("options validation rejects Proxy and non-plain objects with TypeError", () => {
  const proxyOpts = new Proxy({}, {});

  if (UNIX) {
    assert.throws(
      () => unixSignals.kill(99999999, "SIGCONT", proxyOpts as { allowBroadcast?: boolean }),
      TypeError,
    );
  }

  assert.throws(
    () => osKeyring.getSecretSync("svc", "acct", proxyOpts as { backend?: "auto" }),
    TypeError,
  );
  assert.throws(
    () => darwinKeychain.getSecretSync("svc", "acct", proxyOpts as { comment?: string }),
    TypeError,
  );
  assert.throws(
    () => linuxLibsecret.saveSecretSync("svc", "acct", "val", proxyOpts as { label?: string }),
    TypeError,
  );
  assert.throws(
    () =>
      darwinLaunchd.renderPlist(
        proxyOpts as unknown as { label: string; programArguments: string[] },
      ),
    TypeError,
  );
  assert.throws(
    () =>
      darwinLaunchd.renderPlist(
        undefined as unknown as { label: string; programArguments: string[] },
      ),
    TypeError,
  );
});

if (LINUX) {
  test("Linux unix/{user,signals,rlimit} and linux/mounts live operations", async () => {
    const uid = unixUser.uid();
    const euid = unixUser.euid();
    const gid = unixUser.gid();
    const egid = unixUser.egid();
    assert.strictEquals(typeof uid, "number");
    assert.strictEquals(typeof euid, "number");
    assert.strictEquals(typeof gid, "number");
    assert.strictEquals(typeof egid, "number");

    const syncGroups = unixUser.groupsSync();
    const asyncGroups = await unixUser.groups();
    assert.ok(Array.isArray(syncGroups));
    assert.equals([...asyncGroups], [...syncGroups]);

    const passwdSync = unixUser.getPasswdSync(uid);
    const passwdAsync = await unixUser.getPasswd(uid);
    assert.ok(passwdSync !== null);
    assert.strictEquals(passwdSync.uid, uid);
    assert.strictEquals(passwdAsync?.name, passwdSync.name);

    const groupSync = unixUser.getGroupSync(gid);
    const groupAsync = await unixUser.getGroup(gid);
    assert.ok(groupSync !== null);
    assert.strictEquals(groupSync.gid, gid);
    assert.strictEquals(groupAsync?.gid, gid);

    const oldMask = unixUser.umask();
    assert.strictEquals(typeof oldMask, "number");
    assert.strictEquals(unixUser.umask(oldMask), oldMask);

    assert.strictEquals(unixSignals.UnixSignal.SIGTERM, "SIGTERM");
    assert.strictEquals(Object.isFrozen(unixSignals.UnixSignal), true);
    assert.ok(unixSignals.listSignals().includes("SIGTERM"));
    assert.ok(unixSignals.signalNumber("SIGTERM") > 0);
    unixSignals.raise("SIGCONT");
    assertThrowsCode(() => unixSignals.kill(-1, "SIGCONT"), ["VAEL_UNIX_INVALID_INPUT"]);

    const core = unixRlimit.get("core");
    assert.ok(core !== null && typeof core === "object");
    unixRlimit.set("core", core.soft, core.hard);
    const nofile = unixRlimit.get("nofile");
    assert.ok(nofile.soft === null || typeof nofile.soft === "number");

    const mountListSync = linuxMounts.listSync();
    assert.ok(mountListSync.length >= 1);
    const rootMountSync = linuxMounts.findMountSync("/");
    assert.ok(rootMountSync !== null);
    assert.strictEquals(rootMountSync.mountPoint, "/");
    const rootMountAsync = await linuxMounts.findMount("/");
    assert.strictEquals(rootMountAsync?.mountPoint, "/");
  });

  test("Linux systemd sd_notify with temp Unix socket and headless systemctl check", async () => {
    const execPath = process.execPath;
    assert.strictEquals(typeof execPath, "string");
    assert.ok(execPath.length > 0, "process.execPath must name this runtime");
    // Child OS env, not the parent guest overlay. `clearEnv` drops a live
    // systemd socket even when this process was started with NOTIFY_SOCKET set.
    // Only the launch vars needed on Linux, macOS, and Windows are copied back.
    function childEnv(extra?: Record<string, string>): Record<string, string> {
      const env: Record<string, string> = {};
      const parentEnv = process.env;
      for (const key of ["PATH", "HOME", "USERPROFILE", "TMPDIR", "TMP", "TEMP", "SYSTEMROOT", "WINDIR", "COMSPEC", "PATHEXT"]) {
        if (key === "NOTIFY_SOCKET" || key === "WATCHDOG_USEC" || key === "WATCHDOG_PID") continue;
        const value = parentEnv[key];
        if (typeof value === "string" && value.length > 0) env[key] = value;
      }
      if (extra) {
        for (const key of Object.keys(extra)) {
          if (key === "WATCHDOG_USEC" || key === "WATCHDOG_PID") continue;
          env[key] = extra[key];
        }
      }
      return env;
    }

    async function assertIsolatedNotify(overlayPath: string): Promise<void> {
      const probe = spawn(
        [
          execPath,
          "-e",
          [
            'import * as s from "vael:linux/systemd";',
            'import { set as envSet } from "vael:os/env";',
            'if (s.notifySync("READY=1") !== false) throw new Error("unset NOTIFY_SOCKET must not notify");',
            'if (s.watchdogUsec() !== null) throw new Error("watchdogUsec must be null without WATCHDOG_USEC");',
            `envSet("NOTIFY_SOCKET", ${JSON.stringify(overlayPath)});`,
            'if (s.notifySync("READY=1") !== false) throw new Error("guest envSet(NOTIFY_SOCKET) must not redirect host sd_notify");',
            'if ((await s.ready()) !== false) throw new Error("guest envSet(NOTIFY_SOCKET) must not redirect ready()");',
          ].join("\n"),
        ],
        {
          clearEnv: true,
          env: childEnv(),
          stdin: "null",
          stdout: "piped",
          stderr: "piped",
        },
      );
      let probeOut: { success: boolean; code: number; errorText: () => string } | null = null;
      try {
        probeOut = await probe.waitWithOutput();
      } finally {
        try {
          probe.kill("SIGKILL");
        } catch {
          // already exited
        }
      }
      assert.ok(probeOut !== null);
      assert.strictEquals(
        probeOut.success,
        true,
        `isolated sd_notify probe failed code=${probeOut.code} stderr=${probeOut.errorText()}`,
      );
    }

    const py = whichSync("python3");
    if (py !== null) {
      // AF_UNIX sun_path is capped at ~107 bytes on Linux; keep the socket
      // path well under 100 bytes even when TMPDIR is a long per-worker dir.
      const rawBase = tempDir();
      const base =
        new TextEncoder().encode(rawBase).length > 48 ? "/tmp" : rawBase;
      const dir = join(base, `vsd-${v4().slice(0, 12)}`);
      mkdirSync(dir, { recursive: true });
      const sockPath = join(dir, "n.sock");
      const outPath = join(dir, "msgs.txt");
      const script = [
        "import socket, sys",
        "sock_path, out_path = sys.argv[1], sys.argv[2]",
        "s = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)",
        "s.settimeout(5.0)",
        "s.bind(sock_path)",
        "msgs = []",
        "for _ in range(3):",
        "    data, _ = s.recvfrom(4096)",
        "    msgs.append(data.decode('utf-8'))",
        "with open(out_path, 'w', encoding='utf-8') as f:",
        "    f.write('\\n---\\n'.join(msgs))",
        "s.close()",
      ].join("\n");

      const child = spawn([py, "-c", script, sockPath, outPath], {
        stdin: "null",
        stdout: "null",
        stderr: "piped",
      });
      try {
        for (let i = 0; i < 100 && !pathExists(sockPath); i++) {
          await sleep(20);
        }
        if (!pathExists(sockPath)) {
          try {
            child.kill("SIGKILL");
          } catch {
            // already exited (e.g. bind failed)
          }
          let stderr = "";
          try {
            const failed = await child.waitWithOutput();
            stderr = failed.errorText();
          } catch (err) {
            stderr = String(err);
          }
          assert.strictEquals(
            false,
            true,
            `python notify socket did not appear sock=${sockPath} stderr=${stderr}`,
          );
        }
        // Probe has no OS NOTIFY_SOCKET. The socket exists, so a guest overlay
        // that reached host sd_notify would send and return true.
        await assertIsolatedNotify(sockPath);

        const notifyChild = spawn(
          [
            execPath,
            "-e",
            'import * as s from "vael:linux/systemd"; if (!(await s.ready())) throw new Error("ready"); if (!s.notifyStatusSync("serving")) throw new Error("status"); if (!(await s.stopping())) throw new Error("stopping");',
          ],
          {
            clearEnv: true,
            env: childEnv({ NOTIFY_SOCKET: sockPath }),
            stdin: "null",
            stdout: "piped",
            stderr: "piped",
          },
        );
        let notifyOut: { success: boolean; code: number; errorText: () => string } | null = null;
        try {
          notifyOut = await notifyChild.waitWithOutput();
        } finally {
          try {
            notifyChild.kill("SIGKILL");
          } catch {
            // already exited
          }
        }
        assert.ok(notifyOut !== null);
        assert.strictEquals(
          notifyOut.success,
          true,
          `sd_notify child failed code=${notifyOut.code} stderr=${notifyOut.errorText()}`,
        );

        const res = await child.wait();
        assert.strictEquals(res.success, true, `python listener failed code=${res.code}`);
        const received = readTextFileSync(outPath);
        assert.ok(received.includes("READY=1"));
        assert.ok(received.includes("STATUS=serving"));
        assert.ok(received.includes("STOPPING=1"));
      } finally {
        try {
          child.kill("SIGKILL");
        } catch {
          // already exited
        }
        if (pathExists(dir)) {
          rmSync(dir, { recursive: true });
        }
      }
    } else {
      await assertIsolatedNotify(join(tempDir(), "vael-notify-overlay-ignored.sock"));
    }

    if (!linuxSystemd.isAvailable()) {
      await assertRejectsCode(() => linuxSystemd.list("system"), [
        "VAEL_LINUX_UNAVAILABLE",
        "VAEL_LINUX_COMMAND_FAILED",
      ]);
    }
  });

  test("Linux libsecret, kernel keyring, and os/{service,keyring} facades", async () => {
    if (!linuxLibsecret.isAvailable()) {
      await assertRejectsCode(() => linuxLibsecret.getSecret("vael-test", "acct"), [
        "VAEL_LINUX_UNAVAILABLE",
      ]);
    } else {
      const missing = await linuxLibsecret.getSecretString(`vael-nonexistent-${v4()}`, "acct");
      assert.strictEquals(missing, null);
    }

    if (linuxKeyring.isAvailable()) {
      const svc = `vaeljs-test-${v4()}`;
      try {
        await linuxKeyring.saveSecret("session", svc, "alice", "s3cr3t");
        const got = await linuxKeyring.getSecretString("session", svc, "alice");
        assert.strictEquals(got, "s3cr3t");
        const keys = await linuxKeyring.listKeys("session");
        assert.ok(Array.isArray(keys));
        await linuxKeyring.setKeyTimeout("session", svc, "alice", 5);
        const removed = await linuxKeyring.removeSecret("session", svc, "alice");
        assert.strictEquals(removed, true);
      } catch (err) {
        assertErrorCode(err, [
          "VAEL_LINUX_PERMISSION_DENIED",
          "VAEL_LINUX_UNAVAILABLE",
          "VAEL_LINUX_LIMIT_EXCEEDED",
          "VAEL_LINUX_SYSTEM",
        ]);
      }
    }

    if (osService.isAvailable()) {
      try {
        const services = await osService.list("system");
        assert.ok(Array.isArray(services));
      } catch (err) {
        assertErrorCode(err, [
          "VAEL_SERVICE_UNAVAILABLE",
          "VAEL_SERVICE_COMMAND_FAILED",
          "VAEL_SERVICE_PERMISSION_DENIED",
          "VAEL_SERVICE_SYSTEM",
        ]);
      }
    }

    if (osKeyring.isAvailable()) {
      try {
        const entries = await osKeyring.listSecrets(undefined, { backend: "linux-kernel" });
        assert.ok(Array.isArray(entries));
      } catch (err) {
        assertErrorCode(err, [
          "VAEL_KEYRING_PERMISSION_DENIED",
          "VAEL_KEYRING_UNAVAILABLE",
          "VAEL_KEYRING_SYSTEM",
        ]);
      }
    }
  });
}
