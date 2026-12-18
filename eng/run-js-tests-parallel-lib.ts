// Pure library module for the parallel JS test runner: reusable helpers
// plus `main()`, with zero top-level side effects (no entrypoint guard, no
// auto-run on import). `eng/run-js-tests-parallel.ts` is the thin CLI
// entrypoint that unconditionally calls `main()`; the unit tests import
// from here so importing never runs the runner.
//
// Run shared JS/TS test files with the vaeljs CLI in parallel workers.
//
// Partitions all discovered test files into N bins with greedy
// Longest-Processing-Time-First (LPT) scheduling (heaviest file first, each
// file assigned to the currently lightest bin), runs one
// `<binary> test <files...>` process per bin concurrently with an isolated
// TEMP/TMP/TMPDIR per worker, buffers each worker's output, then prints it
// with per-worker elapsed time. Exits non-zero if any worker fails or times
// out.
//
// Written in VaelJS (standards/scripting.md) and invoked by the just-built
// binary, so no second runtime (python3) is needed on the Windows runner:
//
//   ./target/debug/vjs-lite eng/run-js-tests-parallel.ts \
//       --binary ./target/debug/vjs-lite --workers 2 \
//       --extra tests/node_compat/wpt_url.test.js \
//       'tests/js/shared/*.test.js' 'tests/js/shared/*.test.ts'
//
// Discovery is strict: at least one positional glob pattern is required and
// EVERY positional pattern must match at least one file independently of
// --extra, so a broken `*.test.js` or `*.test.ts` glob fails immediately
// instead of silently dropping that half of the suite.
//
// Worker execution uses `vael:exec` `exec(binary, ["test", ...files],
// { env, timeoutMs })`. neotales-exec puts each worker in its own process
// group / Windows Job Object and kills the whole tree on timeout, so a
// descendant still holding stdout open can never hang the runner's pipes.
//
// API notes (verified against vaeljs-dts/types and both pre-built engines):
// - argv/exit come from `node:process` (`process.argv.slice(2)` on entry);
//   there is no `Vael.args` / `Vael.exit` in either runtime.
// - Per-worker temp dirs use `mkdtempSync` from `vael:fs` (the exact export
//   name; there is no `makeTempDirSync`/`createTempDirSync`).
// - Glob expansion uses `expandGlobSync` from `vael:fs`.

import process from "node:process";
import { exec } from "vael:exec";
import {
  expandGlobSync,
  mkdtempSync,
  readTextFileSync,
  rmSync,
  statSync,
} from "vael:fs";
import { resolve } from "vael:path";
import { stdout } from "vael:stdio";

// Observed per-file wall times (seconds, Lite CLI baseline runs
// 50226273332 / 50230056268 in the Tier 3 plan), rounded to descending
// buckets. Weights only need relative ordering for LPT; correctness
// (disjoint union of all discovered files) does not depend on them.
// Unknown files default to 1.0. Refresh from newer runs when available.
export const DEFAULT_WEIGHTS: Record<string, number> = {
  "audit_batch_4a1_buffer_sd_punycode.test.js": 180,
  "audit_batch_4a2_node_qs_url_path.test.js": 90,
  "audit_batch_4b_node_streams_events.test.js": 75,
  "node_http2_transport.test.js": 110,
  "node_http2_parity.test.js": 75,
  "node_quic_parity.test.js": 94,
  "node_compat.test.js": 45,
  "node_compat_tier1.test.js": 40,
  "node_compat_tier1_fixes.test.js": 39,
  "audit_batch_3a_crypto_vault_ssh.test.js": 37,
  "audit_batch_3c_db.test.js": 30,
  "node_worker_threads.test.js": 25,
  "fetch.test.js": 20,
  "web_globals_and_fetch.test.js": 18,
  "crypto.test.js": 15,
  "fs.test.js": 12,
  "node_compat_buffer_statics.test.js": 10,
  "node_compat_fs_callbacks.test.js": 10,
  "node_sqlite_parity.test.js": 10,
  "ssh.test.js": 8,
  "wpt_url.test.js": 0.5,
};
export const DEFAULT_WEIGHT = 1.0;
export const DEFAULT_TIMEOUT_MS = 720000;

export interface RunnerIo {
  log: (message: string) => void;
  error: (message: string) => void;
  /**
   * Write raw text to stdout with NO added newline. Optional so log-only
   * test doubles keep working; `emitWorkerOutput` falls back to `log`
   * (newline boundaries only) when `write` is absent.
   */
  write?: (text: string) => void;
}

