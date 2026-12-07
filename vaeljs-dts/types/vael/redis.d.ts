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
 * const client = await connect({ host: "127.0.0.1", port: 6379 });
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
    | "VAEL_REDIS_CONFIG"
    | "VAEL_REDIS_CONNECT"
    | "VAEL_REDIS_TLS"
    | "VAEL_REDIS_AUTH"
    | "VAEL_REDIS_TIMEOUT"
    | "VAEL_REDIS_PROTOCOL"
    | "VAEL_REDIS_SERVER"
    | "VAEL_REDIS_LIMIT"
    | "VAEL_REDIS_CLOSED"
    | "VAEL_REDIS_IO"
    | "VAEL_REDIS_NOT_FOUND";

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
     * @example
     * ```ts
     * import { RedisError } from "vael:redis";
     *
     * const err = new RedisError("VAEL_REDIS_TIMEOUT", "Command timed out");
     * console.log(err.name, err.code, err.message);
     * ```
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
    /** Server hostname or IP address (required). @since 0.0.0-alpha.2 */
    host: string;
    /** Server TCP port (`1..=65535`, default `6379`). @since 0.0.0-alpha.2 */
    port?: number;
    /** Optional ACL username for `AUTH` / `HELLO`. @since 0.0.0-alpha.2 */
    username?: string;
    /** Optional password for `AUTH` / `HELLO`. @since 0.0.0-alpha.2 */
    password?: string;
    /** Logical database index (`0..=65535`, default `0`). @since 0.0.0-alpha.2 */
    db?: number;
    /** Enable fail-closed rustls TLS transport (default `false`). @since 0.0.0-alpha.2 */
    tls?: boolean;
    /** RESP protocol version (`2` or `3`). @since 0.0.0-alpha.2 */
    protocol?: 2 | 3;
    /** Maximum pooled connections (`1..=128`). @since 0.0.0-alpha.2 */
    maxConnections?: number;
    /** TCP/TLS connect timeout in milliseconds (`1..=300000`). @since 0.0.0-alpha.2 */
    connectTimeoutMs?: number;
    /** Per-command execution timeout in milliseconds (`1..=300000`). @since 0.0.0-alpha.2 */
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
    /** Retain existing time-to-live associated with `key` (`KEEPTTL`). @since 0.0.0-alpha.2 */
    keepTtl?: boolean;
    /** Return the previous value stored at `key`, or `null` (`GET`). @since 0.0.0-alpha.2 */
    get?: boolean;
  }

  /**
   * Value decoded from a RESP bulk/simple string or numeric reply.
   *
   * @since 0.0.0-alpha.2
   */
  export type RedisValue =
    | string
    | number
    | bigint
    | boolean
    | Uint8Array
    | null
    | RedisValue[]
    | { [key: string]: RedisValue };

  /**
   * Active Redis Pub/Sub subscription handle returned by `subscribe()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface RedisSubscription {
    /**
     * Unsubscribe from specific channels, or close the subscription if no channels are provided.
     *
     * @throws {TypeError} when any channel argument is not a string.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_IO"`) on transport or protocol failures.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * const sub = await client.subscribe(["events:a", "events:b"], (msg) => console.log(msg));
     * await sub.unsubscribe("events:a");
     * await sub.unsubscribe();
     * ```
     * @since 0.0.0-alpha.2
     */
    unsubscribe(...channels: string[]): Promise<void>;
    /**
     * Close the Pub/Sub subscription and release its dedicated connection.
     *
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * const sub = await client.subscribe("jobs", (msg) => console.log(msg));
     * await sub.close();
     * ```
     * @since 0.0.0-alpha.2
     */
    close(): Promise<void>;
    /**
     * Close the subscription asynchronously when disposed via `await using`.
     *
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * await using sub = await client.subscribe("jobs", (msg) => console.log(msg));
     * console.log(typeof sub.close);
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * Connected async Redis client handle returned by `connect()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface RedisClient {
    /**
     * Execute an arbitrary Redis command with raw arguments.
     *
     * @throws {TypeError} when `cmd` is not a non-empty string or arguments have unsupported types.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_LIMIT"`, `"VAEL_REDIS_IO"`) on client or server failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * const added = await client.command<number>("SADD", "tags", "ts", "rust");
     * console.log(added);
     * ```
     * @since 0.0.0-alpha.2
     */
    command<T = RedisValue>(cmd: string, ...args: Array<string | number | Uint8Array>): Promise<T>;
    /**
     * Send `PING` with an optional message and return the server reply.
     *
     * @throws {TypeError} when `message` is provided and not a string.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * console.log(await client.ping()); // "PONG"
     * console.log(await client.ping("hello")); // "hello"
     * ```
     * @since 0.0.0-alpha.2
     */
    ping(message?: string): Promise<string>;
    /**
     * Get string/binary value for `key`, or `null` if absent.
     *
     * @throws {TypeError} when `key` is not a string.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_LIMIT"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * const value = await client.get("session:42");
     * console.log(value ?? "missing");
     * ```
     * @since 0.0.0-alpha.2
     */
    get(key: string): Promise<string | Uint8Array | null>;
    /**
     * Set `key` to `value` with optional expiration/condition flags.
     *
     * @throws {TypeError} on invalid `key`, `value`, or `options` types.
     * @throws {RangeError} when `options.ex` or `options.px` is outside valid integer bounds.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_CONFIG"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_LIMIT"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * await client.set("lock:job", "worker-1", { ex: 30, nx: true });
     * ```
     * @since 0.0.0-alpha.2
     */
    set(
      key: string,
      value: string | number | Uint8Array,
      options?: RedisSetOptions,
    ): Promise<string | Uint8Array | null>;
    /**
     * Delete one or more keys and return the number of keys removed.
     *
     * @throws {TypeError} when no keys are provided or any key is not a string.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * const removed = await client.del("cache:a", "cache:b");
     * console.log(removed);
     * ```
     * @since 0.0.0-alpha.2
     */
    del(...keys: string[]): Promise<number>;
    /**
     * Count how many of the specified keys exist.
     *
     * @throws {TypeError} when no keys are provided or any key is not a string.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * const present = await client.exists("cache:a", "cache:b");
     * console.log(present);
     * ```
     * @since 0.0.0-alpha.2
     */
    exists(...keys: string[]): Promise<number>;
    /**
     * Set a timeout on `key` in seconds (`1` if timeout was set, `0` otherwise).
     *
     * @throws {TypeError} when `key` is not a string or `seconds` is not a number.
     * @throws {RangeError} when `seconds` is not a finite integer.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * await client.set("temp", "1");
     * const ok = await client.expire("temp", 120);
     * console.log(ok);
     * ```
     * @since 0.0.0-alpha.2
     */
    expire(key: string, seconds: number): Promise<number | bigint>;
    /**
     * Atomically increment integer key by `1`.
     *
     * @throws {TypeError} when `key` is not a string.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * const visits = await client.incr("page:visits");
     * console.log(visits);
     * ```
     * @since 0.0.0-alpha.2
     */
    incr(key: string): Promise<number | bigint>;
    /**
     * Get field value from hash `key`, or `null` if missing.
     *
     * @throws {TypeError} when `key` or `field` is not a string.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_LIMIT"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * const role = await client.hget("user:1", "role");
     * console.log(role);
     * ```
     * @since 0.0.0-alpha.2
     */
    hget(key: string, field: string): Promise<string | Uint8Array | null>;
    /**
     * Set `field` in hash `key` to `value`, returning number of new fields added.
     *
     * @throws {TypeError} on invalid `key`, `field`, or `value` types.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_LIMIT"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * await client.hset("user:1", "role", "admin");
     * ```
     * @since 0.0.0-alpha.2
     */
    hset(key: string, field: string, value: string | number | Uint8Array): Promise<number>;
    /**
     * Return all fields and values of hash `key`.
     *
     * @throws {TypeError} when `key` is not a string.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_LIMIT"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * const user = await client.hgetall("user:1");
     * console.log(user);
     * ```
     * @since 0.0.0-alpha.2
     */
    hgetall(key: string): Promise<Record<string, string | Uint8Array>>;
    /**
     * Prepend values to list `key`, returning resulting list length.
     *
     * @throws {TypeError} when `key` is not a string or no values are provided.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_LIMIT"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * const len = await client.lpush("queue:high", "job-2", "job-1");
     * console.log(len);
     * ```
     * @since 0.0.0-alpha.2
     */
    lpush(key: string, ...values: Array<string | number | Uint8Array>): Promise<number>;
    /**
     * Append values to list `key`, returning resulting list length.
     *
     * @throws {TypeError} when `key` is not a string or no values are provided.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_LIMIT"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * const len = await client.rpush("queue:jobs", "job-1", "job-2");
     * console.log(len);
     * ```
     * @since 0.0.0-alpha.2
     */
    rpush(key: string, ...values: Array<string | number | Uint8Array>): Promise<number>;
    /**
     * Remove and return the first element of list `key`, or `null`.
     *
     * @throws {TypeError} when `key` is not a string.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_LIMIT"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * const next = await client.lpop("queue:jobs");
     * console.log(next);
     * ```
     * @since 0.0.0-alpha.2
     */
    lpop(key: string): Promise<string | Uint8Array | null>;
    /**
     * Remove and return the last element of list `key`, or `null`.
     *
     * @throws {TypeError} when `key` is not a string.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_LIMIT"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * const last = await client.rpop("queue:jobs");
     * console.log(last);
     * ```
     * @since 0.0.0-alpha.2
     */
    rpop(key: string): Promise<string | Uint8Array | null>;
    /**
     * Return elements `[start, stop]` from list `key`.
     *
     * @throws {TypeError} when `key` is not a string or `start`/`stop` are not numbers.
     * @throws {RangeError} when `start` or `stop` is not a safe integer.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_LIMIT"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * const items = await client.lrange("queue:jobs", 0, -1);
     * console.log(items);
     * ```
     * @since 0.0.0-alpha.2
     */
    lrange(key: string, start: number, stop: number): Promise<Array<string | Uint8Array>>;
    /**
     * Publish `message` to `channel`, returning subscriber delivery count.
     *
     * @throws {TypeError} when `channel` is not a string or `message` has an invalid type.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_LIMIT"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * const delivered = await client.publish("notifications", JSON.stringify({ id: 1 }));
     * console.log(delivered);
     * ```
     * @since 0.0.0-alpha.2
     */
    publish(channel: string, message: string | number | Uint8Array): Promise<number>;
    /**
     * Subscribe to one or more Pub/Sub channels with an async/sync message handler.
     *
     * @throws {TypeError} when `channels` is invalid or `onMessage` is not a function.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_CONFIG"`, `"VAEL_REDIS_CONNECT"`, `"VAEL_REDIS_TLS"`, `"VAEL_REDIS_AUTH"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * await using sub = await client.subscribe("notifications", (message, channel) => {
     *   console.log(channel, message);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    subscribe(
      channels: string | readonly string[],
      onMessage: (message: string | Uint8Array, channel: string) => void | Promise<void>,
    ): Promise<RedisSubscription>;
    /**
     * Execute a batch of commands in a single pipeline round-trip.
     *
     * @throws {TypeError} when `commands` is not an array of command tuples.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_LIMIT"`, `"VAEL_REDIS_IO"`) on transport or framing failure (per-command server errors are returned as `RedisError` values in the result array).
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * const replies = await client.pipeline([
     *   ["SET", "k1", "v1"],
     *   ["INCR", "counter"],
     *   ["GET", "k1"],
     * ]);
     * console.log(replies);
     * ```
     * @since 0.0.0-alpha.2
     */
    pipeline(
      commands: ReadonlyArray<ReadonlyArray<string | number | Uint8Array>>,
    ): Promise<Array<RedisValue | RedisError>>;
    /**
     * Close the Redis client connection pool. Idempotent.
     *
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * const client = await connect({ host: "127.0.0.1" });
     * await client.ping();
     * await client.close();
     * ```
     * @since 0.0.0-alpha.2
     */
    close(): Promise<void>;
    /**
     * Close the client asynchronously when disposed via `await using`.
     *
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * console.log(await client.ping());
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * Connect asynchronously to a Redis server (`vael-redis` feature required).
   *
   * @param options Redis connection configuration.
   * @returns Promise resolving to a connected `RedisClient`.
   * @throws {TypeError} on invalid argument or option types.
   * @throws {RangeError} when `port`, `db`, `maxConnections`, `connectTimeoutMs`, or `commandTimeoutMs` is out of range.
   * @throws {RedisError} (`"VAEL_REDIS_CONFIG"`, `"VAEL_REDIS_CONNECT"`, `"VAEL_REDIS_TLS"`, `"VAEL_REDIS_AUTH"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_IO"`) on connection or handshake failures.
   * @example
   * ```ts
   * import { connect } from "vael:redis";
   *
   * await using client = await connect({ host: "127.0.0.1", port: 6379 });
   * await client.set("greeting", "hello", { ex: 60 });
   * console.log(await client.get("greeting"));
   * ```
   * @example
   * ```ts
   * import { connect } from "vael:redis";
   *
   * await using client = await connect({
   *   host: "redis.example.internal",
   *   port: 6380,
   *   tls: true,
   *   username: "worker",
   *   password: "secret",
   *   protocol: 3,
   *   commandTimeoutMs: 5_000,
   * });
   * console.log(await client.ping());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function connect(options: RedisConnectOptions): Promise<RedisClient>;
}
