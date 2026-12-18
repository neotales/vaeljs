import assert from "node:assert/strict";
import { Buffer } from "node:buffer";
import { builtinModules, isBuiltin } from "node:module";
import process from "node:process";
import * as sys from "node:sys";
import * as util from "node:util";
import punycode from "node:punycode";
import v8 from "node:v8";

// Node v26: ESM namespaces for `node:sys` and `node:util` are distinct
// module records, while their default (CJS) exports are the same object.
assert.ok(sys !== util);
assert.equal(sys.default, util.default);
assert.equal(sys.default, process.getBuiltinModule("node:sys"));
assert.equal(sys.default, process.getBuiltinModule("sys"));
assert.equal(sys.format, util.format);
assert.ok(isBuiltin("sys"));
assert.ok(isBuiltin("node:test/reporters"));
assert.ok(builtinModules.includes("node:test"));
assert.ok(builtinModules.includes("node:test/reporters"));
assert.equal(builtinModules.includes("node:sqlite"), isBuiltin("node:sqlite"));
assert.ok(Object.isFrozen(builtinModules));
assert.deepEqual(builtinModules, [...builtinModules].sort());
assert.equal(isBuiltin("test"), false);
for (const bare of ["test", "test/reporters", "sqlite"]) assert.equal(process.getBuiltinModule(bare), undefined);
assert.equal(process.getBuiltinModule("node:punycode"), punycode);

for (const [decoded, encoded] of [["mañana", "maana-pta"], ["bücher", "bcher-kva"],
    ["例え", "r8jz45g"], ["☃-⌘", "--dqo34k"], ["a💩b", "ab-8t72a"]]) {
    assert.equal(punycode.encode(decoded), encoded);
    assert.equal(punycode.decode(encoded), decoded);
}
assert.equal(punycode.toASCII("user@bücher。example."), "user@xn--bcher-kva.example.");
assert.equal(punycode.toUnicode("user@xn--BCHER-KVA.example."), "user@bücher.example.");
assert.deepEqual(punycode.ucs2.decode("a💩\ud800\ud800"), [97, 0x1f4a9, 0xd800, 0xd800]);
assert.equal(punycode.ucs2.encode([97, 0x1f4a9, 0xd800]), "a💩\ud800");
assert.equal(punycode.ucs2.encode(Uint32Array.of(0x1f4a9)), "💩");
for (const input of ["z", "ü-abc", "99999999999999999999999999"]) {
    assert.throws(() => punycode.decode(input), RangeError);
}
for (const convert of [punycode.encode, punycode.decode, punycode.toASCII, punycode.toUnicode]) {
    assert.throws(() => convert("a".repeat(65_537)), RangeError);
}

const before = v8.getHeapStatistics();
assert.ok(before.used_heap_size > 0);
assert.ok(before.total_heap_size > 0);
const backing = new ArrayBuffer(12);
const view = new DataView(backing, 4, 4);
view.setUint32(0, 0xa1b2c3d4);
const value = {
    array: [undefined, , null, -0, NaN, Infinity, -123n, "\ud800"],
    date: new Date(123456),
    regex: /foo/gi,
    map: new Map(),
    set: new Set(),
    view,
    typed: new Uint16Array([3, 1025]),
    buffer: Buffer.from([7, 8]),
    error: new TypeError("structured", { cause: { message: "reason" } }),
    ["__proto__"]: "data",
};
value.self = value;
value.map.set(value, value.array);
value.set.add(value);
const wire = v8.serialize(value);
assert.ok(Buffer.isBuffer(wire));
const decoded = v8.deserialize(wire);
assert.equal(decoded.self, decoded);
assert.equal(decoded.map.get(decoded), decoded.array);
assert.ok(decoded.set.has(decoded));
assert.equal(1 in decoded.array, false);
assert.equal(decoded.array[0], undefined);
assert.equal(decoded.array[2], null);
assert.ok(Object.is(decoded.array[3], -0));
assert.ok(Number.isNaN(decoded.array[4]));
assert.equal(decoded.array[5], Infinity);
assert.equal(decoded.array[6], -123n);
assert.equal(decoded.array[7], "\ud800");
assert.equal(decoded.date.getTime(), 123456);
assert.equal(decoded.regex.flags, "gi");
assert.equal(decoded.view.getUint32(0), 0xa1b2c3d4);
assert.deepEqual(Array.from(decoded.typed), [3, 1025]);
assert.ok(Buffer.isBuffer(decoded.buffer));
assert.equal(decoded.buffer[1], 8);
assert.ok(decoded.error instanceof TypeError);
assert.equal(decoded.error.cause.message, "reason");
assert.equal(decoded.__proto__, "data");
assert.equal(Object.getPrototypeOf(decoded), Object.prototype);
assert.throws(() => v8.deserialize(wire.subarray(0, 2)));
assert.throws(() => v8.serialize(() => {}));
const privateBacking = new Uint8Array([99, 3, 4, 99]);
const onlyView = v8.serialize(privateBacking.subarray(1, 3));
assert.deepEqual(Array.from(new Uint8Array(v8.deserialize(onlyView).buffer)), [3, 4]);

