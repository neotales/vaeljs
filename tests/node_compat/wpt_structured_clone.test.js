// Official WPT structured-clone battery runner for VaelJS (`globalThis.structuredClone`).
// Executes the pinned WPT battery and harness in `vendor/wpt/structured-clone/` via `vael:test`.

import test from "vael:test";
import assert from "vael:assert";
import { readTextFile } from "vael:fs";
import { dirname, join } from "vael:path";
import { fileURLToPath } from "node:url";

const HERE = dirname(fileURLToPath(import.meta.url));
const BATTERY_DIR = join(HERE, "vendor", "wpt", "structured-clone");

const REASON_BOXED =
    "VaelJS structuredClone rejects boxed Boolean/String/Number/BigInt wrapper objects with DataCloneError";
const REASON_REGEXP_LASTINDEX =
    "VaelJS structuredClone preserves RegExp.lastIndex where WPT requires the clone to reset it to 0";
const REASON_ERROR_FIELDS =
    "VaelJS structuredClone does not preserve own `message`/`cause` fields on Error objects";
const REASON_PLATFORM_OBJECTS =
    "VaelJS does not expose File/Response and Blob instances are rejected by structuredClone";
const REASON_ARRAY_PROPS =
    "VaelJS structuredClone drops non-index own properties from Array instances";
const REASON_PROTOTYPE =
    "VaelJS structuredClone rejects objects with a non-Object prototype instead of cloning own properties";
const REASON_RESIZABLE =
    "VaelJS structuredClone does not preserve ArrayBuffer maxByteLength for resizable buffers";
const REASON_OOB =
    "VaelJS structuredClone does not reject out-of-bounds TypedArray/DataView views with DataCloneError";
const REASON_LITE_SAB =
    "VaelJS Lite cannot allocate growable SharedArrayBuffer (SAB allocator hooks are V8-only)";

/** Descriptions whose failure is a documented boxed-primitive limitation. */
const BOXED_PRIMITIVES = new Set([
    "Boolean true",
    "Boolean false",
    "String empty string",
    "String lone high surrogate",
    "String lone low surrogate",
    "String NUL",
    "String astral character",
    "Number 0.2",
    "Number 0",
    "Number -0",
    "Number NaN",
    "Number Infinity",
    "Number -Infinity",
    "Number 9007199254740992",
    "Number -9007199254740992",
    "Number 9007199254740994",
    "Number -9007199254740994",
    "BigInt -9007199254740994n",
    "Array Boolean objects",
    "Object Boolean objects",
    "Array String objects",
    "Object String objects",
    "Array Number objects",
    "Object Number objects",
]);

/** Descriptions whose failure is a documented RegExp `lastIndex` limitation. */
const REGEXP_LAST_INDEX = new Set([
    "RegExp flags and lastIndex",
    "Array RegExp object, RegExp flags and lastIndex",
    "Object RegExp object, RegExp flags and lastIndex",
]);

/** Descriptions whose failure is a documented Error-field limitation. */
const ERROR_FIELDS = new Set([
    "Empty Error object",
    "Error object",
    "EvalError object",
    "RangeError object",
    "ReferenceError object",
    "SyntaxError object",
    "TypeError object",
    "URIError object",
]);

/** Descriptions that fail because File/Response are absent and Blob clone support is incomplete. */
const PLATFORM_OBJECTS = new Set([
    "Blob basic",
    "Blob unpaired high surrogate (invalid utf-8)",
    "Blob unpaired low surrogate (invalid utf-8)",
    "Blob paired surrogates (invalid utf-8)",
    "Blob empty",
    "Blob NUL",
    "Array Blob object, Blob basic",
    "Array Blob object, Blob unpaired high surrogate (invalid utf-8)",
    "Array Blob object, Blob unpaired low surrogate (invalid utf-8)",
    "Array Blob object, Blob paired surrogates (invalid utf-8)",
    "Array Blob object, Blob empty",
    "Array Blob object, Blob NUL",
    "Array Blob object, two Blobs",
    "Object Blob object, Blob basic",
    "Object Blob object, Blob unpaired high surrogate (invalid utf-8)",
    "Object Blob object, Blob unpaired low surrogate (invalid utf-8)",
    "Object Blob object, Blob paired surrogates (invalid utf-8)",
    "Object Blob object, Blob empty",
    "Object Blob object, Blob NUL",
    "File basic",
    "A subclass instance will deserialize as its closest serializable superclass",
    "Serializing a non-serializable platform object fails",
]);

/** Single-case structural clone limitations. */
const STRUCTURAL_LIMITATIONS = new Map([
    ["Array with non-index property", REASON_ARRAY_PROPS],
    ["Object with property on prototype", REASON_PROTOTYPE],
    ["An object whose interface is deleted from the global must still deserialize", REASON_PLATFORM_OBJECTS],
    ["Resizable ArrayBuffer", REASON_RESIZABLE],
    ["Serializing OOB TypedArray throws", REASON_OOB],
    ["Serializing OOB DataView throws", REASON_OOB],
]);

