import test from "vael:test";
import assert from "vael:assert";
import process from "node:process";
import { homedir, tmpdir } from "node:os";
import { platform } from "vael:os";
import { join } from "vael:path";
import { mkdirSync, readdirSync, rmSync, writeTextFileSync } from "vael:fs";
import { v4 } from "vael:uuid";
import {
    Command,
    CommandError,
    cmd,
    exec,
    execSync,
    run,
    runSync,
    spawn,
    splitArgs,
    whichSync,
} from "vael:exec";
import * as execModule from "vael:exec";
import * as scriptModule from "vael:exec/script";

const IS_WINDOWS = platform === "windows";
const RUNNER_NAMES = [
    "sh",
    "bash",
    "pwsh",
    "powershell",
    "cmd",
    "python",
    "uv",
    "node",
    "deno",
    "bun",
    "go",
    "dotnet",
    "ruby",
];
const RUNNER_EXPORTS = [
    "cmd",
    "exec",
    "execSync",
    "file",
    "inline",
    "run",
    "runSync",
    "script",
    "spawn",
];
const RUNNER_PROGRAMS = {
    sh: "sh",
    bash: "bash",
    pwsh: "pwsh",
    powershell: "powershell",
    cmd: "cmd",
    python: "python",
    uv: "uv",
    node: "node",
    deno: "deno",
    bun: "bun",
    go: "go",
    dotnet: "dotnet",
    ruby: "ruby",
};
const RUNNER_INLINE_SOURCES = {
    sh: "echo runner-hi",
    bash: "echo runner-hi",
    pwsh: "Write-Output runner-hi",
    powershell: "Write-Output runner-hi",
    cmd: "@echo runner-hi",
    python: "print('runner-hi')",
    uv: "print('runner-hi')",
    node: "console.log('runner-hi')",
    deno: "console.log('runner-hi')",
    bun: "console.log('runner-hi')",
    go: 'package main\nimport "fmt"\nfunc main() { fmt.Println("runner-hi") }',
    dotnet: 'Console.WriteLine("runner-hi");',
    ruby: 'puts "runner-hi"',
};

function assertExecError(fn, expectedCode) {
    let caught;
    try {
        fn();
    } catch (err) {
        caught = err;
    }
    assert.ok(caught instanceof Error, `expected Error, got ${caught}`);
    assert.strictEquals(
        caught.code,
        expectedCode,
        `expected ${expectedCode}, got ${caught.code} (${caught.message})`,
    );
    return caught;
}

async function assertExecErrorAsync(fn, expectedCode) {
    let caught;
    try {
        await fn();
    } catch (err) {
        caught = err;
    }
    assert.ok(caught instanceof Error, `expected Error, got ${caught}`);
    assert.strictEquals(
        caught.code,
        expectedCode,
        `expected ${expectedCode}, got ${caught.code} (${caught.message})`,
    );
    return caught;
}

function runnerAvailable(name) {
    return whichSync(RUNNER_PROGRAMS[name]) !== null;
}

const runnerActuallyRunsCache = new Map();

function runnerActuallyRuns(name) {
    if (runnerActuallyRunsCache.has(name)) {
        return runnerActuallyRunsCache.get(name);
    }
    const result = runnerActuallyRunsUncached(name);
    runnerActuallyRunsCache.set(name, result);
    return result;
}

function runnerActuallyRunsUncached(name) {
    // Mandatory OS runners must never be silently skipped: `sh` on POSIX
    // and `cmd`/`powershell` on Windows. Optional runners may be absent
    // (`whichSync` returns null) or be an unconfigured version-manager
    // shim / OS stub alias, which is a clean documented skip; any other
    // probe failure, timeout, or exception fails loudly so a broken
    // `mod.cmd` implementation cannot hide behind a silent skip.
    const isMandatory = IS_WINDOWS
        ? name === "cmd" || name === "powershell"
        : name === "sh";
    if (!runnerAvailable(name)) {
        if (isMandatory) {
            throw new Error(
                `${name} is a mandatory OS runner on this platform but is not available`,
            );
        }
        return false;
    }
    let probe;
    if (name === "cmd") {
        probe = ["/C", "exit 0"];
    } else if (name === "pwsh" || name === "powershell") {
        // Windows PowerShell 5.1 does NOT accept `--version` and hangs.
        probe = ["-NoProfile", "-NonInteractive", "-Command", "exit 0"];
    } else if (name === "go") {
        probe = ["version"];
    } else if (name === "sh") {
        probe = ["-c", "exit 0"];
    } else {
        probe = ["--version"];
    }
    const mod = Vael.getBuiltInModule(`vael:exec/${name}`);
    // No catch-all here: VAEL_EXEC_* and unexpected exceptions propagate.
    const out = mod.cmd(probe, { timeout: IS_WINDOWS ? 30000 : 10000 }).outputSync();
    if (out.timedOut) {
        throw new Error(`${name} probe timed out`);
    }
    if (out.code !== 0) {
        if (!isMandatory) {
            const combined = `${out.text()}\n${out.errorText()}`.toLowerCase();
            const unavailableShimMarkers = [
                "no version is set for shim:",
                "no version is set for command",
                "python was not found; run without arguments to install from the microsoft store",
            ];
            if (
                unavailableShimMarkers.some((marker) =>
                    combined.includes(marker.toLowerCase())
                )
            ) {
                return false;
            }
        }
        throw new Error(
            `${name} probe failed (code=${out.code}): ${out.errorText().trim() || out.text().trim()}`,
        );
    }
    if (name === "dotnet") {
        // Single-file `dotnet run --file` requires .NET 10+.
        const trimmed = out.text().trim();
        const match = trimmed.match(/^(\d+)\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$/);
        if (!match) {
            throw new Error(`dotnet probe returned unparseable version: ${trimmed}`);
        }
        const major = Number.parseInt(match[1], 10);
        return major >= 10;
    }
    return true;
}

