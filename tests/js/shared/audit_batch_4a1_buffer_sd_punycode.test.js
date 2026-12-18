// Audit Batch 4A-1 regression suite: node:buffer (NBUF-*),
// node:string_decoder (NSD-*), node:punycode (NPUNY-*).
// Runs identically on vjs (V8) and vjs-lite (QuickJS).
import test from "vael:test";
import assert from "node:assert/strict";
import bufferMod, {
    Buffer,
    Blob,
    File,
    atob,
    btoa,
    isUtf8,
    isAscii,
    isLatin1,
    constants,
    kMaxLength,
    kStringMaxLength,
    INSPECT_MAX_BYTES,
    transcode,
    resolveObjectURL,
} from "node:buffer";
import { StringDecoder } from "node:string_decoder";
import punycode, {
    version as punyVersion,
    ucs2,
    encode as punyEncode,
    decode as punyDecode,
    toASCII,
    toUnicode,
} from "node:punycode";

function throwsWith(fn, check) {
    let err;
    try {
        fn();
    } catch (e) {
        err = e;
    }
    assert.ok(err !== undefined, "expected function to throw");
    if (check) check(err);
    return err;
}

function bytesOf(buf) {
    return Array.from(buf);
}

// ---------------------------------------------------------------------------
// node:buffer — exports, constants, allocation (NBUF-17/18/19/27/28)
// ---------------------------------------------------------------------------

test("NBUF-17/18 buffer exports include File and Node v26 additions", () => {
    assert.equal(typeof File, "function");
    assert.equal(File, globalThis.File);
    assert.equal(bufferMod.File, File);
    assert.equal(typeof transcode, "function");
    assert.equal(typeof resolveObjectURL, "function");
    assert.equal(typeof isLatin1, "function");
    assert.equal(kMaxLength, 9007199254740991);
    assert.equal(kStringMaxLength, 536870888);
    assert.equal(constants.MAX_LENGTH, 9007199254740991);
    assert.equal(constants.MAX_STRING_LENGTH, 536870888);
    assert.equal(INSPECT_MAX_BYTES, 50);
    assert.equal(bufferMod.kMaxLength, kMaxLength);
    assert.equal(bufferMod.INSPECT_MAX_BYTES, 50);
    const file = new File(["hello"], "hello.txt", { type: "text/plain" });
    assert.equal(file.name, "hello.txt");
    assert.equal(file.size, 5);
    assert.equal(Object.prototype.toString.call(file), "[object File]");
});

test("NBUF-19/27/28 alloc validation, truncation, and poolSize default", () => {
    assert.equal(Buffer.poolSize, 65536);
    assert.equal(Buffer.alloc(1.5).length, 1);
    assert.equal(Buffer.alloc(0.9).length, 0);
    assert.deepEqual(bytesOf(Buffer.alloc(2.5, 0x61)), [0x61, 0x61]);
    throwsWith(() => Buffer.alloc("4"), (e) => {
        assert.ok(e instanceof TypeError);
        assert.equal(e.code, "ERR_INVALID_ARG_TYPE");
    });
    throwsWith(() => Buffer.alloc(-1), (e) => {
        assert.ok(e instanceof RangeError);
        assert.equal(e.code, "ERR_OUT_OF_RANGE");
    });
    throwsWith(() => Buffer.alloc(NaN), (e) => assert.equal(e.code, "ERR_OUT_OF_RANGE"));
    throwsWith(() => Buffer.allocUnsafe("4"), (e) => assert.equal(e.code, "ERR_INVALID_ARG_TYPE"));
    throwsWith(() => Buffer.alloc(constants.MAX_LENGTH + 1), (e) => {
        assert.ok(e instanceof RangeError);
        assert.equal(e.code, "ERR_OUT_OF_RANGE");
    });
    throwsWith(() => Buffer.concat([Buffer.from([1])], -1), (e) => assert.equal(e.code, "ERR_OUT_OF_RANGE"));
    throwsWith(() => Buffer.concat([Buffer.from([1])], 1.5), (e) => assert.equal(e.code, "ERR_OUT_OF_RANGE"));
    throwsWith(() => Buffer.concat([Buffer.from([1])], "2"), (e) => assert.equal(e.code, "ERR_INVALID_ARG_TYPE"));
});

test("NBUF-10/13 slab pooling for allocUnsafe; safe constructors are unpooled", () => {
    const a = Buffer.allocUnsafe(8);
    const b = Buffer.allocUnsafe(8);
    assert.equal(a.buffer, b.buffer);
    assert.ok(a.buffer.byteLength >= 65536);
    assert.deepEqual(bytesOf(a), [0, 0, 0, 0, 0, 0, 0, 0]);
    const slow = Buffer.allocUnsafeSlow(8);
    assert.equal(slow.buffer.byteLength, 8);
    assert.equal(slow.byteOffset, 0);
    // Safe public constructors use independent exact-sized backing
    // stores: `.buffer` never exposes a shared pool slab.
    const fromText = Buffer.from("x");
    assert.equal(fromText.buffer.byteLength, fromText.byteLength);
    assert.equal(fromText.byteOffset, 0);
    const fromBytes = Buffer.from([1, 2, 3]);
    assert.equal(fromBytes.buffer.byteLength, 3);
    assert.equal(fromBytes.byteOffset, 0);
    const allocated = Buffer.alloc(4);
    assert.equal(allocated.buffer.byteLength, 4);
    assert.equal(allocated.byteOffset, 0);
    const concatenated = Buffer.concat([Buffer.from([1]), Buffer.from([2, 3])]);
    assert.equal(concatenated.buffer.byteLength, concatenated.byteLength);
    assert.equal(concatenated.byteOffset, 0);
    const copied = Buffer.copyBytesFrom(new Uint8Array([9, 8, 7]));
    assert.equal(copied.buffer.byteLength, copied.byteLength);
    assert.equal(copied.byteOffset, 0);
    const big = Buffer.allocUnsafe(40000);
    assert.equal(big.buffer.byteLength, 40000);
    Buffer.poolSize = 8192;
    try {
        assert.ok(Buffer.allocUnsafe(8).buffer.byteLength >= 8192);
    } finally {
        Buffer.poolSize = 65536;
    }
});

// ---------------------------------------------------------------------------
// node:buffer — encodings and surrogates (NBUF-14/15/16/20/21)
// ---------------------------------------------------------------------------

test("NBUF-14 lone surrogates decode as U+FFFD on both engines", () => {
    assert.deepEqual(bytesOf(Buffer.from("\ud800")), [239, 191, 189]);
    assert.deepEqual(bytesOf(Buffer.from("🚀".slice(0, 1))), [239, 191, 189]);
    assert.equal(Buffer.byteLength("\ud800", "utf8"), 3);
    assert.equal(Buffer.byteLength("🚀".slice(0, 1), "utf8"), 3);
    assert.deepEqual(bytesOf(Buffer.from("\udc00")), [239, 191, 189]);
});

test("NBUF-15 utf16le preserves lone surrogates in both directions", () => {
    assert.deepEqual(bytesOf(Buffer.from("\ud800", "utf16le")), [0, 216]);
    const decoded = Buffer.from([0, 216]).toString("utf16le");
    assert.equal(decoded.length, 1);
    assert.equal(decoded.charCodeAt(0), 0xd800);
    const pair = Buffer.from("🚀", "utf16le");
    assert.deepEqual(bytesOf(pair), [0x3d, 0xd8, 0x80, 0xde]);
    assert.equal(pair.toString("utf16le"), "🚀");
    assert.equal(Buffer.byteLength("\ud800", "utf16le"), 2);
    const mixed = Buffer.from([0x61, 0x00, 0x00, 0xd8, 0x62, 0x00]);
    assert.equal(mixed.toString("utf16le").length, 3);
    assert.equal(mixed.toString("utf16le").charCodeAt(1), 0xd800);
});

test("NBUF-16 operations above 16/64 MiB match Node.js", () => {
    assert.equal(Buffer.from("a".repeat(17 * 1024 * 1024)).length, 17 * 1024 * 1024);
    assert.equal(Buffer.byteLength("a".repeat(70 * 1024 * 1024)), 70 * 1024 * 1024);
    const big = Buffer.alloc(70 * 1024 * 1024, 0x61);
    assert.equal(big.toString("latin1").length, 70 * 1024 * 1024);
    assert.equal(big.toString("base64").length, 97867096);
    assert.equal(big.toString("hex").length, 140 * 1024 * 1024);
});

test("NBUF-20 latin1/ascii writes truncate per code unit", () => {
    assert.deepEqual(bytesOf(Buffer.from("€", "latin1")), [0xac]);
    assert.deepEqual(bytesOf(Buffer.from("é", "ascii")), [0xe9]);
    assert.deepEqual(bytesOf(Buffer.from("🚀", "latin1")), [0x3d, 0x80]);
    assert.deepEqual(bytesOf(Buffer.from("\ud800", "ascii")), [0]);
    assert.equal(Buffer.byteLength("🚀", "latin1"), 2);
    assert.equal(Buffer.byteLength("€", "latin1"), 1);
    // Decode-side masking is unchanged (Node.js parity).
    assert.equal(Buffer.from([0xe9]).toString("ascii"), "i");
});

