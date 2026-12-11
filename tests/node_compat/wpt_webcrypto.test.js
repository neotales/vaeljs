// Official WPT WebCryptoAPI vector runner for VaelJS (`globalThis.crypto.subtle`).
// Executes the pinned WPT vector files in `vendor/wpt/webcrypto/` via `vael:test`.

import test from "vael:test";
import assert from "vael:assert";
import { readTextFileSync } from "vael:fs";
import { dirname, join } from "vael:path";
import { fileURLToPath } from "node:url";

const HERE = dirname(fileURLToPath(import.meta.url));
const WEB_CRYPTO_DIR = join(HERE, "vendor", "wpt", "webcrypto");
const subtle = globalThis.crypto.subtle;

const POLICY_SHA1 =
    "Intentional VaelJS policy: sha2-only crypto rejects SHA-1 digests and SHA-1-based KDF/MAC";

/** Read a vendored WPT script relative to the WebCryptoAPI vector directory. */
function readScript(relativePath) {
    return readTextFileSync(join(WEB_CRYPTO_DIR, relativePath));
}

/** Compare two `BufferSource` values byte-for-byte. */
function equalBytes(left, right) {
    const a = new Uint8Array(left);
    const b = new Uint8Array(right);
    if (a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) {
        if (a[i] !== b[i]) return false;
    }
    return true;
}

/** Render a value's bytes as lowercase hex for failure messages. */
function toHex(value) {
    let out = "";
    for (const byte of new Uint8Array(value)) out += byte.toString(16).padStart(2, "0");
    return out;
}

/** Return `true` when `actual` begins with every byte of `expected`. */
function startsWithBytes(actual, expected) {
    const left = new Uint8Array(actual);
    const right = new Uint8Array(expected);
    if (left.length < right.length) return false;
    for (let i = 0; i < right.length; i++) {
        if (left[i] !== right[i]) return false;
    }
    return true;
}

/** Match VaelJS's plain `Error` rejection with an exact recorded message. */
function isPlainErrorWithMessage(error, message) {
    return error?.name === "Error" && String(error?.message ?? "") === message;
}

/** Match only a rejection that names the unsupported AES-GCM tag length policy. */
function isPolicyTagLengthRejection(error) {
    if (error?.name !== "Error" && error?.name !== "OperationError") return false;
    return /tag\s*length|tagLength|authentication tag/i.test(String(error?.message ?? ""));
}

/**
 * Return `true` for the documented truncated-tag output: VaelJS emits a full
 * 128-bit tag, so the expected truncated result is a strict prefix and the
 * output is longer by exactly the omitted tag bytes.
 */
function isTruncatedTagOutput(vector, ciphertext) {
    const tagLength = vector.algorithm.tagLength;
    if (!Number.isInteger(tagLength) || tagLength <= 0 || tagLength >= 128 || tagLength % 8 !== 0) {
        return false;
    }
    const expected = new Uint8Array(vector.result);
    const omittedBytes = (128 - tagLength) / 8;
    return ciphertext.byteLength === expected.byteLength + omittedBytes && startsWithBytes(ciphertext, expected);
}

/**
 * Return `true` for the documented illegal-tag-length behaviour: VaelJS does
 * not validate `tagLength`, so an illegal value resolves to ciphertext plus a
 * full 128-bit tag instead of rejecting with `OperationError`.
 */
function isFullTagOutputForUnvalidatedTagLength(vector, output) {
    const ciphertextOnly = new Uint8Array(vector.result);
    return output.byteLength === ciphertextOnly.byteLength + 16 && startsWithBytes(output, ciphertextOnly);
}

/**
 * Evaluate one or more WPT plain-script files and return the requested binding.
 *
 * WPT vector files are classic scripts that declare functions/objects in the
 * file scope, so they are evaluated inside a single `Function` body. Stubs are
 * injected for WPT harness globals that the vector file references at load time.
 *
 * @param {string[]} scriptPaths Vendored files to concatenate, in WPT load order.
 * @param {string} returnExpression Expression evaluated against the resulting scope.
 * @param {string[]} [parameterNames] Extra harness globals to bind as no-op stubs.
 * @returns {unknown} Value of `returnExpression`.
 */