function tempScriptFileCount() {
    // Inline runner scripts materialize as `vaeljs-run-*` dirs directly
    // inside the OS temp dir (see `create_temp_script` in vaeljs-std).
    try {
        return readdirSync(tmpdir()).filter((name) =>
            String(name).startsWith("vaeljs-run-"),
        ).length;
    } catch {
        return 0;
    }
}

function withTempDir(fn) {
    const root = join(tmpdir(), `vaeljs-exec-script-runners-${v4()}`);
    mkdirSync(root, { recursive: true });
    return Promise.resolve()
        .then(() => fn(root))
        .finally(() => {
            try {
                rmSync(root, { recursive: true });
            } catch {
                // best-effort cleanup
            }
        });
}

test("splitArgs tokenizes quote-aware with zero shell evaluation", () => {
    assert.equals(splitArgs("git config --list"), ["git", "config", "--list"]);
    assert.equals(splitArgs("echo 'hello world' \"a b\""), ["echo", "hello world", "a b"]);
    assert.equals(splitArgs("echo"), ["echo"]);
    assert.equals(splitArgs("echo a;b|c&&d||e $(x) `y`"), ["echo", "a;b|c&&d||e", "$(x)", "`y`"]);
    // fresh plain array each call
    const first = splitArgs("echo hi");
    first.push("mutated");
    assert.equals(splitArgs("echo hi"), ["echo", "hi"]);
    assert.ok(Array.isArray(first));
});

test("splitArgs rejects empty, unclosed, NUL, and oversized input", () => {
    for (const bad of ["", "   ", "\"unterminated", "'open", "echo \0x"]) {
        const err = assertExecError(() => splitArgs(bad), "VAEL_EXEC_INVALID_ARGUMENT");
        assert.ok(err instanceof CommandError);
    }
    const huge = "echo " + "a".repeat(256 * 1024);
    assertExecError(() => splitArgs(huge), "VAEL_EXEC_INVALID_ARGUMENT");
});

test("single-string exec splits; array and explicit args stay literal", async () => {
    if (whichSync("echo") === null && !IS_WINDOWS) return;
    if (!IS_WINDOWS) {
        assert.strictEquals(execSync("echo hello world").text().trim(), "hello world");
        assert.equals(execSync("echo 'hello world' \"a b\"").lines(), ["hello world a b"]);
        const output2 = await exec("echo async-line");
        assert.strictEquals(output2.text().trim(), "async-line");
        const outLines = (await exec("echo one two")).lines();
        assert.equals(outLines, ["one two"]);
        // options-object form splits too
        assert.strictEquals(
            execSync("echo optsplit", { timeout: 5000 }).text().trim(),
            "optsplit",
        );
        // literal argv forms: no splitting
        assert.strictEquals(execSync(["echo", "a;b"]).text().trim(), "a;b");
        assert.strictEquals(execSync("echo", ["x y"]).text().trim(), "x y");
        // zero shell expansion: $(...) stays literal argv text
        const literal = execSync("echo $(echo hacked)").text().trim();
        assert.ok(literal.includes("$("), `expected literal $( in ${literal}`);
        assert.notStrictEquals(literal, "hacked");
        // cmd() / Command single-string form
        assert.equals(cmd("echo hi there").toArgs(), ["echo", "hi", "there"]);
        assert.ok(cmd("echo hi") instanceof Command);
        // run/runSync single-string
        assert.strictEquals(runSync("echo quietly", { stdout: "null" }).success, true);
        assert.strictEquals((await run("echo quietly2", { stdout: "null" })).success === true, true);
    }
});

test("single-string errors use VAEL_EXEC_INVALID_ARGUMENT", async () => {
    assertExecError(() => execSync(""), "VAEL_EXEC_INVALID_ARGUMENT");
    assertExecError(() => execSync("   "), "VAEL_EXEC_INVALID_ARGUMENT");
    assertExecError(() => execSync("echo 'unclosed"), "VAEL_EXEC_INVALID_ARGUMENT");
    assertExecError(() => execSync("echo \0bad"), "VAEL_EXEC_INVALID_ARGUMENT");
    await assertExecErrorAsync(() => exec("echo \"unclosed"), "VAEL_EXEC_INVALID_ARGUMENT");
});

test("vael:exec/script surface, identity, and frozen exports", () => {
    const list = Vael.getBuiltInModulesList();
    assert.ok(list.includes("vael:exec/script"));
    const reg = Vael.getBuiltInModule("vael:exec/script");
    assert.ok(reg !== undefined && typeof reg === "object");
    assert.strictEquals(Object.isFrozen(reg), true);
    assert.strictEquals(Vael.getBuiltInModule("vael:exec/script"), reg);
    assert.equals(Object.keys(scriptModule).sort(), Object.keys(reg).sort());
    assert.equals(
        Object.keys(reg).sort(),
        [
            "CommandError",
            "ScriptOutput",
            "exec",
            "execFile",
            "execFileSync",
            "execSync",
            "parse",
            "run",
            "runFile",
            "runFileSync",
            "runSync",
            "validate",
        ],
    );
    // shared CommandError with vael:exec
    assert.strictEquals(scriptModule.CommandError, CommandError);
    assert.strictEquals(Object.isFrozen(scriptModule.ScriptOutput), true);
    assert.strictEquals(Object.isFrozen(scriptModule.ScriptOutput.prototype), true);
    assert.ok(!("default" in scriptModule));
});

