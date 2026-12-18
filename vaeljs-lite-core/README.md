# vaeljs-lite-core

Small embeddable QuickJS runtime for VaelJS Lite, sharing module policy with `vaeljs`.

By [NeoTales](https://github.com/neotales) and [x0craft](https://github.com/x0craft).

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/vaelworks/vaeljs)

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

**Embed and run a module file synchronously.** `Runtime::new` constructs a local-only QuickJS-NG runtime with zero `tokio`, zero `hyper`, and zero V8/`deno_core`. Lite uses the published `vaeljs-rquickjs-core 0.0.0-alpha.0` and `vaeljs-quickjs-sys 0.0.0-alpha.0` crates from the [VaelJS QuickJS fork](https://github.com/vaelworks/vaeljs-quickjs), which fixes top-level await module settlement and rejection order, and RegExp `/v` parsing. See `examples/embed.rs` (`cargo run -p vaeljs-lite-core --example embed -- examples/hello.js`).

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

**Consume a runtime into an interactive REPL session (`repl` feature).** The opt-in `repl` feature (forwards `typescript` and `timers`, with no implicit `node-compat`, `remote`, `npm`, or `tokio-reactor`) re-exports `ReplSession` and adds `Runtime::into_repl(self) -> Result<ReplSession, Error>`. It consumes a fresh QuickJS runtime, keeps lexical cells, closures, module identities, await, and timers in one owner-thread context, and returns ordinary thrown values as turn dispositions. The same parser turn planner, 256 KiB/4096-line turn bounds, 4,096-module/16 MiB/8,192-name generation limits, and hard-interrupt realm discard apply; only an `InterruptHandle` clone crosses threads and no Tokio or V8 dependency is added.

**Embed host plugins (`HostModule`) and multi-turn sessions with zero Tokio.** Register sync and async Rust ops, capture `JsFunctionHandle` callbacks, wrap native ops in an ESM facade, and invoke exports or callbacks across turns — matching [`vaeljs-core`](../vaeljs-core/README.md) using QuickJS and the zero-Tokio `HostReactor`. See [`../EMBEDDING.md`](../EMBEDDING.md).

```rust,no_run
use std::sync::{Arc, Mutex};
use vaeljs_lite_core::{
    HostError, HostModule, HostValue, JsFunctionHandle, Runtime, RuntimeOptions,
};

fn main() -> Result<(), vaeljs_lite_core::Error> {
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

    let stdout = Arc::new(Mutex::new(Vec::<u8>::new()));
    let options = RuntimeOptions::new()
        .with_host_module(tasks)
        .with_stdout(Arc::clone(&stdout))
        .with_force_tty(false)
        .with_memory_limit(16 * 1024 * 1024)
        .with_interrupt_budget(1_000_000);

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
    let out = runtime.call_function(cb, vec![HostValue::String("vael-lite".into())])?;
    assert_eq!(out, HostValue::String("hello, vael-lite".into()));
    runtime.release_function(cb);
    Ok(())
}
```

**Opt in to Tokio (`tokio-reactor`) and `vael:db` (`vael-db`..`vael-db-all`).** Default builds stay 100% zero-Tokio. Tokio embedders can opt in to share an existing Tokio handle via `RuntimeOptions::with_tokio_handle` and unlock `vael:db` + `vael:db/migrate` (requires `tokio-reactor` / `vael-db*` Cargo features, compiled out on `wasm32`):

```rust,ignore
use vaeljs_lite_core::{HostModule, HostValue, Runtime, RuntimeOptions};

async fn run_with_tokio() -> Result<(), vaeljs_lite_core::Error> {
    let handle = tokio::runtime::Handle::current();
    let opts = RuntimeOptions::new()
        .with_tokio_handle(handle)
        .with_host_module(HostModule::new("hearth:tools").with_async_fn("ping", |_ctx, _| async {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            Ok(HostValue::String("pong".to_owned()))
        }));

    let mut rt = Runtime::with_options(opts)?;
    let loaded = rt
        .load_source_async(
            "main.ts",
            r#"
            import { openSqlite } from "vael:db";
            import { ping } from "hearth:tools";
            export async function run(): Promise<string> {
                const db = await openSqlite(":memory:");
                const rows = await db.query("SELECT 1 AS n");
                await db.close();
                return `${await ping()}:${rows[0].n}`;
            }
            "#,
        )
        .await?;
    assert_eq!(
        rt.call_export_async(&loaded, "run", vec![]).await?,
        HostValue::String("pong:1".to_owned())
    );
    Ok(())
}
```

**Configure resource limits, remote loading, and run `vael:test` suites.** `RuntimeOptions` exposes QuickJS heap/stack/interrupt ceilings, stdout/stderr capture, explicit `RemoteOptions` (`https:`, `gh:`/`github:`, `jsr:`), and `NpmOptions` (`npm:` + `vael.lock` CAS resolution); `Runtime::run_tests` settles `vael:test` (including `{ timeout }`) and returns a `TestReport`.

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

`vaeljs-lite-core` is the primary VaelJS Lite embedding interface ([`vaeljs-lite`](https://github.com/vaelworks/vaeljs/blob/dev/vaeljs-lite/README.md) is a secondary CLI wrapper around it).

* **Engine & build isolation:** Built on `vaeljs-rquickjs-core` / QuickJS-NG with **zero `tokio`, `hyper`, or V8 by default**. On non-`wasm32` targets, the zero-Tokio `HostReactor` (`std::sync::{Mutex, Condvar}` + bounded `WorkerPool` + `TimerQueue`) drives async host ops, timers, and subsystem actors without pulling Tokio. `vaeljs-lite-core` is excluded from the workspace's default V8 members so `cargo build` at the workspace root never compiles QuickJS.
* **Shared module policy & Host Plugin API:** Shares `vaeljs-module-policy` (including `HostModule`, `HostValue`, `HostError`, `HostMarshalLimits`, `JsFunctionHandle`) with `vaeljs-core` for `.js`/`.mjs`/`.vjs`/`.ts`/`.mts`/`.vts`/extensionless resolution, erasable TypeScript stripping (`deno_ast`, line/column preserving), and custom ESM host plugins.
* **Runtime introspection (`Vael`):** A frozen `Vael` global provides `Vael.engine === "vael-lite"`, `Vael.getBuiltInModulesList()`, and `Vael.getBuiltInModule(specifier)`. The [default native profile](../vaeljs-dts/README.md#profiles) registers 77 `vael:*` (including `vael:config` and its `vael:config/{dotenv,env,json,jsonc,keepass,map,toml,yaml}` subpaths) and 54 `node:*` modules (131 total). Disabling `timers` removes `node:timers` and `node:timers/promises`, leaving 129 modules. `vael:db` and `vael:db/migrate` are opt-in via `vael-db` through `vael-db-all`; native `vael:otel` is opt-in via `vael-otel` (never default, absent in virtual-fs/wasm32). Declarations include `vael:otel`, so types-vs-runtime differs when the feature is off. Canonical specifiers cannot be shadowed by `vael.jsonc` or `package.json`.
* **Web/WinterCG and Node globals:** Native and `wasm32` builds always install `TextEncoder`, `TextDecoder`, `URL`, and `URLSearchParams`. With either `vael-crypto` or `node-compat` compiled in, native WebCrypto provides random values, UUIDs, SHA-2 digests, and raw HMAC. Node compatibility adds extended WebCrypto, `fetch`, Web Streams, structured clone, and messaging. Global `fetch` uses `HostReactor` with loopback/private IPs permitted; `vael:fetch` preserves SSRF-hardened defaults. Node-specific globals (`global`, `process`, `Buffer`, `setImmediate`, `clearImmediate`) stay off unless `RuntimeOptions::with_node_globals(true)` (CLI: `--node-globals` or `VAELJS_NODE_GLOBALS`). `--no-node-globals` overrides the environment variable; `--no-node-compat` disables Node compatibility and its optional globals without removing the native Web layer.
* **Single-shot vs multi-turn session lifecycle:** Single-shot calls (`run_file`, `run_virtual_file`, `run_url`, `run_source`) consume the runtime after preflight; multi-turn session calls (`load_file`, `load_source`, `call_function`, `call_export`, `release_function`, plus `*_async` counterparts) keep the QuickJS context alive across turns. A module load shares one 100,000-job budget across evaluation and the trailing job drain. If the budget is exhausted, the session cannot be reused.
* **Offline-first remote & npm:** `Runtime::new()` keeps network loading disabled (`remote = None`). Enabling `remote` allows `https:`, `gh:`/`github:`, and `jsr:` via blocking `vaeljs-remote` (`ureq` + `rustls`), rejecting plaintext `http://` and credentialed URLs. `npm` supports `npm:`, `package.json`, WinterTC `"vael"` conditional exports, `.npmrc` HTTPS Bearer auth, and `vael.lock` v2 via verified CAS without `node_modules` or install scripts.
* **Bounded virtual filesystem (`virtual-fs`):** `RuntimeOptions::with_virtual_fs(files)` isolates `run_virtual_file` / `run_file`, module loading, `vael:fs`, `vael:path`, `vael:os`, and hermetic `vael:template` inside an in-memory `/` tree (128 files, 128 dirs, 1024-byte paths, 32-level depth, 1 MiB/file, 4 MiB total), readable afterward via `Runtime::virtual_fs_snapshot()`.

## Features

| Feature | Default | What it enables |
| --- | --- | --- |
| `timers` | Yes | Zero-Tokio native timer queue (bounded min-heap + `std::thread::sleep`) backing `vael:concurrency` (`sleep`, `timeout`, `CancellationSignal.timeout`) and `vael:resilience` delayed policies on non-`wasm32` targets. |
| `intl-segmenter` | Yes | `Intl.Segmenter` (`grapheme`, `word`, and `sentence` segmentation via `unicode-segmentation`). |
| `vael-ansi` | Yes | `vael:ansi` terminal styling and color detection (`vaeljs-builtins/ansi`). |
| `vael-archive` | Yes | `vael:archive` hardened `tar`, `tar.gz`, `tar.zst`, `tar.xz`, `tar.bz2`, `zip` (8 sync + 4 async via `HostReactor`). |
| `vael-assert` | Yes | `vael:assert` assertions and Promise hooks (`vaeljs-builtins/assert`). |
| `vael-chars` | Yes | `vael:chars` Unicode character predicates (`vaeljs-builtins/chars`). |
| `vael-concurrency` | Yes | `vael:concurrency` structured concurrency, cancellation, and sync primitives (implies `vael-error`, `vael-results`). |
| `vael-console` | Yes | `vael:console` formatted console (`vaeljs-builtins/console`). |
| `vael-crypto` | Yes | `vael:crypto` 22 sync + 9 `*Async` ops including BLAKE2b/2s/3 (`vaeljs-std/crypto`). |
| `vael-darwin-plist` | Yes | Pure-Rust XML and binary `bplist00` codec (`vael:darwin/plist`; Wasm-compatible). |
| `vael-darwin` | Yes | All 3 `vael:darwin/*` modules (`keychain`, `launchd`, `plist`; host bindings native-only). |
| `vael-dotenv` | Yes | `vael:dotenv` zero-I/O dotenv parser, document builder, and expansion (Wasm-compatible). |
| `vael-env` | Yes | `vael:os/env` env store, `PATH` helpers, expansion, and `EnvDiff` (`wasm32`: in-memory store, no `$(cmd)`). |
| `vael-error` | Yes | `vael:error` tagged errors, `Panic`, cause chains, and formatting (`vaeljs-builtins/error`). |
| `vael-exec` | Yes | `vael:exec` argv-only sync + async `exec`/`run`/`which`/`lockFile`/`spawn` with quote-aware single-string splitting, plus `vael:exec/script` and 13 `vael:exec/<runner>` subpaths (native only) (`vaeljs-std/exec`). |
| `vael-fetch` | Yes | `vael:fetch` SSRF-guarded sync + async `fetch`/`download` with `AbortSignal` & progress (`vaeljs-std/fetch`; global WHATWG `fetch()` uses this backend via `HostReactor` with loopback/private IPs permitted). |
| `vael-fmt` | Yes | `vael:fmt` and subpaths `bytes`, `duration`, `inspect`, `printf`, `strip-ansi-code`. |
| `vael-freebsd` | Yes | Both `vael:freebsd/*` modules (`jails`, `rc`; native-only). |
| `vael-fs` | Yes | `vael:fs` async-first filesystem ops with `*Sync` counterparts and `vael:fs/acl` ACL ops (`vaeljs-std/fs`). |
| `vael-html` | Yes | `vael:html` synchronous HTML5 parser, CSS selector queries, and DOM manipulation (Wasm-compatible). |
| `vael-linux` | Yes | All 4 `vael:linux/*` modules (`keyring`, `libsecret`, `mounts`, `systemd`; native-only). |
| `vael-os` | Yes | `vael:os` (pure constants), `vael:os/dirs`, and native-only host `vael:os/{release,user,signals,sysinfo,proc}`. |
| `vael-os-facades` | Yes | Cross-platform `vael:os/keyring` and `vael:os/service` facades (native-only). |
| `vael-path` | Yes | `vael:path` lexical POSIX/Win32 paths (`vaeljs-builtins/path`). |
| `vael-resilience` | Yes | `vael:resilience` and `vael:resilience/http` policies, breakers, limiters, and retry (implies `vael-error`, `vael-results`, `vael-concurrency`). |
| `vael-results` | Yes | `vael:results` anti-Thenable `Result` (`Ok`/`Fail`), `gen`/`step`, and `tryCatch` (implies `vael-error`). |
| `vael-slices` | Yes | `vael:slices` live Array/TypedArray/CharSlice views (implies `vael-chars`). |
| `vael-ssh` | Yes | `vael:ssh` async (`connect`, `exec`, `close`, `sftp.*`) and `*Sync` ops via `vaeljs-std/ssh`. |
| `vael-strings` | Yes | `vael:strings` Unicode 16.0 case-folded search and trimming (`vaeljs-builtins/strings`). |
| `vael-template` | Yes | `vael:template` Go `text/template` + Sprig (`vaeljs-std/template`). |
| `vael-test` | Yes | `vael:test` registration runner and `Runtime::run_tests`. |
| `vael-uuid` | Yes | `vael:uuid`, `vael:uuid/v4`, `vael:uuid/v7` CSPRNG UUIDs (`vaeljs-builtins/uuid`). |
| `vael-win32-pe` | Yes | Pure-Rust `vael:win32/pe` PE `VS_VERSIONINFO` byte parser (Wasm-compatible). |
| `vael-win32` | Yes | All 8 `vael:win32/*` modules (`pe` + 7 native-only Windows host modules). |
| `vael-otel` | No | Opt-in native OTLP/HTTP `vael:otel` exporter (zero Tokio/V8; requires timers and `vael-crypto`; never default). |
| `node-compat` | Yes | Node builtins including native TCP, TLS, DNS, HTTP/1.1, and the `node:http2` API surface (`node:net`, `node:tls`, `node:dns`, `node:dns/promises`, `node:http`, `node:https`, `node:http2`). The `node-http2` feature adds the real HTTP/2 wire transport. Also enables default Web/WinterCG globals. |
| `node-ffi` | Yes | Native `node:ffi` C ABI bridge backed by `vaeljs-ffi` (`libloading` + `libffi`; implies `node-compat`; native only). |
| `node-http2` | Yes | Zero-Tokio `simoom-h2 0.2.0` client/server wire transport for `node:http2` (h2c, TLS ALPN, `allowHTTP1`, extended CONNECT; implies `node-compat`; native only). |
| `node-quic` | Yes | Transport-only Phase 1 `node:quic` on the shared sans-I/O `quinn-proto` engine (implies `node-compat`; native only). |
| `node-sqlite` | Yes | Zero-Tokio synchronous `node:sqlite` backed by `vaeljs-sqlite` (implies `node-compat`; native only). |
| `typescript` | Yes | Erasable `.ts`/`.mts`/`.vts` stripping (`vaeljs-module-policy/typescript` / `deno_ast`). |
| `remote` | Yes | Blocking `https:`, `gh:`/`github:`, and `jsr:` module loading (`vaeljs-remote`). |
| `npm` | Yes | `npm:`, `package.json`, `vael.lock` v2 CAS resolution (`vaeljs-npm/network`; implies `remote`). |
| `manifest` | No | `vaeljs-manifest` `ImportResolver` integration (`Runtime::with_import_resolver`). |
| `virtual-fs` | No | Bounded in-memory virtual filesystem (`RuntimeOptions::with_virtual_fs`). |
| `tokio-reactor` | No | Opt-in Tokio async host reactor (`RuntimeOptions::with_tokio_handle`) on non-`wasm32` targets. |
| `vael-db` | No | Opt-in `vael:db` & `vael:db/migrate` SQLite support (implies `tokio-reactor`). |
| `vael-db-postgres` | No | Opt-in PostgreSQL driver for `vael:db` (implies `vael-db`). |
| `vael-db-mysql` | No | Opt-in MySQL driver for `vael:db` (implies `vael-db`). |
| `vael-db-mariadb` | No | Opt-in MariaDB driver for `vael:db` (implies `vael-db`). |
| `vael-db-mssql` | No | Opt-in SQL Server driver for `vael:db` (implies `vael-db`). |
| `vael-db-all` | No | Enables all five SQL drivers (`sqlite`, `postgres`, `mysql`, `mariadb`, `mssql`). |
| `test-support` | No | Test-only hooks (`vaeljs_lite_core::test_support`); never enabled in normal builds. |

## Wasm (`wasm32`) Compatibility

For the full cross-engine matrix, see [`../EMBEDDING.md`](../EMBEDDING.md#5-explicit-wasm-wasm32-unknown-unknown-compatibility-matrix).

| Capability | QuickJS Native Default (Zero Tokio) | QuickJS Native + `tokio-reactor` / `vael-db-all` | `wasm32-unknown-unknown` (e.g. `vaeljs-playground-wasm`) |
| --- | :---: | :---: | :---: |
| `HostModule` (`with_sync_fn`, `with_esm_wrapper`, `allow_override_builtin`) | Yes | Yes | Yes |
| Multi-turn sessions (`load_source`, `call_export`, `JsFunctionHandle`) | Yes | Yes | Yes |
| `HostModule::with_async_fn` | Yes (`HostReactor`) | Yes (Tokio handle) | Ready-only (`Poll::Pending` rejects) |
| `with_stdout` / `with_stderr` / `with_force_tty` | Yes | Yes | Yes |
| `with_memory_limit` / `with_interrupt_budget` / `with_max_stack_size` | Yes | Yes | Yes (`256 KiB` stack cap) |
| `virtual-fs` (`with_virtual_fs`, in-memory `vael:fs`) | Yes | Yes | Yes (physical FS disabled) |
| 32 Wasm-compatible `vael:*` modules (`ansi`, `assert`, `chars`, `concurrency`, `console`, `crypto` sync, `darwin/plist`, `dotenv`, `env` [in-memory store, no `$(cmd)`], `error`, `fmt/*`, `html`, `os` [constants], `os/dirs`, `path`, `resilience/*`, `results`, `slices`, `strings`, `template` [hermetic], `test`, `uuid/*`, VFS `fs`, `win32/pe`) | Yes | Yes | Yes |
| Native-only host OS & I/O (`timers`, `vael:{fs/acl,exec,fetch,ssh,archive}`, `vael:os/{release,user,signals,sysinfo,proc,service,keyring}`, host `win32/*`/`unix/*`/`linux/*`/`darwin/*`/`freebsd/*`, `node:*`) | Yes | Yes | **No** |
| `tokio-reactor` / `with_tokio_handle` / `vael:db*` | Off by default | Yes | **Compiled out** |

## Limitations

* **Native UDP:** `node:dgram` works without Tokio when `node-compat` is enabled. Its reactor-owned driver is not available on `wasm32` or in `virtual-fs` mode.
* **Native networking:** `node:net`, `node:tls`, `node:dns`, `node:dns/promises`, `node:http`, `node:https`, and `node:http2` use standard-library sockets and verified rustls TLS 1.2/1.3, without Tokio. The default `node-http2` feature installs the zero-Tokio `simoom-h2 0.2.0` client and server, including h2c, TLS ALPN, `allowHTTP1` fallback, RFC 8441 extended CONNECT, 1xx responses, trailers, and bounded Rapid Reset defenses. Without that feature the exports remain but transport entry points report `ERR_NOT_IMPLEMENTED`. `simoom-hpack 0.2.0` guarantees never-indexed HPACK encoding only for `authorization`, `proxy-authorization`, `cookie`, and `set-cookie`; other names marked with `http2.sensitiveHeaders` are sent as ordinary literals. Networking is omitted on Wasm and denied in virtual-FS mode. TCP listens accept numeric IPs and `localhost`; Unix IPC, outgoing local bind, `ipv6Only`, custom cipher lists and insecure client verification are not supported. Backlog and TCP keepalive options do not configure OS socket settings. Normal shutdown joins dial and resolver threads; a stalled OS hostname lookup can delay shutdown even after its JavaScript promise times out.
* **V8-only modules are absent:** `vael:age`, `vael:amqp`, `vael:cron`, `vael:http`, `vael:nats`, `vael:redis`. `node:sqlite` runs on both engines (native only). `node:async_hooks`, `node:readline`, `node:readline/promises`, and `node:worker_threads` are available on both engines; Lite async-local context is not guaranteed across native `async`/`await`. `vael:db` / `vael:db/migrate` require opting into `vael-db`..`vael-db-all`.
* **Zero Tokio, zero V8, zero Hyper by default:** No HTTP server (`vael:http`) or broker clients (`vael:{redis,nats,amqp}`). Default native builds use the zero-Tokio `HostReactor` + `WorkerPool` + `TimerQueue`; `wasm32` and builds without `timers` reject timer calls with `VAEL_CONCURRENCY_NO_TIMER` / `VAEL_TEST_NO_TIMER`.
* **Native QUIC:** `node:quic` (default `node-quic` feature, native only) drives the shared sans-I/O `quinn-proto 0.11.19` engine over `HostReactor` with one blocking receiver thread per endpoint and a command/timer driver, with zero Tokio and no `quinn-udp`. It exposes transport-only bidi/uni streams, RFC 9221 datagrams, ALPN, PEM `certs`/`keys`/`ca`, fail-closed `rejectUnauthorized`, `reno`/`cubic`/`bbr`, bounded endpoints/sessions/streams/buffers, and `ref()`/`unref()`. `--no-default-features` (with or without `node-compat`) and `wasm32` omit `quinn-proto`.

* **No non-erasable TypeScript, JSX, or type checking:** `enum`, `namespace`, parameter properties, `.tsx`, `.jsx`, `.cts`, and `.d.ts` are rejected.
* **Feature selection is not a sandbox:** Cargo features unify additively across the dependency graph; host calls run with the process's authority unless isolated with `virtual-fs` (or a `wasm32` Web Worker sandbox).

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

`vael:fs` provides async-first I/O and `*Sync` counterparts, including `rm`/`rmSync`, `readdir`/`readdirSync`, `FsFile`, `walk`, `expandGlob`, `writeFileAtomic`/`writeFileAtomicSync`, and the `isNotFoundError`, `isAlreadyExistsError`, and `isPermissionDeniedError` predicates. The wasm32 virtual filesystem exposes the same API, with unsupported native capabilities reported as errors.