const DATA_CLONE_ERROR_MESSAGE = "structuredClone cannot clone this object";
const GROWABLE_SAB_ERROR_MESSAGE = "growable SharedArrayBuffer requires SAB allocator hooks";

/** Match VaelJS's near-universal structured-clone rejection. */
function isDataCloneError(error) {
    return error?.name === "DataCloneError" && String(error?.message ?? "") === DATA_CLONE_ERROR_MESSAGE;
}

/** Match a harness assertion failure with an exact message. */
function isAssertionError(error, message) {
    return error?.name === "Error" && String(error?.message ?? "") === message;
}

/** Match the documented missing-platform-constructor failure. */
function isReferenceError(error, name) {
    return error?.name === "ReferenceError" && String(error?.message ?? "") === `${name} is not defined`;
}

/** Match Lite's documented lack of growable SharedArrayBuffer allocation hooks. */
function isGrowableSabError(error) {
    return error?.name === "TypeError" && String(error?.message ?? "") === GROWABLE_SAB_ERROR_MESSAGE;
}

/**
 * Probe growable SharedArrayBuffer support without swallowing unrelated
 * failures. Only the pinned Lite allocator-hook error is treated as an engine
 * capability limitation; any other construction error is a test failure.
 */
function probeGrowableSharedArrayBuffer() {
    if (typeof SharedArrayBuffer !== "function") {
        return { supported: false, reason: "SharedArrayBuffer is not defined" };
    }
    try {
        const buffer = new SharedArrayBuffer(16, { maxByteLength: 32 });
        return { supported: buffer.growable === true, reason: null };
    } catch (error) {
        if (isGrowableSabError(error)) {
            return { supported: false, reason: String(error.message) };
        }
        throw new Error(
            `growable SharedArrayBuffer capability probe failed unexpectedly: ${error?.name}: ${error?.message}`,
        );
    }
}

/** Return the documented limitation reason for a description, if any. */
function limitationReason(description, growable) {
    const structural = STRUCTURAL_LIMITATIONS.get(description);
    if (structural !== undefined) return structural;
    if (BOXED_PRIMITIVES.has(description)) return REASON_BOXED;
    if (REGEXP_LAST_INDEX.has(description)) return REASON_REGEXP_LASTINDEX;
    if (ERROR_FIELDS.has(description)) return REASON_ERROR_FIELDS;
    if (PLATFORM_OBJECTS.has(description)) return REASON_PLATFORM_OBJECTS;
    if (description === "Growable SharedArrayBuffer" && !growable.supported) return REASON_LITE_SAB;
    return null;
}

/**
 * Return `true` only when `error` is the exact observable failure recorded for
 * this limitation bucket. Unrelated harness errors must remain failures.
 */
function matchesLimitation(description, reason, error) {
    if (reason === REASON_BOXED) return isDataCloneError(error);
    if (reason === REASON_REGEXP_LASTINDEX) {
        return isAssertionError(error, "assert_equals: 2 !== 0 lastIndex");
    }
    if (reason === REASON_ERROR_FIELDS) {
        if (description === "Empty Error object") {
            return isAssertionError(error, "assert_equals: true !== false Checking message existence");
        }
        return isAssertionError(error, 'assert_equals: undefined !== "my cause" Checking cause');
    }
    if (reason === REASON_PLATFORM_OBJECTS) {
        if (description === "An object whose interface is deleted from the global must still deserialize") {
            return isDataCloneError(error);
        }
        const missingConstructor = description === "Serializing a non-serializable platform object fails" ? "Response" : "File";
        return isReferenceError(error, missingConstructor);
    }
    if (reason === REASON_ARRAY_PROPS) {
        return error?.name === "Error" && /^assert_equals: undefined !== "bar"\s*$/.test(String(error?.message ?? ""));
    }
    if (reason === REASON_PROTOTYPE) return isDataCloneError(error);
    if (reason === REASON_RESIZABLE) {
        return isAssertionError(error, "assert_equals: 16 !== 1024 maxByteLength");
    }
    if (reason === REASON_OOB) {
        if (description === "Serializing OOB TypedArray throws") {
            return isAssertionError(error, "expected rejection with DataCloneError");
        }
        return isAssertionError(error, "expected DataCloneError, got TypeError");
    }
    if (reason === REASON_LITE_SAB) return isGrowableSabError(error);
    return false;
}

