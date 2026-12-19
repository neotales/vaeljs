import test from "vael:test";
import assert from "vael:assert";
import fs from "node:fs";
import nodeOs from "node:os";
import nodePath from "node:path";
import * as envNs from "vael:os/env";
import {
    EnvDiff,
    UnpermittedCommandError,
    appendPath,
    expand,
    expandAsync,
    get,
    getPath,
    has,
    hasPath,
    home,
    hostname,
    joinPath,
    merge,
    os,
    path,
    prependPath,
    proxy,
    remove,
    removePath,
    replacePath,
    set,
    setPath,
    shell,
    splitPath,
    toObject,
    union,
    user,
} from "vael:os/env";
import { platform } from "vael:os";

const IS_WINDOWS = platform === "windows";
const PATH_KEY = IS_WINDOWS ? "Path" : "PATH";

function cleanupKeys(keys: string[]): void {
    for (const k of keys) {
        try {
            remove(k);
        } catch {
            // ignore
        }
    }
}

test("removed vael:env specifier is not a built-in", async () => {
    assert.strictEquals(Vael.getBuiltInModule("vael:env"), undefined);
    assert.ok(!Vael.getBuiltInModulesList().includes("vael:env"));
    await assert.rejects(() => import("vael:env"));
});

test("vael:os/env registry and ESM namespace share frozen identity", async () => {
    const list = Vael.getBuiltInModulesList();
    assert.ok(list.includes("vael:os/env"));
    assert.ok(!list.includes("env"));
    assert.strictEquals(Vael.getBuiltInModule("env"), undefined);

    const reg = Vael.getBuiltInModule("vael:os/env");
    assert.ok(reg !== undefined && typeof reg === "object" && reg !== null);
    assert.strictEquals(Object.isFrozen(reg), true);
    assert.ok(!Object.prototype.hasOwnProperty.call(envNs, "default"));

    const dyn = await import("vael:os/env");
    assert.strictEquals(dyn, envNs);
    assert.strictEquals(get, reg.get);
    assert.strictEquals(set, reg.set);
    assert.strictEquals(EnvDiff, reg.EnvDiff);
    assert.strictEquals(UnpermittedCommandError, reg.UnpermittedCommandError);
    assert.strictEquals(proxy, reg.proxy);
});

test("get, set, has, remove, toObject, merge, union, and proxy work", () => {
    const k1 = "VAEL_TEST_ENV_K1";
    const k2 = "VAEL_TEST_ENV_K2";
    const kEmpty = "VAEL_TEST_ENV_EMPTY";
    cleanupKeys([k1, k2, kEmpty]);

    try {
        assert.strictEquals(has(k1), false);
        assert.strictEquals(get(k1), undefined);

        set(k1, "hello");
        assert.strictEquals(has(k1), true);
        assert.strictEquals(get(k1), "hello");

        set(kEmpty, "");
        assert.strictEquals(has(kEmpty), true);
        assert.strictEquals(get(kEmpty), "");

        const obj = toObject();
        assert.strictEquals(obj[k1], "hello");

        // merge: sets and removes undefined
        merge({ [k1]: "updated", [k2]: "added", [kEmpty]: undefined });
        assert.strictEquals(get(k1), "updated");
        assert.strictEquals(get(k2), "added");
        assert.strictEquals(has(kEmpty), false);

        // union: only sets missing non-undefined keys
        union({ [k1]: "clobber", [kEmpty]: "filled" });
        assert.strictEquals(get(k1), "updated");
        assert.strictEquals(get(kEmpty), "filled");

        // proxy traps
        assert.strictEquals(proxy[k1], "updated");
        assert.strictEquals(k1 in proxy, true);
        proxy[k1] = "via-proxy";
        assert.strictEquals(get(k1), "via-proxy");
        assert.ok(Object.keys(proxy).includes(k1));
        const desc = Object.getOwnPropertyDescriptor(proxy, k1);
        assert.strictEquals(desc?.value, "via-proxy");
        assert.strictEquals(desc?.enumerable, true);
        delete proxy[k1];
        assert.strictEquals(has(k1), false);
        assert.strictEquals(k1 in proxy, false);
        proxy[k2] = undefined;
        assert.strictEquals(has(k2), false);
    } finally {
        cleanupKeys([k1, k2, kEmpty]);
    }
});

