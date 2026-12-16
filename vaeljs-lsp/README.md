# vaeljs-lsp

Engine-neutral Language Server Protocol (LSP) server for VaelJS JavaScript and TypeScript modules.

By [NeoTales](https://github.com/neotales) and [x0craft](https://github.com/x0craft).

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/vaelworks/vaeljs)

<!-- badges: crates.io, docs.rs, CI. Add once the crate name and first version exist. -->

## Install 📦

```sh
cargo add vaeljs-lsp
```

## What you can do 🔧

**Run the built-in LSP server over stdio or custom streams.** `run_stdio`, `run_stdio_with_options`, `run_with_io`, and `LspServer` drive a synchronous JSON-RPC 2.0 loop over `Content-Length`-framed messages.

```rust,no_run
use vaeljs_lsp::{LspOptions, run_stdio_with_options};

fn main() -> Result<(), vaeljs_lsp::TransportError> {
    let outcome = run_stdio_with_options(LspOptions::default())?;
    assert!(outcome.clean_exit);
    Ok(())
}
```

**Drive `LspServer` over in-memory buffers or custom transports.** `LspServer::new` accepts any [`TypeCheckerBackend`] (such as [`VaelBuiltinBackend`]) and runs synchronously over `BufRead` + `Write`.

```rust
use std::io::Cursor;
use vaeljs_lsp::{LspOptions, LspServer, VaelBuiltinBackend};

let mut server = LspServer::new(VaelBuiltinBackend::with_options(LspOptions::default()));
let input = Cursor::new(Vec::<u8>::new());
let mut output = Vec::new();
let outcome = server.run(input, &mut output)?;
assert!(outcome.clean_exit);
# Ok::<(), vaeljs_lsp::TransportError>(())
```

**Query the embedded `.d.ts` declaration index.** `DtsIndex` parses `vaeljs-dts` (`Profile::V8` or `Profile::Lite`) to power hover docs, completions, and diagnostics for canonical `vael:*` and `node:*` built-ins.

```rust
use vaeljs_lsp::dts_index::DtsIndex;

let index = DtsIndex::build_v8();
assert!(index.module("vael:http").is_some());
assert!(index.vael_specifiers().any(|spec| spec == "vael:ssh"));
```

## Scope

`vaeljs-lsp` provides the synchronous language server backing `vjs lsp` in [`vaeljs`](https://github.com/vaelworks/vaeljs/blob/dev/vaeljs/README.md). It is `#![forbid(unsafe_code)]`, engine-neutral, and has zero V8, QuickJS, or `tokio` dependencies:

* **`transport`:** Bounded JSON-RPC 2.0 `Content-Length` framing (`MAX_MESSAGE_BYTES` = 16 MiB, `MAX_HEADER_LINES` = 64).
* **`dts_index`:** Embedded `.d.ts` symbol/doc index built from `vaeljs-dts` (`Profile::V8` or `Profile::Lite`).
* **`backend`:** `TypeCheckerBackend` trait and `VaelBuiltinBackend` combining `deno_ast` erasable TypeScript diagnostics, `vaeljs-module-policy` extension checks, `vaeljs-manifest` `vael.jsonc` `imports`/workspace resolution, and `vaeljs-node-core` built-in metadata.
* **`server`:** Stateful `LspServer` enforcing document bounds (`MAX_OPEN_DOCUMENTS` = 256, `MAX_DOCUMENT_BYTES` = 2 MiB, `MAX_PUBLISH_DIAGNOSTICS_BYTES` = 4 MiB) and LSP lifecycle ordering.
* **`worker`:** Optional out-of-process parse worker (`LspOptions::parse_worker`, `run_parse_worker_stdio`) to isolate `deno_ast` parsing of untrusted source text in a bounded subprocess (`MAX_PARSE_WORKER_FRAME_BYTES` = 4 MiB).

## Limitations

* **Synchronous request loop:** `LspServer::run` processes one JSON-RPC message at a time on the calling thread.
* **No full TypeScript type checker:** Reports syntax and erasable-TypeScript errors (rejecting `enum`, `namespace`, parameter properties, and `.tsx`/`.jsx`/`.cts`), plus `vael:*`/`node:*`/manifest import validation — it does not invoke `tsc` or perform full structural type-checking.
* **No remote network fetching:** Remote `https:`, `gh:`, `jsr:`, and `npm:` specifiers are not fetched over the network during editor analysis.

## Verification

```sh
cargo test -p vaeljs-lsp --all-targets
cargo clippy -p vaeljs-lsp --all-targets -- -D warnings
cargo doc -p vaeljs-lsp --no-deps
```

## Licence 📜
MIT. See [LICENSE.md](LICENSE.md).
