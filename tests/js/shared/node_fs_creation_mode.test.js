import test from "vael:test";
import assert from "vael:assert";
import fs, { open } from "node:fs";
import * as fsp from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { platform } from "node:process";

function callbackValue(fn, ...args) {
    return new Promise((resolve, reject) => {
        fn(...args, (err, value) => {
            if (err) reject(err);
            else resolve(value);
        });
    });
}

test("node:fs applies mode at creation in sync, callback, and promise APIs", async () => {
    const root = fs.mkdtempSync(join(tmpdir(), "vaeljs-creation-mode-"));
    const at = (...parts) => join(root, ...parts);
    const mode = (path, expected) => {
        if (platform !== "win32") assert.strictEquals(fs.statSync(path).mode & 0o777, expected);
    };
    try {
        fs.mkdirSync(at("sync"), { mode: 0o700 });
        fs.mkdirSync(at("numeric"), 0o700);
        await callbackValue(fs.mkdir, at("callback", "nested"), { mode: "700", recursive: true });
        await fsp.mkdir(at("promise", "nested"), { mode: "0700", recursive: true });
        for (const path of [
            at("sync"), at("numeric"), at("callback"), at("callback", "nested"),
            at("promise"), at("promise", "nested"),
        ]) mode(path, 0o700);

        fs.writeFileSync(at("write-sync"), "x", { mode: "600" });
        fs.appendFileSync(at("append-sync"), "x", { mode: 0o600 });
        fs.closeSync(fs.openSync(at("open-sync"), "wx", "0600"));
        await callbackValue(fs.writeFile, at("write-callback"), "x", { mode: "0600" });
        await callbackValue(fs.appendFile, at("append-callback"), "x", { mode: 0o600 });
        fs.closeSync(await callbackValue(open, at("open-callback"), "wx", "600"));
        fs.closeSync(await callbackValue(open, at("open-callback")));
        fs.closeSync(await callbackValue(open, at("open-callback"), "r"));
        await fsp.writeFile(at("write-promise"), "x", { mode: "600" });
        await fsp.appendFile(at("append-promise"), "x", { mode: 0o600 });
        await (await fsp.open(at("open-promise"), "wx", 0o600)).close();

        for (const api of ["write", "append", "open"]) {
            for (const variant of ["sync", "callback", "promise"]) {
                mode(at(`${api}-${variant}`), 0o600);
            }
        }

        const existing = at("write-sync");
        if (platform !== "win32") fs.chmodSync(existing, 0o644);
        fs.writeFileSync(existing, "first", { mode: 0o600 });
        mode(existing, 0o644);
        fs.appendFileSync(existing, "second", { mode: 0o600 });
        mode(existing, 0o644);
        assert.strictEquals(fs.readFileSync(existing, "utf8"), "firstsecond");
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test("node:fs rejects invalid modes before creating files or directories", async () => {
    const root = fs.mkdtempSync(join(tmpdir(), "vaeljs-creation-validation-"));
    const target = join(root, "invalid");
    try {
        for (const [mode, code] of [
            [NaN, "ERR_OUT_OF_RANGE"],
            [-1, "ERR_OUT_OF_RANGE"],
            [1.5, "ERR_OUT_OF_RANGE"],
            [0x100000000, "ERR_OUT_OF_RANGE"],
            ["40000000000", "ERR_OUT_OF_RANGE"],
            ["600x", "ERR_INVALID_ARG_VALUE"],
            ["600\n", "ERR_INVALID_ARG_VALUE"],
            [true, "ERR_INVALID_ARG_TYPE"],
        ]) {
            for (const action of [
                () => fs.mkdirSync(target, { mode }),
                () => fs.writeFileSync(target, "x", { mode }),
                () => fs.openSync(target, "wx", mode),
                () => callbackValue(fs.appendFile, target, "x", { mode }),
                () => callbackValue(open, target, "wx", mode),
                () => fsp.mkdir(target, { mode }),
                () => fsp.writeFile(target, "x", { mode }),
                () => fsp.open(target, "wx", mode),
            ]) {
                let error;
                try { await action(); } catch (caught) { error = caught; }
                assert.strictEquals(error?.code, code);
                assert.strictEquals(fs.existsSync(target), false);
            }
        }
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});
