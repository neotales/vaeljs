/**
 * Structured logging facade with pluggable providers, lazy level checks,
 * dynamic (including function-valued) child bindings, two-stage secret
 * redaction, and automatic correlation with the active `vael:trace` span.
 *
 * Available in both `vjs` (V8) and `vjs-lite` (QuickJS, zero-Tokio) and in
 * the `wasm32` playground runtime. `vael:console` is unaffected.
 *
 * @example
 * ```ts
 * import { createLogger, ConsoleProvider, setDefaultProvider } from "vael:log";
 *
 * setDefaultProvider(new ConsoleProvider({ level: "info", format: "auto" }));
 * const log = createLogger({ name: "auth.session" });
 * log.debug(() => ["token cache state", { keys: 3 }]); // thunk skipped when disabled
 * log.child({ tenant: "acme" }).info("session issued", { method: "passkey" });
 * ```
 *
 * @since 0.0.0-alpha.19
 */
declare module "vael:log" {
  /** Numeric severity ranks; higher is more severe. */
  export const LogLevel: {
    readonly TRACE: "trace";
    readonly DEBUG: "debug";
    readonly INFO: "info";
    readonly WARN: "warn";
    readonly ERROR: "error";
    readonly SILENT: "silent";
  };

  /** Error type for provider lock/veto and entropy failures; `code` is stable. */
  export class TelemetryError extends Error {
    /**
     * @example
     * ```ts
     * import { TelemetryError } from "vael:log";
     *
     * const err = new TelemetryError("VAEL_TELEMETRY_PROVIDER_LOCKED", "provider is locked");
     * console.log(err.code);
     * ```
     */
    constructor(code: string, message?: string);
    readonly code: string;
  }

  /** A structured log record handed to a provider's `emit`. */
  export interface LogRecord {
    timestamp: string;
    level: string;
    target: string;
    logger: string;
    message: string;
    fields: Record<string, unknown>;
    trace_id?: string;
    span_id?: string;
    trace_flags?: number;
  }

  /** Any plain object with `emit(record)` works as a custom provider. */
  export interface LogProviderLike {
    name?: string;
    level?: string | number;
    /**
     * @example
     * ```ts
     * import { defineLogProvider, type LogRecord } from "vael:log";
     *
     * const provider = defineLogProvider({
     *   emit(record: LogRecord) {
     *     console.log(record.level, record.message);
     *   },
     * });
     * ```
     */
    emit(record: LogRecord): void;
    /**
     * @example
     * ```ts
     * import { getDefaultProvider } from "vael:log";
     *
     * await getDefaultProvider().flush?.();
     * ```
     */
    flush?(): void | Promise<void>;
    /**
     * @example
     * ```ts
     * import { getDefaultProvider } from "vael:log";
     *
     * await getDefaultProvider().shutdown?.();
     * ```
     */
    shutdown?(): void | Promise<void>;
  }

  export interface LogProviderSpec extends LogProviderLike {
    /**
     * @example
     * ```ts
     * import { defineLogProvider, type LogRecord } from "vael:log";
     *
     * const provider = defineLogProvider({
     *   name: "stdout-lines",
     *   emit(record: LogRecord) {
     *     console.log(JSON.stringify(record));
     *   },
     * });
     * ```
     */
    emit(record: LogRecord): void;
  }

  export interface ConsoleProviderOptions {
    format?: "auto" | "json" | "pretty" | "ndjson";
    destination?: "stderr" | "stdout" | "split" | ((line: string) => void)
      | { write(text: string): void };
    level?: string | number;
    redactor?: SecretRedactor;
    secrets?: string[];
  }

  export class ConsoleProvider implements LogProviderLike {
    /**
     * @example
     * ```ts
     * import { ConsoleProvider, setDefaultProvider } from "vael:log";
     *
     * const provider = new ConsoleProvider({ format: "json", level: "info" });
     * setDefaultProvider(provider);
     * ```
     */
    constructor(opts?: ConsoleProviderOptions);
    readonly name: string;
    level: string | number;
    /**
     * @example
     * ```ts
     * import { ConsoleProvider } from "vael:log";
     *
     * const provider = new ConsoleProvider({ format: "json" });
     * provider.emit({
     *   timestamp: new Date().toISOString(),
     *   level: "info",
     *   target: "app",
     *   logger: "app",
     *   message: "ready",
     *   fields: {},
     * });
     * ```
     */
    emit(record: LogRecord): void;
    /**
     * @example
     * ```ts
     * import { ConsoleProvider } from "vael:log";
     *
     * const provider = new ConsoleProvider();
     * provider.flush();
     * ```
     */
    flush(): void;
    /**
     * @example
     * ```ts
     * import { ConsoleProvider } from "vael:log";
     *
     * const provider = new ConsoleProvider();
     * provider.shutdown();
     * ```
     */
    shutdown(): void;
  }

