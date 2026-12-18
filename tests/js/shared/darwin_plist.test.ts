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

test("darwin/plist date milliseconds round-trip exactly and short years are rejected", () => {
  const expectedMs = Date.parse("2026-01-02T03:04:05.125Z");
  assert.ok(Number.isFinite(expectedMs));
  const parsed = parseXml(
    '<plist version="1.0"><date>2026-01-02T03:04:05.125Z</date></plist>',
  );
  assert.ok(parsed instanceof Date, "expected a Date from <date>");
  assert.strictEquals((parsed as Date).getTime(), expectedMs);
  assert.ok(
    stringifyXml(new Date(expectedMs)).includes("2026-01-02T03:04:05.125Z"),
  );
  const binParsed = parseBinary(encodeBinary({ When: new Date(expectedMs) })) as {
    When: Date;
  };
  assert.strictEquals(binParsed.When.getTime(), expectedMs);
  assertThrowsCode(
    () =>
      parseXml('<plist version="1.0"><date>99-01-01T00:00:00Z</date></plist>'),
    "VAEL_DARWIN_INVALID_FORMAT",
  );
});

test("darwin/plist dates keep exact milliseconds on non-dyadic fractions", () => {
  // `.002` at 2^29-second magnitude must not lose 1 ms to f64
  // rounding + truncation, post- or pre-epoch.
  const post = parseXml(
    '<plist version="1.0"><date>2026-01-02T03:04:05.002Z</date></plist>',
  ) as Date;
  assert.ok(post instanceof Date, "expected a Date from <date>");
  assert.strictEquals(post.getTime(), 1767323045002);
  const pre = parseXml(
    '<plist version="1.0"><date>1999-12-31T23:59:59.998Z</date></plist>',
  ) as Date;
  assert.ok(pre instanceof Date, "expected a Date from <date>");
  assert.strictEquals(pre.getTime(), 946684799998);
  // And back out: XML round-trip preserves the exact milliseconds.
  assert.ok(stringifyXml(new Date(1767323045002)).includes("2026-01-02T03:04:05.002Z"));
  assert.ok(stringifyXml(new Date(946684799998)).includes("1999-12-31T23:59:59.998Z"));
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

test("darwin/plist decoded arrays round-trip through stringify (then-shield allowance)", () => {
  // R12 regression: decoded arrays carry an own non-enumerable
  // `then: undefined` anti-thenable shield. The array validator
  // must allow exactly that shield shape (and nothing else), or
  // `stringifyXml(parseXml(...))` breaks on every top-level and
  // nested array.
  const topXml =
    '<plist version="1.0"><array><integer>1</integer><array><integer>2</integer><integer>3</integer></array></array></plist>';
  const topParsed = parseXml(topXml);
  assertPlistEqual(topParsed, [1, [2, 3]]);
  assert.ok(Array.isArray(topParsed));
  assert.strictEquals(
    Object.prototype.hasOwnProperty.call(topParsed, "then"),
    true,
  );
  assert.strictEquals(
    Object.prototype.propertyIsEnumerable.call(topParsed, "then"),
    false,
  );
  assertPlistEqual(parseXml(stringifyXml(topParsed)), [1, [2, 3]]);
  const topBinParsed = parseBinary(encodeBinary(topParsed));
  assertPlistEqual(topBinParsed, [1, [2, 3]]);
  assertPlistEqual(parseBinary(encodeBinary(topBinParsed)), [1, [2, 3]]);
  assertPlistEqual(parse(encodeBinary(parse(encodeBinary([1, [2, 3]])))), [1, [2, 3]]);

  const nestedParsed = parseXml(stringifyXml({ items: [1, [2, 3]] })) as {
    items: unknown;
  };
  assertPlistEqual(nestedParsed, { items: [1, [2, 3]] });
  assertPlistEqual(parseXml(stringifyXml(nestedParsed)), { items: [1, [2, 3]] });
  assertPlistEqual(parseBinary(encodeBinary(nestedParsed)), { items: [1, [2, 3]] });
  assertPlistEqual(
    parseBinary(encodeBinary(parseBinary(encodeBinary(nestedParsed)))),
    { items: [1, [2, 3]] },
  );
});

test("darwin/plist rejects arrays/dicts with extra or getter properties without invoking getters", () => {
  // Extra enumerable named property on an array.
  const extraArr: unknown[] = [1, 2];
  (extraArr as unknown as Record<string, unknown>).evil = 3;
  assert.throws(() => stringifyXml(extraArr), TypeError);
  assert.throws(() => encodeBinary(extraArr), TypeError);

  // Enumerable getter on an array: rejected, getter never runs.
  let ran = 0;
  const getterArr: unknown[] = [1, 2];
  Object.defineProperty(getterArr, "evil", {
    enumerable: true,
    get() {
      ran++;
      return 3;
    },
  });
  assert.throws(() => stringifyXml(getterArr), TypeError);
  assert.strictEquals(ran, 0);

  // Oversized (>10-byte) property name: rejected by the
  // zero-alloc key-length gate before any conversion.
  const longArr: unknown[] = [1];
  (longArr as unknown as Record<string, unknown>)["x".repeat(64)] = 1;
  assert.throws(() => stringifyXml(longArr), TypeError);

  // Multibyte oversized property name: six `é` characters are
  // 6 UTF-16 code units but 12 UTF-8 bytes, so an exact byte-length
  // gate (not just a UTF-16-length gate) must reject them on both
  // engines with no Rust `String` allocation for the key.
  const multibyteArr: unknown[] = [1];
  (multibyteArr as unknown as Record<string, unknown>)["éééééé"] = 1;
  assert.throws(() => stringifyXml(multibyteArr), TypeError);
  assert.throws(() => encodeBinary(multibyteArr), TypeError);

  // Symbol own property on an array.
  const symArr: unknown[] = [1];
  (symArr as unknown as Record<symbol, unknown>)[Symbol("x")] = 1;
  assert.throws(() => stringifyXml(symArr), TypeError);

  // Enumerable `then: undefined` is NOT the shield shape.
  const enumThenArr: unknown[] = [1];
  Object.defineProperty(enumThenArr, "then", {
    value: undefined,
    enumerable: true,
    configurable: true,
    writable: true,
  });
  assert.throws(() => stringifyXml(enumThenArr), TypeError);

  // Non-`undefined` non-enumerable `then` is NOT the shield shape.
  const fnThenArr: unknown[] = [1];
  Object.defineProperty(fnThenArr, "then", {
    value: () => undefined,
    enumerable: false,
    configurable: true,
    writable: true,
  });
  assert.throws(() => stringifyXml(fnThenArr), TypeError);

  // Accessor `then`: rejected, getter never runs.
  let thenRan = 0;
  const accessorThenArr: unknown[] = [1];
  Object.defineProperty(accessorThenArr, "then", {
    enumerable: false,
    configurable: true,
    get() {
      thenRan++;
      return undefined;
    },
  });
  assert.throws(() => stringifyXml(accessorThenArr), TypeError);
  assert.strictEquals(thenRan, 0);

  // Dict with an enumerable getter value: rejected, never runs.
  let dictRan = 0;
  const dictGetter: Record<string, unknown> = { a: 1 };
  Object.defineProperty(dictGetter, "evil", {
    enumerable: true,
    get() {
      dictRan++;
      return 2;
    },
  });
  assert.throws(() => stringifyXml(dictGetter), TypeError);
  assert.strictEquals(dictRan, 0);

  // Dict with a non-enumerable extra property: rejected.
  const dictHidden: Record<string, unknown> = { a: 1 };
  Object.defineProperty(dictHidden, "hidden", {
    value: 2,
    enumerable: false,
  });
  assert.throws(() => stringifyXml(dictHidden), TypeError);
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
