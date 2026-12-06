# GitHub Actions Workflows

All GitHub Actions referenced in `ci.yml`, `release.yml`, `publish-crates.yml`, `security.yml`, and `nightly-smoke.yml`
are pinned by immutable 40-character commit SHAs to Node 24 releases
(`actions/checkout` v7.0.1, `actions/upload-artifact` v7.0.2,
`actions/download-artifact` v8.0.2, `Swatinem/rust-cache` v2.9.3,
`taiki-e/install-action` v2.90.11, `anchore/sbom-action` v0.24.4,
`actions/attest-build-provenance` v4.2.2, `actions/attest-sbom` v4.1.0,
`github/codeql-action` v4.39.5, and `rust-lang/crates-io-auth-action` v1.0.6).

## `ci.yml`

Runs on pushes to `dev` and `main`, and on pull requests targeting `dev` or `main`.
Stale pull-request runs are cancelled automatically; `dev` and `main` push runs
are never cancelled.

Jobs:
- **fmt-and-lint**: Verifies `eng/size/toolchain` matches `RUST_TOOLCHAIN` (`1.100.0`),
  checks `rustfmt` (workspace plus standalone `vaeljs-playground-wasm`), runs
  `clippy -D warnings` across the default workspace,
  standalone `vaeljs-core`, `vaeljs --no-default-features`,
  `vaeljs-builtins --all-features`, `vaeljs-module-policy --all-features`,
  `vaeljs-std --all-features`, `vaeljs-remote --no-default-features`,
  `vaeljs-npm --all-features`, `vaeljs-lsp`, and `vaeljs-lite-core`/`vaeljs-lite` feature
  combinations; checks `RUSTDOCFLAGS="-D warnings" cargo doc --locked --no-deps`
  across the engine-neutral/Lite crates (`vaeljs-node-core`, `vaeljs-dbapi`,
  `vaeljs-npm`, `vaeljs-dts`, `vaeljs-lsp`, `vaeljs-manifest`,
  `vaeljs-module-policy`, `vaeljs-remote`, `vaeljs-lite-core`, `vaeljs-lite`)
  plus `vaeljs-std --all-features`, `vaeljs-remote --no-default-features`,
  `vaeljs-module-policy --all-features`, and `vaeljs-messaging-core --all-features`;
  verifies workspace crate version consistency, `README.md`/`LICENSE.md` presence,
  and topological publish ordering via `python3 eng/version-consistency.py --verify`
  and `python3 eng/package-preflight.py --self-test`;
  and runs `shellcheck` on `eng/size/*.sh`, `eng/publish-crates.sh`, and `eng/prune-stale-v8-cache.sh`.
- **test-v8**: Runs `cargo test --locked` across the default V8 and shared workspace
  crates, runs `cargo test --locked -p vaeljs-core -p vaeljs --no-default-features`,
  runs `cargo run --locked -p vaeljs --bin vjs -- test` over
  `tests/js/shared/*.test.js` and `tests/js/shared/*.test.ts`, and runs
  `cargo run --locked -p vaeljs --bin vjs -- test examples/webapp/app.test.ts`.
- **test-lite**: Runs `cargo test --locked` for `vaeljs-builtins` (`--all-features`
  and `--no-default-features`), `vaeljs-std` (`--all-features`,
  `--no-default-features`, and solo-feature checks),
  `vaeljs-remote --no-default-features`, `vaeljs-npm --all-features`,
  `vaeljs-module-policy` (`--no-default-features` and `--all-features`),
  `vaeljs-node-core`, `vaeljs-dbapi`,
  and `vaeljs-lite-core`/`vaeljs-lite` across default and `--no-default-features`
  configurations, `vaeljs-lite-core --features virtual-fs --test virtual_fs`,
  standalone `vaeljs-playground-wasm` host tests and `wasm32-unknown-unknown`
  `clippy -D warnings`, plus `cargo run --locked -p vaeljs-lite --bin vjs-lite -- test` over
  `tests/js/shared/*.test.js` and `tests/js/shared/*.test.ts`.
