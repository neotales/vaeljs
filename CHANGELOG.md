# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.0.0-alpha.25] - 2026-12-19

### Added

- **`Vael.permissions`:** Runtime `query`/`querySync`/`status`, `revoke`/`revokeSync`, `lock`, `seal`, `isLocked`, `isSealed`, `on`, and `once` APIs, with TypeScript declarations marked `@since 0.0.0-alpha.25`.
- **Permission enforcement:** Anchored no-follow filesystem checks in `vaeljs-std/src/fs/checked.rs` (`#![forbid(unsafe_code)]`), using Unix `openat`/`O_NOFOLLOW`; checked mode fails closed on Windows pending NT handle-relative opens. Rust-boundary environment enforcement covers `vael:fs`, `node:fs`, `node:fs/promises`, `vael:os/env`, and `node:process`; unwired native backends fail closed for `vael:keepass`, static `vael:http`, `vael:db`, `vael:db/migrate`, `vael:archive`, `vael:config`, `node:sqlite`, `vael:s3`, and `vael:otel`.
- **Permission policy configuration:** Tree-shared `PermissionEngine` inheritance with `child_overlay` isolation for `node:worker_threads`; opt-in CLI `--allow-*`, `--deny-*`, `--allow-all`, and `--only-explicit` flags; `VAELJS_ALLOW_*`/`VAELJS_DENY_*` environment configuration; and `vael.jsonc` workspace ceiling intersection. The sealed allow-all default fast path remains until atomic deny-by-default cutover.

### Changed

- Removed non-standard `O_ACCMODE` from `node:constants` and `fs.constants` for Node.js parity.
- Bumped `taiki-e/install-action` to `v2.91.2` and aligned `.github/dependabot.yml` for `swc_ecma_transforms_base`.

### Fixed

- Cleaned up `wasm32` playground warnings.

## [0.0.0-alpha.24] - 2026-12-19

### Added

- **npm peer dependencies:** `vjs` and `vjs-lite` (`install`, `add`, `run`, `test`, `repl`) auto-install missing non-optional npm `peerDependencies` by default; `--no-peer` opts out and is rejected on `types`/`tasks`. Top-5,000 npm load parity improves by 206 packages on `vjs` (96.48% raw / 97.88% excluding native addons; 3,699/3,834) and 205 on `vjs-lite` (95.75% / 97.14%; 3,671/3,834), with 0/50 regressions.
- **WinterTC `URLPattern`:** Pure-JS WHATWG implementation exposed through `node:url` and the global, backed by a linear-time, ReDoS-proof Thompson NFA and Pike VM with bounded compilation/match budgets; no new crates.
- **WinterTC `ReadableStreamBYOBRequest`:** BYOB pull/respond/respondWithNewView support with buffer-identity, resizable-ArrayBuffer, and re-entrancy hardening.
- **WinterTC / RFC 6455 `WebSocket`:** WHATWG `ws:`/`wss:` client global with text/binary and fragmented frames, 64 KiB slab coalescing, clean close handshake, backpressure/caps, and boot-captured intrinsics across `vjs` and `vjs-lite`.

### Changed / Pre-`0.1.0` API Note

- **`vaeljs-npm`:** `AddOptions` and `InstallOptions` gain `auto_install_peers: bool` (default `true`).

### Fixed

- Linux ARM64 `/proc/cpuinfo` CPU model synthesis, with model length bounded to 256 B and processor count to 4096, instead of falling back to `"unknown"`.
- `vjs-lite` `node:http2` classifies Windows `WSAECONNRESET` (10054) as clean close after completed local `GOAWAY(NO_ERROR)`, while failing closed on peer-error GOAWAY or incomplete inbound frames.
- Cross-architecture release smoke portability: Linux ARM64 `fs.constants.O_DIRECTORY`/`O_NOFOLLOW`; Alpine musl `qsort` smoothsort boolean coercion and explicit `VAELJS_ALPINE_MINIMAL_SMOKE=1` skip for compiler-free runtime containers; macOS timer/spawn margins; Windows Lite WebSocket chunked-write pacing.

## [0.0.0-alpha.23] - 2026-12-19

> **Alpha Pre-Release Notice:** This pre-`0.1.0` release includes API changes; review the breaking changes before upgrading. `Vael.permissions` Phase 1 policy/manifest infrastructure remains unenforced: CLI flags and runtime enforcement are not active. `latest.txt` remains at `v0.0.0-alpha.20` until the `v0.0.0-alpha.23` GitHub Release assets are live.

### Breaking Changes

- **`vael:config`:** Reworked `buildConfig` / `buildConfigSync`, provider factories and subpaths (`jsonFile`, `tomlFile`, `yamlFile`, `dotenvFile`, `env`, `map`), `tryGet` / `tryNumber` / `tryBoolean` value or factory fallbacks, and nested array-index paths such as `first.0.childOfFirst`.
- **`vael:keepass`:** `Database` is constructable with `new Database(...)`; adds `open` / `openSync`, `tryOpen` / `tryOpenSync`, bound `save` / `saveSync` / `saveAs` / `saveAsSync`, `toBytes` / `toBytesSync`, and `Symbol.dispose` / `Symbol.asyncDispose`.
- **`vael:log` and `vael:trace`:** Adds `vael:log/file` and `vael:log/json` and changes the tracing/logging API, including `Tracer`, `getTracer`, `setSpan`, `recordException`, `addEvent`, W3C baggage, structured logging, level/category filters, a global logger, and `IFlush` / `IFlushSync`.

### Added

- **`vael:exec`:** Single-string `exec("...")` command parsing, `vael:exec/script` (`.vrun`), and 13 pure-Rust `vael:exec/<runner>` subpaths: `bash`, `sh`, `pwsh`, `powershell`, `cmd`, `go`, `dotnet`, `ruby`, `uv`, `bun`, `deno`, `node`, and `python`.
- **`vael:db` and `vael:db/migrate`:** Driver-specific `options` and vanilla-JS custom DB providers via `registerProvider`, available to both modules.
- **`vael:archive`:** Pure-Rust `tar.xz` / `.txz` and `tar.bz2` / `.tar.bz` / `.tbz` / `.tbz2` support.
- **WinterTC Web globals:** Added `ErrorEvent`, `CloseEvent`, `CompressionStream`, `DecompressionStream`, `Navigator` / `navigator`, `Performance`, `PerformanceObserverEntryList`, `PerformanceResourceTiming`, `reportError`, `MessageEvent`, `TextEncoderStream`, and `TextDecoderStream` across V8, Lite, and TypeScript declarations.

### Fixed & Hardened

- Completed the 80/80 module-family security and parity audit across the remaining `node:*` modules (`node:fs`, `node:constants`, `node:crypto`, `node:zlib`, `node:os`, `node:tty`, `node:process`, `node:timers`, `node:child_process`, `node:net`, `node:tls`, `node:http`, `node:https`, `node:dns`, `node:dgram`, `node:http2`, `node:quic`, `node:vm`, `node:repl`, `node:v8`, `node:worker_threads`, `node:module`, `node:ffi`, `vaeljs-napi`, `node:sea`, and `node:sqlite`); closed all open CodeQL code-scanning alerts.
- Fixed high-impact npm ecosystem compatibility issues: CJS `module.exports = {}` reassignment; bounded `node:zlib` `ZlibHandle` (`_handle`); `node:tls` `JSStreamSocket` (`_handle._parentWrap`); `fs.realpathSync.native` / `fs.realpath.native`; Lite `Intl.ListFormat`; strict `packument.dist_tags` range resolution; expanded CJS static named-export discovery; `.//` and `%23` subpath normalization; legacy unscoped uppercase package names; V8 `npm_cjs` confinement; and O(N) incremental `GzipHeaderParser` in `vaeljs-node-core`. These changes unlock `ssh2`, `dockerode`, `docker-modem`, `testcontainers`, `http2-wrapper`, `msw`, `nock`, `jest-resolve`, and `got` on Lite. Top-5,000 npm package pure-JS Node-loadable parity against Node 24 LTS and 26 reaches 98.26% on V8 and 97.25% on Lite.
- Fixed macOS and Windows portability issues, including `vaeljs-napi` `cfg(unix)` libc support, Lite Unix socket unlink, Windows NTFS / dgram fixes, and macOS stat / symlink tests; added Tier 3B CI sharding.
- Fixed V8 `vael:test` drain ordering by chaining host timers so `deno_core` dispatches unhandled rejections before the summary while preserving the `testSettle` polling budget.

## [0.0.0-alpha.22] - 2026-12-17

> **Alpha Pre-Release Notice:** `v0.0.0-alpha.22` supersedes `v0.0.0-alpha.21` (which published all 18 crates to crates.io without GitHub Release binaries after smoke tests caught three cross-platform issues), delivering the full `v0.0.0-alpha.21` feature set and breaking changes (`vael:env` → `vael:os/env`, `vaelworks/vaeljs` migration, `@vaeljs/types` rename with npm publish paused, `vael:otel`, interactive REPL, `Vael.permissions` Phase 1 policy/manifest infrastructure without CLI/runtime enforcement yet, and 598 hardening remediations) together with the three smoke fixes below. `latest.txt` remains at `v0.0.0-alpha.20` until the `v0.0.0-alpha.22` GitHub Release assets are live.

### Fixed

- **BusyBox / multicall `argv[0]` preservation (`vaeljs-std`):** Preserve the selected allowlisted applet path via Unix `CommandExt::arg0` while executing the canonicalized target; reject canonicalization failures and multi-component relative names. Fixes Alpine musl command substitution (`exit 127`).
- **V8 `vael:test` runner drain ordering (`vaeljs-builtins`):** Ensure `testDrain` crosses a host event-loop turn before snapshotting unhandled rejections on runtimes without a synchronous flush hook (`deno_core`); fail closed with `VAEL_TEST_DRAIN_FAILED` if timer creation fails.
- **Lite `node:http2` graceful close and test cleanup (`vaeljs-lite-core`, `tests/js/shared/node_http2_transport.test.js`):** Add TLS `close_notify`, write half-close (`Shutdown::Write`), and a non-blocking deadline- and 64 KiB byte-capped raw-TCP inbound drain before final shutdown to protect in-flight `GOAWAY` frames from Windows TCP `RST` (`WSAECONNRESET` 10054); tighten `reset_is_clean_close` and bound shared transport test cleanup with `try/finally`.


## [0.0.0-alpha.21] - 2026-12-17

> **Alpha Pre-Release Notice:** This prerelease introduces breaking module and repository changes; review migration notes before upgrading. `latest.txt` remains at `v0.0.0-alpha.20` until the `v0.0.0-alpha.21` GitHub Release assets are live.

### Breaking Changes

- **`vael:env` moved to `vael:os/env`** across `vaeljs-builtins`, `vaeljs-core`, `vaeljs-lite-core`, `vaeljs-dts`, `vaeljs-lsp`, and `vaeljs-playground-wasm`, including tests and documentation. There is no legacy alias; update imports to `vael:os/env`. The `vael:env` name is reclaimed for the multi-tool namespace.
- **Repository and organization migrated to `github.com/vaelworks/vaeljs`.** Installer defaults, manifests, crate metadata, and documentation now use the new repository location.
- **TypeScript declarations npm package metadata and entry points renamed from `@neotales/types-vaeljs` to `@vaeljs/types`** (`@vaeljs/types/v8`, `@vaeljs/types/lite`, `@vaeljs/types/vael`, `@vaeljs/types/vael/modules`). npm publication of `@vaeljs/types` is currently paused (see `RELEASE.md`); generate declarations locally with `vjs types --out-dir ./types` or `vjs-lite types --out-dir ./types`, or use the `types/` directory bundled in release archives.

### Added

- Added opt-in native `vael:otel` OTLP/HTTP export for logs, traces, and metrics in both `vjs` and `vjs-lite` behind the `vael-otel` Cargo feature (never default, native-only, no new packages or policy exemptions): strict allowlisted config/env resolution with SSRF/loopback policy, protobuf and JSON codecs with gzip/none, bounded retry/queue/worker lifecycle, explicit flush/shutdown/disposal, metric reader/visitor integration, TypeScript declarations and LSP indexing, and real-binary loopback collector E2E tests.
- Added the first-party interactive REPL shell to both `vjs` and `vjs-lite` (`repl` subcommand, plus bare no-argument entry on a TTY with the legacy non-TTY error preserved). Shared native terminal controller, raw/cooked/batch modes, escape decoder and grapheme-aware line editor, bracketed paste, Tab completion, reverse history search, bounded XDG history (`0600`, lock/merge/atomic replace, `--no-history` / `--history-file` / `VAEL_REPL_HISTORY`), `.help`/`.exit`/`.clear`/`.break`/`.editor`/`.load`/`.save`/`.modules`, source transcript, and Ctrl+C interrupt with realm reset; V8 and Lite consume `Runtime::into_repl()` through the shared `vaeljs-std/repl` controller. Added piped and real Unix `openpty`/Windows ConPTY integration corpora for both binaries plus `repl`-only CI feature and engine-isolation checks.
- Added `Vael.permissions` Phase 1 policy, configuration, and flag-parser infrastructure in `vaeljs-module-policy` and `vaeljs-manifest`, including `vael.jsonc` and environment policy configuration. CLI wiring and runtime enforcement are not yet enabled in `v0.0.0-alpha.21`; `--allow-*`, `--deny-*`, and `--only-explicit` are not enforced by `vjs` or `vjs-lite`.
- Added `THIRD_PARTY_NOTICES.md` license attribution to release archives.

### Security & Hardening

- Remediated 598 findings across Waves 1–3A and 2B in 29/80 module families, closing all 6/6 Critical findings. Coverage includes `vael:assert`, `vael:ansi`, `vael:chars`, `vael:fmt`, `vael:path`, `vael:slices`, `vael:strings`, `vael:uuid`, `vael:error`, `vael:results`, `vael:concurrency`, `vael:resilience`, `vael:config`, `vael:dotenv`, `vael:console`, `vael:stdio`, `vael:test`, `vael:cron`, `vael:fs`, `vael:fs/acl`, `vael:archive`, `vael:template`, `vael:html`, `vael:age`, `vael:crypto`, `vael:keepass`, `vael:ssh`, `vael:exec`, `vael:os/env`, `vael:os/*`, and `vael:unix/*`. Highlights include per-runtime environment overlay isolation, BatBadBut `.bat`/`.cmd` execution blocking in `vael:exec`, Windows 128-bit `FileIdInfo` SFTP handle anchoring, and cross-OS parity fixes.
- Hardened and accelerated CI with `mr-boxington` (`mbx 2.2.0`) and SHA-256-pinned offline `mold 3.0.0` on Linux.

## [0.0.0-alpha.20] - 2026-12-16

