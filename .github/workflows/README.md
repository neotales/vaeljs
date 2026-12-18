# GitHub Actions Workflows

All GitHub Actions referenced in `ci.yml`, `release.yml`, `publish-crates.yml`,
`security.yml`, `nightly-smoke.yml`, and `npm-compat.yml`
are pinned by immutable 40-character commit SHAs to Node 24 / composite releases
(`actions/checkout` v7.0.1 with `persist-credentials: false`,
`actions/setup-node` v7.2.0 at `8fccf151e3ba8038c300f83b40c8fd1e94f9c5ce`,
`actions/cache` v6.1.0, `actions/upload-artifact` v7.0.2,
`actions/download-artifact` v8.0.2,
`jdx/mr-boxington-action` at `a34932a06d87d50e23f9a772a023ffde78c05740`
(**post-`v1.10.1` semver security fix**: the `v1.10.1` tag itself resolves to
`b150db08a5c8bee93ac1dd6a04088a542b425718`; `a34932a` is exactly one commit
ahead, bumping bundled `semver` 7.8.5 → 7.8.6 for GHSA-rfgr-cjwv-66j6, with no
logic change — the pin comment in each workflow records this; callers omit
`version` and pass `github-token: ""` after the local
`.github/actions/install-mbx` composite installs a SHA-256-verified mbx
2.2.0 on `PATH` — verified in the action's `src/index.ts`
(`setupMbx`/`mbxReleaseToInstall`: omitted version + mbx on `PATH` returns
the `PATH` binary and never probes the restored target-cache tool dir) —
so no warm-cache binary is executed and no `GITHUB_TOKEN` reaches a
download), and `actions/cache/restore` + `actions/cache/save` at the same
`actions/cache` v6.1.0 SHA,
`taiki-e/install-action` v2.90.13, `anchore/sbom-action` v0.24.4,
`actions/attest-build-provenance` v4.2.2, `actions/attest` v4.2.2,
`github/codeql-action` v4.39.5, `rust-lang/crates-io-auth-action` v1.0.6, and
`step-security/harden-runner` v2.24.0).

Workflow-level `permissions` are strictly `contents: read` everywhere; elevated
permissions are scoped exclusively to the jobs that require them (`publish-release`
in `release.yml`, `publish` in `publish-crates.yml`, and `codeql` in
`security.yml`).

## `ci.yml`

Runs on pushes to `dev` and `main` and on pull requests targeting `dev` or `main`,
ignoring non-code docs/repo metadata (`CHANGELOG.md`, `EMBEDDING.md`, `LICENSE.md`,
`THIRD_PARTY_NOTICES.md`, `docs/**`, `.gitignore`, `.gitattributes`) while keeping crate `README.md` doctests
and all workflow/Rust/JS/TS files gated. Stale pull-request runs are cancelled
automatically; `dev` and `main` push runs are never cancelled.

Build & test speed and hardening highlights:
- **Dev debuginfo trimming & `CARGO_INCREMENTAL=0`**: Workspace `Cargo.toml` sets
  `[profile.dev] debug = "line-tables-only"` and `[profile.dev.package."*"] debug = 0`,
  and `ci.yml` sets `CARGO_INCREMENTAL: "0"` workflow-wide. This is compatible
  with mbx: mbx forces `CARGO_INCREMENTAL=0` itself in CI, and the eager
  incremental state the action enables (`MBX_EAGER_INCREMENTAL=1`) works with
  `0` (verified in mbx `docs/incremental.md` at `v2.2.0`). Non-mbx jobs keep
  Cargo incremental off via the same variable.
- **Tier 1 sharding (24 lanes after Tier 2A, coverage-neutral)**: the former serial
  jobs are split into fixed independent lanes with `fail-fast: false`
  and no `needs` build barrier — Linux V8 `test-v8` → `test-v8-default`,
  `test-v8-features`, `test-v8-repl-solo`, `test-v8-db-messaging`,
  `test-v8-embed`; Linux Lite `test-lite` → `test-lite-default`,
  `test-lite-otel-manifest`, `test-lite-variants`, `test-lite-cli-solo`;
  Linux Lite Tokio/DB → `test-lite-tokio-db` + `test-lite-embed-tokio`;
  Windows `test-cross-os-v8` → `test-win-v8-default` + `test-win-v8-napi`
  and `test-cross-os-lite` → `test-win-lite-shared` +
  `test-win-lite-core` (dedicated `windows-latest` jobs, decoupled
  from macOS); macOS stays as exactly two engine jobs,
  `test-macos-v8` and `test-macos-lite` on `macos-15` (not fanned out
  onto the starved `macos-15` pool, and never serialized with or ahead
  of Windows). Unchanged by Tier 1: `fmt-and-lint`,
  `test-playground-wasm`, `engine-isolation`, `size-gate` (Tier 2A below
  splits `test-shared-crates`). Every
  original checkout/toolchain/flag/retry/env/negative-test/`--locked`/
  doctest/fuzz/native-fixture/`set -euo pipefail` command is preserved
  1:1 (verified by a before/after command inventory against `569ce60`),
  except two proven duplicates: the Lite REPL-only Clippy invocation
  is owned solely by the Lite solo-feature loop (`test-lite-cli-solo`;
  dropped from `fmt-and-lint`), and the Lite SBOM `--self-test` is
  owned solely by `engine-isolation` (the graph job; dropped from
  `fmt-and-lint`).
- **Tier 2A rebalancing (24 lanes + `CI Gate`, coverage-neutral)**:
  measured on the Tier 1 run `50192956439` (19m02s wall, all 23 jobs
  green; Linux V8/Lite shards already ≤10m/≤8m). No test, lint, doctest,
  feature, or platform command is removed or changed — steps only move
  between lanes, verbatim:

  | Lane(s) | Tier 1 | Tier 2A |
  | --- | --- | --- |
  | `test-win-lite-core` "Windows Lite Tests (Lite + FFI + CLI/WPT)" | 18m18s (581s nextest + 39s `napi_cli` + 450s `vjs-lite` build/JS/WPT) | split: retained ID `test-win-lite-core` "Windows Lite Tests (Lite + FFI)" ~10m20s (581s nextest + 39s `napi_cli`, returned there — see run `50196967275` note below) + new `test-win-lite-cli` "Windows Lite Tests (CLI + JS/WPT)" ~7m30s (450s production-shaped `vjs-lite` build + shared JS/TS & WPT URL tests only), in parallel |
  | `test-win-v8-default` / `test-win-v8-napi` | 15m54s / 4m56s | `vjs` CLI/WPT step (182s, `mbx build --locked -p vaeljs --bin vjs` **without** `native-addons` — the exact production-shaped non-native binary) moves default→napi: ~12m52s / ~7m58s, zero extra runners, job IDs stable, names now "(default)" / "(MSVC + N-API + CLI/WPT)", MSVC init still once before any compilation on both, `test-win-v8-default` still the sole Windows `gn_out` writer |
  | `test-shared-crates` (Linux) | 10m16s (287s `vaeljs-std` + 101s `vaeljs-dbapi` + 64s neutral + 91s builtins/remote/npm/policy/sqlite/messaging + 34s post) | split: `test-shared-std` "Test Shared Crates (vaeljs-std)" ~5m + `test-shared-core-data` "Test Shared Crates (core + data)" ~4m30s, in parallel |
  | `test-macos-v8` / `test-macos-lite` | 12m45s / 17m50s | engine-neutral `Test shared and engine-neutral core crates` step (108s: `vaeljs-dbapi`, `vaeljs-sqlite`, `vaeljs-manifest`, `vaeljs-remote`, `vaeljs-dts`, `vaeljs-lsp`, `vaeljs-node-core` — verified by `cargo tree -e normal` to contain zero QuickJS/V8/`deno_*` crates) moves lite→v8: ~14m33s / ~15m50s, still exactly two `macos-15` jobs, one Cargo profile per job (`debug=0` everywhere; no per-step `opt-level` divergence, which would recompile deps twice) |

  Both new Windows Lite shards keep `backend: local`,
  `empty-volume-fallback: "false"`, `MBX_TARGET_VIEWS=0`,
  `MBX_SHARE_OUT_DIR=0`, `CARGO_PROFILE_DEV_DEBUG=0`,
  `CARGO_PROFILE_TEST_DEBUG=0`, the verified `install-mbx` composite, and
  the Windows `mbx.exe` DLL-shadowing guard; the CLI shard omits the
  `cargo-nextest` install it never invokes (`mbx build` only — the
  `napi_cli` step moved back into `test-win-lite-core`, see below).
  Estimated Tier 2A wall-clock: ~16m (from 19m02s), now bounded
  by `test-macos-lite` (~15m50s) instead of Windows Lite.

  Follow-up rebalance (measured live run `50196967275`): `napi_cli`
  (`mbx test --locked -p vaeljs-lite --test napi_cli`) lives in
  `test-win-lite-core`, right after `Test vaeljs-lite-core and
  vaeljs-lite` and before post cleanup, not in `test-win-lite-cli`.
  In `test-win-lite-cli` it took **4m54s** cold — enabling
  `dev-dependencies` (`test-support` on `vaeljs-lite-core`) — and then
  forced `mbx build --locked -p vaeljs-lite --bin vjs-lite` to compile
  `vaeljs-lite-core` a **second** time without `test-support`,
  hitting the 10m timeout. In `test-win-lite-core`, `vaeljs-lite`
  with `test-support` is already compiled by
  `mbx nextest run --locked --retries 1 -p vaeljs-lite-core -p vaeljs-lite`,
  so `napi_cli` takes only **39s**. `test-win-lite-cli` stays at
  `timeout-minutes: 15` (raised from 10 after run `50213600219`, where
  adding 30+ Part A JS audit tests pushed the production-shaped
  `vjs-lite` build + shared JS/TS & WPT URL step alone to 10m12s) and
  now runs only that production-shaped `vjs-lite` build + shared
  JS/TS & WPT URL tests once (~7m30s before the Part A additions).
