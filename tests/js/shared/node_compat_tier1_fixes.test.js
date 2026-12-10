import test from "vael:test";
import assert from "vael:assert";
import fs, { Dirent, mkdtempSync, mkdirSync, rmdir, rmdirSync, writeFileSync } from "node:fs";
import { rmdir as rmdirPromise } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import constants from "node:constants";
import v8 from "node:v8";
import { Buffer } from "node:buffer";
import { createHmac, createPrivateKey, createPublicKey, createSecretKey, KeyObject } from "node:crypto";
import {
    constants as zlibConstants,
    createZstdDecompress,
    zstdCompressSync,
    zstdDecompressSync,
} from "node:zlib";

test("globalThis.Deno is hidden and chalk takes process.argv", async () => {
    assert.strictEquals(typeof globalThis.Deno, "undefined");
    const { default: process } = await import("node:process");
    const argv = globalThis.Deno ? globalThis.Deno.args : process.argv;
    assert.strictEquals(Array.isArray(argv), true);
    assert.strictEquals(argv.indexOf("--no-such-flag"), -1);
});

test("fs.Dirent is constructable and rmdir reports directory errors", async () => {
    assert.strictEquals(typeof Dirent, "function");
    class Named extends Dirent {}
    assert.strictEquals(typeof Named, "function");
    const root = mkdtempSync(join(tmpdir(), "vael-rmdir-"));
    const nested = join(root, "nested");
    mkdirSync(nested);
    writeFileSync(join(nested, "file.txt"), "x");
    let notDir = false;
    try {
        rmdirSync(join(nested, "file.txt"));
    } catch (err) {
        notDir = err && err.code === "ENOTDIR";
    }
    assert.strictEquals(notDir, true);
    let notEmpty = false;
    try {
        rmdirSync(nested);
    } catch (err) {
        notEmpty = err && err.code === "ENOTEMPTY";
    }
    assert.strictEquals(notEmpty, true);
    rmdirSync(nested, { recursive: true });
    rmdirSync(root);
    const again = mkdtempSync(join(tmpdir(), "vael-rmdir-cb-"));
    await new Promise((resolve, reject) => {
        rmdir(again, (err) => (err ? reject(err) : resolve()));
    });
    const promised = mkdtempSync(join(tmpdir(), "vael-rmdir-p-"));
    await rmdirPromise(promised);
    assert.strictEquals(fs.Dirent, Dirent);
});

test("node:constants merges errno, signals, fs, and crypto", () => {
    assert.strictEquals(typeof constants.ENOENT, "number");
    assert.strictEquals(typeof constants.SIGHUP, "number");
    assert.strictEquals(constants.F_OK, 0);
    assert.strictEquals(typeof constants.SSL_OP_NO_TLSv1_2, "number");
});

test("node:v8 snapshot flag is false and heap stats are numeric", () => {
    assert.strictEquals(v8.startupSnapshot.isBuildingSnapshot(), false);
    const stats = v8.getHeapStatistics();
    assert.strictEquals(typeof stats.used_heap_size, "number");
    assert.strictEquals(typeof stats.heap_size_limit, "number");
    v8.setFlagsFromString("--no-turbo");
    let notImplemented = false;
    try {
        v8.serialize({ a: 1 });
    } catch (err) {
        notImplemented = err && err.code === "ERR_NOT_IMPLEMENTED";
    }
    assert.strictEquals(notImplemented, true);
});

test("createSecretKey works with createHmac", () => {
    const secret = createSecretKey(new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8]));
    assert.strictEquals(secret instanceof KeyObject, true);
    assert.strictEquals(secret.type, "secret");
    const tag = createHmac("sha256", secret).update("payload").digest("hex");
    assert.strictEquals(typeof tag, "string");
    assert.strictEquals(tag.length, 64);
});

