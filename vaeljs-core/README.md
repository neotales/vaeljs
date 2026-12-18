# vaeljs-core

Embeddable ECMAScript module runtime built on Deno's V8 bindings, with erasable TypeScript.

By [NeoTales](https://github.com/neotales) and [x0craft](https://github.com/x0craft).

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/vaelworks/vaeljs)

<!-- badges: crates.io, docs.rs, CI. Add once the crate name and first version exist. -->

## Install 📦

```sh
cargo add vaeljs-core
```

For a minimal V8 build without optional built-in modules, `node-compat`, or `npm`:

```sh
cargo add vaeljs-core --no-default-features
```

A build that keeps `node-compat` but not `node-http2` (`--no-default-features --features node-compat`) still omits `node:http2`; add `--features node-http2` to include it.

## What you can do 🔧

**Embed V8 and run a local `.ts`/`.mts`/`.vts` or `.js`/`.mjs`/`.vjs` module.** `Runtime::new` creates a single-use V8 isolate with its own Tokio drivers, strips erasable TypeScript via `vaeljs-module-policy`, and drains the event loop.

```rust,no_run
use vaeljs_core::Runtime;

fn main() -> Result<(), vaeljs_core::Error> {
    let mut runtime = Runtime::new()?;
    runtime.run_file("main.ts")
}
```

**Configure remote loading (`https:`, `gh:`, `jsr:`), `npm:`, and `node:*` compatibility.** `Runtime::new` is offline by default; opt in via `RuntimeOptions::with_remote` and run HTTPS/GitHub/JSR entrypoints with `Runtime::run_url`. Native `TextEncoder`, `TextDecoder`, `URL`, `URLSearchParams`, and WebCrypto (random values, UUIDs, SHA-2 digests, and raw HMAC) do not depend on Node compatibility. `RuntimeOptions::with_node_compat(true)` (default) adds extended WebCrypto and WinterCG globals such as Web Streams, timers, and `fetch`. The latter permits loopback/private endpoints, while `vael:fetch` retains SSRF-hardened defaults. Node-specific globals (`global`, `process`, `Buffer`, `setImmediate`, `clearImmediate`) stay off unless `RuntimeOptions::with_node_globals(true)` is set with Node compatibility enabled.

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

**Consume a runtime into an interactive REPL session (`repl` feature).** `vaeljs-core`'s opt-in `repl` feature (no implicit `node-compat`, `remote`, `npm`, or `vael-db`) re-exports `ReplSession` and adds `Runtime::into_repl(self) -> Result<ReplSession, Error>`. It consumes a fresh, non-exited runtime on the isolate owner thread; ordinary JavaScript failures become turn dispositions, while `Err` is infrastructure failure. The session keeps the private realm helper and lexical cells in one V8 isolate, auto-awaits genuine promises, caps each turn at 256 KiB/4096 lines, each generation at 4,096 modules/16 MiB generated JS/8,192 names, and discards the generation on a hard interrupt (only an `InterruptHandle` clone crosses threads). It is not a sandbox, debugger, type checker, or persistent daemon; see `vaeljs_std::repl` for the terminal/editor/history controller.

**Embed host plugins (`HostModule`), multi-turn sessions, and stream/heap controls.** Register synchronous or async Rust ops without importing `deno_core` or `v8`, keep the isolate alive across `load_file` / `load_source` / `call_function` / `call_export` / `release_function`, capture stdout/stderr, and bound V8's heap. See [`../EMBEDDING.md`](../EMBEDDING.md) and [`examples/embed-v8/`](../examples/embed-v8/README.md).