- **Tier 2A audit — `security.yml` / `release.yml` / `ci-targeted.yml`
  (no changes)**: `security.yml` jobs are already independent and
  parallel with no `needs` barrier, and `release.yml` already builds
  both front-ends in one invocation
  (`cargo build --release --locked --target <t> -p vaeljs -p vaeljs-lite`,
  engines kept as separate crates — never merged into one binary) across
  an 8-target `fail-fast: false` matrix with `security-gates`/`build`
  only behind `verify-tag`. No safe speedup exists that preserves every
  invariant, so both files are untouched: still zero `mbx` in
  `security.yml`, `release.yml`, `publish-crates.yml`, `size-gate`, or
  `engine-isolation`; CodeQL queries/languages/SARIF, `cargo audit`,
  `cargo deny`, `gitleaks`, `actionlint`/`zizmor`, SBOMs, checksums,
  provenance, and smoke tests all unchanged. `ci-targeted.yml` /
  `eng/ci-targeted-run.sh` reference suites/packages, never `ci.yml`
  job IDs or display names, so the renames/splits above need no sync
  there (`bash eng/ci-targeted-run.test.sh` still passes).

- **`CI Gate` (`ci-summary`) aggregator**: a fail-closed aggregator job
  (`name: CI Gate`, `if: always()`, `permissions: {}`, `runs-on:
  ubuntu-24.04`, `timeout-minutes: 5`) that `needs` all 24 lanes above.
  It receives the lane results only via `env: NEEDS_JSON:
  ${{ toJSON(needs) }}` (never interpolated inside `run:`) and its
  `python3` step prints a per-job result table and exits non-zero if
  any expected job is missing or is not `success` (`failure`,
  `cancelled`, and `skipped` all fail the gate), so green-by-omission
  is impossible. Ruleset migration: add `CI Gate` as the required
  status check for `dev`/`main` protection and remove the 24 individual
  lane checks once the aggregator has passed on a push to the protected
  branch, keeping a single required check whose successes imply every
  lane succeeded. Tier 2A: the gate's `needs:` and fail-closed
  result loop now list both `test-shared-std`/`test-shared-core-data`
  and both `test-win-lite-core`/`test-win-lite-cli` (24 lanes).
- **Per-lane `mbx` cache policy**: GitHub target caching is retained
  only on the primary lanes `fmt-and-lint`, `test-v8-default`,
  `test-shared-std`, `test-lite-default`, `test-lite-tokio-db`, and
  `test-playground-wasm`, each with a lane-specific `cache-generation`
  (`v2-<lane>-<os>-<arch>-<profile/linker-epoch>`, e.g.
  `v2-test-v8-default-linux-x86_64-debug0-mold3`) so the generated
  fallback restore key (which omits the suffix) can never restore
  another lane's multi-GB tree. Retained lanes also carry an explicit,
  default-branch-independent write gate — `backend:
  ${{ github.event_name == 'push' && github.ref != 'refs/heads/dev' && 'local' || 'github' }}`
  with `empty-volume-fallback: "false"` — so pull requests restore
  from the GitHub cache without saving, pushes to `refs/heads/dev`
  use the GitHub backend (save-eligible, subject to mbx's save
  policy), and a push to any other branch (e.g. `main`) uses `local`
  even if the repository default branch changes. Every disposable shard
  (`test-v8-features`, `test-v8-repl-solo`, `test-v8-db-messaging`,
  `test-v8-embed`, `test-shared-core-data`, `test-lite-otel-manifest`,
  `test-lite-variants`, `test-lite-cli-solo`, `test-lite-embed-tokio`)
  and every oversized
  Windows/macOS job (`test-win-*`, `test-macos-*`) uses pinned
  `backend: local` with `empty-volume-fallback: "false"` — the same
  verified `install-mbx` composite, SHA pins, and empty
  `github-token: ""` are preserved, but no multi-GB GitHub cache is
  transferred or saved. Every job whose CLI binary (`./target/debug/vjs*`)
  or `gn_out` path depends on the standard target layout explicitly
  exports `MBX_TARGET_VIEWS: "0"` and `MBX_SHARE_OUT_DIR: "0"` (the
  values the pinned action sets for GitHub target mode), so local-mode
  lanes still produce binaries at the paths the suites execute. No
  `mbx` is added to `size-gate`, `engine-isolation` (graph), `security`,
  `release`, or `publish`.
  **Cache inventory (Tier 2A)**: exactly six lanes retain GitHub mbx
  target caching — `fmt-and-lint`, `test-v8-default`, `test-shared-std`,
  `test-lite-default`, `test-lite-tokio-db`, `test-playground-wasm` —
  each `v2-<lane>-<os>-<arch>-<profile/linker-epoch>`, save-eligible only
  on pushes to `dev`. Tier 2A adds **no** new GitHub-cache lane
  (`test-shared-std` inherits the former `test-shared-crates` slot with a
  distinct generation and a smaller payload; `test-shared-core-data` is
  `backend: local`), so the retained-lane count and the repo cache
  footprint stay bounded well below the 10 GB quota; the separate
  single-writer-per-OS `gn_out` archives and the `size-gate` registry
  cache are unchanged.
- **Profile alignment**: non-privileged native build/test lanes —
  including both standalone embed jobs (`test-v8-embed`,
  `test-lite-embed-tokio`) — set job-scoped
  `CARGO_PROFILE_DEV_DEBUG: "0"` and `CARGO_PROFILE_TEST_DEBUG: "0"`
  consistently (their standalone workspaces do not inherit the root
  dev profile). This is not set on `size-gate`,
  `test-playground-wasm`, `engine-isolation`, `release`, or Security/
  CodeQL, and no global `RUSTFLAGS` or `/DEBUG:NONE` is added.
- **Windows MSVC ordering**: both Windows V8 jobs (`test-win-v8-default`
  and `test-win-v8-napi`) load the MSVC x64 developer environment
  (`vcvars64.bat` via `vswhere.exe`, verifying `cl.exe`, the Windows
  SDK vars, and `link.exe`, keeping `MBX_LINKER=system`) once,
  immediately after mbx setup and **before any Rust/Cargo
  compilation**, so the linker/SDK environment never mutates mid-job.
- **`mr-boxington` (`mbx` 2.2.0) on non-privileged jobs**: `fmt-and-lint`,
  the `test-v8-*`, `test-shared-std`, `test-shared-core-data`, `test-lite-*`,
  `test-lite-tokio-db`, `test-lite-embed-tokio`, `test-playground-wasm`,
  `test-win-*`, and `test-macos-*` jobs use
  `jdx/mr-boxington-action` (pinned above), preceded by the local
  `./.github/actions/install-mbx` composite (mbx 2.2.0 downloaded from the
  `jdx/mr-boxington` `v2.2.0` release, hardcoded per-OS/arch SHA-256
  verified, installed to `${RUNNER_TEMP}/mbx-bin` on `GITHUB_PATH`), with
  `version` omitted, `github-token: ""`, and
  `toolchain: ${{ env.RUST_TOOLCHAIN }}` (cache keys track the exact toolchain;
  the toolchain is installed *before* the action so its `rustc -vV` probe sees
  it), an explicit per-job `cache-key-suffix`, and `github-cache-mode: target`
  (the default warm `target/` + registry payload with incremental state carried
  in its own entry; Linux defaults `cache-links: auto`,
  `compiler-warm: true`, `raise-dirty-page-limits: true`,
  `restore-source-times: true`, `selective-restore: true`, and
  `restore-generated-files: true` are left at their defaults). The action only
  puts the `mbx` binary on `PATH` — it installs **no** Cargo shim and does not
  run `mbx setup` — so compile commands in mbx jobs invoke `mbx <command>`
  directly (`mbx build|check|test|clippy|doc|nextest`, all verified supported
  at `v2.2.0`). Metadata-only commands that compile nothing (`cargo fmt`,
  `cargo tree`, `cargo fetch`) intentionally stay plain `cargo`. GitHub-cache
  saves on the retained lanes are gated to pushes to `refs/heads/dev`
  only by the explicit backend expression above (pull requests use the
  GitHub backend restore-only; non-`dev` pushes use `local`),
  independent of the repository default branch: `save-on-pull-request: false` and
  `save-on-workflow-dispatch: false` are set explicitly, fork PRs never save,
  and no secret env vars are fed into cached steps. `size-gate` and
  `engine-isolation` stay completely mbx-free (exact release-binary size
  tracking and a 28s metadata check, respectively). `release.yml` and
  `publish-crates.yml` keep mbx and **all** caches 100% off
  (OIDC/publish isolation); `security.yml` keeps mbx off, leaving its
  pre-existing explicit CodeQL Cargo cache (the `actions/cache` step in
  the `codeql` job, `security.yml:222`) and CodeQL's own action caching
  unchanged. On Windows legs, a step right after
  the mbx action re-prepends the fresh `${RUNNER_TEMP}/mbx-bin` directory
  to `PATH` and deletes any `*.dll` files in the restored tool directory
  (`${RUNNER_TEMP}/mbx-target-tool`): the action stages its `mbx.exe`
  copy there and its post step executes that staged absolute path (saved
  `MBX_STATE`; there is no separate `post.ts`), and Windows searches the
  executable's own directory first, so a cached `VCRUNTIME140.dll` beside
  the staged copy must never shadow the system DLL.
