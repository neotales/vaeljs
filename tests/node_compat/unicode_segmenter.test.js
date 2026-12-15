// Unicode 16.0.0 UAX #29 segmentation conformance for `Intl.Segmenter`.
//
// Sentence vectors must match exactly. V8's ICU tailors a small, explicitly
// enumerated set of MidLetter (colon) word cases and (since V8 158 / Unicode
// 17.0+) U+2701 Extended_Pictographic removal in grapheme/word; any other
// mismatch, a missing recorded case, or a recorded case that starts passing
// fails the suite.

import test from "vael:test";
import assert from "vael:assert";
import { readTextFileSync } from "vael:fs";
import { dirname, join } from "vael:path";
import { fileURLToPath } from "node:url";

const BASE = join(dirname(fileURLToPath(import.meta.url)), "vendor", "unicode");

/** Exact number of vectors in each pinned Unicode 16.0.0 file. */
const EXPECTED_VECTOR_COUNTS = new Map([
    ["GraphemeBreakTest.txt", 1093],
    ["WordBreakTest.txt", 1826],
    ["SentenceBreakTest.txt", 512],
]);

const REASON_WORD_COLON =
    "V8 ICU word tailoring treats U+003A COLON as a boundary instead of applying UAX #29 WB6/WB7 MidLetter rules";
const REASON_V8_UNICODE17 =
    "V8 158 ICU ships Unicode 17.0+ where U+2701 is no longer Extended_Pictographic vs pinned Unicode 16.0.0 vectors";
const REASON_LITE_UNICODE18 =
    "QuickJS Intl.Segmenter uses unicode-segmentation 1.14.0 (UNICODE_VERSION = (18, 0, 0); observed U+2701 and Indic virama divergences vs pinned Unicode 16.0.0 vectors)";

const IS_LITE = typeof Vael === "object" && Vael !== null && Vael.engine === "vael-lite";

/**
 * Exact V8 ICU word-tailoring divergences, keyed by the vector index in the
 * pinned `WordBreakTest.txt`. Each entry records the expected UAX #29
 * boundaries and the observed ICU boundaries so a different failure for the
 * same case is not silently accepted.
 */
const KNOWN_V8_WORD_TAILORING = new Map([
    [1228, { text: "a:A", expected: [0, 3], actual: [0, 1, 2, 3], reason: REASON_WORD_COLON }],
    [1229, { text: "a:\u0308A", expected: [0, 4], actual: [0, 1, 3, 4], reason: REASON_WORD_COLON }],
    [1242, { text: "a:\u05D0", expected: [0, 3], actual: [0, 1, 2, 3], reason: REASON_WORD_COLON }],
    [1243, { text: "a:\u0308\u05D0", expected: [0, 4], actual: [0, 1, 3, 4], reason: REASON_WORD_COLON }],
    [1258, { text: "a:a\u2060", expected: [0, 4], actual: [0, 1, 2, 4], reason: REASON_WORD_COLON }],
    [1259, { text: "a:\u0308a\u2060", expected: [0, 5], actual: [0, 1, 3, 5], reason: REASON_WORD_COLON }],
    [1260, { text: "a:a:", expected: [0, 3, 4], actual: [0, 1, 2, 3, 4], reason: REASON_WORD_COLON }],
    [1261, { text: "a:\u0308a:", expected: [0, 4, 5], actual: [0, 1, 3, 4, 5], reason: REASON_WORD_COLON }],
    [1262, { text: "a:a'", expected: [0, 3, 4], actual: [0, 1, 2, 3, 4], reason: REASON_WORD_COLON }],
    [1263, { text: "a:\u0308a'", expected: [0, 4, 5], actual: [0, 1, 3, 4, 5], reason: REASON_WORD_COLON }],
    [1264, { text: "a:a'\u2060", expected: [0, 3, 5], actual: [0, 1, 2, 3, 5], reason: REASON_WORD_COLON }],
    [1265, { text: "a:\u0308a'\u2060", expected: [0, 4, 6], actual: [0, 1, 3, 4, 6], reason: REASON_WORD_COLON }],
    [1266, { text: "a:a,", expected: [0, 3, 4], actual: [0, 1, 2, 3, 4], reason: REASON_WORD_COLON }],
    [1267, { text: "a:\u0308a,", expected: [0, 4, 5], actual: [0, 1, 3, 4, 5], reason: REASON_WORD_COLON }],
    [1690, { text: "A:A", expected: [0, 3], actual: [0, 1, 2, 3], reason: REASON_WORD_COLON }],
    [1708, { text: "\u2701\u200D\u2701", expected: [0, 3], actual: [0, 2, 3], reason: REASON_V8_UNICODE17 }],
    [1709, { text: "a\u200D\u2701", expected: [0, 3], actual: [0, 2, 3], reason: REASON_V8_UNICODE17 }],
]);

/**
 * Exact V8 ICU grapheme divergences vs pinned Unicode 16.0.0 `GraphemeBreakTest.txt` vectors.
 */
const KNOWN_V8_GRAPHEME_DIVERGENCES = new Map([
    [1080, { text: "\u2701\u200D\u2701", expected: [0, 3], actual: [0, 2, 3], reason: REASON_V8_UNICODE17 }],
]);

/**
 * Exact `unicode-segmentation 1.14.0` (`UNICODE_VERSION = (18, 0, 0)`) grapheme divergences
 * on `vjs-lite` against the pinned Unicode 16.0.0 `GraphemeBreakTest.txt` vectors.
 */