test("vael:exec/script exec, pipelines, conditionals, env, and ScriptOutput", async () => {
    const { exec: sexec, execSync: sexecSync, runSync: srunSync, validate, parse } = scriptModule;
    assert.strictEquals(validate("echo ok"), true);
    assert.strictEquals(parse("echo ok"), true);
    assertExecError(() => validate("if ("), "VAEL_EXEC_INVALID_ARGUMENT");
    assertExecError(() => sexecSync("echo \0bad"), "VAEL_EXEC_INVALID_ARGUMENT");

    const basic = sexecSync("echo hello");
    assert.strictEquals(basic.text().trim(), "hello");
    assert.strictEquals(basic.isOk(), true);
    assert.strictEquals(basic.code, 0);
    assert.strictEquals(basic.success, true);
    assert.strictEquals(basic.stdoutTruncated, false);
    assert.strictEquals(basic.stderrTruncated, false);
    assert.ok(Object.isFrozen(basic.env));

    const piped = sexecSync("printf 'a\\nb\\n' | cat");
    assert.equals(piped.lines(), ["a", "b"]);

    const chained = sexecSync("echo first && echo second");
    assert.equals(chained.lines(), ["first", "second"]);
    const fallback = sexecSync("false || echo fallback");
    assert.strictEquals(fallback.text().trim(), "fallback");

    const exported = sexecSync("export MARKER=from-script; echo $MARKER");
    assert.strictEquals(exported.text().trim(), "from-script");
    assert.strictEquals(exported.env.MARKER, "from-script");
    const unset = sexecSync("export X=1; unset X; echo val=$X");
    assert.strictEquals(unset.text().trim(), "val=");

    const conditional = sexecSync("if true {\n echo yes\n} else {\n echo no\n}");
    assert.strictEquals(conditional.text().trim(), "yes");

    const withEnv = sexecSync("echo $MARKER", { env: { MARKER: "opt-env" } });
    assert.strictEquals(withEnv.text().trim(), "opt-env");

    const jsonOut = sexecSync("echo '{\"a\":1}'", { clearEnv: true });
    assert.strictEquals(
        jsonOut.code,
        0,
        `json echo failed: code=${jsonOut.code} stdout=${jsonOut.text()} stderr=${jsonOut.errorText()}`,
    );
    assert.strictEquals(jsonOut.json().a, 1);

    const failing = sexecSync("echo out; exit 3");
    assert.strictEquals(failing.code, 3);
    assert.strictEquals(failing.isOk(), false);
    assert.strictEquals(failing.text().trim(), "out");
    let validateErr;
    try {
        failing.validate();
    } catch (err) {
        validateErr = err;
    }
    assert.ok(validateErr instanceof CommandError);
    assert.strictEquals(validateErr.code, "VAEL_EXEC_NON_ZERO");

    const asyncOut = await sexec("echo async-script");
    assert.strictEquals(asyncOut.text().trim(), "async-script");
    assert.ok(asyncOut instanceof scriptModule.ScriptOutput);

    const runOut = srunSync("echo run-inherit");
    assert.strictEquals(runOut.isOk(), true);
});

test("vael:exec/script execFile and oversized output truncation", async () => {
    await withTempDir(async (root) => {
        const file = join(root, "hello.vrun");
        writeTextFileSync(file, "echo from-file $1\n");
        const out = scriptModule.execFileSync(file, { args: ["arg1"] });
        assert.strictEquals(out.text().trim(), "from-file arg1");
        const asyncOut = await scriptModule.execFile(file, { args: ["arg2"] });
        assert.strictEquals(asyncOut.text().trim(), "from-file arg2");
        assert.strictEquals(scriptModule.runFileSync(file, { args: ["x"] }).isOk(), true);
        assertExecError(
            () => scriptModule.execFileSync(join(root, "missing.vrun")),
            "VAEL_EXEC_NOT_FOUND",
        );
        // symlink file rejected when symlinks are available
        if (!IS_WINDOWS && whichSync("ln") !== null) {
            try {
                const { symlinkSync } = await import("node:fs");
                const link = join(root, "link.vrun");
                symlinkSync(file, link);
                assertExecError(
                    () => scriptModule.execFileSync(link),
                    "VAEL_EXEC_INVALID_ARGUMENT",
                );
            } catch (err) {
                if (err && err.code === "VAEL_EXEC_INVALID_ARGUMENT") throw err;
                // symlink creation unavailable: skip silently
            }
        }
    });

    if (!IS_WINDOWS && whichSync("head") !== null && whichSync("tr") !== null) {
        const truncated = scriptModule.execSync("head -c 100000 /dev/zero | tr '\\0' 'a'", {
            maxOutputBytes: 1024,
        });
        assert.strictEquals(truncated.stdoutTruncated, true);
        assert.ok(truncated.stdout.length <= 1024);
    }
});

