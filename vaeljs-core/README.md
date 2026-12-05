# vaeljs-core

Embeddable ECMAScript module runtime built on Deno's V8 bindings, with erasable TypeScript.

By [NeoTales](https://github.com/neotales) and [x0craft](https://github.com/x0craft).

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/neotales/vaeljs)

<!-- badges: crates.io, docs.rs, CI. Add once the crate name and first version exist. -->

## Install 📦

```sh
cargo add vaeljs-core
```

For a minimal V8 build without optional built-in modules, `node-compat`, or `npm`:

```sh
cargo add vaeljs-core --no-default-features
```

## What you can do 🔧

**Embed V8 and run a local `.ts` or `.js` module.** `Runtime::new` creates a single-use V8 isolate with its own Tokio drivers, strips erasable TypeScript via `vaeljs-module-policy`, and drains the event loop.

```rust,no_run
use vaeljs_core::Runtime;

fn main() -> Result<(), vaeljs_core::Error> {
    let mut runtime = Runtime::new()?;
    runtime.run_file("main.ts")
}
```

**Configure remote loading (`https:`, `gh:`, `jsr:`), `npm:`, and `node:*` compatibility.** `Runtime::new` is offline by default; opt in via `RuntimeOptions::with_remote` and run HTTPS/GitHub/JSR entrypoints with `Runtime::run_url`.

```rust,no_run
use vaeljs_core::{RemoteOptions, Runtime, RuntimeOptions};

fn main() -> Result<(), vaeljs_core::Error> {
    let options = RuntimeOptions::new()
        .with_remote(RemoteOptions::new())
        .with_node_compat(true);
    let mut runtime = Runtime::with_options(options)?;
    runtime.run_url("https://example.com/mod.ts")
}
```

**Resolve `vael.jsonc` `imports` and workspaces.** `Runtime::new` performs zero implicit manifest discovery; construct an `ImportResolver` from `vaeljs_manifest` and pass it to `Runtime::with_import_resolver`.

```rust,no_run
use vaeljs_core::{ImportResolver, Runtime};
use vaeljs_manifest::{Workspace, discover_manifest};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut runtime = match discover_manifest(".", None)? {
        Some(found) if !found.manifest.workspaces.is_empty() => {
            let ws = Workspace::load(&found.path)?;
            let active = ws.member_for_path("main.ts")?.map(|m| m.name());
            Runtime::with_import_resolver(ImportResolver::from_workspace(&ws, active)?)?
        }
        Some(found) => Runtime::with_import_resolver(ImportResolver::from_manifest(&found))?,
        None => Runtime::new()?,
    };
    runtime.run_file("main.ts")?;
    Ok(())
}
```

**Run `vael:test` suites and inspect structured results.** `Runtime::run_tests` runs registered tests with a bounded event-loop settle check and returns a `TestReport`.

```rust,no_run
use vaeljs_core::Runtime;

fn main() -> Result<(), vaeljs_core::Error> {
    let mut runtime = Runtime::new()?;
    runtime.run_file("app.test.ts")?;
    let report = runtime.run_tests()?;
    assert!(report.all_passed(), "{:?}", report.failures);
    Ok(())
}
```

## Scope

