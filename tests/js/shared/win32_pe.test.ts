import test from "vael:test";
import assert from "vael:assert";
import { WINDOWS } from "vael:os";
import * as pe from "vael:win32/pe";

function writeU16(buf: Uint8Array, offset: number, val: number): void {
    buf[offset] = val & 0xff;
    buf[offset + 1] = (val >>> 8) & 0xff;
}

function writeU32(buf: Uint8Array, offset: number, val: number): void {
    buf[offset] = val & 0xff;
    buf[offset + 1] = (val >>> 8) & 0xff;
    buf[offset + 2] = (val >>> 16) & 0xff;
    buf[offset + 3] = (val >>> 24) & 0xff;
}

function encodeUtf16Z(text: string): Uint8Array {
    const out = new Uint8Array((text.length + 1) * 2);
    for (let i = 0; i < text.length; i++) {
        writeU16(out, i * 2, text.charCodeAt(i));
    }
    return out;
}

function align4(n: number): number {
    return (n + 3) & ~3;
}

function buildVersionNode(
    key: string,
    valueType: number,
    declaredValueLen: number,
    valueBytes: Uint8Array,
    children: Uint8Array[],
): Uint8Array {
    const keyBytes = encodeUtf16Z(key);
    const valStart = align4(6 + keyBytes.length);
    let totalLen = valStart + valueBytes.length;
    const childOffsets: number[] = [];
    for (const child of children) {
        totalLen = align4(totalLen);
        childOffsets.push(totalLen);
        totalLen += child.length;
    }
    const out = new Uint8Array(totalLen);
    writeU16(out, 0, totalLen);
    writeU16(out, 2, declaredValueLen);
    writeU16(out, 4, valueType);
    out.set(keyBytes, 6);
    out.set(valueBytes, valStart);
    for (let i = 0; i < children.length; i++) {
        out.set(children[i], childOffsets[i]);
    }
    return out;
}

function buildStringEntry(key: string, value: string): Uint8Array {
    const encoded = encodeUtf16Z(value);
    return buildVersionNode(key, 1, value.length + 1, encoded, []);
}

function buildMinimalPe(entries: Record<string, string>): Uint8Array {
    const stringNodes = Object.entries(entries).map(([k, v]) => buildStringEntry(k, v));
    const table = buildVersionNode("040904B0", 1, 0, new Uint8Array(0), stringNodes);
    const sfi = buildVersionNode("StringFileInfo", 1, 0, new Uint8Array(0), [table]);

    const ffi = new Uint8Array(52);
    writeU32(ffi, 0, 0xfeef_04bd);
    writeU32(ffi, 4, 0x0001_0000);
    writeU32(ffi, 8, (1 << 16) | 2);
    writeU32(ffi, 12, (3 << 16) | 4);
    writeU32(ffi, 16, (2 << 16) | 5);
    writeU32(ffi, 20, (6 << 16) | 7);

    const vsVer = buildVersionNode("VS_VERSION_INFO", 0, 52, ffi, [sfi]);
    const rsrcLen = 0x60 + vsVer.length;
    const rsrcRaw = 0x400;
    const rsrcRva = 0x2000;
    const img = new Uint8Array(rsrcRaw + rsrcLen);

    // DOS + PE header (PE32+, machine=0x8664, 1 section, subsystem=3)
    writeU16(img, 0, 0x5a4d);
    const eLfanew = 0x80;
    writeU32(img, 0x3c, eLfanew);
    writeU32(img, eLfanew, 0x0000_4550);
    const coff = eLfanew + 4;
    writeU16(img, coff, 0x8664);
    writeU16(img, coff + 2, 1);
    writeU16(img, coff + 16, 240);

    const opt = coff + 20;
    writeU16(img, opt, 0x020b);
    writeU16(img, opt + 68, 3);
    writeU32(img, opt + 108, 16);
    const dirOff = opt + 112 + 2 * 8;
    writeU32(img, dirOff, rsrcRva);
    writeU32(img, dirOff + 4, rsrcLen);

    const sec = opt + 240;
    img.set([0x2e, 0x72, 0x73, 0x72, 0x63], sec); // .rsrc
    writeU32(img, sec + 8, rsrcLen);
    writeU32(img, sec + 12, rsrcRva);
    writeU32(img, sec + 16, rsrcLen);
    writeU32(img, sec + 20, rsrcRaw);

    // RT_VERSION (16) -> ID 1 -> LANG 0x0409 -> DataEntry
    writeU16(img, rsrcRaw + 14, 1);
    writeU32(img, rsrcRaw + 16, 16);
    writeU32(img, rsrcRaw + 20, 0x8000_0018);

    writeU16(img, rsrcRaw + 24 + 14, 1);
    writeU32(img, rsrcRaw + 40, 1);
    writeU32(img, rsrcRaw + 44, 0x8000_0030);

    writeU16(img, rsrcRaw + 48 + 14, 1);
    writeU32(img, rsrcRaw + 64, 0x0409);
    writeU32(img, rsrcRaw + 68, 0x48);

    writeU32(img, rsrcRaw + 72, rsrcRva + 0x60);
    writeU32(img, rsrcRaw + 76, vsVer.length);
    img.set(vsVer, rsrcRaw + 0x60);

    return img;
}