test("all 13 vael:exec/<runner> subpaths load with exact frozen surfaces", async () => {
    const list = Vael.getBuiltInModulesList();
    for (const name of RUNNER_NAMES) {
        const specifier = `vael:exec/${name}`;
        assert.ok(list.includes(specifier), `${specifier} missing from list`);
        const reg = Vael.getBuiltInModule(specifier);
        assert.ok(reg !== undefined && typeof reg === "object", `${specifier} registry missing`);
        assert.strictEquals(Object.isFrozen(reg), true, `${specifier} registry not frozen`);
        assert.strictEquals(Vael.getBuiltInModule(specifier), reg);
        assert.equals(Object.keys(reg).sort(), [...RUNNER_EXPORTS].sort(), `${specifier} exports`);
        const dyn = await import(specifier);
        assert.equals(Object.keys(dyn).sort(), [...RUNNER_EXPORTS].sort(), `${specifier} namespace`);
        assert.ok(!("default" in dyn), `${specifier} must not have a default export`);
        for (const key of RUNNER_EXPORTS) {
            assert.strictEquals(dyn[key], reg[key], `${specifier}.${key} identity`);
            assert.strictEquals(typeof reg[key], "function", `${specifier}.${key} not a function`);
        }
        assert.strictEquals(Object.isFrozen(dyn), false); // namespace extensibility is engine-defined; registry is frozen
    }
});

// Fast scripting runners get the full 3-call matrix (inline + script +
// exec); heavy compiling/booting runners get a single `exec` call. This
// matrix is identical on Windows and POSIX for every runner — no
// platform trimming. The former single test that ran all 13 runners
// plus the dedicated sh/python blocks blew past its 90s budget on
// Windows CI (Defender cold-start scans, ~10 installed toolchains), so
// coverage is split into three separately budgeted test() blocks below
// (shell, scripting, compiled/dedicated), each finishing in ~20-35s.
const FAST_RUNNERS = new Set([
    "sh",
    "bash",
    "cmd",
    "python",
    "node",
    "deno",
    "bun",
    "ruby",
]);

async function exerciseRunners(names) {
    const ranRunners = [];
    for (const name of names) {
        if (!runnerActuallyRuns(name)) continue;
        const mod = Vael.getBuiltInModule(`vael:exec/${name}`);
        if (FAST_RUNNERS.has(name)) {
            const inlineOut = mod.inline(RUNNER_INLINE_SOURCES[name]).outputSync();
            assert.strictEquals(inlineOut.text().trim(), "runner-hi", `${name} inline`);
            const scriptOut = mod.script(RUNNER_INLINE_SOURCES[name]).outputSync();
            assert.strictEquals(scriptOut.text().trim(), "runner-hi", `${name} script-auto`);
        }
        const execOut = await mod.exec(RUNNER_INLINE_SOURCES[name]);
        assert.strictEquals(execOut.text().trim(), "runner-hi", `${name} exec`);
        assert.ok(execOut instanceof execModule.Output, `${name} exec Output identity`);
        ranRunners.push(name);
    }
    return ranRunners;
}

test("vael:exec/<runner> shell runners (sh/bash/cmd/pwsh/powershell) execution", async () => {
    const ranRunners = await exerciseRunners(["sh", "bash", "cmd", "pwsh", "powershell"]);
    if (IS_WINDOWS) {
        assert.ok(
            ranRunners.includes("cmd") && ranRunners.includes("powershell"),
            `mandatory Windows runners cmd and powershell must run, ran: ${ranRunners}`,
        );
    } else {
        assert.ok(
            ranRunners.includes("sh"),
            `mandatory POSIX runner sh must run, ran: ${ranRunners}`,
        );
    }
}, { timeout: 90000 });

test("vael:exec/<runner> scripting runners (python/node/deno/bun/ruby/uv) execution", async () => {
    await exerciseRunners(["python", "node", "deno", "bun", "ruby", "uv"]);
}, { timeout: 90000 });

test("vael:exec/<runner> compiled runners (go/dotnet) and sh/python file, cmd, and spawn execution", async () => {
    await exerciseRunners(["go", "dotnet"]);

    if (runnerActuallyRuns("sh")) {
        const sh = Vael.getBuiltInModule("vael:exec/sh");
        assert.strictEquals(sh.cmd(["-c", "echo via-cmd"]).outputSync().text().trim(), "via-cmd");
        assert.strictEquals(sh.execSync("echo via-exec").text().trim(), "via-exec");
        assert.strictEquals((await sh.exec("echo via-async")).text().trim(), "via-async");
        assert.strictEquals(sh.runSync("echo via-run", { stdout: "null" }).success, true);
        assert.strictEquals((await sh.run("echo via-run2", { stdout: "null" })).success, true);
        const child = sh.inline("echo spawned").spawn();
        assert.strictEquals(typeof child.pid, "number");
        const spawnedOut = await child.waitWithOutput();
        assert.strictEquals(spawnedOut.text().trim(), "spawned");
        const dispose = child[Symbol.asyncDispose];
        if (typeof dispose === "function") await dispose.call(child);
    }

    if (runnerActuallyRuns("python")) {
        const py = Vael.getBuiltInModule("vael:exec/python");
        assert.strictEquals(py.cmd(["--version"]).outputSync().success, true);
        await withTempDir(async (root) => {
            const file = join(root, "hello.py");
            writeTextFileSync(file, "import sys; print('pyfile', sys.argv[1])\n");
            assert.strictEquals(
                py.file(file, ["A"]).outputSync().text().trim(),
                "pyfile A",
            );
            assert.strictEquals(
                py.script(file, ["B"]).outputSync().text().trim(),
                "pyfile B",
            );
        });
    }

    if (runnerActuallyRuns("sh")) {
        const sh = Vael.getBuiltInModule("vael:exec/sh");
        await withTempDir(async (root) => {
            const file = join(root, "hello.sh");
            writeTextFileSync(file, "echo shfile $1\n");
            assert.strictEquals(sh.file(file, ["C"]).outputSync().text().trim(), "shfile C");
            assert.strictEquals(sh.script(file, ["D"]).outputSync().text().trim(), "shfile D");
        });
    }
}, { timeout: 90000 });

