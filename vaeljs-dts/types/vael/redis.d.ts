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
    | "VAEL_REDIS_IO";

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
    /** Server TCP port (`1..=65535`, default `6379`, or `6380` when `tls: true`). @since 0.0.0-alpha.2 */
    port?: number;
    /** Optional ACL username for `AUTH` / `HELLO`. @since 0.0.0-alpha.2 */
    username?: string;
    /** Optional password for `AUTH` / `HELLO`. @since 0.0.0-alpha.2 */
    password?: string;
    /**
     * Alias of `username` accepted for cross-client consistency; `username` wins when both are set.
     * @since 0.0.0-alpha.2
     */
    user?: string;
    /**
     * Alias of `password` accepted for cross-client consistency; `password` wins when both are set.
     * @since 0.0.0-alpha.2
     */
    pass?: string;
    /** Optional `CLIENT SETNAME` name sent during handshake. @since 0.0.0-alpha.2 */
    clientName?: string;
    /**
     * Extra CA certificates (PEM string or DER bytes) added to the bundled webpki roots.
     * Verification remains fail-closed; there is deliberately no option to disable it.
     * @since 0.0.0-alpha.2
     */
    ca?: string | Uint8Array | ReadonlyArray<string | Uint8Array>;
    /** Alias of `ca`. @since 0.0.0-alpha.2 */
    caCerts?: string | Uint8Array | ReadonlyArray<string | Uint8Array>;
    /** Client certificate (PEM string or DER bytes) for mTLS; requires `key`. @since 0.0.0-alpha.2 */
    cert?: string | Uint8Array;
    /** Alias of `cert`. @since 0.0.0-alpha.2 */
    clientCert?: string | Uint8Array;
    /** Client private key (PEM string or DER bytes) for mTLS; requires `cert`. @since 0.0.0-alpha.2 */
    key?: string | Uint8Array;
    /** Alias of `key`. @since 0.0.0-alpha.2 */
    clientKey?: string | Uint8Array;
    /** TLS SNI / verification name overriding `host`. @since 0.0.0-alpha.2 */
    serverName?: string;
    /**
     * AbortSignal raced against the connect attempt (JS wrapper only).
     * @since 0.0.0-alpha.2
     */
    signal?: AbortSignal;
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
   * Options accepted by `RedisClient.expire()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface RedisExpireOptions {
    /** Only set timeout if key has no timeout (`NX`). @since 0.0.0-alpha.2 */
    nx?: boolean;
    /** Only set timeout if key has a timeout (`XX`). @since 0.0.0-alpha.2 */
    xx?: boolean;
    /** Only set timeout if new expiry is greater than current (`GT`). @since 0.0.0-alpha.2 */
    gt?: boolean;
    /** Only set timeout if new expiry is less than current (`LT`). @since 0.0.0-alpha.2 */
    lt?: boolean;
  }

  /**
   * Redis key/field argument accepted by helpers (binary-safe).
   *
   * @since 0.0.0-alpha.2
   */
  export type RedisKey = string | number | bigint | Uint8Array;

  /**
   * Value decoded from a RESP bulk/simple string or numeric reply.
   *
   * Integers within the JS safe range decode to `number`, larger integers
   * and RESP3 `BigNumber` values that fit in 64 bits decode to `bigint`,
   * and only arbitrary-precision big numbers beyond 64 bits stay strings.
   * Hash replies without binary keys are null-prototype records; replies
   * containing binary or non-string keys decode to a `Map` instead.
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
    | { [key: string]: RedisValue }
    | Map<RedisValue, RedisValue>;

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
    unsubscribe(...channels: Array<string | number | Uint8Array>): Promise<void>;
    /**
     * Resolves on clean unsubscribe/close; rejects with the termination
     * reason (`RedisError`, e.g. `VAEL_REDIS_LIMIT` on slow-consumer
     * overflow) on abnormal end or a throwing `onMessage` handler.
     *
     * @since 0.0.0-alpha.2
     */
    readonly closed: Promise<void>;
    /**
     * Termination error recorded by the subscription pump, or `null` while healthy.
     *
     * @since 0.0.0-alpha.2
     */
    readonly lastError: unknown;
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
    command<T = RedisValue>(cmd: string, ...args: Array<string | number | bigint | Uint8Array>): Promise<T>;
    /**
     * Execute a command with an explicit argument array and optional `AbortSignal`.
     *
     * Stateful commands (`MULTI`, `EXEC`, `WATCH`, `SELECT`, `CLIENT`,
     * `AUTH`, `HELLO`, subscription commands) are rejected with `TypeError`
     * because pooled connections cannot guarantee affinity: use
     * `transaction()`/`pipeline()` for transactions and `connect()`
     * credentials for `AUTH`. Blocking commands (`BLPOP`, `BRPOP`,
     * `XREAD BLOCK`, …) hold a pool permit for the whole block; use
     * `blockingCommand()` for long polls instead.
     *
     * @throws {TypeError} when `cmd` is a rejected stateful command or arguments have unsupported types.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_LIMIT"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * const added = await client.command<number>(["SADD", "tags", "ts"], { signal: AbortSignal.timeout(1000) });
     * console.log(added);
     * ```
     * @since 0.0.0-alpha.2
     */
    command<T = RedisValue>(
      cmd: string,
      ...args: Array<string | number | bigint | Uint8Array>
    ): Promise<T>;
    command<T = RedisValue>(
      cmd: string,
      args: ReadonlyArray<string | number | bigint | Uint8Array>,
      options?: { signal?: AbortSignal },
    ): Promise<T>;
    command<T = RedisValue>(
      args: ReadonlyArray<string | number | bigint | Uint8Array>,
      options?: { signal?: AbortSignal },
    ): Promise<T>;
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
    get(key: RedisKey): Promise<string | Uint8Array | null>;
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
      key: RedisKey,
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
    del(...keys: RedisKey[]): Promise<number>;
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
    exists(...keys: RedisKey[]): Promise<number>;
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
    expire(key: RedisKey, seconds: number, options?: RedisExpireOptions): Promise<number | bigint>;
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
    incr(key: RedisKey): Promise<number | bigint>;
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
    hget(key: RedisKey, field: RedisKey): Promise<string | Uint8Array | null>;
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
    hset(key: RedisKey, field: RedisKey, value: string | number | bigint | Uint8Array): Promise<number>;
    /**
     * Set multiple fields in hash `key` from a record, returning new-field count.
     *
     * @throws {TypeError} on invalid `key` or `fields` types.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_LIMIT"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * await client.hset("user:1", { role: "admin", active: "1" });
     * ```
     * @since 0.0.0-alpha.2
     */
    hset(key: RedisKey, fields: Record<string, string | number | bigint | Uint8Array>): Promise<number>;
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
    hgetall(key: RedisKey): Promise<Record<string, string | Uint8Array> | Map<string | Uint8Array, string | Uint8Array>>;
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
    lpush(key: RedisKey, ...values: Array<string | number | bigint | Uint8Array>): Promise<number>;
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
    rpush(key: RedisKey, ...values: Array<string | number | bigint | Uint8Array>): Promise<number>;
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
    lpop(key: RedisKey): Promise<string | Uint8Array | null>;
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
    rpop(key: RedisKey): Promise<string | Uint8Array | null>;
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
    lrange(key: RedisKey, start: number, stop: number): Promise<Array<string | Uint8Array>>;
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
    publish(channel: RedisKey, message: string | number | bigint | Uint8Array): Promise<number>;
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
      channels: RedisKey | readonly RedisKey[],
      onMessage: (message: string | Uint8Array, channel: string | Uint8Array) => void | Promise<void>,
    ): Promise<RedisSubscription>;
    /**
     * Pattern-subscribe (`PSUBSCRIBE`) with an async/sync message handler.
     * A throwing handler terminates the subscription: the error is recorded
     * on `sub.lastError` and rejects `sub.closed` instead of becoming an
     * unobserved rejection, while later messages are no longer delivered.
     *
     * @throws {TypeError} when `patterns` is invalid or `onMessage` is not a function.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_CONFIG"`, `"VAEL_REDIS_CONNECT"`, `"VAEL_REDIS_TLS"`, `"VAEL_REDIS_AUTH"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_LIMIT"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * await using sub = await client.psubscribe("events:*", (msg, ch) => {
     *   console.log(ch, msg);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    psubscribe(
      patterns: RedisKey | readonly RedisKey[],
      onMessage: (message: string | Uint8Array, channel: string | Uint8Array) => void | Promise<void>,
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
      commands: ReadonlyArray<ReadonlyArray<string | number | bigint | Uint8Array>>,
      options?: { signal?: AbortSignal },
    ): Promise<Array<RedisValue | RedisError>>;
    /**
     * Execute a command on a dedicated non-pooled connection (for blocking
     * commands such as `BLPOP` so they cannot starve the pool).
     *
     * @throws {TypeError} when `cmd` is a rejected stateful command.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_LIMIT"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * const job = await client.blockingCommand("BLPOP", "jobs", 5);
     * console.log(job);
     * ```
     * @since 0.0.0-alpha.2
     */
    blockingCommand<T = RedisValue>(cmd: string, ...args: Array<string | number | bigint | Uint8Array>): Promise<T>;
    /**
     * Run commands atomically inside `MULTI`…`EXEC` on one pinned
     * connection and return the `EXEC` reply array (or `null` on `WATCH`
     * abort). Per-command server errors inside the `EXEC` array are
     * `RedisError` values; the batch itself does not throw for them.
     *
     * @throws {TypeError} when `commands` is not an array of command tuples.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_LIMIT"`, `"VAEL_REDIS_IO"`) on transport or framing failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * const replies = await client.transaction([["SET", "k", "v"], ["INCR", "n"]]);
     * console.log(replies);
     * ```
     * @since 0.0.0-alpha.2
     */
    transaction(
      commands: ReadonlyArray<ReadonlyArray<string | number | bigint | Uint8Array>>,
      options?: { signal?: AbortSignal },
    ): Promise<Array<RedisValue | RedisError> | null>;
    /**
     * Get values for multiple keys (`MGET`).
     *
     * @throws {TypeError} when no keys are provided.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * console.log(await client.mget("a", "b"));
     * ```
     * @since 0.0.0-alpha.2
     */
    mget(...keys: RedisKey[]): Promise<Array<string | Uint8Array | null>>;
    /**
     * Set multiple keys from a record (`MSET`).
     *
     * @throws {TypeError} when `values` is not a non-empty object.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * await client.mset({ a: "1", b: "2" });
     * ```
     * @since 0.0.0-alpha.2
     */
    mset(values: Record<string, string | number | bigint | Uint8Array>): Promise<string>;
    /**
     * Add members to a set (`SADD`).
     *
     * @throws {TypeError} when no members are provided.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * console.log(await client.sadd("tags", "ts", "rust"));
     * ```
     * @since 0.0.0-alpha.2
     */
    sadd(key: RedisKey, ...members: Array<string | number | bigint | Uint8Array>): Promise<number>;
    /**
     * Return all members of a set (`SMEMBERS`).
     *
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * console.log(await client.smembers("tags"));
     * ```
     * @since 0.0.0-alpha.2
     */
    smembers(key: RedisKey): Promise<Array<string | Uint8Array>>;
    /**
     * Remove members from a set (`SREM`).
     *
     * @throws {TypeError} when no members are provided.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * console.log(await client.srem("tags", "ts"));
     * ```
     * @since 0.0.0-alpha.2
     */
    srem(key: RedisKey, ...members: Array<string | number | bigint | Uint8Array>): Promise<number>;
    /**
     * Delete hash fields (`HDEL`).
     *
     * @throws {TypeError} when no fields are provided.
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * console.log(await client.hdel("user:1", "role"));
     * ```
     * @since 0.0.0-alpha.2
     */
    hdel(key: RedisKey, ...fields: RedisKey[]): Promise<number>;
    /**
     * Get multiple hash field values (`HMGET`).
     *
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * console.log(await client.hmget("user:1", "role", "active"));
     * ```
     * @since 0.0.0-alpha.2
     */
    hmget(key: RedisKey, ...fields: RedisKey[]): Promise<Array<string | Uint8Array | null>>;
    /**
     * Increment a hash field by `delta` (`HINCRBY`).
     *
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * console.log(await client.hincrby("metrics", "hits", 1));
     * ```
     * @since 0.0.0-alpha.2
     */
    hincrby(key: RedisKey, field: RedisKey, delta: number | bigint): Promise<number | bigint>;
    /**
     * Return remaining TTL in seconds (`TTL`; `-1` no expire, `-2` missing).
     *
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * console.log(await client.ttl("session:42"));
     * ```
     * @since 0.0.0-alpha.2
     */
    ttl(key: RedisKey): Promise<number | bigint>;
    /**
     * Remove a key's timeout (`PERSIST`).
     *
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * console.log(await client.persist("session:42"));
     * ```
     * @since 0.0.0-alpha.2
     */
    persist(key: RedisKey): Promise<number>;
    /**
     * Set expiry at a Unix timestamp in seconds (`EXPIREAT`).
     *
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * console.log(await client.expireat("session:42", 1893456000));
     * ```
     * @since 0.0.0-alpha.2
     */
    expireat(key: RedisKey, unixSeconds: number | bigint): Promise<number>;
    /**
     * Increment integer key by `delta` (`INCRBY`).
     *
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * console.log(await client.incrby("page:visits", 5));
     * ```
     * @since 0.0.0-alpha.2
     */
    incrby(key: RedisKey, delta: number | bigint): Promise<number | bigint>;
    /**
     * Decrement integer key by `1` (`DECR`).
     *
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * console.log(await client.decr("quota"));
     * ```
     * @since 0.0.0-alpha.2
     */
    decr(key: RedisKey): Promise<number | bigint>;
    /**
     * Decrement integer key by `delta` (`DECRBY`).
     *
     * @throws {RedisError} (`"VAEL_REDIS_CLOSED"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_IO"`) on failure.
     * @example
     * ```ts
     * import { connect } from "vael:redis";
     *
     * await using client = await connect({ host: "127.0.0.1" });
     * console.log(await client.decrby("quota", 2));
     * ```
     * @since 0.0.0-alpha.2
     */
    decrby(key: RedisKey, delta: number | bigint): Promise<number | bigint>;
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
  /**
   * Connect via a `redis://` / `rediss://` URL
   * (`redis://user:pass@host:6379/0`); `rediss` enables TLS and defaults
   * to port `6380`. Credentials in the URL are never echoed in errors.
   *
   * @param url Redis connection URL.
   * @returns Promise resolving to a connected `RedisClient`.
   * @throws {TypeError} on an invalid URL.
   * @throws {RedisError} (`"VAEL_REDIS_CONFIG"`, `"VAEL_REDIS_CONNECT"`, `"VAEL_REDIS_TLS"`, `"VAEL_REDIS_AUTH"`, `"VAEL_REDIS_TIMEOUT"`, `"VAEL_REDIS_PROTOCOL"`, `"VAEL_REDIS_SERVER"`, `"VAEL_REDIS_IO"`) on connection or handshake failures.
   * @example
   * ```ts
   * import { connect } from "vael:redis";
   *
   * await using client = await connect("redis://127.0.0.1:6379/0");
   * console.log(await client.ping());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function connect(url: string): Promise<RedisClient>;
}
