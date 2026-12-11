# Tracked benchmarks (`eng/bench/`)

A zero-dependency, reproducible benchmark suite for `vjs` (V8), `vjs-lite`
(QuickJS), and optional `node` / `bun` baselines. It exercises the hot paths
that Bun-style optimizations target: startup, TypeScript stripping, filesystem
reads/writes, child processes, HTTP/HTTP2 loopback, crypto, zlib, and offline
npm CAS resolution.

`run.mjs` uses Node built-ins and runs under Bun, Deno, and Node; it never
installs packages. Bun and Deno are the documented orchestrators; Node is
supported and is also a measured baseline.

```sh
# Smoke run against the release binaries in this checkout
TMPDIR=$HOME/work/tmp/vaeljs/bench-tmp \
  bun eng/bench/run.mjs --quick \
  --vjs target/release/vjs --lite target/release/vjs-lite

# The same smoke under Deno
TMPDIR=$HOME/work/tmp/vaeljs/bench-tmp \
  deno run --allow-all eng/bench/run.mjs --quick \
  --vjs target/release/vjs --lite target/release/vjs-lite

# Full run, appended to a baseline file
TMPDIR=$HOME/work/tmp/vaeljs/bench-tmp \
  bun eng/bench/run.mjs --jsonl eng/bench/results.jsonl

# Compare a filtered run against the latest compatible record
TMPDIR=$HOME/work/tmp/vaeljs/bench-tmp \
  bun eng/bench/run.mjs --quick --filter startup-empty \
  --compare eng/bench/results.jsonl
```

`TMPDIR` is inherited by every child process, so fixture I/O lands on the disk
the operator chose. The harness creates one isolated workspace under
`TMPDIR` and deletes it in `finally`. It also scrubs the child environment:
only `PATH`, `TMPDIR`/`TEMP`/`TMP`, locale, shell, and Windows system variables
survive. `HOME`/`USERPROFILE` point at the throwaway workspace and
`XDG_CACHE_HOME` at a private cache, so no host npm credentials or user config
are read. This is environment scrubbing, not an OS sandbox.

## CLI

| Flag | Default | Meaning |
| --- | --- | --- |
| `--vjs <path>` | `<repo>/target/release/vjs` | V8 runtime binary |
| `--lite <path>` | `<repo>/target/release/vjs-lite` | QuickJS runtime binary |
| `--node <path>` | `node` on `PATH` | Optional Node baseline |
| `--bun <path>` | `bun` on `PATH` | Optional Bun baseline |
| `--runtimes <csv>` | all detected | Subset of `vjs,vjs-lite,node,bun` |
| `--filter <pattern>` | all | Literal substring, with optional `^`/`$` anchors, `*` wildcards, and comma or `\|` alternatives (not regex) |
| `--warmups <n>` | `3` (`1` with `--quick`) | Warmup rounds per workload, excluded from stats |
| `--samples <n>` | `7` (`20` for startup, `3` with `--quick`) | Measured rounds per workload |
| `--jsonl <path>` | none | Append one run record to this file |
| `--compare <path>` | none | Compare against the newest compatible record |
| `--quick` | off | 1 warmup, 3 samples, 100 HTTP requests |
| `-h`, `--help` | | Usage |

`vjs` and `vjs-lite` are required unless `--runtimes` excludes them. `node` and
`bun` are optional and skipped when not found, unless named explicitly.

Exit status is `0` for a run with at least one `ok` row and no errors, `1` when
any row is `error`, and `2` for a usage error or a run with no supported rows
(every row `unsupported`). An unsupported capability is never encoded as a zero
measurement, and an all-unsupported invocation is not a successful run.

## Tests

Tests use `node:test` and `node:assert/strict`, so the same file runs under
every orchestrator:

```sh
TMPDIR=$HOME/work/tmp/vaeljs/bench-tmp bun test eng/bench/run.test.mjs
TMPDIR=$HOME/work/tmp/vaeljs/bench-tmp deno test --allow-all eng/bench/run.test.mjs
TMPDIR=$HOME/work/tmp/vaeljs/bench-tmp node --test eng/bench/run.test.mjs
```

They cover CLI boundaries, JSONL validation, fingerprint and baseline selection,
noise-floor boundaries, inconsistent-validation rejection, no-op async writes,
identity compression, HTTP/HTTP2 failure cleanup, request timeouts, and the
public all-unsupported exit status.

## Workloads

Each workload returns a validated checksum/count and a structured status, so an
empty, crashing, or wrong-output run cannot look fast.

