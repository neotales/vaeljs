/**
 * Node-compatible HTTP/2 client and server APIs (`node:http2`).
 *
 * Available in `vjs` (V8 + `h2 0.4.21` over Tokio) and in `vjs-lite` (native
 * QuickJS + the zero-Tokio `simoom-h2 0.2.0` wire transport). Not available on
 * `wasm32`. Requires the `node-http2` Cargo feature, which implies
 * `node-compat` and is enabled by default; a
 * `--no-default-features --features node-compat` build keeps the exports but
 * omits the transport, so select `node-http2` explicitly to include it.
 * Servers accept prior-knowledge h2c or TLS. TLS servers can opt into
 * HTTP/1.1 fallback with `allowHTTP1`; the HTTP/2 client always requires `h2`
 * ALPN.
 *
 * Engine differences are explicit rather than hidden:
 * - Server push is unavailable; `simoom-h2` fixes `SETTINGS_ENABLE_PUSH` to 0.
 * - RFC 8441 extended CONNECT (`:protocol` with `:method: CONNECT`) is
 *   supported on both engines when the peer advertises
 *   `SETTINGS_ENABLE_CONNECT_PROTOCOL`; on Lite a request made without that
 *   advertisement rejects with `ERR_HTTP2_CONNECT_PROTOCOL_DISABLED`.
 *   Passing `enableConnectProtocol: true` in `connect()` settings is
 *   rejected with `ERR_NOT_IMPLEMENTED` on both engines (servers advertise
 *   it via `createServer` settings instead).
 * - `h2 0.4.21` only exposes opaque PINGs, so the V8 client rejects non-zero
 *   custom PING payloads with `ERR_NOT_IMPLEMENTED`; the Lite transport
 *   round-trips any 8-byte payload.
 * - The V8 client cannot send GOAWAY or GOAWAY debug data with `h2 0.4.21`;
 *   the Lite client supports both. Neither backend accepts a custom
 *   last-stream ID.
 * - Post-handshake SETTINGS updates are limited: V8 servers may change
 *   `initialWindowSize`; `simoom-h2 0.2.0` applies settings at handshake time
 *   only, so a running Lite session rejects updates with
 *   `ERR_NOT_IMPLEMENTED`.
 * - `performServerHandshake()` on an existing socket remains
 *   `ERR_NOT_IMPLEMENTED`.
 * - `sensitiveHeaders` is fully honored by the V8 transport. `simoom-hpack
 *   0.2.0` (Lite) only exposes never-indexed encoding for `authorization`,
 *   `proxy-authorization`, `cookie`, and `set-cookie`; other names marked
 *   sensitive are sent as ordinary literals and may enter the peer-visible
 *   compression context.
 *
 * @example
 * ```ts
 * import { connect } from "node:http2";
 *
 * const session = connect("https://example.test");
 * session.on("error", (error) => console.error(error));
 * session.on("goaway", (code) => {
 *   console.error("HTTP/2 GOAWAY", code);
 *   session.destroy();
 * });
 *
 * const stream = session.request(
 *   { ":method": "GET", ":path": "/" },
 *   { endStream: true },
 * );
 * stream.on("response", (headers) => console.log(headers[":status"]));
 * stream.on("data", (chunk) => console.log(chunk.byteLength));
 * stream.on("end", () => session.close());
 * stream.on("error", (error) => {
 *   console.error(error);
 *   session.destroy();
 * });
 * ```
 *
 * @since 0.0.0-alpha.14
 */
declare module "node:http2" {
  import { EventEmitter } from "node:events";

  /** Local alias so interfaces can extend the imported `node:stream` types. @since 0.0.0-alpha.14 */
  type StreamDuplex = import("node:stream").Duplex;
  /** Local alias so interfaces can extend the imported `node:stream` types. @since 0.0.0-alpha.14 */
  type StreamReadable = import("node:stream").Readable;
  /** Local alias so interfaces can extend the imported `node:stream` types. @since 0.0.0-alpha.14 */
  type StreamWritable = import("node:stream").Writable;
  type ServerAddress = import("node:net").AddressInfo;
  type Http1Request = import("node:http").IncomingMessage;
  type Http1Response = import("node:http").ServerResponse;

  /** HTTP/2 server settings are clamped to bounded decoder and flow-control limits. */
  export interface ServerOptions {
    settings?: Settings;
  }

  /** TLS credentials and ALPN options for the HTTP/2 listener. */
  export interface SecureServerOptions extends ServerOptions {
    key?: string | Uint8Array;
    cert?: string | Uint8Array | Array<string | Uint8Array>;
    ca?: string | Uint8Array | Array<string | Uint8Array>;
    /** Encrypted PEM keys are not supported; supplying a passphrase fails closed. */
    passphrase?: string;
    requestCert?: boolean;
    rejectUnauthorized?: boolean;
    minVersion?: "TLSv1.2" | "TLSv1.3";
    maxVersion?: "TLSv1.2" | "TLSv1.3";
    /** Ignored by the HTTP/2 listener: `allowHTTP1` determines the advertised protocols. */
    ALPNProtocols?: readonly string[];
    /**
     * Advertise `h2` followed by `http/1.1` and allow HTTP/1.1 when negotiated
     * or when the peer did not offer ALPN. By default only `h2` is advertised.
     */
    allowHTTP1?: boolean;
  }

  /**
   * Symbol used to mark outgoing request headers as sensitive. V8 encodes every
   * marked name as never-indexed. Lite (`simoom-hpack 0.2.0`) guarantees
   * never-indexed encoding only for `authorization`, `proxy-authorization`,
   * `cookie`, and `set-cookie`; other marked names may be indexed by the HPACK
   * encoder.
   *
   * @since 0.0.0-alpha.14
   */
  export const sensitiveHeaders: unique symbol;