test("NBUF-21 base64 decoding is lenient like Node.js", () => {
    assert.deepEqual(bytesOf(Buffer.from("a-b_", "base64")), [0x6b, 0xe6, 0xff]);
    assert.deepEqual(bytesOf(Buffer.from("a+b/", "base64url")), [0x6b, 0xe6, 0xff]);
    assert.equal(Buffer.from("aGVs!bG8=", "base64").toString(), "hello");
    assert.equal(Buffer.from("aGVs\nbG8=", "base64").toString(), "hello");
    assert.deepEqual(bytesOf(Buffer.from("YQ", "base64")), [97]);
    assert.deepEqual(bytesOf(Buffer.from("Y", "base64")), []);
    assert.equal(Buffer.byteLength("aGVs!bG8=", "base64"), 6);
    assert.equal(Buffer.byteLength("YQ==", "base64"), 1);
});

test("NBUF-07 write() only encodes the needed prefix", () => {
    const buf = Buffer.alloc(4);
    assert.equal(buf.write("a".repeat(20 * 1024 * 1024), 0, 2), 2);
    assert.equal(buf.toString(), "aa\0\0");
    const buf2 = Buffer.alloc(4, 0x61);
    assert.equal(buf2.write("🚀", 0, 2), 0);
    assert.deepEqual(bytesOf(buf2), [0x61, 0x61, 0x61, 0x61]);
    const buf3 = Buffer.alloc(8);
    assert.equal(buf3.write("aGVs!bG8=", "base64"), 5);
    assert.equal(buf3.toString("utf8", 0, 5), "hello");
});

// ---------------------------------------------------------------------------
// node:buffer — copy/fill/compare validation (NBUF-22/27)
// ---------------------------------------------------------------------------

test("NBUF-22 copy validates sourceStart and negative offsets", () => {
    const src = Buffer.from([1, 2, 3, 4, 5, 6]);
    throwsWith(() => src.copy(Buffer.alloc(4), -1), (e) => assert.equal(e.code, "ERR_OUT_OF_RANGE"));
    throwsWith(() => src.copy(Buffer.alloc(4), 0, 10), (e) => assert.equal(e.code, "ERR_OUT_OF_RANGE"));
    throwsWith(() => src.copy(Buffer.alloc(4), 0, -1), (e) => assert.equal(e.code, "ERR_OUT_OF_RANGE"));
    const dst = Buffer.alloc(4);
    assert.equal(src.copy(dst, 0, 0, 10), 4);
    assert.deepEqual(bytesOf(dst), [1, 2, 3, 4]);
    assert.equal(src.copy(Buffer.alloc(4), 5), 0);
    assert.equal(src.copy(Buffer.alloc(4), 0, 3, 2), 0);
});

test("NBUF-22 fill validates offset/end like Node.js", () => {
    throwsWith(() => Buffer.alloc(4).fill(1, 2, 99), (e) => assert.equal(e.code, "ERR_OUT_OF_RANGE"));
    throwsWith(() => Buffer.alloc(4).fill(1, -1), (e) => assert.equal(e.code, "ERR_OUT_OF_RANGE"));
    throwsWith(() => Buffer.alloc(4).fill(1, 0, -1), (e) => assert.equal(e.code, "ERR_OUT_OF_RANGE"));
    throwsWith(() => Buffer.alloc(4).fill(1, 0.5), (e) => assert.equal(e.code, "ERR_OUT_OF_RANGE"));
    throwsWith(() => Buffer.alloc(4).fill(1, "1"), (e) => {
        assert.ok(e instanceof TypeError);
        assert.equal(e.code, "ERR_INVALID_ARG_TYPE");
    });
    const filled = Buffer.alloc(4).fill(1, 5);
    assert.deepEqual(bytesOf(filled), [0, 0, 0, 0]);
    assert.deepEqual(bytesOf(Buffer.alloc(4).fill("ab", 1, 3)), [0, 0x61, 0x62, 0]);
});

test("compare validates integer ranges (NBUF-27)", () => {
    const buf = Buffer.from([1, 2]);
    throwsWith(() => buf.compare(Buffer.from([1, 2]), 0.5), (e) => assert.equal(e.code, "ERR_OUT_OF_RANGE"));
    throwsWith(() => buf.compare(Buffer.from([1, 2]), 0, 99), (e) => assert.equal(e.code, "ERR_OUT_OF_RANGE"));
    throwsWith(() => buf.compare(Buffer.from([1, 2]), "0"), (e) => assert.equal(e.code, "ERR_INVALID_ARG_TYPE"));
    assert.equal(buf.compare(Buffer.from([1, 2]), 99), 1);
    assert.equal(buf.compare(Buffer.from([1, 2]), 0, undefined, 99), -1);
    assert.equal(Buffer.compare(Buffer.from("a"), Buffer.from("b")), -1);
});

// ---------------------------------------------------------------------------
// node:buffer — numeric access (NBUF-04/23, receiver validation NBUF-03)
// ---------------------------------------------------------------------------

test("NBUF-23 variable-width read/write LE/BE", () => {
    const buf = Buffer.from([1, 2, 3, 4]);
    assert.equal(buf.readUIntLE(0, 3), 197121);
    assert.equal(buf.readUIntBE(0, 3), 66051);
    assert.equal(Buffer.from([0xff, 0xff]).readIntLE(0, 2), -1);
    assert.equal(Buffer.from([0xff, 0xff]).readIntBE(0, 2), -1);
    assert.equal(buf.readUintLE(0, 2), 513);
    const out = Buffer.alloc(6);
    assert.equal(out.writeUIntLE(0xffffff, 0, 3), 3);
    assert.deepEqual(bytesOf(out.subarray(0, 3)), [255, 255, 255]);
    out.writeIntBE(-2, 3, 3);
    assert.equal(out.readIntBE(3, 3), -2);
    throwsWith(() => buf.readUIntLE(0, 0), (e) => assert.equal(e.code, "ERR_OUT_OF_RANGE"));
    throwsWith(() => buf.readUIntLE(0, 7), (e) => assert.equal(e.code, "ERR_OUT_OF_RANGE"));
    throwsWith(() => out.writeUIntLE(0x1000000, 0, 3), (e) => assert.equal(e.code, "ERR_OUT_OF_RANGE"));
});

test("fixed-width numeric accessors still round-trip", () => {
    const buf = Buffer.alloc(20);
    buf.writeUInt32BE(0xdeadbeef, 0);
    buf.writeUInt16LE(0x1234, 4);
    buf.writeInt32LE(-42, 6);
    buf.writeDoubleBE(Math.PI, 10);
    assert.equal(buf.readUInt32BE(0), 0xdeadbeef);
    assert.equal(buf.readUInt16LE(4), 0x1234);
    assert.equal(buf.readInt32LE(6), -42);
    assert.equal(buf.readDoubleBE(10), Math.PI);
    const big = Buffer.alloc(16);
    big.writeBigUInt64BE(18446744073709551615n, 0);
    big.writeBigInt64LE(-9223372036854775807n, 8);
    assert.equal(big.readBigUInt64BE(0), 18446744073709551615n);
    assert.equal(big.readBigInt64LE(8), -9223372036854775807n);
    const floats = Buffer.alloc(8);
    floats.writeFloatLE(1.5, 0);
    assert.equal(floats.readFloatLE(0), 1.5);
    throwsWith(() => Buffer.alloc(4).readUInt8(0.5), (e) => assert.equal(e.code, "ERR_OUT_OF_RANGE"));
    throwsWith(() => Buffer.alloc(4).readUInt8("0"), (e) => assert.equal(e.code, "ERR_INVALID_ARG_TYPE"));
});

test("NBUF-03 read/write validate the receiver brand", () => {
    const fake = { length: 4, buffer: new ArrayBuffer(4), byteOffset: 0, byteLength: 4 };
    throwsWith(() => Buffer.prototype.readUInt32BE.call(fake, 0), (e) => {
        assert.ok(e instanceof TypeError);
        assert.equal(e.code, "ERR_INVALID_ARG_TYPE");
    });
    throwsWith(() => Buffer.prototype.writeUInt32BE.call(fake, 0x01020304, 0), (e) => {
        assert.ok(e instanceof TypeError);
    });
    assert.deepEqual(Array.from(new Uint8Array(fake.buffer)), [0, 0, 0, 0]);
});

// ---------------------------------------------------------------------------
// node:buffer — search/equals/compare fast paths (NBUF-05/09) + tamper (02)
// ---------------------------------------------------------------------------

