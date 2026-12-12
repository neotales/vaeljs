import assert from "node:assert/strict";
import { Buffer } from "node:buffer";
import crypto, { generateKeyPair, generateKeyPairSync, diffieHellman, KeyObject, webcrypto } from "node:crypto";

const subtle = webcrypto.subtle;
const msg = Buffer.from("eyJhbGciOiJFUzI1NiJ9.eyJzdWIiOiJ2YWVsIn0");
const wrong = Buffer.from("tampered");
const bytes = value => Buffer.from(value);
const rejects = (promise, name) => assert.rejects(promise, err => err instanceof DOMException && err.name === name);
assert.equal(globalThis.crypto.subtle, subtle);
await assert.rejects(subtle.generateKey("ECDSA", true, ["sign"]), TypeError);
await assert.rejects(subtle.sign("ECDSA", null, msg), TypeError);
await rejects(subtle.digest("sha256", msg), "NotSupportedError");
await rejects(subtle.digest("SHA--256", msg), "NotSupportedError");
assert.equal((await subtle.digest("sha-256", msg)).byteLength, 32);
assert.throws(() => webcrypto.getRandomValues(new Uint8Array(65537)),
    err => err instanceof DOMException && err.name === "QuotaExceededError");
await assert.rejects(subtle.digest(Object.create({ name: "SHA-256" }), msg), TypeError);

for (const [curve, width, hash] of [["P-256", 32, "SHA-256"], ["P-384", 48, "SHA-384"], ["P-521", 66, "SHA-512"]]) {
    const alg = { name: "ECDSA", namedCurve: curve };
    const operation = { name: "ECDSA", hash };
    const pair = await subtle.generateKey(alg, true, ["sign", "verify"]);
    for (const format of ["raw", "spki", "jwk"]) {
        const imported = await subtle.importKey(format, await subtle.exportKey(format, pair.publicKey), alg, true, ["verify"]);
        const sig = await subtle.sign(operation, pair.privateKey, msg);
        assert.equal(sig.byteLength, width * 2);
        assert.equal(await subtle.verify(operation, imported, sig, msg), true);
        assert.equal(await subtle.verify(operation, imported, sig, wrong), false);
        assert.equal(await subtle.verify(operation, imported, bytes(sig).subarray(1), msg), false);
    }
    const nodeKey = crypto.createPrivateKey({ format: "der", type: "pkcs8", key: bytes(await subtle.exportKey("pkcs8", pair.privateKey)) });
    const nodePublic = crypto.createPublicKey(nodeKey);
    assert.throws(() => crypto.createPublicKey(nodePublic),
        err => err instanceof TypeError && err.code === "ERR_CRYPTO_INVALID_KEY_OBJECT_TYPE");
    const der = crypto.createSign(hash).update(msg.subarray(0, 10)).update(msg.subarray(10)).sign(nodeKey, "base64");
    assert.equal(crypto.createVerify(hash).update(msg).verify(nodePublic, der, "base64"), true);
    const raw = crypto.sign(hash, msg, { key: nodeKey, dsaEncoding: "ieee-p1363" });
    assert.equal(await subtle.verify(operation, pair.publicKey, raw, msg), true);
    const sec1 = nodeKey.export({ format: "pem", type: "sec1" });
    assert.equal(crypto.createPublicKey(sec1).equals(nodePublic), true);
    const jwk = nodeKey.export({ format: "jwk" });
    assert.equal(crypto.createPrivateKey({ key: jwk, format: "jwk" }).equals(nodeKey), true);
    await rejects(subtle.importKey("jwk", { ...jwk, ext: false }, alg, true, ["sign"]), "DataError");
    await rejects(subtle.importKey("jwk", { ...jwk, key_ops: ["verify"] }, alg, true, ["sign"]), "DataError");
    await rejects(subtle.importKey("jwk", { ...jwk, alg: "none" }, alg, true, ["sign"]), "DataError");

    const dh = { name: "ECDH", namedCurve: curve };
    const a = await subtle.generateKey(dh, false, ["deriveBits", "deriveKey"]);
    const b = await subtle.generateKey(dh, false, ["deriveBits"]);
    const ab = await subtle.deriveBits({ name: "ECDH", public: b.publicKey }, a.privateKey, null);
    const ba = await subtle.deriveBits({ name: "ECDH", public: a.publicKey }, b.privateKey, width * 8);
    assert.equal(ab.byteLength, width);
    assert.deepEqual(bytes(ab), bytes(ba));
    const prefix = bytes(ab).subarray(0, 2);
    const thirteenBits = bytes(await subtle.deriveBits({ name: "ECDH", public: b.publicKey }, a.privateKey, 13));
    assert.deepEqual(thirteenBits, Buffer.from([prefix[0], prefix[1] & 0xf8]));
    const derived = await subtle.deriveKey({ name: "ECDH", public: b.publicKey }, a.privateKey, { name: "AES-GCM", length: 128 }, true, ["encrypt"]);
    assert.deepEqual(bytes(await subtle.exportKey("raw", derived)), bytes(ab).subarray(0, 16));
    if (curve === "P-256") {
        const agreement = { name: "ECDH", public: b.publicKey };
        await rejects(subtle.deriveKey(agreement, a.privateKey, { name: "HMAC", hash: "SHA-256" }, true, ["sign"]),
            "OperationError");
        const target = { name: "HMAC", hash: { name: "SHA-256" }, length: 128 };
        const usages = ["sign"];
        const pending = subtle.deriveKey(agreement, a.privateKey, target, true, usages);
        target.hash.name = "SHA-384";
        target.hash = { name: "SHA-512" };
        usages[0] = "verify";
        const key = await pending;
        assert.equal(key.algorithm.hash.name, "SHA-256");
        assert.deepEqual(key.usages, ["sign"]);
        for (const name of ["HKDF", "PBKDF2"]) {
            const operation = name === "HKDF"
                ? { name, hash: "SHA-256", salt: msg, info: wrong }
                : { name, hash: "SHA-256", salt: msg, iterations: 2 };
            const expected = await subtle.importKey("raw", ab, name, false, ["deriveBits"]);
            const actual = await subtle.deriveKey(agreement, a.privateKey, name, false, ["deriveBits"]);
            assert.deepEqual(bytes(await subtle.deriveBits(operation, actual, 128)),
                bytes(await subtle.deriveBits(operation, expected, 128)));
        }
    }
    await rejects(subtle.exportKey("pkcs8", a.privateKey), "InvalidAccessError");
    await rejects(subtle.deriveBits({ name: "ECDH", public: pair.publicKey }, a.privateKey, 128), "InvalidAccessError");
}