function evaluateVectors(scriptPaths, returnExpression, parameterNames = []) {
    const source = scriptPaths.map(readScript).join("\n");
    const factory = new Function(...parameterNames, `${source}\nreturn (${returnExpression});`);
    return factory(...parameterNames.map(() => () => {}));
}

/** Fail with the first few diagnostics instead of a wall of text. */
function reportFailures(kind, failures) {
    if (failures.length === 0) return;
    throw new Error(
        `WPT ${kind} diverged from the pinned vectors (${failures.length} unexpected):\n` +
            failures.slice(0, 20).join("\n"),
    );
}

const DIGEST_ALGORITHMS = ["sha-256", "sha-384", "sha-512"];

/**
 * AES-GCM `tagLength < 128` vectors that currently emit a full 128-bit tag
 * (or a policy rejection) instead of the expected truncated tag. Every entry
 * must still diverge: emitting the spec-correct truncated tag marks it stale
 * and fails the suite.
 */
const GCM_SHORT_TAG_DIVERGENCES = new Set([
    "AES-GCM 128-bit key, 32-bit tag, 96-bit iv",
    "AES-GCM 128-bit key, no additional data, 32-bit tag, 96-bit iv",
    "AES-GCM 128-bit key, 64-bit tag, 96-bit iv",
    "AES-GCM 128-bit key, no additional data, 64-bit tag, 96-bit iv",
    "AES-GCM 128-bit key, 96-bit tag, 96-bit iv",
    "AES-GCM 128-bit key, no additional data, 96-bit tag, 96-bit iv",
    "AES-GCM 128-bit key, 104-bit tag, 96-bit iv",
    "AES-GCM 128-bit key, no additional data, 104-bit tag, 96-bit iv",
    "AES-GCM 128-bit key, 112-bit tag, 96-bit iv",
    "AES-GCM 128-bit key, no additional data, 112-bit tag, 96-bit iv",
    "AES-GCM 128-bit key, 120-bit tag, 96-bit iv",
    "AES-GCM 128-bit key, no additional data, 120-bit tag, 96-bit iv",
    "AES-GCM 192-bit key, 32-bit tag, 96-bit iv",
    "AES-GCM 192-bit key, no additional data, 32-bit tag, 96-bit iv",
    "AES-GCM 192-bit key, 64-bit tag, 96-bit iv",
    "AES-GCM 192-bit key, no additional data, 64-bit tag, 96-bit iv",
    "AES-GCM 192-bit key, 96-bit tag, 96-bit iv",
    "AES-GCM 192-bit key, no additional data, 96-bit tag, 96-bit iv",
    "AES-GCM 192-bit key, 104-bit tag, 96-bit iv",
    "AES-GCM 192-bit key, no additional data, 104-bit tag, 96-bit iv",
    "AES-GCM 192-bit key, 112-bit tag, 96-bit iv",
    "AES-GCM 192-bit key, no additional data, 112-bit tag, 96-bit iv",
    "AES-GCM 192-bit key, 120-bit tag, 96-bit iv",
    "AES-GCM 192-bit key, no additional data, 120-bit tag, 96-bit iv",
    "AES-GCM 256-bit key, 32-bit tag, 96-bit iv",
    "AES-GCM 256-bit key, no additional data, 32-bit tag, 96-bit iv",
    "AES-GCM 256-bit key, 64-bit tag, 96-bit iv",
    "AES-GCM 256-bit key, no additional data, 64-bit tag, 96-bit iv",
    "AES-GCM 256-bit key, 96-bit tag, 96-bit iv",
    "AES-GCM 256-bit key, no additional data, 96-bit tag, 96-bit iv",
    "AES-GCM 256-bit key, 104-bit tag, 96-bit iv",
    "AES-GCM 256-bit key, no additional data, 104-bit tag, 96-bit iv",
    "AES-GCM 256-bit key, 112-bit tag, 96-bit iv",
    "AES-GCM 256-bit key, no additional data, 112-bit tag, 96-bit iv",
    "AES-GCM 256-bit key, 120-bit tag, 96-bit iv",
    "AES-GCM 256-bit key, no additional data, 120-bit tag, 96-bit iv",
]);