- **engine-isolation**: Verifies via `cargo tree --locked` that:
  1. Default workspace and `vaeljs` graphs exclude `rquickjs` (`rquickjs`, `rquickjs-core`, `rquickjs-sys`).
  2. `vaeljs-lite` excludes `deno_core`, `deno_v8`, `v8`, `tokio`, `hyper`, `tar`, `vaeljs-messaging-core`, and `vaeljs-lsp`.
  3. `vaeljs-dts` has zero normal dependencies.
  4. `vaeljs-module-policy --no-default-features` has zero normal dependencies.
  5. `vaeljs-builtins`, `vaeljs-lsp`, `vaeljs-node-core`, and `vaeljs-std --all-features` normal graphs exclude JS engines, `tokio`, and `hyper` (`vaeljs-dbapi` and `vaeljs-messaging-core` exclude JS engines), and `vaeljs-std --no-default-features --features crypto,os,template` excludes `neotales-ssh`.
  6. `vaeljs-remote --no-default-features` and `vaeljs-npm` normal graphs exclude `ureq` and JS engines.
  7. `vaeljs-lite-core --no-default-features` normal graph excludes `deno_ast`, `deno_core`, `deno_v8`, `v8`, `vaeljs-builtins`, `vaeljs-dts`, `vaeljs-manifest`, `vaeljs-node-core`, `vaeljs-npm`, `vaeljs-remote`, and `vaeljs-std`.
- **size-gate**: Populates Cargo metadata (`cargo fetch --locked`) and runs
  `bash eng/size/check.sh`.
- **fuzz-smoke (`ubuntu-24.04`)**: Runs all 9 deterministic parser fuzz and
  property test harnesses (`vaeljs-manifest --test fuzz_jsonc`,
  `vaeljs-npm --test fuzz_semver_exports --test fuzz_npmrc`,
  `vaeljs-remote --test fuzz_jsr_url`,
  `vaeljs-dbapi --test fuzz_sql_rewriter`,
  `vaeljs-std --all-features --test fuzz_archives --test fuzz_http_router_cookies --test fuzz_templates --test fuzz_crypto_envelopes`) plus `cargo test --locked -p vaeljs-lsp`.
- **test-cross-os (`macos-15` `aarch64-apple-darwin` & `windows-latest` `x86_64-pc-windows-msvc`, `fail-fast: false`, `shell: bash`)**:
  Runs full `cargo test --locked` across all shared/engine-neutral crates
  (`vaeljs-builtins --all-features`, `vaeljs-std --all-features`,
  `vaeljs-module-policy --all-features`, `vaeljs-npm --all-features`,
  `vaeljs-messaging-core --all-features`, `vaeljs-node-core`, `vaeljs-dbapi`,
  `vaeljs-manifest`, `vaeljs-remote`, `vaeljs-dts`, `vaeljs-lsp`), tests
  `vaeljs-lite-core` + `vaeljs-lite` and `vaeljs-core` + `vaeljs`, and runs
  `tests/js/shared/*.test.{js,ts}` plus `tests/node_compat/wpt_url.test.js` on
  both `vjs-lite` and `vjs`.

### Documented failure modes (`ci.yml`)
- **Toolchain drift**: `eng/size/toolchain` was updated without updating
  `RUST_TOOLCHAIN` in `ci.yml` / `release.yml` (or vice versa). Update all three
  together in one deliberate commit.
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
  `Swatinem/rust-cache` prunes `gn_out` (non-crate build directory) while
  keeping `v8` build/fingerprint state, causing Cargo to skip `v8`'s `build.rs`
  on cache restore. The V8-compiling jobs (`fmt-and-lint`, `test-v8`,
  `test-cross-os`) run `bash eng/prune-stale-v8-cache.sh` immediately after
  `Swatinem/rust-cache` to invalidate stale `v8` build/fingerprint directories
  whenever `gn_out/obj/{librusty_v8.a,rusty_v8.lib}` is missing or empty.

## `release.yml`

Tag-only (`v*`) 6-target release build, packaging, smoke verification,
security gating, SBOM/provenance generation, and immutable GitHub Release
publishing workflow. Workflow-level permissions are strictly `contents: read` so
`verify-tag`, `security-gates`, and all 6 `build` matrix jobs remain read-only;
`contents: write`, `id-token: write`, and `attestations: write` are granted
exclusively to `publish-release` to generate SBOMs/attestations and create the
GitHub Release via `GITHUB_TOKEN` (zero external secrets; no crates.io
publishing).

