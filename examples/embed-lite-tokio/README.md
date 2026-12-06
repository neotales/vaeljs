# Embedded QuickJS + Tokio Example (`vaeljs-lite-core`)

> **Unshipped local example** (`publish = false`, standalone `[workspace]`). This crate is not published to crates.io and is excluded from the root workspace default build.

A Vaelhearth-inspired task runner demonstrating how an async Rust application on `tokio` can embed `vaeljs-lite-core` (QuickJS) and share its existing Tokio runtime handle without spawning a second Tokio runtime.

## What It Demonstrates

- **Shared Tokio handle (`tokio-reactor`):** `RuntimeOptions::new().with_tokio_handle(tokio::runtime::Handle::current())` shares the caller's `#[tokio::main]` runtime into QuickJS, paired with `Runtime::load_file_async`, `Runtime::call_function_async`, and `Runtime::release_function`.
- **`HostModule` with ESM wrapper (`vael:tasks`):** Captures JS callback `JsFunctionHandle`s (`if`, `force`, `run`) into Rust `Arc<Mutex<Vec<TaskDef>>>` and exports ergonomic `defineTask(...)`, `isEnv(...)`, `hasFlag(...)`, and `ctxLabel(...)` helpers.
- **Sync + Tokio async host ops (`vael:tools`):** Exposes synchronous `envInfo()` alongside asynchronous `installTool(name)` awaiting `tokio::time::sleep(...)` directly on the shared Tokio handle.
- **Custom host scheduler (`vael:cron`) & built-in override rules:** Registers `vael:cron` without an override flag (since `vael:cron` is not a compiled built-in on `vaeljs-lite-core`), while tests also verify fail-closed built-in collision rejection vs. explicit `.allow_override_builtin(true)` on a Lite built-in (`vael:os`).
- **Resource & stream controls (`RuntimeOptions`):** Redirects `stdout` / `stderr` via `.with_stdout(...)` / `.with_stderr(...)` and enforces a `64 MiB` QuickJS heap ceiling via `.with_memory_limit(...)`.
- **Erasable TypeScript + `vael:db` + `vael:results` (`tasks.ts`):** Loads `tasks.ts`, evaluates `if`/`force` predicates, composes tool results with `ok`/`gen` from `vael:results`, awaits `openSqlite(":memory:")` queries inside `run(ctx)`, and releases all captured `JsFunctionHandle`s cleanly.

## Opting In vs. Zero-Tokio Default

By default, `vaeljs-lite-core` compiles with **zero `tokio` and zero SQL drivers**. In `examples/embed-lite-tokio/Cargo.toml`, the host explicitly opts into:

- `tokio-reactor` — enables `RuntimeOptions::with_tokio_handle(...)` for shared Tokio async execution.
- `vael-db` — enables `vael:db` and `vael:db/migrate` with SQLite (implies `tokio-reactor`).
- `vael-db-all` (or individual `vael-db-postgres`, `vael-db-mysql`, `vael-db-mariadb`, `vael-db-mssql` features) — enables all 5 SQL drivers on `vael:db`.

## Running & Testing

Run from the repository root:

```sh
cargo run --manifest-path examples/embed-lite-tokio/Cargo.toml
cargo test --manifest-path examples/embed-lite-tokio/Cargo.toml
```

Or pass a custom `.ts` / `.js` task script path:

```sh
cargo run --manifest-path examples/embed-lite-tokio/Cargo.toml -- path/to/tasks.ts
```

## Wasm Compatibility Note

- **`tokio-reactor` and `vael-db` are native-only** (not supported on `wasm32` targets).
- **For `wasm32` targets**, use default `vaeljs-lite-core` (zero Tokio) with `virtual-fs` and synchronous `HostModule` ops (see [`vaeljs-playground-wasm`](../../vaeljs-playground-wasm/README.md)).