> **Alpha Pre-Release Notice:** `v0.0.0-alpha.20` supersedes [`0.0.0-alpha.19`](#000-alpha19---2026-12-15) (which published all 18 crates to crates.io without GitHub Release binaries after release smoke tests caught a missing UID/GID passwd entry in the Alpine 3.21 musl smoke image and an off-heap `Uint8Array` GC churn flake in `node_top1000_compat.test.js`), delivering the full `v0.0.0-alpha.19` feature set and breaking changes (`vael:s3`, `vael:config`, `vael:config/keepass`, `vael:log`, `vael:trace`, `vael:metrics`, dynamic musl `linux-{amd64,arm64}-musl` targets, XDG installers, `ureq 3.6.0`, pinned `rusty_v8 v158.1.0`) together with both smoke fixes. `latest.txt` remains at `v0.0.0-alpha.18` until the `v0.0.0-alpha.20` GitHub Release assets are live.

### Fixed

- Added the smoke runner's UID/GID passwd entry to the Alpine 3.21 musl image, passing the host IDs as build arguments so container startup succeeds under the runner's numeric user.
- Reworked `node:util` finalization GC churn to retain flattened on-heap strings and boxed objects across macrotask yields, promoting allocations into old space instead of relying on off-heap `Uint8Array` backing stores.

## [0.0.0-alpha.19] - 2026-12-15

### Breaking Changes

- Linux release archive slugs now identify libc explicitly: `linux-{amd64,arm64}-glibc` and `linux-{amd64,arm64}-musl`. Releases contain eight targets and 34 assets, including `install.sh` and `install.ps1`.
- Installers use shared XDG bin (`~/.local/bin` / `%LOCALAPPDATA%\Programs\bin`) and `XDG_DATA_HOME/vaeljs`; `VAEL_INSTALL_DIR` selects the binary directory directly, with `~/.vael/bin` migration guidance. Added offline `--check` / `--self-test`, `ARCH` / `VAEL_ARCH` / `VAEL_LIBC` controls, root-install refusal by default, and Alpine `libgcc` / `libstdc++` runtime prerequisite guidance.

### Added

- Added `vael:s3`: Bun-inspired S3-compatible storage with `S3Client`, `S3File`, async and `*Sync` APIs, SigV4 signing/presigning, smart AWS/MinIO/R2/Garage/Ceph/B2/LocalStack addressing, incremental streaming and multipart writer with `Symbol.asyncDispose` and abort cleanup. `ureq 3.6.0` defaults fail closed for SSRF and HTTPS.
- Added `vael:config` and `vael:config/keepass`: immutable layered snapshots, seven built-in providers, modular feature flags, custom JS `ConfigProvider` / `defineProvider`, `ConfigBuilder` / `createBuilder`, redacted `SecretValue`, `explain(path)` provenance, lossless `getBigInt`, Standard Schema v1 validation, and runtime environment/VFS isolation.
- Added zero-Tokio, wasm-safe `vael:log`, `vael:trace`, and `vael:metrics`: structured logging with NDJSON/Pretty Console exporters and redaction; W3C trace context, spans, private async-context and opt-in fetch propagation; bounded metrics, cardinality guard, Prometheus and Console Summary renderers, and custom provider contracts.
- Added dynamic musl Linux targets with full `node:ffi` `dlopen()` support, built and smoke-tested on digest-pinned Alpine 3.21. Pinned rusty_v8 v158.1.0 archives and bindings for all eight release lanes; added read-only SBOM generation and draft byte/attestation/smoke verification before promotion.

### Changed / Fixed

- Migrated blocking HTTP transport from `ureq 2.12.1` to `ureq 3.6.0`, removing the obsolete `webpki-roots 0.26.11` skip and adding streaming wire-status text and deterministic DNS phase deadlines.
- Updated `deno_core` to `0.414.0` (`v8 158.1.0`), `codeql-action` to `v4.39.6`, and `taiki-e/install-action` to `v2.91.0`; hardened `.github/dependabot.yml`.
- Eliminated Win32 `SidType*` build warnings and hardened three flaky CI tests: `fs_slow_native_read_and_write_do_not_block_timers`, `node:util aborted` GC churn, and `node_quic_parity` test 5.

## [0.0.0-alpha.18] - 2026-12-14

> **Alpha Pre-Release Notice:** `v0.0.0-alpha.18` supersedes [`0.0.0-alpha.17`](#000-alpha17---2026-12-14) (which published all 18 crates to crates.io without GitHub Release binaries after `macos-amd64` smoke tests caught a `node:http2` Lite session teardown race), delivering the full `v0.0.0-alpha.17` feature set and breaking changes (`vael:fs` renames, `neotales-* 0.1.x`, and `deno_ast 0.54.0` — see [`0.0.0-alpha.17`](#000-alpha17---2026-12-14)) together with the Lite HTTP/2 teardown fix. `latest.txt` remains at `v0.0.0-alpha.16` until the `v0.0.0-alpha.18` GitHub Release assets are live.

### Fixed

- **`node:http2` Lite session teardown race (`vaeljs-lite-core`, `vaeljs-node-core`, `tests/js/shared/node_http2_parity.test.js`):**
  - Settled `close_ops` exclusively from `Driver::finish()` after an atomic `session.lock()` section marks the session finished and drains every queued command and parked stream op, preventing JS from waking mid-teardown and queueing ops that no driver will ever settle.
  - Held `session.lock()` across the finished/stopped check, promise creation, and command push in `submit()`, resolving finished idempotent ops cleanly and returning rejected promises rather than synchronous throws on finished non-idempotent ops.
  - Drained parked stream `next`/`terminal` ops on `Release` and finished stream-close/release slot retirement (`NH2-02`), and refused to park stream waiters after driver exit.
  - Guarded JS teardown paths (`session.destroy`/`close`/`goaway`, `stream.destroy`/`_final`/consume, `finishServerStream`, server informational/`close`/`destroy`, and session/stream pumps) so synchronous host throws cannot strand callbacks or surface unhandled rejections, and retired server streams end cleanly.
  - Added Rust and shared JS regression tests covering rapid close/destroy teardown and held streams across driver exit.

## [0.0.0-alpha.17] - 2026-12-14

> **Alpha Pre-Release & Breaking Change Notice:** `v0.0.0-alpha.17` expands the workspace to **18 crates** (adding `vaeljs-sqlite`, `vaeljs-ffi`, and `vaeljs-napi`), brings both `vjs` and `vjs-lite` to **54 `node:*` built-in modules** (`52` on Lite without `timers`), adds transport-only `node:quic` Phase 1, real zero-Tokio `node:http2` on Lite + V8 parity, `node:sqlite`, `node:ffi`, `node:sea`, `node:repl`, opt-in V8 `vaeljs-napi` native addons, native global `URL`/`URLSearchParams`, and WinterTC `"vael"` npm conditional `exports`/`imports`, and graduates all 24 `neotales-*` dependencies to `0.1.x` alongside `deno_ast 0.54.0`. **Review Breaking Changes before upgrading** (`vael:fs` method renames and `neotales-* 0.1.x` / `deno_ast 0.54.0` behavioral changes). `latest.txt` remains at `v0.0.0-alpha.16` until the `v0.0.0-alpha.17` GitHub Release assets are live.

### Breaking Changes

- **`vael:fs` method renames (`vaeljs-builtins`, `vaeljs-core`, `vaeljs-lite-core`, `vaeljs-dts`):** `copy`/`copySync` are now `cp`/`cpSync`, `utime`/`utimeSync` are now `utimes`/`utimesSync` (including `FsFile.utimes`/`FsFile.utimesSync`), `isdir`/`isdirSync` are now `isDir`/`isDirSync`, and `isfile`/`isfileSync` are now `isFile`/`isFileSync`; the old names are removed with no aliases. Parameter shapes are unchanged (`readTextFile`/`writeTextFile` aliases remain), and the TypeScript option interfaces are renamed to `CpOptions`/`RmOptions` with `CopyOptions`/`RemoveOptions` retained as compatibility type aliases.
- **`neotales-env 0.1.0` shell rendering & fallibility (`vael:env`, `vaeljs-std`):**
  - Updated `EnvDiff.render()` shell syntax: POSIX `sh`/`bash`/`zsh` emit `unset -v`, `fish` emits `set -eg`, and `nushell` emits double-quoted assignments and `hide-env --ignore-errors`.
  - `EnvDiff.render()` is now fallible and throws `VAEL_ENV_INVALID_OPTION` when a recorded `PATH` entry or Nushell key is invalid/collides.
  - `neotales-env::process` is now read-only; host environment mutation (`set`/`remove`/`set_path`/`prepend_path`/`append_path`) lives behind the `vaeljs-std` host boundary.
- **`neotales-resilience 0.1.0` & `neotales-retry 0.1.0` event & budget semantics (`vael:resilience`, `vaeljs-builtins`, `vaeljs-dts`):**
  - `CircuitBreaker` state transitions (`breaker_open`, `breaker_half_open`, `breaker_closed`) and `Policy.hedge` launches now emit `ResilienceEvent` with `kind: "transition"` (replacing the previous `"rejected"`/`"success"`/`"failure"` event kinds for those transitions).
  - `retry` / `retrySync` now enforce the `neotales-retry 0.1.0` `fits` gate, stopping before scheduling a retry delay that would end at or past `budgetMs`.
- **`neotales-keepass 0.1.0` stricter OTP, preset & limit validation (`vael:keepass`, `vaeljs-std`, `vaeljs-dts`):**
  - `verifyTotp()` and `verifyHotp()` now throw `VAEL_KEEPASS_INVALID` when the decoded secret is under 16 bytes (128 bits) or the window/lookahead exceeds bounds, rather than returning `false`.
  - `writeOtp` is fallible on oversized URIs (`VAEL_KEEPASS_MALFORMED`) or entropy failure (`VAEL_KEEPASS_RANDOM`); the `compatible` save preset now uses GZip compression (`AES-KDF`, 600,000 rounds, GZip); `Limits` enforces tightened `standard` defaults for new XML/binary-pool/icon/custom-data caps and clamps per-record `max_binary_record_bytes` when `maxBinaryBytes` is lowered, while preserving KDBX 3 read support (`allow_kdbx3`).
- **`neotales-exec-script 0.1.2` task runner semantics (`vaeljs`, `vaeljs-lite`):**
  - Upgraded to the `Block` AST (`for`/`while`/`continue` support); `$#` expands to the forwarded argument count (and suppresses appending), `$0` binds to `vrun` at index zero, and unbound numeric positional references now expand to empty string rather than failing startup.
  - `${VAR:=...}` stores the expanded operand (instead of raw text), and `${1:=...}` fails startup with `PositionalAssignment`.
- **`deno_ast 0.54.0` TypeScript strip diagnostics (`vaeljs-module-policy`):**
  - Non-erasable TypeScript constructs (`enum`, `namespace`, parameter properties, `import =`, `export =`, angle-bracket casts) now report generic `[UnsupportedSyntax] Unsupported syntax` alongside the module specifier instead of construct-specific SWC diagnostics, and erased `import type` statements retain a trailing `;` on the blanked line.

### Added

- **WinterTC `"vael"` npm export/import condition (`vaeljs-npm`, `vaeljs-core`, `vaeljs-lite-core`):** `package.json` `"exports"` and `"imports"` (`#...`) now match the native runtime condition `"vael"` on both `vjs` (V8) and `vjs-lite` (QuickJS). `ACTIVE_CONDITIONS` is `["vael", "import", "default"]` (so `--no-npm-cjs` still ignores `"node"`), `NODE_IMPORT_CONDITIONS` is `["vael", "node", "import", "default"]`, and `REQUIRE_CONDITIONS` is `["vael", "node", "require", "default"]`. JSON key insertion order still decides the winner, nested condition objects such as `"vael": { "types": ..., "default": ... }` and `"vael": { "import": ..., "require": ... }` recurse, and explicit `"vael": null` fails closed without falling through to `"node"`/`"import"`/`"default"`. GitHub package installs match `"vael"`, `"import"`, and `"default"` in JSON key order and no longer mistake condition keys (`"bun"`, `"deno"`, `"node"`, `"types"`) for subpath exports. Added unit tests and cross-engine runtime tests for import and confined `require()` paths.
- **Transport-only `node:quic` Phase 1 (`vaeljs-node-core`, `vaeljs-core`, `vaeljs-lite-core`, `vaeljs-dts`, `node-quic`):** Added the shared sans-I/O QUIC engine over `quinn-proto 0.11.19` (`rustls` 0.23 `ring`, RFC 9000/9001/9221; zero Tokio, zero `quinn-udp`, zero `windows-sys` split) with V8 (`tokio::net::UdpSocket`) and zero-Tokio Lite (`HostReactor` + one blocking `std::net::UdpSocket` receiver thread per endpoint with bounded read timeouts) drivers. `node:quic` provides `connect`, `listen`, `listEndpoints`, `QuicEndpoint`, `QuicSession`, `QuicStream`, `QuicError`, and frozen `constants` with bidirectional/unidirectional streams, RFC 9221 datagrams, ALPN, SNI, `certs`/`keys`/`ca`, fail-closed `rejectUnauthorized`, `reno`/`cubic`/`bbr`, bounded 16 MiB stream/datagram buffers, 16/64/256 endpoint/session/stream caps, handshake and idle timeouts, seamless stream-slot retirement, and `ref()`/`unref()`. HTTP/3, QPACK, qlog, and 0-RTT remain explicit `ERR_NOT_IMPLEMENTED`. Native builds enable `node-quic` by default; `wasm32`, `--no-default-features`, and `--no-default-features --features node-compat` omit `quinn-proto` entirely.
- **Real zero-Tokio `node:http2` on `vjs-lite` and completed V8 parity (default `node-http2` feature):**
  - **Lite wire transport (`vaeljs-lite-core/src/node_http2.rs`):** Added `simoom-h2 0.2.0` (Apache-2.0, `#![forbid(unsafe_code)]`, zero Tokio/hyper) behind `node-http2 = ["node-compat", "dep:simoom-h2"]` on native targets. h2c and TLS/ALPN client sessions, `createServer`/`createSecureServer` with `allowHTTP1` fallback into the Lite HTTP/1 parser, multiplexed streaming, trailers, flow-control backpressure, 1xx responses, RFC 8441 `:protocol` extended CONNECT, custom 8-byte PING payloads, GOAWAY/RST_STREAM, bounded sessions/streams/write budgets, and Rapid Reset handling. `--no-default-features`, `node-http2`-off builds, and `wasm32` stay free of `simoom-h2`; transport entry points remain `ERR_NOT_IMPLEMENTED` there.
  - **V8 parity (`vaeljs-core`, `vaeljs-node-core/src/js/http2.js`):** Added RFC 8441 extended CONNECT, `additionalHeaders`/1xx informational responses, `Http2ServerResponse.appendHeader`/`flushHeaders`/`setTrailer`/`sendDate`/`writeContinue`/`writeEarlyHints`/`writeInformation`, `respondWithFile`/`respondWithFD` with bounded `node:fs` reads, `req.rawTrailers`, and live `session.state`/`stream.state` snapshots. h2 0.4.21 engine limits (custom PING payload, client GOAWAY/debug data, post-handshake client SETTINGS, no server push) are documented and reported honestly.
  - **Tests and types:** Added cross-engine `tests/js/shared/node_http2_parity.test.js` (h2c/TLS/allowHTTP1, multiplexing and 256 KiB streaming, trailers, 1xx, extended CONNECT, custom PING, GOAWAY, RST_STREAM, file responses, helpers, state, Rapid Reset bounds) and upgraded `vaeljs-lite-core/tests/node_lite_net.rs` to a real h2c roundtrip. Updated `vaeljs-dts/types/node/http2.d.ts`, Lite READMEs, and the root compatibility table.

- **Complete synchronous `node:sqlite` on V8 and QuickJS (`vaeljs-sqlite`, `vaeljs-core`, `vaeljs-lite-core`):** Added a standalone zero-Tokio `node-sqlite` default feature backed by `rusqlite 0.43.0` (`bundled`, no `session`/`libclang`) and a shared engine-neutral Rust helper. Both engines now expose `DatabaseSync`/`Database`, `StatementSync`/`Statement`, `Session`, `SQLTagStore`, `backup`, and all 45 SQLite constants, with `limits`, `enableDefensive`, `location(dbName)`, scalar functions and aggregates, authorizer composition, `serialize`/`deserialize`, online backup progress, `stat`/`resetStats`, bounded LRU tag stores, full parameter binding (`undefined`, booleans, BigInt, every `ArrayBufferView` and `ArrayBuffer`), and `returnArrays`/`allowUnknownNamedParameters`/`readBigInts`. Extension loading fails closed with `ERR_INVALID_STATE`; SQLite session APIs throw `ERR_NOT_IMPLEMENTED`; the mandatory sandbox authorizer cannot be relaxed by user callbacks. `SUPPORTED_LITE_NODE_MODULES` now matches V8, excluding `node:sqlite` on `wasm32`.
- **`node:ffi` (`vaeljs-ffi`, `vaeljs-core`, `vaeljs-lite-core`, `vaeljs-dts`):** Added native FFI on `vjs` and `vjs-lite` (default `node-ffi` feature, excluded on `wasm32`): prefix-only `DynamicLibrary`, `dlopen`/`dlclose`/`dlsym`, pointer reads/writes for every primitive type, `exportArrayBuffer`/`exportArrayBufferView`/`exportString`/`exportBuffer`, `toString`/`toArrayBuffer`/`toBuffer` (`copy: false` aliases native memory), `getRawPointer`, frozen null-prototype `types`, `suffix`, and thread-checked libffi `registerCallback`/`unregisterCallback`/`refCallback`/`unrefCallback`. The new engine-neutral `vaeljs-ffi` crate is the only crate linking `libloading 0.8.9` and `libffi 5.3.0`; it has zero V8/QuickJS/tokio/hyper dependencies. Open libraries (64), active callbacks (256), and byte transfers (64 MiB) are bounded; null pointers, integer overflow, and prototype pollution are rejected with Node v26 error codes. `getCurrentEventLoop()` throws `ERR_NOT_IMPLEMENTED` because VaelJS has no libuv loop. Runtime policy exposes `with_allow_ffi(false)` / `ERR_ACCESS_DENIED`, and `virtual-fs` Lite builds keep Node compatibility disabled.
- **Opt-in Node-API native addons (`vaeljs-napi`, `native-addons` feature, off by default):** Experimental V8-only loading of trusted local `.node` addons via `vjs --allow-native` / `process.dlopen` / confined CommonJS `require()`. `vjs-lite` rejects `--allow-native` fail-closed and remains free of `vaeljs-napi`/`libloading`. Native code has full process authority; never enable for untrusted scripts.
- **`node:sea`** (`vaeljs-core`, `vaeljs-lite-core`, `vaeljs-dts`):** Added the prefix-only `node:sea` module with `isSea`, `getAsset`, `getRawAsset`, `getAssetAsBlob`, and `getAssetKeys`. Normal processes report `isSea() === false` and throw `ERR_NOT_IN_SINGLE_EXECUTABLE_APPLICATION`; embedders inject a bounded read-only bundle through `RuntimeOptions::with_sea_assets` (`vaeljs_node_core::sea::SeaAssets`). Reads always copy into fresh `ArrayBuffer`/`Blob` values, and `sea` is no longer rewritten from the bare specifier. `node:sea` is included in `wasm32` builds; `node:repl` is not.
- **`node:repl` (`vaeljs-core`, `vaeljs-lite-core`, `vaeljs-dts`):** Added the Node v26 REPL surface: `start`, `writer` (mutable `.options`), `REPLServer` extending `readline.Interface`, `REPL_MODE_SLOPPY`, `REPL_MODE_STRICT`, `Recoverable`, `isValidSyntax`, the mutable `builtinModules`/`_builtinLibs` accessors, dot commands (`.break`, `.clear`, `.exit`, `.help`, `.save`, `.load`, and terminal-only `.editor`), `defineCommand`, `setupHistory`, and multiline recovery via `host.vmCheck`. `useGlobal: false` evaluates in a native `node:vm` realm on Lite and through `vm.compileFunction` context extensions on V8. `node:repl` is excluded on `wasm32` alongside `node:vm`.

### Changed

- **Behavior — Node compatibility counts:** `vjs` now exposes `54` `node:*` modules and `vjs-lite` exposes `54` (`52` without `timers`). `module.builtinModules` lists prefix-only `node:sea`, `node:quic`, `node:sqlite`, and `node:ffi` and the bare `repl` name; bare `quic`, `sqlite`, and `ffi` names never resolve.
- **Native `URL` and `URLSearchParams` across all builds (`vaeljs-builtins`, `vaeljs-core`, `vaeljs-lite-core`):** Moved WHATWG `URL` and `URLSearchParams` from `node-compat` into the standalone native Web platform layer (`web-url` feature in `vaeljs-builtins`), making them available on `globalThis` under `--no-node-compat`, `--no-default-features`, workers, and `wasm32` (`virtual-fs`), while `node:url` re-exports the exact same realm-local constructors (`globalThis.URL === url.URL` and `globalThis.URLSearchParams === url.URLSearchParams`) and `vaeljs_node_core::url` delegates its public Rust API (`MAX_URL_BYTES`, `ParsedUrl`, `UrlComponent`, `parse_url`, `update_url`) to `vaeljs_builtins::web_url`.
- **Dependency Upgrades (`Cargo.toml`, `deny.toml`, lockfiles):**
  - Graduated all 24 `neotales-*` workspace dependencies from `0.0.0-alpha.*` to `0.1.x`: `neotales-age`, `neotales-ssh`, `neotales-keepass`, `neotales-gotmpl`, `neotales-sprig`, `neotales-resilience`, `neotales-retry`, `neotales-dotenv`, `neotales-env`, and `neotales-args` at `0.1.0`; all 12 `neotales-dbapi*` / `neotales-migration*` crates (plus transitive `neotales-dbapi-tls`, `neotales-tokio-postgres`, and `neotales-mysql-wire`) at `0.1.1` (which also permits `ABORT` clauses on SQLite in `trusted_sql::preflight`); and `neotales-exec` / `neotales-exec-script` at `0.1.2`.
  - Upgraded third-party dependencies to `deno_ast 0.54.0` (`swc_ecma_visit =30.0.0`), `rustls 0.23.49`, `indexmap 2.15.0`, and `socket2 0.6.7`, and refreshed root and standalone lockfiles (`tokio 1.54.2`, `httpdate 1.0.4`, `hyper-util 0.1.22`). Kept `libloading` pinned at `=0.8.9` to preserve single-version engine isolation, and pruned obsolete `deny.toml` skips (`bit-vec 0.9.1`, `siphasher 0.3.11`, `synstructure 0.13.2`).
- **Hardening (`vaeljs-std`, `vaeljs-dbapi`):** `vael:template` rejects out-of-range integer conversions (`i64`) cleanly, and in-memory SQLite databases run the same `check_trusted_script` preflight as file-backed migrations.

### Fixed

- **Windows & Cross-Platform Build / Test Reliability (`vaeljs-core`, `vaeljs-node-core`, `vaeljs-lsp`, `.github/workflows/`, `.gitleaks.toml`):** Normalized Windows `EISDIR` handling in `node:http2` `respondWithFile`, hardened peer-close RST test flakes and file-option cleanup, restored `vael-http` default features and used `_time64` on Windows in `node:ffi` tests, updated `vaeljs-lsp` Lite profile assertions for `node:sqlite` and `node:quic`, hardened MSVC developer environment / linker discovery on Windows runners, and allowlisted the throwaway HTTP/2 test PEM in `.gitleaks.toml`.

## [0.0.0-alpha.16] - 2026-12-12

### Breaking

- **Rust source-compatibility (`vaeljs-core`, `vaeljs-lite-core`):** Publicly re-exported `TestReport` gained `pub skipped: u32` (counting skipped, filtered, or todo managed `node:test` cases). Exhaustive struct literals and pattern matches on `TestReport` must initialize `skipped: 0` (or use `..Default::default()`) and match with `..`.

### Added

- **Expanded `node:*` built-ins (`50` on V8 / `49` on Lite, `47` on Lite without `timers`):**
  - **V8 `node:http2` server (`vaeljs-core`, `node-http2`):** Added HTTP/2 server support over TCP and TLS with ALPN negotiation, `allowHTTP1` fallback to the HTTPS parser, bounded HTTP/1 buffering, framing checks, and stream backpressure/close handling.
  - **Lite zero-Tokio Node networking (`vaeljs-lite-core`, `node-compat`):** Added native `node:net`, `node:tls` (`rustls`), `node:dns`, `node:dns/promises`, `node:http`, and `node:https` over `HostReactor`; `node:http2` exposes settings and module exports on Lite without wire transport (transport entry points fail with `ERR_NOT_IMPLEMENTED`).
  - **UDP sockets (`node:dgram`):** Added IPv4/IPv6 UDP sockets across V8 (cancellable Tokio readiness) and zero-Tokio Lite (`HostReactor`).
  - **Confined `node:vm` (`docs/node-vm.md`):** Added main-realm `Script`, `runInThisContext`, and `compileFunction` on V8 and QuickJS, plus bounded QuickJS guest realms (`createContext`, `runInContext`, `runInNewContext`, `DONT_CONTEXTIFY`; up to 32 contexts per runtime, 4,096 bridged keys). V8 guest realms remain unsupported (`ERR_NOT_IMPLEMENTED`); neither engine exposes `node:vm` as a hostile-code security boundary.
  - **Test runner, introspection, serialization, and SQLite:** Added `node:test` and `node:test/reporters` (TAP/JUnit integrated into CLI `test` runs), `node:sys`, `node:punycode`, expanded `node:v8` serialization (`serialize`/`deserialize` and native V8 heap/clone bindings), and V8-only `node:sqlite` (behind `vael-db` + `node-compat`, with safe PRAGMA allowlists and bounded statement slots).
  - **Asymmetric WebCrypto & `node:crypto` parity:** Added asymmetric WebCrypto (`ECDSA`, `Ed25519`, `RSA-PSS`, `RSASSA-PKCS1-v1_5`, `ECDH`, `X25519`) and expanded `KeyObject`, `generateKeyPair`, `sign`, and `verify` across both engines.
  - **`node:fs` descriptor callbacks and sibling wrappers:** Added `node:fs.read`, `write`, `close`, `fstat`, `fsync`, `ftruncate`, `truncate`, `symlink`, `readlink`, `chmod`, and `cp` callbacks on both engines (`util.promisify` preserves byte count and original input for `read` and `write`).
  - **Process/TTY, HTTP upgrade, and worker parity:** Added `node:http` `upgrade` event and socket ownership transfer, `node:tty` `getColorDepth`/`hasColors`, `node:process` branding/properties, and worker heap guard enforcement.
- **Native Web globals without Node compatibility:** Native `TextEncoder`, `TextDecoder`, and a WebCrypto subset (random values, UUIDs, SHA-2 digests, and raw HMAC import, sign, and verify) work with `--no-node-compat` on V8 and QuickJS (QuickJS requires `vael-crypto` or `node-compat` for WebCrypto; a text-only QuickJS build omits WebCrypto). Node compatibility extends WebCrypto without replacing the constructors or `crypto` singleton.
- **RFC 4226/6238 HOTP/TOTP HMAC-SHA1 interoperability:** `vael:crypto`, `node:crypto`, and raw WebCrypto HMAC accept SHA-1 for HOTP/TOTP interoperability. Unkeyed digests, KDF support, and the registered digest list are unchanged; SHA-1 HMAC JWK is unsupported.
- **`Vael.getBuiltInModule("node:*")` & JSR guide (`docs/jsr-publishing.md`):** Added `Vael.getBuiltInModule("node:*")` lookup on both native engines when Node compatibility is enabled, and documented guarded multi-runtime optional built-in lookups for JSR packages.
- **Cross-engine `vael:stdio` (`vael-stdio`):** Added native synchronous `stdin`, `stdout`, and `stderr` byte streams (plus `RuntimeOptions::with_stdin`) by default across V8 and QuickJS without Tokio, Node, or npm dependencies (absent on `wasm32`).
- **Confined `--local-cjs-root <dir>` (`vjs`, `vjs-lite`, `RuntimeOptions::with_local_cjs_root`):** Opt-in confined `createRequire()` root for local ESM scripts (requires Node compatibility; not inherited by workers or `node:vm`).
- **Read-only npm VFS, JSON roots, 128 MiB cold registry budget, and npm lifecycle policy:**
  - Mounted verified `npm:` package contents read-only in `node:fs` (metadata, sorted directory listings, and bounded read-only descriptors), added separate ESM facade support for CJS-package JSON root entrypoints, and gave default cold registry fetches a separate 128 MiB body budget (cache replays exempt; explicit total limits remain shared).
  - `add` and `install` ignore dependency lifecycle scripts by default with name warnings, add `--deny-lifecycle-scripts` and `--allow-scripts` selection, and verify detached `vael.scripts.lock` plans with `--script-key` Ed25519 keys (script execution remains disabled and returns unsupported).
- **`vael:ssh` in-memory SFTP & stderr helpers:** Added bounded in-memory `conn.sftp.readFile`/`readFileSync`, `readTextFile`/`readTextFileSync`, `writeFile`/`writeFileSync`, and `writeTextFile`/`writeTextFileSync` (default/max 64 MiB, `VAEL_SSH_INVALID_UTF8`), plus `SshExecResult.stderr`, `.text()`, and `.stderrText()`.
- **Per-manifest-entry compatibility config (`vael.jsonc` / `vael.json`):** Added `compat` (`nodeCompat`, `nodeGlobals`, `npmCjs`) resolution per manifest and workspace member, with `--no-config` skipping manifest discovery.

### Changed

- **Behavior — `--no-node-compat` keeps native Web globals:** Disabling Node compatibility no longer suppresses native `TextEncoder`, `TextDecoder`, or the WebCrypto subset (`crypto`, `Crypto`, `SubtleCrypto`, `CryptoKey`); scripts that polyfill these globals when absent should guard polyfills with feature checks.
- **Behavior — Default Lite exposes `vael:stdio` and zero-Tokio Node networking:** Default `vjs-lite` and `vaeljs-lite-core` builds now enable `vael:stdio` and native `node:net`, `node:tls`, `node:dns`, `node:dns/promises`, `node:http`, `node:https`, `node:dgram`, and real `node:http2` wire transport (the last behind the default `node-http2` feature); use `--no-default-features` or `virtual-fs` when embedding minimal surfaces.
- **Behavior — CLI script/task trailing arguments & `tasks run` alias:** Arguments after a script path or task name are forwarded literally (`process.argv` / `vael:os/proc` for scripts; appended to the final task command) instead of being parsed as CLI flags, and `vjs tasks run <task>` / `vjs-lite tasks run <task>` acts as an optional alias when no file or task named `run` exists.
- **Behavior — Separate SSH stderr capture (`vael:ssh`):** `SshConnection.exec()` and `execSync()` now capture remote stderr into `result.stderr` (up to `MAX_OUTPUT_BYTES` = 8 MiB per stream, failing and closing the connection if either stream exceeds the cap) rather than discarding stderr.
- **CLI compatibility precedence:** Manifest `compat` defaults are overridden by `VAELJS_NODE_GLOBALS` and CLI flags (`--node-globals`, `--no-node-globals`, `--no-node-compat`, `--no-npm-cjs`).

### Fixed

- **Node compatibility:** Fixed `tty.WriteStream.hasColors()` on V8 and exposed `tty.WriteStream` on Lite with the same color detection. Lite now preserves a numeric `Error.stackTraceLimit` in confined CommonJS so depd can capture the caller when loading Express and Koa.
- **QuickJS TLA & RegExp `/v` fixes (`vaeljs-rquickjs-core` `0.0.0-alpha.0`, `vaeljs-quickjs-sys` `0.0.0-alpha.0`):** Switched Lite from upstream `rquickjs` to the published `vaeljs-rquickjs-core` (`0.0.0-alpha.0`) and `vaeljs-quickjs-sys` (`0.0.0-alpha.0`) crates to fix top-level await settlement and rejection ordering across module graphs and RegExp `/v` parsing and matching; also deferred/quarantined unfinished TLA session namespaces, shared settlement and trailing drain job budgets, and preserved lazy `Error.captureStackTrace` semantics.
- **Streaming UTF-16 `TextDecoder` surrogate handling:** Streaming `utf-16le` and `utf-16be` `TextDecoder` no longer emits lone surrogates across chunk boundaries and resets state cleanly after fatal malformed input or a final flush (`Buffer` decoding is unchanged).
- **`node:fs` creation modes & descriptor/stream ownership:** Honored `mode` when creating files and directories (including filtered `cp` directory creation), validated callback and async `open` arguments before dispatch, and prevented orphaned descriptors or prototype-accessor interception during `ReadStream`/`WriteStream` and `FileHandle` handoff.
- **SFTP cleanup & `require(esm)` package URL preservation:** Required explicit EOF and acknowledged SFTP close/cleanup (preserving primary transfer errors), and preserved resolved package instance URLs during `require(esm)` preflight scans.
- **Cross-OS build & CI fixes (`vaeljs-std`, `eng/lan-verify.mjs`):** Gated Linux-only POSIX ACL error code imports, eliminated Windows target compiler warnings, pinned npm packages before nightly offline replay, scoped CI Rust build cache saves to `dev`, and added `eng/lan-verify.mjs` for pre-push native verification on internal runners.

## [0.0.0-alpha.15] - 2026-12-11

> **Alpha Pre-Release & Breaking Change Notice:** `vael:fs` switches to the async-first `@neotales/fs@0.0.0` API. Migrate synchronous callers to `*Sync` and replace removed APIs before upgrading. Public Rust and JavaScript APIs remain unstable. `latest.txt` now points to `v0.0.0-alpha.15`.

### Breaking Changes

- **Unsuffixed I/O is async.** Await operations such as `readFile`, `readTextFile`, `writeFile`, `writeTextFile`, `writeFileAtomic`, `stat`, `lstat`, `mkdir`, `copyFile`, `rename`, and `realpath`, or use their `*Sync` counterparts for blocking I/O. Directory, walk, and glob iterators use `for await...of` in their async forms.
- **`remove` was removed.** Use `await rm(path)` or `rmSync(path)`; both accept an optional options argument.
- **`exists` was removed, with no `existsSync` replacement.** Perform the intended operation directly to avoid a check-then-use race. Handle errors with the trap-free `isNotFoundError`, `isAlreadyExistsError`, and `isPermissionDeniedError` predicates or the typed `NotFoundError`, `AlreadyExistsError`, `SubdirectoryMoveError`, and `WalkError` classes with stable `VAEL_FS_*` codes.
- **The array-returning `readDir` was removed.** Use `readdir` or `readdirSync` for async or sync iterables of frozen `DirEntry` records, respectively.
- **Import from `"vael:fs"`.** All 81 runtime exports and 22 TypeScript types are available from the root module. `"vael:fs/acl"` remains independent.

### Added

- `@neotales/fs@0.0.0` API parity on `vjs` (V8), `vjs-lite` (QuickJS), and `wasm32` with `virtual-fs`. `open` and `create` (and their `*Sync` variants) return `FsFile` handles with `readable`/`writable` Web Streams, `[Symbol.dispose]`, and `lock`/`unlock` with native advisory locking.
- Added `walk`, `expandGlob`, recursive `copy` and `move`; `ensureDir`, `ensureFile`, `ensureLink`, `ensureSymlink`, and `emptyDir`; `mktemp` and `mkdtemp`; `chmod`, `chown`, `link`, `symlink`, `readlink`, `truncate`, and `utime`; and `isdir` and `isfile`, all with `*Sync` variants. Also added `cwd`, `uid`, `gid`, and `umask`.
- `FileInfo` now includes `Date` timestamps and Unix metadata alongside `modifiedMs` and `readonly`.

### Changed

- Kept strict UTF-8, `maxBytes` caps on both async and sync reads and writes, and `copyFile`'s `overwrite: false` default. Under `--no-node-compat`, `FsFile` uses private Web intrinsics without exposing new globals.
- Native no-clobber moves use atomic `RENAME_NOREPLACE` on Linux and `MoveFileExW(..., 0)` on Windows. Unix recursive copy and emptying pin directories with `openat`/`unlinkat`. Workers cannot change the process umask through `vael:fs` or `vael:unix/user`.
- `virtual-fs` uses stable inodes and preserves quota accounting across file operations.

### Fixed

- Replaced timing assumptions with a deterministic completion barrier in the worker backlog test, addressing a macOS ARM64 flake.
- Made `eng/ci-targeted-run.sh` compatible with macOS bash 3.2.

## [0.0.0-alpha.14] - 2026-12-11

> **Alpha Pre-Release Notice:** `v0.0.0-alpha.14` adds HTTP/2 clients, worker threads, default Web/WinterCG globals, and expanded npm compatibility across V8 and QuickJS. **Behavior change:** Web globals are now enabled without `--node-globals`; use `--no-node-compat` to suppress both Web globals and Node compatibility. Node-specific globals remain opt-in. Public Rust and JavaScript APIs remain unstable until `0.1.0` / `1.0.0`. `latest.txt` names `v0.0.0-alpha.14`.

### Added

- **HTTP/2, Worker Threads & QuickJS Parity:**
  - Added the Wave 2 `node:http2` client on `vjs`, behind the default-on `node-http2` feature, and `node:worker_threads` across `vjs` and `vjs-lite` (`Worker`, `MessageChannel`, `MessagePort`, `BroadcastChannel`).
  - Added QuickJS `Intl.Segmenter`, `WeakRef`, `FinalizationRegistry`, WebCrypto `CryptoKey` / `SubtleCrypto`, Top-Level Await, and worker port transfer support.
- **Default Web/WinterCG Globals (`vjs`, `vjs-lite`):**
  - Enabled streaming WHATWG `fetch` / `Headers` / `Request` / `Response`, `crypto` / `Crypto` / `SubtleCrypto` / `CryptoKey`, Web Streams, `TextEncoder` / `TextDecoder`, `URL` / `URLSearchParams`, `Blob` / `File` / `FormData`, `Event` / `CustomEvent` / `EventTarget`, `AbortController` / `AbortSignal`, `DOMException`, `structuredClone`, `MessageChannel` / `MessagePort` / `BroadcastChannel`, `queueMicrotask`, timers, and `performance` by default.
  - Kept Node-specific globals (`global`, `process`, `Buffer`, `setImmediate` / `clearImmediate`) opt-in via `--node-globals` / `VAELJS_NODE_GLOBALS`; `--no-node-compat` suppresses both layers.
- **Expanded `node:*` APIs for Top-1000 npm Parity:**
  - Added pure-Rust `idna` `node:url` `domainToASCII` / `domainToUnicode` and `urlToHttpOptions`; `node:module` `Module` and inert `_extensions` / `require.extensions` / `_findPath`; `node:util` `aborted(signal, resource)` and linear `parseEnv`; `node:process` `emitWarning` / `sourceMapsEnabled` / `setSourceMapsEnabled`; and `node:buffer` `SlowBuffer`.
  - Added fail-closed `node:child_process` `exec` / `execSync` (`ERR_UNSUPPORTED`), frozen `node:constants` / `fs.constants` prototype, and V8 `node:events` / `stream` / `module` default parity.
- **Reproducible Benchmarks & Upstream Compatibility:**
  - Added tracked `eng/bench/` benchmarks with a quiet-CPU baseline in `eng/bench/results.jsonl`, plus the upstream Node compatibility adapter `eng/node-compat/adapt.mjs` (32/32 passing, zero stale skips on both engines).

### Changed

- **Runtime & I/O Performance:**
  - Added lazy `node:*` / `vael:*` factory loading with `OnceLock` source caches (measured `vjs` cold startup 3.44× faster at 27.28 ms; `vjs-lite` 19.88 ms), HTTP/1.1 response framing/coalescing and `TCP_NODELAY`, 32 MiB filesystem preallocation, and `EventEmitter` own-property initialization.
- **npm & CJS Resolution Hardening:**
  - Added source-SCC cycle breaking and Kahn topological peer resolution, transitive `npm:` alias peer retry, budgeted diamond memoization, `../..` root fallback, single-version fallback for oversized packuments, bounded CJS export discovery, pre-parse JS/TS structural preflight, and an engine-native zero-argument default-parameter CJS wrapper.
  - Empirical compatibility with `--node-globals`: Top 100 **100/100 `vjs` / 90/100 `vjs-lite`**, Top 500 **441/500 / 425/500**, and Top 1000 **846/1000 / 820/1000**.
- **Dependencies:**
  - Upgraded workspace `serde`-fixed `neotales-*` dependencies and added `idna 1.1.0`.

### Fixed

- Hardened KeePass handle/promise boundaries, Lite `fetch` / `download` cancel/abort ordering, and QuickJS/V8 `MessagePort` / `BroadcastChannel` bounds and transfer safety.
- Fixed `--no-default-features` / `wasm32` configuration gates, rustdoc warnings, crate-root packaging preflight, and `tests/js/shared/fs.test.js` `TMPDIR` handling.

## [0.0.0-alpha.13] - 2026-12-10

> **Alpha Pre-Release Notice:** `v0.0.0-alpha.13` adds opt-in `--node-globals`, ES2025/TC39 `import ... with { type: "json" | "text" | "bytes" }` across V8 and QuickJS, hidden `globalThis.Deno` / `globalThis.__bootstrap` on V8, expanded `node:*` APIs (41 `node:*` modules on `vjs`, 32 on `vjs-lite`), CJS/ESM interop with confined synchronous `require(esm)`, `vaeljs-remote` / `vaeljs-npm` resolution and caching optimizations, and `vael.json` / `package.json` CLI UX improvements. Public Rust and JavaScript APIs remain unstable until `0.1.0` / `1.0.0`. `latest.txt` names `v0.0.0-alpha.13`.

### Added

- **Opt-In Node.js Globals (`vaeljs-node-core`, `vaeljs-core`, `vaeljs-lite-core`, `vaeljs`, `vaeljs-lite`):**
  - Added `--node-globals` / `VAELJS_NODE_GLOBALS` / `RuntimeOptions::with_node_globals` (default OFF), exposing 39 Node-compatible globals including a hardened `structuredClone`.
- **ES2025 / TC39 Import Attributes (`vaeljs-module-policy`, `vaeljs-core`, `vaeljs-lite-core`, `vaeljs-npm`, `vaeljs-remote`):**
  - Added `import ... with { type: "json" | "text" | "bytes" }` across both V8 (`vjs`) and QuickJS (`vjs-lite`) for local, `npm:`, remote/locked, and `virtual-fs` modules.
- **Expanded `node:*` APIs (`vaeljs-node-core`, `vaeljs-core`, `vaeljs-lite-core`, `vaeljs-dts`):**
  - Added `node:constants`, `node:v8`, Zstd support in `node:zlib`, `crypto.KeyObject` / `create*Key`, `fs.Dirent` / `fs.rmdir`, and V8 `async_hooks.createHook` (41 V8 / 32 Lite `node:*` modules).
- **CJS/ESM Interop (`vaeljs-module-policy`, `vaeljs-node-core`, `vaeljs-core`, `vaeljs-lite-core`):**
  - Added confined synchronous `require(esm)` on V8 and QuickJS, `fileURLToPath("npm://...")` plus confined `createRequire(import.meta.url)`, and a QuickJS `Error.prepareStackTrace` / `CallSite` shim.
- **CLI & Manifest UX (`vaeljs-manifest`, `vaeljs`, `vaeljs-lite`):**
  - Added `vael.json` alongside `vael.jsonc` auto-discovery and strict `--config` allow-listing, strict `package.json` `"scripts"` fallback for task execution, and bare package names in `vjs add` defaulting to `npm:`.

### Changed

- **V8 Host Global Hardening (`vaeljs-core`):**
  - Completely hid V8 `globalThis.Deno` and `globalThis.__bootstrap` and scrubbed internal ops across all runtime modes.
- **CJS Wrapper & Module Resolution (`vaeljs-module-policy`, `vaeljs-node-core`, `vaeljs-npm`, `vaeljs-core`, `vaeljs-lite-core`):**
  - Switched CJS execution to an outer-closure wrapper, exposed callable `require('events'|'stream'|'assert')` shapes and enumerable `Buffer` statics, respected Node `NODE_IMPORT_CONDITIONS`, and upgraded CJS static named-export synthesis.
- **`vaeljs-remote` & `vaeljs-npm` Tier-1 Performance & Resolution:**
  - Enabled abbreviated npm packuments (`Accept: application/vnd.npm.install-v1+json`), pre-download `optionalDependencies` platform filtering, trailing-slash / directory-index / tar `./` normalization, native-binary and nested `node_modules/` skips before the 16 MiB cap, `npm:` alias protocol dependencies, and batched CAS durability.

### Fixed

- **Build & Feature Matrix (`vaeljs-core`, `vaeljs-lite-core`):**
  - Cleaned up solo `node-compat` `#[cfg]` gates and QuickJS `--no-default-features` `prepareStackTrace` compilation.

## [0.0.0-alpha.12] - 2026-12-09

> **Alpha Pre-Release Notice:** `v0.0.0-alpha.12` adds confined `npm:` CommonJS, `vjs add` / `vjs install` with `vael.lock` v2 (`npm:`, `jsr:`, `github:`/`gh:`), Deno-style `vael.jsonc` tasks, cross-platform installers, and a `node:*` compatibility expansion (Phases 1–3C) on both `vjs` and `vjs-lite`. No public API removals. `npm:` CommonJS is on by default and rejected again with `--no-npm-cjs`. Existing npm-only `vael.lock` v1 files still load; `add` and `install` write v2. Public Rust and JavaScript APIs remain unstable until `0.1.0` / `1.0.0`. Hosted `latest.txt` names `v0.0.0-alpha.12`.

### Added

- **Confined `npm:` CommonJS (`vaeljs-module-policy`, `vaeljs-npm`, `vaeljs-node-core`, `vaeljs-core`, `vaeljs-lite-core`, `vaeljs`, `vaeljs-lite`):**
  - Added a CJS load kind, `deno_ast` export lexer, confined CJS resolver, and shared `npm_cjs.js` runtime across `vjs` and `vjs-lite`.
  - Opt-in local bundled CJS and bare-builtin embedder hooks (`vaelflow`). `--no-npm-cjs` keeps `npm:` ESM loading and rejects CommonJS package files.
- **`node:*` Compatibility, Phases 1–3C (`vaeljs-node-core`, `vaeljs-core`, `vaeljs-lite-core`, `vaeljs-dts`):**
  - Streaming `node:child_process.spawn` / `stdio`, `process.env` forwarding, and `process.getBuiltinModule`.
  - 15 callback `node:fs` APIs, `Buffer` paths, `utimes`, and recursive `readdir` on V8 and QuickJS.
  - Incremental streaming `node:zlib`, `flush`, and pure-Rust `brotli 9.1.5` on V8 and QuickJS.
  - Legacy `node:url` (`parse` / `format` / `resolve` / `Url`), linear ReDoS-free `node:util.debuglog` / `debug`, `Stream` / `util.inherits`, and Node 26 empty-EOF `readable`-listener parity.
  - Callable `Buffer(...)`, `node:os` `userInfo` / `networkInterfaces`, and V8 `AsyncLocalStorage` propagation across `http` / `net` / `scheduleMicrotask`.
- **`vjs add` / `vjs install` and `vael.lock` v2 (`vaeljs-npm`, `vaeljs-manifest`, `vaeljs-remote`, `vaeljs-core`, `vaeljs-lite`, `vaeljs`, `vaeljs-lite`):**
  - `npm:` install plus `jsr:` `moduleGraph2` with an offline CAS loader.
  - `github:` / `gh:` package gate: root `vael.jsonc` `exports`, or `package.json` `engines.vaeljs` / `engines.vjs`, a 40-character commit SHA, `codeload.github.com`-only redirects, `GithubArchiveIngestor`, and an offline `github-pkg://` loader. Arbitrary Node repositories are not installed.
  - `vael.jsonc` workspaces share one root `vael.lock`. `vael.jsonc` edits use a surgical comment-preserving JSONC editor.
  - Zero `node_modules`. Zero lifecycle scripts executed.
- **Deno-style Tasks (`vaeljs-manifest`, `vaeljs`, `vaeljs-lite`):**
  - `vael.jsonc` `"tasks"`, `vjs tasks` / `vjs-lite tasks`, and top-level shorthand (`vjs build`, `vjs test:all`) via `neotales-exec-script = "=0.0.0-alpha.6"`. An existing file is never treated as a task.
- **CLI Ergonomics (`vaeljs`, `vaeljs-lite`):**
  - `-e` / `--eval`, inline `KEY=VALUE` environment variables, and concise `--help` linking `https://vaeljs.com/cli/commands/`.
- **Cross-platform Installers (`install.sh`, `install.ps1`, `eng/install/guards.test.sh`):**
  - `install.sh` on Linux, macOS bash 3.2+, and Windows Git Bash / MSYS2 / Cygwin.
  - `install.ps1` on Windows PowerShell 5.1 / 7+ (post-SHA-256 `Unblock-File`) and Linux / macOS `pwsh` 7+.
  - Added `latest.txt` (`v0.0.0-alpha.12`) and `eng/install/guards.test.sh`.

### Changed

- **Dependency Upgrades (`Cargo.toml`, `Cargo.lock`, `examples/embed-v8/Cargo.lock`, `examples/embed-lite-tokio/Cargo.lock`):**
  - Upgraded all 12 `neotales-dbapi*` / `neotales-migration*` crates to `=0.0.0-alpha.4`.
  - Upgraded `neotales-exec` and `neotales-exec-script` to `=0.0.0-alpha.6`.
  - Refreshed unpinned workspace and standalone lockfiles.
- **`vael.lock` Writes (`vaeljs-npm`):**
  - `vjs add` and `vjs install` write schema v2. npm-only v1 files still load. A runtime persist of an untouched v1 file keeps v1.

### Fixed

- **`package.json` Entrypoint Fields (`vaeljs-npm`):**
  - Optional string entrypoint fields may be boolean `false` without failing the package parse.

### Removed

- **Automated `@neotales/types-vaeljs` npm Deployment (`.github/workflows/publish-npm-types.yml`):**
  - Temporarily removed the tag-driven npm deployment workflow pending npm setup. `eng/build-npm-types.py` and `eng/npm-types/README.md` remain, and `eng/build-npm-types.py --self-test` still runs in `ci.yml` (`fmt-and-lint`).

## [0.0.0-alpha.11] - 2026-12-08

> **Alpha Pre-Release Notice:** `v0.0.0-alpha.11` supersedes the partial `v0.0.0-alpha.10` crates.io publish (crates 1–11 published; crate #12 `vaeljs-lite-core` failed tarball verification on a cross-crate `include_str!`). The GitHub Release for `v0.0.0-alpha.10` was cancelled, so `v0.0.0-alpha.11` is the full binary + 15-crate release for `vael:keepass`, `.vjs` / `.vts`, post-quantum `vael:age` / `vael:ssh`, and all updated `neotales-*` dependencies. No public API changes from `v0.0.0-alpha.10`. Public Rust and JavaScript APIs remain unstable until `0.1.0` / `1.0.0`.

### Fixed

- **Standalone `vaeljs-lite-core` Packaging (`vaeljs-std`, `vaeljs-core`, `vaeljs-lite-core`, `eng/package-preflight.py`):**
  - Moved the shared `vael:keepass` JS facade into `vaeljs-std/src/keepass/facade.js` (`vaeljs_std::keepass::JS_FACADE`) so `vaeljs-lite-core` packages standalone without a cross-crate `include_str!`.
  - Added a static cross-crate `include_str!` / `include_bytes!` escape guard to `eng/package-preflight.py`.

## [0.0.0-alpha.10] - 2026-12-08

> **Alpha Pre-Release Notice:** `v0.0.0-alpha.10` expands `vjs` to **108 default built-in modules (`69 vael:*` + `39 node:*`; `111` with opt-in messaging)**, `vjs-lite` to **93 default built-in modules (`63 vael:*` + `30 node:*`)**, and keeps `wasm32` at **32 `vael:*` modules**. It adds `vael:keepass`, first-class `.vjs` / `.vts` extensions, and post-quantum upgrades to `vael:age` and `vael:ssh` (`neotales-age 0.0.0-alpha.6`, `neotales-ssh 0.0.0-alpha.5`, `neotales-x509 0.0.0-alpha.6`, `neotales-keepass 0.0.0-alpha.6`); upgrades `neotales-dbapi*` and `neotales-migration*` to `0.0.0-alpha.3` and `neotales-resilience` / `neotales-retry` to `0.0.0-alpha.2`; adds a manual top-100 npm compatibility CI workflow; and pauses the tag-triggered `@neotales/types-vaeljs` npm types workflow pending npm setup. Public Rust and JavaScript APIs remain unstable until `0.1.0` / `1.0.0`.

### Breaking Changes

- **`vael:age` Post-Quantum Default (`neotales-age 0.0.0-alpha.6`, `vaeljs-core`, `vaeljs-dts`):**
  - `generateIdentity()` with no arguments now defaults to post-quantum hybrid ML-KEM-768 + X25519, returning `AGE-SECRET-KEY-PQ-1...` / `age1pq1...` instead of the previous classical `AGE-SECRET-KEY-1...` / `age1...` pair. Ciphertext produced for the new default recipients cannot be decrypted by `age < 1.3` (or other decoders that do not implement the `mlkem768x25519` recipient). Pass `generateIdentity({ algorithm: "x25519" })` for the explicit legacy path (`AGE-SECRET-KEY-1...` / `age1...`).

### Added

- **`vael:keepass` built-in (`vaeljs-std`, `vaeljs-core`, `vaeljs-lite-core`, `vaeljs`, `vaeljs-lite`, `vaeljs-dts`):**
  - Added a headless KDBX 4.1 document core in `vaeljs-std` behind feature `keepass`, wrapping `neotales-keepass = "=0.0.0-alpha.6"`. Bytes are the primary API; native file helpers use the same host filesystem authority as `vael:fs`.
  - New databases write KDBX 4.1 with Argon2id, AES-256-CBC, and GZip (`KdbxWriteOptions::recommended()`); opened databases preserve their captured writer settings unless `preset: "recommended"` is passed. The crate's `save_default` is never called.
  - Added a tightened `standard` read profile and the crate's `trusted` ceiling. Callers may only lower a profile.
  - Passwords, protected fields, OTP seeds, and key-file material are never snapshot fields; `revealPassword`, `revealField`, and `revealAttachment` are the only reads. `close()` zeroizes the document.
  - Added `vael:keepass` to `vaeljs-core` (V8) and `vaeljs-lite-core` (QuickJS native), enabled by default in `vjs` and `vjs-lite`, and absent on `wasm32` and from `vaeljs-playground-wasm`.
  - Added TypeScript declarations, runtime drift coverage, CLI module-list updates, and crate/engine tests for round-trip, key files, wrong-password redaction, limits, attachments and pool compaction, recycle/purge, merge, OTP, symlink refusal, atomic `0o600` writes, and `close()` lifecycle.
- **`.vjs` and `.vts` Module Extensions (`vaeljs-module-policy`, `vaeljs-manifest`, `vaeljs-core`, `vaeljs-lite-core`, `vaeljs-lsp`, `vaeljs-playground-wasm`):**
  - Added first-class support for `.vjs` (VaelJS ESM JavaScript) and `.vts` (VaelJS ESM erasable TypeScript) across V8 (`vjs`), QuickJS (`vjs-lite`), Wasm (`vaeljs-playground-wasm`), `vael.jsonc` `exports`/`imports` (`vaeljs-manifest`), `npm:`/package modules (`vaeljs-npm`, unconditionally ESM regardless of nearest `package.json` `"type"`), and `vjs lsp` (`vaeljs-lsp`), while rejecting `.d.vts` declaration files.
- **Post-Quantum Support in `vael:age` (`neotales-age 0.0.0-alpha.6`, `vaeljs-core`, `vaeljs-dts`):**
  - Flipped `generateIdentity()` default to post-quantum hybrid ML-KEM-768 + X25519 (`AGE-SECRET-KEY-PQ-1...` / `age1pq1...`), added optional `generateIdentity({ algorithm?: "mlkem768x25519" | "x25519" })`, raised `MAX_KEY_TEXT_BYTES` from `512` to `4096`, enabled `mlkem768x25519` alongside `X25519` in `identityToRecipient()`, `encrypt()`, and `decrypt()` (including all 17 C2SP/CCTV PQ hybrid test vectors), and added `inspect(ciphertext)` backed by `AgeFile::inspect_with_options`. `inspect()` parses the header without verifying its MAC (unauthenticated metadata, not a substitute for `decrypt()`); a lone `scrypt` passphrase stanza reports `postQuantumStatus: "yes"` because it follows age's recipient label classifier, even though `decrypt()` still rejects `scrypt` with `VAEL_AGE_FORMAT`. JS strings cannot be zeroized in V8 heap memory, and a low-order X25519 recipient raises `VAEL_AGE_RECIPIENT`.
- **Post-Quantum Support in `vael:ssh` (`neotales-ssh 0.0.0-alpha.5`, `neotales-x509 0.0.0-alpha.6`, `vaeljs-std`, `vaeljs-dts`):**
  - Upgraded `neotales-ssh` (`0.0.0-alpha.3` → `0.0.0-alpha.5`, pulling `neotales-x509 0.0.0-alpha.6`), enabling RFC 10042 ML-KEM NIST hybrid key exchange (`mlkem1024nistp384-sha384`, `mlkem768nistp256-sha256`, alongside `mlkem768x25519-sha256`), OpenSSH 10.6+ composite PQ host keys (`ssh-mldsa44-ed25519`, `ssh-mldsa87-p384`), and algorithm-agnostic canonical wire-blob `hostKey` pinning (`MAX_HOST_KEY_BYTES` raised from `1024` to `16384`). During `knownHosts` negotiation, `neotales-ssh 0.0.0-alpha.5` prefers composite PQ host certificates (`ssh-mldsa44-ed25519-cert`, `ssh-mldsa87-p384-cert`) before raw keys, so a server advertising an untrusted composite host certificate fails closed even when a raw `ssh-ed25519` line is present in `knownHosts`.
- **Manual Top-100 npm Compatibility CI (`.github/workflows/npm-compat.yml`, `eng/npm-compat/`):**
  - Added a `workflow_dispatch`-only pipeline and zero-dependency harness that smoke-tests 100 curated npm packages on `vjs` and `vjs-lite`. It never blocks push, pull request, or release CI.

### Changed

- **DB & Resilience Dependency Stack (`Cargo.toml`, `Cargo.lock`, `examples/embed-v8/Cargo.lock`, `examples/embed-lite-tokio/Cargo.lock`):**
  - Upgraded `neotales-dbapi`, `neotales-dbapi-{sqlite,postgres,mysql,mariadb,mssql}`, and `neotales-migration{,-sqlite,-postgres,-mysql,-mariadb,-mssql}` from `0.0.0-alpha.2` to `0.0.0-alpha.3`, with transitive `neotales-dbapi-tls`, `neotales-mysql-wire`, and `neotales-tokio-postgres` at `0.0.0-alpha.3`. The release is API-additive for this workspace (new `Executor` and `ToRow` traits, plus `OUTPUT INSERTED` for MSSQL `INSERT … RETURNING`).
  - Upgraded `neotales-resilience` and `neotales-retry` from `0.0.0-alpha.1` to `0.0.0-alpha.2` (additive GCRA rate-limiting API).
  - Refreshed safe patch/minor third-party lockfile entries to `ahash 0.8.16`, `block-buffer 0.12.2`, `crypto-bigint 0.7.12`, `ctutils 0.4.9`, `getrandom 0.4.4`, `hyper 1.13.1`, `memchr 2.8.4`, `ml-kem 0.3.5`, `par-core 2.1.0`, `r-efi 7.2.0`, `rustc-hash 2.1.4`, `schannel 0.1.31`, and `signal-hook-registry 1.4.9`, keeping `windows-sys 0.61.2` and introducing no new duplicate majors.
- **npm Types Publish Paused (`.github/workflows/publish-npm-types.yml`):**
  - Commented out `push.tags` so `v*` tags do not deploy `@neotales/types-vaeljs` until npm Trusted Publishing setup is finalised. `eng/build-npm-types.py` still stages the package locally.

### Fixed

- **CI & Security Hygiene (`vaeljs-lsp`, `vaeljs-lite`, `vaeljs-core`, `eng/npm-compat`, `.gitleaks.toml`):**
  - Updated expected `vael:*` module counts after `vael:keepass`, fixed Windows symlink creation in the keepass suite when `SeCreateSymbolicLinkPrivilege` is absent, allowlisted the public RFC 6238/4226 OTP test vector, and cleared the open CodeQL alerts in the npm-compat scorecard writer.

## [0.0.0-alpha.9] - 2026-12-07

> **Alpha Pre-Release Notice:** `v0.0.0-alpha.9` supersedes crates-only `v0.0.0-alpha.8` (which published 15/15 workspace crates to `crates.io` before `actions/attest@v4.2.2` rejected `cargo-cyclonedx@0.5.10` CycloneDX JSON missing `serialNumber` under `SOURCE_DATE_EPOCH`), delivering full matching 24-asset GitHub Release binaries, SLSA provenance + SPDX + both CycloneDX SBOM attestations, and 15/15 `crates.io` packages at `0.0.0-alpha.9`. No runtime or public API changes from `v0.0.0-alpha.8`.

### Fixed

- **CycloneDX SBOM Attestation & Schema Validation (`eng/generate-lite-sbom-ws.py`, `.github/workflows/release.yml`):**
  - Added `eng/generate-lite-sbom-ws.py ensure-cdx-serial` to inject a deterministic RFC 4122 UUIDv5 `serialNumber` into both `vjs` and `vjs-lite` CycloneDX JSON SBOMs while preserving reproducible `SOURCE_DATE_EPOCH` timestamps.
  - Added strict `jq` CycloneDX (`bomFormat`, `specVersion`, `serialNumber` UUID URN, component isolation) and SPDX (`spdxVersion`, `SPDXID`) schema assertions prior to SBOM attestation and GitHub Release publishing.

## [0.0.0-alpha.8] - 2026-12-07

> **Alpha Pre-Release Notice:** `v0.0.0-alpha.8` expands `vjs` to **107 default built-in modules (`68 vael:*` + `39 node:*`; `110` with opt-in messaging)**, `vjs-lite` to **92 default built-in modules (`62 vael:*` + `30 node:*`)**, and `wasm32` to **32 `vael:*` modules** with `vael:env`, `vael:dotenv`, `vael:html`, pure-constant `vael:os`, uniform `vael:os/*` probes/facades, and 20 OS-native `vael:{win32,unix,linux,darwin,freebsd}/*` modules; introduces the `@neotales/types-vaeljs` ESM npm types package and OIDC publish workflow; achieves `0` open CodeQL/Dependabot alerts with `serde_json 1.0.157`; and lands CI/release Waves A–C speedups and hardening. Public Rust and JavaScript APIs remain unstable until `0.1.0` / `1.0.0`.

### Breaking Changes

- **Pure-Constant `vael:os` & Migration of `release()` (`vaeljs-std`, `vaeljs-core`, `vaeljs-lite-core`, `vaeljs-dts`):**
  - Removed `release()` from `vael:os` and moved host OS release/edition/build detection to dedicated native-only `vael:os/release`.
  - Redefined `vael:os` as 12 pure compile-time constants (`platform`, `arch`, `WINDOWS`, `LINUX`, `DARWIN`, `FREEBSD`, `UNIX`, `EOL`, `PATH_SEP`, `DIR_SEP`, `DEV_NULL`, `EXE_EXT`), keeping `vael:os` 100% pure on `wasm32`.

### Added

- **Environment & Dotenv (`vael:env`, `vael:dotenv`):**
  - Added `vael:env` and `vael:dotenv` backed by pure-Rust `neotales-env = "=0.0.0-alpha.1"` and `neotales-dotenv = "=0.0.0-alpha.1"` across `vjs` (V8), `vjs-lite` (QuickJS), `vaeljs-dts`, `vaeljs-lsp`, and `vaeljs-playground-wasm` (`wasm32` uses an isolated in-memory store with command substitution rejected fail-closed).
- **Uniform Native OS Modules (`vael:os/{release,user,signals,sysinfo,proc,service,keyring}`):**
  - Added 7 native-only `vael:os/*` modules across `vjs` and `vjs-lite` (excluded from `wasm32` and `virtual-fs` at resolve, load, and `Vael` introspection): `vael:os/release`, `vael:os/user`, `vael:os/signals`, `vael:os/sysinfo`, `vael:os/proc`, and cross-platform facades `vael:os/service` and `vael:os/keyring`.
- **OS-Native Namespaces (`vael:{win32,unix,linux,darwin,freebsd}/*`):**
  - Added 20 platform modules across `vjs`, `vjs-lite`, `vaeljs-dts`, and `vaeljs-lsp`:
    - `vael:win32/{cred,registry,env,pe,accounts,shortcut,service,scheduler}`
    - `vael:unix/{user,signals,rlimit}`
    - `vael:linux/{libsecret,keyring,systemd,mounts}`
    - `vael:darwin/{keychain,plist,launchd}`
    - `vael:freebsd/{jails,rc}`
  - Exposed pure-Rust `vael:win32/pe` (PE `VS_VERSIONINFO` byte parser) and `vael:darwin/plist` (XML/`bplist00` codec) on all OSes and `wasm32` / `virtual-fs`, while gating the 18 host OS binding modules (plus Windows-only `WinVerifyTrust` Authenticode) to native targets with `isAvailable()` and `VAEL_UNSUPPORTED_PLATFORM`.
- **HTML Scraping & DOM Parser (`vael:html`):**
  - Added synchronous `vael:html` backed by pure-Rust `dom_query` (`0.30.0`, MIT, zero Tokio/C deps) across `vjs`, `vjs-lite`, `virtual-fs`, and `vaeljs-playground-wasm` (`wasm32`), exposing a pragmatic Web DOM subset returning plain `HtmlElement[]` arrays, `el.resolveUrl()`, `el.ownText`, `Symbol.dispose` + GC handle reclamation, and cumulative mutation bounds.
- **`@neotales/types-vaeljs` ESM npm Types Package & OIDC Workflow (`eng/build-npm-types.py`, `.github/workflows/publish-npm-types.yml`):**
  - Added `eng/build-npm-types.py`, `eng/npm-types/README.md`, and `.github/workflows/publish-npm-types.yml` generating ESM ambient, conflict-free `./vael/modules`, and per-module `.d.ts` exports directly from `vaeljs-dts` with npm OIDC `--provenance` publishing.
- **Documentation, Fuzzing & CI/Release Pipeline (`vaeljs-dts`, `vaeljs-std`, `fuzz/`, `.github/workflows/`):**
  - Backfilled `+503` `@throws` + `VAEL_*` error-code JSDoc tags across 14 `vael:*` `.d.ts` files (`1,927` total), updated `vael:fs/acl` examples to lead with Windows DACL workflows, and updated all crate/repo `README.md` files and `EMBEDDING.md`.
  - Added 4 deterministic parser fuzz harnesses (`fuzz_win32_pe`, `fuzz_darwin_plist`, `fuzz_linux_mounts`, `fuzz_html`) and corresponding `fuzz/fuzz_targets/` libFuzzer binaries.
  - Landed CI/release Waves A–C speedups and hardening (`eng/generate-lite-sbom-ws.py`, zero-dep `vaeljs-dts/examples/emit_types.rs`, `cargo-nextest`, Linux `lld`, `actions/attest` for SPDX/CycloneDX SBOMs, OIDC cold `publish-crates.yml`, `workflow_dispatch`/Dependabot, and `cargo-audit`/`cargo-deny` coverage across `vaeljs-playground-wasm` and `examples/embed-*`).

### Security

- **Zero Open Security Alerts & Parser/FFI Hardening (`Cargo.lock`, `vaeljs-std`, `vaeljs-core`, `vaeljs-lite-core`, `.github/codeql/`):**
  - Bumped `serde_json` (`1.0.154` → `1.0.157`) across `Cargo.toml`, `vaeljs-playground-wasm/Cargo.toml`, and all 4 lockfiles for `RUSTSEC-2026-0649` / `RUSTSEC-2026-0650`.
  - Eliminated JS/TS CodeQL findings cleanly in code, added `.github/codeql/codeql-config.yml` (`paths-ignore` for fuzz/test paths), and brought open Code Scanning and Dependabot alerts to `0`.
  - Bounded `bplist00` shared-object DAG decoded bytes (32 MiB cap), preserved `Zeroizing<String>` across V8/QuickJS Win32 cred boundaries, charged cumulative mutation bytes in `vael:html` `set_attribute` / `classList` and bounded token preallocation, failed closed on absolute System32 `schtasks.exe` with timeout/output caps, released the `signals` state lock before `SetConsoleCtrlHandler` removal, and hardened `env.js` `parseAllowedList` with `Object.hasOwn`.

### Fixed

- **CI & Cross-OS Stability (`vaeljs-std`, `vaeljs-lite-core`):**
  - Fixed Wave 3–4 Windows/macOS compilation and receiver brand checks (`win32/{service,shortcut}.rs`, `os_facades/service.rs`, QuickJS `RegistryKey`), replaced raw `cur` deref with `NonNull::new` in `os/sysinfo.rs`, and eliminated Windows Lite CI timing flakes in `node_compat_tier1.rs` and `fetch.rs`.

## [0.0.0-alpha.7] - 2026-12-06

> **Alpha Pre-Release Notice:** `v0.0.0-alpha.7` supersedes `v0.0.0-alpha.6` (which published all 15 workspace crates to `crates.io` before hitting the isolated `vjs-lite` CycloneDX SBOM manifest bug in `.github/workflows/release.yml`), delivering matching 6-platform GitHub Release binaries, SPDX/CycloneDX SBOMs, SLSA provenance attestations, and `crates.io` packages at `0.0.0-alpha.7`. No runtime or public API changes from `v0.0.0-alpha.6`.

### Fixed

- **Release Workflow SBOM Packaging (`.github/workflows/release.yml`, `.github/workflows/README.md`):**
  - Updated the isolated `vjs-lite` CycloneDX SBOM workspace staging so `vaeljs-dbapi` is placed in `workspace.exclude` with materialized manifest fields resolved from `[workspace.package]` and `[workspace.dependencies]`, allowing `vaeljs-lite-core`'s off-by-default optional `vael-db` path dependency to resolve cleanly without adding `vaeljs-dbapi` to `workspace.members` or activating Tokio/DB dependencies.

## [0.0.0-alpha.6] - 2026-12-06

> **Alpha Pre-Release Notice:** `v0.0.0-alpha.6` introduces the shared engine-neutral **Embedder Host Plugin API** across `vaeljs-core` and `vaeljs-lite-core`, expands default `vjs-lite` to **62 built-in modules (32 `vael:*` + 30 `node:*`)** with unified zero-Tokio `HostReactor` async parity and opt-in `tokio-reactor` / `vael-db*` features, achieves 100% JSDoc `@example` coverage across all TypeScript declarations, and documents explicit `wasm32` compatibility matrices. Public Rust and JavaScript APIs remain unstable until `0.1.0` / `1.0.0`.

### Added

- **Shared Embedder Host Plugin API (`vaeljs-module-policy`, `vaeljs-core`, `vaeljs-lite-core`):**
  - Added the engine-neutral host plugin contract in `vaeljs_module_policy::host` (`HostModule`, `HostValue`, `HostBigInt`, `HostError`, `HostCallContext`, `HostMarshalLimits`, `JsFunctionHandle`, `HostModuleValidationError`), re-exported identically at the crate root and `::host` module of both `vaeljs-core` and `vaeljs-lite-core`.
  - Added declarative sync/async native ops (`with_sync_fn`, `with_async_fn`), `with_esm_wrapper` facades backed by isolated `"vael-host-native:<specifier>"` bridges, opt-in `allow_override_builtin(true)`, and `Vael.getBuiltInModulesList()` / `Vael.getBuiltInModule()` introspection for canonical `vael:*` host modules.
  - Added multi-turn session methods (`load_file`, `load_source`, `call_function`, `call_export`, `release_function`, `exit_code`, and `*_async` counterparts) with unified `Arc<Mutex<W>>` `with_stdout` / `with_stderr` / `with_force_tty` sinks (intercepting `console`, `vael:fmt`, `vael:test`, `vael:stdio`, `vael:ansi`, `node:process`, and `node:tty`), non-aborting `with_memory_limit` on V8 (`near_heap_limit_callback` with 8 MiB floor and +4 MiB grace), and deterministic `MemoryLimitedAllocator` OOM detection (plus `with_max_stack_size` and `with_interrupt_budget`) on QuickJS.
  - Added `EMBEDDING.md` and standalone unshipped reference examples (`examples/embed-v8/`, `examples/embed-lite-tokio/`).
- **VaelJS Lite Async Parity & Opt-In Tokio / `vael:db` (`vaeljs-lite-core`, `vaeljs-lite`, `vaeljs-dbapi`, `vaeljs-builtins`):**
  - Added unified zero-Tokio `HostReactor` (`std::sync::{Mutex, Condvar}` + bounded `WorkerPool` + `TimerQueue`), bringing async parity to `vaeljs-std` modules (`vael:fetch`, `vael:ssh`, `vael:archive`, `vael:crypto`, `vael:exec` + `ChildProcess`, `vael:test { timeout }`) and Node.js compatibility modules (`node:timers`, `node:timers/promises`, `node:fs/promises`, async `node:zlib`, `node:crypto`, `node:child_process.execFile`).
  - Expanded default `vjs-lite` to **62 built-in modules (32 `vael:*` + 30 `node:*`)** and retired 9 `.lite.d.ts` / `-lite.d.ts` declaration split files (`vael/archive.lite.d.ts`, `vael/crypto-lite.d.ts`, `vael/exec.lite.d.ts`, `vael/fetch.lite.d.ts`, `vael/ssh.lite.d.ts`, `node/child_process-lite.d.ts`, `node/crypto-lite.d.ts`, `node/fs-lite.d.ts`, `node/zlib-lite.d.ts`).
  - Extracted shared `vael:db` AST validation/building (`vaeljs-dbapi/src/ast.rs`) and JS built-ins (`vaeljs-builtins/src/db.js`, `db.esm.js`, `db_migrate.js`, `db_migrate.esm.js`), and added off-by-default opt-in `tokio-reactor` (`RuntimeOptions::with_tokio_handle`) and `vael-db`..`vael-db-all` features on `vaeljs-lite-core` (preserving zero-Tokio defaults for `vaeljs-lite-core` and `vjs-lite`).
- **100% JSDoc `@example` Coverage & Wasm Compatibility Documentation (`vaeljs-dts`, `README.md`, `EMBEDDING.md`, crate READMEs):**
  - Added TypeScript `@example` code blocks to every exported function, method, constructor, and namespace callable across all `vael:*` and `node:*` declarations, enforced by `every_exported_function_and_method_has_jsdoc_example` in `vaeljs-dts/tests/dts_consistency.rs`.
  - Documented explicit `wasm32-unknown-unknown` compatibility matrices across `README.md`, `EMBEDDING.md`, and crate READMEs.

### Security

- **Host Boundary, Marshaling & Secret Hygiene (`vaeljs-module-policy`, `vaeljs-core`, `vaeljs-lite-core`, `vaeljs-dbapi`):**
  - Enforced fail-closed referrer locking so `"vael-host-native:<specifier>"` is resolvable solely by its matching `HostModule` ESM wrapper, and rejected unregistered `HostModule` specifiers, `HostModule` entry-name collisions, `SharedArrayBuffer` / detached buffers, `Proxy` objects, own accessor descriptors, and cycles across the JS ↔ Rust boundary.
  - Added prototype-pollution-free array/object marshaling with NUL-key preservation, RAII `JsFunctionHandle` rollback on partial marshaling errors, `O(1)` BigInt magnitude bounds prior to decimal stringification, and recursive zeroization of transient `vael:db` / `vael:db/migrate` DSN and configuration JSON buffers.
- **Supply-Chain (`Cargo.lock`):**
  - Downgraded yanked transitive dependency `pretty-hex` (`0.4.3` → `0.4.2`).

### Fixed

- **Cross-Runtime & Platform Parity (`vaeljs-core`, `vaeljs-lite-core`):**
  - Aligned `node:tty.isatty` with custom stdout/stderr sinks and `with_force_tty`, aligned `exit_code()` / process exit behavior across runtimes, fixed Windows `vael:exec` parity, and resolved `clippy::needless_return` on `wasm32`.

## [0.0.0-alpha.5] - 2026-12-05

> **Alpha Pre-Release Notice:** `v0.0.0-alpha.5` adds 5 shared built-in modules (`vael:error`, `vael:results`, `vael:concurrency`, `vael:resilience`, `vael:resilience/http`) bringing totals to **80 V8 modules (41 `vael:*` + 39 `node:*`)** and **59 Lite modules (32 `vael:*` + 27 `node:*`)**, introduces zero-Tokio native QuickJS timers in `vaeljs-lite-core`, and marks the first automated `crates.io` OIDC Trusted Publishing release across all 15 workspace crates. Public Rust and JavaScript APIs remain unstable until `0.1.0` / `1.0.0`.

### Added

- **Error Handling, Results, Structured Concurrency & Resilience (`vael:error`, `vael:results`, `vael:concurrency`, `vael:resilience`, `vael:resilience/http`):**
  - Implemented the 5 shared ECMAScript modules in `vaeljs-builtins` (`error`, `results`, `concurrency`, `resilience`, `resilience/http`) with zero engine dependencies and zero I/O.
  - Wired all 5 modules into both V8 (`vaeljs-core` / `vaeljs` via `vael-error`, `vael-results`, `vael-concurrency`, `vael-resilience` features) and QuickJS (`vaeljs-lite-core` / `vaeljs-lite` / `vaeljs-playground-wasm`), complete with `vaeljs-dts` declarations (`@since 0.0.0-alpha.5`) and `vaeljs-lsp` declaration indexing.
  - Added 4 cross-engine TypeScript test suites (`tests/js/shared/error.test.ts`, `results.test.ts`, `concurrency.test.ts`, `resilience.test.ts`) plus a Rust differential oracle (`vaeljs-core/tests/resilience_oracle.rs`) cross-checking `vael:resilience` against `neotales-retry` and `neotales-resilience` (`0.0.0-alpha.1`).
- **Zero-Tokio Native QuickJS Timers (`vaeljs-lite-core`):**
  - Added a bounded stdlib-only `TimerQueue` under the `timers` feature (supporting sub-millisecond durations, `unref` timer accounting, and `MAX_ACTIVE_TIMERS = 4096`), keeping `vaeljs-lite` completely free of Tokio, Hyper, V8, and `deno_core`.
- **Per-Runtime Monotonic Clock Op (`vaeljs-core`):**
  - Added `op_vael_monotonic_now_ms` backed by a per-isolate `MonotonicOrigin` in `OpState` for `SystemClock.nowMs()` in `vael:resilience`.

### Security

- **Class Branding & DoS Bounds (`vael:error`):**
  - Hardened tagged/structured error class branding with unforgeable `WeakSet` checks and added DAG and sparse-array traversal bounds to prevent cycle and memory/CPU DoS attacks.

### Fixed

- **Resilience & Structured Concurrency Correctness (`vael:resilience`, `vael:concurrency`, `vael:results`):**
  - Fixed `Policy.hedge` abort propagation and per-branch deadline handling, added `CircuitBreaker` `#epoch` and stale-settlement guards, fixed `Scope` re-entrancy and cancellation races, and switched cancellation signal listeners to `O(1)` `Map`/`Set` storage.
- **Packaging & Rustdoc:**
  - Fixed `vaeljs-dbapi` `crates.io` category slug to `"database"` in `vaeljs-dbapi/Cargo.toml`.
  - Fixed private intra-doc link warning to `TimerQueue` in `vaeljs-lite-core/src/lib.rs` so `RUSTDOCFLAGS="-D warnings" cargo doc` builds cleanly.

## [0.0.0-alpha.4] - 2026-12-04

> **Alpha Pre-Release Notice:** `v0.0.0-alpha.4` makes `vael:ssh` async-first on `vjs` with `*Sync` counterparts and sync-only `*Sync` parity on `vjs-lite`, consolidates 9 synchronous stdlib core crates into feature-gated `vaeljs-std`, drops the `vendor/deno_core` patch in favor of stock `deno_core 0.413.0`, prepares all 15 workspace crates for `crates.io` Trusted Publishing (`publish = true`), and upgrades the `neotales-*` dependency stack to eliminate `rsa 0.9.10` (`RUSTSEC-2023-0071`). Public Rust and JavaScript APIs remain unstable until `0.1.0` / `1.0.0`.

### Breaking Changes

- **`vael:ssh` Async-First API on `vjs` (`vaeljs-core` / `vaeljs-dts`):**
  - `connect()`, `SshConnection.exec()`, `SshConnection.close()`, and all `conn.sftp.*` methods (`stat`, `readDir`, `mkdir`, `remove`, `rmdir`, `upload`, `download`) on `vjs` now return `Promise`s executed off the V8 event loop.
  - Synchronous counterparts (`connectSync()`, `execSync()`, `closeSync()`, and `conn.sftp.*Sync`) are exposed explicitly on `vjs` for callers needing blocking execution.
- **`vael:ssh` Strictly Sync-Only on `vjs-lite` (`vaeljs-lite-core` / `vaeljs-dts`):**
  - `vjs-lite` now exposes only `connectSync()`, `execSync()`, `closeSync()`, `[Symbol.dispose]()`, and `conn.sftp.*Sync`; async methods and `close()` are omitted on `vjs-lite` (use `closeSync()` or `using`).
- **Workspace Crate Consolidation (`vaeljs-std`):**
  - Consolidated 9 synchronous stdlib core crates (`vaeljs-archive-core`, `vaeljs-crypto-core`, `vaeljs-exec-core`, `vaeljs-fetch-core`, `vaeljs-fs-core`, `vaeljs-http-core`, `vaeljs-os-core`, `vaeljs-ssh-core`, and `vaeljs-template-core`) into a single feature-gated `vaeljs-std` crate (`default = []`; opt-in `archive`, `crypto`, `exec`, `fetch`, `fs`, `http`, `os`, `ssh`, `template`, and `test-support` features), reducing the workspace from 23 crates to 15.

### Added

- **Non-Blocking SSH Concurrency, Cancellation & Resource Cleanup (`vael:ssh`):**
  - Added `"VAEL_SSH_BUSY"` (`SshErrorCode`) for non-fatal per-connection operation serialization without closing healthy connections.
  - Added a dedicated bounded `SshBlockingPool` in `vaeljs-core` and abortive `ShutdownHandle` in `vaeljs-std::ssh` so `close()`, `closeSync()`, `[Symbol.asyncDispose]()`, and `[Symbol.dispose]()` immediately abort in-flight operations.
  - Added `FinalizationRegistry` GC fallback cleanup for unclosed `SshConnection` handles and profile-specific `vaeljs-dts/types/vael/ssh.lite.d.ts` declarations (`@since 0.0.0-alpha.4`).
- **`vaeljs-std` Consolidated Stdlib Crate:**
  - Unified Rust module paths under `vaeljs_std::{archive, crypto, exec, fetch, fs, http, os, ssh, template}` while keeping `crypto`, `os`, and `template` `wasm32`-portable and zero JS-engine/Tokio/Hyper dependencies.
- **`crates.io` Packaging, Preflight & Trusted Publishing Tooling:**
  - Prepared all 15 workspace crates with `publish = true`, `homepage`, `keywords`, `categories`, per-crate `LICENSE.md`, and standardized `crates.io`-ready `README.md` files verified via `#[cfg(doctest)]` (`include_str!("../README.md")`).
  - Added `eng/version-consistency.py` for atomic workspace version bumps and manifest verification across the 15 workspace crates and `vaeljs-playground-wasm`.
  - Added `eng/package-preflight.py` for topological publish ordering, dry-run `cargo package` / `cargo publish --dry-run` checks, HTTP 429 retry-window parsing, and sparse-index sibling-lag classification.
  - Added `eng/publish-crates.sh` with idempotent already-published checks, `>= 60s` rate-limit backoff retries, and `--from <crate>` resume support.
  - Added `.github/workflows/publish-crates.yml` for OIDC Trusted Publishing on `v*` tags and read-only `workflow_dispatch` preflight checks, plus `RELEASE.md`.

### Changed

- **Stock `deno_core 0.413.0` (`vaeljs-core`):**
  - Removed the entire `vendor/deno_core` directory and `[patch.crates-io]` override from `Cargo.toml`; `vaeljs-core` now builds directly against unmodified `deno_core 0.413.0` from crates.io.
- **Dependency Upgrades:**
  - Upgraded `neotales-age` `0.0.0-alpha.1` → `0.0.0-alpha.4`, `neotales-ssh` `0.0.0-alpha.2` → `0.0.0-alpha.3`, `neotales-dbapi*` `0.0.0-alpha.1` → `0.0.0-alpha.2`, and `neotales-migration*` `0.0.0-alpha.1` → `0.0.0-alpha.2`.
  - Unified `zeroize` `1.9.0` → `1.9.2`, upgraded `rsa` `0.9.10` → `0.10.0`, `cc` `1.12.0` → `1.13.0`, `rcgen` `0.14.10` → `0.14.11`, and `sys_traits` `0.1.29` → `0.1.30`.

### Security

- **Eliminated `rsa 0.9.10` / `RUSTSEC-2023-0071`:**
  - Upgrading `neotales-age`, `neotales-ssh`, and `neotales-x509` migrated `rsa` to `0.10.0`, eliminating `rsa 0.9.10` from `Cargo.lock` and removing the `RUSTSEC-2023-0071` ignore exception from `deny.toml` and `.cargo/audit.toml`.
  - Pruned 10 obsolete `[bans].skip` multi-version entries from `deny.toml` (`sha2 0.10.9`, `getrandom 0.3.4`, `rand_chacha 0.3.1`, `const-oid 0.9.6`, `der 0.7.10`, `pem-rfc7468 0.7.0`, `pkcs1 0.7.5`, `pkcs8 0.10.2`, `spki 0.7.3`, `signature 2.2.0`).

### Fixed

- **CycloneDX SBOM Isolation in `.github/workflows/release.yml`:**
  - Isolated `vjs-lite` CycloneDX SBOM generation into a temporary workspace excluding V8, Tokio, DB, LSP, and messaging crates, preventing workspace feature unification from pulling `deno_error/tokio` into the `vjs-lite` SBOM.
- **Rustdoc Warnings (`vaeljs-builtins`):**
  - Fixed private intra-doc link and bare URL warnings in `vaeljs-builtins` (`strings.rs`, `strings/case_fold.rs`, and `scripts/generate_case_fold.py`) so `RUSTDOCFLAGS="-D warnings" cargo doc` passes cleanly.

## [0.0.0-alpha.3] - 2026-12-03

> **Alpha Pre-Release Notice:** `v0.0.0-alpha.3` (superseding the unpublished `v0.0.0-alpha.2` tag, which failed during CycloneDX SBOM generation before any GitHub Release was published) expands VaelJS across Milestones M1–M10 to **75 built-in V8 modules** (36 `vael:*` + 39 `node:*`) and **54 built-in Lite modules** (27 `vael:*` + 27 `node:*`), adds multi-driver `vael:db` with a zero-ORM fluent query builder, tagged SQL templates, savepoints, `vael:db/migrate`, and `vjs db migrate`, ships `vaeljs-lsp` (`vjs lsp`) and Track A `vaeljs-playground-wasm`, and hardens supply-chain, TLS, SSRF, template, and SQL security defaults. Public Rust and JavaScript APIs remain unstable until `0.1.0` / `1.0.0`. All 23 workspace crates and `vaeljs-playground-wasm` remain `publish = false`.

### Added

- **Networking & Process Automation (`vael:fetch`, `vael:exec`):**
  - `vael:fetch` (`vaeljs-fetch-core`): `fetch`/`fetchSync` and `download`/`downloadSync` with streaming atomic SHA-256 verification and SSRF defaults across both `vjs` and `vjs-lite`.
  - `vael:exec` (`vaeljs-exec-core`): `Command`/`cmd`, `exec`/`run`/`spawn`, `PathFinder`/`pathFinder` executable registry, multi-sink disposable `addLogger`/`clearLoggers`, and OS advisory file locks across both engines.
- **Terminal, Formatting, OS, Archive, ACL & Crypto v2 (`vael:ansi`, `vael:fmt`, `vael:os`, `vael:archive`, `vael:fs/acl`, `vael:crypto`):**
  - `vael:ansi` (ECMA-48/xterm SGR/TrueColor, cursor/screen/alt-screen, OSC 8 hyperlinks, DEC 2026, `NO_COLOR`) and `vael:fmt` (`sprintf`/`printf`/`print`/`echo`/`echof`/`errorf`, `inspect`, `stripAnsiCode`, plus 5 subpaths: `vael:fmt/bytes`, `vael:fmt/duration`, `vael:fmt/inspect`, `vael:fmt/printf`, `vael:fmt/strip-ansi-code`) across `vjs` and `vjs-lite`.
  - `vael:os` v2 (`release()`) and `vael:os/dirs` (`vaeljs-os-core`, XDG Base Directory + `.NET SpecialFolder`).
  - `vael:archive` (`vaeljs-archive-core`): bounded traversal-safe `tar`, `tar.gz`, `tar.zst`, and `zip` support without the `tar` crate.
  - `vael:fs/acl` (`vaeljs-fs-core`): POSIX mode/ACL/xattr and Win32 DACL operations.
  - `vael:crypto` (`vaeljs-crypto-core`): SIMD BLAKE3 (hash, XOF, keyed MAC, KDF) and BLAKE2b/BLAKE2s variable-length/MAC primitives with official KAT vectors.
- **SSH v2, Multi-Driver Database, Query Builder, Migrations & Examples (`vael:ssh`, `vael:db`, `vael:db/migrate`, `vjs db migrate`):**
  - `vael:ssh` v2 (`vaeljs-ssh-core`): native streaming SFTP (`upload`, `download`, `stat`, `readDir`, `mkdir`, `remove`, `rmdir`), `agentSocket`, and Windows OpenSSH pipe agent support across `vjs` and `vjs-lite`.
  - `vael:db` (`vaeljs-dbapi`): multi-driver support (`vael-db-postgres`, `vael-db-mysql`, `vael-db-mariadb`, `vael-db-mssql`, `vael-db-all`), zero-ORM fluent query builder (`from`, `insertInto`, `update`, `deleteFrom`, `returning`, `join`, typed `Database<Schema>` handles), `db.sql` tagged templates, `tx.savepoint`, and rich parameter/result types.
  - `vael:db/migrate` & `vjs db migrate` CLI (`up`, `down`, `status`, `verify`, `baseline`, `create`) with `vael.jsonc` non-secret `db` configuration and runnable `examples/db-migrations/`.
- **Messaging & Node.js Compatibility (`vael:redis`, `vael:nats`, `vael:amqp`, `node:*`):**
  - Opt-in `vjs` async messaging clients (`vael:redis`, `vael:nats`, `vael:amqp` via `vaeljs-messaging-core`) with `vjs-lite`'s dependency graph kept completely free of Tokio/messaging crates.
  - Node.js Tier 1 & Tier 2 compatibility modules and conformance harness (`tests/node_compat/` pinned to Node `v22.14.0` + WPT `url`), bringing totals to **75 V8 modules (36 `vael:*` + 39 `node:*`)** and **54 Lite modules (27 `vael:*` + 27 `node:*`)**.
- **Tooling, Fuzzing & Browser Playground (`vaeljs-lsp`, `fuzz/`, `vaeljs-playground-wasm`):**
  - `#![forbid(unsafe_code)]` `vaeljs-lsp` crate and `vjs lsp` subcommand with `--parse-worker` subprocess crash isolation.
  - 9 deterministic parser fuzz harnesses (`fuzz/fuzz_targets/`: `archives`, `crypto_envelopes`, `http_router_cookies`, `jsonc`, `jsr_url`, `npmrc`, `semver_exports`, `sql_rewriter`, `templates`).
  - Track A `vaeljs-playground-wasm` (`wasm32-unknown-unknown` in-browser runtime with isolated `virtual-fs`, 4 MiB shadow stack, and 64 KiB TypeScript cap).

### Changed

- **Breaking — `vael:db` Verified TLS by Default:** `NetworkDbConfig` TLS now defaults to verified TLS (`tlsMode: "verifyFull"` / `tls: true`); unencrypted development connections require explicit opt-in (`tls: false` or `tlsMode: "plaintext"`).
- **Breaking — `vael:db` `execute()` Statement Guard:** `execute()` now rejects result-returning statements (use `query()` or `queryOne()` instead).
- **Breaking — `vaeljs-dbapi` Provider Stack:** Replaced `sqlx` and `vendor/neotales-dbapi` with `neotales-dbapi* 0.0.0-alpha.1` and `neotales-migration* 0.0.0-alpha.1` across SQLite, PostgreSQL, MySQL, MariaDB, and MSSQL.
- **Breaking — Supply-Chain & Transport Hardening:**
  - Project-local `.npmrc` auth credentials are now blocked; only user-home `~/.npmrc` auth is permitted.
  - SSRF protection defaults `allow_private_ips: false` across `vael:fetch`.
  - Mandatory `treeSha256` integrity enforcement on `vael.lock`.
- **Dependency Updates:** `rquickjs` `0.14.0` → `0.15.0`, `aes-gcm` `0.10.3` → `0.11.1`, `base64` `0.22.1` → `0.23.1`, and `neotales-ssh` `0.0.0-alpha.1` → `0.0.0-alpha.2`.

### Security

- **M1 Supply-Chain & CI Security Gates:** Added `.github/workflows/security.yml` (`gitleaks`, `cargo-deny`, `cargo-audit`, `CodeQL`), `deny.toml`, `.cargo/audit.toml`, CycloneDX/SPDX SBOM generation, SLSA provenance attestations, and `RUSTSEC-2026-0620` / `RUSTSEC-2026-0621` patches.
- **Runtime & Parser Hardening:**
  - `vael:http` Slowloris request/header timeout and shutdown close-race hardening (HTTP 408).
  - `vael:template` contextual OWASP HTML/URL/JS/CSS auto-escaping and bounded `SprigLimits`.
  - `vael:db` AST validation, `WeakMap`-backed internal state isolation, error/secret redaction, `O_NOFOLLOW` migration path checks, and non-secret `vael.jsonc` `db` config hygiene.

### Fixed

- **Release Workflow:** Fixed `cargo-cyclonedx 0.5.10` invocation flags in `.github/workflows/release.yml` (superseding the unpublished `v0.0.0-alpha.2` tag after SBOM generation failed prior to GitHub Release publishing).
- **macOS:** Fixed XNU `AF_UNIX` `soclose()` deadlock in `vael:exec` child pipe handling and shutdown reader truncation.
- **Windows:** Fixed Win32 `set_acl` `READ_CONTROL | WRITE_DAC` access permissions and NTFS temp-file rename contention races in `vaeljs-remote`.
- **SQLite:** Improved SQLite WAL concurrency (`busy_timeout_ms`) and `:memory:` connection resilience.

### Known Limitations & Deferred Scope

- All 23 workspace crates and `vaeljs-playground-wasm` remain `publish = false`.
- Deno-style fine-grained runtime permissions, `vaelhoard.com` integration, and `crates.io` publishing remain deferred beyond `0.0.0-alpha.3`.

## [0.0.0-alpha.2] - 2026-12-03 (Unpublished Tag)

Unpublished release tag superseded by [`0.0.0-alpha.3`](#000-alpha3---2026-12-03) after fixing `cargo-cyclonedx 0.5.10` SBOM flags in `.github/workflows/release.yml` (which failed before any GitHub Release was published). See [`0.0.0-alpha.3`](#000-alpha3---2026-12-03) for the complete release notes since `v0.0.0-alpha.1`.

## [0.0.0-alpha.1] - 2026-11-26

> **Alpha Pre-Release Notice:** `v0.0.0-alpha.1` brings `vjs-lite` to full remote/npm module-resolution parity with `vjs`, completes JSDoc coverage across the TypeScript declaration bundles, and aligns `vael:os` target strings with Deno. Public Rust and JavaScript APIs remain unstable until `0.1.0` / `1.0.0`. All 17 workspace crates remain `publish = false`.

### Added

- **`vjs-lite` (`vaeljs-lite` / `vaeljs-lite-core`) Remote & `npm:` Parity:**
  - Full `npm:`, `jsr:`, `gh:`/`github:`, `https:`, `package.json`, `vael.lock` v1, `.npmrc` scoped registries/auth, URL entrypoints, and ancestor `vael.jsonc` bare import maps on QuickJS (`vjs-lite`).
  - Matching CLI and policy flags: `--allow-remote`, `--no-allow-remote`, `VAELJS_ALLOW_REMOTE`, `--no-npm`, `--frozen-lockfile`, and `--offline`.
  - Uses blocking `ureq` + `rustls` with zero Tokio, Hyper, or V8 dependencies (opt-outable via `--no-default-features` for offline-only builds).
- **Rich TypeScript Declaration JSDoc (`vaeljs-dts`):**
  - Complete Node/JSR-style JSDoc (`@param`, `@returns`, `@throws`, `@example`, `@since`) across all 36 module and global `.d.ts` files in `vaeljs-dts/types/` (`vael:*`, `node:*`, `v8/globals`, and `lite/globals`).
- **Integration Coverage:**
  - End-to-end verification of ancestor `vael.jsonc` bare import maps resolving across `npm:`, `jsr:`, `gh:`/`github:`, and `https:`.

### Changed

- **Breaking — `vael:os` Target Vocabulary:** `platform` in `vael:os` (`Vael.os.platform`) now uses Deno's `Deno.build.os` target strings (`"darwin"` on macOS instead of Rust's `"macos"`). Callers checking `platform === "macos"` must update to `platform === "darwin"`.
- **Example WebApp (`examples/webapp/`):** Renamed `mux` → `router` across application, entrypoint, test, and README files.
- **Documentation:** Slimmed root `README.md` and moved full guides and module reference documentation to `https://vaeljs.com` (`neotales/vaeljs-site`).

## [0.0.0-alpha.0] - 2026-11-25

> **Alpha Pre-Release Notice:** `v0.0.0-alpha.0` is the inaugural `vaeljs` alpha pre-release. Public Rust and JavaScript APIs may change before `0.1.0` and `1.0.0`. All 17 workspace crates remain `publish = false` (no crates.io publishing yet).

### Added

- **Shippable Binaries & Release Packaging (`vjs` & `vjs-lite`):**
  - `vjs` (`vaeljs` / `vaeljs-core`): V8-backed ECMAScript module runtime via vendored `deno_core 0.413.0` and `v8 150.4.0`.
  - `vjs-lite` (`vaeljs-lite` / `vaeljs-lite-core`): QuickJS-backed ECMAScript module runtime via `rquickjs 0.14.0` with zero V8, Tokio, or Hyper dependencies.
  - `[profile.release]` enables `strip = "symbols"` across all 6 release targets (`linux`/`macos`/`windows` × `amd64`/`arm64`), bundling `LICENSE.md`, profile-matched TypeScript `types/`, and `SHA256SUMS.txt`. All 17 `vaeljs*` workspace crates remain `publish = false`.
- **`vael:*` Standard Library & `Vael` Global (20 modules on `vjs`, 15 sync modules on `vjs-lite`):**
  - **`vael:http` (`vjs`):** Go 1.22+-style `ServeMux` router, pure `(req, ctx) => Response` handlers, ergonomic builders/errors/middleware, traversal-proof `.static()`, `hyper 1` HTTP/1.1 server, and zero-socket in-process `.fetch()`.
  - **`vael:db` (`vjs`):** Uniform `@name`/`?` parameterized SQLite database client over `vaeljs-dbapi` (`neotales-dbapi` / `neotales-dbapi-sqlite`) with atomic transactions and redacted error surfaces.
  - **`vael:template` (both `vjs` and `vjs-lite`):** Go `text/template` and Sprig helpers over `neotales-gotmpl` & `neotales-sprig` (`vaeljs-template-core`) with XSS-safe `htmlEscape: true`.
  - **Shared modules (both `vjs` and `vjs-lite`):** `vael:assert`, `vael:chars`, `vael:console`, `vael:crypto` (13 synchronous primitives via `vaeljs-crypto-core`, plus 7 `*Async` worker-pool APIs on `vjs`), `vael:fs` (`vaeljs-fs-core`), `vael:os`, `vael:path`, `vael:slices`, `vael:ssh` (`vaeljs-ssh-core` / `neotales-ssh` with mandatory host trust verification and bounded execution), `vael:strings`, `vael:test`, and `vael:uuid` (`vael:uuid`, `vael:uuid/v4`, `vael:uuid/v7` backed by fallible `getrandom`).
  - **Additional V8-only modules (`vjs`):** `vael:age` (`neotales-age`), `vael:cron`, and `vael:stdio`.
- **`npm:` / `package.json` / `vael.lock` v1 / `.npmrc`:**
  - Zero `node_modules` directory, zero auto-run install or lifecycle scripts, and content-addressed verified CAS tarball caching via `vaeljs-npm`.
  - Deterministic `vael.lock` v1 resolution with `--frozen-lockfile`, `--offline`, and `--no-npm` CLI controls.
  - `.npmrc` scoped registry routing and HTTPS-only Bearer/Basic auth (`${ENV_VAR}` interpolation, cross-origin and out-of-scope redirect auth stripping, zero token leakage).
- **Opt-Outable `node:*` Automation Compatibility (`node-compat`, `--no-node-compat`):**
  - 11 modules on `vjs` (`node:buffer`, `node:child_process`, `node:crypto`, `node:fs`, `node:fs/promises`, `node:os`, `node:path`, `node:path/posix`, `node:path/win32`, `node:process`, `node:url`) and 10 sync modules on `vjs-lite` (all except `node:fs/promises`), backed by `vaeljs-node-core`.
- **Frameworkless Go-Style WebApp Prototype (`examples/webapp/`):**
  - Runnable zero-framework TypeScript web application combining `vael:http`, `vael:db`, `vael:template`, `vael:uuid`, and `vael:crypto`, verified with `vjs test examples/webapp/app.test.ts`.
- **TypeScript, Manifests, Remote Loading & Testing:**
  - Shared erasable TypeScript stripping (`.ts`, `.mts`) via `deno_ast` (`vaeljs-module-policy`) on both `vjs` and `vjs-lite`.
  - `vjs types` and `vjs-lite types` `.d.ts` bundles (`vaeljs-dts`, `--profile <v8|lite>`, `--out-dir <dir>`), verified 1:1 against live runtime exports by `dts_drift` tests.
  - `vael.jsonc` manifests & workspaces (`vaeljs-manifest`): bounded upward discovery, `imports` maps, `workspaces` resolution, and `--config <path>` / `--no-config`.
  - Remote module loading on `vjs` (`vaeljs-remote`): opt-in `--allow-remote` / `VAELJS_ALLOW_REMOTE` for `https:`, `gh:`/`github:`, and `jsr:` with SHA-256 verification and offline cache reads.
  - `vjs test` and `vjs-lite test`: deterministic glob expansion and 14 shared JS+TS test files (81 tests in `tests/js/shared/`) passing identically on both engines.

### Security & Policy

- Remote module loading and remote npm fetches are disabled by default (`--no-allow-remote` overrides `VAELJS_ALLOW_REMOTE`); `vjs-lite` stays strictly local/workspace-only.
- Canonical `vael:` and `node:` module specifiers, fail-closed `vaeljs-module-policy` validation, and `--no-node-compat` opt-out across both runtimes.
- `publish = false` enforced across all 17 workspace crates; all workspace versions aligned to `0.0.0-alpha.0`.

### Known Limitations & Deferred Scope

- Pre-release APIs across Rust crates and `vael:*` modules may change before `0.1.0` and `1.0.0`.
- **Explicitly deferred beyond `0.0.0-alpha.0`:** crates.io publishing (`publish = false`), network DB drivers (Postgres, MySQL, MariaDB, and SQL Server remain feature-deferred), `vael:os/dirs`, `vael:fs/acl`, `vael:archive`, `vjs lsp`, and cute dragon mascot / logo assets.

[Unreleased]: https://github.com/vaelworks/vaeljs/compare/v0.0.0-alpha.20...dev
[0.0.0-alpha.20]: https://github.com/vaelworks/vaeljs/compare/v0.0.0-alpha.19...v0.0.0-alpha.20
[0.0.0-alpha.19]: https://github.com/vaelworks/vaeljs/compare/v0.0.0-alpha.18...v0.0.0-alpha.19
[0.0.0-alpha.18]: https://github.com/vaelworks/vaeljs/compare/v0.0.0-alpha.17...v0.0.0-alpha.18
[0.0.0-alpha.17]: https://github.com/vaelworks/vaeljs/compare/v0.0.0-alpha.16...v0.0.0-alpha.17
[0.0.0-alpha.16]: https://github.com/vaelworks/vaeljs/compare/v0.0.0-alpha.15...v0.0.0-alpha.16
[0.0.0-alpha.15]: https://github.com/vaelworks/vaeljs/compare/v0.0.0-alpha.14...v0.0.0-alpha.15
[0.0.0-alpha.14]: https://github.com/vaelworks/vaeljs/compare/v0.0.0-alpha.13...v0.0.0-alpha.14
[0.0.0-alpha.13]: https://github.com/vaelworks/vaeljs/compare/v0.0.0-alpha.12...v0.0.0-alpha.13
[0.0.0-alpha.12]: https://github.com/vaelworks/vaeljs/compare/v0.0.0-alpha.11...v0.0.0-alpha.12
[0.0.0-alpha.11]: https://github.com/vaelworks/vaeljs/compare/v0.0.0-alpha.10...v0.0.0-alpha.11
[0.0.0-alpha.10]: https://github.com/vaelworks/vaeljs/compare/v0.0.0-alpha.9...v0.0.0-alpha.10
[0.0.0-alpha.9]: https://github.com/vaelworks/vaeljs/compare/v0.0.0-alpha.8...v0.0.0-alpha.9
[0.0.0-alpha.8]: https://github.com/vaelworks/vaeljs/compare/v0.0.0-alpha.7...v0.0.0-alpha.8
[0.0.0-alpha.7]: https://github.com/vaelworks/vaeljs/compare/v0.0.0-alpha.6...v0.0.0-alpha.7
[0.0.0-alpha.6]: https://github.com/vaelworks/vaeljs/compare/v0.0.0-alpha.5...v0.0.0-alpha.6
[0.0.0-alpha.5]: https://github.com/vaelworks/vaeljs/compare/v0.0.0-alpha.4...v0.0.0-alpha.5
[0.0.0-alpha.4]: https://github.com/vaelworks/vaeljs/compare/v0.0.0-alpha.3...v0.0.0-alpha.4
[0.0.0-alpha.3]: https://github.com/vaelworks/vaeljs/compare/v0.0.0-alpha.2...v0.0.0-alpha.3
[0.0.0-alpha.2]: https://github.com/vaelworks/vaeljs/compare/v0.0.0-alpha.1...v0.0.0-alpha.2
[0.0.0-alpha.1]: https://github.com/vaelworks/vaeljs/compare/v0.0.0-alpha.0...v0.0.0-alpha.1
[0.0.0-alpha.0]: https://github.com/vaelworks/vaeljs/releases/tag/v0.0.0-alpha.0