test("vael:exec/dotnet disables build servers (argv + bounded exec)", async () => {
    // Pure argv contract (no SDK needed): `dotnet run` routes (inline and
    // `.cs` file) must carry `--disable-build-servers` so persistent
    // Roslyn/MSBuild servers cannot inherit captured pipes and hang, while
    // a direct `dotnet app.dll` has no build step and must omit it.
    const dotnet = Vael.getBuiltInModule("vael:exec/dotnet");
    const inlineArgs = dotnet.inline(RUNNER_INLINE_SOURCES.dotnet).toArgs();
    assert.ok(
        inlineArgs.includes("--disable-build-servers"),
        `dotnet inline argv must include --disable-build-servers: ${inlineArgs}`,
    );
    const csFileArgs = dotnet.file("Program.cs").toArgs();
    assert.ok(
        csFileArgs.includes("--disable-build-servers"),
        `dotnet file("Program.cs") argv must include --disable-build-servers: ${csFileArgs}`,
    );
    const dllFileArgs = dotnet.file("app.dll").toArgs();
    assert.ok(
        !dllFileArgs.includes("--disable-build-servers"),
        `dotnet file("app.dll") argv must omit --disable-build-servers: ${dllFileArgs}`,
    );
    // Bounded integration counterpart: with a .NET 10+ SDK present the
    // inline run must finish promptly instead of hanging on a build server.
    if (runnerActuallyRuns("dotnet")) {
        const out = await dotnet.exec(RUNNER_INLINE_SOURCES.dotnet, [], { timeout: 30000 });
        assert.strictEquals(out.timedOut, false, `dotnet exec timed out: ${out.errorText()}`);
        assert.strictEquals(out.code, 0, `dotnet exec failed: ${out.errorText()}`);
        assert.strictEquals(out.text().trim(), "runner-hi");
    }
}, { timeout: 60000 });

test("runner shellArgs policy and lazy temp-file cleanup", async () => {
    const allowShell = ["sh", "bash", "pwsh", "powershell", "cmd", "deno"];
    for (const name of RUNNER_NAMES) {
        const mod = Vael.getBuiltInModule(`vael:exec/${name}`);
        if (allowShell.includes(name)) {
            // creation succeeds; execution is only asserted where the
            // runtime probe passes (default prefixes vary per runner).
            const command = mod.inline(RUNNER_INLINE_SOURCES[name], [], { shellArgs: [] });
            assert.ok(command !== undefined && command !== null, `${name} shellArgs [] accepted`);
        } else {
            assertExecError(
                () => mod.inline(RUNNER_INLINE_SOURCES[name], [], { shellArgs: ["-x"] }),
                "VAEL_EXEC_INVALID_ARGUMENT",
            );
            assertExecError(
                () => mod.cmd([], { shellArgs: ["-x"] }),
                "VAEL_EXEC_INVALID_ARGUMENT",
            );
        }
    }

    if (runnerActuallyRuns("sh")) {
        const sh = Vael.getBuiltInModule("vael:exec/sh");
        assert.strictEquals(
            sh.inline("echo shellargs-ok", [], { shellArgs: ["-e"] }).outputSync().text().trim(),
            "shellargs-ok",
        );
    }

    if (runnerActuallyRuns("go")) {
        const go = Vael.getBuiltInModule("vael:exec/go");
        const before = tempScriptFileCount();
        const command = go.inline(RUNNER_INLINE_SOURCES.go);
        // creating without running leaks zero temp files
        assert.strictEquals(tempScriptFileCount(), before);
        assert.strictEquals(command.outputSync().text().trim(), "runner-hi");
        assert.strictEquals(tempScriptFileCount(), before);
        // running the same Command twice works and cleans up each time
        assert.strictEquals(command.outputSync().text().trim(), "runner-hi");
        assert.strictEquals(tempScriptFileCount(), before);
    }
}, { timeout: 60000 });

