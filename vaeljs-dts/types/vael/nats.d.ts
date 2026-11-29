/**
 * Async NATS messaging and JetStream client (`vael:nats`).
 *
 * Available in the `vjs` (`vaeljs`) runtime only when built with the opt-in
 * `vael-nats` (or `vael-messaging`) Cargo feature; absent in default builds
 * and in `vjs-lite`.
 *
 * @example
 * ```ts
 * import { connect } from "vael:nats";
 *
 * const nc = await connect({ host: "127.0.0.1", port: 4222 });
 * try {
 *   await nc.publish("jobs.created", JSON.stringify({ id: 1 }));
 *   await nc.flush();
 * } finally {
 *   await nc.close();
 * }
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "vael:nats" {
  /**
   * Stable screaming-snake-case error codes reported on `NatsError.code`.
   *
   * @since 0.0.0-alpha.2
   */
  export type NatsErrorCode =
    | "VAEL_NATS_CONFIG"
    | "VAEL_NATS_CONNECT"
    | "VAEL_NATS_TLS"
    | "VAEL_NATS_AUTH"
    | "VAEL_NATS_TIMEOUT"
    | "VAEL_NATS_PROTOCOL"
    | "VAEL_NATS_SERVER"
    | "VAEL_NATS_LIMIT"
    | "VAEL_NATS_CLOSED"
    | "VAEL_NATS_IO"
    | "VAEL_NATS_NOT_FOUND";

  /**
   * Redacted NATS client error carrying a stable `NatsErrorCode`.
   *
   * @since 0.0.0-alpha.2
   */
  export class NatsError extends Error {
    /** Error name (`"NatsError"`). @since 0.0.0-alpha.2 */
    override name: "NatsError";
    /** Machine-readable NATS error code. @since 0.0.0-alpha.2 */
    code: NatsErrorCode;

    /**
     * Construct a `NatsError`.
     *
     * @param code Machine-readable `NatsErrorCode`.
     * @param message Human-readable redacted error description.
     * @since 0.0.0-alpha.2
     */
    constructor(code: NatsErrorCode, message: string);
  }

  /**
   * Connection configuration accepted by `connect(options)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface NatsConnectOptions {
    /** Server hostname or IP address (required). @since 0.0.0-alpha.2 */
    host: string;
    /** Server TCP port (`1..=65535`, default `4222`). @since 0.0.0-alpha.2 */
    port?: number;
    /** Optional username for `CONNECT` authentication. @since 0.0.0-alpha.2 */
    user?: string;
    /** Optional password for `CONNECT` authentication. @since 0.0.0-alpha.2 */
    pass?: string;
    /** Optional bearer auth token for `CONNECT` authentication. @since 0.0.0-alpha.2 */
    token?: string;
    /** Optional client name sent in `CONNECT`. @since 0.0.0-alpha.2 */
    name?: string;
    /** Enable fail-closed rustls TLS upgrade (default `false`). @since 0.0.0-alpha.2 */
    tls?: boolean;
    /** TCP/TLS connect timeout in milliseconds (`1..=300000`). @since 0.0.0-alpha.2 */
    connectTimeoutMs?: number;
    /** Default timeout in milliseconds for `request()` and `flush()` (`1..=300000`). @since 0.0.0-alpha.2 */
    requestTimeoutMs?: number;
  }

  /**
   * Options accepted by `NatsClient.publish()` and `NatsMessage.respond()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface NatsPublishOptions {
    /** Optional reply-to subject for request/reply routing. @since 0.0.0-alpha.2 */
    reply?: string;
    /** Optional NATS message headers (`HPUB` / `HMSG`). @since 0.0.0-alpha.2 */
    headers?: Record<string, string | readonly string[]>;
  }

  /**
   * Options accepted by `NatsClient.request()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface NatsRequestOptions {
    /** Optional NATS message headers. @since 0.0.0-alpha.2 */
    headers?: Record<string, string | readonly string[]>;
    /** Request deadline in milliseconds (`1..=300000`). @since 0.0.0-alpha.2 */
    timeoutMs?: number;
  }

  /**
   * Options accepted by `NatsClient.subscribe()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface NatsSubscribeOptions {
    /** Optional queue group name for load-balanced delivery. @since 0.0.0-alpha.2 */
    queue?: string;
    /** Automatically unsubscribe after receiving at most `max` messages. @since 0.0.0-alpha.2 */
    max?: number;
  }

  /**
   * Message received from a NATS subscription, request reply, or JetStream pull.
   *
   * @since 0.0.0-alpha.2
   */
  export interface NatsMessage {
    /** Subject on which the message was delivered. @since 0.0.0-alpha.2 */
    readonly subject: string;
    /** Optional reply subject for `respond()` / JetStream acknowledgments. @since 0.0.0-alpha.2 */
    readonly reply?: string;
    /** Raw payload bytes. @since 0.0.0-alpha.2 */
    readonly data: Uint8Array;
    /** Parsed multi-value NATS headers, if present. @since 0.0.0-alpha.2 */
    readonly headers?: Record<string, readonly string[]>;
    /** Optional NATS status code (e.g., `503` for no-responders). @since 0.0.0-alpha.2 */
    readonly status?: number;
    /** Decode `data` as UTF-8 text. @since 0.0.0-alpha.2 */
    string(): string;
    /** Decode `data` as UTF-8 and parse as JSON. @since 0.0.0-alpha.2 */
    json<T = unknown>(): T;
    /** Publish a reply to `msg.reply`. Throws `NatsError` if no `reply` is present. @since 0.0.0-alpha.2 */
    respond(payload?: string | Uint8Array, options?: NatsPublishOptions): Promise<void>;
    /** Send a JetStream positive acknowledgment (`+ACK`) if `reply` is present. @since 0.0.0-alpha.2 */
    ack(): Promise<void>;
    /** Send a JetStream negative acknowledgment (`-NAK`) if `reply` is present. @since 0.0.0-alpha.2 */
    nak(): Promise<void>;
    /** Send a JetStream terminal acknowledgment (`+TERM`) if `reply` is present. @since 0.0.0-alpha.2 */
    term(): Promise<void>;
    /** Notify JetStream that work is still in progress (`+WPI`) to reset ack wait if `reply` is present. @since 0.0.0-alpha.2 */
    inProgress(): Promise<void>;
  }

  /**
   * Active NATS subscription returned by `NatsClient.subscribe()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface NatsSubscription {
    /** Await the next delivered message, or `null` once unsubscribed or exhausted. @since 0.0.0-alpha.2 */
    next(): Promise<NatsMessage | null>;
    /** Unsubscribe and stop receiving further messages. @since 0.0.0-alpha.2 */
    unsubscribe(): Promise<void>;
    /** Iterate asynchronously over incoming messages (`for await (const msg of sub)`). @since 0.0.0-alpha.2 */
    [Symbol.asyncIterator](): AsyncIterableIterator<NatsMessage>;
  }

  /**
   * Options accepted by `JetStreamClient.publish()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface JetStreamPublishOptions {
    /** Optional deduplication message ID (`Nats-Msg-Id` header). @since 0.0.0-alpha.2 */
    msgId?: string;
    /** Publish acknowledgment deadline in milliseconds (`1..=300000`). @since 0.0.0-alpha.2 */
    timeoutMs?: number;
  }

  /**
   * Options accepted by `JetStreamClient.fetch()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface JetStreamFetchOptions {
    /** Maximum number of messages to pull (`1..=1024`). @since 0.0.0-alpha.2 */
    maxMessages?: number;
    /** Pull expiration timeout in milliseconds (`1..=300000`). @since 0.0.0-alpha.2 */
    expiresMs?: number;
  }

  /**
   * Server acknowledgment returned by `JetStreamClient.publish()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface JetStreamAck {
    /** Stream that persisted the message. @since 0.0.0-alpha.2 */
    readonly stream: string;
    /** Assigned stream sequence number. @since 0.0.0-alpha.2 */
    readonly seq: number;
    /** `true` if the server deduplicated this message by `msgId`. @since 0.0.0-alpha.2 */
    readonly duplicate: boolean;
  }

  /**
   * JetStream client facade returned by `NatsClient.jetstream()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface JetStreamClient {
    /** Publish a message to a JetStream subject and await server acknowledgment. @since 0.0.0-alpha.2 */
    publish(
      subject: string,
      payload?: string | Uint8Array,
      options?: JetStreamPublishOptions,
    ): Promise<JetStreamAck>;
    /** Retrieve JetStream stream metadata via `$JS.API.STREAM.INFO`. @since 0.0.0-alpha.2 */
    streamInfo(stream: string): Promise<Record<string, unknown>>;
    /** Create or update a JetStream stream via `$JS.API.STREAM.CREATE`. @since 0.0.0-alpha.2 */
    createStream(config: Record<string, unknown>): Promise<Record<string, unknown>>;
    /** Delete a JetStream stream via `$JS.API.STREAM.DELETE`. @since 0.0.0-alpha.2 */
    deleteStream(stream: string): Promise<Record<string, unknown>>;
    /** Create or update a JetStream durable/ephemeral consumer. @since 0.0.0-alpha.2 */
    createConsumer(
      stream: string,
      config: Record<string, unknown>,
    ): Promise<Record<string, unknown>>;
    /** Pull up to `options.maxMessages` messages from a JetStream pull consumer. @since 0.0.0-alpha.2 */
    fetch(
      stream: string,
      consumer: string,
      options?: JetStreamFetchOptions,
    ): Promise<NatsMessage[]>;
  }

  /**
   * Connected async NATS client handle returned by `connect()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface NatsClient {
    /** Publish `payload` to `subject`. @since 0.0.0-alpha.2 */
    publish(
      subject: string,
      payload?: string | Uint8Array,
      options?: NatsPublishOptions,
    ): Promise<void>;
    /** Send a request to `subject` and await a single `NatsMessage` reply. @since 0.0.0-alpha.2 */
    request(
      subject: string,
      payload?: string | Uint8Array,
      options?: NatsRequestOptions,
    ): Promise<NatsMessage>;
    /** Synchronously create a subscription to `subject` (supporting `*` and `>` wildcards). @since 0.0.0-alpha.2 */
    subscribe(subject: string, options?: NatsSubscribeOptions): NatsSubscription;
    /** Send `PING` and await `PONG` round-trip to flush outbound frames. @since 0.0.0-alpha.2 */
    flush(): Promise<void>;
    /** Return a `JetStreamClient` bound to this NATS connection. @since 0.0.0-alpha.2 */
    jetstream(): JetStreamClient;
    /** Close the NATS connection immediately. Idempotent. @since 0.0.0-alpha.2 */
    close(): Promise<void>;
    /** Close the connection asynchronously when disposed via `await using`. @since 0.0.0-alpha.2 */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * Connect asynchronously to a NATS server (`vael-nats` feature required).
   *
   * @param options NATS connection options.
   * @returns Promise resolving to a connected `NatsClient`.
   * @throws {TypeError} on invalid argument types.
   * @throws {NatsError} on connection, authentication, TLS, or timeout failures.
   * @since 0.0.0-alpha.2
   */
  export function connect(options: NatsConnectOptions): Promise<NatsClient>;
}