- **Fast linker**: Linux mbx jobs (`fmt-and-lint`, the `test-v8-*`,
  `test-shared-std`, `test-shared-core-data`, `test-lite-*`, `test-lite-tokio-db`, and
  `test-lite-embed-tokio` jobs) link with mold
  3.0.0 pre-installed by the local `./.github/actions/install-mbx`
  composite: it downloads the official `rui314/mold` v3.0.0 release asset
  (`mold-3.0.0-{x86_64,aarch64}-linux.tar.gz`, hardcoded per-arch SHA-256
  verified — `6c90d4a4…1189` / `52c759d3…0577`), installs the full
  `bin/`+`lib/mold/mold-wrapper.so` layout to `${RUNNER_TEMP}/mold`, adds
  `${RUNNER_TEMP}/mold/bin` to `GITHUB_PATH`, and exports
  `MBX_LINKER=path:${RUNNER_TEMP}/mold/bin/mold` via `GITHUB_ENV` when the
  caller has not set `MBX_LINKER`. That `path:<executable>` selector is
  mbx 2.2.0's designed zero-network route (verified empirically in an
  isolated network namespace: a tiny crate links and runs with no network,
  and a logging wrapper at the `path:` target receives the real link
  invocation): bare `mold` is rejected (`unknown linker selector `mold`;
  use system, rust-lld, path:<executable>, or mold|wild@<version>`), and
  `mold@3.0.0` queries `https://api.github.com/repos/rui314/mold/releases/tags/v3.0.0`
  unauthenticated **even when mold is already on `PATH`** — the
  `403 rate limit exceeded` failure on shared GitHub-hosted runner IPs
  (60 req/hr). The release-asset download in the composite is a direct
  `github.com/…/releases/download/…` fetch, never an `api.github.com`
  query, so Linux CI makes zero `api.github.com` calls for mold. This
  replaces the old `apt install lld` + `RUSTFLAGS: "-C link-arg=-fuse-ld=lld"`
  steps (mold installs only on Linux; non-`system` linkers route through
  `clang`, which the `ubuntu-24.04` image provides — see failure modes).
  macOS (`macos-15`), Windows (`windows-latest`), and
  `test-playground-wasm` set `MBX_LINKER: "system"`: the composite's mold
  step is Linux-only and its `GITHUB_ENV` export is skipped when
  `MBX_LINKER` is already set, so `system` is never overridden — macOS
  keeps Apple's `ld_prime`, wasm keeps `wasm-ld` undisturbed, and Windows
  **must** stay `system` because mbx does not support `rust-lld` selection
  on Windows (mold/wild are Linux-only and fail the build otherwise —
  verified in mbx `docs/linkers.md` at `v2.2.0`); with `system`, mbx
  preserves Cargo's own linker choice, including the
  `CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER` the MSVC step exports
  before any compilation in `test-win-v8-default`/`test-win-v8-napi`.
- **`librusty_v8` archive cache (kept, deliberately; single-writer)**:
  Non-release V8 jobs (`fmt-and-lint`, every `test-v8-*`, both
  `test-win-v8-*`, and `test-macos-v8`) still
  extract the pinned `v8` crate version from `Cargo.lock` and restore
  `target/debug/build/gn_out` via `actions/cache/restore` (`id: v8-cache`)
  **after** the mbx action and **before**
  `bash eng/prune-stale-v8-cache.sh`, under the key
  `rusty-v8-${{ runner.os }}-${{ runner.arch }}-${{ steps.v8-version.outputs.version }}`
  — the same key the dispatch/scheduled workflows restore from, so they
  warm-start from `dev` saves. Exactly **one writer per OS/arch/version**
  may save: `test-v8-default` (Linux), `test-win-v8-default` (Windows),
  and `test-macos-v8` (macOS); every other V8 job (including
  `fmt-and-lint`) is restore-only. The matching `actions/cache/save` runs only
  at job end (after the V8 builds) and only when
  `github.event_name == 'push' && github.ref == 'refs/heads/dev' && steps.v8-cache.outputs.cache-hit != 'true'`:
  pull requests, `main` pushes, and every dispatch/scheduled run are
  strictly restore-only and never write this cache. This composes with mbx: every
  affected job explicitly exports `MBX_SHARE_OUT_DIR=0` (and
  `MBX_TARGET_VIEWS=0`) so build-script output stays inside `target/` where
  the `target` payload carries it, and the separate `gn_out` cache remains as
  belt-and-suspenders if a pruned payload ever drops the archive (the prune
  script then invalidates stale `v8` state so `v8/build.rs` re-runs). We
  intentionally do **not** switch to an external `RUSTY_V8_ARCHIVE` path
  outside `target/`: `v8/build.rs` fails when `RUSTY_V8_ARCHIVE` points at a
  missing file, so it would need exists-guard secret wiring plus post-build
  copy steps on three OSes (`librusty_v8.a` vs `rusty_v8.lib`) for no gain
  over the proven `gn_out` cache.
- **`cargo-nextest@0.9.152` & consolidated suites**: Test jobs run with `cargo-nextest`
  against consolidated `vaeljs-core/tests/` (`core_suite`, `vael_optional_suite`,
  `node_compat_suite`, `db`, `db_migrate`, `db_query_builder`, `messaging`,
  `embedder_host`), `vaeljs/tests/` (`cli`, `cli_subsystems`), consolidated
  `vaeljs-std/tests/` suites and `vaeljs-lite-core/tests/` suites (`runtime_suite`,
  `vael_suite`, `npm_suite`, `node_suite`, `node_net_suite`), and `vaeljs-lite-core/Cargo.toml`
  `[[test]] required-features` gating, plus explicit `cargo test --locked --doc` passes.

Jobs:
- **fmt-and-lint (`ubuntu-24.04`)**: Verifies `eng/size/toolchain` matches `RUST_TOOLCHAIN` (`1.100.0`),
  checks `rustfmt` (workspace plus `vaeljs-playground-wasm`, `examples/embed-v8`, and
  `examples/embed-lite-tokio`), runs `python3 eng/version-consistency.py --verify`,
  `python3 eng/package-preflight.py --self-test`, and
  `python3 eng/build-npm-types.py --self-test` (the Lite SBOM self-test
  is owned solely by `engine-isolation`),
  runs `clippy -D warnings` across the default workspace, standalone `vaeljs-core`,
  `vaeljs --no-default-features`, `vaeljs-builtins --all-features`,
  `vaeljs-module-policy --all-features`, `vaeljs-std --all-features` (plus
  `--no-default-features --features repl`), `vaeljs-remote --no-default-features`,
  `vaeljs-npm --all-features`, `vaeljs-lsp`, and `vaeljs-lite-core`/`vaeljs-lite`
  feature combinations (the `vaeljs-lite-core` solo `repl` Clippy
  iteration is owned solely by the `test-lite-cli-solo` loop); checks
  `RUSTDOCFLAGS="-D warnings" cargo doc --locked --no-deps` across the documented
  engine-neutral/Lite crates; and runs `shellcheck` on `eng/size/*.sh`,
  `eng/publish-crates.sh`, and `eng/prune-stale-v8-cache.sh`.
- **test-v8-default (`ubuntu-24.04`, GitHub mbx cache, sole Linux
  `gn_out` writer)**: `cargo nextest run --locked -p vaeljs-core -p vaeljs`
  plus doctests, and the single-build `./target/debug/vjs` execution of
  `tests/js/shared/*.test.{js,ts}`,
  `VJS_BIN=./target/debug/vjs ./target/debug/vjs tests/node_compat/run.mjs`
  (which includes `wpt_url.test.js` and `policy_divergences.test.js`), and
  `examples/webapp/app.test.ts`.
- **test-v8-features (`ubuntu-24.04`, local mbx)**: `--features vael-otel`
  filtered suite, `--no-default-features`, and the real Node-API shared
  objects (`vaeljs-napi` + `native-addons` `napi`/`napi_cli`).
- **test-v8-repl-solo (`ubuntu-24.04`, local mbx)**:
  `vaeljs-core --features repl --lib` plus no-default `repl` check, and
  solo-feature `clippy` across 17 `vaeljs-core` features.
- **test-v8-db-messaging (`ubuntu-24.04`, local mbx)**: `vael-db-all`
  (`db`, `db_query_builder`, `db_migrate` + `vaeljs` CLI check) and
  `vael-messaging` (`messaging`,
  `core_suite -E 'test(/^(dts_drift|feature_flags)::/)'` + `vaeljs` CLI check;
  covers `vael-redis`/`vael-nats`/`vael-amqp`).
- **test-v8-embed (`ubuntu-24.04`, local mbx)**: standalone
  `examples/embed-v8` `clippy` and `test` (with `debug=0` profiles).
- **test-shared-std (`ubuntu-24.04`, GitHub mbx cache, `v2-test-shared-std-…`)**:
  Tier 2A shard 1: runs only the `vaeljs-std` step (all-features, no-default,
  `repl`/`otel` variants, fuzz harnesses, solo-feature `clippy`) verbatim.
