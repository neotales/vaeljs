/**
 * Node-compatible HTTP/1.1 client and server APIs (`node:http`).
 *
 * Available in `vjs` only (not available in `vjs-lite`). Enabled by default
 * unless `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import { createServer } from "node:http";
 *
 * const server = createServer((req, res) => {
 *   res.writeHead(200, { "content-type": "text/plain" });
 *   res.end("ok");
 * });
 * server.listen(0, "127.0.0.1");
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:http" {
  /**
   * Parsed HTTP header map for incoming requests and responses.
   *
   * @since 0.0.0-alpha.2
   */
  export type IncomingHttpHeaders = Record<string, string | string[] | undefined>;

  /**
   * Value accepted for an outgoing HTTP header.
   *
   * @since 0.0.0-alpha.2
   */
  export type OutgoingHttpHeader = number | string | readonly string[];

  /**
   * Outgoing HTTP header dictionary keyed by header name.
   *
   * @since 0.0.0-alpha.2
   */
  export type OutgoingHttpHeaders = Record<string, OutgoingHttpHeader | undefined>;

  /**
   * Minimal abort-signal contract accepted by HTTP request and server options.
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
     * import type { AbortSignalLike } from "node:http";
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
     * import type { AbortSignalLike } from "node:http";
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
   * Callback invoked for each incoming HTTP request on a `Server`.
   *
   * @since 0.0.0-alpha.2
   */
  export type RequestListener = (req: IncomingMessage, res: ServerResponse) => void;

  /**
   * Options accepted by `new Agent(options)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AgentOptions {
    /** Reuse idle TCP connections across requests (default `false`). @since 0.0.0-alpha.2 */
    keepAlive?: boolean;
    /** Keep-alive probe initial delay in milliseconds. @since 0.0.0-alpha.2 */
    keepAliveMsecs?: number;
    /** Maximum concurrent sockets per host (default `Infinity`). @since 0.0.0-alpha.2 */
    maxSockets?: number;
    /** Maximum total concurrent sockets across all hosts. @since 0.0.0-alpha.2 */
    maxTotalSockets?: number;
    /** Maximum idle sockets kept open per host when `keepAlive` is enabled. @since 0.0.0-alpha.2 */
    maxFreeSockets?: number;
    /** Default socket timeout in milliseconds. @since 0.0.0-alpha.2 */
    timeout?: number;
    /** Scheduling strategy for idle socket reuse (`"fifo"` or `"lifo"`). @since 0.0.0-alpha.2 */
    scheduling?: "fifo" | "lifo";
  }

  /**
   * Options accepted by `request()`, `get()`, and `new ClientRequest()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface RequestOptions {
    /** URL protocol scheme (`"http:"`). @since 0.0.0-alpha.2 */
    protocol?: string | null;
    /** Target host or IP address. @since 0.0.0-alpha.2 */
    host?: string | null;
    /** Target hostname (preferred over `host`). @since 0.0.0-alpha.2 */
    hostname?: string | null;
    /** IP address family (`4` or `6`). @since 0.0.0-alpha.2 */
    family?: number;
    /** Target TCP port. @since 0.0.0-alpha.2 */
    port?: number | string | null;
    /** Local interface IP to bind for outgoing sockets. @since 0.0.0-alpha.2 */
    localAddress?: string;
    /** Unix domain socket path. @since 0.0.0-alpha.2 */
    socketPath?: string;
    /** HTTP method (`"GET"`, `"POST"`, etc.). @since 0.0.0-alpha.2 */
    method?: string;
    /** Request path and query string (default `"/"`). @since 0.0.0-alpha.2 */
    path?: string | null;
    /** Outgoing HTTP headers. @since 0.0.0-alpha.2 */
    headers?: OutgoingHttpHeaders;
    /** Basic authentication `"user:password"` string. @since 0.0.0-alpha.2 */
    auth?: string | null;
    /** Connection-pooling `Agent`, or `false` to bypass pooling. @since 0.0.0-alpha.2 */
    agent?: Agent | boolean;
    /** Socket inactivity timeout in milliseconds. @since 0.0.0-alpha.2 */
    timeout?: number;
    /** Optional abort signal cancelling the in-flight request. @since 0.0.0-alpha.2 */
    signal?: AbortSignalLike;
    /** Set the `Host` header automatically (default `true`). @since 0.0.0-alpha.2 */
    setHost?: boolean;
  }

  /**
   * Options accepted by `createServer()` and `new Server()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ServerOptions {
    /** Custom `IncomingMessage` subclass constructor. @since 0.0.0-alpha.2 */
    IncomingMessage?: typeof IncomingMessage;
    /** Custom `ServerResponse` subclass constructor. @since 0.0.0-alpha.2 */
    ServerResponse?: typeof ServerResponse;
    /** Keep-alive idle socket timeout in milliseconds (default `5000`). @since 0.0.0-alpha.2 */
    keepAliveTimeout?: number;
    /** Maximum milliseconds to receive complete request headers. @since 0.0.0-alpha.2 */
    headersTimeout?: number;
    /** Maximum milliseconds for an entire incoming request. @since 0.0.0-alpha.2 */
    requestTimeout?: number;
    /** Maximum HTTP header block size in bytes. @since 0.0.0-alpha.2 */
    maxHeaderSize?: number;
    /** Reject requests missing a `Host` header on HTTP/1.1. @since 0.0.0-alpha.2 */
    requireHostHeader?: boolean;
    /** Disable Nagle's algorithm (`TCP_NODELAY`). @since 0.0.0-alpha.2 */
    noDelay?: boolean;
    /** Enable TCP keep-alive probes. @since 0.0.0-alpha.2 */
    keepAlive?: boolean;
    /** Initial TCP keep-alive delay in milliseconds. @since 0.0.0-alpha.2 */
    keepAliveInitialDelay?: number;
  }

  /**
   * Connection-pooling agent managing client HTTP sockets.
   *
   * @since 0.0.0-alpha.2
   */
  export class Agent {
    /** Scheduling strategy for idle socket reuse (`"fifo"` or `"lifo"`, default `"lifo"`). @since 0.0.0-alpha.2 */
    scheduling: "fifo" | "lifo";
    /** Maximum concurrent sockets per host key. @since 0.0.0-alpha.2 */
    maxSockets: number;
    /** Maximum total concurrent sockets across all hosts. @since 0.0.0-alpha.2 */
    maxTotalSockets: number;
    /** Maximum idle keep-alive sockets retained per host key. @since 0.0.0-alpha.2 */
    maxFreeSockets: number;
    /** Active sockets keyed by `getName()` destination string. @since 0.0.0-alpha.2 */
    readonly sockets: Record<string, unknown[]>;
    /** Idle keep-alive sockets keyed by `getName()` destination string. @since 0.0.0-alpha.2 */
    readonly freeSockets: Record<string, unknown[]>;
    /** Queued pending requests keyed by `getName()` destination string. @since 0.0.0-alpha.2 */
    readonly requests: Record<string, ClientRequest[]>;

    /**
     * Construct a new HTTP `Agent`.
     *
     * @param options Optional connection pooling and keep-alive settings.
     * @example
     * ```ts
     * import { Agent, request } from "node:http";
     *
     * const agent = new Agent({ keepAlive: true, maxSockets: 10 });
     * const req = request("http://127.0.0.1:8080/health", { agent }, (res) => {
     *   res.resume();
     * });
     * req.end();
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(options?: AgentOptions);

    /**
     * Destroy all sockets currently managed by this agent.
     *
     * @example
     * ```ts
     * import { Agent } from "node:http";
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
     * import { Agent } from "node:http";
     *
     * const agent = new Agent();
     * console.log(agent.getName({ host: "localhost", port: 8080 }));
     * ```
     * @since 0.0.0-alpha.2
     */
    getName(options?: RequestOptions): string;
  }

  /**
   * Readable stream representing an inbound HTTP server request or client response.
   *
   * @since 0.0.0-alpha.2
   */
  export class IncomingMessage {
    /** `true` if the message was aborted before completion. @since 0.0.0-alpha.2 */
    readonly aborted: boolean;
    /** `true` once the complete HTTP message has been received. @since 0.0.0-alpha.2 */
    readonly complete: boolean;
    /** Parsed lowercased request/response headers. @since 0.0.0-alpha.2 */
    readonly headers: IncomingHttpHeaders;
    /** Parsed headers with every key mapped to an array of values. @since 0.0.0-alpha.2 */
    readonly headersDistinct: Record<string, string[]>;
    /** HTTP protocol version string (for example `"1.1"`). @since 0.0.0-alpha.2 */
    readonly httpVersion: string;
    /** HTTP major version number. @since 0.0.0-alpha.2 */
    readonly httpVersionMajor: number;
    /** HTTP minor version number. @since 0.0.0-alpha.2 */
    readonly httpVersionMinor: number;
    /** HTTP request method (`"GET"`, `"POST"`, etc.) on server requests. @since 0.0.0-alpha.2 */
    method?: string;
    /** Raw alternating `[name, value, ...]` header array in wire order. @since 0.0.0-alpha.2 */
    readonly rawHeaders: string[];
    /** Raw alternating `[name, value, ...]` trailer array. @since 0.0.0-alpha.2 */
    readonly rawTrailers: string[];
    /** Underlying connection socket. @since 0.0.0-alpha.2 */
    readonly socket: unknown;
    /** HTTP response status code (for client responses). @since 0.0.0-alpha.2 */
    statusCode?: number;
    /** HTTP response status reason phrase (for client responses). @since 0.0.0-alpha.2 */
    statusMessage?: string;
    /** Parsed HTTP trailers received after the body. @since 0.0.0-alpha.2 */
    readonly trailers: Record<string, string | undefined>;
    /** Parsed HTTP trailers with array values. @since 0.0.0-alpha.2 */
    readonly trailersDistinct: Record<string, string[]>;
    /** `true` on an HTTP/1 request passed to a server's `"upgrade"` listener. */
    readonly upgrade?: boolean;
    /** Request URL path and query string on server requests. @since 0.0.0-alpha.2 */
    url?: string;
    /** Whether the stream is currently readable. @since 0.0.0-alpha.2 */
    readonly readable: boolean;
    /** Whether `"end"` has been emitted. @since 0.0.0-alpha.2 */
    readonly readableEnded: boolean;
    /** Whether `destroy()` has been called. @since 0.0.0-alpha.2 */
    readonly destroyed: boolean;

    /**
     * Construct an `IncomingMessage`.
     *
     * @param socket Underlying socket object.
     * @example
     * ```ts
     * import { IncomingMessage } from "node:http";
     * import { Socket } from "node:net";
     *
     * const msg = new IncomingMessage(new Socket());
     * console.log(msg.httpVersion);
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(socket: unknown);

    /**
     * Set inactivity timeout on the underlying socket.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((req, res) => {
     *   req.setTimeout(5000, () => res.destroy());
     *   res.end("ok");
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    setTimeout(msecs: number, callback?: () => void): this;
    /**
     * Set character encoding for emitted `"data"` chunks.
     *
     * @example
     * ```ts
     * import { get } from "node:http";
     *
     * get("http://127.0.0.1:8080/", (res) => {
     *   res.setEncoding("utf8");
     *   res.on("data", (chunk) => console.log(chunk));
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    setEncoding(encoding: string): this;
    /**
     * Pull buffered body chunks.
     *
     * @example
     * ```ts
     * import { get } from "node:http";
     *
     * get("http://127.0.0.1:8080/", (res) => {
     *   res.on("readable", () => {
     *     console.log(res.read());
     *   });
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    read(size?: number): any;
    /**
     * Pause `"data"` event emission.
     *
     * @example
     * ```ts
     * import { get } from "node:http";
     *
     * get("http://127.0.0.1:8080/", (res) => {
     *   res.pause();
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    pause(): this;
    /**
     * Resume `"data"` event emission.
     *
     * @example
     * ```ts
     * import { get } from "node:http";
     *
     * get("http://127.0.0.1:8080/", (res) => {
     *   res.resume(); // Drain response body
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    resume(): this;
    /**
     * Destroy the message stream.
     *
     * @example
     * ```ts
     * import { get } from "node:http";
     *
     * get("http://127.0.0.1:8080/", (res) => {
     *   res.destroy();
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    destroy(error?: Error): this;
    /**
     * Pipe body chunks into `destination`.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((req, res) => {
     *   req.pipe(res);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    pipe<T extends { write(chunk: any, ...args: any[]): any; end(...args: any[]): any }>(
      destination: T,
      options?: { end?: boolean },
    ): T;
    /**
     * Register an event listener.
     *
     * @example
     * ```ts
     * import { get } from "node:http";
     *
     * get("http://127.0.0.1:8080/", (res) => {
     *   res.on("data", (chunk) => console.log(chunk));
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register a one-time event listener.
     *
     * @example
     * ```ts
     * import { get } from "node:http";
     *
     * get("http://127.0.0.1:8080/", (res) => {
     *   res.once("end", () => console.log("complete"));
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove an event listener.
     *
     * @example
     * ```ts
     * import { get } from "node:http";
     *
     * get("http://127.0.0.1:8080/", (res) => {
     *   const onData = (chunk: unknown) => console.log(chunk);
     *   res.on("data", onData).off("data", onData);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Synchronously emit an event.
     *
     * @example
     * ```ts
     * import { IncomingMessage } from "node:http";
     * import { Socket } from "node:net";
     *
     * const msg = new IncomingMessage(new Socket());
     * msg.on("close", () => console.log("closed"));
     * msg.emit("close");
     * ```
     * @since 0.0.0-alpha.2
     */
    emit(eventName: string | symbol, ...args: any[]): boolean;
    /**
     * Iterate asynchronously over body chunks.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer(async (req, res) => {
     *   let body = "";
     *   for await (const chunk of req) body += chunk;
     *   res.end(body);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncIterator](): AsyncIterableIterator<any>;
  }

  /**
   * Base class shared conceptually by `ClientRequest` and `ServerResponse` for
   * managing outgoing HTTP headers and body streams.
   *
   * @since 0.0.0-alpha.2
   */
  export class OutgoingMessage {
    /** `true` once HTTP headers have been flushed to the wire. @since 0.0.0-alpha.2 */
    readonly headersSent: boolean;
    /** Automatically emit a `Date` response header (default `true`). @since 0.0.0-alpha.2 */
    sendDate: boolean;
    /** Associated `IncomingMessage`, when applicable. @since 0.0.0-alpha.2 */
    readonly req?: IncomingMessage;
    /** Whether the stream is currently writable. @since 0.0.0-alpha.2 */
    readonly writable: boolean;
    /** Whether `end()` has been called. @since 0.0.0-alpha.2 */
    readonly writableEnded: boolean;
    /** Whether `"finish"` has been emitted. @since 0.0.0-alpha.2 */
    readonly writableFinished: boolean;
    /** Whether `destroy()` has been called. @since 0.0.0-alpha.2 */
    readonly destroyed: boolean;
    /** Whether `"close"` has been emitted. @since 0.0.0-alpha.2 */
    readonly closed: boolean;
    /** Error passed to `destroy(err)`, or `null`. @since 0.0.0-alpha.2 */
    readonly errored: Error | null;

    /**
     * Construct an `OutgoingMessage`.
     *
     * @example
     * ```ts
     * import { OutgoingMessage } from "node:http";
     *
     * const msg = new OutgoingMessage();
     * msg.setHeader("x-powered-by", "vaeljs");
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor();

    /**
     * Append `value` to an existing outgoing header `name`.
     *
     * @example
     * ```ts
     * import { OutgoingMessage } from "node:http";
     *
     * const msg = new OutgoingMessage();
     * msg.appendHeader("set-cookie", "a=1");
     * msg.appendHeader("set-cookie", "b=2");
     * ```
     * @since 0.0.0-alpha.2
     */
    appendHeader(name: string, value: OutgoingHttpHeader): this;
    /**
     * Flush queued outgoing HTTP headers immediately.
     *
     * @example
     * ```ts
     * import { OutgoingMessage } from "node:http";
     *
     * const msg = new OutgoingMessage();
     * msg.setHeader("content-type", "text/plain");
     * msg.flushHeaders();
     * ```
     * @since 0.0.0-alpha.2
     */
    flushHeaders(): void;
    /**
     * Retrieve the current value of outgoing header `name`.
     *
     * @example
     * ```ts
     * import { OutgoingMessage } from "node:http";
     *
     * const msg = new OutgoingMessage();
     * msg.setHeader("content-type", "application/json");
     * console.log(msg.getHeader("content-type"));
     * ```
     * @since 0.0.0-alpha.2
     */
    getHeader(name: string): OutgoingHttpHeader | undefined;
    /**
     * Return lowercased names of all queued outgoing headers.
     *
     * @example
     * ```ts
     * import { OutgoingMessage } from "node:http";
     *
     * const msg = new OutgoingMessage();
     * msg.setHeader("X-Request-Id", "1");
     * console.log(msg.getHeaderNames()); // ["x-request-id"]
     * ```
     * @since 0.0.0-alpha.2
     */
    getHeaderNames(): string[];
    /**
     * Return a shallow copy of all queued outgoing headers.
     *
     * @example
     * ```ts
     * import { OutgoingMessage } from "node:http";
     *
     * const msg = new OutgoingMessage();
     * msg.setHeader("x-env", "prod");
     * console.log(msg.getHeaders());
     * ```
     * @since 0.0.0-alpha.2
     */
    getHeaders(): OutgoingHttpHeaders;
    /**
     * Return `true` if outgoing header `name` has been set.
     *
     * @example
     * ```ts
     * import { OutgoingMessage } from "node:http";
     *
     * const msg = new OutgoingMessage();
     * msg.setHeader("accept", "application/json");
     * console.log(msg.hasHeader("accept")); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    hasHeader(name: string): boolean;
    /**
     * Delete outgoing header `name` before headers are sent.
     *
     * @example
     * ```ts
     * import { OutgoingMessage } from "node:http";
     *
     * const msg = new OutgoingMessage();
     * msg.setHeader("x-temp", "1");
     * msg.removeHeader("x-temp");
     * ```
     * @since 0.0.0-alpha.2
     */
    removeHeader(name: string): void;
    /**
     * Set or overwrite outgoing header `name`.
     *
     * @example
     * ```ts
     * import { OutgoingMessage } from "node:http";
     *
     * const msg = new OutgoingMessage();
     * msg.setHeader("cache-control", "no-store");
     * ```
     * @since 0.0.0-alpha.2
     */
    setHeader(name: string, value: OutgoingHttpHeader): this;
    /**
     * Set socket inactivity timeout in milliseconds.
     *
     * @example
     * ```ts
     * import { OutgoingMessage } from "node:http";
     *
     * const msg = new OutgoingMessage();
     * msg.setTimeout(5000, () => msg.destroy());
     * ```
     * @since 0.0.0-alpha.2
     */
    setTimeout(msecs: number, callback?: () => void): this;
    /**
     * Add trailing HTTP headers sent after the chunked body.
     *
     * @example
     * ```ts
     * import { OutgoingMessage } from "node:http";
     *
     * const msg = new OutgoingMessage();
     * msg.write("chunk");
     * msg.addTrailers({ "Content-MD5": "abc123==" });
     * msg.end();
     * ```
     * @since 0.0.0-alpha.2
     */
    addTrailers(headers: OutgoingHttpHeaders | ReadonlyArray<readonly [string, string]>): void;
    /**
     * Write a body chunk.
     *
     * @example
     * ```ts
     * import { OutgoingMessage } from "node:http";
     *
     * const msg = new OutgoingMessage();
     * msg.write("hello ");
     * ```
     * @example
     * ```ts
     * import { OutgoingMessage } from "node:http";
     *
     * const msg = new OutgoingMessage();
     * msg.write("world", "utf8", () => console.log("written"));
     * ```
     * @since 0.0.0-alpha.2
     */
    write(chunk: string | Uint8Array, callback?: (error?: Error | null) => void): boolean;
    /** Write a string body chunk with explicit encoding. @since 0.0.0-alpha.2 */
    write(chunk: string, encoding: string, callback?: (error?: Error | null) => void): boolean;
    /**
     * Finish writing the HTTP message.
     *
     * @example
     * ```ts
     * import { OutgoingMessage } from "node:http";
     *
     * const msg = new OutgoingMessage();
     * msg.end();
     * ```
     * @example
     * ```ts
     * import { OutgoingMessage } from "node:http";
     *
     * const msg = new OutgoingMessage();
     * msg.end("done\n", "utf8", () => console.log("finished"));
     * ```
     * @since 0.0.0-alpha.2
     */
    end(callback?: () => void): this;
    /** Write a final chunk and finish the HTTP message. @since 0.0.0-alpha.2 */
    end(chunk: string | Uint8Array, callback?: () => void): this;
    /** Write a final string chunk with encoding and finish the HTTP message. @since 0.0.0-alpha.2 */
    end(chunk: string, encoding: string, callback?: () => void): this;
    /**
     * Buffer subsequent writes in memory.
     *
     * @example
     * ```ts
     * import { OutgoingMessage } from "node:http";
     *
     * const msg = new OutgoingMessage();
     * msg.cork();
     * msg.write("part-1");
     * msg.write("part-2");
     * msg.uncork();
     * ```
     * @since 0.0.0-alpha.2
     */
    cork(): void;
    /**
     * Flush buffered writes.
     *
     * @example
     * ```ts
     * import { OutgoingMessage } from "node:http";
     *
     * const msg = new OutgoingMessage();
     * msg.cork();
     * msg.write("buffered");
     * msg.uncork();
     * ```
     * @since 0.0.0-alpha.2
     */
    uncork(): void;
    /**
     * Destroy the outgoing message stream.
     *
     * @example
     * ```ts
     * import { OutgoingMessage } from "node:http";
     *
     * const msg = new OutgoingMessage();
     * msg.destroy();
     * ```
     * @since 0.0.0-alpha.2
     */
    destroy(error?: Error): this;
    /**
     * Register an event listener.
     *
     * @example
     * ```ts
     * import { OutgoingMessage } from "node:http";
     *
     * const msg = new OutgoingMessage();
     * msg.on("finish", () => console.log("sent"));
     * ```
     * @since 0.0.0-alpha.2
     */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register a one-time event listener.
     *
     * @example
     * ```ts
     * import { OutgoingMessage } from "node:http";
     *
     * const msg = new OutgoingMessage();
     * msg.once("close", () => console.log("closed"));
     * ```
     * @since 0.0.0-alpha.2
     */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove an event listener.
     *
     * @example
     * ```ts
     * import { OutgoingMessage } from "node:http";
     *
     * const msg = new OutgoingMessage();
     * const onDrain = () => {};
     * msg.on("drain", onDrain).off("drain", onDrain);
     * ```
     * @since 0.0.0-alpha.2
     */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Synchronously emit an event.
     *
     * @example
     * ```ts
     * import { OutgoingMessage } from "node:http";
     *
     * const msg = new OutgoingMessage();
     * msg.on("drain", () => console.log("drained"));
     * msg.emit("drain");
     * ```
     * @since 0.0.0-alpha.2
     */
    emit(eventName: string | symbol, ...args: any[]): boolean;
  }

  /**
   * Writable server response object passed as the second argument to `RequestListener`.
   *
   * @since 0.0.0-alpha.2
   */
  export class ServerResponse {
    /** HTTP status code (default `200`). @since 0.0.0-alpha.2 */
    statusCode: number;
    /** HTTP status reason phrase. @since 0.0.0-alpha.2 */
    statusMessage: string;
    /** Associated incoming request. @since 0.0.0-alpha.2 */
    readonly req: IncomingMessage;
    /** `true` once response headers have been sent. @since 0.0.0-alpha.2 */
    readonly headersSent: boolean;
    /** Automatically include a `Date` header (default `true`). @since 0.0.0-alpha.2 */
    sendDate: boolean;
    /** Enforce strict `Content-Length` byte counting. @since 0.0.0-alpha.2 */
    strictContentLength: boolean;
    /** Whether the response stream is writable. @since 0.0.0-alpha.2 */
    readonly writable: boolean;
    /** Whether `end()` has been called. @since 0.0.0-alpha.2 */
    readonly writableEnded: boolean;
    /** Whether `"finish"` has been emitted. @since 0.0.0-alpha.2 */
    readonly writableFinished: boolean;
    /** Whether `destroy()` has been called. @since 0.0.0-alpha.2 */
    readonly destroyed: boolean;

    /**
     * Construct a `ServerResponse` bound to `req`.
     *
     * @param req Associated `IncomingMessage`.
     * @example
     * ```ts
     * import { IncomingMessage, ServerResponse } from "node:http";
     * import { Socket } from "node:net";
     *
     * const req = new IncomingMessage(new Socket());
     * const res = new ServerResponse(req);
     * console.log(res.statusCode); // 200
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(req: IncomingMessage);

    /**
     * Write status code, optional reason message, and response headers.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((_req, res) => {
     *   res.writeHead(201, "Created", { "content-type": "application/json" });
     *   res.end('{"created":true}');
     * });
     * ```
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((_req, res) => {
     *   res.writeHead(200, { "content-type": "text/plain" });
     *   res.end("ok");
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    writeHead(
      statusCode: number,
      statusMessage?: string,
      headers?: OutgoingHttpHeaders | ReadonlyArray<string>,
    ): this;
    /** Write status code and response headers. @since 0.0.0-alpha.2 */
    writeHead(
      statusCode: number,
      headers?: OutgoingHttpHeaders | ReadonlyArray<string>,
    ): this;
    /**
     * Send an HTTP `100 Continue` interim response.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * const server = createServer();
     * server.on("checkContinue", (_req, res) => {
     *   res.writeContinue(() => res.end("accepted"));
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    writeContinue(callback?: () => void): void;
    /**
     * Send an HTTP `103 Early Hints` interim response.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((_req, res) => {
     *   res.writeEarlyHints({ link: "</style.css>; rel=preload; as=style" });
     *   res.end("<html></html>");
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    writeEarlyHints(hints: Record<string, string | string[]>, callback?: () => void): void;
    /**
     * Send an HTTP `102 Processing` interim response.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((_req, res) => {
     *   res.writeProcessing();
     *   res.end("done");
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    writeProcessing(): void;
    /**
     * Append `value` to an existing response header `name`.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((_req, res) => {
     *   res.appendHeader("vary", "Origin");
     *   res.appendHeader("vary", "Accept-Encoding");
     *   res.end("ok");
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    appendHeader(name: string, value: OutgoingHttpHeader): this;
    /**
     * Flush queued response headers immediately.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((_req, res) => {
     *   res.setHeader("content-type", "text/event-stream");
     *   res.flushHeaders();
     *   res.end("data: hi\n\n");
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    flushHeaders(): void;
    /**
     * Retrieve response header `name`.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((_req, res) => {
     *   res.setHeader("x-id", "42");
     *   console.log(res.getHeader("x-id"));
     *   res.end();
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    getHeader(name: string): OutgoingHttpHeader | undefined;
    /**
     * Return lowercased names of all queued response headers.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((_req, res) => {
     *   res.setHeader("Content-Type", "text/plain");
     *   console.log(res.getHeaderNames());
     *   res.end();
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    getHeaderNames(): string[];
    /**
     * Return a shallow copy of all queued response headers.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((_req, res) => {
     *   res.setHeader("x-ok", "1");
     *   console.log(res.getHeaders());
     *   res.end();
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    getHeaders(): OutgoingHttpHeaders;
    /**
     * Return `true` if response header `name` has been set.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((_req, res) => {
     *   if (!res.hasHeader("content-type")) res.setHeader("content-type", "text/plain");
     *   res.end("ok");
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    hasHeader(name: string): boolean;
    /**
     * Delete response header `name`.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((_req, res) => {
     *   res.setHeader("x-debug", "1");
     *   res.removeHeader("x-debug");
     *   res.end("ok");
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    removeHeader(name: string): void;
    /**
     * Set or overwrite response header `name`.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((_req, res) => {
     *   res.setHeader("content-type", "application/json");
     *   res.end('{"ok":true}');
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    setHeader(name: string, value: OutgoingHttpHeader): this;
    /**
     * Add trailing response headers.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((_req, res) => {
     *   res.writeHead(200, { Trailer: "X-Checksum" });
     *   res.write("payload");
     *   res.addTrailers({ "X-Checksum": "deadbeef" });
     *   res.end();
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    addTrailers(headers: OutgoingHttpHeaders | ReadonlyArray<readonly [string, string]>): void;
    /**
     * Set socket inactivity timeout in milliseconds.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((_req, res) => {
     *   res.setTimeout(5000, () => res.destroy());
     *   res.end("ok");
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    setTimeout(msecs: number, callback?: () => void): this;
    /**
     * Write a response body chunk.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((_req, res) => {
     *   res.write("line 1\n");
     *   res.end("line 2\n");
     * });
     * ```
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((_req, res) => {
     *   res.write("chunk", "utf8", () => res.end());
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    write(chunk: string | Uint8Array, callback?: (error?: Error | null) => void): boolean;
    /** Write a response string chunk with explicit encoding. @since 0.0.0-alpha.2 */
    write(chunk: string, encoding: string, callback?: (error?: Error | null) => void): boolean;
    /**
     * Finish sending the HTTP response.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((_req, res) => {
     *   res.statusCode = 204;
     *   res.end();
     * });
     * ```
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((_req, res) => {
     *   res.end("hello\n", "utf8", () => console.log("response sent"));
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    end(callback?: () => void): this;
    /** Write a final chunk and finish the HTTP response. @since 0.0.0-alpha.2 */
    end(chunk: string | Uint8Array, callback?: () => void): this;
    /** Write a final string chunk with encoding and finish the HTTP response. @since 0.0.0-alpha.2 */
    end(chunk: string, encoding: string, callback?: () => void): this;
    /**
     * Buffer subsequent response writes.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((_req, res) => {
     *   res.cork();
     *   res.write("a");
     *   res.write("b");
     *   res.uncork();
     *   res.end();
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    cork(): void;
    /**
     * Flush buffered response writes.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((_req, res) => {
     *   res.cork();
     *   res.write("hello");
     *   res.uncork();
     *   res.end();
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    uncork(): void;
    /**
     * Destroy the response stream.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((_req, res) => {
     *   res.destroy();
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    destroy(error?: Error): this;
    /**
     * Register an event listener.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((_req, res) => {
     *   res.on("finish", () => console.log("flushed"));
     *   res.end("ok");
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register a one-time event listener.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((_req, res) => {
     *   res.once("close", () => console.log("connection closed"));
     *   res.end("ok");
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove an event listener.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * createServer((_req, res) => {
     *   const onFinish = () => {};
     *   res.on("finish", onFinish).off("finish", onFinish);
     *   res.end("ok");
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Synchronously emit an event.
     *
     * @example
     * ```ts
     * import { IncomingMessage, ServerResponse } from "node:http";
     * import { Socket } from "node:net";
     *
     * const res = new ServerResponse(new IncomingMessage(new Socket()));
     * res.on("drain", () => console.log("drained"));
     * res.emit("drain");
     * ```
     * @since 0.0.0-alpha.2
     */
    emit(eventName: string | symbol, ...args: any[]): boolean;
  }

  /**
   * Outgoing client HTTP request returned by `request()` and `get()`.
   *
   * @since 0.0.0-alpha.2
   */
  export class ClientRequest {
    /** `true` if the request has been aborted. @since 0.0.0-alpha.2 */
    readonly aborted: boolean;
    /** `true` if `destroy()` has been called. @since 0.0.0-alpha.2 */
    readonly destroyed: boolean;
    /** HTTP method string (`"GET"`, `"POST"`, etc.). @since 0.0.0-alpha.2 */
    readonly method: string;
    /** Request path and query string. @since 0.0.0-alpha.2 */
    path: string;
    /** Target host name. @since 0.0.0-alpha.2 */
    readonly host: string;
    /** Request protocol scheme (`"http:"`). @since 0.0.0-alpha.2 */
    readonly protocol: string;
    /** `true` when sent over a reused keep-alive socket. @since 0.0.0-alpha.2 */
    readonly reusedSocket: boolean;
    /** Maximum response header count accepted. @since 0.0.0-alpha.2 */
    maxHeadersCount: number;
    /** `true` once request headers have been sent. @since 0.0.0-alpha.2 */
    readonly headersSent: boolean;
    /** Whether the request stream is writable. @since 0.0.0-alpha.2 */
    readonly writable: boolean;
    /** Whether `end()` has been called. @since 0.0.0-alpha.2 */
    readonly writableEnded: boolean;
    /** Whether `"finish"` has been emitted. @since 0.0.0-alpha.2 */
    readonly writableFinished: boolean;

    /**
     * Construct a `ClientRequest`.
     *
     * @param options Request URL or options object.
     * @param cb Optional `"response"` event listener.
     * @example
     * ```ts
     * import { ClientRequest } from "node:http";
     *
     * const req = new ClientRequest("http://127.0.0.1:8080/ping", (res) => {
     *   console.log(res.statusCode);
     * });
     * req.end();
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(
      options: string | import("node:url").URL | RequestOptions,
      cb?: (res: IncomingMessage) => void,
    );

    /**
     * Abort the in-flight request.
     *
     * @example
     * ```ts
     * import { get } from "node:http";
     *
     * const req = get("http://127.0.0.1:8080/slow");
     * req.abort();
     * ```
     * @since 0.0.0-alpha.2
     */
    abort(): void;
    /**
     * Flush queued request headers immediately.
     *
     * @example
     * ```ts
     * import { request } from "node:http";
     *
     * const req = request({ host: "127.0.0.1", port: 8080, method: "POST" });
     * req.flushHeaders();
     * req.end("body");
     * ```
     * @since 0.0.0-alpha.2
     */
    flushHeaders(): void;
    /**
     * Retrieve request header `name`.
     *
     * @example
     * ```ts
     * import { request } from "node:http";
     *
     * const req = request("http://127.0.0.1:8080/");
     * req.setHeader("x-trace", "abc");
     * console.log(req.getHeader("x-trace"));
     * req.end();
     * ```
     * @since 0.0.0-alpha.2
     */
    getHeader(name: string): OutgoingHttpHeader | undefined;
    /**
     * Return lowercased names of all queued request headers.
     *
     * @example
     * ```ts
     * import { request } from "node:http";
     *
     * const req = request("http://127.0.0.1:8080/", { headers: { Authorization: "Bearer x" } });
     * console.log(req.getHeaderNames());
     * req.end();
     * ```
     * @since 0.0.0-alpha.2
     */
    getHeaderNames(): string[];
    /**
     * Return a shallow copy of all queued request headers.
     *
     * @example
     * ```ts
     * import { request } from "node:http";
     *
     * const req = request("http://127.0.0.1:8080/");
     * req.setHeader("x-client", "vael");
     * console.log(req.getHeaders());
     * req.end();
     * ```
     * @since 0.0.0-alpha.2
     */
    getHeaders(): OutgoingHttpHeaders;
    /**
     * Return header names in their original casing.
     *
     * @example
     * ```ts
     * import { request } from "node:http";
     *
     * const req = request("http://127.0.0.1:8080/");
     * req.setHeader("X-Custom-Id", "123");
     * console.log(req.getRawHeaderNames());
     * req.end();
     * ```
     * @since 0.0.0-alpha.2
     */
    getRawHeaderNames(): string[];
    /**
     * Return `true` if request header `name` is set.
     *
     * @example
     * ```ts
     * import { request } from "node:http";
     *
     * const req = request("http://127.0.0.1:8080/");
     * req.setHeader("accept", "application/json");
     * console.log(req.hasHeader("accept")); // true
     * req.end();
     * ```
     * @since 0.0.0-alpha.2
     */
    hasHeader(name: string): boolean;
    /**
     * Delete request header `name`.
     *
     * @example
     * ```ts
     * import { request } from "node:http";
     *
     * const req = request("http://127.0.0.1:8080/");
     * req.setHeader("x-temp", "1");
     * req.removeHeader("x-temp");
     * req.end();
     * ```
     * @since 0.0.0-alpha.2
     */
    removeHeader(name: string): void;
    /**
     * Set or overwrite request header `name`.
     *
     * @example
     * ```ts
     * import { request } from "node:http";
     *
     * const req = request({ host: "127.0.0.1", port: 8080, method: "POST" });
     * req.setHeader("content-type", "application/json");
     * req.end('{"hello":"world"}');
     * ```
     * @since 0.0.0-alpha.2
     */
    setHeader(name: string, value: OutgoingHttpHeader): this;
    /**
     * Configure `TCP_NODELAY` on the underlying socket.
     *
     * @example
     * ```ts
     * import { request } from "node:http";
     *
     * const req = request("http://127.0.0.1:8080/");
     * req.setNoDelay(true);
     * req.end();
     * ```
     * @since 0.0.0-alpha.2
     */
    setNoDelay(noDelay?: boolean): void;
    /**
     * Configure TCP keep-alive on the underlying socket.
     *
     * @example
     * ```ts
     * import { request } from "node:http";
     *
     * const req = request("http://127.0.0.1:8080/");
     * req.setSocketKeepAlive(true, 10_000);
     * req.end();
     * ```
     * @since 0.0.0-alpha.2
     */
    setSocketKeepAlive(enable?: boolean, initialDelay?: number): void;
    /**
     * Set inactivity timeout in milliseconds.
     *
     * @example
     * ```ts
     * import { request } from "node:http";
     *
     * const req = request("http://127.0.0.1:8080/");
     * req.setTimeout(3000, () => req.destroy(new Error("timeout")));
     * req.end();
     * ```
     * @since 0.0.0-alpha.2
     */
    setTimeout(timeout: number, callback?: () => void): this;
    /**
     * Write a request body chunk.
     *
     * @example
     * ```ts
     * import { request } from "node:http";
     *
     * const req = request({ host: "127.0.0.1", port: 8080, method: "POST" });
     * req.write("part=1&");
     * req.end("part=2");
     * ```
     * @example
     * ```ts
     * import { request } from "node:http";
     *
     * const req = request({ host: "127.0.0.1", port: 8080, method: "POST" });
     * req.write("payload", "utf8", () => req.end());
     * ```
     * @since 0.0.0-alpha.2
     */
    write(chunk: string | Uint8Array, callback?: (error?: Error | null) => void): boolean;
    /** Write a request string chunk with explicit encoding. @since 0.0.0-alpha.2 */
    write(chunk: string, encoding: string, callback?: (error?: Error | null) => void): boolean;
    /**
     * Finish sending the HTTP request.
     *
     * @example
     * ```ts
     * import { request } from "node:http";
     *
     * const req = request("http://127.0.0.1:8080/");
     * req.end();
     * ```
     * @example
     * ```ts
     * import { request } from "node:http";
     *
     * const req = request({ host: "127.0.0.1", port: 8080, method: "POST" });
     * req.end('{"ok":true}', "utf8", () => console.log("request sent"));
     * ```
     * @since 0.0.0-alpha.2
     */
    end(callback?: () => void): this;
    /** Write a final chunk and finish sending the HTTP request. @since 0.0.0-alpha.2 */
    end(chunk: string | Uint8Array, callback?: () => void): this;
    /** Write a final string chunk with encoding and finish the HTTP request. @since 0.0.0-alpha.2 */
    end(chunk: string, encoding: string, callback?: () => void): this;
    /**
     * Destroy the request stream.
     *
     * @example
     * ```ts
     * import { get } from "node:http";
     *
     * const req = get("http://127.0.0.1:8080/");
     * req.destroy();
     * ```
     * @since 0.0.0-alpha.2
     */
    destroy(error?: Error): this;
    /**
     * Register an event listener.
     *
     * @example
     * ```ts
     * import { get } from "node:http";
     *
     * const req = get("http://127.0.0.1:8080/");
     * req.on("response", (res) => console.log(res.statusCode));
     * ```
     * @since 0.0.0-alpha.2
     */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register a one-time event listener.
     *
     * @example
     * ```ts
     * import { get } from "node:http";
     *
     * const req = get("http://127.0.0.1:8080/");
     * req.once("error", (err) => console.error(err));
     * ```
     * @since 0.0.0-alpha.2
     */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove an event listener.
     *
     * @example
     * ```ts
     * import { get } from "node:http";
     *
     * const req = get("http://127.0.0.1:8080/");
     * const onError = (err: Error) => console.error(err);
     * req.on("error", onError).off("error", onError);
     * ```
     * @since 0.0.0-alpha.2
     */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Synchronously emit an event.
     *
     * @example
     * ```ts
     * import { ClientRequest } from "node:http";
     *
     * const req = new ClientRequest("http://127.0.0.1:8080/");
     * req.on("abort", () => console.log("aborted"));
     * req.emit("abort");
     * ```
     * @since 0.0.0-alpha.2
     */
    emit(eventName: string | symbol, ...args: any[]): boolean;
  }

  /**
   * HTTP/1.1 server instance returned by `createServer()`.
   *
   * @since 0.0.0-alpha.2
   */
  export class Server {
    /** `true` while the server is listening for connections. @since 0.0.0-alpha.2 */
    readonly listening: boolean;
    /** Maximum milliseconds to wait for incoming headers (default `60000`). @since 0.0.0-alpha.2 */
    headersTimeout: number;
    /** Keep-alive timeout in milliseconds (default `5000`). @since 0.0.0-alpha.2 */
    keepAliveTimeout: number;
    /** Maximum number of headers parsed per request. @since 0.0.0-alpha.2 */
    maxHeadersCount: number | null;
    /** Maximum requests handled per keep-alive socket. @since 0.0.0-alpha.2 */
    maxRequestsPerSocket: number | null;
    /** Whether HTTP/1.1 requests without a `Host` header are rejected (default `true`). @since 0.0.0-alpha.2 */
    requireHostHeader: boolean;
    /** Maximum HTTP header block size in bytes (default `16384`). @since 0.0.0-alpha.2 */
    maxHeaderSize: number;
    /** Request timeout in milliseconds (default `300000`). @since 0.0.0-alpha.2 */
    requestTimeout: number;
    /** Inactivity socket timeout in milliseconds (`0` disables). @since 0.0.0-alpha.2 */
    timeout: number;

    /**
     * Construct an HTTP `Server` with an optional `"request"` listener.
     *
     * @param requestListener Callback invoked for each HTTP request.
     * @example
     * ```ts
     * import { Server } from "node:http";
     *
     * const server = new Server((_req, res) => res.end("ok"));
     * server.listen(0, "127.0.0.1");
     * ```
     * @example
     * ```ts
     * import { Server } from "node:http";
     *
     * const server = new Server({ keepAliveTimeout: 10_000 }, (_req, res) => res.end("ok"));
     * server.listen(0, "127.0.0.1");
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(requestListener?: RequestListener);
    /**
     * Construct an HTTP `Server` with explicit `options` and optional listener.
     *
     * @param options Server configuration.
     * @param requestListener Callback invoked for each HTTP request.
     * @since 0.0.0-alpha.2
     */
    constructor(options: ServerOptions, requestListener?: RequestListener);

    /**
     * Start listening for HTTP connections on `port`.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * const server = createServer((_req, res) => res.end("ok"));
     * server.listen(8080, "127.0.0.1", () => console.log("listening"));
     * ```
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * const server = createServer((_req, res) => res.end("ok"));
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
     * import { createServer } from "node:http";
     *
     * const server = createServer().listen(0);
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
     * import { createServer } from "node:http";
     *
     * const server = createServer().listen(0);
     * server.closeAllConnections();
     * ```
     * @since 0.0.0-alpha.2
     */
    closeAllConnections(): void;
    /**
     * Close all idle keep-alive sockets not currently handling a request.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * const server = createServer().listen(0);
     * server.closeIdleConnections();
     * ```
     * @since 0.0.0-alpha.2
     */
    closeIdleConnections(): void;
    /**
     * Set default socket inactivity timeout and optional `"timeout"` listener.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * const server = createServer();
     * server.setTimeout(30_000, (socket) => console.log("socket timed out", socket));
     * ```
     * @since 0.0.0-alpha.2
     */
    setTimeout(msecs?: number, callback?: () => void): this;
    /**
     * Return bound local address metadata or `null`.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * const server = createServer().listen(0, "127.0.0.1", () => {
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
     * import { createServer } from "node:http";
     *
     * const server = createServer().listen(0);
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
     * import { createServer } from "node:http";
     *
     * const server = createServer().listen(0);
     * server.unref();
     * ```
     * @since 0.0.0-alpha.2
     */
    unref(): this;
    /**
     * Take ownership of a socket after a bodyless HTTP/1.1 protocol upgrade request.
     * `head` contains bytes already read beyond the headers and can be empty.
     * With no upgrade listener, the server closes the connection.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * const server = createServer();
     * server.on("upgrade", (_req, socket) => {
     *   socket.end("HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n");
     * });
     * ```
     */
    on(eventName: "upgrade", listener: (
      req: IncomingMessage,
      socket: import("node:net").Socket,
      head: import("node:buffer").Buffer,
    ) => void): this;
    /**
     * Register an event listener.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * const server = createServer();
     * server.on("request", (_req, res) => res.end("hello"));
     * ```
     * @since 0.0.0-alpha.2
     */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register a one-time HTTP/1.1 protocol upgrade listener.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * const server = createServer();
     * server.once("upgrade", (_req, socket, head) => {
     *   console.log("Buffered bytes:", head.length);
     *   socket.destroy();
     * });
     * ```
     */
    once(eventName: "upgrade", listener: (
      req: IncomingMessage,
      socket: import("node:net").Socket,
      head: import("node:buffer").Buffer,
    ) => void): this;
    /**
     * Register a one-time event listener.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * const server = createServer().listen(0);
     * server.once("listening", () => console.log("listening"));
     * ```
     * @since 0.0.0-alpha.2
     */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove an event listener.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * const server = createServer();
     * const onError = (err: Error) => console.error(err);
     * server.on("error", onError).off("error", onError);
     * ```
     * @since 0.0.0-alpha.2
     */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Synchronously emit an event.
     *
     * @example
     * ```ts
     * import { createServer } from "node:http";
     *
     * const server = createServer();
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
     * import { createServer } from "node:http";
     *
     * {
     *   await using server = createServer((_req, res) => res.end("ok")).listen(0, "127.0.0.1");
     *   console.log(server.address());
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * List of HTTP methods supported by the HTTP parser, sorted alphabetically.
   *
   * @since 0.0.0-alpha.2
   */
  export const METHODS: readonly string[];

  /**
   * Mapping from HTTP status codes (for example `200`, `404`) to standard
   * reason phrases (for example `"OK"`, `"Not Found"`).
   *
   * @since 0.0.0-alpha.2
   */
  export const STATUS_CODES: Record<number | string, string | undefined>;

  /**
   * Default global HTTP `Agent` used when no custom `agent` is supplied.
   *
   * @since 0.0.0-alpha.2
   */
  export const globalAgent: Agent;

  /**
   * Maximum HTTP header block size in bytes (default `16384`).
   *
   * @since 0.0.0-alpha.2
   */
  export const maxHeaderSize: number;

  /**
   * Create a new HTTP `Server`.
   *
   * @param requestListener Optional `"request"` event listener.
   * @returns New HTTP `Server`.
   * @example
   * ```ts
   * import { createServer } from "node:http";
   *
   * const server = createServer((req, res) => {
   *   res.writeHead(200, { "content-type": "text/plain" });
   *   res.end(`Hello from ${req.url}\n`);
   * });
   * server.listen(0, "127.0.0.1");
   * ```
   * @example
   * ```ts
   * import { createServer } from "node:http";
   *
   * const server = createServer({ keepAliveTimeout: 5000 }, (_req, res) => {
   *   res.end("ok");
   * });
   * server.listen(0, "127.0.0.1");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function createServer(requestListener?: RequestListener): Server;
  /**
   * Create a new HTTP `Server` with explicit `options`.
   *
   * @param options Server configuration.
   * @param requestListener Optional `"request"` event listener.
   * @returns New HTTP `Server`.
   * @since 0.0.0-alpha.2
   */
  export function createServer(
    options: ServerOptions,
    requestListener?: RequestListener,
  ): Server;

  /**
   * Initiate an HTTP request using `options`.
   *
   * @param options Request options or URL string.
   * @param callback Optional `"response"` listener.
   * @returns Outgoing `ClientRequest`.
   * @example
   * ```ts
   * import { request } from "node:http";
   *
   * const req = request({ hostname: "127.0.0.1", port: 8080, path: "/items", method: "POST" }, (res) => {
   *   console.log(res.statusCode);
   *   res.resume();
   * });
   * req.end('{"name":"vael"}');
   * ```
   * @example
   * ```ts
   * import { request } from "node:http";
   *
   * const req = request("http://127.0.0.1:8080/items", { method: "DELETE" }, (res) => {
   *   console.log(res.statusCode);
   * });
   * req.end();
   * ```
   * @since 0.0.0-alpha.2
   */
  export function request(
    options: RequestOptions | string | import("node:url").URL,
    callback?: (res: IncomingMessage) => void,
  ): ClientRequest;
  /**
   * Initiate an HTTP request to `url` with explicit `options`.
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
    callback?: (res: IncomingMessage) => void,
  ): ClientRequest;

  /**
   * Convenience wrapper around `request()` that forces method `"GET"` and
   * automatically calls `.end()`.
   *
   * @param options Request options or URL string.
   * @param callback Optional `"response"` listener.
   * @returns Outgoing `ClientRequest`.
   * @example
   * ```ts
   * import { get } from "node:http";
   *
   * get("http://127.0.0.1:8080/health", (res) => {
   *   console.log(res.statusCode);
   *   res.resume();
   * });
   * ```
   * @example
   * ```ts
   * import { get } from "node:http";
   *
   * get("http://127.0.0.1:8080/data", { headers: { accept: "application/json" } }, (res) => {
   *   res.setEncoding("utf8");
   *   res.on("data", (chunk) => console.log(chunk));
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function get(
    options: RequestOptions | string | import("node:url").URL,
    callback?: (res: IncomingMessage) => void,
  ): ClientRequest;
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
    callback?: (res: IncomingMessage) => void,
  ): ClientRequest;

  /**
   * Validate an HTTP header name against RFC 7230 token syntax.
   *
   * @param name Header name to validate.
   * @throws {TypeError} with `code = "ERR_INVALID_HTTP_TOKEN"` when invalid.
   * @example
   * ```ts
   * import { validateHeaderName } from "node:http";
   *
   * validateHeaderName("x-request-id"); // OK
   * ```
   * @since 0.0.0-alpha.2
   */
  export function validateHeaderName(name: string): void;

  /**
   * Validate an HTTP header value for prohibited control or CRLF characters.
   *
   * @param name Header name (used in error diagnostics).
   * @param value Header value to validate.
   * @throws {TypeError} with `code = "ERR_INVALID_CHAR"` or `"ERR_HTTP_INVALID_HEADER_VALUE"` when invalid.
   * @example
   * ```ts
   * import { validateHeaderValue } from "node:http";
   *
   * validateHeaderValue("content-type", "application/json"); // OK
   * ```
   * @since 0.0.0-alpha.2
   */
  export function validateHeaderValue(name: string, value: unknown): void;

  /**
   * Default export mirroring `node:http` named exports.
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    /** `Agent` constructor. @since 0.0.0-alpha.2 */
    Agent: typeof Agent;
    /** `ClientRequest` constructor. @since 0.0.0-alpha.2 */
    ClientRequest: typeof ClientRequest;
    /** `IncomingMessage` constructor. @since 0.0.0-alpha.2 */
    IncomingMessage: typeof IncomingMessage;
    /** Supported HTTP methods list. @since 0.0.0-alpha.2 */
    readonly METHODS: readonly string[];
    /** `OutgoingMessage` constructor. @since 0.0.0-alpha.2 */
    OutgoingMessage: typeof OutgoingMessage;
    /** HTTP status code reason phrases map. @since 0.0.0-alpha.2 */
    readonly STATUS_CODES: Record<number | string, string | undefined>;
    /** `Server` constructor. @since 0.0.0-alpha.2 */
    Server: typeof Server;
    /** `ServerResponse` constructor. @since 0.0.0-alpha.2 */
    ServerResponse: typeof ServerResponse;
    /** Create an HTTP server. @since 0.0.0-alpha.2 */
    createServer: typeof createServer;
    /** Issue a GET request. @since 0.0.0-alpha.2 */
    get: typeof get;
    /** Default global HTTP `Agent`. @since 0.0.0-alpha.2 */
    readonly globalAgent: Agent;
    /** Default max HTTP header size in bytes. @since 0.0.0-alpha.2 */
    readonly maxHeaderSize: number;
    /** Issue an HTTP request. @since 0.0.0-alpha.2 */
    request: typeof request;
    /** Validate an HTTP header name. @since 0.0.0-alpha.2 */
    validateHeaderName: typeof validateHeaderName;
    /** Validate an HTTP header value. @since 0.0.0-alpha.2 */
    validateHeaderValue: typeof validateHeaderValue;
  };
  /**
   * Default export object providing the `node:http` API.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
