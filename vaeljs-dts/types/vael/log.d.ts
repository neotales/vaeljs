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
     * const constructorExample = constructor;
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
     * const emitExample = emit;
     * ```
     */
    emit(record: LogRecord): void;
    /**
     * @example
     * ```ts
     * const flushExample = flush;
     * ```
     */
    flush?(): void | Promise<void>;
    /**
     * @example
     * ```ts
     * const shutdownExample = shutdown;
     * ```
     */
    shutdown?(): void | Promise<void>;
  }

  export interface LogProviderSpec extends LogProviderLike {
    /**
     * @example
     * ```ts
     * const emitExample = emit;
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
     * const constructorExample = constructor;
     * ```
     */
    constructor(opts?: ConsoleProviderOptions);
    readonly name: string;
    level: string | number;
    /**
     * @example
     * ```ts
     * const emitExample = emit;
     * ```
     */
    emit(record: LogRecord): void;
    /**
     * @example
     * ```ts
     * const flushExample = flush;
     * ```
     */
    flush(): void;
    /**
     * @example
     * ```ts
     * const shutdownExample = shutdown;
     * ```
     */
    shutdown(): void;
  }

  export class MemoryProvider implements LogProviderLike {
    /**
     * @example
     * ```ts
     * const constructorExample = constructor;
     * ```
     */
    constructor(opts?: { level?: string | number });
    readonly name: string;
    level: string | number;
    records: LogRecord[];
    /**
     * @example
     * ```ts
     * const emitExample = emit;
     * ```
     */
    emit(record: LogRecord): void;
    /**
     * @example
     * ```ts
     * const clearExample = clear;
     * ```
     */
    clear(): void;
    /**
     * @example
     * ```ts
     * const flushExample = flush;
     * ```
     */
    flush(): void;
    /**
     * @example
     * ```ts
     * const shutdownExample = shutdown;
     * ```
     */
    shutdown(): void;
  }

  export class NoopProvider implements LogProviderLike {
    /**
     * @example
     * ```ts
     * const constructorExample = constructor;
     * ```
     */
    constructor();
    readonly name: string;
    level: string | number;
    /**
     * @example
     * ```ts
     * const emitExample = emit;
     * ```
     */
    emit(record: LogRecord): void;
    /**
     * @example
     * ```ts
     * const flushExample = flush;
     * ```
     */
    flush(): void;
    /**
     * @example
     * ```ts
     * const shutdownExample = shutdown;
     * ```
     */
    shutdown(): void;
  }

  /** Registry of literal secret values scrubbed (longest-first) from output. */
  export class SecretRedactor {
    /**
     * @example
     * ```ts
     * const constructorExample = constructor;
     * ```
     */
    constructor(secrets?: string | string[]);
    /**
     * @example
     * ```ts
     * const registerExample = register;
     * ```
     */
    register(secret: string): this;
    /**
     * @example
     * ```ts
     * const addExample = add;
     * ```
     */
    add(secret: string): this;
    /**
     * @example
     * ```ts
     * const redactExample = redact;
     * ```
     */
    redact(text: string): string;
    /**
     * @example
     * ```ts
     * const scrubValueExample = scrubValue;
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
     * const isLevelEnabledExample = isLevelEnabled;
     * ```
     */
    isLevelEnabled(level: string | number): boolean;
    /**
     * @example
     * ```ts
     * const childExample = child;
     * ```
     */
    child(bindings?: LogBindings): Logger;
    /**
     * @example
     * ```ts
     * const traceExample = trace;
     * ```
     */
    trace(message: string | (() => [string, LogBindings?] | string), fields?: LogBindings): void;
    /**
     * @example
     * ```ts
     * const debugExample = debug;
     * ```
     */
    debug(message: string | (() => [string, LogBindings?] | string), fields?: LogBindings): void;
    /**
     * @example
     * ```ts
     * const infoExample = info;
     * ```
     */
    info(message: string | (() => [string, LogBindings?] | string), fields?: LogBindings): void;
    /**
     * @example
     * ```ts
     * const warnExample = warn;
     * ```
     */
    warn(message: string | (() => [string, LogBindings?] | string), fields?: LogBindings): void;
    /**
     * @example
     * ```ts
     * const errorExample = error;
     * ```
     */
    error(message: string | (() => [string, LogBindings?] | string), fields?: LogBindings): void;
  }

  export interface SetProviderOptions {
    lock?: boolean;
    veto?: (next: LogProviderLike, current: LogProviderLike) => boolean;
  }

  /** Create a logger facade; inherits the active span's trace correlation. */
  /**
   * @example
   * ```ts
   * const createLoggerExample = createLogger;
   * ```
   */
  export function createLogger(opts?: LoggerOptions): Logger;
  /** Install the realm-wide default provider (honors `{ lock, veto }`). */
  /**
   * @example
   * ```ts
   * const setDefaultProviderExample = setDefaultProvider;
   * ```
   */
  export function setDefaultProvider(provider: LogProviderLike, opts?: SetProviderOptions): LogProviderLike;
  /**
   * @example
   * ```ts
   * const getDefaultProviderExample = getDefaultProvider;
   * ```
   */
  export function getDefaultProvider(): LogProviderLike;
  /** Reset to a fresh console provider; throws when the provider is locked. */
  /**
   * @example
   * ```ts
   * const resetDefaultProviderExample = resetDefaultProvider;
   * ```
   */
  export function resetDefaultProvider(): LogProviderLike;
  /** Validate and brand a community log provider `{ emit, flush?, shutdown? }`. */
  /**
   * @example
   * ```ts
   * const defineLogProviderExample = defineLogProvider;
   * ```
   */
  export function defineLogProvider(spec: LogProviderSpec): LogProviderLike;
}
