import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import * as zlib from "node:zlib";

import {
  CRYPTO_SCRIPT,
  FS_SCRIPT,
  HTTP2_SCRIPT,
  HTTP_SCRIPT,
  WORKLOADS,
  compareRuns,
  emptyState,
  finalizeState,
  fingerprintCompatibility,
  mergeSample,
  parseArgs,
  parseJsonl,
  selectBaseline,
  selectWorkloads,
  sha256Hex,
  validateMetricVector,
} from "./run.mjs";

const TMP_ROOT = resolve(process.env.TMPDIR || tmpdir());
const RUNNER_PREFIX = typeof globalThis.Deno !== "undefined" ? ["run", "-A"] : [];
const RUNNER = process.execPath;

test("workload filters use literals, anchors, wildcards and alternatives, not regex", () => {
  const ids = (pattern) => selectWorkloads(pattern).map(({ id }) => id);
  assert.deepEqual(ids("startup-empty"), ["startup-empty"]);
  assert.deepEqual(ids("^startup-empty$"), ["startup-empty"]);
  assert.deepEqual(ids("^startup"), ["startup-empty"]);
  assert.deepEqual(ids("empty$"), ["startup-empty"]);
  assert.deepEqual(ids("^start*empty$"), ["startup-empty"]);
  assert.deepEqual(ids("^*start*empty*$"), ["startup-empty"]);
  assert.deepEqual(ids("startup-empty|npm-warm-cas"), ["startup-empty", "npm-warm-cas"]);
  assert.deepEqual(ids("startup-empty,npm-warm-cas"), ["startup-empty", "npm-warm-cas"]);
  assert.deepEqual(ids("^empty"), []);
  assert.deepEqual(ids("startup$"), []);
  assert.deepEqual(ids("^startup-empty*startup$"), []);
  for (const literal of ["[", ".*", "(a+)+$", "startup.empty"]) {
    assert.deepEqual(ids(literal), []);
  }
  assert.equal(ids("*").length, WORKLOADS.length);
});

function scratch() {
  mkdirSync(TMP_ROOT, { recursive: true });
  return mkdtempSync(join(TMP_ROOT, "vaeljs-bench-test-"));
}