- **test-shared-core-data (`ubuntu-24.04`, local mbx)**: Tier 2A shard 2:
  `vaeljs-builtins`, `vaeljs-remote`, `vaeljs-npm`, `vaeljs-module-policy`,
  engine-neutral core (`dts`/`manifest`+`fuzz_jsonc`/`node-core`/`lsp`),
  `vaeljs-sqlite`, `vaeljs-dbapi`, `vaeljs-messaging-core` steps verbatim.
- **test-shared-crates (`ubuntu-24.04`, former combined job)**: Tests and doctests all shared/engine-neutral
  crates in parallel with Lite and V8: `vaeljs-builtins` (all + no-default),
  `vaeljs-std` (all + no-default + `repl` + solo-feature `clippy` including `repl`), `vaeljs-builtins` (`repl`), `vaeljs-module-policy` (`repl`), `vaeljs-remote` (no-default),
  `vaeljs-npm` (all), `vaeljs-module-policy` (no-default + all), `vaeljs-dts`,
  `vaeljs-manifest`, `vaeljs-node-core`, `vaeljs-lsp`, `vaeljs-sqlite`, `vaeljs-dbapi` (all + no-default +
  solo-feature `check` + `clippy`), and `vaeljs-messaging-core` (all + no-default +
  solo-feature `check` + `clippy`). Also executes all 9 deterministic parser fuzz
  harnesses (`fuzz_jsonc`, `fuzz_semver_exports`, `fuzz_npmrc`, `fuzz_jsr_url`,
  `fuzz_sql_rewriter`, `fuzz_archives`, `fuzz_http_router_cookies`, `fuzz_templates`,
  `fuzz_crypto_envelopes`), replacing the former standalone `fuzz-smoke` job.
- **test-lite-default (`ubuntu-24.04`, GitHub mbx cache)**: `cargo nextest run`
  + doctests for `vaeljs-lite-core` + `vaeljs-lite` (including the shared
  REPL pipe/Unix PTY corpus) and `virtual-fs` (`virtual_fs`).
- **test-lite-otel-manifest (`ubuntu-24.04`, local mbx)**: `--features vael-otel`
  and `vaeljs-lite-core --features manifest` (`manifest`, `runtime_suite::embedder_host`,
  `vael_suite::remote_npm`).
- **test-lite-variants (`ubuntu-24.04`, local mbx)**: minimal
  `vaeljs-lite --no-default-features`, `vaeljs-lite-core --no-default-features`,
  `--no-default-features --features node-compat`, explicit
  `vaeljs-lite-core --features repl` tests/check, and without-`vael-archive`
  (`runtime_suite::feature_flags` + `runtime_suite::runtime`).
- **test-lite-cli-solo (`ubuntu-24.04`, local mbx)**: solo-feature
  `clippy` across 22 `vaeljs-lite-core` features (including the sole
  authoritative `repl` iteration) and the single-build
  `./target/debug/vjs-lite` execution of `tests/js/shared/*.test.{js,ts}` and
  `VJS_LITE_BIN=./target/debug/vjs-lite ./target/debug/vjs-lite tests/node_compat/run.mjs`.
- **test-lite-tokio-db (`ubuntu-24.04`, GitHub mbx cache)**: Tests
  `vaeljs-lite-core --features tokio-reactor`
  (`runtime_suite::embedder_host`, `vael_suite::async_std_parity`),
  `vaeljs-lite-core --features tokio-reactor,vael-db`
  (`db`, `node_compat_tier1`, `dts_drift`, `runtime_suite::{embedder_host,feature_flags,runtime,timers_and_modules}`,
  `vael_suite::{async_std_parity,ssh}`), and checks
  `vael-db-all` for `vaeljs-lite-core` and `vaeljs-lite`.
- **test-lite-embed-tokio (`ubuntu-24.04`, local mbx)**: `clippy` + `test`
  on standalone `examples/embed-lite-tokio` (with `debug=0` profiles).
- **test-playground-wasm (`ubuntu-24.04`)**: mbx with
  `working-directory: vaeljs-playground-wasm` (its standalone `[workspace]`
  with its own `Cargo.lock`, so the `target` payload caches that workspace's
  `target/`; the root-workspace `vaeljs-lite-core` wasm32 `clippy` still runs
  through `mbx` for in-job dedup) and `MBX_LINKER: "system"` so `wasm-ld` is
  never disturbed. Runs `vaeljs-playground-wasm` host tests and
  `wasm32-unknown-unknown` `clippy -D warnings`, plus `vaeljs-lite-core`
  `wasm32-unknown-unknown` `clippy -D warnings`.
- **engine-isolation (`ubuntu-24.04`)**: Runs `python3 eng/generate-lite-sbom-ws.py --self-test`
  and verifies via `cargo tree --locked` (without mbx or any cache) that:
  1. Default workspace and `vaeljs` graphs exclude stock and forked QuickJS crates
     (`rquickjs`, `rquickjs-core`, `rquickjs-sys`, `vaeljs-quickjs-sys`, `vaeljs-rquickjs-core`).
  2. `vaeljs-lite` and `vaeljs-lite-core` exclude `deno_core`, `deno_v8`, `v8`, `tokio`,
     `hyper`, `tar`, `vaeljs-messaging-core`, `vaeljs-lsp`, and `vaeljs-napi`, and reject
     graphs with both `rquickjs-sys` and `vaeljs-quickjs-sys` (both emit `libquickjs.a`).
     The default native graph intentionally includes `vaeljs-ffi`/`libloading`/`libffi`
     and `vaeljs-sqlite`/`rusqlite`/`libsqlite3-sys`;
     `--no-default-features` and `--no-default-features --features node-compat` exclude all
     of them, and the `wasm32` playground graph excludes them too.
  3. `vaeljs-dts` has zero normal dependencies.
  4. `vaeljs-module-policy --no-default-features` has zero normal dependencies.
  5. `vaeljs-builtins`, `vaeljs-sqlite`, `vaeljs-lsp`, `vaeljs-node-core`, `vaeljs-ffi`, and `vaeljs-std --all-features` normal graphs exclude JS engines, `tokio`, and `hyper` (`vaeljs-dbapi` and `vaeljs-messaging-core` exclude JS engines), and `vaeljs-std --no-default-features --features crypto,os,template` excludes `neotales-ssh`. The workspace resolves exactly one `libloading 0.8.9`, one `libffi`, and one `libffi-sys`.
  6. `vaeljs-remote --no-default-features` and `vaeljs-npm` normal graphs exclude `ureq` and JS engines.
  7. `vaeljs-lite-core --no-default-features` normal graph excludes `deno_ast`, `deno_core`, `deno_v8`, `v8`, `vaeljs-builtins`, `vaeljs-dts`, `vaeljs-manifest`, `vaeljs-node-core`, `vaeljs-npm`, `vaeljs-remote`, `vaeljs-sqlite`, `vaeljs-std`, `vaeljs-ffi`, `libloading`, `libffi`, `rusqlite`, and `libsqlite3-sys`.
  8. Every `Cargo.lock` pins exactly one `rusqlite` and one `libsqlite3-sys`, and no stock QuickJS package or `0.15.1` residue remains.
  9. REPL-only graphs (`vaeljs-lite --no-default-features`, `vaeljs-lite-core --features repl`
     and `--no-default-features --features repl`, `vaeljs-std --no-default-features --features repl`)
     exclude `tokio`/`hyper`/V8/`deno_core` and other engine crates; `vaeljs-lite-core --no-default-features`
     still excludes `vaeljs-std`/`deno_ast`/`vaeljs-builtins`, and `vaeljs` never links QuickJS.
- **size-gate (`ubuntu-24.04`)**: Restores `~/.cargo/registry/cache` and `~/.cargo/git/db`
  via `actions/cache/restore` (`id: cargo-cache`, key unchanged) and saves
  them only on `dev` pushes (`github.event_name == 'push' && github.ref == 'refs/heads/dev' && steps.cargo-cache.outputs.cache-hit != 'true'`),
  at job end — still without mbx, `Swatinem/rust-cache`, or any linker override
  (kept exact so release binary size tracking is never perturbed; this only
  tightens cache-write security, it adds no mbx/mold), populates metadata via
  `cargo fetch --locked`, and runs `bash eng/size/check.sh`.
- **test-win-v8-default (`windows-latest`, local mbx, sole Windows
  `gn_out` writer, `shell: bash`)**: MSVC initialisation first (see
  above), then `mbx nextest run --locked --retries 1 -p vaeljs-core -p vaeljs`.
  Tier 2A: the `vjs` CLI/WPT step moved to `test-win-v8-napi`.
- **test-win-v8-napi (`windows-latest`, local mbx, `shell: bash`)**: MSVC
  initialisation first, then the real Node-API shared objects
  (`vaeljs-napi` + `native-addons` `napi`/`napi_cli`), then (Tier 2A) builds
  the production-shaped non-native `vjs` once
  (`mbx build --locked -p vaeljs --bin vjs`, no `native-addons`) and runs
  `tests/js/shared/*.test.{js,ts}` plus `tests/node_compat/wpt_url.test.js`.
- **test-win-lite-shared (`windows-latest`, local mbx, `shell: bash`)**:
  `mbx nextest run --locked --retries 1` across shared crates
  (`--all-features` and engine-neutral crates).
- **test-win-lite-core (`windows-latest`, local mbx, `shell: bash`)**:
  Tier 2A shard 1 "Windows Lite Tests (Lite + FFI)":
  `vaeljs-lite-core` + `vaeljs-lite` nextest (+ `vaeljs-ffi`), then the
  explicit fail-closed native rejection (`vaeljs-lite/tests/napi_cli.rs`;
  returned here per measured run `50196967275` — 39s reusing the
  `test-support` artifacts the preceding nextest step already compiled,
  vs 4m54s cold plus a second production compile in
  `test-win-lite-cli`).