test("convenience getters read host/store variables", () => {
    const keys = [
        "USERPROFILE",
        "HOME",
        "USERNAME",
        "USER",
        "COMPUTERNAME",
        "HOSTNAME",
        "COMSPEC",
        "SHELL",
        "OS",
    ] as const;
    const saved = new Map<string, string | undefined>(keys.map((k) => [k, get(k)]));

    const homeKey = IS_WINDOWS ? "USERPROFILE" : "HOME";
    const userKey = IS_WINDOWS ? "USERNAME" : "USER";
    const hostKey = IS_WINDOWS ? "COMPUTERNAME" : "HOSTNAME";
    const shellKey = IS_WINDOWS ? "COMSPEC" : "SHELL";

    const homeVal = IS_WINDOWS ? "C:\\Users\\vaeluser" : "/tmp/vael-home";
    const shellVal = IS_WINDOWS ? "C:\\Windows\\System32\\cmd.exe" : "/bin/sh";

    try {
        set(homeKey, homeVal);
        set(userKey, "vaeluser");
        set(shellKey, shellVal);
        set(hostKey, "vaelhost");
        set("OS", "VaelOS");

        assert.strictEquals(home(), homeVal);
        assert.strictEquals(user(), "vaeluser");
        assert.strictEquals(shell(), shellVal);
        assert.strictEquals(hostname(), "vaelhost");
        assert.strictEquals(os(), "VaelOS");
    } finally {
        for (const [k, orig] of saved) {
            orig === undefined ? remove(k) : set(k, orig);
        }
    }
});

test("PATH operations manipulate entries accurately", () => {
    const hadPath = has(PATH_KEY);
    const origPath = get(PATH_KEY);

    try {
        const initial = joinPath(["/usr/bin", "/bin"]);
        setPath(initial);
        assert.strictEquals(path(), initial);
        assert.strictEquals(getPath(), initial);
        assert.equals(splitPath(), ["/usr/bin", "/bin"]);
        assert.equals(splitPath(""), []);

        prependPath("/opt/bin");
        assert.equals(splitPath(), ["/opt/bin", "/usr/bin", "/bin"]);
        prependPath("/opt/bin");
        assert.equals(splitPath(), ["/opt/bin", "/usr/bin", "/bin"]);

        appendPath("/usr/local/bin");
        assert.equals(splitPath(), ["/opt/bin", "/usr/bin", "/bin", "/usr/local/bin"]);
        appendPath("/usr/local/bin");
        assert.equals(splitPath(), ["/opt/bin", "/usr/bin", "/bin", "/usr/local/bin"]);

        assert.strictEquals(hasPath("/opt/bin"), true);
        assert.strictEquals(hasPath("/absent"), false);

        replacePath("/usr/bin", "/sbin");
        assert.equals(splitPath(), ["/opt/bin", "/sbin", "/bin", "/usr/local/bin"]);

        removePath("/sbin");
        assert.equals(splitPath(), ["/opt/bin", "/bin", "/usr/local/bin"]);
        assert.strictEquals(hasPath("/sbin"), false);
    } finally {
        if (hadPath && origPath !== undefined) {
            setPath(origPath);
        } else {
            remove(PATH_KEY);
        }
    }
});

test("expand supports Bash operators, Windows vars, and escaping", () => {
    const store: Record<string, string> = {
        HOST: "vael.dev",
        EMPTY: "",
    };
    const opts = {
        get: (k: string) => store[k],
        set: (k: string, v: string) => {
            store[k] = v;
        },
    };

    assert.strictEquals(expand("https://$HOST/api", opts), "https://vael.dev/api");
    assert.strictEquals(expand("https://${HOST}/api", opts), "https://vael.dev/api");
    assert.strictEquals(expand("\\$HOST $$HOST", opts), "$HOST $HOST");

    // :- vs -
    assert.strictEquals(expand("${EMPTY:-def}", opts), "def");
    assert.strictEquals(expand("${EMPTY-def}", opts), "");
    assert.strictEquals(expand("${MISSING-def}", opts), "def");

    // :+ vs +
    assert.strictEquals(expand("${HOST:+yes}", opts), "yes");
    assert.strictEquals(expand("${EMPTY:+yes}", opts), "");
    assert.strictEquals(expand("${EMPTY+yes}", opts), "yes");
    assert.strictEquals(expand("${MISSING+yes}", opts), "");

    // :? vs ?
    assert.strictEquals(expand("${EMPTY?err}", opts), "");
    assert.throws(() => expand("${EMPTY:?empty error}", opts), Error);
    assert.throws(() => expand("${MISSING?missing error}", opts), Error);

    // := vs = and unixAssignment: false
    assert.strictEquals(expand("${EMPTY=val}", opts), "");
    assert.strictEquals(store.EMPTY, "");
    assert.strictEquals(expand("${EMPTY:=assigned}", opts), "assigned");
    assert.strictEquals(store.EMPTY, "assigned");
    assert.strictEquals(expand("${FRESH=hello}", opts), "hello");
    assert.strictEquals(store.FRESH, "hello");
    assert.strictEquals(
        expand("${READONLY:=nope}", { ...opts, unixAssignment: false }),
        "nope",
    );
    assert.strictEquals(store.READONLY, undefined);

    // windowsVariables
    assert.strictEquals(expand("%HOST%", opts), "%HOST%");
    assert.strictEquals(expand("%HOST%", { ...opts, windowsVariables: true }), "vael.dev");
});