test("NBUF-05 indexOf/lastIndexOf/includes find needles", () => {
    const haystack = Buffer.from("hello world hello");
    assert.equal(haystack.indexOf("hello"), 0);
    assert.equal(haystack.indexOf("hello", 1), 12);
    assert.equal(haystack.lastIndexOf("hello"), 12);
    assert.equal(haystack.indexOf(0x6f), 4);
    assert.equal(haystack.indexOf(Buffer.from("o w")), 4);
    assert.equal(haystack.indexOf("zzz"), -1);
    assert.equal(haystack.includes("world"), true);
    const big = Buffer.alloc(64 * 1024, 0x62);
    assert.equal(big.indexOf(0x61), -1);
    assert.equal(big.indexOf("bbb"), 0);
});

test("NBUF-09 equals/compare use the host memcmp path", () => {
    const a = Buffer.alloc(4096, 0x61);
    const b = Buffer.alloc(4096, 0x61);
    assert.equal(a.equals(b), true);
    b[4095] = 0x62;
    assert.equal(a.equals(b), false);
    assert.equal(Buffer.compare(a, b), -1);
    assert.equal(Buffer.compare(b, a), 1);
    assert.equal(Buffer.compare(a, a), 0);
});

test("NBUF-02 prototype tampering cannot redirect buffer writes", () => {
    const originalSet = Uint8Array.prototype.set;
    const originalFill = Uint8Array.prototype.fill;
    const originalSubarray = Uint8Array.prototype.subarray;
    try {
        Uint8Array.prototype.set = () => { throw new Error("tampered set"); };
        Uint8Array.prototype.fill = () => { throw new Error("tampered fill"); };
        Uint8Array.prototype.subarray = () => { throw new Error("tampered subarray"); };
        assert.equal(Buffer.alloc(8).write("abc", 0), 3);
        assert.deepEqual(bytesOf(Buffer.alloc(4).fill("ab")), [0x61, 0x62, 0x61, 0x62]);
        const dst = Buffer.alloc(3);
        Buffer.from("xyz").copy(dst, 0);
        assert.equal(dst.toString(), "xyz");
        assert.equal(Buffer.from("hello").toString("utf8", 1, 3), "el");
    } finally {
        Uint8Array.prototype.set = originalSet;
        Uint8Array.prototype.fill = originalFill;
        Uint8Array.prototype.subarray = originalSubarray;
    }
});

// ---------------------------------------------------------------------------
// node:buffer — Blob/File (NBUF-12/16/24/31), SAB (26), detached (30),
// DataView (29)
// ---------------------------------------------------------------------------

test("NBUF-24 Blob has Symbol.toStringTag Blob", async () => {
    assert.equal(Object.prototype.toString.call(new Blob(["x"])), "[object Blob]");
    const blob = new Blob(["hello ", "world"]);
    assert.equal(blob.size, 11);
    assert.equal(await blob.text(), "hello world");
    const nested = new Blob([blob, "!"]);
    assert.equal(await nested.text(), "hello world!");
    assert.deepEqual(bytesOf(await nested.bytes()), bytesOf(Buffer.from("hello world!")));
});

test("NBUF-31 Blob endings native converts string parts", async () => {
    assert.equal(await new Blob(["a\r\nb\rc\n"], { endings: "native" }).text(), "a\nb\nc\n");
    assert.equal(await new Blob(["a\r\nb\rc\n"], { endings: "transparent" }).text(), "a\r\nb\rc\n");
    assert.equal(await new Blob(["a\r\nb\rc\n"]).text(), "a\r\nb\rc\n");
});

test("NBUF-16 large Blob is accepted", () => {
    const blob = new Blob([new Uint8Array(70 * 1024 * 1024)]);
    assert.equal(blob.size, 70 * 1024 * 1024);
});

test("NBUF-29 copyBytesFrom requires TypedArray; from(DataView) is empty", () => {
    throwsWith(() => Buffer.copyBytesFrom(new DataView(new ArrayBuffer(4))), (e) => {
        assert.ok(e instanceof TypeError);
        assert.equal(e.code, "ERR_INVALID_ARG_TYPE");
    });
    assert.equal(Buffer.from(new DataView(new ArrayBuffer(4))).length, 0);
    assert.deepEqual(bytesOf(Buffer.copyBytesFrom(new Uint16Array([0x0102, 0x0304]), 1, 1)), [0x04, 0x03]);
    throwsWith(() => Buffer.copyBytesFrom(new Uint8Array([1]), 0.5), (e) => assert.equal(e.code, "ERR_OUT_OF_RANGE"));
    assert.equal(Buffer.copyBytesFrom(new Uint8Array([1, 2]), 5).length, 0);
});

test("NBUF-26 SharedArrayBuffer-backed buffers work in host-backed ops", () => {
    const sab = new SharedArrayBuffer(4);
    const view = new Uint8Array(sab);
    view.set([65, 0, 0, 0]);
    const buf = Buffer.from(sab);
    assert.equal(buf.toString(), "A\0\0\0");
    assert.equal(isUtf8(new Uint8Array(new SharedArrayBuffer(3))), true);
    assert.equal(isAscii(new Uint8Array(sab)), true);
    assert.equal(buf.equals(Buffer.from("A\0\0\0")), true);
});

test("NBUF-30 detached views degrade to empty buffers", () => {
    const ab = new ArrayBuffer(4);
    const view = new Uint8Array(ab);
    view.set([1, 2, 3, 4]);
    structuredClone(ab, { transfer: [ab] });
    if (view.byteLength === 0) {
        assert.equal(Buffer.from(view).length, 0);
        assert.equal(Buffer.byteLength(view), 0);
        assert.equal(isUtf8(view), true);
    }
});

// ---------------------------------------------------------------------------
// node:buffer — atob/btoa (NBUF-25), transcode/isLatin1/resolve (18)
// ---------------------------------------------------------------------------

test("NBUF-25 atob/btoa throw DOMException InvalidCharacterError", () => {
    const check = (e) => {
        assert.equal(e.name, "InvalidCharacterError");
        assert.equal(e.code, 5);
        assert.ok(e instanceof DOMException);
    };
    throwsWith(() => atob("aGVs!bG8="), check);
    throwsWith(() => btoa("Ā"), check);
    throwsWith(() => atob("Y"), check);
    assert.equal(atob("aGVs\nbG8="), "hello");
    assert.equal(atob("YQ"), "a");
    assert.equal(btoa("hello"), "aGVsbG8=");
});

test("transcode/isLatin1/resolveObjectURL match Node.js", () => {
    assert.deepEqual(bytesOf(transcode(Buffer.from("hi", "utf16le"), "utf16le", "utf8")), [104, 105]);
    assert.deepEqual(bytesOf(transcode(Buffer.from("hi"), "utf8", "latin1")), [104, 105]);
    assert.deepEqual(bytesOf(transcode(Buffer.from("hi"), "utf8")), [104, 105]);
    throwsWith(() => transcode(Buffer.from([0x61]), "hex", "utf8"), (e) => {
        assert.equal(e.code, "U_ILLEGAL_ARGUMENT_ERROR");
    });
    throwsWith(() => transcode(new DataView(new ArrayBuffer(2)), "utf8", "utf8"), (e) => {
        assert.ok(e instanceof TypeError);
        assert.equal(e.code, "ERR_INVALID_ARG_TYPE");
    });
    assert.equal(isLatin1("abc"), true);
    assert.equal(isLatin1("é"), true);
    assert.equal(isLatin1("€"), false);
    assert.equal(isLatin1("🚀"), false);
    throwsWith(() => isLatin1(123), (e) => assert.equal(e.code, "ERR_INVALID_ARG_TYPE"));
    throwsWith(() => isLatin1(new Uint8Array([97])), (e) => assert.equal(e.code, "ERR_INVALID_ARG_TYPE"));
    assert.equal(resolveObjectURL("http://example.com"), undefined);
    assert.equal(resolveObjectURL(123), undefined);
    assert.equal(resolveObjectURL("blob:http://example.com/unknown"), undefined);
});

// ---------------------------------------------------------------------------
// node:string_decoder (NSD-*)
// ---------------------------------------------------------------------------

test("NSD-09/11 StringDecoder accepts strings, null and empty encodings", () => {
    assert.equal(new StringDecoder().encoding, "utf8");
    assert.equal(new StringDecoder(null).encoding, "utf8");
    assert.equal(new StringDecoder("").encoding, "utf8");
    assert.equal(new StringDecoder("utf-16le").encoding, "utf16le");
    const decoder = new StringDecoder("utf8");
    assert.equal(decoder.write("hello"), "hello");
    assert.equal(decoder.end("!"), "!");
    assert.equal(StringDecoder.length, 1);
    throwsWith(() => StringDecoder("utf8"), (e) => assert.ok(e instanceof TypeError));
    throwsWith(() => new StringDecoder(123), (e) => assert.equal(e.code, "ERR_UNKNOWN_ENCODING"));
});

test("NSD-12 mutating .encoding does not change dispatch", () => {
    const decoder = new StringDecoder("utf8");
    decoder.encoding = "utf16le";
    assert.equal(decoder.write(Buffer.from([0x41, 0x00])), "A\0");
    const hex = new StringDecoder("hex");
    hex.encoding = "bogus";
    assert.equal(hex.write(Buffer.from([0x41, 0x42])), "4142");
});