test("vael:win32/pe module surface and parseVersionInfo work on all OSes", async () => {
    const reg = Vael.getBuiltInModule("vael:win32/pe");
    assert.ok(reg !== undefined && Object.isFrozen(reg));
    assert.strictEquals(Object.isExtensible(pe), false);
    assert.equals(Object.keys(pe).sort(), [
        "canVerifySignature",
        "isAvailable",
        "parseVersionInfo",
        "readVersionInfo",
        "readVersionInfoSync",
        "verifySignature",
        "verifySignatureSync",
    ]);
    assert.strictEquals(pe.isAvailable(), WINDOWS);
    assert.strictEquals(pe.canVerifySignature(), WINDOWS);

    const bytes = buildMinimalPe({
        ProductVersion: "2.5.6.7-rc1",
        CompanyName: "VaelJS Org",
        FileDescription: "Vael CLI Binary",
        ProductName: "VaelJS",
        InternalName: "vjs.exe",
        OriginalFilename: "vjs.exe",
        LegalCopyright: "(c) VaelJS",
        Comments: "Portable parser test",
    });

    const info = pe.parseVersionInfo(bytes);
    assert.ok(info !== null);
    assert.strictEquals(Object.isFrozen(info), true);
    assert.strictEquals(Object.getPrototypeOf(info), null);
    assert.strictEquals(info.machine, 0x8664);
    assert.strictEquals(info.machineArch, "amd64");
    assert.strictEquals(info.subsystem, 3);
    assert.ok(info.fixed !== null);
    assert.strictEquals(info.fixed.fileVersion, "1.2.3.4");
    assert.strictEquals(info.fixed.productVersion, "2.5.6.7");
    assert.strictEquals(info.strings.ProductVersion, "2.5.6.7-rc1");
    assert.strictEquals(info.strings.CompanyName, "VaelJS Org");
    assert.strictEquals(info.strings.FileDescription, "Vael CLI Binary");
    assert.strictEquals(info.strings.ProductName, "VaelJS");
    assert.strictEquals(info.strings.InternalName, "vjs.exe");
    assert.strictEquals(info.strings.OriginalFilename, "vjs.exe");
    assert.strictEquals(info.strings.LegalCopyright, "(c) VaelJS");
    assert.strictEquals(info.strings.Comments, "Portable parser test");
    assert.strictEquals(info.stringTables.length, 1);
    assert.strictEquals(info.stringTables[0].languageCodepage, "040904B0");

    // Accepts ArrayBuffer view slices too
    const padded = new Uint8Array(bytes.length + 16);
    padded.set(bytes, 8);
    const sliced = padded.subarray(8, 8 + bytes.length);
    const slicedInfo = pe.parseVersionInfo(sliced);
    assert.strictEquals(slicedInfo.fixed?.fileVersion, "1.2.3.4");
    assert.strictEquals(slicedInfo.strings.CompanyName, "VaelJS Org");

    // Invalid PE bytes throw VAEL_WIN32_INVALID_ARGUMENT
    let badCode = "";
    try {
        pe.parseVersionInfo(new Uint8Array([1, 2, 3, 4]));
    } catch (err) {
        badCode = (err as { code?: string }).code ?? "";
    }
    assert.strictEquals(badCode, "VAEL_WIN32_INVALID_ARGUMENT");

    // Invalid argument throws TypeError
    assert.throws(() => {
        (pe.parseVersionInfo as unknown as (x: unknown) => unknown)("not-bytes");
    }, TypeError);

    if (!WINDOWS) {
        let code = "";
        try {
            await pe.verifySignature("nonexistent.exe");
        } catch (err) {
            code = (err as { code?: string }).code ?? "";
        }
        assert.strictEquals(code, "VAEL_UNSUPPORTED_PLATFORM");
    }
});
