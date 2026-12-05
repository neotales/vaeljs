# vaeljs-lite-core

Small embeddable QuickJS runtime for VaelJS Lite, sharing module policy with `vaeljs`.

By [NeoTales](https://github.com/neotales) and [x0craft](https://github.com/x0craft).

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/neotales/vaeljs)

<!-- badges: crates.io, docs.rs, CI. Add once the crate name and first version exist. -->

## Install 📦

```sh
cargo add vaeljs-lite-core
```

For the smallest QuickJS embedding (omitting optional `vael:*` modules, `node-compat`, `typescript`, `remote`, and `npm`):

```sh
cargo add vaeljs-lite-core --no-default-features
```

## What you can do 🔧

**Embed and run a module file synchronously.** `Runtime::new` constructs a local-only QuickJS-NG runtime (`rquickjs 0.15.0`) with zero `tokio`, zero `hyper`, and zero V8/`deno_core`. See `examples/embed.rs` (`cargo run -p vaeljs-lite-core --example embed -- examples/hello.js`).

```rust,no_run
use vaeljs_lite_core::Runtime;

fn main() -> Result<(), vaeljs_lite_core::Error> {
    let mut runtime = Runtime::new()?;
    runtime.run_file("main.js")
}
```

**Evaluate an in-memory module.** `Runtime::run_source(name, source)` uses `name` as the module identity and relative-import base without reading `name` from disk.

```rust
use vaeljs_lite_core::Runtime;

fn main() -> Result<(), vaeljs_lite_core::Error> {
    let mut runtime = Runtime::new()?;
    runtime.run_source("/app/main.js", "export const answer = 40 + 2;")
}
```

**Configure resource limits, remote loading, and run `vael:test` suites.** `RuntimeOptions` exposes QuickJS heap/stack/interrupt ceilings, stdout/stderr capture, explicit `RemoteOptions` (`https:`, `gh:`/`github:`, `jsr:`), and `NpmOptions` (`npm:` + `vael.lock` CAS resolution); `Runtime::run_tests` settles `vael:test` and returns a `TestReport`.

```rust,no_run
use vaeljs_lite_core::{RemoteOptions, Runtime, RuntimeOptions};

fn main() -> Result<(), vaeljs_lite_core::Error> {
    let options = RuntimeOptions::new()
        .with_memory_limit(16 * 1024 * 1024)
        .with_max_stack_size(512 * 1024)
        .with_interrupt_budget(1_000_000)
        .with_remote(RemoteOptions::new());
    let mut runtime = Runtime::with_options(options)?;
    runtime.run_file("example.test.ts")?;
    let report = runtime.run_tests()?;
    assert!(report.all_passed(), "{:?}", report.failures);
    Ok(())
}
```

**Opt in to `vael.jsonc` import maps and workspaces (`manifest` feature).** `Runtime::new()` performs zero implicit manifest discovery; pass an explicit `ImportResolver` built from `vaeljs_manifest`:

```rust,ignore
use vaeljs_lite_core::{ImportResolver, RemoteOptions, Runtime, RuntimeOptions};
use vaeljs_manifest::{Workspace, discover_manifest};

fn run_with_manifest() -> Result<(), Box<dyn std::error::Error>> {
    let mut options = RuntimeOptions::new().with_remote(RemoteOptions::new());
    if let Some(found) = discover_manifest(".", None)? {
        let resolver = if !found.manifest.workspaces.is_empty() {
            let ws = Workspace::load(&found.path)?;
            let active = ws.member_for_path("main.js")?.map(|m| m.name());
            ImportResolver::from_workspace(&ws, active)?
        } else {
            ImportResolver::from_manifest(&found)
        };
        options = options.with_import_resolver(resolver);
    }
    Runtime::with_options(options)?.run_file("main.js")?;
    Ok(())
}
```

## Scope

