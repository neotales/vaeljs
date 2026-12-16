# Releasing `vaeljs`

This repository releases prebuilt multi-target CLI archives (via
[`.github/workflows/release.yml`](.github/workflows/release.yml)) and 18 workspace
crates to crates.io (via [`.github/workflows/publish-crates.yml`](.github/workflows/publish-crates.yml)
and [`eng/publish-crates.sh`](eng/publish-crates.sh)). The
`@vaeljs/types` TypeScript declaration package is staged locally with
[`eng/build-npm-types.py`](eng/build-npm-types.py); its automated npm deployment
is paused while npm setup is finalised.

---

## 1. Version Consistency Rule

All 18 workspace crates share a single version `X` defined in root
[`Cargo.toml`](Cargo.toml) under `[workspace.package].version`:

- Every workspace member manifest (`<crate>/Cargo.toml`) must inherit
  `version.workspace = true`, `publish.workspace = true`, declare
  `readme = "README.md"`, contain zero hardcoded inline version pins for
  workspace siblings, and ship both `README.md` and `LICENSE.md` on disk.
- Every internal path dependency in root `[workspace.dependencies]` must pin the
  exact shared version (`version = "=X"`).
- Standalone [`vaeljs-playground-wasm/Cargo.toml`](vaeljs-playground-wasm/Cargo.toml)
  must pin `vaeljs-lite-core` at `X` (or `=X`).
- External `neotales-*` pins in `[workspace.dependencies]` are independent
  upstream pins and are never modified by version bumps.

Verify or update versions with [`eng/version-consistency.py`](eng/version-consistency.py):

```bash
# Verify manifests, README/LICENSE files, wasm pin, and `cargo metadata`
python3 eng/version-consistency.py --verify

# Bump workspace version + internal pins + vaeljs-playground-wasm (leaves neotales-* untouched)
python3 eng/version-consistency.py --set X.Y.Z
cargo update --workspace
python3 eng/version-consistency.py --verify
```

---

## 2. Canonical 18-Crate Topological Publish Order

All scripts, workflows, and preflight checks share the exact dependency order in
[`eng/package-preflight.py`](eng/package-preflight.py) (respecting normal,
build, and versioned dev-dependencies):

| Order | Crate | Directory | Internal Normal Dependencies | Internal Dev Dependencies |
| :---: | :--- | :--- | :--- | :--- |
| 1 | `vaeljs-module-policy` | `vaeljs-module-policy/` | — | — |
| 2 | `vaeljs-dts` | `vaeljs-dts/` | — | — |
| 3 | `vaeljs-builtins` | `vaeljs-builtins/` | — | — |
| 4 | `vaeljs-std` | `vaeljs-std/` | — | — |
| 5 | `vaeljs-sqlite` | `vaeljs-sqlite/` | — | — |
| 6 | `vaeljs-dbapi` | `vaeljs-dbapi/` | — | — |
| 7 | `vaeljs-messaging-core` | `vaeljs-messaging-core/` | — | — |
| 8 | `vaeljs-manifest` | `vaeljs-manifest/` | `vaeljs-module-policy` | — |
| 9 | `vaeljs-node-core` | `vaeljs-node-core/` | `vaeljs-builtins`, `vaeljs-std` | — |
| 10 | `vaeljs-remote` | `vaeljs-remote/` | `vaeljs-manifest` | — |
| 11 | `vaeljs-lsp` | `vaeljs-lsp/` | `vaeljs-dts`, `vaeljs-manifest`, `vaeljs-module-policy`, `vaeljs-node-core` | — |
| 12 | `vaeljs-npm` | `vaeljs-npm/` | `vaeljs-manifest`, `vaeljs-module-policy`, `vaeljs-remote` | — |
| 13 | `vaeljs-ffi` | `vaeljs-ffi/` | — | — |
| 14 | `vaeljs-lite-core` | `vaeljs-lite-core/` | `vaeljs-builtins`, `vaeljs-ffi` (optional), `vaeljs-manifest`, `vaeljs-module-policy`, `vaeljs-node-core`, `vaeljs-npm`, `vaeljs-remote`, `vaeljs-sqlite` (optional), `vaeljs-std` | `vaeljs-dts` |
| 15 | `vaeljs-lite` | `vaeljs-lite/` | `vaeljs-dts`, `vaeljs-lite-core`, `vaeljs-manifest`, `vaeljs-module-policy` | `vaeljs-lite-core`, `vaeljs-npm` |
| 16 | `vaeljs-napi` | `vaeljs-napi/` | — | — |
| 17 | `vaeljs-core` | `vaeljs-core/` | `vaeljs-builtins`, `vaeljs-dbapi`, `vaeljs-ffi` (optional), `vaeljs-manifest`, `vaeljs-messaging-core`, `vaeljs-module-policy`, `vaeljs-napi` (optional), `vaeljs-node-core`, `vaeljs-npm`, `vaeljs-remote`, `vaeljs-sqlite` (optional), `vaeljs-std` | `vaeljs-dts` |
| 18 | `vaeljs` | `vaeljs/` | `vaeljs-core`, `vaeljs-dbapi`, `vaeljs-dts`, `vaeljs-lsp`, `vaeljs-manifest`, `vaeljs-module-policy`, `vaeljs-napi` (optional) | `vaeljs-core`, `vaeljs-npm` |