const ed = await subtle.generateKey("ed25519", true, ["sign", "verify"]);
assert.equal(ed.publicKey.algorithm.name, "Ed25519");
const edSigner = KeyObject.from(ed.privateKey);
const edVerifier = crypto.createPublicKey(edSigner.export({ format: "pem", type: "pkcs8" }));
const edSig = await new Promise((resolve, reject) => crypto.sign(null, msg, edSigner,
    (err, sig) => err ? reject(err) : resolve(sig)));
assert.equal(await subtle.verify("Ed25519", ed.publicKey, edSig, msg), true);
assert.equal(await new Promise((resolve, reject) => crypto.verify(null, wrong, edVerifier, edSig,
    (err, valid) => err ? reject(err) : resolve(valid))), false);
assert.equal(await subtle.verify("ed25519", edVerifier.toCryptoKey("Ed25519", false, ["verify"]), edSig, msg), true);
const mutable = Buffer.from(msg);
const pending = subtle.sign("Ed25519", ed.privateKey, mutable);
mutable.fill(0);
assert.deepEqual(bytes(await pending), edSig);
for (const format of ["raw", "spki", "jwk"]) {
    const key = await subtle.importKey(format, await subtle.exportKey(format, ed.publicKey), "Ed25519", true, ["verify"]);
    assert.equal(await subtle.verify("Ed25519", key, edSig, msg), true);
}
await rejects(subtle.sign("Ed25519", ed.publicKey, msg), "InvalidAccessError");
await rejects(subtle.generateKey("Ed25519", true, ["verify"]), "SyntaxError");

// RFC 8032 test 1: independent key and signature encodings, not just round trips.
const edSeed = "9d61b19deffd5a60ba844af492ec2cc4" + "4449c5697b326919703bac031cae7f60";
const edRaw = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
const edKnown = crypto.createPrivateKey({ key: Buffer.from("302e020100300506032b657004220420" + edSeed, "hex"), format: "der", type: "pkcs8" });
assert.equal(crypto.createPublicKey(edKnown).export({ format: "der", type: "spki" }).toString("hex"), "302a300506032b6570032100" + edRaw);
assert.equal(crypto.sign(null, Buffer.alloc(0), edKnown).toString("hex"),
    "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155" +
    "5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b");

