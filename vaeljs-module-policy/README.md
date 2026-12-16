# vaeljs-module-policy

Engine-independent module format and path policy shared by `vaeljs` runtimes.

By [NeoTales](https://github.com/neotales) and [x0craft](https://github.com/x0craft).

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/vaelworks/vaeljs)

<!-- badges: crates.io, docs.rs, CI. Add once the crate name and first version exist. -->

## Install 📦

```sh
cargo add vaeljs-module-policy
```

To enable deterministic test-glob expansion or erasable TypeScript stripping:

```sh
cargo add vaeljs-module-policy --features test-glob,typescript
```

## What you can do 🔧

**Classify module formats, package-boundary rules, and path specifiers (zero dependencies).**

```rust
use std::path::Path;
use vaeljs_module_policy::{
    ModuleFormat, PackageType, is_path_specifier, module_format, package_module_format,
};

assert_eq!(module_format(Path::new("main.ts")), Ok(ModuleFormat::TypeScript));
assert_eq!(module_format(Path::new("main.vts")), Ok(ModuleFormat::TypeScript));
assert_eq!(module_format(Path::new("main.mjs")), Ok(ModuleFormat::JavaScript));
assert_eq!(module_format(Path::new("main.vjs")), Ok(ModuleFormat::JavaScript));
assert!(module_format(Path::new("legacy.cjs")).is_err());

// Inside packages, .js and .ts require "type": "module" in nearest package.json,
// while .mjs, .vjs, .mts, and .vts are always ESM.
assert_eq!(
    package_module_format(Path::new("index.js"), PackageType::Module),
    Ok(ModuleFormat::JavaScript)
);
assert_eq!(
    package_module_format(Path::new("index.vjs"), PackageType::Unspecified),
    Ok(ModuleFormat::JavaScript)
);
assert_eq!(
    package_module_format(Path::new("index.vts"), PackageType::Unspecified),
    Ok(ModuleFormat::TypeScript)
);
assert!(package_module_format(Path::new("index.js"), PackageType::Unspecified).is_err());

assert!(is_path_specifier("./mod.ts"));
assert!(!is_path_specifier("vael:fs"));
```

**Drive engine-neutral interactive REPL turns (`repl` feature).** Enabling `repl` (which implies `typescript` and `cjs-exports` and pins the already-locked SWC resolver) exposes a pure, parser-authoritative completeness probe, AST-aware turn planner and source rewriter, import prologue lowering, lexical completion context, and the synchronous `Session`/`TurnPlanner` port used by both engines. The default build remains dependency-free and `forbid(unsafe_code)`; the feature has no JavaScript engine, I/O, or terminal dependency.

**Define and validate engine-neutral embedder host modules (`host` module, zero dependencies, `wasm32`-compatible).** Both `vaeljs-core` (V8) and `vaeljs-lite-core` (QuickJS) re-export `vaeljs_module_policy::host` (`HostModule`, `HostValue`, `HostBigInt`, `HostError`, `HostCallContext`, `HostMarshalLimits`, `JsFunctionHandle`) so host plugins compile identically against either runtime with zero extra dependencies:

```rust
use vaeljs_module_policy::host::{
    HostError, HostMarshalLimits, HostModule, HostValue, JsFunctionHandle, validate_host_modules,
};

let module = HostModule::new("vael:tasks")
    .with_sync_fn("ping", |_ctx, args| {
        let who = args.first().and_then(HostValue::as_str).unwrap_or("world");
        Ok(HostValue::String(format!("pong:{who}")))
    })
    .with_esm_wrapper(
        r#"
        import * as native from "vael-host-native:vael:tasks";
        export const ping = native.ping;
        "#,
    );

validate_host_modules([&module], ["vael:fs", "vael:cron"]).unwrap();
assert_eq!(HostMarshalLimits::default().max_depth, 64);
assert_eq!(JsFunctionHandle::from_raw(1).unwrap().as_raw(), 1);
assert_eq!(HostError::with_code("E_BAD", "invalid").code.as_deref(), Some("E_BAD"));
```

