/**
 * Async Redis client, commands, and Pub/Sub subscriptions (`vael:redis`).
 *
 * Available in the `vjs` (`vaeljs`) runtime only when built with the opt-in
 * `vael-redis` (or `vael-messaging`) Cargo feature; absent in default builds
 * and in `vjs-lite`.
 *
 * @example
 * ```ts
 * import { connect } from "vael:redis";
 *
 * const client = await connect({ url: "redis://127.0.0.1:6379" });
 * try {
 *   await client.set("greeting", "hello", { ex: 60 });
 *   console.log(await client.get("greeting"));
 * } finally {
 *   await client.close();
 * }
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "vael:redis" {
  /**
   * Stable screaming-snake-case error codes reported on `RedisError.code`.
   *
   * @since 0.0.0-alpha.2
   */
  export type RedisErrorCode =
    | "VAEL_REDIS_ARGUMENT"
    | "VAEL_REDIS_CONNECT"
    | "VAEL_REDIS_AUTH"
    | "VAEL_REDIS_TLS"
    | "VAEL_REDIS_TIMEOUT"
    | "VAEL_REDIS_PROTOCOL"
    | "VAEL_REDIS_CLOSED"
    | "VAEL_REDIS_COMMAND"
    | "VAEL_REDIS_SUBSCRIPTION"
    | "VAEL_REDIS_INTERNAL";

  /**
   * Redacted Redis client error carrying a stable `RedisErrorCode`.
   *
   * @since 0.0.0-alpha.2
   */
  export class RedisError extends Error {
    /** Error name (`"RedisError"`). @since 0.0.0-alpha.2 */
    override name: "RedisError";
    /** Machine-readable Redis error code. @since 0.0.0-alpha.2 */
    code: RedisErrorCode;

    /**
     * Construct a `RedisError`.
     *
     * @param code Machine-readable `RedisErrorCode`.
     * @param message Human-readable redacted error description.
     * @since 0.0.0-alpha.2
     */
    constructor(code: RedisErrorCode, message: string);
  }

  /**
   * Connection configuration accepted by `connect(options)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface RedisConnectOptions {
    /** Redis connection URL (`redis://` or `rediss://`). @since 0.0.0-alpha.2 */
    url?: string;
    /** Server hostname or IP address (default `"127.0.0.1"` when `url` is omitted). @since 0.0.0-alpha.2 */
    host?: string;
    /** Server TCP port (`1..=65535`, default `6379`). @since 0.0.0-alpha.2 */
    port?: number;
    /** Optional ACL username for `AUTH`. @since 0.0.0-alpha.2 */
    username?: string;
    /** Optional password for `AUTH`. @since 0.0.0-alpha.2 */
    password?: string;
    /** Logical database index (`>= 0`, default `0`). @since 0.0.0-alpha.2 */
    db?: number;
    /** Enable TLS transport (`true` by default for `rediss://` URLs). @since 0.0.0-alpha.2 */
    tls?: boolean;
    /** Optional PEM-encoded CA certificate bundle for TLS verification. @since 0.0.0-alpha.2 */
    tlsCaPem?: string;
    /** Optional TLS SNI server name override. @since 0.0.0-alpha.2 */
    serverName?: string;
    /** TCP/TLS connect timeout in milliseconds. @since 0.0.0-alpha.2 */
    connectTimeoutMs?: number;
    /** Per-command execution timeout in milliseconds. @since 0.0.0-alpha.2 */
    commandTimeoutMs?: number;
  }

  /**
   * Options accepted by `RedisClient.set()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface RedisSetOptions {
    /** Expiration time in seconds (`EX`). @since 0.0.0-alpha.2 */
    ex?: number;
    /** Expiration time in milliseconds (`PX`). @since 0.0.0-alpha.2 */
    px?: number;
    /** Only set the key if it does not already exist (`NX`). @since 0.0.0-alpha.2 */
    nx?: boolean;
    /** Only set the key if it already exists (`XX`). @since 0.0.0-alpha.2 */
    xx?: boolean;
    /** Return the previous string value stored at `key`, or `null` (`GET`). @since 0.0.0-alpha.2 */
    get?: boolean;
    /** Retain existing time-to-live associated with `key` (`KEEPTTL`). @since 0.0.0-alpha.2 */
    keepttl?: boolean;
  }

  /**
   * Active Redis Pub/Sub subscription stream returned by `subscribe()` and `psubscribe()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface RedisSubscription {
    /** Subscribed channel or pattern string. @since 0.0.0-alpha.2 */
    readonly channel: string;
    /** `true` once unsubscribed or closed. @since 0.0.0-alpha.2 */
    readonly closed: boolean;
    /** Await the next published message, or `null` when closed. @since 0.0.0-alpha.2 */
    next(): Promise<{ channel: string; pattern?: string; payload: string } | null>;
    /** Unsubscribe and release the underlying Pub/Sub stream. @since 0.0.0-alpha.2 */
    unsubscribe(): Promise<void>;
    /** Iterate asynchronously over incoming Pub/Sub messages. @since 0.0.0-alpha.2 */
    [Symbol.asyncIterator](): AsyncIterableIterator<{
      channel: string;
      pattern?: string;
      payload: string;
    }>;
    /** Unsubscribe asynchronously when disposed via `await using`. @since 0.0.0-alpha.2 */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * Connected async Redis client handle returned by `connect()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface RedisClient {
    /** `true` after `close()` has been called. @since 0.0.0-alpha.2 */
    readonly closed: boolean;

    /** Send `PING` with an optional message and return the server reply. @since 0.0.0-alpha.2 */
    ping(message?: string): Promise<string>;
    /** Get string value for `key`, or `null` if absent. @since 0.0.0-alpha.2 */
    get(key: string): Promise<string | null>;
    /** Get raw binary value for `key`, or `null` if absent. @since 0.0.0-alpha.2 */
    getBytes(key: string): Promise<Uint8Array | null>;
    /** Set `key` to `value` with optional expiration/condition flags. @since 0.0.0-alpha.2 */
    set(
      key: string,
      value: string | Uint8Array,
      options?: RedisSetOptions,
    ): Promise<string | null>;
    /** Delete one or more keys and return the number of keys removed. @since 0.0.0-alpha.2 */
    del(...keys: string[]): Promise<number>;
    /** Count how many of the specified keys exist. @since 0.0.0-alpha.2 */
    exists(...keys: string[]): Promise<number>;
    /** Set a timeout on `key` in seconds (`true` if applied). @since 0.0.0-alpha.2 */
    expire(key: string, seconds: number): Promise<boolean>;
    /** Return remaining time-to-live in seconds (`-1` if persistent, `-2` if missing). @since 0.0.0-alpha.2 */
    ttl(key: string): Promise<number>;
    /** Atomically increment integer key by `1`. @since 0.0.0-alpha.2 */
    incr(key: string): Promise<number>;
    /** Atomically increment integer key by `delta`. @since 0.0.0-alpha.2 */
    incrBy(key: string, delta: number): Promise<number>;
    /** Atomically decrement integer key by `1`. @since 0.0.0-alpha.2 */
    decr(key: string): Promise<number>;
    /** Get field value from hash `key`, or `null` if missing. @since 0.0.0-alpha.2 */
    hget(key: string, field: string): Promise<string | null>;
    /** Set `field` in hash `key` to `value`, returning number of new fields added. @since 0.0.0-alpha.2 */
    hset(key: string, field: string, value: string | Uint8Array): Promise<number>;
    /** Return all fields and values of hash `key`. @since 0.0.0-alpha.2 */
    hgetAll(key: string): Promise<Record<string, string>>;
    /** Delete one or more fields from hash `key`. @since 0.0.0-alpha.2 */
    hdel(key: string, ...fields: string[]): Promise<number>;
    /** Prepend values to list `key`, returning resulting list length. @since 0.0.0-alpha.2 */
    lpush(key: string, ...values: Array<string | Uint8Array>): Promise<number>;
    /** Append values to list `key`, returning resulting list length. @since 0.0.0-alpha.2 */
    rpush(key: string, ...values: Array<string | Uint8Array>): Promise<number>;
    /** Remove and return the first element of list `key`, or `null`. @since 0.0.0-alpha.2 */
    lpop(key: string): Promise<string | null>;
    /** Remove and return the last element of list `key`, or `null`. @since 0.0.0-alpha.2 */
    rpop(key: string): Promise<string | null>;
    /** Return elements `[start, stop]` from list `key`. @since 0.0.0-alpha.2 */
    lrange(key: string, start: number, stop: number): Promise<string[]>;
    /** Publish `message` to `channel`, returning subscriber delivery count. @since 0.0.0-alpha.2 */
    publish(channel: string, message: string | Uint8Array): Promise<number>;
    /** Subscribe to exact Pub/Sub `channel`. @since 0.0.0-alpha.2 */
    subscribe(channel: string): Promise<RedisSubscription>;
    /** Subscribe to Pub/Sub pattern `pattern`. @since 0.0.0-alpha.2 */
    psubscribe(pattern: string): Promise<RedisSubscription>;
    /** Execute an arbitrary Redis command with raw arguments. @since 0.0.0-alpha.2 */
    command<T = unknown>(cmd: string, ...args: Array<string | number | Uint8Array>): Promise<T>;
    /** Close the Redis client connection. Idempotent. @since 0.0.0-alpha.2 */
    close(): Promise<void>;
    /** Close the client asynchronously when disposed via `await using`. @since 0.0.0-alpha.2 */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * Connect asynchronously to a Redis server (`vael-redis` feature required).
   *
   * @param options Redis connection options or `redis://` / `rediss://` URL string.
   * @returns Promise resolving to a connected `RedisClient`.
   * @throws {TypeError} on invalid argument types.
   * @throws {RedisError} on connection, authentication, TLS, or timeout failures.
   * @since 0.0.0-alpha.2
   */
  export function connect(options: RedisConnectOptions | string): Promise<RedisClient>;
}
