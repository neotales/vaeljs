# vaeljs-dts

Engine-neutral TypeScript declaration (`.d.ts`) bundles for `vaeljs` (V8) and
`vaeljs-lite` (QuickJS) runtime profiles.

This crate has zero JavaScript engine dependencies (`deno_core`, `v8`, and
`rquickjs` are absent) and zero runtime dependencies beyond `std`.

```sh
cargo test --locked -p vaeljs-dts
cargo clippy --locked -p vaeljs-dts --all-targets -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --locked -p vaeljs-dts --no-deps
cargo tree --locked -p vaeljs-dts -e normal
```

## Profiles

* `Profile::V8` (`vjs` / `vaeljs`, `Vael.engine === "vael"`, 57 modules total):
  * `console`: `log`, `debug`, `info`, `warn`, `error`
  * 32 `vael:*` built-in modules: `vael:age`, `vael:ansi`, `vael:archive`,
    `vael:assert`, `vael:chars`, `vael:console`, `vael:cron`, `vael:crypto`,
    `vael:db`, `vael:exec`, `vael:fetch`, `vael:fmt`, `vael:fmt/bytes`,
    `vael:fmt/duration`, `vael:fmt/inspect`, `vael:fmt/printf`,
    `vael:fmt/strip-ansi-code`, `vael:fs`, `vael:fs/acl`, `vael:http`,
    `vael:os`, `vael:os/dirs`, `vael:path`, `vael:slices`, `vael:ssh`,
    `vael:stdio`, `vael:strings`, `vael:template`, `vael:test`, `vael:uuid`,
    `vael:uuid/v4`, `vael:uuid/v7`
  * 25 `node:*` compatibility modules: `node:assert`, `node:assert/strict`,
    `node:buffer`, `node:child_process`, `node:crypto`, `node:events`,
    `node:fs`, `node:fs/promises`, `node:os`, `node:path`, `node:path/posix`,
    `node:path/win32`, `node:process`, `node:querystring`, `node:stream`,
    `node:stream/consumers`, `node:stream/promises`, `node:stream/web`,
    `node:string_decoder`, `node:timers`, `node:timers/promises`, `node:url`,
    `node:util`, `node:util/types`, `node:zlib`
* `Profile::Lite` (`vjs-lite` / `vaeljs-lite`, `Vael.engine === "vael-lite"`, 49 modules total):
  * `console`: `log`, `debug`, `info`, `warn`, `error`
  * 27 `vael:*` built-in modules: `vael:ansi`, `vael:archive` (8 synchronous
    exports only), `vael:assert`, `vael:chars`, `vael:console`, `vael:crypto`
    (18 synchronous exports only), `vael:exec` (11 synchronous exports only),
    `vael:fetch` (3 synchronous exports only), `vael:fmt`, `vael:fmt/bytes`,
    `vael:fmt/duration`, `vael:fmt/inspect`, `vael:fmt/printf`,
    `vael:fmt/strip-ansi-code`, `vael:fs`, `vael:fs/acl`, `vael:os`,
    `vael:os/dirs`, `vael:path`, `vael:slices`, `vael:ssh`, `vael:strings`,
    `vael:template`, `vael:test`, `vael:uuid`, `vael:uuid/v4`, `vael:uuid/v7`
  * 22 `node:*` compatibility modules: `node:assert`, `node:assert/strict`,
    `node:buffer`, `node:child_process` (sync only), `node:crypto` (sync +
    webcrypto only), `node:events`, `node:fs` (sync only), `node:os`,
    `node:path`, `node:path/posix`, `node:path/win32`, `node:process`,
    `node:querystring`, `node:stream`, `node:stream/consumers`,
    `node:stream/promises`, `node:stream/web`, `node:string_decoder`,
    `node:url`, `node:util`, `node:util/types`, `node:zlib` (sync + crc32 only)

## Public API

* `files(profile)` — embedded `.d.ts` files (`index.d.ts`, `globals.d.ts`, and
  `vael/*.d.ts`) for release archive `types/` staging and LSP virtual URIs.
* `globals_dts(profile)` and `module_dts(profile, specifier)` — direct lookup
  of ambient globals or a single built-in module declaration.
* `render_bundle(profile)` — deterministic single-file `.d.ts` bundle for
  `vjs types` stdout.
* `write_types_dir(profile, dir)` — writes the `types/` directory layout to
  disk.
* `expected_exports(profile)` and `parse_declared_exports(dts)` — machine-checked
  export lists for CI drift verification against live `Vael.getBuiltInModulesList()`
  and `Object.keys(moduleNamespace)`.
