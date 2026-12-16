# vaeljs-builtins

Engine-independent Vael built-in module implementations shared by the V8 and QuickJS runtimes.

By [NeoTales](https://github.com/neotales) and [x0craft](https://github.com/x0craft).

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/vaelworks/vaeljs)

<!-- badges: crates.io, docs.rs, CI. Add once the crate name and first version exist. -->

## Install 📦

```sh
cargo add vaeljs-builtins --features ansi,assert,chars,console,fmt,os,path,slices,strings,test,uuid
```

All module features are opt-in (`default = []`). Enable only the `vael:*` built-in modules your embedder exposes (for example `--features chars,strings,uuid`).

## What you can do 🔧

**Share native Web encoders, WHATWG URLs, and WebCrypto across engines (`web-intrinsics`, `web-url`).**
The private realm installer accepts text conversion, WHATWG `URL`/`URLSearchParams`
parsing/updating (`web-url` backed by `url`), and cryptography operations from the
engine. Node-compatible hosts can inject extended cryptography without changing the
`crypto` singleton, text constructors, or `URL`/`URLSearchParams` constructors in
that realm.

**Run pure-Rust built-in logic (`chars`, `os`, `strings`, `uuid` features).** Classify Unicode 16.0 scalars, fold and trim UTF-16 code units, read normalized target metadata, and generate CSPRNG-backed RFC 9562 UUIDs without JS engine or I/O dependencies.

```rust
use vaeljs_builtins::chars::{Scalar, is_letter, is_space, to_upper};
use vaeljs_builtins::os::{arch, platform};
use vaeljs_builtins::strings::{equal_fold, trim};
use vaeljs_builtins::uuid::{v4, v7};

fn main() -> Result<(), vaeljs_builtins::uuid::UuidError> {
    assert!(is_letter(f64::from('a' as u32)));
    assert!(!is_space(f64::from(0xFEFF_u32)));
    let scalar = Scalar::from_u32('a' as u32).unwrap();
    assert_eq!(to_upper(scalar), 'A' as u32);

    // Simple case-folding on UTF-16 code units ("K" == U+212A KELVIN SIGN)
    assert!(equal_fold(&['K' as u16], &[0x212A]));
    assert_eq!(trim(&[' ' as u16, 'v' as u16, ' ' as u16], None), vec!['v' as u16]);

    assert!(!platform().is_empty());
    assert!(!arch().is_empty());
    assert_eq!(v4()?.len(), 36);
    assert_eq!(v7()?.len(), 36);
    Ok(())
}
```

**Share the private REPL realm helper (`repl` feature; no public `vael:repl` module).** `repl = ["fmt", "ansi"]` exports only the `repl::INSTALLER_SOURCE` factory metadata used privately by both engine adapters. The helper captures intrinsics before user code, holds the null-prototype cell table and automatic `_`/`_error` slots, validates/commits turn accessors, renders values with `colors:false`/`getters:false` using the allowlisted zero-cyan palette, and implements proxy-safe, getter-free completion. It adds no `vael:*` registry entry, no I/O, and no engine dependency.

**Inspect canonical module descriptors and ECMAScript factory sources (`ansi`, `path`, etc.).** Look up any compiled-in `vael:` module by exact specifier and feed its shared factory/ESM source into an engine runtime.

```rust
use vaeljs_builtins::{Backend, MODULES, module};
use vaeljs_builtins::ansi::{ESM_SOURCE, EXPORTS, INSTALLER_SOURCE, SPECIFIER};
use vaeljs_builtins::path::{current_dir, is_windows};

let builtin = module(SPECIFIER).expect("vael:ansi enabled");
assert_eq!(builtin.backend, Backend::Ecmascript);
assert_eq!(builtin.exports, EXPORTS);
assert!(!INSTALLER_SOURCE.is_empty());
assert!(!ESM_SOURCE.is_empty());
assert!(MODULES.iter().any(|m| m.specifier == "vael:path"));

let _ = (is_windows(), current_dir());
```

**Inspect canonical `vael:db` & `vael:db/migrate` factory metadata (`db` feature, opt-in).** Both `vaeljs-core` (`vael-db`) and `vaeljs-lite-core` (opt-in `vael-db`..`vael-db-all`) share the exact same parameterized `db.js` / `db_migrate.js` installers and `.esm.js` wrappers (`vaeljs_builtins::db` is not enabled by the default doctest feature set, so this example uses `rust,ignore`):

