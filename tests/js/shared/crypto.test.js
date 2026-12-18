import test from "vael:test";
import assert from "vael:assert";
import * as cryptoNs from "vael:crypto";
import {
    bcryptHash,
    bcryptHashAsync,
    bcryptVerify,
    bcryptVerifyAsync,
    blake2b,
    blake2s,
    blake3,
    blake3DeriveKey,
    blake3Keyed,
    createDecryptor,
    createEncryptor,
    createHash,
    createHmac,
    decrypt,
    encrypt,
    generateEnvelopeKey,
    hashAsync,
    hmacAsync,
    hmacVerify,
    hmacVerifyAsync,
    pbkdf2,
    pbkdf2Async,
    randomBytes,
    randomInt,
    scrypt,
    scryptAsync,
    shamirCombine,
    shamirCombineAsync,
    shamirSplit,
    shamirSplitAsync,
    timingSafeEqual,
} from "vael:crypto";

const SYNC_EXPORTS = [
    "bcryptHash",
    "bcryptVerify",
    "blake2b",
    "blake2s",
    "blake3",
    "blake3DeriveKey",
    "blake3Keyed",
    "createDecryptor",
    "createEncryptor",
    "createHash",
    "createHmac",
    "decrypt",
    "encrypt",
    "generateEnvelopeKey",
    "hmacVerify",
    "pbkdf2",
    "randomBytes",
    "randomInt",
    "scrypt",
    "shamirCombine",
    "shamirSplit",
    "timingSafeEqual",
];

const ASYNC_EXPORTS = [
    "bcryptHashAsync",
    "bcryptVerifyAsync",
    "hashAsync",
    "hmacAsync",
    "hmacVerifyAsync",
    "pbkdf2Async",
    "scryptAsync",
    "shamirCombineAsync",
    "shamirSplitAsync",
];

const ALL_EXPORTS = [...SYNC_EXPORTS, ...ASYNC_EXPORTS].sort();

function fromHex(text) {
    const out = new Uint8Array(text.length / 2);
    for (let i = 0; i < out.length; i += 1) {
        out[i] = Number.parseInt(text.slice(i * 2, i * 2 + 2), 16);
    }
    return out;
}

function toHex(bytes) {
    let out = "";
    for (let i = 0; i < bytes.length; i += 1) {
        out += bytes[i].toString(16).padStart(2, "0");
    }
    return out;
}

function expectCryptoError(fn, expectedCode) {
    let caught = null;
    try {
        fn();
    } catch (error) {
        caught = error;
    }
    assert.ok(caught instanceof Error, `expected Error (${expectedCode})`);
    assert.strictEquals(caught.code, expectedCode);
}

test("vael:crypto exposes frozen module and identical synchronous function references", async () => {
    const list = Vael.getBuiltInModulesList();
    assert.ok(list.includes("vael:crypto"), "vael:crypto missing from Vael.getBuiltInModulesList()");
    assert.ok(!list.includes("crypto"), "bare crypto must not be listed");
    assert.strictEquals(Vael.getBuiltInModule("crypto"), undefined);

    const reg = Vael.getBuiltInModule("vael:crypto");
    assert.ok(reg !== undefined && typeof reg === "object" && reg !== null);
    assert.strictEquals(Vael.getBuiltInModule("vael:crypto"), reg);
    assert.strictEquals(Object.isFrozen(reg), true);
    assert.ok(cryptoNs !== reg, "module namespace must be distinct from registry");

    const dyn = await import("vael:crypto");
    assert.strictEquals(dyn, cryptoNs);
    assert.ok(!("default" in cryptoNs), "vael:crypto must not have a default export");
    assert.ok(!("generateKey" in reg) && !("generateKey" in cryptoNs));

    const namedMap = {
        bcryptHash,
        bcryptHashAsync,
        bcryptVerify,
        bcryptVerifyAsync,
        blake2b,
        blake2s,
        blake3,
        blake3DeriveKey,
        blake3Keyed,
        createDecryptor,
        createEncryptor,
        createHash,
        createHmac,
        decrypt,
        encrypt,
        generateEnvelopeKey,
        hashAsync,
        hmacAsync,
        hmacVerify,
        hmacVerifyAsync,
        pbkdf2,
        pbkdf2Async,
        randomBytes,
        randomInt,
        scrypt,
        scryptAsync,
        shamirCombine,
        shamirCombineAsync,
        shamirSplit,
        shamirSplitAsync,
        timingSafeEqual,
    };

    assert.equals(Object.keys(reg).sort(), ALL_EXPORTS);
    assert.equals(Object.keys(cryptoNs).sort(), ALL_EXPORTS);

    for (const name of ALL_EXPORTS) {
        assert.strictEquals(typeof reg[name], "function", `${name} missing`);
        assert.strictEquals(cryptoNs[name], reg[name], `${name} namespace identity mismatch`);
        assert.strictEquals(dyn[name], reg[name], `${name} dynamic import identity mismatch`);
        assert.strictEquals(namedMap[name], reg[name], `${name} named import identity mismatch`);
    }
});

