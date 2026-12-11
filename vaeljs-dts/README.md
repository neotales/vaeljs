# vaeljs-dts

Engine-neutral TypeScript declaration (`.d.ts`) bundles for `vaeljs` and `vaeljs-lite` runtime profiles.

By [NeoTales](https://github.com/neotales) and [x0craft](https://github.com/x0craft).

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/neotales/vaeljs)

<!-- badges: crates.io, docs.rs, CI. Add once the crate name and first version exist. -->

## Install 📦

```sh
cargo add vaeljs-dts
```

## What you can do 🔧

**Render profile-accurate `.d.ts` bundles and verify runtime export parity.**

```rust
use vaeljs_dts::{Profile, expected_exports, parse_declared_exports, render_bundle};

let bundle = render_bundle(Profile::Lite);
assert!(bundle.contains("readonly engine: \"vael-lite\""));

let declared = parse_declared_exports(&bundle);
let expected = expected_exports(Profile::Lite);
assert_eq!(declared.len(), expected.len());
```

**Look up individual module declarations or stage a `types/` directory on disk.**

```rust,no_run
use vaeljs_dts::{OPTIONAL_V8_VAEL_MODULES, Profile, files, globals_dts, module_dts, write_types_dir};

fn main() -> std::io::Result<()> {
    assert!(globals_dts(Profile::V8).contains("interface VaelGlobal"));
    assert!(module_dts(Profile::V8, "vael:fs").is_some());
    assert!(module_dts(Profile::Lite, "vael:db").is_none());
    assert!(OPTIONAL_V8_VAEL_MODULES.contains(&"vael:redis"));
    assert!(!files(Profile::V8).is_empty());

    let out_dir = std::env::temp_dir().join("vaeljs-dts-types");
    write_types_dir(Profile::V8, &out_dir)?;
    Ok(())
}
```

## Scope

`vaeljs-dts` embeds profile-accurate TypeScript declarations for `globalThis.Vael`, `globalThis.console`, and every `vael:*` and `node:*` built-in module via `include_str!`. It uses `#![forbid(unsafe_code)]`, has zero JavaScript engine dependencies (`deno_core`, `v8`, and `rquickjs` are absent), and zero runtime dependencies beyond `std`, so `vjs lsp`, `vjs types`, release archive staging, and CI drift suites can consume it without linking V8 or QuickJS.

### Public API

* `files(profile)` — embedded `.d.ts` files (`index.d.ts`, `globals.d.ts`, `vael/*.d.ts`, `node/*.d.ts`) for release archive `types/` staging and LSP virtual URIs.
* `globals_dts(profile)` and `module_dts(profile, specifier)` — direct lookup of ambient globals or a single built-in module declaration.
* `render_bundle(profile)` — deterministic single-file `.d.ts` bundle for `vjs types` stdout.
* `write_types_dir(profile, dir)` — writes the `types/` directory layout to disk.
* `expected_exports(profile)` and `parse_declared_exports(dts)` — machine-checked export lists for CI drift verification against live `Vael.getBuiltInModulesList()` and `Object.keys(moduleNamespace)`.
* `OPTIONAL_V8_VAEL_MODULES` — opt-in `vael:*` messaging specifiers (`vael:redis`, `vael:nats`, `vael:amqp`) included in `Profile::V8` declarations whose runtime availability depends on Cargo feature flags.

### Profiles

* `Profile::V8` (`vjs` / `vaeljs`, `Vael.engine === "vael"`, 115 modules total: 112 default + 3 opt-in messaging):
  * `console`: `log`, `debug`, `info`, `warn`, `error`
  * 72 `vael:*` built-in modules (69 default + 3 opt-in messaging): `vael:age`, `vael:amqp` (opt-in `vael-amqp`), `vael:ansi`, `vael:archive`, `vael:assert`, `vael:chars`, `vael:concurrency`, `vael:console`, `vael:cron`, `vael:crypto`, `vael:darwin/keychain`, `vael:darwin/launchd`, `vael:darwin/plist`, `vael:db`, `vael:db/migrate`, `vael:dotenv`, `vael:env`, `vael:error`, `vael:exec`, `vael:fetch`, `vael:fmt`, `vael:fmt/bytes`, `vael:fmt/duration`, `vael:fmt/inspect`, `vael:fmt/printf`, `vael:fmt/strip-ansi-code`, `vael:freebsd/jails`, `vael:freebsd/rc`, `vael:fs`, `vael:fs/acl`, `vael:html`, `vael:http`, `vael:keepass`, `vael:linux/keyring`, `vael:linux/libsecret`, `vael:linux/mounts`, `vael:linux/systemd`, `vael:nats` (opt-in `vael-nats`), `vael:os`, `vael:os/dirs`, `vael:os/keyring`, `vael:os/proc`, `vael:os/release`, `vael:os/service`, `vael:os/signals`, `vael:os/sysinfo`, `vael:os/user`, `vael:path`, `vael:redis` (opt-in `vael-redis`), `vael:resilience`, `vael:resilience/http`, `vael:results`, `vael:slices`, `vael:ssh`, `vael:stdio`, `vael:strings`, `vael:template`, `vael:test`, `vael:unix/rlimit`, `vael:unix/signals`, `vael:unix/user`, `vael:uuid`, `vael:uuid/v4`, `vael:uuid/v7`, `vael:win32/accounts`, `vael:win32/cred`, `vael:win32/env`, `vael:win32/pe`, `vael:win32/registry`, `vael:win32/scheduler`, `vael:win32/service`, `vael:win32/shortcut`
  * 43 `node:*` compatibility modules: `node:assert`, `node:assert/strict`, `node:async_hooks`, `node:buffer`, `node:child_process`, `node:console`, `node:constants`, `node:crypto`, `node:diagnostics_channel`, `node:dns`, `node:dns/promises`, `node:events`, `node:fs`, `node:fs/promises`, `node:http`, `node:http2`, `node:https`, `node:module`, `node:net`, `node:os`, `node:path`, `node:path/posix`, `node:path/win32`, `node:perf_hooks`, `node:process`, `node:querystring`, `node:readline`, `node:readline/promises`, `node:stream`, `node:stream/consumers`, `node:stream/promises`, `node:stream/web`, `node:string_decoder`, `node:timers`, `node:timers/promises`, `node:tls`, `node:tty`, `node:url`, `node:util`, `node:util/types`, `node:v8`, `node:worker_threads`, `node:zlib`
