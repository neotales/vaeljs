import test from "vael:test";
import assert from "vael:assert";
import process from "node:process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { platform } from "vael:os";
import { cmd, execSync, run, spawn } from "vael:exec";
import { expand, get, remove, set, splitPath, joinPath, toObject } from "vael:os/env";

const WINDOWS = platform === "windows";
const BIN = process.execPath;

function shell(command) {
    return WINDOWS
        ? [process.env.ComSpec || "cmd.exe", "/d", "/s", "/c", command]
        : ["sh", "-c", command];
}

function childScript(body) {
    return `import process from "node:process"; ${body}`;
}

function sleepCmd(seconds) {
    return WINDOWS
        ? [BIN, "-e", childScript(`const end = Date.now() + ${seconds * 1000}; while (Date.now() < end) {}`)]
        : shell(`sleep ${seconds}`);
}

function echoCmd(text) {
    return WINDOWS
        ? [BIN, "-e", childScript(`process.stdout.write(${JSON.stringify(text)})`)]
        : shell(`printf %s ${JSON.stringify(text)}`);
}

// Windows has no `cat`, and a `-e` child cannot read stdin in either engine
// (`node:fs` rejects numeric fd `0` and `vael:stdio` stdin is only granted to
// file inputs), so the Windows `cat` is a one-off script file read back
// synchronously via `vael:stdio`. The temp directory is always removed in
// `finally`, whether the callback passes or fails.
function withCatCmd(fn) {
    if (!WINDOWS) return fn(["cat"]);
    const dir = mkdtempSync(join(tmpdir(), "vael-cat-"));
    try {
        const script = join(dir, "cat.mjs");
        writeFileSync(script, 'import { stdin, stdout } from "vael:stdio"; stdout.writeSync(stdin.readAll());\n');
        return fn([BIN, script]);
    } finally {
        rmSync(dir, { recursive: true, force: true });
    }
}

function assertCode(fn, code) {
    let thrown = null;
    try {
        fn();
    } catch (err) {
        thrown = err;
    }
    assert.ok(thrown, `expected ${code}`);
    assert.strictEquals(thrown.code, code);
}

test("undefined env entry removes an inherited value", () => {
    const key = "VAEL_AUDIT_INHERIT";
    const previous = get(key);
    set(key, "secret");
    try {
        const out = execSync(WINDOWS ? [BIN, "-e", childScript(`process.stdout.write(process.env[${JSON.stringify(key)}] || "")`)] : ["sh", "-c", `printf %s "$${key}"`], {
            env: { [key]: undefined },
        });
        assert.strictEquals(out.text(), "");
    } finally {
        if (previous === undefined) remove(key);
        else set(key, previous);
    }
});

test("clearEnv does not resolve a bare name from the parent PATH", () => {
    assertCode(
        () => execSync(WINDOWS ? ["where"] : ["sh", "-c", "printf ok"], { clearEnv: true, timeout: 1000 }),
        "VAEL_EXEC_NOT_FOUND",
    );
});

test("timeout sets timedOut and returns", () => {
    const out = execSync(sleepCmd(30), { timeout: 200, killGrace: 40 });
    assert.strictEquals(out.timedOut, true);
    assert.strictEquals(out.success, false);
});

test("post-exit drain does not wait for an inherited-fd descendant", () => {
    const started = Date.now();
    if (WINDOWS) {
        const out = execSync(echoCmd("hi"), { timeout: 2000 });
        assert.ok(out.text().includes("hi"));
        return;
    }
    const out = execSync(["sh", "-c", "sleep 20 >/dev/null 2>&1 & echo hi"], { timeout: 2000 });
    assert.ok(out.text().includes("hi"));
    assert.ok(Date.now() - started < 1500);
});

test("maxOutputBytes 0 is rejected", () => {
    assertCode(() => execSync(echoCmd("hi"), { maxOutputBytes: 0 }), "VAEL_EXEC_INVALID_ARGUMENT");
});

test("stdin piped is rejected by execSync", () => {
    withCatCmd((cmdArgs) => {
        assertCode(() => execSync(cmdArgs, { stdin: "piped" }), "VAEL_EXEC_INVALID_ARGUMENT");
    });
});

test("splitPath preserves empty POSIX entries", () => {
    const parts = splitPath(WINDOWS ? ";C:\\Windows;;C:\\Windows\\System32;" : ":/bin::/usr/bin:");
    assert.strictEquals(parts[0], "");
    assert.ok(joinPath(parts).includes(WINDOWS ? ";" : ":"));
});

test("unsupported parameter expansion is VAEL_ENV_SYNTAX", () => {
    assertCode(() => expand("${A:1}", { get: () => "abcdef" }), "VAEL_ENV_SYNTAX");
});

test("windowsVariables treats %% as an escaped percent and unpaired % as literal", () => {
    assert.strictEquals(expand("100% done", { windowsVariables: true }), "100% done");
    assert.strictEquals(expand("100%% done", { windowsVariables: true }), "100% done");
});

