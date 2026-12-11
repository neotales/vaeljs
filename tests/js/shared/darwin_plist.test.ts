import test from "vael:test";
import assert from "vael:assert";
import { isNotFoundError, statSync, mkdirSync, rmSync } from "vael:fs";
/** Return whether a path exists; propagate other filesystem errors. */
function pathExists(path: string): boolean {
    try {
        statSync(path);
        return true;
    } catch (error) {
        if (isNotFoundError(error)) return false;
        throw error;
    }
}
import { tempDir } from "vael:os/dirs";
import { join } from "vael:path";
import { v4 } from "vael:uuid";
import * as plistMod from "vael:darwin/plist";
import {
  encodeBinary,
  isAvailable,
  parse,
  parseBinary,
  parseXml,
  readFile,
  readFileSync,
  stringifyXml,
  writeBinaryFile,
  writeBinaryFileSync,
  writeXmlFile,
  writeXmlFileSync,
} from "vael:darwin/plist";

function assertPlistEqual(actual: unknown, expected: unknown): void {
  if (expected instanceof Date) {
    assert.ok(actual instanceof Date, "expected Date instance");
    assert.strictEquals(
      Math.trunc((actual as Date).getTime() / 1000),
      Math.trunc(expected.getTime() / 1000),
    );
    return;
  }
  if (expected instanceof Uint8Array) {
    assert.ok(actual instanceof Uint8Array, "expected Uint8Array instance");
    const a = actual as Uint8Array;
    assert.strictEquals(a.byteLength, expected.byteLength);
    for (let i = 0; i < expected.byteLength; i++) {
      assert.strictEquals(a[i], expected[i]);
    }
    return;
  }
  if (Array.isArray(expected)) {
    assert.ok(Array.isArray(actual), "expected Array");
    const a = actual as unknown[];
    assert.strictEquals(a.length, expected.length);
    for (let i = 0; i < expected.length; i++) {
      assertPlistEqual(a[i], expected[i]);
    }
    return;
  }
  if (expected !== null && typeof expected === "object") {
    assert.ok(actual !== null && typeof actual === "object", "expected Object");
    const a = actual as Record<string, unknown>;
    const e = expected as Record<string, unknown>;
    const aKeys = Object.keys(a).sort();
    const eKeys = Object.keys(e).sort();
    assert.equals(aKeys, eKeys);
    for (const k of eKeys) {
      assertPlistEqual(a[k], e[k]);
    }
    return;
  }
  assert.strictEquals(actual, expected);
}

function assertThrowsCode(fn: () => unknown, expectedCode: string): void {
  let caught: unknown = null;
  let threw = false;
  try {
    fn();
  } catch (err) {
    threw = true;
    caught = err;
  }
  assert.strictEquals(threw, true, "expected function to throw");
  assert.ok(caught instanceof Error);
  assert.strictEquals((caught as { code?: unknown }).code, expectedCode);
  assert.strictEquals(Object.prototype.propertyIsEnumerable.call(caught, "code"), true);
}

test("darwin/plist namespace is frozen null-prototype and always available", async () => {
  assert.strictEquals(isAvailable(), true);
  const reg = Vael.getBuiltInModule("vael:darwin/plist");
  assert.ok(reg !== undefined && typeof reg === "object");
  assert.strictEquals(Object.isFrozen(reg), true);
  assert.strictEquals(Object.getPrototypeOf(reg), null);
  assert.strictEquals(Object.isExtensible(plistMod), false);
  assert.strictEquals(await import("vael:darwin/plist"), plistMod);
});