test("generateEnvelopeKey, randomBytes, encrypt, and decrypt roundtrip and reject tampering", () => {
    const key = generateEnvelopeKey();
    assert.ok(key instanceof Uint8Array);
    assert.strictEquals(key.length, 32);
    assert.strictEquals(typeof key.then, "undefined");

    const r0 = randomBytes(0);
    assert.ok(r0 instanceof Uint8Array && r0.length === 0);
    const rNeg0 = randomBytes(-0);
    assert.strictEquals(rNeg0.length, 0);
    const r32a = randomBytes(32);
    const r32b = randomBytes(32);
    assert.strictEquals(r32a.length, 32);
    assert.notEquals(toHex(r32a), toHex(r32b));

    const plaintext = Uint8Array.from([0, 1, 2, 0x80, 0xff, 42]);
    const aad = Uint8Array.from([0x61, 0x61, 0x64]);
    const env = encrypt(key, plaintext, aad);
    assert.ok(env instanceof Uint8Array);
    assert.strictEquals(env.length, plaintext.length + 34);

    const out = decrypt(key, env, aad);
    assert.equals(Array.from(out), Array.from(plaintext));
    assert.ok(out.buffer !== plaintext.buffer && out.buffer !== env.buffer);

    // Tampered tag, wrong AAD, wrong key, malformed header, bad key length
    const badTag = env.slice();
    badTag[badTag.length - 1] ^= 0x01;
    expectCryptoError(() => decrypt(key, badTag, aad), "VAEL_CRYPTO_AUTH");
    expectCryptoError(() => decrypt(key, env, Uint8Array.from([1])), "VAEL_CRYPTO_AUTH");
    expectCryptoError(() => decrypt(generateEnvelopeKey(), env, aad), "VAEL_CRYPTO_AUTH");
    expectCryptoError(() => decrypt(key, env.slice(0, 10)), "VAEL_CRYPTO_FORMAT");
    expectCryptoError(() => encrypt(new Uint8Array(31), plaintext), "VAEL_CRYPTO_KEY");
    expectCryptoError(() => decrypt(new Uint8Array(31), env), "VAEL_CRYPTO_KEY");

    // Validation errors
    assert.throws(() => generateEnvelopeKey(1), TypeError);
    assert.throws(() => randomBytes(), TypeError);
    assert.throws(() => randomBytes("4"), TypeError);
    assert.throws(() => randomBytes(-1), RangeError);
    assert.throws(() => randomBytes(1.5), RangeError);
    assert.throws(() => randomBytes(Number.NaN), RangeError);
    // The documented randomBytes ceiling is 64 MiB (audit batch 5B-1 raised
    // it from 8 MiB for Node parity).
    assert.throws(() => randomBytes(64 * 1024 * 1024 + 1), RangeError);
    assert.throws(() => encrypt(key), TypeError);
    assert.throws(() => encrypt(key, "not-u8"), TypeError);
    assert.throws(() => decrypt(key, env, "not-u8"), TypeError);
});

