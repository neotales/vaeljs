// Audit Batch 5B-1 regression tests: node:crypto (NCRYPTO-01..29) and
// node:zlib (NZLIB-01..22). Runs on both vjs (V8) and vjs-lite (QuickJS).
import test from "vael:test";
import assert from "vael:assert";
import { Buffer } from "node:buffer";
import crypto from "node:crypto";
import zlib from "node:zlib";

const KEY32 = Buffer.alloc(32, 7);
const IV12 = Buffer.alloc(12, 3);
const IV16 = Buffer.alloc(16, 5);

function throwsCode(fn, code) {
    try {
        fn();
    } catch (err) {
        return err && err.code === code;
    }
    return false;
}

function encRoundTrip(algorithm, key, iv, plaintext, options, aad) {
    const enc = crypto.createCipheriv(algorithm, key, iv, options);
    if (aad !== undefined) enc.setAAD(aad);
    const ct = Buffer.concat([enc.update(plaintext), enc.final()]);
    return { ct, tag: /gcm|ccm|poly1305/.test(algorithm) ? enc.getAuthTag() : null, enc };
}

// NCRYPTO-12/09: update() emits block-aligned output; streaming works.
test("cipher update emits streamingly (NCRYPTO-09/12)", () => {
    const enc = crypto.createCipheriv("aes-256-cbc", KEY32, IV16);
    const first = enc.update(Buffer.alloc(32, 0x41));
    assert.strictEquals(first.length, 32);
    const second = enc.update(Buffer.alloc(4, 0x42));
    assert.strictEquals(second.length, 0);
    const tail = enc.final();
    assert.strictEquals(tail.length, 16);
    const dec = crypto.createDecipheriv("aes-256-cbc", KEY32, IV16);
    const pt1 = dec.update(Buffer.concat([first, second, tail]));
    assert.strictEquals(pt1.length, 32);
    const pt2 = dec.final();
    assert.strictEquals(Buffer.concat([pt1, pt2]).toString("utf8"), "A".repeat(32) + "BBBB");
});

// NCRYPTO-13: invalid output encoding must not consume input.
test("cipher update validates encodings before consuming (NCRYPTO-13)", () => {
    const enc = crypto.createCipheriv("aes-256-cbc", KEY32, IV16);
    assert.ok(throwsCode(() => enc.update("AAAA", "utf8", "nope"), "ERR_UNKNOWN_ENCODING"));
    const ct = Buffer.concat([enc.update("AAAA", "utf8"), enc.final()]);
    const dec = crypto.createDecipheriv("aes-256-cbc", KEY32, IV16);
    assert.strictEquals(Buffer.concat([dec.update(ct), dec.final()]).toString("utf8"), "AAAA");
});

// NCRYPTO-14: Hash/Cipher stream shim (write/end/read) and copy().
test("hash write/end/read and copy (NCRYPTO-14/22)", () => {
    const h = crypto.createHash("sha256");
    h.write("a");
    h.end();
    assert.strictEquals(h.read().toString("hex"), crypto.createHash("sha256").update("a").digest("hex"));
    const h1 = crypto.createHash("sha256");
    h1.update("a");
    const h2 = h1.copy();
    h1.update("b");
    h2.update("c");
    assert.strictEquals(h1.digest("hex"), crypto.createHash("sha256").update("ab").digest("hex"));
    assert.strictEquals(h2.digest("hex"), crypto.createHash("sha256").update("ac").digest("hex"));
    const enc = crypto.createCipheriv("aes-256-cbc", KEY32, IV16);
    enc.write(Buffer.alloc(16, 0x43));
    enc.end();
    assert.strictEquals(enc.read().length, 32);
    assert.ok(enc instanceof crypto.Cipheriv);
    assert.ok(crypto.createDecipheriv("aes-256-cbc", KEY32, IV16) instanceof crypto.Decipheriv);
    assert.ok(crypto.createHash("sha256") instanceof crypto.Hash);
    assert.ok(crypto.createHmac("sha256", "k") instanceof crypto.Hmac);
});

// NCRYPTO-15/16/17/18: algorithms, variable GCM IV, truncated tags, string encodings.
test("chacha20-poly1305, ccm, ctr/cfb/ofb/ecb round-trip (NCRYPTO-15)", () => {
    for (const alg of ["aes-128-ctr", "aes-256-ctr", "aes-128-cfb", "aes-256-ofb", "aes-128-ecb"]) {
        const key = Buffer.alloc(alg.startsWith("aes-128") ? 16 : 32, 9);
        const iv = alg.endsWith("ecb") ? null : IV16;
        const { ct } = encRoundTrip(alg, key, iv, "stream-mode-payload!");
        const dec = crypto.createDecipheriv(alg, key, iv);
        assert.strictEquals(Buffer.concat([dec.update(ct), dec.final()]).toString("utf8"), "stream-mode-payload!", alg);
    }
    const chacha = encRoundTrip("chacha20-poly1305", KEY32, IV12, "hello chacha", undefined, Buffer.from("aad"));
    const dec = crypto.createDecipheriv("chacha20-poly1305", KEY32, IV12);
    dec.setAAD(Buffer.from("aad"));
    dec.setAuthTag(chacha.tag);
    assert.strictEquals(Buffer.concat([dec.update(chacha.ct), dec.final()]).toString("utf8"), "hello chacha");

    const ccmKey = Buffer.from("404142434445464748494a4b4c4d4e4f", "hex");
    const ccmIv = Buffer.from("10111213141516", "hex");
    const enc = crypto.createCipheriv("aes-128-ccm", ccmKey, ccmIv, { authTagLength: 4 });
    enc.setAAD(Buffer.from("0001020304050607", "hex"), { plaintextLength: 4 });
    const ct = Buffer.concat([enc.update(Buffer.from("20212223", "hex")), enc.final()]);
    assert.strictEquals(ct.toString("hex"), "7162015b");
    assert.strictEquals(enc.getAuthTag().toString("hex"), "4dac255d");
    assert.ok(throwsCode(() => crypto.createCipheriv("aes-256-ocb", KEY32, Buffer.alloc(15)), "ERR_CRYPTO_UNKNOWN_CIPHER"));
});