  export class MemoryProvider implements LogProviderLike {
    /**
     * @example
     * ```ts
     * import { MemoryProvider, createLogger } from "vael:log";
     *
     * const memory = new MemoryProvider({ level: "debug" });
     * const log = createLogger({ name: "test", provider: memory });
     * log.info("captured");
     * ```
     */
    constructor(opts?: { level?: string | number });
    readonly name: string;
    level: string | number;
    records: LogRecord[];
    /**
     * @example
     * ```ts
     * import { MemoryProvider } from "vael:log";
     *
     * const memory = new MemoryProvider();
     * memory.emit({
     *   timestamp: new Date().toISOString(),
     *   level: "info",
     *   target: "app",
     *   logger: "app",
     *   message: "ok",
     *   fields: {},
     * });
     * ```
     */
    emit(record: LogRecord): void;
    /**
     * @example
     * ```ts
     * import { MemoryProvider } from "vael:log";
     *
     * const memory = new MemoryProvider();
     * memory.clear();
     * ```
     */
    clear(): void;
    /**
     * @example
     * ```ts
     * import { MemoryProvider } from "vael:log";
     *
     * const memory = new MemoryProvider();
     * memory.flush();
     * ```
     */
    flush(): void;
    /**
     * @example
     * ```ts
     * import { MemoryProvider } from "vael:log";
     *
     * const memory = new MemoryProvider();
     * memory.shutdown();
     * ```
     */
    shutdown(): void;
  }

  export class NoopProvider implements LogProviderLike {
    /**
     * @example
     * ```ts
     * import { NoopProvider, createLogger } from "vael:log";
     *
     * const log = createLogger({ provider: new NoopProvider() });
     * log.info("dropped");
     * ```
     */
    constructor();
    readonly name: string;
    level: string | number;
    /**
     * @example
     * ```ts
     * import { NoopProvider } from "vael:log";
     *
     * const noop = new NoopProvider();
     * noop.emit({
     *   timestamp: new Date().toISOString(),
     *   level: "info",
     *   target: "app",
     *   logger: "app",
     *   message: "ignored",
     *   fields: {},
     * });
     * ```
     */
    emit(record: LogRecord): void;
    /**
     * @example
     * ```ts
     * import { NoopProvider } from "vael:log";
     *
     * new NoopProvider().flush();
     * ```
     */
    flush(): void;
    /**
     * @example
     * ```ts
     * import { NoopProvider } from "vael:log";
     *
     * new NoopProvider().shutdown();
     * ```
     */
    shutdown(): void;
  }

  /** Registry of literal secret values scrubbed (longest-first) from output. */
  export class SecretRedactor {
    /**
     * @example
     * ```ts
     * import { SecretRedactor } from "vael:log";
     *
     * const redactor = new SecretRedactor(["tok_live_123456"]);
     * console.log(redactor.redact("bearer tok_live_123456"));
     * ```
     */
    constructor(secrets?: string | string[]);
    /**
     * @example
     * ```ts
     * import { SecretRedactor } from "vael:log";
     *
     * const redactor = new SecretRedactor();
     * redactor.register("sk_secret_value");
     * ```
     */
    register(secret: string): this;
    /**
     * @example
     * ```ts
     * import { SecretRedactor } from "vael:log";
     *
     * const redactor = new SecretRedactor();
     * redactor.add("api_key_987654");
     * ```
     */
    add(secret: string): this;
    /**
     * @example
     * ```ts
     * import { SecretRedactor } from "vael:log";
     *
     * const redactor = new SecretRedactor("s3cr3t");
     * const safe = redactor.redact("token=s3cr3t");
     * ```
     */
    redact(text: string): string;
    /**
     * @example
     * ```ts
     * import { SecretRedactor } from "vael:log";
     *
     * const redactor = new SecretRedactor("s3cr3t");
     * const safeObj = redactor.scrubValue({ note: "uses s3cr3t" });
     * ```
     */
    scrubValue<T>(value: T): T;
  }

  /** Static or lazy bindings; function values run only when the level is enabled. */
  export type LogBindings = Record<string, unknown> | Record<string, () => unknown>;

  export interface LoggerOptions {
    name?: string;
    target?: string;
    bindings?: LogBindings;
    provider?: LogProviderLike;
    level?: string | number;
  }