Jobs:
- **verify-tag (`ubuntu-24.04`)**:
  - Checks out full tag history (`fetch-depth: 0`) and rejects lightweight tags
    (`git cat-file -t refs/tags/<tag>` must equal `tag`).
  - Verifies `eng/size/toolchain` matches `RUST_TOOLCHAIN` (`1.100.0`).
  - Verifies via `cargo metadata --no-deps --locked --format-version 1`, `jq`, and
    `python3 eng/version-consistency.py --verify` that all 15 workspace packages
    have `.version == "${GITHUB_REF_NAME#v}"`, consistent internal pins, and none
    have `.publish == []` (`publish = false`).
  - Generates canonical V8 and Lite TypeScript declaration trees once via
    `cargo run --locked -p vaeljs-lite --bin vjs-lite -- types --profile v8 --out-dir dist-types/v8`
    and `--profile lite --out-dir dist-types/lite`, uploading `release-types`.
- **security-gates (`needs: verify-tag`, `ubuntu-24.04`)**:
  - Runs `cargo audit --deny warnings --deny yanked`, `cargo deny` across both
    the V8 workspace and standalone `vaeljs-lite` (`-A unmatched-skip`), and full
    git-history `gitleaks` scanning using `.gitleaks.toml`.
- **build (`needs: verify-tag`, `fail-fast: false`, 6 targets)**:
  - `linux-amd64` (`x86_64-unknown-linux-gnu` on `ubuntu-24.04`, `.tar.gz` + `.tar.zst`, native)
  - `linux-arm64` (`aarch64-unknown-linux-gnu` on `ubuntu-24.04-arm`, `.tar.gz` + `.tar.zst`, native)
  - `macos-arm64` (`aarch64-apple-darwin` on `macos-15`, `.tar.gz` + `.tar.zst`, native)
  - `macos-amd64` (`x86_64-apple-darwin` on `macos-15`, `.tar.gz` + `.tar.zst`, cross)
  - `windows-amd64` (`x86_64-pc-windows-msvc` on `windows-2022`, `.zip`, native)
  - `windows-arm64` (`aarch64-pc-windows-msvc` on `windows-11-arm`, `.zip`, native)
  - Builds `cargo build --release --locked --target <target> -p vaeljs -p vaeljs-lite`
    and emits a `::error` check-run annotation summarizing the tail of the build
    log on failure.
  - Downloads `release-types` and stages archives per target:
    - `vjs-<tag>-<slug>.{tar.gz,tar.zst,zip}`: `vjs` (or `vjs.exe`), `LICENSE.md`, and `types/` (V8 `.d.ts` tree).
    - `vjs-lite-<tag>-<slug>.{tar.gz,tar.zst,zip}`: `vjs-lite` (or `vjs-lite.exe`), `LICENSE.md`, and `types/` (Lite `.d.ts` tree).
  - Extracts each archive into a clean temporary directory (and verifies `.tar.zst`
    extraction matches `.tar.gz` binaries byte-for-byte) and runs smoke checks:
    - Native targets (`linux-amd64`, `linux-arm64`, `macos-arm64`, `windows-amd64`, `windows-arm64`):
      verifies `LICENSE.md` and `types/index.d.ts`, `--version`, `--help` (exit 0),
      `types --help` (exit 0), `--unknown-flag` (exit 2), and runs all shared JS/TS
      tests (`tests/js/shared/*.test.js` and `tests/js/shared/*.test.ts`) with both
      extracted binaries (`macos-arm64` also asserts `lipo -archs` equals `arm64`
      and `file` reports `Mach-O 64-bit executable arm64`).
    - `macos-amd64`: **strictly fail-closed** — verifies `lipo -archs` equals
      `x86_64`, `file` reports `Mach-O 64-bit executable x86_64`, `otool -L`
      contains no `/opt/homebrew` or `/usr/local` dylibs, checks `LICENSE.md`
      and `types/index.d.ts`, requires `arch -x86_64 /usr/bin/true` (Rosetta 2 or
      Intel runner) to succeed, and runs the full native smoke suite under
      `arch -x86_64` (failing the build if `x86_64` execution is unavailable or fails).
  - Uploads `release-archives-<slug>`.