- **test-win-lite-cli (`windows-latest`, local mbx, `shell: bash`,
  `timeout-minutes: 15`)**:
  Tier 2A shard 2 "Windows Lite Tests (CLI + JS/WPT)": builds the
  production-shaped `vjs-lite` once and runs
  `tests/js/shared/*.test.{js,ts}` plus
  `tests/node_compat/wpt_url.test.js` only (~7m30s; `napi_cli` lives in
  `test-win-lite-core`, above).
- **test-macos-v8 (`macos-15`, local mbx, sole macOS `gn_out` writer,
  `shell: bash`)**: the former `test-cross-os-v8` macOS leg verbatim —
  default nextest (`--retries 1`), real Node-API fixtures, CLI build +
  shared JS/WPT suites, plus (Tier 2A) the engine-neutral
  `Test shared and engine-neutral core crates` step moved from
  `test-macos-lite`. Kept as one of only two macOS jobs.
- **test-macos-lite (`macos-15`, local mbx, `shell: bash`)**: the former
  `test-cross-os-lite` macOS leg verbatim — shared crates, Lite + FFI,
  explicit native rejection, CLI build + shared JS/WPT suites. Tier 2A:
  the engine-neutral core step moved to `test-macos-v8` (see above).

Invariant checklist for `ci.yml` (Tier 1 + Tier 2A): no test/lint/doctest/
feature/platform/security coverage removed (see inventory note
above); Wasm tests and both wasm32 Clippys, SBOM/graph isolation
assertions, and the offline size ledger unchanged; no `mbx` in
`size-gate`, `engine-isolation`, Security, `release`, or `publish`;
40-char SHA pins, `contents: read`, `persist-credentials: false`,
verified `install-mbx` on `PATH` with empty `github-token: ""`
preserved; `gn_out` single-writer per OS/arch/version on trusted
`push` to `dev` only; Windows/macOS decoupled (a `macos-15`
capacity stall never delays Windows).

### Documented failure modes (`ci.yml`)
- **Toolchain drift**: `eng/size/toolchain` was updated without updating
  `RUST_TOOLCHAIN` in `ci.yml` / `release.yml` / `publish-crates.yml` / `security.yml` /
  `nightly-smoke.yml` (or vice versa). Update all together in one deliberate commit.
- **Offline size-gate failure (`cargo tree failed`)**: `eng/size/measure.sh`
  invokes `cargo tree --offline`; `cargo fetch --locked` must run (or be restored
  from cache) before `bash eng/size/check.sh`.
- **Engine or feature leakage**: Adding an unguarded dependency between `vaeljs*`
  (V8) and `vaeljs-lite*` (QuickJS), or into zero-dep/offline crates, breaks
  `engine-isolation`. Inspect `Cargo.toml` feature wiring and run
  `cargo tree -e normal -p <pkg>`.
- **Rustdoc warning regression**: Broken intra-doc links or bare URLs in the
  documented crates fail `RUSTDOCFLAGS="-D warnings" cargo doc`.
- **Stale `v8` partial cache (`could not find native static library 'rusty_v8'`)**:
  A pruned cache can drop `gn_out` while keeping `v8` build/fingerprint state.
  Non-release V8 jobs (`fmt-and-lint`, every `test-v8-*`,
  both `test-win-v8-*`, `test-macos-v8`) restore
  `target/debug/build/gn_out` via `actions/cache/restore` after the mbx action and
  **before** running `bash eng/prune-stale-v8-cache.sh` (saves are `dev`-push-only,
  see the cache bullet above); on a `gn_out` miss,
  `prune-stale-v8-cache.sh` invalidates stale `v8` build/fingerprint
  directories so `v8`'s `build.rs` re-runs cleanly and repopulates the cache.
- **Linker selection leaking to `wasm32` or non-Linux targets**: Linux
  jobs set no `MBX_LINKER`: the install-mbx composite installs mold only
  on Linux and exports `MBX_LINKER=path:${RUNNER_TEMP}/mold/bin/mold`
  only when `MBX_LINKER` is unset, so the explicit
  `MBX_LINKER: "system"` on `test-playground-wasm`, macOS, and Windows is
  never overridden. Never reintroduce `mold@3.0.0` (or bare `mold`, an
  invalid selector): `mold@<version>` makes mbx query
  `api.github.com/repos/rui314/mold/releases/tags/<version>`
  unauthenticated even with mold on `PATH`, which 403-rate-limits on
  shared runner IPs. mbx installs managed mold/wild on Linux only and does
  not support `rust-lld` on Windows — a non-`system` selector there fails
  before Cargo starts rather than silently relinking. Non-`system`
  linkers route through `clang`, so a Linux image without `clang` on
  `PATH` fails the same way; the stock `ubuntu-24.04` image provides it.
- **mbx invoked via plain `cargo` (silent bypass)**: The action installs no
  Cargo shim, so any future `cargo build|test|clippy|...` added to an mbx job
  compiles without mbx (no eager incremental state, no in-job dedup) even
  though the `target/` payload still caches the result. Use `mbx <command>`
  for compile commands; `cargo fmt|tree|fetch` (metadata only) may stay plain.
- **Stale/corrupt mbx cache**: Bump that lane's `cache-generation`
  in `ci.yml` (each retained GitHub-cache lane has its own
  `v2-<lane>-…` generation; the dispatch/scheduled workflows pin
  `cache-generation: v1`; see the restore-prefix note under
  `ci-targeted.yml` below) to start from an empty cache namespace
  for that lane only. Local-backend lanes have no GitHub cache to bump. On dispatch workflows, re-run with `skip_cache: true` for a
  100% cold run: `backend: local`, `compiler-warm: false`,
  `empty-volume-fallback: "false"`, and the `gn_out` restore is gated off
  (`if: ${{ !inputs.skip_cache }}`), so nothing is restored or saved
  (`cache-generation: v1` is unchanged but unused under the local backend).
  Restored debuginfo can retain the saving checkout's paths; this is cosmetic in CI.
- **Windows `native-addons` missing `cl.exe` / Windows SDK**: both Windows
  V8 jobs (`test-win-v8-default`, `test-win-v8-napi`)
  run under `shell: bash`, which does not inherit `vcvars64.bat` (`PATH`, `INCLUDE`,
  `LIB`, `LIBPATH`, `WindowsSdkDir`, `VCToolsInstallDir`). The `pwsh` step
  `Load MSVC developer environment (Windows)` — which runs once,
  immediately after mbx setup and before any compilation — locates
  `vcvars64.bat` via `vswhere.exe`, exports the captured environment
  diff into `GITHUB_PATH`/`GITHUB_ENV`, and verifies `cl.exe` and
  `link.exe` before any `mbx` compile/test step runs.

## `release.yml`

Tag-only (`v*`) 8-target release build, packaging, smoke verification,
security gating, SBOM/provenance generation, and immutable GitHub Release
publishing workflow. Workflow-level permissions are strictly `contents: read` so
`verify-tag`, `security-gates`, the read-only `generate-sboms` job, and all 8
`build` matrix jobs remain read-only; `contents: write`, `id-token: write`, and
`attestations: write` are granted exclusively to `publish-release` to verify
checksums, attest provenance, and create the GitHub Release via `GITHUB_TOKEN`
(zero external secrets; no crates.io publishing). All `actions/checkout` steps
set `persist-credentials: false`.

Jobs:
- **verify-tag (`ubuntu-24.04`)**:
  - Checks out full tag history (`fetch-depth: 0`) and rejects lightweight tags
    (`git cat-file -t refs/tags/<tag>` must equal `tag`) or tags not reachable
    from `origin/dev` / `origin/main`.
  - Verifies `eng/size/toolchain` matches `RUST_TOOLCHAIN` (`1.100.0`).
  - Verifies via `cargo metadata --no-deps --locked --format-version 1`, `jq`, and
    `python3 eng/version-consistency.py --verify` that all 18 workspace packages
    have `.version == "${GITHUB_REF_NAME#v}"`, consistent internal pins, and none
    have `.publish == []` (`publish = false`).
  - Generates canonical V8 and Lite TypeScript declaration trees via the zero-dep
    `vaeljs-dts` example (`cargo run --locked -p vaeljs-dts --example emit_types -- --profile v8|lite`),
    avoiding a full `vjs-lite` compile, and uploads `release-types`.
- **security-gates (`needs: verify-tag`, `ubuntu-24.04`)**:
  - Runs `cargo audit --deny warnings --deny yanked` (`cargo-audit@0.23.0`) against
    `Cargo.lock`, `vaeljs-playground-wasm/Cargo.lock`, `examples/embed-v8/Cargo.lock`,
    and `examples/embed-lite-tokio/Cargo.lock`.
  - Runs `cargo deny` (`cargo-deny@0.22.1`) across the V8 workspace, standalone
    `vaeljs-lite`, standalone `vaeljs-playground-wasm`, `examples/embed-v8`, and
    `examples/embed-lite-tokio` (`-A unmatched-skip -A unnecessary-skip`).
  - Fails unless `cargo tree --locked --all-features -i cooked-waker` reports
    no match for both `vaeljs-lite/Cargo.toml` and `vaeljs-lite-core/Cargo.toml`.
    An optional feature cannot hide that edge.
  - Downloads SHA-256 verified `gitleaks` (`8.30.1`) and scans full git history
    using `.gitleaks.toml`.
