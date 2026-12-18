# VaelJS

Fast, secure-by-default JavaScript and TypeScript runtimes for automation, Go-style web apps, and Rust embedding — **`vjs`** (V8) and **`vjs-lite`** (QuickJS).

By [NeoTales](https://github.com/neotales) and [x0craft](https://github.com/x0craft).

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/vaelworks/vaeljs)

- **Erasable TypeScript out of the box:** Run `.ts`, `.mts`, `.vts`, `.js`, `.mjs`, and `.vjs` directly without a build step (`enum`, `namespace`, and transforms are rejected; no type-checking).
- **Explicit `vael:*` standard library:** Canonical specifiers (`vael:http`, `vael:db`, `vael:template`, `vael:fs`, `vael:ssh`, `vael:crypto`, `vael:age`, `vael:cron`, `vael:os/env`, `vael:dotenv`, `vael:html`, `vael:s3`, `vael:test`, opt-in `vael:otel`, and platform `vael:os/*`, `vael:win32/*`, `vael:unix/*`, `vael:linux/*`, `vael:darwin/*`, `vael:freebsd/*`).
- **Zero-`node_modules` `npm:`, remote & `vael.jsonc`:** Content-verified CAS cache, `vael.lock` v2, `.npmrc` scoped auth (`${ENV_VAR}`), `jsr:` / `gh:` / `https:` imports, `vael.jsonc` workspaces, and no automatic lifecycle scripts.
- **Default Web/WinterCG globals & opt-outable `node:*` compatibility:** Native `TextEncoder`, `TextDecoder`, `URL`, `URLSearchParams`, and a WebCrypto subset work without Node compatibility (including on `wasm32`). The default Node-compatibility profile adds 54 `node:*` modules in `vjs` and 54 in `vjs-lite` (52 without Lite's `timers` Cargo feature), extended WebCrypto, Web Streams, `fetch`, timers, and other WinterCG globals. Global `fetch()` permits loopback/private endpoints (unlike SSRF-hardened `vael:fetch`). Node-specific globals (`global`, `process`, `Buffer`, `setImmediate`, `clearImmediate`) are off by default. Enable them with `compat.nodeGlobals` in `vael.jsonc`, `VAELJS_NODE_GLOBALS`, or `--node-globals`; `--no-node-globals` overrides project and environment settings, and `--no-node-compat` disables them.
- **Go-style frameworkless web apps:** Immutable `(req, ctx) => Response` handlers over `vael:http` `ServeMux`, SQLite via `vael:db`, and XSS-safe `vael:template`.

**Interactive REPL shell:** `vjs repl` and `vjs-lite repl` (or bare `vjs`/`vjs-lite` on a terminal) share the same first-party line editor, bounded history, dot-commands, and private realm helper on both engines. Turns are erasable TypeScript/ES modules in one persisted realm with lexical cells, imports, await, and timers; `.clear` or a hard Ctrl+C discards the realm. Piped `repl` is a prompt-free batch session with no disk history, and `.save` writes a source transcript rather than a state snapshot. History is plaintext at `$XDG_STATE_HOME/vaeljs/repl_history` (`--no-history`, `--history-file <path>`, or `VAEL_REPL_HISTORY=""` opt out).

```sh
vjs repl
vjs-lite repl --no-config --no-history
printf 'const x: number = await Promise.resolve(42);\nx + 1\n' | vjs repl
```

## Install

Linux, macOS, and Windows Git Bash, MSYS2, and Cygwin (`install.sh`; HTTPS, TLS 1.2+, SHA-256 checked against `SHA256SUMS.txt` before extract; shell profiles are never modified):

```sh
curl -fsSL https://vaeljs.com/install.sh | bash
curl -fsSL https://vaeljs.com/install.sh | bash -s -- --lite
curl -fsSL https://vaeljs.com/install.sh | bash -s -- --all --version v0.0.0-alpha.19
```

Windows PowerShell 5.1 or PowerShell 7+, and PowerShell 7+ on Linux or macOS (`install.ps1`). On Windows, `Unblock-File` runs only after the checksum matches. On Linux and macOS, `install.ps1` does not edit shell profiles.

```powershell
irm https://vaeljs.com/install.ps1 | iex
```

Binaries go into the shared user bin directory — `~/.local/bin` on Linux/macOS, `%LOCALAPPDATA%\Programs\bin` on Windows — honouring `XDG_BIN_HOME` on every platform; `--install-dir` / `VAEL_INSTALL_DIR` places the binary **directly** in that directory (no `bin` child is appended, unlike older releases). Supporting files (`types/`, `LICENSE.md`, and `THIRD_PARTY_NOTICES.md` when the release archive includes it) go under `${XDG_DATA_HOME:-<platform data default>}/vaeljs`. Linux hosts auto-detect glibc (dynamic) vs musl (dynamic, `>= v0.0.0-alpha.19`; older tags are glibc-only). Migration from the old per-app layout: remove `~/.vael/bin` (and any `PATH` entry pointing at it or at `<VAEL_INSTALL_DIR>\bin`) and add the shared bin directory to `PATH` instead; reinstalling with the current installers places binaries in the shared location. `install.sh` does not edit shell profiles. On Windows, `install.ps1` adds the resolved bin directory to the current user's `Path` unless `-NoModifyPath` or `VAEL_NO_MODIFY_PATH=1` is set; it does not modify the system `Path` or rewrite unexpanded `%VAR%` entries. See [Installation](https://vaeljs.com/getting-started/installation/) for flags, manual checksums, and building from source. When no version is passed, the installers read `https://raw.githubusercontent.com/vaelworks/vaeljs/dev/latest.txt` first and fall back to `https://vaeljs.com/latest.txt`. Update `latest.txt` only after that tag's release assets are live ([`RELEASE.md`](RELEASE.md)).

**Alpine Linux runtime prerequisite:** the musl archives are dynamic, so on stock Alpine they need their runtime libraries installed before they can start: `apk add --no-cache libgcc` for `vjs-lite`, or `apk add --no-cache libgcc libstdc++` for `vjs`.

## Quick Start

Run a TypeScript or JavaScript module, run tests, generate `.d.ts` declarations, or launch the Go-style web app prototype:

```sh
# Run an ES module or erasable TypeScript file
vjs examples/hello.js
vjs-lite examples/hello.js

# Run tests (each file runs in an isolated runtime)
vjs test "tests/js/shared/*.test.*"
vjs-lite test "tests/js/shared/*.test.*"

# Emit TypeScript declarations for your editor
vjs types --out-dir ./types
vjs-lite types --out-dir ./types

# Run the zero-framework Go-style webapp prototype and its tests
vjs examples/webapp/main.ts
vjs test examples/webapp/app.test.ts
```

Remote loading (`https:`, `gh:`, `github:`, `jsr:`, and network `npm:` fetches) is disabled by default in both `vjs` and `vjs-lite`; pass `--allow-remote` or set `VAELJS_ALLOW_REMOTE=1` to opt in.

Publishing a library to JSR? See [JSR publishing for VaelJS](docs/jsr-publishing.md)
for optional built-in lookups that work across runtimes.

## `vjs` vs `vjs-lite`

| Feature | `vjs` (`vaeljs`) | `vjs-lite` (`vaeljs-lite`) |
| --- | --- | --- |
| **JS Engine** | V8 (`deno_core 0.414.0`) | QuickJS-NG (`vaeljs-rquickjs-core 0.0.0-alpha.0`) |
| **Rust `Vael.engine`** | `"vael"` | `"vael-lite"` |
| **Erasable `.ts` / `.mts` / `.vts`** | Yes (`deno_ast`) | Yes (`deno_ast`, opt-outable) |
| **Async I/O, Timers & Server** | Yes (Tokio + Hyper + `vael:http` / `vael:db` / `vael:cron`) | Zero-Tokio `HostReactor` + `WorkerPool` + native timers (`vael:{fetch,ssh,archive,crypto,exec}`, `vael:test { timeout }`, `node:{timers*,fs/promises,zlib,crypto,child_process}`; no `vael:http`/`cron` or default `vael:db`) |
| **Built-in Modules** | 136 default (82 `vael:*` + 54 `node:*`; +3 opt-in `vael:{redis,nats,amqp}` and +1 opt-in `vael:otel` = 140 declared) | 131 default (77 `vael:*` + 54 `node:*`; 129 without `timers`; +opt-in `vael:db` / `vael:db/migrate` and `vael:otel` = 132 declared) |
| **Native Node networking** | `node:dgram`, `node:net`, `node:tls`, `node:dns`, `node:dns/promises`, `node:http`, `node:https`, `node:http2`, `node:quic` wire transport | UDP (`node:dgram`), TCP, TLS, DNS, HTTP/1.1, HTTP/2 (h2c, TLS ALPN, `allowHTTP1`, extended CONNECT), and QUIC via the same module specifiers; `node:sqlite` and `node:ffi` also run on both engines (native) |
| **`npm:`, Remote & `vael.jsonc`** | Yes (`npm:`, `jsr:`, `gh:`/`github:`, `https:`, `vael.jsonc`; remote opt-in) | Yes (`npm:`, `jsr:`, `gh:`/`github:`, `https:`, `vael.jsonc`; blocking `ureq` + `rustls`, opt-outable) |
| **Embedding Footprint** | Full V8 + Tokio + Hyper (`vaeljs-core`, native-only) | Small, zero-V8 / zero-Tokio / zero-Hyper default (`vaeljs-lite-core`), opt-in `tokio-reactor` / `vael-db*`, and `wasm32` support (`32 vael:*` modules) |

On V8, `node:http2` requires the default `node-http2` feature (V8 + `h2` over Tokio), which implies `node-compat`. On native Lite, the default `node-http2` feature adds the zero-Tokio `simoom-h2 0.2.0` client and server; without it, `node:http2` stays importable but transport entry points fail with `ERR_NOT_IMPLEMENTED`. Lite Node networking is unavailable on Wasm and denied in virtual-filesystem mode.

[`node:vm`](docs/node-vm.md) supports main-realm compilation on both native engines and guest realms on QuickJS. V8 rejects guest creation; neither engine offers `node:vm` as a hostile-code security boundary.

See [vjs vs vjs-lite](https://vaeljs.com/getting-started/vjs-vs-vjs-lite/) for the complete module and flag matrix, and [`EMBEDDING.md`](EMBEDDING.md#5-explicit-wasm-wasm32-unknown-unknown-compatibility-matrix) for the Rust embedding and Wasm (`wasm32`) compatibility matrix.

### Project compatibility and npm lifecycle policy

Both CLIs read runtime defaults from the entry's `vael.jsonc` or `vael.json`.
For example, `"compat": {"nodeGlobals": true, "npmCjs": false}` enables Node
globals and disables npm CommonJS for that project. Workspace members override
individual keys, including `nodeCompat`. CLI flags such as `--no-npm-cjs` take
precedence; `VAELJS_NODE_GLOBALS` also overrides the manifest's `nodeGlobals`.
`--no-config` skips project defaults. Disabling Node compatibility disables
`node:*` modules, Node globals, npm CommonJS, and the additional WinterCG
globals. The native text codecs, WHATWG `URL`/`URLSearchParams`, and WebCrypto subset stay available. The subset
provides random values, UUIDs, SHA-2 digests, and raw HMAC import, sign, and
verify. HMAC accepts SHA-1 for legacy interoperability only, not for plain
digests or HMAC JWK keys. Native Lite needs either the `vael-crypto` or
`node-compat` Cargo feature for WebCrypto.

For local ESM scripts that need `createRequire()`, opt in with
`vjs --local-cjs-root <dir> script.mjs` (or `vjs-lite`). The flag comes before
the script; after a script or task name it is forwarded as an argument. The
`run` alias is optional and does not override a file or task named `run`. The
directory is resolved relative to the invocation directory. Both the real
caller and the parent supplied to `createRequire()` must be inside it. This
confines CommonJS file resolution, not what allowed built-ins can do. Choose a
trusted, stable directory. The flag requires Node compatibility but not npm or Node globals;
there is no automatic root, global `require`, or inheritance by workers.

`add` and `install` ignore dependency hooks by default and warn by name.
Use `--deny-lifecycle-scripts` to reject any reachable declaration, including
`prepare`. Use these switches only after the subcommand. A bare
`add --allow-scripts a` selects the entire graph added by `a`;
`--allow-scripts=a,@org/b@1.2.3` limits selection to matching npm packages.
Signed requests require existing `vael.lock` v2 pins, a detached
`vael.scripts.lock`, and `--script-key=<64 lowercase hex>` with the reviewer's
Ed25519 public key.

**Execution is not enabled.** Signed planning only reads existing pins and
cached artifacts. Even a verified plan returns unsupported without modifying
the project or cache.
Enabling it requires positive isolation tests on provisioned Linux with trusted
bubblewrap, a minimal read-only shell root, and delegated cgroup v2. There is
no host-shell fallback, and npm installs do not create `node_modules`.

## Built-in Modules Overview

Built-ins are imported strictly by canonical `vael:*` or `node:*` specifiers (bare names never shadow built-ins).

Native file runs make process stdin available through `vael:stdio` to the
whole realm, including imported code. Reads and writes can block indefinitely.
Closing `stdin` retires the shared wrapper, not the OS descriptor. There is no
arbitrary file or descriptor API. On Lite, `vael-stdio` is enabled by default
and does not require Node, npm, or Tokio; Wasm does not expose it.

| Module(s) | Summary | Engine | Reference |
| --- | --- | --- | --- |
| `vael:http` | Go 1.22+ `ServeMux`, middleware, `.static()`, `serve()`, zero-socket `.fetch()` | `vjs` | [vael:http](https://vaeljs.com/modules/vael-http/) |
| `vael:db`, `vael:db/migrate` | SQLite (`openSqlite`), opt-in PostgreSQL/MySQL/MariaDB/SQL Server (`open`), fluent query builder, `sql` templates, savepoints, rich types, and SQL migrations | `vjs` (`vjs-lite` opt-in `vael-db` / `vael-db-all`) | [vael:db](https://vaeljs.com/modules/vael-db/) |
| `vael:redis`, `vael:nats`, `vael:amqp` | Opt-in (`vael-redis`, `vael-nats`, `vael-amqp`, or `vael-messaging`) pure-Rust Redis RESP2/3, NATS + JetStream, and AMQP 0-9-1 clients over TCP/rustls | `vjs` (opt-in) | [all modules](https://vaeljs.com/modules/overview/) |
| `vael:template` | Go `text/template` + Sprig helpers with `htmlEscape` | Both | [vael:template](https://vaeljs.com/modules/vael-template/) |
| `vael:archive` | Hardened `tar`, `tar.gz`, `tar.zst`, `tar.xz`, `tar.bz2`, and `zip` pack/unpack/list/read/extract/create (8 sync + 4 async) | Both | [vael:archive](https://vaeljs.com/modules/vael-archive/) |
| `vael:fs`, `vael:fs/acl` | Async-first filesystem ops with `*Sync` counterparts, `writeFileAtomic`/`writeFileAtomicSync`, POSIX modes/ACLs, xattrs, and Windows DACLs | Both | [vael:fs](https://vaeljs.com/modules/vael-fs/) |
| `vael:ssh` | Async-first (`connect` / `conn.exec` / `conn.sftp.*`) and `*Sync` (`connectSync` / `execSync` / `conn.sftp.*Sync`), `agentSocket` / Windows pipe agent, mandatory host trust (`hostKey` / `knownHosts`) | Both | [vael:ssh](https://vaeljs.com/modules/vael-ssh/) |
| `vael:s3` | Sync + async S3-compatible object storage (SigV4, smart addressing, multipart with abort cleanup, presign, native streaming); `S3Client.fromEnv()` reads only the runtime env store | Both (non-`wasm32`) | [vael:s3](https://vaeljs.com/modules/overview/) |
| `vael:crypto` | AES-GCM/CBC, SHA-2, HMAC, BLAKE2b/2s/3, PBKDF2, scrypt, bcrypt, Shamir, timingSafeEqual (22 sync + 9 async) | Both | [vael:crypto](https://vaeljs.com/modules/vael-crypto/) |
| `vael:age` | Post-quantum ML-KEM-768 + X25519 (default) and X25519 binary age v1 encryption & decryption | `vjs` | [vael:age](https://vaeljs.com/modules/vael-age/) |
| `vael:config` and per-provider subpaths (`vael:config/json`, `jsonc`, `toml`, `yaml`, `dotenv`, `env`, `map`, `keepass`) | Layered immutable configuration snapshots (`buildConfig`/`buildConfigSync`, `ConfigBuilder`/`createBuilder`) over map/env/dotenv/JSON/JSONC/TOML/YAML/KeePass and custom providers, with per-node secret redaction, exact `bigint` reads, `explain()` provenance, and runtime-isolated env/virtual-fs file access (reload/watch is a post-alpha.19 follow-up) | Both | [all modules](https://vaeljs.com/modules/overview/) |
| `vael:os/env`, `vael:dotenv` | Process/store env store, `PATH` helpers, Bash/Win32 expansion, reversible `EnvDiff`, and zero-I/O `.env` parser/editor (`wasm32`: in-memory store, no `$(cmd)`). **Migration:** `vael:env` was moved to `vael:os/env` with no legacy alias (`vael:env` is reserved for a future multi-tool namespace). | Both | [all modules](https://vaeljs.com/modules/overview/) |
| `vael:html` | Synchronous HTML5 parser, CSS selector queries, and DOM manipulation | Both | [all modules](https://vaeljs.com/modules/overview/) |
| `vael:os`, `vael:os/*`, `vael:path` | Pure constants (`vael:os`), dirs (`vael:os/dirs`), host OS probes (`release`, `user`, `signals`, `sysinfo`, `proc`, `service`, `keyring`), and lexical POSIX/Win32 paths | Both | [vael:os](https://vaeljs.com/modules/vael-os/), [vael:path](https://vaeljs.com/modules/vael-path/) |
| `vael:{win32,unix,linux,darwin,freebsd}/*` | Platform modules (20 total): pure-Rust `vael:win32/pe` & `vael:darwin/plist` (Wasm-compatible codecs) plus 18 native-only host OS bindings | Both | [all modules](https://vaeljs.com/modules/overview/) |
| `vael:chars`, `vael:strings`, `vael:slices` | Unicode char classes, Unicode 16.0 case-folding, live array/char slices | Both | [vael:chars](https://vaeljs.com/modules/vael-chars/), [vael:strings](https://vaeljs.com/modules/vael-strings/), [vael:slices](https://vaeljs.com/modules/vael-slices/) |
| `vael:test`, `vael:assert` | Registration test runner and structural/Promise assertions | Both | [vael:test](https://vaeljs.com/modules/vael-test/), [vael:assert](https://vaeljs.com/modules/vael-assert/) |
| `vael:error`, `vael:results` | Tagged errors, cause chains, `Panic`, anti-Thenable `Result` (`Ok`/`Fail`), `gen`/`step`, `tryCatch` | Both | [all modules](https://vaeljs.com/modules/overview/) |
| `vael:concurrency` | Structured scopes (`Scope`/`scoped`), `CancellationSource`, `all`/`map`/`race`, `Semaphore`/`Mutex`/`Queue`, `sleep`/`timeout` | Both | [all modules](https://vaeljs.com/modules/overview/) |
| `vael:resilience`, `vael:resilience/http` | `Pipeline`, `Policy`, `CircuitBreaker`, `Bulkhead`, `RateLimiter`, `retry`, `ManualClock`, HTTP retry helpers | Both | [all modules](https://vaeljs.com/modules/overview/) |
| `vael:log`, `vael:trace`, `vael:metrics` | Structured logging with secret redaction and provider locking, W3C `traceparent`/`tracestate` spans with async context propagation, and cardinality-guarded Prometheus metrics (`vael-log`, `vael-trace`, `vael-metrics`) | Both | [all modules](https://vaeljs.com/modules/overview/) |
| `vael:otel` | Opt-in native OTLP/HTTP exporter (`http/protobuf` | `http/json`, gzip/none) for logs, traces and metrics over `vael:log`/`vael:trace`/`vael:metrics`, with SSRF/loopback policy, bounded queues, retries and explicit shutdown (`vael-otel`; never default) | Both native (non-`wasm32`) | [all modules](https://vaeljs.com/modules/overview/) |
| `vael:cron`, `vael:console`, `vael:stdio`, `vael:uuid` | UTC cron (`vjs`), formatted console, synchronous byte streams, UUID v4/v7 | Both native engines except cron | [vael:cron](https://vaeljs.com/modules/vael-cron/), [vael:console](https://vaeljs.com/modules/vael-console/), [vael:stdio](https://vaeljs.com/modules/vael-stdio/), [vael:uuid](https://vaeljs.com/modules/vael-uuid/) |
| `vael:exec`, `vael:exec/script`, `vael:exec/<runner>` | Argv-only process execution with quote-aware single-string splitting (`exec("git config --list")`, `splitArgs`), portable `.vrun` scripts, and 13 script-runtime subpaths (`sh`, `bash`, `pwsh`, `powershell`, `cmd`, `python`, `uv`, `node`, `deno`, `bun`, `go`, `dotnet`, `ruby`; native only for script/runners) | Both (native for script/runners) | [all modules](https://vaeljs.com/modules/overview/) |

**Migration:** `vael:env` was moved to `vael:os/env`. There is no legacy alias — `vael:env` is reserved for a future multi-tool namespace. Import `vael:os/env`.

**Opt-in OTLP/HTTP export (`vael-otel`).** `vael:otel` is compiled only when `vael-otel` is explicitly enabled (for example `cargo build --locked -p vaeljs -p vaeljs-lite --features vael-otel`) and is never in default features. It exports logs, traces, and metrics to public HTTPS collectors (`http/protobuf` or `http/json`, `gzip` or `none`); plaintext HTTP and loopback require explicit `allowLoopback`/`allowInsecureLoopback` options, custom headers are rejected on cleartext or multi-origin endpoints, and environment configuration is read once per exporter through an allowlist. Delivery is bounded best effort (4 MiB requests, 2,048 queued items/8 MiB, 3 attempts on retryable status) with no durable storage, implicit process-exit flush, or global installation; call `flush()`/`shutdown()` (or `await exporter[Symbol.asyncDispose]()`) explicitly. Declarations include `vael:otel` in both profiles, so type availability can precede runtime availability when the feature is off.
| `node:*` | `assert` (`strict`), `async_hooks`, `buffer`, `child_process`, `console`, `constants`, `crypto`, `dgram`, `diagnostics_channel`, `dns` (`promises`), `events`, `ffi`, `fs`, `fs/promises`, `http`, `http2` (wire transport on both engines, native only), `https`, `module`, `net`, `os`, `path` (`posix`, `win32`), `perf_hooks`, `process`, `punycode`, `querystring`, `quic` (transport Phase 1, native only), `readline` (`promises`), `repl` (native only), `sea` (native & `wasm32`), `sqlite` (both engines, native only), `stream` (`promises`, `web`, `consumers`), `string_decoder`, `sys`, `test` (`reporters`), `timers` (`promises`), `tls`, `tty`, `url`, `util` (`types`), `v8`, `vm`, `worker_threads`, `zlib` | Both (`http2` transport, `quic`, `sqlite`, `ffi` & `repl` native only) | [all modules](https://vaeljs.com/modules/overview/) |

### Workers (`node:worker_threads`)

```js
import { URL } from "node:url";
import { Worker, isMainThread, parentPort, workerData } from "node:worker_threads";

if (isMainThread) {
  const worker = new Worker(new URL(import.meta.url), { workerData: { n: 21 } });
  worker.on("message", (value) => console.log(value));
} else {
  parentPort.postMessage(workerData.n * 2);
  parentPort.close();
}
```

Workers provide isolate-level JS execution threads (not an OS/filesystem sandbox), isolate `process.env` and `vael:os/env` snapshots (`SHARE_ENV` and `SharedArrayBuffer` are unsupported), enforce minimum heap floors of 8 MiB on `vjs` / 64 KiB on `vjs-lite`, and allow cross-thread `MessagePort` transfer on `vjs-lite` only; see [`vaeljs-dts/types/node/worker_threads.d.ts`](vaeljs-dts/types/node/worker_threads.d.ts) for full contracts and limits.

## Crates

| Crate | Role |
| --- | --- |
| [`vaeljs`](vaeljs/README.md) | Command-line ECMAScript and erasable TypeScript runtime (`vjs`) built on `vaeljs-core`. |
| [`vaeljs-core`](vaeljs-core/README.md) | Embeddable ECMAScript module runtime built on Deno's V8 bindings, with erasable TypeScript. |
| [`vaeljs-lite`](vaeljs-lite/README.md) | Command-line ECMAScript runtime (`vjs-lite`) for VaelJS Lite, built on QuickJS. |
| [`vaeljs-lite-core`](vaeljs-lite-core/README.md) | Small embeddable QuickJS runtime for VaelJS Lite, sharing module policy with `vaeljs`. |
| [`vaeljs-std`](vaeljs-std/README.md) | Engine-neutral synchronous standard library cores for `vael:*` modules shared by V8 and QuickJS. |
| [`vaeljs-builtins`](vaeljs-builtins/README.md) | Engine-independent Vael built-in module implementations shared by the V8 and QuickJS runtimes. |
| [`vaeljs-node-core`](vaeljs-node-core/README.md) | Engine-neutral shared Rust backend for `node:*` built-in modules. |
| [`vaeljs-dts`](vaeljs-dts/README.md) | Engine-neutral TypeScript declaration (`.d.ts`) bundles for `vaeljs` and `vaeljs-lite` profiles. |
| [`vaeljs-dbapi`](vaeljs-dbapi/README.md) | Driver-neutral SQL API with strict JSON/DSN configuration, portable parameters, and SQL migrations. |
| [`vaeljs-messaging-core`](vaeljs-messaging-core/README.md) | Engine-neutral pure-Rust async messaging core (Redis RESP2/RESP3, NATS + JetStream, AMQP 0-9-1). |
| [`vaeljs-lsp`](vaeljs-lsp/README.md) | Engine-neutral Language Server Protocol (LSP) server for VaelJS JavaScript and TypeScript modules. |
| [`vaeljs-manifest`](vaeljs-manifest/README.md) | JSONC parsing, bounded upward discovery, workspaces, and validated manifest types for `vael.jsonc`. |
| [`vaeljs-module-policy`](vaeljs-module-policy/README.md) | Engine-independent module format, path policy, and erasable TypeScript stripping shared by runtimes. |
| [`vaeljs-remote`](vaeljs-remote/README.md) | Engine-independent HTTPS transport, global cache, GitHub normalization, and JSR resolver. |
| [`vaeljs-npm`](vaeljs-npm/README.md) | Engine-independent `npm:` specifier, SemVer, `package.json`, `exports`, CAS tarball, and `vael.lock` resolver. |
| [`vaeljs-sqlite`](vaeljs-sqlite/README.md) | Engine-neutral synchronous SQLite backend (`rusqlite`) shared by `vaeljs-core` and `vaeljs-lite-core` for `node:sqlite`. |
| [`vaeljs-ffi`](vaeljs-ffi/README.md) | Engine-neutral native C ABI backend (`libloading` + `libffi`) shared by `vaeljs-core` and `vaeljs-lite-core` for `node:ffi`. |
| [`vaeljs-napi`](vaeljs-napi/README.md) | Opt-in (`native-addons`) V8 Node-API bridge for trusted local `.node` addons; absent from default and Lite graphs. |

## Embedding in Rust (`vaeljs-core` & `vaeljs-lite-core`)

Both [`vaeljs-core`](vaeljs-core/README.md) (V8) and [`vaeljs-lite-core`](vaeljs-lite-core/README.md) (QuickJS) implement the shared engine-neutral **Embedder Host Plugin API** (`HostModule`, `HostValue`, `HostError`, `JsFunctionHandle`, multi-turn `load_file`/`load_source`/`call_function`/`call_export`/`release_function`, `with_stdout`/`with_stderr`/`with_memory_limit`). See [`EMBEDDING.md`](EMBEDDING.md) for the full guide, opt-in `vaeljs-lite-core` `tokio-reactor`/`vael-db*` hooks, and the [Wasm (`wasm32`) Compatibility Matrix](EMBEDDING.md#5-explicit-wasm-wasm32-unknown-unknown-compatibility-matrix).

```rust
use vaeljs_lite_core::Runtime;

fn main() -> Result<(), vaeljs_lite_core::Error> {
    let mut runtime = Runtime::new()?;
    runtime.run_file("examples/hello.js")
}
```

Default `vaeljs-lite-core` features include zero-Tokio `HostReactor` + `timers`, `intl-segmenter` (`Intl.Segmenter`), `remote` (`ureq` + `rustls`), `npm`, `node-compat`, `typescript`, and 85 `vael:*` modules (139 total with 54 `node:*` modules on native Lite); opt out with `--no-default-features` or opt in to `tokio-reactor` / `vael-db`..`vael-db-all`. `vaeljs-playground-wasm` exposes `32` `vael:*` modules on `wasm32-unknown-unknown`. Unshipped standalone embedding examples live in [`examples/embed-v8/`](examples/embed-v8/README.md) (`vaeljs-core`) and `examples/embed-lite-tokio/` (`vaeljs-lite-core` + `tokio-reactor`/`vael-db-all`). See also the [VaelJS Lite Embedding Guide](https://vaeljs.com/guides/embedding-vaeljs-lite/).

## Building & Testing from Source

Requires Rust `1.100.0` (matching `Cargo.toml` and `eng/size/toolchain`):

```sh
# Build and test the default V8 workspace (vjs + shared crates)
cargo test --locked

# Build and test the opt-in QuickJS runtime (vjs-lite + vaeljs-lite-core)
cargo test --locked -p vaeljs-lite-core -p vaeljs-lite

# Run the shared JS/TS test suite on both runtimes
cargo run --locked -p vaeljs --bin vjs -- test tests/js/shared/*.test.*
cargo run --locked -p vaeljs-lite --bin vjs-lite -- test tests/js/shared/*.test.*

# Run lints and format checks
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
```

Prebuilt release archives for eight ABI-qualified targets (Linux glibc/musl, macOS, and Windows × `amd64`, `arm64`; see the matrix in [`RELEASE.md`](RELEASE.md) §5) with `SHA256SUMS.txt` and bundled `types/` are published on [GitHub Releases](https://github.com/vaelworks/vaeljs/releases).

### Pre-push native checks on internal runners

With current Node.js or Bun, the Atlas runner inventory, a loaded SSH agent, and
verified host keys already in `known_hosts`:

```sh
node eng/lan-verify.mjs --slot both --dry-run
node eng/lan-verify.mjs --slot both
node eng/lan-verify.mjs --os windows --suite fs
```

The runner sends committed `HEAD` only. It refuses local edits by default and
never replaces a dirty remote checkout. With `--slot both`, omit `--suite`:
slot 0 runs std and Lite, and slot 1 runs V8. Each runner keeps its own
`target/` between invocations. Use a fresh `--checkout-dir` name for the first
run if the default is already occupied by a checkout this tool did not create.
`--allow-dirty` still tests the committed revision, not local edits. `--cmd`
runs trusted Bash or PowerShell on each selected runner; do not pass credentials
in the command. PowerShell `--cmd` scripts that intentionally handle an
expected nonzero native exit code should explicitly end with `exit 0`.

Atlas is discovered beside the worktree or the main checkout unless
`--atlas-dir` or `NEOTALES_WORK_DIR` is set. SSH uses a private temporary config
instead of loading the user's SSH config; host-key verification still uses
OpenSSH's default known-hosts files. The runner tries the LAN route first and
uses OpenSSH `sftp` to upload the bundle and runner script on Windows.

## Documentation

The VaelJS documentation site lives at [**vaeljs.com**](https://vaeljs.com) and is maintained in [`vaelworks/vaeljs-site`](https://github.com/vaelworks/vaeljs-site) (see [`docs/README.md`](docs/README.md); [`vaeljs-dts/types/`](vaeljs-dts/types/) remains the API and `@since` source of truth in this repository):

- **Getting Started:** [Installation](https://vaeljs.com/getting-started/installation/) · [Quickstart](https://vaeljs.com/getting-started/quickstart/) · [vjs vs vjs-lite](https://vaeljs.com/getting-started/vjs-vs-vjs-lite/)
- **CLI & Config:** [Commands & Flags](https://vaeljs.com/cli/commands/) · [vael.jsonc & Workspaces](https://vaeljs.com/cli/vael-jsonc/) · [npm & Remote Loading](https://vaeljs.com/cli/npm-and-remote/)
- **Guides & Modules:** [Automation](https://vaeljs.com/guides/automation/) · [Go-Style WebApps](https://vaeljs.com/guides/webapps/) · [Embedding vaeljs-lite](https://vaeljs.com/guides/embedding-vaeljs-lite/) · [Modules Overview](https://vaeljs.com/modules/overview/)
- **Architecture, Roadmap & Blog:** [Database API](https://vaeljs.com/architecture/db-api/) · [`vael.jsonc` Spec](https://vaeljs.com/architecture/vael-jsonc-spec/) · [ESM/npm Design](https://vaeljs.com/architecture/esm-and-npm/) · [Roadmap](https://vaeljs.com/roadmap/) · [Blog](https://vaeljs.com/blog/)

## Licence 📜

[MIT](LICENSE.md). See [LICENSE.md](LICENSE.md). Third-party notices, including Mozilla Public License 2.0 source-availability notices, ship in [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md), [`vaeljs-core/THIRD_PARTY_NOTICES.md`](vaeljs-core/THIRD_PARTY_NOTICES.md), [`vaeljs-lite-core/THIRD_PARTY_NOTICES.md`](vaeljs-lite-core/THIRD_PARTY_NOTICES.md), and [`vaeljs-dbapi/THIRD_PARTY_NOTICES.md`](vaeljs-dbapi/THIRD_PARTY_NOTICES.md).

`vael:fs` provides async-first I/O and `*Sync` counterparts, including `rm`/`rmSync`, `readdir`/`readdirSync`, `FsFile`, `walk`, `expandGlob`, `writeFileAtomic`/`writeFileAtomicSync`, and the `isNotFoundError`, `isAlreadyExistsError`, and `isPermissionDeniedError` predicates. The wasm32 virtual filesystem exposes the same API, with unsupported native capabilities reported as errors.