const xA = generateKeyPairSync("x25519");
const xB = await new Promise((resolve, reject) => generateKeyPair("x25519", (err, publicKey, privateKey) =>
    err ? reject(err) : resolve({ publicKey, privateKey })));
const xbits = diffieHellman({ privateKey: xA.privateKey, publicKey: xB.publicKey });
const xPrivate = xB.privateKey.toCryptoKey("X25519", true, ["deriveBits"]);
const xPublic = await subtle.importKey("jwk", xA.publicKey.export({ format: "jwk" }), "X25519", true, []);
assert.deepEqual(xbits, bytes(await subtle.deriveBits({ name: "X25519", public: xPublic }, xPrivate, 256)));
const lowOrder = await subtle.importKey("raw", Buffer.alloc(32), "X25519", true, []);
await rejects(subtle.deriveBits({ name: "X25519", public: lowOrder }, xPrivate, 256), "OperationError");

const rsaAlg = { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256", modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]) };
const rsa = await subtle.generateKey(rsaAlg, true, ["sign", "verify"]);
assert.equal(rsa.publicKey.algorithm.name, rsaAlg.name);
rsa.publicKey.algorithm.publicExponent[0] = 0;
assert.equal(rsa.publicKey.algorithm.publicExponent[0], 1);
const rsaPrivate = KeyObject.from(rsa.privateKey);
const rsaPublic = crypto.createPublicKey(rsaPrivate.export({ format: "pem", type: "pkcs1" }));
assert.equal(rsaPublic.asymmetricKeyDetails.publicExponent, 65537n);
assert.equal(rsaPublic.asymmetricKeyDetails.modulusLength, 2048);
const rs256 = crypto.sign("RSA-SHA256", msg, rsaPrivate);
assert.equal(await subtle.verify(rsaAlg.name, rsa.publicKey, rs256, msg), true);
assert.equal(crypto.verify("sha256", msg, rsaPublic, rs256), true);
assert.equal(crypto.verify("sha256", wrong, rsaPublic, rs256), false);
const rsaJwk = await subtle.exportKey("jwk", rsa.privateKey);
assert.equal(rsaJwk.alg, "RS256");
const restored = await subtle.importKey("jwk", rsaJwk, rsaAlg, true, ["sign"]);
assert.deepEqual(bytes(await subtle.sign(rsaAlg.name, restored, msg)), rs256);
await rejects(subtle.importKey("jwk", { ...rsaJwk, dp: "AQ" }, rsaAlg, true, ["sign"]), "DataError");

const restricted = generateKeyPairSync("rsa-pss", { modulusLength: 2048, hashAlgorithm: "sha256" });
const restrictedPkcs8 = restricted.privateKey.export({ format: "der", type: "pkcs8" });
const restrictedPrivate = crypto.createPrivateKey({ format: "der", type: "pkcs8", key: restrictedPkcs8 });
const restrictedPublic = crypto.createPublicKey(restrictedPrivate);
assert.equal(restrictedPublic.asymmetricKeyType, "rsa-pss");
assert.equal(restrictedPublic.asymmetricKeyDetails.saltLength, 32);
assert.equal(crypto.verify("sha256", msg, restrictedPublic, crypto.sign("sha256", msg, restrictedPrivate)), true);
assert.throws(() => crypto.sign("sha384", msg, restrictedPrivate));
assert.throws(() => crypto.sign("sha256", msg, { key: restrictedPrivate, saltLength: 16 }));

for (const hash of ["SHA-1", "SHA-256", "SHA-384", "SHA-512"]) {
    const algo = { name: "RSA-PSS", hash };
    const priv = rsaPrivate.toCryptoKey(algo, false, ["sign"]);
    const pub = rsaPublic.toCryptoKey(algo, true, ["verify"]);
    const pss = { name: "RSA-PSS", saltLength: 24 };
    const sig = await subtle.sign(pss, priv, msg);
    assert.equal(await subtle.verify(pss, pub, sig, msg), true);
    assert.equal(await subtle.verify({ ...pss, saltLength: 23 }, pub, sig, msg), false);
    assert.equal(crypto.verify(hash, msg, { key: rsaPublic, padding: crypto.constants.RSA_PKCS1_PSS_PADDING, saltLength: 24 }, bytes(sig)), true);
    assert.equal(crypto.verify(hash, msg, { key: rsaPublic, padding: crypto.constants.RSA_PKCS1_PSS_PADDING,
        saltLength: crypto.constants.RSA_PSS_SALTLEN_AUTO }, bytes(sig)), true);
    const oaep = { name: "RSA-OAEP", hash };
    const label = Buffer.from([0xff, 0x00, 0x81]);
    const wrap = { name: "RSA-OAEP", label };
    const ct = await subtle.encrypt(wrap, rsaPublic.toCryptoKey(oaep, true, ["encrypt"]), msg);
    assert.deepEqual(crypto.privateDecrypt({ key: rsaPrivate, oaepHash: hash, oaepLabel: label }, bytes(ct)), msg);
    assert.deepEqual(bytes(await subtle.decrypt(wrap, rsaPrivate.toCryptoKey(oaep, false, ["decrypt"]), ct)), msg);
    await rejects(subtle.decrypt({ ...wrap, label: wrong }, rsaPrivate.toCryptoKey(oaep, false, ["decrypt"]), ct), "OperationError");
}
const pkcs1 = crypto.constants.RSA_PKCS1_PADDING;
assert.deepEqual(crypto.privateDecrypt({ key: rsaPrivate, padding: pkcs1 }, crypto.publicEncrypt({ key: rsaPublic, padding: pkcs1 }, msg)), msg);
assert.throws(() => crypto.createPrivateKey("-----BEGIN PRIVATE KEY-----\ninvalid\n-----END PRIVATE KEY-----"), err =>
    !err.message.includes("BEGIN PRIVATE KEY"));

const hmac = await subtle.generateKey({ name: "HMAC", hash: "SHA-256" }, true, ["sign", "verify"]);
const hmacCopy = await subtle.importKey("jwk", await subtle.exportKey("jwk", hmac), { name: "HMAC", hash: "SHA-256" }, true, ["verify"]);
assert.equal(await subtle.verify("HMAC", hmacCopy, await subtle.sign("HMAC", hmac, msg), msg), true);
const aes = await subtle.generateKey({ name: "AES-CBC", length: 128 }, true, ["encrypt", "decrypt"]);
const wrapOptions = { name: "RSA-OAEP", hash: "SHA-256" };
const wrapped = await subtle.wrapKey("raw", aes, rsaPublic.toCryptoKey(wrapOptions, true, ["wrapKey"]), "RSA-OAEP");
const unwrapped = await subtle.unwrapKey("raw", wrapped, rsaPrivate.toCryptoKey(wrapOptions, false, ["unwrapKey"]),
    "RSA-OAEP", "AES-CBC", true, ["encrypt", "decrypt"]);
const cbc = { name: "AES-CBC", iv: Buffer.alloc(16) };
assert.deepEqual(bytes(await subtle.decrypt(cbc, aes, await subtle.encrypt(cbc, unwrapped, msg))), msg);
const jwkWrapped = await subtle.wrapKey("jwk", aes, rsaPublic.toCryptoKey(wrapOptions, true, ["wrapKey"]), "RSA-OAEP");
const jwkUnwrapped = await subtle.unwrapKey("jwk", jwkWrapped, rsaPrivate.toCryptoKey(wrapOptions, false, ["unwrapKey"]),
    "RSA-OAEP", "AES-CBC", true, ["encrypt"]);
assert.deepEqual(bytes(await subtle.exportKey("raw", jwkUnwrapped)), bytes(await subtle.exportKey("raw", aes)));

// RFC 3394 §4.1 AES-128-KW known answer and integrity rejection.
const kek = await subtle.importKey("raw", Buffer.from("000102030405060708090a0b0c0d0e0f", "hex"), "AES-KW", false, ["wrapKey", "unwrapKey"]);
const plainKey = await subtle.importKey("raw", Buffer.from("00112233445566778899aabbccddeeff", "hex"), "AES-GCM", true, ["encrypt"]);
const kw = bytes(await subtle.wrapKey("raw", plainKey, kek, "AES-KW"));
assert.equal(kw.toString("hex"), "1fa68b0a8112b447aef34bd8fb5a7b829d3e862371d2cfe5");
const recovered = await subtle.unwrapKey("raw", kw, kek, "AES-KW", "AES-GCM", true, ["encrypt"]);
assert.deepEqual(bytes(await subtle.exportKey("raw", recovered)), bytes(await subtle.exportKey("raw", plainKey)));
kw[0] ^= 1;
await rejects(subtle.unwrapKey("raw", kw, kek, "AES-KW", "AES-GCM", true, ["encrypt"]), "OperationError");

const kwJwk = await subtle.wrapKey("jwk", plainKey, kek, "AES-KW");
const jwkSize = new TextEncoder().encode(JSON.stringify(await subtle.exportKey("jwk", plainKey))).length;
assert.equal(kwJwk.byteLength, Math.ceil(jwkSize / 8) * 8 + 8);
const recoveredJwk = await subtle.unwrapKey("jwk", kwJwk, kek, "AES-KW", "AES-GCM", true, ["encrypt"]);
assert.deepEqual(bytes(await subtle.exportKey("raw", recoveredJwk)), bytes(await subtle.exportKey("raw", plainKey)));
// Node produces a different JWK property order; its ASCII-space-padded result must also unwrap.
const nodeJwk = Buffer.from("527f96cd3647b30b1eacfcc18269d5f98172d6d61eb7b455177144dac0cbbdea4c" +
    "d1afb78a50921ae7a3a15e936938ed042dadb5157c8ea16fdff78f1c290dce9ea" +
    "4111724ae891ece6005e34443d11c09a7dbb706d71fb2c952c41b4c5690cbe0ae870ce5a349a8", "hex");
const fromNode = await subtle.unwrapKey("jwk", nodeJwk, kek, "AES-KW", "AES-GCM", true, ["encrypt"]);
assert.deepEqual(bytes(await subtle.exportKey("raw", fromNode)), bytes(await subtle.exportKey("raw", plainKey)));
const shortHmac = await subtle.importKey("raw", Buffer.alloc(17), { name: "HMAC", hash: "SHA-256" }, true, ["sign"]);
await rejects(subtle.wrapKey("raw", shortHmac, kek, "AES-KW"), "OperationError");

const oaepWrapKey = rsaPublic.toCryptoKey(wrapOptions, true, ["wrapKey"]);
const oaepUnwrapKey = rsaPrivate.toCryptoKey(wrapOptions, false, ["unwrapKey"]);
const wrappedHmac = await subtle.wrapKey("raw", shortHmac, oaepWrapKey, "RSA-OAEP");
const target = { name: "HMAC", hash: { name: "SHA-256" } };
const usages = ["sign"];
const pendingUnwrap = subtle.unwrapKey("raw", wrappedHmac, oaepUnwrapKey, "RSA-OAEP", target, true, usages);
target.hash.name = "SHA-512";
target.hash = "SHA-384";
usages[0] = "verify";
const unwrappedHmac = await pendingUnwrap;
assert.equal(unwrappedHmac.algorithm.hash.name, "SHA-256");
assert.deepEqual(unwrappedHmac.usages, ["sign"]);

const sparse = new Array(1);
const sparseJwk = { ...await subtle.exportKey("jwk", plainKey), key_ops: sparse };
let sparseUsage, sparseKeyOps;
try {
    Object.defineProperty(Array.prototype, "0", { value: "encrypt", writable: true, configurable: true });
    sparseUsage = subtle.importKey("raw", Buffer.alloc(16), "AES-GCM", true, sparse);
    sparseKeyOps = subtle.importKey("jwk", sparseJwk, "AES-GCM", true, ["encrypt"]);
} finally {
    delete Array.prototype[0];
}
await rejects(sparseUsage, "SyntaxError");
await rejects(sparseKeyOps, "DataError");

// Internal byte views must not participate in Promise thenable resolution.
let intermediateLookups = 0;
let publicBufferLookups = 0;
const agreement = { name: "X25519", public: xPublic };
try {
    Object.defineProperty(Object.prototype, "then", {
        configurable: true,
        get() {
            if (ArrayBuffer.isView(this)) intermediateLookups++;
            if (this instanceof ArrayBuffer) publicBufferLookups++;
            return undefined;
        },
    });
    await subtle.generateKey("Ed25519", false, ["sign"]);
    await subtle.deriveBits(agreement, xPrivate, 13);
    await subtle.unwrapKey("raw", wrappedHmac, oaepUnwrapKey, "RSA-OAEP", target, true, ["verify"]);
    await subtle.unwrapKey("jwk", kwJwk, kek, "AES-KW", "AES-GCM", true, ["encrypt"]);
} finally {
    delete Object.prototype.then;
}
assert.equal(intermediateLookups, 0);
assert.equal(publicBufferLookups, 1); // Only the caller-visible deriveBits result.

const species = Object.getOwnPropertyDescriptor(Uint8Array, Symbol.species);
try {
    Object.defineProperty(Uint8Array, Symbol.species, {
        configurable: true,
        get() { throw new Error("deriveBits must not consult Symbol.species"); },
    });
    await subtle.deriveBits(agreement, xPrivate, 13);
} finally {
    if (species) Object.defineProperty(Uint8Array, Symbol.species, species);
    else delete Uint8Array[Symbol.species];
}
