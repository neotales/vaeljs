/**
 * Node-compatible HTTP/2 client and server APIs (`node:http2`).
 *
 * Available in `vjs` only (not available in `vjs-lite`). Requires the
 * `node-http2` Cargo feature, which implies `node-compat` and is enabled by
 * default; a `--no-default-features --features node-compat` build omits
 * `node:http2`, so select `node-http2` explicitly to include it. Servers
 * accept prior-knowledge h2c or TLS. TLS servers can opt into HTTP/1.1
 * fallback with `allowHTTP1`; the HTTP/2 client always requires `h2` ALPN.
 *
 * Client SETTINGS updates, client-initiated GOAWAY, server push, file
 * responses, custom PING/GOAWAY payloads, and handshakes on existing sockets
 * are not supported. Received GOAWAY events expose no last-stream ID or
 * debug data.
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
   * Symbol used to mark outgoing request headers as sensitive. Values marked
   * with it are encoded as never-indexed by HPACK.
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
   * Settings accepted by `connect()` and the pack/unpack helpers. Phase 1
   * applies settings at connection time only. For `connect()`, local inbound
   * limits are capped at 64 KiB for the HPACK table and header list, 100
   * peer-initiated streams, 65,535 bytes for initial stream flow control, and
   * 16,384 bytes per frame. Smaller valid settings are honored.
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
     * `ERR_NOT_IMPLEMENTED`.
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
     * ALPN protocols. Phase 1 always forces `["h2"]` and requires the peer to
     * select it; other values are ignored.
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
    /** Accepted but ignored in Phase 1. @since 0.0.0-alpha.14 */
    waitForTrailers?: boolean;
    /** Accepted but ignored in Phase 1. @since 0.0.0-alpha.14 */
    weight?: number;
    /** Accepted but ignored in Phase 1. @since 0.0.0-alpha.14 */
    exclusive?: boolean;
    /** Accepted but ignored in Phase 1. @since 0.0.0-alpha.14 */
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
     * Register an event listener. For `goaway`, the last stream ID and opaque
     * data are unavailable in Phase 1 and are passed as `null`.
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
     *   64 KiB, and `ERR_NOT_IMPLEMENTED` for the `:protocol` pseudo-header.
     * @since 0.0.0-alpha.14
     */
    request(headers?: OutgoingHttpHeaders, options?: ClientSessionRequestOptions): ClientHttp2Stream;
    /**
     * Query the local settings supplied to `connect()`. Phase 1 cannot send a
     * subsequent SETTINGS frame, so a non-empty update is rejected instead of
     * emitting a fabricated acknowledgement. The callback receives the supplied
     * settings and a duration of `0`.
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
     * Send an opaque PING and report the round-trip duration. The payload is
     * unavailable in Phase 1 and is passed as `null`.
     *
     * @example
     * ```ts
     * session.ping((error, duration) => console.log(error, duration));
     * ```
     * @throws {TypeError} when no callback is supplied.
     * @throws {Error} `ERR_NOT_IMPLEMENTED` when a custom payload is supplied.
     * @throws {Error} `ERR_HTTP2_INVALID_SESSION` when the session is destroyed.
     * @returns `true` when the PING was sent, `false` when another is pending.
     * @since 0.0.0-alpha.14
     */
    ping(callback: (error: Error | null, duration: number, payload: null) => void): boolean;
    /**
     * Send an opaque PING. Custom payloads are not supported.
     *
     * @throws {Error} `ERR_NOT_IMPLEMENTED` when `payload` is supplied.
     * @since 0.0.0-alpha.14
     */
    ping(payload: Uint8Array, callback: (error: Error | null, duration: number, payload: null) => void): boolean;
    /**
     * Phase 1 always throws `ERR_NOT_IMPLEMENTED`; use `close()` to drain.
     *
     * @example
     * ```ts
     * // Throws ERR_NOT_IMPLEMENTED in the Phase 1 client.
     * session.goaway();
     * ```
     * @throws {Error} `ERR_NOT_IMPLEMENTED` — Phase 1 cannot send a controlled
     *   GOAWAY frame. Use {@link close} for a graceful drain or
     *   {@link ClientHttp2Session.destroy | destroy} for immediate teardown.
     * @since 0.0.0-alpha.14
     */
    goaway(code?: number, lastStreamID?: number, opaqueData?: Uint8Array): never;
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
     * Sends a PING; custom payloads are unsupported.
     * @example
     * ```ts
     * session.ping((error, duration) => console.log(error ?? duration));
     * ```
     */
    ping(callback: (error: Error | null, duration?: number, payload?: null) => void): boolean;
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
     * File responses are unsupported; throws `ERR_NOT_IMPLEMENTED`.
     * @example
     * ```ts
     * try { stream.respondWithFile("index.html"); } catch { stream.close(); }
     * ```
     */
    respondWithFile(path: string): never;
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
   * // Throws in the Phase 1 client-only build.
   * performServerHandshake();
   * ```
   * @throws {Error} `ERR_NOT_IMPLEMENTED` in Phase 1.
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