```rust,ignore
use vaeljs_builtins::db::{
    ESM_SOURCE, EXPORTS, INSTALLER_SOURCE, MIGRATE_ESM_SOURCE, MIGRATE_EXPORTS,
    MIGRATE_INSTALLER_SOURCE, MIGRATE_SPECIFIER, SPECIFIER,
};

assert_eq!(SPECIFIER, "vael:db");
assert_eq!(MIGRATE_SPECIFIER, "vael:db/migrate");
assert!(EXPORTS.contains(&"openSqlite"));
assert!(MIGRATE_EXPORTS.contains(&"up"));
assert!(!INSTALLER_SOURCE.is_empty());
assert!(!MIGRATE_INSTALLER_SOURCE.is_empty());
assert!(!ESM_SOURCE.is_empty());
assert!(!MIGRATE_ESM_SOURCE.is_empty());
```

## Scope

`vaeljs-builtins` holds Rust logic, shared ECMAScript factory/wrapper sources, and `BuiltinModule` metadata shared by `vaeljs-core` (V8) and `vaeljs-lite-core` (QuickJS). It uses `#![forbid(unsafe_code)]`, has zero `deno_core` or `rquickjs` dependencies, and performs no host I/O, so it sits in both engine graphs without crossing the engine boundary.

### What is shared

Each module contributes a `BuiltinModule` descriptor with its canonical `vael:` specifier, exact export names, and `Backend` (`Backend::Rust` or `Backend::Ecmascript`):

* **`Backend::Rust` (`chars`, `os`, `strings`, `uuid`)**: pure Rust implementations with total predicates, target constants, or explicit error results. V8 binds native V8 function objects or host ops; QuickJS exports native QuickJS values and functions from native modules.
* **`Backend::Ecmascript` (`ansi`, `assert`, `concurrency`, `console`, `db`, `error`, `fmt`, `path`, `resilience`, `results`, `slices`, `test`, `vael-log`, `vael-trace`, `vael-metrics`)**: shared ECMAScript factory functions (`ansi.js`, `assert.js`, `concurrency.js`, `console.js`, `db.js`, `db_migrate.js`, `error.js`, `fmt.js`, `path.js`, `resilience.js`, `results.js`, `slices.js`, `telemetry.js`, `test.js`) and `.esm.js` re-export wrappers parameterized by engine-supplied host hooks (`getEnv`, `isStdoutTty`, `writeStdout`, `isNativePromise`, `observePromise`, `print`, `isWindows`, `readCwd`, `chars` case mappers, rejection tracking, job/event-loop checks, optional `createTimer`/`cancelTimer`/`nowMs` timers, telemetry `emitTracing`/`hostSink`/`hostLocked` hooks, and database/migration host ops + `isProxy`).

In both engines, the registry entry and the ES module exports share function and class identity while the ES module namespace remains a distinct object (for `vael:console`, the registry entry is the live mutable `globalThis.console` object).

### Runtime selection & cross-engine surface

* `vaeljs-core` enables `assert`, `console`, `os`, `path`, `test`, and `uuid` unconditionally and `ansi`, `chars`, `concurrency`, `db`, `error`, `fmt`, `resilience`, `results`, `slices`, `strings`, `vael-log`, `vael-metrics`, and `vael-trace` in its default feature set.
* `vaeljs-lite-core` enables `vael-ansi`, `vael-assert`, `vael-chars`, `vael-concurrency`, `vael-console`, `vael-error`, `vael-fmt`, `vael-log`, `vael-metrics`, `vael-os`, `vael-path`, `vael-resilience`, `vael-results`, `vael-slices`, `vael-stdio`, `vael-strings`, `vael-test`, `vael-trace`, and `vael-uuid` in its default native feature set (`vaeljs-builtins/db` is opt-in via `vael-db`..`vael-db-all`); `--no-default-features` removes those modules and transitive dependencies such as `getrandom` and `uuid` but keeps the dependency-free `web-intrinsics` feature for text codecs. `vaeljs-playground-wasm` enables 15 module features alongside Wasm-compatible `vaeljs-std` features (`32 vael:*` modules total).
* `vaeljs-builtins` itself has no default module features.

### Module contracts

