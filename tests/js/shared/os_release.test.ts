import test from "vael:test";
import assert from "vael:assert";
import * as osRelease from "vael:os/release";
import { parseOsRelease, parseSystemVersionPlist, release } from "vael:os/release";

const OS_VARIANT_VOCABULARY = new Set([
    "desktop",
    "server",
    "domain-controller",
    "unknown",
]);

function assertValidOsReleaseShape(info: osRelease.OsRelease): void {
    assert.ok(info !== null && typeof info === "object");
    assert.strictEquals(Object.getPrototypeOf(info), null);
    assert.strictEquals(Object.isFrozen(info), true);
    assert.ok(Array.isArray(info.idLike) && Object.isFrozen(info.idLike));
    for (const parent of info.idLike) {
        assert.strictEquals(typeof parent, "string");
    }
    const stringFields = [
        "id",
        "name",
        "prettyName",
        "version",
        "versionId",
        "displayVersion",
        "codename",
        "build",
        "ubr",
        "edition",
        "variant",
        "kernelVersion",
        "architecture",
    ] as const;
    for (const field of stringFields) {
        assert.strictEquals(typeof info[field], "string", `${field} must be a string`);
    }
    assert.ok(
        OS_VARIANT_VOCABULARY.has(info.variant),
        `unexpected OsRelease.variant: ${info.variant}`,
    );
}

test("vael:os/release registry, list, and module namespace share frozen identity", async () => {
    const list = Vael.getBuiltInModulesList();
    assert.ok(list.includes("vael:os/release"));
    assert.ok(!list.includes("os/release"));

    const registry = Vael.getBuiltInModule("vael:os/release");
    const dynamic = await import("vael:os/release");
    const alias = await import("VAEL:os/release");

    assert.ok(registry !== undefined && typeof registry === "object");
    assert.strictEquals(Object.isFrozen(registry), true);
    assert.strictEquals(Object.isExtensible(osRelease), false);
    assert.ok(osRelease !== registry);
    assert.strictEquals(dynamic, osRelease);
    assert.strictEquals(alias, osRelease);
    assert.ok(!("default" in osRelease));

    assert.equals(Object.keys(osRelease).sort(), [
        "parseOsRelease",
        "parseSystemVersionPlist",
        "release",
    ]);
    assert.strictEquals(release, registry.release);
    assert.strictEquals(parseOsRelease, registry.parseOsRelease);
    assert.strictEquals(parseSystemVersionPlist, registry.parseSystemVersionPlist);
});

test("vael:os/release.release() returns frozen host metadata", () => {
    const info = release();
    assertValidOsReleaseShape(info);
    assert.ok(info.id.length > 0, "release().id must not be empty");
    assert.ok(info.name.length > 0, "release().name must not be empty");
    assert.ok(info.architecture.length > 0, "release().architecture must not be empty");

    assert.throws(() => {
        (info as { id: string }).id = "mutated";
    }, TypeError);
    assert.throws(() => {
        (release as unknown as (arg: string) => unknown)("extra");
    }, TypeError);
});

test("vael:os/release.parseOsRelease parses ID_LIKE and kernelVersion", () => {
    const sample = [
        'PRETTY_NAME="Ubuntu 24.04.1 LTS"',
        'NAME="Ubuntu"',
        'VERSION_ID="24.04"',
        'VERSION="24.04.1 LTS (Noble Numbat)"',
        "VERSION_CODENAME=noble",
        "ID=ubuntu",
        'ID_LIKE="debian linux"',
        'VARIANT="Desktop"',
        "VARIANT_ID=desktop",
    ].join("\n");

    const parsed = parseOsRelease(sample, "6.8.0-45-generic\n");
    assertValidOsReleaseShape(parsed);
    assert.strictEquals(parsed.id, "ubuntu");
    assert.equals([...parsed.idLike], ["debian", "linux"]);
    assert.strictEquals(parsed.name, "Ubuntu");
    assert.strictEquals(parsed.prettyName, "Ubuntu 24.04.1 LTS");
    assert.strictEquals(parsed.versionId, "24.04");
    assert.strictEquals(parsed.codename, "noble");
    assert.strictEquals(parsed.build, "6.8.0-45-generic");
    assert.strictEquals(parsed.kernelVersion, "6.8.0-45-generic");
    assert.strictEquals(parsed.edition, "Desktop");
    assert.strictEquals(parsed.variant, "desktop");

    assert.throws(() => {
        (parseOsRelease as unknown as (x: number) => unknown)(42);
    }, TypeError);
    assert.throws(() => {
        (parseOsRelease as unknown as (x: string, k: number) => unknown)("ID=a", 42);
    }, TypeError);
});

