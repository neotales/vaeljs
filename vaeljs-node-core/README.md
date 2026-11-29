# vaeljs-node-core

Engine-neutral shared Rust and JS backend for `node:*` compatibility modules, shared by `vaeljs-core` (V8) and `vaeljs-lite-core` (QuickJS).

This crate carries `#![forbid(unsafe_code)]`, zero JS engine dependencies (`v8`, `deno_core`, `rquickjs`), and zero `tokio` dependencies.

```sh
cargo test --locked -p vaeljs-node-core
cargo clippy --locked -p vaeljs-node-core --all-targets -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --locked -p vaeljs-node-core --no-deps
```

## Subsystems

* **`buffer`**: Bounded encoding/decoding (`utf8`, `hex`, `base64`, `base64url`, `latin1`, `ascii`, `utf16le`) plus `is_utf8` / `is_ascii`.
* **`canonical`**: Authoritative specifier lists (`39` `node:*` modules in V8, `27` synchronous/pure-JS modules in Lite) and bare-name guard.
* **`child_process`**: Shell-free `spawn_sync` with bounded pipe draining and timeout reaping.
* **`crypto` / `fs`**: Re-exports `vaeljs_crypto_core` and `vaeljs_fs_core` primitives.
* **`os` / `path` / `process` / `url` / `zlib`**: Bounded host metadata, POSIX/Win32 lexical paths (`matchesGlob`, `toNamespacedPath`), `execPath`/env/stdio, hardened `file:` URL handling, and synchronous compression + `crc32`.
* **`NODE_COMPAT_FACTORY_SOURCE`**: Shared strict-ESM module factory embedded by both runtimes with zero `globalThis` leakage.
