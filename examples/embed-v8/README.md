# Embedded V8 Example (`vaeljs-core`)

> **Unshipped local example** (`publish = false`, standalone `[workspace]`). This crate is not published to crates.io and is excluded from the root workspace default build.

A Vaelhearth-inspired task runner demonstrating how to embed `vaeljs-core` (V8) from plain synchronous Rust (`fn main()`) without adding `tokio` to the host application crate.

## What It Demonstrates

- **Sync session API from `fn main()`:** `Runtime::with_options`, `Runtime::load_file`, `Runtime::call_function`, and `Runtime::release_function` drive V8 and `vaeljs-core`'s internal Tokio runtime without requiring `tokio` in the embedder's `Cargo.toml`.
- **`HostModule` with ESM wrapper (`vael:tasks`):** Captures JS callback `JsFunctionHandle`s (`if`, `force`, `run`) into Rust `Arc<Mutex<Vec<TaskDef>>>` and exposes ergonomic `defineTask(...)`, `isEnv(...)`, `hasFlag(...)`, and `ctxLabel(...)` helpers.
- **Sync + async host ops (`vael:tools`):** Exposes synchronous `envInfo()` alongside asynchronous `installTool(name)` using a pure-`std` async delay future.
- **Explicit built-in override (`vael:cron`):** Uses `HostModule::new("vael:cron").allow_override_builtin(true)` to replace the built-in `vael:cron` module with a host-controlled `schedule(task, expr)` op.
- **Resource & stream controls (`RuntimeOptions`):** Redirects `stdout` / `stderr` via `.with_stdout(...)` / `.with_stderr(...)` and enforces a `128 MiB` V8 heap ceiling via `.with_memory_limit(...)`.
- **Erasable TypeScript + `vael:db` SQLite (`tasks.ts`):** Loads `tasks.ts` directly, evaluates `if`/`force` predicates, awaits async host ops and `openSqlite(":memory:")` queries inside `run(ctx)`, and releases all captured `JsFunctionHandle`s cleanly.

## Running & Testing

Run from the repository root:

```sh
cargo run --manifest-path examples/embed-v8/Cargo.toml
cargo test --manifest-path examples/embed-v8/Cargo.toml
```

Or pass a custom `.ts` / `.js` task script path:

```sh
cargo run --manifest-path examples/embed-v8/Cargo.toml -- path/to/tasks.ts
```

## Embedding Guide & Wasm Compatibility

See [`EMBEDDING.md`](../../EMBEDDING.md) and its Wasm compatibility matrix for full guidance on embedding VaelJS across targets:

- **V8 (`vaeljs-core`) is native-only** (requires V8, Tokio, and native platform threads/I/O).
- **For `wasm32` targets**, use [`vaeljs-lite-core`](../../vaeljs-lite-core/README.md) with synchronous `HostModule` ops and `virtual-fs` (see [`vaeljs-playground-wasm`](../../vaeljs-playground-wasm/README.md)).