test("NSD-07 end() decodes buffered invalid UTF-8 prefixes", () => {
    const flush = (bytes) => {
        const decoder = new StringDecoder("utf8");
        decoder.write(Buffer.from(bytes));
        return decoder.end();
    };
    assert.equal(flush([0xe0, 0x80]), "\ufffd\ufffd");
    assert.equal(flush([0xed]), "\ufffd");
    assert.equal(flush([0xf0, 0x80, 0x80]), "\ufffd\ufffd\ufffd");
    assert.equal(flush([0xe2, 0x82]), "\ufffd");
    const split = new StringDecoder("utf8");
    split.write(Buffer.from([0xed]));
    assert.equal(split.end(Buffer.from([0xa0])), "\ufffd\ufffd");
});

test("NSD-08 string_decoder handles chunks above 64 MiB", () => {
    const decoder = new StringDecoder("latin1");
    const chunk = new Uint8Array(64 * 1024 * 1024 + 1);
    assert.equal(decoder.write(chunk).length, 64 * 1024 * 1024 + 1);
});

test("NSD-01/10 SAB is supported uniformly and writes are transactional", () => {
    const sabView = (bytes) => {
        const view = new Uint8Array(bytes.length);
        view.set(bytes);
        const sab = new SharedArrayBuffer(bytes.length);
        const shared = new Uint8Array(sab);
        shared.set(bytes);
        return shared;
    };
    assert.equal(new StringDecoder("utf8").write(sabView([0x41])), "A");
    assert.equal(new StringDecoder("utf16le").write(sabView([0x41, 0x00])), "A");
    assert.equal(new StringDecoder("base64").write(sabView([0x41])), "");
    const pending = new StringDecoder("utf8");
    assert.equal(pending.write(sabView([0x41, 0xe2])), "A");
    assert.equal(pending.write(Buffer.from([0x82, 0xac])), "€");
    // A rejected write must not consume or corrupt pending state.
    const guarded = new StringDecoder("utf8");
    assert.equal(guarded.write(Buffer.from([0xe2, 0x82])), "");
    throwsWith(() => guarded.write(5), (e) => assert.equal(e.code, "ERR_INVALID_ARG_TYPE"));
    assert.equal(guarded.write(Buffer.from([0xac])), "€");
});

test("NSD-03/13 utf16le bulk decode and surrogate hold semantics", () => {
    const bytewise = new StringDecoder("utf16le");
    const rocket = [0x3d, 0xd8, 0x80, 0xde];
    const outs = rocket.map((b) => bytewise.write(Buffer.from([b])));
    assert.deepEqual(outs, ["", "\ud83d", "", "\ude80"]);
    assert.equal(bytewise.end(), "");
    const whole = new StringDecoder("utf16le");
    assert.equal(whole.write(Buffer.from(rocket)), "🚀");
    const split21 = new StringDecoder("utf16le");
    assert.equal(split21.write(Buffer.from([0x3d, 0xd8])), "");
    assert.equal(split21.write(Buffer.from([0x80, 0xde])), "🚀");
    const oddChunk = new StringDecoder("utf16le");
    assert.equal(oddChunk.write(Buffer.from([0x3d, 0xd8, 0x80])), "\ud83d");
    assert.equal(oddChunk.write(Buffer.from([0xde])), "\ude80");
    const heldThenA = new StringDecoder("utf16le");
    assert.equal(heldThenA.write(Buffer.from([0x3d, 0xd8])), "");
    assert.equal(heldThenA.write(Buffer.from([0x41])), "");
    assert.equal(heldThenA.write(Buffer.from([0x00])), "\ud83dA");
    const loneAtEnd = new StringDecoder("utf16le");
    assert.equal(loneAtEnd.write(Buffer.from([0x41, 0x00, 0x3d, 0xd8])), "A");
    assert.equal(loneAtEnd.end(), "\ud83d");
    // Bulk path over a large buffer (NSD-03 regression guard).
    const big = new StringDecoder("utf16le");
    const text = "aé🚀".repeat(1024 * 1024);
    assert.equal(big.write(Buffer.from(text, "utf16le")), text);
});

test("NSD-14 text() discards pending state", () => {
    const decoder = new StringDecoder("utf8");
    decoder.write(Buffer.from([0xe2, 0x82]));
    assert.equal(decoder.text(Buffer.from([0xac])), "\ufffd");
    const decoder2 = new StringDecoder("utf8");
    decoder2.write(Buffer.from([0xe2, 0x82]));
    assert.equal(decoder2.text(Buffer.from("hi"), 9), "");
    assert.equal(decoder2.write(Buffer.from([0xac])), "\ufffd");
    assert.equal(new StringDecoder("utf8").text(Buffer.from("hello"), -2), "lo");
    assert.equal(new StringDecoder("utf8").text("hello", 2), "llo");
});

test("NSD-15/16 decoder property shape and this-validation", () => {
    const decoder = new StringDecoder("utf8");
    assert.deepEqual(Object.keys(decoder), ["encoding"]);
    assert.equal(JSON.stringify(decoder), "{\"encoding\":\"utf8\"}");
    assert.deepEqual(
        Object.getOwnPropertyNames(StringDecoder.prototype),
        ["constructor", "end", "lastChar", "lastNeed", "lastTotal", "text", "write"],
    );
    decoder.write(Buffer.from([0xe2]));
    assert.equal(decoder.lastNeed, 2);
    assert.equal(decoder.lastTotal, 3);
    assert.deepEqual(Array.from(decoder.lastChar), [0xe2, 0, 0, 0]);
    assert.ok(decoder.lastChar !== decoder.lastChar);
    throwsWith(() => StringDecoder.prototype.end.call({}), (e) => assert.ok(e instanceof TypeError));
    throwsWith(() => StringDecoder.prototype.write.call({}, 5), (e) => {
        assert.equal(e.code, "ERR_INVALID_ARG_TYPE");
    });
    assert.equal(StringDecoder.prototype.write.call(null, "hello"), "hello");
});

test("NSD-16 detached views decode as empty", () => {
    const ab = new ArrayBuffer(3);
    const view = new Uint8Array(ab);
    structuredClone(ab, { transfer: [ab] });
    if (view.byteLength === 0) {
        assert.equal(new StringDecoder("utf8").write(view), "");
    }
});

test("NSD-02 decoder survives prototype tampering", () => {
    const originalSubarray = Uint8Array.prototype.subarray;
    const originalFill = Uint8Array.prototype.fill;
    try {
        Uint8Array.prototype.subarray = () => { throw new Error("hijacked"); };
        Uint8Array.prototype.fill = () => { throw new Error("hijacked-fill"); };
        const decoder = new StringDecoder("utf8");
        assert.equal(decoder.write(Buffer.from("A")), "A");
        const pending = new StringDecoder("utf8");
        assert.equal(pending.write(Buffer.from([0xe2])), "");
        assert.equal(pending.write(Buffer.from([0x82, 0xac])), "€");
    } finally {
        Uint8Array.prototype.subarray = originalSubarray;
        Uint8Array.prototype.fill = originalFill;
    }
});

test("NSD-05 base64 pending-byte writes stay correct", () => {
    const decoder = new StringDecoder("base64");
    assert.equal(decoder.write(Buffer.from([0x61])), "");
    assert.equal(decoder.write(Buffer.from([0x62])), "");
    assert.equal(decoder.write(Buffer.from([0x63])), "YWJj");
    assert.equal(decoder.end(), "");
    const padded = new StringDecoder("base64");
    padded.write(Buffer.from("hello"));
    assert.equal(padded.end(), "bG8=");
    const url = new StringDecoder("base64url");
    assert.equal(url.write(Buffer.from([0xff, 0xff, 0xff])), "____");
});

// ---------------------------------------------------------------------------
// node:punycode (NPUNY-*)
// ---------------------------------------------------------------------------

test("NPUNY-03 invalid digits report Invalid input, not Overflow", () => {
    for (const bad of ["-", ".", "_"]) {
        throwsWith(() => punyDecode(bad), (e) => {
            assert.ok(e instanceof RangeError);
            assert.equal(e.message, "Invalid input");
        });
    }
    throwsWith(() => punyDecode("ü-abc"), (e) => {
        assert.equal(e.message, "Illegal input >= 0x80 (not a basic code point)");
    });
});

test("NPUNY-04/05 ucs2.encode requires an iterable and validates points", () => {
    throwsWith(() => ucs2.encode({ length: 1, 0: 97 }), (e) => assert.ok(e instanceof TypeError));
    assert.equal(ucs2.encode([0x1f4a9]), "💩");
    assert.equal(ucs2.encode(new Uint32Array([97, 98])), "ab");
    for (const bad of [[-1], [1.5], [0x110000], [NaN]]) {
        throwsWith(() => ucs2.encode(bad), (e) => {
            assert.ok(e instanceof RangeError);
            assert.equal(e.message, `Invalid code point ${String(bad[0])}`);
        });
    }
    assert.equal(ucs2.encode([0xd800]).charCodeAt(0), 0xd800);
});

