# vaeljs

The experimental V8 native-addon build is off by default. See
[vaeljs-napi](../vaeljs-napi/README.md) for trusted local `.node` loading
with `--allow-native`, host privileges, and current limitations.

Command-line ECMAScript and erasable TypeScript runtime built on `vaeljs-core`.

By [NeoTales](https://github.com/neotales) and [x0craft](https://github.com/x0craft).

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/vaelworks/vaeljs)

<!-- badges: crates.io, docs.rs, CI. Add once the crate name and first version exist. -->

## Install 📦

```sh
cargo install vaeljs --locked
```

Prebuilt release archives (`vjs`) for eight ABI-qualified targets (Linux glibc/musl, macOS, and Windows × `amd64`, `arm64`; see [`RELEASE.md`](../RELEASE.md) §5) with `SHA256SUMS.txt` and bundled `types/` are published on [GitHub Releases](https://github.com/vaelworks/vaeljs/releases). On stock Alpine the dynamic musl archive needs `apk add --no-cache libgcc libstdc++` before it can start.

Enable opt-in SQL drivers (`vael-db-postgres`, `vael-db-mysql`, `vael-db-mariadb`, `vael-db-mssql`, `vael-db-all`) or messaging clients (`vael-redis`, `vael-nats`, `vael-amqp`, `vael-messaging`) when installing from source:

```sh
cargo install vaeljs --locked --features vael-db-all,vael-messaging
```

## What you can do 🔧

**Run ECMAScript and erasable TypeScript files, tests, declarations, LSP, and SQL migrations from the CLI.**

```sh
# Execute a local module or (with opt-in) an https:/gh:/jsr: URL
vjs app.ts
vjs --allow-remote https://example.test/mod.ts

# Run each test file in an isolated V8 runtime
vjs test "tests/js/shared/*.test.*"

# Emit .d.ts declarations for editors
vjs types --out-dir ./types

# Start the built-in LSP server over stdio
vjs lsp --stdio

# Inspect and apply SQL migrations (via vaeljs-dbapi)
vjs db migrate status
vjs db migrate up
```

Arguments after the script path go to `node:process`'s `argv`, including any
literal `--` there (as in Node.js and Deno). With inline code, use
`vjs -e '…' -- --flag value`; the separator itself is not passed to the script.

For a manifest task or `package.json` script, use `vjs tasks run <name> [args...]`
or `vjs tasks <name> [args...]`. A task named `run` takes precedence over the
alias. Arguments are appended literally to the target task's final command
unless the task uses positional references such as `$1` or `${2}`. Tasks ending
in an assignment-only statement or compound block (`( ... )`, `if`, `try`,
`switch`) need explicit positional references to receive extra arguments.
Append mode does not bind positional variables: an unbound `$0` in the task
or `$1` in a loaded dotenv file is an expansion error. Dependencies receive
no arguments.

Put options before `run` or the task name:

```sh
vjs tasks --config vael.json run MODE=prod build --watch
```

**Use the interactive REPL shell.** Start `vjs` with no arguments on a terminal or run `vjs repl [options]`. Turns are erasable TypeScript/ES modules in one persisted realm with live lexical cells, static/dynamic imports, top-level await, timers, and the private `vael:fmt`/`vael:ansi` renderer. The shell supports a raw line editor (arrows, Home/End, Ctrl+A/E/B/F/K/U/W/Y/L, Ctrl+Left/Right, grapheme/CJK widths, bracketed paste), Up/Down history and Ctrl+R search, getter-free Tab completion, `.help`/`.exit`/`.clear`/`.break`/`.editor`/`.load`/`.save`/`.modules`, and Ctrl+C cancellation that discards the realm and prints `Interrupted; session reset.`. Piped `repl` is a prompt-free batch session with no disk history; persistent history is plaintext at `$XDG_STATE_HOME/vaeljs/repl_history` and can be disabled with `--no-history` or `VAEL_REPL_HISTORY=""`. `--no-color`, `--history-file`, `--no-node-compat`, `--config`, npm, remote, and `--allow-native` policy follow the normal CLI rules; `vjs repl --help` lists build-specific flags. The reserved `repl` name is a subcommand; use `./repl` or `-- repl` for a file and `app.vts repl` for a script argument.

```sh
vjs repl --no-config
vjs repl --help
printf 'let n = 1; n + 1\n' | vjs repl --no-history
```

**Run async-first SSH commands and SFTP transfers (`vael:ssh`).** `vjs` provides both async worker-pool methods (`connect`, `conn.exec`, `conn.sftp.*`, `await using`) and `*Sync` counterparts with mandatory `hostKey` or `knownHosts` verification:

```ts
import { connect } from "vael:ssh";

await using conn = await connect({
  host: "127.0.0.1",
  port: 2222,
  username: "deploy",
  knownHosts: "[127.0.0.1]:2222 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
  agent: true,
});

const res = await conn.exec("uname -a");
console.log(res.status, res.stdout.byteLength);

const entries = await conn.sftp.readDir("/tmp");
console.log(entries.length);
```

**Query databases with fluent builders or safe `sql` templates (`vael:db`).** Open SQLite (`openSqlite`) by default or feature-gated PostgreSQL, MySQL, MariaDB, and SQL Server (`open`):

```ts
import { openSqlite } from "vael:db";

await using db = await openSqlite(":memory:");
await db.execute("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL)");
await db.insertInto("users").values({ name: "Ada" }).execute();

const users = await db.from("users").select("id", "name").all();
const one = await db.sql`SELECT id, name FROM users WHERE name = ${"Ada"}`.first();
console.log(users.length, one);
```

**Build Go-style HTTP/1.1 routers and zero-socket tests (`vael:http`).** Compose `ServeMux`, middleware (`recover`, `requestId`), immutable `HttpResponse` builders, and `.fetch()`:

```ts
import { createRouter, json, recover, requestId } from "vael:http";

const router = createRouter();
router.use(recover(), requestId());
router.get("/users/{id}", (req) => {
  return json({ id: req.param("id") });
});

const res = await router.fetch("/users/42");
console.log(res.status, res.json());
```

**Opt-in native OTLP/HTTP export (`vael:otel`).** Build with `cargo build --locked -p vaeljs --features vael-otel` to expose `vael:otel` (never default). Configuration is resolved once through programmatic options or an allowlisted environment; public HTTPS endpoints are default, loopback/plaintext need explicit options, and secrets stay in the native exporter. Delivery is bounded best effort with explicit `flush()`/`shutdown()`/`Symbol.dispose`; there is no implicit final flush or durable queue. Types include `vael:otel` even when the Cargo feature is disabled.

## Scope

`vaeljs` (`vjs`) is the V8-backed command-line runtime wrapping [`vaeljs-core`](https://github.com/vaelworks/vaeljs/blob/dev/vaeljs-core/README.md), [`vaeljs-dbapi`](https://github.com/vaelworks/vaeljs/blob/dev/vaeljs-dbapi/README.md) (`vjs db migrate`), [`vaeljs-lsp`](https://github.com/vaelworks/vaeljs/blob/dev/vaeljs-lsp/README.md) (`vjs lsp`), and [`vaeljs-dts`](https://github.com/vaelworks/vaeljs/blob/dev/vaeljs-dts/README.md) (`vjs types`).

* **Built-in modules:** 129 default modules (`75 vael:*` specifiers including subpaths + `54 node:*` compatibility modules), plus 3 opt-in messaging modules (`vael:redis`, `vael:nats`, `vael:amqp`) and 1 opt-in native OTLP module (`vael:otel`) for 133 declared (`79 vael:*` + `54 node:*`). Declarations include all opt-in modules; runtime inclusion requires the matching Cargo feature. Canonical `vael:`/`node:` specifiers are never shadowed by `vael.jsonc` or `package.json`.
* **Manifest & workspaces:** Discovers `vael.jsonc` upward for `imports`, `workspaces`, and `db` migration config (`--config <path>` or `--no-config` to override).
* **Offline-first remote & npm:** Remote loading (`https:`, `gh:`/`github:`, `jsr:`, and network `npm:` fetches) is disabled by default; pass `--allow-remote` or set `VAELJS_ALLOW_REMOTE=1` (`--no-allow-remote` overrides). `npm:` and `package.json` resolve via the verified CAS cache and `vael.lock` v2 without `node_modules` or install scripts (`--no-npm`, `--frozen-lockfile`, `--offline`).
* **Exit codes:** `0` on clean exit or all tests passing, `1` on module/test failure (or if a test file registers no tests), and `2` on startup, argument, manifest, or glob errors.

## Features

| Feature | Default | What it enables |
| --- | --- | --- |
| `vael-ansi` | Yes | `vael:ansi` terminal styling and color detection. |
| `vael-archive` | Yes | `vael:archive` hardened `tar`, `tar.gz`, `tar.zst`, `zip` (8 sync + 4 async). |
| `vael-concurrency` | Yes | `vael:concurrency` structured concurrency, cancellation, and timers (implies `vael-error`, `vael-results`). |
| `vael-darwin` | Yes | All 3 `vael:darwin/*` macOS modules (`keychain`, `launchd`, `plist`). |
| `vael-db` | Yes | `vael:db`, `vael:db/migrate`, and `vjs db migrate` (SQLite by default). |
| `vael-db-postgres` | No | Opt-in PostgreSQL driver for `vael:db` and `vjs db migrate`. |
| `vael-db-mysql` | No | Opt-in MySQL driver for `vael:db` and `vjs db migrate`. |
| `vael-db-mariadb` | No | Opt-in MariaDB driver for `vael:db` and `vjs db migrate`. |
| `vael-db-mssql` | No | Opt-in Microsoft SQL Server driver for `vael:db` and `vjs db migrate`. |
| `vael-db-all` | No | Enables all four network SQL drivers alongside `vael-db`. |
| `vael-dotenv` | Yes | `vael:dotenv` zero-I/O dotenv parser, document builder, and expansion. |
| `vael-env` | Yes | `vael:os/env` process env store, `PATH` helpers, expansion, and `EnvDiff`. |
| `vael-error` | Yes | `vael:error` tagged errors, `Panic`, cause chains, and formatting. |
| `vael-exec` | Yes | `vael:exec` argv-only process execution (quote-aware single-string splitting), `vael:exec/script`, 13 `vael:exec/<runner>` subpaths, `which`, and file locking. |
| `vael-fetch` | Yes | `vael:fetch` SSRF-guarded HTTP fetch and atomic streaming download (`allow_private_ips: false` default; global WHATWG `fetch` uses `node-compat` + `vael-fetch` and permits loopback/private IPs). |
| `vael-fmt` | Yes | `vael:fmt` and its 5 subpaths (`bytes`, `duration`, `inspect`, `printf`, `strip-ansi-code`). |
| `vael-freebsd` | Yes | Both `vael:freebsd/*` modules (`jails`, `rc`). |
| `vael-html` | Yes | `vael:html` HTML5 parser, CSS selector queries, and DOM manipulation. |
| `vael-http` | Yes | `vael:http` Go 1.22+ `ServeMux`, middleware, `.static()`, `serve()`, `.fetch()`. |
| `vael-linux` | Yes | All 4 `vael:linux/*` modules (`keyring`, `libsecret`, `mounts`, `systemd`). |
| `vael-os-facades` | Yes | Cross-platform `vael:os/keyring` and `vael:os/service` facades. |
| `vael-redis` | No | Opt-in `vael:redis` RESP2/RESP3 client. |
| `vael-nats` | No | Opt-in `vael:nats` + JetStream client. |
| `vael-amqp` | No | Opt-in `vael:amqp` 0-9-1 client. |
| `vael-messaging` | No | Enables `vael-redis`, `vael-nats`, and `vael-amqp`. |
| `vael-resilience` | Yes | `vael:resilience` and `vael:resilience/http` policies, breakers, limiters, and retry (implies `vael-error`, `vael-results`, `vael-concurrency`). |
| `vael-results` | Yes | `vael:results` anti-Thenable `Result` (`Ok`/`Fail`), `gen`/`step`, and `tryCatch` (implies `vael-error`). |
| `vael-template` | Yes | `vael:template` Go `text/template` + Sprig helpers. |
| `vael-unix` | Yes | All 3 `vael:unix/*` POSIX modules (`rlimit`, `signals`, `user`). |
| `vael-win32` | Yes | All 8 `vael:win32/*` Windows host modules and `win32/pe`. |
| `vael-otel` | No | Opt-in native OTLP/HTTP exporter `vael:otel` (never default; `vael:log`/`vael:trace`/`vael:metrics` required, native-only). |
| `node-compat` | Yes | Enables `node:*` compatibility modules, extended WebCrypto, and Web/WinterCG globals such as `fetch`, Web Streams, timers, `structuredClone`, and messaging. `--no-node-compat` disables those additions but keeps native text codecs, WHATWG `URL`/`URLSearchParams`, and the native WebCrypto subset. Node-specific globals (`global`, `process`, `Buffer`, `setImmediate`, `clearImmediate`) are off by default; enable them with `--node-globals` or `VAELJS_NODE_GLOBALS`. `--no-node-globals` overrides the environment variable. |
| `node-ffi` | Yes | Native `node:ffi` C ABI bridge backed by `vaeljs-ffi` (implies `node-compat`; native only). |
| `node-http2` | Yes | Pure-Rust HTTP/2 client and server for `node:http2`; implies `node-compat`, but `node-compat` alone does not enable it. |
| `node-quic` | Yes | Transport-only Phase 1 `node:quic` on both engines (`vaeljs-core/node-quic`). |
| `node-sqlite` | Yes | Zero-Tokio synchronous `node:sqlite` backed by `vaeljs-sqlite`. |
| `native-addons` | No | Opt-in V8 Node-API bridge (`vaeljs-napi`) for trusted local `.node` addons via `vjs --allow-native`. |
| `npm` | Yes | `npm:`, `package.json`, and `vael.lock` v2 CAS resolution. |

## Limitations

* **No non-erasable TypeScript, JSX, or type checking:** `enum`, `namespace`, parameter properties, `.tsx`, `.jsx`, `.cts`, `.cjs`, `.d.ts`/`.d.mts`/`.d.vts`/`.d.cts`, and Wasm modules are rejected; `.node` addons require building with `--features native-addons` and opting in with `--allow-native`.
* **No sandbox:** Scripts run with the user's host filesystem and network authority (`--allow-remote` is not SSRF protection or a host allowlist).

## Verification

```sh
cargo test -p vaeljs --all-targets
cargo clippy -p vaeljs --all-targets -- -D warnings
cargo doc -p vaeljs --no-deps
```

## Licence 📜
MIT. See [LICENSE.md](LICENSE.md) and [`vaeljs-core` third-party notices](https://github.com/vaelworks/vaeljs/blob/dev/vaeljs-core/THIRD_PARTY_NOTICES.md).