* `Profile::Lite` (`vjs-lite` / `vaeljs-lite`, `Vael.engine === "vael-lite"`, 99 default modules total):
  * `console`: `log`, `debug`, `info`, `warn`, `error`
  * 63 `vael:*` built-in modules: `vael:ansi`, `vael:archive` (8 sync + 4 async), `vael:assert`, `vael:chars`, `vael:concurrency`, `vael:console`, `vael:crypto` (18 sync + 7 `*Async`), `vael:darwin/keychain`, `vael:darwin/launchd`, `vael:darwin/plist`, `vael:dotenv`, `vael:env`, `vael:error`, `vael:exec` (sync + async), `vael:fetch` (sync + async), `vael:fmt`, `vael:fmt/bytes`, `vael:fmt/duration`, `vael:fmt/inspect`, `vael:fmt/printf`, `vael:fmt/strip-ansi-code`, `vael:freebsd/jails`, `vael:freebsd/rc`, `vael:fs`, `vael:fs/acl`, `vael:html`, `vael:keepass`, `vael:linux/keyring`, `vael:linux/libsecret`, `vael:linux/mounts`, `vael:linux/systemd`, `vael:os`, `vael:os/dirs`, `vael:os/keyring`, `vael:os/proc`, `vael:os/release`, `vael:os/service`, `vael:os/signals`, `vael:os/sysinfo`, `vael:os/user`, `vael:path`, `vael:resilience`, `vael:resilience/http`, `vael:results`, `vael:slices`, `vael:ssh` (async + `*Sync`), `vael:strings`, `vael:template`, `vael:test` (including `{ timeout }`), `vael:unix/rlimit`, `vael:unix/signals`, `vael:unix/user`, `vael:uuid`, `vael:uuid/v4`, `vael:uuid/v7`, `vael:win32/accounts`, `vael:win32/cred`, `vael:win32/env`, `vael:win32/pe`, `vael:win32/registry`, `vael:win32/scheduler`, `vael:win32/service`, `vael:win32/shortcut` (plus opt-in `vael:db` & `vael:db/migrate` via `vael-db`..`vael-db-all` in `vaeljs-lite-core` / `vaeljs-lite`)
  * 36 `node:*` compatibility modules: `node:assert`, `node:assert/strict`, `node:async_hooks`, `node:buffer`, `node:child_process`, `node:console`, `node:constants`, `node:crypto`, `node:diagnostics_channel`, `node:events`, `node:fs`, `node:fs/promises`, `node:module`, `node:os`, `node:path`, `node:path/posix`, `node:path/win32`, `node:perf_hooks`, `node:process`, `node:querystring`, `node:readline`, `node:readline/promises`, `node:stream`, `node:stream/consumers`, `node:stream/promises`, `node:stream/web`, `node:string_decoder`, `node:timers`, `node:timers/promises`, `node:tty`, `node:url`, `node:util`, `node:util/types`, `node:v8`, `node:worker_threads`, `node:zlib`

## Limitations

* **Static snapshot declarations:** Declarations are embedded at compile time via `include_str!`; runtime availability of optional messaging modules (`OPTIONAL_V8_VAEL_MODULES`) and compile-time feature-gated modules depends on the host binary's Cargo features.
* **No TypeScript compiler included:** This crate ships `.d.ts` artifacts and export-block parsing only; it does not type-check user code.

## Verification

```sh
cargo test -p vaeljs-dts --all-targets
cargo clippy -p vaeljs-dts --all-targets -- -D warnings
cargo doc -p vaeljs-dts --no-deps
```

## Licence 📜
MIT. See [LICENSE.md](LICENSE.md).
