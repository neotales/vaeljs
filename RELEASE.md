# Releasing `vaeljs`

This repository releases both prebuilt multi-target CLI archives (via
[`.github/workflows/release.yml`](.github/workflows/release.yml)) and 15 workspace
crates to crates.io (via [`.github/workflows/publish-crates.yml`](.github/workflows/publish-crates.yml)
and [`eng/publish-crates.sh`](eng/publish-crates.sh)).

---

## 1. Version Consistency Rule

All 15 workspace crates share a single version `X` defined in root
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

## 2. Canonical 15-Crate Topological Publish Order

All scripts, workflows, and preflight checks share the exact dependency order in
[`eng/package-preflight.py`](eng/package-preflight.py) (respecting normal,
build, and versioned dev-dependencies):

| Order | Crate | Directory | Internal Normal Dependencies | Internal Dev Dependencies |
| :---: | :--- | :--- | :--- | :--- |
| 1 | `vaeljs-module-policy` | `vaeljs-module-policy/` | — | — |
| 2 | `vaeljs-dts` | `vaeljs-dts/` | — | — |
| 3 | `vaeljs-builtins` | `vaeljs-builtins/` | — | — |
| 4 | `vaeljs-std` | `vaeljs-std/` | — | — |
| 5 | `vaeljs-dbapi` | `vaeljs-dbapi/` | — | — |
| 6 | `vaeljs-messaging-core` | `vaeljs-messaging-core/` | — | — |
| 7 | `vaeljs-manifest` | `vaeljs-manifest/` | `vaeljs-module-policy` | — |
| 8 | `vaeljs-node-core` | `vaeljs-node-core/` | `vaeljs-std` | — |
| 9 | `vaeljs-remote` | `vaeljs-remote/` | `vaeljs-manifest` | — |
| 10 | `vaeljs-lsp` | `vaeljs-lsp/` | `vaeljs-dts`, `vaeljs-manifest`, `vaeljs-module-policy`, `vaeljs-node-core` | — |
| 11 | `vaeljs-npm` | `vaeljs-npm/` | `vaeljs-manifest`, `vaeljs-module-policy`, `vaeljs-remote` | — |
| 12 | `vaeljs-lite-core` | `vaeljs-lite-core/` | `vaeljs-builtins`, `vaeljs-manifest`, `vaeljs-module-policy`, `vaeljs-node-core`, `vaeljs-npm`, `vaeljs-remote`, `vaeljs-std` | `vaeljs-dts` |
| 13 | `vaeljs-lite` | `vaeljs-lite/` | `vaeljs-dts`, `vaeljs-lite-core`, `vaeljs-manifest`, `vaeljs-module-policy` | `vaeljs-lite-core`, `vaeljs-npm` |
| 14 | `vaeljs-core` | `vaeljs-core/` | `vaeljs-builtins`, `vaeljs-dbapi`, `vaeljs-manifest`, `vaeljs-messaging-core`, `vaeljs-module-policy`, `vaeljs-node-core`, `vaeljs-npm`, `vaeljs-remote`, `vaeljs-std` | `vaeljs-dts` |
| 15 | `vaeljs` | `vaeljs/` | `vaeljs-core`, `vaeljs-dbapi`, `vaeljs-dts`, `vaeljs-lsp`, `vaeljs-manifest`, `vaeljs-module-policy` | `vaeljs-core`, `vaeljs-npm` |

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
   **Rate-limit & index-lag behavior:**
   - crates.io enforces strict burst limits when publishing brand-new crates.
   - Whenever `cargo publish` fails with HTTP `429` / `Too Many Requests` /
     `rate limit` / `Please try again after ...`, `eng/publish-crates.sh` invokes
     `eng/package-preflight.py --parse-rate-limit` to parse the server's
     `Please try again after <HTTP-date>` timestamp (`ceil(retry_at - now) + 5`s,
     with a floor of `--wait-rate-limit`, minimum **60 seconds**), logs the
     exact wait duration, sleeps, and retries.
   - Whenever an immediately preceding sibling has not yet propagated into the
     crates.io sparse index, `eng/package-preflight.py --classify` verifies the
     failure is strictly an unpublished workspace sibling at the shared version
     in `crates.io index`, sleeps `--wait-index-lag` (`20s`), and retries.
   - Any other failure (compile error, tarball verification failure, auth error,
     manifest error, external dependency error) aborts immediately with exit `1`.

---

## 4. Configuring Trusted Publishing (OIDC)

