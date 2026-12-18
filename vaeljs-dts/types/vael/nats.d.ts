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
     * @example
     * ```ts
     * import { NatsError } from "vael:nats";
     *
     * const err = new NatsError("VAEL_NATS_TIMEOUT", "Request timed out");
     * console.log(err.name, err.code, err.message);
     * ```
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
    /**
     * Alias of `user` (accepted for cross-client consistency with `vael:redis`/`vael:amqp`).
     * @since 0.0.0-alpha.2
     */
    username?: string;
    /** Optional password for `CONNECT` authentication. @since 0.0.0-alpha.2 */
    pass?: string;
    /**
     * Alias of `pass` (accepted for cross-client consistency); `pass` wins when both are set.
     * @since 0.0.0-alpha.2
     */
    password?: string;
    /**
     * Extra CA certificates (PEM string or DER bytes) added to the bundled webpki roots.
     * Verification remains fail-closed; there is deliberately no option to disable it.
     * @since 0.0.0-alpha.2
     */
    ca?: string | Uint8Array | ReadonlyArray<string | Uint8Array>;
    /** Client certificate (PEM string or DER bytes) for mTLS; requires `key`. @since 0.0.0-alpha.2 */
    cert?: string | Uint8Array;
    /** Client private key (PEM string or DER bytes) for mTLS; requires `cert`. @since 0.0.0-alpha.2 */
    key?: string | Uint8Array;
    /** TLS SNI / verification name overriding `host`. @since 0.0.0-alpha.2 */
    serverName?: string;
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
    /**
     * Alias of `requestTimeoutMs` (accepted for cross-client consistency).
     * @since 0.0.0-alpha.2
     */
    commandTimeoutMs?: number;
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
    /**
     * Decode `data` as UTF-8 text.
     *
     * @throws {NatsError} (`"VAEL_NATS_PROTOCOL"`) if `data` is not valid UTF-8.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * const sub = nc.subscribe("logs", { max: 1 });
     * const msg = await sub.next();
     * if (msg) console.log(msg.string());
     * ```
     * @since 0.0.0-alpha.2
     */
    string(): string;
    /**
     * Decode `data` as UTF-8 and parse as JSON.
     *
     * @throws {NatsError} (`"VAEL_NATS_PROTOCOL"`) if `data` is not valid UTF-8.
     * @throws {SyntaxError} if the decoded UTF-8 payload is not valid JSON.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * const reply = await nc.request("math.add", JSON.stringify({ a: 2, b: 3 }));
     * console.log(reply.json<{ sum: number }>().sum);
     * ```
     * @since 0.0.0-alpha.2
     */
    json<T = unknown>(): T;
    /**
     * Publish a reply to `msg.reply`. Throws `NatsError` if no `reply` is present.
     *
     * @throws {TypeError} on invalid `payload` or `options` types.
     * @throws {NatsError} (`"VAEL_NATS_CONFIG"`, `"VAEL_NATS_CLOSED"`, `"VAEL_NATS_LIMIT"`, `"VAEL_NATS_IO"`) when `reply` is absent or publishing fails.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * const sub = nc.subscribe("ping");
     * const msg = await sub.next();
     * if (msg) await msg.respond("pong");
     * ```
     * @since 0.0.0-alpha.2
     */
    respond(payload?: string | Uint8Array, options?: NatsPublishOptions): Promise<void>;
    /**
     * Send a JetStream positive acknowledgment (`+ACK`) if `reply` is present.
     *
     * @throws {NatsError} (`"VAEL_NATS_CLOSED"`, `"VAEL_NATS_IO"`) if sending the acknowledgment fails.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * const msgs = await nc.jetstream().fetch("ORDERS", "worker", { maxMessages: 1 });
     * for (const msg of msgs) {
     *   await msg.ack();
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    ack(): Promise<void>;
    /**
     * Send a JetStream negative acknowledgment (`-NAK`) if `reply` is present.
     *
     * @throws {NatsError} (`"VAEL_NATS_CLOSED"`, `"VAEL_NATS_IO"`) if sending the acknowledgment fails.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * const msgs = await nc.jetstream().fetch("ORDERS", "worker", { maxMessages: 1 });
     * for (const msg of msgs) {
     *   await msg.nak();
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    nak(): Promise<void>;
    /**
     * Send a JetStream terminal acknowledgment (`+TERM`) if `reply` is present.
     *
     * @throws {NatsError} (`"VAEL_NATS_CLOSED"`, `"VAEL_NATS_IO"`) if sending the acknowledgment fails.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * const msgs = await nc.jetstream().fetch("ORDERS", "worker", { maxMessages: 1 });
     * for (const msg of msgs) {
     *   await msg.term();
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    term(): Promise<void>;
    /**
     * Notify JetStream that work is still in progress (`+WPI`) to reset ack wait if `reply` is present.
     *
     * @throws {NatsError} (`"VAEL_NATS_CLOSED"`, `"VAEL_NATS_IO"`) if sending the progress frame fails.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * const msgs = await nc.jetstream().fetch("ORDERS", "worker", { maxMessages: 1 });
     * for (const msg of msgs) {
     *   await msg.inProgress();
     *   await msg.ack();
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    inProgress(): Promise<void>;
  }

  /**
   * Active NATS subscription returned by `NatsClient.subscribe()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface NatsSubscription {
    /**
     * Await the next delivered message, or `null` once unsubscribed, exhausted
     * (`max`), or cleanly closed. Abnormal termination (connection loss,
     * protocol failure, slow-consumer overflow) throws instead of returning
     * `null`, so a dead connection is distinguishable from a drained queue.
     *
     * @throws {NatsError} (`"VAEL_NATS_PROTOCOL"`, `"VAEL_NATS_LIMIT"`, `"VAEL_NATS_IO"`, `"VAEL_NATS_CLOSED"`) on subscription stream error.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * const sub = nc.subscribe("events.created", { max: 1 });
     * const msg = await sub.next();
     * console.log(msg?.string());
     * ```
     * @since 0.0.0-alpha.2
     */
    next(): Promise<NatsMessage | null>;
    /**
     * Unsubscribe and stop receiving further messages. External callers
     * always wait for any in-flight callback handler to finish (even
     * concurrent calls). From inside a `consume()` handler, prefer the
     * second handler argument's `unsubscribe()` — see `consume()` — so
     * async self-unsubscribe after an `await` cannot deadlock.
     *
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * const sub = nc.subscribe("events.*");
     * await sub.unsubscribe();
     * ```
     * @since 0.0.0-alpha.2
     */
    unsubscribe(): Promise<void>;
    /**
     * Iterate asynchronously over incoming messages (`for await (const msg of sub)`).
     *
     * @throws {NatsError} (`"VAEL_NATS_PROTOCOL"`, `"VAEL_NATS_LIMIT"`, `"VAEL_NATS_IO"`) if the underlying stream fails.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * const sub = nc.subscribe("events.*", { max: 3 });
     * for await (const msg of sub) {
     *   console.log(msg.subject, msg.string());
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncIterator](): AsyncIterableIterator<NatsMessage>;
    /**
     * Resolves on clean unsubscribe/exhaustion; rejects with the terminal
     * `NatsError` on connection loss or slow-consumer overflow.
     *
     * @since 0.0.0-alpha.2
     */
    readonly closed: Promise<void>;
    /**
     * Terminal error recorded by this subscription, or `null` while healthy.
     *
     * @since 0.0.0-alpha.2
     */
    readonly lastError: unknown;
    /**
     * Unsubscribe asynchronously when disposed via `await using`.
     *
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * await using sub = nc.subscribe("events.*");
     * console.log(typeof sub.unsubscribe);
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncDispose](): Promise<void>;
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
    /** Maximum number of messages to pull (`1..=10000`; the whole batch is materialised in memory). @since 0.0.0-alpha.2 */
    maxMessages?: number;
    /** Pull expiration timeout in milliseconds (`1..=300000`). @since 0.0.0-alpha.2 */
    expiresMs?: number;
  }

  /**
   * Options accepted by `JetStreamClient.consume()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface JetStreamConsumeOptions {
    /** Messages pulled per batch (`1..=10000`, default `10`). @since 0.0.0-alpha.2 */
    batchSize?: number;
    /** Per-pull expiration timeout in milliseconds (`1..=300000`, default `5000`). @since 0.0.0-alpha.2 */
    expiresMs?: number;
    /** Stop after this many messages in total (unbounded when omitted). @since 0.0.0-alpha.2 */
    max?: number;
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
    /**
     * Publish a message to a JetStream subject and await server acknowledgment.
     *
     * @throws {TypeError} on invalid `subject`, `payload`, or `options` types.
     * @throws {RangeError} when `options.timeoutMs` is outside `1..=300000`.
     * @throws {NatsError} (`"VAEL_NATS_CLOSED"`, `"VAEL_NATS_CONFIG"`, `"VAEL_NATS_TIMEOUT"`, `"VAEL_NATS_SERVER"`, `"VAEL_NATS_NOT_FOUND"`, `"VAEL_NATS_LIMIT"`, `"VAEL_NATS_PROTOCOL"`, `"VAEL_NATS_IO"`) on publish or ack failure.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * const js = nc.jetstream();
     * const ack = await js.publish("orders.new", JSON.stringify({ id: 7 }), {
     *   msgId: "order-7",
     * });
     * console.log(ack.stream, ack.seq, ack.duplicate);
     * ```
     * @since 0.0.0-alpha.2
     */
    publish(
      subject: string,
      payload?: string | Uint8Array,
      options?: JetStreamPublishOptions,
    ): Promise<JetStreamAck>;
    /**
     * Retrieve JetStream stream metadata via `$JS.API.STREAM.INFO`.
     *
     * @throws {TypeError} when `stream` is not a string.
     * @throws {NatsError} (`"VAEL_NATS_CLOSED"`, `"VAEL_NATS_CONFIG"`, `"VAEL_NATS_TIMEOUT"`, `"VAEL_NATS_SERVER"`, `"VAEL_NATS_NOT_FOUND"`, `"VAEL_NATS_PROTOCOL"`, `"VAEL_NATS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * const info = await nc.jetstream().streamInfo("ORDERS");
     * console.log(info.state);
     * ```
     * @since 0.0.0-alpha.2
     */
    streamInfo(stream: string): Promise<Record<string, unknown>>;
    /**
     * Create or update a JetStream stream via `$JS.API.STREAM.CREATE`.
     *
     * @throws {TypeError} when `config` is not a valid object.
     * @throws {NatsError} (`"VAEL_NATS_CLOSED"`, `"VAEL_NATS_CONFIG"`, `"VAEL_NATS_TIMEOUT"`, `"VAEL_NATS_SERVER"`, `"VAEL_NATS_PROTOCOL"`, `"VAEL_NATS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * await nc.jetstream().createStream({
     *   name: "ORDERS",
     *   subjects: ["orders.*"],
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    createStream(config: Record<string, unknown>): Promise<Record<string, unknown>>;
    /**
     * Delete a JetStream stream via `$JS.API.STREAM.DELETE`.
     *
     * @throws {TypeError} when `stream` is not a string.
     * @throws {NatsError} (`"VAEL_NATS_CLOSED"`, `"VAEL_NATS_CONFIG"`, `"VAEL_NATS_TIMEOUT"`, `"VAEL_NATS_SERVER"`, `"VAEL_NATS_NOT_FOUND"`, `"VAEL_NATS_PROTOCOL"`, `"VAEL_NATS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * await nc.jetstream().deleteStream("ORDERS");
     * ```
     * @since 0.0.0-alpha.2
     */
    deleteStream(stream: string): Promise<Record<string, unknown>>;
    /**
     * Create or update a JetStream durable/ephemeral consumer.
     *
     * @throws {TypeError} when `stream` is not a string or `config` is not a valid object.
     * @throws {NatsError} (`"VAEL_NATS_CLOSED"`, `"VAEL_NATS_CONFIG"`, `"VAEL_NATS_TIMEOUT"`, `"VAEL_NATS_SERVER"`, `"VAEL_NATS_NOT_FOUND"`, `"VAEL_NATS_PROTOCOL"`, `"VAEL_NATS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * await nc.jetstream().createConsumer("ORDERS", {
     *   durable_name: "worker",
     *   ack_policy: "explicit",
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    createConsumer(
      stream: string,
      config: Record<string, unknown>,
    ): Promise<Record<string, unknown>>;
    /**
     * Delete a JetStream consumer via `$JS.API.CONSUMER.DELETE`.
     *
     * @throws {TypeError} when `stream` or `consumer` is not a string.
     * @throws {NatsError} (`"VAEL_NATS_CLOSED"`, `"VAEL_NATS_CONFIG"`, `"VAEL_NATS_TIMEOUT"`, `"VAEL_NATS_SERVER"`, `"VAEL_NATS_NOT_FOUND"`, `"VAEL_NATS_PROTOCOL"`, `"VAEL_NATS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * await nc.jetstream().deleteConsumer("ORDERS", "worker");
     * ```
     * @since 0.0.0-alpha.2
     */
    deleteConsumer(stream: string, consumer: string): Promise<Record<string, unknown>>;
    /**
     * Fetch one JetStream message by sequence via `$JS.API.STREAM.MSG.GET`.
     *
     * @throws {TypeError} when `stream` is not a string or `seq` is not a non-negative integer.
     * @throws {NatsError} (`"VAEL_NATS_CLOSED"`, `"VAEL_NATS_CONFIG"`, `"VAEL_NATS_TIMEOUT"`, `"VAEL_NATS_SERVER"`, `"VAEL_NATS_NOT_FOUND"`, `"VAEL_NATS_PROTOCOL"`, `"VAEL_NATS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * const msg = await nc.jetstream().getMsg("ORDERS", 1);
     * console.log(msg);
     * ```
     * @since 0.0.0-alpha.2
     */
    getMsg(stream: string, seq: number): Promise<Record<string, unknown>>;
    /**
     * Pull-consume as an async iterator over repeated batches
     * (`for await (const msg of js.consume(...))`); breaking the loop
     * stops pulling without fetching further batches.
     *
     * @throws {TypeError} on invalid `stream`, `consumer`, or `options` types.
     * @throws {RangeError} when `options.batchSize` is outside `1..=10000`.
     * @throws {NatsError} (`"VAEL_NATS_CLOSED"`, `"VAEL_NATS_NOT_FOUND"`, `"VAEL_NATS_TIMEOUT"`, `"VAEL_NATS_PROTOCOL"`, `"VAEL_NATS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * for await (const msg of nc.jetstream().consume("ORDERS", "worker", { max: 3 })) {
     *   console.log(msg.string());
     *   await msg.ack();
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    consume(stream: string, consumer: string, options?: JetStreamConsumeOptions): AsyncIterableIterator<NatsMessage>;
    /**
     * Pull up to `options.maxMessages` messages from a JetStream pull consumer.
     *
     * @throws {TypeError} on invalid `stream`, `consumer`, or `options` types.
     * @throws {RangeError} when `options.maxMessages` (`1..=10000`) or `options.expiresMs` (`1..=300000`) is out of range.
     * @throws {NatsError} (`"VAEL_NATS_CLOSED"`, `"VAEL_NATS_CONFIG"`, `"VAEL_NATS_TIMEOUT"`, `"VAEL_NATS_SERVER"`, `"VAEL_NATS_NOT_FOUND"`, `"VAEL_NATS_LIMIT"`, `"VAEL_NATS_PROTOCOL"`, `"VAEL_NATS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * const batch = await nc.jetstream().fetch("ORDERS", "worker", {
     *   maxMessages: 10,
     *   expiresMs: 2_000,
     * });
     * for (const msg of batch) {
     *   console.log(msg.subject, msg.string());
     *   await msg.ack();
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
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
    /**
     * Publish `payload` to `subject`.
     *
     * @throws {TypeError} on invalid `subject`, `payload`, or `options` types.
     * @throws {NatsError} (`"VAEL_NATS_CLOSED"`, `"VAEL_NATS_CONFIG"`, `"VAEL_NATS_LIMIT"`, `"VAEL_NATS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * await nc.publish("jobs.created", JSON.stringify({ id: 1 }), {
     *   headers: { "x-trace-id": "abc" },
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    publish(
      subject: string,
      payload?: string | Uint8Array,
      options?: NatsPublishOptions,
    ): Promise<void>;
    /**
     * Send a request to `subject` and await a single `NatsMessage` reply.
     *
     * @throws {TypeError} on invalid `subject`, `payload`, or `options` types.
     * @throws {RangeError} when `options.timeoutMs` is outside `1..=300000`.
     * @throws {NatsError} (`"VAEL_NATS_CLOSED"`, `"VAEL_NATS_CONFIG"`, `"VAEL_NATS_TIMEOUT"`, `"VAEL_NATS_NOT_FOUND"`, `"VAEL_NATS_LIMIT"`, `"VAEL_NATS_PROTOCOL"`, `"VAEL_NATS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * const reply = await nc.request("auth.verify", "token-123", { timeoutMs: 2_000 });
     * console.log(reply.json());
     * ```
     * @since 0.0.0-alpha.2
     */
    request(
      subject: string,
      payload?: string | Uint8Array,
      options?: NatsRequestOptions,
    ): Promise<NatsMessage>;
    /**
     * Synchronously create a subscription to `subject` (supporting `*` and `>` wildcards).
     *
     * @throws {TypeError} on invalid `subject` or `options` types.
     * @throws {RangeError} when `options.max` is out of range.
     * @throws {NatsError} (`"VAEL_NATS_CLOSED"`, `"VAEL_NATS_CONFIG"`, `"VAEL_NATS_LIMIT"`, `"VAEL_NATS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * const sub = nc.subscribe("jobs.*", { queue: "workers" });
     * for await (const msg of sub) {
     *   console.log(msg.subject, msg.string());
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    subscribe(subject: string, options?: NatsSubscribeOptions): NatsSubscription;
    /**
     * Send `PING` and await `PONG` round-trip to flush outbound frames.
     *
     * @throws {NatsError} (`"VAEL_NATS_CLOSED"`, `"VAEL_NATS_TIMEOUT"`, `"VAEL_NATS_PROTOCOL"`, `"VAEL_NATS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * await nc.publish("audit.events", "boot");
     * await nc.flush();
     * ```
     * @since 0.0.0-alpha.2
     */
    flush(): Promise<void>;
    /**
     * Return a `JetStreamClient` bound to this NATS connection.
     *
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * const js = nc.jetstream();
     * await js.publish("orders.paid", "order-1");
     * ```
     * @since 0.0.0-alpha.2
     */
    jetstream(): JetStreamClient;
    /**
     * Flush pending frames (`PING`/`PONG` round-trip); alias of `flush()`.
     *
     * @throws {NatsError} (`"VAEL_NATS_CLOSED"`, `"VAEL_NATS_TIMEOUT"`, `"VAEL_NATS_PROTOCOL"`, `"VAEL_NATS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * await nc.publish("heartbeat", "ok");
     * await nc.ping();
     * ```
     * @since 0.0.0-alpha.2
     */
    ping(): Promise<void>;
    /**
     * Callback-consume from `subject`; handler errors terminate the
     * subscription and are recorded on `sub.lastError` / rejected from
     * `sub.closed` (never an unobserved rejection). Do not also poll
     * `sub.next()` while a callback consumer is running.
     *
     * The handler is invoked as `onMessage(message, handlerSub)`. The
     * second argument is a deadlock-free self-unsubscribe handle: in
     * BOTH sync and async handlers (including after an `await` inside
     * the handler), call `await handlerSub.unsubscribe()` to stop the
     * subscription without awaiting the dispatch pump that is awaiting
     * the handler itself. External callers should instead await
     * `sub.unsubscribe()` on the returned subscription, which always
     * waits for any in-flight handler to finish; an async handler that
     * must self-unsubscribe after an `await` should call
     * `handlerSub.unsubscribe()` (or fire-and-forget
     * `void sub.unsubscribe()` on the outer handle) rather than awaiting
     * the outer handle inline, which would deadlock. By contrast,
     * `nc.close()` and `nc.drain()` ARE safe to await directly from
     * inside a handler (even after an `await`): they tear every
     * subscription down via its native unsubscribe without awaiting
     * the dispatch pump.
     *
     * @throws {TypeError} when `onMessage` is not a function.
     * @throws {NatsError} (`"VAEL_NATS_CLOSED"`, `"VAEL_NATS_CONFIG"`, `"VAEL_NATS_LIMIT"`, `"VAEL_NATS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * const sub = await nc.consume("jobs.*", async (msg, handlerSub) => {
     *   console.log(msg.subject, msg.string());
     *   if (msg.string() === "stop") await handlerSub.unsubscribe();
     * });
     * await sub.unsubscribe();
     * ```
     * @since 0.0.0-alpha.2
     */
    consume(
      subject: string,
      onMessage: (
        message: NatsMessage,
        handlerSub: Pick<NatsSubscription, "unsubscribe">,
      ) => void | Promise<void>,
      options?: NatsSubscribeOptions,
    ): Promise<NatsSubscription>;
    /**
     * Flush queued frames, then close. Equivalent to `flush()` + `close()`.
     *
     * Safe to call from inside an active `consume()` handler (even
     * after an `await` in that handler): pending outbound messages
     * are flushed, every subscription is torn down via its native
     * unsubscribe (without awaiting the dispatch pump that is
     * awaiting the handler), and the native connection is closed
     * cleanly — no deadlock.
     *
     * @throws {NatsError} (`"VAEL_NATS_CLOSED"`, `"VAEL_NATS_TIMEOUT"`, `"VAEL_NATS_PROTOCOL"`, `"VAEL_NATS_IO"`) on flush failure.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * const nc = await connect({ host: "127.0.0.1" });
     * await nc.publish("audit.events", "shutdown");
     * await nc.drain();
     * ```
     * @since 0.0.0-alpha.2
     */
    drain(): Promise<void>;
    /**
     * Wait for connection termination: resolves on clean `close()`/`drain()`,
     * rejects with the terminal `NatsError` on abnormal loss.
     *
     * @throws {NatsError} (`"VAEL_NATS_CLOSED"`, `"VAEL_NATS_IO"`, `"VAEL_NATS_PROTOCOL"`) when the connection died abnormally.
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * const nc = await connect({ host: "127.0.0.1" });
     * try { await nc.closed(); } catch (e) { console.log("connection lost", e); }
     * ```
     * @since 0.0.0-alpha.2
     */
    closed(): Promise<void>;
    /**
     * Return the most recent asynchronous server/terminal error, or `null`.
     *
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * const nc = await connect({ host: "127.0.0.1" });
     * await nc.publish("jobs.created", "x");
     * console.log(nc.lastError());
     * await nc.close();
     * ```
     * @since 0.0.0-alpha.2
     */
    lastError(): NatsError | null;
    /**
     * Flush queued frames (bounded drain), then close the NATS connection. Idempotent.
     * Frames accepted by `publish()` before closing are written before the
     * writer stops; new publishes are refused once closing begins.
     *
     * Safe to call from inside an active `consume()` handler (even
     * after an `await` in that handler): all subscriptions are
     * closed via their native unsubscribe — without awaiting the
     * dispatch pump that is awaiting the handler — and the native
     * connection is then closed, so this cannot deadlock.
     *
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * const nc = await connect({ host: "127.0.0.1" });
     * await nc.flush();
     * await nc.close();
     * ```
     * @since 0.0.0-alpha.2
     */
    close(): Promise<void>;
    /**
     * Close the connection asynchronously when disposed via `await using`.
     *
     * @example
     * ```ts
     * import { connect } from "vael:nats";
     *
     * await using nc = await connect({ host: "127.0.0.1" });
     * await nc.publish("heartbeat", "ok");
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * Connect asynchronously to a NATS server (`vael-nats` feature required).
   *
   * Deliberate non-goals: automatic reconnect/server failover and
   * NKey/JWT authentication are not implemented (use `closed()` /
   * `lastError()` to supervise and reconnect at the application level,
   * and username/password/token authentication).
   *
   * @param options NATS connection options.
   * @returns Promise resolving to a connected `NatsClient`.
   * @throws {TypeError} on invalid argument or option types.
   * @throws {RangeError} when `port`, `connectTimeoutMs`, or `requestTimeoutMs` is out of range.
   * @throws {NatsError} (`"VAEL_NATS_CONFIG"`, `"VAEL_NATS_CONNECT"`, `"VAEL_NATS_TLS"`, `"VAEL_NATS_AUTH"`, `"VAEL_NATS_TIMEOUT"`, `"VAEL_NATS_PROTOCOL"`, `"VAEL_NATS_SERVER"`, `"VAEL_NATS_IO"`) on connection or handshake failures.
   * @example
   * ```ts
   * import { connect } from "vael:nats";
   *
   * await using nc = await connect({ host: "127.0.0.1", port: 4222 });
   * await nc.publish("greetings", "hello");
   * await nc.flush();
   * ```
   * @example
   * ```ts
   * import { connect } from "vael:nats";
   *
   * await using nc = await connect({
   *   host: "nats.example.internal",
   *   port: 4222,
   *   tls: true,
   *   token: "s3cr3t",
   *   name: "billing-service",
   *   requestTimeoutMs: 5_000,
   * });
   * console.log((await nc.request("health")).string());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function connect(options: NatsConnectOptions): Promise<NatsClient>;
}
