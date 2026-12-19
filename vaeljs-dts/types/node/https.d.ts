/**
 * Node-compatible HTTPS (HTTP/1.1 over TLS) client and server APIs (`node:https`).
 *
 * Available in both `vjs` and `vjs-lite`. Enabled by default
 * unless `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import { createServer } from "node:https";
 *
 * const server = createServer({ key: "...", cert: "..." }, (_req, res) => {
 *   res.end("secure ok");
 * });
 * server.listen(0, "127.0.0.1");
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:https" {
  /**
   * Minimal abort-signal contract accepted by HTTPS request options.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AbortSignalLike {
    /** Whether the signal has already been aborted. @since 0.0.0-alpha.2 */
    readonly aborted: boolean;
    /** Optional abort reason value. @since 0.0.0-alpha.2 */
    readonly reason?: unknown;
    /**
     * Register an `"abort"` listener.
     *
     * @example
     * ```ts
     * import type { AbortSignalLike } from "node:https";
     *
     * const ac = new AbortController();
     * const signal: AbortSignalLike = ac.signal;
     * signal.addEventListener("abort", () => console.log("aborted"), { once: true });
     * ```
     * @since 0.0.0-alpha.2
     */
    addEventListener(type: string, listener: (...args: any[]) => void, options?: { once?: boolean }): void;
    /**
     * Unregister an `"abort"` listener.
     *
     * @example
     * ```ts
     * import type { AbortSignalLike } from "node:https";
     *
     * const ac = new AbortController();
     * const signal: AbortSignalLike = ac.signal;
     * const onAbort = () => console.log("aborted");
     * signal.addEventListener("abort", onAbort);
     * signal.removeEventListener?.("abort", onAbort);
     * ```
     * @since 0.0.0-alpha.2
     */
    removeEventListener?(type: string, listener: (...args: any[]) => void): void;
  }

  /**
   * HTTPS request listener callback signature.
   *
   * @since 0.0.0-alpha.2
   */
  export type RequestListener = (
    req: import("node:http").IncomingMessage,
    res: import("node:http").ServerResponse,
  ) => void;

  /**
   * Options accepted by `new https.Agent(options)`.
   *
   * @since 0.0.0-alpha.2
   */
  export type AgentOptions = import("node:http").AgentOptions & {
    /** Trusted CA certificates (PEM string or bytes). @since 0.0.0-alpha.2 */
    ca?: string | Uint8Array | Array<string | Uint8Array>;
    /** Client certificate chain in PEM format. @since 0.0.0-alpha.2 */
    cert?: string | Uint8Array | Array<string | Uint8Array>;
    /** Client private key in PEM format. @since 0.0.0-alpha.2 */
    key?: string | Uint8Array | Array<string | Uint8Array>;
    /** Passphrase for encrypted private keys or PKCS#12 bundles. @since 0.0.0-alpha.2 */
    passphrase?: string;
    /** PKCS#12 certificate/key bundle. @since 0.0.0-alpha.2 */
    pfx?: string | Uint8Array | Array<string | Uint8Array>;
    /** Cipher suite specification string. @since 0.0.0-alpha.2 */
    ciphers?: string;
    /** Reject peers whose certificate fails trust verification (default `true`). @since 0.0.0-alpha.2 */
    rejectUnauthorized?: boolean;
    /** SNI server name override. @since 0.0.0-alpha.2 */
    servername?: string;
    /**
     * Maximum number of TLS sessions cached by this agent for resumption
     * (default `100`, `0` disables). Session tickets captured via
     * `TLSSocket.getSession()` on `secureConnect` are retained per
     * connection-pool key (bounded LRU) and replayed as the `session`
     * TLS connect option on later connections to the same destination;
     * engines that issue no resumption ticket simply retain none.
     *
     * @since 0.0.0-alpha.2
     */
    maxCachedSessions?: number;
    /** Minimum allowed TLS protocol version. @since 0.0.0-alpha.2 */
    minVersion?: import("node:tls").SecureVersion;
    /** Maximum allowed TLS protocol version. @since 0.0.0-alpha.2 */
    maxVersion?: import("node:tls").SecureVersion;
  };

  /**
   * Options accepted by `https.request()`, `https.get()`, and `https.createServer()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface RequestOptions {
    /** URL protocol scheme (`"https:"`). @since 0.0.0-alpha.2 */
    protocol?: string | null;
    /** Target host or IP address. @since 0.0.0-alpha.2 */
    host?: string | null;
    /** Target hostname (preferred over `host`). @since 0.0.0-alpha.2 */
    hostname?: string | null;
    /** IP address family (`4` or `6`). @since 0.0.0-alpha.2 */
    family?: number;
    /** Target TCP port (default `443`). @since 0.0.0-alpha.2 */
    port?: number | string | null;
    /** Local interface IP address to bind. @since 0.0.0-alpha.2 */
    localAddress?: string;
    /** HTTP method (`"GET"`, `"POST"`, etc.). @since 0.0.0-alpha.2 */
    method?: string;
    /** Request path and query string (default `"/"`). @since 0.0.0-alpha.2 */
    path?: string | null;
    /** Outgoing HTTP headers. @since 0.0.0-alpha.2 */
    headers?: import("node:http").OutgoingHttpHeaders;
    /** Basic authentication `"user:password"` string. @since 0.0.0-alpha.2 */
    auth?: string | null;
    /** Connection-pooling `Agent`, or `false` to bypass pooling. @since 0.0.0-alpha.2 */
    agent?: Agent | boolean;
    /** Socket inactivity timeout in milliseconds. @since 0.0.0-alpha.2 */
    timeout?: number;
    /** Optional abort signal cancelling the in-flight request. @since 0.0.0-alpha.2 */
    signal?: AbortSignalLike;
    /** Trusted CA certificates (PEM string or bytes). @since 0.0.0-alpha.2 */
    ca?: string | Uint8Array | Array<string | Uint8Array>;
    /** Client certificate chain in PEM format. @since 0.0.0-alpha.2 */
    cert?: string | Uint8Array | Array<string | Uint8Array>;
    /** Client private key in PEM format. @since 0.0.0-alpha.2 */
    key?: string | Uint8Array | Array<string | Uint8Array>;
    /** Passphrase protecting private keys. @since 0.0.0-alpha.2 */
    passphrase?: string;
    /** PKCS#12 certificate/key bundle. @since 0.0.0-alpha.2 */
    pfx?: string | Uint8Array | Array<string | Uint8Array>;
    /** Cipher suite specification string. @since 0.0.0-alpha.2 */
    ciphers?: string;
    /** Reject invalid server certificates (default `true`). @since 0.0.0-alpha.2 */
    rejectUnauthorized?: boolean;
    /** SNI server name for TLS handshake and verification. @since 0.0.0-alpha.2 */
    servername?: string;
    /** Minimum allowed TLS protocol version. @since 0.0.0-alpha.2 */
    minVersion?: import("node:tls").SecureVersion;
    /** Maximum allowed TLS protocol version. @since 0.0.0-alpha.2 */
    maxVersion?: import("node:tls").SecureVersion;
    /** Custom hostname/certificate verification callback. @since 0.0.0-alpha.2 */
    checkServerIdentity?: typeof import("node:tls").checkServerIdentity;
  }

  /**
   * Options accepted by `https.createServer()` and `new https.Server()`.
   *
   * @since 0.0.0-alpha.2
   */
  export type ServerOptions = import("node:http").ServerOptions &
    import("node:tls").TlsOptions;

  /**
   * HTTPS connection-pooling agent managing TLS sockets.
   *
   * @since 0.0.0-alpha.2
   */
  export class Agent {
    /** Scheduling strategy for idle socket reuse (`"fifo"` or `"lifo"`, default `"lifo"`). @since 0.0.0-alpha.2 */
    scheduling: "fifo" | "lifo";
    /**
     * Maximum TLS sessions retained for resumption (default `100`, `0`
     * disables), bounded as an LRU keyed by connection-pool destination.
     * Tickets from `TLSSocket.getSession()` are replayed as the TLS
     * `session` option on subsequent connections; no ticket, no resumption.
     *
     * @since 0.0.0-alpha.2
     */
    maxCachedSessions: number;
    /** Maximum concurrent sockets per host key. @since 0.0.0-alpha.2 */
    maxSockets: number;
    /** Maximum total concurrent sockets across all hosts. @since 0.0.0-alpha.2 */
    maxTotalSockets: number;
    /** Maximum idle keep-alive sockets retained per host key. @since 0.0.0-alpha.2 */
    maxFreeSockets: number;
    /** Active sockets keyed by destination string. @since 0.0.0-alpha.2 */
    readonly sockets: Record<string, unknown[]>;
    /** Idle keep-alive sockets keyed by destination string. @since 0.0.0-alpha.2 */
    readonly freeSockets: Record<string, unknown[]>;
    /** Queued pending requests keyed by destination string. @since 0.0.0-alpha.2 */
    readonly requests: Record<string, import("node:http").ClientRequest[]>;

    /**
     * Construct a new HTTPS `Agent`.
     *
     * @param options Optional pooling and TLS configuration.
     * @example
     * ```ts
     * import { Agent, get } from "node:https";
     *
     * const agent = new Agent({ keepAlive: true, rejectUnauthorized: true });
     * get("https://example.com/", { agent }, (res) => {
     *   console.log(res.statusCode);
     *   res.resume();
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(options?: AgentOptions);

    /**
     * Destroy all sockets currently managed by this agent.
     *
     * @example
     * ```ts
     * import { Agent } from "node:https";
     *
     * const agent = new Agent({ keepAlive: true });
     * agent.destroy();
     * ```
     * @since 0.0.0-alpha.2
     */
    destroy(): void;
    /**
     * Return the canonical pool key string for `options`.
     *
     * @example
     * ```ts
     * import { Agent } from "node:https";
     *
     * const agent = new Agent();
     * console.log(agent.getName({ host: "example.com", port: 443 }));
     * ```
     * @since 0.0.0-alpha.2
     */
    getName(options?: RequestOptions): string;
  }

  /**
   * HTTPS server accepting TLS connections and dispatching HTTP/1.1 requests.
   *
   * @since 0.0.0-alpha.2
   */
  export class Server {
    /** `true` while the server is listening for connections. @since 0.0.0-alpha.2 */
    readonly listening: boolean;
    /** Maximum milliseconds to wait for incoming headers. @since 0.0.0-alpha.2 */
    headersTimeout: number;
    /** Keep-alive timeout in milliseconds. @since 0.0.0-alpha.2 */
    keepAliveTimeout: number;
    /** Maximum number of headers parsed per request. @since 0.0.0-alpha.2 */
    maxHeadersCount: number | null;
    /** Maximum requests handled per keep-alive socket. @since 0.0.0-alpha.2 */
    maxRequestsPerSocket: number | null;
    /** Whether HTTP/1.1 requests without a `Host` header are rejected (default `true`). @since 0.0.0-alpha.2 */
    requireHostHeader: boolean;
    /** Maximum HTTP header block size in bytes (default `16384`). @since 0.0.0-alpha.2 */
    maxHeaderSize: number;
    /** Request timeout in milliseconds. @since 0.0.0-alpha.2 */
    requestTimeout: number;
    /** Inactivity socket timeout in milliseconds. @since 0.0.0-alpha.2 */
    timeout: number;

    /**
     * Construct an HTTPS `Server` with an optional `"request"` listener.
     *
     * @param requestListener Callback invoked for each HTTPS request.
     * @example
     * ```ts
     * import { Server } from "node:https";
     *
     * const server = new Server((_req, res) => res.end("ok"));
     * ```
     * @example
     * ```ts
     * import { Server } from "node:https";
     *
     * const server = new Server({ key: "...", cert: "..." }, (_req, res) => {
     *   res.end("secure ok");
     * });
     * server.listen(0, "127.0.0.1");
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(requestListener?: RequestListener);
    /**
     * Construct an HTTPS `Server` with TLS `options` and optional listener.
     *
     * @param options TLS certificates and HTTP server configuration.
     * @param requestListener Callback invoked for each HTTPS request.
     * @since 0.0.0-alpha.2
     */
    constructor(options: ServerOptions, requestListener?: RequestListener);

    /**
     * Start listening for HTTPS connections on `port`.
     *
     * @example
     * ```ts
     * import { createServer } from "node:https";
     *
     * const server = createServer({ key: "...", cert: "..." }, (_req, res) => res.end("ok"));
     * server.listen(8443, "127.0.0.1", () => console.log("listening"));
     * ```
     * @example
     * ```ts
     * import { createServer } from "node:https";
     *
     * const server = createServer({ key: "...", cert: "..." });
     * server.listen({ port: 0, host: "127.0.0.1" }, () => console.log(server.address()));
     * ```
     * @since 0.0.0-alpha.2
     */
    listen(port?: number, hostname?: string, listeningListener?: () => void): this;
    /** Start listening on `port` with optional listener. @since 0.0.0-alpha.2 */
    listen(port?: number, listeningListener?: () => void): this;
    /** Start listening using explicit options. @since 0.0.0-alpha.2 */
    listen(
      options: { port?: number; host?: string; backlog?: number; path?: string },
      listeningListener?: () => void,
    ): this;
    /**
     * Stop accepting new connections and close once active requests finish.
     *
     * @example
     * ```ts
     * import { createServer } from "node:https";
     *
     * const server = createServer({ key: "...", cert: "..." }).listen(0);
     * server.close(() => console.log("stopped"));
     * ```
     * @since 0.0.0-alpha.2
     */
    close(callback?: (err?: Error) => void): this;
    /**
     * Immediately close all HTTP connections, leaving upgraded sockets open.
     *
     * @example
     * ```ts
     * import { createServer } from "node:https";
     *
     * const server = createServer({ key: "...", cert: "..." }).listen(0);
     * server.closeAllConnections();
     * ```
     * @since 0.0.0-alpha.2
     */
    closeAllConnections(): void;
    /**
     * Close all idle keep-alive sockets.
     *
     * @example
     * ```ts
     * import { createServer } from "node:https";
     *
     * const server = createServer({ key: "...", cert: "..." }).listen(0);
     * server.closeIdleConnections();
     * ```
     * @since 0.0.0-alpha.2
     */
    closeIdleConnections(): void;
    /**
     * Set default socket inactivity timeout.
     *
     * @example
     * ```ts
     * import { createServer } from "node:https";
     *
     * const server = createServer({ key: "...", cert: "..." });
     * server.setTimeout(30_000, () => console.log("timeout"));
     * ```
     * @since 0.0.0-alpha.2
     */
    setTimeout(msecs?: number, callback?: () => void): this;
    /**
     * Replace the server's default TLS credentials and options.
     *
     * @example
     * ```ts
     * import { createServer } from "node:https";
     *
     * const server = createServer({ key: "...", cert: "..." });
     * server.setSecureContext({ key: "...", cert: "..." });
     * ```
     * @since 0.0.0-alpha.2
     */
    setSecureContext(options: import("node:tls").SecureContextOptions): void;
    /**
     * Register an SNI hostname-specific `SecureContextOptions`.
     *
     * @example
     * ```ts
     * import { createServer } from "node:https";
     *
     * const server = createServer({ key: "...", cert: "..." });
     * server.addContext("api.example.com", { key: "...", cert: "..." });
     * ```
     * @since 0.0.0-alpha.2
     */
    addContext(hostname: string, context: import("node:tls").SecureContextOptions): void;
    /**
     * Return bound local address metadata or `null`.
     *
     * @example
     * ```ts
     * import { createServer } from "node:https";
     *
     * const server = createServer({ key: "...", cert: "..." }).listen(0, "127.0.0.1", () => {
     *   console.log(server.address());
     *   server.close();
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    address(): { address: string; family: string; port: number } | string | null;
    /**
     * Keep the event loop active while listening.
     *
     * @example
     * ```ts
     * import { createServer } from "node:https";
     *
     * const server = createServer({ key: "...", cert: "..." }).listen(0);
     * server.unref().ref();
     * ```
     * @since 0.0.0-alpha.2
     */
    ref(): this;
    /**
     * Allow the event loop to exit if the server is the only active handle.
     *
     * @example
     * ```ts
     * import { createServer } from "node:https";
     *
     * const server = createServer({ key: "...", cert: "..." }).listen(0);
     * server.unref();
     * ```
     * @since 0.0.0-alpha.2
     */
    unref(): this;
    /**
     * Register an event listener.
     *
     * @example
     * ```ts
     * import { createServer } from "node:https";
     *
     * const server = createServer({ key: "...", cert: "..." });
     * server.on("request", (_req, res) => res.end("ok"));
     * ```
     * @since 0.0.0-alpha.2
     */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register a one-time event listener.
     *
     * @example
     * ```ts
     * import { createServer } from "node:https";
     *
     * const server = createServer({ key: "...", cert: "..." }).listen(0);
     * server.once("listening", () => console.log("HTTPS ready"));
     * ```
     * @since 0.0.0-alpha.2
     */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove an event listener.
     *
     * @example
     * ```ts
     * import { createServer } from "node:https";
     *
     * const server = createServer({ key: "...", cert: "..." });
     * const onErr = (err: Error) => console.error(err);
     * server.on("error", onErr).off("error", onErr);
     * ```
     * @since 0.0.0-alpha.2
     */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Synchronously emit an event.
     *
     * @example
     * ```ts
     * import { createServer } from "node:https";
     *
     * const server = createServer({ key: "...", cert: "..." });
     * server.on("close", () => console.log("closed"));
     * server.emit("close");
     * ```
     * @since 0.0.0-alpha.2
     */
    emit(eventName: string | symbol, ...args: any[]): boolean;
    /**
     * Close the server asynchronously when disposed via `await using`.
     *
     * @example
     * ```ts
     * import { createServer } from "node:https";
     *
     * {
     *   await using server = createServer({ key: "...", cert: "..." }).listen(0, "127.0.0.1");
     *   console.log(server.address());
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * Default global HTTPS `Agent` used when no custom `agent` is supplied.
   *
   * @since 0.0.0-alpha.2
   */
  export const globalAgent: Agent;

  /**
   * Create a new HTTPS `Server`.
   *
   * @param options TLS certificates and HTTP server configuration.
   * @param requestListener Optional `"request"` event listener.
   * @returns New HTTPS `Server`.
   * @example
   * ```ts
   * import { createServer } from "node:https";
   *
   * const server = createServer({ key: "...", cert: "..." }, (_req, res) => {
   *   res.writeHead(200);
   *   res.end("secure ok\n");
   * });
   * server.listen(0, "127.0.0.1");
   * ```
   * @example
   * ```ts
   * import { createServer } from "node:https";
   *
   * const server = createServer((_req, res) => res.end("ok"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function createServer(
    options: ServerOptions,
    requestListener?: RequestListener,
  ): Server;
  /**
   * Create a new HTTPS `Server` with an optional `"request"` listener.
   *
   * @param requestListener Optional `"request"` event listener.
   * @returns New HTTPS `Server`.
   * @since 0.0.0-alpha.2
   */
  export function createServer(requestListener?: RequestListener): Server;

  /**
   * Initiate an HTTPS request using `options`.
   *
   * @param options Request options or URL string.
   * @param callback Optional `"response"` listener.
   * @returns Outgoing `ClientRequest`.
   * @example
   * ```ts
   * import { request } from "node:https";
   *
   * const req = request({ hostname: "example.com", port: 443, path: "/api", method: "POST" }, (res) => {
   *   console.log(res.statusCode);
   *   res.resume();
   * });
   * req.end('{"hello":"world"}');
   * ```
   * @example
   * ```ts
   * import { request } from "node:https";
   *
   * const req = request("https://example.com/status", { method: "HEAD" }, (res) => {
   *   console.log(res.headers);
   * });
   * req.end();
   * ```
   * @since 0.0.0-alpha.2
   */
  export function request(
    options: RequestOptions | string | import("node:url").URL,
    callback?: (res: import("node:http").IncomingMessage) => void,
  ): import("node:http").ClientRequest;
  /**
   * Initiate an HTTPS request to `url` with explicit `options`.
   *
   * @param url Target URL string or `URL`.
   * @param options Request options merged over `url`.
   * @param callback Optional `"response"` listener.
   * @returns Outgoing `ClientRequest`.
   * @since 0.0.0-alpha.2
   */
  export function request(
    url: string | import("node:url").URL,
    options: RequestOptions,
    callback?: (res: import("node:http").IncomingMessage) => void,
  ): import("node:http").ClientRequest;

  /**
   * Convenience wrapper around `request()` that forces method `"GET"` and
   * automatically calls `.end()`.
   *
   * @param options Request options or URL string.
   * @param callback Optional `"response"` listener.
   * @returns Outgoing `ClientRequest`.
   * @example
   * ```ts
   * import { get } from "node:https";
   *
   * get("https://example.com/", (res) => {
   *   console.log(res.statusCode);
   *   res.resume();
   * });
   * ```
   * @example
   * ```ts
   * import { get } from "node:https";
   *
   * get("https://example.com/json", { rejectUnauthorized: true }, (res) => {
   *   res.setEncoding("utf8");
   *   res.on("data", (chunk) => console.log(chunk));
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function get(
    options: RequestOptions | string | import("node:url").URL,
    callback?: (res: import("node:http").IncomingMessage) => void,
  ): import("node:http").ClientRequest;
  /**
   * Convenience `"GET"` request to `url` with explicit `options`.
   *
   * @param url Target URL string or `URL`.
   * @param options Request options merged over `url`.
   * @param callback Optional `"response"` listener.
   * @returns Outgoing `ClientRequest`.
   * @since 0.0.0-alpha.2
   */
  export function get(
    url: string | import("node:url").URL,
    options: RequestOptions,
    callback?: (res: import("node:http").IncomingMessage) => void,
  ): import("node:http").ClientRequest;

  /**
   * Default export mirroring `node:https` named exports.
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    /** `Agent` constructor. @since 0.0.0-alpha.2 */
    Agent: typeof Agent;
    /** `Server` constructor. @since 0.0.0-alpha.2 */
    Server: typeof Server;
    /** Create an HTTPS server. @since 0.0.0-alpha.2 */
    createServer: typeof createServer;
    /** Issue an HTTPS GET request. @since 0.0.0-alpha.2 */
    get: typeof get;
    /** Default global HTTPS `Agent`. @since 0.0.0-alpha.2 */
    readonly globalAgent: Agent;
    /** Issue an HTTPS request. @since 0.0.0-alpha.2 */
    request: typeof request;
  };
  /**
   * Default export object providing the `node:https` API.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
