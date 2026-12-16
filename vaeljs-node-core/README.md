# vaeljs-node-core

Engine-neutral shared Rust backend for `node:*` built-in modules.

By [NeoTales](https://github.com/neotales) and [x0craft](https://github.com/x0craft).

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/vaelworks/vaeljs)

<!-- badges: crates.io, docs.rs, CI. Add once the crate name and first version exist. -->

## Install 📦

```sh
cargo add vaeljs-node-core
```

## What you can do 🔧

**Classify canonical `node:*` specifiers, manipulate POSIX/Win32 paths, and encode bounded buffers.**

```rust
use vaeljs_node_core::buffer::{Encoding, decode, encode};
use vaeljs_node_core::canonical::{
    SUPPORTED_LITE_NODE_MODULES, SUPPORTED_NODE_MODULES, is_known_bare_node_module,
};
use vaeljs_node_core::path::{Style, join};

assert_eq!(
    join(Style::Posix, &["/opt", "vaeljs", "bin"]).unwrap(),
    "/opt/vaeljs/bin"
);
let encoded = encode(b"vaeljs", Encoding::Base64Url);
assert_eq!(decode(&encoded, Encoding::Base64Url).unwrap(), b"vaeljs");
assert!(SUPPORTED_NODE_MODULES.contains(&"node:http"));
assert!(SUPPORTED_LITE_NODE_MODULES.contains(&"node:path"));
assert!(is_known_bare_node_module("fs"));
```

**Compress and verify payloads with bounded `zlib` and `crc32`.** Enforce input, output, and compression-ratio limits while failing closed on malformed streams.

```rust
use vaeljs_node_core::zlib::{crc32, gunzip, gzip};

fn main() -> Result<(), vaeljs_node_core::NodeCoreError> {
    let payload = b"hello node:zlib";
    let gz = gzip(payload, None)?;
    let restored = gunzip(&gz, Some(1024))?;
    assert_eq!(restored, payload);
    assert_eq!(crc32(payload, None), 0x648d_54fa);
    Ok(())
}
```

## Scope

`vaeljs-node-core` implements the safe (`#![forbid(unsafe_code)]`), synchronous, cross-platform Rust primitives and shared strict-ESM JS factory source (`NODE_COMPAT_FACTORY_SOURCE`) shared by `vaeljs-core` (V8) and `vaeljs-lite-core` (QuickJS). It has zero JavaScript engine dependencies (`v8`, `deno_core`, `rquickjs`) and zero `tokio` dependencies.

* **`buffer`**: Bounded encoding/decoding (`utf8`, `hex`, `base64`, `base64url`, `latin1`, `ascii`, `utf16le`) plus `is_utf8` / `is_ascii`.
* **`canonical`**: Authoritative specifier lists (`SUPPORTED_NODE_MODULES`, `SUPPORTED_LITE_NODE_MODULES`) and bare-name guard (`is_known_bare_node_module`) so bare names like `"fs"` are never silently aliased to `vael:*`.
* **`child_process`**: Shell-free `spawn_sync` with concurrent bounded pipe draining and timeout reaping, plus the shared streaming `spawn` factory (`stdio` `"pipe"`, `"ignore"`, and `"inherit"`). Omitting `options.env` forwards a snapshot of `process.env`, including runtime overrides and deletions; providing `env` replaces that snapshot completely.
* **`crypto` / `fs`**: Direct re-exports of `vaeljs_std::crypto` and `vaeljs_std::fs`.
* **`dgram`**: Shared UDPv4/UDPv6 socket options, multicast membership, and bounds. Native V8 uses Tokio and native Lite uses a dedicated `HostReactor` driver.
* **`crypto_asymmetric`**: Shared RustCrypto backend for `crypto.subtle` and
  `node:crypto`. Supports RSA signatures and OAEP, ECDSA and ECDH on P-256,
  P-384 and P-521, Ed25519 signatures, X25519 agreement, and AES key wrapping.
  The engine adapters pass bytes rather than engine-specific key handles. Both
  runtimes dispatch asynchronous generation and asymmetric operations through
  bounded worker queues.
* **`net`**: Strict IPv4/IPv6 parsing, CIDR/`BlockList` containment helpers, and bounded RFC 1035 DNS wire-format query/response codecs. Native TCP, TLS, HTTP, and HTTPS servers default to **512 concurrent connections** per server, configurable with `maxConnections` in `createServer`/`listen` options. Connections beyond the cap are accepted then immediately closed while the accept loop stays armed; descriptor exhaustion (`EMFILE`/`ENFILE`) is reported without permanently stopping the listener.

  ```js
  import http from "node:http";

  const server = http.createServer({ maxConnections: 1024 }, (req, res) => {
    res.end("ok");
  });
  ```