test("spawn dispose reaps the child", async () => {
    const child = spawn(sleepCmd(30), { timeout: 5000, killGrace: 20 });
    await child[Symbol.asyncDispose]();
    assertCode(() => child.tryWait(), "VAEL_EXEC_INVALID_ARGUMENT");
});

test("typo stdin mode is rejected and { data } is literal", () => {
    withCatCmd((cmdArgs) => {
        assertCode(() => execSync(cmdArgs, { stdin: "pipe" }), "VAEL_EXEC_INVALID_ARGUMENT");
        const out = execSync(cmdArgs, { stdin: { data: "literal" } });
        assert.strictEquals(out.text(), "literal");
    });
});

test("expand maxOutputSize rejects before a huge result", () => {
    assertCode(
        () => expand("${A}${A}", { get: () => "xxxx", maxOutputSize: 4 }),
        "VAEL_ENV_OUTPUT_TOO_LARGE",
    );
});

test("toObject is null-prototype", () => {
    const obj = toObject();
    assert.strictEquals(Object.getPrototypeOf(obj), null);
});

test("os and unix parity surfaces", async () => {
    const proc = await import("vael:os/proc");
    const signals = await import("vael:os/signals");
    const user = await import("vael:os/user");
    const keyring = await import("vael:os/keyring");
    const unixSignals = await import("vael:unix/signals");
    const service = await import("vael:os/service");
    const release = await import("vael:os/release");

    assert.strictEquals(proc.findByName.length, 2);
    assert.strictEquals(signals.waitFor.length, 2);
    assert.strictEquals(signals.send.length, 2);
    assert.strictEquals(user.groups.length, 1);
    assert.strictEquals(release.parseOsRelease.length, 2);
    assert.strictEquals(keyring.getSecret.length, 3);
    assert.strictEquals(keyring.saveSecret.length, 4);
    assert.strictEquals(keyring.listSecrets.length, 2);
    assert.strictEquals(service.list.length, 1);
    assert.strictEquals(unixSignals.UnixSignal.SIGTERM, "SIGTERM");
    assert.strictEquals(typeof unixSignals.signalName, "function");
    assert.strictEquals(unixSignals.signalName(999), null);
    if (!WINDOWS) {
        assert.strictEquals(unixSignals.signalName(unixSignals.signalNumber("SIGTERM")), "SIGTERM");
    } else {
        assertCode(() => unixSignals.signalNumber("SIGTERM"), "VAEL_UNSUPPORTED_PLATFORM");
    }

    const me = proc.current();
    const listed = proc.list({ maxProcesses: 2, includeCmdline: false });
    assert.ok(listed.length <= 2);
    assert.strictEquals(listed[0].cmdline.length, 0);
    const found = proc.findByName(me.name, { includeCmdline: false });
    assert.ok(found.some((p) => p.pid === me.pid));
    assert.strictEquals(found.find((p) => p.pid === me.pid).cmdline.length, 0);

    const bytes = new Uint8Array([1, 2, 3]);
    keyring.wipeSecret(bytes);
    assert.strictEquals(bytes[0], 0);
    assert.strictEquals(typeof (await keyring.isAvailableAsync()), "boolean");
    const asyncUser = await user.currentAsync();
    assert.strictEquals(asyncUser.username, user.current().username);

    let longName = null;
    try {
        unixSignals.signalNumber("S".padEnd(80, "X"));
    } catch (err) {
        longName = err;
    }
    assert.ok(longName);
    assert.strictEquals(longName.message, "string argument exceeds maximum byte limit");
});

test("execSync preserves stderr when global Uint8Array is replaced", () => {
    const Original = globalThis.Uint8Array;
    let out;
    try {
        globalThis.Uint8Array = class ReplacedUint8Array {};
        out = execSync(
            WINDOWS
                ? [BIN, "-e", childScript('process.stderr.write("stderr-line")')]
                : ["sh", "-c", "printf stderr-line >&2"],
        );
    } finally {
        globalThis.Uint8Array = Original;
    }
    assert.strictEquals(out.errorText(), "stderr-line");
    assert.ok(out.stderr.length > 0);
});

test("command error text includes the exit code", () => {
    let thrown = null;
    try {
        execSync(WINDOWS ? [BIN, "-e", childScript("process.exit(7)")] : ["sh", "-c", "exit 7"]).validate();
    } catch (err) {
        thrown = err;
    }
    assert.ok(thrown);
    assert.ok(String(thrown.message).includes("exit code 7"));
});

test("signalled status and run accept inherited stdin", async () => {
    const ac = new AbortController();
    const argv = echoCmd("ok");
    const status = await cmd(argv, { signal: ac.signal }).status();
    assert.strictEquals(status.success, true);
    assert.strictEquals(status.code, 0);
    const runStatus = await run(argv, { signal: ac.signal });
    assert.strictEquals(runStatus.success, true);
    assert.strictEquals(runStatus.code, 0);
});