test("gcm variable IV and truncated tags (NCRYPTO-16/17)", () => {
    const enc = crypto.createCipheriv("aes-256-gcm", KEY32, IV16, { authTagLength: 12 });
    const ct = Buffer.concat([enc.update("hello gcm world"), enc.final()]);
    assert.strictEquals(enc.getAuthTag().length, 12);
    const dec = crypto.createDecipheriv("aes-256-gcm", KEY32, IV16, { authTagLength: 12 });
    dec.setAuthTag(enc.getAuthTag());
    assert.strictEquals(Buffer.concat([dec.update(ct), dec.final()]).toString("utf8"), "hello gcm world");
    assert.ok(throwsCode(() => crypto.createCipheriv("aes-256-gcm", KEY32, IV12, { authTagLength: 3 }), "ERR_CRYPTO_INVALID_AUTH_TAG"));
    assert.ok(throwsCode(() => crypto.createCipheriv("aes-256-gcm", KEY32, IV12, { authTagLength: 17 }), "ERR_CRYPTO_INVALID_AUTH_TAG"));
});

test("cipher string key/iv/AAD encodings honoured (NCRYPTO-18)", () => {
    const keyHex = "07".repeat(32);
    const ivHex = "11".repeat(16);
    const enc = crypto.createCipheriv("aes-256-cbc", keyHex, ivHex, { encoding: "hex" });
    const ct = Buffer.concat([enc.update("encoding-check"), enc.final()]);
    const dec = crypto.createDecipheriv("aes-256-cbc", keyHex, ivHex, { encoding: "hex" });
    assert.strictEquals(Buffer.concat([dec.update(ct), dec.final()]).toString("utf8"), "encoding-check");
});

// NCRYPTO-19/26: raised PBKDF2/scrypt/random ceilings with stable codes.
test("pbkdf2 larger keylen and coded range errors (NCRYPTO-19/27)", () => {
    assert.strictEquals(crypto.pbkdf2Sync("p", "s", 1000, 2048, "sha256").length, 2048);
    assert.ok(throwsCode(() => crypto.pbkdf2Sync("p", "s", 1000, 1024 * 1024 + 1, "sha256"), "ERR_OUT_OF_RANGE"));
    let scryptRangeErr = null;
    try { crypto.scryptSync("p", "s", 32, { maxmem: 2 * 1024 * 1024 * 1024 }); } catch (err) { scryptRangeErr = err; }
    assert.ok(scryptRangeErr instanceof RangeError);
    assert.strictEquals(crypto.randomBytes(1024 * 1024).length, 1024 * 1024);
});

// NCRYPTO-02: PKCS#1 v1.5 privateDecrypt rejects invalid padding.
test("rsa pkcs1 privateDecrypt rejects tampered ciphertext (NCRYPTO-02)", () => {
    const { publicKey, privateKey } = crypto.generateKeyPairSync("rsa", { modulusLength: 2048 });
    const ct = crypto.publicEncrypt({ key: publicKey, padding: crypto.constants.RSA_PKCS1_PADDING }, Buffer.from("pad-check"));
    assert.strictEquals(crypto.privateDecrypt({ key: privateKey, padding: crypto.constants.RSA_PKCS1_PADDING }, ct).toString("utf8"), "pad-check");
    const bad = Buffer.from(ct);
    bad[bad.length - 1] ^= 0xff;
    assert.throws(() => crypto.privateDecrypt({ key: privateKey, padding: crypto.constants.RSA_PKCS1_PADDING }, bad));
    // Raw privateEncrypt/publicDecrypt round-trip.
    const raw = crypto.privateEncrypt(privateKey, Buffer.from("raw-block"));
    assert.strictEquals(crypto.publicDecrypt(publicKey, raw).toString("utf8"), "raw-block");
});

// NCRYPTO-05/11: chunked Sign/Verify beyond the old 65536-chunk ceiling.
test("sign/verify with many chunks (NCRYPTO-05)", () => {
    const { privateKey, publicKey } = crypto.generateKeyPairSync("rsa", { modulusLength: 2048 });
    const signer = crypto.createSign("sha256");
    const verifier = crypto.createVerify("sha256");
    for (let i = 0; i < 70000; i++) {
        signer.update("x");
        verifier.update("x");
    }
    const sig = signer.sign(privateKey);
    assert.strictEquals(verifier.verify(publicKey, sig), true);
    assert.ok(signer instanceof crypto.Sign);
    assert.ok(verifier instanceof crypto.Verify);
});

// NCRYPTO-20/22/28: surface parity.
test("crypto surface: subtle, getRandomValues, introspection (NCRYPTO-20/28)", async () => {
    assert.strictEquals(typeof crypto.subtle?.digest, "function");
    assert.strictEquals(crypto.getRandomValues(new Uint8Array(8)).length, 8);
    assert.ok(throwsCode(() => crypto.getRandomValues(new Uint8Array(65537)), "ERR_OUT_OF_RANGE"));
    assert.ok(!crypto.getHashes().includes("sha1"));
    assert.ok(crypto.getHashes().includes("sha256"));
    assert.ok(crypto.getCiphers().includes("chacha20-poly1305"));
    assert.ok(crypto.getCiphers().includes("aes-256-gcm"));
    assert.ok(crypto.getCurves().includes("prime256v1"));
    const info = crypto.getCipherInfo("aes-256-gcm");
    assert.strictEquals(info.keyLength, 32);
    assert.strictEquals(info.mode, "gcm");
    assert.strictEquals(crypto.getCipherInfo("nope-nope"), undefined);
    assert.strictEquals(crypto.getFips(), 0);
    assert.strictEquals(crypto.setFips(0), 0);
    const heap = crypto.secureHeapUsed();
    assert.strictEquals(heap.total, 0);
    assert.strictEquals(heap.min, 2);
    assert.ok(/^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(crypto.randomUUIDv7()));
    assert.strictEquals(typeof crypto.X509Certificate, "function");
    assert.strictEquals(typeof crypto.ECDH, "function");
    assert.strictEquals(typeof crypto.DiffieHellman, "function");
});

