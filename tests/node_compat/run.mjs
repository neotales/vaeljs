#!/usr/bin/env vjs
/**
 * Standalone ESM Node.js conformance harness runner for VaelJS.
 *
 * Usage:
 *   vjs tests/node_compat/run.mjs --bin <path-to-vjs> [--lite-bin <path-to-vjs-lite>] [--json <scorecard-out.json>] [--filter <substr>]
 *
 * Also reads `VJS_BIN`, `VJS_LITE_BIN`, `NODE_COMPAT_JSON`, `NODE_COMPAT_FILTER`,
 * and `NODE_COMPAT_VERIFY_LOCK` environment variables (and auto-detects the
 * invoking binary from `process.argv[0]` when `--bin` / `--lite-bin` are omitted).
 */

import { createHash } from "vael:crypto";
import { execSync } from "vael:exec";
import { exists, mkdir, readDir, readFile, readTextFile, remove, writeTextFile } from "vael:fs";
import { basename, dirname, join, resolve } from "vael:path";
import { v4 } from "vael:uuid";
import { platform as osPlatform, tmpdir as osTmpdir } from "node:os";
import process from "node:process";
import { fileURLToPath } from "node:url";

const TEST_TIMEOUT_MS = 15_000;
const HERE = dirname(fileURLToPath(import.meta.url));
const MANIFEST_PATH = join(HERE, "node-compat-tests.jsonc");
const LOCK_PATH = join(HERE, "UPSTREAM.lock");
const VENDOR_DIR = join(HERE, "vendor");

/**
 * Strip `//` line comments and `/* ... *\/` block comments from JSONC while
 * preserving comment-like sequences inside string literals.
 *
 * @param {string} source Raw JSONC text.
 * @returns {string} Standard JSON text.
 */
export function stripJsoncComments(source) {
    let out = "";
    let inString = false;
    let escaped = false;
    let inLineComment = false;
    let inBlockComment = false;

    for (let i = 0; i < source.length; i++) {
        const ch = source[i];
        const next = i + 1 < source.length ? source[i + 1] : "";

        if (inLineComment) {
            if (ch === "\n") {
                inLineComment = false;
                out += ch;
            }
            continue;
        }
        if (inBlockComment) {
            if (ch === "*" && next === "/") {
                inBlockComment = false;
                i++;
            } else if (ch === "\n") {
                out += "\n";
            }
            continue;
        }
        if (inString) {
            out += ch;
            if (escaped) {
                escaped = false;
            } else if (ch === "\\") {
                escaped = true;
            } else if (ch === '"') {
                inString = false;
            }
            continue;
        }

        if (ch === '"') {
            inString = true;
            out += ch;
        } else if (ch === "/" && next === "/") {
            inLineComment = true;
            i++;
        } else if (ch === "/" && next === "*") {
            inBlockComment = true;
            i++;
        } else {
            out += ch;
        }
    }
    return out;
}

function parseCliArgs(argv, env) {
    const opts = {
        vjsBin: env.VJS_BIN || null,
        liteBin: env.VJS_LITE_BIN || null,
        jsonOut: env.NODE_COMPAT_JSON || null,
        filter: env.NODE_COMPAT_FILTER || null,
        verifyLock: env.NODE_COMPAT_VERIFY_LOCK !== "0",
    };

    for (let i = 0; i < argv.length; i++) {
        const arg = argv[i];
        if (arg === "--bin" && i + 1 < argv.length) {
            opts.vjsBin = argv[++i];
        } else if (arg.startsWith("--bin=")) {
            opts.vjsBin = arg.slice("--bin=".length);
        } else if (arg === "--lite-bin" && i + 1 < argv.length) {
            opts.liteBin = argv[++i];
        } else if (arg.startsWith("--lite-bin=")) {
            opts.liteBin = arg.slice("--lite-bin=".length);
        } else if (arg === "--json" && i + 1 < argv.length) {
            opts.jsonOut = argv[++i];
        } else if (arg.startsWith("--json=")) {
            opts.jsonOut = arg.slice("--json=".length);
        } else if (arg === "--filter" && i + 1 < argv.length) {
            opts.filter = argv[++i];
        } else if (arg.startsWith("--filter=")) {
            opts.filter = arg.slice("--filter=".length);
        } else if (arg === "--verify-lock") {
            opts.verifyLock = true;
        } else if (arg === "--no-verify-lock") {
            opts.verifyLock = false;
        }
    }

    if (!opts.vjsBin && !opts.liteBin) {
        const selfBin = argv[0];
        if (selfBin) {
            const name = basename(selfBin).toLowerCase();
            const siblingDir = dirname(selfBin);
            if (name.startsWith("vjs-lite")) {
                opts.liteBin = selfBin;
                const vjsCandidate = join(siblingDir, name.endsWith(".exe") ? "vjs.exe" : "vjs");
                if (exists(vjsCandidate)) {
                    opts.vjsBin = vjsCandidate;
                }
            } else {
                opts.vjsBin = selfBin;
                const liteCandidate = join(siblingDir, name.endsWith(".exe") ? "vjs-lite.exe" : "vjs-lite");
                if (exists(liteCandidate)) {
                    opts.liteBin = liteCandidate;
                }
            }
        }
    }

    return opts;
}

