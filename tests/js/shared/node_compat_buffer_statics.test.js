import test from "vael:test";
import assert from "vael:assert";
import bufferMod, { Buffer } from "node:buffer";

const STATIC_NAMES = [
    "isBuffer",
    "from",
    "alloc",
    "allocUnsafe",
    "allocUnsafeSlow",
    "concat",
    "byteLength",
    "compare",
    "isEncoding",
    "poolSize",
    "copyBytesFrom",
];

test("Buffer statics are own enumerable data properties", () => {
    const keys = Object.keys(Buffer);
    const walked = [];
    for (const key in Buffer) {
        if (Object.prototype.hasOwnProperty.call(Buffer, key)) walked.push(key);
    }
    for (const name of STATIC_NAMES) {
        assert.ok(keys.includes(name), `Object.keys missing ${name}`);
        assert.ok(walked.includes(name), `for..in missing ${name}`);
        const desc = Object.getOwnPropertyDescriptor(Buffer, name);
        assert.ok(desc !== undefined, `${name} is not an own property`);
        assert.strictEquals(desc.enumerable, true, name);
        assert.strictEquals(desc.writable, true, name);
        assert.strictEquals(desc.configurable, true, name);
    }
    assert.strictEquals(Buffer.poolSize, 65536);

    const copied = {};
    for (const key in Buffer) {
        if (!Object.prototype.hasOwnProperty.call(Buffer, key)) continue;
        if (typeof Buffer[key] === "function" || typeof Buffer[key] === "number") {
            copied[key] = Buffer[key];
        }
    }
    assert.strictEquals(typeof copied.isBuffer, "function");
    assert.strictEquals(copied.isBuffer(Buffer.from("hi")), true);
    assert.strictEquals(copied.isBuffer(Buffer("hi")), true);
    assert.ok(Buffer.from("hi") instanceof Buffer);
    assert.ok(Buffer.from("hi") instanceof Uint8Array);
    assert.strictEquals(globalThis.Buffer, undefined);
});

test("Buffer alloc rejects sizes above constants.MAX_LENGTH before allocating", () => {
    const max = bufferMod.constants.MAX_LENGTH;
    assert.strictEquals(typeof max, "number");
    assert.ok(Number.isSafeInteger(max) && max >= 0);
    const over = max + 1;
    for (const alloc of [Buffer.alloc, Buffer.allocUnsafe, Buffer.allocUnsafeSlow]) {
        const err = assert.throws(() => alloc(over), RangeError);
        assert.strictEquals(err.code, "ERR_OUT_OF_RANGE", alloc.name);
    }
    assert.strictEquals(Buffer.alloc(4, 0x61).length, 4);
    assert.strictEquals(Buffer.allocUnsafe(4).length, 4);
    assert.strictEquals(Buffer.allocUnsafeSlow(4).length, 4);
});