function withScratch(fn) {
  const root = scratch();
  try {
    return fn(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

function record(overrides = {}) {
  return {
    schemaVersion: 1,
    kind: "bench-run",
    timestamp: "2026-01-01T00:00:00.000Z",
    gitCommit: "abcdef0123456789",
    gitDirty: false,
    os: "linux",
    kernel: "6.0.0",
    arch: "x64",
    cpuModel: "Test CPU",
    profile: "quick",
    runner: { engine: "bun", version: "1" },
    fixtureHashes: { suite: "a" },
    tmpDir: "disk",
    harnessSha256: "abc",
    options: { httpRequests: 100 },
    runtimes: [{ id: "node", version: "v26.0.0", sha256: null }],
    results: [
      {
        workload: "startup-empty",
        runtime: "node",
        status: "ok",
        primary: "ms",
        stats: { ms: { n: 7, median: 0.1, p95: 0.1, min: 0.1, max: 0.1 } },
      },
    ],
    ...overrides,
  };
}

function parseMarker(stdout) {
  const line = String(stdout || "")
    .split(/\r?\n/)
    .filter((candidate) => candidate.startsWith("BENCH_JSON "))
    .at(-1);
  return line ? JSON.parse(line.slice("BENCH_JSON ".length)) : null;
}

function runScript(root, name, source, env, timeout = 20000) {
  const file = join(root, `${name}-${process.pid}-${Math.random().toString(16).slice(2)}.mjs`);
  writeFileSync(file, source);
  const started = Date.now();
  const outcome = spawnSync(RUNNER, [...RUNNER_PREFIX, file], {
    encoding: "utf8",
    env: { PATH: process.env.PATH || "", TMPDIR: root, ...env },
    timeout,
    maxBuffer: 4 * 1024 * 1024,
  });
  return {
    status: outcome.status,
    signal: outcome.signal,
    error: outcome.error,
    stdout: outcome.stdout,
    stderr: outcome.stderr,
    elapsedMs: Date.now() - started,
    result: parseMarker(outcome.stdout),
  };
}

function deterministic(size) {
  const out = Buffer.allocUnsafe(size);
  for (let i = 0; i < size; i += 1) out[i] = (i * 31 + 17) & 0xff;
  return out;
}

function compressible(size) {
  const line = Buffer.from("vaeljs-bench-compressible-payload-0123456789abcdef\n", "utf8");
  const out = Buffer.allocUnsafe(size);
  for (let offset = 0; offset < size; offset += line.length) {
    line.copy(out, offset, 0, Math.min(line.length, size - offset));
  }
  return out;
}

/** A complete `fs-small-4k` / `fs-large-16m` metric vector. */
function fsIoMetrics(overrides = {}) {
  return {
    readSyncMs: 1,
    writeSyncMs: 1,
    readAsyncMs: 1,
    writeAsyncMs: 1,
    readSyncMiBs: 1,
    writeSyncMiBs: 1,
    readAsyncMiBs: 1,
    writeAsyncMiBs: 1,
    ...overrides,
  };
}

test("argument boundary rejects ambiguous and unsafe values", () => {
  for (const args of [
    ["--quick=false"],
    ["--vjs", "--quick"],
    ["--samples", "9007199254740992"],
    ["--samples", "0"],
    ["--warmups", "-1"],
    ["--runtimes", "vjs,unknown"],
  ]) {
    assert.throws(() => parseArgs(args), undefined, args.join(" "));
  }
  assert.equal(parseArgs([]).quick, false);
  assert.equal(parseArgs(["--quick"]).quick, true);
});

test("missing values cannot consume a recognized option token", () => {
  for (const args of [
    ["--vjs", "-h"],
    ["--jsonl", "-h"],
    ["--filter", "--help"],
    ["--node", "--quick"],
    ["--bun", "--self-test"],
  ]) {
    assert.throws(() => parseArgs(args), /missing value/, args.join(" "));
  }
  // A real value still parses, including one that merely contains a dash.
  assert.equal(parseArgs(["--filter", "fs-"]).filter, "fs-");
});

test("malformed JSONL records are counted and never crash selection", () => {
  const parsed = parseJsonl(
    JSON.stringify({ schemaVersion: 1, kind: "bench-run", runtimes: [], results: [null] }),
  );
  assert.equal(parsed.skipped, 1);
  assert.equal(parsed.records.length, 0);
  assert.equal(selectBaseline(parsed.records, record()), null);
});

test("baseline selection prefers a compatible record with primary metric coverage", () => {
  const current = record();
  const good = record();
  const incompatible = record();
  incompatible.kernel = "different";
  assert.equal(selectBaseline([good, incompatible], current), good);

  delete good.results[0].stats.ms;
  assert.equal(selectBaseline([good], current), null);

  const older = record();
  const newer = record();
  newer.kernel = "different";
  assert.equal(selectBaseline([older, newer], current), older);
});

test("workload fingerprint covers fixtures, runner, profile, disk, harness and request count", () => {
  const a = record();
  const b = record();
  b.fixtureHashes.suite = "different";
  b.runner.version = "different";
  b.profile = "full";
  b.tmpDir = "other-disk";
  b.harnessSha256 = "other";
  b.options.httpRequests = 500;
  const reasons = fingerprintCompatibility(a, b);
  for (const expected of [
    "workload: runner",
    "workload: fixtureHashes",
    "workload: profile",
    "workload: tmpDir",
    "workload: harnessSha256",
    "workload: httpRequests",
  ]) {
    assert.ok(reasons.includes(expected), expected);
  }
});

test("millisecond metric has an absolute 0.1 ms noise floor", () => {
  const a = record();
  const b = record();
  b.results[0].stats.ms.median = 0.15;
  const row = compareRuns(a, b).rows[0];
  assert.equal(row.noiseFloor, 0.1);
  assert.equal(row.regression, false);
});

test("inconsistent validations are terminal errors with empty samples", () => {
  const workload = WORKLOADS.find((candidate) => candidate.id === "fs-small-4k");
  const state = emptyState();
  mergeSample(state, fsIoMetrics(), { checksum: 1 }, workload);
  mergeSample(state, fsIoMetrics({ readSyncMs: 2 }), { checksum: 2 }, workload);
  const result = finalizeState(workload, { id: "node" }, state);
  assert.equal(result.status, "error");
  assert.equal(result.validationConsistent, false);
  assert.deepEqual(result.samples, {});
  assert.deepEqual(result.stats, {});

  const invalid = emptyState();
  mergeSample(invalid, fsIoMetrics({ readSyncMs: 0 }), { checksum: 1 }, workload);
  const invalidResult = finalizeState(workload, { id: "node" }, invalid);
  assert.equal(invalidResult.status, "error");
  assert.match(invalidResult.error, /invalid or incomplete metric vector/);
});

test("every sample must match the workload's declared required metric keys", () => {
  const workload = WORKLOADS.find((candidate) => candidate.id === "fs-small-4k");

  // A partial *first* sample cannot define the schema.
  assert.match(validateMetricVector({ readSyncMs: 1 }, workload), /missing required metric writeSyncMs/);
  const partial = emptyState();
  mergeSample(partial, { readSyncMs: 1 }, { checksum: 1 }, workload);
  assert.equal(partial.status, "error");
  assert.equal(partial.terminal, true);
  const partialResult = finalizeState(workload, { id: "node" }, partial);
  assert.equal(partialResult.status, "error");
  assert.match(partialResult.error, /invalid or incomplete metric vector/);
  assert.deepEqual(partialResult.stats, {});

  // Repeating the same incomplete vector never rescues it.
  const repeated = emptyState();
  mergeSample(repeated, { readSyncMs: 1 }, { checksum: 1 }, workload);
  mergeSample(repeated, { readSyncMs: 2 }, { checksum: 2 }, workload);
  assert.deepEqual(repeated.samples, {});

  // A complete first sample still scores.
  assert.equal(validateMetricVector(fsIoMetrics(), workload), null);
  const complete = emptyState();
  mergeSample(complete, fsIoMetrics(), { checksum: 1 }, workload);
  const okResult = finalizeState(workload, { id: "node" }, complete);
  assert.equal(okResult.status, "ok");
  assert.equal(okResult.stats.readSyncMs.n, 1);

  // Optional groups are all-or-nothing: a lone zstd metric is incomplete.
  const zlib = WORKLOADS.find((candidate) => candidate.id === "zlib-gzip-zstd");
  assert.match(
    validateMetricVector({ gzipCompressMiBs: 1, gzipDecompressMiBs: 1, zstdCompressMiBs: 1 }, zlib),
    /incomplete optional metric group/,
  );
  assert.equal(validateMetricVector({ gzipCompressMiBs: 1, gzipDecompressMiBs: 1 }, zlib), null);
});

test("filesystem child rejects a no-op async write", () =>
  withScratch((root) => {
    const data = deterministic(4096);
    const file = join(root, "fs-4k.bin");
    writeFileSync(file, data);
    mkdirSync(join(root, "work"), { recursive: true });
    const mutated = FS_SCRIPT.replace(
      "async function main() {",
      "fsp.writeFile = async () => {};\nasync function main() {",
    );
    const outcome = runScript(root, "fs-noop", mutated, {
      BENCH_MODE: "io",
      BENCH_WORK: join(root, "work"),
      BENCH_ITERS: "1",
      BENCH_FS_FILE: file,
      BENCH_SHA: sha256Hex(data),
      BENCH_BYTES: String(data.length),
    });
    assert.notEqual(outcome.error?.code, "ETIMEDOUT");
    assert.equal(outcome.result?.status, "error");
    assert.match(outcome.result.error, /written digest mismatch|ENOENT/);
  }));

test("filesystem child rejects a no-op async write onto a stale output file", () =>
  withScratch((root) => {
    const data = deterministic(4096);
    const file = join(root, "fs-4k.bin");
    writeFileSync(file, data);
    const work = join(root, "work");
    mkdirSync(work, { recursive: true });
    // Simulate a prior round: both destinations already hold the exact bytes a
    // successful write would produce. Without an unlink before each timed write,
    // a no-op writer would pass the post-write digest check.
    writeFileSync(join(work, "fs-target.bin"), data);
    writeFileSync(join(work, "fs-target.bin.async"), data);
    const mutated = FS_SCRIPT.replace(
      "async function main() {",
      "fsp.writeFile = async () => {};\nasync function main() {",
    );
    const outcome = runScript(root, "fs-noop-stale", mutated, {
      BENCH_MODE: "io",
      BENCH_WORK: work,
      BENCH_ITERS: "1",
      BENCH_FS_FILE: file,
      BENCH_SHA: sha256Hex(data),
      BENCH_BYTES: String(data.length),
    });
    assert.notEqual(outcome.error?.code, "ETIMEDOUT");
    assert.equal(outcome.result?.status, "error", outcome.stdout + outcome.stderr);
    assert.match(outcome.result.error, /written digest mismatch|ENOENT/);
  }));

test("zlib child decodes independent fixtures and rejects identity codecs", () =>
  withScratch((root) => {
    const raw = compressible(1024 * 1024);
    const rawPath = join(root, "payload-1m.bin");
    const gzip = zlib.gzipSync(raw, { level: 6 });
    const gzipPath = join(root, "payload-1m.gz");
    writeFileSync(rawPath, raw);
    writeFileSync(gzipPath, gzip);
    let zstd = null;
    if (typeof zlib.zstdCompressSync === "function") {
      zstd = zlib.zstdCompressSync(raw);
      writeFileSync(join(root, "payload-1m.zst"), zstd);
    }
    const env = {
      BENCH_CRYPTO_MODE: "zlib",
      BENCH_CRYPTO_FILE: rawPath,
      BENCH_SHA: sha256Hex(raw),
      BENCH_GZIP_FILE: gzipPath,
      BENCH_GZIP_SHA: sha256Hex(gzip),
      BENCH_ZSTD_FILE: zstd ? join(root, "payload-1m.zst") : "",
      BENCH_ZSTD_SHA: zstd ? sha256Hex(zstd) : "",
      BENCH_ITERS: "1",
    };

    const valid = runScript(root, "zlib-valid", CRYPTO_SCRIPT, env);
    assert.equal(valid.result?.status, "ok", valid.stdout + valid.stderr);
    assert.ok(valid.result.metrics.gzipCompressMiBs > 0);
    assert.ok(valid.result.metrics.gzipDecompressMiBs > 0);
    const sample = Buffer.from(valid.result.validation.gzip.sampleBase64, "base64");
    assert.equal(sha256Hex(zlib.gunzipSync(sample)), sha256Hex(raw));
    if (zstd) {
      assert.ok(valid.result.metrics.zstdCompressMiBs > 0);
      assert.equal(
        sha256Hex(zlib.zstdDecompressSync(Buffer.from(valid.result.validation.zstd.sampleBase64, "base64"))),
        sha256Hex(raw),
      );
    }

    const identity = CRYPTO_SCRIPT.replace(
      "  const data = readFileSync(process.env.BENCH_CRYPTO_FILE);",
      [
        "  zlib = { ...zlib, gzipSync: (data) => data, gunzipSync: (data) => data, zstdCompressSync: (data) => data, zstdDecompressSync: (data) => data };",
        "  const data = readFileSync(process.env.BENCH_CRYPTO_FILE);",
      ].join("\n"),
    );
    const broken = runScript(root, "zlib-identity", identity, env);
    assert.equal(broken.result?.status, "error", broken.stdout + broken.stderr);
    assert.match(broken.result.error, /gzip|zstd|fixture|compress/i);
  }));

test("HTTP child cleans up after a post-acquisition failure", () =>
  withScratch((root) => {
    const cases = [
      {
        name: "http1",
        source: HTTP_SCRIPT.replace(
          "    agent = new http.Agent",
          '    throw new Error("injected post-acquisition failure");\n    agent = new http.Agent',
        ),
      },
      {
        name: "http2",
        source: HTTP2_SCRIPT.replace(
          "    const latencies = [];",
          '    throw new Error("injected post-acquisition failure");\n    const latencies = [];',
        ),
      },
    ];
    for (const item of cases) {
      const outcome = runScript(root, item.name, item.source, {
        BENCH_HTTP_MODE: "node",
        BENCH_REQUESTS: "1",
        BENCH_CONCURRENCY: "1",
        BENCH_REQUEST_TIMEOUT_MS: "2000",
      });
      if (outcome.result?.status === "unsupported") continue;
      assert.notEqual(outcome.error?.code, "ETIMEDOUT", `${item.name} hung`);
      assert.equal(outcome.result?.status, "error", outcome.stdout + outcome.stderr);
      assert.match(outcome.result.error, /injected post-acquisition failure/);
    }
  }));

test("HTTP request timeouts cancel stalled requests and settle workers", () =>
  withScratch((root) => {
    const cases = [
      {
        name: "http1",
        source: HTTP_SCRIPT.replace("        res.end(body);", "        // stalled intentionally"),
        needle: "request timeout",
      },
      {
        name: "http2",
        source: HTTP2_SCRIPT.replace("      stream.end(body);", "      // stalled intentionally"),
        needle: "request timeout",
      },
    ];
    for (const item of cases) {
      const outcome = runScript(root, item.name, item.source, {
        BENCH_HTTP_MODE: "node",
        BENCH_REQUESTS: "1",
        BENCH_CONCURRENCY: "1",
        BENCH_REQUEST_TIMEOUT_MS: "200",
      });
      if (outcome.result?.status === "unsupported") continue;
      assert.notEqual(outcome.error?.code, "ETIMEDOUT", `${item.name} hung`);
      assert.equal(outcome.result?.status, "error", outcome.stdout + outcome.stderr);
      assert.match(outcome.result.error, new RegExp(item.needle));
      assert.ok(outcome.elapsedMs < 5000, `${item.name} took ${outcome.elapsedMs} ms`);
    }
  }));

test("HTTP/2 child classifies unsupported server creation/listen cleanly without masking other errors", () =>
  withScratch((root) => {
    const syncThrow = HTTP2_SCRIPT.replace(
      "    server = http2.createServer();",
      '    throw Object.assign(new Error("http2 server unsupported"), { code: "ERR_HTTP2_SERVER_UNSUPPORTED" });\n    server = http2.createServer();',
    );
    const listenThrow = HTTP2_SCRIPT.replace(
      "    server = http2.createServer();",
      '    server = { on() {}, once() {}, listen() { throw Object.assign(new Error("node:http2 server listen() is not implemented"), { code: "ERR_NOT_IMPLEMENTED" }); }, close(cb) { if (cb) cb(); } };\n    if (false) server = http2.createServer();',
    );
    const unexpectedThrow = HTTP2_SCRIPT.replace(
      "    server = http2.createServer();",
      '    server = { on() {}, once() {}, listen() { throw Object.assign(new Error("permission denied"), { code: "EACCES" }); }, close(cb) { if (cb) cb(); } };\n    if (false) server = http2.createServer();',
    );
    for (const [label, source, expectedStatus, needle] of [
      ["createServer-unsupported", syncThrow, "unsupported", /http2 server unsupported/],
      ["listen-not-implemented", listenThrow, "unsupported", /not implemented/i],
      ["listen-unexpected", unexpectedThrow, "error", /permission denied/],
    ]) {
      const outcome = runScript(root, label, source, {
        BENCH_REQUESTS: "1",
        BENCH_CONCURRENCY: "1",
        BENCH_REQUEST_TIMEOUT_MS: "2000",
      });
      assert.notEqual(outcome.error?.code, "ETIMEDOUT", `${label} hung`);
      assert.equal(outcome.result?.status, expectedStatus, outcome.stdout + outcome.stderr);
      const text = expectedStatus === "unsupported" ? outcome.result.reason : outcome.result.error;
      assert.match(text, needle);
    }
  }));

test("all-unsupported public CLI exits exactly 2 and leaves no workspace", () =>
  withScratch((root) => {
    const cliTmp = join(root, "cli-tmp");
    mkdirSync(cliTmp, { recursive: true });
    const outcome = spawnSync(
      RUNNER,
      [
        ...RUNNER_PREFIX,
        fileURLToPath(new URL("./run.mjs", import.meta.url)),
        "--runtimes",
        "node",
        "--filter",
        "^npm-warm-cas$",
        "--quick",
      ],
      { encoding: "utf8", env: { ...process.env, TMPDIR: cliTmp }, timeout: 60000 },
    );
    assert.equal(outcome.status, 2, outcome.stderr);
    assert.match(outcome.stdout, /0 ok · 1 unsupported · 0 error/);
    assert.deepEqual(readdirSync(cliTmp), []);
  }));

test("public CLI excludes warmups from metric samples", () =>
  withScratch((root) => {
    const cliTmp = join(root, "cli-tmp");
    mkdirSync(cliTmp, { recursive: true });
    const jsonl = join(root, "run.jsonl");
    const outcome = spawnSync(
      RUNNER,
      [
        ...RUNNER_PREFIX,
        fileURLToPath(new URL("./run.mjs", import.meta.url)),
        "--runtimes",
        "node",
        "--filter",
        "^startup-empty$",
        "--quick",
        "--warmups",
        "1",
        "--samples",
        "2",
        "--jsonl",
        jsonl,
      ],
      { encoding: "utf8", env: { ...process.env, TMPDIR: cliTmp }, timeout: 60000 },
    );
    assert.equal(outcome.status, 0, outcome.stderr);
    const record = JSON.parse(readFileSync(jsonl, "utf8").trim().split("\n").pop());
    const row = record.results[0];
    assert.equal(row.stats.ms.n, 2);
    assert.equal(row.samples.ms.length, 2);
    assert.equal(row.processWallMs.length, 3);
    assert.deepEqual(readdirSync(cliTmp), []);
  }));

test("public CLI appends JSONL without rewriting history and reads compare files directly", () =>
  withScratch((root) => {
    const cliTmp = join(root, "cli-tmp");
    mkdirSync(cliTmp);
    const jsonl = join(root, "run.jsonl");
    const args = [
      ...RUNNER_PREFIX,
      fileURLToPath(new URL("./run.mjs", import.meta.url)),
      "--runtimes", "node", "--filter", "startup-empty",
      "--quick", "--warmups", "0", "--samples", "1",
      "--jsonl", jsonl,
    ];
    const run = (extra = []) => spawnSync(RUNNER, [...args, ...extra], {
      encoding: "utf8", env: { ...process.env, TMPDIR: cliTmp }, timeout: 60000,
    });
    for (const seed of [null, "", '{"historical":true}\n', '{"historical":true}']) {
      rmSync(jsonl, { force: true });
      if (seed !== null) writeFileSync(jsonl, seed);
      const outcome = run();
      assert.equal(outcome.status, 0, outcome.stderr);
      const text = readFileSync(jsonl, "utf8");
      const prefix = seed ? seed + (seed.endsWith("\n") ? "" : "\n") : "";
      assert.ok(text.startsWith(prefix));
      assert.ok(text.endsWith("\n"));
      assert.equal(JSON.parse(text.slice(prefix.length)).kind, "bench-run");
    }
    const compared = run(["--compare", jsonl]);
    assert.equal(compared.status, 0, compared.stderr);
    assert.equal(readFileSync(jsonl, "utf8").trim().split("\n").length, 3);
    const missing = run(["--compare", join(root, "missing.jsonl")]);
    assert.equal(missing.status, 2, missing.stderr);
    assert.match(missing.stderr, /--compare file does not exist/);
    assert.deepEqual(readdirSync(cliTmp), []);
  }));

if (typeof globalThis.Bun === "undefined" && typeof globalThis.Deno === "undefined") {
  test("workspace setup failure still removes the temp workspace", () =>
    withScratch((root) => {
      const cliTmp = join(root, "cli-tmp");
      mkdirSync(cliTmp, { recursive: true });
      const preload = join(root, "inject.mjs");
      writeFileSync(
        preload,
        [
          'import fs from "node:fs";',
          'import { syncBuiltinESMExports } from "node:module";',
          "const original = fs.mkdirSync;",
          "fs.mkdirSync = (path, options) => {",
          '  if (String(path).endsWith("/home")) throw new Error("injected ENOSPC");',
          "  return original(path, options);",
          "};",
          "syncBuiltinESMExports();",
          "",
        ].join("\n"),
      );
      const outcome = spawnSync(
        process.execPath,
        [
          "--import",
          preload,
          fileURLToPath(new URL("./run.mjs", import.meta.url)),
          "--runtimes",
          "node",
          "--filter",
          "^startup-empty$",
          "--quick",
        ],
        { encoding: "utf8", env: { ...process.env, TMPDIR: cliTmp }, timeout: 60000 },
      );
      assert.notEqual(outcome.status, 0);
      assert.match(outcome.stderr, /injected ENOSPC/);
      assert.deepEqual(readdirSync(cliTmp), []);
    }));
}
