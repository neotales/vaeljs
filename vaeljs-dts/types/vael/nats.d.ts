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
 * const nc = await connect({ servers: "nats://127.0.0.1:4222" });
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
    | "VAEL_NATS_ARGUMENT"
    | "VAEL_NATS_CONNECT"
    | "VAEL_NATS_AUTH"
    | "VAEL_NATS_TLS"
    | "VAEL_NATS_TIMEOUT"
    | "VAEL_NATS_NO_RESPONDERS"
    | "VAEL_NATS_CLOSED"
    | "VAEL_NATS_SUBSCRIPTION"
    | "VAEL_NATS_JETSTREAM"
    | "VAEL_NATS_INTERNAL";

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
   * Connection options accepted by `connect(options)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface NatsConnectOptions {
    /** Single NATS server URL or ordered list of server URLs. @since 0.0.0-alpha.2 */
    servers?: string | readonly string[];
    /** Alias for single-server URL. @since 0.0.0-alpha.2 */
    url?: string;
    /** Optional client connection name reported to the NATS server. @since 0.0.0-alpha.2 */
    name?: string;
    /** Optional username for user/password authentication. @since 0.0.0-alpha.2 */
    user?: string;
    /** Optional password for user/password authentication. @since 0.0.0-alpha.2 */
    pass?: string;
    /** Optional bearer token authentication string. @since 0.0.0-alpha.2 */
    token?: string;
    /** Optional NKey seed string for challenge authentication. @since 0.0.0-alpha.2 */
    nkeySeed?: string;
    /** Optional decentralized JWT/NKey `.creds` file contents. @since 0.0.0-alpha.2 */
    credentials?: string;
    /** Require TLS transport when `true`. @since 0.0.0-alpha.2 */
    tls?: boolean;
    /** Optional PEM-encoded CA certificate bundle for TLS verification. @since 0.0.0-alpha.2 */
    tlsCaPem?: string;
    /** TCP/TLS connect timeout in milliseconds. @since 0.0.0-alpha.2 */
    connectTimeoutMs?: number;
    /** Default request timeout in milliseconds. @since 0.0.0-alpha.2 */
    requestTimeoutMs?: number;
    /** Automatically reconnect on disconnect (default `true`). @since 0.0.0-alpha.2 */
    reconnect?: boolean;
    /** Maximum reconnect attempts (`-1` for unlimited). @since 0.0.0-alpha.2 */
    maxReconnects?: number;
  }

  /**
   * Options accepted by `NatsClient.publish()` and `NatsMessage.respond()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface NatsPublishOptions {
    /** Optional reply subject for request/reply messaging. @since 0.0.0-alpha.2 */
    reply?: string;
    /** Optional NATS message headers. @since 0.0.0-alpha.2 */
    headers?: Record<string, string | readonly string[]>;
  }

  /**
   * Options accepted by `NatsClient.request()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface NatsRequestOptions {
    /** Request deadline in milliseconds. @since 0.0.0-alpha.2 */
    timeoutMs?: number;
    /** Optional NATS message headers. @since 0.0.0-alpha.2 */
    headers?: Record<string, string | readonly string[]>;
  }

  /**
   * Options accepted by `NatsClient.subscribe()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface NatsSubscribeOptions {
    /** Queue group name for load-balanced delivery across subscribers. @since 0.0.0-alpha.2 */
    queue?: string;
    /** Automatically unsubscribe after receiving `max` messages. @since 0.0.0-alpha.2 */
    max?: number;
  }

  /**
   * Message delivered by `NatsSubscription` or returned by `NatsClient.request()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface NatsMessage {
    /** Subject on which the message was published. @since 0.0.0-alpha.2 */
    readonly subject: string;
    /** Optional reply subject when sent as a request. @since 0.0.0-alpha.2 */
    readonly reply?: string;
    /** Raw payload bytes. @since 0.0.0-alpha.2 */
    readonly data: Uint8Array;
    /** Optional NATS headers attached to the message. @since 0.0.0-alpha.2 */
    readonly headers?: Record<string, readonly string[]>;
    /** Decode `data` as UTF-8 text. @since 0.0.0-alpha.2 */
    text(): string;
    /** Decode `data` as UTF-8 and parse as JSON. @since 0.0.0-alpha.2 */
    json<T = unknown>(): T;
    /** Publish a reply payload to `this.reply` if present. @since 0.0.0-alpha.2 */
    respond(payload?: string | Uint8Array, options?: NatsPublishOptions): Promise<void>;
  }

  /**
   * Active NATS subject subscription stream returned by `NatsClient.subscribe()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface NatsSubscription {
    /** Subscribed subject filter. @since 0.0.0-alpha.2 */
    readonly subject: string;
    /** Optional queue group name. @since 0.0.0-alpha.2 */
    readonly queue?: string;
    /** `true` once unsubscribed or drained. @since 0.0.0-alpha.2 */
    readonly closed: boolean;
    /** Await the next message, or `null` when the subscription closes. @since 0.0.0-alpha.2 */
    next(): Promise<NatsMessage | null>;
    /** Unsubscribe immediately, or after `max` total messages. @since 0.0.0-alpha.2 */
    unsubscribe(max?: number): Promise<void>;
    /** Stop accepting new messages and finish delivering buffered messages. @since 0.0.0-alpha.2 */
    drain(): Promise<void>;
    /** Iterate asynchronously over incoming `NatsMessage` items. @since 0.0.0-alpha.2 */
    [Symbol.asyncIterator](): AsyncIterableIterator<NatsMessage>;
    /** Unsubscribe asynchronously when disposed via `await using`. @since 0.0.0-alpha.2 */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * Options accepted by `JetStreamClient.publish()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface JetStreamPublishOptions {
    /** Deduplication message ID (`Nats-Msg-Id`). @since 0.0.0-alpha.2 */
    msgId?: string;
    /** Assert target stream name (`Nats-Expected-Stream`). @since 0.0.0-alpha.2 */
    expectStream?: string;
    /** Assert previous message ID (`Nats-Expected-Last-Msg-Id`). @since 0.0.0-alpha.2 */
    expectLastMsgId?: string;
    /** Assert previous stream sequence (`Nats-Expected-Last-Sequence`). @since 0.0.0-alpha.2 */
    expectLastSequence?: number;
    /** Assert previous per-subject sequence (`Nats-Expected-Last-Subject-Sequence`). @since 0.0.0-alpha.2 */
    expectLastSubjectSequence?: number;
    /** Optional NATS message headers. @since 0.0.0-alpha.2 */
    headers?: Record<string, string | readonly string[]>;
    /** Publish acknowledgment deadline in milliseconds. @since 0.0.0-alpha.2 */
    timeoutMs?: number;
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
    /** Optional JetStream domain name. @since 0.0.0-alpha.2 */
    readonly domain?: string;
  }

  /**
   * JetStream client facade returned by `NatsClient.jetstream()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface JetStreamClient {
    /** Publish a message to a JetStream stream and await server acknowledgment. @since 0.0.0-alpha.2 */
    publish(
      subject: string,
      payload?: string | Uint8Array,
      options?: JetStreamPublishOptions,
    ): Promise<JetStreamAck>;
    /** Create or update a JetStream stream configuration. @since 0.0.0-alpha.2 */
    ensureStream(config: {
      name: string;
      subjects: readonly string[];
      maxMsgs?: number;
      maxBytes?: number;
      maxAgeMs?: number;
    }): Promise<void>;
    /** Delete a JetStream stream by name. @since 0.0.0-alpha.2 */
    deleteStream(name: string): Promise<boolean>;
  }

  /**
   * Connected async NATS client handle returned by `connect()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface NatsClient {
    /** `true` after `close()` or `drain()` completes. @since 0.0.0-alpha.2 */
    readonly closed: boolean;
    /** URL of the currently active NATS server connection, if connected. @since 0.0.0-alpha.2 */
    readonly connectedUrl?: string;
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
    /** Subscribe to `subject` (supporting `*` and `>` wildcards). @since 0.0.0-alpha.2 */
    subscribe(subject: string, options?: NatsSubscribeOptions): Promise<NatsSubscription>;
    /** Flush all pending outbound protocol frames to the server. @since 0.0.0-alpha.2 */
    flush(): Promise<void>;
    /** Drain all subscriptions, flush outbound messages, and close the connection. @since 0.0.0-alpha.2 */
    drain(): Promise<void>;
    /** Return a `JetStreamClient` bound to this NATS connection. @since 0.0.0-alpha.2 */
    jetstream(): JetStreamClient;
    /** Close the NATS connection immediately. Idempotent. @since 0.0.0-alpha.2 */
    close(): Promise<void>;
    /** Close the connection asynchronously when disposed via `await using`. @since 0.0.0-alpha.2 */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * Connect asynchronously to a NATS server or cluster (`vael-nats` feature required).
   *
   * @param options Optional NATS connection options or server URL string.
   * @returns Promise resolving to a connected `NatsClient`.
   * @throws {TypeError} on invalid argument types.
   * @throws {NatsError} on connection, authentication, TLS, or timeout failures.
   * @since 0.0.0-alpha.2
   */
  export function connect(options?: NatsConnectOptions | string): Promise<NatsClient>;
}
