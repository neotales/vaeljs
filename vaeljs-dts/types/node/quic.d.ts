/**
 * Transport-only Phase 1 `node:quic` surface.
 *
 * Implemented on both VaelJS engines over the shared sans-I/O `quinn-proto`
 * 0.11 engine (RFC 9000 QUIC, RFC 9001 TLS 1.3, RFC 9221 datagrams). HTTP/3,
 * QPACK, qlog, certificate compression, and 0-RTT are intentionally absent and
 * throw `ERR_NOT_IMPLEMENTED`.
 *
 * @example Loopback server and client
 * ```js
 * import { listen, connect } from "node:quic";
 * import { readTextFileSync } from "vael:fs";
 *
 * const endpoint = await listen((session) => {
 *   session.on("stream", async (stream) => {
 *     for await (const chunk of stream) await stream.write(chunk);
 *     await stream.end();
 *   });
 * }, {
 *   address: "127.0.0.1:0",
 *   alpn: "example",
 *   certs: [readTextFileSync("server.pem")],
 *   keys: [readTextFileSync("server.key")],
 * });
 *
 * const session = await connect(endpoint.address, {
 *   alpn: "example",
 *   ca: [readTextFileSync("ca.pem")],
 *   servername: "localhost",
 * });
 * const stream = await session.createBidirectionalStream();
 * await stream.write(new TextEncoder().encode("hello"));
 * await stream.end();
 * ```
 *
 * @module node:quic
 * @since 0.0.0-alpha.17
 * @experimental
 */

declare module "node:quic" {
  import { EventEmitter } from "node:events";

  /** Congestion control algorithm name accepted by {@link SessionOptions.cc}. */
  export type CongestionControl = "reno" | "cubic" | "bbr";

  /** Stream directionality. */
  export type StreamDirection = "bidi" | "uni";

  /** Frozen QUIC constants. */
  export const constants: Readonly<{
    cc: Readonly<{
      RENO: "reno";
      CUBIC: "cubic";
      BBR: "bbr";
    }>;
    DEFAULT_CIPHERS: string;
    DEFAULT_GROUPS: string;
  }>;

  /** Error carrying a stable Node-style `code`. */
  export class QuicError extends Error {
    /**
     * @example Constructing a QUIC error
     * ```ts
     * const error = new QuicError("stream reset", {
     *   code: "ERR_QUIC_STREAM_RESET",
     *   errorCode: 7,
     *   remote: true,
     * });
     * ```
     */
    constructor(message?: string, options?: QuicErrorOptions);
    /** Stable `ERR_QUIC_*` code. */
    readonly code: string;
    /** Alias of {@link code}. */
    readonly errno: string;
    /** QUIC transport or TLS alert code, when known. */
    readonly errorCode: number;
    /** Whether the close originated with the peer. */
    readonly remote: boolean;
  }

  /** Optional fields accepted by the `QuicError` constructor. */
  export interface QuicErrorOptions {
    /** Stable `ERR_QUIC_*` code; defaults to `"ERR_QUIC"`. */
    code?: string;
    /** QUIC transport or TLS alert code. */
    errorCode?: number;
    /** Whether the close originated with the peer. */
    remote?: boolean;
  }

  /** Local UDP binding options for an endpoint. */
  export interface EndpointOptions {
    /** Local bind address, for example `"127.0.0.1:0"`. */
    address?: string;
    /**
     * Reuse an existing endpoint. Accepted by the module-level
     * `connect()`/`listen()` and by the `QuicEndpoint` instance methods,
     * which delegate to the given endpoint when it is a different instance.
     */
    endpoint?: QuicEndpoint | EndpointOptions;
  }