function collectVendorFiles(dir, relBase = "") {
    const out = [];
    for (const entry of readDir(dir)) {
        const rel = relBase ? `${relBase}/${entry.name}` : entry.name;
        const full = join(dir, entry.name);
        if (entry.isDirectory) {
            out.push(...collectVendorFiles(full, rel));
        } else if (entry.isFile) {
            out.push(rel);
        }
    }
    out.sort();
    return out;
}

function verifyUpstreamLock(manifest) {
    const lock = JSON.parse(readTextFile(LOCK_PATH));
    const problems = [];

    if (manifest.upstream?.nodeVersion !== lock.node?.tag?.replace(/^v/, "")) {
        problems.push(
            `upstream.nodeVersion (${manifest.upstream?.nodeVersion}) !== UPSTREAM.lock node.tag (${lock.node?.tag})`,
        );
    }
    if (manifest.upstream?.nodeCommit !== lock.node?.commit) {
        problems.push(
            `upstream.nodeCommit (${manifest.upstream?.nodeCommit}) !== UPSTREAM.lock node.commit (${lock.node?.commit})`,
        );
    }
    if (manifest.upstream?.wptCommit !== lock.wpt?.commit) {
        problems.push(
            `upstream.wptCommit (${manifest.upstream?.wptCommit}) !== UPSTREAM.lock wpt.commit (${lock.wpt?.commit})`,
        );
    }

    const lockFiles = lock.files ?? {};
    for (const [rel, expectedSha] of Object.entries(lockFiles)) {
        const abs = join(VENDOR_DIR, rel);
        if (!exists(abs)) {
            problems.push(`missing vendored file listed in UPSTREAM.lock: ${rel}`);
            continue;
        }
        const actualSha = createHash("sha256").update(readFile(abs)).digest("hex");
        if (actualSha !== expectedSha) {
            problems.push(`SHA-256 mismatch for ${rel}: expected ${expectedSha}, got ${actualSha}`);
        }
    }

    const actualFiles = collectVendorFiles(VENDOR_DIR);
    for (const rel of actualFiles) {
        if (!(rel in lockFiles)) {
            problems.push(`untracked vendored file missing from UPSTREAM.lock: ${rel}`);
        }
    }

    if (problems.length > 0) {
        throw new Error(`UPSTREAM.lock verification failed:\n  - ${problems.join("\n  - ")}`);
    }
    return Object.keys(lockFiles).length;
}

function resolveTestPath(key) {
    if (key.startsWith("parallel/") || key.startsWith("es-module/")) {
        return join(VENDOR_DIR, "node", key);
    }
    if (key.startsWith("wpt/")) {
        return join(VENDOR_DIR, key);
    }
    return join(HERE, key);
}

function hostOsKey() {
    const p = osPlatform();
    if (p === "win32" || p === "windows") return "windows";
    if (p === "darwin") return "darwin";
    return "linux";
}

function isEnabledOnHost(entry, osKey) {
    if (osKey in entry && entry[osKey] === false) {
        return false;
    }
    return true;
}

function runSingleTest(binPath, testKey, entry) {
    const absTestPath = resolveTestPath(testKey);
    if (!exists(absTestPath)) {
        return { status: "failed", reason: `test file not found: ${absTestPath}` };
    }

    const cwd = join(osTmpdir(), `vael-compat-cwd-${v4()}`);
    mkdir(cwd, { recursive: true });
    try {
        const args = entry.mode === "vael-test" ? ["test", absTestPath] : [absTestPath];
        const out = execSync([binPath, ...args], {
            cwd,
            timeoutMs: TEST_TIMEOUT_MS,
        });
        if (out.timedOut) {
            return { status: "failed", reason: `timed out after ${TEST_TIMEOUT_MS}ms` };
        }
        if (!out.success) {
            const stderr = out.errorText().trim();
            const stdout = out.text().trim();
            const detail = stderr || stdout || `exit code ${out.code}`;
            return { status: "failed", reason: `exit code ${out.code}: ${detail}` };
        }
        if (entry.mode !== "vael-test") {
            const lines = out.text().split(/\r?\n/);
            const skipLine = lines.find((line) => line.startsWith("SKIP: "));
            if (skipLine) {
                return { status: "skipped", reason: skipLine.slice("SKIP: ".length) };
            }
        }
        return { status: "passed", reason: null };
    } finally {
        if (exists(cwd)) {
            try {
                remove(cwd, { recursive: true });
            } catch {
                // Preserve original test result even if cleanup fails.
            }
        }
    }
}

