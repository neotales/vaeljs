#!/usr/bin/env node
// Tracked benchmark suite for vaeljs (`vjs`, V8) and vaeljs-lite (`vjs-lite`,
// QuickJS), with optional `node` and `bun` baselines.
//
// Zero dependencies. Node built-ins only. Bun and Deno are the documented
// orchestrators; Node is supported and is also a measured baseline. Tests live
// in `run.test.mjs` and use `node:test`.
//
// Design rules (see eng/bench/README.md):
//
// - One child process per `(workload, runtime, round)`. Startup and npm
//   resolve+import use the parent's monotonic clock; every other workload
//   reports an in-process timing measured by the child and validated with a
//   checksum/count so an empty or broken run cannot score fast.
// - Warmup rounds are excluded from statistics. Runtimes are shuffled per
//   round so a machine's thermal or page-cache drift does not systematically
//   favour one runtime.
// - Every result carries `status` = "ok" | "unsupported" | "error".
//   Unsupported is never encoded as zero.
// - `--jsonl` appends one fingerprint-bearing record per run. `--compare`
//   finds the latest record that covers the current `(workload, runtime)`
//   keys, reports percent deltas, and flags a regression only when it exceeds
//   both 10% and the baseline's measured noise floor. Build/environment
//   mismatches are labelled, not silently compared.
//
// The child environment is scrubbed (no host tokens, registry credentials, or
// CI secrets). `TMPDIR` is inherited from the caller so fixture I/O lands on
// the disk the operator chose.

