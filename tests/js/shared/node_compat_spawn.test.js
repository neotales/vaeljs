import test from "vael:test";
import assert from "vael:assert";
import { mkdtempSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import process, { getBuiltinModule } from "node:process";
import { execFile, spawn, spawnSync } from "node:child_process";
import { PassThrough } from "node:stream";
import { clearTimeout, setTimeout } from "node:timers";

function tempScript(name, source) {
    const dir = mkdtempSync(join(tmpdir(), "vaeljs-spawn-"));
    const file = join(dir, name);
    writeFileSync(file, source, "utf8");
    return { dir, file };
}

test("process.getBuiltinModule returns shipped modules and soft-misses the rest", async () => {
    const fsMod = getBuiltinModule("fs");
    const fsPrefixed = getBuiltinModule("node:fs");
    assert.strictEquals(typeof fsMod, "object");
    assert.strictEquals(fsMod, fsPrefixed);
    assert.strictEquals(typeof fsMod.readFileSync, "function");
    const vmMod = getBuiltinModule("vm");
    const vmPrefixed = getBuiltinModule("node:vm");
    assert.strictEquals(typeof vmMod, "object");
    assert.strictEquals(vmMod, vmPrefixed);
    assert.strictEquals(typeof vmMod.Script, "function");
    for (const missing of [
        "inspector",
        "node:inspector",
        "cluster",
        "node:cluster",
        "wasi",
        "node:wasi",
        "toString",
        "__proto__",
        "constructor",
        1,
    ]) {
        assert.strictEquals(getBuiltinModule(missing), undefined);
    }
    const hooks = getBuiltinModule("node:async_hooks");
    assert.strictEquals(typeof hooks, "object");
    assert.strictEquals(typeof hooks.createHook, "function");
    assert.strictEquals(typeof getBuiltinModule("node:readline"), "object");
    assert.strictEquals(typeof getBuiltinModule("node:readline/promises"), "object");
});

test("spawn forwards process.env overrides when options.env is omitted", async () => {
    const foo = "VAELJS_SPAWN_FOO";
    const bar = "VAELJS_SPAWN_BAR";
    const previousFoo = process.env[foo];
    const previousBar = process.env[bar];
    const { dir, file } = tempScript(
        "env.js",
        `import { env, exit } from "node:process";
const keys = Object.keys(env);
if (env.${foo} !== "1" || !keys.includes("${foo}")) exit(2);
if (keys.includes("${bar}")) exit(3);
exit(0);
`,
    );
    process.env[foo] = "1";
    process.env[bar] = "temp";
    delete process.env[bar];
    try {
        const code = await new Promise((resolve, reject) => {
            const child = spawn(process.execPath, [file], { stdio: "ignore" });
            child.on("error", reject);
            child.on("exit", resolve);
        });
        assert.strictEquals(code, 0);
    } finally {
        if (previousFoo === undefined) delete process.env[foo];
        else process.env[foo] = previousFoo;
        if (previousBar === undefined) delete process.env[bar];
        else process.env[bar] = previousBar;
        rmSync(dir, { recursive: true, force: true });
    }
});

test("explicit options.env replaces process.env instead of overlaying overrides", async () => {
    const foo = "VAEL_PARENT_OVERRIDE";
    process.env[foo] = "from-parent";
    const isWin = process.platform === "win32";
    const env = { ONLY: "yes" };
    if (isWin) {
        env.VAEL_EXPECT_WIN = "1";
        for (const key of ["SystemRoot", "ComSpec", "PATHEXT", "TEMP", "TMP"]) {
            if (process.env[key]) env[key] = process.env[key];
        }
    }
    const { dir, file } = tempScript(
        "replace.js",
        `import { env, exit } from "node:process";
const keys = Object.keys(env);
if (keys.includes("${foo}")) exit(4);
if (env.ONLY !== "yes") exit(5);
if (env.VAEL_EXPECT_WIN === "1") {
    if (!env.SystemRoot) exit(6);
    exit(0);
}
if (keys.includes("PATH")) exit(8);
if (keys.includes("HOME")) exit(9);
// macOS libSystem injects this even when execve receives an explicit envp.
let observed = keys;
if (${process.platform === "darwin"}) {
    observed = keys.filter((k) => k !== "__CF_USER_TEXT_ENCODING");
}
if (observed.length !== 1) exit(7);
exit(0);
`,
    );
    try {
        const code = await new Promise((resolve, reject) => {
            const child = spawn(process.execPath, [file], {
                stdio: "ignore",
                env,
            });
            child.on("error", reject);
            child.on("exit", resolve);
        });
        assert.strictEquals(code, 0);
    } finally {
        delete process.env[foo];
        rmSync(dir, { recursive: true, force: true });
    }
});

test("spawn stdio pipe, ignore, inherit, and unsupported modes", async () => {
    const { dir, file } = tempScript(
        "stdio.js",
        `import { stdout, stderr } from "node:process";
stdout.write("out-text\\n");
stderr.write("err-text\\n");
`,
    );
    try {
        const piped = await new Promise((resolve, reject) => {
            let out = "";
            let err = "";
            const order = [];
            const child = spawn(process.execPath, [file], { stdio: ["ignore", "pipe", "pipe"] });
            child.stdout.on("data", (chunk) => {
                out += chunk.toString();
            });
            child.stderr.on("data", (chunk) => {
                err += chunk.toString();
            });
            child.on("error", reject);
            child.on("exit", (code, signal) => order.push(["exit", code, signal]));
            child.on("close", (code, signal) => {
                order.push(["close", code, signal]);
                resolve({ out, err, order, pid: child.pid });
            });
        });
        assert.strictEquals(typeof piped.pid, "number");
        assert.ok(piped.out.includes("out-text"));
        assert.ok(piped.err.includes("err-text"));
        assert.strictEquals(piped.order[0][0], "exit");
        assert.strictEquals(piped.order[1][0], "close");

        const ignored = spawnSync(process.execPath, [file], { stdio: "ignore", encoding: "utf8" });
        assert.strictEquals(ignored.status, 0);
        assert.strictEquals(ignored.stdout, null);
        assert.strictEquals(ignored.stderr, null);

        const inherited = await new Promise((resolve, reject) => {
            const child = spawn(process.execPath, [file], {
                stdio: "inherit",
                env: { ...process.env, FOO: "1" },
            });
            child.on("error", reject);
            child.on("exit", resolve);
        });
        assert.strictEquals(inherited, 0);

        for (const run of [
            () => spawn(process.execPath, [file], { stdio: "ipc" }),
            () => spawn(process.execPath, [file], { stdio: ["pipe", "pipe", "pipe", "pipe"] }),
            () => spawn(process.execPath, [file], { shell: true }),
        ]) {
            let err;
            try {
                run();
            } catch (caught) {
                err = caught;
            }
            assert.ok(err instanceof Error);
            assert.strictEquals(err.code, "ERR_UNSUPPORTED");
        }
    } finally {
        rmSync(dir, { recursive: true, force: true });
    }
});

test("spawn stdin write and EOF are delivered to the child", async () => {
    const isWin = process.platform === "win32";
    const command = isWin ? "findstr.exe" : "cat";
    const args = isWin ? ["^"] : [];
    const text = await new Promise((resolve, reject) => {
        let out = "";
        const child = spawn(command, args, { stdio: ["pipe", "pipe", "ignore"] });
        child.stdout.on("data", (chunk) => {
            out += chunk.toString();
        });
        child.on("error", reject);
        child.on("close", () => resolve(out));
        child.stdin.write("hello-stdin\n");
        child.stdin.end();
    });
    assert.ok(text.includes("hello-stdin"));
});

test("spawn missing executable emits error ENOENT", async () => {
    const err = await new Promise((resolve) => {
        const child = spawn("vaeljs_nonexistent_binary_999999", [], { stdio: "ignore" });
        child.on("error", resolve);
    });
    assert.strictEquals(err.code, "ENOENT");
});

test("spawn kill terminates the child and fires exit and close", async () => {
    const { dir, file } = tempScript(
        "sleep.js",
        "const end = Date.now() + 30000;\nwhile (Date.now() < end) {}\n",
    );
    try {
        const result = await new Promise((resolve, reject) => {
            const child = spawn(process.execPath, [file], { stdio: "ignore" });
            const events = [];
            child.on("error", reject);
            child.on("exit", (code, signal) => events.push(["exit", code, signal, child.killed]));
            child.on("close", (code, signal) => {
                events.push(["close", code, signal]);
                resolve(events);
            });
            child.on("spawn", () => {
                assert.strictEquals(child.kill(), true);
            });
        });
        assert.strictEquals(result[0][0], "exit");
        assert.strictEquals(result[0][3], true);
        assert.strictEquals(result[1][0], "close");
    } finally {
        rmSync(dir, { recursive: true, force: true });
    }
});

test("spawn maxBuffer emits ERR_CHILD_PROCESS_STDIO_MAXBUFFER and kills the child", async () => {
    const { dir, file } = tempScript(
        "big.js",
        `import { stdout } from "node:process";
stdout.write("x".repeat(8192));
const end = Date.now() + 30000;
while (Date.now() < end) {}
`,
    );
    try {
        const events = await new Promise((resolve, reject) => {
            const child = spawn(process.execPath, [file], {
                stdio: ["ignore", "pipe", "ignore"],
                maxBuffer: 1024,
            });
            const order = [];
            child.stdout.on("data", () => {});
            child.stdout.on("end", () => order.push("end"));
            child.on("error", (err) => {
                order.push(err.code);
            });
            child.on("close", () => {
                order.push("close");
                resolve(order);
            });
            child.on("exit", () => {});
        });
        assert.ok(events.includes("ERR_CHILD_PROCESS_STDIO_MAXBUFFER"));
        assert.ok(events.indexOf("end") >= 0);
        assert.ok(events.indexOf("end") < events.indexOf("close"));
    } finally {
        rmSync(dir, { recursive: true, force: true });
    }
});

test("spawn timeout kills a running child", async () => {
    const { dir, file } = tempScript(
        "sleep.js",
        "const end = Date.now() + 30000;\nwhile (Date.now() < end) {}\n",
    );
    try {
        const started = Date.now();
        const elapsed = await new Promise((resolve, reject) => {
            const child = spawn(process.execPath, [file], { stdio: "ignore", timeout: 300 });
            child.on("error", reject);
            child.on("close", () => resolve(Date.now() - started));
        });
        assert.ok(elapsed < 8000, "timeout did not kill the child (" + elapsed + "ms)");
    } finally {
        rmSync(dir, { recursive: true, force: true });
    }
});

test("spawn rejects stream objects in stdio", () => {
    let err;
    try {
        spawn(process.execPath, ["script.js"], { stdio: ["pipe", process.stdout, "ignore"] });
    } catch (caught) {
        err = caught;
    }
    assert.ok(err instanceof Error);
    assert.strictEquals(err.code, "ERR_UNSUPPORTED");

    err = undefined;
    try {
        spawn(process.execPath, { stdio: [new PassThrough(), "pipe", "pipe"] });
    } catch (caught) {
        err = caught;
    }
    assert.ok(err instanceof Error);
    assert.strictEquals(err.code, "ERR_UNSUPPORTED");
});

test("many piped children do not starve timers or the worker pool", async () => {
    const { dir, file } = tempScript(
        "hold.js",
        "const end = Date.now() + 20000;\nwhile (Date.now() < end) {}\n",
    );
    const { dir: probeDir, file: probeFile } = tempScript("probe.js", "console.log('probe-ok');\n");
    const children = [];
    try {
        for (let i = 0; i < 6; i++) {
            children.push(spawn(process.execPath, [file], { stdio: ["ignore", "pipe", "pipe"] }));
        }
        await Promise.all(
            children.map(
                (child) =>
                    new Promise((resolve, reject) => {
                        child.on("spawn", resolve);
                        child.on("error", reject);
                    }),
            ),
        );
        const started = Date.now();
        let starveTimer;
        const starved = new Promise((_, reject) => {
            starveTimer = setTimeout(() => reject(new Error("piped children starved the host")), 8000);
        });
        const timer = new Promise((resolve) => {
            setTimeout(() => resolve("timer"), 50);
        });
        let winner;
        try {
            winner = await Promise.race([
                Promise.all([
                    timer,
                    execFile(process.execPath, [probeFile], { encoding: "utf8", timeout: 5000 }).then(
                        (res) => res.stdout,
                    ),
                ]),
                starved,
            ]);
        } finally {
            clearTimeout(starveTimer);
        }
        assert.strictEquals(winner[0], "timer");
        assert.ok(String(winner[1]).includes("probe-ok"));
        assert.ok(Date.now() - started < 8000);
    } finally {
        await Promise.all(
            children.map(
                (child) =>
                    new Promise((resolve) => {
                        if (child.exitCode !== null || child.signalCode !== null) {
                            resolve();
                            return;
                        }
                        child.on("close", resolve);
                        child.on("error", resolve);
                        child.kill();
                    }),
            ),
        );
        rmSync(dir, { recursive: true, force: true });
        rmSync(probeDir, { recursive: true, force: true });
    }
});
