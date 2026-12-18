// Regression test for CVE-2026-143945 (V8 `JSON.parse()` use-after-free on
// deeply nested malformed documents, fixed upstream by `c00d450dc609`).
// Assessment: atlas/projects/vaeljs/reports/cve-2026-143945-json-parse-assessment.md
// — `vjs` (V8 15.8.62.23 via `v8 158.1.0`) already carries the fix and
// `vjs-lite` (QuickJS-NG) never had the vulnerable continuation-stack shape.
// These cases pin that verdict on BOTH engines: deeply nested malformed
// input must fail with an ordinary caught error (SyntaxError on V8,
// RangeError on QuickJS-NG) and leave the heap/engine state intact — the
// reporter's corruption symptom (`"a\nb".split("\n")` returning `false 3`
// after a caught parse error) must never recur.
import { test } from "vael:test";
import assert from "vael:assert";

// After any caught deep-parse failure the engine must behave exactly as if
// nothing happened: string/array intrinsics intact, fresh parses correct.
function assertEngineHealthy(context) {
    const parts = "a\nb\nc".split("\n");
    assert.strictEquals(Array.isArray(parts), true, `${context}: split must return an array`);
    assert.strictEquals(parts.length, 3, `${context}: split length must be 3`);
    assert.strictEquals(parts[0], "a", `${context}: split[0]`);
    assert.strictEquals(parts[2], "c", `${context}: split[2]`);
    const parsed = JSON.parse('{"ok":true,"items":[1,2,3]}');
    assert.strictEquals(parsed.ok, true, `${context}: fresh parse ok flag`);
    assert.strictEquals(parsed.items.length, 3, `${context}: fresh parse items length`);
    assert.strictEquals(parsed.items[1], 2, `${context}: fresh parse items[1]`);
    assert.strictEquals(JSON.stringify({ n: 7 }), '{"n":7}', `${context}: stringify intact`);
    assert.strictEquals("x\ny".split("\n").length, 2, `${context}: newline split intact`);
}

// Parse must throw an ordinary Error (never crash, never succeed silently).
function assertParseThrows(text, label, reviver) {
    let threw = false;
    let caught;
    try {
        if (reviver === undefined) {
            JSON.parse(text);
        } else {
            JSON.parse(text, reviver);
        }
    } catch (error) {
        threw = true;
        caught = error;
    }
    assert.ok(threw, `${label}: deeply nested malformed JSON must throw`);
    assert.ok(caught instanceof Error, `${label}: thrown value must be an Error`);
    return caught;
}

function nestedArrayText(depth) {
    return "[".repeat(depth) + "1" + "]".repeat(depth);
}

function nestedObjectText(depth) {
    return '{"a":'.repeat(depth) + "1" + "}".repeat(depth);
}

// Walk a nested single-element structure iteratively (no test-side recursion).
function innermostArrayValue(value) {
    let current = value;
    while (Array.isArray(current)) {
        assert.strictEquals(current.length, 1, "each nesting level holds one element");
        current = current[0];
    }
    return current;
}

function innermostObjectValue(value) {
    let current = value;
    while (current !== null && typeof current === "object") {
        current = current.a;
    }
    return current;
}

test("valid deeply nested JSON parses correctly to a safe depth on both engines", async () => {
    const arrayDepth = 256;
    const parsedArray = JSON.parse(nestedArrayText(arrayDepth));
    assert.strictEquals(innermostArrayValue(parsedArray), 1, "nested array innermost value");

    const objectDepth = 128;
    const parsedObject = JSON.parse(nestedObjectText(objectDepth));
    assert.strictEquals(innermostObjectValue(parsedObject), 1, "nested object innermost value");

    // Mixed nesting with string keys round-trips through stringify.
    const mixed = JSON.parse('{"a":[{"b":[1,{"c":"x"}]},null,true,2.5]}');
    assert.strictEquals(mixed.a[0].b[1].c, "x", "mixed nesting string key");
    assert.strictEquals(mixed.a[3], 2.5, "mixed nesting number");
    assert.strictEquals(
        JSON.stringify(JSON.parse(JSON.stringify(mixed))),
        JSON.stringify(mixed),
        "nested value survives a stringify/parse round-trip",
    );

    // A callable reviver sees every key of a valid nested document.
    const seenKeys = [];
    JSON.parse('{"outer":{"inner":[1,2]}}', (key, value) => {
        seenKeys.push(key);
        return value;
    });
    assert.ok(seenKeys.includes("outer"), "reviver visits outer key");
    assert.ok(seenKeys.includes("inner"), "reviver visits inner key");
    assert.ok(seenKeys.includes(""), "reviver visits the root key");

    assertEngineHealthy("after valid deep parses");
});

test("CVE-2026-143945 malformed deep nesting throws cleanly and leaves engine state intact", async () => {
    // The reporter's trigger plus the sibling shapes from the assessment.
    const cases = [
        ["reporter trigger", "[1,\n".repeat(10000) + "1]"],
        ["unclosed arrays", "[".repeat(20000)],
        ["unclosed arrays with junk", "[".repeat(20000) + "x]"],
        ["unclosed objects", '{"a":'.repeat(10000)],
        ["unclosed objects with junk", '{"a":'.repeat(10000) + "?}"],
    ];
    for (const [label, text] of cases) {
        assertParseThrows(text, label);
        assertEngineHealthy(`after ${label} (plain)`);
        // The reviver path also reaches the iterative parser on V8 and the
        // stack-checked recursive parser on QuickJS-NG; it must fail just
        // as cleanly.
        assertParseThrows(text, `${label} with reviver`, (key, value) => value);
        assertEngineHealthy(`after ${label} (reviver)`);
    }

    // Exact corruption symptom from the CVE report: after catching the
    // reporter's trigger, `t.split("\n")` returned `false` with length 3
    // on the vulnerable build instead of an array of 10001 newlines parts.
    const trigger = "[1,\n".repeat(10000) + "1]";
    assertParseThrows(trigger, "reporter trigger (split integrity)");
    const parts = trigger.split("\n");
    assert.strictEquals(Array.isArray(parts), true, "split after caught error returns an array");
    assert.strictEquals(parts.length, 10001, "split after caught error keeps every line");
    assertEngineHealthy("after reporter trigger split check");
});

test("repeated deep-parse error cycles under allocation pressure do not corrupt state", async () => {
    const malformed = "[1,\n".repeat(5000) + "1]";
    for (let cycle = 0; cycle < 25; cycle += 1) {
        assertParseThrows(malformed, `cycle ${cycle}`);
        // Allocation/GC pressure between failures: round-trip a largish
        // structure so a dangling-handle UAF would surface as corruption.
        const payload = { cycle, items: [] };
        for (let i = 0; i < 200; i += 1) {
            payload.items.push({ i, s: "x".repeat(64), nested: { ok: i % 2 === 0 } });
        }
        const roundTripped = JSON.parse(JSON.stringify(payload));
        assert.strictEquals(roundTripped.cycle, cycle, `cycle ${cycle}: payload survives`);
        assert.strictEquals(roundTripped.items.length, 200, `cycle ${cycle}: items intact`);
        assert.strictEquals(roundTripped.items[199].nested.ok, false, `cycle ${cycle}: deep value intact`);
        assertEngineHealthy(`cycle ${cycle}`);
    }

    // Valid deep parsing still works after all the failed cycles.
    const parsed = JSON.parse(nestedArrayText(128));
    assert.strictEquals(innermostArrayValue(parsed), 1, "valid deep parse works after error cycles");
});
