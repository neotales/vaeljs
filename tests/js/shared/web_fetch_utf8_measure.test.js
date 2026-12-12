import test from "vael:test";
import assert from "node:assert/strict";

function multipart(name, value) {
    const form = new FormData();
    form.append(name, value);
    return new Request("https://example.test/upload", { method: "POST", body: form });
}

test("multipart UTF-8 measurement agrees with the wire format across scan chunks", async () => {
    // Put the high surrogate at the end of the first 16 KiB scan chunk.
    const prefix = "a".repeat(16 * 1024 - 1);
    const mixed = prefix + "\ud83d\ude00\ud800x\udc00\u00e9\u0800";
    const expectedMixed = prefix + "😀�x�éࠀ";
    const escaped = '\0\r\n"'.repeat(100);
    const request = multipart(mixed + escaped, new File([new TextEncoder().encode(expectedMixed)], escaped + mixed));
    const wire = await request.text();
    const escapedWire = "%00%0D%0A%22".repeat(100);
    assert.ok(wire.includes(`name="${expectedMixed}${escapedWire}"; filename="${escapedWire}${expectedMixed}"\r\n`));
    assert.ok(wire.includes(`\r\n\r\n${expectedMixed}\r\n--`));
});

test("multipart escape measurement accepts the exact body cap and rejects cap + 1", async () => {
    const name = '\0\r\n"'.repeat(128);
    const overhead = (await multipart(name, new Blob()).arrayBuffer()).byteLength;
    const blob = new Blob([new Uint8Array(64 * 1024 * 1024 - overhead)]);
    assert.throws(() => multipart(name + "a", blob), RangeError);
    // Construction writes the measured number of bytes and checks the final offset.
    assert.ok(multipart(name, blob).headers.has("content-type"));
});

test("multipart UTF-8 measurement uses captured string and regexp intrinsics", async () => {
    const name = "\0".repeat(16 * 1024) + '\0\r\n"'.repeat(100);
    const plain = "a".repeat(16 * 1024);
    const mixed = "\ud800x\udc00😀".repeat(100);
    const expected = plain + "�x�😀".repeat(100);
    const { slice, charCodeAt, indexOf, repeat, search, startsWith } = String.prototype;
    const { exec, test: regExpTest } = RegExp.prototype;
    const symbolSearch = RegExp.prototype[Symbol.search];
    const poison = () => { throw new Error("uncaptured UTF-8 measurement intrinsic"); };
    let request;
    try {
        String.prototype.slice = String.prototype.charCodeAt = String.prototype.indexOf =
            String.prototype.repeat = String.prototype.search = String.prototype.startsWith =
            RegExp.prototype.test = RegExp.prototype[Symbol.search] = poison;
        RegExp.prototype.exec = function (input) {
            // Allow unrelated request/method/header validation, never body-sized inputs.
            if (typeof input === "string" && input.length >= 256) poison();
            return Reflect.apply(exec, this, [input]);
        };
        request = multipart(name, plain + mixed);
    } finally {
        String.prototype.slice = slice;
        String.prototype.charCodeAt = charCodeAt;
        String.prototype.indexOf = indexOf;
        String.prototype.repeat = repeat;
        String.prototype.search = search;
        String.prototype.startsWith = startsWith;
        RegExp.prototype.exec = exec;
        RegExp.prototype.test = regExpTest;
        RegExp.prototype[Symbol.search] = symbolSearch;
    }
    const wire = await request.text();
    assert.ok(wire.includes(`name="${"%00".repeat(16 * 1024)}${"%00%0D%0A%22".repeat(100)}"`));
    assert.ok(wire.includes(`\r\n\r\n${expected}\r\n--`));
});
