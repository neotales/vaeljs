# vaeljs-npm

Engine-independent npm specifier, SemVer, `package.json`, `exports`, CAS tarball, and virtual graph resolver for `vaeljs`.

By [NeoTales](https://github.com/neotales) and [x0craft](https://github.com/x0craft).

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/vaelworks/vaeljs)

<!-- badges: crates.io, docs.rs, CI. Add once the crate name and first version exist. -->

## Install 📦

```sh
cargo add vaeljs-npm
```

Offline by default (`default = []`). To enable live HTTPS registry transport (`RemoteNpmRegistry::new`):

```sh
cargo add vaeljs-npm --features network
```

## What you can do 🔧

**Parse `npm:` specifiers, evaluate npm SemVer ranges, and audit `package.json` without executing scripts.**

```rust
use vaeljs_npm::{
    ExportsResolver, NpmSpecifier, NpmVersion, PackageJson, VersionConstraint,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let spec = NpmSpecifier::parse("npm:@scope/pkg@^1.2.3/sub.mjs")?;
    assert_eq!(spec.name().as_str(), "@scope/pkg");
    assert_eq!(spec.subpath(), Some("sub.mjs"));

    if let VersionConstraint::Range(range) = spec.constraint()? {
        let candidate = NpmVersion::parse("1.4.0")?;
        assert!(range.matches(&candidate));
    }

    let pkg = PackageJson::parse_str(
        r#"{"name":"@scope/pkg","type":"module","exports":{"./sub.mjs":"./dist/sub.mjs"}}"#,
    )?;
    assert!(pkg.ignored_lifecycle_scripts().is_empty());
    let target = ExportsResolver::resolve_exports_target(
        pkg.exports.as_ref().unwrap(),
        "@scope/pkg",
        Some("sub.mjs"),
    )?;
    assert_eq!(target, "dist/sub.mjs");
    Ok(())
}
```

**Store and verify package blobs in the Content-Addressed Store (`CasStore`).** Every read verifies `O_NOFOLLOW`/reparse-point safety, exact byte length, and SHA-256 integrity.

```rust,no_run
use vaeljs_npm::CasStore;

fn main() -> Result<(), vaeljs_npm::CasError> {
    let root = std::env::temp_dir().join("vaeljs-npm-cas");
    let cas = CasStore::new(&root);

    let digest = cas.write_verified(b"export const ok = true;\n")?;
    let bytes = cas.read_verified(&digest.sha256, digest.size)?;
    assert_eq!(bytes, b"export const ok = true;\n");
    Ok(())
}
```

## Scope

`vaeljs-npm` uses `#![forbid(unsafe_code)]`, has zero JavaScript engine dependencies (`deno_core`, `deno_ast`, `v8`, and `rquickjs` are absent), and is **offline by default** (`default = []`).

### Architecture invariants

* **Zero `node_modules`:** Packages never materialize onto the workspace or host filesystem by package name. Resolved modules receive peer-context-isolated virtual URLs of the form `npm://<registry_host>/<pkg>/<version>/<ctx>/<rel_path>`.
* **Content-verified CAS execution:** Extracted files live in `cas/sha256/<aa>/<bb>/<digest>` (`0444` on Unix), indexed by canonical `.tree` manifests (`npm/<origin>/trees/sha512-<hex>.tree`). Every read opens with `O_NOFOLLOW` on Unix (and `FILE_FLAG_OPEN_REPARSE_POINT` plus `FILE_ATTRIBUTE_REPARSE_POINT` checks on Windows), verifies `fstat` regular-file metadata and exact byte length, verifies SHA-256 in memory, and returns owned `Vec<u8>`.
* **Runtime data files:** `/__vael_npm__/...` is a reserved, read-only `node:fs` mount. Any code with `node:fs` access in a runtime can read verified files from packages already in that runtime's resolved graph. This lets helpers such as `fs-extra` and `read-pkg` operate on caller-supplied virtual paths; mount lookups cannot fetch new packages or fall back to host disk. The reservation is lexical, including paths relative to the working directory; it does not resolve host filesystem symlinks. Use `fileURLToPath(import.meta.url)` from ESM or `__dirname` from npm CommonJS to locate a package's data. Directories are synthesized from file paths and listed in sorted order; the mount cannot be mutated or watched.
* **JSON package roots:** With npm CommonJS interop enabled, an untyped import of a CommonJS package root that resolves to JSON shares the parsed value with `require()`. This is a VaelJS compatibility extension; direct JSON file/subpath imports still require `with { type: "json" }`.
* **Cold registry budget:** Startup and install use a separate 128 MiB default budget for npm registry body bytes read from the network, even if a transfer fails or its body is rejected. Cache replays do not spend it; module counts, HTTP request counts, and per-body limits remain in force. Explicit `RemoteOptions::with_max_total_bytes` limits remain shared across remote modules and npm, including cached bodies.
* **Zero auto-install scripts & native addons:** Lifecycle hooks (`preinstall`, `install`, `postinstall`, `prepare`, etc.) are audited into `ScriptAudit` and never executed. Native binaries (`.node`, `.dll`, `.so`, `.so.<version>`, `.dylib`, `.exe`, `.wasm`) are excluded from CAS.
* **ESM by default, confined CJS opt-in at resolve time:** `exports` and `#imports` preserve JSON manifest key insertion order. The historical path (`ResolveMode::EsmOnly`, `--no-npm-cjs`) keeps active conditions `["vael", "import", "default"]` and classifies every file via `vaeljs_module_policy::package_module_format`. `ResolveMode::EsmWithCjs` / `CjsRequire` classify with `npm_load_kind` and probe extensions only inside the package `.tree` (never the host filesystem).
* **Project `package.json` bare imports:** `ProjectPackageResolver` maps declared `dependencies`, `optionalDependencies`, `#imports`, and package self-reference into `npm:` graph roots or local project files without `node_modules` and without intercepting `vael:` or `node:` built-ins.