  /**
   * Header values accepted by `session.request()`.
   *
   * @since 0.0.0-alpha.14
   */
  export type OutgoingHttpHeader = number | string | readonly string[];

  /**
   * Outgoing HTTP/2 request header dictionary, including pseudo-headers.
   * Assign ordinary header names to {@link sensitiveHeaders} to prevent dynamic
   * HPACK table indexing for their non-static values. Pseudo-headers are rejected.
   *
   * @since 0.0.0-alpha.14
   */
  export type OutgoingHttpHeaders =
    Record<string, OutgoingHttpHeader | undefined> & {
      [sensitiveHeaders]?: readonly string[];
    };

  /**
   * Parsed incoming HTTP/2 header map. `:status` is numeric.
   *
   * @since 0.0.0-alpha.14
   */
  export type IncomingHttpHeaders = Record<string, string | string[] | number | undefined>;

  /**
   * Settings accepted by `connect()`, `createServer()`, and the pack/unpack
   * helpers. Both backends apply them at connection/handshake time; post-
   * handshake updates are limited to the V8 server's `initialWindowSize`.
   * Local inbound limits are capped at 64 KiB for the HPACK table and header
   * list, 256 server-initiated streams, 65,535 bytes for initial stream flow
   * control, and 65,536 bytes per frame. `maxFrameSize` values above the
   * 65,536 cap are clamped to it on both engines; smaller valid values are
   * honored. Non-UTF-8 header values are rejected on both engines.
   *
   * @since 0.0.0-alpha.14
   */
  export interface Settings {
    /** HPACK dynamic table size. @since 0.0.0-alpha.14 */
    headerTableSize?: number;
    /** Whether server push is enabled. @since 0.0.0-alpha.14 */
    enablePush?: boolean;
    /** Stream-level flow-control allowance. @since 0.0.0-alpha.14 */
    initialWindowSize?: number;
    /** Maximum frame payload size. @since 0.0.0-alpha.14 */
    maxFrameSize?: number;
    /** Maximum peer-initiated concurrent streams. @since 0.0.0-alpha.14 */
    maxConcurrentStreams?: number;
    /** Maximum header list size. @since 0.0.0-alpha.14 */
    maxHeaderListSize?: number;
    /**
     * RFC 8441 extended CONNECT. Passing `true` to `connect()` is rejected with
     * `ERR_NOT_IMPLEMENTED` on both engines; a server advertises support with
     * `createServer({ settings: { enableConnectProtocol: true } })` instead.
     *
     * @since 0.0.0-alpha.14
     */
    enableConnectProtocol?: boolean;
  }

  /**
   * Default settings returned by `getDefaultSettings()`.
   *
   * @since 0.0.0-alpha.14
   */
  export interface DefaultSettings extends Settings {
    /** Alias for `maxHeaderListSize`, kept for Node parity. @since 0.0.0-alpha.14 */
    maxHeaderSize: number;
    /** Whether server push is enabled. @since 0.0.0-alpha.14 */
    enablePush: boolean;
    /** Whether extended CONNECT is enabled. @since 0.0.0-alpha.14 */
    enableConnectProtocol: boolean;
  }

  /**
   * Options accepted by `connect()`. TLS options accept PEM strings or byte
   * buffers; buffers are normalized to PEM before the native client is called.
   *
   * @since 0.0.0-alpha.14
   */
  export interface ClientSessionOptions {
    /** Protocol used when the authority does not include a scheme. @since 0.0.0-alpha.14 */
    protocol?: string;
    /** Override the authority host. @since 0.0.0-alpha.14 */
    host?: string;
    /** Override the authority port. @since 0.0.0-alpha.14 */
    port?: number;
    /** TLS SNI name. @since 0.0.0-alpha.14 */
    servername?: string;
    /** Verify the peer certificate (default `true`). @since 0.0.0-alpha.14 */
    rejectUnauthorized?: boolean;
    /** Custom CA certificate PEM (or list of PEMs). @since 0.0.0-alpha.14 */
    ca?: string | Uint8Array | readonly (string | Uint8Array)[];
    /** Client certificate PEM (or list of PEMs). @since 0.0.0-alpha.14 */
    cert?: string | Uint8Array | readonly (string | Uint8Array)[];
    /** Client private key PEM. @since 0.0.0-alpha.14 */
    key?: string | Uint8Array;
    /** Minimum TLS version (`"TLSv1.2"` or `"TLSv1.3"`). @since 0.0.0-alpha.14 */
    minVersion?: string;
    /** Maximum TLS version (`"TLSv1.2"` or `"TLSv1.3"`). @since 0.0.0-alpha.14 */
    maxVersion?: string;
    /**
     * ALPN protocols. Both transports force `["h2"]` for the client and
     * need the peer to select it; other values are ignored.
     *
     * @since 0.0.0-alpha.14
     */
    ALPNProtocols?: readonly string[];
    /** Initial HTTP/2 settings, applied during the connection handshake. @since 0.0.0-alpha.14 */
    settings?: Settings;
    /**
     * Not supported yet.
     *
     * @throws {Error} `ERR_NOT_IMPLEMENTED` asynchronously on the session.
     * @since 0.0.0-alpha.14
     */
    createConnection?: (...args: any[]) => unknown;
  }

