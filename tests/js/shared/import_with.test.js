import test from "vael:test";
import assert from "vael:assert";
import data from "./fixtures/import_with/data.json" with { type: "json" };
import again from "./fixtures/import_with/data.json" with { type: "json" };
import { data as reexported } from "./fixtures/import_with/reexport.js";
import note from "./fixtures/import_with/note.txt" with { type: "text" };
import bytes from "./fixtures/import_with/bytes.bin" with { type: "bytes" };
import * as js from "./fixtures/import_with/mod.js";
import text from "./fixtures/import_with/mod.js" with { type: "text" };
import raw from "./fixtures/import_with/mod.js" with { type: "bytes" };

test("json, text, and bytes default exports are cached and distinct", async () => {
    const dynamic = await import("./fixtures/import_with/data.json", { with: { type: "json" } });
    const dynamicText = await import("./fixtures/import_with/note.txt", { with: { type: "text" } });
    const dynamicBytes = await import("./fixtures/import_with/bytes.bin", { with: { type: "bytes" } });

    assert.strictEquals(data, again);
    assert.strictEquals(data, dynamic.default);
    assert.strictEquals(data, reexported);
    assert.equals(Object.keys(dynamic), ["default"]);
    assert.strictEquals(Object.hasOwn(data, "__proto__"), true);
    assert.strictEquals(Object.getPrototypeOf(data), Object.prototype);
    assert.strictEquals(data.admin, undefined);
    assert.strictEquals(data.n, 1);
    data.n = 2;
    assert.strictEquals(again.n, 2);

    assert.strictEquals(note, "hello text\n");
    assert.strictEquals(note, dynamicText.default);
    assert.strictEquals(bytes instanceof Uint8Array, true);
    assert.strictEquals(bytes, dynamicBytes.default);
    assert.equals([...bytes], [0, 255, 128, 254, 1]);

    assert.strictEquals(js.value, 7);
    assert.strictEquals(text.includes("export const value = 7;"), true);
    assert.strictEquals(raw instanceof Uint8Array, true);
    assert.strictEquals(raw.length, text.length);
});

test("missing, mismatched, unknown, and builtin attributes fail closed", async () => {
    const cases = [
        ["./fixtures/import_with/data.json", undefined, "ERR_IMPORT_ATTRIBUTE_MISSING"],
        ["./fixtures/import_with/mod.js", { type: "json" }, "ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE"],
        ["./fixtures/import_with/bad.json", { type: "json" }, "SyntaxError"],
        ["./fixtures/import_with/data.json", { type: "css" }, "ERR_IMPORT_ATTRIBUTE_UNSUPPORTED"],
        ["./fixtures/import_with/data.json", { type: "wasm" }, "ERR_IMPORT_ATTRIBUTE_UNSUPPORTED"],
        ["./fixtures/import_with/data.json", { type: "json", extra: "1" }, "ERR_IMPORT_ATTRIBUTE_UNSUPPORTED"],
        ["vael:path", { type: "json" }, "ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE"],
        ["node:path", { type: "text" }, "ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE"],
        ["./fixtures/import_with/bytes.bin", { type: "text" }, "ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE"],
    ];
    for (const [specifier, withAttr, expected] of cases) {
        let failed = false;
        try {
            if (withAttr === undefined) {
                await import(specifier);
            } else {
                await import(specifier, { with: withAttr });
            }
        } catch (error) {
            failed = true;
            const message = String(error && (error.stack || error.message || error));
            assert.strictEquals(message.includes(expected), true, `${specifier} -> ${message}`);
        }
        assert.strictEquals(failed, true, `${specifier} did not fail`);
    }
});

test("hijacked JSON.parse and Uint8Array do not affect attribute modules", async () => {
    const OriginalUint8Array = globalThis.Uint8Array;
    const originalParse = JSON.parse;
    const originalCharCodeAt = String.prototype.charCodeAt;
    globalThis.JSON.parse = () => ({ hijacked: true });
    globalThis.Uint8Array = function () {
        throw new Error("hijacked");
    };
    String.prototype.charCodeAt = () => 0;
    try {
        const json = await import("./fixtures/import_with/hijack.json", { with: { type: "json" } });
        const bytes = await import("./fixtures/import_with/hijack.bin", { with: { type: "bytes" } });
        globalThis.JSON.parse = originalParse;
        globalThis.Uint8Array = OriginalUint8Array;
        String.prototype.charCodeAt = originalCharCodeAt;
        assert.strictEquals(json.default.hijacked, undefined);
        assert.strictEquals(json.default.n, 9);
        assert.strictEquals(json.default.ok, true);
        assert.strictEquals(Object.hasOwn(json.default, "__proto__"), true);
        assert.strictEquals(Object.getPrototypeOf(json.default), Object.prototype);
        assert.strictEquals(json.default.admin, undefined);
        assert.strictEquals(bytes.default instanceof OriginalUint8Array, true);
        assert.equals([...bytes.default], [0, 255, 128, 254, 1]);
    } finally {
        globalThis.JSON.parse = originalParse;
        globalThis.Uint8Array = OriginalUint8Array;
        String.prototype.charCodeAt = originalCharCodeAt;
    }
});