### Modules

* `specifier`: `PackageName`, `NpmSpecifier`, `split_bare_package_specifier`, and virtual `npm://` URL helpers.
* `semver` (aliased `npm_semver`): bounded `node-semver`-compatible `NpmVersion`, `NpmRange`, and `VersionConstraint`.
* `package_json`: bounded `PackageJson` parser (`MAX_PACKAGE_JSON_BYTES = 1 MiB`), ordered `ExportsField`, `ScriptAudit`, and `TargetPlatform`.
* `exports`: `ExportsResolver` for `exports`, `#imports`, self-reference, restricted `main` fallback, and nearest-`package.json` ESM classification.
* `cas` & `tarball`: `CasStore`, `TarballIngestor` (SRI `sha512` check + bounded POSIX/ustar/PAX tar reader directly over `flate2::read::GzDecoder`), and `PackageTree`.
* `lockfile`: bounded `Lockfile` (`vael.lock`) serialization and lookup.
* `npmrc`: bounded `.npmrc` parser (`MAX_NPMRC_BYTES = 256 KiB`), `@scope:registry` routing, HTTPS-only `_authToken`/`_auth` matching with lazy `${ENV_VAR}` resolution (disabled in project `.npmrc` by default unless `allow_project_npmrc_auth` is enabled; skipped when `--no-config` disables project `.npmrc` discovery), `nofollow` file opens, redaction, and `ZeroizeOnDrop`.
* `resolver`: `NpmRegistry` trait, `RemoteNpmRegistry`, `NpmGraphResolver`, `ResolvedNpmGraph`, and `ProjectPackageResolver`.

## Features

| Feature | Default | What It Enables |
| --- | --- | --- |
| `network` | No | Enables `vaeljs-remote/network` and `RemoteNpmRegistry::new` over `ureq` + `rustls` |
| `test-support` | No | Internal cache-saturation fixture support for the engine crates' tests. |

## Limitations

* **ESM path unchanged:** `ResolveMode::EsmOnly` still rejects CommonJS `.js` files (without `"type": "module"`), `.cjs`, `.json`, `.node`, `.dll`, `.so`, `.dylib`, `.exe`, `.wasm`, and non-empty `bundledDependencies` / `bundleDependencies`. Confined CJS is `ResolveMode::EsmWithCjs` or `CjsRequire` and still rejects `.node` and host paths.
* **No lifecycle script execution:** Packages that rely on `install`/`postinstall` codegen or native compilation will not execute hooks (`ScriptAudit` records ignored hooks).
* **Conditions:** Priority is manifest JSON key order, matching Node.js `PACKAGE_TARGET_RESOLVE`, not the order of the condition array. The array is an active-condition membership set. The WinterTC runtime condition `"vael"` is a member of every set, so a `"vael"` entry wins over `"node"`, `"import"`, `"require"`, and `"default"` whenever it appears first in the manifest. `--no-npm-cjs` (`ResolveMode::EsmOnly`) uses `ACTIVE_CONDITIONS = ["vael", "import", "default"]`: it still ignores `"node"` and still prefers `"module"` over `"main"`. `EsmWithCjs` uses `NODE_IMPORT_CONDITIONS = ["vael", "node", "import", "default"]`, and retries `REQUIRE_CONDITIONS` only when that set misses (an explicit `null`, including `"vael": null`, does not fall through). `CjsRequire` uses `REQUIRE_CONDITIONS = ["vael", "node", "require", "default"]` and never matches `"import"`. Nested condition objects recurse in key order, so `"vael": { "import": ..., "require": ... }` and `"vael": { "types": ..., "default": ... }` select the matching target. CJS-enabled resolution prefers `"main"` over the bundler `"module"` field.

## Verification

```sh
cargo test -p vaeljs-npm --all-targets
cargo test -p vaeljs-npm --all-features --all-targets
cargo clippy -p vaeljs-npm --all-features --all-targets -- -D warnings
cargo doc -p vaeljs-npm --all-features --no-deps
```

## Licence 📜
MIT. See [LICENSE.md](LICENSE.md).