- **build (`needs: verify-tag`, `fail-fast: false`, 8 targets)**:
  - `linux-amd64-glibc` (`x86_64-unknown-linux-gnu` on `ubuntu-24.04`, `.tar.gz` + `.tar.zst`, native)
  - `linux-arm64-glibc` (`aarch64-unknown-linux-gnu` on `ubuntu-24.04-arm`, `.tar.gz` + `.tar.zst`, native)
  - `linux-amd64-musl` (`x86_64-unknown-linux-musl` on `ubuntu-24.04`, `.tar.gz` + `.tar.zst`, dynamic musl built in the digest-pinned `eng/release/Dockerfile.musl` builder image as the non-root runner UID; smoke-tested read-only in the digest-pinned `eng/release/Dockerfile.musl-smoke` clean-room runtime)
  - `linux-arm64-musl` (`aarch64-unknown-linux-musl` on `ubuntu-24.04-arm`, `.tar.gz` + `.tar.zst`, dynamic musl as above)
  - `macos-arm64` (`aarch64-apple-darwin` on `macos-15`, `.tar.gz` + `.tar.zst`, native)
  - `macos-amd64` (`x86_64-apple-darwin` on `macos-15`, `.tar.gz` + `.tar.zst`, cross)
  - `windows-amd64` (`x86_64-pc-windows-msvc` on `windows-2022`, `.zip`, native)
  - `windows-arm64` (`aarch64-pc-windows-msvc` on `windows-11-arm`, `.zip`, native)
  - Runs `step-security/harden-runner` (`egress-policy: audit`) on Linux runners,
    keeps cold build cache isolation (no mbx or `Swatinem/rust-cache`), fetches locked
    dependencies with 3x retry, builds `cargo build --release --locked --target <target> -p vaeljs -p vaeljs-lite`
    (emitting a `::error` check-run annotation on failure), and packs deterministic
    archives (`zstd -q -19 -T0` for `.tar.zst`, `gzip`/`pigz -n` for `.tar.gz`, `7z`/ZIP for Windows).
  - Before packing, Unix lanes fail if `strings` or `nm` find `cooked_waker` or
    `cooked-waker` in `vjs` or `vjs-lite`. Windows lanes read `vjs.exe` and
    `vjs-lite.exe` and fail on any ASCII/UTF-8 or UTF-16LE occurrence of those names.
  - Extracts each archive into a clean temporary directory (verifying `.tar.zst`
    extraction matches `.tar.gz` binaries byte-for-byte) and runs smoke checks
    (including strictly fail-closed `arch -x86_64` verification on `macos-amd64`).
  - Uploads `release-archives-<slug>`.
- **generate-sboms (`needs: [verify-tag, security-gates]`, `ubuntu-24.04`, `permissions: contents: read`)**:
  - Generates the 3 SBOMs (SPDX + 2× CycloneDX, steps below) under read-only permissions and uploads `release-sboms-<tag>`; SBOM tooling never runs under publish write/OIDC permissions.
- **publish-release (`needs: [build, security-gates, generate-sboms]`, `ubuntu-24.04`, `permissions: contents: write, id-token: write, attestations: write`)**:
  - Runs `step-security/harden-runner` (`egress-policy: audit`).
  - (SBOM generation itself runs in `generate-sboms` above.) It generates an SPDX JSON SBOM (`anchore/sbom-action`) and CycloneDX JSON SBOMs (`cargo-cyclonedx@0.5.10`):
    - `vjs-<tag>.cdx.json`: generated from `vaeljs` in the full workspace and
      verified with `jq -e` to be non-empty CycloneDX with no `sqlx`, stock QuickJS, or forked QuickJS components.
    - `vjs-lite-<tag>.cdx.json`: generated via `eng/generate-lite-sbom-ws.py prepare`
      and `verify --platform x86_64-unknown-linux-gnu` in an isolated temporary
      workspace excluding `vaeljs`, `vaeljs-core`, `vaeljs-dbapi`, `vaeljs-lsp`,
      `vaeljs-messaging-core`, and `vaeljs-napi` (with `vaeljs-dbapi` staged under `workspace.exclude`
      with materialized manifest fields so `vaeljs-lite-core`'s off-by-default
      optional `vael-db` path dependency resolves without activating) using the
      exact pinned `Cargo.lock`, including the published QuickJS fork crates.
      Verified via `jq -e` to have zero `tokio`,
      `tokio-macros`, `v8`, `deno_v8`, `deno_core`, `sqlx`, `neotales-dbapi`,
      `neotales-migration`, or `vaeljs-dbapi` components and not to mix stock and
      forked QuickJS sys crates.
  - Downloads all 28 archives and the 3 SBOM artifacts into `dist/`, copies the
    tag-matched `install.sh`/`install.ps1` from the tagged checkout, validates the
    exact expected 33-filename set, generates and verifies `SHA256SUMS.txt` (33
    entries including both installers), attests SLSA build provenance
    (`actions/attest-build-provenance` v4.2.2; subjects include the installers)
    and **all 3 SBOMs** via `actions/attest` v4.2.2 (SPDX SBOM across all 28 archives,
    `vjs` CycloneDX SBOM across the 14 `vjs` archives, and `vjs-lite` CycloneDX SBOM
    across the 14 `vjs-lite` archives), and uploads `release-bundle-<tag>` (`retention-days: 30`).
  - Creates the release atomically as draft first (`gh release create --draft --verify-tag`),
    promotes via `gh release edit --draft=false`, marks `-` tags `--prerelease`,
    refuses to overwrite existing releases, and verifies `isDraft == false` and
    asset count equals `34` (28 archives + 3 SBOMs + `install.sh` + `install.ps1` + `SHA256SUMS.txt`).

### Documented failure modes (`release.yml`)
- **Lightweight tag pushed**: `git cat-file -t refs/tags/<tag>` returns `commit`
  instead of `tag`. Recreate as an annotated tag (`git tag -a vX.Y.Z -m "..."`).
- **Version or publish readiness mismatch**: Any workspace crate `.version` differs
  from `${GITHUB_REF_NAME#v}`, fails `eng/version-consistency.py --verify`, or sets
  `publish = false` (`.publish == []`). Align all workspace manifests before tagging.
- **Unavailable `macos-amd64` execution runner**: `macos-amd64` smoke is
  strictly fail-closed; if `arch -x86_64` (Rosetta 2 or an Intel macOS runner)
  is unavailable or fails, the `build` job fails rather than skipping execution
  smoke checks.
- **Existing release on immutable tag**: `publish-release` refuses to overwrite or
  delete an existing draft or published GitHub Release for `<tag>`. Resolve
  manually or cut a new version tag.
- **SBOM hygiene or lockfile drift**: `publish-release` fails closed if
  `eng/generate-lite-sbom-ws.py` detects `Cargo.lock` drift, `deno_error` pulling
  `tokio`/`tokio-macros`, or forbidden components in either `.cdx.json` SBOM.
  Inspect `eng/generate-lite-sbom-ws.py` and `cargo tree -p vaeljs-lite`.
- **OS code signing & crates.io (`system-admin` boundary)**: This workflow does
  not perform OS binary code signing or publish crates (`publish-crates.yml`
  handles crates.io publishing independently via Trusted Publishing OIDC).
  Coordinate with `system-admin` outside this workflow for OS signing.

## `publish-crates.yml`

Tag-driven (`v*`) crates.io Trusted Publishing (OIDC) workflow for all 18
workspace crates in canonical topological order. Workflow-level permissions are
strictly `contents: read`; `workflow_dispatch` runs only the read-only `check`
job (dry-run preflight) and never publishes. Runs with `CARGO_INCREMENTAL: "0"`,
`persist-credentials: false`, and cold build cache isolation (no mbx or `Swatinem/rust-cache`).

Jobs:
- **check (`ubuntu-24.04`)**:
  - Verifies `eng/size/toolchain` matches `RUST_TOOLCHAIN` (`1.100.0`).
  - Runs `cargo fmt --all -- --check`, `python3 eng/version-consistency.py --verify`,
    `python3 eng/package-preflight.py --self-test`, and `python3 eng/package-preflight.py`
    (dry-run preflight classifier across all 18 crates).
- **version (`if: startsWith(github.ref, 'refs/tags/v')`, `ubuntu-24.04`)**:
  - Verifies annotated tag (`git cat-file -t == tag`), branch ancestry on
    `origin/dev` or `origin/main`, `python3 eng/version-consistency.py --verify`,
    and `GITHUB_REF_NAME == "v<workspace_version>"`.
- **publish (`if: startsWith(github.ref, 'refs/tags/v')`, `needs: [check, version]`, `timeout-minutes: 60`, `permissions: id-token: write, contents: read`)**:
  - Runs `step-security/harden-runner` (`egress-policy: audit`).
  - Intentionally omits any `environment:` key because crates.io Trusted
    Publishing compares the OIDC `environment` claim and requires an empty
    environment to match crates configured without an environment.
  - Exchanges an OIDC token via `rust-lang/crates-io-auth-action` (`v1.0.6` SHA)
    and executes `bash eng/publish-crates.sh --wait-rate-limit 60` with
    `CARGO_REGISTRY_TOKEN` passed via environment variable.
  - `eng/publish-crates.sh` is idempotent across already-published versions (`HTTP 200` /
    `"already uploaded"`), polls the crates.io sparse index (`https://index.crates.io/`)
    with exponential backoff (`2s, 2s, 3s, 5s`...) before publishing dependent siblings,
    handles brand-new crate bursts (`--new-crate-burst 5`, `--new-crate-cooldown 610`),
    and waits `>= 60s` (or `"Please try again after ..."` + 5s) on HTTP `429` rate limits.