test("createEncryptor and createDecryptor support AES-256-CBC and AES-256-GCM", () => {
    const cbcKey = fromHex("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f");
    const cbcIv = fromHex("101112131415161718191a1b1c1d1e1f");
    const cbcPlain = fromHex("6e656f6a73206369706865722063626320696e7465726f70");
    const cbcExpected = "5226084e220371598b38cb20eaa1b85c2ff1b252517261b6f0054232236daa85";

    const enc = createEncryptor("aes-256-cbc", cbcKey, cbcIv);
    try {
        const up = enc.update(cbcPlain.subarray(0, 5));
        assert.strictEquals(up, enc);
        enc.update(cbcPlain.subarray(5));
        const ct = enc.final();
        assert.strictEquals(toHex(ct), cbcExpected);
        expectCryptoError(() => enc.update(new Uint8Array(1)), "VAEL_CRYPTO_STATE");
        expectCryptoError(() => enc.final(), "VAEL_CRYPTO_STATE");
        expectCryptoError(() => enc.setAAD(new Uint8Array(1)), "VAEL_CRYPTO_STATE");
    } finally {
        enc.close();
        enc.dispose();
    }
    expectCryptoError(() => enc.final(), "VAEL_CRYPTO_CLOSED");

    const dec = createDecryptor("AES-256-CBC", cbcKey, cbcIv);
    try {
        dec.update(fromHex(cbcExpected));
        assert.strictEquals(toHex(dec.final()), toHex(cbcPlain));
    } finally {
        dec.close();
    }

    // CBC no-padding option
    const block = new Uint8Array(16).fill(0x41);
    const npEnc = createEncryptor("aes-256-cbc", cbcKey, cbcIv, { padding: false });
    let npCt;
    try {
        npEnc.update(block);
        npCt = npEnc.final();
        assert.strictEquals(npCt.length, 16);
    } finally {
        npEnc.close();
    }
    const npDec = createDecryptor("aes-256-cbc", cbcKey, cbcIv);
    try {
        npDec.setAutoPadding(false);
        npDec.update(npCt);
        assert.equals(Array.from(npDec.final()), Array.from(block));
    } finally {
        npDec.close();
    }

    // AES-256-GCM with AAD and authTag
    const gcmIv = fromHex("a1b2c3d4e5f60718293a4b5c");
    const gcmAad = fromHex("6e656f6a732d6369706865722d636f6e74657874");
    const gcmPlain = fromHex("6e656f6a73206369706865722067636d20696e7465726f70");
    const gcmExpectedCt = "6c430e93ec1204a1c46d5cf416133f6de7b2cdaa473a24a1";
    const gcmExpectedTag = "9ea6507bfbc87455b1f24edc000cc662";

    const gcmEnc = createEncryptor("aes-256-gcm", cbcKey, gcmIv);
    let gcmCt;
    let gcmTag;
    try {
        assert.strictEquals(gcmEnc.setAAD(gcmAad), gcmEnc);
        expectCryptoError(() => gcmEnc.getAuthTag(), "VAEL_CRYPTO_STATE");
        gcmEnc.update(gcmPlain);
        gcmCt = gcmEnc.final();
        gcmTag = gcmEnc.getAuthTag();
        assert.strictEquals(toHex(gcmCt), gcmExpectedCt);
        assert.strictEquals(toHex(gcmTag), gcmExpectedTag);
    } finally {
        gcmEnc.close();
    }

    const gcmDec = createDecryptor("aes-256-gcm", cbcKey, gcmIv);
    try {
        assert.strictEquals(gcmDec.setAAD(gcmAad), gcmDec);
        assert.strictEquals(gcmDec.setAuthTag(gcmTag), gcmDec);
        gcmDec.update(gcmCt);
        assert.strictEquals(toHex(gcmDec.final()), toHex(gcmPlain));
    } finally {
        gcmDec.close();
    }

    // Tampered GCM tag & missing tag & unsupported methods
    const badGcm = createDecryptor("aes-256-gcm", cbcKey, gcmIv);
    try {
        const wrongTag = gcmTag.slice();
        wrongTag[0] ^= 0xff;
        badGcm.setAAD(gcmAad);
        badGcm.setAuthTag(wrongTag);
        badGcm.update(gcmCt);
        expectCryptoError(() => badGcm.final(), "VAEL_CRYPTO_AUTH");
    } finally {
        badGcm.close();
    }

    const noTag = createDecryptor("aes-256-gcm", cbcKey, gcmIv);
    try {
        noTag.update(gcmCt);
        expectCryptoError(() => noTag.final(), "VAEL_CRYPTO_TAG");
    } finally {
        noTag.close();
    }

    expectCryptoError(() => createEncryptor("aes-128-cbc", cbcKey, cbcIv), "VAEL_CRYPTO_ALGORITHM");
    expectCryptoError(() => createEncryptor("aes-256-cbc", new Uint8Array(16), cbcIv), "VAEL_CRYPTO_KEY");
    expectCryptoError(() => createEncryptor("aes-256-cbc", cbcKey, new Uint8Array(12)), "VAEL_CRYPTO_IV");
    expectCryptoError(() => createEncryptor("aes-256-gcm", cbcKey, new Uint8Array(16)), "VAEL_CRYPTO_IV");
    assert.throws(() => createEncryptor("aes-256-gcm", cbcKey, gcmIv, { padding: false }), TypeError);
    assert.throws(() => createEncryptor("aes-256-cbc", cbcKey, cbcIv, { unknown: true }), TypeError);

    const CipherCtor = Object.getPrototypeOf(enc).constructor;
    assert.strictEquals(CipherCtor.name, "Cipher");
    assert.throws(() => new CipherCtor(), TypeError);
});