test("runner and script reject NUL, proxies, and prototype pollution", async () => {
    if (runnerAvailable("sh")) {
        const sh = Vael.getBuiltInModule("vael:exec/sh");
        assertExecError(
            () => sh.inline("echo \0bad").outputSync(),
            "VAEL_EXEC_INVALID_ARGUMENT",
        );
        let proxyErr;
        try {
            sh.execSync("echo hi", new Proxy({}, {
                getOwnPropertyDescriptor() { return { enumerable: true, value: 1 }; },
                ownKeys() { return ["cwd"]; },
                get() { return "/tmp"; },
            }));
        } catch (err) {
            proxyErr = err;
        }
        assert.ok(proxyErr instanceof Error, "proxy options must be rejected");
    }

    const polluted = JSON.parse('{"__proto__":{"polluted":1}}');
    let polluteErr;
    try {
        execSync("echo hi", polluted);
    } catch (err) {
        polluteErr = err;
    }
    assert.ok(polluteErr instanceof Error, "unknown polluted option must be rejected");
    assert.strictEquals({}.polluted, undefined);
    assert.strictEquals(Object.prototype.polluted, undefined);

    const envPoison = JSON.parse('{"__proto__":"polluted-value"}');
    const out = scriptModule.execSync("echo env-ok", { env: envPoison });
    assert.strictEquals(out.text().trim(), "env-ok");
    assert.strictEquals({}.polluted, undefined);
    assert.strictEquals(Object.prototype.polluted, undefined);

    // spawn single-string form also splits
    if (!IS_WINDOWS && whichSync("echo") !== null) {
        const child = spawn("echo spawn-split");
        const spawned = await child.waitWithOutput();
        assert.strictEquals(spawned.text().trim(), "spawn-split");
        const dispose = child[Symbol.asyncDispose];
        if (typeof dispose === "function") await dispose();
        assert.ok(process !== undefined);
    }
});

test("vael:exec/script worker env isolation and clearEnv", async () => {
    const key = "VAEL_SCRIPT_WORKER_PROBE";
    process.env[key] = "worker-value";
    try {
        const inherited = scriptModule.execSync(`echo \${${key}}`);
        assert.strictEquals(inherited.text().trim(), "worker-value");
        const cleared = scriptModule.execSync(`echo val=\${${key}}`, { clearEnv: true });
        assert.strictEquals(cleared.text().trim(), "val=");
        const overridden = scriptModule.execSync(`echo \${${key}}`, {
            env: { [key]: "opt-value" },
        });
        assert.strictEquals(overridden.text().trim(), "opt-value");
        const removed = scriptModule.execSync(`echo val=\${${key}}`, {
            envRemove: [key],
        });
        assert.strictEquals(removed.text().trim(), "val=");
    } finally {
        delete process.env[key];
    }
});

test("vael:exec/script execFile rejects oversized files before reading fully", async () => {
    await withTempDir(async (root) => {
        const big = join(root, "big.vrun");
        writeTextFileSync(big, "a".repeat(2 * 1024 * 1024 + 1) + "\n");
        assertExecError(() => scriptModule.execFileSync(big), "VAEL_EXEC_INVALID_ARGUMENT");
    });
});

test("vael:exec/script rejects unsupported descriptor options with TypeError", () => {
    const unsupported = [
        { stdin: "null" },
        { stdout: "piped" },
        { stderr: "piped" },
        { killSignal: "SIGTERM" },
        { killGrace: 100 },
        { shellArgs: ["-e"] },
    ];
    for (const opts of unsupported) {
        let caught;
        try {
            scriptModule.execSync("echo hi", opts);
        } catch (err) {
            caught = err;
        }
        assert.ok(
            caught instanceof TypeError,
            `expected TypeError for ${JSON.stringify(opts)}, got ${caught}`,
        );
    }
});

test("addLogger and .log() fire for runners and vael:exec/script", async () => {
    const modes = [];
    const sub = execModule.addLogger((_file, _args, event) => {
        modes.push(event.mode);
    });
    try {
        if (runnerActuallyRuns("sh")) {
            const sh = Vael.getBuiltInModule("vael:exec/sh");
            sh.inline("echo logged").outputSync();
            assert.ok(modes.includes("execSync"), `global logger modes: ${modes}`);
            const instModes = [];
            const cmd = sh.inline("echo logged2");
            const instSub = cmd.addLogger((_f, _a, event) => instModes.push(event.mode));
            cmd.outputSync();
            instSub.dispose();
            assert.equals(instModes, ["execSync"]);
            const optModes = [];
            cmd.log((_f, _a, event) => optModes.push(event.mode));
            // .log() handler + fresh global-less run still fires the instance handler
            cmd.outputSync();
            assert.ok(optModes.length >= 1, "options/instance .log() handler must fire");
        }
        const scriptModesBefore = modes.length;
        scriptModule.execSync("echo script-logged");
        assert.ok(modes.length > scriptModesBefore, "global logger must fire for script");
        const optScriptModes = [];
        scriptModule.execSync("echo script-logged2", {
            log: (_f, _a, event) => optScriptModes.push(event.mode),
        });
        assert.equals(optScriptModes, ["execSync"]);
    } finally {
        sub.dispose();
    }
});

test("runner toArgs() is pure, placeholder-based, and sh.file inserts --", async () => {
    const sh = Vael.getBuiltInModule("vael:exec/sh");
    const fileToks = sh.file("+e").toArgs();
    const plusIdx = fileToks.indexOf("+e");
    assert.ok(plusIdx > 0, `expected +e in argv: ${fileToks}`);
    assert.strictEquals(fileToks[plusIdx - 1], "--");

    const countRunDirs = () => {
        try {
            return readdirSync(tmpdir()).filter((name) =>
                String(name).startsWith("vaeljs-run-"),
            ).length;
        } catch {
            return 0;
        }
    };
    const before = countRunDirs();
    const go = Vael.getBuiltInModule("vael:exec/go");
    const goToks = go.inline(RUNNER_INLINE_SOURCES.go).toArgs();
    assert.ok(goToks.includes("<inline-script.go>"), `go preview: ${goToks}`);
    assert.ok(
        !goToks.some((arg) => arg.includes("vaeljs-run-") || arg.includes(homedir())),
        `preview must not leak host temp paths: ${goToks}`,
    );
    const py = Vael.getBuiltInModule("vael:exec/python");
    const pyToks = py.cmd(["--version"]).toArgs();
    assert.ok(
        !pyToks[0].includes("/") || pyToks[0].includes("python"),
        `python preview program must be a bare name: ${pyToks}`,
    );
    assert.strictEquals(countRunDirs(), before, "toArgs()/creation must create no temp dirs");
});