test("punycode known vectors round-trip", () => {
    const vectors = [
        ["mañana", "maana-pta"],
        ["bücher", "bcher-kva"],
        ["例え", "r8jz45g"],
        ["☃-⌘", "--dqo34k"],
        ["💩", "ls8h"],
        ["a💩b", "ab-8t72a"],
    ];
    assert.equal(punyVersion, "2.1.0");
    assert.equal(punycode.version, "2.1.0");
    for (const [unicode, ascii] of vectors) {
        assert.equal(punyEncode(unicode), ascii);
        assert.equal(punyDecode(ascii), unicode);
    }
    assert.equal(toASCII("bücher.example"), "xn--bcher-kva.example");
    assert.equal(toUnicode("xn--bcher-kva.example"), "bücher.example");
    assert.equal(toUnicode("XN--BCHER-KVA.example"), "XN--BCHER-KVA.example");
    assert.deepEqual(ucs2.decode("💩"), [128169]);
    assert.deepEqual(ucs2.decode("a\ud800b"), [97, 55296, 98]);
});

test("NPUNY-02 encode handles many distinct code points quickly", () => {
    let input = "";
    for (let i = 0; i < 1024; i++) input += String.fromCharCode(0xe000 + i);
    const encoded = punyEncode(input);
    assert.equal(punyDecode(encoded), input);
    // Deterministic pseudo-random round-trips exercise the optimized walk.
    let seed = 123456789;
    const next = () => {
        seed = (seed * 1103515245 + 12345) & 0x7fffffff;
        return seed;
    };
    for (let trial = 0; trial < 40; trial++) {
        let s = "";
        const len = 1 + (next() % 60);
        for (let i = 0; i < len; i++) {
            s += String.fromCharCode(next() % 0xd800);
        }
        assert.equal(punyDecode(punyEncode(s)), s);
    }
});

test("NPUNY-01 punycode survives prototype tampering", () => {
    const originals = {
        map: Array.prototype.map,
        filter: Array.prototype.filter,
        fromCharCode: String.fromCharCode,
        fromCodePoint: String.fromCodePoint,
    };
    try {
        Array.prototype.map = () => ["X"];
        Array.prototype.filter = () => { throw new Error("hijacked filter"); };
        String.fromCharCode = () => "Z";
        String.fromCodePoint = () => "Z";
        assert.equal(toASCII("bücher.example"), "xn--bcher-kva.example");
        assert.equal(punyEncode("bücher"), "bcher-kva");
        assert.equal(punyDecode("bcher-kva"), "bücher");
        assert.equal(ucs2.encode([97]), "a");
    } finally {
        Array.prototype.map = originals.map;
        Array.prototype.filter = originals.filter;
        String.fromCharCode = originals.fromCharCode;
        String.fromCodePoint = originals.fromCodePoint;
    }
});

// ---------------------------------------------------------------------------
// R2 regressions: pooled zero-fill (6), bounded base64 (7), transcode (8),
// base64 padding/trailing-bits parity (5), resizable ArrayBuffers (3)
// ---------------------------------------------------------------------------

test("R2-6 pooled buffers are zero-filled despite slab pollution via .buffer", () => {
    const a = Buffer.allocUnsafe(8);
    // Pollute the whole slab through the exposed ArrayBuffer, including
    // the not-yet-reserved segments after `a`.
    new Uint8Array(a.buffer).fill(0xff);
    const b = Buffer.allocUnsafe(8);
    assert.deepEqual(bytesOf(b), [0, 0, 0, 0, 0, 0, 0, 0]);
    // Buffer.concat trailing padding (caller total > summed lengths) is
    // explicitly zero-filled too.
    const c = Buffer.concat([Buffer.from([0x61])], 4);
    assert.deepEqual(bytesOf(c), [0x61, 0, 0, 0]);
});

test("R2-7 bounded base64 writes count decoded bytes, skipping junk", () => {
    const buf = Buffer.alloc(1);
    assert.equal(buf.write("!!!!!!!!!!!!!!!!!!!!YQ", 0, 1, "base64"), 1);
    assert.equal(buf[0], 0x61);
    const buf2 = Buffer.alloc(2);
    assert.equal(buf2.write("!!!!YWI=", 0, 2, "base64"), 2);
    assert.deepEqual(bytesOf(buf2), [0x61, 0x62]);
});

test("R4 bounded base64 reject a huge junk prefix on a concatenated rope string", () => {
    // A deeply concatenated (rope/cons) string: doubling concatenation
    // builds a tree-shaped string of 262,144 junk code units before the
    // first valid base64 symbol. Re-reading it in fixed windows would
    // re-traverse the rope quadratically, so the bounded decode must
    // stop cleanly at its scan/traversal budget instead.
    let rope = "!";
    for (let i = 0; i < 18; i += 1) rope += rope;
    assert.equal(rope.length, 262144);
    const buf = Buffer.alloc(1);
    throwsWith(() => buf.write(rope + "YQ", 0, 1, "base64"), (e) => {
        assert.ok(e instanceof RangeError);
        assert.equal(e.code, "ERR_OUT_OF_RANGE");
    });
});

test("R4 bounded base64 still writes large valid inputs within budget", () => {
    // The scan budget scales with the requested output size, so a
    // large all-valid base64 write decodes normally.
    const buf = Buffer.alloc(20000);
    assert.equal(buf.write("YWFh".repeat(7000), 0, 20000, "base64"), 20000);
    assert.equal(buf[0], 0x61);
    assert.equal(buf[19999], 0x61);
});

test("R5 bounded base64 bounds total length before scanning; second pass reaches valid tail", () => {
    // Within the scan budget but beyond the first bounded read: the
    // valid symbols sit past 5,000 junk units, so reaching them takes
    // the remainder pass (V8) / the single bounded flatten (Lite).
    const buf = Buffer.alloc(1);
    assert.equal(buf.write("!".repeat(5000) + "YQ", 0, 1, "base64"), 1);
    assert.equal(buf[0], 0x61);
    // Over budget: a >200,000-unit concatenated rope with max = 1 is
    // rejected from its total length alone, before any contents are
    // scanned or flattened.
    let rope = "!".repeat(1000);
    for (let i = 0; i < 8; i += 1) rope += rope;
    assert.ok(rope.length > 200000);
    throwsWith(() => Buffer.alloc(1).write(rope + "YQ", 0, 1, "base64"), (e) => {
        assert.ok(e instanceof RangeError);
        assert.equal(e.code, "ERR_OUT_OF_RANGE");
    });
});

test("R2-5 base64 stops at first padding; byteLength discounts <=2 trailing =", () => {
    assert.deepEqual(bytesOf(Buffer.from("YQ==Yg==", "base64")), [0x61]);
    assert.equal(Buffer.byteLength("YQ==Yg==", "base64"), 4);
    assert.equal(Buffer.byteLength("YQ===", "base64"), 2);
    assert.equal(Buffer.byteLength("====", "base64"), 1);
    assert.equal(Buffer.byteLength("🚀🚀", "base64"), 3);
    // Nonzero unused trailing bits are accepted leniently.
    assert.deepEqual(bytesOf(Buffer.from("YR", "base64")), [0x61]);
    assert.equal(atob("YR"), "a");
});

test("R2-8 transcode always converts, with ? substitution for latin1/ascii", () => {
    assert.deepEqual(bytesOf(transcode(Buffer.from([0xff]), "utf8", "utf8")), [0xef, 0xbf, 0xbd]);
    assert.deepEqual(bytesOf(transcode(Buffer.from("€", "utf8"), "utf8", "latin1")), [0x3f]);
    assert.deepEqual(bytesOf(transcode(Buffer.from("€", "utf8"), "utf8", "ascii")), [0x3f]);
    assert.deepEqual(bytesOf(transcode(Buffer.from("🚀", "utf8"), "utf8", "latin1")), [0x3f]);
    assert.deepEqual(bytesOf(transcode(Buffer.from("é", "utf8"), "utf8", "latin1")), [0xe9]);
    assert.deepEqual(bytesOf(transcode(Buffer.from("é", "utf8"), "utf8", "ascii")), [0x3f]);
    assert.deepEqual(bytesOf(transcode(Buffer.from([0xff]), "latin1", "utf8")), [0xc3, 0xbf]);
});