Verify topological order and dry-run packaging before any release:

```bash
python3 eng/package-preflight.py --self-test
python3 eng/package-preflight.py
```

---

## 3. First Manual Upload (Bootstrap on crates.io)

crates.io requires a crate to exist on the registry before Trusted Publishing
(OIDC) can be configured on it. Perform the initial upload once from a clean,
tagged checkout:

1. Run preflight checks:
   ```bash
   python3 eng/version-consistency.py --verify
   python3 eng/package-preflight.py --self-test
   ./eng/publish-crates.sh --dry-run
   ```
   *(If building `vaeljs-core` / `vaeljs` locally with the prebuilt V8 archive,
   `publish-crates.sh` and `package-preflight.py` automatically use
   `target/librusty_v8_cache.a` when present unless `RUSTY_V8_ARCHIVE` is already set.)*
2. Export a short-lived crates.io API token into `CARGO_REGISTRY_TOKEN` in your
   shell environment (never pass `--token` on the command line, never print it,
   and never commit it to git).
3. Run the rate-limit-resilient publish script:
   ```bash
   ./eng/publish-crates.sh --wait-rate-limit 60
   ```
   Or publish in smaller manual batches using `--max-crates` (and `--new-crate-burst 0`
   when resuming immediately after an earlier depleted burst):
   ```bash
   # Batch 1: publish the initial 5-crate burst and exit 0
   ./eng/publish-crates.sh --max-crates 5

   # Batch 2: resume immediately, waiting 610s before the next brand-new crate
   ./eng/publish-crates.sh --from vaeljs-messaging-core --new-crate-burst 0 --max-crates 5
   ```
   **Rate-limit & index-lag behavior:**
   - crates.io enforces two distinct rate-limit tiers:
     1. **Brand-new crates** (first-time publish, `HTTP 404` on
        `GET /api/v1/crates/<crate>`): burst of **5** new crates, then **1 new
        crate every 10 minutes (600s)** (~130 minutes total for all 18
        brand-new crates).
     2. **Existing crate versions** (`HTTP 200` on
        `GET /api/v1/crates/<crate>`): burst of **30** versions, then **1
        version every 1 minute (60s)**, so all 18 crates in subsequent
        releases fit within the 30-crate burst and publish without the
        10-minute cooldown.
   - After confirming `<crate>/<version>` is not already published (`HTTP 200`),
     `eng/publish-crates.sh` checks `GET https://crates.io/api/v1/crates/<crate>`:
     - `404` marks the crate as brand-new and enables proactive token-bucket
       pacing once `--new-crate-burst` (default `5`) new crates have been
       published in the current run, sleeping until `--new-crate-cooldown`
       (default `610s` = 10 min + 10s clock-skew buffer; `0` disables proactive
       sleep) has elapsed since crate #1 (after the burst) or the previous new
       crate, and printing the exact UTC resume timestamp.
     - `200` marks the crate as **existing**, so subsequent releases
       **automatically skip** the 10-minute new-crate cooldown and publish
       without multi-minute waits.
     - `--dry-run` never performs proactive 10-minute sleeps.
     - `--max-crates <n>` stops cleanly with exit `0` after publishing `<n>`
       crates in that invocation (default publishes all remaining crates
       continuously).
   - Whenever `cargo publish` hits a reactive HTTP `429` / `Too Many Requests` /
     `rate limit`, `eng/publish-crates.sh` invokes
     `eng/package-preflight.py --parse-rate-limit` to parse RFC 2822 HTTP dates,
     ISO-8601/RFC 3339 timestamps (`...Z`, `+00:00`, fractional seconds), or
     relative durations (`try again in 10 minutes`, `try again in 598 seconds`,
     `Retry-After: 600`) with a `+5s` safety buffer. Unparsed bare `429`
     responses fall back to `--wait-rate-limit` (default `60s`) for existing
     crates and `max(--wait-rate-limit, --new-crate-cooldown)` (default `610s`)
     for brand-new crates, logging the exact UTC resume timestamp before sleeping.
   - Whenever an immediately preceding sibling has not yet propagated into the
     crates.io sparse index, `eng/package-preflight.py --classify` verifies the
     failure is strictly an unpublished workspace sibling at the shared version
     in `crates.io index`, sleeps `--wait-index-lag` (`20s`), and retries.
   - Any other failure (compile error, tarball verification failure, auth error,
     manifest error, external dependency error) aborts immediately with exit `1`.