* **`vael:ansi`** (`ansi`): 100 frozen, primordial-safe symbols (`BEL`, `CSI`, `ESC`, `OSC`, `RESET`, `ST`, `ColorLevel`, `CursorShape`, SGR modifiers, 16/256/24-bit/hex helpers, `style`, cursor/erase/scroll/DEC sequences, sanitized `setTitle` and `hyperlink`, `syncOutput*`, `beep`, `detectColorLevel`, `isColorEnabled`, `stripAnsi`, `visibleWidth`, `truncate`, `wrap`). Optional `{ getEnv(name), isStdoutTty() }` hooks fall back to `undefined` and `false`.
* **`vael:fmt`** (`fmt`): registers `vael:fmt`, `vael:fmt/printf`, `vael:fmt/inspect`, `vael:fmt/strip-ansi-code`, `vael:fmt/bytes`, and `vael:fmt/duration` with primordial-safe ECMAScript and optional `{ writeStdout(text), getEnv(name) }` hooks.
* **`vael:assert` and `vael:test`** (`assert`, `test`): `vael:assert` exports callable `assert` / `ok`, `equals`, `notEquals`, `strictEquals`, `notStrictEquals`, `fail`, `throws`, `doesNotThrow`, `rejects`, `doesNotReject`, and `AssertionError` (`code: "VAEL_ASSERT"`), observing native Promises via engine hooks without consulting user `.then` or `Symbol.species`. `vael:test` exports `test`, `run`, `MAX_TESTS`, and `TestFailureError` (`code: "VAEL_TEST_FAILURES"`); when host timers are absent (QuickJS), `test(..., { timeout })` fails with `VAEL_TEST_NO_TIMER`, and `run({ settle: true })` drains the bounded job queue.
* **`vael:os`** (`os`): pure compile-time build constants `platform` (Deno's `Deno.build.os` target vocabulary, e.g. `"darwin"`, `"linux"`, `"windows"`) and `arch` (OCI/Go short names, e.g. `"amd64"`, `"arm64"`, `"386"`, `"arm"`, `"riscv64"`, `"ppc64le"`, `"ppc64"`, `"s390x"`, `"loong64"`), plus `WINDOWS`, `LINUX`, `DARWIN`, `FREEBSD`, `UNIX`, `EOL`, `PATH_SEP`, `DIR_SEP`, `DEV_NULL`, and `EXE_EXT`. Performs no host probe or env/file read and is Wasm-compatible (`wasm32`); host OS modules `vael:os/{release,user,signals,sysinfo,proc,service,keyring}` live in `vaeljs-std` and are native-only.
* **`vael:uuid`** (`uuid`): registers `vael:uuid` (`v4`, `v7`), `vael:uuid/v4`, and `vael:uuid/v7`. Both use fallible `getrandom::fill` + `uuid::Builder` (no insecure fallback, never panics on CSPRNG failure, returning `VAEL_UUID_RANDOM`); `v7` refuses timestamps outside `0..2^48` ms with `VAEL_UUID_CLOCK`.
* **`vael:error`** (`error`): 15 exports (`TaggedError`, `VaelError`, `Panic`/`panic`/`isPanic`, `UnhandledError`, `TimeoutError`, `CancelledError`, `matchError`/`matchErrorPartial`, `hasCode`, `causeChain`, `findCause`, `formatError`) with zero engine or I/O dependencies.
* **`vael:results`** (`results`, implies `error`): 23 exports — anti-Thenable `Result` (`Ok`/`Fail`), `.value`, `.valueOrThrow`, `.valueOr`, `.tuple` + `[Symbol.iterator]`, `gen`/`step` with `using`/`await using` cleanup, and async-first `tryCatch`/`all`/`allSettled`/`partition` plus `*Sync` counterparts.
* **`vael:concurrency`** (`concurrency`, implies `error`, `results`): 19 exports (`CancellationSource`/`CancellationSignal`/`linkSignals`, `Scope`/`scoped`/`Task`, `all`/`map`/`allSettled`/`race`/`raceOk`, `Deferred`, `Semaphore`, `Mutex`, `Latch`, `Queue`, `sleep`, `timeout`, `hasTimers`). Optional `{ createTimer, cancelTimer }` host hooks power `sleep`, `timeout`, and `CancellationSignal.timeout`; when absent (e.g., `wasm32` / `vaeljs-playground-wasm` or builds without `timers`), timer operations reject with `VAEL_CONCURRENCY_NO_TIMER`.
* **`vael:resilience` & `vael:resilience/http`** (`resilience`, implies `error`, `results`, `concurrency`): 12 exports on `vael:resilience` (`Pipeline`, `Policy` with `retry`/`timeout`/`breaker`/`bulkhead`/`rateLimit`/`hedge`/`fallback`, `CircuitBreaker` consecutive & rate, `Bulkhead`, `RateLimiter` `tokenBucket` & `fixedWindow`, `Delay`, `SystemClock`/`ManualClock`, `retry`/`retrySync`, `outcomeToResult`) plus 3 exports on `vael:resilience/http` (`retryStatus`, `retryAfter`, `mayRetryMethod`), with an optional monotonic `nowMs` host hook.
* **`vael:db` & `vael:db/migrate`** (`db`): shared parameterized JS query builders, `sql` tagged templates, `Database`/`Connection`/`Transaction`/`Savepoint` wrappers, `DbError`, and SQL migration helpers (`open`, `openSqlite`, `select`, `insertInto`, `update`, `deleteFrom`, `table`, `col`, `func`, `sql`, plus `loadMigrations`, `status`, `plan`, `up`, `down`, `verify`, `reconcile`, `flatten`) wired to native database/migration host ops and an `isProxy` predicate in `vaeljs-core` and opt-in `vaeljs-lite-core`.
* **`vael:log`, `vael:trace`, and `vael:metrics`** (`vael-log`, `vael-trace`, `vael-metrics`): shared telemetry factory (`telemetry.js`) over one intrinsic async-context carrier, providing structured logging with two-stage secret redaction and provider locking (`vael:log`), W3C `traceparent`/`tracestate` spans and `TracingChannel` auto-instrumentation (`vael:trace`), and cardinality-guarded metrics with Prometheus 0.0.4 and console-summary renderers (`vael:metrics`). `vael-trace` also enables the optional Rust `tracing` event bridge (`emit_tracing_event`), which forwards to a host-installed subscriber without ever installing one itself.

#### `vael:chars`

| Export | Contract |
| --- | --- |
| `isChar` | True for a Unicode scalar value (integer `0..=0x10FFFF`, excluding surrogates). |
| `isAscii` | True for a scalar value `0..=0x7F`. |
| `isLatin1` | True for a scalar value `0..=0xFF`. |
| `isControl` | Unicode category `Cc`. |
| `isDigit` | Unicode category `Nd`; other numerals are false. |
| `isLetter` | Unicode category `L`. |
| `isLetterOrDigit` | Category `L` or `Nd`. |
| `isLower` | Unicode category `Ll`. |
| `isUpper` | Unicode category `Lu`. |
| `isPunc` | Unicode category `P`. |
| `isSpace` | ASCII `\t\n\v\f\r`, space, U+0085, categories `Zs`, `Zl`, and `Zp`. U+FEFF and U+200B are false. |
| `isSymbol` | Unicode category `S`, including emoji. |
| `toLower` | One-code-point lowercase mapping (Unicode 16.0); expanding mappings return the input. |
| `toUpper` | One-code-point uppercase mapping (Unicode 16.0); expanding mappings return the input. |

All predicates are total (non-number, non-integer, surrogate, out-of-range, or `NaN` returns `false`). `toLower` and `toUpper` throw `TypeError` for non-numbers and `RangeError` for non-scalar numbers.

#### `vael:strings`

| Export | Contract |
| --- | --- |
| `equalFold` | Compare two strings under simple case folding. |
| `startsWithFold` | True when the text begins with the prefix under folding. |
| `endsWithFold` | True when the text ends with the suffix under folding. |
| `indexOfFold` | First folded occurrence as a UTF-16 code unit index, or `-1`. |
| `lastIndexOfFold` | Last folded occurrence at or before an optional limit, or `-1`. |
| `trim` | Remove leading and trailing code points in an optional set; with no set, exactly `String.prototype.trim`. |
| `trimStart` | Remove leading code points; with no set, exactly `String.prototype.trimStart`. |
| `trimEnd` | Remove trailing code points; with no set, exactly `String.prototype.trimEnd`. |

Functions operate on UTF-16 code units: a lone surrogate compares as itself and never matches half of a surrogate pair, and indices are code-unit offsets. Folding uses Unicode 16.0 simple case folding (`"K"` == U+212A, `"s"` == U+017F, `"I"` != U+0131, `"ss"` != `"ß"`). `indexOfFold` and `lastIndexOfFold` stream through a fixed 1024-code-unit engine window (`WINDOW_UNITS`).

### Case-folding data & engine integration

`vael:strings` folds with a generated table from the pinned official Unicode 16.0 `CaseFolding.txt` artifact; see [`data/unicode/README.md`](data/unicode/README.md) and [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md). Regenerate or verify with `python3 scripts/generate_case_fold.py --check`.

In V8 (`vaeljs-core`), `vael:chars`, `vael:strings`, and `node:*` compatibility modules are registered eagerly during runtime assembly using stock `deno_core::JsRuntime::lazy_load_es_module_with_code`. Engine artifact scans verify that disabled builds omit the corresponding Rust error strings and JavaScript byte sequences.

## Features

All module features are opt-in (`default = []`):

| Feature | Default | Built-in Specifiers & What It Enables |
| --- | --- | --- |
| `ansi` | No | `vael:ansi` ECMAScript installer, ESM wrapper, and descriptor |
| `assert` | No | `vael:assert` ECMAScript implementation and descriptor |
| `chars` | No | `vael:chars` Rust Unicode 16.0 predicates and case mappers (`unicode-general-category`) |
| `concurrency` | No | `vael:concurrency` structured concurrency, cancellation, and sync primitives (implies `error`, `results`) |
| `console` | No | `vael:console` ECMAScript installer, ESM wrapper, and descriptor |
| `db` | No | `vael:db` and `vael:db/migrate` parameterized ECMAScript installers, ESM wrappers, and descriptors |
| `error` | No | `vael:error` tagged errors, `Panic`, cause chains, and formatting |
| `fmt` | No | `vael:fmt`, `vael:fmt/printf`, `vael:fmt/inspect`, `vael:fmt/strip-ansi-code`, `vael:fmt/bytes`, `vael:fmt/duration` |
| `os` | No | `vael:os` Rust build-target `platform` and `arch` constants |
| `path` | No | `vael:path` ECMAScript implementation, ESM wrapper, and `is_windows`/`current_dir` host helpers |
| `resilience` | No | `vael:resilience` and `vael:resilience/http` policies, breakers, limiters, and retry helpers (implies `error`, `results`, `concurrency`) |
| `results` | No | `vael:results` anti-Thenable `Result`, `Ok`/`Fail`, `gen`/`step`, and `tryCatch` (implies `error`) |
| `slices` | No | `vael:slices` ECMAScript implementation and ESM wrapper (implies `chars`) |
| `strings` | No | `vael:strings` Rust UTF-16 simple case-folding and trimming (`unicode-general-category`) |
| `test` | No | `vael:test` ECMAScript test runner and descriptor |
| `uuid` | No | `vael:uuid`, `vael:uuid/v4`, `vael:uuid/v7` via `getrandom` + `uuid::Builder` |
| `vael-log` | No | `vael:log` structured logger (Console/Memory/Noop providers, redaction, provider locking) |
| `vael-metrics` | No | `vael:metrics` bounded instruments, Prometheus 0.0.4 and console-summary renderers |
| `vael-trace` | No | `vael:trace` W3C spans, `TracingChannel` auto-instrumentation, and optional Rust `tracing` bridge (`tracing`) |
| `vael-otel` | No | Native-only `vael:otel` shared glue via `otel.js` over the telemetry factory (`vael-log`/`vael-trace`/`vael-metrics`; engine supplies private host ops, never default) |
| `web-url` | No | Shared Rust WHATWG URL parser/updater (`url`) and `web_url.js` factory (`web-intrinsics`) |

## Limitations

* **Category and case-mapping data are pinned to Unicode 16.0:** Independent of the Rust compiler's stdlib Unicode version. Expanding mappings (`U+0130` lowercase, `U+00DF` uppercase) return the input unchanged. `isSpace` follows Go's `unicode.IsSpace` contract rather than JS `\s` (`U+FEFF` is not whitespace in `vael:chars`, while `vael:strings::trim` with no set matches `String.prototype.trim`).
* **Captured native functions & realm initialization:** Engines create module function objects before user code runs; replacing a realm intrinsic *before* runtime construction is not defended against.
* **One module instance per realm:** The registry object is frozen and cached; the ES module namespace is a distinct object sharing the same function objects.
* **Rust signatures are internal:** The public contract is the JavaScript module behavior; the crate's exact Rust signatures are not a stable ABI across releases.
* **Compile-time surface selection, not a sandbox:** Cargo features unify additively across the dependency graph.

## Verification

```sh
cargo test -p vaeljs-builtins --all-features --all-targets
cargo test -p vaeljs-builtins --all-targets
cargo clippy -p vaeljs-builtins --all-features --all-targets -- -D warnings
cargo doc -p vaeljs-builtins --all-features --no-deps
```

## Licence 📜
MIT. See [LICENSE.md](LICENSE.md) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
