/**
 * Node `test/common/fixtures` path and read helpers for adapted parallel tests.
 *
 * Paths are resolved under the vendored `vendor/node/fixtures/` root. The
 * read helpers accept either a single path segment or an array of segments,
 * and forward `encoding` exactly as Node's pinned `readFixtureSync` does.
 */

import * as fs from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const FIXTURES_DIR = join(dirname(fileURLToPath(import.meta.url)), "..", "vendor", "node", "fixtures");

/** Resolve one or more fixture segments (without checking existence). */
function resolveFixture(args) {
    if (Array.isArray(args)) return join(FIXTURES_DIR, ...args);
    return join(FIXTURES_DIR, args);
}

/**
 * Resolve a path under `vendor/node/fixtures/`, failing when it is absent.
 *
 * @param {...string} args Path segments relative to the fixtures directory.
 * @returns {string} Resolved fixture path.
 */
export function path(...args) {
    const target = join(FIXTURES_DIR, ...args);
    if (!fs.existsSync(target)) {
        throw new Error(`Vendored fixture not present: ${args.join("/")}`);
    }
    return target;
}

/**
 * Return a `file:` URL for a fixture path.
 *
 * @param {...string} args Path segments relative to the fixtures directory.
 * @returns {URL} File URL for the fixture.
 */
export function fileURL(...args) {
    return pathToFileURL(path(...args));
}

/**
 * Read a fixture synchronously, matching Node's `fixtures.readSync`.
 *
 * @param {string | string[]} args One segment or an array of segments.
 * @param {string | { encoding?: string } | null} [encoding] Optional encoding.
 * @returns {Buffer | string} Fixture contents.
 */
export function readSync(args, encoding) {
    return fs.readFileSync(resolveFixture(args), encoding);
}

/**
 * Alias of {@link readSync} used by the adapted shim surface.
 *
 * @param {string | string[]} args One segment or an array of segments.
 * @param {string | { encoding?: string } | null} [encoding] Optional encoding.
 * @returns {Buffer | string} Fixture contents.
 */
export function readFileSync(args, encoding) {
    return readSync(args, encoding);
}

/**
 * Read a key fixture from `vendor/node/fixtures/keys/`.
 *
 * @param {string} name Key file name.
 * @param {string | { encoding?: string } | null} [encoding] Optional encoding.
 * @returns {Buffer | string} Key contents.
 */
export function readKey(name, encoding) {
    return fs.readFileSync(join(FIXTURES_DIR, "keys", name), encoding);
}

/**
 * Read several key fixtures in order.
 *
 * @param {string | { encoding?: string } | null} encoding Optional encoding.
 * @param {...string} names Key file names.
 * @returns {Array<Buffer | string>} Key contents.
 */
export function readKeys(encoding, ...names) {
    return names.map((name) => readKey(name, encoding));
}