---

## 4. Configuring Trusted Publishing (OIDC)

Once all 18 crates exist on crates.io, configure Trusted Publishing for **every
one of the 18 crates** under *Settings -> Trusted Publishing -> GitHub*:

- **Repository owner:** `vaelworks`
- **Repository name:** `vaeljs`
- **Workflow filename:** `publish-crates.yml`
- **Environment:** *(leave empty)*

> **Why empty environment matters:** crates.io compares the OIDC `environment`
> claim from GitHub Actions against the crate's Trusted Publishing configuration.
> `.github/workflows/publish-crates.yml` intentionally omits `environment:` on the
> `publish` job so both sides have an empty environment.

After verifying Trusted Publishing across all 18 crates:

1. Switch all 18 crates on crates.io to **Trusted Publishing Only** mode (disables
   long-lived API tokens).
2. Revoke and delete the temporary `CARGO_REGISTRY_TOKEN` used for the initial
   manual bootstrap.

---

## 4a. `@vaeljs/types` Bootstrap & npm Trusted Publisher Setup

**Status: temporarily paused** — the tag-driven npm types publish workflow has
been temporarily removed until npm setup is sorted out, so `v*` tags do not
auto-deploy `@vaeljs/types`. `eng/build-npm-types.py` and
`eng/npm-types/README.md` remain, and `--self-test` still runs in CI. Restore the
workflow (and re-enable it in GitHub Actions) when ready.

npmjs.com requires `@vaeljs/types` to exist before Trusted Publishing
(OIDC) can be configured on the package. Perform the initial bootstrap once from
a clean, tagged checkout, then configure OIDC:

1. Stage and verify the package locally in a clean temporary directory:
   ```bash
   python3 eng/build-npm-types.py --self-test
   tmp_stage=$(mktemp -d)
   python3 eng/build-npm-types.py stage "${tmp_stage}"
   dist_tag=$(python3 eng/build-npm-types.py dist-tag "$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml", "rb"))["workspace"]["package"]["version"])')")
   (cd "${tmp_stage}" && npm publish --access public --tag "${dist_tag}")
   rm -rf "${tmp_stage}"
   ```
   *(Authenticate the one-time bootstrap CLI session interactively via `npm login`;
   never commit npm tokens or write them into workflows.)*
2. On npmjs.com, open `@vaeljs/types` -> *Settings* -> *Trusted Publisher* -> *GitHub Actions* and configure:
   - **Organization / Owner:** `vaelworks`
   - **Repository:** `vaeljs`
   - **Workflow filename:** the restored npm types publish workflow
   - **Environment name:** `production`
3. Require Trusted Publishing / 2FA on `@vaeljs/types` and revoke any
   temporary granular access token used for bootstrap. Subsequent `v*` tags
   publish automatically via OIDC with zero `NPM_TOKEN` once the npm types
   publish workflow is restored.

---

## 5. Subsequent Tag-Driven Releases

