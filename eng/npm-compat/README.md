# npm compatibility harness

Manual-only scorecard for running 100 real, well-known npm packages through
`vjs` (V8) and `vjs-lite` (QuickJS). It answers two questions in one run:

1. How many of the curated packages work today, overall and per category?
2. When one fails, what is missing — a `node:*` builtin, an API, CommonJS
   support, npm resolution, or something else?

The harness is zero-dependency ESM and runs under Node.js and Bun. It never
reads credentials and never writes outside its temporary workspace plus the
explicit `--out-json` / `--out-md` paths.

## Files

- `packages.json` — exactly 100 curated packages. Each entry has `name`,
  `category`, `format` (`esm` | `dual` | `cjs`), `smoke` (a self-contained
  snippet that imports the package and asserts real behaviour), and optional
  `expect_node_builtins`.
- `run.mjs` — validator, runner, classifier, and report generator. Helpers are
  exported for unit tests; importing the module does not run `main()`.
- `run.test.mjs` — `node:test` coverage for the pure helpers (`run.mjs` is not
  executed on import).

## Manifest format

```json
[
  {
    "name": "yaml",
    "category": "parsers",
    "format": "dual",
    "smoke": "import { parse } from \"yaml\";\nif (parse(\"a: 1\").a !== 1) throw new Error(\"yaml mismatch\");",
    "expect_node_builtins": []
  }
]
```

The snippet is written with a **bare** package import. At execution time the
runner rewrites that specifier to `npm:<pkg>[/<subpath>]` (optionally pinned by
an optional `version` field) so the npm resolver is exercised directly. Each
snippet asserts real behaviour and a successful run exits `0`; a thrown
assertion or load error exits non-zero and is classified.

`format` is maintained from the live `package.json` (`type`, `exports`,
`module`, `main`) of each package's `latest` release.

`expect_node_builtins` declares the `node:*` modules a package is expected to
need. When a package fails with missing builtins, the summary splits them into
**expected gaps** (declared) and **surprise gaps** (not declared), so a new
dependency on an unimplemented builtin is visible without reading every row.

### Strict contract

The manifest is fixed at 100 packages. Manifest validation (and therefore
`--dry-run`) fails closed when:

- the count is not exactly 100,
- a name is duplicated, blank, or contains whitespace,
- `category`/`format`/`smoke` is missing or invalid,
- a snippet does not reference its package name, or
- a snippet does not rewrite to an `npm:<name>` specifier (i.e. it has no bare
  import of the package).

## Local usage

Build one or both binaries from the repository root:

```sh
cargo build --locked -p vaeljs --bin vjs
cargo build --locked -p vaeljs-lite --bin vjs-lite
```

Run the unit tests and validate the manifest without network or npm installs:

```sh
node --test eng/npm-compat/run.test.mjs
node eng/npm-compat/run.mjs --dry-run
bun  eng/npm-compat/run.mjs --dry-run
```

Run the full matrix:

```sh
node eng/npm-compat/run.mjs \
  --runtime both \
  --vjs target/debug/vjs \
  --lite target/debug/vjs-lite \
  --out-json /tmp/npm-compat/report.json \
  --out-md /tmp/npm-compat/report.md
```

Explore a subset:

```sh
# By package name (comma-separated; exact or substring)
node eng/npm-compat/run.mjs --runtime vjs --filter lodash,express,yaml

# By category
node eng/npm-compat/run.mjs --runtime vjs-lite --filter parsers --limit 20

# Strict mode: non-zero exit when anything fails
node eng/npm-compat/run.mjs --runtime vjs --fail-on-failures
```

## Flags

| Flag | Default | Meaning |
| --- | --- | --- |
| `--vjs <path>` | `target/debug/vjs` | V8 binary |
| `--lite <path>` | `target/debug/vjs-lite` | QuickJS binary |
| `--runtime <mode>` | `both` | `both`, `vjs`, or `vjs-lite` |
| `--filter <csv>` | empty | Package names and/or categories; empty means all |
| `--limit <n>` | `100` | Maximum packages after filtering |
| `--timeout <sec>` | `60` | Per-package wall-clock timeout (maximum `3600`) |
| `--node-globals` | off | Forward `--node-globals` to `vjs` / `vjs-lite` (default off) |
| `--packages <path>` | `eng/npm-compat/packages.json` | Alternate 100-entry manifest |
| `--out-json <path>` | none | Write the JSON report |
| `--out-md <path>` | none | Write the Markdown scorecard (else stdout) |
| `--dry-run` | off | Validate schema, count, npm rewrites, and snippet syntax only |
| `--fail-on-failures` | off | Exit `1` when any package fails |
| `--keep-temp` | off | Keep the temporary workspace for debugging |

`--timeout` is capped at `3600` seconds because `setTimeout` stores its delay in
a signed 32-bit integer (`2_147_483_647` ms); larger values are rejected before
anything runs.