/** Build WPT testharness assertion globals that throw plain `Error`s on failure. */
function createAssertions() {
    const format = (value) => {
        try {
            return typeof value === "string" ? JSON.stringify(value) : String(value);
        } catch {
            return "<unprintable>";
        }
    };
    return {
        assert_equals: (actual, expected, message) => {
            if (!Object.is(actual, expected)) {
                throw new Error(`assert_equals: ${format(actual)} !== ${format(expected)} ${message ?? ""}`);
            }
        },
        assert_not_equals: (actual, expected, message) => {
            if (Object.is(actual, expected)) {
                throw new Error(`assert_not_equals: ${format(actual)} === ${format(expected)} ${message ?? ""}`);
            }
        },
        assert_true: (value, message) => {
            if (!value) throw new Error(`assert_true: ${message ?? format(value)}`);
        },
        assert_false: (value, message) => {
            if (value) throw new Error(`assert_false: ${message ?? format(value)}`);
        },
        assert_unreached: (message) => {
            throw new Error(`assert_unreached: ${message}`);
        },
        async promise_rejects_dom(_test, name, promise) {
            try {
                await promise;
            } catch (error) {
                if (error?.name !== name) throw new Error(`expected ${name}, got ${error?.name}`);
                return error;
            }
            throw new Error(`expected rejection with ${name}`);
        },
        async promise_rejects_exactly(_test, expected, promise) {
            try {
                await promise;
            } catch (error) {
                if (error !== expected) throw new Error("rejected with an unexpected value");
                return error;
            }
            throw new Error("expected a rejection");
        },
    };
}

/** `createBuffer` helper from WPT's testharness for the SharedArrayBuffer cases. */
function createBuffer(type, length, options) {
    const Constructor = globalThis[type];
    return new Constructor(length, options);
}

/**
 * Load the pinned battery and harness, returning the test cases the harness
 * registers for a document-less runner.
 *
 * @returns {Array<{ fn: (runner: object, test: object) => Promise<void>, description: string }>}
 */
function loadBatteryTests() {
    const assertions = createAssertions();
    const batterySource = readTextFile(join(BATTERY_DIR, "structured-clone-battery-of-tests.js"));
    const harnessSource = readTextFile(join(BATTERY_DIR, "structured-clone-battery-of-tests-harness.js"));

    const batteryFactory = new Function(
        "structuredCloneBatteryOfTests",
        "assert_equals",
        "assert_not_equals",
        "assert_true",
        "assert_false",
        "assert_unreached",
        "promise_rejects_dom",
        "promise_rejects_exactly",
        "createBuffer",
        "self",
        `${batterySource}\nreturn structuredCloneBatteryOfTests;`,
    );
    const battery = batteryFactory(
        [],
        assertions.assert_equals,
        assertions.assert_not_equals,
        assertions.assert_true,
        assertions.assert_false,
        assertions.assert_unreached,
        assertions.promise_rejects_dom,
        assertions.promise_rejects_exactly,
        createBuffer,
        globalThis,
    );

    const registered = [];
    const promiseTest = (fn, description) => registered.push({ fn, description });
    const runner = {
        structuredClone: async (value, transfer) => globalThis.structuredClone(value, transfer),
        hasDocument: false,
    };
    const harnessFactory = new Function(
        "structuredCloneBatteryOfTests",
        "promise_test",
        "runner",
        `${harnessSource}\nrunStructuredCloneBatteryOfTests(runner);`,
    );
    harnessFactory(battery, promiseTest, runner);
    return registered;
}

test("WPT structured-clone battery of tests", async () => {
    const cases = loadBatteryTests();
    const growable = probeGrowableSharedArrayBuffer();
    const runner = {
        structuredClone: async (value, transfer) => globalThis.structuredClone(value, transfer),
        hasDocument: false,
    };

    let passed = 0;
    let limited = 0;
    const failures = [];
    const stale = [];

    for (const { fn, description } of cases) {
        const reason = limitationReason(description, growable);

        let problem = null;
        try {
            await fn(runner, {});
        } catch (error) {
            problem = error;
        }

        if (problem === null) {
            if (reason !== null) stale.push(`${description} (${reason})`);
            else passed++;
        } else if (reason !== null && matchesLimitation(description, reason, problem)) {
            limited++;
        } else {
            failures.push(`${description}: ${problem?.name}: ${problem?.message}`);
        }
    }

    console.log(`WPT structured-clone: ${passed} passed, ${limited} known limitations`);
    assert.strictEquals(
        failures.length,
        0,
        `WPT structured-clone battery failed (${failures.length} unexpected):\n` + failures.slice(0, 20).join("\n"),
    );
    assert.strictEquals(
        stale.length,
        0,
        `WPT structured-clone limitations are stale (now passing):\n` + stale.slice(0, 20).join("\n"),
    );
    assert.strictEquals(passed + limited, cases.length, "every battery case must be classified");
    assert.ok(passed > 0, "expected structured-clone cases to execute");
});