1. Set the new version, align `vaeljs-playground-wasm/Cargo.toml`
   `[package].version` (`eng/version-consistency.py --set` updates its
   `vaeljs-lite-core` dependency pin, not its own `[package].version`), and
   refresh the workspace and standalone `Cargo.lock` files:
   ```bash
   python3 eng/version-consistency.py --set X.Y.Z
   # Also update [package].version in vaeljs-playground-wasm/Cargo.toml to X.Y.Z
   cargo update --workspace
   cargo update --workspace --manifest-path vaeljs-playground-wasm/Cargo.toml
   cargo update --workspace --manifest-path examples/embed-v8/Cargo.toml
   cargo update --workspace --manifest-path examples/embed-lite-tokio/Cargo.toml
   ```
2. Update `CHANGELOG.md` with the `## [X.Y.Z]` section.
3. Validate locally (never publish from a dirty working tree):
   ```bash
   python3 eng/version-consistency.py --verify
   python3 eng/package-preflight.py --self-test
   python3 eng/build-npm-types.py --self-test
   ```
4. Commit and merge the release prep PR to `dev`.
5. Create and push an annotated tag matching `v<workspace_version>`:
   ```bash
   git tag -a vX.Y.Z -m "vX.Y.Z"
   git push origin vX.Y.Z
   ```

Pushing `vX.Y.Z` triggers **both**:
- [`.github/workflows/release.yml`](.github/workflows/release.yml) — builds 8-target
  `vjs` and `vjs-lite` release archives, SBOMs, SLSA attestations, and creates
  the immutable GitHub Release.

Release matrix (8 shipped targets; Linux slugs always carry the libc):

| Slug | Rust target | Runner | Formats |
| :--- | :--- | :--- | :--- |
| `linux-amd64-glibc` | `x86_64-unknown-linux-gnu` | `ubuntu-24.04` | `.tar.gz` + `.tar.zst` |
| `linux-arm64-glibc` | `aarch64-unknown-linux-gnu` | `ubuntu-24.04-arm` | `.tar.gz` + `.tar.zst` |
| `linux-amd64-musl` | `x86_64-unknown-linux-musl` | `ubuntu-24.04` (Alpine container) | `.tar.gz` + `.tar.zst` |
| `linux-arm64-musl` | `aarch64-unknown-linux-musl` | `ubuntu-24.04-arm` (Alpine container) | `.tar.gz` + `.tar.zst` |
| `macos-amd64` | `x86_64-apple-darwin` | `macos-15` | `.tar.gz` + `.tar.zst` |
| `macos-arm64` | `aarch64-apple-darwin` | `macos-15` | `.tar.gz` + `.tar.zst` |
| `windows-amd64` | `x86_64-pc-windows-msvc` | `windows-2022` | `.zip` |
| `windows-arm64` | `aarch64-pc-windows-msvc` | `windows-11-arm` | `.zip` |

That is 28 binary archives (4 Linux × 2 formats × 2 bins + 2 macOS × 2 formats
× 2 bins + 2 Windows × 1 format × 2 bins) + 3 SBOMs + tag-matched `install.sh`
and `install.ps1` + `SHA256SUMS.txt` = **34 release assets**; `release.yml`
validates the exact expected filename set (not just a count) and fails closed
on any missing or unexpected file. `SHA256SUMS.txt` carries 33 entries (the
28 archives, 3 SBOMs, and both installers), the installers are included in
the SLSA provenance attestation subjects, and SBOMs are generated by the
separate read-only `generate-sboms` job — only `publish-release` holds
`contents: write` / `id-token: write` / `attestations: write`, solely for
checksum verification, attestation, and publishing.