test("runner python respects clearEnv (no ambient PATH resolution)", () => {
    if (IS_WINDOWS) return;
    if (whichSync("python3") === null && whichSync("python") === null) return;
    const py = Vael.getBuiltInModule("vael:exec/python");
    assertExecError(
        () => py.inline("print(1)", [], { clearEnv: true }).outputSync(),
        "VAEL_EXEC_NOT_FOUND",
    );
});

test("in-flight AbortSignal rejects vael:exec/script promptly", async () => {
    if (IS_WINDOWS || whichSync("sleep") === null) return;
    const controller = new AbortController();
    const started = Date.now();
    // The 500ms runner timeout bounds the detached background worker (the
    // upstream runner has no cooperative cancel handle); the JS promise
    // must still reject promptly on abort, long before that deadline.
    const promise = scriptModule.exec("sleep 2", {
        signal: controller.signal,
        timeout: 500,
    });
    let abortTimer;
    try {
        await new Promise((resolve) => { abortTimer = setTimeout(resolve, 60); });
    } finally {
        clearTimeout(abortTimer);
    }
    controller.abort();
    await assertExecErrorAsync(() => promise, "VAEL_EXEC_ABORTED");
    const elapsed = Date.now() - started;
    assert.ok(elapsed < 400, `abort must reject promptly, took ${elapsed}ms`);
    // Drain the bounded background worker (and its `sleep 2` grandchild,
    // whose pipe can outlive the killed worker on macOS) so no work is
    // left unsettled when the file finishes.
    const remaining = Math.max(0, 3000 - elapsed);
    if (remaining > 0) {
        let drainTimer;
        try {
            await new Promise((resolve) => { drainTimer = setTimeout(resolve, remaining); });
        } finally {
            clearTimeout(drainTimer);
        }
    }
});

test("go file rejects dash-flag injection and dash/dot paths gain ./ prefix", () => {
    const go = Vael.getBuiltInModule("vael:exec/go");
    // `go run` would read these leading-dash paths as build flags
    // (`-toolexec=`/`-exec=` run a helper program); both must be rejected.
    for (const bad of ["-toolexec=sh -c id #/a.go", "-exec=/tmp/evil/a.go"]) {
        assertExecError(() => go.file(bad).outputSync(), "VAEL_EXEC_INVALID_ARGUMENT");
        assertExecError(() => go.file(bad).toArgs(), "VAEL_EXEC_INVALID_ARGUMENT");
    }
    assert.ok(go.file("a.go").toArgs().includes("a.go"));

    for (const name of ["python", "uv", "node", "bun", "deno", "dotnet", "ruby"]) {
        const mod = Vael.getBuiltInModule(`vael:exec/${name}`);
        const toks = mod.file("-job.py").toArgs();
        assert.ok(
            toks.includes("./-job.py"),
            `${name} file("-job.py") must gain ./ prefix, got ${toks}`,
        );
    }
    const uv = Vael.getBuiltInModule("vael:exec/uv");
    assert.equals(uv.file(".foo").toArgs(), ["uv", "run", "./.foo"]);
    assert.equals(uv.file("-script.py").toArgs(), ["uv", "run", "./-script.py"]);
});