  /** TLS, ALPN, transport, and application options for a session. */
  export interface SessionOptions extends EndpointOptions {
    /** ALPN identifier or ordered preference list. */
    alpn?: string | readonly string[];
    /** Server certificate chain (PEM text or bytes). */
    certs?: readonly (string | ArrayBuffer | ArrayBufferView)[];
    /** Server private key (PEM text or bytes). */
    keys?: readonly (string | ArrayBuffer | ArrayBufferView)[];
    /** Client trust anchors (PEM text or bytes). */
    ca?: readonly (string | ArrayBuffer | ArrayBufferView)[];
    /** SNI / expected certificate hostname. */
    servername?: string;
    /** Verify the peer certificate. Default `true` (fail closed). */
    rejectUnauthorized?: boolean;
    /** Congestion control algorithm. Default `"cubic"`. */
    cc?: CongestionControl;
    /** Idle timeout in milliseconds. Default `30000`. */
    maxIdleTimeout?: number;
    /** Maximum concurrent peer-initiated bidirectional streams. */
    maxStreamsBidi?: number;
    /** Maximum concurrent peer-initiated unidirectional streams. */
    maxStreamsUni?: number;
    /** Handshake timeout in milliseconds. Default `10000`. */
    handshakeTimeout?: number;
    /** Phase 2: HTTP/3 qlog output (throws `ERR_NOT_IMPLEMENTED`). */
    qlog?: boolean;
    /** Phase 2: 0-RTT early data (throws `ERR_NOT_IMPLEMENTED`). */
    enableEarlyData?: boolean;
  }

  /** Endpoint statistics snapshot. */
  export interface EndpointStats {
    readonly bytesSent: bigint;
    readonly bytesReceived: bigint;
    readonly packetsSent: bigint;
    readonly packetsReceived: bigint;
    readonly clientSessions: bigint;
    readonly serverSessions: bigint;
    readonly activeSessions: bigint;
  }

  /** Session statistics snapshot. */
  export interface SessionStats {
    readonly bytesSent: bigint;
    readonly bytesReceived: bigint;
    readonly packetsSent: bigint;
    readonly packetsReceived: bigint;
    readonly lostPackets: bigint;
    readonly rtt: bigint;
    readonly minRtt: bigint;
    readonly cwnd: bigint;
    readonly bidiInStreamCount: bigint;
    readonly bidiOutStreamCount: bigint;
    readonly uniInStreamCount: bigint;
    readonly uniOutStreamCount: bigint;
    readonly openStreams: bigint;
  }

  /** Stream statistics snapshot. */
  export interface StreamStats {
    readonly bytesRead: bigint;
    readonly bytesWritten: bigint;
    readonly buffered: bigint;
  }

  /** Options accepted by {@link QuicSession.openStream}. */
  export interface CreateStreamOptions {
    /** Directionality. Default `"bidi"`. */
    direction?: StreamDirection;
    /** Initial body to write and finish. */
    body?: string | ArrayBuffer | ArrayBufferView;
  }

  /** A local UDP binding carrying zero or more QUIC sessions. */
  export class QuicEndpoint extends EventEmitter {
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    constructor(options?: EndpointOptions);
    /** Bound `host:port` once listening/connecting, else `null`. */
    readonly address: string | null;
    readonly closed: boolean;
    readonly closing: boolean;
    readonly destroyed: boolean;
    readonly busy: boolean;
    /** Last cached endpoint statistics (call {@link refreshStats}). */
    readonly stats: EndpointStats;
    /** Binds the endpoint and starts accepting sessions. */
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    listen(onsession: (this: QuicEndpoint, session: QuicSession) => void, options?: SessionOptions): Promise<this>;
    /** Starts a client session on this endpoint. */
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    connect(address: string, options?: SessionOptions): Promise<QuicSession>;
    /** Refreshes and returns endpoint statistics. */
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    refreshStats(): Promise<EndpointStats>;
    /** Keeps the process alive while operations are pending. */
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    ref(): this;
    /** Allows the process to exit while operations are pending. */
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    unref(): this;
    /** Stops accepting sessions and destroys remaining state. */
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    close(): Promise<void>;
    /** Destroys the endpoint immediately. */
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    destroy(): void;
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /** A QUIC connection between a client and a server. */
  export class QuicSession extends EventEmitter {
    /** Numeric session identifier. */
    readonly id: number;
    /** Resolves when the TLS handshake completes. */
    readonly opened: Promise<this>;
    readonly closed: boolean;
    readonly closing: boolean;
    readonly destroyed: boolean;
    /** Negotiated ALPN, once known. */
    readonly protocol: string | null;
    /** SNI hostname. */
    readonly hostname: string | null;
    /** Alias of {@link hostname}. */
    readonly servername: string | null;
    /** Peer address string, when known. */
    readonly remote: string | null;
    readonly path: Readonly<{ local: string | null; remote: string | null }>;
    /** Last cached session statistics (call {@link refreshStats}). */
    readonly stats: SessionStats;
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    openStream(options?: CreateStreamOptions): Promise<QuicStream>;
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    createBidirectionalStream(options?: CreateStreamOptions): Promise<QuicStream>;
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    createUnidirectionalStream(options?: CreateStreamOptions): Promise<QuicStream>;
    /** Sends an unreliable RFC 9221 datagram. */
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    sendDatagram(data: string | ArrayBuffer | ArrayBufferView): Promise<void>;
    /** Refreshes and returns session statistics. */
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    refreshStats(): Promise<SessionStats>;
    /** Closes the session gracefully. Resolves once the close frame is queued. */
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    close(code?: number, reason?: string): Promise<void>;
    /** Destroys the session immediately. */
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    destroy(error?: unknown): void;
    /** Phase 2: HTTP/3 request headers (throws `ERR_NOT_IMPLEMENTED`). */
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    sendHeaders(...args: unknown[]): never;
    /** Phase 2: HTTP/3 informational headers (throws `ERR_NOT_IMPLEMENTED`). */
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    sendInformationalHeaders(...args: unknown[]): never;
    /** Phase 2: HTTP/3 trailers (throws `ERR_NOT_IMPLEMENTED`). */
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    sendTrailers(...args: unknown[]): never;
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    ref(): this;
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    unref(): this;
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    [Symbol.asyncDispose](): Promise<void>;

    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    on(event: "connect", listener: (this: QuicSession) => void): this;
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    on(event: "stream", listener: (this: QuicSession, stream: QuicStream) => void): this;
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    on(event: "datagram", listener: (this: QuicSession, data: Uint8Array) => void): this;
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    on(event: "close", listener: (this: QuicSession) => void): this;
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    on(event: "error", listener: (this: QuicSession, error: QuicError) => void): this;
  }