test("vael:os/release.parseSystemVersionPlist parses XML and bplist00 payloads", () => {
    const xml = `<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
    <key>ProductBuildVersion</key>
    <string>24C101</string>
    <key>ProductName</key>
    <string>macOS</string>
    <key>ProductVersion</key>
    <string>15.2</string>
</dict>
</plist>`;
    const fromXml = parseSystemVersionPlist(xml);
    assertValidOsReleaseShape(fromXml);
    assert.strictEquals(fromXml.id, "darwin");
    assert.strictEquals(fromXml.name, "macOS");
    assert.strictEquals(fromXml.versionId, "15.2");
    assert.strictEquals(fromXml.codename, "Sequoia");
    assert.strictEquals(fromXml.build, "24C101");
    assert.strictEquals(fromXml.variant, "desktop");

    // Minimal synthetic bplist00 dict: { ProductName: "macOS", ProductVersion: "14.5", ProductBuildVersion: "23F79" }
    function asciiBytes(s: string): Uint8Array {
        const out = new Uint8Array(s.length);
        for (let i = 0; i < s.length; i++) {
            out[i] = s.charCodeAt(i);
        }
        return out;
    }
    const parts: Uint8Array[] = [asciiBytes("bplist00")];
    const offsets: number[] = [];
    let cursor = 8;

    function pushAscii(s: string): number {
        const idx = offsets.length;
        offsets.push(cursor);
        const raw = asciiBytes(s);
        const header =
            raw.length < 15
                ? new Uint8Array([0x50 | raw.length])
                : new Uint8Array([0x5f, 0x10, raw.length]);
        parts.push(header, raw);
        cursor += header.length + raw.length;
        return idx;
    }

    // Object 0: dict with 3 pairs -> key refs [1, 3, 5], val refs [2, 4, 6]
    offsets.push(cursor);
    parts.push(new Uint8Array([0xd3, 1, 3, 5, 2, 4, 6]));
    cursor += 7;

    pushAscii("ProductName");
    pushAscii("macOS");
    pushAscii("ProductVersion");
    pushAscii("14.5");
    pushAscii("ProductBuildVersion");
    pushAscii("23F79");

    const offsetTableStart = cursor;
    parts.push(new Uint8Array(offsets));
    const trailer = new Uint8Array(32);
    trailer[6] = 1; // offset_int_size
    trailer[7] = 1; // object_ref_size
    const view = new DataView(trailer.buffer);
    view.setBigUint64(8, BigInt(offsets.length), false);
    view.setBigUint64(16, 0n, false);
    view.setBigUint64(24, BigInt(offsetTableStart), false);
    parts.push(trailer);

    const totalLen = parts.reduce((acc, p) => acc + p.length, 0);
    const bplist = new Uint8Array(totalLen);
    let pos = 0;
    for (const p of parts) {
        bplist.set(p, pos);
        pos += p.length;
    }

    const fromBin = parseSystemVersionPlist(bplist);
    assertValidOsReleaseShape(fromBin);
    assert.strictEquals(fromBin.id, "darwin");
    assert.strictEquals(fromBin.versionId, "14.5");
    assert.strictEquals(fromBin.codename, "Sonoma");
    assert.strictEquals(fromBin.build, "23F79");

    assert.throws(() => {
        (parseSystemVersionPlist as unknown as (x: number) => unknown)(123);
    }, TypeError);
    assert.throws(() => {
        parseSystemVersionPlist("not a plist");
    }, Error);
});