const KNOWN_LITE_GRAPHEME_DIVERGENCES = new Map([
    [952, { text: "\u094D\u0915", expected: [0, 1, 2], actual: [0, 2], reason: REASON_LITE_UNICODE18 }],
    [953, { text: "\u094D\u0308\u0915", expected: [0, 2, 3], actual: [0, 3], reason: REASON_LITE_UNICODE18 }],
    [1080, { text: "\u2701\u200D\u2701", expected: [0, 3], actual: [0, 2, 3], reason: REASON_LITE_UNICODE18 }],
    [1090, { text: "a\u094D\u0924", expected: [0, 2, 3], actual: [0, 3], reason: REASON_LITE_UNICODE18 }],
    [1091, { text: "?\u094D\u0924", expected: [0, 2, 3], actual: [0, 3], reason: REASON_LITE_UNICODE18 }],
]);

/**
 * Exact `unicode-segmentation 1.14.0` (`UNICODE_VERSION = (18, 0, 0)`) word divergences
 * on `vjs-lite` against the pinned Unicode 16.0.0 `WordBreakTest.txt` vectors.
 */
const KNOWN_LITE_WORD_DIVERGENCES = new Map([
    [1708, { text: "\u2701\u200D\u2701", expected: [0, 3], actual: [0, 2, 3], reason: REASON_LITE_UNICODE18 }],
    [1709, { text: "a\u200D\u2701", expected: [0, 3], actual: [0, 2, 3], reason: REASON_LITE_UNICODE18 }],
]);

const KNOWN_GRAPHEME_TAILORING = IS_LITE ? KNOWN_LITE_GRAPHEME_DIVERGENCES : KNOWN_V8_GRAPHEME_DIVERGENCES;
const KNOWN_WORD_TAILORING = IS_LITE ? KNOWN_LITE_WORD_DIVERGENCES : KNOWN_V8_WORD_TAILORING;
/** No sentence-tailoring divergences are observed on either V8 ICU or QuickJS. */
const KNOWN_SENTENCE_TAILORING = new Map();

/**
 * Parse one pinned Unicode break-test file into `{ text, boundaries }` records.
 *
 * @param {string} file File name under `vendor/unicode/`.
 * @returns {Array<{ text: string, boundaries: number[] }>}
 */
function readVectors(file) {
    return readTextFileSync(join(BASE, file))
        .split(/\r?\n/)
        .flatMap((line) => {
            const content = line.split("#", 1)[0].trim();
            if (!content) return [];
            const points = content.split(/\s+/);
            let expected = 0;
            let text = "";
            const boundaries = [];
            for (const token of points) {
                if (token === "÷") boundaries.push(expected);
                else if (token !== "×") {
                    const codePoint = Number.parseInt(token, 16);
                    text += String.fromCodePoint(codePoint);
                    expected += codePoint > 0xffff ? 2 : 1;
                }
            }
            return [{ text, boundaries: [...new Set(boundaries)] }];
        });
}

test("Unicode 16.0.0 UAX #29 segmentation vectors", () => {
    for (const [file, granularity] of [
        ["GraphemeBreakTest.txt", "grapheme"],
        ["WordBreakTest.txt", "word"],
        ["SentenceBreakTest.txt", "sentence"],
    ]) {
        const vectors = readVectors(file);
        assert.strictEquals(
            vectors.length,
            EXPECTED_VECTOR_COUNTS.get(file),
            `${file}: parsed ${vectors.length} vectors, expected ${EXPECTED_VECTOR_COUNTS.get(file)}`,
        );

        const knownTailoring = granularity === "grapheme"
            ? KNOWN_GRAPHEME_TAILORING
            : granularity === "word"
            ? KNOWN_WORD_TAILORING
            : KNOWN_SENTENCE_TAILORING;
        const segmenter = new Intl.Segmenter("und", { granularity });

        let passed = 0;
        let known = 0;
        const failures = [];
        const stale = [];
        const seenKnown = new Set();

        vectors.forEach((vector, index) => {
            const actual = [...segmenter.segment(vector.text)].map((part) => part.index);
            actual.push(vector.text.length);
            const expected = vector.boundaries;
            const knownCase = knownTailoring.get(index);

            if (knownCase !== undefined) {
                seenKnown.add(index);
                if (vector.text !== knownCase.text || JSON.stringify(expected) !== JSON.stringify(knownCase.expected)) {
                    failures.push(
                        `#${index}: recorded tailoring case changed (text=${JSON.stringify(vector.text)}, expected=${JSON.stringify(expected)})`,
                    );
                    return;
                }
            }

            if (JSON.stringify(actual) === JSON.stringify(expected)) {
                if (knownCase !== undefined) {
                    stale.push(`#${index} ${JSON.stringify(vector.text)} (${knownCase.reason})`);
                } else {
                    passed++;
                }
                return;
            }

            if (knownCase !== undefined && JSON.stringify(actual) === JSON.stringify(knownCase.actual)) {
                known++;
                return;
            }

            failures.push(
                `#${index} ${JSON.stringify(vector.text)}: expected=${JSON.stringify(expected)} actual=${JSON.stringify(actual)}`,
            );
        });

        for (const index of knownTailoring.keys()) {
            if (!seenKnown.has(index)) {
                const knownCase = knownTailoring.get(index);
                failures.push(`#${index}: recorded tailoring case missing (${JSON.stringify(knownCase.text)})`);
            }
        }

        console.log(`${granularity}: ${passed} passed, ${known} known ICU tailorings, ${failures.length} failed`);

        if (stale.length > 0) {
            throw new Error(
                `Unicode ${granularity} known tailorings are stale (now passing, remove them):\n` +
                    stale.slice(0, 20).join("\n"),
            );
        }
        if (failures.length > 0) {
            throw new Error(
                `Unicode ${granularity} diverged from the pinned vectors (${failures.length} unexpected):\n` +
                    failures.slice(0, 20).join("\n"),
            );
        }
    }
});
