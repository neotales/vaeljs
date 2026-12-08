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
* `run_playground(requestJson: string): string` — executes an entry module inside a bounded virtual filesystem (`16 MiB` default heap clamped to `1 MiB..=32 MiB`, `256 KiB` QuickJS VM stack, `5,000` default interrupt poll budget clamped to `10..=50,000`, `4 MiB` max request, `128` max files, `64 KiB` per-file `.ts`/`.mts`/`.vts` TypeScript ceiling, `512 KiB` per-stream stdout/stderr cap).

### Disposable Instance / Dedicated Web Worker Isolation Contract (Mandatory)

`vaeljs-playground-wasm` intentionally performs **no** heuristic regex/token pre-scan on TypeScript syntax (preventing desyncs and false positives on valid TypeScript). Instead, structural isolation combines bounded per-file size with fail-closed trap recovery:

1. **Why Deep TypeScript Can Trap Host Call Stacks:** `swc_ecma_parser` has no built-in AST nesting limit, and each Wasm call frame occupies native stack space on the host JS engine (V8/JSC typically provide ~1 MiB of native host call stack). Pathologically nested TypeScript (such as 1,000+ nested `((...))`, `Box<...>`, or chained arrows — even at `~2 KiB`, well below `64 KiB`) can trigger a catchable host `RangeError: Maximum call stack size exceeded` or `WebAssembly.RuntimeError` before touching Wasm's linear shadow stack.
2. **Mandatory Host Isolation Rule:** Browser and JS hosts **MUST** execute `run_playground` inside a **Dedicated Web Worker** (`new Worker(..., { type: "module" })`) or a disposable `WebAssembly.Instance`:
   * Wrap every `run_playground` invocation in `try { ... } catch (err)` catching `RangeError` and `WebAssembly.RuntimeError` (plus a host wall-clock timeout in the outer coordinator).
   * On any caught trap or timeout, **immediately discard/terminate the tainted `WebAssembly.Instance` / Dedicated Web Worker** — Wasm traps and JS host stack overflows bypass Rust destructors and leave the linear-memory shadow `__stack_pointer` (`$__stack_pointer`) un-unwound. Never call `run_playground` again on a trapped instance.
   * Return `{ ok: false, error }` to the caller and instantiate a fresh Dedicated Web Worker / `WebAssembly.Instance` from the cached compiled `WebAssembly.Module` for the next run (sub-2ms instantiation).
3. **4 MiB Wasm Shadow Stack & 64 KiB TypeScript Ceiling:**
   * `vaeljs-playground-wasm/.cargo/config.toml` and `vaeljs-playground-wasm/build.rs` link `wasm32-unknown-unknown` with `-zstack-size=4194304` (`4 MiB`), giving ample linear-memory stack headroom for QuickJS (`256 KiB` `set_max_stack_size`) and realistic TypeScript ASTs while keeping per-Worker memory light.
   * `MAX_PLAYGROUND_TS_FILE_BYTES = 65_536` (`64 KiB`) bounds `.ts`/`.mts`/`.vts` parsing CPU/memory upfront in `run_playground` preflight and in `RuntimeOptions::with_max_ts_file_bytes` for runtime `vael:fs` dynamic imports, while `.js`/`.mjs`/`.vjs` and data files retain the `1 MiB` per-file / `4 MiB` total VFS caps.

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