### Documented failure modes (`publish-crates.yml`)
- **Tag / workspace version mismatch**: `GITHUB_REF_NAME` differs from
  `v<workspace.package.version>`, or internal pins in `Cargo.toml` /
  `vaeljs-playground-wasm/Cargo.toml` drifted. Fix with
  `python3 eng/version-consistency.py --set X.Y.Z` before tagging.
- **crates.io OIDC authentication failure**: Any crate lacks a matching Trusted
  Publisher (`owner: vaelworks`, `repository: vaeljs`, `workflow: publish-crates.yml`,
  empty environment), or has not yet been manually published for its initial
  release. See [RELEASE.md](../../RELEASE.md).
- **HTTP 429 rate limit or index lag**: `eng/publish-crates.sh` automatically
  polls the sparse index and waits on rate limits up to `--max-attempts 40`. If
  exhausted, re-run the workflow or resume manually with
  `eng/publish-crates.sh --from <crate>`.
- **Non-retryable `cargo publish` error**: Compile errors, tarball verification
  failures, missing external dependencies, or manifest errors fail immediately
  with exit `1`. Fix the underlying crate issue and cut a new patch tag.

## npm types deployment (paused)

Automated npm deployment of `@vaeljs/types` is **paused** while npm
setup is finalised, so the previous tag-driven OIDC workflow has been temporarily
removed from this directory. The local staging tool remains at
[`eng/build-npm-types.py`](../../eng/build-npm-types.py) (see
[`eng/npm-types/README.md`](../../eng/npm-types/README.md)), and its `--self-test`
still runs on every push/PR in `ci.yml` (`fmt-and-lint`).

When npm publishing is re-enabled, restore the tag-driven OIDC workflow and the
`@vaeljs/types` Trusted Publisher on npmjs.com (`owner: vaelworks`,
`repository: vaeljs`, `environment: production`); see [RELEASE.md](../../RELEASE.md).

## `security.yml`

Runs on pushes/PRs to `dev` and `main` (with `paths-ignore: ['**/*.md', 'docs/**', 'LICENSE.md', '.gitignore', '.gitattributes']`; `deny.toml` is not ignored),
on a daily `06:41 UTC` schedule (`41 6 * * *`), and on `workflow_dispatch`.
All `actions/checkout` steps set `persist-credentials: false`.

Jobs:
- **cargo-audit (`cargo-audit@0.23.0`)**: `cargo audit --deny warnings --deny yanked`
  against `Cargo.lock`, `vaeljs-playground-wasm/Cargo.lock`,
  `examples/embed-v8/Cargo.lock`, and `examples/embed-lite-tokio/Cargo.lock`.
- **cargo-deny (`cargo-deny@0.22.1`)**: Checks advisories, bans, licenses, and sources
  against `deny.toml` for the V8 workspace, standalone `vaeljs-lite`, standalone
  `vaeljs-playground-wasm`, `examples/embed-v8`, and `examples/embed-lite-tokio`.
  MPL-2.0 is banned except five exact `[[licenses.exceptions]]` pins. Graphs that
  do not contain `cooked-waker` pass `-A license-exception-not-encountered`.
  The same job fails if `vaeljs-lite` or `vaeljs-lite-core` gains any
  `cooked-waker` edge under `cargo tree --locked --all-features`.
- **gitleaks (`gitleaks` `8.30.1`, SHA-256 verified)**: Scans PR commit ranges
  (`PR_BASE_SHA..PR_HEAD_SHA`) on pull requests or full git history otherwise, using `.gitleaks.toml`.
- **codeql**: Runs CodeQL (`security-extended,security-and-quality`) for `rust`
  and `javascript-typescript`, loading `.github/codeql/codeql-config.yml`
  (`paths-ignore: fuzz/**, **/tests/**, tests/**`) so all production source
  remains under `security-extended,security-and-quality`, while caching Cargo
  registry/git and `target/debug/build/gn_out` for the `rust` leg via
  `actions/cache`.
- **workflow-lint**: Downloads SHA-256 verified `actionlint` (`1.7.12`) and runs
  `actionlint .github/workflows/*.yml` plus `zizmor --min-severity medium .github/workflows` (`zizmor@1.33.1`).

## `nightly-smoke.yml`

Runs on a daily `06:17 UTC` schedule (`17 6 * * *`) and `workflow_dispatch`, with
read-only permissions (`contents: read`), `CARGO_INCREMENTAL: "0"`, and
`persist-credentials: false`. Restores Cargo cache via mbx
(`cache-key-suffix: nightly-smoke`, `cache-generation: v1`,
Linux mold via the composite-exported `MBX_LINKER=path:${RUNNER_TEMP}/mold/bin/mold`;
SHA-256-verified mbx 2.2.0 pre-installed by
`./.github/actions/install-mbx`, `version` omitted, `github-token: ""`) plus
`target/debug/build/gn_out` via `actions/cache/restore` only — same
`rusty-v8-${{ runner.os }}-${{ runner.arch }}-${{ steps.v8_ver.outputs.version }}`
key `ci.yml` saves on `dev` pushes, gated on `if: ${{ !inputs.skip_cache }}`, so
scheduled/dispatch runs never write `gn_out` — before `eng/prune-stale-v8-cache.sh`.
`skip_cache: true` is 100% cold (`backend: local`, `compiler-warm: false`,
`empty-volume-fallback: "false"`, no `gn_out` restore),
builds `vjs` and `vjs-lite` with `mbx build` and pinned Rust `1.100.0`, and executes live read-only
network smoke tests (with 3x retry on transient upstream network errors) in ephemeral
temporary directories (`XDG_CACHE_HOME` isolated per run, cleaned up on exit):
1. `registry.npmjs.org`: `vael:fetch` (`fetchSync` + `fetch`), live `npm:` ESM
   resolution (`npm:escape-string-regexp@5.0.0`), then `add` to pin the package
   and `--offline --frozen-lockfile` CAS replay in an isolated project per engine.
2. `jsr.io`: live `jsr:` module resolution (`jsr:@std/bytes@1.0.4/equals`).
3. `raw.githubusercontent.com`, `gh:`, and `github:`: `--allow-remote` HTTPS module resolution.

### Documented failure modes (`nightly-smoke.yml`)
- **Upstream registry or CDN outage / rate limit**: Transient failures from
  `registry.npmjs.org`, `jsr.io`, or `raw.githubusercontent.com` fail the
  nightly run without blocking PR/push CI. Re-run via `workflow_dispatch` once
  upstream recovers.
- **TLS / CAS / specifier regression**: If `vjs` or `vjs-lite` fails to resolve
  the pinned `npm:`, `jsr:`, or `https:`/`gh:`/`github:` targets under `--allow-remote`,
  inspect `vaeljs-remote` / `vaeljs-npm` HTTP client and cache handling.

## `npm-compat.yml`

Manual-only (`workflow_dispatch` only — no `push`, `pull_request`, or
`schedule`) npm compatibility scorecard. Workflow-level permissions are
strictly `contents: read`, `concurrency` never cancels in progress, and
`CARGO_INCREMENTAL: "0"`/`RUST_TOOLCHAIN: "1.100.0"` match the other workflows.
Uses pinned Rust `1.100.0`, Node `26.15.1` (`actions/setup-node` v7.2.0 with
`package-manager-cache: false`), mbx (`cache-key-suffix: npm-compat`,
`cache-generation: v1`, Linux mold via the composite-exported
`MBX_LINKER=path:${RUNNER_TEMP}/mold/bin/mold`; SHA-256-verified mbx 2.2.0
pre-installed by `./.github/actions/install-mbx`, `version` omitted,
`github-token: ""`), the
`target/debug/build/gn_out` `librusty_v8` archive cache restored (never saved)
via `actions/cache/restore` under the same
`rusty-v8-${{ runner.os }}-${{ runner.arch }}-${{ steps.v8-version.outputs.version }}`
key `ci.yml` saves on `dev` pushes, gated on `if: ${{ !inputs.skip_cache }}`, and
`eng/prune-stale-v8-cache.sh` exactly as non-release V8 jobs do in `ci.yml`.

Inputs:
- `runtime` (`both` | `vjs` | `vjs-lite`, default `both`)
- `filter` (comma-separated package names or categories, default empty)
- `limit` (default `100`)
- `timeout_seconds` (per-package timeout, default `20`)
- `fail_on_failures` (boolean, default `false` so exploratory runs always emit a
  full report and stay green)
- `skip_cache` (boolean, default `false`; 100% cold triage: mbx
  `backend: local` + `compiler-warm: false` + `empty-volume-fallback: "false"`,
  and the `gn_out` restore is gated off — nothing is restored or saved;
  `cache-generation: v1` is unchanged but unused under the local backend)

