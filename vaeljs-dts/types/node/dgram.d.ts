/**
 * UDP sockets on native `vjs` and `vjs-lite`. Not available in virtual-FS-only runtimes.
 *
 * @example
 * ```ts
 * import { createSocket } from "node:dgram";
 * const socket = createSocket("udp4");
 * socket.on("error", (error) => {
 *   console.error(error);
 *   socket.close();
 * });
 * socket.bind(0, "127.0.0.1", () => {
 *   console.log(socket.address());
 *   socket.close();
 * });
 * ```
 *
 * @since 0.0.0-alpha.15
 */
declare module "node:dgram" {
  import type { Buffer } from "node:buffer";
  import { EventEmitter } from "node:events";

  export type SocketType = "udp4" | "udp6";
  /** Binary views use their byte offset and length; shared backing buffers are not supported. */
  export type Datagram = string | ArrayBufferView | readonly (string | ArrayBufferView)[];
  export type SocketError = Error & { code?: string };
  export type SendCallback = (error: SocketError | null, bytes?: number) => void;
  export type MessageListener = (message: Buffer, rinfo: RemoteInfo) => void;

  export interface SocketOptions {
    type: SocketType;
    reuseAddr?: boolean;
    /**
     * Allow multiple sockets to bind the same port (Unix `SO_REUSEPORT`).
     * Not supported on Windows: binding with `reusePort: true` fails
     * with `ENOTSUP` there, matching Node.
     */
    reusePort?: boolean;
    ipv6Only?: boolean;
    /** Desired OS receive buffer size in bytes (`0` leaves the OS default). */
    recvBufferSize?: number;
    /** Desired OS send buffer size in bytes (`0` leaves the OS default). */
    sendBufferSize?: number;
    /** Incoming datagrams from blocked senders are dropped silently. */
    receiveBlockList?: { check(address: string, family: "IPv4" | "IPv6"): boolean };
    /** Sends to blocked destinations fail with `ERR_IP_BLOCKED`. */
    sendBlockList?: { check(address: string, family: "IPv4" | "IPv6"): boolean };
    /** Resolves a destination or explicit bind address in the requested numeric IP family. */
    lookup?: (
      name: string,
      family: 4 | 6,
      callback: (error: Error | null, address?: string, family?: 4 | 6) => void,
    ) => void;
    /** Closes the socket when aborted. */
    signal?: AbortSignal;
  }

  export interface BindOptions {
    /** Port 0 (the default) asks the OS for an ephemeral port. */
    port?: number;
    /** Defaults to the wildcard address for the socket's family. */
    address?: string;
  }

  export interface AddressInfo {
    address: string;
    family: "IPv4" | "IPv6";
    port: number;
  }

  export interface RemoteInfo extends AddressInfo {
    /** Received payload size in bytes. */
    size: number;
  }