  /** One QUIC stream. */
  export class QuicStream extends EventEmitter {
    readonly id: number;
    readonly direction: StreamDirection;
    readonly closed: boolean;
    readonly destroyed: boolean;
    readonly readable: boolean;
    readonly writable: boolean;
    readonly stats: StreamStats;
    /**
     * Writes bytes (at most 16 MiB per call). Resolves `false` when the send
     * backlog is above the high-water mark.
     */
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    write(data: string | ArrayBuffer | ArrayBufferView): Promise<boolean>;
    /** Finishes the local send side, optionally writing a final chunk first. */
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    end(data?: string | ArrayBuffer | ArrayBufferView): Promise<void>;
    /** Reads one chunk, or `null` at end of stream. */
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    read(): Promise<Uint8Array | null>;
    /** Aborts the local send side with an application error code. */
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    reset(code?: number): void;
    /** Asks the peer to stop sending with an application error code. */
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    stopSending(code?: number): void;
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    close(): void;
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    destroy(): void;
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    [Symbol.asyncIterator](): AsyncIterator<Uint8Array>;
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    [Symbol.asyncDispose](): void;

    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    on(event: "data", listener: (this: QuicStream, chunk: Uint8Array) => void): this;
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    on(event: "readable", listener: (this: QuicStream) => void): this;
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    on(event: "end", listener: (this: QuicStream) => void): this;
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    on(event: "drain", listener: (this: QuicStream) => void): this;
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    on(event: "finish", listener: (this: QuicStream) => void): this;
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    on(event: "close", listener: (this: QuicStream) => void): this;
    /**
     * @example
     * ```ts
     * const quic = await import("node:quic");
     * ```
     */
    on(event: "error", listener: (this: QuicStream, error: QuicError) => void): this;
  }

  /** Creates a client endpoint and starts a session. */
  /**
   * @example
   * ```ts
   * const quic = await import("node:quic");
   * ```
   */
  export function connect(address: string, options?: SessionOptions): Promise<QuicSession>;

  /** Creates a listening endpoint. */
  /**
   * @example
   * ```ts
   * const quic = await import("node:quic");
   * ```
   */
  export function listen(
    onsession: (this: QuicEndpoint, session: QuicSession) => void,
    options?: SessionOptions,
  ): Promise<QuicEndpoint>;

  /** Returns live endpoints created by `connect()` or `listen()`. */
  /**
   * @example
   * ```ts
   * const quic = await import("node:quic");
   * ```
   */
  export function listEndpoints(): QuicEndpoint[];

  const quic: {
    connect: typeof connect;
    listen: typeof listen;
    listEndpoints: typeof listEndpoints;
    QuicEndpoint: typeof QuicEndpoint;
    QuicSession: typeof QuicSession;
    QuicStream: typeof QuicStream;
    QuicError: typeof QuicError;
    constants: typeof constants;
  };

  export default quic;
}