test("createHash and createHmac support sha256/sha384/sha512 and all encodings", () => {
    const sha256Abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    const sha384Abc =
        "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7";
    const sha512Abc =
        "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f";

    assert.strictEquals(createHash("sha256").update("abc").digest("hex"), sha256Abc);
    assert.strictEquals(createHash("SHA384").update("abc").digest("hex"), sha384Abc);
    assert.strictEquals(createHash("sha512").update("abc").digest("hex"), sha512Abc);

    // Incremental + encodings
    const h = createHash("sha256");
    assert.strictEquals(h.update("a").update("bc", "utf8"), h);
    assert.throws(() => h.digest("bogus"), TypeError); // does not consume state
    assert.strictEquals(h.digest("base64"), "ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=");

    assert.strictEquals(
        createHash("sha256").update("abc").digest("base64url"),
        "ungWv48Bz-pBQUDeXa4iI7ADYaOWF3qctBD_YfIAFa0",
    );

    const raw = createHash("sha256").update("abc").digest();
    const latin1 = createHash("sha256").update("abc").digest("latin1");
    const binary = createHash("sha256").update("abc").digest("binary");
    assert.ok(raw instanceof Uint8Array && raw.length === 32);
    assert.strictEquals(latin1.length, 32);
    assert.strictEquals(binary, latin1);
    for (let i = 0; i < raw.length; i += 1) {
        assert.strictEquals(latin1.charCodeAt(i), raw[i]);
    }

    // UTF-8 lone surrogate replacement parity
    assert.strictEquals(
        createHash("sha256").update("\ud800").digest("hex"),
        createHash("sha256").update(Uint8Array.from([0xef, 0xbf, 0xbd])).digest("hex"),
    );

    // RFC 4231 HMAC-SHA256 vector
    assert.strictEquals(
        createHmac("sha256", "Jefe").update("what do ya want for nothing?").digest("hex"),
        "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
    );
    assert.strictEquals(
        createHmac("sha256", Uint8Array.from([0x4a, 0x65, 0x66, 0x65]))
            .update(Uint8Array.from([0x77, 0x68, 0x61, 0x74]))
            .digest("hex"),
        createHmac("sha256", "Jefe").update("what").digest("hex"),
    );

    // Lifecycle & errors
    expectCryptoError(() => createHash("sha1"), "VAEL_CRYPTO_ALGORITHM");
    expectCryptoError(() => createHmac("md5", "k"), "VAEL_CRYPTO_ALGORITHM");
    expectCryptoError(() => h.digest("hex"), "VAEL_CRYPTO_DIGESTED");
    expectCryptoError(() => h.update("x"), "VAEL_CRYPTO_DIGESTED");

    const closable = createHash("sha256");
    closable.close();
    closable.dispose();
    expectCryptoError(() => closable.update("a"), "VAEL_CRYPTO_CLOSED");
    expectCryptoError(() => closable.digest("hex"), "VAEL_CRYPTO_CLOSED");

    const HashCtor = Object.getPrototypeOf(closable).constructor;
    assert.strictEquals(HashCtor.name, "Hash");
    assert.throws(() => new HashCtor(), TypeError);
    assert.throws(() => createHash("sha256").update(new Uint8Array([1]), "utf8"), TypeError);
});

