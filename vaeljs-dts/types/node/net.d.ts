/**
 * Node-compatible TCP/IPC servers, sockets, and IP address utilities (`node:net`).
 *
 * Available in both `vjs` and `vjs-lite`. Enabled by default
 * unless `--no-node-compat` is passed.
 *
 * Capability note: Unix-domain socket paths are a filesystem capability.
 * Blocking `node:fs` with `blocked_builtins` does not confine IPC socket
 * paths (only kernel permissions apply), matching Node. IPC (Unix sockets /
 * Windows named pipes) is supported on Unix platforms in both engines;
 * Windows named pipes report `ENOTSUP`.
 *
 * @example
 * ```ts
 * import { createServer, connect } from "node:net";
 *
 * const server = createServer((socket) => {
 *   socket.end("hello\n");
 * });
 * server.listen(0, "127.0.0.1");
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:net" {
  /**
   * IP address family string.
   *
   * @since 0.0.0-alpha.2
   */
  export type IPVersion = "ipv4" | "ipv6";

  /**
   * Minimal abort-signal contract accepted by `net` listen and socket options.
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
     * import type { AbortSignalLike } from "node:net";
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
     * import type { AbortSignalLike } from "node:net";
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
   * Bound socket or server address metadata returned by `.address()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AddressInfo {
    /** Bound IP address string. @since 0.0.0-alpha.2 */
    address: string;
    /** Address family (`"IPv4"` or `"IPv6"`). @since 0.0.0-alpha.2 */
    family: string;
    /** Bound TCP port number. @since 0.0.0-alpha.2 */
    port: number;
  }

  /**
   * Custom DNS lookup callback signature accepted by `connect()`.
   *
   * @since 0.0.0-alpha.2
   */
  export type LookupFunction = (
    hostname: string,
    options: { family?: number; hints?: number; all?: boolean },
    callback: (err: Error | null, address: string | Array<{ address: string; family: number }>, family?: number) => void,
  ) => void;

  /**
   * Options accepted by `new SocketAddress(options)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SocketAddressInitOptions {
    /** IPv4 or IPv6 address string (default `"127.0.0.1"` or `"::"`). @since 0.0.0-alpha.2 */
    address?: string;
    /** IP address family (`"ipv4"` or `"ipv6"`). @since 0.0.0-alpha.2 */
    family?: IPVersion;
    /** IPv6 flow label (`0..=1048575`). @since 0.0.0-alpha.2 */
    flowlabel?: number;
    /** Port number (`0..=65535`). @since 0.0.0-alpha.2 */
    port?: number;
  }

  /**
   * Immutable representation of an IPv4 or IPv6 socket endpoint.
   *
   * @since 0.0.0-alpha.2
   */
  export class SocketAddress {
    /** IP address string. @since 0.0.0-alpha.2 */
    readonly address: string;
    /** IP address family (`"ipv4"` or `"ipv6"`). @since 0.0.0-alpha.2 */
    readonly family: IPVersion;
    /** IPv6 flow label. @since 0.0.0-alpha.2 */
    readonly flowlabel: number;
    /** TCP/UDP port number. @since 0.0.0-alpha.2 */
    readonly port: number;

    /**
     * Construct a `SocketAddress`.
     *
     * @param options Optional address, family, flowlabel, and port settings.
     * @example
     * ```ts
     * import { SocketAddress } from "node:net";
     *
     * const addr = new SocketAddress({ address: "127.0.0.1", port: 8080 });
     * console.log(addr.address, addr.port, addr.family);
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(options?: SocketAddressInitOptions);

    /**
     * Parse an IP-port string into a `SocketAddress`, or return `undefined` if invalid.
     *
     * @param input Address string (for example `"127.0.0.1:8080"` or `"[::1]:8080"`).
     * @returns Parsed `SocketAddress`, or `undefined`.
     * @example
     * ```ts
     * import { SocketAddress } from "node:net";
     *
     * const addr = SocketAddress.parse("[::1]:9000");
     * console.log(addr?.family, addr?.port); // "ipv6", 9000
     * ```
     * @since 0.0.0-alpha.2
     */
    static parse(input: string): SocketAddress | undefined;

    /**
     * Return a plain JSON-serializable `{ address, family, flowlabel, port }` object.
     *
     * @returns Socket address summary object.
     * @example
     * ```ts
     * import { SocketAddress } from "node:net";
     *
     * const addr = new SocketAddress({ address: "127.0.0.1", port: 3000 });
     * console.log(JSON.stringify(addr.toJSON()));
     * ```
     * @since 0.0.0-alpha.2
     */
    toJSON(): { address: string; family: IPVersion; flowlabel: number; port: number };
  }

  /**
   * Rule set for matching IPv4 and IPv6 addresses, ranges, and CIDR subnets.
   *
   * @since 0.0.0-alpha.2
   */
  export class BlockList {
    /** Ordered list of human-readable blocklist rules. @since 0.0.0-alpha.2 */
    readonly rules: readonly string[];

    /**
     * Construct an empty `BlockList`.
     *
     * @example
     * ```ts
     * import { BlockList } from "node:net";
     *
     * const list = new BlockList();
     * list.addAddress("10.0.0.1");
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor();

    /**
     * Add an exact IP address rule to the blocklist.
     *
     * @param address IP address string or `SocketAddress`.
     * @param type Optional IP family when `address` is a string.
     * @example
     * ```ts
     * import { BlockList } from "node:net";
     *
     * const list = new BlockList();
     * list.addAddress("127.0.0.1", "ipv4");
     * console.log(list.check("127.0.0.1")); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    addAddress(address: string | SocketAddress, type?: IPVersion): void;

    /**
     * Add an inclusive IP address range rule to the blocklist.
     *
     * @param start Start IP address string or `SocketAddress`.
     * @param end End IP address string or `SocketAddress`.
     * @param type Optional IP family when string addresses are supplied.
     * @example
     * ```ts
     * import { BlockList } from "node:net";
     *
     * const list = new BlockList();
     * list.addRange("10.0.0.1", "10.0.0.255");
     * console.log(list.check("10.0.0.42")); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    addRange(start: string | SocketAddress, end: string | SocketAddress, type?: IPVersion): void;

    /**
     * Add a CIDR subnet rule to the blocklist.
     *
     * @param net Network base IP string or `SocketAddress`.
     * @param prefix CIDR prefix length (`0..=32` for IPv4, `0..=128` for IPv6).
     * @param type Optional IP family when `net` is a string.
     * @example
     * ```ts
     * import { BlockList } from "node:net";
     *
     * const list = new BlockList();
     * list.addSubnet("192.168.1.0", 24, "ipv4");
     * console.log(list.check("192.168.1.50")); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    addSubnet(net: string | SocketAddress, prefix: number, type?: IPVersion): void;

    /**
     * Return `true` if `address` matches any rule in this `BlockList`.
     *
     * @param address IP address string or `SocketAddress` to test.
     * @param type Optional IP family when `address` is a string.
     * @returns `true` if blocked, otherwise `false`.
     * @example
     * ```ts
     * import { BlockList } from "node:net";
     *
     * const list = new BlockList();
     * list.addSubnet("10.0.0.0", 8);
     * console.log(list.check("10.1.2.3")); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    check(address: string | SocketAddress, type?: IPVersion): boolean;

    /**
     * Type guard testing whether `value` is a `BlockList` instance.
     *
     * @param value Value to inspect.
     * @returns `true` if `value` is a `BlockList`.
     * @example
     * ```ts
     * import { BlockList } from "node:net";
     *
     * const list = new BlockList();
     * console.log(BlockList.isBlockList(list)); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    static isBlockList(value: unknown): value is BlockList;
  }

  /**
   * Options accepted by `new Socket(options)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SocketConstructorOpts {
    /** Keep writable side open after remote FIN (default `false`). @since 0.0.0-alpha.2 */
    allowHalfOpen?: boolean;
    /** Allow reads on wrapped `fd`. @since 0.0.0-alpha.2 */
    readable?: boolean;
    /** Allow writes on wrapped `fd`. @since 0.0.0-alpha.2 */
    writable?: boolean;
    /** Optional abort signal destroying the socket on abort. @since 0.0.0-alpha.2 */
    signal?: AbortSignalLike;
  }

  /**
   * TCP connection options accepted by `connect()`, `createConnection()`, and `socket.connect()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface TcpSocketConnectOpts {
    /** Remote TCP port (`0..=65535`). @since 0.0.0-alpha.2 */
    port: number;
    /** Remote hostname or IP address (default `"localhost"`). @since 0.0.0-alpha.2 */
    host?: string;
    /** Local interface IP address to bind before connecting. @since 0.0.0-alpha.2 */
    localAddress?: string;
    /** Local port to bind before connecting. @since 0.0.0-alpha.2 */
    localPort?: number;
    /** DNS lookup hints bitmask. @since 0.0.0-alpha.2 */
    hints?: number;
    /** IP family constraint (`0`, `4`, or `6`). @since 0.0.0-alpha.2 */
    family?: number;
    /** Custom DNS lookup callback. @since 0.0.0-alpha.2 */
    lookup?: LookupFunction;
    /** Disable Nagle's algorithm (`TCP_NODELAY`). @since 0.0.0-alpha.2 */
    noDelay?: boolean;
    /** Enable TCP keep-alive probes. @since 0.0.0-alpha.2 */
    keepAlive?: boolean;
    /** Initial delay in milliseconds before TCP keep-alive probes start. @since 0.0.0-alpha.2 */
    keepAliveInitialDelay?: number;
    /** Enable Happy Eyeballs IPv4/IPv6 auto-selection. @since 0.0.0-alpha.2 */
    autoSelectFamily?: boolean;
    /** Attempt timeout in milliseconds for Happy Eyeballs family selection. @since 0.0.0-alpha.2 */
    autoSelectFamilyAttemptTimeout?: number;
    /** Optional abort signal cancelling connection establishment. @since 0.0.0-alpha.2 */
    signal?: AbortSignalLike;
  }

  /**
   * Unix domain socket or Windows named-pipe connection options.
   *
   * @since 0.0.0-alpha.2
   */
  export interface IpcSocketConnectOpts {
    /** Filesystem socket path or Windows named pipe path. @since 0.0.0-alpha.2 */
    path: string;
    /** Optional abort signal cancelling connection establishment. @since 0.0.0-alpha.2 */
    signal?: AbortSignalLike;
  }

  /**
   * Union of TCP and IPC connection options accepted by `connect()` and `createConnection()`.
   *
   * @since 0.0.0-alpha.2
   */
  export type SocketConnectOpts = TcpSocketConnectOpts | IpcSocketConnectOpts;

  /**
   * Alias for `SocketConnectOpts`.
   *
   * @since 0.0.0-alpha.2
   */
  export type NetConnectOpts = SocketConnectOpts;

  /**
   * Options accepted by `server.listen(options)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ListenOptions {
    /** TCP port to bind (`0` selects an ephemeral OS port). @since 0.0.0-alpha.2 */
    port?: number;
    /** Local hostname or IP address to bind. @since 0.0.0-alpha.2 */
    host?: string;
    /** Maximum pending connection queue length. @since 0.0.0-alpha.2 */
    backlog?: number;
    /** Unix socket or named pipe path (alternative to `port`). @since 0.0.0-alpha.2 */
    path?: string;
    /** Disable cluster port sharing when `true`. @since 0.0.0-alpha.2 */
    exclusive?: boolean;
    /** Make IPC path readable by all users. @since 0.0.0-alpha.2 */
    readableAll?: boolean;
    /** Make IPC path writable by all users. @since 0.0.0-alpha.2 */
    writableAll?: boolean;
    /** Restrict dual-stack IPv6 sockets to IPv6 only. @since 0.0.0-alpha.2 */
    ipv6Only?: boolean;
    /** Optional abort signal closing the server when aborted. @since 0.0.0-alpha.2 */
    signal?: AbortSignalLike;
  }

  /**
   * Options accepted by `createServer()` and `new Server()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ServerOpts {
    /** Keep accepted sockets half-open after remote FIN (default `false`). @since 0.0.0-alpha.2 */
    allowHalfOpen?: boolean;
    /** Pause accepted sockets on connection until `resume()` is called. @since 0.0.0-alpha.2 */
    pauseOnConnect?: boolean;
    /** Disable Nagle's algorithm on accepted sockets. @since 0.0.0-alpha.2 */
    noDelay?: boolean;
    /** Enable TCP keep-alive probes on accepted sockets. @since 0.0.0-alpha.2 */
    keepAlive?: boolean;
    /** Initial TCP keep-alive probe delay in milliseconds. @since 0.0.0-alpha.2 */
    keepAliveInitialDelay?: number;
    /** Default stream high-water mark for accepted sockets. @since 0.0.0-alpha.2 */
    highWaterMark?: number;
  }

  /**
   * Bidirectional TCP or IPC stream socket.
   *
   * @since 0.0.0-alpha.2
   */
  export class Socket {
    /** `true` while a `connect()` handshake is still in progress. @since 0.0.0-alpha.2 */
    readonly connecting: boolean;
    /** `true` if the socket is not yet connected. @since 0.0.0-alpha.2 */
    readonly pending: boolean;
    /** `true` after `destroy()` has been invoked. @since 0.0.0-alpha.2 */
    readonly destroyed: boolean;
    /** Current socket lifecycle state. @since 0.0.0-alpha.2 */
    readonly readyState: "opening" | "open" | "readOnly" | "writeOnly" | "closed";
    /** Bound local IP address, if connected. @since 0.0.0-alpha.2 */
    readonly localAddress?: string;
    /** Bound local port, if connected. @since 0.0.0-alpha.2 */
    readonly localPort?: number;
    /** Local address family (`"IPv4"` or `"IPv6"`). @since 0.0.0-alpha.2 */
    readonly localFamily?: string;
    /** Remote peer IP address, if connected. @since 0.0.0-alpha.2 */
    readonly remoteAddress?: string;
    /** Remote peer port, if connected. @since 0.0.0-alpha.2 */
    readonly remotePort?: number;
    /** Remote address family (`"IPv4"` or `"IPv6"`). @since 0.0.0-alpha.2 */
    readonly remoteFamily?: string;
    /** Total bytes received on this socket. @since 0.0.0-alpha.2 */
    readonly bytesRead: number;
    /** Total bytes sent on this socket. @since 0.0.0-alpha.2 */
    readonly bytesWritten: number;
    /** Bytes currently buffered for writing. @since 0.0.0-alpha.2 */
    readonly bufferSize: number;
    /** Addresses attempted during Happy Eyeballs auto-selection. @since 0.0.0-alpha.2 */
    readonly autoSelectFamilyAttemptedAddresses?: string[];
    /** Configured inactivity timeout in milliseconds, if set. @since 0.0.0-alpha.2 */
    readonly timeout?: number;
    /** Whether the socket remains half-open after remote FIN. @since 0.0.0-alpha.2 */
    allowHalfOpen: boolean;
    /** Whether the readable side is currently readable. @since 0.0.0-alpha.2 */
    readonly readable: boolean;
    /** Whether the writable side is currently writable. @since 0.0.0-alpha.2 */
    readonly writable: boolean;
    /** Whether `"end"` has been emitted. @since 0.0.0-alpha.2 */
    readonly readableEnded: boolean;
    /** Whether `end()` has been called. @since 0.0.0-alpha.2 */
    readonly writableEnded: boolean;
    /** Whether `"finish"` has been emitted. @since 0.0.0-alpha.2 */
    readonly writableFinished: boolean;
    /** Whether `"close"` has been emitted. @since 0.0.0-alpha.2 */
    readonly closed: boolean;
    /** Error passed to `destroy(err)`, or `null`. @since 0.0.0-alpha.2 */
    readonly errored: Error | null;

    /**
     * Construct a new `Socket`.
     *
     * @param options Optional socket configuration.
     * @example
     * ```ts
     * import { Socket } from "node:net";
     *
     * const socket = new Socket({ allowHalfOpen: false });
     * socket.connect(8080, "127.0.0.1");
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(options?: SocketConstructorOpts);

    /**
     * Initiate a connection using options and optional `"connect"` listener.
     *
     * @example
     * ```ts
     * import { Socket } from "node:net";
     *
     * const socket = new Socket();
     * socket.connect({ port: 8080, host: "127.0.0.1" }, () => {
     *   socket.write("ping");
     * });
     * ```
     * @example
     * ```ts
     * import { Socket } from "node:net";
     *
     * const socket = new Socket();
     * socket.connect(8080, "127.0.0.1", () => socket.end("hello\n"));
     * ```
     * @example
     * ```ts
     * import { Socket } from "node:net";
     *
     * const socket = new Socket();
     * socket.connect("/tmp/app.sock", () => socket.end("ping\n"));
     * ```
     * @since 0.0.0-alpha.2
     */
    connect(options: SocketConnectOpts, connectionListener?: () => void): this;
    /** Initiate a TCP connection to `port` and optional `host`. @since 0.0.0-alpha.2 */
    connect(port: number, host?: string, connectionListener?: () => void): this;
    /** Initiate a TCP connection to `port` on localhost with `connectionListener`. @since 0.0.0-alpha.2 */
    connect(port: number, connectionListener?: () => void): this;
    /** Initiate an IPC connection to `path`. @since 0.0.0-alpha.2 */
    connect(path: string, connectionListener?: () => void): this;

    /**
     * Return bound local address metadata `{ address, family, port }`.
     *
     * @example
     * ```ts
     * import { connect } from "node:net";
     *
     * const socket = connect(8080, "127.0.0.1", () => {
     *   console.log(socket.address());
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    address(): AddressInfo | Record<string, never>;
    /**
     * Write data to the socket.
     *
     * @example
     * ```ts
     * import { connect } from "node:net";
     *
     * const socket = connect(8080, "127.0.0.1");
     * socket.write("PING\r\n");
     * ```
     * @example
     * ```ts
     * import { connect } from "node:net";
     *
     * const socket = connect(8080, "127.0.0.1");
     * socket.write("hello", "utf8", () => console.log("flushed"));
     * ```
     * @since 0.0.0-alpha.2
     */
    write(chunk: string | Uint8Array, callback?: (err?: Error | null) => void): boolean;
    /** Write string data with explicit encoding to the socket. @since 0.0.0-alpha.2 */
    write(chunk: string, encoding: string, callback?: (err?: Error | null) => void): boolean;
    /**
     * Half-close the writable side of the socket.
     *
     * @example
     * ```ts
     * import { connect } from "node:net";
     *
     * const socket = connect(8080, "127.0.0.1");
     * socket.end();
     * ```
     * @example
     * ```ts
     * import { connect } from "node:net";
     *
     * const socket = connect(8080, "127.0.0.1");
     * socket.end("bye\n", "utf8", () => console.log("finished"));
     * ```
     * @since 0.0.0-alpha.2
     */
    end(callback?: () => void): this;
    /** Write a final chunk and half-close the writable side. @since 0.0.0-alpha.2 */
    end(chunk: string | Uint8Array, callback?: () => void): this;
    /** Write a final string chunk with encoding and half-close the writable side. @since 0.0.0-alpha.2 */
    end(chunk: string, encoding: string, callback?: () => void): this;
    /**
     * Close the socket immediately and emit `"close"`.
     *
     * @example
     * ```ts
     * import { connect } from "node:net";
     *
     * const socket = connect(8080, "127.0.0.1");
     * socket.destroy();
     * ```
     * @since 0.0.0-alpha.2
     */
    destroy(error?: Error): this;
    /**
     * Close the socket after pending writes drain.
     *
     * @example
     * ```ts
     * import { connect } from "node:net";
     *
     * const socket = connect(8080, "127.0.0.1");
     * socket.write("final\n");
     * socket.destroySoon();
     * ```
     * @since 0.0.0-alpha.2
     */
    destroySoon(): void;
    /**
     * Pause `"data"` event emission.
     *
     * @example
     * ```ts
     * import { connect } from "node:net";
     *
     * const socket = connect(8080, "127.0.0.1");
     * socket.pause();
     * ```
     * @since 0.0.0-alpha.2
     */
    pause(): this;
    /**
     * Resume `"data"` event emission.
     *
     * @example
     * ```ts
     * import { connect } from "node:net";
     *
     * const socket = connect(8080, "127.0.0.1");
     * socket.pause().resume();
     * ```
     * @since 0.0.0-alpha.2
     */
    resume(): this;
    /**
     * Read buffered bytes from the socket.
     *
     * @example
     * ```ts
     * import { connect } from "node:net";
     *
     * const socket = connect(8080, "127.0.0.1");
     * socket.on("readable", () => {
     *   console.log(socket.read());
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    read(size?: number): any;
    /**
     * Set character encoding for emitted `"data"` chunks.
     *
     * @example
     * ```ts
     * import { connect } from "node:net";
     *
     * const socket = connect(8080, "127.0.0.1");
     * socket.setEncoding("utf8");
     * ```
     * @since 0.0.0-alpha.2
     */
    setEncoding(encoding?: string): this;
    /**
     * Set socket inactivity timeout in milliseconds (`0` disables timeout).
     *
     * @example
     * ```ts
     * import { connect } from "node:net";
     *
     * const socket = connect(8080, "127.0.0.1");
     * socket.setTimeout(5000, () => socket.destroy());
     * ```
     * @since 0.0.0-alpha.2
     */
    setTimeout(timeout: number, callback?: () => void): this;
    /**
     * Enable or disable `TCP_NODELAY`.
     *
     * @example
     * ```ts
     * import { connect } from "node:net";
     *
     * const socket = connect(8080, "127.0.0.1");
     * socket.setNoDelay(true);
     * ```
     * @since 0.0.0-alpha.2
     */
    setNoDelay(noDelay?: boolean): this;
    /**
     * Enable or disable TCP keep-alive probes.
     *
     * @example
     * ```ts
     * import { connect } from "node:net";
     *
     * const socket = connect(8080, "127.0.0.1");
     * socket.setKeepAlive(true, 10_000);
     * ```
     * @since 0.0.0-alpha.2
     */
    setKeepAlive(enable?: boolean, initialDelay?: number): this;
    /**
     * Keep the event loop active while the socket is open.
     *
     * @example
     * ```ts
     * import { connect } from "node:net";
     *
     * const socket = connect(8080, "127.0.0.1");
     * socket.ref();
     * ```
     * @since 0.0.0-alpha.2
     */
    ref(): this;
    /**
     * Allow the event loop to exit if this socket is the only active handle.
     *
     * @example
     * ```ts
     * import { connect } from "node:net";
     *
     * const socket = connect(8080, "127.0.0.1");
     * socket.unref();
     * ```
     * @since 0.0.0-alpha.2
     */
    unref(): this;
    /**
     * Send TCP RST and destroy the socket immediately.
     *
     * @example
     * ```ts
     * import { connect } from "node:net";
     *
     * const socket = connect(8080, "127.0.0.1");
     * socket.resetAndDestroy();
     * ```
     * @since 0.0.0-alpha.2
     */
    resetAndDestroy(): this;
    /**
     * Pipe received data into `destination`.
     *
     * @example
     * ```ts
     * import { createServer } from "node:net";
     *
     * const server = createServer((socket) => {
     *   socket.pipe(socket);
     * });
     * server.listen(0, "127.0.0.1");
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
     * import { connect } from "node:net";
     *
     * const socket = connect(8080, "127.0.0.1");
     * socket.on("data", (chunk) => console.log(chunk));
     * ```
     * @since 0.0.0-alpha.2
     */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register a one-time event listener.
     *
     * @example
     * ```ts
     * import { connect } from "node:net";
     *
     * const socket = connect(8080, "127.0.0.1");
     * socket.once("close", () => console.log("closed"));
     * ```
     * @since 0.0.0-alpha.2
     */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove an event listener.
     *
     * @example
     * ```ts
     * import { connect } from "node:net";
     *
     * const socket = connect(8080, "127.0.0.1");
     * const onData = (chunk: unknown) => console.log(chunk);
     * socket.on("data", onData).off("data", onData);
     * ```
     * @since 0.0.0-alpha.2
     */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register an event listener.
     *
     * @example
     * ```ts
     * import { connect } from "node:net";
     *
     * const socket = connect(8080, "127.0.0.1");
     * socket.addListener("connect", () => console.log("connected"));
     * ```
     * @since 0.0.0-alpha.2
     */
    addListener(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove an event listener.
     *
     * @example
     * ```ts
     * import { connect } from "node:net";
     *
     * const socket = connect(8080, "127.0.0.1");
     * const onEnd = () => {};
     * socket.addListener("end", onEnd).removeListener("end", onEnd);
     * ```
     * @since 0.0.0-alpha.2
     */
    removeListener(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove all listeners for `eventName` or all events.
     *
     * @example
     * ```ts
     * import { connect } from "node:net";
     *
     * const socket = connect(8080, "127.0.0.1");
     * socket.removeAllListeners("data");
     * ```
     * @since 0.0.0-alpha.2
     */
    removeAllListeners(eventName?: string | symbol): this;
    /**
     * Synchronously emit an event.
     *
     * @example
     * ```ts
     * import { Socket } from "node:net";
     *
     * const socket = new Socket();
     * socket.on("custom", (val) => console.log(val));
     * socket.emit("custom", 123);
     * ```
     * @since 0.0.0-alpha.2
     */
    emit(eventName: string | symbol, ...args: any[]): boolean;
    /**
     * Return registered listeners for `eventName`.
     *
     * @example
     * ```ts
     * import { Socket } from "node:net";
     *
     * const socket = new Socket();
     * socket.on("data", () => {});
     * console.log(socket.listeners("data").length);
     * ```
     * @since 0.0.0-alpha.2
     */
    listeners(eventName: string | symbol): Array<(...args: any[]) => void>;
    /**
     * Return listener count for `eventName`.
     *
     * @example
     * ```ts
     * import { Socket } from "node:net";
     *
     * const socket = new Socket();
     * socket.on("close", () => {});
     * console.log(socket.listenerCount("close")); // 1
     * ```
     * @since 0.0.0-alpha.2
     */
    listenerCount(eventName: string | symbol, listener?: (...args: any[]) => void): number;
    /**
     * Return all registered event names.
     *
     * @example
     * ```ts
     * import { Socket } from "node:net";
     *
     * const socket = new Socket();
     * socket.on("data", () => {});
     * console.log(socket.eventNames());
     * ```
     * @since 0.0.0-alpha.2
     */
    eventNames(): Array<string | symbol>;
    /**
     * Iterate asynchronously over received socket chunks.
     *
     * @example
     * ```ts
     * import { connect } from "node:net";
     *
     * const socket = connect(8080, "127.0.0.1");
     * for await (const chunk of socket) {
     *   console.log(chunk);
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncIterator](): AsyncIterableIterator<any>;
    /**
     * Destroy the socket when disposed via `await using`.
     *
     * @since 0.0.0-alpha.2
          * @example
     * ```ts
     * import { connect } from "node:net";
     * const socket = connect(8080, "127.0.0.1");
     * await socket[Symbol.asyncDispose]();
     * ```
*/
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * TCP or IPC listening server accepting inbound `Socket` connections.
   *
   * @since 0.0.0-alpha.2
   */
  export class Server {
    /** `true` while the server is actively listening for connections. @since 0.0.0-alpha.2 */
    readonly listening: boolean;
    /** Maximum concurrent connections accepted by this server. @since 0.0.0-alpha.2 */
    maxConnections: number;

    /**
     * Construct a `Server` with an optional `"connection"` listener.
     *
     * @param connectionListener Callback invoked for each accepted `Socket`.
     * @example
     * ```ts
     * import { Server } from "node:net";
     *
     * const server = new Server((socket) => {
     *   socket.end("bye\n");
     * });
     * server.listen(0, "127.0.0.1");
     * ```
     * @example
     * ```ts
     * import { Server } from "node:net";
     *
     * const server = new Server({ allowHalfOpen: true, noDelay: true }, (socket) => {
     *   socket.end("ok\n");
     * });
     * server.listen(0, "127.0.0.1");
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(connectionListener?: (socket: Socket) => void);
    /**
     * Construct a `Server` with explicit `options` and optional `"connection"` listener.
     *
     * @param options Server socket configuration.
     * @param connectionListener Callback invoked for each accepted `Socket`.
     * @since 0.0.0-alpha.2
     */
    constructor(options?: ServerOpts, connectionListener?: (socket: Socket) => void);

    /**
     * Start listening for TCP connections on `port`.
     *
     * @example
     * ```ts
     * import { createServer } from "node:net";
     *
     * const server = createServer();
     * server.listen(8080, "127.0.0.1", () => {
     *   console.log("listening:", server.address());
     * });
     * ```
     * @example
     * ```ts
     * import { createServer } from "node:net";
     *
     * const server = createServer();
     * server.listen("/tmp/vael.sock", () => console.log("IPC ready"));
     * ```
     * @example
     * ```ts
     * import { createServer } from "node:net";
     *
     * const server = createServer();
     * server.listen({ port: 0, host: "127.0.0.1", exclusive: true });
     * ```
     * @since 0.0.0-alpha.2
     */
    listen(
      port?: number,
      hostname?: string,
      backlog?: number,
      listeningListener?: () => void,
    ): this;
    /** Start listening on `port` with optional hostname and listener. @since 0.0.0-alpha.2 */
    listen(port?: number, hostname?: string, listeningListener?: () => void): this;
    /** Start listening on `port` with optional backlog and listener. @since 0.0.0-alpha.2 */
    listen(port?: number, backlog?: number, listeningListener?: () => void): this;
    /** Start listening on `port` with optional listener. @since 0.0.0-alpha.2 */
    listen(port?: number, listeningListener?: () => void): this;
    /** Start listening on an IPC `path`. @since 0.0.0-alpha.2 */
    listen(path: string, backlog?: number, listeningListener?: () => void): this;
    /** Start listening on an IPC `path` with optional listener. @since 0.0.0-alpha.2 */
    listen(path: string, listeningListener?: () => void): this;
    /** Start listening using a `ListenOptions` object. @since 0.0.0-alpha.2 */
    listen(options: ListenOptions, listeningListener?: () => void): this;

    /**
     * Stop accepting new connections and close once existing connections end.
     *
     * @example
     * ```ts
     * import { createServer } from "node:net";
     *
     * const server = createServer();
     * server.listen(0, () => server.close(() => console.log("closed")));
     * ```
     * @since 0.0.0-alpha.2
     */
    close(callback?: (err?: Error) => void): this;
    /**
     * Return the bound socket address (`AddressInfo`, IPC string, or `null`).
     *
     * @example
     * ```ts
     * import { createServer } from "node:net";
     *
     * const server = createServer().listen(0, "127.0.0.1", () => {
     *   console.log(server.address());
     *   server.close();
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    address(): AddressInfo | string | null;
    /**
     * Asynchronously retrieve the current number of active connections.
     *
     * @example
     * ```ts
     * import { createServer } from "node:net";
     *
     * const server = createServer().listen(0, "127.0.0.1");
     * server.getConnections((err, count) => {
     *   if (!err) console.log("active:", count);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    getConnections(cb: (error: Error | null, count: number) => void): this;
    /**
     * Immediately destroy all open connections handled by this server.
     *
     * @since 0.0.0-alpha.2
          * @example
     * ```ts
     * import { createServer } from "node:net";
     * const server = createServer();
     * server.closeAllConnections();
     * ```
*/
    closeAllConnections(): void;
    /**
     * Keep the event loop active while the server is listening.
     *
     * @example
     * ```ts
     * import { createServer } from "node:net";
     *
     * const server = createServer().listen(0);
     * server.unref().ref();
     * ```
     * @since 0.0.0-alpha.2
     */
    ref(): this;
    /**
     * Allow the event loop to exit even if the server is listening.
     *
     * @example
     * ```ts
     * import { createServer } from "node:net";
     *
     * const server = createServer().listen(0);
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
     * import { createServer } from "node:net";
     *
     * const server = createServer();
     * server.on("connection", (socket) => socket.end("ok\n"));
     * ```
     * @since 0.0.0-alpha.2
     */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register a one-time event listener.
     *
     * @example
     * ```ts
     * import { createServer } from "node:net";
     *
     * const server = createServer();
     * server.once("listening", () => console.log("ready"));
     * ```
     * @since 0.0.0-alpha.2
     */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove an event listener.
     *
     * @example
     * ```ts
     * import { createServer } from "node:net";
     *
     * const server = createServer();
     * const onErr = (err: Error) => console.error(err);
     * server.on("error", onErr).off("error", onErr);
     * ```
     * @since 0.0.0-alpha.2
     */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register an event listener.
     *
     * @example
     * ```ts
     * import { createServer } from "node:net";
     *
     * const server = createServer();
     * server.addListener("close", () => console.log("server closed"));
     * ```
     * @since 0.0.0-alpha.2
     */
    addListener(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove an event listener.
     *
     * @example
     * ```ts
     * import { createServer } from "node:net";
     *
     * const server = createServer();
     * const onClose = () => {};
     * server.addListener("close", onClose).removeListener("close", onClose);
     * ```
     * @since 0.0.0-alpha.2
     */
    removeListener(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove all listeners for `eventName` or all events.
     *
     * @example
     * ```ts
     * import { createServer } from "node:net";
     *
     * const server = createServer();
     * server.removeAllListeners("connection");
     * ```
     * @since 0.0.0-alpha.2
     */
    removeAllListeners(eventName?: string | symbol): this;
    /**
     * Synchronously emit an event.
     *
     * @example
     * ```ts
     * import { createServer } from "node:net";
     *
     * const server = createServer();
     * server.on("drop", () => console.log("dropped"));
     * server.emit("drop");
     * ```
     * @since 0.0.0-alpha.2
     */
    emit(eventName: string | symbol, ...args: any[]): boolean;
    /**
     * Return registered listeners for `eventName`.
     *
     * @example
     * ```ts
     * import { createServer } from "node:net";
     *
     * const server = createServer();
     * server.on("connection", () => {});
     * console.log(server.listeners("connection").length);
     * ```
     * @since 0.0.0-alpha.2
     */
    listeners(eventName: string | symbol): Array<(...args: any[]) => void>;
    /**
     * Return listener count for `eventName`.
     *
     * @example
     * ```ts
     * import { createServer } from "node:net";
     *
     * const server = createServer();
     * console.log(server.listenerCount("connection"));
     * ```
     * @since 0.0.0-alpha.2
     */
    listenerCount(eventName: string | symbol, listener?: (...args: any[]) => void): number;
    /**
     * Return all registered event names.
     *
     * @example
     * ```ts
     * import { createServer } from "node:net";
     *
     * const server = createServer();
     * server.on("listening", () => {});
     * console.log(server.eventNames());
     * ```
     * @since 0.0.0-alpha.2
     */
    eventNames(): Array<string | symbol>;
    /**
     * Close the server asynchronously when disposed via `await using`.
     *
     * @example
     * ```ts
     * import { createServer } from "node:net";
     *
     * {
     *   await using server = createServer().listen(0, "127.0.0.1");
     *   console.log(server.address());
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * Create a new TCP or IPC `Server`.
   *
   * @param connectionListener Optional `"connection"` event listener.
   * @returns New `Server` instance.
   * @example
   * ```ts
   * import { createServer } from "node:net";
   *
   * const server = createServer((socket) => {
   *   socket.end("pong\n");
   * });
   * server.listen(0, "127.0.0.1");
   * ```
   * @example
   * ```ts
   * import { createServer } from "node:net";
   *
   * const server = createServer({ pauseOnConnect: true }, (socket) => {
   *   socket.resume();
   *   socket.end("ok\n");
   * });
   * server.listen(0, "127.0.0.1");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function createServer(connectionListener?: (socket: Socket) => void): Server;
  /**
   * Create a new TCP or IPC `Server` with explicit `options`.
   *
   * @param options Server socket options.
   * @param connectionListener Optional `"connection"` event listener.
   * @returns New `Server` instance.
   * @since 0.0.0-alpha.2
   */
  export function createServer(
    options?: ServerOpts,
    connectionListener?: (socket: Socket) => void,
  ): Server;

  /**
   * Open a TCP or IPC socket connection using `options`.
   *
   * @param options TCP or IPC connection options.
   * @param connectionListener Optional `"connect"` listener.
   * @returns Connected `Socket`.
   * @example
   * ```ts
   * import { createConnection } from "node:net";
   *
   * const socket = createConnection({ port: 8080, host: "127.0.0.1" }, () => {
   *   socket.end("hello\n");
   * });
   * ```
   * @example
   * ```ts
   * import { createConnection } from "node:net";
   *
   * const socket = createConnection(8080, "127.0.0.1", () => {
   *   socket.write("ping\n");
   * });
   * ```
   * @example
   * ```ts
   * import { createConnection } from "node:net";
   *
   * const ipc = createConnection("/tmp/service.sock", () => {
   *   ipc.end("status\n");
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function createConnection(
    options: SocketConnectOpts,
    connectionListener?: () => void,
  ): Socket;
  /**
   * Open a TCP socket connection to `port` and optional `host`.
   *
   * @param port Target TCP port.
   * @param host Target hostname or IP (default `"localhost"`).
   * @param connectionListener Optional `"connect"` listener.
   * @returns Connected `Socket`.
   * @since 0.0.0-alpha.2
   */
  export function createConnection(
    port: number,
    host?: string,
    connectionListener?: () => void,
  ): Socket;
  /**
   * Open an IPC socket connection to `path`.
   *
   * @param path Unix socket or Windows named pipe path.
   * @param connectionListener Optional `"connect"` listener.
   * @returns Connected `Socket`.
   * @since 0.0.0-alpha.2
   */
  export function createConnection(path: string, connectionListener?: () => void): Socket;

  /**
   * Alias for `createConnection(options, connectionListener)`.
   *
   * @example
   * ```ts
   * import { connect } from "node:net";
   *
   * const client = connect({ port: 8080, host: "127.0.0.1" }, () => {
   *   client.end("GET / HTTP/1.0\r\n\r\n");
   * });
   * ```
   * @example
   * ```ts
   * import { connect } from "node:net";
   *
   * const client = connect(8080, "127.0.0.1", () => client.end("hi\n"));
   * ```
   * @example
   * ```ts
   * import { connect } from "node:net";
   *
   * const ipc = connect("/tmp/vael.sock", () => ipc.end("ping\n"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function connect(options: SocketConnectOpts, connectionListener?: () => void): Socket;
  /**
   * Alias for `createConnection(port, host, connectionListener)`.
   *
   * @since 0.0.0-alpha.2
   */
  export function connect(port: number, host?: string, connectionListener?: () => void): Socket;
  /**
   * Alias for `createConnection(path, connectionListener)`.
   *
   * @since 0.0.0-alpha.2
   */
  export function connect(path: string, connectionListener?: () => void): Socket;

  /**
   * Test whether `input` is an IPv4 (`4`), IPv6 (`6`), or invalid (`0`) IP address.
   *
   * @param input Address string to inspect.
   * @returns `4`, `6`, or `0`.
   * @example
   * ```ts
   * import { isIP } from "node:net";
   *
   * console.log(isIP("127.0.0.1")); // 4
   * console.log(isIP("::1"));       // 6
   * console.log(isIP("localhost")); // 0
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isIP(input: string): 0 | 4 | 6;

  /**
   * Return `true` if `input` is a valid IPv4 address.
   *
   * @param input Address string to inspect.
   * @returns `true` if `input` is IPv4, otherwise `false`.
   * @example
   * ```ts
   * import { isIPv4 } from "node:net";
   *
   * console.log(isIPv4("192.168.0.1")); // true
   * console.log(isIPv4("::1"));         // false
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isIPv4(input: string): boolean;

  /**
   * Return `true` if `input` is a valid IPv6 address.
   *
   * @param input Address string to inspect.
   * @returns `true` if `input` is IPv6, otherwise `false`.
   * @example
   * ```ts
   * import { isIPv6 } from "node:net";
   *
   * console.log(isIPv6("::1"));       // true
   * console.log(isIPv6("127.0.0.1")); // false
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isIPv6(input: string): boolean;

  /**
   * Return the process-wide default for the `autoSelectFamily` socket option.
   *
   * @returns `true` if Happy Eyeballs auto-selection is enabled by default.
   * @example
   * ```ts
   * import { getDefaultAutoSelectFamily } from "node:net";
   *
   * console.log(getDefaultAutoSelectFamily());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function getDefaultAutoSelectFamily(): boolean;

  /**
   * Set the process-wide default for the `autoSelectFamily` socket option.
   *
   * @param value New default boolean value.
   * @example
   * ```ts
   * import { setDefaultAutoSelectFamily } from "node:net";
   *
   * setDefaultAutoSelectFamily(true);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function setDefaultAutoSelectFamily(value: boolean): void;

  /**
   * Return the process-wide default `autoSelectFamilyAttemptTimeout` in milliseconds.
   *
   * @returns Timeout in milliseconds.
   * @example
   * ```ts
   * import { getDefaultAutoSelectFamilyAttemptTimeout } from "node:net";
   *
   * console.log(getDefaultAutoSelectFamilyAttemptTimeout());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function getDefaultAutoSelectFamilyAttemptTimeout(): number;

  /**
   * Set the process-wide default `autoSelectFamilyAttemptTimeout` in milliseconds.
   *
   * @param value Positive integer timeout in milliseconds.
   * @example
   * ```ts
   * import { setDefaultAutoSelectFamilyAttemptTimeout } from "node:net";
   *
   * setDefaultAutoSelectFamilyAttemptTimeout(250);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function setDefaultAutoSelectFamilyAttemptTimeout(value: number): void;

  /**
   * Default export mirroring `node:net` named exports.
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    /** `BlockList` constructor. @since 0.0.0-alpha.2 */
    BlockList: typeof BlockList;
    /** `Server` constructor. @since 0.0.0-alpha.2 */
    Server: typeof Server;
    /** `Socket` constructor. @since 0.0.0-alpha.2 */
    Socket: typeof Socket;
    /** `SocketAddress` constructor. @since 0.0.0-alpha.2 */
    SocketAddress: typeof SocketAddress;
    /** Open a socket connection. @since 0.0.0-alpha.2 */
    connect: typeof connect;
    /** Open a socket connection. @since 0.0.0-alpha.2 */
    createConnection: typeof createConnection;
    /** Create a TCP/IPC server. @since 0.0.0-alpha.2 */
    createServer: typeof createServer;
    /** Get default `autoSelectFamily` setting. @since 0.0.0-alpha.2 */
    getDefaultAutoSelectFamily: typeof getDefaultAutoSelectFamily;
    /** Get default `autoSelectFamilyAttemptTimeout` setting. @since 0.0.0-alpha.2 */
    getDefaultAutoSelectFamilyAttemptTimeout: typeof getDefaultAutoSelectFamilyAttemptTimeout;
    /** Classify an IP string (`0`, `4`, or `6`). @since 0.0.0-alpha.2 */
    isIP: typeof isIP;
    /** Return `true` if `input` is IPv4. @since 0.0.0-alpha.2 */
    isIPv4: typeof isIPv4;
    /** Return `true` if `input` is IPv6. @since 0.0.0-alpha.2 */
    isIPv6: typeof isIPv6;
    /** Set default `autoSelectFamily` setting. @since 0.0.0-alpha.2 */
    setDefaultAutoSelectFamily: typeof setDefaultAutoSelectFamily;
    /** Set default `autoSelectFamilyAttemptTimeout` setting. @since 0.0.0-alpha.2 */
    setDefaultAutoSelectFamilyAttemptTimeout: typeof setDefaultAutoSelectFamilyAttemptTimeout;
  };
  /**
   * Default export object providing the `node:net` API.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