  /**
   * Options accepted by `session.request()`.
   *
   * @since 0.0.0-alpha.14
   */
  export interface ClientSessionRequestOptions {
    /** End the request stream immediately after sending the headers. @since 0.0.0-alpha.14 */
    endStream?: boolean;
    /** Request weight; accepted for parity (HTTP/2 prioritization is not applied). @since 0.0.0-alpha.14 */
    waitForTrailers?: boolean;
    /** Request weight; accepted for parity (HTTP/2 prioritization is not applied). @since 0.0.0-alpha.14 */
    weight?: number;
    /** Request weight; accepted for parity (HTTP/2 prioritization is not applied). @since 0.0.0-alpha.14 */
    exclusive?: boolean;
    /** Request weight; accepted for parity (HTTP/2 prioritization is not applied). @since 0.0.0-alpha.14 */
    parent?: number;
  }

  /**
   * Subset of the TCP/TLS socket exposed by an HTTP/2 session. `null` until the
   * connection completes.
   *
   * @since 0.0.0-alpha.14
   */
  export interface Http2SessionSocket {
    /** Whether the transport is encrypted. @since 0.0.0-alpha.14 */
    readonly encrypted: boolean;
    /** `"h2"` for TLS; `"h2c"` (server) or `false` (client) for plaintext. @since 0.0.0-alpha.14 */
    readonly alpnProtocol: string | false;
    /** Remote address, when known. @since 0.0.0-alpha.14 */
    readonly remoteAddress?: string;
    /** Remote port, when known. @since 0.0.0-alpha.14 */
    readonly remotePort?: number;
    /** Local address, when known. @since 0.0.0-alpha.14 */
    readonly localAddress?: string;
    /** Local port, when known. @since 0.0.0-alpha.14 */
    readonly localPort?: number;
    /**
     * Set the session idle timeout.
     *
     * @example
     * ```ts
     * session.socket?.setTimeout(1000, () => console.log("idle"));
     * ```
     * @since 0.0.0-alpha.14
     */
    setTimeout(msecs: number, callback?: () => void): this;
    /**
     * Destroy the session.
     *
     * @example
     * ```ts
     * session.socket?.destroy();
     * ```
     * @since 0.0.0-alpha.14
     */
    destroy(): void;
    /**
     * Keep the event loop alive.
     *
     * @example
     * ```ts
     * session.socket?.ref();
     * ```
     * @since 0.0.0-alpha.14
     */
    ref(): this;
    /**
     * Allow the event loop to exit while the session remains open.
     *
     * @example
     * ```ts
     * session.socket?.unref();
     * ```
     * @since 0.0.0-alpha.14
     */
    unref(): this;
    /**
     * Local socket address.
     *
     * @example
     * ```ts
     * console.log(session.socket?.address().port);
     * ```
     * @since 0.0.0-alpha.14
     */
    address(): { address: string; family: string; port: number };
  }

  /** Approximate wire state exposed by `session.state`. */
  export interface Http2SessionState {
    effectiveLocalWindowSize: number;
    effectiveRecvDataLength: number;
    nextStreamID: number;
    localWindowSize: number;
    lastProcStreamID: number;
    remoteWindowSize: number;
    deflateDynamicTableSize: number;
    inflateDynamicTableSize: number;
  }

  /** Connection state exposed by `stream.state`. */
  export interface Http2StreamState {
    id: number;
    weight: number;
    sumDependencyWeight: number;
    localWindowSize: number;
    localClose: boolean;
    remoteClose: boolean;
    state: number;
  }