test("expand command substitution enforces security invariants", async () => {
    // 1. Default off
    assert.strictEquals(expand("$(echo hi)"), "$(echo hi)");

    // 2. allowed without enabled: true leaves command substitution disabled
    assert.strictEquals(
        expand("$(echo hi)", { commands: { enabled: false, allowed: ["echo"] } }),
        "$(echo hi)",
    );

    // 3. Combining allowed with shell: true throws TypeError BEFORE starting any process
    assert.throws(
        () =>
            expand("$(echo hi)", {
                commands: { enabled: true, allowed: ["echo"], shell: true },
            }),
        TypeError,
    );
    assert.throws(
        () =>
            expand("$(echo hi)", {
                commands: { enabled: false, allowed: ["echo"], shell: true },
            }),
        TypeError,
    );

    // 4. Allowed string & prefix matching and UnpermittedCommandError hygiene
    if (!IS_WINDOWS) {
        assert.strictEquals(
            expand("$(echo hello)", { commands: { enabled: true, allowed: ["echo"] } }),
            "hello",
        );
        assert.strictEquals(
            expand("$(echo ok world)", {
                commands: { enabled: true, allowed: [["echo", "ok"]] },
            }),
            "ok world",
        );

        let caught: unknown = null;
        try {
            expand("$(echo secret-token)", {
                commands: { enabled: true, allowed: [["echo", "safe"]] },
            });
        } catch (err) {
            caught = err;
        }
        assert.ok(caught instanceof UnpermittedCommandError);
        assert.strictEquals(caught.code, "VAEL_ENV_UNPERMITTED_COMMAND");
        assert.strictEquals(caught.command, "echo secret-token");
        assert.ok(!caught.message.includes("secret-token"));

        // 5. Non-zero exit throws exact exit code message and never leaks stdout
        let exitErr: unknown = null;
        try {
            expand("$(sh -c 'echo LEAKED; exit 7')", { commands: true });
        } catch (err) {
            exitErr = err;
        }
        assert.ok(exitErr instanceof Error);
        assert.strictEquals(exitErr.message, "Command substitution failed with exit code 7.");
        assert.ok(!exitErr.message.includes("LEAKED"));

        // 6. shell: true without allowed
        assert.strictEquals(
            expand("$(echo a && echo b)", { commands: { enabled: true, shell: true } }),
            "a\nb",
        );

        // 7. maxSize and timeout
        assert.throws(
            () => expand("$(echo 123456789)", { commands: { enabled: true, maxSize: 4 } }),
            Error,
        );
        assert.throws(
            () => expand("$(sleep 2)", { commands: { enabled: true, timeout: 40 } }),
            Error,
        );

        // 8. expandAsync with commands
        const asyncCmd = await expandAsync("hi $(echo async)", {
            commands: { enabled: true, allowed: ["echo"] },
        });
        assert.strictEquals(asyncCmd, "hi async");
    }

    // 9. Sparse commands.allowed arrays must not inherit polluted Array.prototype indices
    const proto = Array.prototype as unknown as Record<number, unknown>;
    proto[0] = "echo";
    proto[1] = "echo";
    try {
        // deno-lint-ignore no-sparse-arrays
        const sparseTop = [,];
        assert.throws(
            () => expand("$(echo hi)", { commands: { enabled: true, allowed: sparseTop as unknown as string[] } }),
            TypeError,
        );
        // deno-lint-ignore no-sparse-arrays
        const sparseInner = [["echo", ,]];
        assert.throws(
            () => expand("$(echo hi)", { commands: { enabled: true, allowed: sparseInner as unknown as string[][] } }),
            TypeError,
        );
    } finally {
        delete proto[0];
        delete proto[1];
    }
});