test("async_hooks.createHook is chainable on V8 and absent on Lite", async () => {
    if (Vael.engine === "vael-lite") {
        let rejected = false;
        try {
            await import("node:async_hooks");
        } catch (_err) {
            rejected = true;
        }
        assert.strictEquals(rejected, true);
        return;
    }
    const { createHook } = await import("node:async_hooks");
    const hook = createHook({ init() {} });
    assert.strictEquals(typeof hook.enable, "function");
    assert.strictEquals(hook.enable(), hook);
    assert.strictEquals(hook.disable(), hook);
    let bad = false;
    try {
        createHook({ init: "nope" });
    } catch (err) {
        bad = err && err.code === "ERR_INVALID_ARG_TYPE";
    }
    assert.strictEquals(bad, true);
});

test("createPublicKey rejects private material without echoing it", () => {
    const privatePem = "-----BEGIN PRIVATE KEY-----\nSECRET-PEM-BYTES-DO-NOT-LEAK\n-----END PRIVATE KEY-----\n";
    const publicPem = "-----BEGIN PUBLIC KEY-----\nMIIB\n-----END PUBLIC KEY-----\n";
    const privateKey = createPrivateKey(privatePem);
    assert.strictEquals(privateKey.type, "private");
    for (const input of [privatePem, privateKey]) {
        let threw = false;
        try {
            createPublicKey(input);
        } catch (err) {
            threw = err && err.code === "ERR_NOT_IMPLEMENTED";
            const message = err && typeof err.message === "string" ? err.message : "";
            assert.strictEquals(message.includes("SECRET-PEM-BYTES-DO-NOT-LEAK"), false);
            assert.strictEquals(message.includes("BEGIN PRIVATE KEY"), false);
        }
        assert.strictEquals(threw, true);
    }
    const publicKey = createPublicKey(publicPem);
    assert.strictEquals(publicKey.type, "public");
    assert.strictEquals(publicKey.asymmetricKeyType, undefined);
    const rsaPem = "-----BEGIN RSA PUBLIC KEY-----\nMIIB\n-----END RSA PUBLIC KEY-----\n";
    assert.strictEquals(createPublicKey(rsaPem).asymmetricKeyType, "rsa");
    assert.strictEquals(Object.getOwnPropertyDescriptor(Object.getPrototypeOf(publicKey), "type").set, undefined);
    let mutated = false;
    try {
        publicKey.type = "private";
        mutated = publicKey.type === "private";
    } catch (_err) {
        mutated = false;
    }
    assert.strictEquals(mutated, false);
    assert.strictEquals(publicKey.type, "public");
    let badEquals = false;
    try {
        publicKey.equals("not-a-key");
    } catch (err) {
        badEquals = err && err.code === "ERR_INVALID_ARG_TYPE";
    }
    assert.strictEquals(badEquals, true);
});

test("node:zlib zstd round-trips and exposes ZSTD_d_windowLogMax", async () => {
    assert.strictEquals(zlibConstants.ZSTD_d_windowLogMax, 100);
    const packed = zstdCompressSync("vaeljs-zstd");
    const plain = zstdDecompressSync(packed, {
        params: { [zlibConstants.ZSTD_d_windowLogMax]: 23 },
    });
    assert.strictEquals(Buffer.from(plain).toString("utf8"), "vaeljs-zstd");
    assert.strictEquals(typeof createZstdDecompress, "function");
    let windowRejected = false;
    try {
        zstdDecompressSync(packed, {
            maxOutputLength: 1024,
            params: { [zlibConstants.ZSTD_d_windowLogMax]: 31 },
        });
    } catch (err) {
        windowRejected = err && err.code === "ERR_OUT_OF_RANGE";
    }
    assert.strictEquals(windowRejected, true);
    const expanding = zstdCompressSync("x".repeat(4096));
    const stream = createZstdDecompress({ maxOutputLength: 1024 });
    const streamErr = await new Promise((resolve) => {
        stream.on("error", (err) => resolve(err));
        stream.on("end", () => resolve(null));
        stream.end(expanding);
    });
    assert.ok(streamErr, "streaming zstd decompress accepted an expanding payload");
    assert.ok(
        streamErr.code === "ERR_OUT_OF_RANGE" || streamErr.code === "EINVAL",
        `unexpected stream error code ${streamErr.code}`,
    );
});