/**
 * AES-GCM vectors with an illegal `tagLength` that currently resolve to
 * ciphertext plus a full tag (or a policy rejection) instead of rejecting with
 * `OperationError`. A spec-correct `OperationError` marks the entry stale.
 */
const GCM_INVALID_TAG_LENGTH_DIVERGENCES = new Set([
    "AES-GCM 128-bit key, 96-bit iv, illegal tag length 24-bits",
    "AES-GCM 128-bit key, 96-bit iv, illegal tag length 48-bits",
    "AES-GCM 128-bit key, 96-bit iv, illegal tag length 72-bits",
    "AES-GCM 128-bit key, 96-bit iv, illegal tag length 95-bits",
    "AES-GCM 128-bit key, 96-bit iv, illegal tag length 129-bits",
    "AES-GCM 192-bit key, 96-bit iv, illegal tag length 24-bits",
    "AES-GCM 192-bit key, 96-bit iv, illegal tag length 48-bits",
    "AES-GCM 192-bit key, 96-bit iv, illegal tag length 72-bits",
    "AES-GCM 192-bit key, 96-bit iv, illegal tag length 95-bits",
    "AES-GCM 192-bit key, 96-bit iv, illegal tag length 129-bits",
    "AES-GCM 256-bit key, 96-bit iv, illegal tag length 24-bits",
    "AES-GCM 256-bit key, 96-bit iv, illegal tag length 48-bits",
    "AES-GCM 256-bit key, 96-bit iv, illegal tag length 72-bits",
    "AES-GCM 256-bit key, 96-bit iv, illegal tag length 95-bits",
    "AES-GCM 256-bit key, 96-bit iv, illegal tag length 129-bits",
]);

/**
 * AES-CBC negative vectors currently rejected with a plain `Error` instead of
 * `DOMException("OperationError")`. Keyed by `usage:vector name`; a spec-correct
 * `OperationError` for a recorded entry is a stale divergence and fails.
 */
const CBC_PLAIN_ERROR_DIVERGENCES = new Set([
    "encrypt:AES-CBC 128-bit key, 64-bit IV",
    "encrypt:AES-CBC 128-bit key, 192-bit IV",
    "encrypt:AES-CBC 192-bit key, 64-bit IV",
    "encrypt:AES-CBC 192-bit key, 192-bit IV",
    "encrypt:AES-CBC 256-bit key, 64-bit IV",
    "encrypt:AES-CBC 256-bit key, 192-bit IV",
    "decrypt:AES-CBC 128-bit key, zeroPadChar",
    "decrypt:AES-CBC 128-bit key, bigPadChar",
    "decrypt:AES-CBC 128-bit key, inconsistentPadChars",
    "decrypt:AES-CBC 192-bit key, zeroPadChar",
    "decrypt:AES-CBC 192-bit key, bigPadChar",
    "decrypt:AES-CBC 192-bit key, inconsistentPadChars",
    "decrypt:AES-CBC 256-bit key, zeroPadChar",
    "decrypt:AES-CBC 256-bit key, bigPadChar",
    "decrypt:AES-CBC 256-bit key, inconsistentPadChars",
]);

const CBC_RECORDED_MESSAGES = {
    encrypt: "iv has the wrong length for the cipher algorithm",
    decrypt: "invalid cipher padding or block length",
};