Exit codes: `0` success (including exploratory failures), `1` strict-mode
failures, `2` harness/manifest/binary error.

## What "run" means

There is no `vjs run` subcommand. The actual invocation per package is:

```sh
vjs --allow-remote --no-config <workspace>/entry.mjs
```

`--allow-remote` enables `npm:` network fetches. `--no-config` disables
`vael.jsonc` and project `.npmrc` discovery without disabling `package.json`
resolution. Each package runs in its own temporary directory with a shared,
throwaway `XDG_CACHE_HOME` per runtime for CAS reuse. The runner never touches
the repository working tree, `node_modules`, or install scripts.

The resolved version of each package is read back from the `vael.lock` written
in the per-package workspace and recorded per row in both reports, so a
scorecard is reproducible even when `latest` moves.

### Environment scrubbing and the trust boundary

The tested package executes arbitrary code. Before each run the child
environment is reduced to an allowlist (`PATH`, OS temp/system essentials, and
locale variables) plus `XDG_CACHE_HOME`, `NO_COLOR`, and `FORCE_COLOR`. Host
tokens, registry credentials, and CI secrets (`GITHUB_TOKEN`, `NPM_TOKEN`, …)
are never inherited.

`HOME` and `USERPROFILE` are set to the throwaway per-package workspace, which
contains no `.npmrc`. `NPM_CONFIG_USERCONFIG` / `npm_config_userconfig` are
blanked. `vaeljs-core` locates `~/.npmrc` from `HOME`/`USERPROFILE`, so the host
user config cannot be read.

**This is not a kernel/OS sandbox.** With `--allow-remote` and the default
`node:fs`/`node:child_process` access, a package can still:

- read the inherited host `PATH` and execute binaries found there,
- open absolute filesystem paths the runner user can access,
- make network requests.

The harness isolates *configuration and credentials*, not the filesystem or
network. For a real boundary, run it inside an isolated container or on an
ephemeral CI runner whose only sensitive capability is the throwaway workspace.

## Failure taxonomy

Classification matches the real rejection strings emitted by the runtimes:

- `missing-node-builtin` — an explicit `node:*` rejection line, such as
  `cannot resolve \`node:http2\`: Node.js built-in modules are not implemented`
  (V8) or `the requested \`node:\` module is not implemented in vaeljs-lite`
  (QuickJS). Specifiers are extracted only from those rejection lines, never
  from stack frames that merely mention `node:fs` or `node:url`.
- `cjs-unsupported` — module-policy rejection of CommonJS (`.cjs`, `.js` under
  `type: commonjs`/unspecified) or `require`/`module`/`exports is not defined`
  at runtime. A `.cjs` filename in a stack frame does not trigger it.
- `npm-resolve-error` — registry (`registry error for \`pkg\``), version,
  export/subpath, tarball/SRI/CAS integrity, or peer-dependency failure. A
  crypto error mentioning `sha512` or a TLS `certificate` does not trigger it.
- `missing-api` — an absent global or member (`x is not a function` / `x is not defined`).
- `timeout` — exceeded the per-package timeout.
- `runtime-error` — any other uncaught exception.

The report aggregates the most common missing `node:*` builtins (split into
expected vs surprise gaps) and APIs across all failures, so each run names the
next thing to implement.

## Incremental reports

`--out-json` / `--out-md` are flushed after **every** row. If the run is
interrupted (including `SIGINT`/`SIGTERM`) or the CI job hits its wall-clock
limit, the partial scorecard is still on disk and uploaded. The final flush is
the complete report.

## Unit tests

```sh
node --test eng/npm-compat/run.test.mjs
```

Covers specifier rewriting (subpaths, `ms` vs `ms-foo`, scoped packages, dynamic
imports), failure classification (stack-frame false positives, real
`node:http2` rejection, crypto/registry separation), environment scrubbing
(`HOME`/`USERPROFILE`, stripped secrets), and the `--timeout` cap.

## GitHub Actions

The workflow is dispatch-only (no `push`, `pull_request`, or `schedule`) and
read-only (`contents: read`). It runs `node --test` and `--dry-run` before
building binaries. Trigger it with `gh`:

```sh
# Full matrix, exploratory (workflow stays green)
gh workflow run npm-compat.yml

# One runtime, a category subset, strict mode
gh workflow run npm-compat.yml \
  -f runtime=vjs \
  -f filter=parsers \
  -f limit=25 \
  -f timeout_seconds=30 \
  -f fail_on_failures=true
```

The scorecard is written to the job summary and the JSON + Markdown reports are
uploaded as the `npm-compat-report` artifact (`retention-days: 30`). When
`fail_on_failures` is false (the default), failures produce a full report and
the workflow exits `0`; enable it only for a known-good baseline or a release
gate.