* **`os` / `path` / `process` / `tty` / `url` / `zlib`**: Bounded host metadata, POSIX/Win32 lexical paths (`matches_glob`, `to_namespaced_path`), `exec_path`, env snapshot, `getBuiltinModule`, stdio, monotonic clock, `isatty`, hardened `file:` URL and IDNA handling (while `node:url`'s `URL` and `URLSearchParams` re-export the shared native Web platform constructors from `vaeljs-builtins`), and gzip/deflate/unzip/Brotli plus incremental streams and `crc32`.
* **`worker_threads`**: Engine-neutral structured-clone wire codec IR (`WorkerValue` / `WorkerGraph`), bounded message queues, worker entry policy, and tree-wide `WorkerBudget` / `MAX_WORKER_DEPTH` slot guards.
* **`NODE_COMPAT_FACTORY_SOURCE`**: Shared strict-ESM module factory embedded by both runtimes with zero `globalThis` leakage. Streaming `spawn` stdio, `process.env` snapshot forwarding, `process.getBuiltinModule`, `constants`, `v8`, and shared `worker_threads` live in this factory; the host adapters live in `vaeljs-core` and `vaeljs-lite-core`.

## Limitations

* **Asymmetric key policy:** RSA generation accepts 2048–4096-bit moduli;
  import accepts 1024–4096 bits. Public exponents are 3 and 65537. Key input
  is limited to 16 KiB. PEM and DER import/export are unencrypted; certificates,
  multiprime RSA, and explicit EC parameters are unsupported. Restricted RSA-PSS
  keys require matching signature and MGF1 digests and an explicit or key-default
  salt length. JWK cannot represent RSA-PSS key restrictions; use PKCS#8 or SPKI.
* **RSA encryption:** Prefer OAEP for new protocols. PKCS#1 v1.5 private decryption
  uses the RustCrypto backend's implicit rejection, which can return synthetic
  plaintext. `Ok` does not authenticate the plaintext. See the
  [RustCrypto RSA timing advisory](https://github.com/RustCrypto/RSA/issues/626)
  before exposing RSA private operations to untrusted callers.
* **Node key interop:** `KeyObject.from()` rejects non-extractable WebCrypto
  keys. When a converted symmetric key is passed back to `toCryptoKey()`,
  it retains its algorithm binding (including HMAC hash and bit length) and
  cannot gain new usages. Node operations and export on extractable keys
  are not confined by WebCrypto usage policies. Incremental
  `createSign`/`createVerify` accept at most 64 MiB and 65,536 nonempty updates
  per instance.

* **Synchronous Rust primitives:** The event loops, native socket/TLS adapters, async filesystem and timer adapters, and streaming `spawn` adapters live in `vaeljs-core` and `vaeljs-lite-core`. The Node networking JavaScript facades are shared; the V8 `h2` transport and the zero-Tokio Lite `simoom-h2` transport are both available behind the default `node-http2` feature.
* **Bounded inputs and outputs:** Path lengths (`MAX_SINGLE_PATH_BYTES`, `MAX_AGGREGATE_PATH_BYTES`), buffer encode/decode sizes, and zlib output/expansion ratios enforce hard ceilings and return `NodeCoreError`.

## Built-in compatibility notes

* `node:sys` resolves to the same module as `node:util`; `node:punycode` implements RFC 3492 without URL/IDNA normalization.
* `node:v8` uses native heap counters and wire serialization on V8. On QuickJS, used and allocated bytes come from the engine and the heap limit is the configured allocator limit (zero means unset). QuickJS has no V8 heap spaces. Its clone wire version 1 is not compatible with Node/V8 bytes and is capped at 32 MiB, 128 levels of nesting, and 262,144 object references.
* `node:vm` supports main-realm `Script`, `runInThisContext` and `compileFunction` on both native engines. QuickJS also supports separate realms on the same heap; V8 rejects cross-realm operations with `ERR_NOT_IMPLEMENTED` rather than entering a context that lacks the embedder slots required by `deno_core`. See [VM capabilities and limits](../docs/node-vm.md).
* `node:test` emits TAP when run as a script, or reports roots through `vael:test` under the CLI `test` subcommand. Suites register children synchronously, `.only` selects among siblings in the current batch, and concurrency applies to sibling subtests. Lite needs its `timers` feature for deadlines. Reporter transforms consume supplied test events; the runner does not collect coverage.
* `node:sea` is prefix-only (`require("sea")`/`import "sea"` never resolves to it). Normal processes report `isSea() === false`; embedders inject a bounded read-only bundle with `RuntimeOptions::with_sea_assets` (`SeaAssets` caps keys at 512 bytes, assets at 1024, 128 MiB per asset, and 256 MiB total). Every read returns a fresh `ArrayBuffer`/`Blob` copy. `node:sea` is the only `node:*` module intended for `wasm32`.
* `node:quic` (opt-in `node-quic` feature, native only) is a transport-only Phase 1 surface built on the shared sans-I/O `quinn-proto` engine in `src/quic.rs`: RFC 9000/9001/9221 bidi/uni streams, datagrams, ALPN, PEM `certs`/`keys`/`ca`, fail-closed verification, `reno`/`cubic`/`bbr`, bounded endpoints (16), sessions (32 per endpoint), up to 256 tracked streams per session with 8 remote bidi + 8 remote uni + 8 local bidi concurrent receive-capable streams per session, and a 16 MiB application write backlog per stream plus a 16 MiB datagram send buffer. Each endpoint enforces a **64 MiB aggregate receive budget** over configured transport flow-control receive windows, per-session datagram receive buffers, and queued datagram events: 432 KiB connection flow-control window + 64 KiB per-session datagram receive buffer (also capping per-session queued datagram events) + 24 × 54 KiB per-stream receive windows per session across up to 32 sessions, plus 8 MiB queued datagram events in the event queue (excluding third-party allocator overhead and Quinn internal chunk metadata). The engine contains zero Tokio, zero `quinn-udp`, and zero V8/QuickJS dependencies; engines supply UDP I/O and timers. It is absent on `wasm32`.

  ```rust,ignore
  // Requires the `node-quic` crate feature.
  use vaeljs_node_core::quic::{Engine, MAX_ENDPOINT_RECEIVE_BUFFER};

  let mut engine = Engine::new();
  let endpoint = engine.add_endpoint(None).expect("endpoint slot");
  assert!(
      engine.endpoint_receive_budget_used(endpoint) <= MAX_ENDPOINT_RECEIVE_BUFFER
  );
  ```
* `node:ffi` is prefix-only and native-only (`vjs` and `vjs-lite`; excluded on `wasm32` and without the `node-ffi` Cargo feature). The JS facade lives here; the unsafe `libloading`/`libffi` backend lives in `vaeljs-ffi`. Open libraries, callbacks, and byte transfers are bounded; `0n` pointers fail with `ERR_FFI_INVALID_POINTER`; sandbox/policy denial is `ERR_ACCESS_DENIED`; and `getCurrentEventLoop()` throws `ERR_NOT_IMPLEMENTED` because VaelJS has no libuv loop.
* `node:repl` is native-only and excluded on `wasm32` with `node:vm`. It shares the pure-JavaScript REPL implementation across V8 and QuickJS, using `vm.compileFunction` context extensions on V8 and a native `node:vm` realm on QuickJS for `useGlobal: false`.
* `node:sqlite` is available on native V8 and QuickJS through the standalone `node-sqlite` default feature (zero Tokio/hyper, excluded on `wasm32`). Connections are limited to 32 per isolate and 256 live statements per connection; `iterate()` materializes at most 100,000 rows and the result also has a byte budget. Extension loading, ATTACH, and unsafe PRAGMAs are denied even when a user `setAuthorizer` callback returns `SQLITE_OK`. Scalar functions, aggregates, `serialize`/`deserialize`, `backup`, and `stat`/`resetStats` are implemented; SQLite session APIs throw `ERR_NOT_IMPLEMENTED` because the session extension is not compiled.
* `node:dgram` is native-only and requires `node-compat`. Each runtime allows up to 64 open sockets, 65,507 bytes per datagram, and 256 queued sends or 8 MiB of queued send data (whichever is reached first). A bound socket keeps the event loop alive until closed or unrefed. UDP does not guarantee delivery or ordering.

## Verification

```sh
cargo test -p vaeljs-node-core --all-targets
cargo clippy -p vaeljs-node-core --all-targets -- -D warnings
cargo doc -p vaeljs-node-core --no-deps
```

## Licence 📜
MIT. See [LICENSE.md](LICENSE.md).