| Id | What it measures | Primary metric |
| --- | --- | --- |
| `startup-empty` | Cold process startup, `<runtime> -e ""` (parent monotonic clock) | `ms` |
| `ts-strip-eval` | Fixed ~30 KiB erasable TypeScript: types/interfaces/generics stripped, imported, checksum verified | `ms` |
| `fs-small-4k` | 4 KiB `readFileSync`/`writeFileSync`/`readFile`/`writeFile` | `readSyncMs` |
| `fs-large-16m` | 16 MiB versions of the same operations | `readSyncMs` |
| `fs-stat-readdir` | 500-entry `readdir` + `stat`, sync and async | `readdirStatSyncMs` |
| `child-process-spawn` | `spawnSync`/`spawn` echo, quiet and 32 KiB stdout + 32 KiB stderr | `spawnSyncNoOutputMs` |
| `http-loopback-node` | `node:http` loopback server with a keep-alive client | `reqPerSec` |
| `http-loopback-vael` | `vael:http` loopback server with the same `node:http` client | `reqPerSec` |
| `http2-loopback` | Multiplexed `node:http2` loopback | `reqPerSec` |
| `crypto-sha256-hmac` | 1 MiB SHA-256 and HMAC-SHA256 | `sha256MiBs` |
| `zlib-gzip-zstd` | 1 MiB gzip and zstd compress, plus independent fixture decompress | `gzipCompressMiBs` |
| `npm-warm-cas` | Offline `--offline --frozen-lockfile` CAS resolve + import | `ms` |

Capability gaps are reported as `"unsupported"` with a reason, never as a fast
zero. Current expected gaps on this tree include `node:http2` on both VaelJS
runtimes, HTTP servers on `vjs-lite`, `vael:http` on Node/Bun, and
`npm:` CAS resolution on Node/Bun. `zlib-gzip-zstd` decodes gzip and zstd
fixtures generated by the parent (or the `zstd` CLI when the parent lacks zstd)
rather than trusting the measured runtime alone. If a runtime lacks zstd, gzip
still runs and the gap is recorded in `notes`.

## Methodology

- **One child process per `(workload, runtime, round)`.** Startup and npm
  resolve+import use the parent's monotonic clock. Every other workload runs
  inside the child and times only the operation under test with
  `performance.now()`.
- **Warmups are excluded.** Separate warmup processes may prime the page cache;
  they cannot retain their JIT or server state in later children. HTTP/1 also
  warms within the measured child; HTTP/2 does not. Diagnostic `processWallMs`
  includes warmups, unlike the metric samples.
- **Runtime order is shuffled per round.** A machine's thermal or page-cache
  drift therefore does not systematically favour whichever runtime runs first.
- **Bounded and timed out.** Each child has a hard timeout
  (120 s full, 60 s quick), output is capped at 256 KiB, and HTTP load is fixed
  (500 requests, concurrency 16; 100 requests with `--quick`) with
  `127.0.0.1:<ephemeral>` only. HTTP/1 and HTTP/2 own the server, client,
  agent, and active requests inside `try/finally`; a request timeout cancels
  outstanding work, workers settle before teardown, and connection/session
  close is bounded so a failed sample cannot consume the child budget.
- **Validate the work.** Every sample checks a SHA-256 digest, byte count,
  response body, or module checksum. An inconsistent validation across rounds is
  a terminal error with `validationConsistent: false` in JSONL; its samples and
  stats are cleared so it cannot be compared. The zlib workload decompresses a
  fixture generated by the parent's reference codec, checks the compressed
  output's magic and size, and sends a compact compressed sample back for the
  parent to decode independently.
- **Fixtures are deterministic and hashed.** The 4 KiB, 16 MiB, 1 MiB crypto
  input, 1 MiB compressible zlib input, gzip/zstd fixtures, 500-file directory,
  TypeScript source, and seeded npm CAS identities are recorded in
  `fixtureHashes`.

Percentiles use nearest rank (`index = ceil(p/100 × n) - 1`, clamped). Medians
of an even sample vector are averaged. Raw samples are stored in JSONL so a
consumer can recompute anything.

## JSONL schema

One line per run, append-only. `schemaVersion` is `1`; unknown versions are
ignored by `--compare`. Records are never rewritten by the harness.