export interface WorkerResult {
  idx: number;
  files: string[];
  elapsedSec: number;
  code: number | null;
  output: string;
  timedOut: boolean;
  temp: string;
}

const defaultIo: RunnerIo = {
  log: (message) => console.log(message),
  error: (message) => console.error(message),
  // Raw UTF-8 to stdout, no appended newline (verified on vjs/vjs-lite:
  // `stdout.writeSync` from `vael:stdio` accepts a Uint8Array).
  write: (text) => {
    stdout.writeSync(new TextEncoder().encode(text));
  },
};

/** Normalise a path for set comparisons (forward slashes). */
export function normPath(path: string): string {
  return path.replaceAll("\\", "/");
}

function baseName(path: string): string {
  // Split on both separators so weights key off the basename on every OS,
  // regardless of the host path dialect.
  const parts = normPath(path).split("/").filter((part) => part.length > 0);
  return parts.length > 0 ? parts[parts.length - 1] : path;
}

export function weightFor(
  path: string,
  weights: Record<string, number> = {},
): number {
  const name = baseName(path);
  if (Object.hasOwn(weights, name)) return weights[name];
  return DEFAULT_WEIGHTS[name] ?? DEFAULT_WEIGHT;
}

export function isFile(path: string): boolean {
  try {
    return statSync(path).isFile;
  } catch {
    return false;
  }
}

/**
 * Expand globs + extras into a sorted, de-duplicated file list.
 *
 * Throws when no positional pattern is given, when ANY positional pattern
 * matches zero files (independently of --extra and of the other patterns),
 * when an --extra file does not exist, or when discovery is empty.
 */
export function discover(patterns: string[], extras: string[] = []): string[] {
  if (!patterns || patterns.length === 0) {
    throw new Error(
      "at least one positional glob pattern is required " +
        "(e.g. 'tests/js/shared/*.test.js' 'tests/js/shared/*.test.ts')",
    );
  }
  const found: string[] = [];
  for (const pattern of patterns) {
    const matches = [...expandGlobSync(pattern)]
      .filter((entry) => entry.isFile)
      .map((entry) => entry.path);
    if (matches.length === 0) {
      throw new Error(
        `glob pattern matched no files: ${pattern} ` +
          "(every positional pattern must match at least one file)",
      );
    }
    found.push(...matches);
  }
  for (const extra of extras) {
    if (!isFile(extra)) {
      throw new Error(`--extra file does not exist: ${extra}`);
    }
    found.push(extra);
  }
  // De-duplicate on the resolved normalised path (so a relative --extra that
  // duplicates a globbed absolute path collapses), keep first spelling,
  // then sort deterministically by code unit.
  const seen = new Map<string, string>();
  for (const path of found) {
    let key = normPath(path);
    try {
      key = normPath(resolve(path));
    } catch {
      // Keep the lexical key above.
    }
    if (!seen.has(key)) seen.set(key, path);
  }
  const files = [...seen.values()].sort((a, b) => {
    const na = normPath(a);
    const nb = normPath(b);
    return na < nb ? -1 : na > nb ? 1 : 0;
  });
  if (files.length === 0) {
    throw new Error(
      "no test files discovered from patterns " + patterns.join(", "),
    );
  }
  return files;
}

/**
 * Greedy LPT partition into `workers` bins (lightest bin wins).
 *
 * Returns [bins, binWeights]. Verifies the disjoint-union invariant: the
 * flattened bins must equal the exact discovered set (exact count, zero
 * duplicates, zero dropped files).
 */
export function partition(
  files: string[],
  workers: number,
  weights: Record<string, number> = {},
): [string[][], number[]] {
  if (!Number.isInteger(workers) || workers < 1) {
    throw new Error(`--workers must be >= 1, got ${workers}`);
  }
  if (!files || files.length === 0) {
    throw new Error("cannot partition an empty file list");
  }
  const merged: Record<string, number> = { ...DEFAULT_WEIGHTS, ...weights };
  // Heaviest first; path tie-break keeps the plan deterministic.
  const ordered = [...files].sort((a, b) => {
    const byWeight = weightFor(b, merged) - weightFor(a, merged);
    if (byWeight !== 0) return byWeight;
    const na = normPath(a);
    const nb = normPath(b);
    return na < nb ? -1 : na > nb ? 1 : 0;
  });
  const bins: string[][] = Array.from({ length: workers }, () => []);
  const binWeights: number[] = Array.from({ length: workers }, () => 0);
  for (const path of ordered) {
    let idx = 0;
    for (let i = 1; i < workers; i += 1) {
      if (binWeights[i] < binWeights[idx]) idx = i;
    }
    bins[idx].push(path);
    binWeights[idx] += weightFor(path, merged);
  }
  const flat = bins.flat();
  const flatNorm = flat.map(normPath);
  const fileNorm = new Set(files.map(normPath));
  if (
    flat.length !== files.length ||
    new Set(flatNorm).size !== flat.length ||
    flatNorm.some((path) => !fileNorm.has(path))
  ) {
    throw new Error(
      "partition invariant violated: bins are not a disjoint union " +
        "of the discovered set",
    );
  }
  return [bins, binWeights];
}