const writer = new v8.Serializer();
assert.equal(writer.releaseBuffer().length, 0);
writer.writeHeader();
writer.writeUint32(0xffffffff);
writer.writeUint64(0x87654321, 0xff00);
writer.writeDouble(-3.5);
writer.writeRawBytes(new Uint8Array([9, 2]));
writer.transferArrayBuffer(42, backing);
assert.equal(writer.writeValue({ backing }), true);
const reader = new v8.Deserializer(writer.releaseBuffer());
reader.transferArrayBuffer(42, backing);
assert.ok(reader.readHeader());
assert.ok(reader.getWireFormatVersion() > 0);
assert.equal(reader.readUint32(), 0xffffffff);
assert.deepEqual(reader.readUint64(), [0x87654321, 0xff00]);
assert.equal(reader.readDouble(), -3.5);
assert.deepEqual(Array.from(reader.readRawBytes(2)), [9, 2]);
assert.equal(reader.readValue().backing, backing);

if (v8.getHeapSpaceStatistics().length === 0) {
    assert.equal(reader.getWireFormatVersion(), 1);
    assert.ok(before.heap_size_limit === 0 || before.heap_size_limit === 64 * 1024 * 1024);
    // Four header bytes plus 252 raw bytes fill Lite's initial buffer.
    const boundaryWriter = new v8.Serializer();
    boundaryWriter.writeHeader();
    boundaryWriter.writeRawBytes(new Uint8Array(252));
    boundaryWriter.writeValue(true);
    const boundaryReader = new v8.Deserializer(boundaryWriter.releaseBuffer());
    boundaryReader.readHeader();
    boundaryReader.readRawBytes(252);
    assert.equal(boundaryReader.readValue(), true);
    let deep = {};
    for (let i = 0; i < 140; i++) deep = { deep };
    assert.throws(() => v8.serialize(deep), RangeError);
    assert.throws(() => v8.serialize(new ArrayBuffer(33 * 1024 * 1024)), RangeError);
    assert.throws(() => v8.serialize(new Array(1_000_001)), RangeError);
    const lyingArray = new Proxy([0], { get: (target, key) => key === "length" ? 0 : target[key] });
    assert.throws(() => v8.serialize(lyingArray), RangeError);
    assert.throws(() => v8.deserialize(Buffer.from("564a4c0109ffffffff00000000", "hex")), RangeError);
    assert.throws(() => v8.deserialize(Buffer.from("564a4c0109010000000100000001000000310001", "hex")), RangeError);
} else {
    assert.ok(before.heap_size_limit > before.used_heap_size);
    assert.ok(v8.getHeapSpaceStatistics().some((space) => space.space_used_size > 0));
    const code = v8.getHeapCodeStatistics();
    assert.ok(code.code_and_metadata_size + code.bytecode_and_metadata_size > 0);
    // Wire samples produced by Node v26.14.0. Ignore the V8 version number
    // when comparing output; current V8 can still decode these older samples.
    assert.equal(v8.deserialize(Buffer.from("ff0f6f22017849547b01", "hex")).x, 42);
    assert.equal(v8.serialize({ x: 42 }).toString("hex").slice(4), "6f22017849547b01");
    assert.equal(v8.serialize(Buffer.from([3, 4])).toString("hex").slice(4), "5c0a020304");
    assert.ok(Buffer.isBuffer(v8.deserialize(Buffer.from("ff0f5c0a020304", "hex"))));
    assert.equal(onlyView.toString("hex").slice(4), "5c01020304");

    const stream = new v8.Serializer();
    const object = { text: "☃" };
    stream.writeHeader();
    stream.writeUint32(1);
    stream.writeValue(object);
    stream.writeValue(object);
    const roundTrip = new v8.Deserializer(stream.releaseBuffer());
    roundTrip.readHeader();
    assert.equal(roundTrip.readUint32(), 1);
    const first = roundTrip.readValue();
    assert.equal(first.text, "☃");
    assert.equal(roundTrip.readValue(), first);

    const bounded = new v8.Serializer();
    const bytes = new Uint8Array(16 * 1024 * 1024);
    bounded.writeRawBytes(bytes);
    bounded.writeRawBytes(bytes.subarray(1));
    assert.throws(() => bounded.writeDouble(0), RangeError);
    bounded.writeUint32(0);
    assert.throws(() => bounded.writeRawBytes(bytes.subarray(0, 1)), RangeError);
    assert.equal(bounded.releaseBuffer().length, 32 * 1024 * 1024);
    bounded.writeValue(bytes);
    assert.throws(() => bounded.writeValue(new Uint8Array(bytes.length)), RangeError);
}