test("darwin/plist round-trips XML and binary bplist00 across all supported types", () => {
  const sampleDate = new Date("2025-02-03T04:05:06.000Z");
  const sampleBytes = new Uint8Array([0, 1, 42, 127, 128, 255]);
  const doc = {
    Label: "com.example.vael",
    RunAtLoad: true,
    Disabled: false,
    PositiveInt: 42,
    NegativeInt: -1024,
    FloatVal: 3.5,
    Text: "hello <xml> & \"quotes\" 'and' utf8-\u00e9",
    ProgramArguments: ["/usr/bin/env", "vjs", "run"],
    When: sampleDate,
    Blob: sampleBytes,
    Nested: {
      Count: 0,
      Items: [1, -2, 1.25, true, false, "ok"],
    },
  };

  const xml = stringifyXml(doc);
  assert.strictEquals(typeof xml, "string");
  assert.ok(xml.includes("<plist"));
  assert.ok(xml.includes("<key>Label</key>"));

  const bin = encodeBinary(doc);
  assert.ok(bin instanceof Uint8Array);
  assert.strictEquals(String.fromCharCode(...bin.subarray(0, 8)), "bplist00");

  assertPlistEqual(parseXml(xml), doc);
  assertPlistEqual(parse(xml), doc);
  assertPlistEqual(parseBinary(bin), doc);
  assertPlistEqual(parse(bin), doc);
});

test("darwin/plist rejects malformed payloads and invalid inputs safely", () => {
  assertThrowsCode(() => parseXml("<plist><not-closed>"), "VAEL_DARWIN_INVALID_FORMAT");
  assertThrowsCode(
    () => parseBinary(new Uint8Array([1, 2, 3, 4, 5])),
    "VAEL_DARWIN_INVALID_FORMAT",
  );

  assert.throws(() => stringifyXml(undefined as unknown as string), TypeError);
  assert.throws(() => stringifyXml(NaN), Error);
  assert.throws(() => stringifyXml(new Date(NaN)), TypeError);
  assert.throws(() => stringifyXml(new Proxy({ a: 1 }, {})), TypeError);
  assert.throws(() => parse(123 as unknown as string), TypeError);

  // Finite binary bplist00 Date outside ECMAScript TimeClip range (|ms| > 8.64e15)
  const outOfRangeBplist = new Uint8Array(50);
  outOfRangeBplist.set([0x62, 0x70, 0x6c, 0x69, 0x73, 0x74, 0x30, 0x30], 0); // "bplist00"
  outOfRangeBplist[8] = 0x33; // Date (8-byte BE float64)
  const view = new DataView(outOfRangeBplist.buffer);
  view.setFloat64(9, 1e13, false); // ~1e16 ms > 8.64e15 ms
  outOfRangeBplist[17] = 8; // offset[0]
  outOfRangeBplist[24] = 1; // offsetIntSize
  outOfRangeBplist[25] = 1; // objectRefSize
  view.setBigUint64(26, 1n, false); // numObjects
  view.setBigUint64(34, 0n, false); // topObject
  view.setBigUint64(42, 17n, false); // offsetTableOffset
  assertThrowsCode(() => parseBinary(outOfRangeBplist), "VAEL_DARWIN_INVALID_FORMAT");
  assertThrowsCode(() => parse(outOfRangeBplist), "VAEL_DARWIN_INVALID_FORMAT");
});

test("darwin/plist XML and binary file helpers round-trip on native OS", async () => {
  const dir = join(tempDir(), `vael-plist-${v4()}`);
  mkdirSync(dir, { recursive: true });
  try {
    const xmlPath = join(dir, "sample.plist");
    const binPath = join(dir, "sample.bplist");
    const payload = {
      Name: "vaeljs",
      Port: 8443,
      Enabled: true,
      Tags: ["alpha", "beta"],
    };

    writeXmlFileSync(xmlPath, payload);
    assertPlistEqual(readFileSync(xmlPath), payload);

    await writeBinaryFile(binPath, payload);
    const binLoaded = await readFile(binPath);
    assertPlistEqual(binLoaded, payload);

    writeBinaryFileSync(binPath, { ...payload, Port: 9443 });
    assertPlistEqual(readFileSync(binPath), { ...payload, Port: 9443 });

    await writeXmlFile(xmlPath, { ...payload, Enabled: false });
    assertPlistEqual(await readFile(xmlPath), { ...payload, Enabled: false });
  } finally {
    if (pathExists(dir)) {
      rmSync(dir, { recursive: true });
    }
  }
});