test("WPT WebCryptoAPI digest vectors (SHA-2)", async () => {
    const vectors = evaluateVectors(
        ["digest/digest_test_data.js", "digest/digest.https.any.js"],
        "{ sourceData, digestedData }",
        ["runDigestTests", "promise_test", "assert_true", "assert_unreached", "assert_equals", "done"],
    );

    let passed = 0;
    let policed = 0;
    const failures = [];

    for (const algorithm of Object.keys(vectors.digestedData)) {
        const normalised = algorithm.toUpperCase();
        if (!DIGEST_ALGORITHMS.includes(algorithm)) {
            policed += Object.keys(vectors.sourceData).length * 3;
            assert.strictEquals(normalised, "SHA-1", `unexpected digest vector ${algorithm}`);
            continue;
        }
        for (const size of Object.keys(vectors.sourceData)) {
            for (const spelling of [
                algorithm.toUpperCase(),
                algorithm.toLowerCase(),
                algorithm.slice(0, 1).toUpperCase() + algorithm.slice(1),
            ]) {
                const label = `${spelling} ${size}`;
                try {
                    const actual = await subtle.digest({ name: spelling }, vectors.sourceData[size]);
                    if (!equalBytes(actual, vectors.digestedData[algorithm][size])) {
                        failures.push(`${label}: digest mismatch`);
                        continue;
                    }
                    passed++;
                } catch (error) {
                    failures.push(`${label}: ${error?.name}: ${error?.message}`);
                }
            }
        }
    }

    console.log(`WPT digest: ${passed} passed, ${policed} SHA-1 vectors skipped by policy`);
    reportFailures("digest", failures);
    assert.ok(passed > 0, "expected digest vectors to execute");
});

test("WPT WebCryptoAPI HMAC vectors (SHA-2)", async () => {
    const vectors = evaluateVectors(["sign_verify/hmac_vectors.js"], "getTestVectors()");
    let passed = 0;
    let policed = 0;
    const failures = [];

    for (const vector of vectors) {
        if (vector.hash === "SHA-1") {
            policed++;
            continue;
        }
        try {
            const algorithm = { name: "HMAC", hash: vector.hash };
            const key = await subtle.importKey("raw", vector.keyBuffer, algorithm, false, ["sign", "verify"]);
            const signature = await subtle.sign(algorithm, key, vector.plaintext);
            if (!equalBytes(signature, vector.signature)) {
                failures.push(`${vector.name}: signature mismatch (${toHex(signature)})`);
                continue;
            }
            const verified = await subtle.verify(algorithm, key, vector.signature, vector.plaintext);
            if (verified !== true) {
                failures.push(`${vector.name}: verify() returned ${verified}`);
                continue;
            }
            passed++;
        } catch (error) {
            failures.push(`${vector.name}: ${error?.name}: ${error?.message}`);
        }
    }

    console.log(`WPT HMAC: ${passed} passed, ${policed} SHA-1 vectors skipped by policy`);
    reportFailures("HMAC", failures);
    assert.ok(passed > 0, "expected HMAC vectors to execute");
});