  /**
   * Base HTTP/2 session.
   *
   * @since 0.0.0-alpha.14
   */
  export class Http2Session {
    /** Whether the session has been closed or destroyed. @since 0.0.0-alpha.14 */
    readonly destroyed: boolean;
    /** Whether the session has emitted `close`. @since 0.0.0-alpha.14 */
    readonly closed: boolean;
    /** Whether the session is still connecting. @since 0.0.0-alpha.14 */
    readonly connecting: boolean;
    /** Current inactivity timeout in milliseconds. @since 0.0.0-alpha.14 */
    timeout: number;
    /**
     * Snapshot of native flow-control and HPACK state. Values are
     * approximations on both backends and must not be treated as a stable
     * protocol API.
     */
    readonly state: Http2SessionState;
    /** Whether a local SETTINGS frame is awaiting its ACK. Always `false`. */
    readonly pendingSettingsAck: boolean;
    /**
     * Post-handshake flow-control updates are limited by the backend. V8 can
     * change `initialWindowSize`; `simoom-h2 0.2.0` applies settings during the
     * handshake only and throws `ERR_NOT_IMPLEMENTED` for a live update. Pass
     * `initialWindowSize` to `connect()` or `createServer()` instead.
     * @example
     * ```ts
     * session.setLocalWindowSize(65535);
     * ```
     */
    setLocalWindowSize(size: number): void;
    /**
     * Register an event listener. For `goaway`, a custom last stream ID and
     * opaque data are reported as `null` when the backend cannot carry them.
     *
     * @example
     * ```ts
     * session.on("goaway", (code, lastStreamID) => console.log(code, lastStreamID));
     * session.on("error", (error) => console.error(error));
     * ```
     * @since 0.0.0-alpha.14
     */
    on(event: "goaway", listener: (code: number, lastStreamID: number | null, opaqueData: Uint8Array | null) => void): this;
    on(event: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register a one-shot event listener.
     *
     * @example
     * ```ts
     * session.once("close", () => console.log("closed"));
     * ```
     * @since 0.0.0-alpha.14
     */
    once(event: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Emit an event.
     *
     * @example
     * ```ts
     * session.emit("timeout");
     * ```
     * @since 0.0.0-alpha.14
     */
    emit(event: string | symbol, ...args: any[]): boolean;
    /**
     * Set the inactivity timeout. The timer restarts whenever the session makes
     * or observes progress, and emits `timeout` once when the session is idle.
     *
     * @example
     * ```ts
     * session.setTimeout(1000, () => console.log("idle"));
     * ```
     * @since 0.0.0-alpha.14
     */
    setTimeout(msecs: number, callback?: () => void): this;
    /**
     * Keep the event loop alive.
     *
     * @example
     * ```ts
     * session.ref();
     * ```
     * @since 0.0.0-alpha.14
     */
    ref(): this;
    /**
     * Allow the event loop to exit while the session remains open.
     *
     * @example
     * ```ts
     * session.unref();
     * ```
     * @since 0.0.0-alpha.14
     */
    unref(): this;
  }

  /**
   * Client-side HTTP/2 session returned by `connect()`.
   *
   * @since 0.0.0-alpha.14
   */
  export class ClientHttp2Session extends Http2Session {
    /** Negotiated ALPN protocol (`"h2"` or `false` for h2c). @since 0.0.0-alpha.14 */
    readonly alpnProtocol: string | false;
    /** Whether the transport is encrypted. @since 0.0.0-alpha.14 */
    readonly encrypted: boolean;
    /** Negotiated TLS version, when encrypted. @since 0.0.0-alpha.14 */
    readonly protocol: string | null;
    /** Socket facade, `null` until the connection completes. @since 0.0.0-alpha.14 */
    readonly socket: Http2SessionSocket | null;
    /**
     * Create a request stream.
     *
     * @example
     * ```ts
     * const stream = session.request({ ":method": "GET", ":path": "/" });
     * stream.end();
     * ```
     * @throws {Error} `ERR_HTTP2_INVALID_SESSION` when the session is gone.
     * @throws {TypeError} `ERR_INVALID_HTTP_TOKEN`, `ERR_INVALID_CHAR`,
     *   `ERR_HTTP2_INVALID_HEADER_VALUE`, `ERR_HTTP2_INVALID_PSEUDOHEADER`,
     *   `ERR_HTTP2_INVALID_CONNECTION_HEADERS`, `ERR_HTTP2_HEADER_SINGLE_VALUE`,
     *   or `ERR_INVALID_ARG_TYPE` for request headers that cannot be
     *   represented on the wire.
     * @throws {Error} `ERR_HTTP2_HEADER_LIST_SIZE` when the header list exceeds
     *   64 KiB. `:protocol` (RFC 8441 extended CONNECT) is supported on both
     *   engines when the peer advertises `SETTINGS_ENABLE_CONNECT_PROTOCOL`;
     *   on Lite a request made before or without that advertisement rejects
     *   with `ERR_HTTP2_CONNECT_PROTOCOL_DISABLED`.
     * @since 0.0.0-alpha.14
     */
    request(headers?: OutgoingHttpHeaders, options?: ClientSessionRequestOptions): ClientHttp2Stream;
    /**
     * Query the local settings supplied to `connect()`. The current backends
     * cannot send a subsequent SETTINGS frame, so a non-empty update is rejected
     * instead of emitting a fabricated acknowledgement. The callback receives
     * the supplied settings and a duration of `0`.
     *
     * @example
     * ```ts
     * session.settings((_error, settings) => console.log(settings));
     * ```
     * @throws {Error} `ERR_NOT_IMPLEMENTED` for a non-empty update without a
     *   callback; delivered to the callback when one is supplied.
     * @throws {Error} `ERR_HTTP2_INVALID_SESSION` when the session is destroyed;
     *   delivered to the callback when one is supplied.
     * @since 0.0.0-alpha.14
     */
    settings(callback: (error: Error | null, settings: Settings, duration: number) => void): void;
    settings(settings?: Settings, callback?: (error: Error | null, settings: Settings, duration: number) => void): void;
    /**
     * Send a PING and report the round-trip duration. The callback receives the
     * eight-byte payload that was sent.
     *
     * @example
     * ```ts
     * session.ping((error, duration, payload) => console.log(error, duration, payload));
     * ```
     * @throws {TypeError} when no callback is supplied.
     * @throws {RangeError} `ERR_HTTP2_PING_LENGTH` unless the payload is exactly
     *   eight bytes.
     * @throws {Error} `ERR_NOT_IMPLEMENTED` on V8 for a non-zero payload
     *   (`h2 0.4.21` exposes only opaque PINGs); the Lite transport carries
     *   arbitrary payloads.
     * @throws {Error} `ERR_HTTP2_INVALID_SESSION` when the session is destroyed.
     * @returns `true` when the PING was sent, `false` when another is pending.
     * @since 0.0.0-alpha.14
     */
    ping(callback: (error: Error | null, duration: number, payload: Uint8Array) => void): boolean;
    ping(payload: Uint8Array, callback: (error: Error | null, duration: number, payload: Uint8Array) => void): boolean;
    /**
     * Sends GOAWAY and closes the session.
     *
     * @example
     * ```ts
     * session.goaway(0);
     * ```
     * @throws {Error} `ERR_NOT_IMPLEMENTED` for a custom `lastStreamID`
     *   (unsupported by both backends). On V8 it is also thrown for any call
     *   and for `opaqueData`, because `h2 0.4.21` cannot send a client GOAWAY.
     *   Lite sends `code` and `opaqueData`, but not a custom last-stream ID.
     * @since 0.0.0-alpha.14
     */
    goaway(code?: number, lastStreamID?: number, opaqueData?: Uint8Array): void;
    /**
     * Gracefully close the session after active streams finish.
     *
     * @example
     * ```ts
     * session.close(() => console.log("closed"));
     * ```
     * @since 0.0.0-alpha.14
     */
    close(callback?: () => void): void;
    /**
     * Destroy the session immediately and fail active streams.
     *
     * @example
     * ```ts
     * session.destroy();
     * ```
     * @since 0.0.0-alpha.14
     */
    destroy(callback: () => void): void;
    destroy(error?: Error, callback?: () => void): void;
  }

  /** Server-side HTTP/2 session emitted on `session`. */
  export class ServerHttp2Session extends Http2Session {
    readonly alpnProtocol: "h2" | "h2c";
    readonly socket: Http2SessionSocket;
    readonly encrypted: boolean;
    readonly localSettings: Settings;
    /** Peer stream limit observed by the connection; other peer parameters are unavailable. */
    readonly remoteSettings: Pick<Settings, "maxConcurrentStreams">;
    /**
     * Snapshots local settings or queues a bounded `initialWindowSize` update.
     * The callback reports acceptance by the connection, not peer acknowledgment.
     * @example
     * ```ts
     * session.settings({ initialWindowSize: 32768 }, (error) => {
     *   if (error) session.destroy(error);
     * });
     * ```
     */
    settings(callback: (error: Error | null, settings?: Settings, duration?: number) => void): void;
    settings(settings: Pick<Settings, "initialWindowSize">, callback?: (error: Error | null, settings?: Settings, duration?: number) => void): void;
    /**
     * Sends a PING. Lite round-trips arbitrary 8-byte payloads; V8 (`h2
     * 0.4.21`) accepts only the all-zero payload and rejects others with
     * `ERR_NOT_IMPLEMENTED`.
     * @example
     * ```ts
     * session.ping((error, duration) => console.log(error ?? duration));
     * session.ping(payload, (error, duration, echoed) => console.log(echoed));
     * ```
     */
    ping(callback: (error: Error | null, duration?: number, payload?: Uint8Array | null) => void): boolean;
    ping(payload: Uint8Array, callback: (error: Error | null, duration?: number, payload?: Uint8Array | null) => void): boolean;
    /**
     * Stops admitting streams and sends GOAWAY. Code `0` drains existing streams.
     * @example
     * ```ts
     * session.goaway();
     * ```
     */
    goaway(code?: number): void;
    /**
     * Gracefully closes after active streams complete.
     * @example
     * ```ts
     * session.close(() => console.log("drained"));
     * ```
     */
    close(callback?: () => void): void;
    /**
     * Cancels the session and all active streams.
     * @example
     * ```ts
     * session.destroy();
     * ```
     */
    destroy(error?: Error): void;
    /**
     * Observes incoming streams or session lifecycle events.
     * @example
     * ```ts
     * session.on("stream", (stream) => stream.end("ok"));
     * ```
     */
    on(event: "stream", listener: (stream: ServerHttp2Stream, headers: IncomingHttpHeaders, flags: number) => void): this;
    on(event: string | symbol, listener: (...args: any[]) => void): this;
  }

  /**
   * HTTP/2 stream. Extends the `node:stream` `Duplex` surface at runtime.
   *
   * @since 0.0.0-alpha.14
   */
  export class Http2Stream {
    /** Stream id, or `0` before the request headers are sent. @since 0.0.0-alpha.14 */
    readonly id: number;
    /** Session that owns the stream. @since 0.0.0-alpha.14 */
    readonly session: ClientHttp2Session | ServerHttp2Session | null;
    /** Whether the stream was destroyed. @since 0.0.0-alpha.14 */
    readonly destroyed: boolean;
    /** RST_STREAM error code, when the stream was reset. @since 0.0.0-alpha.14 */
    rstCode: number | undefined;
    /** Whether the stream was aborted. @since 0.0.0-alpha.14 */
    aborted: boolean;
    /** Parsed response headers, once received. @since 0.0.0-alpha.14 */
    headers: IncomingHttpHeaders | undefined;
    /** Whether the readable side has ended. @since 0.0.0-alpha.14 */
    readonly readableEnded: boolean;
    /** Whether the writable side has ended. @since 0.0.0-alpha.14 */
    readonly writableEnded: boolean;
    /** Raw trailer pairs received after the response/request body. */
    readonly rawTrailers: string[];
    /** Live stream state (half-closed flags and stream-state constant). */
    readonly state: Http2StreamState;
    /**
     * Close the stream with an optional RST_STREAM code.
     *
     * @example
     * ```ts
     * stream.close(8);
     * ```
     * @since 0.0.0-alpha.14
     */
    close(callback: () => void): void;
    close(code?: number, callback?: () => void): void;
    /**
     * Set the inactivity timeout. The timer restarts on stream activity.
     *
     * @example
     * ```ts
     * stream.setTimeout(1000, () => console.log("idle"));
     * ```
     * @since 0.0.0-alpha.14
     */
    setTimeout(msecs: number, callback?: () => void): this;
  }

  /** The `node:stream` `Duplex` surface exposed by an HTTP/2 stream. @since 0.0.0-alpha.14 */
  export interface Http2Stream extends StreamDuplex {}

  /** Client-side HTTP/2 request/response stream. @since 0.0.0-alpha.14 */
  export class ClientHttp2Stream extends Http2Stream {
    readonly session: ClientHttp2Session | null;
  }

  /** Bidirectional server-side HTTP/2 stream. */
  export class ServerHttp2Stream extends Http2Stream {
    readonly session: ServerHttp2Session;
    readonly headersSent: boolean;
    /**
     * Sends the response head once. `:status` defaults to 200.
     * @example
     * ```ts
     * stream.respond({ ":status": 201, "content-type": "text/plain" });
     * stream.end("created");
     * ```
     */
    respond(headers?: OutgoingHttpHeaders, options?: { endStream?: boolean; waitForTrailers?: boolean }): void;
    /**
     * Sends trailing headers after `wantTrailers` when `waitForTrailers` was set.
     * @example
     * ```ts
     * stream.respond({ ":status": 200 }, { waitForTrailers: true });
     * stream.once("wantTrailers", () => stream.sendTrailers({ "x-result": "ok" }));
     * stream.end();
     * ```
     */
    sendTrailers(headers?: OutgoingHttpHeaders): void;
    /**
     * Sends a 1xx informational response (100, 102, 103, …). `:status`
     * defaults to 103. The final response still follows via `respond()`.
     * @example
     * ```ts
     * stream.additionalHeaders({ ":status": 103, link: "</style.css>; rel=preload" });
     * stream.respond({ ":status": 200 });
     * ```
     */
    additionalHeaders(headers?: OutgoingHttpHeaders, callback?: (error: Error | null) => void): void;
    /**
     * Streams a regular file as the response body using bounded `node:fs`
     * reads. The file is opened once and `fstat`-checked on that descriptor to
     * avoid symlink/FIFO TOCTOU races; directories and other non-regular files
     * are rejected with `ERR_HTTP2_INVALID_STREAM`. `offset`/`length` must stay
     * inside the file; `content-length` is added unless supplied. Fails closed
     * with `ERR_ACCESS_DENIED` when `node:fs` is blocked.
     * @example
     * ```ts
     * stream.respondWithFile("index.html", { "content-type": "text/html" });
     * ```
     */
    respondWithFile(path: string, headers?: OutgoingHttpHeaders, options?: Http2FileOptions): void;
    /**
     * Streams an existing regular-file descriptor as the response body. The
     * caller keeps ownership of `fd` unless `autoClose` is set. Directories,
     * FIFOs, and device descriptors are rejected with
     * `ERR_HTTP2_INVALID_STREAM`; `node:fs` being blocked fails closed with
     * `ERR_ACCESS_DENIED`.
     * @example
     * ```ts
     * stream.respondWithFD(0, { "content-type": "text/plain" });
     * ```
     */
    respondWithFD(fd: number, headers?: OutgoingHttpHeaders, options?: Http2FileOptions): void;
  }

  /** Range and ownership options for file-backed responses. */
  export interface Http2FileOptions {
    /** Starting byte offset (default `0`). */
    offset?: number;
    /** Number of bytes to send (default: from `offset` to EOF). */
    length?: number;
    /**
     * Close `fd` when a descriptor-backed stream ends (default `false`).
     * `respondWithFile()` always owns and closes the descriptor it opens.
     */
    autoClose?: boolean;
    /**
     * Called with the opened descriptor's `fs.Stats` and the response headers
     * before the body is streamed. Return `false` to abort the response.
     * Non-regular files (directories, FIFOs, devices) are rejected first.
     */
    statCheck?: (stat: import("node:fs").Stats, headers: OutgoingHttpHeaders) => boolean | void;
    /**
     * Receives open/stat/read errors instead of destroying the stream. Without
     * it the error is forwarded to `stream.destroy(error)`.
     */
    onError?: (error: Error) => void;
  }

  /**
   * Bounded TCP listener for prior-knowledge HTTP/2.
   *
   * @since 0.0.0-alpha.14
   */
  export class Http2Server<Request = Http2ServerRequest, Response = Http2ServerResponse> extends EventEmitter {
    readonly listening: boolean;
    /** Session timeout in milliseconds. @since 0.0.0-alpha.14 */
    timeout: number;
    /** Keep-alive timeout in milliseconds. @since 0.0.0-alpha.14 */
    keepAliveTimeout: number;
    /**
     * Observes sessions, streams, compatibility requests, or listener lifecycle.
     * @example
     * ```ts
     * server.on("request", (_request, response) => response.end("ok"));
     * ```
     */
    on(event: "session", listener: (session: ServerHttp2Session) => void): this;
    on(event: "stream", listener: (stream: ServerHttp2Stream, headers: IncomingHttpHeaders, flags: number) => void): this;
    on(event: "request", listener: (request: Request, response: Response) => void): this;
    on(event: "error", listener: (error: Error) => void): this;
    on(event: string | symbol, listener: (...args: any[]) => void): this;
    once(event: "session", listener: (session: ServerHttp2Session) => void): this;
    once(event: "stream", listener: (stream: ServerHttp2Stream, headers: IncomingHttpHeaders, flags: number) => void): this;
    once(event: "request", listener: (request: Request, response: Response) => void): this;
    once(event: "error", listener: (error: Error) => void): this;
    once(event: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Listens on a TCP port. Use `0` to allocate an ephemeral port.
     * @example
     * ```ts
     * server.listen(0, "127.0.0.1", () => console.log(server.address()?.port));
     * ```
     */
    listen(port?: number, hostname?: string | (() => void), callback?: () => void): this;
    listen(options: { port?: number; host?: string }, callback?: () => void): this;
    /**
     * Returns the bound address, or `null` when not listening.
     * @example
     * ```ts
     * console.log(server.address()?.port);
     * ```
     */
    address(): ServerAddress | null;
    /**
     * Stops accepting connections and cancels active sessions.
     * @example
     * ```ts
     * server.close((error) => { if (error) console.error(error); });
     * ```
     */
    close(callback?: (error?: Error) => void): this;
    /**
     * Sets the HTTP/2 session inactivity timeout in milliseconds (120000 by
     * default, or 0 to disable). By default an idle session is destroyed.
     * @example
     * ```ts
     * server.setTimeout(5000, (session) => session.destroy());
     * ```
     */
    setTimeout(msecs?: number, callback?: (session: ServerHttp2Session) => void): this;
    /**
     * Keeps the listener and HTTP/2 sessions referenced.
     * @example
     * ```ts
     * server.ref();
     * ```
     */
    ref(): this;
    /**
     * Allows exit when only the listener and unreferenced HTTP/2 sessions remain.
     * @example
     * ```ts
     * server.unref();
     * ```
     */
    unref(): this;
  }

  /** TLS listener with optional HTTP/1.1 ALPN fallback. */
  export class Http2SecureServer extends Http2Server<Http2ServerRequest | Http1Request, Http2ServerResponse | Http1Response> {}

  /**
   * Incoming HTTP/2 request exposed by the compatibility `request` event.
   *
   * @since 0.0.0-alpha.14
   */
  export class Http2ServerRequest {
    readonly stream: ServerHttp2Stream;
    readonly socket: Http2SessionSocket;
    readonly rawHeaders: string[];
    readonly complete: boolean;
    /** Whether the request was aborted. @since 0.0.0-alpha.14 */
    aborted: boolean;
    /** HTTP version string (`"2.0"`). @since 0.0.0-alpha.14 */
    readonly httpVersion: string;
    /** Major HTTP version. @since 0.0.0-alpha.14 */
    readonly httpVersionMajor: number;
    /** Minor HTTP version. @since 0.0.0-alpha.14 */
    readonly httpVersionMinor: number;
    /** Incoming headers. @since 0.0.0-alpha.14 */
    readonly headers: IncomingHttpHeaders;
    /** Incoming trailers. @since 0.0.0-alpha.14 */
    readonly trailers: IncomingHttpHeaders;
    /** Raw trailer header pairs. */
    readonly rawTrailers: string[];
    /** Request method. @since 0.0.0-alpha.14 */
    readonly method?: string;
    /** Request path. @since 0.0.0-alpha.14 */
    readonly url?: string;
    /** `:authority` pseudo-header. @since 0.0.0-alpha.14 */
    readonly authority?: string;
    /** `:scheme` pseudo-header. @since 0.0.0-alpha.14 */
    readonly scheme?: string;
  }

  /** Readable body of a server request. @since 0.0.0-alpha.14 */
  export interface Http2ServerRequest extends StreamReadable {}

  /**
   * Writable response exposed by the compatibility `request` event.
   *
   * @since 0.0.0-alpha.14
   */
  export class Http2ServerResponse {
    readonly stream: ServerHttp2Stream;
    readonly socket: Http2SessionSocket;
    statusCode: number;
    statusMessage: string | undefined;
    /** Add a `Date` header when the response head is written (default `true`). */
    sendDate: boolean;
    readonly headersSent: boolean;
    /**
     * Sets a header before the response head is sent.
     * @example
     * ```ts
     * response.setHeader("content-type", "text/plain");
     * ```
     */
    setHeader(name: string, value: string | number | readonly string[]): this;
    /**
     * Looks up a header by case-insensitive name.
     * @example
     * ```ts
     * console.log(response.getHeader("content-type"));
     * ```
     */
    /**
     * Appends another value to a header, combining duplicates into an array.
     * @example
     * ```ts
     * response.appendHeader("set-cookie", "a=1");
     * ```
     */
    appendHeader(name: string, value: string | number | readonly string[]): this;
    getHeader(name: string): string | number | readonly string[] | undefined;
    /**
     * Removes a header before the response head is sent.
     * @example
     * ```ts
     * response.removeHeader("content-length");
     * ```
     */
    removeHeader(name: string): void;
    /**
     * Sends the response head.
     * @example
     * ```ts
     * response.writeHead(201, { "content-type": "text/plain" });
     * ```
     */
    writeHead(statusCode: number, headers?: OutgoingHttpHeaders): this;
    writeHead(statusCode: number, statusMessage: string, headers?: OutgoingHttpHeaders): this;
    /**
     * Sends the response head without ending the response.
     * @example
     * ```ts
     * response.flushHeaders();
     * ```
     */
    flushHeaders(): this;
    /**
     * Sets a trailer emitted when the response ends.
     * @example
     * ```ts
     * response.setTrailer("x-result", "ok");
     * ```
     */
    setTrailer(name: string, value: string | number | readonly string[]): this;
    setTrailer(headers: OutgoingHttpHeaders): this;
    /**
     * Sends a `100 Continue` informational response.
     * @example
     * ```ts
     * response.writeContinue();
     * ```
     */
    writeContinue(): this;
    /**
     * Sends a `103 Early Hints` informational response.
     * @example
     * ```ts
     * response.writeEarlyHints({ link: "</style.css>; rel=preload" });
     * ```
     */
    writeEarlyHints(hints: OutgoingHttpHeaders, callback?: (error: Error | null) => void): this;
    /**
     * Sends an arbitrary 1xx informational response (`:status` defaults to 103).
     * @example
     * ```ts
     * response.writeInformation({ ":status": 102 });
     * ```
     */
    writeInformation(headers?: OutgoingHttpHeaders): this;
    /**
     * Queues trailing headers for the end of the response.
     * @example
     * ```ts
     * response.addTrailers({ "x-result": "ok" });
     * response.end();
     * ```
     */
    addTrailers(headers: OutgoingHttpHeaders): void;
  }

  /** Writable body of the server response. @since 0.0.0-alpha.14 */
  export interface Http2ServerResponse extends StreamWritable {}

  /** The 240 `http2.constants` values provided by this runtime (`HTTP2_HEADER_*`, `HTTP2_METHOD_*`, `HTTP_STATUS_*`, `NGHTTP2_*`, and numeric limit/flag constants). @since 0.0.0-alpha.14 */
  export const constants: Record<string, number | string>;

  /**
   * Default HTTP/2 settings.
   *
   * @example
   * ```ts
   * console.log(getDefaultSettings().initialWindowSize);
   * ```
   * @since 0.0.0-alpha.14
   */
  export function getDefaultSettings(): DefaultSettings;
  /**
   * Pack settings into the 6-byte-per-setting wire format.
   *
   * @example
   * ```ts
   * const packed = getPackedSettings({ maxConcurrentStreams: 100 });
   * ```
   * @throws {RangeError} `ERR_HTTP2_INVALID_SETTING_VALUE` for out-of-range input.
   * @since 0.0.0-alpha.14
   */
  export function getPackedSettings(settings?: Settings): Uint8Array;
  /**
   * Decode the 6-byte-per-setting wire format. Rejects shared-memory input and
   * more than 4096 bytes.
   *
   * @example
   * ```ts
   * console.log(getUnpackedSettings(getPackedSettings({ enablePush: false })));
   * ```
   * @throws {RangeError} `ERR_HTTP2_INVALID_PACKED_SETTINGS_LENGTH` for a bad length.
   * @throws {RangeError} `ERR_HTTP2_INVALID_SETTING_VALUE` for a bad known value.
   * @since 0.0.0-alpha.14
   */
  export function getUnpackedSettings(buffer: Uint8Array): Settings;
  /**
   * Creates a plaintext HTTP/2 server (prior knowledge, not HTTP Upgrade).
   *
   * @example
   * ```ts
   * const server = createServer((request, response) => response.end("ok"));
   * ```
   * @since 0.0.0-alpha.14
   */
  export function createServer(requestListener?: (request: Http2ServerRequest, response: Http2ServerResponse) => void): Http2Server;
  /**
   * Creates a plaintext HTTP/2 server with bounded initial settings.
   *
   * @since 0.0.0-alpha.14
   */
  export function createServer(options?: ServerOptions, requestListener?: (request: Http2ServerRequest, response: Http2ServerResponse) => void): Http2Server;
  /**
   * Creates a TLS server. Set `allowHTTP1` to also serve HTTPS/1.1 requests.
   *
   * @example
   * ```ts
   * const server = createSecureServer({ cert, key });
   * ```
   * @since 0.0.0-alpha.14
   */
  export function createSecureServer(options?: SecureServerOptions, requestListener?: (request: Http2ServerRequest | Http1Request, response: Http2ServerResponse | Http1Response) => void): Http2SecureServer;
  export function createSecureServer(requestListener: (request: Http2ServerRequest, response: Http2ServerResponse) => void): Http2SecureServer;
  /**
   * Server-side handshake helper.
   *
   * @example
   * ```ts
   * // Throws: the helper is not implemented.
   * performServerHandshake();
   * ```
   * @throws {Error} `ERR_NOT_IMPLEMENTED` on every backend.
   * @since 0.0.0-alpha.14
   */
  export function performServerHandshake(...args: any[]): never;
  /**
   * Create an HTTP/2 client session.
   *
   * @example
   * ```ts
   * const session = connect("https://example.test");
   * ```
   * Argument errors can throw synchronously; connection and protocol failures
   * are delivered asynchronously through the session's `error` event. A
   * `listener` runs once on `connect` with the session and its socket.
   * @since 0.0.0-alpha.14
   */
  export function connect(authority: string | URL, options?: ClientSessionOptions, listener?: (session: ClientHttp2Session, socket: Http2SessionSocket) => void): ClientHttp2Session;
  export function connect(authority: string | URL, listener: (session: ClientHttp2Session, socket: Http2SessionSocket) => void): ClientHttp2Session;

  /**
   * Default export object providing the `node:http2` API.
   *
   * @since 0.0.0-alpha.14
   */
  const _default: {
    /** Create a client session. @since 0.0.0-alpha.14 */
    connect: typeof connect;
    /** All `http2.constants` values. @since 0.0.0-alpha.14 */
    constants: typeof constants;
    /** Create an h2c server shell. @since 0.0.0-alpha.14 */
    createServer: typeof createServer;
    /** Create an h2 TLS server shell. @since 0.0.0-alpha.14 */
    createSecureServer: typeof createSecureServer;
    /** Default settings. @since 0.0.0-alpha.14 */
    getDefaultSettings: typeof getDefaultSettings;
    /** Pack settings. @since 0.0.0-alpha.14 */
    getPackedSettings: typeof getPackedSettings;
    /** Unpack settings. @since 0.0.0-alpha.14 */
    getUnpackedSettings: typeof getUnpackedSettings;
    /** Server-side handshake helper. @since 0.0.0-alpha.14 */
    performServerHandshake: typeof performServerHandshake;
    /** Sensitive-header symbol. @since 0.0.0-alpha.14 */
    sensitiveHeaders: typeof sensitiveHeaders;
    /** Base session class. @since 0.0.0-alpha.14 */
    Http2Session: typeof Http2Session;
    /** Client session class. @since 0.0.0-alpha.14 */
    ClientHttp2Session: typeof ClientHttp2Session;
    /** Server session class. @since 0.0.0-alpha.14 */
    ServerHttp2Session: typeof ServerHttp2Session;
    /** Base stream class. @since 0.0.0-alpha.14 */
    Http2Stream: typeof Http2Stream;
    /** Client stream class. @since 0.0.0-alpha.14 */
    ClientHttp2Stream: typeof ClientHttp2Stream;
    /** Server stream class. @since 0.0.0-alpha.14 */
    ServerHttp2Stream: typeof ServerHttp2Stream;
    /** h2c server class. @since 0.0.0-alpha.14 */
    Http2Server: typeof Http2Server;
    /** h2 TLS server class. @since 0.0.0-alpha.14 */
    Http2SecureServer: typeof Http2SecureServer;
    /** Server request class. @since 0.0.0-alpha.14 */
    Http2ServerRequest: typeof Http2ServerRequest;
    /** Server response class. @since 0.0.0-alpha.14 */
    Http2ServerResponse: typeof Http2ServerResponse;
  };
  export default _default;
}
