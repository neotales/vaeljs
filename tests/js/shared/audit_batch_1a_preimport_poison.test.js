import test from "vael:test";
import assert from "vael:assert";

test("lazy vael:path, vael:ansi, vael:slices, and vael:fmt ignore pre-import prototype poisoning", async () => {
    const originals = [];
    function poisonGetter(target, key) {
        originals[originals.length] = [
            target,
            key,
            Object.getOwnPropertyDescriptor(target, key),
        ];
        Object.defineProperty(target, key, {
            configurable: true,
            get() {
                throw new Error("poisoned " + key);
            },
        });
    }

    let pathMod, ansiMod, slicesMod, fmtMod;
    let results;
    let failure;
    poisonGetter(String.prototype, "charCodeAt");
    poisonGetter(String.prototype, "slice");
    poisonGetter(String.prototype, "indexOf");
    poisonGetter(String.prototype, "toLowerCase");
    poisonGetter(String.prototype, "includes");
    poisonGetter(Array.prototype, "push");
    poisonGetter(Array.prototype, "pop");
    poisonGetter(Array.prototype, "join");
    poisonGetter(Array.prototype, "slice");
    poisonGetter(Array.prototype, "sort");
    poisonGetter(Object, "freeze");
    poisonGetter(Object, "keys");
    poisonGetter(Reflect, "ownKeys");
    poisonGetter(Number, "isInteger");
    poisonGetter(Number, "isNaN");
    poisonGetter(Number, "parseInt");
    poisonGetter(Math, "floor");
    try {
        pathMod = await import("vael:path");
        ansiMod = await import("vael:ansi");
        slicesMod = await import("vael:slices");
        fmtMod = await import("vael:fmt");
        const copy = slicesMod.slice([1, 2, 3], 1, 3).copy();
        results = {
            path: pathMod.posix.normalize("/a//b/../c"),
            ansi: ansiMod.bold("x"),
            stripped: ansiMod.stripAnsi("\x1b[31mx\x1b[0m"),
            copy,
            formatted: fmtMod.sprintf("%s %d", "x", 7),
            inspected: fmtMod.inspect({ a: 1 }, { colors: false }),
            strippedFmt: fmtMod.stripAnsiCode("\x1b[31mx\x1b[0m"),
        };
    } catch (error) {
        failure = error;
    } finally {
        for (let i = originals.length - 1; i >= 0; i--) {
            const [target, key, descriptor] = originals[i];
            if (descriptor) Object.defineProperty(target, key, descriptor);
            else delete target[key];
        }
    }

    assert.strictEquals(failure, undefined, failure && (failure.stack || failure.message));
    assert.strictEquals(results.path, "/a/c");
    assert.strictEquals(results.ansi, "\x1b[1mx\x1b[22m");
    assert.strictEquals(results.stripped, "x");
    assert.strictEquals(results.copy.join(","), "2,3");
    assert.strictEquals(results.formatted, "x 7");
    assert.strictEquals(results.inspected, "{ a: 1 }");
    assert.strictEquals(results.strippedFmt, "x");
});