test("R2-3 resizable ArrayBuffer views work in host-backed ops", async () => {
    const rab = new ArrayBuffer(4, { maxByteLength: 8 });
    const u8 = new Uint8Array(rab, 0, 4);
    u8.set([0x68, 0x69, 0xff, 0x00]);
    assert.equal(isUtf8(u8), false);
    assert.equal(isAscii(u8), false);
    assert.equal(Buffer.compare(u8, Buffer.from([0x68, 0x69, 0xff, 0x00])), 0);
    assert.equal(Buffer.compare(u8, Buffer.from([0x68, 0x69, 0xff, 0x01])), -1);
    assert.equal(Buffer.from(u8).toString("hex"), "6869ff00");
    assert.equal(Buffer.from(rab).toString("hex"), "6869ff00");
    const decoder = new StringDecoder("utf16le");
    assert.equal(decoder.write(new Uint8Array(rab, 0, 4)), "楨ÿ");
    // Length-tracking view after a shrink is a valid view of the new size.
    const tracking = new Uint8Array(rab);
    rab.resize(2);
    assert.equal(tracking.byteLength, 2);
    assert.equal(isUtf8(tracking), true);
    assert.equal(Buffer.compare(tracking, Buffer.from("hi")), 0);
});

test("R2-3 shrunk out-of-bounds resizable views are rejected cleanly", () => {
    const rab = new ArrayBuffer(8, { maxByteLength: 8 });
    const fixed = new Uint8Array(rab, 0, 8);
    const dv = new DataView(rab, 2, 4);
    fixed.set([1, 2, 3, 4, 5, 6, 7, 8]);
    rab.resize(3);
    // BOTH Blob and Buffer ops explicitly reject shrunk-RAB OOB
    // TypedArrays AND DataViews on BOTH engines — never a silent empty
    // result, stale bytes, or "[object DataView]" string bytes.
    throwsWith(() => new Blob([fixed]), (e) => assert.ok(e instanceof TypeError));
    throwsWith(() => new Blob([dv]), (e) => assert.ok(e instanceof TypeError));
    throwsWith(() => Buffer.from(fixed), (e) => assert.ok(e instanceof TypeError));
    throwsWith(() => Buffer.from(dv), (e) => assert.ok(e instanceof TypeError));
    throwsWith(() => Buffer.byteLength(fixed), (e) => assert.ok(e instanceof TypeError));
    throwsWith(() => Buffer.byteLength(dv), (e) => assert.ok(e instanceof TypeError));
    throwsWith(() => isUtf8(fixed), (e) => assert.ok(e instanceof TypeError));
    throwsWith(() => isUtf8(dv), (e) => assert.ok(e instanceof TypeError));
    throwsWith(() => Buffer.compare(fixed, Buffer.from([1])), (e) => assert.ok(e instanceof TypeError));
    // Genuinely valid zero-length views over a resizable buffer are
    // still accepted (tracking and fixed-zero views are not OOB).
    const rab2 = new ArrayBuffer(0, { maxByteLength: 8 });
    assert.equal(new Blob([new Uint8Array(rab2)]).size, 0);
    assert.equal(Buffer.from(new Uint8Array(rab2, 0, 0)).length, 0);
    assert.equal(isUtf8(new Uint8Array(rab2)), true);
});

// ---------------------------------------------------------------------------
// R2 regressions: Blob slice/stream (9), StringDecoder carry (10),
// species-free slicing + brand + fill snapshot + float/copy rechecks +
// KMP search (11)
// ---------------------------------------------------------------------------

test("R2-9 Blob.slice walks parts lazily; stream yields parts incrementally", async () => {
    const blob = new Blob(["hello ", "world", "!"], { type: "text/plain" });
    assert.equal(blob.size, 12);
    const middle = blob.slice(3, 9);
    assert.equal(middle.size, 6);
    assert.equal(middle.type, ""); // slice() contentType defaults to ""
    assert.equal(await middle.text(), "lo wor");
    assert.equal(await blob.slice(-6).text(), "world!");
    assert.equal(blob.slice(5, 5).size, 0);
    assert.equal(await blob.slice(5, 5).text(), "");
    assert.equal(await blob.slice(100).text(), "");
    // Original blob is untouched by slicing.
    assert.equal(await blob.text(), "hello world!");
    // stream() yields one chunk per stored part, in order (fresh blob:
    // the text() above materialized `blob` into a single stored part).
    const reader = new Blob(["hello ", "world", "!"]).stream().getReader();
    const chunks = [];
    for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        chunks.push(Buffer.from(value).toString());
    }
    assert.deepEqual(chunks, ["hello ", "world", "!"]);
});

test("R2-10 utf16le StringDecoder: 1-byte carry + high surrogate is held", () => {
    const decoder = new StringDecoder("utf16le");
    assert.equal(decoder.write(Buffer.from([0x41])), "");
    // Completes "A" (0x0041) and ends with a complete high surrogate:
    // the surrogate must be held, not emitted.
    assert.equal(decoder.write(Buffer.from([0x00, 0x3d, 0xd8])), "A");
    assert.equal(decoder.write(Buffer.from([0x80, 0xde])), "🚀");
    assert.equal(decoder.end(), "");
});

test("R2-11 Buffer/StringDecoder slicing is species-free", () => {
    const original = Object.getOwnPropertyDescriptor(Uint8Array, Symbol.species);
    Object.defineProperty(Uint8Array, Symbol.species, {
        configurable: true,
        get() { throw new Error("species hijacked"); },
    });
    try {
        const buf = Buffer.from("hello");
        assert.equal(buf.subarray(1, 4).toString(), "ell");
        assert.equal(buf.slice(0, 2).toString(), "he");
        assert.equal(buf.toString("utf8", 1, 3), "el");
        assert.equal(Buffer.concat([Buffer.from("ab"), Buffer.from("cd")], 3).toString(), "abc");
        const decoder = new StringDecoder("utf16le");
        assert.equal(decoder.write(Buffer.from([0x41, 0x00, 0x42])), "A");
        assert.equal(decoder.write(Buffer.from([0x00])), "B");
        // punycode surface is likewise species-free (Array species).
        assert.equal(punyEncode("bücher"), "bcher-kva");
        assert.equal(punyDecode("bcher-kva"), "bücher");
        assert.equal(toASCII("bücher.example"), "xn--bcher-kva.example");
    } finally {
        if (original) Object.defineProperty(Uint8Array, Symbol.species, original);
        else delete Uint8Array[Symbol.species];
    }
});

test("R2-11 punycode avoids live regex hooks and Array species", () => {
    const originalReplace = RegExp.prototype[Symbol.replace];
    const speciesDesc = Object.getOwnPropertyDescriptor(Array, Symbol.species);
    Object.defineProperty(Array, Symbol.species, {
        configurable: true,
        get() { throw new Error("array species hijacked"); },
    });
    RegExp.prototype[Symbol.replace] = function () { throw new Error("regex replace hijacked"); };
    try {
        assert.equal(toASCII("bücher。example"), "xn--bcher-kva.example");
        assert.equal(toUnicode("xn--bcher-kva.example"), "bücher.example");
        assert.equal(ucs2.encode([0x1f4a9]), "💩");
    } finally {
        RegExp.prototype[Symbol.replace] = originalReplace;
        if (speciesDesc) Object.defineProperty(Array, Symbol.species, speciesDesc);
        else delete Array[Symbol.species];
    }
});

test("R2-11 numeric receivers require the genuine Uint8Array brand", () => {
    throwsWith(() => Buffer.prototype.readUInt32BE.call(new Int32Array(4), 0), (e) => {
        assert.ok(e instanceof TypeError);
        assert.equal(e.code, "ERR_INVALID_ARG_TYPE");
    });
    throwsWith(() => Buffer.prototype.readUInt8.call(new Uint16Array(2), 0), (e) => {
        assert.equal(e.code, "ERR_INVALID_ARG_TYPE");
    });
    throwsWith(() => Buffer.prototype.writeUInt16LE.call(new Uint16Array(2), 0x1234, 0), (e) => {
        assert.ok(e instanceof TypeError);
        assert.equal(e.code, "ERR_INVALID_ARG_TYPE");
    });
    throwsWith(() => Buffer.prototype.writeFloatLE.call(new Float64Array(1), 1.5, 0), (e) => {
        assert.equal(e.code, "ERR_INVALID_ARG_TYPE");
    });
});

test("R2-11 float writes re-check live length after value coercion", () => {
    const rab = new ArrayBuffer(8, { maxByteLength: 8 });
    // Length-tracking view: its byteLength follows the shrink on both engines.
    const buf = new Uint8Array(rab);
    const evil = { valueOf() { rab.resize(2); return 1.5; } };
    throwsWith(() => Buffer.prototype.writeFloatLE.call(buf, evil, 0), (e) => assert.equal(e.code, "ERR_OUT_OF_RANGE"));
});

test("R2-11 copy() re-checks live lengths after offset coercions", () => {
    const rab = new ArrayBuffer(8, { maxByteLength: 8 });
    new Uint8Array(rab).set([1, 2, 3, 4, 5, 6, 7, 8]);
    const src = new Uint8Array(rab);
    const dst = Buffer.alloc(8);
    const evil = { valueOf() { rab.resize(2); return 0; } };
    const copied = Buffer.prototype.copy.call(src, dst, 0, evil, 8);
    assert.equal(copied, 2);
    assert.deepEqual(bytesOf(dst), [1, 2, 0, 0, 0, 0, 0, 0]);
});