/**
 * Resolve the test binary path, handling the Windows `.exe` suffix:
 * `if (!isFile(bin) && isFile(bin + ".exe")) bin += ".exe"`.
 */
export function resolveBinary(binary: string): string {
  let bin = binary;
  if (!isFile(bin) && isFile(bin + ".exe")) bin += ".exe";
  return bin;
}

export function loadWeights(path?: string): Record<string, number> {
  if (!path) return {};
  const data: unknown = JSON.parse(readTextFileSync(path));
  if (typeof data !== "object" || data === null || Array.isArray(data)) {
    throw new Error(`--weights file must contain a JSON object: ${path}`);
  }
  const weights: Record<string, number> = {};
  for (const [key, value] of Object.entries(data)) {
    const num = typeof value === "number" ? value : Number(value);
    if (!Number.isFinite(num)) {
      throw new Error(`--weights value for ${key} is not a number: ${String(value)}`);
    }
    weights[key] = num;
  }
  return weights;
}

/** Chunk cap in UTF-16 code units; keeps every console/write call small. */
const EMIT_CHUNK = 4096;

/**
 * End index (exclusive) of the chunk starting at `start`, capped at
 * `start + EMIT_CHUNK`. If the cut would land right after a high
 * surrogate followed by a low surrogate, step back by 1 so a surrogate
 * pair (e.g. a non-BMP emoji) is never split across chunks — a lone
 * surrogate half is invalid text and can corrupt downstream encoding.
 */
function chunkEnd(text: string, start: number): number {
  let end = Math.min(start + EMIT_CHUNK, text.length);
  if (end < text.length) {
    const prev = text.charCodeAt(end - 1);
    const next = text.charCodeAt(end);
    if (prev >= 0xd800 && prev <= 0xdbff && next >= 0xdc00 && next <= 0xdfff) {
      end -= 1;
    }
  }
  return end;
}

/**
 * Emit one worker's buffered output without ever handing `vael:console`
 * a single long string: `console.log` truncates arguments past ~16 KiB
 * (`... (N more characters)`), which would silently hide the tail
 * (often the failure) of a large worker run.
 *
 * When `io.write` is available (the default), the EXACT text — lines
 * and final newline, zero spurious mid-line newlines — is written in
 * <=4096-code-unit chunks that never split a surrogate pair, so the
 * concatenation of chunks is byte-for-byte the original output.
 *
 * Log-only `io` doubles without `write` keep a fallback that splits on
 * newline boundaries (one `io.log` per line, empty lines preserved);
 * only a line longer than the chunk cap is forced into multiple
 * `io.log` calls, which unavoidably insert newlines mid-line.
 */
export function emitWorkerOutput(output: string, io: RunnerIo = defaultIo): void {
  if (output.length === 0) return;
  if (typeof io.write === "function") {
    for (let start = 0; start < output.length;) {
      const end = chunkEnd(output, start);
      io.write(output.slice(start, end));
      start = end;
    }
    return;
  }
  const text = output.endsWith("\n") ? output.slice(0, -1) : output;
  for (const line of text.split("\n")) {
    if (line.length === 0) {
      io.log("");
      continue;
    }
    for (let start = 0; start < line.length;) {
      const end = chunkEnd(line, start);
      io.log(line.slice(start, end));
      start = end;
    }
  }
}

export function printPlan(
  bins: string[][],
  binWeights: number[],
  weights: Record<string, number> = {},
  io: RunnerIo = defaultIo,
): void {
  const merged: Record<string, number> = { ...DEFAULT_WEIGHTS, ...weights };
  const total = bins.reduce((sum, bin) => sum + bin.length, 0);
  io.log(`plan: ${total} files in ${bins.length} worker bin(s)`);
  bins.forEach((files, i) => {
    io.log(`  worker ${i + 1}: ${files.length} files, weight ${binWeights[i].toFixed(1)}`);
    for (const file of files) {
      io.log(`    [${weightFor(file, merged).toFixed(1).padStart(7)}] ${file}`);
    }
  });
}