test("WPT WebCryptoAPI AES-GCM vectors", async () => {
    const vectors = evaluateVectors(
        [
            "encrypt_decrypt/aes_common_fixtures.js",
            "encrypt_decrypt/aes_gcm_96_iv_fixtures.js",
            "encrypt_decrypt/aes_gcm_vectors.js",
        ],
        "getTestVectors()",
    );

    let passed = 0;
    let known = 0;
    const observed = new Set();
    const stale = [];
    const failures = [];

    const fail = (label, detail) => failures.push(`${label}: ${detail}`);

    for (const vector of vectors.passing) {
        const label = vector.name;
        const tagLength = vector.algorithm.tagLength ?? 128;
        const recorded = GCM_SHORT_TAG_DIVERGENCES.has(label);
        let key;
        try {
            key = await subtle.importKey("raw", vector.keyBuffer, { name: "AES-GCM" }, false, [
                "encrypt",
                "decrypt",
            ]);
        } catch (error) {
            fail(label, `importKey failed: ${error?.name}: ${error?.message}`);
            continue;
        }

        let ciphertext;
        try {
            ciphertext = await subtle.encrypt(vector.algorithm, key, vector.plaintext);
        } catch (error) {
            if (tagLength !== 128 && recorded && isPolicyTagLengthRejection(error)) {
                observed.add(label);
                known++;
                continue;
            }
            fail(label, `encrypt rejected: ${error?.name}: ${error?.message}`);
            continue;
        }

        if (tagLength === 128) {
            if (!equalBytes(ciphertext, vector.result)) {
                fail(label, `ciphertext mismatch (${toHex(ciphertext)})`);
                continue;
            }
            try {
                const plaintext = await subtle.decrypt(vector.algorithm, key, ciphertext);
                if (!equalBytes(plaintext, vector.plaintext)) {
                    fail(label, "decrypt() round-trip mismatch");
                    continue;
                }
            } catch (error) {
                fail(label, `decrypt rejected: ${error?.name}: ${error?.message}`);
                continue;
            }
            passed++;
            continue;
        }

        // `tagLength < 128`: the only accepted divergence is the documented
        // full-128-bit-tag output (expected prefix plus the omitted tag bytes),
        // or a policy rejection naming the tag length. Producing the
        // spec-correct truncated tag is a recorded divergence going stale.
        if (equalBytes(ciphertext, vector.result)) {
            if (recorded) {
                observed.add(label);
                stale.push(`${label}: recorded truncated-tag divergence now emits the expected truncated tag`);
            } else {
                passed++;
            }
            continue;
        }
        if (recorded && isTruncatedTagOutput(vector, ciphertext)) {
            observed.add(label);
            known++;
            continue;
        }
        fail(
            label,
            `unexpected output for tagLength ${tagLength} (${ciphertext.byteLength} bytes, ${toHex(ciphertext)})`,
        );
    }

    for (const vector of vectors.failing) {
        const label = vector.name;
        const recorded = GCM_INVALID_TAG_LENGTH_DIVERGENCES.has(label);
        let key;
        try {
            key = await subtle.importKey("raw", vector.keyBuffer, { name: "AES-GCM" }, false, ["encrypt"]);
        } catch (error) {
            fail(label, `importKey failed: ${error?.name}: ${error?.message}`);
            continue;
        }

        try {
            const output = await subtle.encrypt(vector.algorithm, key, vector.plaintext);
            if (recorded && isFullTagOutputForUnvalidatedTagLength(vector, output)) {
                observed.add(label);
                known++;
                continue;
            }
            fail(label, `operation resolved with unexpected output (${output.byteLength} bytes)`);
        } catch (error) {
            if (error?.name === "OperationError") {
                if (recorded) {
                    observed.add(label);
                    stale.push(`${label}: recorded unvalidated-tag-length divergence now rejects with OperationError`);
                } else {
                    passed++;
                }
                continue;
            }
            if (recorded && isPolicyTagLengthRejection(error)) {
                observed.add(label);
                known++;
                continue;
            }
            fail(label, `expected OperationError, got ${error?.name}: ${error?.message}`);
        }
    }

    for (const label of GCM_SHORT_TAG_DIVERGENCES) {
        if (!observed.has(label)) failures.push(`${label}: recorded truncated-tag divergence was not exercised`);
    }
    for (const label of GCM_INVALID_TAG_LENGTH_DIVERGENCES) {
        if (!observed.has(label)) failures.push(`${label}: recorded invalid-tag-length divergence was not exercised`);
    }
    for (const message of stale) failures.push(`stale divergence: ${message}`);

    console.log(`WPT AES-GCM: ${passed} passed, ${known} known divergences, ${stale.length} stale divergences`);
    reportFailures("AES-GCM", failures);
    assert.ok(passed > 0, "expected AES-GCM vectors to execute");
});

