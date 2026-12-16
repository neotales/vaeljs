# vaeljs-manifest

JSONC parsing and validated manifest types for `vaeljs` projects.

By [NeoTales](https://github.com/neotales) and [x0craft](https://github.com/x0craft).

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/vaelworks/vaeljs)

<!-- badges: crates.io, docs.rs, CI. Add once the crate name and first version exist. -->

## Install 📦

```sh
cargo add vaeljs-manifest
```

## What you can do 🔧

**Parse and validate `vael.jsonc` manifests and normalize import specifiers.** Accept JSONC comments and single trailing commas while rejecting duplicate keys and unknown fields fail-closed.

```rust
use vaeljs_manifest::{Manifest, Support, normalize_specifier};

fn main() -> Result<(), vaeljs_manifest::Error> {
    let manifest = Manifest::parse(
        r#"{
            // Comments and a trailing comma are accepted.
            "name": "@scope/pkg",
            "exports": "./mod.ts",
            "imports": {
                "@lib/": "./src/",
                "std": "jsr:@scope/std@1.2.3",
            },
        }"#,
    )?;

    assert_eq!(manifest.name.as_str(), "@scope/pkg");
    let mapped = manifest.imports.get("std").expect("mapping");
    assert_eq!(mapped.canonical(), "jsr:@scope/std@1.2.3");
    assert!(matches!(mapped.support(), Support::Unsupported(_)));

    let gh = normalize_specifier("github:owner/repo@v1.0.0/mod.ts")?;
    assert_eq!(
        gh.canonical(),
        "https://raw.githubusercontent.com/owner/repo/v1.0.0/mod.ts"
    );
    Ok(())
}
```

**Discover manifests upward, load workspaces, and resolve imports deterministically.**

```rust,no_run
use std::path::Path;
use vaeljs_manifest::{ImportResolver, ResolvedImport, Workspace, discover_manifest};

fn main() -> Result<(), vaeljs_manifest::Error> {
    if let Some(found) = discover_manifest(Path::new("."), None)? {
        let resolver = ImportResolver::from_manifest(&found);
        match resolver.resolve("vael:fs")? {
            ResolvedImport::Builtin(spec) => assert_eq!(spec, "vael:fs"),
            _ => unreachable!(),
        }
    }

    let workspace = Workspace::load("vael.jsonc")?;
    let ws_resolver = ImportResolver::from_workspace(&workspace, None)?;
    let _ = ws_resolver.root_dir();
    Ok(())
}
```

## Scope

`vaeljs-manifest` owns the foundation types, JSONC parsing, bounded upward discovery (`discover_manifest`), deterministic workspace expansion (`Workspace::load`), specifier normalization (`normalize_specifier`), and pure import-map/workspace resolution (`ImportResolver`) for `vael.jsonc`. See <https://vaeljs.com/architecture/vael-jsonc-spec/> for the exact syntax, status, and open ambiguities.

It uses `#![forbid(unsafe_code)]`, performs zero network I/O, never writes files, and carries zero JS engine dependencies.

| Area | Status |
| --- | --- |
| JSONC parsing, duplicate-key detection, size limits | Implemented |
| Manifest field validation | Implemented for the documented keys |
| `gh:`, `github:`, `npm:`, `jsr:`, and `node:` normalization | Implemented as metadata |
| Bounded upward discovery (`discover_manifest`) | Implemented |
| Deterministic workspace expansion (`Workspace`) | Implemented |
| Import-map & workspace resolution (`ImportResolver`) | Implemented (wired into V8 and QuickJS runtimes) |
| `include` / `exclude` matching | Not implemented |
| npm, JSR, and Node loading by this crate | Not implemented |
| GitHub loading | Implemented by the V8 runtime, not this crate |
| Node compatibility transform | Not implemented |

## Limitations

* **Metadata only:** Does **not** install hooks into a JavaScript runtime, apply `include`/`exclude` matching, fetch packages, or implement npm, JSR, GitHub, or Node loading.
* **Strict schema & bounds:** Unknown manifest keys are rejected rather than ignored; manifest size (`MAX_MANIFEST_BYTES`), specifier length (`MAX_SPECIFIER_BYTES`), discovery depth (`MAX_DISCOVERY_DEPTH = 64`), workspace members (`MAX_WORKSPACE_MEMBERS = 256`), and visited entries (`MAX_WORKSPACE_GLOB_ENTRIES = 4096`) are strictly bounded.
* **Not a `deno.json` compatibility layer:** Inspired by `deno.json`, but accepts only the documented `vael.jsonc` keys.

## Verification

```sh
cargo test -p vaeljs-manifest --all-targets
cargo clippy -p vaeljs-manifest --all-targets -- -D warnings
cargo doc -p vaeljs-manifest --no-deps
```

## Licence 📜
MIT. See [LICENSE.md](LICENSE.md).
