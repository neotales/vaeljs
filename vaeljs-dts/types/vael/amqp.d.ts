/**
 * Async AMQP 0-9-1 messaging client (`vael:amqp`).
 *
 * Available in the `vjs` (`vaeljs`) runtime only when built with the opt-in
 * `vael-amqp` (or `vael-messaging`) Cargo feature; absent in default builds
 * and in `vjs-lite`.
 *
 * @example
 * ```ts
 * import { connect } from "vael:amqp";
 *
 * const conn = await connect({ host: "127.0.0.1", port: 5672 });
 * const ch = await conn.createChannel();
 * try {
 *   await ch.declareQueue("tasks", { durable: true });
 *   await ch.publish("", "tasks", "hello");
 * } finally {
 *   await ch.close();
 *   await conn.close();
 * }
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "vael:amqp" {
  /**
   * Stable screaming-snake-case error codes reported on `AmqpError.code`.
   *
   * @since 0.0.0-alpha.2
   */
  export type AmqpErrorCode =
    | "VAEL_AMQP_CONFIG"
    | "VAEL_AMQP_CONNECT"
    | "VAEL_AMQP_TLS"
    | "VAEL_AMQP_AUTH"
    | "VAEL_AMQP_TIMEOUT"
    | "VAEL_AMQP_PROTOCOL"
    | "VAEL_AMQP_SERVER"
    | "VAEL_AMQP_LIMIT"
    | "VAEL_AMQP_CLOSED"
    | "VAEL_AMQP_IO"
    | "VAEL_AMQP_NOT_FOUND";

  /**
   * Redacted AMQP client error carrying a stable `AmqpErrorCode`.
   *
   * @since 0.0.0-alpha.2
   */
  export class AmqpError extends Error {
    /** Error name (`"AmqpError"`). @since 0.0.0-alpha.2 */
    override name: "AmqpError";
    /** Machine-readable AMQP error code. @since 0.0.0-alpha.2 */
    code: AmqpErrorCode;

    /**
     * Construct an `AmqpError`.
     *
     * @param code Machine-readable `AmqpErrorCode`.
     * @param message Human-readable redacted error description.
     * @example
     * ```ts
     * import { AmqpError } from "vael:amqp";
     *
     * const err = new AmqpError("VAEL_AMQP_TIMEOUT", "Channel RPC timed out");
     * console.log(err.name, err.code, err.message);
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(code: AmqpErrorCode, message: string);
  }

  /**
   * Connection configuration accepted by `connect(options)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AmqpConnectOptions {
    /** Broker hostname or IP address (required). @since 0.0.0-alpha.2 */
    host: string;
    /** Broker TCP port (`1..=65535`, default `5672` or `5671` when `tls: true`). @since 0.0.0-alpha.2 */
    port?: number;
    /** Virtual host name (default `"/"`). @since 0.0.0-alpha.2 */
    vhost?: string;
    /** Authentication username (default `"guest"`). @since 0.0.0-alpha.2 */
    username?: string;
    /**
     * Authentication password (default `"guest"`).
     * Warning: with `tls: false` (the default) the password is sent in
     * cleartext SASL PLAIN; prefer `tls: true` / `amqps://` off-localhost.
     * @since 0.0.0-alpha.2
     */
    password?: string;
    /**
     * Enable fail-closed rustls TLS transport (default `false` for
     * compatibility with plaintext-port brokers; `amqps://` URLs and
     * `tls: true` default to port `5671`).
     * @since 0.0.0-alpha.2
     */
    tls?: boolean;
    /**
     * Extra CA certificates (PEM string or DER bytes) added to the bundled webpki roots.
     * Verification remains fail-closed; there is deliberately no option to disable it.
     * @since 0.0.0-alpha.2
     */
    ca?: string | Uint8Array | ReadonlyArray<string | Uint8Array>;
    /** Alias of `ca`. @since 0.0.0-alpha.2 */
    caCerts?: string | Uint8Array | ReadonlyArray<string | Uint8Array>;
    /** Client certificate (PEM string or DER bytes) for mTLS; requires `key`. @since 0.0.0-alpha.2 */
    clientCert?: string | Uint8Array;
    /** Client private key (PEM string or DER bytes) for mTLS; requires `clientKey`. @since 0.0.0-alpha.2 */
    clientKey?: string | Uint8Array;
    /** TLS SNI / verification name overriding `host`. @since 0.0.0-alpha.2 */
    serverName?: string;
    /** AMQP heartbeat interval in seconds (`0..=65535`). @since 0.0.0-alpha.2 */
    heartbeatSecs?: number;
    /** Maximum AMQP frame size in bytes (`4096..=16777216`). @since 0.0.0-alpha.2 */
    frameMax?: number;
    /** TCP/TLS/handshake connect timeout in milliseconds (`1..=300000`). @since 0.0.0-alpha.2 */
    connectTimeoutMs?: number;
    /**
     * Per-RPC command timeout in milliseconds (`1..=300000`). Note: an
     * RPC timeout poisons the channel (all its consumers end) because a
     * late reply can no longer be matched safely; create a fresh channel.
     * @since 0.0.0-alpha.2
     */
    commandTimeoutMs?: number;
  }

  /**
   * Options accepted by `AmqpChannel.declareExchange()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AmqpExchangeOptions {
    /** Fail if the exchange does not already exist instead of creating it. @since 0.0.0-alpha.2 */
    passive?: boolean;
    /** Persist exchange definition across broker restarts. @since 0.0.0-alpha.2 */
    durable?: boolean;
    /** Delete exchange when the last queue unbinds. @since 0.0.0-alpha.2 */
    autoDelete?: boolean;
    /** Mark exchange as internal (cannot be directly published to). @since 0.0.0-alpha.2 */
    internal?: boolean;
    /** Do not wait for broker `Exchange.DeclareOk` reply. @since 0.0.0-alpha.2 */
    noWait?: boolean;
    /** Deprecated alias of `noWait`. @since 0.0.0-alpha.2 */
    nowait?: boolean;
    /** Optional AMQP field-table extension arguments. @since 0.0.0-alpha.2 */
    arguments?: Record<string, unknown>;
  }

  /**
   * Options accepted by `AmqpChannel.deleteExchange()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AmqpDeleteExchangeOptions {
    /** Only delete if exchange currently has no queue bindings. @since 0.0.0-alpha.2 */
    ifUnused?: boolean;
    /** Do not wait for broker `Exchange.DeleteOk` reply. @since 0.0.0-alpha.2 */
    noWait?: boolean;
    /** Deprecated alias of `noWait`. @since 0.0.0-alpha.2 */
    nowait?: boolean;
  }

  /**
   * Options accepted by `AmqpChannel.declareQueue()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AmqpQueueOptions {
    /** Check queue existence without modifying or creating it. @since 0.0.0-alpha.2 */
    passive?: boolean;
    /** Persist queue across broker restarts. @since 0.0.0-alpha.2 */
    durable?: boolean;
    /** Restrict queue to this connection and delete on close. @since 0.0.0-alpha.2 */
    exclusive?: boolean;
    /** Delete queue automatically when last consumer cancels. @since 0.0.0-alpha.2 */
    autoDelete?: boolean;
    /** Do not wait for broker `Queue.DeclareOk` reply. @since 0.0.0-alpha.2 */
    noWait?: boolean;
    /** Deprecated alias of `noWait`. @since 0.0.0-alpha.2 */
    nowait?: boolean;
    /** Optional queue arguments (e.g., `x-message-ttl`, `x-dead-letter-exchange`). @since 0.0.0-alpha.2 */
    arguments?: Record<string, unknown>;
  }

  /**
   * Options accepted by `AmqpChannel.deleteQueue()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AmqpDeleteQueueOptions {
    /** Only delete if queue currently has no consumers. @since 0.0.0-alpha.2 */
    ifUnused?: boolean;
    /** Only delete if queue currently has zero queued messages. @since 0.0.0-alpha.2 */
    ifEmpty?: boolean;
    /** Do not wait for broker `Queue.DeleteOk` reply. @since 0.0.0-alpha.2 */
    noWait?: boolean;
    /** Deprecated alias of `noWait`. @since 0.0.0-alpha.2 */
    nowait?: boolean;
  }

  /**
   * AMQP 0-9-1 Basic properties attached to published and delivered messages.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AmqpMessageProperties {
    /** MIME content type (e.g., `"application/json"`). @since 0.0.0-alpha.2 */
    contentType?: string;
    /** MIME content encoding (e.g., `"gzip"`). @since 0.0.0-alpha.2 */
    contentEncoding?: string;
    /** Custom AMQP application headers table. @since 0.0.0-alpha.2 */
    headers?: Record<string, unknown>;
    /** Delivery persistence mode (`1` transient, `2` persistent). @since 0.0.0-alpha.2 */
    deliveryMode?: number;
    /** Message priority (`0..=255`). @since 0.0.0-alpha.2 */
    priority?: number;
    /** Application correlation identifier for RPC flows. @since 0.0.0-alpha.2 */
    correlationId?: string;
    /** Reply queue or routing key for RPC responses. @since 0.0.0-alpha.2 */
    replyTo?: string;
    /** Per-message expiration string in milliseconds. @since 0.0.0-alpha.2 */
    expiration?: string;
    /** Application-defined message identifier. @since 0.0.0-alpha.2 */
    messageId?: string;
    /** Unix epoch timestamp in seconds. @since 0.0.0-alpha.2 */
    timestamp?: number;
    /** Application message type name. @since 0.0.0-alpha.2 */
    type?: string;
    /** Authenticated user identifier validated by the broker. @since 0.0.0-alpha.2 */
    userId?: string;
    /** Publishing application identifier. @since 0.0.0-alpha.2 */
    appId?: string;
    /** Optional AMQP cluster ID. @since 0.0.0-alpha.2 */
    clusterId?: string;
  }

  /**
   * Options accepted by `AmqpChannel.publish()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AmqpPublishOptions extends AmqpMessageProperties {
    /**
     * Return unroutable messages via `Basic.Return` (collect them with
     * `takeReturns()`; they are never silently discarded).
     * @since 0.0.0-alpha.2
     */
    mandatory?: boolean;
    /**
     * Require immediate consumer delivery. Note: RabbitMQ rejects
     * `immediate` with channel error 540; prefer `mandatory`.
     * @since 0.0.0-alpha.2
     */
    immediate?: boolean;
    /**
     * Wait for the broker publisher-confirm (`Basic.Ack`/`Basic.Nack`);
     * requires `confirmSelect()` on the channel first.
     * @since 0.0.0-alpha.2
     */
    confirm?: boolean;
  }

  /**
   * Options shared by `AmqpChannel.consume()` and
   * `AmqpChannel.consumeIterator()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AmqpConsumeBaseOptions {
    /** Custom consumer tag (broker/client assigns one if omitted). @since 0.0.0-alpha.2 */
    consumerTag?: string;
    /** Suppress messages published on the same connection. @since 0.0.0-alpha.2 */
    noLocal?: boolean;
    /** Disable explicit broker acknowledgments (`no-ack`). @since 0.0.0-alpha.2 */
    noAck?: boolean;
    /** Request exclusive consumer access to the queue. @since 0.0.0-alpha.2 */
    exclusive?: boolean;
    /** Optional consumer field-table arguments. @since 0.0.0-alpha.2 */
    arguments?: Record<string, unknown>;
    /**
     * Per-consumer QoS prefetch count (`Basic.Qos` on consume;
     * integer in `0..=65535`, default `100`).
     * @since 0.0.0-alpha.2
     */
    prefetchCount?: number;
  }

  /**
   * Options accepted by `AmqpChannel.consumeIterator()`.
   *
   * `onError` is `never` here (R8): iterator consumers surface
   * terminal errors by rejecting `next()`, so a callback-shaped
   * `AmqpConsumeOptions` value cannot be passed to
   * `consumeIterator()` by accident.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AmqpConsumeIteratorOptions extends AmqpConsumeBaseOptions {
    /** Not supported for iterator consumers; errors reject `next()`. @since 0.0.0-alpha.2 */
    onError?: never;
  }

  /**
   * Options accepted by `AmqpChannel.consume()`.
   *
   * Deliberately does NOT extend `AmqpConsumeIteratorOptions`
   * (R8): with `onError?: never` on the iterator options, an
   * `AmqpConsumeOptions` value (whose `onError` is a function)
   * is not assignable to `consumeIterator()` options.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AmqpConsumeOptions extends AmqpConsumeBaseOptions {
    /** Invoked (and awaited) with the terminal error when a callback consumer ends abnormally. @since 0.0.0-alpha.2 */
    onError?: (error: unknown) => void | Promise<void>;
  }

  /**
   * Message delivered by `AmqpChannel.get()` or `AmqpChannel.consume()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AmqpMessage {
    /** Consumer tag for `Basic.Deliver`, omitted for `Basic.GetOk`. @since 0.0.0-alpha.2 */
    readonly consumerTag?: string;
    /** Channel-scoped delivery tag passed to `ack()` / `nack()`. @since 0.0.0-alpha.2 */
    readonly deliveryTag: number | bigint;
    /** `true` if this message was previously delivered and requeued. @since 0.0.0-alpha.2 */
    readonly redelivered: boolean;
    /** Exchange name through which the message was routed. @since 0.0.0-alpha.2 */
    readonly exchange: string;
    /** Routing key used when publishing the message. @since 0.0.0-alpha.2 */
    readonly routingKey: string;
    /** Remaining queue depth reported on `Basic.GetOk`. @since 0.0.0-alpha.2 */
    readonly messageCount?: number;
    /** AMQP message properties and headers. @since 0.0.0-alpha.2 */
    readonly properties: AmqpMessageProperties;
    /** Raw message body bytes. @since 0.0.0-alpha.2 */
    readonly content: Uint8Array;
    /** `true` for a `Basic.Return` message from `takeReturns()`. @since 0.0.0-alpha.2 */
    readonly returned?: boolean;
    /** Broker reply code for returned messages. @since 0.0.0-alpha.2 */
    readonly replyCode?: number;
  }

  /**
   * Pull-based consumer iterator returned by `AmqpChannel.consumeIterator()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AmqpConsumerIterator {
    /**
     * Await the next delivered message.
     *
     * @throws {AmqpError} (`"VAEL_AMQP_CLOSED"`, `"VAEL_AMQP_LIMIT"`, `"VAEL_AMQP_PROTOCOL"`, `"VAEL_AMQP_IO"`) on abnormal termination (broker cancel / slow-consumer overflow).
     * @example
     * ```ts
     * import { connect } from "vael:amqp";
     *
     * await using conn = await connect({ host: "127.0.0.1" });
     * await using ch = await conn.createChannel();
     * const it = await ch.consumeIterator("jobs");
     * const first = await it.next();
     * console.log(first.done);
     * await it.return();
     * ```
     * @since 0.0.0-alpha.2
     */
    next(): Promise<IteratorResult<AmqpMessage>>;
    /**
     * Stop consuming and unregister (`Basic.Cancel` nowait).
     *
     * @example
     * ```ts
     * import { connect } from "vael:amqp";
     *
     * await using conn = await connect({ host: "127.0.0.1" });
     * await using ch = await conn.createChannel();
     * const it = await ch.consumeIterator("jobs");
     * await it.return();
     * ```
     * @since 0.0.0-alpha.2
     */
    return(): Promise<IteratorResult<AmqpMessage>>;
    /**
     * Iterate asynchronously over delivered messages (`for await`).
     *
     * @throws {AmqpError} (`"VAEL_AMQP_CLOSED"`, `"VAEL_AMQP_LIMIT"`, `"VAEL_AMQP_PROTOCOL"`, `"VAEL_AMQP_IO"`) if the underlying consumer fails.
     * @example
     * ```ts
     * import { connect } from "vael:amqp";
     *
     * await using conn = await connect({ host: "127.0.0.1" });
     * await using ch = await conn.createChannel();
     * for await (const msg of await ch.consumeIterator("jobs")) {
     *   console.log(msg.routingKey);
     *   break;
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncIterator](): AsyncIterableIterator<AmqpMessage>;
    /**
     * Stop consuming when disposed via `await using`.
     *
     * @example
     * ```ts
     * import { connect } from "vael:amqp";
     *
     * await using conn = await connect({ host: "127.0.0.1" });
     * await using ch = await conn.createChannel();
     * await using it = await ch.consumeIterator("jobs");
     * console.log(typeof it.next);
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * Multiplexed AMQP 0-9-1 channel returned by `AmqpConnection.createChannel()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AmqpChannel {
    /**
     * Declare or verify an exchange (`Exchange.Declare`).
     *
     * @throws {TypeError} on invalid `exchange`, `type`, or `options` types.
     * @throws {AmqpError} (`"VAEL_AMQP_CLOSED"`, `"VAEL_AMQP_CONFIG"`, `"VAEL_AMQP_TIMEOUT"`, `"VAEL_AMQP_SERVER"`, `"VAEL_AMQP_NOT_FOUND"`, `"VAEL_AMQP_PROTOCOL"`, `"VAEL_AMQP_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:amqp";
     *
     * await using conn = await connect({ host: "127.0.0.1" });
     * await using ch = await conn.createChannel();
     * await ch.declareExchange("events", "topic", { durable: true });
     * ```
     * @since 0.0.0-alpha.2
     */
    declareExchange(
      exchange: string,
      type: "direct" | "fanout" | "topic" | "headers" | (string & {}),
      options?: AmqpExchangeOptions,
    ): Promise<void>;
    /**
     * Delete an exchange (`Exchange.Delete`).
     *
     * @throws {TypeError} on invalid `exchange` or `options` types.
     * @throws {AmqpError} (`"VAEL_AMQP_CLOSED"`, `"VAEL_AMQP_CONFIG"`, `"VAEL_AMQP_TIMEOUT"`, `"VAEL_AMQP_SERVER"`, `"VAEL_AMQP_NOT_FOUND"`, `"VAEL_AMQP_PROTOCOL"`, `"VAEL_AMQP_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:amqp";
     *
     * await using conn = await connect({ host: "127.0.0.1" });
     * await using ch = await conn.createChannel();
     * await ch.deleteExchange("events", { ifUnused: true });
     * ```
     * @since 0.0.0-alpha.2
     */
    deleteExchange(exchange: string, options?: AmqpDeleteExchangeOptions): Promise<void>;
    /**
     * Declare or verify a queue (`Queue.Declare`), returning queue metadata.
     *
     * @throws {TypeError} on invalid `queue` or `options` types.
     * @throws {AmqpError} (`"VAEL_AMQP_CLOSED"`, `"VAEL_AMQP_CONFIG"`, `"VAEL_AMQP_TIMEOUT"`, `"VAEL_AMQP_SERVER"`, `"VAEL_AMQP_NOT_FOUND"`, `"VAEL_AMQP_PROTOCOL"`, `"VAEL_AMQP_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:amqp";
     *
     * await using conn = await connect({ host: "127.0.0.1" });
     * await using ch = await conn.createChannel();
     * const info = await ch.declareQueue("tasks", { durable: true });
     * console.log(info.queue, info.messageCount);
     * ```
     * @since 0.0.0-alpha.2
     */
    declareQueue(
      queue: string,
      options?: AmqpQueueOptions,
    ): Promise<{ queue: string | null; messageCount: number | null; consumerCount: number | null }>;
    /**
     * Delete a queue (`Queue.Delete`), returning purged message count.
     *
     * @throws {TypeError} on invalid `queue` or `options` types.
     * @throws {AmqpError} (`"VAEL_AMQP_CLOSED"`, `"VAEL_AMQP_CONFIG"`, `"VAEL_AMQP_TIMEOUT"`, `"VAEL_AMQP_SERVER"`, `"VAEL_AMQP_NOT_FOUND"`, `"VAEL_AMQP_PROTOCOL"`, `"VAEL_AMQP_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:amqp";
     *
     * await using conn = await connect({ host: "127.0.0.1" });
     * await using ch = await conn.createChannel();
     * const res = await ch.deleteQueue("tasks.old", { ifEmpty: true });
     * console.log(res.messageCount);
     * ```
     * @since 0.0.0-alpha.2
     */
    deleteQueue(
      queue: string,
      options?: AmqpDeleteQueueOptions,
    ): Promise<{ messageCount: number | null }>;
    /**
     * Bind `queue` to `exchange` using `routingKey` (`Queue.Bind`).
     *
     * @throws {TypeError} on invalid argument types.
     * @throws {AmqpError} (`"VAEL_AMQP_CLOSED"`, `"VAEL_AMQP_CONFIG"`, `"VAEL_AMQP_TIMEOUT"`, `"VAEL_AMQP_SERVER"`, `"VAEL_AMQP_NOT_FOUND"`, `"VAEL_AMQP_PROTOCOL"`, `"VAEL_AMQP_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:amqp";
     *
     * await using conn = await connect({ host: "127.0.0.1" });
     * await using ch = await conn.createChannel();
     * await ch.declareExchange("events", "topic", { durable: true });
     * await ch.declareQueue("orders", { durable: true });
     * await ch.bindQueue("orders", "events", "order.*");
     * ```
     * @since 0.0.0-alpha.2
     */
    bindQueue(
      queue: string,
      exchange: string,
      routingKey: string,
      args?: Record<string, unknown>,
    ): Promise<void>;
    /**
     * Publish a message to `exchange` with `routingKey` (`Basic.Publish`).
     * Resolves once frames are written to the socket; with
     * `options.confirm: true` (after `confirmSelect()`) it resolves on
     * broker `Basic.Ack` and rejects on `Basic.Nack`/timeout. Unroutable
     * `mandatory` messages are retained for `takeReturns()`.
     *
     * @throws {TypeError} on invalid `exchange`, `routingKey`, `content`, or `options` types.
     * @throws {RangeError} when numeric option fields (`deliveryMode`, `priority`, `timestamp`) are out of range.
     * @throws {AmqpError} (`"VAEL_AMQP_CLOSED"`, `"VAEL_AMQP_CONFIG"`, `"VAEL_AMQP_LIMIT"`, `"VAEL_AMQP_PROTOCOL"`, `"VAEL_AMQP_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:amqp";
     *
     * await using conn = await connect({ host: "127.0.0.1" });
     * await using ch = await conn.createChannel();
     * await ch.publish("events", "order.created", JSON.stringify({ id: 1 }), {
     *   contentType: "application/json",
     *   deliveryMode: 2,
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    publish(
      exchange: string,
      routingKey: string,
      content: string | Uint8Array,
      options?: AmqpPublishOptions,
    ): Promise<void>;
    /**
     * Poll a single message from `queue` (`Basic.Get`), or `null` if empty.
     *
     * @throws {TypeError} on invalid `queue` or `options` types.
     * @throws {AmqpError} (`"VAEL_AMQP_CLOSED"`, `"VAEL_AMQP_CONFIG"`, `"VAEL_AMQP_TIMEOUT"`, `"VAEL_AMQP_SERVER"`, `"VAEL_AMQP_NOT_FOUND"`, `"VAEL_AMQP_LIMIT"`, `"VAEL_AMQP_PROTOCOL"`, `"VAEL_AMQP_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:amqp";
     *
     * await using conn = await connect({ host: "127.0.0.1" });
     * await using ch = await conn.createChannel();
     * const msg = await ch.get("tasks");
     * if (msg) {
     *   console.log(new TextDecoder().decode(msg.content));
     *   await ch.ack(msg.deliveryTag);
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    get(queue: string, options?: { noAck?: boolean }): Promise<AmqpMessage | null>;
    /**
     * Subscribe a callback consumer (`Basic.Consume`) and resolve with its consumer tag.
     * A throwing handler terminates that consumer (broker cancel sent,
     * registry slot freed): the error is passed to `options.onError` when
     * given and rejects `consumerDone(tag)`; it never becomes an
     * unobserved rejection. Deliveries beyond the bounded per-consumer
     * queue are `Basic.Nack`(requeue)ed and surface as
     * `VAEL_AMQP_LIMIT` via the same channels instead of being dropped.
     *
     * @throws {TypeError} when `queue` is not a string, `onMessage` is not a function, or `options` is invalid.
     * @throws {AmqpError} (`"VAEL_AMQP_CLOSED"`, `"VAEL_AMQP_CONFIG"`, `"VAEL_AMQP_TIMEOUT"`, `"VAEL_AMQP_SERVER"`, `"VAEL_AMQP_NOT_FOUND"`, `"VAEL_AMQP_LIMIT"`, `"VAEL_AMQP_PROTOCOL"`, `"VAEL_AMQP_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:amqp";
     *
     * await using conn = await connect({ host: "127.0.0.1" });
     * await using ch = await conn.createChannel();
     * const tag = await ch.consume("tasks", async (msg) => {
     *   console.log(msg.routingKey);
     *   await ch.ack(msg.deliveryTag);
     * });
     * console.log("Consumer:", tag);
     * ```
     * @since 0.0.0-alpha.2
     */
    consume(
      queue: string,
      onMessage: (message: AmqpMessage) => void | Promise<void>,
      options?: AmqpConsumeOptions,
    ): Promise<string>;
    /**
     * Cancel an active consumer (`Basic.Cancel`).
     *
     * @throws {TypeError} when `consumerTag` is not a string.
     * @throws {AmqpError} (`"VAEL_AMQP_CLOSED"`, `"VAEL_AMQP_TIMEOUT"`, `"VAEL_AMQP_SERVER"`, `"VAEL_AMQP_PROTOCOL"`, `"VAEL_AMQP_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:amqp";
     *
     * await using conn = await connect({ host: "127.0.0.1" });
     * await using ch = await conn.createChannel();
     * const tag = await ch.consume("tasks", () => {});
     * await ch.cancel(tag);
     * ```
     * @since 0.0.0-alpha.2
     */
    cancel(consumerTag: string): Promise<void>;
    /**
     * Enable publisher confirms (`Confirm.Select`) on this channel;
     * required before publishing with `options.confirm: true`.
     *
     * @throws {AmqpError} (`"VAEL_AMQP_CLOSED"`, `"VAEL_AMQP_CONFIG"`, `"VAEL_AMQP_TIMEOUT"`, `"VAEL_AMQP_SERVER"`, `"VAEL_AMQP_NOT_FOUND"`, `"VAEL_AMQP_PROTOCOL"`, `"VAEL_AMQP_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:amqp";
     *
     * await using conn = await connect({ host: "127.0.0.1" });
     * await using ch = await conn.createChannel();
     * await ch.confirmSelect();
     * ```
     * @since 0.0.0-alpha.2
     */
    confirmSelect(): Promise<void>;
    /**
     * Drain retained `Basic.Return` messages for `mandatory` publishes.
     *
     * @throws {AmqpError} (`"VAEL_AMQP_CLOSED"`, `"VAEL_AMQP_PROTOCOL"`, `"VAEL_AMQP_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:amqp";
     *
     * await using conn = await connect({ host: "127.0.0.1" });
     * await using ch = await conn.createChannel();
     * await ch.publish("", "missing.queue", "hi", { mandatory: true });
     * const returned = await ch.takeReturns();
     * console.log(returned.length);
     * ```
     * @since 0.0.0-alpha.2
     */
    takeReturns(): Promise<AmqpMessage[]>;
    /**
     * Await a callback consumer's completion: resolves on clean cancel,
     * rejects with the handler/termination error otherwise.
     *
     * @throws {TypeError} when `consumerTag` is not a string.
     * @throws {AmqpError} (`"VAEL_AMQP_CLOSED"`, `"VAEL_AMQP_LIMIT"`, `"VAEL_AMQP_PROTOCOL"`, `"VAEL_AMQP_IO"`) when the consumer ended abnormally.
     * @example
     * ```ts
     * import { connect } from "vael:amqp";
     *
     * await using conn = await connect({ host: "127.0.0.1" });
     * await using ch = await conn.createChannel();
     * const tag = await ch.consume("jobs", async (m) => { console.log(m.content); });
     * await ch.consumerDone(tag).catch(() => {});
     * ```
     * @since 0.0.0-alpha.2
     */
    consumerDone(consumerTag: string): Promise<void>;
    /**
     * Start a pull-based consumer iterator (`Basic.Consume` without a pump).
     *
     * @throws {TypeError} when `queue` is not a string or `options` is invalid.
     * @throws {AmqpError} (`"VAEL_AMQP_CLOSED"`, `"VAEL_AMQP_CONFIG"`, `"VAEL_AMQP_TIMEOUT"`, `"VAEL_AMQP_SERVER"`, `"VAEL_AMQP_NOT_FOUND"`, `"VAEL_AMQP_LIMIT"`, `"VAEL_AMQP_PROTOCOL"`, `"VAEL_AMQP_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:amqp";
     *
     * await using conn = await connect({ host: "127.0.0.1" });
     * await using ch = await conn.createChannel();
     * const it = await ch.consumeIterator("jobs");
     * const first = await it.next();
     * console.log(first.done);
     * await it.return();
     * ```
     * @since 0.0.0-alpha.2
     */
    consumeIterator(queue: string, options?: AmqpConsumeIteratorOptions): Promise<AmqpConsumerIterator>;
    /**
     * Acknowledge one or more deliveries (`Basic.Ack`).
     *
     * @throws {TypeError} when `deliveryTag` or `multiple` has an invalid type.
     * @throws {RangeError} when `deliveryTag` is negative or outside valid integer bounds.
     * @throws {AmqpError} (`"VAEL_AMQP_CLOSED"`, `"VAEL_AMQP_PROTOCOL"`, `"VAEL_AMQP_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:amqp";
     *
     * await using conn = await connect({ host: "127.0.0.1" });
     * await using ch = await conn.createChannel();
     * const msg = await ch.get("tasks");
     * if (msg) await ch.ack(msg.deliveryTag);
     * ```
     * @since 0.0.0-alpha.2
     */
    ack(deliveryTag: number | bigint, multiple?: boolean): Promise<void>;
    /**
     * Negatively acknowledge one or more deliveries (`Basic.Nack`).
     *
     * @throws {TypeError} when `deliveryTag`, `multiple`, or `requeue` has an invalid type.
     * @throws {RangeError} when `deliveryTag` is negative or outside valid integer bounds.
     * @throws {AmqpError} (`"VAEL_AMQP_CLOSED"`, `"VAEL_AMQP_PROTOCOL"`, `"VAEL_AMQP_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:amqp";
     *
     * await using conn = await connect({ host: "127.0.0.1" });
     * await using ch = await conn.createChannel();
     * const msg = await ch.get("tasks");
     * if (msg) await ch.nack(msg.deliveryTag, false, true);
     * ```
     * @since 0.0.0-alpha.2
     */
    nack(deliveryTag: number | bigint, multiple?: boolean, requeue?: boolean): Promise<void>;
    /**
     * Configure channel QoS prefetch count (`Basic.Qos`).
     *
     * @throws {TypeError} when `prefetchCount` or `global` has an invalid type.
     * @throws {RangeError} when `prefetchCount` is outside `0..=65535`.
     * @throws {AmqpError} (`"VAEL_AMQP_CLOSED"`, `"VAEL_AMQP_TIMEOUT"`, `"VAEL_AMQP_SERVER"`, `"VAEL_AMQP_PROTOCOL"`, `"VAEL_AMQP_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:amqp";
     *
     * await using conn = await connect({ host: "127.0.0.1" });
     * await using ch = await conn.createChannel();
     * await ch.qos(10);
     * ```
     * @since 0.0.0-alpha.2
     */
    qos(prefetchCount: number, global?: boolean): Promise<void>;
    /**
     * Close this AMQP channel. Idempotent.
     *
     * @example
     * ```ts
     * import { connect } from "vael:amqp";
     *
     * await using conn = await connect({ host: "127.0.0.1" });
     * const ch = await conn.createChannel();
     * await ch.close();
     * ```
     * @since 0.0.0-alpha.2
     */
    close(): Promise<void>;
    /**
     * Close the channel asynchronously when disposed via `await using`.
     *
     * @example
     * ```ts
     * import { connect } from "vael:amqp";
     *
     * await using conn = await connect({ host: "127.0.0.1" });
     * await using ch = await conn.createChannel();
     * await ch.declareQueue("tasks");
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * Connected AMQP 0-9-1 broker connection returned by `connect()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AmqpConnection {
    /**
     * Open a new multiplexed `AmqpChannel` on this connection.
     *
     * @throws {AmqpError} (`"VAEL_AMQP_CLOSED"`, `"VAEL_AMQP_TIMEOUT"`, `"VAEL_AMQP_LIMIT"`, `"VAEL_AMQP_SERVER"`, `"VAEL_AMQP_PROTOCOL"`, `"VAEL_AMQP_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:amqp";
     *
     * await using conn = await connect({ host: "127.0.0.1" });
     * await using ch = await conn.createChannel();
     * await ch.qos(16);
     * ```
     * @since 0.0.0-alpha.2
     */
    createChannel(): Promise<AmqpChannel>;
    /**
     * Close the AMQP connection and all open channels. Idempotent.
     *
     * @example
     * ```ts
     * import { connect } from "vael:amqp";
     *
     * const conn = await connect({ host: "127.0.0.1" });
     * await conn.close();
     * ```
     * @since 0.0.0-alpha.2
     */
    close(): Promise<void>;
    /**
     * Close the connection asynchronously when disposed via `await using`.
     *
     * @example
     * ```ts
     * import { connect } from "vael:amqp";
     *
     * await using conn = await connect({ host: "127.0.0.1" });
     * await using ch = await conn.createChannel();
     * await ch.publish("", "tasks", "hello");
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * Connect asynchronously to an AMQP 0-9-1 broker (`vael-amqp` feature required).
   *
   * @param options AMQP connection configuration.
   * @returns Promise resolving to a connected `AmqpConnection`.
   * @throws {TypeError} on invalid argument or option types.
   * @throws {RangeError} when `port`, `heartbeatSecs`, `frameMax`, `connectTimeoutMs`, or `commandTimeoutMs` is out of range.
   * @throws {AmqpError} (`"VAEL_AMQP_CONFIG"`, `"VAEL_AMQP_CONNECT"`, `"VAEL_AMQP_TLS"`, `"VAEL_AMQP_AUTH"`, `"VAEL_AMQP_TIMEOUT"`, `"VAEL_AMQP_PROTOCOL"`, `"VAEL_AMQP_SERVER"`, `"VAEL_AMQP_IO"`) on connection or handshake failures.
   * @example
   * ```ts
   * import { connect } from "vael:amqp";
   *
   * await using conn = await connect({ host: "127.0.0.1", port: 5672 });
   * await using ch = await conn.createChannel();
   * await ch.declareQueue("tasks", { durable: true });
   * ```
   * @example
   * ```ts
   * import { connect } from "vael:amqp";
   *
   * await using conn = await connect({
   *   host: "rmq.example.internal",
   *   port: 5671,
   *   tls: true,
   *   vhost: "/prod",
   *   username: "svc",
   *   password: "secret",
   * });
   * await using ch = await conn.createChannel();
   * ```
   * @since 0.0.0-alpha.2
   */
  export function connect(options: AmqpConnectOptions): Promise<AmqpConnection>;
  /**
   * Connect via an `amqp://` / `amqps://` URL
   * (`amqps://user:pass@host:5671/vhost`); `amqps` enables verified TLS
   * and defaults to port `5671`. Credentials are never echoed in errors.
   * Automatic reconnect is a deliberate non-goal: supervise with an
   * application-level retry loop (see `vael:resilience`).
   *
   * @param url AMQP connection URL.
   * @returns Promise resolving to a connected `AmqpConnection`.
   * @throws {TypeError} on an invalid URL.
   * @throws {AmqpError} (`"VAEL_AMQP_CONFIG"`, `"VAEL_AMQP_CONNECT"`, `"VAEL_AMQP_TLS"`, `"VAEL_AMQP_AUTH"`, `"VAEL_AMQP_TIMEOUT"`, `"VAEL_AMQP_PROTOCOL"`, `"VAEL_AMQP_SERVER"`, `"VAEL_AMQP_IO"`) on connection or handshake failures.
   * @example
   * ```ts
   * import { connect } from "vael:amqp";
   *
   * await using conn = await connect("amqp://127.0.0.1:5672/");
   * await using ch = await conn.createChannel();
   * await ch.declareQueue("tasks");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function connect(url: string): Promise<AmqpConnection>;
}
