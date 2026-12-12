// Explicit VaelJS security & policy divergence conformance tests.
// Documents and enforces intentional differences from Node.js defaults.

import test from "vael:test";
import assert from "vael:assert";
import { Buffer } from "node:buffer";
import { spawnSync, execFileSync } from "node:child_process";
import { createHash, createHmac, pbkdf2Sync } from "node:crypto";
import { argv } from "node:process";

test("policy-divergence: child_process rejects truthy shell options with ERR_UNSUPPORTED", () => {
    for (const shell of [true, "sh", "/bin/sh", 1]) {
        const err1 = assert.throws(() => spawnSync(argv[0], ["--version"], { shell }), Error);
        assert.strictEquals(err1.code, "ERR_UNSUPPORTED");

        const err2 = assert.throws(() => execFileSync(argv[0], ["--version"], { shell }), Error);
        assert.strictEquals(err2.code, "ERR_UNSUPPORTED");
    }
});

test("policy-divergence: SHA-1 is supported only for HMAC", () => {
    for (const alg of ["md5", "sha1", "sha224", "ripemd160"]) {
        assert.throws(() => createHash(alg), Error);
        assert.throws(() => pbkdf2Sync("pw", "salt", 1, 16, alg), Error);
        if (alg !== "sha1") assert.throws(() => createHmac(alg, "secret"), Error);
    }
    // RFC 2202, test case 1.
    const tag = createHmac("sha1", new Uint8Array(20).fill(0x0b)).update("Hi There").digest("hex");
    assert.strictEquals(tag, "b617318655057264e28bc0b6fb378c8ef146be00");
    // SHA-2 family (sha256, sha384, sha512) succeeds.
    assert.strictEquals(createHash("sha256").update("abc").digest("hex").length, 64);
});

test("policy-divergence: Buffer.from('hex') fails closed on invalid or odd-length hex", () => {
    assert.throws(() => Buffer.from("abc", "hex"), TypeError);
    assert.throws(() => Buffer.from("zz", "hex"), TypeError);
    assert.throws(() => Buffer.from("00gg", "hex"), TypeError);
    assert.equals(Array.from(Buffer.from("6869", "hex")), [0x68, 0x69]);
});