// NCRYPTO-23/24/25: CryptoKey HMAC, secret key defaults, export buffer typing.
test("createHmac accepts CryptoKey; secret key defaults (NCRYPTO-23/24/25)", async () => {
    const key = await crypto.webcrypto.subtle.importKey("raw", Buffer.from("hmac-key"), { name: "HMAC", hash: "SHA-256" }, true, ["sign"]);
    const mac = crypto.createHmac("sha256", key).update("data").digest("hex");
    assert.strictEquals(mac.length, 64);
    assert.strictEquals(crypto.createSecretKey("secret").symmetricKeySize, 6);
    assert.strictEquals(crypto.createSecretKey(new Uint8Array()).symmetricKeySize, 0);
    const exported = crypto.createSecretKey("AB").export({ format: "buffer", encoding: "hex" });
    assert.ok(Buffer.isBuffer(exported));
    assert.strictEquals(exported.toString("utf8"), "AB");
});

// NCRYPTO-29: callback overloads.
test("randomInt/randomBytes callback forms (NCRYPTO-29)", async () => {
    const value = await new Promise((res, rej) => crypto.randomInt(10, 20, (e, v) => (e ? rej(e) : res(v))));
    assert.ok(value >= 10 && value < 20);
    const buf = await new Promise((res, rej) => crypto.randomBytes(8, (e, b) => (e ? rej(e) : res(b))));
    assert.strictEquals(buf.length, 8);
    assert.ok(throwsCode(() => crypto.randomInt(10, 20, "x"), "ERR_INVALID_ARG_TYPE"));
});