```jsonc
{
  "schemaVersion": 1,
  "kind": "bench-run",
  "timestamp": "2026-12-10T17:42:55.919Z",
  "runner": { "engine": "node", "version": "v26.14.0" },
  "gitCommit": "7bc932e3a277...",
  "gitDirty": false,            // tracked changes only; untracked files ignored
  "os": "linux",
  "kernel": "7.2.11-300.fc45.x86_64",
  "arch": "x64",
  "cpuModel": "AMD Ryzen 9 8945HS ...",
  "cpuCount": 8,
  "totalMemBytes": 33248854016,
  "tmpDir": "/home/dev/work/tmp/vaeljs/bench-tmp",
  "profile": "quick",
  "options": { "warmups": 1, "samples": 3, "startupSamples": 3, "httpRequests": 100, "filter": null },
  "runtimes": [
    {
      "id": "vjs",
      "kind": "vael",
      "path": "/home/dev/work/vaeljs/target/release/vjs",
      "version": "vjs 0.0.0-alpha.12",
      "sha256": "c043b5..."      // null for node/bun
    }
  ],
  "fixtureHashes": {
    "suite": "...", "tsSource": "...", "tsBlocks": 118,
    "fs4k": "...", "fs16m": "...", "fsDir": "...", "crypto1m": "...",
    "zlib1m": "...", "gzipFixture": "...", "zstdFixture": "...",
    "npm": { "integrity": "...", "treeSha256": "...", "tarballSha256": "...", ... }
  },
  "results": [
    {
      "workload": "fs-small-4k",
      "family": "fs",
      "runtime": "vjs",
      "status": "ok",             // "ok" | "unsupported" | "error"
      "primary": "readSyncMs",
      "higher": [],               // metrics where a larger value is better
      "samples": { "readSyncMs": [0.011, 0.012, 0.011] },
      "stats": {
        "readSyncMs": { "n": 3, "median": 0.011, "mean": 0.011, "p95": 0.012, "min": 0.011, "max": 0.012 }
      },
      "validation": { "bytes": 4096, "sha256": "..." },
      "validationConsistent": true,
      "unsupportedReason": null,
      "error": null,
      "notes": null,
      "processWallMs": [/* external parent clock per round, diagnostic */]
    }
  ]
}
```

An `unsupported` row has empty `samples`/`stats` and a non-null
`unsupportedReason`. An `error` row has a non-null `error`. Both are preserved
in JSONL so they cannot be mistaken for a zero measurement. The zlib row adds
`validation.gzip`/`validation.zstd` evidence (`fixtureSha256`, compressed bytes
and digest, and a small `sampleBase64`) that the parent decodes again with its
own reference implementation before accepting the row.

## Regression comparison

`--compare <path>` reads the JSONL file, chooses the newest record that has an
`ok` result for **every** `(workload, runtime)` key in the current run, and
compares the primary metric:

- `delta = (current median − baseline median) / baseline median`.
- A metric is `higher`-is-better when the workload declares it (throughput in
  `reqPerSec` / `MiB/s`); everything else is lower-is-better.
- The noise floor is `max(2% of baseline median, baseline p95 − baseline
  median, 0.1 ms for millisecond metrics)`.
- A **regression** requires a >10% change in the worse direction *and* an
  absolute change larger than the noise floor. Improvements use the same rule
  in the favourable direction. Everything else is `stable`.

Compatibility is decided by the fingerprint, not by the filename:

- `schemaVersion`, `os`, `arch`, `cpuModel`, and `kernel` must match.
- `gitCommit` and `gitDirty` must match.
- Harness and fixture hashes, profile, HTTP request count, temporary disk path,
  and runner engine and version must match. Sampling counts and filters may differ.
- Every runtime must match by binary SHA-256 (`vjs`/`vjs-lite`) or version
  (`node`/`bun`).

Incompatible records are not selected as baselines.
A baseline whose record predates a metric or workload change is not selected.
Filtered runs (for example `--quick --filter startup-empty`) compare against a
full-suite record that covers their keys, which is why the baseline table can
have a different row count.

## Appending baselines

`eng/bench/results.jsonl` is the tracked history. Baseline records are appended,
never edited:

```sh
# Record the current release build
TMPDIR=$HOME/work/tmp/vaeljs/bench-tmp \
  bun eng/bench/run.mjs \
  --vjs target/release/vjs --lite target/release/vjs-lite \
  --jsonl eng/bench/results.jsonl

# Record node/bun baselines too (when installed)
TMPDIR=$HOME/work/tmp/vaeljs/bench-tmp \
  bun eng/bench/run.mjs --runtimes node,bun --jsonl eng/bench/results.jsonl
```

Only append a record from a clean tracked tree (`gitDirty: false`) and from the
release binaries you intend to track. Run once with `--quick` to confirm every
workload is `ok` or an expected `unsupported` before appending the official
full record. Because comparison matches the latest covering record, appending a
new record becomes the baseline for the next run in that line.

`eng/bench/results.jsonl` is not committed by this change; the first official
baseline is recorded against the post-Wave-2 release build. Keep benchmarks out
of the correctness CI gate; run them on a schedule or at release time.