test("pbkdf2, bcryptHash, and bcryptVerify match vectors and validate bounds", async () => {
    assert.strictEquals(
        toHex(pbkdf2("sha256", "passwd", "salt", 1, 64)),
        "55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc49ca9cccf179b645991664b39d77ef317c71b845b1e30bd509112041d3a19783",
    );
    assert.strictEquals(
        toHex(
            pbkdf2(
                "sha256",
                Uint8Array.from([0, 255, 112, 97, 115, 115]),
                Uint8Array.from([0, 115, 97, 108, 116, 255]),
                2,
                32,
            ),
        ),
        "60d38d8523b876fa767fb807eec4c919d8c75512bb89ad7954bc0328812eb4cc",
    );

    expectCryptoError(() => pbkdf2("sha1", "p", "s", 1, 16), "VAEL_CRYPTO_ALGORITHM");
    assert.throws(() => pbkdf2("sha256", "p", "s", 0, 16), RangeError);
    // Documented vael:crypto PBKDF2 ceilings: 1,000,000 iterations and
    // 1,024 output bytes, distinct from node:crypto's larger limits.
    assert.throws(() => pbkdf2("sha256", "p", "s", 1000001, 16), RangeError);
    await assert.rejects(() => pbkdf2Async("sha256", "p", "s", 1000001, 16), RangeError);
    assert.throws(() => pbkdf2("sha256", "p", "s", 1, 0), RangeError);
    assert.throws(() => pbkdf2("sha256", "p", "s", 1, 1025), RangeError);
    await assert.rejects(() => pbkdf2Async("sha256", "p", "s", 1, 1025), RangeError);
    const syncMax = pbkdf2("sha256", "p", "s", 1, 1024);
    assert.ok(syncMax instanceof Uint8Array);
    assert.strictEquals(syncMax.length, 1024);
    const asyncMax = await pbkdf2Async("sha256", "p", "s", 1, 1024);
    assert.ok(asyncMax instanceof Uint8Array);
    assert.strictEquals(asyncMax.length, 1024);

    const hash = bcryptHash("pässwörd\0", 4);
    assert.ok(hash.startsWith("$2b$04$") && hash.length === 60);
    assert.strictEquals(bcryptVerify("pässwörd\0", hash), true);
    assert.strictEquals(bcryptVerify("wrong", hash), false);
    assert.strictEquals(bcryptVerify(new Uint8Array(73).fill(97), hash), false);
    assert.strictEquals(
        bcryptVerify("password", "$2y$04$10NU4r76Q4nBoXH7Sw4RKu9LjsXUslmRavZFzvlPUCYI3Hkl4xX/W"),
        true,
    );
    assert.strictEquals(
        bcryptVerify("allmine", "$2x$10$XajjQvNhvvRt5GSeFk1xFeyqRrsxkhBkUiQeg0dt.wU1qD4aFDcga"),
        false,
    );

    expectCryptoError(() => bcryptHash("a".repeat(73), 4), "VAEL_CRYPTO_LIMIT");
    assert.throws(() => bcryptHash("pw", 3), RangeError);
    assert.throws(() => bcryptHash("pw", 17), RangeError);
    assert.throws(() => bcryptVerify("pw", 123), TypeError);
});

test("shamirSplit and shamirCombine split, reconstruct, and enforce validation", () => {
    const plab = shamirCombine([
        { index: 1, value: Uint8Array.of(0x51) },
        { index: 2, value: Uint8Array.of(0x64) },
    ]);
    assert.equals(Array.from(plab), [0x42]);

    const secret = Uint8Array.from([0, 1, 2, 0, 255, 128, 7]);
    const shares = shamirSplit(secret, 3, 5);
    assert.strictEquals(shares.length, 5);
    for (let i = 0; i < shares.length; i += 1) {
        assert.strictEquals(shares[i].index, i + 1);
        assert.ok(shares[i].value instanceof Uint8Array);
        assert.strictEquals(shares[i].value.length, secret.length);
        assert.strictEquals(Object.isFrozen(shares[i]), true);
    }

    assert.equals(Array.from(shamirCombine([shares[0], shares[2], shares[4]], 3)), Array.from(secret));
    assert.throws(() => shamirCombine([shares[0], shares[1]], 3), RangeError);
    assert.throws(() => shamirSplit(new Uint8Array(0), 2, 3), RangeError);
    assert.throws(() => shamirSplit(secret, 3, 2), RangeError);

    expectCryptoError(
        () => shamirCombine([shares[0], { index: 1, value: shares[1].value }]),
        "VAEL_CRYPTO_SHAMIR_DUPLICATE",
    );
    expectCryptoError(
        () => shamirCombine([shares[0], { index: 2, value: Uint8Array.of(1) }]),
        "VAEL_CRYPTO_SHAMIR_LENGTH",
    );
});