Once all 15 crates exist on crates.io, configure Trusted Publishing for **every
one of the 15 crates** under *Settings -> Trusted Publishing -> GitHub*:

- **Repository owner:** `neotales`
- **Repository name:** `vaeljs`
- **Workflow filename:** `publish-crates.yml`
- **Environment:** *(leave empty)*

> **Why empty environment matters:** crates.io compares the OIDC `environment`
> claim from GitHub Actions against the crate's Trusted Publishing configuration.
> `.github/workflows/publish-crates.yml` intentionally omits `environment:` on the
> `publish` job so both sides have an empty environment.

After verifying Trusted Publishing across all 15 crates:

1. Switch all 15 crates on crates.io to **Trusted Publishing Only** mode (disables
   long-lived API tokens).
2. Revoke and delete the temporary `CARGO_REGISTRY_TOKEN` used for the initial
   manual bootstrap.

---

## 5. Subsequent Tag-Driven Releases

1. Set the new version and refresh `Cargo.lock`:
   ```bash
   python3 eng/version-consistency.py --set X.Y.Z
   cargo update --workspace
   ```
2. Update `CHANGELOG.md` with the `## [X.Y.Z]` section.
3. Validate locally (never publish from a dirty working tree):
   ```bash
   python3 eng/version-consistency.py --verify
   python3 eng/package-preflight.py --self-test
   ```
4. Commit and merge the release prep PR to `main`.
5. Create and push an annotated tag matching `v<workspace_version>`:
   ```bash
   git tag -a vX.Y.Z -m "vX.Y.Z"
   git push origin vX.Y.Z
   ```

Pushing `vX.Y.Z` triggers **both**:
- [`.github/workflows/release.yml`](.github/workflows/release.yml) — builds 6-target
  `vjs` and `vjs-lite` release archives, SBOMs, SLSA attestations, and creates
  the immutable GitHub Release.
- [`.github/workflows/publish-crates.yml`](.github/workflows/publish-crates.yml) —
  runs preflight checks, verifies `github.ref_name == "vX.Y.Z"`, exchanges an
  OIDC token via `rust-lang/crates-io-auth-action`, and publishes all 15 crates
  in topological order.

Triggering `publish-crates.yml` via `workflow_dispatch` runs only the read-only
`check` job (dry-run preflight) and **never publishes**.

---

## 6. Idempotent Partial-Run Recovery

`eng/publish-crates.sh` is safe to re-run at any point:

- Before publishing each crate, it queries
  `https://crates.io/api/v1/crates/<crate>/<version>`; HTTP `200` skips the crate.
- If a race or retry hits `"already uploaded"`, it treats that crate as done and
  continues to the next crate.
- To resume manually from a specific crate in the 15-crate list:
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
  unless all 15 crates on crates.io are updated to require that exact environment.
- **Never grant `contents: write`** to `publish-crates.yml` (`publish` requires
  only `id-token: write` and `contents: read`).
- **Never use unpinned `@vN` GitHub Actions tags** or unpinned Rust toolchains.

---

## 8. Failure Modes & Recovery

| Failure Mode | Symptom / Output | Recovery |
| :--- | :--- | :--- |
| Version drift | `version-consistency.py --verify` fails on `Cargo.toml`, wasm pin, or metadata | Run `python3 eng/version-consistency.py --set X.Y.Z && cargo update --workspace` and verify again |
| Missing crate docs | `missing required crate file` for `README.md` or `LICENSE.md` | Restore the missing `README.md` or `LICENSE.md` in the crate directory |
| Tag / version mismatch | `version` job fails with `tag 'v...' != expected 'v...'` | Delete/retag `vX.Y.Z` on the commit whose `Cargo.toml` version is `X.Y.Z` |
| HTTP 429 burst rate limit | `rate limited; sleeping <N>s before retry` (at least `60s`) | Wait for automatic retry; if `--max-attempts` exhausts, re-run workflow or `./eng/publish-crates.sh --from <crate>` |
| Sibling index lag | `unpublished workspace sibling(s) pending crates.io index` | `publish-crates.sh` sleeps `20s` and retries; re-run if `--max-attempts` exhausts |
| OIDC auth failure | `crates-io-auth-action` or `cargo publish` returns 401/403 | Verify Trusted Publisher (`neotales/vaeljs`, `publish-crates.yml`, empty environment) on the failing crate |
| Non-retryable `cargo publish` failure | Compile error, tarball verification error, or external dep error | Aborts immediately with exit `1`; fix the crate on `dev`/`main` and cut a new patch release |