`vaeljs-core` is the embeddable V8 runtime backing [`vaeljs`](https://github.com/neotales/vaeljs/blob/dev/vaeljs/README.md) (`vjs`).

* **V8 + Tokio + Hyper:** Uses `deno_core` (`0.413.0`), owns a multi-thread Tokio driver (for V8 GC tasks, `vael:cron`, `vael:http`, `vael:db`, async `vael:crypto`, async `vael:archive`, async `vael:ssh`, and messaging pools) plus a current-thread Tokio runtime for isolate execution. `Runtime` is single-use and single-threaded per isolate.
* **Shared policy & built-ins:** Shares `vaeljs-module-policy`, `vaeljs-builtins`, `vaeljs-std`, `vaeljs-node-core`, `vaeljs-manifest`, `vaeljs-remote`, and `vaeljs-npm` with `vaeljs-lite-core`.
* **Built-in `vael:*` surface:** Core modules (`vael:age`, `vael:assert`, `vael:console`, `vael:cron`, `vael:crypto` sync + `*Async`, `vael:fs`, `vael:fs/acl`, `vael:os`, `vael:os/dirs`, `vael:path`, `vael:ssh` async-first + `*Sync`, `vael:stdio`, `vael:test`, `vael:uuid`, `vael:uuid/v4`, `vael:uuid/v7`) plus feature-gated `vael:ansi`, `vael:archive`, `vael:chars`, `vael:concurrency`, `vael:db` / `vael:db/migrate`, `vael:error`, `vael:exec`, `vael:fetch`, `vael:fmt` (+ 5 subpaths), `vael:http`, `vael:resilience` / `vael:resilience/http`, `vael:results`, `vael:slices`, `vael:strings`, `vael:template`, and opt-in `vael:redis`, `vael:nats`, `vael:amqp`. Default builds expose `38` `vael:*` and `39` `node:*` compatibility specifiers (`77` default; `80` total with all 3 opt-in messaging modules).
* **`Vael` global:** Frozen global with `Vael.engine === "vael"`, `Vael.getBuiltInModulesList()`, and `Vael.getBuiltInModule(specifier)`. Canonical `vael:`/`node:` specifiers cannot be shadowed by `vael.jsonc` or `package.json`.

## Features

| Feature | Default | What it enables |
| --- | --- | --- |
| `vael-ansi` | Yes | `vael:ansi` terminal styling and color detection. |
| `vael-archive` | Yes | `vael:archive` hardened `tar`, `tar.gz`, `tar.zst`, `zip` (8 sync + 4 async). |
| `vael-chars` | Yes | `vael:chars` Unicode character predicates. |
| `vael-concurrency` | Yes | `vael:concurrency` structured concurrency, cancellation, and timers (implies `vael-error`, `vael-results`). |
| `vael-db` | Yes | `vael:db` and `vael:db/migrate` via `vaeljs-dbapi` (SQLite by default). |
| `vael-db-postgres` | No | Opt-in PostgreSQL driver for `vael:db` (implies `vael-db`). |
| `vael-db-mysql` | No | Opt-in MySQL driver for `vael:db` (implies `vael-db`). |
| `vael-db-mariadb` | No | Opt-in MariaDB driver for `vael:db` (implies `vael-db`). |
| `vael-db-mssql` | No | Opt-in SQL Server driver for `vael:db` (implies `vael-db`). |
| `vael-db-all` | No | Enables all four network SQL drivers alongside `vael-db`. |
| `vael-error` | Yes | `vael:error` tagged errors, `Panic`, cause chains, and formatting. |
| `vael-exec` | Yes | `vael:exec` argv-only process execution, `which`, and file locking. |
| `vael-fetch` | Yes | `vael:fetch` SSRF-guarded HTTP fetch and atomic streaming download. |
| `vael-fmt` | Yes | `vael:fmt` and subpaths `bytes`, `duration`, `inspect`, `printf`, `strip-ansi-code`. |
| `vael-http` | Yes | `vael:http` Go 1.22+ `ServeMux`, middleware, `.static()`, `serve()`, `.fetch()`. |
| `vael-redis` | No | Opt-in `vael:redis` client via `vaeljs-messaging-core/redis`. |
| `vael-nats` | No | Opt-in `vael:nats` + JetStream client via `vaeljs-messaging-core/nats`. |
| `vael-amqp` | No | Opt-in `vael:amqp` 0-9-1 client via `vaeljs-messaging-core/amqp`. |
| `vael-messaging` | No | Enables `vael-redis`, `vael-nats`, and `vael-amqp`. |
| `vael-resilience` | Yes | `vael:resilience` and `vael:resilience/http` policies, breakers, limiters, and retry (implies `vael-error`, `vael-results`, `vael-concurrency`). |
| `vael-results` | Yes | `vael:results` anti-Thenable `Result` (`Ok`/`Fail`), `gen`/`step`, and `tryCatch` (implies `vael-error`). |
| `vael-slices` | Yes | `vael:slices` live Array/TypedArray/CharSlice views (implies `vael-chars`). |
| `vael-strings` | Yes | `vael:strings` Unicode 16.0 case-folded search and trimming. |
| `vael-template` | Yes | `vael:template` Go `text/template` + Sprig helpers. |
| `node-compat` | Yes | 39 `node:*` compatibility modules (`vaeljs-node-core`, `rustls`). |
| `npm` | Yes | `npm:`, `package.json`, and `vael.lock` v1 CAS resolution (`vaeljs-npm`). |
| `test-support` | No | Test-only fault-injection and clock hooks (`vaeljs_core::test_support`). |

## Limitations

* **Not a sandbox:** Local and remote modules run with the host process's filesystem and network authority; `RemoteOptions` is not SSRF protection or a host allowlist.
* **No non-erasable TypeScript, JSX, or type checking:** `enum`, `namespace`, parameter properties, `.tsx`, `.jsx`, `.cts`, `.cjs`, `.d.ts`, Wasm, and native addons are rejected.
* **Single-use runtime:** Calling a second entry module returns `Error::RuntimeConsumed`; cancelling `run_file_async` after preflight also consumes the runtime.

## Verification

```sh
cargo test -p vaeljs-core --all-targets
cargo clippy -p vaeljs-core --all-targets -- -D warnings
cargo doc -p vaeljs-core --no-deps
```

## Licence 📜
MIT. See [LICENSE.md](LICENSE.md) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
