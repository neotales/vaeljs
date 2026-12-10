// Unicode 16.0.0 UAX #29 segmentation conformance for `Intl.Segmenter`.
//
// Grapheme and sentence vectors must match exactly. V8's ICU word iterator
// tailors a small, explicitly enumerated set of MidLetter (colon) cases; any
// other mismatch, a missing recorded case, or a recorded case that starts
// passing fails the suite.

import test from "vael:test";
import assert from "vael:assert";
import { readTextFile } from "vael:fs";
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

/**
 * Exact V8 ICU word-tailoring divergences, keyed by the vector index in the
 * pinned `WordBreakTest.txt`. Each entry records the expected UAX #29
 * boundaries and the observed ICU boundaries so a different failure for the
 * same case is not silently accepted.
 */
const KNOWN_WORD_TAILORING = new Map([
    [1228, { text: "a:A", expected: [0, 3], actual: [0, 1, 2, 3] }],
    [1229, { text: "a:\u0308A", expected: [0, 4], actual: [0, 1, 3, 4] }],
    [1242, { text: "a:\u05D0", expected: [0, 3], actual: [0, 1, 2, 3] }],
    [1243, { text: "a:\u0308\u05D0", expected: [0, 4], actual: [0, 1, 3, 4] }],
    [1258, { text: "a:a\u2060", expected: [0, 4], actual: [0, 1, 2, 4] }],
    [1259, { text: "a:\u0308a\u2060", expected: [0, 5], actual: [0, 1, 3, 5] }],
    [1260, { text: "a:a:", expected: [0, 3, 4], actual: [0, 1, 2, 3, 4] }],
    [1261, { text: "a:\u0308a:", expected: [0, 4, 5], actual: [0, 1, 3, 4, 5] }],
    [1262, { text: "a:a'", expected: [0, 3, 4], actual: [0, 1, 2, 3, 4] }],
    [1263, { text: "a:\u0308a'", expected: [0, 4, 5], actual: [0, 1, 3, 4, 5] }],
    [1264, { text: "a:a'\u2060", expected: [0, 3, 5], actual: [0, 1, 2, 3, 5] }],
    [1265, { text: "a:\u0308a'\u2060", expected: [0, 4, 6], actual: [0, 1, 3, 4, 6] }],
    [1266, { text: "a:a,", expected: [0, 3, 4], actual: [0, 1, 2, 3, 4] }],
    [1267, { text: "a:\u0308a,", expected: [0, 4, 5], actual: [0, 1, 3, 4, 5] }],
    [1690, { text: "A:A", expected: [0, 3], actual: [0, 1, 2, 3] }],
]);

/** No sentence-tailoring divergences are observed on the pinned V8 ICU. */
const KNOWN_SENTENCE_TAILORING = new Map();

/**
 * Parse one pinned Unicode break-test file into `{ text, boundaries }` records.
 *
 * @param {string} file File name under `vendor/unicode/`.
 * @returns {Array<{ text: string, boundaries: number[] }>}
 */
function readVectors(file) {
    return readTextFile(join(BASE, file))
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

        const knownTailoring = granularity === "word" ? KNOWN_WORD_TAILORING : KNOWN_SENTENCE_TAILORING;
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
                    stale.push(`#${index} ${JSON.stringify(vector.text)} (${REASON_WORD_COLON})`);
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