Job:
- **npm-compat (`ubuntu-24.04`, `timeout-minutes: 180`)**: installs Rust,
  sets up mbx/mold, runs `node --test eng/npm-compat/run.test.mjs` (helper unit tests), then
  `node eng/npm-compat/run.mjs --dry-run` (validates the exact 100-entry
  manifest, uniqueness, every `npm:` rewrite, and every smoke snippet), builds
  only the requested binaries with
  `mbx build --locked -p vaeljs --bin vjs` and/or
  `-p vaeljs-lite --bin vjs-lite`, then executes `eng/npm-compat/run.mjs` over
  each selected package in an isolated temporary workspace with a throwaway
  `XDG_CACHE_HOME`. Every package is invoked as
  `vjs --allow-remote --no-config <entry.mjs>` (there is no `run` subcommand)
  with explicit `npm:<pkg>` specifiers. Captures exit code, duration, the
  resolved version from the per-package `vael.lock`, and output tails,
  classifies failures (`missing-node-builtin`, `cjs-unsupported`,
  `missing-api`, `npm-resolve-error`, `timeout`, `runtime-error`), and
  aggregates the top missing `node:*` builtins (expected vs surprise gaps) and
  APIs. Reports are flushed after every row, so an interrupted or timed-out job
  still leaves a partial scorecard. Writes the Markdown scorecard to
  `$GITHUB_STEP_SUMMARY` and uploads `report.json` + `report.md` as the
  `npm-compat-report` artifact (`if: always()`, `retention-days: 30`).

Environment scrubbing: the child gets only an allowlist (`PATH`, OS
temp/system essentials, locale), a throwaway `XDG_CACHE_HOME`, and `HOME` /
`USERPROFILE` pointing at the per-package workspace (which has no `.npmrc`).
Host tokens and CI secrets are dropped, and
`NPM_CONFIG_USERCONFIG`/`npm_config_userconfig` are blanked. This is **not** an
OS sandbox: a package can still execute from the inherited `PATH` and open
absolute paths, so the workflow relies on the ephemeral runner and the
throwaway workspace for the boundary.

See [eng/npm-compat/README.md](../../eng/npm-compat/README.md) for local usage
and `gh workflow run` examples.

### Documented failure modes (`npm-compat.yml`)
- **Live registry flake or rate limit**: npm installs run against the public
  registry. Transient `ECONNRESET`/`429` responses appear as
  `npm-resolve-error` in the scorecard. Re-run the workflow; the CAS cache is
  throwaway, so a rerun refetches cleanly.
- **Per-package timeout (`sleep`-like hang)**: the harness kills the whole
  process group on POSIX (`-pid`) or uses `taskkill /T /F /PID` on Windows after
  `timeout_seconds` and records `timeout` rather than hanging the job.
  `SIGINT`/`SIGTERM` also flush the partial report and kill in-flight children.
  Raise `timeout_seconds` (maximum `3600`) for a slow package.
- **Strict-mode red run**: `fail_on_failures=true` intentionally exits `1`
  when any package fails. The scorecard, job summary, and artifact are still
  produced because the summary/upload steps use `if: always()`. Leave the input
  `false` for exploratory runs.
- **Manifest drift**: `--dry-run` fails closed unless the manifest has exactly
  100 packages, names are unique, `format`/`category` are valid, every snippet
  references its package and rewrites to an `npm:<name>` specifier, and every
  snippet parses. It needs no network and no binaries.
- **Missing binary**: `--runtime both` (or a stale build) requires both
  `target/debug/vjs` and `target/debug/vjs-lite` (with `.exe` accepted on
  Windows); the harness exits `2` with the missing path before running any
  package.

## `.github/dependabot.yml`, `eng/generate-lite-sbom-ws.py`, & `eng/build-npm-types.py`

- **`.github/dependabot.yml`**: Schedules weekly dependency updates for
  `github-actions` (`/`) and `cargo` across `/` (root workspace),
  `/vaeljs-playground-wasm`, `/examples/embed-v8`, and `/examples/embed-lite-tokio`,
  ignoring `windows-sys >= 0.62.0` across Cargo ecosystems while upstream
  crates (`tokio`, `mio`, `socket2`, `deno_core`, `tempfile`, `schannel`) remain
  pinned to `0.61.2` under `deny.toml`'s `multiple-versions = "deny"`.
- **`eng/generate-lite-sbom-ws.py`**: Prepares and verifies the isolated temporary
  workspace used by `release.yml` to generate `vjs-lite-<tag>.cdx.json` without
  workspace feature unification pulling `deno_error/tokio` or V8/DB crates; also
  exposes `--self-test`, run on every CI push/PR solely in
  `engine-isolation` (the duplicate `fmt-and-lint` invocation was
  removed in Tier 1).
- **`eng/build-npm-types.py`**: Python 3 stdlib CLI (`dist-tag`, `stage`,
  `check-registry`, `--self-test`) that generates `@vaeljs/types` from
  `vaeljs-dts`, filters `vael-only.d.ts` entry points without `node:*`, validates
  all `exports` / `typesVersions` / `/// <reference>` targets and file
  allowlists, and performs SHA-256 registry idempotency verification. Also
  exercised via `--self-test` in `ci.yml` (`fmt-and-lint`).

## `ci-targeted.yml`

`Targeted CI` is manual-only (`workflow_dispatch`), read-only at workflow and
job scope, with pinned actions and validated environment inputs. It does not
replace full CI or Security. Select `os` (default `windows-latest`), `suite`
(default `lite`), comma-separated `package` (default `vaeljs-lite-core`, empty
for suite defaults), `test_target`, `test_filter`, `features` (default `default`),
`no_fail_fast` (default true), `run_shared_js` (default false), and
`skip_cache` (default false; 100% cold: mbx `backend: local`,
`compiler-warm: false`, `empty-volume-fallback: "false"`, and the `gn_out`
restore is gated off with `if: ${{ !inputs.skip_cache && inputs.suite == 'v8' }}`,
so a `skip_cache` run restores and saves nothing). Feature
choices map to Cargo flags; not all packages support every feature. `node-compat`
builds both runtimes and runs the strict lock-verified harness, ignoring package;
it rejects target, filter and feature selections. Shared JS uses V8 for `v8` and
`node-compat`, Lite otherwise. A cold V8 build may exceed the 20-minute limit;
node-compat builds V8 without the V8 archive cache. Cache scoping is
deliberate and shared: `cache-key-suffix: targeted-<suite>` makes each targeted
job's primary key distinct (`<os>-<arch>-mbx-v1-target-<toolchain>-<dependency/sha>-targeted-<suite>`),
while `cache-generation: v1` intentionally shares the
generated restore prefix (`<os>-<arch>-mbx-v1-target-<toolchain>-`) across
`ci-targeted.yml`, `nightly-smoke.yml`, and `npm-compat.yml` on the
same OS/arch/toolchain. None of those three workflows has a `push`
trigger — `ci-targeted.yml` and `npm-compat.yml` are
`workflow_dispatch`-only and `nightly-smoke.yml` is `schedule` +
`workflow_dispatch` — and all three set `save-on-pull-request: false`
and `save-on-workflow-dispatch: false` (mbx's save policy also never
saves on `schedule`), so all three are restore-only for the GitHub
cache and none of them saves a `v1` entry on a `dev` push or any other
event. The shared `v1` prefix therefore only lets a run restore a
compatible `v1` entry if one already exists in the GitHub cache (for
example a pre-Tier-1 `ci.yml` entry that has not yet expired);
otherwise it builds cold. The `ci.yml`
GitHub-cache lanes now use lane-specific `v2-<lane>-…` generations
(see the Tier 1 cache policy above), so their generated fallback
prefixes no longer coincide with this `v1` prefix; a targeted job
therefore no longer warm-starts from a `ci.yml` lane entry.
Dispatch runs never save
(`save-on-workflow-dispatch: false`), so they only ever read that shared prefix;
the `gn_out` restore likewise uses the exact
`rusty-v8-${{ runner.os }}-${{ runner.arch }}-${{ steps.v8-version.outputs.version }}`
key `ci.yml` saves on `dev` pushes. Cache availability or a particular runtime
is not guaranteed.
Each OS job sets up mbx (SHA-256-verified mbx 2.2.0 pre-installed by
`./.github/actions/install-mbx`, `version` omitted, `github-token: ""`;
`cache-key-suffix: targeted-<suite>`, `cache-generation: v1`,
`save-on-workflow-dispatch: false`, so dispatches restore-only and never
save) with Linux mold via the composite-exported
`MBX_LINKER=path:${RUNNER_TEMP}/mold/bin/mold` and `"system"` on
macOS/Windows, and routes `eng/ci-targeted-run.sh` through `mbx` via the
allowlisted `INPUT_CARGO_BIN=mbx` env (the script defaults to plain `cargo`
locally and rejects any other value).

```sh
gh workflow run ci-targeted.yml -f os=windows-latest -f suite=lite -f package=vaeljs-lite-core -f test_target=virtual_fs -f features=virtual-fs
gh workflow run ci-targeted.yml -f os=ubuntu-24.04 -f suite=v8 -f package=vaeljs-core -f test_filter=worker
```

Invalid names fail before execution. Unknown workspace packages, incompatible
features or test targets fail in Cargo; correct the inputs and re-run. The helper
supports `bash eng/ci-targeted-run.sh --dry-run` with all `INPUT_*` variables set;
this prints commands without executing them. Each dispatch reruns tests; it
restores mbx cache read-only (or goes fully cold with `skip_cache: true`) and
never saves — mbx, `gn_out`, or otherwise — deploys, or mutates repository
content. `test_filter` values starting with `-` are rejected before execution
(option injection), and for `cargo test` suites the filter is passed after a
`--` terminator. (`ci.yml` deliberately has no `workflow_dispatch` — `skip_cache`
exists only on the dispatch workflows `ci-targeted.yml`, `nightly-smoke.yml`,
and `npm-compat.yml`.)