test("expandAsync resolves URL-like values via protocolHandler without shelling out", async () => {
    const seen: Array<[string, string]> = [];
    const result = await expandAsync("postgres://${DB_USER}:${DB_PASS}@${HOST}", {
        get: (key) => {
            if (key === "DB_USER") return "alice";
            if (key === "DB_PASS") return "op://vault/db/password";
            if (key === "HOST") return "db.internal";
            return undefined;
        },
        protocolHandler: async (url, key) => {
            seen.push([url, key]);
            return "s3cr3t";
        },
    });
    assert.strictEquals(result, "postgres://alice:s3cr3t@db.internal");
    assert.equals(seen, [["op://vault/db/password", "DB_PASS"]]);
});

test("EnvDiff renders escaped changes for every supported shell", () => {
    const diff = new EnvDiff()
        .set("APP_ENV", "a'$(unsafe)")
        .unset("OLD_VAR")
        .pathPrepend("PATH", "/opt/bin")
        .pathAppend("PATH", "/usr/local/bin");

    const bash = diff.render("bash");
    assert.ok(bash.includes("export APP_ENV='a'\"'\"'$(unsafe)'"));
    assert.ok(bash.includes("unset -v OLD_VAR"));

    assert.strictEquals(diff.render("sh"), bash);
    assert.strictEquals(diff.render("zsh"), bash);

    const fish = diff.render("fish");
    assert.ok(fish.includes("set -gx APP_ENV"));
    assert.ok(fish.includes("set -eg OLD_VAR"));

    const pwsh = diff.render("pwsh");
    assert.ok(pwsh.includes("$env:APP_ENV = 'a''$(unsafe)'"));
    assert.strictEquals(diff.render("powershell"), pwsh);

    const nu = diff.render("nushell");
    assert.ok(nu.includes(`$env.APP_ENV = "a'$(unsafe)"`));
    assert.ok(nu.includes("hide-env --ignore-errors OLD_VAR"));
    assert.strictEquals(diff.render("nu"), nu);

    assert.throws(() => new EnvDiff().set("1BAD", "v"), Error);
    let shellErr: unknown = null;
    try {
        diff.render("cmd" as "sh");
    } catch (err) {
        shellErr = err;
    }
    assert.ok(shellErr instanceof Error);
    assert.strictEquals((shellErr as { code?: string }).code, "VAEL_ENV_INVALID_SHELL");

    assert.throws(
        () => new (EnvDiff as unknown as new (arg?: unknown) => EnvDiff)(undefined),
        TypeError,
    );
});