- **publish-release (`needs: [build, security-gates]`, `ubuntu-24.04`, `permissions: contents: write, id-token: write, attestations: write`)**:
  - Generates an SPDX JSON SBOM (`anchore/sbom-action`) and CycloneDX JSON SBOMs:
    - `vjs-<tag>.cdx.json`: generated from `vaeljs` in the full workspace
      (`cargo metadata --locked --no-deps` followed by `cargo cyclonedx --format json --describe crate --all`)
      and verified with `jq -e` to be non-empty CycloneDX with zero `sqlx` or
      `rquickjs` components.
    - `vjs-lite-<tag>.cdx.json`: generated in an isolated temporary workspace
      excluding V8/Tokio/DB/LSP/Messaging crates (`vaeljs`, `vaeljs-core`,
      `vaeljs-dbapi`, `vaeljs-lsp`, and `vaeljs-messaging-core`; `vaeljs-dbapi`
      is staged under `workspace.exclude` with materialized manifest fields so
      `vaeljs-lite-core`'s off-by-default optional `vael-db` path dependency
      resolves without activating or adding it to `workspace.members`)
      with the exact pinned `Cargo.lock` so workspace
      feature unification cannot attach `deno_core`'s `deno_error/tokio`
      feature to `vaeljs-lite`; verified against `Cargo.lock` and via `jq -e`
      to have zero `tokio`, `tokio-macros`, `v8`, `deno_v8`, `deno_core`,
      `sqlx`, `neotales-dbapi`, or `neotales-migration` components.
  - Downloads all 20 archives (8 `.tar.gz` + 8 `.tar.zst` + 4 `.zip`) into
    `dist/`, moves the 3 SBOMs into `dist/`, generates sorted `SHA256SUMS.txt`
    via `sha256sum`, verifies `sha256sum -c SHA256SUMS.txt`, attests SLSA build
    provenance (`actions/attest-build-provenance`) and the SPDX SBOM
    (`actions/attest-sbom`), and uploads `release-bundle-<tag>` (`retention-days: 30`).
  - Extracts the `## [<tag_version>]` section from `CHANGELOG.md` (with a
    concise fallback referencing `CHANGELOG.md` and `SHA256SUMS.txt`), marks
    tags containing `-` with `--prerelease`, fails closed if any release already
    exists for `<tag>`, runs `gh release create --verify-tag` using
    `GITHUB_TOKEN` with all 24 assets (20 archives + 3 SBOMs + `SHA256SUMS.txt`)
    attached, and verifies `isDraft == false` and the attached asset count
    equals `24`.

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
- **SBOM hygiene or lockfile drift**: `publish-release` fails closed if the
  isolated `vjs-lite` workspace diverges from `Cargo.lock`, if `deno_error`
  pulls `tokio`/`tokio-macros`, or if either `.cdx.json` SBOM contains forbidden
  components (`sqlx`/`rquickjs` in `vjs`; `tokio`/`tokio-macros`/`v8`/`deno_v8`/
  `deno_core`/`sqlx`/`neotales-dbapi`/`neotales-migration` in `vjs-lite`).
  Inspect `Cargo.toml` workspace member exclusions in `release.yml` and
  `cargo tree -p vaeljs-lite`.
- **OS code signing & crates.io (`system-admin` boundary)**: This workflow does
  not perform OS binary code signing or publish crates (`publish-crates.yml`
  handles crates.io publishing independently via Trusted Publishing OIDC).
  Coordinate with `system-admin` outside this workflow for OS signing.

## `publish-crates.yml`

Tag-driven (`v*`) crates.io Trusted Publishing (OIDC) workflow for all 15
workspace crates in canonical topological order. Workflow-level permissions are
strictly `contents: read`; `workflow_dispatch` runs only the read-only `check`
job (dry-run preflight) and never publishes.

Jobs:
- **check (`ubuntu-24.04`)**:
  - Verifies `eng/size/toolchain` matches `RUST_TOOLCHAIN` (`1.100.0`).
  - Runs `cargo fmt --all -- --check`, `python3 eng/version-consistency.py --verify`,
    `python3 eng/package-preflight.py --self-test`, and `python3 eng/package-preflight.py`
    (dry-run preflight classifier across all 15 crates).
- **version (`if: startsWith(github.ref, 'refs/tags/v')`, `ubuntu-24.04`)**:
  - Verifies `python3 eng/version-consistency.py --verify` and checks that
    `GITHUB_REF_NAME == "v<workspace_version>"`.