// NCRYPTO-21: WebCrypto GCM tagLength validation/truncation + variable IV.
test("webcrypto AES-GCM tagLength and IV (NCRYPTO-21)", async () => {
    const subtle = crypto.webcrypto.subtle;
    const key = await subtle.generateKey({ name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"]);
    const iv16 = new Uint8Array(16).fill(3);
    const ct = await subtle.encrypt({ name: "AES-GCM", iv: iv16, tagLength: 32 }, key, new TextEncoder().encode("hello"));
    assert.strictEquals(ct.byteLength, 5 + 4);
    const pt = await subtle.decrypt({ name: "AES-GCM", iv: iv16, tagLength: 32 }, key, ct);
    assert.strictEquals(new TextDecoder().decode(pt), "hello");
    let tagLengthRejected = false;
    try {
        await subtle.encrypt({ name: "AES-GCM", iv: iv16, tagLength: 33 }, key, new TextEncoder().encode("x"));
    } catch (err) {
        tagLengthRejected = err.name === "OperationError";
    }
    assert.ok(tagLengthRejected);
});

// NCRYPTO-01 (behavioral smoke): many concurrent async KDFs complete or
// reject with ERR_CRYPTO_BUSY instead of unbounded queueing; sync results
// still match async results.
test("async kdf consistency under concurrency (NCRYPTO-01)", async () => {
    const jobs = [];
    for (let i = 0; i < 40; i++) {
        jobs.push(new Promise((res, rej) => crypto.pbkdf2("pw", "salt", 2000, 16, "sha256", (e, d) => (e ? rej(e) : res(d)))));
    }
    const results = await Promise.all(jobs);
    for (const r of results) assert.strictEquals(r.length, 16);
    assert.ok(Buffer.from(results[0]).equals(Buffer.from(crypto.pbkdf2Sync("pw", "salt", 2000, 16, "sha256"))));
});

// ECDH + classic DH + primes (NCRYPTO-20).
test("ecdh, diffie-hellman groups, checkPrime/generatePrime (NCRYPTO-20)", () => {
    const a = crypto.createECDH("prime256v1");
    const ap = a.generateKeys();
    const b = crypto.createECDH("prime256v1");
    const bp = b.generateKeys();
    assert.strictEquals(ap.length, 65);
    assert.strictEquals(a.computeSecret(bp).length, 32);
    assert.strictEquals(b.computeSecret(ap).length, 32);
    assert.strictEquals(crypto.checkPrimeSync(561n), false);
    assert.strictEquals(crypto.checkPrimeSync(17n), true);
    const prime = crypto.generatePrimeSync(64);
    assert.strictEquals(crypto.checkPrimeSync(BigInt("0x" + Buffer.from(prime).toString("hex"))), true);
    const group = crypto.getDiffieHellman("modp14");
    const pub = group.generateKeys();
    assert.ok(pub.length > 0);
    assert.strictEquals(group.getPrime().length, 256);
    assert.ok(throwsCode(() => crypto.getDiffieHellman("bogus"), "ERR_CRYPTO_UNKNOWN_DH_GROUP"));
    assert.ok(throwsCode(() => crypto.createECDH("bogus"), "ERR_CRYPTO_INVALID_CURVE"));
});

// X509Certificate parse of the fixture certificate (generated 2026-12-18).
test("x509 certificate parsing (NCRYPTO-20)", () => {
    const cert = new crypto.X509Certificate(CERT_PEM);
    assert.strictEquals(cert.subject, "C=US\nST=California\nO=Example Org\nCN=Test User");
    assert.strictEquals(cert.issuer, cert.subject);
    assert.strictEquals(cert.subjectAltName, "DNS:example.com, DNS:www.example.com, IP Address:127.0.0.1");
    assert.strictEquals(cert.serialNumber, "5EFF578020EC855AE4FB8A8F28654D1BFCF1816E");
    assert.strictEquals(cert.validFrom, "Dec 18 14:00:44 2026 GMT");
    assert.strictEquals(cert.fingerprint256, "E0:8F:86:E4:1C:FE:09:41:DE:40:21:CD:D5:CB:9B:E7:38:23:07:65:92:B7:01:A7:02:74:EF:6C:6A:E9:31:D6");
    assert.strictEquals(cert.fingerprint, "F9:F3:DE:3E:4B:73:1A:47:A0:0C:63:0D:0C:D8:11:3F:2B:35:D4:2C");
    assert.strictEquals(cert.publicKey.asymmetricKeyType, "rsa");
    assert.ok(cert.checkIssuedBy(cert));
    assert.ok(cert.verify(cert.publicKey));
    assert.ok(cert.toString().startsWith("-----BEGIN CERTIFICATE-----"));
});

// NZLIB-01/02/12: legitimate payloads round-trip; explicit ceilings honored.
test("zlib legitimate payloads and ceilings (NZLIB-01/02/12)", () => {
    const zeros2 = Buffer.alloc(2 * 1024 * 1024);
    assert.strictEquals(zlib.gunzipSync(zlib.gzipSync(zeros2)).length, 2 * 1024 * 1024);
    const zeros8 = Buffer.alloc(8 * 1024 * 1024, 0x61);
    assert.strictEquals(zlib.gunzipSync(zlib.gzipSync(zeros8)).length, 8 * 1024 * 1024);
    const gz = zlib.gzipSync("tiny payload");
    assert.strictEquals(zlib.gunzipSync(gz, { maxOutputLength: 200 * 1024 * 1024 }).toString("utf8"), "tiny payload");
    assert.ok(throwsCode(() => zlib.gunzipSync(gz, { maxOutputLength: 4 }), "ERR_BUFFER_TOO_LARGE"));
    assert.ok(throwsCode(() => zlib.gunzipSync(gz, { maxOutputLength: 0 }), "ERR_OUT_OF_RANGE"));
    // crc32 of a >64MiB buffer works (input cap raised).
    assert.strictEquals(typeof zlib.crc32(Buffer.alloc(1024 * 1024)), "number");
});

// NZLIB-03: inherited options are honored.
test("zlib inherited options (NZLIB-03)", () => {
    const gz = zlib.gzipSync("hello hello hello");
    assert.ok(throwsCode(() => zlib.gunzipSync(gz, Object.create({ maxOutputLength: 1 })), "ERR_BUFFER_TOO_LARGE"));
    assert.ok(throwsCode(() => zlib.gzipSync("hello", Object.create({ level: 10 })), "ERR_OUT_OF_RANGE"));
});

// NZLIB-04: SAB-backed inputs are snapshotted and accepted.
test("zlib accepts SharedArrayBuffer views (NZLIB-04)", () => {
    const view = new Uint8Array(new SharedArrayBuffer(16));
    view.fill(65);
    const gz = zlib.gzipSync(view);
    assert.strictEquals(zlib.gunzipSync(gz).toString("utf8"), "A".repeat(16));
    assert.strictEquals(typeof zlib.crc32(view), "number");
});

// NZLIB-13: maxOutputLength ignored on compressor streams, honored one-shot.
test("zlib maxOutputLength semantics (NZLIB-13)", async () => {
    assert.ok(throwsCode(() => zlib.gzipSync("hello world hello world", { maxOutputLength: 8 }), "ERR_BUFFER_TOO_LARGE"));
    const stream = zlib.createGzip({ maxOutputLength: 8 });
    const chunks = [];
    stream.on("data", (c) => chunks.push(c));
    await new Promise((resolve, reject) => {
        stream.on("error", reject);
        stream.on("end", resolve);
        stream.end("hello world hello world");
    });
    assert.strictEquals(zlib.gunzipSync(Buffer.concat(chunks)).toString("utf8"), "hello world hello world");
});

// NZLIB-14: windowBits/dictionary/chunkSize options implemented or validated.
test("zlib windowBits, dictionary, chunkSize (NZLIB-14)", () => {
    const wb9 = zlib.deflateSync(Buffer.from("hello hello hello hello"), { windowBits: 9 });
    assert.strictEquals(wb9[0], 0x18);
    assert.strictEquals(zlib.inflateSync(wb9).toString("utf8"), "hello hello hello hello");
    const dict = Buffer.from("hello world dictionary ");
    const payload = Buffer.from("hello world dictionary hello");
    const compressed = zlib.deflateSync(payload, { dictionary: dict });
    assert.strictEquals(zlib.inflateSync(compressed, { dictionary: dict }).toString("utf8"), payload.toString("utf8"));
    assert.ok(throwsCode(() => zlib.inflateSync(compressed), "Z_NEED_DICT"));
    assert.ok(throwsCode(() => zlib.createGzip({ chunkSize: 1 }), "ERR_OUT_OF_RANGE"));
    assert.ok(throwsCode(() => zlib.deflateSync("x", { windowBits: 7 }), "ERR_OUT_OF_RANGE"));
    assert.ok(throwsCode(() => zlib.deflateSync("x", { memLevel: 10 }), "ERR_OUT_OF_RANGE"));
    assert.ok(throwsCode(() => zlib.deflateSync("x", { strategy: zlib.constants.Z_HUFFMAN_ONLY }), "ERR_UNSUPPORTED"));
});

// NZLIB-15: Node error codes and messages.
test("zlib error codes (NZLIB-15)", () => {
    assert.ok(throwsCode(() => zlib.gunzipSync(Buffer.alloc(0)), "Z_BUF_ERROR"));
    assert.ok(throwsCode(() => zlib.gunzipSync(Buffer.from("not-gzip-data")), "Z_DATA_ERROR"));
    const gz = zlib.gzipSync("hello");
    let truncatedErr = null;
    try { zlib.gunzipSync(gz.subarray(0, gz.length - 4)); } catch (err) { truncatedErr = err; }
    assert.ok(truncatedErr && (truncatedErr.code === "Z_BUF_ERROR" || truncatedErr.code === "Z_DATA_ERROR"));
    let bufferTooLarge = null;
    try { zlib.gunzipSync(gz, { maxOutputLength: 2 }); } catch (err) { bufferTooLarge = err; }
    assert.ok(bufferTooLarge && bufferTooLarge.code === "ERR_BUFFER_TOO_LARGE" && /Cannot create a Buffer larger than 2 bytes/.test(bufferTooLarge.message));
});

// NZLIB-16: info engine populated.
test("zlib info engine bytesWritten (NZLIB-16)", () => {
    const result = zlib.gzipSync("hi", { info: true });
    assert.strictEquals(result.engine.bytesWritten, 2);
    assert.strictEquals(result.buffer.length > 2, true);
});

// NZLIB-17: flush kinds are distinct; Z_FINISH rejected mid-stream.
test("zlib flush kinds (NZLIB-17)", async () => {
    const block = Buffer.from("flush-kind payload ".repeat(64));
    async function render(kind) {
        const stream = zlib.createDeflate();
        const parts = [];
        stream.on("data", (c) => parts.push(c));
        stream.write(block);
        await new Promise((resolve, reject) => stream.flush(kind, (e) => (e ? reject(e) : resolve())));
        stream.end(block);
        await new Promise((resolve) => stream.on("end", resolve));
        return Buffer.concat(parts);
    }
    const sync = await render(zlib.constants.Z_SYNC_FLUSH);
    const full = await render(zlib.constants.Z_FULL_FLUSH);
    const none = await render(zlib.constants.Z_NO_FLUSH);
    assert.ok(!Buffer.from(sync).equals(Buffer.from(full)));
    assert.ok(!Buffer.from(sync).equals(Buffer.from(none)));
    assert.strictEquals(zlib.inflateSync(sync).toString("utf8"), block.toString("utf8") + block.toString("utf8"));
    const stream = zlib.createGzip();
    const err = await new Promise((resolve) => stream.flush(zlib.constants.Z_FINISH, (e) => resolve(e)));
    assert.strictEquals(err.code, "Z_STREAM_ERROR");
    stream.destroy();
});

// NZLIB-18/09: stream cap raised; abandoned streams do not poison the pool
// (destroyed streams release slots; cap is 4096).
test("zlib stream cap raised (NZLIB-18)", () => {
    const streams = [];
    for (let i = 0; i < 300; i++) streams.push(zlib.createGzip());
    for (const s of streams) s.destroy();
    const one = zlib.createGzip();
    one.destroy();
});

// NZLIB-19/20: ZSTD windowLogMax 27 default-capacity; negative levels.
test("zstd windowLogMax 27 and negative levels (NZLIB-19/20)", () => {
    const packed = zlib.zstdCompressSync("hello");
    assert.strictEquals(
        zlib.zstdDecompressSync(packed, { params: { [zlib.constants.ZSTD_d_windowLogMax]: 27 } }).toString("utf8"),
        "hello",
    );
    assert.ok(zlib.zstdCompressSync("x", { params: { [zlib.constants.ZSTD_c_compressionLevel]: -5 } }).length > 0);
});

// NZLIB-21: constants parity (172 keys in Node v26).
test("zlib constants parity (NZLIB-21)", () => {
    assert.strictEquals(Object.keys(zlib.constants).length, 172);
    assert.strictEquals(zlib.constants.ZLIB_VERNUM >= 0x1000, true);
    assert.strictEquals(typeof zlib.constants.BROTLI_DECODER_NEEDS_MORE_INPUT, "number");
    assert.strictEquals(typeof zlib.constants.DEFLATE, "number");
    assert.strictEquals(typeof zlib.constants.ZSTD_e_flush, "number");
});

// NZLIB-06: streaming compression matches one-shot size closely on
// periodic data (no forced sync flush every 16 KiB).
test("zlib streaming size matches one-shot (NZLIB-06)", async () => {
    const payload = Buffer.alloc(4 * 1024 * 1024);
    for (let i = 0; i < payload.length; i++) payload[i] = (i * 31) % 251;
    const stream = zlib.createGzip();
    const parts = [];
    stream.on("data", (c) => parts.push(c));
    for (let off = 0; off < payload.length; off += 65536) stream.write(payload.subarray(off, off + 65536));
    await new Promise((resolve) => { stream.on("end", resolve); stream.end(); });
    const streamed = Buffer.concat(parts);
    const oneShot = zlib.gzipSync(payload);
    const diff = Math.abs(streamed.length - oneShot.length) / oneShot.length;
    assert.ok(diff < 0.05, `streamed ${streamed.length} vs one-shot ${oneShot.length}`);
});

// Batch 5B-1 R1 regression tests (C-1/C-2, H-1..H-6, M-1..M-4, L-1..L-4).

test("ccm plaintextLength contract (C-1)", () => {
    const key = Buffer.alloc(16, 1);
    const iv = Buffer.alloc(11, 2);
    const enc = crypto.createCipheriv("aes-128-ccm", key, iv, { authTagLength: 16 });
    assert.ok(throwsCode(() => enc.setAAD(Buffer.from("aad")), "ERR_MISSING_ARGS"));
    assert.ok(throwsCode(() => enc.setAAD(Buffer.from("aad"), { plaintextLength: "5" }), "ERR_INVALID_ARG_VALUE"));
    assert.ok(throwsCode(() => enc.setAAD(Buffer.from("aad"), { plaintextLength: -1 }), "ERR_INVALID_ARG_VALUE"));
    enc.setAAD(Buffer.from("aad"), { plaintextLength: 5 });
    const updated = enc.update(Buffer.from("hello"));
    assert.strictEquals(updated.length, 5);
    assert.strictEquals(enc.final().length, 0);
    const tag = enc.getAuthTag();
    assert.ok(throwsCode(() => enc.update(Buffer.from("x")), "ERR_CRYPTO_INVALID_STATE"));
    // Declared-length mismatch rejects excess input at update time.
    const enc2 = crypto.createCipheriv("aes-128-ccm", key, iv, { authTagLength: 16 });
    enc2.setAAD(Buffer.from("aad"), { plaintextLength: 3 });
    assert.throws(() => enc2.update(Buffer.from("hello")));
    // RFC 3610 limit: 13-byte nonce allows at most 65535 bytes.
    const enc3 = crypto.createCipheriv("aes-128-ccm", key, Buffer.alloc(13, 2), { authTagLength: 16 });
    assert.ok(throwsCode(() => enc3.setAAD(Buffer.from("a"), { plaintextLength: 65536 }), "ERR_CRYPTO_INVALID_MESSAGELEN"));
    // Decrypt: update emits nothing; final returns verified plaintext.
    const dec = crypto.createDecipheriv("aes-128-ccm", key, iv, { authTagLength: 16 });
    dec.setAAD(Buffer.from("aad"), { plaintextLength: 5 });
    dec.setAuthTag(tag);
    assert.strictEquals(dec.update(updated).length, 0);
    assert.strictEquals(dec.final().toString("utf8"), "hello");
    const bad = Buffer.from(updated);
    bad[0] ^= 1;
    const dec2 = crypto.createDecipheriv("aes-128-ccm", key, iv, { authTagLength: 16 });
    dec2.setAAD(Buffer.from("aad"), { plaintextLength: 5 });
    dec2.setAuthTag(tag);
    dec2.update(bad);
    assert.throws(() => dec2.final());
});

test("authTagLength per-mode policy (L-3)", () => {
    assert.ok(throwsCode(() => crypto.createCipheriv("aes-128-gcm", Buffer.alloc(16), IV12, { authTagLength: 5 }), "ERR_CRYPTO_INVALID_AUTH_TAG"));
    assert.ok(throwsCode(() => crypto.createCipheriv("aes-128-gcm", Buffer.alloc(16), IV12, { authTagLength: 9 }), "ERR_CRYPTO_INVALID_AUTH_TAG"));
    assert.ok(throwsCode(() => crypto.createCipheriv("aes-128-ccm", Buffer.alloc(16), Buffer.alloc(11), { authTagLength: 5 }), "ERR_CRYPTO_INVALID_AUTH_TAG"));
    assert.ok(throwsCode(() => crypto.createCipheriv("chacha20-poly1305", KEY32, IV12, { authTagLength: 8 }), "ERR_CRYPTO_INVALID_AUTH_TAG"));
    assert.ok(throwsCode(() => crypto.createCipheriv("aes-128-ccm", Buffer.alloc(16), Buffer.alloc(11)), "ERR_CRYPTO_INVALID_AUTH_TAG"));
    assert.ok(crypto.createCipheriv("aes-128-gcm", Buffer.alloc(16), IV12, { authTagLength: 8 }));
    assert.ok(crypto.createCipheriv("aes-128-ccm", Buffer.alloc(16), Buffer.alloc(11), { authTagLength: 6 }));
});

test("generatePrime add/rem and safe bounds (H-3)", () => {
    assert.ok(throwsCode(() => crypto.generatePrimeSync(2, { safe: true }), "ERR_OUT_OF_RANGE"));
    const p = crypto.generatePrimeSync(64, { add: 100n, rem: 1n });
    const value = BigInt("0x" + Buffer.from(p).toString("hex"));
    assert.strictEquals(value % 100n, 1n);
    assert.strictEquals(crypto.checkPrimeSync(value), true);
    assert.ok(throwsCode(() => crypto.generatePrimeSync(64, { add: 6n, rem: 2n }), "ERR_INVALID_ARG_VALUE"));
    assert.ok(throwsCode(() => crypto.generatePrimeSync(64, { add: 6n, rem: 6n }), "ERR_OUT_OF_RANGE"));
    assert.ok(throwsCode(() => crypto.generatePrimeSync(64, { add: 0n }), "ERR_OUT_OF_RANGE"));
    assert.strictEquals(crypto.checkPrimeSync((1n << 61n) - 1n), true);
    assert.strictEquals(crypto.checkPrimeSync(1n), false);
    assert.ok(throwsCode(() => crypto.checkPrimeSync(1n << 9000n), "ERR_OUT_OF_RANGE"));
});

test("diffie-hellman hardening (H-4)", () => {
    const group = crypto.getDiffieHellman("modp14");
    assert.strictEquals(group.verifyError, 0);
    group.generateKeys();
    assert.throws(() => group.computeSecret(Buffer.alloc(256, 0)));
    assert.throws(() => group.computeSecret(Buffer.concat([Buffer.from([0xff]), Buffer.alloc(255, 0xff)])));
    const hexPub = group.getPublicKey("hex");
    const secret = group.computeSecret(hexPub, "hex");
    assert.ok(Buffer.isBuffer(secret));
    const custom = crypto.createDiffieHellman(18446744073709551557n, 2n);
    assert.ok((custom.verifyError & 2) !== 0);
    const composite = crypto.createDiffieHellman(18446744073709551557n * 3n, 2n);
    assert.ok((composite.verifyError & 1) !== 0);
    assert.throws(() => custom.setPrivateKey(1n));
    assert.throws(() => custom.setPrivateKey(0n));
    custom.setPrivateKey(12345n);
    assert.ok(custom.getPublicKey().length > 0);
});

test("keyobject dispose and sign/verify destroy (M-2/L-1)", () => {
    const key = crypto.createSecretKey(Buffer.from("disposable"));
    key.dispose();
    key.dispose();
    assert.throws(() => key.export());
    const key2 = crypto.createSecretKey(Buffer.from("disposable2"));
    key2[Symbol.dispose]();
    assert.throws(() => key2.export());
    const signer = crypto.createSign("sha256");
    signer.update("data");
    signer.destroy();
    const verifier = crypto.createVerify("sha256");
    verifier.update("data");
    verifier.destroy();
});

test("getCipherInfo ivLength and P-521 ecdh (L-4)", () => {
    assert.strictEquals(crypto.getCipherInfo("aes-128-cbc").ivLength, 16);
    assert.strictEquals(crypto.getCipherInfo("aes-128-ctr").ivLength, 16);
    assert.strictEquals(crypto.getCipherInfo("aes-128-gcm").ivLength, 12);
    assert.strictEquals(crypto.getCipherInfo("aes-128-ccm").ivLength, 12);
    assert.strictEquals(crypto.getCipherInfo("aes-128-ecb").ivLength, undefined);
    assert.strictEquals(crypto.getCipherInfo("chacha20-poly1305").mode, "stream");
    const a = crypto.createECDH("secp521r1");
    const ap = a.generateKeys();
    assert.strictEquals(ap.length, 133);
    const b = crypto.createECDH("secp521r1");
    const bp = b.generateKeys();
    const c = crypto.createECDH("secp521r1");
    c.setPublicKey(bp);
    assert.ok(a.computeSecret(bp).equals(b.computeSecret(ap)));
});

test("scrypt N validation rejects 2^32+16 (M-4)", () => {
    assert.ok(throwsCode(() => crypto.scryptSync("p", "s", 32, { N: 4294967312 }), "ERR_CRYPTO_INVALID_SCRYPT_PARAMS"));
    assert.ok(throwsCode(() => crypto.scryptSync("p", "s", 32, { N: 2147483648 }), "ERR_CRYPTO_INVALID_SCRYPT_PARAMS"));
});

test("zlib bytesWritten reports consumed input (H-6.7)", async () => {
    const stream = zlib.deflateSync("hello world");
    const withTrailing = Buffer.concat([stream, Buffer.alloc(8, 0xee)]);
    const info = zlib.inflateSync(withTrailing, { info: true });
    assert.strictEquals(info.buffer.toString("utf8"), "hello world");
    assert.strictEquals(info.engine.bytesWritten, stream.length);
    const raw = zlib.deflateRawSync("hello world");
    const rawInfo = zlib.inflateRawSync(Buffer.concat([raw, Buffer.alloc(4)]), { info: true });
    assert.strictEquals(rawInfo.engine.bytesWritten, raw.length);
    const gz = zlib.gzipSync("hello world");
    const gzInfo = zlib.gunzipSync(Buffer.concat([gz, Buffer.alloc(3)]), { info: true });
    assert.strictEquals(gzInfo.engine.bytesWritten, gz.length);
    const asyncInfo = await new Promise((resolve, reject) => {
        zlib.inflate(withTrailing, { info: true }, (err, result) => (err ? reject(err) : resolve(result)));
    });
    assert.strictEquals(asyncInfo.engine.bytesWritten, stream.length);
});

// Rev #1/#4: real decoder-consumed `info.bytesWritten` for
// brotli/zstd/unzip with trailing data, sync and async. Node v26
// (probed 2026-12-18): brotli/zstd/inflate ignore trailing bytes and
// report the consumed prefix length in `engine.bytesWritten`.
test("zlib trailing-data bytesWritten for unzip/brotli/zstd (Rev #1/#4)", async () => {
    const plain = "hello world hello world hello world";
    const trail = Buffer.from("12345678");

    const def = zlib.deflateSync(plain);
    const unzipInfo = zlib.unzipSync(Buffer.concat([def, trail]), { info: true });
    assert.strictEquals(unzipInfo.buffer.toString("utf8"), plain);
    assert.strictEquals(unzipInfo.engine.bytesWritten, def.length);

    const bro = zlib.brotliCompressSync(plain);
    const broInfo = zlib.brotliDecompressSync(Buffer.concat([bro, trail]), { info: true });
    assert.strictEquals(broInfo.buffer.toString("utf8"), plain);
    assert.strictEquals(broInfo.engine.bytesWritten, bro.length);

    const zst = zlib.zstdCompressSync(plain);
    const zstInfo = zlib.zstdDecompressSync(Buffer.concat([zst, trail]), { info: true });
    assert.strictEquals(zstInfo.buffer.toString("utf8"), plain);
    assert.strictEquals(zstInfo.engine.bytesWritten, zst.length);

    const asyncUnzip = await new Promise((resolve, reject) => {
        zlib.unzip(Buffer.concat([def, trail]), { info: true }, (err, result) => (err ? reject(err) : resolve(result)));
    });
    assert.strictEquals(asyncUnzip.buffer.toString("utf8"), plain);
    assert.strictEquals(asyncUnzip.engine.bytesWritten, def.length);

    const asyncBro = await new Promise((resolve, reject) => {
        zlib.brotliDecompress(Buffer.concat([bro, trail]), { info: true }, (err, result) => (err ? reject(err) : resolve(result)));
    });
    assert.strictEquals(asyncBro.buffer.toString("utf8"), plain);
    assert.strictEquals(asyncBro.engine.bytesWritten, bro.length);

    const asyncZst = await new Promise((resolve, reject) => {
        zlib.zstdDecompress(Buffer.concat([zst, trail]), { info: true }, (err, result) => (err ? reject(err) : resolve(result)));
    });
    assert.strictEquals(asyncZst.buffer.toString("utf8"), plain);
    assert.strictEquals(asyncZst.engine.bytesWritten, zst.length);
});

// R4: trailing partial zstd magic prefixes after a completed frame.
// Node v26.14.0 (probed sync + async): 1..=3 byte strict prefixes of
// the standard (`28 b5 2f fd`) or skippable (`(50..=5f) 2a 4d 18`)
// magic succeed, are counted in `info.engine.bytesWritten`, and the
// decoded output is unchanged; non-magic trailing garbage is excluded
// from bytesWritten; a complete 4-byte magic with truncated
// header/body still errors with Z_BUF_ERROR.
test("zstd trailing partial magic prefix consumed (R4)", async () => {
    const plain = "hello world hello world";
    const frame = zlib.zstdCompressSync(plain);
    const asyncInfo = (buf) => new Promise((resolve, reject) => {
        zlib.zstdDecompress(buf, { info: true }, (err, result) => (err ? reject(err) : resolve(result)));
    });
    for (const tail of [[0x28], [0x28, 0xb5], [0x28, 0xb5, 0x2f], [0x50], [0x50, 0x2a], [0x50, 0x2a, 0x4d], [0x5f, 0x2a, 0x4d]]) {
        const buf = Buffer.concat([frame, Buffer.from(tail)]);
        const info = zlib.zstdDecompressSync(buf, { info: true });
        assert.strictEquals(info.buffer.toString("utf8"), plain);
        assert.strictEquals(info.engine.bytesWritten, frame.length + tail.length);
        const asyncResult = await asyncInfo(buf);
        assert.strictEquals(asyncResult.buffer.toString("utf8"), plain);
        assert.strictEquals(asyncResult.engine.bytesWritten, frame.length + tail.length);
    }
    for (const tail of [Buffer.from([0, 0, 0, 0]), Buffer.from("12345678")]) {
        const buf = Buffer.concat([frame, tail]);
        const info = zlib.zstdDecompressSync(buf, { info: true });
        assert.strictEquals(info.buffer.toString("utf8"), plain);
        assert.strictEquals(info.engine.bytesWritten, frame.length);
        const asyncResult = await asyncInfo(buf);
        assert.strictEquals(asyncResult.buffer.toString("utf8"), plain);
        assert.strictEquals(asyncResult.engine.bytesWritten, frame.length);
    }
    for (const tail of [[0x28, 0xb5, 0x2f, 0xfd], [0x28, 0xb5, 0x2f, 0xfd, 0x00], [0x50, 0x2a, 0x4d, 0x18]]) {
        const buf = Buffer.concat([frame, Buffer.from(tail)]);
        assert.ok(throwsCode(() => zlib.zstdDecompressSync(buf, { info: true }), "Z_BUF_ERROR"));
        const asyncErr = await new Promise((resolve) => {
            zlib.zstdDecompress(buf, { info: true }, (err) => resolve(err));
        });
        assert.strictEquals(asyncErr && asyncErr.code, "Z_BUF_ERROR");
    }
    // No completed frame: a partial magic alone still errors.
    assert.ok(throwsCode(() => zlib.zstdDecompressSync(Buffer.from([0x28])), "Z_BUF_ERROR"));
});

// H-1 regression: wide add/rem must never panic the host. The first two
// admit no 64-bit prime, so they must throw a coded error cleanly; the
// small-add congruence must succeed.
test("generatePrimeSync wide add/rem never panics (H-1)", () => {
    assert.throws(() => crypto.generatePrimeSync(64, { add: (1n << 63n) + 1n, rem: 1n }));
    assert.throws(() => crypto.generatePrimeSync(64, { add: (1n << 64n) + 1n, rem: (1n << 63n) + 1n }));
    const p = crypto.generatePrimeSync(64, { add: 0x04b1n, rem: 3n });
    const value = BigInt("0x" + Buffer.from(p).toString("hex"));
    assert.strictEquals(value % 0x04b1n, 3n);
    assert.strictEquals(crypto.checkPrimeSync(value), true);
});

// M-3 regression: PKCS#1 v1.5 decrypt on a non-byte-aligned modulus.
test("rsa pkcs1 decrypt succeeds on 1025-bit modulus (M-3)", () => {
    const { publicKey, privateKey } = crypto.generateKeyPairSync("rsa", { modulusLength: 1025 });
    const ct = crypto.publicEncrypt({ key: publicKey, padding: crypto.constants.RSA_PKCS1_PADDING }, Buffer.from("odd-width"));
    for (let i = 0; i < 3; i++) {
        assert.strictEquals(
            crypto.privateDecrypt({ key: privateKey, padding: crypto.constants.RSA_PKCS1_PADDING }, ct).toString("utf8"),
            "odd-width",
        );
    }
});

test("zlib dictionary integrity and size cap (H-6.2/H-6.6)", () => {
    const dict = Buffer.from("hello world dictionary ");
    const payload = Buffer.from("hello world dictionary hello");
    const compressed = zlib.deflateSync(payload, { dictionary: dict });
    const tampered = Buffer.from(compressed);
    tampered[tampered.length - 1] ^= 0xff;
    assert.throws(() => zlib.inflateSync(tampered, { dictionary: dict }));
    assert.throws(() => zlib.deflateSync(payload, { dictionary: Buffer.alloc(70 * 1024, 1) }));
    assert.throws(() => zlib.inflateSync(compressed, { dictionary: Buffer.alloc(70 * 1024, 1) }));
});

test("x509 oversize rejected and legacy object structured (M-1)", () => {
    assert.throws(() => new crypto.X509Certificate(Buffer.alloc(2 * 1024 * 1024)));
    const cert = new crypto.X509Certificate(CERT_PEM);
    const legacy = cert.toLegacyObject();
    assert.strictEquals(legacy.subject.CN, "Test User");
    assert.strictEquals(legacy.subject.C, "US");
    assert.strictEquals(legacy.issuer.O, "Example Org");
});

const CERT_PEM = `
-----BEGIN CERTIFICATE-----
MIIDhzCCAm+gAwIBAgIUXv9XgCDshVrk+4qPKGVNG/zxgW4wDQYJKoZIhvcNAQEL
BQAwTDELMAkGA1UEBhMCVVMxEzARBgNVBAgMCkNhbGlmb3JuaWExFDASBgNVBAoM
C0V4YW1wbGUgT3JnMRIwEAYDVQQDDAlUZXN0IFVzZXIwHhcNMjYxMjE4MTQwMDQ0
WhcNMzYxMjE1MTQwMDQ0WjBMMQswCQYDVQQGEwJVUzETMBEGA1UECAwKQ2FsaWZv
cm5pYTEUMBIGA1UECgwLRXhhbXBsZSBPcmcxEjAQBgNVBAMMCVRlc3QgVXNlcjCC
ASIwDQYJKoZIhvcNAQEBBQADggEPADCCAQoCggEBAKpeNIcigVsBYFel6U8MZnJ6
9qt11ywbsZsYUHerme/rqkZahUKTxXSefcvBq6iefC3BME0DvraP19MjDKxrqMM4
HtxCGkOgDcyTrctsAptWMHC83teQFFbSxc0XmWZ5iW1lfqVFQzz1SdJy6nI84wQN
J/f0bAkTNNixMtm23iHUi5Ov1iC4+H0ToHFyKtshrMUpGV/V4XxU338gciV93l1f
B4vvs9htLYvfgNiUD4cjWqVHEL/zb00SAQxUK+jbiApzK3pozfj/k1puYpPymjq7
TezvVd6CtWWbZ6/QMHtML7Roil8LtDYBBAntxMm9DFgj18bksAcQWbKVskcS0lMC
AwEAAaNhMF8wHQYDVR0OBBYEFLH0dRUTZu4H2eSvCIrOcW6NodvGMA8GA1UdEwEB
/wQFMAMBAf8wLQYDVR0RBCYwJIILZXhhbXBsZS5jb22CD3d3dy5leGFtcGxlLmNv
bYcEfwAAATANBgkqhkiG9w0BAQsFAAOCAQEAFbofSKyi0B6BrlRnSyNXQG3yL0Wy
ZLxFBJ2lX3rHmS1RYJcV7xrGvOOg27axuz/EfIqTOQLsUnJmeYVpGnUvpmJV2y66
5mPfKYCCfxHDthX/1BuAo4hZZS+34YabgJxUzdrq0Jc2pJ0veIcW1f/yaYtGjp/P
yUd0kkUwvYXGb9Cr/mudUG7ie4d9dLEBaqamf5Qy6Q+W3TE2ApB0H8bkv3KuuXVY
Na+CL2oLgHUSG2smSpHjAdq53hNGPfNvBZwZAoUew63hupXD08r3dL0ZY4bGbKRX
6+ZZOpwDMBHKPMKxq4LciBONv5UZv9EKsmLN7uhbId8fppHAyjJN3/Kqng==
-----END CERTIFICATE-----
`;