test("Uint8Array RAB views, detached buffers, and hostile prototypes are handled safely", () => {
    const key = generateEnvelopeKey();
    const rab = new ArrayBuffer(4, { maxByteLength: 16 });
    const tracked = new Uint8Array(rab);
    tracked.set([10, 20, 30, 40]);

    // Grown tracking view
    rab.resize(8);
    tracked.set([50, 60, 70, 80], 4);
    const envGrow = encrypt(key, tracked);
    assert.equals(Array.from(decrypt(key, envGrow)), [10, 20, 30, 40, 50, 60, 70, 80]);
    assert.strictEquals(
        createHash("sha256").update(tracked).digest("hex"),
        createHash("sha256").update(Uint8Array.from([10, 20, 30, 40, 50, 60, 70, 80])).digest("hex"),
    );

    // Shrunk tracking view
    rab.resize(2);
    const envShrink = encrypt(key, tracked);
    assert.equals(Array.from(decrypt(key, envShrink)), [10, 20]);

    // Valid empty view at exact end offset
    const validEmpty = new Uint8Array(rab, 2);
    const envEmpty = encrypt(key, validEmpty);
    assert.equals(Array.from(decrypt(key, envEmpty)), []);

    // A fixed view shrunk out of bounds is rejected on both engines.
    rab.resize(8);
    const oob = new Uint8Array(rab, 4, 4);
    rab.resize(2);
    expectCryptoError(() => encrypt(key, oob), "VAEL_CRYPTO_DETACHED");

    // Detached Uint8Array throws VAEL_CRYPTO_DETACHED across operations
    const ab = new ArrayBuffer(8);
    const detached = new Uint8Array(ab);
    ab.transfer();
    expectCryptoError(() => encrypt(key, detached), "VAEL_CRYPTO_DETACHED");
    expectCryptoError(() => decrypt(key, detached), "VAEL_CRYPTO_DETACHED");
    expectCryptoError(() => createHash("sha256").update(detached), "VAEL_CRYPTO_DETACHED");
    expectCryptoError(() => pbkdf2("sha256", detached, "s", 1, 16), "VAEL_CRYPTO_DETACHED");
    expectCryptoError(() => bcryptHash(detached, 4), "VAEL_CRYPTO_DETACHED");
    expectCryptoError(() => shamirSplit(detached, 2, 3), "VAEL_CRYPTO_DETACHED");

    // Hostile Error.prototype.code & Object.prototype.code cannot hijack coded errors
    const origErrCode = Object.getOwnPropertyDescriptor(Error.prototype, "code");
    const origObjCode = Object.getOwnPropertyDescriptor(Object.prototype, "code");
    let traps = 0;
    try {
        Object.defineProperty(Error.prototype, "code", {
            configurable: true,
            set() {
                traps += 1;
            },
            get() {
                return "HIJACKED";
            },
        });
        Object.defineProperty(Object.prototype, "code", {
            configurable: true,
            set() {
                traps += 1;
            },
        });
        expectCryptoError(() => createHash("sha1"), "VAEL_CRYPTO_ALGORITHM");
        expectCryptoError(() => encrypt(new Uint8Array(1), new Uint8Array(1)), "VAEL_CRYPTO_KEY");
        assert.strictEquals(traps, 0);
    } finally {
        if (origErrCode) Object.defineProperty(Error.prototype, "code", origErrCode);
        else delete Error.prototype.code;
        if (origObjCode) Object.defineProperty(Object.prototype, "code", origObjCode);
        else delete Object.prototype.code;
    }
});

test("regression guards: verify length >60, huge shamir array, Object.prototype setters, invalid receivers, and SharedArrayBuffer", async () => {
    // 1. bcryptVerify with hash length != 60 returns false cleanly with no dangling exception
    assert.strictEquals(bcryptVerify("pw", "x".repeat(61)), false);
    const fsMod = await import("vael:fs");
    assert.strictEquals(typeof fsMod.readTextFile, "function");

    // 2. shamirCombine rejects arrays with length >= 2^31 cleanly without panicking
    const huge = [];
    huge.length = 0x80000000;
    assert.throws(() => shamirCombine(huge), RangeError);

    // 3. Object.prototype setters cannot observe or hijack created Cipher/Hash methods
    const origUpdate = Object.getOwnPropertyDescriptor(Object.prototype, "update");
    let setterFired = 0;
    try {
        Object.defineProperty(Object.prototype, "update", {
            configurable: true,
            set() {
                setterFired += 1;
            },
        });
        const h = createHash("sha256");
        const key = generateEnvelopeKey();
        const enc = createEncryptor("aes-256-gcm", key, randomBytes(12));
        assert.strictEquals(setterFired, 0);
        h.close();
        enc.close();
    } finally {
        if (origUpdate) Object.defineProperty(Object.prototype, "update", origUpdate);
        else delete Object.prototype.update;
    }

    // 4. Unforgeable receiver branding rejects spoofed `this` with TypeError
    const key = generateEnvelopeKey();
    const enc = createEncryptor("aes-256-gcm", key, randomBytes(12));
    const h = createHash("sha256");
    try {
        assert.throws(() => enc.update.call({}, new Uint8Array(1)), TypeError);
        assert.throws(() => enc.update.call(null, new Uint8Array(1)), TypeError);
        assert.throws(() => enc.update.call(Object.create(enc), new Uint8Array(1)), TypeError);
        assert.throws(() => enc.update.call(h, new Uint8Array(1)), TypeError);
        assert.throws(() => h.digest.call(null), TypeError);
        assert.throws(() => h.digest.call({}), TypeError);
        assert.throws(() => h.digest.call(Object.create(h)), TypeError);
        assert.throws(() => h.digest.call(enc), TypeError);
    } finally {
        enc.close();
        h.close();
    }

    // 5. SharedArrayBuffer-backed inputs are rejected cleanly in Shamir split & combine
    const sab = new SharedArrayBuffer(4);
    const sharedView = new Uint8Array(sab);
    sharedView.set([1, 2, 3, 4]);
    expectCryptoError(() => shamirSplit(sharedView, 2, 3), "VAEL_CRYPTO_SHAMIR_SHARED");
    const shares = shamirSplit(Uint8Array.of(1, 2, 3, 4), 2, 3);
    expectCryptoError(
        () => shamirCombine([shares[0], { index: shares[1].index, value: sharedView }]),
        "VAEL_CRYPTO_SHAMIR_SHARED",
    );
});

