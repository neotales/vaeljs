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
 * const conn = await connect({ url: "amqp://127.0.0.1:5672" });
 * const ch = await conn.createChannel();
 * try {
 *   await ch.assertQueue("tasks", { durable: true });
 *   await ch.sendToQueue("tasks", "hello");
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
    | "VAEL_AMQP_ARGUMENT"
    | "VAEL_AMQP_CONNECT"
    | "VAEL_AMQP_AUTH"
    | "VAEL_AMQP_TLS"
    | "VAEL_AMQP_TIMEOUT"
    | "VAEL_AMQP_PROTOCOL"
    | "VAEL_AMQP_CHANNEL"
    | "VAEL_AMQP_CLOSED"
    | "VAEL_AMQP_INTERNAL";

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
    /** AMQP connection URL (`amqp://` or `amqps://`). @since 0.0.0-alpha.2 */
    url?: string;
    /** Broker hostname or IP address (default `"127.0.0.1"` when `url` is omitted). @since 0.0.0-alpha.2 */
    host?: string;
    /** Broker TCP port (`1..=65535`, default `5672` or `5671` for TLS). @since 0.0.0-alpha.2 */
    port?: number;
    /** Virtual host name (default `"/"`). @since 0.0.0-alpha.2 */
    vhost?: string;
    /** Authentication username (default `"guest"`). @since 0.0.0-alpha.2 */
    username?: string;
    /** Authentication password (default `"guest"`). @since 0.0.0-alpha.2 */
    password?: string;
    /** Enable TLS transport (`true` by default for `amqps://` URLs). @since 0.0.0-alpha.2 */
    tls?: boolean;
    /** Optional PEM-encoded CA certificate bundle for TLS verification. @since 0.0.0-alpha.2 */
    tlsCaPem?: string;
    /** AMQP heartbeat interval in seconds (`0` disables heartbeats). @since 0.0.0-alpha.2 */
    heartbeatSecs?: number;
    /** TCP/TLS/handshake timeout in milliseconds. @since 0.0.0-alpha.2 */
    connectTimeoutMs?: number;
  }

  /**
   * Options accepted by `AmqpChannel.assertExchange()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AmqpExchangeOptions {
    /** Persist exchange definition across broker restarts (default `true`). @since 0.0.0-alpha.2 */
    durable?: boolean;
    /** Delete exchange when the last queue unbinds. @since 0.0.0-alpha.2 */
    autoDelete?: boolean;
    /** Prevent clients from publishing directly to this exchange. @since 0.0.0-alpha.2 */
    internal?: boolean;
    /** Verify existence without creating or modifying the exchange. @since 0.0.0-alpha.2 */
    passive?: boolean;
    /** Additional broker-specific exchange arguments. @since 0.0.0-alpha.2 */
    arguments?: Record<string, unknown>;
  }

  /**
   * Options accepted by `AmqpChannel.assertQueue()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AmqpQueueOptions {
    /** Persist queue across broker restarts (default `true`). @since 0.0.0-alpha.2 */
    durable?: boolean;
    /** Scope queue strictly to this connection and delete on close. @since 0.0.0-alpha.2 */
    exclusive?: boolean;
    /** Delete queue when the last consumer cancels. @since 0.0.0-alpha.2 */
    autoDelete?: boolean;
    /** Verify existence without creating or modifying the queue. @since 0.0.0-alpha.2 */
    passive?: boolean;
    /** Additional broker-specific queue arguments (for example `x-dead-letter-exchange`). @since 0.0.0-alpha.2 */
    arguments?: Record<string, unknown>;
  }

  /**
   * Options and AMQP BasicProperties accepted by `publish()` and `sendToQueue()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AmqpPublishOptions {
    /** Return message via basic.return if it cannot be routed to a queue. @since 0.0.0-alpha.2 */
    mandatory?: boolean;
    /** Require immediate consumer delivery (deprecated by AMQP 0-9-1 brokers). @since 0.0.0-alpha.2 */
    immediate?: boolean;
    /** MIME content type string (for example `"application/json"`). @since 0.0.0-alpha.2 */
    contentType?: string;
    /** MIME content encoding string. @since 0.0.0-alpha.2 */
    contentEncoding?: string;
    /** Application correlation ID for RPC workflows. @since 0.0.0-alpha.2 */
    correlationId?: string;
    /** Reply queue or routing key name. @since 0.0.0-alpha.2 */
    replyTo?: string;
    /** Application message identifier. @since 0.0.0-alpha.2 */
    messageId?: string;
    /** Per-message TTL in milliseconds encoded as a string. @since 0.0.0-alpha.2 */
    expiration?: string;
    /** Delivery mode (`1` = transient, `2` = persistent). @since 0.0.0-alpha.2 */
    deliveryMode?: 1 | 2;
    /** Message priority (`0..=9`). @since 0.0.0-alpha.2 */
    priority?: number;
    /** Application message type name. @since 0.0.0-alpha.2 */
    type?: string;
    /** Custom AMQP application headers table. @since 0.0.0-alpha.2 */
    headers?: Record<string, unknown>;
  }

  /**
   * Options accepted by `AmqpChannel.consume()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AmqpConsumeOptions {
    /** Explicit consumer tag identifier. @since 0.0.0-alpha.2 */
    consumerTag?: string;
    /** Suppress messages published on the same connection. @since 0.0.0-alpha.2 */
    noLocal?: boolean;
    /** Enable automatic broker-side acknowledgment on delivery. @since 0.0.0-alpha.2 */
    noAck?: boolean;
    /** Restrict queue access to this consumer only. @since 0.0.0-alpha.2 */
    exclusive?: boolean;
    /** Per-consumer QoS prefetch count applied before consuming. @since 0.0.0-alpha.2 */
    prefetchCount?: number;
  }

  /**
   * Delivered AMQP message returned by `AmqpChannel.get()` or `AmqpChannel.consume()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AmqpMessage {
    /** Channel-scoped delivery tag for acknowledgment. @since 0.0.0-alpha.2 */
    readonly deliveryTag: number;
    /** `true` if the broker previously attempted delivery of this message. @since 0.0.0-alpha.2 */
    readonly redelivered: boolean;
    /** Source exchange name. @since 0.0.0-alpha.2 */
    readonly exchange: string;
    /** Routing key used when publishing the message. @since 0.0.0-alpha.2 */
    readonly routingKey: string;
    /** Consumer tag that received this message (empty string for `get()`). @since 0.0.0-alpha.2 */
    readonly consumerTag: string;
    /** Raw payload bytes. @since 0.0.0-alpha.2 */
    readonly content: Uint8Array;
    /** AMQP BasicProperties metadata attached to the delivery. @since 0.0.0-alpha.2 */
    readonly properties: {
      /** MIME content type. @since 0.0.0-alpha.2 */
      contentType?: string;
      /** MIME content encoding. @since 0.0.0-alpha.2 */
      contentEncoding?: string;
      /** Application correlation ID. @since 0.0.0-alpha.2 */
      correlationId?: string;
      /** Reply queue or routing key. @since 0.0.0-alpha.2 */
      replyTo?: string;
      /** Application message identifier. @since 0.0.0-alpha.2 */
      messageId?: string;
      /** Per-message TTL string. @since 0.0.0-alpha.2 */
      expiration?: string;
      /** Delivery mode (`1` transient, `2` persistent). @since 0.0.0-alpha.2 */
      deliveryMode?: number;
      /** Message priority (`0..=9`). @since 0.0.0-alpha.2 */
      priority?: number;
      /** Application message type. @since 0.0.0-alpha.2 */
      type?: string;
      /** Custom AMQP headers. @since 0.0.0-alpha.2 */
      headers?: Record<string, unknown>;
    };
    /** Decode `content` as UTF-8 text. @since 0.0.0-alpha.2 */
    text(): string;
    /** Decode `content` as UTF-8 and parse as JSON. @since 0.0.0-alpha.2 */
    json<T = unknown>(): T;
    /** Positively acknowledge this message. @since 0.0.0-alpha.2 */
    ack(multiple?: boolean): Promise<void>;
    /** Negatively acknowledge this message. @since 0.0.0-alpha.2 */
    nack(multiple?: boolean, requeue?: boolean): Promise<void>;
    /** Reject this single message. @since 0.0.0-alpha.2 */
    reject(requeue?: boolean): Promise<void>;
  }

  /**
   * Multiplexed AMQP 0-9-1 channel returned by `AmqpConnection.createChannel()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AmqpChannel {
    /** `true` after `close()` or parent connection close. @since 0.0.0-alpha.2 */
    readonly closed: boolean;
    /** Declare or verify an exchange. @since 0.0.0-alpha.2 */
    assertExchange(
      exchange: string,
      type: "direct" | "fanout" | "topic" | "headers" | (string & {}),
      options?: AmqpExchangeOptions,
    ): Promise<void>;
    /** Delete an exchange. @since 0.0.0-alpha.2 */
    deleteExchange(exchange: string, options?: { ifUnused?: boolean }): Promise<void>;
    /** Declare or verify a queue, returning queue name and message/consumer counts. @since 0.0.0-alpha.2 */
    assertQueue(
      queue: string,
      options?: AmqpQueueOptions,
    ): Promise<{ queue: string; messageCount: number; consumerCount: number }>;
    /** Delete a queue, returning purged message count. @since 0.0.0-alpha.2 */
    deleteQueue(
      queue: string,
      options?: { ifUnused?: boolean; ifEmpty?: boolean },
    ): Promise<{ messageCount: number }>;
    /** Bind `queue` to `exchange` using `routingKey`. @since 0.0.0-alpha.2 */
    bindQueue(
      queue: string,
      exchange: string,
      routingKey: string,
      args?: Record<string, unknown>,
    ): Promise<void>;
    /** Remove a binding between `queue` and `exchange`. @since 0.0.0-alpha.2 */
    unbindQueue(
      queue: string,
      exchange: string,
      routingKey: string,
      args?: Record<string, unknown>,
    ): Promise<void>;
    /** Configure channel QoS prefetch limit. @since 0.0.0-alpha.2 */
    prefetch(count: number, global?: boolean): Promise<void>;
    /** Publish a message to `exchange` with `routingKey`. @since 0.0.0-alpha.2 */
    publish(
      exchange: string,
      routingKey: string,
      content: string | Uint8Array,
      options?: AmqpPublishOptions,
    ): Promise<boolean>;
    /** Convenience wrapper publishing directly to `queue` via the default exchange. @since 0.0.0-alpha.2 */
    sendToQueue(
      queue: string,
      content: string | Uint8Array,
      options?: AmqpPublishOptions,
    ): Promise<boolean>;
    /** Poll a single message from `queue`, or `null` if empty. @since 0.0.0-alpha.2 */
    get(queue: string, options?: { noAck?: boolean }): Promise<AmqpMessage | null>;
    /** Subscribe to `queue` as an async iterable consumer stream with `.cancel()`. @since 0.0.0-alpha.2 */
    consume(
      queue: string,
      options?: AmqpConsumeOptions,
    ): Promise<AsyncIterableIterator<AmqpMessage> & { cancel(): Promise<void> }>;
    /** Acknowledge `message` on this channel. @since 0.0.0-alpha.2 */
    ack(message: AmqpMessage, multiple?: boolean): Promise<void>;
    /** Negatively acknowledge `message` on this channel. @since 0.0.0-alpha.2 */
    nack(message: AmqpMessage, multiple?: boolean, requeue?: boolean): Promise<void>;
    /** Reject `message` on this channel. @since 0.0.0-alpha.2 */
    reject(message: AmqpMessage, requeue?: boolean): Promise<void>;
    /** Close this AMQP channel. Idempotent. @since 0.0.0-alpha.2 */
    close(): Promise<void>;
    /** Close the channel asynchronously when disposed via `await using`. @since 0.0.0-alpha.2 */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * Connected AMQP 0-9-1 broker connection returned by `connect()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AmqpConnection {
    /** `true` after `close()` has been called or the broker disconnects. @since 0.0.0-alpha.2 */
    readonly closed: boolean;
    /** Open a new multiplexed `AmqpChannel` on this connection. @since 0.0.0-alpha.2 */
    createChannel(): Promise<AmqpChannel>;
    /** Close the AMQP connection and all open channels. Idempotent. @since 0.0.0-alpha.2 */
    close(): Promise<void>;
    /** Close the connection asynchronously when disposed via `await using`. @since 0.0.0-alpha.2 */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * Connect asynchronously to an AMQP 0-9-1 broker (`vael-amqp` feature required).
   *
   * @param options AMQP connection options or `amqp://` / `amqps://` URL string.
   * @returns Promise resolving to a connected `AmqpConnection`.
   * @throws {TypeError} on invalid argument types.
   * @throws {AmqpError} on connection, authentication, TLS, or timeout failures.
   * @since 0.0.0-alpha.2
   */
  export function connect(options: AmqpConnectOptions | string): Promise<AmqpConnection>;
}