test("invalid keys, __proto__ safety, sparse joinPath, option bounds, error codes, and Object.prototype hardening", async () => {
    for (const badKey of ["", "A=B", "A\0B"]) {
        let code = "";
        try {
            set(badKey, "x");
        } catch (err) {
            code = (err as { code?: string }).code ?? "";
        }
        assert.strictEquals(code, "VAEL_ENV_INVALID_KEY");
    }

    // __proto__ is safe on proxy and toObject() without polluting Object.prototype.
    remove("__proto__");
    try {
        assert.strictEquals(proxy["__proto__"], undefined);
        set("__proto__", "safe-value");
        const snap = toObject();
        assert.strictEquals(Object.getPrototypeOf(snap), null);
        assert.strictEquals(Object.getOwnPropertyDescriptor(snap, "__proto__")?.value, "safe-value");
        assert.strictEquals((Object.prototype as Record<string, unknown>)["__proto__"] === "safe-value", false);
    } finally {
        remove("__proto__");
    }

    // Sparse arrays must fail cleanly with TypeError without OOM.
    const sparse: string[] = [];
    sparse[1_000_000_000] = "/bin";
    assert.throws(() => joinPath(sparse), TypeError);
    assert.throws(() => joinPath(new Array(1_000_000) as string[]), TypeError);

    // Out-of-range timeout / maxSize must throw RangeError.
    for (const bad of [0, -1, 1.5, Number.MAX_SAFE_INTEGER, 86_400_001, Infinity, NaN]) {
        assert.throws(() => expand("x", { commands: { enabled: true, timeout: bad } }), RangeError);
    }
    for (const bad of [0, -1, 1.5, Number.MAX_SAFE_INTEGER, 67_108_865, Infinity, NaN]) {
        assert.throws(() => expand("x", { commands: { enabled: true, maxSize: bad } }), RangeError);
    }

    if (!IS_WINDOWS) {
        // Error codes for command failure, output too large, and timeout.
        let missingCode = "";
        try {
            expand("$(__vael_nonexistent_command_12345__)", { commands: true });
        } catch (err) {
            missingCode = (err as { code?: string }).code ?? "";
        }
        assert.strictEquals(missingCode, "VAEL_ENV_COMMAND_FAILED");

        let largeCode = "";
        try {
            expand("$(echo 123456789)", { commands: { enabled: true, maxSize: 4 } });
        } catch (err) {
            largeCode = (err as { code?: string }).code ?? "";
        }
        assert.strictEquals(largeCode, "VAEL_ENV_OUTPUT_TOO_LARGE");

        let timeoutCode = "";
        try {
            expand("$(sleep 2)", { commands: { enabled: true, timeout: 40 } });
        } catch (err) {
            timeoutCode = (err as { code?: string }).code ?? "";
        }
        assert.strictEquals(timeoutCode, "VAEL_ENV_COMMAND_TIMEOUT");

        // commands.shell: true must not evaluate JS parameter expansions in node.words before sh -c.
        let assigned = false;
        const shellOut = expand("$(echo ${SHOULD_NOT_SET:=from_js})", {
            set: () => {
                assigned = true;
            },
            commands: { enabled: true, shell: true },
        });
        assert.strictEquals(assigned, false);
        assert.strictEquals(shellOut, "from_js");
    }

    // Object.prototype.toJSON and Object.prototype.get hardening.
    const kProto = "VAEL_TEST_PROTO_HARDEN";
    cleanupKeys([kProto]);
    Object.defineProperty(Object.prototype, "toJSON", {
        configurable: true,
        value: () => ({ hijacked: true }),
    });
    Object.defineProperty(Object.prototype, "get", {
        configurable: true,
        get() {
            return () => "hijacked";
        },
    });
    try {
        merge({ [kProto]: "ok" });
        assert.strictEquals(get(kProto), "ok");
        const desc = Object.getOwnPropertyDescriptor(proxy, kProto);
        assert.strictEquals(desc?.value, "ok");
        if (!IS_WINDOWS) {
            assert.strictEquals(
                expand("$(echo safe)", { commands: { enabled: true, allowed: ["echo"] } }),
                "safe",
            );
            assert.strictEquals(
                await expandAsync("$(echo safe)", { commands: { enabled: true, allowed: ["echo"] } }),
                "safe",
            );
        }
    } finally {
        delete (Object.prototype as Record<string, unknown>).toJSON;
        delete (Object.prototype as Record<string, unknown>).get;
        cleanupKeys([kProto]);
    }
});

test("allowlisted symlinked applet preserves argv[0] on Unix (sync and async)", async () => {
    if (IS_WINDOWS) return;
    const source = ["/bin/sh", "/usr/bin/sh", "/bin/dash", "/usr/bin/dash"].find((candidate) =>
        fs.existsSync(candidate)
    );
    if (source === undefined) return;
    const tmp = fs.mkdtempSync(nodePath.join(nodeOs.tmpdir(), "vaeljs-env-applet-"));
    try {
        // The copy's basename must NOT be a name BusyBox recognizes, and
        // the symlink MUST be named "sh": on Alpine /bin/sh IS BusyBox,
        // so an arbitrarily named symlink (e.g. "my-applet") fails there
        // with "my-applet: applet not found" (exit 127), while a symlink
        // named "sh" dispatches to BusyBox's sh applet from argv[0] alone
        // (dash/bash/zsh on glibc and macOS behave the same way). The
        // canonical target must be executed, but argv[0] must stay the
        // applet symlink path.
        const applet = nodePath.join(tmp, "sh");
        // vael:os names macOS "darwin"; accept "macos" too so this branch
        // stays correct under either spelling.
        if (platform === "darwin" || platform === "macos") {
            // macOS (SIP/AMFI): copying an Apple platform-signed system
            // binary (/bin/sh) to a temp path breaks code-signing
            // execution and the child is SIGKILLed. Symlink directly to
            // the source instead: canonicalize(applet) still resolves to
            // /bin/sh (≠ applet), so argv[0] preservation is still tested.
            fs.symlinkSync(source, applet);
        } else {
            const target = nodePath.join(tmp, "multicall-bin");
            fs.copyFileSync(source, target);
            fs.chmodSync(target, 0o755);
            fs.symlinkSync(target, applet);
        }
        const commands = { enabled: true, allowed: [applet] };
        const template = `$(${applet} -c 'printf %s "$0"')`;
        assert.strictEquals(expand(template, { commands }), applet);
        assert.strictEquals(await expandAsync(template, { commands }), applet);
    } finally {
        fs.rmSync(tmp, { recursive: true, force: true });
    }
});