/**
 * Run all bins concurrently, one `exec(binary, ["test", ...files], ...)`
 * per bin. `vael:exec` kills the whole process tree on timeout (process
 * group / Windows Job Object), so pipes never hang on a descendant.
 * Per-worker temp dirs are created here and removed in `finally`.
 */
export async function runWorkers(
  binary: string,
  bins: string[][],
  timeoutMs: number = DEFAULT_TIMEOUT_MS,
): Promise<WorkerResult[]> {
  return Promise.all(
    bins.map(async (files, idx): Promise<WorkerResult> => {
      const start = Date.now();
      const temp = mkdtempSync({ prefix: `vaeljs-jsworker${idx + 1}-` });
      try {
        if (files.length === 0) {
          return {
            idx,
            files,
            elapsedSec: (Date.now() - start) / 1000,
            code: 0,
            output: "",
            timedOut: false,
            temp,
          };
        }
        try {
          const out = await exec(binary, ["test", ...files], {
            env: { TEMP: temp, TMP: temp, TMPDIR: temp },
            timeoutMs,
            maxOutputBytes: 64 * 1024 * 1024,
          });
          let output = out.text() + out.errorText();
          if (out.truncated) output += "\n[worker output truncated at 64 MiB]\n";
          return {
            idx,
            files,
            elapsedSec: (Date.now() - start) / 1000,
            code: out.code,
            output,
            timedOut: out.timedOut,
            temp,
          };
        } catch (err) {
          const rec = err as {
            code?: unknown;
            message?: unknown;
            exitCode?: unknown;
            timedOut?: unknown;
            output?: { text?: () => string; errorText?: () => string };
          };
          let output = "";
          try {
            output = (rec.output?.text?.() ?? "") + (rec.output?.errorText?.() ?? "");
          } catch {
            output = "";
          }
          const message = err instanceof Error ? err.message : String(err);
          if (output.length === 0) output = `${message}\n`;
          else if (!output.endsWith("\n")) output += "\n";
          const timedOut =
            rec.timedOut === true || rec.code === "VAEL_EXEC_TIMEOUT";
          return {
            idx,
            files,
            elapsedSec: (Date.now() - start) / 1000,
            code: typeof rec.exitCode === "number" ? rec.exitCode : null,
            output,
            timedOut,
            temp,
          };
        }
      } finally {
        try {
          rmSync(temp, { recursive: true });
        } catch {
          // Best-effort cleanup; the OS reaps leftover temp dirs.
        }
      }
    }),
  );
}

export interface ParsedArgs {
  binary?: string;
  workers: number;
  timeoutMs: number;
  weights?: string;
  extra: string[];
  listPlan: boolean;
  help: boolean;
  patterns: string[];
}

const USAGE = `Usage: <vjs|vjs-lite> eng/run-js-tests-parallel.ts --binary <path> \\
    --workers 2 --extra tests/node_compat/wpt_url.test.js \\
    'tests/js/shared/*.test.js' 'tests/js/shared/*.test.ts'

Options:
  --binary <path>      Path to the built CLI (vjs / vjs-lite)
  --workers <N>        Concurrent workers (default 2)
  --timeout-ms <ms>    Per-worker timeout in milliseconds (default ${DEFAULT_TIMEOUT_MS})
  --timeout <sec>      Legacy alias: per-worker timeout in seconds
  --extra <path>       Extra test file to include (repeatable)
  --weights <path>     JSON file {basename: weight} merged over built-in weights
  --list-plan          Print the LPT partition and exit 0 without running
  --help               Show this help and exit 0
Every positional glob pattern must match at least one file.`;