  /**
   * A UDP socket. Close it to release the handle and cancel pending work.
   * At most 512 sockets may exist per runtime; creating more throws
   * `ERR_SOCKET_DGRAM_LIMIT`. Hostname resolution is capped at 64
   * concurrent lookups per runtime (`EAGAIN` beyond that) with a 10 s
   * deadline (`ETIMEDOUT`).
   *
   * @since 0.0.0-alpha.15
   */
  export class Socket extends EventEmitter {
    /** Socket type (`"udp4"` or `"udp6"`). @since 0.0.0-alpha.15 */
    readonly type: SocketType;
    /**
     * @example
     * ```ts
     * import { Socket } from "node:dgram";
     * new Socket("udp4").close();
     * ```
     */
    constructor(type: SocketType | SocketOptions, callback?: MessageListener);
    /**
     * Bind to the requested address and emit `"listening"`.
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * socket.bind(0, "127.0.0.1", () => socket.close());
     * ```
     */
    bind(callback?: () => void): this;
    bind(port?: number, callback?: () => void): this;
    bind(port?: number, address?: string, callback?: () => void): this;
    bind(options: BindOptions, callback?: () => void): this;
    /**
     * Synchronous bind. Only numeric addresses are supported (hostnames
     * cannot be resolved synchronously); emits `"listening"` on the
     * next tick like `bind`.
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * socket.bindSync({ port: 0, address: "127.0.0.1" });
     * console.log(socket.address());
     * socket.close();
     * ```
     */
    bindSync(options?: BindOptions): void;
    /**
     * Returns a snapshot of the local address. Fails with `EBADF` before bind.
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * socket.bind(() => {
     *   console.log(socket.address());
     *   socket.close();
     * });
     * ```
     */
    address(): AddressInfo;
    /**
     * Sends up to 65,507 bytes (`udp4`) or 65,527 bytes (`udp6`). An unbound
   * socket binds to an ephemeral port automatically. Beyond 4096 queued
   * sends or 64 MiB of queued payload, excess sends fail asynchronously
   * with `ENOBUFS` via the callback instead of throwing.
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * socket.send("ping", 41234, "127.0.0.1", (error) => {
     *   if (error) console.error(error);
     *   socket.close();
     * });
     * ```
     */
    send(msg: Datagram, port: number, callback?: SendCallback): void;
    send(msg: Datagram, port: number, address?: string, callback?: SendCallback): void;
    send(msg: string | ArrayBufferView, offset: number, length: number, port: number, callback?: SendCallback): void;
    send(msg: string | ArrayBufferView, offset: number, length: number, port: number, address?: string, callback?: SendCallback): void;
    send(msg: Datagram, callback?: SendCallback): void;
    send(msg: string | ArrayBufferView, offset: number, length: number, callback?: SendCallback): void;
    /**
     * Legacy alias of the slice-form `send`.
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * socket.sendto("ping", 0, 4, 41234, "127.0.0.1", () => socket.close());
     * ```
     */
    sendto(msg: string | ArrayBufferView, offset: number, length: number, port: number, callback?: SendCallback): void;
    /**
     * Legacy alias of the slice-form `send`.
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * socket.sendto("ping", 0, 4, 41234, "127.0.0.1", () => socket.close());
     * ```
     */
    sendto(msg: string | ArrayBufferView, offset: number, length: number, port: number, address?: string, callback?: SendCallback): void;
    /**
     * Associates a UDP peer without a handshake. Subsequent sends omit the destination.
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * socket.connect(41234, "127.0.0.1", (error) => {
     *   if (error) console.error(error);
     *   socket.close();
     * });
     * ```
     */
    connect(port: number, callback?: (error?: SocketError) => void): void;
    connect(port: number, address?: string, callback?: (error?: SocketError) => void): void;
    /**
     * Synchronous connect. Only numeric addresses are supported; emits
     * `"connect"` on the next tick like `connect`.
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * socket.connectSync(41234, "127.0.0.1");
     * console.log(socket.remoteAddress());
     * socket.close();
     * ```
     */
    connectSync(port: number, address?: string): void;
    /**
     * Clears the peer while retaining the local bind.
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * socket.connect(41234, "127.0.0.1", (error) => {
     *   if (!error) socket.disconnect();
     *   socket.close();
     * });
     * ```
     */
    disconnect(): void;
    /**
     * Returns the connected peer or throws `ERR_SOCKET_DGRAM_NOT_CONNECTED`.
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * socket.connect(41234, "127.0.0.1", (error) => {
     *   if (!error) console.log(socket.remoteAddress());
     *   socket.close();
     * });
     * ```
     */
    remoteAddress(): AddressInfo;
    /**
     * Releases the socket. Throws `ERR_SOCKET_DGRAM_NOT_RUNNING` if already closed.
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * createSocket("udp4").close();
     * ```
     */
    close(callback?: () => void): this;
    /**
     * Closes the socket and waits for close notification. Safe to repeat.
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * await createSocket("udp4")[Symbol.asyncDispose]();
     * ```
     */
    [Symbol.asyncDispose](): Promise<void>;
    /**
     * Keeps the event loop alive while the socket has pending I/O (the default).
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4").unref();
     * socket.ref().close();
     * ```
     */
    ref(): this;
    /**
     * Allows the event loop to exit while the socket has pending I/O.
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * createSocket("udp4").unref().bind(0, "127.0.0.1");
     * ```
     */
    unref(): this;
    /**
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * socket.bind(() => { socket.setBroadcast(true); socket.close(); });
     * ```
     */
    setBroadcast(flag: boolean): void;
    /**
     * Sets the unicast TTL or IPv6 hop limit (1–255).
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * socket.bind(() => { socket.setTTL(64); socket.close(); });
     * ```
     */
    setTTL(ttl: number): number;
    /**
     * Sets the multicast TTL or IPv6 hop limit (0–255).
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * socket.bind(() => { socket.setMulticastTTL(1); socket.close(); });
     * ```
     */
    setMulticastTTL(ttl: number): number;
    /**
     * Sets multicast loopback; returns the raw `flag` argument, matching Node.
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * socket.bind(() => { socket.setMulticastLoopback(false); socket.close(); });
     * ```
     */
    setMulticastLoopback<T>(flag: T): T;
    /**
     * Sets the outgoing multicast interface: an IPv4 address string for
     * `udp4`, or an interface index (number, numeric string, or scoped
     * address) for `udp6`.
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * socket.bind(() => { socket.setMulticastInterface("127.0.0.1"); socket.close(); });
     * ```
     */
    setMulticastInterface(multiCastInterface: string | number): void;
    /**
     * Returns queued send payload bytes in the JS facade.
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * console.log(socket.getSendQueueSize());
     * socket.close();
     * ```
     */
    getSendQueueSize(): number;
    /**
     * Returns queued send count in the JS facade.
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * console.log(socket.getSendQueueCount());
     * socket.close();
     * ```
     */
    getSendQueueCount(): number;
    /**
     * Joins a group on the default interface, an IPv4 interface address, or an IPv6 interface index.
     * An unbound socket is bound to an ephemeral port first.
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * socket.bind(() => {
     *   try { socket.addMembership("239.255.1.23", "127.0.0.1"); }
     *   finally { socket.close(); }
     * });
     * ```
     */
    addMembership(multicastAddress: string, multicastInterface?: string): void;
    /**
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * socket.bind(() => {
     *   try {
     *     socket.addMembership("239.255.1.23", "127.0.0.1");
     *     socket.dropMembership("239.255.1.23", "127.0.0.1");
     *   } finally { socket.close(); }
     * });
     * ```
     */
    dropMembership(multicastAddress: string, multicastInterface?: string): void;
    /**
     * Joins a source-specific multicast group. Requires a bound socket
     * (`EINVAL` before bind); IPv6 source-specific membership is
     * reported as `ENOTSUP` by the native layer.
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * socket.bind(() => {
     *   try { socket.addSourceSpecificMembership("232.1.2.3", "127.0.0.1", "127.0.0.1"); }
     *   finally { socket.close(); }
     * });
     * ```
     */
    addSourceSpecificMembership(multicastAddress: string, multiCastInterface: string, sourceAddress: string): void;
    /**
     * Leaves a source-specific multicast group. See `addSourceSpecificMembership`.
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * socket.bind(() => {
     *   try { socket.dropSourceSpecificMembership("232.1.2.3", "127.0.0.1", "127.0.0.1"); }
     *   finally { socket.close(); }
     * });
     * ```
     */
    dropSourceSpecificMembership(multicastAddress: string, multiCastInterface: string, sourceAddress: string): void;
    /**
     * Returns the OS receive buffer size in bytes.
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * socket.bind(() => { console.log(socket.getRecvBufferSize()); socket.close(); });
     * ```
     */
    getRecvBufferSize(): number;
    /**
     * Returns the OS send buffer size in bytes.
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * socket.bind(() => { console.log(socket.getSendBufferSize()); socket.close(); });
     * ```
     */
    getSendBufferSize(): number;
    /**
     * Requests a receive buffer size in bytes; the OS may adjust it.
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * socket.bind(() => { socket.setRecvBufferSize(65536); socket.close(); });
     * ```
     */
    setRecvBufferSize(size: number): void;
    /**
     * Requests a send buffer size in bytes; the OS may adjust it.
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * socket.bind(() => { socket.setSendBufferSize(65536); socket.close(); });
     * ```
     */
    setSendBufferSize(size: number): void;
    /**
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * socket.on("close", () => console.log("closed"));
     * socket.close();
     * ```
     */
    on(event: "message", listener: MessageListener): this;
    on(event: "error", listener: (error: SocketError) => void): this;
    on(event: "listening" | "connect" | "close", listener: () => void): this;
    on(event: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * @example
     * ```ts
     * import { createSocket } from "node:dgram";
     * const socket = createSocket("udp4");
     * socket.once("listening", () => socket.close());
     * socket.bind();
     * ```
     */
    once(event: "message", listener: MessageListener): this;
    once(event: "error", listener: (error: SocketError) => void): this;
    once(event: "listening" | "connect" | "close", listener: () => void): this;
    once(event: string | symbol, listener: (...args: any[]) => void): this;
  }

  /**
   * Creates a socket and optionally registers its initial `"message"` listener.
   *
   * @since 0.0.0-alpha.15
   * @example
   * ```ts
   * import { createSocket } from "node:dgram";
   * createSocket("udp4").close();
   * ```
   */
  export function createSocket(type: SocketType | SocketOptions, callback?: MessageListener): Socket;

  const dgram: { createSocket: typeof createSocket; Socket: typeof Socket };
  export default dgram;
}