`vaeljs-lite-core` is the primary VaelJS Lite embedding interface ([`vaeljs-lite`](https://github.com/neotales/vaeljs/blob/dev/vaeljs-lite/README.md) is a secondary CLI wrapper around it).

* **Engine & build isolation:** Built on `rquickjs` / QuickJS-NG with zero `tokio`, `hyper`, or V8, plus a default-on zero-Tokio native `timers` queue (bounded min-heap + `std::thread::sleep`) on non-`wasm32` targets. `vaeljs-lite-core` is excluded from the workspace's default V8 members so `cargo build` at the workspace root never compiles QuickJS.
* **Shared module policy & TypeScript:** Shares `vaeljs-module-policy` with `vaeljs-core` for `.js`/`.mjs`/`.ts`/`.mts`/extensionless resolution and erasable TypeScript stripping (`deno_ast`, line/column preserving).
* **Runtime introspection (`Vael`):** Installs a frozen `Vael` global with `Vael.engine === "vael-lite"`, `Vael.getBuiltInModulesList()`, and `Vael.getBuiltInModule(specifier)`. Default features register 32 `vael:*` canonical specifiers (`vael:ansi`, `vael:archive`, `vael:assert`, `vael:chars`, `vael:concurrency`, `vael:console`, `vael:crypto`, `vael:error`, `vael:exec`, `vael:fetch`, `vael:fmt` + 5 subpaths, `vael:fs`, `vael:fs/acl`, `vael:os`, `vael:os/dirs`, `vael:path`, `vael:resilience`, `vael:resilience/http`, `vael:results`, `vael:slices`, `vael:ssh` sync-only `*Sync`, `vael:strings`, `vael:template`, `vael:test`, `vael:uuid`, `vael:uuid/v4`, `vael:uuid/v7`) and 27 synchronous/pure-JS `node:*` compatibility modules (`node-compat`) for 59 total (all opt-outable). Canonical `vael:`/`node:` specifiers cannot be shadowed by `vael.jsonc` or `package.json`.
* **Single-use lifecycle & job drain:** One runtime evaluates one entry (`run_file`, `run_url`, or `run_source`). Preflight errors leave it reusable; once evaluation starts, it is consumed. After the entry promise settles, the QuickJS job queue drains up to 100,000 jobs and fails closed on nonconverging chains or unhandled rejections.
* **Offline-first remote & npm:** `Runtime::new()` keeps network loading disabled (`remote = None`). Enabling `remote` allows `https:`, `gh:`/`github:`, and `jsr:` via blocking `vaeljs-remote` (`ureq` + `rustls`), rejecting plaintext `http://` and credentialed URLs. `npm` supports `npm:`, `package.json`, `.npmrc` HTTPS Bearer auth, and `vael.lock` v1 via verified CAS without `node_modules` or install scripts.
* **Bounded virtual filesystem (`virtual-fs`):** `RuntimeOptions::with_virtual_fs(files)` isolates `run_virtual_file` / `run_file`, module loading, `vael:fs`, `vael:path`, `vael:os`, and hermetic `vael:template` inside an in-memory `/` tree (128 files, 128 dirs, 1024-byte paths, 32-level depth, 1 MiB/file, 4 MiB total), readable afterward via `Runtime::virtual_fs_snapshot()`.

## Features

| Feature | Default | What it enables |
| --- | --- | --- |
| `timers` | Yes | Zero-Tokio native timer queue (bounded min-heap + `std::thread::sleep`) backing `vael:concurrency` (`sleep`, `timeout`, `CancellationSignal.timeout`) and `vael:resilience` delayed policies on non-`wasm32` targets. |
| `vael-ansi` | Yes | `vael:ansi` terminal styling and color detection (`vaeljs-builtins/ansi`). |
| `vael-archive` | Yes | `vael:archive` 8 synchronous `tar`, `tar.gz`, `tar.zst`, `zip` ops (`vaeljs-std/archive`). |
| `vael-assert` | Yes | `vael:assert` assertions and Promise hooks (`vaeljs-builtins/assert`). |
| `vael-chars` | Yes | `vael:chars` Unicode character predicates (`vaeljs-builtins/chars`). |
| `vael-concurrency` | Yes | `vael:concurrency` structured concurrency, cancellation, and sync primitives (implies `vael-error`, `vael-results`). |
| `vael-console` | Yes | `vael:console` formatted console (`vaeljs-builtins/console`). |
| `vael-crypto` | Yes | `vael:crypto` 18 synchronous crypto ops including BLAKE2b/2s/3 (`vaeljs-std/crypto`). |
| `vael-error` | Yes | `vael:error` tagged errors, `Panic`, cause chains, and formatting (`vaeljs-builtins/error`). |
| `vael-exec` | Yes | `vael:exec` synchronous argv-only process execution, `whichSync`, and file locks (`vaeljs-std/exec`). |
| `vael-fetch` | Yes | `vael:fetch` synchronous SSRF-guarded HTTP fetch and download (`vaeljs-std/fetch`). |
| `vael-fmt` | Yes | `vael:fmt` and subpaths `bytes`, `duration`, `inspect`, `printf`, `strip-ansi-code`. |
| `vael-fs` | Yes | `vael:fs` and `vael:fs/acl` synchronous filesystem/ACL ops (`vaeljs-std/fs`). |
| `vael-os` | Yes | `vael:os` and `vael:os/dirs` host constants, OS release, XDG/SpecialFolder dirs. |
| `vael-path` | Yes | `vael:path` lexical POSIX/Win32 paths (`vaeljs-builtins/path`). |
| `vael-resilience` | Yes | `vael:resilience` and `vael:resilience/http` policies, breakers, limiters, and retry (implies `vael-error`, `vael-results`, `vael-concurrency`). |
| `vael-results` | Yes | `vael:results` anti-Thenable `Result` (`Ok`/`Fail`), `gen`/`step`, and `tryCatch` (implies `vael-error`). |
| `vael-slices` | Yes | `vael:slices` live Array/TypedArray/CharSlice views (implies `vael-chars`). |
| `vael-ssh` | Yes | `vael:ssh` sync-only (`connectSync`, `execSync`, `closeSync`, `conn.sftp.*Sync`) via `vaeljs-std/ssh`. |
| `vael-strings` | Yes | `vael:strings` Unicode 16.0 case-folded search and trimming (`vaeljs-builtins/strings`). |
| `vael-template` | Yes | `vael:template` Go `text/template` + Sprig (`vaeljs-std/template`). |
| `vael-test` | Yes | `vael:test` registration runner and `Runtime::run_tests`. |
| `vael-uuid` | Yes | `vael:uuid`, `vael:uuid/v4`, `vael:uuid/v7` CSPRNG UUIDs (`vaeljs-builtins/uuid`). |
| `node-compat` | Yes | 27 synchronous/pure-JS `node:*` compatibility modules (`vaeljs-node-core`). |
| `typescript` | Yes | Erasable `.ts`/`.mts` stripping (`vaeljs-module-policy/typescript` / `deno_ast`). |
| `remote` | Yes | Blocking `https:`, `gh:`/`github:`, and `jsr:` module loading (`vaeljs-remote`). |
| `npm` | Yes | `npm:`, `package.json`, `vael.lock` v1 CAS resolution (`vaeljs-npm/network`; implies `remote`). |
| `manifest` | No | `vaeljs-manifest` `ImportResolver` integration (`Runtime::with_import_resolver`). |
| `virtual-fs` | No | Bounded in-memory virtual filesystem (`RuntimeOptions::with_virtual_fs`). |
| `test-support` | No | Test-only hooks (`vaeljs_lite_core::test_support`); never enabled in normal builds. |

## Limitations

* **Zero Tokio, zero V8, zero Hyper:** No TCP/HTTP server or external async I/O event loop. Default native builds include zero-Tokio `timers` (bounded min-heap + `std::thread::sleep`) for `vael:concurrency` (`sleep`, `timeout`, `CancellationSignal.timeout`) and `vael:resilience` delayed policies; `wasm32` and builds without `timers` reject those timer calls with `VAEL_CONCURRENCY_NO_TIMER`, and `vael:test` `test(..., { timeout })` remains V8-only (`VAEL_TEST_NO_TIMER`).
* **Sync-only `vael:ssh` (`*Sync`):** Only `connectSync`, `execSync`, `closeSync`, `[Symbol.dispose]()`, and `conn.sftp.*Sync` are exported; async `connect`/`exec`/`sftp.*` methods are absent.
* **No V8-only async/platform modules:** `vael:age`, `vael:amqp`, `vael:cron`, `vael:db`, `vael:http`, `vael:nats`, `vael:redis`, `vael:stdio`, `*Async` crypto/archive helpers, and async `node:*` modules (`node:async_hooks`, `node:dns`, `node:fs/promises`, `node:http`, `node:https`, `node:net`, `node:readline`, `node:timers`, `node:tls`, async `node:zlib`/`node:crypto`) are absent.
* **No non-erasable TypeScript, JSX, or type checking:** `enum`, `namespace`, parameter properties, `.tsx`, `.jsx`, `.cts`, and `.d.ts` are rejected.
* **Feature selection is not a sandbox:** Cargo features unify additively across the dependency graph; host calls run with the process's authority unless isolated with `virtual-fs`.

## Verification

```sh
cargo test --offline --locked -p vaeljs-lite-core --all-targets
cargo test --offline --locked -p vaeljs-lite-core --no-default-features
cargo test --offline --locked -p vaeljs-lite-core --features "manifest,virtual-fs,test-support"
cargo clippy --locked -p vaeljs-lite-core --all-targets -- -D warnings
cargo doc -p vaeljs-lite-core --no-deps
```

## Licence 📜
MIT. See [LICENSE.md](LICENSE.md) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