Musl lanes are **dynamic** (`RUSTFLAGS="-C target-feature=-crt-static"`) so
`dlopen()` / `node:ffi` work on Alpine/musl hosts. They build in a local
builder image (`eng/release/Dockerfile.musl`, `FROM
rust:1.100.0-alpine3.21@sha256:9ebb58cb22e0b1d959d5cb58de06e8e45b67760c80eaccaf8b7bbc4dfc6c1be9`)
via `docker run --user <runner uid>:<gid>` on the native-arch Ubuntu runner:
all APK dependencies and musl stdlib targets are installed as root at image
build time, so no container ever runs `apk add` as non-root and no live
rustup bootstrap script is executed. Smoke tests extract the archives on the
host and run the binaries read-only-mounted in a clean-room runtime image
(`eng/release/Dockerfile.musl-smoke`, `FROM
alpine:3.21@sha256:bc21487101ae47172509130ee1092cc273a831968d64b617776d1f69c81e42ab`
plus only the `ldd`-proven `libgcc`/`libstdc++` runtime libraries), including
the shared `node_ffi_parity` dlopen tests. rusty_v8 158.1.0 prebuilt archives
exist for both musl targets. v8 158.1.0's `build.rs` requests
`librusty_v8_release_<target>.a.gz` (Windows:
`rusty_v8_release_<target>.lib.gz`; no `_ptrcomp`/`_sandbox` suffix — those
features are off in this workspace) and `src_binding_release_<target>.rs`.
`RUSTY_V8_ARCHIVE_SHA256` is the SHA-256 of the **compressed** `.gz` bytes,
verified before decompression. Every build lane pre-downloads the exact
official `.gz` and binding from `denoland/rusty_v8` `v158.1.0`, verifies both
digests below against the matrix pins in `release.yml`, and exports
`RUSTY_V8_ARCHIVE=<pinned dir>` + `RUSTY_V8_ARCHIVE_SHA256` +
`RUSTY_V8_SRC_BINDING_PATH` (the binding has no `build.rs` pin knob, so it is
pinned workflow-side and handed to `build.rs` as a local file). `build.rs`
then copies the verified local archive and re-verifies the `.gz` pin itself;
nothing rests on the trust-on-first-use `.sum` record. Digests are the
official GitHub Release asset digests for `denoland/rusty_v8` `v158.1.0`
(spot-verified locally: the `x86_64-unknown-linux-gnu` `.gz` digest matches,
and its gunzipped `.a` is byte-identical to the workspace's cached
`librusty_v8_cache.a`):

| Rust target | `.gz` archive SHA-256 |
| :--- | :--- |
| `x86_64-unknown-linux-gnu` | `c5182b69b5530da17d086a99deb595509af439cc26cc3612713087ebd75b7894` |
| `aarch64-unknown-linux-gnu` | `cba08428385cbcd7f62e0ebd47646a65656372d6e762356f7212cb0d5dfafbe7` |
| `x86_64-unknown-linux-musl` | `80d8a1159d7e95d917fc43207cf15e1887f1d383e53310092d95bd7c7b3d04c2` |
| `aarch64-unknown-linux-musl` | `7ce87b62fb255d922c232852517847ee990b8f7d232299f54b45c854306e4edf` |
| `x86_64-apple-darwin` | `7df8397d1e516232b0d773368c346f9d1e242bc6819a1304391d3e565708e603` |
| `aarch64-apple-darwin` | `f122dc10a7007ed2f7473c3f99abef18d728f78b12bbc110ebf3254bd5d21985` |
| `x86_64-pc-windows-msvc` | `6eda664328789d105601de0388a136ab603c291a1ae2b77e6be99faae0b71745` |
| `aarch64-pc-windows-msvc` | `3a16e7a71e5dc109ed8717370cb75b5d4867664892fae5ed04dfd09da76c98eb` |

`src_binding_release_<target>.rs` SHA-256 by OS group: Linux
(glibc and musl, both arches)
`b983a214c4ae807bb3cf733ac77f252c2c21f00ec32fd145036dc429db21021f`; macOS
(both arches) `9dc8fb82f9bc3b815396f4a0a59755aa3600192df0602167de801cad2c007506`;
Windows MSVC (both arches)
`ec958ad68647b06165accd18020b589042d79deebd35a729d5f3410ef6b2d320`. When the
`v8` crate version bumps, re-derive both tables from the new rusty_v8
release's asset digests and update the `v8_*` matrix fields — a lane whose
pinned digest no longer matches fails before compiling.

Omitted lanes: 32-bit `amd32` (`i686-*`) and `arm32` (`armv7-*`) are **not**
shipped. Reason: no maintained 32-bit runner/test coverage in this workflow;
per `binary-releases.md` Package and verify #1 the omission is recorded here
rather than listed or appearing to pass. 32-bit users must build from source.
- [`.github/workflows/publish-crates.yml`](.github/workflows/publish-crates.yml) —
  runs preflight checks, verifies `github.ref_name == "vX.Y.Z"`, exchanges an
  OIDC token via `rust-lang/crates-io-auth-action`, and publishes all 18 crates
  in topological order. Because all 18 crates already exist after initial
  bootstrap, `eng/publish-crates.sh` automatically skips the 10-minute
  brand-new crate cooldown on subsequent tag-driven releases.

