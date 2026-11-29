# vaeljs-playground-wasm

Standalone `wasm-bindgen` WebAssembly package wrapping `vaeljs-lite-core` with the bounded in-memory `virtual-fs` sandbox for in-browser VaelJS playground execution.

It is intentionally excluded from the root Cargo workspace (`Cargo.toml`) so the root `Cargo.lock`, V8 crates, and `vaeljs-lite` CLI keep zero `wasm-bindgen` or browser dependencies.

## Build & Package

```sh
# 1. Build the release Wasm binary
cargo build --manifest-path vaeljs-playground-wasm/Cargo.toml \
  --target wasm32-unknown-unknown --release

# 2. Generate web ESM bindings into pkg/ (gitignored)
wasm-bindgen --target web \
  --out-dir vaeljs-playground-wasm/pkg \
  vaeljs-playground-wasm/target/wasm32-unknown-unknown/release/vaeljs_playground_wasm.wasm
```

## Test & Smoke Verification

```sh
# Native unit tests
cargo test --manifest-path vaeljs-playground-wasm/Cargo.toml

# Wasm target lint
cargo clippy --manifest-path vaeljs-playground-wasm/Cargo.toml \
  --target wasm32-unknown-unknown -- -D warnings

# Real compiled Wasm smoke tests (Node.js / Bun)
node vaeljs-playground-wasm/smoke.mjs
bun vaeljs-playground-wasm/smoke.mjs
```

## Exported Wasm API

* `playground_info(): string` — returns JSON `{ engine, target, modules }`.
* `run_playground(requestJson: string): string` — executes an entry module inside a bounded virtual filesystem (`16 MiB` default heap clamped to `1 MiB..=32 MiB`, `256 KiB` QuickJS VM stack, `5,000` default interrupt poll budget clamped to `10..=50,000`, `4 MiB` max request, `128` max files, `16 KiB` per-file `.ts`/`.mts` TypeScript ceiling, `512 KiB` per-stream stdout/stderr cap).

### Structural Wasm Stack Safety & Web Worker Isolation

* **16 MiB Wasm Shadow Stack:** `vaeljs-playground-wasm/.cargo/config.toml` and `vaeljs-playground-wasm/build.rs` pass `-zstack-size=16777216` to the `wasm32-unknown-unknown` linker, expanding the linear-memory shadow stack from `1 MiB` to `16 MiB` (practically zero bytes added to the `.wasm` binary) while keeping QuickJS's `256 KiB` `set_max_stack_size` far below `stack_top`.
* **16 KiB TypeScript File Ceiling (`MAX_PLAYGROUND_TS_FILE_BYTES`):** TypeScript `.ts`/`.mts` modules are capped at `16,384` bytes (`16 KiB`) both in `run_playground` preflight (`request.files`) and in `RuntimeOptions::with_max_ts_file_bytes` for runtime `vael:fs` dynamic imports. Because SWC's recursive-descent parser, type-stripper, and AST drop pass can consume at most 1 recursive stack frame per syntax token/byte (`<= 16,384` frames), worst-case recursion fits strictly within the `16 MiB` Wasm shadow stack with zero false-positive heuristic rejection of valid TypeScript. JavaScript (`.js`/`.mjs`) and non-TypeScript VFS files retain the `1 MiB` per-file / `4 MiB` total VFS limits.
* **Dedicated Web Worker Isolation (Browser Host Contract):** Browser integrations should instantiate and invoke `vaeljs-playground-wasm` inside a **Dedicated Web Worker** (`new Worker(..., { type: "module" })`). Even though all known DoS vectors (infinite loops, JS stack recursion, heap OOM, TypeScript AST depth, template amplification) are bounded in-process, isolating execution in a Dedicated Web Worker keeps the UI thread non-blocking and allows the host to `worker.terminate()` and recreate a fresh Wasm instance on timeout or unexpected trap.

### Request JSON

```json
{
  "entry": "/main.ts",
  "files": { "/main.ts": "console.log('hi');" },
  "mode": "run",
  "color": true,
  "memoryLimitBytes": 16777216,
  "interruptBudget": 5000
}
```

Unknown fields are rejected (`deny_unknown_fields`). `mode` defaults to `"run"` (`"run" | "test"`). `color` defaults to `true`.

### Response JSON

```json
{
  "ok": true,
  "stdout": "hi\n",
  "stderr": "",
  "error": null,
  "testReport": null,
  "files": { "/main.ts": "console.log('hi');" },
  "binaryFiles": []
}
```

`testReport` (populated in `"test"` mode) has `{ passed, failed, pending, unhandled, unsettled, total, results }`. `binaryFiles` lists paths of non-UTF-8 virtual files omitted from `files`.