**Erase TypeScript syntax while preserving source positions (`typescript` feature) and expand test globs (`test-glob` feature).**

```rust
use url::Url;
use vaeljs_module_policy::typescript::strip;

let specifier = Url::parse("file:///work/main.ts").unwrap();
let js = strip(&specifier, "export const answer: number = 42;\n".to_owned()).unwrap();
assert!(js.contains("export const answer"));
assert!(!js.contains(": number"));
```

## Scope

`vaeljs-module-policy` holds the module-classification, stripping, and embedder host-plugin contract shared by both `vaeljs-core` (V8) and `vaeljs-lite-core` (QuickJS) so both runtimes accept and reject the exact same module extensions, package-boundary rules, TypeScript syntax, and `HostModule` / `HostValue` plugin contracts with identical diagnostics:

* **Zero engine dependencies:** Carries `#![forbid(unsafe_code)]` and zero `v8`, `deno_core`, or `rquickjs` dependencies.
* **Zero dependencies by default (`wasm32`-compatible):** With `default = []`, `module_format`, `package_module_format`, `is_path_specifier`, and the entire `host` module (`HostModule`, `HostValue`, `HostBigInt`, `HostError`, `HostMarshalLimits`, `JsFunctionHandle`, `validate_host_specifier`, `validate_host_op_name`, `validate_host_modules`) have zero external dependencies, perform zero I/O, and compile identically on `wasm32-unknown-unknown`.
* **Fail-closed host validation:** `validate_host_specifier` rejects reserved schemes (`file:`, `http:`, `https:`, `data:`, `blob:`, `npm:`, `jsr:`, `gh:`, `github:`, `node:`, `vael-host-native:`) and path traversal, `validate_host_op_name` rejects JS reserved/hazardous names (`__proto__`, `constructor`, `prototype`, `eval`, `arguments`), and `validate_host_modules` blocks built-in shadowing unless `allow_override_builtin(true)` is set.
* **Runtime separation:** Reading files, loading modules, marshaling engine values, and raising JS errors remain in each runtime crate.

## Features

| Feature | Default | What It Enables |
| --- | --- | --- |
| `test-glob` | No | `vaeljs_module_policy::test_glob::expand` deterministic case-sensitive test-file globbing (`glob`) |
| `typescript` | No | `vaeljs_module_policy::typescript::strip` erasable TypeScript stripping preserving line/column positions (`deno_ast`, `url`) |
| `cjs-exports` | No | `extract_cjs_named_exports` / `looks_like_esm_syntax` via `deno_ast::parse_script` / `parse_module`. Facade rendering does not need this feature |

## Limitations

* **Name-only classification:** `module_format` and `package_module_format` inspect file names only and do not open files. Extensionless files are treated as JavaScript at the top level (`module_format`) but rejected inside packages (`package_module_format`).
* **Strict ESM contract:** `module_format` and `package_module_format` still reject `.cjs`, `.cts`, `.d.ts`/`.d.mts`/`.d.vts`/`.d.cts`, `.tsx`/`.jsx`, `.json`, `.wasm`, and `.node`. `npm_load_kind` is the separate `npm:` classifier that accepts confined `.cjs`, `.json`, and untyped `.js`.
* **Erasable TypeScript only (`typescript` feature):** Type stripping does not type-check and rejects non-erasable constructs (`enum`, `namespace`, parameter properties, `import = require(...)`, `export = ...`, angle-bracket assertions).

## Verification

```sh
cargo test -p vaeljs-module-policy --all-features --all-targets
cargo test -p vaeljs-module-policy --all-targets
cargo clippy -p vaeljs-module-policy --all-features --all-targets -- -D warnings
cargo doc -p vaeljs-module-policy --all-features --no-deps
```

## Licence 📜
MIT. See [LICENSE.md](LICENSE.md).