Automated `@vaeljs/types` npm deployment is paused (its workflow has been
temporarily removed), so `v*` tags do not publish npm types until it is restored.

Triggering `publish-crates.yml` via `workflow_dispatch` runs only the read-only
`check` job and **never publishes**.

---

## 5a. Update `latest.txt` after assets are live

`install.sh` and `install.ps1` do not call the GitHub Releases API. When no
version is passed, they read a one-line tag from:

1. `https://raw.githubusercontent.com/vaelworks/vaeljs/dev/latest.txt`
2. `https://vaeljs.com/latest.txt` if that fetch fails

Installers honour the shared XDG user bin location (no per-app `~/.vael/bin`):
`VAEL_INSTALL_DIR`/`--install-dir` (binary directly into that directory) >
`XDG_BIN_HOME` (Linux, macOS, Windows) > platform default (`~/.local/bin`, or
`%LOCALAPPDATA%\Programs\bin` on Windows). Supporting files (`types/`,
`LICENSE.md`, and `THIRD_PARTY_NOTICES.md` when the release archive includes
it) go under `${XDG_DATA_HOME:-<platform data default>}/vaeljs`. Older tags
omit `THIRD_PARTY_NOTICES.md`; the installers skip it instead of failing.
Linux installers auto-detect glibc vs musl (`ldd` / `/lib/ld-musl-*.so.1`);
`--libc`/`VAEL_LIBC` (PS: `-Libc`) overrides. Pinning a tag
`<= v0.0.0-alpha.18` on glibc falls back to the legacy glibc-only
`linux-<arch>` slug only when the suffixed archive is absent from a valid
`SHA256SUMS.txt`; musl hosts never use the legacy slug (musl requires
`v0.0.0-alpha.19` or later). Both installers ship as tag-matched release
assets alongside the archives and are covered by `SHA256SUMS.txt` and the
SLSA provenance attestation.

Both files must be the same bytes: `vX.Y.Z\n` (the annotated tag, including the
leading `v`). Update them only after `release.yml` has published the GitHub
Release and these assets answer over HTTPS:

- `SHA256SUMS.txt`
- `vjs-<tag>-<target>.tar.gz` / `.zip` and `vjs-lite-<tag>-<target>.tar.gz` / `.zip`

Order:

1. Confirm the release page lists the 28 archives, 3 SBOMs, `install.sh`,
   `install.ps1`, and `SHA256SUMS.txt` (34 assets).
2. Write that tag to `latest.txt` in this repository and commit it on `dev`.
   This is a follow-up commit, not part of the release tag — the tag is cut
   before the assets exist.
3. Write the same bytes to `vaeljs-site/public/latest.txt` and deploy the site.
4. Keep `install.sh` and `install.ps1` byte-identical between this repository
   root and `vaeljs-site/public/`. They do not change on every release.

A checkout of this repository can still install before those URLs are updated:
when `install.sh` is executed as a file (not via `curl | bash`) and both remote
pointers fail, it reads `latest.txt` beside the script. Piped installs never
use that fallback.

Failure mode: if `latest.txt` moves before the assets exist, the one-liner
resolves a tag whose download fails and exits non-zero without extracting.
If it is left on an older tag, new installs keep getting the previous release
until both pointers move.

---

## 6. Idempotent Partial-Run Recovery

`eng/publish-crates.sh` is safe to re-run at any point:

- Before publishing each crate, it queries
  `https://crates.io/api/v1/crates/<crate>/<version>`; HTTP `200` skips the crate.
- If a race or retry hits `"already uploaded"`, it treats that crate as done and
  continues to the next crate.
- To resume manually from a specific crate in the 18-crate list (add
  `--new-crate-burst 0` if continuing immediately after a prior brand-new crate
  burst was exhausted, or `--max-crates <n>` to cap the batch):
  ```bash
  ./eng/publish-crates.sh --from <crate> --wait-rate-limit 60
  ```
- In GitHub Actions, simply re-run the failed `publish-crates.yml` workflow job;
  already-published crates are skipped in order.

