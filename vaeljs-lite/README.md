# vaeljs-lite

Command-line ECMAScript and erasable TypeScript runtime for VaelJS Lite, built on QuickJS.

By [NeoTales](https://github.com/neotales) and [x0craft](https://github.com/x0craft).

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/neotales/vaeljs)

<!-- badges: crates.io, docs.rs, CI. Add once the crate name and first version exist. -->

## Install 📦

```sh
cargo install vaeljs-lite --locked
```

Prebuilt release archives (`vjs-lite`) for 6 targets (`linux`, `macos`, `windows` × `amd64`, `arm64`) with `SHA256SUMS.txt` and bundled `types/` are published on [GitHub Releases](https://github.com/neotales/vaeljs/releases).

Because `vaeljs-lite` is excluded from the workspace's default V8 members, build or run it from source explicitly with `-p vaeljs-lite`:

```sh
cargo run --locked -p vaeljs-lite --bin vjs-lite -- hello.ts
```

## What you can do 🔧

**Run ECMAScript and erasable TypeScript modules synchronously on QuickJS.** `.js`, `.mjs`, `.ts`, `.mts`, and extensionless files run without a build step, preserving line and column numbers in stack traces.

```sh
vjs-lite hello.ts
vjs-lite --allow-remote https://example.test/mod.ts
vjs-lite --allow-remote jsr:@scope/pkg@^1.0.0
```

**Run synchronous SSH commands and SFTP transfers (`vael:ssh` `*Sync`).** `vjs-lite` provides the sync-only `connectSync`, `execSync`, `closeSync`, `[Symbol.dispose]()`, and `conn.sftp.*Sync` surface with mandatory `hostKey` or `knownHosts` verification:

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

**Render Go templates and manage local files (`vael:template` & `vael:fs`).** Compose `text/template` + Sprig helpers with bounded synchronous filesystem operations:

```ts
import { mkdir, readTextFile, remove, writeTextFile } from "vael:fs";
import { createTemplateSet, render } from "vael:template";

console.log(render("Hello, {{ upper .name }}!", { name: "vjs-lite" }));

const set = createTemplateSet({ htmlEscape: true })
  .add("layout", "<html><body>{{ block \"content\" . }}{{ end }}</body></html>")
  .add("page", "{{ template \"layout\" . }}{{ define \"content\" }}<p>{{ .msg }}</p>{{ end }}");

mkdir("/tmp/vael-lite-demo", { recursive: true });
writeTextFile("/tmp/vael-lite-demo/index.html", set.render("page", { msg: "<safe>" }));
console.log(readTextFile("/tmp/vael-lite-demo/index.html"));
remove("/tmp/vael-lite-demo", { recursive: true });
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

## Scope

`vaeljs-lite` (`vjs-lite`) is the secondary command-line wrapper around [`vaeljs-lite-core`](https://github.com/neotales/vaeljs/blob/dev/vaeljs-lite-core/README.md), providing a QuickJS-NG CLI with zero `tokio`, zero `hyper`, and zero V8 (plus zero-Tokio native timers for `vael:concurrency` and `vael:resilience`).

* **Manifest discovery (`vael.jsonc`):** Local modules discover `vael.jsonc` upward for `imports` and `workspaces` (including enclosing workspace roots when running inside a member directory) unless `--config <path>` or `--no-config` is passed.
* **Remote loading (`--allow-remote` / `VAELJS_ALLOW_REMOTE`):** Offline by default. `--allow-remote` (or `VAELJS_ALLOW_REMOTE=1`/`true`) enables `https:`, `gh:`/`github:`, and `jsr:` entrypoints and imports plus online `npm:` registry fetches. `--no-allow-remote` overrides `VAELJS_ALLOW_REMOTE`. Plaintext `http://` and credentialed URLs are rejected.
* **npm & `package.json`:** Resolves `npm:` specifiers, nearest `package.json` (`dependencies`, `exports`, `#imports`, peer deps), `vael.lock`, and `.npmrc` scoped registries with HTTPS-only Bearer auth via the verified CAS cache with zero `node_modules` and zero lifecycle scripts. Control with `--no-npm`, `--frozen-lockfile`, and `--offline`.
* **Built-in modules:** Exposes 32 `vael:*` specifiers (`vael:ansi`, `vael:archive` sync, `vael:assert`, `vael:chars`, `vael:concurrency`, `vael:console`, `vael:crypto` sync, `vael:error`, `vael:exec` sync, `vael:fetch` sync, `vael:fmt` + 5 subpaths, `vael:fs`, `vael:fs/acl`, `vael:os`, `vael:os/dirs`, `vael:path`, `vael:resilience`, `vael:resilience/http`, `vael:results`, `vael:slices`, `vael:ssh` `*Sync`, `vael:strings`, `vael:template`, `vael:test`, `vael:uuid`, `vael:uuid/v4`, `vael:uuid/v7`) and 27 synchronous/pure-JS `node:*` compatibility modules (`--no-node-compat` to disable) for 59 total.
* **Exit codes:** `0` on success, `1` on module/test/unsettled/unhandled failure (or when a test file registers no tests), and `2` on startup, flag, manifest, or glob errors.

## Features

`vaeljs-lite` selects its core modules (`manifest`, `timers`, `vael-assert`, `vael-chars`, `vael-concurrency`, `vael-console`, `vael-crypto`, `vael-error`, `vael-fs`, `vael-os`, `vael-path`, `vael-resilience`, `vael-results`, `vael-slices`, `vael-ssh`, `vael-strings`, `vael-test`, `vael-uuid`, `typescript`) explicitly from `vaeljs-lite-core` and exposes the following opt-outable features:

| Feature | Default | What it enables |
| --- | --- | --- |
| `vael-ansi` | Yes | `vael:ansi` terminal styling and color detection. |
| `vael-archive` | Yes | `vael:archive` 8 synchronous `tar`, `tar.gz`, `tar.zst`, and `zip` helpers. |
| `vael-exec` | Yes | `vael:exec` synchronous argv-only process execution, `whichSync`, and file locks. |
| `vael-fetch` | Yes | `vael:fetch` synchronous SSRF-guarded HTTP fetch and download. |
| `vael-fmt` | Yes | `vael:fmt` and its 5 subpaths (`bytes`, `duration`, `inspect`, `printf`, `strip-ansi-code`). |
| `vael-template` | Yes | `vael:template` Go `text/template` and Sprig helpers. |
| `node-compat` | Yes | 27 synchronous/pure-JS `node:*` compatibility modules. |
| `remote` | Yes | `https:`, `gh:`/`github:`, and `jsr:` remote module loading (`--allow-remote`). |
| `npm` | Yes | `npm:`, `package.json`, and `vael.lock` CAS resolution (implies `remote`). |

## Limitations

* **Zero Tokio, zero V8, zero Hyper:** No TCP/HTTP server or external async event loop. Zero-Tokio native `timers` (bounded min-heap + `std::thread::sleep`) power `vael:concurrency` (`sleep`, `timeout`, `CancellationSignal.timeout`) and `vael:resilience` delayed policies, while `vael:test` `test(..., { timeout })` remains V8-only (`VAEL_TEST_NO_TIMER`).
* **Sync-only `vael:ssh` (`*Sync`):** Only `connectSync`, `execSync`, `closeSync`, `[Symbol.dispose]()`, and `conn.sftp.*Sync` are exported; async `connect`/`exec`/`sftp.*` APIs are V8-only.
* **V8-only async/server modules are absent:** `vael:age`, `vael:amqp`, `vael:cron`, `vael:db`, `vael:http`, `vael:nats`, `vael:redis`, `vael:stdio`, `*Async` crypto/archive helpers, and async `node:*` modules (`node:async_hooks`, `node:dns`, `node:fs/promises`, `node:http`, `node:https`, `node:net`, `node:readline`, `node:timers`, `node:tls`, async `node:zlib`/`node:crypto`) are not importable.
* **No non-erasable TypeScript, JSX, or type checking:** `enum`, `namespace`, parameter properties, `.tsx`, `.jsx`, `.cts`, and `.d.ts` files are rejected.
* **No permissions or sandbox:** Scripts run with the user's host filesystem and network authority.

## Verification

```sh
cargo build --offline --locked -p vaeljs-lite
cargo test --offline --locked -p vaeljs-lite --all-targets
cargo clippy --locked -p vaeljs-lite --all-targets -- -D warnings
cargo doc -p vaeljs-lite --no-deps
```

## Licence 📜
MIT. See [LICENSE.md](LICENSE.md) and [`vaeljs-lite-core` third-party notices](https://github.com/neotales/vaeljs/blob/dev/vaeljs-lite-core/THIRD_PARTY_NOTICES.md).