function utf8Bytes(text) {
    const bytes = new Uint8Array(text.length);
    for (let i = 0; i < text.length; i += 1) {
        bytes[i] = text.charCodeAt(i);
    }
    return bytes;
}

test("blake3, blake3Keyed, blake3DeriveKey, blake2b, and blake2s match official vectors", () => {
    // Official BLAKE3 unkeyed vectors
    const blake3Empty32 = "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262";
    const blake3Empty64 =
        "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262e00f03e7b69af26b7faaf09fcd333050338ddfe085b8cc869ca98b206c08243a";
    const blake3Abc32 = "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85";
    const blake3Abc64 =
        "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d851fb250ae7393f5d02813b65d521a0d492d9ba09cf7ce7f4cffd900f23374bf0b";

    const b3Empty = blake3("");
    assert.ok(b3Empty instanceof Uint8Array);
    assert.strictEquals(b3Empty.length, 32);
    assert.strictEquals(toHex(b3Empty), blake3Empty32);
    assert.strictEquals(toHex(blake3(new Uint8Array(0))), blake3Empty32);
    assert.strictEquals(toHex(blake3("abc")), blake3Abc32);
    assert.strictEquals(toHex(blake3(utf8Bytes("abc"))), blake3Abc32);

    const b3Xof = blake3("", { outputLength: 64 });
    assert.strictEquals(b3Xof.length, 64);
    assert.strictEquals(toHex(b3Xof), blake3Empty64);
    assert.strictEquals(toHex(blake3("abc", { outputLength: 64 })), blake3Abc64);

    assert.throws(() => blake3("abc", { outputLength: 0 }), RangeError);
    assert.throws(() => blake3("abc", { outputLength: 65537 }), RangeError);

    // Official BLAKE3 keyed vector (32-byte key: "whats the Elvish word for friend")
    const elvishKey = utf8Bytes("whats the Elvish word for friend");
    assert.strictEquals(elvishKey.length, 32);
    assert.strictEquals(
        toHex(blake3Keyed(elvishKey, "")),
        "92b2b75604ed3c761f9d6f62392c8a9227ad0ea3f09573e783f1498a4ed60d26",
    );
    assert.strictEquals(
        toHex(blake3Keyed(elvishKey, "", { outputLength: 64 })),
        "92b2b75604ed3c761f9d6f62392c8a9227ad0ea3f09573e783f1498a4ed60d26b18171a2f22a4b94822c701f107153dba24918c4bae4d2945c20ece13387627d",
    );
    expectCryptoError(() => blake3Keyed(new Uint8Array(0), "abc"), "VAEL_CRYPTO_KEY");
    expectCryptoError(() => blake3Keyed(new Uint8Array(31), "abc"), "VAEL_CRYPTO_KEY");
    expectCryptoError(() => blake3Keyed(new Uint8Array(33), "abc"), "VAEL_CRYPTO_KEY");
    assert.throws(() => blake3Keyed(elvishKey, "abc", { outputLength: 0 }), RangeError);

    // Official BLAKE3 derive-key vector
    const b3Context = "BLAKE3 2019-12-27 16:29:52 test vectors context";
    assert.strictEquals(
        toHex(blake3DeriveKey(b3Context, "")),
        "2cc39783c223154fea8dfb7c1b1660f2ac2dcbd1c1de8277b0b0dd39b7e50d7d",
    );
    assert.strictEquals(
        toHex(blake3DeriveKey(b3Context, "", { outputLength: 64 })),
        "2cc39783c223154fea8dfb7c1b1660f2ac2dcbd1c1de8277b0b0dd39b7e50d7d905630c8be290dfcf3e6842f13bddd573c098c3f17361f1f206b8cad9d088aa4",
    );
    assert.throws(() => blake3DeriveKey(b3Context, "", { outputLength: 0 }), RangeError);

    // Official RFC 7693 BLAKE2b vectors (default 64, variable outputLength 32, and keyed)
    const b2bEmpty64 =
        "786a02f742015903c6c6fd852552d272912f4740e15847618a86e217f71f5419d25e1031afee585313896444934eb04b903a685b1448b755d56f701afe9be2ce";
    const b2bAbc64 =
        "ba80a53f981c4d0d6a2797b69f12f6e94c212f14685ac4b74b12bb6fdbffa2d17d87c5392aab792dc252d5de4533cc9518d38aa8dbf1925ab92386edd4009923";
    assert.strictEquals(toHex(blake2b("")), b2bEmpty64);
    assert.strictEquals(toHex(blake2b("abc")), b2bAbc64);
    assert.strictEquals(
        toHex(blake2b("", { outputLength: 32 })),
        "0e5751c026e543b2e8ab2eb06099daa1d1e5df47778f7787faab45cdf12fe3a8",
    );
    assert.strictEquals(
        toHex(blake2b("abc", { outputLength: 32 })),
        "bddd813c634239723171ef3fee98579b94964e3bb1cb3e427262c8c068d52319",
    );
    assert.strictEquals(
        toHex(blake2b("abc", { key: new Uint8Array(0) })),
        b2bAbc64,
    );
    assert.strictEquals(
        toHex(blake2b("hello blake2b", { key: utf8Bytes("secret-key"), outputLength: 32 })),
        "8eda83f2d50d176e33cecba8ef8f6122e3ef632665eba00f888336f406c0f0e2",
    );
    assert.throws(() => blake2b("abc", { outputLength: 0 }), RangeError);
    assert.throws(() => blake2b("abc", { outputLength: 65 }), RangeError);
    expectCryptoError(() => blake2b("abc", { key: new Uint8Array(65) }), "VAEL_CRYPTO_KEY");

    // Official RFC 7693 BLAKE2s vectors (default 32, outputLength 16, and keyed)
    assert.strictEquals(
        toHex(blake2s("")),
        "69217a3079908094e11121d042354a7c1f55b6482ca1a51e1b250dfd1ed0eef9",
    );
    assert.strictEquals(
        toHex(blake2s("abc")),
        "508c5e8c327c14e2e1a72ba34eeb452f37458b209ed63a294d999b4c86675982",
    );
    assert.strictEquals(
        toHex(blake2s("", { outputLength: 16 })),
        "64550d6ffe2c0a01a14aba1eade0200c",
    );
    assert.strictEquals(
        toHex(blake2s("hello blake2s", { key: utf8Bytes("secret-key"), outputLength: 20 })),
        "cea6908e122bf1f2f42e9e1facd9dbc9d65bb0df",
    );
    assert.throws(() => blake2s("abc", { outputLength: 0 }), RangeError);
    assert.throws(() => blake2s("abc", { outputLength: 33 }), RangeError);
    expectCryptoError(() => blake2s("abc", { key: new Uint8Array(33) }), "VAEL_CRYPTO_KEY");

    // Detached buffer rejection across BLAKE primitives
    const ab = new ArrayBuffer(32);
    const detached = new Uint8Array(ab);
    ab.transfer();
    expectCryptoError(() => blake3(detached), "VAEL_CRYPTO_DETACHED");
    expectCryptoError(() => blake3Keyed(detached, "abc"), "VAEL_CRYPTO_DETACHED");
    expectCryptoError(() => blake3DeriveKey("ctx", detached), "VAEL_CRYPTO_DETACHED");
    expectCryptoError(() => blake2b(detached), "VAEL_CRYPTO_DETACHED");
    expectCryptoError(() => blake2s(detached), "VAEL_CRYPTO_DETACHED");

    // SharedArrayBuffer rejection parity + validation order + >16 MiB key error code
    const sharedView = new Uint8Array(new SharedArrayBuffer(32));
    assert.throws(() => blake3(sharedView), TypeError);
    assert.throws(() => blake3Keyed(sharedView, "abc"), TypeError);
    assert.throws(() => blake3Keyed(elvishKey, sharedView), TypeError);
    assert.throws(() => blake3DeriveKey("ctx", sharedView), TypeError);
    assert.throws(() => blake2b(sharedView), TypeError);
    assert.throws(() => blake2b("abc", { key: sharedView }), TypeError);
    assert.throws(() => blake2s(sharedView), TypeError);
    assert.throws(() => blake2s("abc", { key: sharedView }), TypeError);

    let errMsg = "";
    try {
        blake3DeriveKey(123, new Uint8Array(4), 456);
    } catch (err) {
        assert.ok(err instanceof TypeError);
        errMsg = err.message;
    }
    assert.ok(errMsg.includes("context"), `expected context validation first, got: ${errMsg}`);

    const oversizedKey = new Uint8Array(16 * 1024 * 1024 + 1);
    expectCryptoError(() => blake2b("abc", { key: oversizedKey }), "VAEL_CRYPTO_KEY");
    expectCryptoError(() => blake3Keyed(oversizedKey, "abc"), "VAEL_CRYPTO_KEY");
});