test("WPT WebCryptoAPI AES-CBC vectors", async () => {
    const vectors = evaluateVectors(
        ["encrypt_decrypt/aes_common_fixtures.js", "encrypt_decrypt/aes_cbc_vectors.js"],
        "getTestVectors()",
    );

    let passed = 0;
    let known = 0;
    const observed = new Set();
    const stale = [];
    const failures = [];

    const fail = (label, detail) => failures.push(`${label}: ${detail}`);

    for (const vector of vectors.passing) {
        const label = vector.name;
        let key;
        try {
            key = await subtle.importKey("raw", vector.keyBuffer, { name: "AES-CBC" }, false, [
                "encrypt",
                "decrypt",
            ]);
        } catch (error) {
            fail(label, `importKey failed: ${error?.name}: ${error?.message}`);
            continue;
        }

        let ciphertext;
        try {
            ciphertext = await subtle.encrypt(vector.algorithm, key, vector.plaintext);
        } catch (error) {
            fail(label, `encrypt rejected: ${error?.name}: ${error?.message}`);
            continue;
        }
        if (!equalBytes(ciphertext, vector.result)) {
            fail(label, `ciphertext mismatch (${toHex(ciphertext)})`);
            continue;
        }
        try {
            const plaintext = await subtle.decrypt(vector.algorithm, key, ciphertext);
            if (!equalBytes(plaintext, vector.plaintext)) {
                fail(label, "decrypt() round-trip mismatch");
                continue;
            }
        } catch (error) {
            fail(label, `decrypt rejected: ${error?.name}: ${error?.message}`);
            continue;
        }
        passed++;
    }

    /** Classify one negative CBC operation against the recorded divergence. */
    async function checkNegative(vector, usage, input) {
        const label = vector.name;
        const recordKey = `${usage}:${label}`;
        const recorded = CBC_PLAIN_ERROR_DIVERGENCES.has(recordKey);
        let key;
        try {
            key = await subtle.importKey("raw", vector.keyBuffer, { name: "AES-CBC" }, false, [usage]);
        } catch (error) {
            fail(label, `importKey failed: ${error?.name}: ${error?.message}`);
            return;
        }

        let rejection = null;
        try {
            if (usage === "encrypt") await subtle.encrypt(vector.algorithm, key, input);
            else await subtle.decrypt(vector.algorithm, key, input);
        } catch (error) {
            rejection = error;
        }

        if (rejection === null) {
            fail(label, `expected OperationError but ${usage} resolved successfully`);
            return;
        }
        if (rejection?.name === "OperationError") {
            if (recorded) {
                observed.add(recordKey);
                stale.push(`${recordKey}: recorded plain-Error divergence now rejects with OperationError`);
            } else {
                passed++;
            }
            return;
        }
        if (!recorded) {
            fail(label, `unrecorded divergence: expected OperationError, got ${rejection?.name}: ${rejection?.message}`);
            return;
        }
        if (isPlainErrorWithMessage(rejection, CBC_RECORDED_MESSAGES[usage])) {
            observed.add(recordKey);
            known++;
            return;
        }
        fail(
            label,
            `recorded plain-Error divergence changed to ${rejection?.name}: ${rejection?.message}`,
        );
    }

    for (const vector of vectors.failing) {
        await checkNegative(vector, "encrypt", vector.plaintext);
    }
    for (const vector of vectors.decryptionFailing) {
        await checkNegative(vector, "decrypt", vector.result);
    }

    for (const recordKey of CBC_PLAIN_ERROR_DIVERGENCES) {
        if (!observed.has(recordKey)) failures.push(`${recordKey}: recorded plain-Error divergence was not exercised`);
    }
    for (const message of stale) failures.push(`stale divergence: ${message}`);

    console.log(`WPT AES-CBC: ${passed} passed, ${known} known divergences, ${stale.length} stale divergences`);
    reportFailures("AES-CBC", failures);
    assert.ok(passed > 0, "expected AES-CBC vectors to execute");
});