```rust,no_run
use std::sync::{Arc, Mutex};
use vaeljs_core::{
    HostError, HostModule, HostValue, JsFunctionHandle, Runtime, RuntimeOptions,
};

fn main() -> Result<(), vaeljs_core::Error> {
    let callbacks: Arc<Mutex<Vec<JsFunctionHandle>>> = Arc::new(Mutex::new(Vec::new()));
    let reg = Arc::clone(&callbacks);

    let tasks = HostModule::new("vael:tasks")
        .with_sync_fn("register", move |_ctx, args| {
            let Some(HostValue::Function(cb)) = args.into_iter().next() else {
                return Err(HostError::type_error("register requires a function"));
            };
            reg.lock().unwrap().push(cb);
            Ok(HostValue::Undefined)
        })
        .with_async_fn("greetAsync", |_ctx, args| async move {
            let who = args.first().and_then(HostValue::as_str).unwrap_or("world");
            Ok(HostValue::String(format!("hello, {who}")))
        })
        .with_esm_wrapper(
            r#"
            import * as native from "vael-host-native:vael:tasks";
            export function register(fn) { native.register(fn); }
            export async function greet(who) { return await native.greetAsync(who); }
            "#,
        );

    let stdout = Arc::new(Mutex::new(Vec::new()));
    let options = RuntimeOptions::new()
        .with_host_module(tasks)
        .with_stdout(Arc::clone(&stdout))
        .with_force_tty(false)
        .with_memory_limit(128 * 1024 * 1024);

    let mut runtime = Runtime::with_options(options)?;
    let loaded = runtime.load_source(
        "session.ts",
        r#"
        import { greet, register } from "vael:tasks";
        register(async (name: string) => await greet(name));
        export function version(): number { return 1; }
        "#,
    )?;

    assert_eq!(runtime.call_export(&loaded, "version", vec![])?, HostValue::Int(1));
    let cb = callbacks.lock().unwrap().pop().unwrap();
    let out = runtime.call_function(cb, vec![HostValue::String("vael".into())])?;
    assert_eq!(out, HostValue::String("hello, vael".into()));
    runtime.release_function(cb);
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

`vaeljs-core` is the embeddable V8 runtime backing [`vaeljs`](https://github.com/vaelworks/vaeljs/blob/dev/vaeljs/README.md) (`vjs`).

* **V8 + Tokio + Hyper:** Uses `deno_core` (`0.414.0`), owns a multi-thread Tokio driver (for V8 GC tasks, `vael:cron`, `vael:http`, `vael:db`, async `vael:crypto`, async `vael:archive`, async `vael:ssh`, and messaging pools) plus a current-thread Tokio runtime for isolate execution. `Runtime` is single-threaded per isolate and supports either single-shot (`run_file` / `run_url` / `run_source` / `run_tests`) or multi-turn session (`load_file` / `load_source` / `call_function` / `call_export` / `release_function`) execution.
* **Shared Embedder Host Plugin API:** Shares `HostModule`, `HostValue`, `HostError`, `HostMarshalLimits`, and `JsFunctionHandle` (from [`vaeljs-module-policy`](../vaeljs-module-policy/README.md)) identically with [`vaeljs-lite-core`](../vaeljs-lite-core/README.md). Supports `with_stdout`, `with_stderr`, `with_force_tty`, and non-aborting `with_memory_limit` (`8 MiB` floor, +4 MiB emergency unwind grace returning `Error::MemoryLimitExceeded`). See [`../EMBEDDING.md`](../EMBEDDING.md).
* **Shared policy & built-ins:** Shares `vaeljs-module-policy`, `vaeljs-builtins`, `vaeljs-std`, `vaeljs-node-core`, `vaeljs-manifest`, `vaeljs-remote`, and `vaeljs-npm` with `vaeljs-lite-core`.
* **Built-in `vael:*` surface:** Core modules (`vael:age`, `vael:assert`, `vael:console`, `vael:cron`, `vael:crypto` sync + `*Async`, `vael:fs`, `vael:fs/acl`, `vael:os`, `vael:os/{dirs,release,user,signals,sysinfo,proc}`, `vael:path`, `vael:ssh` async-first + `*Sync`, `vael:stdio`, `vael:test`, `vael:uuid`, `vael:uuid/v4`, `vael:uuid/v7`) plus feature-gated `vael:ansi`, `vael:archive`, `vael:chars`, `vael:concurrency`, `vael:config` and `vael:config/{dotenv,env,json,jsonc,keepass,map,toml,yaml}`, `vael:darwin/*` (3), `vael:db` / `vael:db/migrate`, `vael:dotenv`, `vael:error`, `vael:exec` (+ `vael:exec/script` and 13 `vael:exec/<runner>` subpaths, native only), `vael:fetch`, `vael:fmt` (+ 5 subpaths), `vael:freebsd/*` (2), `vael:html`, `vael:http`, `vael:keepass`, `vael:linux/*` (4), `vael:os/env`, `vael:os/{keyring,service}`, `vael:resilience` / `vael:resilience/http`, `vael:results`, `vael:slices`, `vael:strings`, `vael:template`, `vael:unix/*` (3), `vael:win32/*` (8), opt-in `vael:redis`, `vael:nats`, `vael:amqp`, and opt-in native `vael:otel`. Default builds expose `96` `vael:*` and `54` `node:*` compatibility specifiers (`150` default; `154` total with all 3 opt-in messaging modules and opt-in native `vael:otel`).
* **`Vael` global:** Frozen global with `Vael.engine === "vael"`, `Vael.getBuiltInModulesList()`, and `Vael.getBuiltInModule(specifier)`. Canonical `vael:`/`node:` specifiers cannot be shadowed by `vael.jsonc` or `package.json`.

## Features

| Feature | Default | What it enables |
| --- | --- | --- |
| `vael-ansi` | Yes | `vael:ansi` terminal styling and color detection. |
| `vael-archive` | Yes | `vael:archive` hardened `tar`, `tar.gz`, `tar.zst`, `tar.xz`, `tar.bz2`, `zip` (8 sync + 4 async). |
| `vael-chars` | Yes | `vael:chars` Unicode character predicates. |
| `vael-concurrency` | Yes | `vael:concurrency` structured concurrency, cancellation, and timers (implies `vael-error`, `vael-results`). |
| `vael-darwin` | Yes | All 3 `vael:darwin/*` macOS Keychain, `launchd`, and property list modules. |
| `vael-db` | Yes | `vael:db` and `vael:db/migrate` via `vaeljs-dbapi` (SQLite by default). |
| `vael-db-postgres` | No | Opt-in PostgreSQL driver for `vael:db` (implies `vael-db`). |
| `vael-db-mysql` | No | Opt-in MySQL driver for `vael:db` (implies `vael-db`). |
| `vael-db-mariadb` | No | Opt-in MariaDB driver for `vael:db` (implies `vael-db`). |
| `vael-db-mssql` | No | Opt-in SQL Server driver for `vael:db` (implies `vael-db`). |
| `vael-db-all` | No | Enables all four network SQL drivers alongside `vael-db`. |
| `vael-dotenv` | Yes | `vael:dotenv` zero-I/O dotenv parser, document builder, and expansion. |
| `vael-env` | Yes | `vael:os/env` process/store env store, `PATH` helpers, expansion, and `EnvDiff`. |
| `vael-error` | Yes | `vael:error` tagged errors, `Panic`, cause chains, and formatting. |
| `vael-exec` | Yes | `vael:exec` argv-only process execution (quote-aware single-string splitting via `splitArgs`), `vael:exec/script`, 13 `vael:exec/<runner>` subpaths (native only), `which`, and file locking. |
| `vael-fetch` | Yes | `vael:fetch` SSRF-guarded HTTP fetch and atomic streaming download (global WHATWG `fetch()` uses this backend with loopback/private IPs permitted; `vael:fetch` keeps `allow_private_ips: false`). |
| `vael-fmt` | Yes | `vael:fmt` and subpaths `bytes`, `duration`, `inspect`, `printf`, `strip-ansi-code`. |
| `vael-freebsd` | Yes | Both `vael:freebsd/*` jail and `rc.d`/`sysrc` modules. |
| `vael-html` | Yes | `vael:html` synchronous HTML5 parser, CSS selector queries, and DOM manipulation. |
| `vael-http` | Yes | `vael:http` Go 1.22+ `ServeMux`, middleware, `.static()`, `serve()`, `.fetch()`. |
| `vael-linux` | Yes | All 4 `vael:linux/*` libsecret, keyring, mounts, and systemd modules. |
| `vael-os-facades` | Yes | Cross-platform `vael:os/keyring` and `vael:os/service` facades. |
| `vael-redis` | No | Opt-in `vael:redis` client via `vaeljs-messaging-core/redis`. |
| `vael-nats` | No | Opt-in `vael:nats` + JetStream client via `vaeljs-messaging-core/nats`. |
| `vael-amqp` | No | Opt-in `vael:amqp` 0-9-1 client via `vaeljs-messaging-core/amqp`. |
| `vael-messaging` | No | Enables `vael-redis`, `vael-nats`, and `vael-amqp`. |
| `vael-resilience` | Yes | `vael:resilience` and `vael:resilience/http` policies, breakers, limiters, and retry (implies `vael-error`, `vael-results`, `vael-concurrency`). |
| `vael-results` | Yes | `vael:results` anti-Thenable `Result` (`Ok`/`Fail`), `gen`/`step`, and `tryCatch` (implies `vael-error`). |
| `vael-slices` | Yes | `vael:slices` live Array/TypedArray/CharSlice views (implies `vael-chars`). |
| `vael-strings` | Yes | `vael:strings` Unicode 16.0 case-folded search and trimming. |
| `vael-template` | Yes | `vael:template` Go `text/template` + Sprig helpers. |
| `vael-unix` | Yes | All 3 `vael:unix/*` POSIX user, signal, and `rlimit` modules. |
| `vael-win32` | Yes | All 8 `vael:win32/*` host integration and PE metadata modules. |
| `vael-otel` | No | Opt-in native OTLP/HTTP `vael:otel` exporter with bounded worker and policy enforcement (never default). |
| `node-compat` | Yes | `50` core `node:*` compatibility modules (including `node:worker_threads` and `node:repl`, excluding `node:http2`, `node:quic`, `node:sqlite`, and `node:ffi`; `vaeljs-node-core`, `rustls`) plus default Web/WinterCG globals (`--node-globals` adds `global`, `process`, `Buffer`, `setImmediate`, `clearImmediate`). `node-ffi`, `node-http2`, `node-quic`, and `node-sqlite` add the native FFI surface, the `node:http2` wire transport, transport-only `node:quic`, and synchronous `node:sqlite` respectively, for `54` total on native builds. |
| `node-quic` | Yes | Transport-only Phase 1 `node:quic` over the shared sans-I/O `quinn-proto 0.11.19` engine (`rustls` 0.23 `ring`, RFC 9000/9001/9221). Native only; adds one Tokio UDP driver per endpoint. Implies `node-compat` and is enabled by default. |
| `node-http2` | Yes | Pure-Rust HTTP/2 client and server for `node:http2` (`h2`, `bytes`, `http`, `url`). Implies `node-compat` and is enabled by default, but `node-compat` alone does not imply it. |
| `node-ffi` | Yes | Native `node:ffi` C ABI bridge backed by `vaeljs-ffi` (`libloading` + `libffi`; implies `node-compat`; native only). |
| `node-sqlite` | Yes | Zero-Tokio synchronous `node:sqlite` backed by `vaeljs-sqlite` (implies `node-compat`; native only). |
| `native-addons` | No | Opt-in Node-API bridge (`vaeljs-napi`) for trusted local `.node` files via `RuntimeOptions::with_allow_native(true)` (implies `node-compat`). |
| `npm` | Yes | `npm:`, `package.json`, and `vael.lock` v2 CAS resolution (`vaeljs-npm`). |
| `test-support` | No | Test-only fault-injection and clock hooks (`vaeljs_core::test_support`). |

## Limitations

* **Native-only (not `wasm32`):** V8 (`deno_core`) and Tokio require native OS targets. For `wasm32-unknown-unknown`, use [`vaeljs-lite-core`](../vaeljs-lite-core/README.md) (see the [Wasm compatibility matrix](../EMBEDDING.md#5-explicit-wasm-wasm32-unknown-unknown-compatibility-matrix)).
* **Not a sandbox:** Local and remote modules run with the host process's filesystem and network authority; `RemoteOptions` is not SSRF protection or a host allowlist.
* **Memory limit caveats:** `with_memory_limit` bounds V8's managed JS heap (not Rust heap allocations inside host ops or Tokio buffers); a single monolithic JS allocation far larger than `limit + 4 MiB` can still hit V8's internal OOM handler.
* **No non-erasable TypeScript, JSX, or type checking:** `enum`, `namespace`, parameter properties, `.tsx`, `.jsx`, `.cts`, `.cjs`, `.d.ts`/`.d.mts`/`.d.vts`/`.d.cts`, and Wasm modules are rejected; `.node` addons require the opt-in `native-addons` feature and `RuntimeOptions::with_allow_native(true)`.
* **Single-shot vs session exclusivity:** Calling a second `run_*` entry (or mixing `run_*` with `load_*`) returns `Error::RuntimeConsumed`; cancelling `run_file_async` after preflight also consumes the runtime.

## Verification

```sh
cargo test -p vaeljs-core --all-targets
cargo clippy -p vaeljs-core --all-targets -- -D warnings
cargo doc -p vaeljs-core --no-deps
```

## Licence 📜
MIT. See [LICENSE.md](LICENSE.md) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

`vael:fs` provides async-first I/O and `*Sync` counterparts, including `rm`/`rmSync`, `readdir`/`readdirSync`, `FsFile`, `walk`, `expandGlob`, `writeFileAtomic`/`writeFileAtomicSync`, and the `isNotFoundError`, `isAlreadyExistsError`, and `isPermissionDeniedError` predicates. The wasm32 virtual filesystem exposes the same API, with unsupported native capabilities reported as errors.
