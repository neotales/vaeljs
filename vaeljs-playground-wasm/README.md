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
* `run_playground(requestJson: string): string` — executes an entry module inside a bounded virtual filesystem (`16 MiB` default heap clamped to `1 MiB..=32 MiB`, `256 KiB` stack, `5,000` default interrupt poll budget clamped to `10..=50,000`, `4 MiB` max request, `128` max files, `512 KiB` per-stream stdout/stderr cap).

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