test("WPT WebCryptoAPI PBKDF2 vectors (SHA-2)", async () => {
    const vectors = evaluateVectors(["derive_bits_keys/pbkdf2_vectors.js"], "getTestData()");
    let passed = 0;
    let policed = 0;
    const failures = [];

    for (const passwordName of Object.keys(vectors.derivations)) {
        for (const saltName of Object.keys(vectors.derivations[passwordName])) {
            for (const hash of Object.keys(vectors.derivations[passwordName][saltName])) {
                const iterationsMap = vectors.derivations[passwordName][saltName][hash];
                if (hash === "SHA-1") {
                    policed += Object.keys(iterationsMap).length;
                    continue;
                }
                for (const iterations of Object.keys(iterationsMap)) {
                    const label = `${passwordName}/${saltName}/${hash}/${iterations}`;
                    try {
                        const baseKey = await subtle.importKey(
                            "raw",
                            vectors.passwords[passwordName],
                            { name: "PBKDF2" },
                            false,
                            ["deriveBits"],
                        );
                        const derived = await subtle.deriveBits(
                            {
                                name: "PBKDF2",
                                salt: vectors.salts[saltName],
                                iterations: Number(iterations),
                                hash,
                            },
                            baseKey,
                            256,
                        );
                        if (!equalBytes(derived, iterationsMap[iterations])) {
                            failures.push(`${label}: derived bits mismatch`);
                            continue;
                        }
                        passed++;
                    } catch (error) {
                        failures.push(`${label}: ${error?.name}: ${error?.message}`);
                    }
                }
            }
        }
    }

    console.log(`WPT PBKDF2: ${passed} passed, ${policed} SHA-1 vectors skipped by policy`);
    reportFailures("PBKDF2", failures);
    assert.ok(passed > 0, "expected PBKDF2 vectors to execute");
});

test("WPT WebCryptoAPI HKDF vectors (SHA-2)", async () => {
    const vectors = evaluateVectors(["derive_bits_keys/hkdf_vectors.js"], "getTestData()");
    let passed = 0;
    let policed = 0;
    const failures = [];

    for (const keyName of Object.keys(vectors.derivations)) {
        for (const saltName of Object.keys(vectors.derivations[keyName])) {
            for (const hash of Object.keys(vectors.derivations[keyName][saltName])) {
                const infoMap = vectors.derivations[keyName][saltName][hash];
                if (hash === "SHA-1") {
                    policed += Object.keys(infoMap).length;
                    continue;
                }
                for (const infoName of Object.keys(infoMap)) {
                    const label = `${keyName}/${saltName}/${hash}/${infoName}`;
                    try {
                        const baseKey = await subtle.importKey(
                            "raw",
                            vectors.derivedKeys[keyName],
                            { name: "HKDF" },
                            false,
                            ["deriveBits"],
                        );
                        const derived = await subtle.deriveBits(
                            {
                                name: "HKDF",
                                salt: vectors.salts[saltName],
                                info: vectors.infos[infoName],
                                hash,
                            },
                            baseKey,
                            256,
                        );
                        if (!equalBytes(derived, infoMap[infoName])) {
                            failures.push(`${label}: derived bits mismatch`);
                            continue;
                        }
                        passed++;
                    } catch (error) {
                        failures.push(`${label}: ${error?.name}: ${error?.message}`);
                    }
                }
            }
        }
    }

    console.log(`WPT HKDF: ${passed} passed, ${policed} SHA-1 vectors skipped by policy`);
    reportFailures("HKDF", failures);
    assert.ok(passed > 0, "expected HKDF vectors to execute");
});

test("WPT WebCryptoAPI SHA-1 policy rejection", async () => {
    let rejected = 0;
    for (const operation of [
        () => subtle.digest("SHA-1", new Uint8Array([1, 2, 3])),
        async () => {
            const key = await subtle.importKey("raw", new Uint8Array(16), { name: "HMAC", hash: "SHA-1" }, false, [
                "sign",
            ]);
            return subtle.sign({ name: "HMAC", hash: "SHA-1" }, key, new Uint8Array([1]));
        },
    ]) {
        try {
            await operation();
        } catch {
            rejected++;
        }
    }
    assert.strictEquals(rejected, 2, POLICY_SHA1);
});