test("R2-11 overlapping fill snapshots the pattern first", () => {
    const buf = Buffer.from([1, 2, 3, 4]);
    buf.fill(buf.subarray(1, 3), 0, 4);
    assert.deepEqual(bytesOf(buf), [2, 3, 2, 3]);
});

test("R2-11 multi-byte search is linear-time (KMP) on repeated prefixes", () => {
    const haystack = Buffer.alloc(50000, 0x61);
    const needle = Buffer.concat([Buffer.alloc(20000, 0x61), Buffer.from([0x62])]);
    assert.equal(haystack.indexOf(needle), -1);
    assert.equal(haystack.lastIndexOf(needle), -1);
    const text = Buffer.from("a".repeat(100) + "b" + "a".repeat(50));
    assert.equal(text.indexOf("aaaaab"), 95);
    assert.equal(text.lastIndexOf("aaaaa"), 146);
    assert.equal(text.indexOf("aac"), -1);
    assert.equal(Buffer.from("abababab").lastIndexOf("abab"), 4);
    assert.equal(Buffer.from("abababab").indexOf("abab", 1), 2);
});

// ---------------------------------------------------------------------------
// R3 regressions: transcode ASCII source policy (13), empty-needle NaN
// offset (10), bounded Blob streaming (11), punycode boundary (12)
// ---------------------------------------------------------------------------

test("R3-13 transcode ascii source: high bytes become U+FFFD, not masked", () => {
    const src = Buffer.from([0x80, 0x41, 0xff]);
    // To utf8: each invalid ASCII byte is EF BF BD (U+FFFD).
    assert.deepEqual(
        bytesOf(transcode(src, "ascii", "utf8")),
        [0xef, 0xbf, 0xbd, 0x41, 0xef, 0xbf, 0xbd],
    );
    // To latin1/ascii targets: U+FFFD is above range -> `?` (0x3F).
    assert.deepEqual(bytesOf(transcode(src, "ascii", "latin1")), [0x3f, 0x41, 0x3f]);
    assert.deepEqual(bytesOf(transcode(src, "ascii", "ascii")), [0x3f, 0x41, 0x3f]);
    // To utf16le: FD FF per invalid byte.
    assert.deepEqual(
        bytesOf(transcode(src, "ascii", "utf16le")),
        [0xfd, 0xff, 0x41, 0x00, 0xfd, 0xff],
    );
    // Display masking is unchanged: Buffer.toString("ascii") still masks.
    assert.equal(src.toString("ascii"), "\0A\x7f");
});

test("R3-13 transcode malformed utf16le source: lone surrogates and odd byte", () => {
    // Lone high surrogate + odd trailing byte.
    const loneHighOdd = Buffer.from([0x00, 0xd8, 0x41]);
    assert.deepEqual(
        bytesOf(transcode(loneHighOdd, "utf16le", "utf8")),
        [0xef, 0xbf, 0xbd],
    );
    // To utf16le the surrogate reconverts and the odd byte is dropped.
    assert.deepEqual(
        bytesOf(transcode(loneHighOdd, "utf16le", "utf16le")),
        [0x00, 0xd8],
    );
    // Lone low surrogate followed by 'B'.
    const loneLow = Buffer.from([0x00, 0xdc, 0x42, 0x00]);
    assert.deepEqual(
        bytesOf(transcode(loneLow, "utf16le", "utf8")),
        [0xef, 0xbf, 0xbd, 0x42],
    );
    // Odd trailing byte alone is dropped (utf16le display parity).
    assert.deepEqual(
        bytesOf(transcode(Buffer.from([0x41]), "utf16le", "utf8")),
        [],
    );
});

test("R3-10 empty-needle lastIndexOf with NaN offset matches omitted offset", () => {
    const buf = Buffer.from("hello");
    assert.equal(buf.lastIndexOf(""), 5);
    assert.equal(buf.lastIndexOf("", NaN), 5);
    assert.equal(buf.indexOf("", NaN), 0);
    // Odd-length (5-byte) buffer: omitted and NaN offsets take the
    // identical path, including the utf16le even-boundary rounding.
    assert.equal(buf.lastIndexOf("", undefined, "utf16le"), 4);
    assert.equal(buf.lastIndexOf("", NaN, "utf16le"), 4);
    assert.equal(
        buf.lastIndexOf("", undefined, "utf16le"),
        buf.lastIndexOf("", NaN, "utf16le"),
    );
    assert.equal(buf.lastIndexOf("", undefined), buf.lastIndexOf("", NaN));
    assert.equal(buf.indexOf("", 2), 2);
    assert.equal(buf.lastIndexOf("", 2), 2);
});

test("R3-11 Blob stream yields bounded 64 KiB chunks for a large single part", async () => {
    const blob = new Blob([new Uint8Array(200 * 1024).fill(0x61)]);
    const reader = blob.stream().getReader();
    const sizes = [];
    let total = 0;
    for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        sizes.push(value.byteLength);
        total += value.byteLength;
        assert.ok(value.byteLength <= 65536, `chunk ${value.byteLength} exceeds 64 KiB`);
        // Mutating a streamed chunk must not corrupt the Blob.
        value.fill(0x62);
    }
    assert.equal(total, 200 * 1024);
    assert.ok(sizes.length >= 4, `expected multiple chunks, got ${sizes.length}`);
    assert.equal(await blob.text().then((t) => t.length), 200 * 1024);
});

test("R3-12 punycode boundary round-trip and out-of-range code point rejection", () => {
    // Max-length all-ASCII input encodes with a trailing `-` (4097
    // units) and must decode back cleanly.
    const maxAscii = "a".repeat(4096);
    const encoded = punyEncode(maxAscii);
    assert.equal(encoded, `${maxAscii}-`);
    assert.equal(punyDecode(encoded), maxAscii);
    // "bb00h" decodes a first code point of 1208014 (> U+10FFFF): it is
    // rejected BEFORE insertion with the decode "Invalid input" error.
    throwsWith(() => punyDecode("bb00h"), (e) => {
        assert.ok(e instanceof RangeError);
        assert.equal(e.message, "Invalid input");
    });
});

// ---------------------------------------------------------------------------
// R4 regressions (final R3 review): read-only OOB probe (2), copy()
// omitted sourceEnd (5), prototype isolation (6), Blob tables (8),
// punycode decode caps (9)
// ---------------------------------------------------------------------------

test("R4-2 copyBytesFrom shrunk-RAB probe is read-only, pristine, and BigInt-safe", () => {
    // Shrunk fixed-length Uint8Array view: rejected before geometry.
    const rab = new ArrayBuffer(16, { maxByteLength: 16 });
    const shrunkU8 = new Uint8Array(rab, 0, 16);
    shrunkU8.set([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]);
    rab.resize(4);
    throwsWith(() => Buffer.copyBytesFrom(shrunkU8), (e) => {
        assert.ok(e instanceof TypeError);
    });
    // Shrunk fixed-length BigInt64Array view: same rejection.
    const rabBig = new ArrayBuffer(16, { maxByteLength: 16 });
    const shrunkBig = new BigInt64Array(rabBig, 0, 2);
    rabBig.resize(4);
    throwsWith(() => Buffer.copyBytesFrom(shrunkBig), (e) => {
        assert.ok(e instanceof TypeError);
    });
    // Genuinely valid empty BigInt64Array views still pass, including
    // fixed-zero and length-tracking views over a resizable buffer.
    assert.equal(Buffer.copyBytesFrom(new BigInt64Array(0)).length, 0);
    const rabEmpty = new ArrayBuffer(0, { maxByteLength: 8 });
    assert.equal(Buffer.copyBytesFrom(new BigInt64Array(rabEmpty)).length, 0);
    assert.equal(Buffer.copyBytesFrom(new BigInt64Array(rabEmpty, 0, 0)).length, 0);
    assert.equal(Buffer.copyBytesFrom(new BigUint64Array(rabEmpty, 0, 0)).length, 0);
    // Immutable-backed views pass the read-only probe (a `.set` probe
    // would reject them) on engines exposing transferToImmutable.
    if (typeof ArrayBuffer.prototype.transferToImmutable === "function") {
        const immutable = new Uint8Array([1, 2, 3]).buffer.transferToImmutable();
        assert.deepEqual(bytesOf(Buffer.copyBytesFrom(new Uint8Array(immutable))), [1, 2, 3]);
        const immutableBig = new BigInt64Array([5n]).buffer.transferToImmutable();
        assert.deepEqual(
            bytesOf(Buffer.copyBytesFrom(new BigInt64Array(immutableBig))),
            [5, 0, 0, 0, 0, 0, 0, 0],
        );
    }
    // Tampering with the guest-replaceable TypedArray intrinsics must
    // not affect the probe at either the JS or the host-op boundary.
    const taProto = Object.getPrototypeOf(Uint8Array.prototype);
    const originalSet = taProto.set;
    const originalValues = taProto.values;
    try {
        taProto.set = () => { throw new Error("tampered set"); };
        taProto.values = () => { throw new Error("tampered values"); };
        assert.equal(Buffer.copyBytesFrom(new BigInt64Array(0)).length, 0);
        assert.equal(Buffer.from(new Uint8Array(rabEmpty)).length, 0);
        throwsWith(() => Buffer.copyBytesFrom(shrunkU8), (e) => {
            assert.ok(e instanceof TypeError);
        });
        throwsWith(() => Buffer.from(shrunkBig), (e) => {
            assert.ok(e instanceof TypeError);
        });
    } finally {
        taProto.set = originalSet;
        taProto.values = originalValues;
    }
});