export function parseArgs(argv: string[]): ParsedArgs {
  const parsed: ParsedArgs = {
    workers: 2,
    timeoutMs: DEFAULT_TIMEOUT_MS,
    extra: [],
    listPlan: false,
    help: false,
    patterns: [],
  };
  const takeValue = (flag: string, inline: string | undefined, i: number): [string, number] => {
    if (inline !== undefined && inline.length > 0) return [inline, i];
    const next = argv[i + 1];
    if (next === undefined) throw new Error(`${flag} requires a value`);
    return [next, i + 1];
  };
  let positionalOnly = false;
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (positionalOnly) {
      parsed.patterns.push(arg);
      continue;
    }
    if (arg === "--") {
      positionalOnly = true;
      continue;
    }
    const eq = arg.startsWith("--") ? arg.indexOf("=") : -1;
    const flag = eq > 0 ? arg.slice(0, eq) : arg;
    const inline = eq > 0 ? arg.slice(eq + 1) : undefined;
    switch (flag) {
      case "--binary": {
        const [value, next] = takeValue(flag, inline, i);
        parsed.binary = value;
        i = next;
        break;
      }
      case "--workers": {
        const [value, next] = takeValue(flag, inline, i);
        parsed.workers = Number(value);
        i = next;
        break;
      }
      case "--timeout-ms": {
        const [value, next] = takeValue(flag, inline, i);
        parsed.timeoutMs = Number(value);
        i = next;
        break;
      }
      case "--timeout": {
        const [value, next] = takeValue(flag, inline, i);
        parsed.timeoutMs = Number(value) * 1000;
        i = next;
        break;
      }
      case "--weights": {
        const [value, next] = takeValue(flag, inline, i);
        parsed.weights = value;
        i = next;
        break;
      }
      case "--extra": {
        const [value, next] = takeValue(flag, inline, i);
        parsed.extra.push(value);
        i = next;
        break;
      }
      case "--list-plan":
        parsed.listPlan = true;
        break;
      case "--help":
      case "-h":
        parsed.help = true;
        break;
      default:
        if (flag.startsWith("--")) throw new Error(`unknown option: ${flag}`);
        parsed.patterns.push(arg);
        break;
    }
  }
  return parsed;
}

export async function main(
  argv: string[] = process.argv.slice(2),
  io: RunnerIo = defaultIo,
): Promise<number> {
  let args: ParsedArgs;
  try {
    args = parseArgs(argv);
    if (args.help) {
      io.log(USAGE);
      return 0;
    }
    if (!Number.isInteger(args.workers) || args.workers < 1) {
      throw new Error(`--workers must be >= 1, got ${args.workers}`);
    }
    if (!Number.isFinite(args.timeoutMs) || args.timeoutMs <= 0) {
      throw new Error(`--timeout-ms must be > 0, got ${args.timeoutMs}`);
    }
  } catch (err) {
    io.error(`ERROR: ${err instanceof Error ? err.message : String(err)}`);
    return 2;
  }

  let bins: string[][];
  let binWeights: number[];
  let weights: Record<string, number>;
  let files: string[];
  try {
    weights = loadWeights(args.weights);
    files = discover(args.patterns, args.extra);
    [bins, binWeights] = partition(files, args.workers, weights);
  } catch (err) {
    io.error(`ERROR: ${err instanceof Error ? err.message : String(err)}`);
    return 2;
  }

  printPlan(bins, binWeights, weights, io);
  if (args.listPlan) return 0;

  if (!args.binary) {
    io.error("ERROR: --binary is required unless --list-plan is given");
    return 2;
  }
  const binary = resolveBinary(args.binary);
  if (
    !isFile(binary) &&
    !isFile(args.binary) &&
    (args.binary.includes("/") || args.binary.includes("\\"))
  ) {
    io.error(`ERROR: binary not found: ${args.binary}`);
    return 2;
  }

  io.log(
    `running ${files.length} files across ${bins.length} worker(s) ` +
      `with ${binary} test ...`,
  );
  const results = await runWorkers(binary, bins, args.timeoutMs);

  let failed = false;
  for (const result of results) {
    const head =
      `worker ${result.idx + 1}: ${result.files.length} files, ` +
      `${result.elapsedSec.toFixed(3)}s`;
    if (result.timedOut) {
      io.log(`--- ${head}, TIMEOUT after ${result.elapsedSec.toFixed(3)}s ---`);
      failed = true;
    } else if (result.code !== 0) {
      io.log(`--- ${head}, FAILED (exit ${result.code}) ---`);
      failed = true;
    } else {
      io.log(`--- ${head}, OK ---`);
    }
    if (result.output.length > 0) {
      emitWorkerOutput(result.output, io);
    }
  }
  if (failed) {
    io.error("ERROR: at least one worker failed or timed out");
    return 1;
  }
  const total = results.reduce((sum, result) => sum + result.files.length, 0);
  io.log(`all ${bins.length} worker(s) passed (${total} files total)`);
  return 0;
}