- **publish (`if: startsWith(github.ref, 'refs/tags/v')`, `needs: [check, version]`, `timeout-minutes: 60`, `permissions: id-token: write, contents: read`)**:
  - Intentionally omits any `environment:` key because crates.io Trusted
    Publishing compares the OIDC `environment` claim and requires an empty
    environment to match crates configured without an environment.
  - Exchanges an OIDC token via `rust-lang/crates-io-auth-action` (`v1.0.6` SHA)
    and executes `bash eng/publish-crates.sh --wait-rate-limit 60` with
    `CARGO_REGISTRY_TOKEN` passed via environment variable.
  - Idempotent across already-published versions (`HTTP 200` / `"already uploaded"`),
    sleeps `>= 60s` (or `"Please try again after ..."` + 5s) on HTTP `429` rate
    limits, and sleeps `20s` on verified workspace-sibling index lag.

### Documented failure modes (`publish-crates.yml`)
- **Tag / workspace version mismatch**: `GITHUB_REF_NAME` differs from
  `v<workspace.package.version>`, or internal pins in `Cargo.toml` /
  `vaeljs-playground-wasm/Cargo.toml` drifted. Fix with
  `python3 eng/version-consistency.py --set X.Y.Z` before tagging.
- **crates.io OIDC authentication failure**: Any crate lacks a matching Trusted
  Publisher (`owner: neotales`, `repository: vaeljs`, `workflow: publish-crates.yml`,
  empty environment), or has not yet been manually published for its initial
  release. See [RELEASE.md](../../RELEASE.md).
- **HTTP 429 rate limit or index lag**: `eng/publish-crates.sh` automatically
  waits (`>= 60s` for rate limits, `20s` for sibling index lag) up to
  `--max-attempts 40`. If exhausted, re-run the workflow or resume manually with
  `eng/publish-crates.sh --from <crate>`.
- **Non-retryable `cargo publish` error**: Compile errors, tarball verification
  failures, missing external dependencies, or manifest errors fail immediately
  with exit `1`. Fix the underlying crate issue and cut a new patch tag.
- **Stale `v8` partial cache (`could not find native static library 'rusty_v8'`)**:
  Both `check` and `publish` run `bash eng/prune-stale-v8-cache.sh` immediately
  after `Swatinem/rust-cache` so missing `gn_out` static archives force `v8`'s
  `build.rs` to re-run instead of failing to link `rusty_v8`.

## `security.yml`

Runs on pushes/PRs to `dev` and `main`, on a daily `06:00 UTC` schedule, and on
`workflow_dispatch`:
- **cargo-audit**: `cargo audit --deny warnings --deny yanked` against both
  `Cargo.lock` and `vaeljs-playground-wasm/Cargo.lock`.
- **cargo-deny**: Checks advisories, bans, licenses, and sources against
  `deny.toml` (requires `cargo-deny >= 0.19`) for the V8 workspace,
  standalone `vaeljs-lite` (with `-A unmatched-skip -A unnecessary-skip`), and
  standalone `vaeljs-playground-wasm` (with `-A advisory-not-detected -A unmatched-skip -A unnecessary-skip`).
- **gitleaks**: Scans PR commit ranges or full repository history using
  `.gitleaks.toml`.
- **codeql**: Runs CodeQL (`security-extended,security-and-quality`) for `rust`
  and `javascript-typescript`.

## `nightly-smoke.yml`

Runs on a daily `06:00 UTC` schedule (`0 6 * * *`) and `workflow_dispatch`, with
read-only permissions (`contents: read`). Builds `vjs` and `vjs-lite` with pinned
Rust `1.100.0` and executes live read-only network smoke tests in ephemeral
temporary directories (`XDG_CACHE_HOME` isolated per run, cleaned up on exit;
never modifies or commits to the repository):
1. `registry.npmjs.org`: `vael:fetch` (`fetchSync`) metadata check plus live
   `npm:` ESM package resolution (`npm:escape-string-regexp@5.0.0`).
2. `jsr.io`: live `jsr:` module resolution (`jsr:@std/bytes@1.0.4/equals`).
3. `raw.githubusercontent.com`: `--allow-remote` HTTPS module resolution.

### Documented failure modes (`nightly-smoke.yml`)
- **Upstream registry or CDN outage / rate limit**: Transient failures from
  `registry.npmjs.org`, `jsr.io`, or `raw.githubusercontent.com` fail the
  nightly run without blocking PR/push CI. Re-run via `workflow_dispatch` once
  upstream recovers.
- **TLS / CAS / specifier regression**: If `vjs` or `vjs-lite` fails to resolve
  the pinned `npm:`, `jsr:`, or `https:` targets under `--allow-remote`, inspect
  `vaeljs-remote` / `vaeljs-npm` HTTP client and cache handling.