import { spawn, spawnSync } from "node:child_process";
import { createHash, createHmac } from "node:crypto";
import {
  chmodSync,
  closeSync,
  existsSync,
  fstatSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readFileSync,
  readSync,
  rmSync,
  writeFileSync,
  writeSync,
} from "node:fs";
import { arch, cpus, platform, release, tmpdir, totalmem } from "node:os";
import { delimiter, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import * as zlib from "node:zlib";

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(SCRIPT_DIR, "..", "..");
const DEFAULT_VJS = join(REPO_ROOT, "target", "release", "vjs");
const DEFAULT_LITE = join(REPO_ROOT, "target", "release", "vjs-lite");

const SCHEMA_VERSION = 1;
const RECORD_KIND = "bench-run";
const RESULT_MARKER = "BENCH_JSON ";
const OUTPUT_CAP_BYTES = 256 * 1024;
const RUNTIME_IDS = ["vjs", "vjs-lite", "node", "bun"];
const DEFAULT_WARMUPS = 3;
const DEFAULT_SAMPLES = 7;
const STARTUP_SAMPLES = 20;
const FULL_HTTP_REQUESTS = 500;
const QUICK_HTTP_REQUESTS = 100;
const HTTP_CONCURRENCY = 16;
const FULL_TIMEOUT_MS = 120_000;
const QUICK_TIMEOUT_MS = 60_000;

const ENV_ALLOWLIST = [
  "PATH",
  "SYSTEMROOT",
  "WINDIR",
  "TMPDIR",
  "TEMP",
  "TMP",
  "LANG",
  "LC_ALL",
  "LC_CTYPE",
  "SHELL",
];

const USAGE = `Usage: bun eng/bench/run.mjs [options]

Options:
  --vjs <path>          Path to the vjs binary (default: <repo>/target/release/vjs)
  --lite <path>         Path to the vjs-lite binary (default: <repo>/target/release/vjs-lite)
  --node <path>         Path to node (default: detected on PATH; optional)
  --bun <path>          Path to bun (default: detected on PATH; optional)
  --runtimes <csv>      Runtime subset: vjs,vjs-lite,node,bun (default: all detected)
  --filter <pattern>    Match workload ids (substring, ^/$ anchors, *, comma or | alternatives)
  --warmups <n>         Warmup rounds per workload (default: 3; 1 with --quick)
  --samples <n>         Measured rounds per workload (default: 7; 20 for startup; 3 with --quick)
  --jsonl <path>        Append one JSONL run record to this file
  --compare <path>      Compare against the latest compatible JSONL baseline
  --quick               Smoke profile: 1 warmup, 3 samples, bounded HTTP requests
  --self-test           Forward to the portable node:test suite
  -h, --help            Show this help
`;

// ---------------------------------------------------------------------------
// CLI parsing
// ---------------------------------------------------------------------------

function usageError(message) {
  const error = new Error(message);
  error.usage = true;
  return error;
}

function parseCount(value, label, min) {
  const parsed = Number.parseInt(value, 10);
  if (!Number.isSafeInteger(parsed) || `${parsed}` !== `${value}`.trim() || parsed < min || parsed > 1000) {
    throw usageError(`${label} must be a safe integer in ${min}..1000, got ${JSON.stringify(value)}`);
  }
  return parsed;
}

/**
 * Parses CLI arguments. Exported so `run.test.mjs` can assert defaults and
 * override behaviour without touching the filesystem.
 */
export function parseArgs(argv) {
  const options = {
    vjs: DEFAULT_VJS,
    lite: DEFAULT_LITE,
    node: null,
    bun: null,
    runtimes: null,
    filter: "",
    warmups: null,
    samples: null,
    jsonl: null,
    compare: null,
    quick: false,
    selfTest: false,
    help: false,
  };
  const takesValue = new Set([
    "--vjs",
    "--lite",
    "--node",
    "--bun",
    "--runtimes",
    "--filter",
    "--warmups",
    "--samples",
    "--jsonl",
    "--compare",
  ]);
  const flags = new Set(["--quick", "--self-test", "-h", "--help"]);

  for (let i = 0; i < argv.length; i += 1) {
    let token = argv[i];
    let inline = null;
    if (token.includes("=")) {
      const at = token.indexOf("=");
      inline = token.slice(at + 1);
      token = token.slice(0, at);
    }
    if (flags.has(token)) {
      if (inline !== null) throw usageError(`${token} does not take a value`);
      if (token === "-h" || token === "--help") options.help = true;
      else if (token === "--quick") options.quick = true;
      else options.selfTest = true;
      continue;
    }
    if (!takesValue.has(token)) {
      throw usageError(`unknown argument: ${token}`);
    }
    const value = inline ?? argv[(i += 1)];
    if (value === undefined || value === "" || (inline === null && (value.startsWith("--") || flags.has(value)))) {
      throw usageError(`missing value for ${token}`);
    }
    switch (token) {
      case "--vjs":
        options.vjs = resolve(value);
        break;
      case "--lite":
        options.lite = resolve(value);
        break;
      case "--node":
        options.node = resolve(value);
        break;
      case "--bun":
        options.bun = resolve(value);
        break;
      case "--runtimes": {
        const ids = value
          .split(",")
          .map((part) => part.trim())
          .filter(Boolean);
        const unknown = ids.filter((id) => !RUNTIME_IDS.includes(id));
        if (unknown.length > 0) {
          throw usageError(`--runtimes has unknown ids: ${unknown.join(", ")}`);
        }
        options.runtimes = [...new Set(ids)];
        if (options.runtimes.length === 0) {
          throw usageError("--runtimes must name at least one runtime");
        }
        break;
      }
      case "--filter":
        options.filter = value;
        break;
      case "--warmups":
        options.warmups = parseCount(value, "--warmups", 0);
        break;
      case "--samples":
        options.samples = parseCount(value, "--samples", 1);
        break;
      case "--jsonl":
        options.jsonl = resolve(value);
        break;
      case "--compare":
        options.compare = resolve(value);
        break;
      default:
        break;
    }
  }
  return options;
}

// ---------------------------------------------------------------------------
// Small filesystem / hashing helpers
// ---------------------------------------------------------------------------

export function sha256Hex(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

function sha256File(path) {
  try {
    return sha256Hex(readFileSync(path));
  } catch {
    return null;
  }
}

function whichSync(name) {
  const pathVar = process.env.PATH || "";
  const exts = process.platform === "win32" ? (process.env.PATHEXT || ".EXE;.CMD;.BAT").split(";") : [""];
  for (const dir of pathVar.split(delimiter)) {
    if (!dir) continue;
    for (const ext of exts) {
      const candidate = join(dir, name + ext);
      if (existsSync(candidate)) return candidate;
    }
  }
  return null;
}

function writeReadOnly(path, bytes) {
  writeFileSync(path, bytes);
  try {
    chmodSync(path, 0o444);
  } catch {
    // chmod is best effort (Windows).
  }
}

function ensureDir(path) {
  mkdirSync(path, { recursive: true });
}

/**
 * Deterministic pseudo-random bytes. A 4 KiB block is repeated so generating
 * the 16 MiB fixture stays fast; the parent then hashes the file it actually
 * wrote, so the expectation never depends on the generator staying stable.
 */
function deterministicBytes(size) {
  const block = Buffer.allocUnsafe(4096);
  let x = 0x2545f491 >>> 0;
  for (let i = 0; i < block.length; i += 1) {
    x ^= (x << 13) >>> 0;
    x >>>= 0;
    x ^= x >>> 17;
    x ^= (x << 5) >>> 0;
    x >>>= 0;
    block[i] = x & 0xff;
  }
  const out = Buffer.allocUnsafe(size);
  for (let offset = 0; offset < size; offset += block.length) {
    block.copy(out, offset, 0, Math.min(block.length, size - offset));
  }
  return out;
}

/**
 * Deterministic, highly compressible bytes. The zlib workload uses this rather
 * than the pseudo-random crypto fixture so a real codec must both shrink the
 * payload and decode an independently generated fixture.
 */
function compressibleBytes(size) {
  const line = Buffer.from("vaeljs-bench-compressible-payload-0123456789abcdef\n", "utf8");
  const out = Buffer.allocUnsafe(size);
  for (let offset = 0; offset < size; offset += line.length) {
    line.copy(out, offset, 0, Math.min(line.length, size - offset));
  }
  return out;
}

/**
 * Builds the erasable-TypeScript fixture. `checksum()` returns
 * `sum(1 + i for i in 0..n)`; the parent computes the same value without a
 * TypeScript transpiler, so a stripped-but-wrong execution fails validation.
 */
function buildTsFixture(targetBytes = 30 * 1024) {
  const lines = [
    "// Tracked benchmark fixture: erasable TypeScript with interfaces and generics.",
    "// `checksum()` must return the same value the Node runner computes.",
  ];
  const functions = [];
  let index = 0;
  while (lines.join("\n").length < targetBytes) {
    lines.push(`interface BenchRecord${index} { id: number; label: string; tags: string[] }`);
    lines.push(`export function bench${index}<T extends BenchRecord${index}>(items: T[]): number {`);
    lines.push("  return items.reduce((total, item) => total + item.id, 0) + " + index + ";");
    lines.push("}");
    functions.push("bench" + index);
    index += 1;
  }
  lines.push("const benchFunctions = [" + functions.join(", ") + "];");
  lines.push("export function checksum(): number {");
  lines.push("  let total = 0;");
  lines.push('  for (const fn of benchFunctions) total += fn([{ id: 1, label: "x", tags: [] }]);');
  lines.push("  return total;");
  lines.push("}");
  let expected = 0;
  for (let i = 0; i < index; i += 1) expected += 1 + i;
  return { source: lines.join("\n") + "\n", expected, blocks: index };
}

// ---------------------------------------------------------------------------
// Statistics (pure, exported for run.test.mjs)
// ---------------------------------------------------------------------------

/** Arithmetic median. Returns null for an empty sample vector. */
export function median(values) {
  if (!values || values.length === 0) return null;
  const sorted = [...values].sort((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  return sorted.length % 2 === 1 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
}

/**
 * Nearest-rank percentile (`p` in 0..100). Index is
 * `ceil(p/100 * n) - 1`, clamped to the last sample.
 */
export function percentile(values, p) {
  if (!values || values.length === 0) return null;
  const sorted = [...values].sort((a, b) => a - b);
  const rank = Math.ceil((p / 100) * sorted.length) - 1;
  return sorted[Math.min(sorted.length - 1, Math.max(0, rank))];
}

/** Compact sample-vector summary stored in every JSONL record. */
export function summarize(values) {
  if (!values || values.length === 0) return null;
  const sorted = [...values].sort((a, b) => a - b);
  let total = 0;
  for (const value of values) total += value;
  return {
    n: values.length,
    median: median(sorted),
    mean: total / values.length,
    p95: percentile(sorted, 95),
    min: sorted[0],
    max: sorted[sorted.length - 1],
  };
}

// ---------------------------------------------------------------------------
// Workload definitions
// ---------------------------------------------------------------------------

export const FS_SCRIPT = String.raw`
import process from "node:process";
import { readFileSync, writeFileSync, statSync, readdirSync, rmSync, promises as fsp } from "node:fs";
import { createHash } from "node:crypto";
import { performance } from "node:perf_hooks";

function emit(value) { process.stdout.write("BENCH_JSON " + JSON.stringify(value) + "\n"); }
function sha256(bytes) { return createHash("sha256").update(bytes).digest("hex"); }
function mean(values) { let total = 0; for (const value of values) total += value; return total / values.length; }
function mibs(bytes, ms) { return ms > 0 ? (bytes / 1048576) / (ms / 1000) : 0; }

async function main() {
  const mode = process.env.BENCH_MODE;
  const work = process.env.BENCH_WORK;
  const iters = Number(process.env.BENCH_ITERS);

  if (mode === "io") {
    const file = process.env.BENCH_FS_FILE;
    const expected = process.env.BENCH_SHA;
    const bytes = Number(process.env.BENCH_BYTES);
    const data = readFileSync(file);
    if (data.length !== bytes) throw new Error("fixture length mismatch");
    const actual = sha256(data);
    if (actual !== expected) throw new Error("fixture digest mismatch");
    const target = work + "/fs-target.bin";
    const readSync = [];
    const writeSync = [];
    const readAsync = [];
    const writeAsync = [];
    for (let i = 0; i < iters; i++) {
      let t = performance.now();
      const syncBuf = readFileSync(file);
      readSync.push(performance.now() - t);
      if (syncBuf.length !== bytes || sha256(syncBuf) !== expected) throw new Error("read content mismatch");
      // Remove the destination before every timed write so a stale file from a
      // prior round can never satisfy the post-write digest check on its own.
      rmSync(target, { force: true });
      t = performance.now();
      writeFileSync(target, syncBuf);
      writeSync.push(performance.now() - t);
      t = performance.now();
      const asyncBuf = await fsp.readFile(file);
      readAsync.push(performance.now() - t);
      if (asyncBuf.length !== bytes || sha256(asyncBuf) !== expected) throw new Error("async read content mismatch");
      rmSync(target + ".async", { force: true });
      t = performance.now();
      await fsp.writeFile(target + ".async", asyncBuf);
      writeAsync.push(performance.now() - t);
      if (sha256(readFileSync(target)) !== expected || sha256(readFileSync(target + ".async")) !== expected) throw new Error("written digest mismatch");
    }
    if (statSync(target).size !== bytes) throw new Error("written size mismatch");
    if (sha256(readFileSync(target)) !== expected) throw new Error("written digest mismatch");
    const readSyncMs = mean(readSync);
    const writeSyncMs = mean(writeSync);
    const readAsyncMs = mean(readAsync);
    const writeAsyncMs = mean(writeAsync);
    emit({
      status: "ok",
      metrics: {
        readSyncMs,
        writeSyncMs,
        readAsyncMs,
        writeAsyncMs,
        readSyncMiBs: mibs(bytes, readSyncMs),
        writeSyncMiBs: mibs(bytes, writeSyncMs),
        readAsyncMiBs: mibs(bytes, readAsyncMs),
        writeAsyncMiBs: mibs(bytes, writeAsyncMs),
      },
      validation: { bytes, sha256: actual },
    });
    return;
  }

  if (mode === "statreaddir") {
    const dir = process.env.BENCH_FS_DIR;
    const expectedCount = Number(process.env.BENCH_COUNT);
    const syncTimes = [];
    const asyncTimes = [];
    let lastTotal = 0;
    for (let i = 0; i < iters; i++) {
      let t = performance.now();
      const names = readdirSync(dir);
      let total = 0;
      for (const name of names) total += statSync(dir + "/" + name).size;
      syncTimes.push(performance.now() - t);
      if (names.length !== expectedCount) throw new Error("readdir count mismatch");
      if (total !== Number(process.env.BENCH_TOTAL_BYTES)) throw new Error("stat size mismatch");
      t = performance.now();
      const asyncNames = await fsp.readdir(dir);
      let asyncTotal = 0;
      for (let j = 0; j < asyncNames.length; j += 32) {
        const batch = asyncNames.slice(j, j + 32);
        const stats = await Promise.all(batch.map((name) => fsp.stat(dir + "/" + name)));
        for (const entry of stats) asyncTotal += entry.size;
      }
      asyncTimes.push(performance.now() - t);
      if (asyncNames.length !== expectedCount) throw new Error("async readdir count mismatch");
      if (asyncTotal !== Number(process.env.BENCH_TOTAL_BYTES)) throw new Error("async stat size mismatch");
      lastTotal = total;
    }
    emit({
      status: "ok",
      metrics: {
        readdirStatSyncMs: mean(syncTimes),
        readdirStatAsyncMs: mean(asyncTimes),
      },
      validation: { count: expectedCount, totalBytes: lastTotal },
    });
    return;
  }

  throw new Error("unknown BENCH_MODE");
}

main().catch((error) => {
  emit({ status: "error", error: String((error && error.stack) || error) });
});
`;

export const TS_SCRIPT = String.raw`
import process from "node:process";
import { pathToFileURL } from "node:url";
import { performance } from "node:perf_hooks";

function emit(value) { process.stdout.write("BENCH_JSON " + JSON.stringify(value) + "\n"); }

async function main() {
  const url = pathToFileURL(process.env.BENCH_TS_FIXTURE).href;
  const expected = Number(process.env.BENCH_TS_EXPECTED);
  const started = performance.now();
  const module = await import(url);
  const ms = performance.now() - started;
  if (typeof module.checksum !== "function") throw new Error("fixture does not export checksum()");
  const value = module.checksum();
  if (value !== expected) throw new Error("checksum mismatch: expected " + expected + ", got " + value);
  emit({ status: "ok", metrics: { ms }, validation: { checksum: value } });
}

main().catch((error) => {
  const message = String((error && error.message) || error);
  const unsupported = /typescript|type strip|unknown file extension|not supported|unsupported|ERR_UNKNOWN_FILE_EXTENSION/i.test(message);
  emit({ status: unsupported ? "unsupported" : "error", reason: unsupported ? message : undefined, error: unsupported ? undefined : String((error && error.stack) || error) });
});
`;

export const CHILD_SCRIPT = String.raw`
import process from "node:process";
import { performance } from "node:perf_hooks";

function emit(value) { process.stdout.write("BENCH_JSON " + JSON.stringify(value) + "\n"); }
function mean(values) { let total = 0; for (const value of values) total += value; return total / values.length; }

async function main() {
  let cp;
  try {
    cp = (await import("node:child_process")).default;
  } catch (error) {
    emit({ status: "unsupported", reason: "node:child_process is unavailable: " + String((error && error.message) || error) });
    return;
  }
  const exe = process.env.BENCH_EXEC;
  const iters = Number(process.env.BENCH_ITERS) || 3;
  const chunk = 32768;
  const big = 'import { stdout, stderr } from "node:process"; stdout.write("x".repeat(' + chunk + ')); stderr.write("y".repeat(' + chunk + '));';
  const quiet = 'import { stdout } from "node:process"; stdout.write("");';
  const expected = { quiet: 0, big: chunk * 2 };

  const syncQuiet = [];
  const syncBig = [];
  const asyncQuiet = [];
  const asyncBig = [];
  const seen = { quiet: -1, big: -1 };

  for (let i = 0; i < iters; i++) {
    let t = performance.now();
    let result = cp.spawnSync(exe, ["-e", quiet], { timeout: 30000 });
    syncQuiet.push(performance.now() - t);
    if (result.error) throw new Error("spawnSync failed: " + result.error.message);
    seen.quiet = (result.stdout || "").length + (result.stderr || "").length;

    t = performance.now();
    result = cp.spawnSync(exe, ["-e", big], { timeout: 30000 });
    syncBig.push(performance.now() - t);
    if (result.error) throw new Error("spawnSync failed: " + result.error.message);
    seen.big = (result.stdout || "").length + (result.stderr || "").length;

    t = performance.now();
    let out = 0;
    let child = cp.spawn(exe, ["-e", quiet], { stdio: ["ignore", "pipe", "pipe"], timeout: 30000 });
    child.stdout.on("data", (data) => { out += data.length; });
    child.stderr.on("data", (data) => { out += data.length; });
    await new Promise((resolve, reject) => {
      child.on("error", reject);
      child.on("close", (code) => { if (code !== 0) reject(new Error("child exited " + code)); else resolve(); });
    });
    asyncQuiet.push(performance.now() - t);
    if (out !== expected.quiet) throw new Error("async quiet output mismatch: " + out);

    t = performance.now();
    out = 0;
    child = cp.spawn(exe, ["-e", big], { stdio: ["ignore", "pipe", "pipe"], timeout: 30000 });
    child.stdout.on("data", (data) => { out += data.length; });
    child.stderr.on("data", (data) => { out += data.length; });
    await new Promise((resolve, reject) => {
      child.on("error", reject);
      child.on("close", (code) => { if (code !== 0) reject(new Error("child exited " + code)); else resolve(); });
    });
    asyncBig.push(performance.now() - t);
    if (out !== expected.big) throw new Error("async big output mismatch: " + out);
  }

  if (seen.big !== expected.big) throw new Error("spawnSync big output mismatch: " + seen.big);
  emit({
    status: "ok",
    metrics: {
      spawnSyncNoOutputMs: mean(syncQuiet),
      spawnSync64KiBMs: mean(syncBig),
      spawnAsyncNoOutputMs: mean(asyncQuiet),
      spawnAsync64KiBMs: mean(asyncBig),
    },
    validation: { quietBytes: seen.quiet, bigBytes: seen.big },
  });
}

main().catch((error) => {
  emit({ status: "error", error: String((error && error.stack) || error) });
});
`;

export const HTTP_SCRIPT = String.raw`
import process from "node:process";
import { performance } from "node:perf_hooks";
import { setTimeout as scheduleTimeout, clearTimeout as cancelTimeout } from "node:timers";

function emit(value) { process.stdout.write("BENCH_JSON " + JSON.stringify(value) + "\n"); }
function percentile(sorted, p) {
  const rank = Math.ceil((p / 100) * sorted.length) - 1;
  return sorted[Math.min(sorted.length - 1, Math.max(0, rank))];
}

function boundedClose(close, timeoutMs) {
  return new Promise((resolve) => {
    let settled = false;
    const finish = () => {
      if (settled) return;
      settled = true;
      cancelTimeout(timer);
      resolve();
    };
    const timer = scheduleTimeout(finish, timeoutMs);
    try {
      const result = close();
      if (result && typeof result.then === "function") result.then(finish, finish);
    } catch {
      finish();
    }
  });
}

async function main() {
  const mode = process.env.BENCH_HTTP_MODE;
  const requests = Number(process.env.BENCH_REQUESTS);
  const concurrency = Number(process.env.BENCH_CONCURRENCY);
  const requestTimeoutMs = Number(process.env.BENCH_REQUEST_TIMEOUT_MS) || 15000;
  const body = "vaeljs-bench-http-payload-0123456789abcdef";

  let http;
  try {
    http = (await import("node:http")).default;
  } catch (error) {
    emit({ status: "unsupported", reason: "node:http client/server is unavailable: " + String((error && error.message) || error) });
    return;
  }

  let vael = null;
  if (mode === "vael") {
    try {
      vael = await import("vael:http");
    } catch (error) {
      emit({ status: "unsupported", reason: "vael:http is unavailable: " + String((error && error.message) || error) });
      return;
    }
  }

  let server = null;
  let port = 0;
  let agent = null;
  let closeServer = null;
  let failure = null;
  const active = new Set();

  function abortActive(error) {
    for (const req of active) {
      try {
        req.destroy(error);
      } catch {
        // Already settled or destroyed.
      }
    }
    active.clear();
  }

  function once() {
    return new Promise((resolve, reject) => {
      let settled = false;
      let timer = null;
      const finish = (error, value) => {
        if (settled) return;
        settled = true;
        if (timer) cancelTimeout(timer);
        active.delete(req);
        if (error) reject(error);
        else resolve(value);
      };
      const req = http.request(
        { host: "127.0.0.1", port, path: "/", method: "GET", agent, headers: { connection: "keep-alive" } },
        (res) => {
          let text = "";
          res.setEncoding("utf8");
          res.on("data", (data) => { text += data; });
          res.on("error", (error) => finish(error));
          res.on("end", () => {
            if (res.statusCode !== 200) { finish(new Error("unexpected status " + res.statusCode)); return; }
            finish(null, text);
          });
        },
      );
      active.add(req);
      req.on("error", (error) => finish(error));
      timer = scheduleTimeout(() => {
        finish(new Error("request timeout after " + requestTimeoutMs + " ms"));
        try {
          req.destroy(new Error("request timeout"));
        } catch {
          // Already destroyed.
        }
      }, requestTimeoutMs);
      req.end();
    });
  }

  try {
    if (mode === "vael") {
      server = vael.serve({ host: "127.0.0.1", port: 0 }, () => vael.text(body));
      port = server.port;
      closeServer = () => server.close();
    } else {
      server = http.createServer((req, res) => {
        res.writeHead(200, { "content-type": "text/plain", "content-length": String(body.length) });
        res.end(body);
      });
      await new Promise((resolve, reject) => {
        server.once("error", reject);
        server.listen(0, "127.0.0.1", resolve);
      });
      port = server.address().port;
      closeServer = () => new Promise((resolve) => server.close(() => resolve()));
    }

    agent = new http.Agent({ keepAlive: true, maxSockets: concurrency });

    // Warm the server with the same client path; these requests are not measured.
    const warmCount = Math.min(requests, concurrency * 2);
    for (let i = 0; i < warmCount; i += 1) {
      const value = await once();
      if (value !== body) throw new Error("warm response body mismatch");
    }

    const latencies = [];
    let next = 0;
    async function worker() {
      while (!failure && next < requests) {
        next += 1;
        const started = performance.now();
        try {
          const value = await once();
          const elapsed = performance.now() - started;
          if (value !== body) throw new Error("response body mismatch");
          latencies.push(elapsed);
        } catch (error) {
          if (!failure) {
            failure = error;
            abortActive(error);
          }
          return;
        }
      }
    }

    const started = performance.now();
    const workers = [];
    for (let i = 0; i < concurrency; i += 1) workers.push(worker());
    await Promise.all(workers);
    if (failure) throw failure;
    const totalMs = performance.now() - started;
    if (latencies.length !== requests) throw new Error("request count mismatch: " + latencies.length);

    latencies.sort((a, b) => a - b);

    emit({
      status: "ok",
      metrics: {
        reqPerSec: totalMs > 0 ? requests / (totalMs / 1000) : 0,
        totalMs,
        p50Ms: percentile(latencies, 50),
        p95Ms: percentile(latencies, 95),
        p99Ms: percentile(latencies, 99),
      },
      validation: { requests, bytes: requests * body.length },
    });
  } finally {
    abortActive(new Error("benchmark finished"));
    if (agent && typeof agent.destroy === "function") {
      try {
        agent.destroy();
      } catch {
        // Best effort during unwinding.
      }
    }
    if (server && closeServer) {
      await boundedClose(closeServer, 1000);
      if (typeof server.closeAllConnections === "function") {
        try {
          server.closeAllConnections();
        } catch {
          // Best effort.
        }
      }
    }
  }
}

main().catch((error) => {
  emit({ status: "error", error: String((error && error.stack) || error) });
});
`;

export const HTTP2_SCRIPT = String.raw`
import process from "node:process";
import { performance } from "node:perf_hooks";
import { setTimeout as scheduleTimeout, clearTimeout as cancelTimeout } from "node:timers";

function emit(value) { process.stdout.write("BENCH_JSON " + JSON.stringify(value) + "\n"); }
function percentile(sorted, p) {
  const rank = Math.ceil((p / 100) * sorted.length) - 1;
  return sorted[Math.min(sorted.length - 1, Math.max(0, rank))];
}

function boundedClose(close, timeoutMs) {
  return new Promise((resolve) => {
    let settled = false;
    const finish = () => {
      if (settled) return;
      settled = true;
      cancelTimeout(timer);
      resolve();
    };
    const timer = scheduleTimeout(finish, timeoutMs);
    try {
      const result = close();
      if (result && typeof result.then === "function") result.then(finish, finish);
    } catch {
      finish();
    }
  });
}

async function main() {
  const requests = Number(process.env.BENCH_REQUESTS);
  const concurrency = Number(process.env.BENCH_CONCURRENCY);
  const requestTimeoutMs = Number(process.env.BENCH_REQUEST_TIMEOUT_MS) || 15000;
  const body = "vaeljs-bench-http2-payload-0123456789abcdef";

  let http2;
  try {
    http2 = await import("node:http2");
  } catch (error) {
    emit({ status: "unsupported", reason: "node:http2 is unavailable: " + String((error && error.message) || error) });
    return;
  }
  if (typeof http2.createServer !== "function" || typeof http2.connect !== "function") {
    emit({ status: "unsupported", reason: "node:http2 does not expose createServer/connect" });
    return;
  }

  let server = null;
  let client = null;
  let failure = null;
  let finished = false;
  const active = new Set();

  function cancelStream(stream, error) {
    try {
      if (typeof stream.close === "function" && http2.constants) {
        stream.close(http2.constants.NGHTTP2_CANCEL);
      } else if (typeof stream.destroy === "function") {
        stream.destroy(error);
      }
    } catch {
      // Already closed.
    }
  }

  function abortActive(error) {
    for (const stream of active) cancelStream(stream, error);
    active.clear();
  }

  function once() {
    return new Promise((resolve, reject) => {
      let settled = false;
      let timer = null;
      const finish = (error, value) => {
        if (settled) return;
        settled = true;
        if (timer) cancelTimeout(timer);
        active.delete(req);
        if (error) reject(error);
        else resolve(value);
      };
      const req = client.request({ ":path": "/" });
      active.add(req);
      let text = "";
      req.setEncoding("utf8");
      req.on("data", (data) => { text += data; });
      req.on("error", (error) => finish(error));
      req.on("end", () => finish(null, text));
      timer = scheduleTimeout(() => {
        finish(new Error("request timeout after " + requestTimeoutMs + " ms"));
        cancelStream(req, new Error("request timeout"));
      }, requestTimeoutMs);
    });
  }

  try {
    try {
      server = http2.createServer();
      server.on("stream", (stream) => {
        stream.respond({ ":status": 200, "content-type": "text/plain" });
        stream.end(body);
      });
      await new Promise((resolve, reject) => {
        server.once("error", reject);
        server.listen(0, "127.0.0.1", resolve);
      });
    } catch (error) {
      const code = error && error.code;
      const message = String((error && error.message) || error || "");
      if (
        code === "ERR_HTTP2_SERVER_UNSUPPORTED" ||
        code === "ERR_NOT_IMPLEMENTED" ||
        /not implemented/i.test(message)
      ) {
        emit({ status: "unsupported", reason: message });
        return;
      }
      throw error;
    }
    const port = server.address().port;
    client = http2.connect("http://127.0.0.1:" + port);
    await new Promise((resolve, reject) => {
      client.once("error", reject);
      client.once("connect", resolve);
    });
    client.on("error", (error) => {
      if (finished) return;
      if (!failure) {
        failure = error;
        abortActive(error);
      }
    });

    const latencies = [];
    let next = 0;
    async function worker() {
      while (!failure && next < requests) {
        next += 1;
        const started = performance.now();
        try {
          const value = await once();
          const elapsed = performance.now() - started;
          if (value !== body) throw new Error("response body mismatch");
          latencies.push(elapsed);
        } catch (error) {
          if (!failure) {
            failure = error;
            abortActive(error);
          }
          return;
        }
      }
    }

    const started = performance.now();
    const workers = [];
    for (let i = 0; i < concurrency; i += 1) workers.push(worker());
    await Promise.all(workers);
    if (failure) throw failure;
    const totalMs = performance.now() - started;
    if (latencies.length !== requests) throw new Error("stream count mismatch: " + latencies.length);
    latencies.sort((a, b) => a - b);

    emit({
      status: "ok",
      metrics: {
        reqPerSec: totalMs > 0 ? requests / (totalMs / 1000) : 0,
        totalMs,
        p50Ms: percentile(latencies, 50),
        p95Ms: percentile(latencies, 95),
        p99Ms: percentile(latencies, 99),
      },
      validation: { requests, streams: latencies.length },
    });
  } finally {
    finished = true;
    abortActive(new Error("benchmark finished"));
    if (client) {
      await boundedClose(() => client.close(), 1000);
      if (typeof client.destroy === "function") {
        try {
          client.destroy();
        } catch {
          // Best effort.
        }
      }
    }
    if (server) {
      await boundedClose(() => new Promise((resolve) => server.close(() => resolve())), 1000);
      if (typeof server.closeAllConnections === "function") {
        try {
          server.closeAllConnections();
        } catch {
          // Best effort.
        }
      }
    }
  }
}

main().catch((error) => {
  emit({ status: "error", error: String((error && error.stack) || error) });
});
`;

export const CRYPTO_SCRIPT = String.raw`
import process from "node:process";
import { readFileSync } from "node:fs";
import { createHash, createHmac } from "node:crypto";
import { performance } from "node:perf_hooks";

function emit(value) { process.stdout.write("BENCH_JSON " + JSON.stringify(value) + "\n"); }
function time(fn) { const started = performance.now(); const value = fn(); return { ms: performance.now() - started, value }; }
function mibs(bytes, ms) { return ms > 0 ? (bytes / 1048576) / (ms / 1000) : 0; }
function sha256(bytes) { return createHash("sha256").update(bytes).digest("hex"); }

async function main() {
  const mode = process.env.BENCH_CRYPTO_MODE || "crypto";
  let zlib;
  try {
    zlib = await import("node:zlib");
  } catch (error) {
    emit({ status: "unsupported", reason: "node:zlib is unavailable: " + String((error && error.message) || error) });
    return;
  }

  const data = readFileSync(process.env.BENCH_CRYPTO_FILE);
  const expected = process.env.BENCH_SHA;
  const iters = Number(process.env.BENCH_ITERS) || 5;
  if (sha256(data) !== expected) throw new Error("fixture digest mismatch");

  const metrics = {};
  const notes = [];
  const validation = { sha256: expected, bytes: data.length };

  function assertCompressed(bytes, kind) {
    const magic = kind === "gzip" ? [0x1f, 0x8b] : [0x28, 0xb5, 0x2f, 0xfd];
    if (bytes.length < magic.length) throw new Error(kind + " output is too short");
    for (let i = 0; i < magic.length; i += 1) {
      if (bytes[i] !== magic[i]) throw new Error(kind + " output does not have a valid " + kind + " header");
    }
    if (bytes.length >= data.length * 0.9) throw new Error(kind + " output did not compress the fixture");
  }

  if (mode === "crypto") {
    const hmacExpected = process.env.BENCH_HMAC;
    const key = process.env.BENCH_KEY;
    if (!hmacExpected || !key) throw new Error("crypto fixture is missing an HMAC expectation or key");
    if (createHmac("sha256", key).update(data).digest("hex") !== hmacExpected) {
      throw new Error("fixture HMAC mismatch");
    }

    const sha = [];
    const hmac = [];
    for (let i = 0; i < iters; i++) {
      const s = time(() => createHash("sha256").update(data).digest("hex"));
      sha.push(s.ms);
      if (s.value !== expected) throw new Error("sha256 mismatch");
      const h = time(() => createHmac("sha256", key).update(data).digest("hex"));
      hmac.push(h.ms);
      if (h.value !== hmacExpected) throw new Error("hmac mismatch");
    }
    metrics.sha256MiBs = mibs(data.length, sha.reduce((a, b) => a + b, 0) / sha.length);
    metrics.hmacSha256MiBs = mibs(data.length, hmac.reduce((a, b) => a + b, 0) / hmac.length);
    validation.hmac = hmacExpected;
  }

  if (mode === "zlib") {
    const gzipFile = process.env.BENCH_GZIP_FILE;
    const gzipSha = process.env.BENCH_GZIP_SHA;
    if (!gzipFile || !gzipSha) throw new Error("independent gzip fixture is missing");
    const gzipFixture = readFileSync(gzipFile);
    if (sha256(gzipFixture) !== gzipSha) throw new Error("gzip fixture digest mismatch");
    if (gzipFixture.length >= data.length * 0.9) throw new Error("gzip fixture is not actually compressed");
    const fixtureDecoded = zlib.gunzipSync(gzipFixture);
    if (sha256(fixtureDecoded) !== expected) throw new Error("gzip fixture does not decode to the raw fixture");

    const gzipTimes = [];
    const gunzipTimes = [];
    let gzipSample = null;
    for (let i = 0; i < iters; i++) {
      const compressed = time(() => zlib.gzipSync(data, { level: 6 }));
      gzipTimes.push(compressed.ms);
      assertCompressed(compressed.value, "gzip");
      if (sha256(zlib.gunzipSync(compressed.value)) !== expected) {
        throw new Error("gzip compressed output does not decode to the raw fixture");
      }
      gzipSample = compressed.value;
      const restored = time(() => zlib.gunzipSync(gzipFixture));
      gunzipTimes.push(restored.ms);
      if (sha256(restored.value) !== expected) throw new Error("gzip fixture round-trip digest mismatch");
    }
    metrics.gzipCompressMiBs = mibs(data.length, gzipTimes.reduce((a, b) => a + b, 0) / gzipTimes.length);
    metrics.gzipDecompressMiBs = mibs(data.length, gunzipTimes.reduce((a, b) => a + b, 0) / gunzipTimes.length);
    validation.gzip = {
      fixtureSha256: gzipSha,
      compressedBytes: gzipSample.length,
      compressedSha256: sha256(gzipSample),
      sampleBase64: gzipSample.toString("base64"),
    };

    const zstdFile = process.env.BENCH_ZSTD_FILE;
    const zstdSha = process.env.BENCH_ZSTD_SHA;
    if (typeof zlib.zstdCompressSync !== "function" || typeof zlib.zstdDecompressSync !== "function") {
      notes.push("zstd is unavailable in this runtime");
    } else if (!zstdFile || !zstdSha) {
      notes.push("independent zstd fixture is unavailable; zstd metrics were skipped");
    } else {
      const zstdFixture = readFileSync(zstdFile);
      if (sha256(zstdFixture) !== zstdSha) throw new Error("zstd fixture digest mismatch");
      if (zstdFixture.length >= data.length * 0.9) throw new Error("zstd fixture is not actually compressed");
      if (sha256(zlib.zstdDecompressSync(zstdFixture)) !== expected) {
        throw new Error("zstd fixture does not decode to the raw fixture");
      }

      const zstdCompress = [];
      const zstdDecompress = [];
      let zstdSample = null;
      for (let i = 0; i < iters; i++) {
        const compressed = time(() => zlib.zstdCompressSync(data));
        zstdCompress.push(compressed.ms);
        assertCompressed(compressed.value, "zstd");
        if (sha256(zlib.zstdDecompressSync(compressed.value)) !== expected) {
          throw new Error("zstd compressed output does not decode to the raw fixture");
        }
        zstdSample = compressed.value;
        const restored = time(() => zlib.zstdDecompressSync(zstdFixture));
        zstdDecompress.push(restored.ms);
        if (sha256(restored.value) !== expected) throw new Error("zstd fixture round-trip digest mismatch");
      }
      metrics.zstdCompressMiBs = mibs(data.length, zstdCompress.reduce((a, b) => a + b, 0) / zstdCompress.length);
      metrics.zstdDecompressMiBs = mibs(data.length, zstdDecompress.reduce((a, b) => a + b, 0) / zstdDecompress.length);
      validation.zstd = {
        fixtureSha256: zstdSha,
        compressedBytes: zstdSample.length,
        compressedSha256: sha256(zstdSample),
        sampleBase64: zstdSample.toString("base64"),
      };
    }
  }

  emit({ status: "ok", metrics, validation, notes });
}

main().catch((error) => {
  emit({ status: "error", error: String((error && error.stack) || error) });
});
`;

export const WORKLOADS = [
  {
    id: "startup-empty",
    family: "startup",
    kind: "startup",
    primary: "ms",
    higher: [],
    samplesDefault: STARTUP_SAMPLES,
    expectedMetrics: ["ms"],
    description: "Cold process startup: `<runtime> -e \"\"`",
  },
  {
    id: "ts-strip-eval",
    family: "typescript",
    kind: "script",
    script: TS_SCRIPT,
    primary: "ms",
    higher: [],
    expectedMetrics: ["ms"],
    description: "Erasable TypeScript strip + dynamic import + checksum",
  },
  {
    id: "fs-small-4k",
    family: "fs",
    kind: "script",
    script: FS_SCRIPT,
    primary: "readSyncMs",
    higher: ["readSyncMiBs", "writeSyncMiBs", "readAsyncMiBs", "writeAsyncMiBs"],
    expectedMetrics: [
      "readSyncMs",
      "writeSyncMs",
      "readAsyncMs",
      "writeAsyncMs",
      "readSyncMiBs",
      "writeSyncMiBs",
      "readAsyncMiBs",
      "writeAsyncMiBs",
    ],
    description: "4 KiB read/write, sync and async",
  },
  {
    id: "fs-large-16m",
    family: "fs",
    kind: "script",
    script: FS_SCRIPT,
    primary: "readSyncMs",
    higher: ["readSyncMiBs", "writeSyncMiBs", "readAsyncMiBs", "writeAsyncMiBs"],
    expectedMetrics: [
      "readSyncMs",
      "writeSyncMs",
      "readAsyncMs",
      "writeAsyncMs",
      "readSyncMiBs",
      "writeSyncMiBs",
      "readAsyncMiBs",
      "writeAsyncMiBs",
    ],
    description: "16 MiB read/write, sync and async",
  },
  {
    id: "fs-stat-readdir",
    family: "fs",
    kind: "script",
    script: FS_SCRIPT,
    primary: "readdirStatSyncMs",
    higher: [],
    expectedMetrics: ["readdirStatSyncMs", "readdirStatAsyncMs"],
    description: "500-entry readdir + stat, sync and async",
  },
  {
    id: "child-process-spawn",
    family: "process",
    kind: "script",
    script: CHILD_SCRIPT,
    primary: "spawnSyncNoOutputMs",
    higher: [],
    expectedMetrics: ["spawnSyncNoOutputMs", "spawnSync64KiBMs", "spawnAsyncNoOutputMs", "spawnAsync64KiBMs"],
    description: "spawnSync/spawn echo, quiet and 64 KiB",
  },
  {
    id: "http-loopback-node",
    family: "http",
    kind: "script",
    script: HTTP_SCRIPT,
    primary: "reqPerSec",
    higher: ["reqPerSec"],
    expectedMetrics: ["reqPerSec", "totalMs", "p50Ms", "p95Ms", "p99Ms"],
    description: "node:http loopback server + keep-alive client",
  },
  {
    id: "http-loopback-vael",
    family: "http",
    kind: "script",
    script: HTTP_SCRIPT,
    primary: "reqPerSec",
    higher: ["reqPerSec"],
    expectedMetrics: ["reqPerSec", "totalMs", "p50Ms", "p95Ms", "p99Ms"],
    description: "vael:http loopback server + node:http client",
  },
  {
    id: "http2-loopback",
    family: "http2",
    kind: "script",
    script: HTTP2_SCRIPT,
    primary: "reqPerSec",
    higher: ["reqPerSec"],
    expectedMetrics: ["reqPerSec", "totalMs", "p50Ms", "p95Ms", "p99Ms"],
    description: "node:http2 multiplexed loopback",
  },
  {
    id: "crypto-sha256-hmac",
    family: "crypto",
    kind: "script",
    script: CRYPTO_SCRIPT,
    primary: "sha256MiBs",
    higher: ["sha256MiBs", "hmacSha256MiBs"],
    expectedMetrics: ["sha256MiBs", "hmacSha256MiBs"],
    description: "1 MiB SHA-256 + HMAC-SHA256",
  },
  {
    id: "zlib-gzip-zstd",
    family: "zlib",
    kind: "script",
    script: CRYPTO_SCRIPT,
    primary: "gzipCompressMiBs",
    higher: ["gzipCompressMiBs", "gzipDecompressMiBs", "zstdCompressMiBs", "zstdDecompressMiBs"],
    expectedMetrics: ["gzipCompressMiBs", "gzipDecompressMiBs"],
    optionalMetricGroups: [["zstdCompressMiBs", "zstdDecompressMiBs"]],
    description: "1 MiB gzip + zstd compress/decompress round-trip",
  },
  {
    id: "npm-warm-cas",
    family: "npm",
    kind: "npm",
    primary: "ms",
    higher: [],
    expectedMetrics: ["ms"],
    description: "Offline warm-CAS resolve + import (`--offline --frozen-lockfile`)",
  },
];

const WORKLOAD_BY_ID = new Map(WORKLOADS.map((workload) => [workload.id, workload]));

function higherIsBetter(workloadId, metric) {
  const workload = WORKLOAD_BY_ID.get(workloadId);
  return Boolean(workload && workload.higher.includes(metric));
}

// ---------------------------------------------------------------------------
// Child process environment
// ---------------------------------------------------------------------------

const TMP_ROOT = process.env.TMPDIR ? resolve(process.env.TMPDIR) : resolve(tmpdir());

function buildScrubbedEnv(workspace) {
  const env = {};
  for (const key of ENV_ALLOWLIST) {
    if (process.env[key] !== undefined) env[key] = process.env[key];
  }
  const tmp = process.env.TMPDIR ? resolve(process.env.TMPDIR) : join(workspace, "tmp");
  ensureDir(tmp);
  const home = join(workspace, "home");
  const cache = join(workspace, "cache");
  ensureDir(home);
  ensureDir(cache);
  env.TMPDIR = tmp;
  env.HOME = home;
  env.USERPROFILE = home;
  env.XDG_CACHE_HOME = cache;
  env.NO_COLOR = "1";
  env.FORCE_COLOR = "0";
  return env;
}

// ---------------------------------------------------------------------------
// Environment and artifact fingerprint
// ---------------------------------------------------------------------------

function git(args) {
  try {
    const result = spawnSync("git", args, { cwd: REPO_ROOT, encoding: "utf8", timeout: 10000 });
    if (result.error || result.status !== 0) return "";
    return (result.stdout || "").trim();
  } catch {
    return "";
  }
}

function probeVersion(bin, env) {
  try {
    const result = spawnSync(bin, ["--version"], {
      encoding: "utf8",
      timeout: 10000,
      env: { PATH: process.env.PATH || "", TMPDIR: env.TMPDIR },
      windowsHide: true,
    });
    if (result.error) return null;
    const line = (result.stdout || "").trim().split(/\r?\n/)[0];
    return line || null;
  } catch {
    return null;
  }
}

function resolveBinary(path) {
  if (process.platform === "win32" && !existsSync(path) && existsSync(`${path}.exe`)) {
    return `${path}.exe`;
  }
  return path;
}

/**
 * Builds the runtime set from CLI options. `vjs`/`vjs-lite` are required by
 * default; `node`/`bun` are optional and silently skipped when not detected
 * unless the caller named them explicitly.
 */
function buildRuntimes(options, env) {
  const explicit = options.runtimes ? new Set(options.runtimes) : null;
  const candidates = [
    { id: "vjs", kind: "vael", path: options.vjs, required: true },
    { id: "vjs-lite", kind: "vael", path: options.lite, required: true },
    { id: "node", kind: "node", path: options.node, required: false },
    { id: "bun", kind: "bun", path: options.bun, required: false },
  ];
  const runtimes = [];
  for (const candidate of candidates) {
    const wanted = explicit ? explicit.has(candidate.id) : true;
    if (!wanted) continue;
    let path = candidate.path;
    if (!path) {
      path = whichSync(candidate.id);
      if (!path) {
        if (explicit || candidate.required) {
          throw usageError(
            `${candidate.id} was not found on PATH; pass --${candidate.id === "vjs-lite" ? "lite" : candidate.id} <path>`,
          );
        }
        continue;
      }
    }
    path = resolveBinary(path);
    if (!existsSync(path)) {
      throw usageError(
        `${candidate.id} binary does not exist: ${path}${
          candidate.kind === "vael" ? " (build it or pass an explicit path)" : ""
        }`,
      );
    }
    runtimes.push({
      id: candidate.id,
      label: candidate.id,
      kind: candidate.kind,
      path,
      version: probeVersion(path, env),
      sha256: candidate.kind === "vael" ? sha256File(path) : null,
    });
  }
  if (runtimes.length === 0) throw usageError("no runtimes selected");
  return runtimes;
}

function collectFingerprint(runtimes, fixtureHashes, options, derived) {
  const cpuList = cpus();
  return {
    schemaVersion: SCHEMA_VERSION,
    kind: RECORD_KIND,
    timestamp: new Date().toISOString(),
    harnessSha256: sha256File(fileURLToPath(import.meta.url)),
    runner: {
      engine: typeof globalThis.Bun !== "undefined" ? "bun" : typeof globalThis.Deno !== "undefined" ? "deno" : "node",
      version: process.versions.bun || globalThis.Deno?.version?.deno || process.version,
    },
    gitCommit: git(["rev-parse", "HEAD"]) || "unknown",
    gitDirty: git(["status", "--porcelain", "--untracked-files=no"]) !== "",
    os: platform(),
    kernel: release(),
    arch: arch(),
    cpuModel: cpuList[0]?.model?.trim() || "unknown",
    cpuCount: cpuList.length,
    totalMemBytes: totalmem(),
    tmpDir: TMP_ROOT,
    profile: options.quick ? "quick" : "full",
    options: {
      warmups: derived.warmups,
      samples: derived.samples,
      startupSamples: derived.startupSamples,
      httpRequests: derived.httpRequests,
      filter: options.filter || null,
    },
    runtimes,
    fixtureHashes,
  };
}

/**
 * Returns the reasons two run records are not directly comparable. An empty
 * array means the environment and build fingerprints match.
 */
export function fingerprintCompatibility(baseline, current) {
  const reasons = [];
  if (baseline.schemaVersion !== current.schemaVersion) reasons.push("schema version");
  for (const field of ["os", "arch", "cpuModel", "kernel"]) {
    if (baseline[field] !== current[field]) reasons.push("environment: " + field);
  }
  if (baseline.gitCommit !== current.gitCommit) reasons.push("build: git commit");
  if (Boolean(baseline.gitDirty) !== Boolean(current.gitDirty)) reasons.push("build: git dirty");
  for (const field of ["runner", "fixtureHashes", "profile", "tmpDir", "harnessSha256"]) {
    if (JSON.stringify(baseline[field]) !== JSON.stringify(current[field]) || baseline[field] == null || current[field] == null) reasons.push("workload: " + field);
  }
  if (baseline.options?.httpRequests !== current.options?.httpRequests || baseline.options?.httpRequests == null) reasons.push("workload: httpRequests");
  const baseMap = new Map((baseline.runtimes || []).map((runtime) => [runtime.id, runtime]));
  for (const runtime of current.runtimes || []) {
    const base = baseMap.get(runtime.id);
    if (!base) {
      reasons.push("build: runtime " + runtime.id + " absent in baseline");
      continue;
    }
    if (runtime.sha256 || base.sha256) {
      if (runtime.sha256 !== base.sha256) reasons.push("build: " + runtime.id + " binary");
    } else if (runtime.version !== base.version) {
      reasons.push("build: " + runtime.id + " version");
    }
  }
  return reasons;
}

// ---------------------------------------------------------------------------
// JSONL baseline handling and regression comparison
// ---------------------------------------------------------------------------

/**
 * Parses a JSONL file, skipping blank and malformed lines. Returns the valid
 * run records and the number of skipped lines so callers can warn.
 */
export function parseJsonl(text) {
  const records = [];
  let skipped = 0;
  for (const line of String(text || "").split(/\r?\n/)) {
    if (!line.trim()) continue;
    try {
      const record = JSON.parse(line);
      if (
        record &&
        record.schemaVersion === SCHEMA_VERSION &&
        record.kind === RECORD_KIND &&
        Array.isArray(record.runtimes) &&
        record.runtimes.every((r) => r && typeof r.id === "string" && typeof r.version === "string") &&
        Array.isArray(record.results) &&
        record.results.every((r) => r && typeof r.workload === "string" && typeof r.runtime === "string" &&
          ["ok", "error", "unsupported"].includes(r.status) && typeof r.primary === "string" &&
          r.stats && typeof r.stats === "object" && !Array.isArray(r.stats) &&
          Object.values(r.stats).every((s) => s && Number.isFinite(s.median) && s.median > 0 && Number.isFinite(s.p95) && s.p95 > 0) &&
          (r.status !== "ok" || !!r.stats[r.primary]))
      ) {
        records.push(record);
      } else {
        skipped += 1;
      }
    } catch {
      skipped += 1;
    }
  }
  return { records, skipped };
}

function resultKey(workload, runtime) {
  return `${workload}\u0000${runtime}`;
}

/**
 * Picks the newest record that has an `ok` result for every key the current
 * run can compare. Filtered runs therefore compare against a full suite
 * record, while a suite change (new metric names) falls back to no baseline.
 */
export function selectBaseline(records, current) {
  const keys = new Map();
  for (const result of current.results) {
    if (result.status === "ok" && result.stats?.[result.primary]) keys.set(resultKey(result.workload, result.runtime), result.primary);
  }
  for (let i = records.length - 1; i >= 0; i -= 1) {
    const record = records[i];
    if (record.schemaVersion !== SCHEMA_VERSION || fingerprintCompatibility(record, current).length) continue;
    const map = new Map(record.results.map((result) => [resultKey(result.workload, result.runtime), result]));
    let covers = true;
    for (const [key, metric] of keys) {
      const base = map.get(key);
      if (!base || base.status !== "ok" || base.primary !== metric || !base.stats?.[metric] || !Number.isFinite(base.stats[metric].median) || base.stats[metric].median <= 0) {
        covers = false;
        break;
      }
    }
    if (covers && keys.size > 0) return record;
  }
  return null;
}

function noiseFloor(metric, stats) {
  const scale = Math.abs(stats.median) * 0.02;
  const spread = Math.max(0, stats.p95 - stats.median);
  const absolute = metric === "ms" || metric.endsWith("Ms") ? 0.1 : 0;
  return Math.max(scale, spread, absolute);
}

/**
 * Compares the primary metric of every `(workload, runtime)` pair present in
 * both records. A regression requires a >10% change *and* an absolute change
 * larger than the baseline noise floor. When the build/environment fingerprint
 * differs, deltas are reported but `flag` is `"incomparable"` and no
 * regression is asserted.
 */
export function compareRuns(baseline, current) {
  const reasons = fingerprintCompatibility(baseline, current);
  const comparable = reasons.length === 0;
  const rows = [];
  const baseMap = new Map(baseline.results.map((result) => [resultKey(result.workload, result.runtime), result]));
  for (const result of current.results) {
    if (result.status !== "ok" || !result.stats) continue;
    const base = baseMap.get(resultKey(result.workload, result.runtime));
    if (!base || base.status !== "ok" || !base.stats) continue;
    const metric = result.primary;
    const baseStats = base.stats[metric];
    const curStats = result.stats[metric];
    if (!baseStats || !curStats) continue;
    const absDelta = curStats.median - baseStats.median;
    const deltaPct = baseStats.median === 0 ? null : (absDelta / baseStats.median) * 100;
    const floor = noiseFloor(metric, baseStats);
    const beyondNoise = Math.abs(absDelta) > floor;
    const beyondThreshold = deltaPct !== null && Math.abs(deltaPct) > 10;
    const higher = higherIsBetter(result.workload, metric);
    const worse = higher ? absDelta < 0 : absDelta > 0;
    const better = higher ? absDelta > 0 : absDelta < 0;
    const regression = comparable && worse && beyondNoise && beyondThreshold;
    const improved = comparable && better && beyondNoise && beyondThreshold;
    rows.push({
      workload: result.workload,
      runtime: result.runtime,
      metric,
      baseline: baseStats.median,
      current: curStats.median,
      baselineP95: baseStats.p95,
      currentP95: curStats.p95,
      deltaPct,
      noiseFloor: floor,
      comparable,
      reasons,
      regression,
      improved,
      flag: !comparable ? "incomparable" : regression ? "REGRESSION" : improved ? "improved" : "stable",
    });
  }
  return { reasons, comparable, rows };
}

// ---------------------------------------------------------------------------
// Process execution
// ---------------------------------------------------------------------------

const ACTIVE_CHILDREN = new Set();

function killProcessTree(pid) {
  if (pid === undefined) return;
  if (process.platform === "win32") {
    try {
      spawnSync("taskkill", ["/pid", String(pid), "/T", "/F"], { stdio: "ignore", windowsHide: true });
    } catch {
      // Already gone.
    }
    return;
  }
  try {
    process.kill(-pid, "SIGKILL");
  } catch {
    try {
      process.kill(pid, "SIGKILL");
    } catch {
      // Already gone.
    }
  }
}

function runChild(bin, args, { cwd, env, timeoutMs }) {
  return new Promise((resolvePromise) => {
    const started = process.hrtime.bigint();
    let child;
    try {
      child = spawn(bin, args, {
        cwd,
        env,
        stdio: ["ignore", "pipe", "pipe"],
        detached: process.platform !== "win32",
        windowsHide: true,
      });
    } catch (error) {
      resolvePromise({
        spawnError: error.message,
        wallMs: 0,
        code: null,
        signal: null,
        timedOut: false,
        stdout: "",
        stderr: "",
      });
      return;
    }
    let stdout = "";
    let stderr = "";
    let timedOut = false;
    let settled = false;
    const append = (current, chunk) => {
      const next = current + chunk.toString("utf8");
      return next.length > OUTPUT_CAP_BYTES ? next.slice(next.length - OUTPUT_CAP_BYTES) : next;
    };
    const pid = child.pid;
    if (pid !== undefined) ACTIVE_CHILDREN.add(pid);
    const timer = setTimeout(() => {
      timedOut = true;
      killProcessTree(pid);
    }, timeoutMs);
    const finish = (outcome) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      if (pid !== undefined) ACTIVE_CHILDREN.delete(pid);
      resolvePromise({
        ...outcome,
        timedOut,
        stdout,
        stderr,
        wallMs: Number(process.hrtime.bigint() - started) / 1e6,
      });
    };
    child.stdout.on("data", (chunk) => {
      stdout = append(stdout, chunk);
    });
    child.stderr.on("data", (chunk) => {
      stderr = append(stderr, chunk);
    });
    child.on("error", (error) => {
      finish({ spawnError: error.message, code: null, signal: null });
    });
    child.on("close", (code, signal) => {
      finish({ spawnError: null, code, signal });
    });
  });
}

function parseResultMarker(stdout) {
  const lines = String(stdout || "").split(/\r?\n/);
  for (let i = lines.length - 1; i >= 0; i -= 1) {
    if (!lines[i].startsWith(RESULT_MARKER)) continue;
    try {
      return JSON.parse(lines[i].slice(RESULT_MARKER.length));
    } catch {
      return null;
    }
  }
  return null;
}

function tail(text, limit = 600) {
  const trimmed = String(text || "").trimEnd();
  return trimmed.length > limit ? trimmed.slice(trimmed.length - limit) : trimmed;
}

function firstLine(text, limit = 120) {
  const line = String(text || "").split(/\r?\n/).find((candidate) => candidate.trim() !== "") || "";
  const trimmed = line.trim();
  return trimmed.length > limit ? `${trimmed.slice(0, limit)}…` : trimmed;
}

function shortJson(value, limit = 44) {
  const text = JSON.stringify(value);
  return text.length > limit ? `${text.slice(0, limit)}…` : text;
}

function invalidResult(message) {
  return { status: "error", error: message };
}

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

function tarHeader(name, size) {
  if (Buffer.byteLength(name) > 99) throw new Error("tar entry name is too long: " + name);
  const header = Buffer.alloc(512);
  header.write(name, 0, 100, "utf8");
  header.write("0000644\0", 100);
  header.write("0000000\0", 108);
  header.write("0000000\0", 116);
  header.write(size.toString(8).padStart(11, "0") + "\0", 124, 12);
  header.write("00000000000\0", 136, 12);
  header.fill(0x20, 148, 156);
  header.write("0", 156);
  header.write("ustar\0", 257);
  header.write("00", 263);
  header.write("0000000\0", 329);
  header.write("0000000\0", 337);
  let checksum = 0;
  for (const byte of header) checksum += byte;
  header.write(checksum.toString(8).padStart(6, "0") + "\0 ", 148, 8);
  return header;
}

function buildTarball(files) {
  const chunks = [];
  for (const [name, data] of files) {
    const bytes = Buffer.from(data);
    chunks.push(tarHeader("package/" + name, bytes.length), bytes, Buffer.alloc((512 - (bytes.length % 512)) % 512));
  }
  chunks.push(Buffer.alloc(1024));
  return Buffer.concat(chunks);
}

/**
 * Seeds a deterministic npm package into a private CAS cache and writes a
 * matching `vael.lock`, so the timed path is `--offline --frozen-lockfile`
 * only and never touches the network.
 */
function seedNpmFixture(root) {
  const cacheHome = join(root, "cache-home");
  const cache = join(cacheHome, "vaeljs", "packages");
  const project = join(root, "project");
  ensureDir(project);

  const packageJson =
    JSON.stringify(
      {
        name: "bench-fixture",
        version: "1.0.0",
        type: "module",
        exports: { ".": "./index.mjs" },
      },
      null,
      2,
    ) + "\n";
  const indexSource = "export const greet = (name) => \"hi \" + name;\n";
  const files = [
    ["package.json", packageJson],
    ["index.mjs", indexSource],
  ];

  const tarball = zlib.gzipSync(buildTarball(files), { level: 9 });
  const sri = "sha512-" + createHash("sha512").update(tarball).digest("base64");
  const tarballSha512Hex = createHash("sha512").update(tarball).digest("hex");
  const origin = "https://registry.npmjs.org";
  const originHash = sha256Hex(Buffer.from(origin));
  const casRoot = join(cache, "cas", "sha256");

  const fileMap = {};
  for (const [name, data] of [...files].sort((a, b) => (a[0] < b[0] ? -1 : 1))) {
    const bytes = Buffer.from(data);
    const digest = sha256Hex(bytes);
    const blobPath = join(casRoot, digest.slice(0, 2), digest.slice(2, 4), digest);
    ensureDir(dirname(blobPath));
    writeReadOnly(blobPath, bytes);
    fileMap[name] = { sha256: digest, size: bytes.length };
  }

  const tree = {
    version: 1,
    integrity: sri,
    files: fileMap,
    skippedNative: [],
    hasBindingGyp: false,
  };
  const treeBytes = Buffer.from(JSON.stringify(tree, null, 2));
  const treeSha256 = sha256Hex(treeBytes);
  const originDir = join(cache, "npm", originHash);
  ensureDir(join(originDir, "archives"));
  ensureDir(join(originDir, "trees"));
  writeReadOnly(join(originDir, "archives", `sha512-${tarballSha512Hex}.tgz`), tarball);
  writeReadOnly(join(originDir, "trees", `sha512-${tarballSha512Hex}.tree`), treeBytes);

  const lock = {
    version: 1,
    specifiers: { "bench-fixture@1.0.0": "bench-fixture@1.0.0" },
    packages: {
      "bench-fixture@1.0.0": {
        version: "1.0.0",
        integrity: sri,
        treeSha256,
        tarballUrl: `${origin}/bench-fixture/-/bench-fixture-1.0.0.tgz`,
        dependencies: {},
      },
    },
  };
  const lockText = JSON.stringify(lock, null, 2) + "\n";
  writeFileSync(join(project, "vael.lock"), lockText);

  const mainPath = join(project, "main.mjs");
  writeFileSync(
    mainPath,
    [
      'import process from "node:process";',
      'import { performance } from "node:perf_hooks";',
      "const started = performance.now();",
      'const module = await import("npm:bench-fixture@1.0.0");',
      "const importMs = performance.now() - started;",
      'const value = module.greet("bench");',
      'if (value !== "hi bench") throw new Error("unexpected npm fixture value: " + value);',
      'process.stdout.write("BENCH_JSON " + JSON.stringify({ status: "ok", metrics: { importMs }, validation: { value } }) + "\\n");',
      "",
    ].join("\n"),
  );

  return {
    cacheHome,
    project,
    mainPath,
    fixtureHashes: {
      integrity: sri,
      treeSha256,
      tarballSha256: sha256Hex(tarball),
      lockSha256: sha256Hex(Buffer.from(lockText)),
      packageJsonSha256: fileMap["package.json"].sha256,
      indexSha256: fileMap["index.mjs"].sha256,
    },
  };
}

/**
 * Produces independently generated compressed fixtures for the zlib workload.
 * The parent's `node:zlib` (or, when a parent lacks zstd, the `zstd` CLI) is the
 * reference implementation; the measured runtime must decode these bytes.
 */
function buildCompressionFixtures(fixturesDir, raw) {
  const gzip = zlib.gzipSync(raw, { level: 6 });
  let zstd = null;
  let zstdSource = null;
  if (typeof zlib.zstdCompressSync === "function") {
    zstd = zlib.zstdCompressSync(raw);
    zstdSource = "parent-zlib";
  } else {
    const cli = whichSync("zstd");
    if (cli) {
      const result = spawnSync(cli, ["-q", "-c", "-3"], { input: raw, maxBuffer: 32 * 1024 * 1024 });
      if (!result.error && result.status === 0) {
        zstd = result.stdout;
        zstdSource = "zstd-cli";
      }
    }
  }
  const gzipPath = join(fixturesDir, "payload-1m.gz");
  writeFileSync(gzipPath, gzip);
  let zstdPath = null;
  if (zstd) {
    zstdPath = join(fixturesDir, "payload-1m.zst");
    writeFileSync(zstdPath, zstd);
  }
  return { gzip, gzipPath, zstd, zstdPath, zstdSource };
}

export function buildFixtures(workspace) {
  const fixturesDir = join(workspace, "fixtures");
  const scriptsDir = join(workspace, "scripts");
  ensureDir(fixturesDir);
  ensureDir(scriptsDir);

  const fs4k = deterministicBytes(4096);
  const fs16m = deterministicBytes(16 * 1024 * 1024);
  const crypto1m = deterministicBytes(1024 * 1024);
  const zlib1m = compressibleBytes(1024 * 1024);
  const fsDir = join(fixturesDir, "fs-dir");
  ensureDir(fsDir);
  const dirEntries = [];
  for (let i = 0; i < 500; i += 1) {
    const name = `f${String(i).padStart(3, "0")}.bin`;
    const bytes = Buffer.from("vaeljs-bench-dir-entry-" + i + "-" + "x".repeat(64));
    writeFileSync(join(fsDir, name), bytes);
    dirEntries.push(`${name}:${bytes.length}`);
  }
  dirEntries.sort();

  writeFileSync(join(fixturesDir, "fs-4k.bin"), fs4k);
  writeFileSync(join(fixturesDir, "fs-16m.bin"), fs16m);
  writeFileSync(join(fixturesDir, "crypto-1m.bin"), crypto1m);
  writeFileSync(join(fixturesDir, "payload-1m.bin"), zlib1m);
  const compression = buildCompressionFixtures(fixturesDir, zlib1m);

  const ts = buildTsFixture();
  const tsPath = join(fixturesDir, "ts-bench.ts");
  writeFileSync(tsPath, ts.source);

  const scripts = {};
  for (const workload of WORKLOADS) {
    if (workload.kind !== "script") continue;
    const scriptPath = join(scriptsDir, workload.id + ".mjs");
    writeFileSync(scriptPath, workload.script);
    scripts[workload.id] = scriptPath;
  }

  const npm = seedNpmFixture(join(workspace, "npm"));
  const cryptoKey = "vaeljs-bench-hmac-key-v1";

  const suiteHash = sha256Hex(
    Buffer.from(
      WORKLOADS.map((workload) => `${workload.id}\n${workload.script || workload.kind}`).join("\n---\n"),
    ),
  );

  return {
    fixtures: {
      fs4kPath: join(fixturesDir, "fs-4k.bin"),
      fs16mPath: join(fixturesDir, "fs-16m.bin"),
      fsDir,
      cryptoPath: join(fixturesDir, "crypto-1m.bin"),
      zlibPath: join(fixturesDir, "payload-1m.bin"),
      gzipPath: compression.gzipPath,
      zstdPath: compression.zstdPath,
      tsPath,
      npm,
    },
    scripts,
    expectations: {
      fs4k: { sha256: sha256Hex(fs4k), bytes: fs4k.length },
      fs16m: { sha256: sha256Hex(fs16m), bytes: fs16m.length },
      fsDir: { count: dirEntries.length, totalBytes: dirEntries.reduce((sum, entry) => sum + Number(entry.split(":")[1]), 0), sha256: sha256Hex(Buffer.from(dirEntries.join("\n"))) },
      crypto: {
        sha256: sha256Hex(crypto1m),
        hmac: createHmac("sha256", cryptoKey).update(crypto1m).digest("hex"),
      },
      zlib: {
        sha256: sha256Hex(zlib1m),
        bytes: zlib1m.length,
        gzip: { fixtureSha256: sha256Hex(compression.gzip), fixtureBytes: compression.gzip.length },
        zstd: compression.zstd
          ? { fixtureSha256: sha256Hex(compression.zstd), fixtureBytes: compression.zstd.length, source: compression.zstdSource }
          : null,
      },
      cryptoKey,
      ts: { expected: ts.expected, blocks: ts.blocks },
    },
    fixtureHashes: {
      suite: suiteHash,
      tsSource: sha256Hex(Buffer.from(ts.source)),
      tsBlocks: ts.blocks,
      fs4k: sha256Hex(fs4k),
      fs16m: sha256Hex(fs16m),
      fsDir: sha256Hex(Buffer.from(dirEntries.join("\n"))),
      crypto1m: sha256Hex(crypto1m),
      zlib1m: sha256Hex(zlib1m),
      gzipFixture: sha256Hex(compression.gzip),
      zstdFixture: compression.zstd ? sha256Hex(compression.zstd) : null,
      npm: npm.fixtureHashes,
    },
  };
}

// ---------------------------------------------------------------------------
// Workload execution
// ---------------------------------------------------------------------------

export function workloadEnv(workload, runtime, ctx) {
  const env = {
    ...ctx.env,
    BENCH_WORK: join(ctx.workRoot, runtime.id),
    BENCH_EXEC: runtime.path,
    BENCH_REQUESTS: String(ctx.httpRequests),
    BENCH_CONCURRENCY: String(HTTP_CONCURRENCY),
    BENCH_ITERS: String(workload.id.startsWith("fs-large") ? 3 : workload.family === "fs" ? 40 : 5),
    BENCH_MODE:
      workload.id === "fs-stat-readdir" ? "statreaddir" : workload.family === "fs" ? "io" : "none",
    BENCH_FS_FILE: workload.id.startsWith("fs-large") ? ctx.fixtures.fs16mPath : ctx.fixtures.fs4kPath,
    BENCH_FS_DIR: ctx.fixtures.fsDir,
    BENCH_COUNT: String(ctx.expectations.fsDir.count),
    BENCH_TOTAL_BYTES: String(ctx.expectations.fsDir.totalBytes),
    BENCH_BYTES: String(
      workload.id.startsWith("fs-large") ? ctx.expectations.fs16m.bytes : ctx.expectations.fs4k.bytes,
    ),
    BENCH_SHA: workload.id.startsWith("fs-large") ? ctx.expectations.fs16m.sha256 : ctx.expectations.fs4k.sha256,
    BENCH_TS_FIXTURE: ctx.fixtures.tsPath,
    BENCH_TS_EXPECTED: String(ctx.expectations.ts.expected),
    BENCH_HTTP_MODE: workload.id === "http-loopback-vael" ? "vael" : "node",
    BENCH_CRYPTO_MODE: workload.family === "zlib" ? "zlib" : workload.family === "crypto" ? "crypto" : "none",
    BENCH_CRYPTO_FILE: workload.family === "zlib" ? ctx.fixtures.zlibPath : ctx.fixtures.cryptoPath,
    BENCH_GZIP_FILE: workload.family === "zlib" ? ctx.fixtures.gzipPath : "",
    BENCH_GZIP_SHA: workload.family === "zlib" ? ctx.expectations.zlib.gzip.fixtureSha256 : "",
    BENCH_ZSTD_FILE: workload.family === "zlib" ? ctx.fixtures.zstdPath || "" : "",
    BENCH_ZSTD_SHA: workload.family === "zlib" ? ctx.expectations.zlib.zstd?.fixtureSha256 || "" : "",
    BENCH_HMAC: workload.family === "crypto" ? ctx.expectations.crypto.hmac : "",
    BENCH_KEY: ctx.expectations.cryptoKey,
  };
  ensureDir(env.BENCH_WORK);
  if (workload.family === "crypto") {
    env.BENCH_SHA = ctx.expectations.crypto.sha256;
  } else if (workload.family === "zlib") {
    env.BENCH_SHA = ctx.expectations.zlib.sha256;
  }
  if (workload.kind === "npm") env.XDG_CACHE_HOME = ctx.fixtures.npm.cacheHome;
  return env;
}

/**
 * Verifies the measured runtime's compressed output with a reference decoder
 * outside the child process. This is what makes an identity "compressor" fail
 * even when the runtime's own round trip is internally consistent.
 */
function verifyCompressionEvidence(validation) {
  if (!validation || typeof validation.sha256 !== "string") {
    throw new Error("missing compression validation");
  }
  for (const kind of ["gzip", "zstd"]) {
    const record = validation[kind];
    if (!record) continue;
    if (
      typeof record.sampleBase64 !== "string" ||
      typeof record.compressedSha256 !== "string" ||
      record.sampleBase64.length > 64 * 1024
    ) {
      throw new Error(`${kind} evidence is missing or too large`);
    }
    const bytes = Buffer.from(record.sampleBase64, "base64");
    if (sha256Hex(bytes) !== record.compressedSha256) {
      throw new Error(`${kind} compressed evidence digest mismatch`);
    }
    let decoded;
    if (kind === "gzip") {
      decoded = zlib.gunzipSync(bytes);
    } else if (typeof zlib.zstdDecompressSync === "function") {
      decoded = zlib.zstdDecompressSync(bytes);
    } else {
      const cli = whichSync("zstd");
      if (!cli) continue;
      const result = spawnSync(cli, ["-d", "-q", "-c"], { input: bytes, maxBuffer: 32 * 1024 * 1024 });
      if (result.error || result.status !== 0) throw new Error("zstd reference decode failed");
      decoded = result.stdout;
    }
    if (sha256Hex(decoded) !== validation.sha256) {
      throw new Error(`${kind} independent decode digest mismatch`);
    }
  }
}

async function runOne(workload, runtime, ctx) {
  if (workload.kind === "startup") {
    const outcome = await runChild(runtime.path, ["-e", ""], {
      cwd: ctx.startupDir,
      env: workloadEnv(workload, runtime, ctx),
      timeoutMs: ctx.timeoutMs,
    });
    if (outcome.spawnError) return invalidResult(outcome.spawnError);
    if (outcome.timedOut) return invalidResult(`timed out after ${ctx.timeoutMs} ms`);
    if (outcome.code !== 0) return invalidResult(`exit ${outcome.code}: ${tail(outcome.stderr)}`);
    return { status: "ok", wallMs: outcome.wallMs, metrics: { ms: outcome.wallMs }, validation: { exitCode: 0 } };
  }

  if (workload.kind === "npm") {
    if (runtime.kind !== "vael") {
      return {
        status: "unsupported",
        reason: "npm: CAS resolve+import is only implemented for VaelJS runtimes",
      };
    }
    const outcome = await runChild(
      runtime.path,
      ["--offline", "--frozen-lockfile", ctx.fixtures.npm.mainPath],
      {
        cwd: ctx.fixtures.npm.project,
        env: workloadEnv(workload, runtime, ctx),
        timeoutMs: ctx.timeoutMs,
      },
    );
    if (outcome.spawnError) return invalidResult(outcome.spawnError);
    if (outcome.timedOut) return invalidResult(`timed out after ${ctx.timeoutMs} ms`);
    const parsed = parseResultMarker(outcome.stdout);
    if (outcome.code !== 0) {
      return invalidResult(`exit ${outcome.code}: ${tail(parsed?.error || outcome.stderr)}`);
    }
    if (!parsed) return invalidResult(`missing ${RESULT_MARKER} result: ${tail(outcome.stderr)}`);
    if (parsed.status === "unsupported") return { status: "unsupported", reason: parsed.reason };
    if (parsed.status !== "ok") return invalidResult(parsed.error || "npm workload failed");
    if (parsed.validation?.value !== "hi bench") return invalidResult("npm fixture validation failed");
    return {
      status: "ok",
      wallMs: outcome.wallMs,
      metrics: { ms: outcome.wallMs, importMs: parsed.metrics?.importMs ?? 0 },
      validation: parsed.validation,
    };
  }

  const scriptPath = ctx.scripts[workload.id];
  const args = runtime.kind === "vael" ? ["--no-config", scriptPath] : [scriptPath];
  const outcome = await runChild(runtime.path, args, {
    cwd: join(ctx.workRoot, runtime.id),
    env: workloadEnv(workload, runtime, ctx),
    timeoutMs: ctx.timeoutMs,
  });
  if (outcome.spawnError) return invalidResult(outcome.spawnError);
  if (outcome.timedOut) return invalidResult(`timed out after ${ctx.timeoutMs} ms`);
  const parsed = parseResultMarker(outcome.stdout);
  if (!parsed) {
    return invalidResult(`missing ${RESULT_MARKER} result (exit ${outcome.code}): ${tail(outcome.stderr)}`);
  }
  if (parsed.status === "unsupported") return { status: "unsupported", reason: parsed.reason || "unsupported" };
  if (parsed.status !== "ok") return invalidResult(parsed.error || "workload failed");
  if (outcome.code !== 0) return invalidResult(`exit ${outcome.code}: ${tail(outcome.stderr)}`);
  if (!parsed.validation) return invalidResult("workload returned no validation data");
  if (workload.family === "zlib") {
    try {
      verifyCompressionEvidence(parsed.validation);
    } catch (error) {
      return invalidResult(`compression evidence: ${error.message}`);
    }
  }
  return {
    status: "ok",
    wallMs: outcome.wallMs,
    metrics: parsed.metrics || {},
    validation: parsed.validation,
    notes: parsed.notes || null,
  };
}

function shuffle(values) {
  const copy = [...values];
  for (let i = copy.length - 1; i > 0; i -= 1) {
    const j = Math.floor(Math.random() * (i + 1));
    [copy[i], copy[j]] = [copy[j], copy[i]];
  }
  return copy;
}

export function emptyState() {
  return {
    status: null,
    samples: {},
    stats: {},
    validation: null,
    validationConsistent: true,
    unsupportedReason: null,
    error: null,
    notes: null,
    wallMs: [],
    terminal: false,
  };
}

/**
 * Validates one measured metric vector against the workload contract. Returns a
 * human-readable reason string, or `null` when the vector is complete and every
 * metric is a positive finite number.
 *
 * The contract (`{ expectedMetrics, optionalMetricGroups }`) is declared per
 * workload in `WORKLOADS`. Required keys are enforced on *every* sample,
 * including the first, so a partial sample can never define the schema.
 * Optional groups (for example the zstd pair) must be all-or-nothing: either the
 * capability/fixture was available and both metrics are present, or the sample
 * omits the whole group.
 */
export function validateMetricVector(metrics, contract) {
  if (!metrics || typeof metrics !== "object" || Array.isArray(metrics)) return "missing metric vector";
  const keys = Object.keys(metrics);
  if (keys.length === 0) return "empty metric vector";
  for (const key of keys) {
    const value = metrics[key];
    if (typeof value !== "number" || !Number.isFinite(value) || value <= 0) {
      return `metric ${key} is not a positive finite number`;
    }
  }
  for (const key of contract?.expectedMetrics || []) {
    if (!(key in metrics)) return `missing required metric ${key}`;
  }
  for (const group of contract?.optionalMetricGroups || []) {
    const present = group.filter((key) => key in metrics);
    if (present.length !== 0 && present.length !== group.length) {
      return `incomplete optional metric group ${group.join(", ")}`;
    }
  }
  return null;
}

export function mergeSample(state, metrics, validation, contract = null) {
  const problem = validateMetricVector(metrics, contract);
  if (problem) {
    state.status = "error";
    state.error = `invalid or incomplete metric vector: ${problem}`;
    state.terminal = true;
    return;
  }
  const keys = Object.keys(metrics).sort();
  const known = Object.keys(state.samples).sort();
  if (known.length > 0 && JSON.stringify(keys) !== JSON.stringify(known)) {
    state.status = "error";
    state.error = "metric key set changed between samples";
    state.terminal = true;
    return;
  }
  for (const [metric, value] of Object.entries(metrics)) {
    if (!state.samples[metric]) state.samples[metric] = [];
    state.samples[metric].push(value);
  }
  if (state.validation === null) {
    state.validation = validation;
  } else if (JSON.stringify(state.validation) !== JSON.stringify(validation)) {
    state.validationConsistent = false;
    state.status = "error";
    state.error = "inconsistent validation across samples";
    state.terminal = true;
  }
}

export function finalizeState(workload, runtime, state) {
  const stats = {};
  for (const [metric, values] of Object.entries(state.samples)) {
    const summary = summarize(values);
    if (summary) stats[metric] = summary;
  }
  const result = {
    workload: workload.id,
    family: workload.family,
    runtime: runtime.id,
    status: state.status || (Object.keys(stats).length > 0 ? "ok" : "error"),
    primary: workload.primary,
    higher: workload.higher,
    samples: state.samples,
    stats,
    validation: state.validation,
    validationConsistent: state.validationConsistent,
    unsupportedReason: state.unsupportedReason,
    error: state.error,
    notes: state.notes,
    processWallMs: state.wallMs,
  };
  if (result.status === "ok") {
    if (!stats[workload.primary]) {
      result.status = "error";
      result.error = `primary metric ${workload.primary} was not reported`;
    } else {
      const missing = (workload.expectedMetrics || []).filter((metric) => !stats[metric]);
      if (missing.length > 0) {
        result.status = "error";
        result.error = `missing required metric(s): ${missing.join(", ")}`;
      }
    }
  }
  if (result.status !== "ok") {
    result.samples = {};
    result.stats = {};
  }
  return result;
}

async function executeWorkload(workload, runtimes, ctx) {
  const samples = ctx.samplesFor(workload);
  const totalRounds = ctx.warmups + samples;
  const states = new Map(runtimes.map((runtime) => [runtime.id, emptyState()]));

  for (let round = 0; round < totalRounds; round += 1) {
    const measured = round >= ctx.warmups;
    for (const runtime of shuffle(runtimes)) {
      const state = states.get(runtime.id);
      if (state.terminal) continue;
      const outcome = await runOne(workload, runtime, ctx);
      if (outcome.status === "unsupported") {
        state.status = "unsupported";
        state.unsupportedReason = outcome.reason;
        state.terminal = true;
        continue;
      }
      if (outcome.status === "error") {
        state.status = "error";
        state.error = outcome.error;
        state.terminal = true;
        continue;
      }
      if (typeof outcome.wallMs === "number") state.wallMs.push(outcome.wallMs);
      if (outcome.notes) state.notes = outcome.notes;
      if (!measured) continue;
      mergeSample(state, outcome.metrics, outcome.validation, workload);
    }
  }

  return runtimes.map((runtime) => finalizeState(workload, runtime, states.get(runtime.id)));
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

function formatMetric(metric, value) {
  if (value === null || value === undefined || !Number.isFinite(value)) return "-";
  if (metric === "reqPerSec") return `${value.toFixed(0)} req/s`;
  if (metric.endsWith("MiBs")) return `${value.toFixed(1)} MiB/s`;
  if (metric.endsWith("Ms") || metric === "ms") return `${value.toFixed(2)} ms`;
  return value.toFixed(2);
}

function renderTable(headers, rows) {
  const widths = headers.map((header, index) =>
    Math.max(header.length, ...rows.map((row) => String(row[index] ?? "").length)),
  );
  const line = (cells) =>
    cells
      .map((cell, index) => String(cell ?? "").padEnd(widths[index]))
      .join("  ")
      .trimEnd();
  return [line(headers), line(widths.map((width) => "-".repeat(width))), ...rows.map(line)].join("\n");
}

function renderRun(record) {
  const lines = [];
  const shortCommit = (record.gitCommit || "unknown").slice(0, 12);
  lines.push(
    `Benchmark run: ${new Set(record.results.map((result) => result.workload)).size} workloads × ` +
      `${record.runtimes.length} runtimes (${record.profile})`,
  );
  lines.push(
    `Fingerprint: commit ${shortCommit}${record.gitDirty ? " (dirty)" : ""} · ` +
      `${record.os} ${record.kernel} · ${record.arch} · ${record.cpuModel} × ${record.cpuCount}`,
  );
  lines.push(
    `Runtimes: ${record.runtimes
      .map((runtime) => `${runtime.id} ${runtime.version || "unknown"}`)
      .join(", ")}`,
  );
  lines.push("");
  const rows = record.results.map((result) => {
    if (result.status === "ok") {
      const stats = result.stats[result.primary];
      return [
        result.workload,
        result.runtime,
        "ok",
        formatMetric(result.primary, stats?.median),
        formatMetric(result.primary, stats?.p95),
        result.validationConsistent ? shortJson(result.validation) : "INCONSISTENT",
      ];
    }
    return [
      result.workload,
      result.runtime,
      result.status,
      "-",
      "-",
      result.status === "unsupported" ? firstLine(result.unsupportedReason, 70) : firstLine(result.error, 70),
    ];
  });
  lines.push(renderTable(["workload", "runtime", "status", "median", "p95", "validation"], rows));
  return lines.join("\n");
}

function renderComparison(comparison, baseline) {
  const lines = [];
  lines.push("");
  lines.push(
    `Baseline: ${baseline.timestamp} · commit ${(baseline.gitCommit || "unknown").slice(0, 12)}` +
      `${baseline.gitDirty ? " (dirty)" : ""} · profile ${baseline.profile}`,
  );
  if (comparison.reasons.length > 0) {
    lines.push(`Incomparable fingerprints: ${comparison.reasons.join(", ")}`);
  }
  if (comparison.rows.length === 0) {
    lines.push("No comparable (workload, runtime) rows.");
    return lines.join("\n");
  }
  const rows = comparison.rows.map((row) => [
    row.workload,
    row.runtime,
    row.metric,
    formatMetric(row.metric, row.baseline),
    formatMetric(row.metric, row.current),
    row.deltaPct === null ? "-" : `${row.deltaPct >= 0 ? "+" : ""}${row.deltaPct.toFixed(1)}%`,
    `±${formatMetric(row.metric, row.noiseFloor)}`,
    row.flag,
  ]);
  lines.push(
    renderTable(["workload", "runtime", "metric", "baseline", "current", "delta", "noise", "flag"], rows),
  );
  const regressions = comparison.rows.filter((row) => row.regression).length;
  lines.push(
    `${regressions} regression(s); threshold: >10% and delta > noise floor. ` +
      "Incomparable rows are shown but never flagged as regressions.",
  );
  return lines.join("\n");
}

// ---------------------------------------------------------------------------
// Main
// ---------------------------------------------------------------------------

let TEMP_WORKSPACE = null;
let SIGNALS_INSTALLED = false;

function installSignalHandlers() {
  if (SIGNALS_INSTALLED) return;
  SIGNALS_INSTALLED = true;
  for (const [signal, code] of [
    ["SIGINT", 130],
    ["SIGTERM", 143],
  ]) {
    process.once(signal, () => {
      for (const pid of ACTIVE_CHILDREN) killProcessTree(pid);
      ACTIVE_CHILDREN.clear();
      if (TEMP_WORKSPACE) {
        try {
          rmSync(TEMP_WORKSPACE, { recursive: true, force: true });
        } catch {
          // Best effort during shutdown.
        }
      }
      process.exit(code);
    });
  }
}

export function selectWorkloads(filter) {
  if (!filter) return WORKLOADS;
  // Literal chunks only: CLI input is never compiled or executed as a regex.
  const alternatives = filter.split(",").flatMap((part) => part.split("|"));
  return WORKLOADS.filter(({ id }) => alternatives.some((pattern) => {
    const anchoredStart = pattern.startsWith("^");
    const anchoredEnd = pattern.endsWith("$");
    if (anchoredStart) pattern = pattern.slice(1);
    if (anchoredEnd) pattern = pattern.slice(0, -1);
    const chunks = pattern.split("*");
    let position = 0;
    for (let i = 0; i < chunks.length; i += 1) {
      const chunk = chunks[i];
      const index = anchoredEnd && i === chunks.length - 1
        ? id.length - chunk.length
        : id.indexOf(chunk, position);
      if (index < position || !id.startsWith(chunk, index)) return false;
      if (anchoredStart && i === 0 && index !== 0) return false;
      position = index + chunk.length;
    }
    return true;
  }));
}

async function main() {
  let options;
  try {
    options = parseArgs(process.argv.slice(2));
  } catch (error) {
    console.error(`bench: ${error.message}`);
    process.exitCode = error.usage ? 2 : 1;
    return;
  }
  if (options.help) {
    process.stdout.write(USAGE);
    return;
  }
  if (options.selfTest) {
    const engine = typeof Deno !== "undefined" ? "deno" : process.versions.bun ? "bun" : "node";
    const executable = engine === "deno" ? Deno.execPath() : process.execPath;
    const args = engine === "deno"
      ? ["test", "--allow-all", join(SCRIPT_DIR, "run.test.mjs")]
      : engine === "bun"
        ? ["test", join(SCRIPT_DIR, "run.test.mjs")]
        : ["--test", join(SCRIPT_DIR, "run.test.mjs")];
    const testRun = spawnSync(executable, args, { stdio: "inherit", env: process.env });
    process.exitCode = testRun.status ?? 1;
    return;
  }

  let workloads;
  try {
    workloads = selectWorkloads(options.filter);
    if (workloads.length === 0) {
      throw usageError(`no workloads matched --filter ${JSON.stringify(options.filter)}`);
    }
  } catch (error) {
    console.error(`bench: ${error.message}`);
    process.exitCode = error.usage ? 2 : 1;
    return;
  }

  ensureDir(TMP_ROOT);
  if (!process.env.TMPDIR) {
    console.error(`bench: TMPDIR is not set; using ${TMP_ROOT}. Set TMPDIR for reproducible I/O.`);
  }
  const workspace = mkdtempSync(join(TMP_ROOT, "vaeljs-bench-"));
  TEMP_WORKSPACE = workspace;
  try {
  installSignalHandlers();

  const env = buildScrubbedEnv(workspace);
  const warmups = options.warmups ?? (options.quick ? 1 : DEFAULT_WARMUPS);
  const httpRequests = options.quick ? QUICK_HTTP_REQUESTS : FULL_HTTP_REQUESTS;
  const timeoutMs = options.quick ? QUICK_TIMEOUT_MS : FULL_TIMEOUT_MS;

    const runtimes = buildRuntimes(options, env);
    const built = buildFixtures(workspace);
    const fixtureHashes = built.fixtureHashes;
    const workRoot = join(workspace, "work");
    ensureDir(workRoot);
    const startupDir = join(workspace, "startup");
    ensureDir(startupDir);

    const ctx = {
      env,
      warmups,
      timeoutMs,
      httpRequests,
      fixtures: built.fixtures,
      scripts: built.scripts,
      expectations: built.expectations,
      workRoot,
      startupDir,
      samplesFor: (workload) => options.samples ?? (options.quick ? 3 : workload.samplesDefault || DEFAULT_SAMPLES),
    };

    const record = collectFingerprint(runtimes, fixtureHashes, options, {
      warmups,
      samples: options.samples ?? (options.quick ? 3 : DEFAULT_SAMPLES),
      startupSamples: options.samples ?? (options.quick ? 3 : STARTUP_SAMPLES),
      httpRequests,
    });

    const allResults = [];
    for (const workload of workloads) {
      const results = await executeWorkload(workload, runtimes, ctx);
      allResults.push(...results);
    }
    record.results = allResults;

    console.log(renderRun(record));

    if (options.compare) {
      try {
        const { records, skipped } = parseJsonl(readFileSync(options.compare, "utf8"));
        if (skipped > 0) console.error(`bench: skipped ${skipped} malformed line(s) in ${options.compare}`);
        const baseline = selectBaseline(records, record);
        if (!baseline) {
          console.log("");
          console.log(`No compatible baseline record found in ${options.compare}.`);
        } else {
          console.log(renderComparison(compareRuns(baseline, record), baseline));
        }
      } catch (error) {
        if (!error || error.code !== "ENOENT") throw error;
        console.error("bench: --compare file does not exist");
        process.exitCode = 2;
      }
    }

    if (options.jsonl) {
      ensureDir(dirname(options.jsonl));
      const line = JSON.stringify(record);
      // Inspect and append through the same descriptor, even if the path changes.
      const fd = openSync(options.jsonl, "a+");
      try {
        const { size } = fstatSync(fd);
        let prefix = "";
        if (size > 0) {
          const lastByte = Buffer.alloc(1);
          if (readSync(fd, lastByte, 0, 1, size - 1) === 1 && lastByte[0] !== 10) prefix = "\n";
        }
        writeSync(fd, prefix + line + "\n");
      } finally {
        closeSync(fd);
      }
      console.log(`JSONL record appended: ${options.jsonl}`);
    }

    const errors = allResults.filter((result) => result.status === "error").length;
    const unsupported = allResults.filter((result) => result.status === "unsupported").length;
    console.log("");
    console.log(
      `Result: ${allResults.length} (workload, runtime) rows · ` +
        `${allResults.length - errors - unsupported} ok · ${unsupported} unsupported · ${errors} error(s)`,
    );
    if (errors > 0) process.exitCode = 1;
    else if (unsupported === allResults.length) process.exitCode = 2;
  } finally {
    if (TEMP_WORKSPACE) {
      try {
        rmSync(TEMP_WORKSPACE, { recursive: true, force: true });
      } catch {
        console.error("bench: workspace cleanup failed");
        process.exitCode = 1;
      }
      TEMP_WORKSPACE = null;
    }
  }
}

const invokedPath = process.argv[1] ? resolve(process.argv[1]) : "";
if (invokedPath === fileURLToPath(import.meta.url)) {
  await main();
}
