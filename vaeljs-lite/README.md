# vaeljs-lite

Command-line ECMAScript and erasable TypeScript runtime for VaelJS Lite, built on QuickJS.

By [NeoTales](https://github.com/neotales) and [x0craft](https://github.com/x0craft).

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/vaelworks/vaeljs)

<!-- badges: crates.io, docs.rs, CI. Add once the crate name and first version exist. -->

## Install 📦

```sh
cargo install vaeljs-lite --locked
```

Prebuilt release archives (`vjs-lite`) for eight ABI-qualified targets (Linux glibc/musl, macOS, and Windows × `amd64`, `arm64`; see [`RELEASE.md`](../RELEASE.md) §5) with `SHA256SUMS.txt` and bundled `types/` are published on [GitHub Releases](https://github.com/vaelworks/vaeljs/releases). On stock Alpine the dynamic musl archive needs `apk add --no-cache libgcc` before it can start.

Because `vaeljs-lite` is excluded from the workspace's default V8 members, build or run it from source explicitly with `-p vaeljs-lite`:

```sh
cargo run --locked -p vaeljs-lite --bin vjs-lite -- hello.ts
```

## What you can do 🔧

**Run ECMAScript and erasable TypeScript modules synchronously on QuickJS.** `.js`, `.mjs`, `.vjs`, `.ts`, `.mts`, `.vts`, and extensionless files run without a build step, preserving line and column numbers in stack traces.

```sh
vjs-lite hello.ts
vjs-lite --allow-remote https://example.test/mod.ts
vjs-lite --allow-remote jsr:@scope/pkg@^1.0.0
```

Arguments after the script path go to `node:process`'s `argv`, including any
literal `--` there (as in Node.js and Deno). With inline code, use
`vjs-lite -e '…' -- --flag value`; the separator itself is not passed to the script.

For a manifest task or `package.json` script, use `vjs-lite tasks run <name> [args...]`
or `vjs-lite tasks <name> [args...]`. A task named `run` takes precedence over the
alias. Arguments are appended literally to the target task's final command
unless the task uses positional references such as `$1` or `${2}`. Tasks ending
in an assignment-only statement or compound block (`( ... )`, `if`, `try`,
`switch`) need explicit positional references to receive extra arguments.
Append mode does not bind positional variables: an unbound `$0` in the task
or `$1` in a loaded dotenv file is an expansion error. Dependencies receive
no arguments.

Put options before `run` or the task name:

```sh
vjs-lite tasks --config vael.json run MODE=prod build --watch
```

**Use the interactive REPL shell.** Start `vjs-lite` with no arguments on a terminal or run `vjs-lite repl [options]`. The shared `vaeljs-std` shell uses the zero-Tokio QuickJS session adapter (`Runtime::into_repl()`), keeping lexical cells, closures, classes, module identities, await, and timers in one realm until `.clear` or a hard interrupt. It provides the raw line editor, bracketed paste, getter-free Tab completion, Up/Down and Ctrl+R history, `.help`/`.exit`/`.clear`/`.break`/`.editor`/`.load`/`.save`/`.modules`, and plaintext bounded history (`--no-history`, `--history-file`, `VAEL_REPL_HISTORY`). Batch mode (`repl` with piped stdin) emits no prompts, writes no disk history, and returns 0 or 1 with sticky turn errors; `vjs-lite repl --help` shows only flags available in the current build. `--no-node-compat` still supports TypeScript stripping, `vael:*` imports, and dot-commands.

```sh
vjs-lite repl --no-config
vjs-lite repl --help
printf 'await Promise.resolve(42)\n' | vjs-lite repl --no-history
```

**Run async and synchronous SSH commands and SFTP transfers (`vael:ssh`).** `vjs-lite` provides both async (`await connect` / `await conn.exec` / `conn.sftp.*`, `[Symbol.asyncDispose]()`) via the zero-Tokio `HostReactor` and synchronous (`connectSync` / `execSync` / `conn.sftp.*Sync`, `[Symbol.dispose]()`) surfaces with mandatory `hostKey` or `knownHosts` verification:

```ts
import { connectSync } from "vael:ssh";

using conn = connectSync({
  host: "127.0.0.1",
  port: 2222,
  username: "deploy",
  knownHosts: "[127.0.0.1]:2222 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
  agent: true,
});

const res = conn.execSync("uname -a");
console.log(res.status, res.stdout.byteLength);

const entries = conn.sftp.readDirSync("/tmp");
console.log(entries.length);
```

**Render Go templates and manage local files (`vael:template` & `vael:fs`).** Compose `text/template` + Sprig helpers with async-first filesystem operations and synchronous counterparts:

```ts
import { mkdirSync, readTextFileSync, rmSync, writeTextFileSync } from "vael:fs";
import { createTemplateSet, render } from "vael:template";

console.log(render("Hello, {{ upper .name }}!", { name: "vjs-lite" }));

const set = createTemplateSet({ htmlEscape: true })
  .add("layout", "<html><body>{{ block \"content\" . }}{{ end }}</body></html>")
  .add("page", "{{ template \"layout\" . }}{{ define \"content\" }}<p>{{ .msg }}</p>{{ end }}");

mkdirSync("/tmp/vael-lite-demo", { recursive: true });
writeTextFileSync("/tmp/vael-lite-demo/index.html", set.render("page", { msg: "<safe>" }));
console.log(readTextFileSync("/tmp/vael-lite-demo/index.html"));
rmSync("/tmp/vael-lite-demo", { recursive: true });
```

**Run isolated `vael:test` suites and emit `.d.ts` declarations.**

```sh
# Run each matching file in a fresh QuickJS runtime
vjs-lite test 'tests/js/shared/*.test.js' 'tests/js/shared/*.test.ts'
vjs-lite test --allow-remote --offline 'apps/**/*.test.ts'

# Emit TypeScript declarations for editors (defaults to --profile lite)
vjs-lite types > vjs-lite.d.ts
vjs-lite types --out-dir ./types
vjs-lite types --profile v8 > vjs.d.ts
```

**Opt-in native OTLP/HTTP export (`vael:otel`).** Build with `cargo build --locked -p vaeljs-lite --features vael-otel` to expose `vael:otel` without Tokio or V8 (never default). Loopback/plaintext require explicit options, custom headers are limited to one verified HTTPS origin, and environment configuration is read once per exporter. Delivery is bounded best effort with explicit `flush()`/`shutdown()`/`Symbol.dispose` and no implicit exit flush; types include `vael:otel` even when the Cargo feature is disabled, and the module is absent in virtual-fs/wasm32.

## Scope

`vaeljs-lite` (`vjs-lite`) is the secondary command-line wrapper around [`vaeljs-lite-core`](../vaeljs-lite-core/README.md), providing a QuickJS-NG CLI with **zero `tokio`, zero `hyper`, and zero V8** in default builds. Async I/O, timers, and offloaded CPU work run on `vaeljs-lite-core`'s zero-Tokio `HostReactor` (`std::sync::Condvar` + bounded `WorkerPool` + native `TimerQueue`).

* **Manifest discovery (`vael.jsonc`):** Local modules discover `vael.jsonc` upward for `imports` and `workspaces` (including enclosing workspace roots when running inside a member directory) unless `--config <path>` or `--no-config` is passed.
* **Remote loading (`--allow-remote` / `VAELJS_ALLOW_REMOTE`):** Offline by default. `--allow-remote` (or `VAELJS_ALLOW_REMOTE=1`/`true`) enables `https:`, `gh:`/`github:`, and `jsr:` entrypoints and imports plus online `npm:` registry fetches. `--no-allow-remote` overrides `VAELJS_ALLOW_REMOTE`. Plaintext `http://` and credentialed URLs are rejected.
* **npm & `package.json`:** Resolves `npm:` specifiers, nearest `package.json` (`dependencies`, `exports`, `#imports`, peer deps, WinterTC `"vael"` condition), `vael.lock` v2, and `.npmrc` scoped registries with HTTPS-only Bearer auth via the verified CAS cache with zero `node_modules` and zero lifecycle scripts. Control with `--no-npm`, `--frozen-lockfile`, and `--offline`.
* **Built-in modules (`138` default, `139` declarations):** Exposes `84` `vael:*` specifiers (`vael:ansi`, `vael:archive` sync + async, `vael:assert`, `vael:chars`, `vael:concurrency`, `vael:console`, `vael:crypto` 22 sync + 9 `*Async`, `vael:darwin/*` [3], `vael:dotenv`, `vael:error`, `vael:exec` sync + async (+ `vael:exec/script` and 13 `vael:exec/<runner>` subpaths, native only), `vael:fetch` sync + async `fetch`/`download`, `vael:fmt` + 5 subpaths, `vael:freebsd/*` [2], `vael:fs`, `vael:fs/acl`, `vael:html`, `vael:keepass`, `vael:linux/*` [4], `vael:os`, `vael:os/{dirs,env,keyring,proc,release,service,signals,sysinfo,user}`, `vael:path`, `vael:resilience`, `vael:resilience/http`, `vael:results`, `vael:slices`, `vael:ssh` async + `*Sync`, `vael:stdio`, `vael:strings`, `vael:template`, `vael:test` including `{ timeout }`, `vael:unix/*` [3], `vael:uuid`, `vael:uuid/v4`, `vael:uuid/v7`, `vael:win32/*` [8]) and `54` `node:*` compatibility modules (`52` without the `timers` feature), plus opt-in `vael:db` & `vael:db/migrate` via `vael-db`..`vael-db-all` and opt-in native `vael:otel` via `vael-otel` (declarations include `vael:otel`; runtime inclusion requires the feature).
* **Web and Node globals:** `--no-node-compat` disables `node:*` modules, Node globals, and additions such as extended WebCrypto, `fetch`, Web Streams, and structured clone, but keeps the native text codecs, WHATWG `URL`/`URLSearchParams`, and WebCrypto subset. `Intl.Segmenter` is controlled separately by the `intl-segmenter` Cargo feature. Global `fetch` allows loopback/private endpoints; `vael:fetch` remains SSRF-hardened. Node-specific globals (`global`, `process`, `Buffer`, `setImmediate`, `clearImmediate`) stay off unless `--node-globals` or `VAELJS_NODE_GLOBALS` is set; `--no-node-globals` overrides the environment variable.
* **Exit codes:** `0` on success, `1` on module/test/unsettled/unhandled failure (or when a test file registers no tests), and `2` on startup, flag, manifest, or glob errors.

## Features

`vaeljs-lite` selects its core modules (`manifest`, `timers`, `vael-assert`, `vael-chars`, `vael-concurrency`, `vael-console`, `vael-crypto`, `vael-error`, `vael-fs`, `vael-os`, `vael-path`, `vael-resilience`, `vael-results`, `vael-slices`, `vael-ssh`, `vael-strings`, `vael-test`, `vael-uuid`, `typescript`) explicitly from `vaeljs-lite-core` and exposes the following opt-outable and opt-in features:

| Feature | Default | What it enables |
| --- | --- | --- |
| `intl-segmenter` | Yes | `Intl.Segmenter` (`grapheme`, `word`, and `sentence` segmentation via `unicode-segmentation`). |
| `vael-ansi` | Yes | `vael:ansi` terminal styling and color detection. |
| `vael-archive` | Yes | `vael:archive` hardened `tar`, `tar.gz`, `tar.zst`, and `zip` helpers (8 sync + 4 async). |
| `vael-darwin-plist` | Yes | Pure-Rust `vael:darwin/plist` XML & binary `bplist00` property list codec. |
| `vael-darwin` | Yes | All 3 `vael:darwin/*` macOS modules (`keychain`, `launchd`, `plist`). |
| `vael-dotenv` | Yes | `vael:dotenv` zero-I/O dotenv parser, document builder, and expansion. |
| `vael-env` | Yes | `vael:os/env` process/store env store, `PATH` helpers, expansion, and `EnvDiff`. |
| `vael-exec` | Yes | `vael:exec` argv-only sync + async process execution with quote-aware single-string splitting, `vael:exec/script`, 13 `vael:exec/<runner>` subpaths (native only), `which`, file locks, and `spawn`. |
| `vael-fetch` | Yes | `vael:fetch` SSRF-guarded sync + async `fetch` and `download` with `AbortSignal` (global WHATWG `fetch()` uses `vaeljs-std/fetch` via `HostReactor` with loopback/private IPs permitted; `vael:fetch` keeps `allow_private_ips: false`). |
| `vael-fmt` | Yes | `vael:fmt` and its 5 subpaths (`bytes`, `duration`, `inspect`, `printf`, `strip-ansi-code`). |
| `vael-freebsd` | Yes | Both `vael:freebsd/*` modules (`jails`, `rc`). |
| `vael-html` | Yes | `vael:html` synchronous HTML5 parser, CSS selector queries, and DOM manipulation. |
| `vael-linux` | Yes | All 4 `vael:linux/*` modules (`keyring`, `libsecret`, `mounts`, `systemd`). |
| `vael-os-facades` | Yes | Cross-platform `vael:os/keyring` and `vael:os/service` facades. |
| `vael-template` | Yes | `vael:template` Go `text/template` and Sprig helpers. |
| `vael-unix` | Yes | All 3 `vael:unix/*` POSIX modules (`rlimit`, `signals`, `user`). |
| `vael-win32-pe` | Yes | Pure-Rust `vael:win32/pe` PE `VS_VERSIONINFO` resource parser. |
| `vael-win32` | Yes | All 8 `vael:win32/*` Windows host modules and `win32/pe`. |
| `vael-otel` | No | Opt-in native OTLP/HTTP exporter `vael:otel` (never default; native-only, zero Tokio/V8). |
| `node-compat` | Yes | `50` core `node:*` compatibility modules (`48` without `timers`, excluding `node:http2`, `node:quic`, `node:sqlite`, and `node:ffi`; including `node:timers*`, `node:fs/promises`, async `zlib`/`crypto`, `node:readline`, `node:readline/promises`, `node:async_hooks`, `node:worker_threads`, `node:repl`, `node:sea`, `child_process.execFile`) plus default Web/WinterCG globals (`--node-globals` adds `global`, `process`, `Buffer`, `setImmediate`, `clearImmediate`). |
| `node-ffi` | Yes | Native `node:ffi` C ABI bridge backed by `vaeljs-ffi` (implies `node-compat`; native only). |
| `node-http2` | Yes | Zero-Tokio `simoom-h2 0.2.0` client and server wire transport for `node:http2` (h2c, TLS ALPN, `allowHTTP1`, extended CONNECT; implies `node-compat`; native only). |
| `node-quic` | Yes | Transport-only Phase 1 `node:quic` on the shared sans-I/O `quinn-proto` engine (implies `node-compat`; native only). |
| `node-sqlite` | Yes | Zero-Tokio synchronous `node:sqlite` backed by `vaeljs-sqlite` (implies `node-compat`; native only). |
| `remote` | Yes | `https:`, `gh:`/`github:`, and `jsr:` remote module loading (`--allow-remote`). |
| `npm` | Yes | `npm:`, `package.json`, and `vael.lock` CAS resolution (implies `remote`). |
| `tokio-reactor` | No | Opt-in Tokio async host reactor in `vaeljs-lite-core`. |
| `vael-db` | No | Opt-in `vael:db` & `vael:db/migrate` SQLite support (implies `tokio-reactor`). |
| `vael-db-postgres` | No | Opt-in PostgreSQL driver for `vael:db` (implies `vael-db`). |
| `vael-db-mysql` | No | Opt-in MySQL driver for `vael:db` (implies `vael-db`). |
| `vael-db-mariadb` | No | Opt-in MariaDB driver for `vael:db` (implies `vael-db`). |
| `vael-db-mssql` | No | Opt-in SQL Server driver for `vael:db` (implies `vael-db`). |
| `vael-db-all` | No | Enables all five SQL drivers (`sqlite`, `postgres`, `mysql`, `mariadb`, `mssql`). |

### Opt-In Tokio & `vael:db` Builds

Default `vjs-lite` builds keep `tokio-reactor` and `vael-db*` disabled so the published CLI stays **100% zero-Tokio** (preserving CI's `Engine Graph Isolation` invariant and minimal binary footprint). If you want a custom `vjs-lite` binary with `vael:db` or Tokio reactor support, enable the opt-in Cargo features explicitly:

```sh
# SQLite-only vael:db + vael:db/migrate
cargo build --locked -p vaeljs-lite --features vael-db

# All SQL drivers (SQLite, PostgreSQL, MySQL, MariaDB, SQL Server)
cargo build --locked -p vaeljs-lite --features vael-db-all

# Tokio host reactor only (without vael:db)
cargo build --locked -p vaeljs-lite --features tokio-reactor
```

For Rust embedding, `wasm32-unknown-unknown` builds, and `RuntimeOptions::with_tokio_handle`, see [`vaeljs-lite-core`](../vaeljs-lite-core/README.md) and the [Wasm Compatibility Matrix](../EMBEDDING.md#5-explicit-wasm-wasm32-unknown-unknown-compatibility-matrix).

## Limitations

* **Zero Tokio, zero V8, zero Hyper by default:** No HTTP server (`vael:http`) or broker clients (`vael:{redis,nats,amqp}`). Default `vjs-lite` uses the zero-Tokio `HostReactor` + `WorkerPool` + `TimerQueue` for async `vael:*` and `node:*` modules (`vael:fetch`, `vael:ssh`, `vael:archive`, `vael:crypto`, `vael:exec`, `vael:test { timeout }`, `node:timers*`, `node:fs/promises`, async `node:zlib`/`node:crypto`, `node:child_process.execFile`).
* **V8-only modules are absent:** `vael:age`, `vael:amqp`, `vael:cron`, `vael:http`, `vael:nats`, and `vael:redis` are V8-only. `node:async_hooks`, `node:readline`, and `node:readline/promises` are available on both engines, and native Linux/macOS/Windows builds also provide real `node:net`, `node:tls`, `node:dns`, `node:dns/promises`, `node:http`, `node:https`, and `node:http2` wire transports (the last via the zero-Tokio `simoom-h2` engine). `vael:db` and `vael:db/migrate` require building with `--features vael-db`..`vael-db-all`.
* **No non-erasable TypeScript, JSX, or type checking:** `enum`, `namespace`, parameter properties, `.tsx`, `.jsx`, `.cts`, and `.d.ts`/`.d.mts`/`.d.vts`/`.d.cts` files are rejected.
* **No permissions or sandbox:** Scripts run with the user's host filesystem and network authority. For `wasm32` in-browser sandboxing, see [`vaeljs-lite-core`](../vaeljs-lite-core/README.md) and [`EMBEDDING.md`](../EMBEDDING.md#5-explicit-wasm-wasm32-unknown-unknown-compatibility-matrix).

## Verification

```sh
cargo build --offline --locked -p vaeljs-lite
cargo test --offline --locked -p vaeljs-lite --all-targets
cargo clippy --locked -p vaeljs-lite --all-targets -- -D warnings
cargo doc -p vaeljs-lite --no-deps
```

## Licence 📜
MIT. See [LICENSE.md](LICENSE.md) and [`vaeljs-lite-core` third-party notices](https://github.com/vaelworks/vaeljs/blob/dev/vaeljs-lite-core/THIRD_PARTY_NOTICES.md).

`vael:fs` provides async-first I/O and `*Sync` counterparts, including `rm`/`rmSync`, `readdir`/`readdirSync`, `FsFile`, `walk`, `expandGlob`, `writeFileAtomic`/`writeFileAtomicSync`, and the `isNotFoundError`, `isAlreadyExistsError`, and `isPermissionDeniedError` predicates. The wasm32 virtual filesystem exposes the same API, with unsupported native capabilities reported as errors.