function makeEngineSummary() {
    return {
        total: 0,
        passed: 0,
        skipped: 0,
        failed: 0,
        failures: [],
        modules: {},
    };
}

function ensureModuleBucket(summary, modName) {
    if (!(modName in summary.modules)) {
        summary.modules[modName] = { total: 0, passed: 0, skipped: 0, failed: 0 };
    }
    return summary.modules[modName];
}

function runEngineSuite(engineLabel, statusKey, binPath, entries, osKey) {
    const summary = makeEngineSummary();
    for (const [key, entry] of entries) {
        const modName = entry.module || "unknown";
        const bucket = ensureModuleBucket(summary, modName);
        summary.total++;
        bucket.total++;

        const expected = entry[statusKey] ?? "skip";
        if (!isEnabledOnHost(entry, osKey) || expected === "skip") {
            summary.skipped++;
            bucket.skipped++;
            continue;
        }

        const result = runSingleTest(binPath, key, entry);
        if (result.status === "passed") {
            summary.passed++;
            bucket.passed++;
        } else if (result.status === "skipped") {
            summary.skipped++;
            bucket.skipped++;
        } else {
            summary.failed++;
            bucket.failed++;
            summary.failures.push({ test: key, module: modName, error: result.reason });
            console.error(`[FAIL] (${engineLabel}) ${key}: ${result.reason}`);
        }
    }
    return summary;
}

function sortObjectKeys(obj) {
    const sorted = {};
    for (const k of Object.keys(obj).sort()) {
        sorted[k] = obj[k];
    }
    return sorted;
}

function main() {
    const opts = parseCliArgs(process.argv, process.env);
    const manifest = JSON.parse(stripJsoncComments(readTextFile(MANIFEST_PATH)));
    const osKey = hostOsKey();

    let lockVerifiedCount = 0;
    if (opts.verifyLock) {
        lockVerifiedCount = verifyUpstreamLock(manifest);
    }

    const allEntries = Object.entries(manifest.tests ?? {}).sort((a, b) =>
        a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0,
    );
    const filteredEntries = opts.filter
        ? allEntries.filter(
              ([key, entry]) =>
                  key.includes(opts.filter) || (entry.module && entry.module.includes(opts.filter)),
          )
        : allEntries;

    const engines = {};
    let anyFailure = false;

    if (opts.vjsBin) {
        const vjsSummary = runEngineSuite("vjs", "vjs", resolve(opts.vjsBin), filteredEntries, osKey);
        vjsSummary.modules = sortObjectKeys(vjsSummary.modules);
        engines.vjs = vjsSummary;
        if (vjsSummary.failed > 0) anyFailure = true;
    }
    if (opts.liteBin) {
        const liteSummary = runEngineSuite(
            "vjs-lite",
            "vjsLite",
            resolve(opts.liteBin),
            filteredEntries,
            osKey,
        );
        liteSummary.modules = sortObjectKeys(liteSummary.modules);
        engines["vjs-lite"] = liteSummary;
        if (liteSummary.failed > 0) anyFailure = true;
    }

    const scorecard = {
        upstream: manifest.upstream,
        platform: osKey,
        lockVerifiedFiles: lockVerifiedCount,
        filter: opts.filter,
        engines,
    };

    for (const [label, s] of Object.entries(engines)) {
        console.log(
            `[${label}] total=${s.total} passed=${s.passed} skipped=${s.skipped} failed=${s.failed}`,
        );
        for (const [mod, m] of Object.entries(s.modules)) {
            console.log(`  ${mod}: passed=${m.passed} skipped=${m.skipped} failed=${m.failed} (total=${m.total})`);
        }
    }

    if (opts.jsonOut) {
        const outDir = dirname(resolve(opts.jsonOut));
        if (!exists(outDir)) {
            mkdir(outDir, { recursive: true });
        }
        writeTextFile(opts.jsonOut, JSON.stringify(scorecard, null, 2) + "\n");
    }

    if (anyFailure) {
        process.exitCode = 1;
    }
}

main();