test("R4-5 copy() omitted sourceEnd resolves from the post-coercion length", () => {
    const rab = new ArrayBuffer(2, { maxByteLength: 8 });
    const src = new Uint8Array(rab);
    src.set([1, 2]);
    const dst = Buffer.alloc(8);
    // Growing the resizable buffer during sourceStart coercion must
    // be honored by the omitted sourceEnd.
    const evil = {
        valueOf() {
            rab.resize(6);
            new Uint8Array(rab).set([1, 2, 3, 4, 5, 6]);
            return 0;
        },
    };
    const copied = Buffer.prototype.copy.call(src, dst, 0, evil);
    assert.equal(copied, 6);
    assert.deepEqual(bytesOf(dst), [1, 2, 3, 4, 5, 6, 0, 0]);
});

test("R4-6 punycode survives Array.prototype[Symbol.iterator] replacement", () => {
    const original = Array.prototype[Symbol.iterator];
    // Built before tampering: constructing a Set from an array
    // legitimately consults the array iterator.
    const pointSet = new Set([0x61, 0x62]);
    try {
        Array.prototype[Symbol.iterator] = function () {
            throw new Error("array iterator hijacked");
        };
        assert.equal(ucs2.encode([0x61, 0x1f600]), "a\u{1f600}");
        assert.equal(punyEncode("bücher"), "bcher-kva");
        assert.equal(punyDecode("bcher-kva"), "bücher");
        // Non-array iterables keep working through the captured path.
        assert.equal(ucs2.encode(pointSet), "ab");
    } finally {
        Array.prototype[Symbol.iterator] = original;
    }
});

test("R4-6 Buffer() construction and slice indices survive prototype tampering", () => {
    // An inherited numeric setter must not intercept the internal
    // args-array writes of the legacy Buffer() constructor.
    const originalPush = Array.prototype.push;
    const numericDesc = Object.getOwnPropertyDescriptor(Array.prototype, "0");
    try {
        Object.defineProperty(Array.prototype, "0", {
            configurable: true,
            set() { throw new Error("numeric setter hijacked"); },
        });
        assert.equal(Buffer("hi").toString(), "hi");
        assert.equal(Buffer(2).length, 2);
    } finally {
        if (numericDesc) Object.defineProperty(Array.prototype, "0", numericDesc);
        else delete Array.prototype[0];
        Array.prototype.push = originalPush;
    }
    // Live Number.isNaN replacement must not redirect slice/search
    // index normalization (captured at bootstrap).
    const originalIsNaN = Number.isNaN;
    try {
        Number.isNaN = () => true;
        assert.equal(Buffer.from("hello").toString("utf8", 1, 3), "el");
        assert.equal(Buffer.from("hello").lastIndexOf("l"), 3);
    } finally {
        Number.isNaN = originalIsNaN;
    }
});

test("R4-8 empty Blob.slice() is table-free and nested scans stop at end", async () => {
    const blob = new Blob(["hello ", "world", "!"]);
    const empty = blob.slice(2, 2);
    assert.equal(empty.size, 0);
    assert.equal(await empty.text(), "");
    // A nested empty slice contributes nothing and drops no siblings.
    const nested = new Blob([blob.slice(0, 5), "-", blob.slice(3, 3), blob.slice(6, 11)]);
    assert.equal(await nested.text(), "hello-world");
    // Slicing a middle range of a sliced blob still works (the empty
    // table-free state never leaks into non-empty ranges).
    const parent = new Blob(["aaaa", "bbbb", "cccc"]);
    const middle = parent.slice(4, 8);
    assert.equal(await new Blob([middle]).text(), "bbbb");
    assert.equal(await middle.slice(1, 3).text(), "bb");
    assert.equal(middle.slice(2, 2).size, 0);
});

test("R4-9 punycode decode accepts worst-case encodings of 4096 code points", () => {
    const eRepeat = "é".repeat(4096);
    assert.equal(punyDecode(punyEncode(eRepeat)), eRepeat);
    const maxBmp = "\uFFFF".repeat(4096);
    assert.equal(punyDecode(punyEncode(maxBmp)), maxBmp);
    // The decoded-output cap is enforced separately from the
    // encoded-input cap: 4097 basic code points are rejected even
    // though the encoded input is far below the input-unit cap.
    throwsWith(() => punyDecode("a".repeat(4097) + "-"), (e) => {
        assert.ok(e instanceof RangeError);
    });
});

test("R5 StringDecoder is immune to Object.prototype.encoding pollution", () => {
    const restore = () => { delete Object.prototype.encoding; };
    try {
        Object.defineProperty(Object.prototype, "encoding", {
            configurable: true,
            get() { return "bogus"; },
            set() { throw new Error("encoding setter hijacked"); },
        });
        const decoder = new StringDecoder("utf8");
        assert.equal(decoder.encoding, "utf8");
        assert.equal(decoder.write(Buffer.from("hi")), "hi");
        throwsWith(() => new StringDecoder("invalid"), (e) => {
            assert.ok(e instanceof TypeError);
            assert.equal(e.code, "ERR_UNKNOWN_ENCODING");
        });
    } finally {
        restore();
    }
    try {
        Object.defineProperty(Object.prototype, "encoding", {
            configurable: true,
            writable: false,
            enumerable: false,
            value: "bogus",
        });
        const decoder2 = new StringDecoder("utf8");
        assert.equal(decoder2.encoding, "utf8");
        assert.equal(decoder2.write(Buffer.from("hi")), "hi");
        throwsWith(() => new StringDecoder("invalid"), (e) => {
            assert.ok(e instanceof TypeError);
            assert.equal(e.code, "ERR_UNKNOWN_ENCODING");
        });
    } finally {
        restore();
    }
    assert.equal(new StringDecoder("utf8").encoding, "utf8");
});

test("R5 StringDecoder.call with Symbol/primitive receivers throws TypeError", () => {
    for (const receiver of [Symbol("x"), null, undefined, 42, "utf8"]) {
        throwsWith(() => StringDecoder.call(receiver, "utf8"), (e) => {
            assert.ok(e instanceof TypeError);
        });
    }
    throwsWith(() => StringDecoder("utf8"), (e) => assert.ok(e instanceof TypeError));
    const plain = {};
    StringDecoder.call(plain, "utf8");
    assert.equal(plain.encoding, "utf8");
    const plainBad = {};
    throwsWith(() => StringDecoder.call(plainBad, "test"), (e) => {
        assert.equal(e.code, "ERR_UNKNOWN_ENCODING");
    });
    assert.ok(Object.prototype.hasOwnProperty.call(plainBad, "encoding"));
    assert.equal(plainBad.encoding, undefined);
});

test("R5 StringDecoder.call preserves writable non-configurable own encoding", () => {
    const obj = {};
    Object.defineProperty(obj, "encoding", {
        value: "unset",
        writable: true,
        enumerable: false,
        configurable: false,
    });
    StringDecoder.call(obj, "utf8");
    assert.equal(obj.encoding, "utf8");
    const desc = Object.getOwnPropertyDescriptor(obj, "encoding");
    assert.equal(desc.writable, true);
    assert.equal(desc.enumerable, false);
    assert.equal(desc.configurable, false);
});

test("R5 decoder.lastChar transfer cannot corrupt private pending state", () => {
    const decoder = new StringDecoder("utf8");
    assert.equal(decoder.write(Buffer.from([0xe2])), "");
    const lc = decoder.lastChar;
    assert.equal(lc.equals(new Uint8Array([0xe2, 0, 0, 0])), true);
    assert.equal(lc.equals(Buffer.from([0xe2, 0, 0, 0])), true);
    assert.ok(decoder.lastChar !== decoder.lastChar);
    if (lc.buffer && typeof lc.buffer.transfer === "function") {
        lc.buffer.transfer();
    }
    assert.deepEqual(Array.from(decoder.lastChar), [0xe2, 0, 0, 0]);
    assert.equal(decoder.lastChar.equals(new Uint8Array([0xe2, 0, 0, 0])), true);
    assert.equal(decoder.write(Buffer.from([0x82, 0xac])), "€");
    assert.equal(decoder.end(), "");
});

test("R5 Buffer.prototype.copy brand-checks receiver before offset coercion", () => {
    throwsWith(() => Buffer.prototype.copy.call({}, Buffer.alloc(4), -1), (e) => {
        assert.ok(e instanceof TypeError);
        assert.equal(e.code, "ERR_INVALID_ARG_TYPE");
    });
});
