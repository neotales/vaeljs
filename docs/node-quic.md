# `node:quic` — Transport-Only Phase 1

VaelJS runs the same sans-I/O QUIC engine on both engines:

- **V8 (`vjs`)** drives it from `tokio::net::UdpSocket` with one receive/timer
  task per endpoint.
- **Lite (`vjs-lite`)** drives it from `HostReactor` plus one tracked blocking
  `std::net::UdpSocket` receiver thread per endpoint (bounded read timeout) and
  a command/timer driver thread. Lite has **zero Tokio**.

The shared Rust engine lives in `vaeljs-node-core/src/quic.rs` behind the
`node-quic` feature and is excluded on `wasm32`. It is built on
`quinn-proto 0.11.19` (`rustls` 0.23 with the `ring` provider) and uses no
`quinn-udp`, no Tokio, and no JavaScript-engine dependency.

## Surface

```js
import {
  connect,
  listen,
  listEndpoints,
  QuicEndpoint,
  QuicSession,
  QuicStream,
  QuicError,
  constants,
} from "node:quic";
```

- `connect(address, options?)` → `Promise<QuicSession>`
- `listen(onsession, options?)` → `Promise<QuicEndpoint>`
- `listEndpoints()` → `QuicEndpoint[]`
- `QuicEndpoint`: `listen`, `connect`, `close`, `destroy`, `ref`, `unref`,
  `refreshStats`, `[Symbol.asyncDispose]`
- `QuicSession`: `opened`, `protocol`, `hostname`, `openStream`,
  `createBidirectionalStream`, `createUnidirectionalStream`, `sendDatagram`,
  `refreshStats`, `close`, `destroy`, events `connect`/`stream`/`datagram`/
  `close`/`error`
- `QuicStream`: `write`, `end`, `read`, `[Symbol.asyncIterator]`,
  `reset`, `stopSending`, `close`, `destroy`, events `data`/`readable`/`end`/
  `drain`/`finish`/`close`/`error`
- `constants`: frozen `cc` (`RENO`/`CUBIC`/`BBR`), `DEFAULT_CIPHERS`,
  `DEFAULT_GROUPS`

Options: `address`, `alpn` (string or ordered list), `certs`, `keys`, `ca`
(PEM text or bytes), `servername`, `rejectUnauthorized` (default `true`),
`cc`, `maxIdleTimeout`, `maxStreamsBidi`, `maxStreamsUni`,
`handshakeTimeout`, and an `endpoint` to reuse an existing `QuicEndpoint`.

`node:quic` is **prefix-only**: `import "quic"`, `require("quic")`, and
`process.getBuiltinModule("quic")` do not resolve. `module.builtinModules`
contains `"node:quic"` and never the bare `"quic"`.

## Resource bounds

| Bound | Value |
| --- | --- |
| Endpoints per runtime | 16 |
| Sessions per endpoint | 32 |
| Tracked streams per session | 256 |
| Concurrent receive-capable streams per session | 8 remote bidi + 8 remote uni + 8 local bidi |
| Pending events per endpoint | 1024 |
| Aggregate receive budget per endpoint | 64 MiB (432 KiB connection flow-control window + 64 KiB per-session datagram receive buffer + 24 × 54 KiB per-stream receive windows per session, plus 8 MiB queued datagram events; excludes third-party allocator overhead and Quinn internal chunk metadata) |
| Stream send backlog | 16 MiB |
| Datagram send buffer | 16 MiB |
| Datagram receive buffer | 64 KiB per session (transport receive buffer and queued datagram events) |
| Handshake timeout | 10 s (configurable up to 300 s) |
| Idle timeout | 30 s (configurable up to 24 h) |

Closed streams and drained sessions are removed from their maps as soon as both
halves complete, so a long-lived session can carry more than 1,000 sequential
streams without leaking slots. Application stream writes and datagram sends
are never silently dropped: writes are bounded and reject with
`ERR_QUIC_BACKPRESSURE`, and datagram sends report `ERR_QUIC_BACKPRESSURE` /
`ERR_QUIC_DATAGRAM_TOO_LARGE` instead of evicting queued data. Inbound
datagrams are unreliable (RFC 9221) and may be dropped by the transport under
load when receive queues are full; stream data is retransmitted by QUIC.

## Security

- `rejectUnauthorized` defaults to **true**, so an untrusted certificate fails
  the handshake. `ca` supplies private trust anchors; omitting it uses the
  WebPKI roots.
- TLS is 1.3 only (QUIC requirement), using the pure-Rust `ring` provider.
- The `node:quic` specifier is rejected by every resolver when listed in
  `blocked_builtins` (the host binding itself is not removed). With the
  feature off, on `wasm32`, in virtual-FS runtimes, and on Lite runtimes with
  host workers disabled, `host.hasQuic` is `false` and the module does not
  resolve.
- `EACCES` is returned by the Lite host when host workers are disabled.

## Phase 2 / out of scope

HTTP/3, QPACK, `sendHeaders`, `sendInformationalHeaders`, `sendTrailers`,
`qlog`, certificate compression, and 0-RTT (`enableEarlyData`) are not
implemented. The methods and options exist only to throw
`ERR_NOT_IMPLEMENTED` with a clear message.