---

## 7. What Is Not Allowed

- **Never publish from a dirty or untagged working tree.** Production releases
  must run from an annotated `v*` tag whose version matches `Cargo.toml`.
- **Never commit secrets, tokens, hostnames, or credentials** into workflows,
  scripts, or logs, and never pass `--token` on the CLI (`CARGO_REGISTRY_TOKEN`
  is read from the environment only).
- **Never add an `environment:` key** to `publish-crates.yml`'s `publish` job
  unless all 18 crates on crates.io are updated to require that exact environment.
- **Never grant `contents: write`** to `publish-crates.yml` (`publish` requires
  only `id-token: write` and `contents: read`).
- **When the npm types publish workflow is restored, keep its `publish` job locked
  to `environment: production` with `id-token: write` and `contents: read` only**
  (zero `contents: write`, zero `NPM_TOKEN`, and cold build isolation without
  `Swatinem/rust-cache` or `actions/cache`).
- **Never use unpinned `@vN` GitHub Actions tags** or unpinned Rust toolchains.

---

## 8. Failure Modes & Recovery

| Failure Mode | Symptom / Output | Recovery |
| :--- | :--- | :--- |
| Version drift | `version-consistency.py --verify` fails on `Cargo.toml`, wasm pin, or metadata | Run `python3 eng/version-consistency.py --set X.Y.Z && cargo update --workspace` and verify again |
| Missing crate docs | `missing required crate file` for `README.md` or `LICENSE.md` | Restore the missing `README.md` or `LICENSE.md` in the crate directory |
| Tag / version mismatch | `version` job fails with `tag 'v...' != expected 'v...'` | Delete/retag `vX.Y.Z` on the commit whose `Cargo.toml` version is `X.Y.Z` |
| HTTP 429 / new-crate cooldown | `new-crate cooldown; sleeping <N>s until <UTC>` or `rate limited; sleeping <N>s until <UTC> before retry` (`>=60s` existing, `>=610s` brand-new bare 429) | Wait for automatic retry/cooldown; if `--max-attempts` exhausts or batch stopped via `--max-crates`, re-run workflow or `./eng/publish-crates.sh --from <crate> --new-crate-burst 0` |
| Sibling index lag | `unpublished workspace sibling(s) pending crates.io index` | `publish-crates.sh` sleeps `20s` and retries; re-run if `--max-attempts` exhausts |
| OIDC auth failure | `crates-io-auth-action` or `cargo publish` returns 401/403 | Verify Trusted Publisher (`vaelworks/vaeljs`, `publish-crates.yml`, empty environment) on the failing crate |
| Non-retryable `cargo publish` failure | Compile error, tarball verification error, or external dep error | Aborts immediately with exit `1`; fix the crate on `dev` and cut a new patch release |
| npm OIDC / Trusted Publisher failure (once re-enabled) | `npm publish --provenance` fails with 401/403/404 | Verify package bootstrap and Trusted Publisher (`vaelworks/vaeljs`, the npm types publish workflow, `environment: production`) on npmjs.com |
| npm tarball content drift | `eng/build-npm-types.py check-registry` exits `1` with SHA-256 diff | Never republish over an existing version; cut a new patch or prerelease tag |
| `latest.txt` ahead of assets | `install.sh` / `install.ps1` resolve a tag whose `SHA256SUMS.txt` or archive 404s and exit non-zero before extract | Point both `latest.txt` files back at the last tag whose assets are downloadable, or wait until `release.yml` finishes and then move the pointers |
| `latest.txt` left behind | One-liner installs the previous tag | After assets are live, write the new tag to `latest.txt` and `vaeljs-site/public/latest.txt` |
| rusty_v8 pin mismatch | `Download and verify pinned rusty_v8...` step fails with `SHA-256 mismatch`, or `build.rs` panics on `RUSTY_V8_ARCHIVE_SHA256` | The upstream archive/binding changed or the matrix pin is stale; re-derive the §5 digests from the `denoland/rusty_v8` release assets, update the `v8_*` matrix fields, and re-run |
| Draft asset mismatch | `draft release assets ... do not match the expected 34 names; refusing to promote` | The draft is still unpublished: inspect `gh release view <tag> --json assets`, fix/delete the draft manually, and re-run; nothing was promoted |
