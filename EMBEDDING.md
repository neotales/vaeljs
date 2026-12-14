# Embedding VaelJS in Rust

VaelJS exposes two embeddable ECMAScript / erasable TypeScript runtimes that share one engine-neutral **Embedder Host Plugin API** (`vaeljs_module_policy::host`), one module policy (`vaeljs-module-policy`), and one built-in specification (`vaeljs-builtins`, `vaeljs-std`, `vaeljs-node-core`):

* **`vaeljs-core`** — V8 (`deno_core 0.413.0`) + internal Tokio & Hyper drivers (native-only).
* **`vaeljs-lite-core`** — QuickJS-NG (`vaeljs-rquickjs-core 0.0.0-alpha.0`) with a zero-Tokio default `HostReactor`, opt-in `tokio-reactor` / `vael-db*` features, `virtual-fs`, and `wasm32-unknown-unknown` support.

Host plugins written against `HostModule`, `HostValue`, `HostError`, `HostMarshalLimits`, and `JsFunctionHandle` compile identically against either runtime crate with zero `deno_core`, `v8`, or `rquickjs` imports in your application.

---

## 1. Choosing an Embedding Profile

| Dimension | `vaeljs-core` (V8 Native) | `vaeljs-lite-core` Default (QuickJS Zero-Tokio) | `vaeljs-lite-core` + `tokio-reactor` / `vael-db-all` | `vaeljs-lite-core` (`wasm32-unknown-unknown`) |
| :--- | :--- | :--- | :--- | :--- |
| **JS Engine** | V8 (`deno_core 0.413.0`) | QuickJS-NG (`vaeljs-rquickjs-core 0.0.0-alpha.0`) | QuickJS-NG (`vaeljs-rquickjs-core 0.0.0-alpha.0`) | QuickJS-NG (`vaeljs-rquickjs-core 0.0.0-alpha.0`) |
| **`Vael.engine`** | `"vael"` | `"vael-lite"` | `"vael-lite"` | `"vael-lite"` |
| **Tokio Dependency** | Always (internal `driver` + `ops` Tokio runtimes) | **Zero Tokio** (`HostReactor` + `Condvar` + `WorkerPool`) | **Opt-in Tokio** (`RuntimeOptions::with_tokio_handle` or lazy runtime) | **Zero Tokio** (`tokio` compiled out) |
| **Default Built-ins** | `69 vael:*` + `53 node:*` (`122` default; `125` with opt-in messaging) | `64 vael:*` + `53 node:*` (`117` default; `115` without `timers`) | `117` default (`64 vael:*` + `53 node:*`) + `vael:db` & `vael:db/migrate` (`119` total; `sqlite`..`all`) | Up to `32` pure/VFS `vael:*` modules (see [Wasm Matrix](#5-explicit-wasm-wasm32-unknown-unknown-compatibility-matrix)) |
| **HTTP Server / Brokers** | `vael:http` (`hyper`), opt-in `vael:{redis,nats,amqp}` | Absent (use V8 or host plugins) | Absent (use V8 or host plugins) | Absent |
| **Memory Bounds** | `with_memory_limit` (8 MiB floor, V8 heap + 4 MiB grace) | Exact `js_malloc` (`64 KiB` floor) + `with_max_stack_size` | Exact `js_malloc` (`64 KiB` floor) + `with_max_stack_size` | Exact `js_malloc` + `256 KiB` Wasm stack cap |
| **Loop Budget** | Process / host supervision | `with_interrupt_budget(ticks)` (VM opcode poll counter) | `with_interrupt_budget(ticks)` (VM opcode poll counter) | `with_interrupt_budget(ticks)` |
| **Best Fit** | Full Node/HTTP/DB parity, JIT throughput, messaging brokers | Small CLI/embedded automation, zero-Tokio footprint | Tokio apps embedding QuickJS with shared runtime + `vael:db` | Browser / Wasm sandboxes (`vaeljs-playground-wasm`) |

---

## 2. Shared Embedder Host Plugin API

All host plugin types live in [`vaeljs-module-policy`](vaeljs-module-policy/README.md) (`vaeljs_module_policy::host`, `#![forbid(unsafe_code)]`, zero external dependencies) and are re-exported identically at the crate root and `::host` module of both `vaeljs_core` and `vaeljs_lite_core`:

* `HostModule` — declarative ESM module builder (`new`, `with_sync_fn`, `with_async_fn`, `with_esm_wrapper`, `allow_override_builtin`).
* `HostValue` & `HostBigInt` — engine-neutral value boundary.
* `HostError` — structured JS error (`Error`, `VaelError`, `TypeError`, `RangeError`) with optional `code` and `meta`.
* `HostCallContext` — invocation metadata (`module_specifier()`, `op_name()`, `marshal_limits()`).
* `HostMarshalLimits` — symmetric structural caps across JS ↔ Rust conversions.
* `JsFunctionHandle` — opaque non-zero token referencing a captured JS function inside one `Runtime`.
* `HostModuleValidationError` — specifier, op-name, duplicate, and built-in collision errors.

### 2.1 Defining Host Modules & ESM Wrappers

```rust,no_run
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
// Swap `vaeljs_core` <-> `vaeljs_lite_core` with zero changes to HostModule code:
use vaeljs_core::{HostError, HostModule, HostValue, JsFunctionHandle};

#[derive(Clone, Debug)]
struct TaskDef {
    name: String,
    run_cb: JsFunctionHandle,
}

fn build_tasks_module(tasks: Arc<Mutex<Vec<TaskDef>>>) -> HostModule {
    HostModule::new("vael:tasks")
        .with_sync_fn("registerTask", move |_ctx, args| {
            let Some(HostValue::Object(spec)) = args.into_iter().next() else {
                return Err(HostError::with_code("TASK_INVALID", "expected object"));
            };
            let Some(HostValue::String(name)) = spec.get("name").cloned() else {
                return Err(HostError::with_code("TASK_INVALID", "missing task.name"));
            };
            let Some(HostValue::Function(run_cb)) = spec.get("run").cloned() else {
                return Err(HostError::with_code("TASK_INVALID", "missing task.run"));
            };
            tasks.lock().unwrap().push(TaskDef { name, run_cb });
            Ok(HostValue::Undefined)
        })
        .with_async_fn("execTool", |ctx, args| {
            let op = ctx.op_name().to_owned();
            async move {
                let cmd = args
                    .first()
                    .and_then(HostValue::as_str)
                    .ok_or_else(|| HostError::type_error(format!("{op} requires a string")))?;
                let mut out = BTreeMap::new();
                out.insert("cmd".to_owned(), HostValue::String(cmd.to_owned()));
                out.insert("code".to_owned(), HostValue::Int(0));
                Ok(HostValue::Object(out))
            }
        })
        .with_esm_wrapper(
            r#"
            import * as native from "vael-host-native:vael:tasks";

            export function defineTask(spec) {
                native.registerTask(spec);
            }

            export async function runTool(cmd) {
                return await native.execTool(cmd);
            }
            "#,
        )
}
```

Key registration rules enforced by `vaeljs_module_policy::host::validate_host_modules`:

* **Specifier validation:** Accepts `vael:<name>` (lowercase `[a-z0-9-]+` segments) or custom `<scheme>:<path>` (such as `"hearth:tools"`). Reserved schemes (`file:`, `http:`, `https:`, `data:`, `blob:`, `npm:`, `jsr:`, `gh:`, `github:`, `node:`, and `vael-host-native:`) are rejected.
* **Built-in discovery:** `Vael.getBuiltInModulesList()` lists the canonical built-in specifiers enabled in the current runtime. `Vael.getBuiltInModule("node:fs")` returns the same value as the default import and `process.getBuiltinModule("node:fs")` when enabled. Bare names, blocked built-ins, and `node:*` specifiers with Node compatibility disabled return `undefined`.
* **Internal bridge isolation:** `"vael-host-native:<specifier>"` is resolvable **only** by the `with_esm_wrapper` module for `<specifier>`. User scripts or third-party imports attempting to import `vael-host-native:*` fail closed.
* **Fail-closed built-in overrides:** Registering a `HostModule` whose specifier collides with an active built-in (for example `"vael:cron"`) fails runtime construction (`Error::HostModule(HostModuleValidationError::BuiltinCollision { .. })`) unless `.allow_override_builtin(true)` is set explicitly.
* **`Vael` introspection parity:** Canonical `vael:*` host modules (including overridden built-ins) appear in `Vael.getBuiltInModulesList()` and `Vael.getBuiltInModule(specifier)`. Custom non-`vael:` schemes (such as `"hearth:tools"`) remain importable via ESM `import` while staying excluded from `Vael.getBuiltInModulesList()`.

### 2.2 `HostValue`, `HostBigInt`, `HostError`, and `HostMarshalLimits`

| `HostValue` Variant | JS Representation | Boundary Rules & Limits |
| :--- | :--- | :--- |
| `Undefined` / `Null` | `undefined` / `null` | Distinguishes omitted optional properties from `null`. |
| `Bool(bool)` | `boolean` | Exact. |
| `Int(i64)` | `number` | JS integers in `±(2^53 - 1)` (`HostValue::MAX_SAFE_INTEGER`) marshal as `Int`. Rust `Int` outside `±(2^53 - 1)` fails marshaling rather than silently losing precision; use `BigInt`. |
| `Float(f64)` | `number` | Non-integer finite floats, `NaN`, `±Infinity`, and out-of-range integers. |
| `BigInt(HostBigInt)` | `bigint` | Canonical signed decimal representation (`HostBigInt::from_i64`, `from_u64`, `from_i128`, `from_u128`, `parse_decimal`). Capped at 1,024 decimal digits across the boundary. |
| `String(String)` | `string` | UTF-8 string counted toward `max_bytes`. |
| `Bytes(Vec<u8>)` | `Uint8Array` | Accepts `Uint8Array` / `ArrayBuffer` (excluding `SharedArrayBuffer` and detached buffers) on JS → Rust; fresh `Uint8Array` copy on Rust → JS. |
| `Array(Vec<HostValue>)` | `Array` | Dense indexed elements `0..len` (missing holes become `Undefined`). |
| `Object(BTreeMap<String, HostValue>)` | Plain `Object` | Reads own enumerable data properties only. **Rejects `Proxy` objects, own accessor descriptors (`get`/`set`), and cycles** so marshaling never invokes untrusted JS traps or getters. |
| `Function(JsFunctionHandle)` | `Function` | Captures JS function into the runtime's callback registry (`max_captured_functions`) or resolves an active handle back to JS. Fails if released or from another `Runtime`. |

`HostMarshalLimits` defaults:

* `max_depth`: `64`
* `max_values`: `65_536`
* `max_bytes`: `16 * 1024 * 1024` (16 MiB)
* `max_object_keys`: `16_384`
* `max_captured_functions`: `65_536`

`HostError` conversions:

* `HostError::new("msg")` → JS `Error`
* `HostError::with_code("CODE", "msg")` → JS `Error` with `err.name = "VaelError"` and `err.code = "CODE"` (matching `hasCode` / `formatError` from `"vael:error"`)
* `HostError::type_error("msg")` / `HostError::range_error("msg")` → JS `TypeError` / `RangeError`
* `.with_name(...)`, `.with_meta(...)`, `.with_meta_entry(k, v)` → sets `err.name` and `err.meta`

### 2.3 Multi-Turn Sessions, Callback Invocation, and Re-Entrancy Safety

Both `vaeljs_core::Runtime` and `vaeljs_lite_core::Runtime` preserve single-shot execution (`run_file`, `run_url`, `run_source`, `run_tests`) and expose matching multi-turn session methods:

* `load_file(&mut self, path)` / `load_file_async(&mut self, path)` -> `Result<LoadedModule, Error>`
* `load_source(&mut self, name, source)` / `load_source_async(&mut self, name, source)` -> `Result<LoadedModule, Error>`
* `call_function(&mut self, handle: JsFunctionHandle, args: Vec<HostValue>)` / `call_function_async(...)` -> `Result<HostValue, Error>`
* `call_export(&mut self, module: &LoadedModule, export_name: &str, args: Vec<HostValue>)` / `call_export_async(...)` -> `Result<HostValue, Error>`
* `release_function(&mut self, handle: JsFunctionHandle) -> bool`
* `exit_code(&self) -> Option<i32>`

Single-shot (`run_*`) and multi-turn session (`load_*` / `call_*`) lifecycles are mutually exclusive on a given `Runtime`: calling `run_*` after `load_*` (or vice versa after `run_*`) returns `Error::RuntimeConsumed`.

**Borrow & re-entrancy invariants:**

1. `HostCallContext` deliberately omits `&mut Runtime` so synchronous host ops cannot re-enter JS while an engine frame/borrow is active.
2. When JS calls `await` on an async host op inside `call_function` or `call_function_async`, JS suspends cleanly at the `await` boundary, the runtime awaits the `Send + 'static` Rust future, and JS resumes once the Promise settles.
3. Calling a synchronous blocking method (`run_file`, `load_file`, `load_source`, `call_function`, `call_export`) from inside an active Tokio runtime returns `Error::BlockingInAsyncContext` — use its `*_async` counterpart with `.await`.

### 2.4 `RuntimeOptions` Stream & Resource Controls

Both crates share `with_host_module`, `with_host_modules`, `with_marshal_limits`, `with_stdout`, `with_stderr`, `with_force_tty`, and `with_memory_limit`:

* **Stream writer signature:**
  * Both `vaeljs_core::RuntimeOptions` and `vaeljs_lite_core::RuntimeOptions` share the exact same `with_stdout<W: io::Write + Send + 'static>(writer: Arc<Mutex<W>>)` and `with_stderr<W: io::Write + Send + 'static>(writer: Arc<Mutex<W>>)` signatures.
  * Both intercept `console`, `vael:test`, `vael:fmt`, `vael:stdio` (where enabled), and `node:process` / `node:console`.
  * When a custom stdout/stderr sink is installed and `with_force_tty` is unset, TTY detection defaults to `false`.
* **Blocking stdin (`RuntimeOptions::with_stdin`):** Both native cores accept
  `Arc<Mutex<R>>` for `R: std::io::Read + Send + 'static` (Lite requires the
  default `vael-stdio` feature). The `vael:stdio` reader defaults to unavailable
  and is not inherited by workers. A read can block the realm indefinitely.
  Closing the JS wrapper retires it for all importers without closing the
  host reader. Do not supply input the realm or its imports should not read.
* **V8 vs QuickJS memory limit caveats:**
  * **`vaeljs-core` (`with_memory_limit`):** Bounds V8's managed JS heap (`heap_limits`) with a **non-aborting** `near_heap_limit_callback` (+4 MiB emergency unwind grace) that terminates JS execution and returns `Error::MemoryLimitExceeded`. Values below **8 MiB** are clamped up to 8 MiB so V8 snapshots can initialize. Does **not** account for Rust heap allocations inside host ops or Tokio buffers; a single monolithic JS allocation much larger than `bytes + 4 MiB` (such as a huge `Uint8Array`) can still trigger V8's internal OOM handler before the callback fires.
  * **`vaeljs-lite-core` (`with_memory_limit`, `with_max_stack_size`, `with_interrupt_budget`):** QuickJS intercepts every `js_malloc` allocation byte-accurately down to a **64 KiB** floor, enforces deterministic VM stack bounds (`16 KiB` floor; `256 KiB` cap on `wasm32`), and supports `with_interrupt_budget(ticks)` for deterministic loop bounding without OS timer threads.

---

## 3. Opt-In Tokio & `vael:db` Hooks on `vaeljs-lite-core`

By default, `vaeljs-lite-core` and the `vjs-lite` CLI compile with **zero Tokio** (`HostReactor` + `std::sync::{Mutex, Condvar}` + bounded `WorkerPool` + zero-Tokio `TimerQueue`). This preserves `vjs-lite`'s small footprint and `Engine Graph Isolation` CI guarantees while still supporting full async `vael:fetch`, `vael:ssh`, `vael:archive`, `vael:crypto`, `vael:exec`, `vael:test { timeout }`, and async `node:*` modules.

Embedders that already run on Tokio or want `vael:db` / `vael:db/migrate` on QuickJS can opt in via off-by-default Cargo features on `vaeljs-lite-core` (all automatically compiled out on `wasm32`):

| Feature | Implies | What It Enables on Non-`wasm32` Targets |
| :--- | :--- | :--- |
| `tokio-reactor` | `dep:tokio` | `RuntimeOptions::with_tokio_handle(tokio::runtime::Handle)` and Tokio-backed async `HostModule` dispatch (`HostReactor`). |
| `vael-db` | `tokio-reactor`, `vaeljs-dbapi` (`sqlite`), `vaeljs-builtins/db` | `vael:db` (`openSqlite`, `open({ driver: "sqlite", ... })`) and `vael:db/migrate`. |
| `vael-db-postgres` | `vael-db`, `vaeljs-dbapi/postgres` | Adds PostgreSQL driver to `vael:db`. |
| `vael-db-mysql` | `vael-db`, `vaeljs-dbapi/mysql` | Adds MySQL driver to `vael:db`. |
| `vael-db-mariadb` | `vael-db`, `vaeljs-dbapi/mariadb` | Adds MariaDB driver to `vael:db`. |
| `vael-db-mssql` | `vael-db`, `vaeljs-dbapi/mssql` | Adds Microsoft SQL Server driver to `vael:db`. |
| `vael-db-all` | All 5 SQL drivers | Enables SQLite + PostgreSQL + MySQL + MariaDB + MSSQL on `vael:db`. |

```toml
[dependencies]
tokio = { version = "1", features = ["rt-multi-thread", "macros"] }
vaeljs-lite-core = { version = "0.0.0-alpha.18", features = ["vael-db-all"] }
```

```rust,ignore
use vaeljs_lite_core::{HostModule, HostValue, Runtime, RuntimeOptions};

async fn run_with_shared_tokio() -> Result<(), vaeljs_lite_core::Error> {
    let handle = tokio::runtime::Handle::current();

    let host_mod = HostModule::new("hearth:tools").with_async_fn("pingAsync", |_ctx, _args| async {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        Ok(HostValue::String("pong".to_owned()))
    });

    let opts = RuntimeOptions::new()
        .with_tokio_handle(handle)
        .with_host_module(host_mod);

    let mut rt = Runtime::with_options(opts)?;
    let loaded = rt
        .load_source_async(
            "main.ts",
            r#"
            import { pingAsync } from "hearth:tools";
            import { openSqlite } from "vael:db";

            export async function run(): Promise<string> {
                const db = await openSqlite(":memory:");
                const rows = await db.query("SELECT 1 AS n");
                await db.close();
                return `${await pingAsync()}:${rows[0].n}`;
            }
            "#,
        )
        .await?;

    let result = rt.call_export_async(&loaded, "run", vec![]).await?;
    assert_eq!(result, HostValue::String("pong:1".to_owned()));
    Ok(())
}
```

When `tokio-reactor` is enabled and `with_tokio_handle(...)` is **not** called, `vaeljs-lite-core` lazily creates a single internal Tokio runtime for `vael:db` and async `HostModule` futures; passing `with_tokio_handle(Handle::current())` avoids spawning any extra Tokio runtime.

---

## 4. Standalone Examples

Unshipped standalone examples live under `examples/` (excluded from the root Cargo workspace and `publish = false`):

* **`examples/embed-v8/`** (`cargo run --manifest-path examples/embed-v8/Cargo.toml`): Vaelhearth-inspired task runner embedding `vaeljs-core` (V8) from plain synchronous `fn main()`, demonstrating `HostModule` (`vael:tasks` with ESM wrapper, `vael:tools` sync + async ops, `vael:cron` built-in override), `JsFunctionHandle` capture/call/release, `with_stdout`/`with_stderr`, `with_memory_limit`, and `vael:db` inside `tasks.ts`.
* **`examples/embed-lite-tokio/`**: Standalone example targeting `vaeljs-lite-core` with `tokio-reactor` / `vael-db-all` and `RuntimeOptions::with_tokio_handle`.

---

## 5. Explicit Wasm (`wasm32-unknown-unknown`) Compatibility Matrix

| Capability / Feature | `vaeljs-core` (V8 Native) | `vaeljs-lite-core` (QuickJS Native Default — Zero Tokio) | `vaeljs-lite-core` (QuickJS Native + `tokio-reactor` / `vael-db-all`) | `vaeljs-lite-core` (`wasm32-unknown-unknown`, e.g. `vaeljs-playground-wasm`) | Notes & Constraints |
| :--- | :---: | :---: | :---: | :---: | :--- |
| **`HostModule` + `with_sync_fn`** | Yes | Yes | Yes | Yes | Pure sync host ops work on all targets, including browser Wasm. |
| **`HostModule::with_esm_wrapper` & `vael-host-native:*`** | Yes | Yes | Yes | Yes | ESM wrappers and `vael:error` integration work identically. |
| **`HostModule::allow_override_builtin(true)`** | Yes | Yes | Yes | Yes | Opt-in built-in overrides work uniformly. |
| **Multi-turn session (`load_source`, `call_export`)** | Yes | Yes | Yes | Yes | Keep a QuickJS VM open across calls in browser Wasm or native hosts. |
| **`HostValue::Function(JsFunctionHandle)` + `call_function`** | Yes | Yes | Yes | Yes | Callback capture, invocation, and `release_function` work on Wasm. |
| **`HostModule::with_async_fn`** | Yes | Yes (`HostReactor` / `WorkerPool`) | Yes (Tokio handle) | **Ready-only** | On `wasm32`, futures that return `Poll::Ready` on initial poll succeed; futures that suspend (`Poll::Pending`) reject because Wasm has no Tokio/OS threads. |
| **`tokio-reactor` / `RuntimeOptions::with_tokio_handle`** | N/A (always Tokio) | Off by default | Yes | **Compiled out** | `tokio` and `vaeljs-dbapi` sit behind `[target.'cfg(not(target_arch = "wasm32"))']`. |
| **`with_stdout` / `with_stderr` / `with_force_tty`** | Yes | Yes | Yes | Yes | Used by `vaeljs-playground-wasm` for in-browser output capture. |
| **`with_memory_limit`** | Yes (8 MiB floor, caveats) | Yes (exact `js_malloc`) | Yes (exact `js_malloc`) | Yes (exact `js_malloc`) | QuickJS bounds every allocation down to 64 KiB; V8 has an 8 MiB floor and monolithic allocation caveat. |
| **`with_interrupt_budget` / `with_max_stack_size`** | No | Yes | Yes | Yes (256 KiB stack cap) | Deterministic loop/recursion protection without OS threads on `wasm32`. |
| **`load_file` / `run_file` / `virtual-fs`** | Physical FS only | Physical FS + `virtual-fs` | Physical FS + `virtual-fs` | **`virtual-fs` only** | Physical `std::fs` is unavailable on `wasm32`; `with_virtual_fs` runs `vael:fs` in memory. |
| **32 Wasm-compatible `vael:*` modules** (`ansi`, `assert`, `chars`, `concurrency`, `console`, `crypto` sync, `darwin/plist` [pure byte codec], `dotenv`, `env` [in-memory store, no `$(cmd)`], `error`, `fmt` + 5 subpaths, `fs` via `virtual-fs`, `html`, `os` [pure constants], `os/dirs` [pure path/env resolution], `path`, `resilience`, `resilience/http`, `results`, `slices`, `strings`, `template` [hermetic], `test`, `uuid`, `uuid/v4`, `uuid/v7`, `win32/pe` [pure byte parser]) | Yes | Yes | Yes | Yes | Matches `vaeljs-playground-wasm` (`timers`/`vael:test { timeout }` fail deterministically without native threads; `darwin/plist` FS helpers and `env` `$(cmd)` reject with `VAEL_UNSUPPORTED_PLATFORM`). |
| **Native-only host OS & platform built-ins** (`vael:os/{release,user,signals,sysinfo,proc,service,keyring}`, `vael:win32/{accounts,cred,env,registry,scheduler,service,shortcut}`, `vael:unix/*`, `vael:linux/*`, `vael:darwin/{keychain,launchd}`, `vael:freebsd/*`) | Yes | Yes | Yes | **No** | Host OS probes, user/group lookups, signal hooks, system services, keyrings, registries, jails, and systemd/launchd are compiled out on `wasm32-unknown-unknown` (`not(target_arch = "wasm32")`). |
| **Native I/O built-ins** (`timers`, `vael:fs` host, `vael:fs/acl`, `vael:exec`, `vael:fetch`, `vael:ssh`, `vael:stdio`, `vael:archive`, `vael:keepass`) | Yes | Yes (feature-gated) | Yes | **No** | Native host I/O is unavailable on `wasm32-unknown-unknown`. |
| **`node:*` compatibility (`node-compat`)** | Yes (`53` modules) | Yes (`53` modules; `51` without `timers`) | Yes (`53` modules; `51` without `timers`) | **`node:sea` only** (when `node-compat` is built) | `vaeljs-node-core` requires native OS/filesystem/process surfaces (`node:http2` has no wire transport on Lite); `node:repl` is excluded on `wasm32` with `node:vm`; `node:ffi` and `node:sqlite` are native-only. |
| **`vael:db` & `vael:db/migrate`** | Yes (`sqlite`..`all`) | Off (zero-Tokio default) | Yes (`vael-db`..`vael-db-all`) | **No** | Requires Tokio + SQLite/network drivers; compiled out on `wasm32`. |
| **Native-only V8 modules** (`vael:age`, `vael:cron`, `vael:http`, `vael:{redis,nats,amqp}`, `node:http2` wire transport) | Yes | No | No | **No** | Require V8, Tokio, Hyper, `h2`, or `vaeljs-messaging-core`. |
| **Dependencies (`tokio`, `deno_core`, `v8`)** | Tokio + V8 | **0 Tokio, 0 V8** | **Opt-in Tokio, 0 V8** | **0 Tokio, 0 V8** | Preserves `vjs-lite` and Wasm isolation invariants. |

`vael:fs` provides async-first I/O and `*Sync` counterparts, including `rm`/`rmSync`, `readdir`/`readdirSync`, `FsFile`, `walk`, `expandGlob`, `writeFileAtomic`/`writeFileAtomicSync`, and the `isNotFoundError`, `isAlreadyExistsError`, and `isPermissionDeniedError` predicates. The wasm32 virtual filesystem exposes the same API, with unsupported native capabilities reported as errors.
