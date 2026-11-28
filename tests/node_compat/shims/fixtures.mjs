/**
 * Minimal fixture path resolver shim for adapted Node `test/common/fixtures`.
 */

import { dirname, join } from "node:path";
import { existsSync } from "node:fs";
import { fileURLToPath } from "node:url";

const FIXTURES_DIR = join(dirname(fileURLToPath(import.meta.url)), "..", "vendor", "node", "fixtures");

/**
 * Resolve a path under `vendor/node/fixtures/`.
 *
 * @param {...string} args Path segments relative to fixtures directory.
 * @returns {string} Resolved fixture path.
 */
export function path(...args) {
    const target = join(FIXTURES_DIR, ...args);
    if (!existsSync(target)) {
        throw new Error(`Vendored fixture not present: ${args.join("/")}`);
    }
    return target;
}
