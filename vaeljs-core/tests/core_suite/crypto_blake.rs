//! V8 integration tests for BLAKE2b, BLAKE2s, and BLAKE3 in `vael:crypto`.

use std::fs;

use vaeljs_core::Runtime;

fn run_js(source: &str) {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.js");
    fs::write(&file, source).expect("write source");
    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&file).expect("module assertions");
}

#[test]
fn blake_exports_and_kats() {
    run_js(
        r#"
import {
    blake2b,
    blake2s,
    blake3,
    blake3DeriveKey,
    blake3Keyed,
} from "vael:crypto";

const reg = Vael.getBuiltInModule("vael:crypto");
for (const name of ["blake2b", "blake2s", "blake3", "blake3DeriveKey", "blake3Keyed"]) {
    if (typeof reg[name] !== "function") throw new Error(`${name} missing from registry`);
}
if (blake3 !== reg.blake3 || blake3Keyed !== reg.blake3Keyed || blake3DeriveKey !== reg.blake3DeriveKey) {
    throw new Error("blake3 identity mismatch");
}
if (blake2b !== reg.blake2b || blake2s !== reg.blake2s) {
    throw new Error("blake2 identity mismatch");
}

function toHex(bytes) {
    return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

function asciiBytes(str) {
    return Uint8Array.from(str, (c) => c.charCodeAt(0));
}

// BLAKE3 official empty-input vector (32 bytes and 64 bytes XOF)
const b3Empty = blake3("");
if (!(b3Empty instanceof Uint8Array) || b3Empty.length !== 32) throw new Error("blake3 default len");
if (toHex(b3Empty) !== "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262") {
    throw new Error("blake3 empty KAT mismatch");
}
const b3Xof = blake3(new Uint8Array(0), { outputLength: 64 });
if (b3Xof.length !== 64 || toHex(b3Xof.subarray(0, 32)) !== toHex(b3Empty)) {
    throw new Error("blake3 XOF prefix mismatch");
}
const b3Max = blake3("abc", { outputLength: 65536 });
if (b3Max.length !== 65536) throw new Error("blake3 64KiB XOF length");

// BLAKE3 keyed MAC & deriveKey official vectors
const key32 = asciiBytes("whats the Elvish word for friend");
const b3Keyed = blake3Keyed(key32, new Uint8Array(0));
if (toHex(b3Keyed) !== "92b2b75604ed3c761f9d6f62392c8a9227ad0ea3f09573e783f1498a4ed60d26") {
    throw new Error("blake3Keyed KAT mismatch");
}
const b3Derived = blake3DeriveKey("BLAKE3 2019-12-27 16:29:52 test vectors context", "");
if (toHex(b3Derived) !== "2cc39783c223154fea8dfb7c1b1660f2ac2dcbd1c1de8277b0b0dd39b7e50d7d") {
    throw new Error("blake3DeriveKey KAT mismatch");
}

// BLAKE2b RFC 7693 KATs + keyed
const b2bAbc = blake2b("abc");
if (b2bAbc.length !== 64) throw new Error("blake2b default len");
if (toHex(b2bAbc) !== "ba80a53f981c4d0d6a2797b69f12f6e94c212f14685ac4b74b12bb6fdbffa2d17d87c5392aab792dc252d5de4533cc9518d38aa8dbf1925ab92386edd4009923") {
    throw new Error("blake2b abc KAT mismatch");
}
if (toHex(blake2b("", { outputLength: 32 })) !== "0e5751c026e543b2e8ab2eb06099daa1d1e5df47778f7787faab45cdf12fe3a8") {
    throw new Error("blake2b empty 32 KAT mismatch");
}
if (toHex(blake2b("hello blake2b", { key: asciiBytes("secret-key"), outputLength: 32 })) !==
    "8eda83f2d50d176e33cecba8ef8f6122e3ef632665eba00f888336f406c0f0e2") {
    throw new Error("blake2b keyed KAT mismatch");
}
if (toHex(blake2b("abc", { key: new Uint8Array(0) })) !== toHex(b2bAbc)) {
    throw new Error("blake2b empty key equivalence");
}

// BLAKE2s RFC 7693 KATs + keyed
const b2sAbc = blake2s("abc");
if (b2sAbc.length !== 32) throw new Error("blake2s default len");
if (toHex(b2sAbc) !== "508c5e8c327c14e2e1a72ba34eeb452f37458b209ed63a294d999b4c86675982") {
    throw new Error("blake2s abc KAT mismatch");
}
if (toHex(blake2s("", { outputLength: 16 })) !== "64550d6ffe2c0a01a14aba1eade0200c") {
    throw new Error("blake2s empty 16 KAT mismatch");
}
if (toHex(blake2s("hello blake2s", { key: asciiBytes("secret-key"), outputLength: 20 })) !==
    "cea6908e122bf1f2f42e9e1facd9dbc9d65bb0df") {
    throw new Error("blake2s keyed KAT mismatch");
}
"#,
    );
}

#[test]
fn blake_rejects_bad_buffers_options_ranges_and_keys() {
    run_js(
        r#"
import {
    blake2b,
    blake2s,
    blake3,
    blake3DeriveKey,
    blake3Keyed,
} from "vael:crypto";

function expectTypeError(fn, label) {
    let threw = false;
    try {
        fn();
    } catch (err) {
        threw = err instanceof TypeError;
    }
    if (!threw) throw new Error(`${label}: expected TypeError`);
}

function expectRangeError(fn, label) {
    let threw = false;
    try {
        fn();
    } catch (err) {
        threw = err instanceof RangeError;
    }
    if (!threw) throw new Error(`${label}: expected RangeError`);
}

function expectCode(fn, code, label) {
    let actual = null;
    try {
        fn();
    } catch (err) {
        actual = err.code;
    }
    if (actual !== code) throw new Error(`${label}: expected ${code}, got ${actual}`);
}

const key32 = new Uint8Array(32);

// Range checks
for (const bad of [0, -1, 1.5, NaN, Infinity, 65537]) {
    expectRangeError(() => blake3("a", { outputLength: bad }), `blake3 len ${bad}`);
    expectRangeError(() => blake3Keyed(key32, "a", { outputLength: bad }), `blake3Keyed len ${bad}`);
    expectRangeError(() => blake3DeriveKey("ctx", "a", { outputLength: bad }), `blake3DeriveKey len ${bad}`);
}
for (const bad of [0, -1, 1.5, NaN, 65]) {
    expectRangeError(() => blake2b("a", { outputLength: bad }), `blake2b len ${bad}`);
}
for (const bad of [0, -1, 1.5, NaN, 33]) {
    expectRangeError(() => blake2s("a", { outputLength: bad }), `blake2s len ${bad}`);
}

// Key lengths
expectCode(() => blake3Keyed(new Uint8Array(31), "a"), "VAEL_CRYPTO_KEY", "blake3Keyed 31");
expectCode(() => blake3Keyed(new Uint8Array(33), "a"), "VAEL_CRYPTO_KEY", "blake3Keyed 33");
expectCode(() => blake2b("a", { key: new Uint8Array(65) }), "VAEL_CRYPTO_KEY", "blake2b key 65");
expectCode(() => blake2s("a", { key: new Uint8Array(33) }), "VAEL_CRYPTO_KEY", "blake2s key 33");

// Type checks & strict own-property options
expectTypeError(() => blake3(), "blake3 0 args");
expectTypeError(() => blake3("a", {}, "extra"), "blake3 3 args");
expectTypeError(() => blake3(123), "blake3 num");
expectTypeError(() => blake3Keyed("not-bytes", "a"), "blake3Keyed string key");
expectTypeError(() => blake3DeriveKey(123, "a"), "blake3DeriveKey num ctx");
expectTypeError(() => blake3("a", { outputLength: "32" }), "outputLength string");
expectTypeError(() => blake3("a", { unknown: 1 }), "unknown option");
expectTypeError(() => blake3("a", Object.create({ outputLength: 32 })), "inherited option");
expectTypeError(() => blake3("a", new Proxy({}, {})), "proxy option");
expectTypeError(() => blake3("a", { get outputLength() { return 32; } }), "getter option");
expectTypeError(() => blake2b("a", { key: "string-key" }), "blake2b string key");

// Buffer safety: SharedArrayBuffer -> TypeError; non-shared resizable buffers
// are snapshotted and accepted; detached -> VAEL_CRYPTO_DETACHED
const shared = new SharedArrayBuffer(32);
const sharedView = new Uint8Array(shared);
const resizable = new ArrayBuffer(32, { maxByteLength: 64 });
const resView = new Uint8Array(resizable);
const plain = new Uint8Array(32);
function sameBytes(left, right) {
    if (left.length !== right.length) return false;
    for (let i = 0; i < left.length; i += 1) if (left[i] !== right[i]) return false;
    return true;
}
if (!sameBytes(blake3(resView), blake3(plain))) throw new Error("blake3 resizable");
if (!sameBytes(blake3Keyed(resView, "a"), blake3Keyed(plain, "a"))) throw new Error("blake3Keyed key resizable");
if (!sameBytes(blake3Keyed(key32, resView), blake3Keyed(key32, plain))) throw new Error("blake3Keyed data resizable");
if (!sameBytes(blake3DeriveKey("ctx", resView), blake3DeriveKey("ctx", plain))) throw new Error("blake3DeriveKey resizable");
if (!sameBytes(blake2b(resView), blake2b(plain))) throw new Error("blake2b resizable");
if (!sameBytes(blake2b("a", { key: resView }), blake2b("a", { key: plain }))) throw new Error("blake2b key resizable");
if (!sameBytes(blake2s(resView), blake2s(plain))) throw new Error("blake2s resizable");
if (!sameBytes(blake2s("a", { key: resView }), blake2s("a", { key: plain }))) throw new Error("blake2s key resizable");
expectTypeError(() => blake3(sharedView), "blake3 shared");
expectTypeError(() => blake3Keyed(sharedView, "a"), "blake3Keyed key shared");
expectTypeError(() => blake3Keyed(key32, sharedView), "blake3Keyed data shared");
expectTypeError(() => blake3DeriveKey("ctx", sharedView), "blake3DeriveKey shared");
expectTypeError(() => blake2b(sharedView), "blake2b shared");
expectTypeError(() => blake2b("a", { key: sharedView }), "blake2b key shared");
expectTypeError(() => blake2s(sharedView), "blake2s shared");
expectTypeError(() => blake2s("a", { key: sharedView }), "blake2s key shared");
const det = new ArrayBuffer(32);
const detView = new Uint8Array(det);
det.transfer();

expectCode(() => blake3(detView), "VAEL_CRYPTO_DETACHED", "blake3 detached");
expectCode(() => blake3Keyed(detView, "a"), "VAEL_CRYPTO_DETACHED", "blake3Keyed key detached");
expectCode(() => blake3Keyed(key32, detView), "VAEL_CRYPTO_DETACHED", "blake3Keyed data detached");
expectCode(() => blake3DeriveKey("ctx", detView), "VAEL_CRYPTO_DETACHED", "blake3DeriveKey detached");
expectCode(() => blake2b(detView), "VAEL_CRYPTO_DETACHED", "blake2b detached");
expectCode(() => blake2b("a", { key: detView }), "VAEL_CRYPTO_DETACHED", "blake2b key detached");
expectCode(() => blake2s(detView), "VAEL_CRYPTO_DETACHED", "blake2s detached");
expectCode(() => blake2s("a", { key: detView }), "VAEL_CRYPTO_DETACHED", "blake2s key detached");

// Object.prototype.code pollution resilience
Object.defineProperty(Object.prototype, "code", {
    configurable: true,
    set() { throw new Error("polluted code setter"); },
    get() { return "POLLUTED"; },
});
try {
    expectCode(() => blake3Keyed(new Uint8Array(1), "a"), "VAEL_CRYPTO_KEY", "polluted code");
} finally {
    delete Object.prototype.code;
}
"#,
    );
}