test("child io options: single-read descriptors, shadowed aborted, reused signal", async () => {
    if (IS_WINDOWS || whichSync("sh") === null) return;
    const disposeChild = async (child) => {
        try {
            child.kill("SIGKILL");
        } catch {
            // child already exited
        }
        try {
            const dispose = child[Symbol.asyncDispose];
            if (typeof dispose === "function") await dispose.call(child);
        } catch {
            // best-effort cleanup
        }
    };

    // A stateful `signal` getter must never run: own-data descriptor
    // validation rejects accessors without invoking them (TOCTOU).
    {
        const child = spawn(["/bin/sh", "-c", "echo ready"]);
        let getterCalls = 0;
        const opts = {};
        Object.defineProperty(opts, "signal", {
            enumerable: true,
            get() {
                getterCalls += 1;
                return new AbortController().signal;
            },
        });
        let err;
        try {
            await child.wait(opts);
        } catch (caught) {
            err = caught;
        }
        assert.ok(err instanceof TypeError, `getter options must raise TypeError, got ${err}`);
        assert.strictEquals(getterCalls, 0, "signal getter must never execute");
        await disposeChild(child);
    }

    // Proxy options are rejected before any trap can run.
    {
        const child = spawn(["/bin/sh", "-c", "echo ready"]);
        let traps = 0;
        const opts = new Proxy(
            {},
            {
                getOwnPropertyDescriptor() {
                    traps += 1;
                    return undefined;
                },
                get() {
                    traps += 1;
                    return undefined;
                },
                ownKeys() {
                    traps += 1;
                    return [];
                },
            },
        );
        let err;
        try {
            await child.wait(opts);
        } catch (caught) {
            err = caught;
        }
        assert.ok(err instanceof TypeError, `proxy options must raise TypeError, got ${err}`);
        assert.strictEquals(traps, 0, "proxy traps must never execute");
        await disposeChild(child);
    }

    // A shadowed own `aborted=false` cannot hide a really-aborted signal.
    {
        const child = spawn(["/bin/sh", "-c", "echo shadow"]);
        const ac = new AbortController();
        ac.abort();
        let shadowed = false;
        try {
            Object.defineProperty(ac.signal, "aborted", { value: false, configurable: true });
            shadowed = true;
        } catch {
            // signal instances are not always extensible; skip shadow check
        }
        if (shadowed) {
            await assertExecErrorAsync(
                () => child.waitWithOutput({ signal: ac.signal }),
                "VAEL_EXEC_ABORTED",
            );
        }
        await disposeChild(child);
    }

    // A shadowed own `aborted=true` cannot fake-abort a live signal.
    {
        const child = spawn(["/bin/sh", "-c", "echo live"]);
        const ac = new AbortController();
        let shadowed = false;
        try {
            Object.defineProperty(ac.signal, "aborted", { value: true, configurable: true });
            shadowed = true;
        } catch {
            // see above
        }
        if (shadowed) {
            const out = await child.waitWithOutput({ signal: ac.signal });
            assert.strictEquals(out.text().trim(), "live");
        }
        await disposeChild(child);
    }

    // Reused signal: unsubscription after completion must use the real
    // unsubscribe closure, never the live (shadowable) removeEventListener.
    {
        const ac = new AbortController();
        let liveRemoveCalls = 0;
        try {
            Object.defineProperty(ac.signal, "removeEventListener", {
                value: () => {
                    liveRemoveCalls += 1;
                    throw new Error("shadowed removeEventListener must not be called");
                },
                configurable: true,
            });
        } catch {
            // non-extensible signal: remove-shadowing check unavailable
            liveRemoveCalls = -1;
        }
        const first = spawn(["/bin/sh", "-c", "echo reused-1"]);
        const out1 = await first.waitWithOutput({ signal: ac.signal });
        assert.strictEquals(out1.text().trim(), "reused-1");
        await disposeChild(first);
        const second = spawn(["/bin/sh", "-c", "echo reused-2"]);
        const out2 = await second.waitWithOutput({ signal: ac.signal });
        assert.strictEquals(out2.text().trim(), "reused-2");
        await disposeChild(second);
        if (liveRemoveCalls >= 0) {
            assert.strictEquals(
                liveRemoveCalls,
                0,
                "live signal.removeEventListener must never be consulted",
            );
        }
        ac.abort();
    }
});

test("repeated async vael:exec/script calls succeed and abort settles promptly", async () => {
    for (let i = 0; i < 20; i += 1) {
        const out = await scriptModule.exec("echo loop");
        assert.strictEquals(out.text().trim(), "loop");
    }
    if (IS_WINDOWS || whichSync("sleep") === null) return;
    const controller = new AbortController();
    const sleepStarted = Date.now();
    const promise = scriptModule.exec("sleep 2", { signal: controller.signal, timeout: 400 });
    let abortTimer;
    try {
        await new Promise((resolve) => { abortTimer = setTimeout(resolve, 60); });
    } finally {
        clearTimeout(abortTimer);
    }
    controller.abort();
    await assertExecErrorAsync(() => promise, "VAEL_EXEC_ABORTED");
    // Cancellation slots released by finally: the next call works.
    const after = await scriptModule.exec("echo after");
    assert.strictEquals(after.text().trim(), "after");
    // Drain the bounded background worker and its `sleep 2` grandchild
    // (whose pipe can outlive the killed worker, e.g. on macOS) so no
    // work remains unsettled when the file finishes.
    const drainMs = Math.max(0, 3000 - (Date.now() - sleepStarted));
    if (drainMs > 0) {
        let drainTimer;
        try {
            await new Promise((resolve) => { drainTimer = setTimeout(resolve, drainMs); });
        } finally {
            clearTimeout(drainTimer);
        }
    }
});

test("poisoned prototypes before first vael:exec import do not break the facade", async () => {
    const { spawnSync } = await import("node:child_process");
    await withTempDir(async (root) => {
        const file = join(root, "poison.mjs");
        writeTextFileSync(
            file,
            [
                'Function.prototype.call = function () { throw new Error("poisoned call"); };',
                "Object.prototype.python = 'poison';",
                "Object.prototype.timeout = 999999999;",
                'const execMod = await import("vael:exec");',
                'const sh = await import("vael:exec/sh");',
                'console.log("POISON_OK:" + sh.inline("echo poison-ok").outputSync().text().trim());',
                'console.log("TIMEOUT_OK:" + execMod.execSync("echo t-ok", { timeout: 5000 }).text().trim());',
                'console.log("PY_OK:" + execMod.cmd("echo py-ok").outputSync().text().trim());',
            ].join("\n") + "\n",
        );
        const res = spawnSync(process.execPath, [file], { encoding: "utf8", timeout: 60000 });
        const stdout = String(res.stdout ?? "");
        assert.ok(
            stdout.includes("POISON_OK:poison-ok"),
            `poison child stdout=${stdout} stderr=${String(res.stderr ?? "")} status=${res.status} error=${res.error}`,
        );
        assert.ok(stdout.includes("TIMEOUT_OK:t-ok"), `timeout poison stdout=${stdout}`);
        assert.ok(stdout.includes("PY_OK:py-ok"), `python poison stdout=${stdout}`);
    });
});