  declare class Logger {
    readonly name: string;
    /**
     * @example
     * ```ts
     * import { createLogger } from "vael:log";
     *
     * const log = createLogger({ name: "worker" });
     * if (log.isLevelEnabled("debug")) {
     *   log.debug("expensive diagnostics");
     * }
     * ```
     */
    isLevelEnabled(level: string | number): boolean;
    /**
     * @example
     * ```ts
     * import { createLogger } from "vael:log";
     *
     * const reqLog = createLogger({ name: "http" }).child({ requestId: "req-1" });
     * reqLog.info("handled");
     * ```
     */
    child(bindings?: LogBindings): Logger;
    /**
     * @example
     * ```ts
     * import { createLogger } from "vael:log";
     *
     * const log = createLogger({ name: "parser", level: "trace" });
     * log.trace("token scanned", { offset: 12 });
     * ```
     */
    trace(message: string | (() => [string, LogBindings?] | string), fields?: LogBindings): void;
    /**
     * @example
     * ```ts
     * import { createLogger } from "vael:log";
     *
     * const log = createLogger({ name: "cache", level: "debug" });
     * log.debug(() => ["cache lookup", { hit: true }]);
     * ```
     */
    debug(message: string | (() => [string, LogBindings?] | string), fields?: LogBindings): void;
    /**
     * @example
     * ```ts
     * import { createLogger } from "vael:log";
     *
     * const log = createLogger({ name: "server" });
     * log.info("listening", { port: 8080 });
     * ```
     */
    info(message: string | (() => [string, LogBindings?] | string), fields?: LogBindings): void;
    /**
     * @example
     * ```ts
     * import { createLogger } from "vael:log";
     *
     * const log = createLogger({ name: "pool" });
     * log.warn("connection retry", { attempt: 2 });
     * ```
     */
    warn(message: string | (() => [string, LogBindings?] | string), fields?: LogBindings): void;
    /**
     * @example
     * ```ts
     * import { createLogger } from "vael:log";
     *
     * const log = createLogger({ name: "db" });
     * log.error("query failed", { code: "ECONNRESET" });
     * ```
     */
    error(message: string | (() => [string, LogBindings?] | string), fields?: LogBindings): void;
  }

  export interface SetProviderOptions {
    /** Lock the default provider so subsequent `setDefaultProvider`/`resetDefaultProvider` calls throw `TelemetryError` (`VAEL_TELEMETRY_PROVIDER_LOCKED`). */
    lock?: boolean;
    veto?: (next: LogProviderLike, current: LogProviderLike) => boolean;
  }

  /**
   * Create a logger facade; inherits the active span's trace correlation.
   *
   * @example
   * ```ts
   * import { createLogger } from "vael:log";
   *
   * const log = createLogger({ name: "orders", bindings: { env: "prod" } });
   * log.info("order placed", { orderId: "ord-42" });
   * ```
   */
  export function createLogger(opts?: LoggerOptions): Logger;

  /**
   * Install the realm-wide default provider (honors `{ lock, veto }`).
   *
   * **Provider lock contract:** Once locked (via `{ lock: true }` or host
   * `RuntimeOptions::with_telemetry_provider_lock(true)`), subsequent calls to
   * `setDefaultProvider` or `resetDefaultProvider` throw `TelemetryError` with
   * code `VAEL_TELEMETRY_PROVIDER_LOCKED`, and `getDefaultProvider()` returns a
   * frozen facade so guest code cannot mutate the active pipeline.
   *
   * @example
   * ```ts
   * import { ConsoleProvider, setDefaultProvider } from "vael:log";
   *
   * setDefaultProvider(new ConsoleProvider({ format: "ndjson", level: "info" }), { lock: true });
   * ```
   */
  export function setDefaultProvider(provider: LogProviderLike, opts?: SetProviderOptions): LogProviderLike;

  /**
   * Return the realm-wide default log provider. When the provider is locked,
   * returns a frozen read-only facade rather than a mutable live instance.
   *
   * @example
   * ```ts
   * import { getDefaultProvider } from "vael:log";
   *
   * const provider = getDefaultProvider();
   * console.log(provider.name);
   * ```
   */
  export function getDefaultProvider(): LogProviderLike;

  /**
   * Reset to a fresh console provider. Throws `TelemetryError`
   * (`VAEL_TELEMETRY_PROVIDER_LOCKED`) when the default provider is locked.
   *
   * @example
   * ```ts
   * import { resetDefaultProvider } from "vael:log";
   *
   * const provider = resetDefaultProvider();
   * console.log(provider.name);
   * ```
   */
  export function resetDefaultProvider(): LogProviderLike;

  /**
   * Validate and brand a community log provider `{ emit, flush?, shutdown? }`.
   *
   * @example
   * ```ts
   * import { defineLogProvider, setDefaultProvider, type LogRecord } from "vael:log";
   *
   * const sink = defineLogProvider({
   *   name: "custom",
   *   emit(record: LogRecord) {
   *     console.log(record.message);
   *   },
   * });
   * setDefaultProvider(sink);
   * ```
   */
  export function defineLogProvider(spec: LogProviderSpec): LogProviderLike;
}
