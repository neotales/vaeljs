/**
 * Structured logging facade with pluggable providers, lazy level checks,
 * dynamic (including function-valued) child bindings, two-stage secret
 * redaction, automatic correlation with the active `vael:trace` span,
 * W3C baggage propagation, level/category filters, and three call styles:
 * classic fields, lazy thunks, Go/slog-style variadic interleaving, and
 * .NET-style `{placeholder}` message templates. JSON/NDJSON and file sinks
 * live in `vael:log/json` and `vael:log/file`.
 *
 * Available in both `vjs` (V8) and `vjs-lite` (QuickJS, zero-Tokio) and in
 * the `wasm32` playground runtime. `vael:console` is unaffected.
 *
 * Pretty console output (`format: "pretty"`):
 *
 * ```text
 * 2026-01-01T00:00:00.000Z INFO  session issued method=passkey userId=42
 * ```
 *
 * NDJSON output (`format: "ndjson"`, also the `vael:log/json` default):
 *
 * ```json
 * {"timestamp":"2026-01-01T00:00:00.000Z","level":"info","target":"auth.session","logger":"auth.session","message":"session issued","fields":{"method":"passkey","userId":42}}
 * ```
 *
 * @example
 * ```ts
 * import { createLogger, ConsoleProvider, setDefaultProvider } from "vael:log";
 *
 * setDefaultProvider(new ConsoleProvider({ level: "info", format: "auto" }));
 * const log = createLogger({ name: "auth.session" });
 * log.debug(() => ["token cache state", { keys: 3 }]); // thunk skipped when disabled
 * log.child({ tenant: "acme" }).info("session issued", { method: "passkey" });
 * log.info("this kid's shirt is ", { shirt: "blue" }, " and his ", { "shoe color": "green" });
 * log.info("User {userId} signed in from {ip}", { userId: 42, ip: "10.0.0.1" });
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

  /**
   * A structured log record handed to a provider's `emit`. `baggage` is
   * present only when baggage inclusion produced entries; `template` is
   * the scrubbed `{placeholder}` template when substitution occurred.
   *
   * @example
   * ```ts
   * import { createLogger, MemoryProvider } from "vael:log";
   *
   * const memory = new MemoryProvider();
   * createLogger({ name: "app", provider: memory }).info("User {userId} in", { userId: 7 });
   * const record = memory.records[0];
   * console.log(record.template);
   * ```
   */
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
    baggage?: Record<string, string>;
    template?: string;
  }

  /**
   * A parsed level/category filter. Created by `parseLogFilter` /
   * `createLogFilter`; the same instance may be shared by loggers and
   * providers. Directive aliases: bare levels set the default rank,
   * `prefix=level` matches the exact target and its `.`/`::`/`/` children
   * (longest prefix wins), and `off`/`silent` suppresses.
   *
   * @example
   * ```ts
   * import { parseLogFilter } from "vael:log";
   *
   * const filter = parseLogFilter("info,auth=debug,auth.jwt=trace,http=warn,noisy=off");
   * console.log(filter.test("auth.jwt", "trace"));
   * ```
   */
  export interface LogFilterInstance {
    /**
     * @example
     * ```ts
     * import { parseLogFilter } from "vael:log";
     *
     * const filter = parseLogFilter("info,auth=debug");
     * console.log(filter.test("auth", "debug"));
     * ```
     */
    test(target: string, level: string | number): boolean;
    /**
     * @example
     * ```ts
     * import { parseLogFilter } from "vael:log";
     *
     * const filter = parseLogFilter("info,auth=debug");
     * console.log(filter.enabled("http", "info"));
     * ```
     */
    enabled(target: string, level: string | number): boolean;
  }

  /**
   * A log filter specification: a directive string
   * (`"info,auth=debug,auth.jwt=trace,http=warn,noisy=off"`), a level map
   * (`{ default?: level, [category]: level }`), a predicate
   * `(target, level) => boolean`, or a parsed `LogFilterInstance`.
   *
   * @example
   * ```ts
   * import { createLogger, MemoryProvider, type LogFilter } from "vael:log";
   *
   * const filter: LogFilter = "debug,auth.jwt=off";
   * const log = createLogger({ name: "auth.jwt", provider: new MemoryProvider(), filter });
   * console.log(log.isLevelEnabled("info"));
   * ```
   */
  export type LogFilter =
    | string
    | { default?: string | number; [category: string]: string | number | undefined }
    | ((target: string, level: string) => boolean)
    | LogFilterInstance;

  /** Structural trace context accepted by `Logger.withContext` (mirrors `vael:trace`). */
  export interface TraceContextLike {
    traceId: string;
    spanId: string;
    traceFlags?: number;
    tracestate?: string | Record<string, string>;
    parentSpanId?: string;
  }

  /** Structural span accepted by `Logger.withContext` (mirrors `vael:trace` `Span`). */
  export interface SpanLike {
    /**
     * @example
     * ```ts
     * import { startSpan } from "vael:trace";
     *
     * using span = startSpan("work");
     * console.log(span.context().traceId);
     * ```
     */
    context(): TraceContextLike;
  }

  /** Async flush contract implemented by every built-in log/trace provider. */
  export interface IFlush {
    /**
     * @example
     * ```ts
     * import { MemoryProvider } from "vael:log";
     *
     * await new MemoryProvider().flush();
     * ```
     */
    flush(): Promise<void>;
  }

  /** Synchronous flush contract implemented by every built-in log/trace provider. */
  export interface IFlushSync {
    /**
     * @example
     * ```ts
     * import { MemoryProvider } from "vael:log";
     *
     * new MemoryProvider().flushSync();
     * ```
     */
    flushSync(): void;
  }

  /** Any plain object with `emit(record)` works as a custom provider. */
  export interface LogProviderLike {
    name?: string;
    level?: string | number;
    minLevel?: string | number;
    filter?: LogFilter | null;
    includeBaggage?: boolean | string[];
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
     * getDefaultProvider().flushSync?.();
     * ```
     */
    flushSync?(): void;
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
    minLevel?: string | number;
    filter?: LogFilter;
    redactor?: SecretRedactor;
    secrets?: string[];
    includeBaggage?: boolean | string[];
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
    minLevel: string | number;
    filter: LogFilterInstance | null;
    includeBaggage: boolean | string[] | null;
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
     * await provider.flush();
     * ```
     */
    flush(): Promise<void>;
    /**
     * @example
     * ```ts
     * import { ConsoleProvider } from "vael:log";
     *
     * new ConsoleProvider().flushSync();
     * ```
     */
    flushSync(): void;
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
    /**
     * @example
     * ```ts
     * import { ConsoleProvider } from "vael:log";
     *
     * {
     *   using provider = new ConsoleProvider();
     * }
     * ```
     */
    [Symbol.dispose](): void;
    /**
     * @example
     * ```ts
     * import { ConsoleProvider } from "vael:log";
     *
     * await using provider = new ConsoleProvider();
     * ```
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  export interface MemoryProviderOptions {
    level?: string | number;
    minLevel?: string | number;
    filter?: LogFilter;
    redactor?: SecretRedactor;
    secrets?: string[];
    includeBaggage?: boolean | string[];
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
    constructor(opts?: MemoryProviderOptions);
    readonly name: string;
    level: string | number;
    minLevel: string | number;
    filter: LogFilterInstance | null;
    includeBaggage: boolean | string[] | null;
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
     * await memory.flush();
     * ```
     */
    flush(): Promise<void>;
    /**
     * @example
     * ```ts
     * import { MemoryProvider } from "vael:log";
     *
     * new MemoryProvider().flushSync();
     * ```
     */
    flushSync(): void;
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
    /**
     * @example
     * ```ts
     * import { MemoryProvider } from "vael:log";
     *
     * {
     *   using provider = new MemoryProvider();
     * }
     * ```
     */
    [Symbol.dispose](): void;
    /**
     * @example
     * ```ts
     * import { MemoryProvider } from "vael:log";
     *
     * await using provider = new MemoryProvider();
     * ```
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  export interface NoopProviderOptions {
    level?: string | number;
    minLevel?: string | number;
    filter?: LogFilter;
    includeBaggage?: boolean | string[];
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
    constructor(opts?: NoopProviderOptions);
    readonly name: string;
    level: string | number;
    minLevel: string | number;
    filter: LogFilterInstance | null;
    includeBaggage: boolean | string[] | null;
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
     * await new NoopProvider().flush();
     * ```
     */
    flush(): Promise<void>;
    /**
     * @example
     * ```ts
     * import { NoopProvider } from "vael:log";
     *
     * new NoopProvider().flushSync();
     * ```
     */
    flushSync(): void;
    /**
     * @example
     * ```ts
     * import { NoopProvider } from "vael:log";
     *
     * new NoopProvider().shutdown();
     * ```
     */
    shutdown(): void;
    /**
     * @example
     * ```ts
     * import { NoopProvider } from "vael:log";
     *
     * {
     *   using provider = new NoopProvider();
     * }
     * ```
     */
    [Symbol.dispose](): void;
    /**
     * @example
     * ```ts
     * import { NoopProvider } from "vael:log";
     *
     * await using provider = new NoopProvider();
     * ```
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  export interface JsonProviderOptions {
    destination?: "stderr" | "stdout" | "split" | ((line: string) => void)
      | { write(text: string): void };
    level?: string | number;
    minLevel?: string | number;
    filter?: LogFilter;
    redactor?: SecretRedactor;
    secrets?: string[];
    includeBaggage?: boolean | string[];
    pretty?: boolean;
  }

  export class JsonProvider implements LogProviderLike {
    /**
     * @example
     * ```ts
     * import { JsonProvider, createJsonLogger } from "vael:log/json";
     *
     * const log = createJsonLogger({ destination: (line) => console.log(line) });
     * log.info("ready", { port: 8080 });
     * ```
     */
    constructor(opts?: JsonProviderOptions);
    readonly name: string;
    level: string | number;
    minLevel: string | number;
    filter: LogFilterInstance | null;
    includeBaggage: boolean | string[] | null;
    /**
     * @example
     * ```ts
     * import { JsonProvider } from "vael:log/json";
     *
     * const provider = new JsonProvider({ destination: (line) => console.log(line) });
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
     * import { JsonProvider } from "vael:log/json";
     *
     * await new JsonProvider().flush();
     * ```
     */
    flush(): Promise<void>;
    /**
     * @example
     * ```ts
     * import { JsonProvider } from "vael:log/json";
     *
     * new JsonProvider().flushSync();
     * ```
     */
    flushSync(): void;
    /**
     * @example
     * ```ts
     * import { JsonProvider } from "vael:log/json";
     *
     * new JsonProvider().shutdown();
     * ```
     */
    shutdown(): void;
    /**
     * @example
     * ```ts
     * import { JsonProvider } from "vael:log/json";
     *
     * {
     *   using provider = new JsonProvider();
     * }
     * ```
     */
    [Symbol.dispose](): void;
    /**
     * @example
     * ```ts
     * import { JsonProvider } from "vael:log/json";
     *
     * await using provider = new JsonProvider();
     * ```
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  export interface FileProviderOptions {
    path: string;
    /**
     * `"ndjson"` | `"json"`: compact single-line JSON, one parseable
     * object per record. `"pretty"`: human-readable text. Every
     * emitted line (including `\n`) is at most 64 KiB.
     */
    format?: "ndjson" | "json" | "pretty";
    level?: string | number;
    minLevel?: string | number;
    filter?: LogFilter;
    redactor?: SecretRedactor;
    secrets?: string[];
    includeBaggage?: boolean | string[];
    maxBytes?: number;
    maxFiles?: number;
    append?: boolean;
  }

  export class FileProvider implements LogProviderLike {
    /**
     * @example
     * ```ts
     * import { FileProvider } from "vael:log/file";
     *
     * const provider = new FileProvider({ path: "app.log", maxBytes: 1048576 });
     * provider.shutdown();
     * ```
     */
    constructor(opts: FileProviderOptions);
    readonly name: string;
    readonly path: string;
    level: string | number;
    minLevel: string | number;
    filter: LogFilterInstance | null;
    includeBaggage: boolean | string[] | null;
    /**
     * @example
     * ```ts
     * import { FileProvider } from "vael:log/file";
     *
     * const provider = new FileProvider({ path: "app.log" });
     * provider.emit({
     *   timestamp: new Date().toISOString(),
     *   level: "info",
     *   target: "app",
     *   logger: "app",
     *   message: "ready",
     *   fields: {},
     * });
     * provider.shutdown();
     * ```
     */
    emit(record: LogRecord): void;
    /**
     * @example
     * ```ts
     * import { FileProvider } from "vael:log/file";
     *
     * const provider = new FileProvider({ path: "app.log" });
     * await provider.flush();
     * provider.shutdown();
     * ```
     */
    flush(): Promise<void>;
    /**
     * @example
     * ```ts
     * import { FileProvider } from "vael:log/file";
     *
     * const provider = new FileProvider({ path: "app.log" });
     * provider.flushSync();
     * provider.shutdown();
     * ```
     */
    flushSync(): void;
    /**
     * @example
     * ```ts
     * import { FileProvider } from "vael:log/file";
     *
     * const provider = new FileProvider({ path: "app.log" });
     * await provider.shutdown();
     * ```
     */
    shutdown(): Promise<void>;
    /**
     * @example
     * ```ts
     * import { FileProvider } from "vael:log/file";
     *
     * const provider = new FileProvider({ path: "app.log" });
     * provider.close();
     * ```
     */
    close(): void;
    /**
     * @example
     * ```ts
     * import { FileProvider } from "vael:log/file";
     *
     * {
     *   using provider = new FileProvider({ path: "app.log" });
     * }
     * ```
     */
    [Symbol.dispose](): void;
    /**
     * @example
     * ```ts
     * import { FileProvider } from "vael:log/file";
     *
     * await using provider = new FileProvider({ path: "app.log" });
     * ```
     */
    [Symbol.asyncDispose](): Promise<void>;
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
    minLevel?: string | number;
    filter?: LogFilter;
    redactor?: SecretRedactor;
    secrets?: string[];
    includeBaggage?: boolean | string[];
  }

  export interface WithBaggageOptions {
    includeBaggage?: boolean | string[];
  }

  export class Logger {
    /**
     * @example
     * ```ts
     * import { Logger, MemoryProvider } from "vael:log";
     *
     * const log = new Logger({ name: "app", provider: new MemoryProvider() });
     * log.info("ready");
     * ```
     */
    constructor(opts?: LoggerOptions);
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
     * import { createLogger, MemoryProvider } from "vael:log";
     * import { startSpan } from "vael:trace";
     *
     * const memory = new MemoryProvider();
     * const log = createLogger({ name: "db", provider: memory });
     * using span = startSpan("query");
     * log.withContext(span).info("query done");
     * ```
     */
    withContext(ctx: TraceContextLike | SpanLike | null): Logger;
    /**
     * @example
     * ```ts
     * import { createLogger, MemoryProvider } from "vael:log";
     *
     * const log = createLogger({ name: "http", provider: new MemoryProvider() });
     * log.withBaggage({ tenant: "acme" }).info("handled");
     * ```
     */
    withBaggage(baggage: Record<string, string>, opts?: WithBaggageOptions): Logger;
    /**
     * @example
     * ```ts
     * import { createLogger } from "vael:log";
     *
     * const log = createLogger({ name: "parser", level: "trace" });
     * log.trace("token scanned", { offset: 12 });
     * ```
     */
    trace(message: string, fields?: LogBindings): void;
    trace(...args: Array<LogBindings | string | number | boolean | null | undefined>): void;
    trace(thunk: () => [string, LogBindings?] | string): void;
    /**
     * @example
     * ```ts
     * import { createLogger } from "vael:log";
     *
     * const log = createLogger({ name: "cache", level: "debug" });
     * log.debug(() => ["cache lookup", { hit: true }]);
     * ```
     */
    debug(message: string, fields?: LogBindings): void;
    debug(...args: Array<LogBindings | string | number | boolean | null | undefined>): void;
    debug(thunk: () => [string, LogBindings?] | string): void;
    /**
     * @example
     * ```ts
     * import { createLogger } from "vael:log";
     *
     * const log = createLogger({ name: "server" });
     * log.info("listening", { port: 8080 });
     * log.info("this kid's shirt is ", { shirt: "blue" }, " and his ", { "shoe color": "green" });
     * log.info("User {userId} signed in from {ip}", { userId: 42, ip: "10.0.0.1" });
     * ```
     */
    info(message: string, fields?: LogBindings): void;
    info(...args: Array<LogBindings | string | number | boolean | null | undefined>): void;
    info(thunk: () => [string, LogBindings?] | string): void;
    /**
     * @example
     * ```ts
     * import { createLogger } from "vael:log";
     *
     * const log = createLogger({ name: "pool" });
     * log.warn("connection retry", { attempt: 2 });
     * ```
     */
    warn(message: string, fields?: LogBindings): void;
    warn(...args: Array<LogBindings | string | number | boolean | null | undefined>): void;
    warn(thunk: () => [string, LogBindings?] | string): void;
    /**
     * @example
     * ```ts
     * import { createLogger } from "vael:log";
     *
     * const log = createLogger({ name: "db" });
     * log.error("query failed", { code: "ECONNRESET" });
     * ```
     */
    error(message: string, fields?: LogBindings): void;
    error(...args: Array<LogBindings | string | number | boolean | null | undefined>): void;
    error(thunk: () => [string, LogBindings?] | string): void;
  }

  /** Disposable logger returned by `createFileLogger` (`vael:log/file`). */
  export class FileLogger extends Logger {
    readonly provider: FileProvider;
    /**
     * @example
     * ```ts
     * import { createFileLogger } from "vael:log/file";
     *
     * {
     *   using log = createFileLogger({ name: "svc", path: "svc.log" });
     *   log.info("ready");
     * }
     * ```
     */
    /**
     * @example
     * ```ts
     * import { createFileLogger } from "vael:log/file";
     *
     * const log = createFileLogger({ name: "svc", path: "svc.log" });
     * await log.flush();
     * log.close();
     * ```
     */
    flush(): Promise<void>;
    /**
     * @example
     * ```ts
     * import { createFileLogger } from "vael:log/file";
     *
     * const log = createFileLogger({ name: "svc", path: "svc.log" });
     * log.flushSync();
     * log.close();
     * ```
     */
    flushSync(): void;
    /**
     * @example
     * ```ts
     * import { createFileLogger } from "vael:log/file";
     *
     * const log = createFileLogger({ name: "svc", path: "svc.log" });
     * log.info("ready");
     * log.close();
     * ```
     */
    close(): void;
    /**
     * Flush via the owned provider's `shutdown()` and close the file
     * handle; the handle is released even when flushing fails, and
     * that failure rejects the returned promise.
     *
     * @example
     * ```ts
     * import { createFileLogger } from "vael:log/file";
     *
     * const log = createFileLogger({ name: "svc", path: "svc.log" });
     * log.info("ready");
     * await log.shutdown();
     * ```
     */
    shutdown(): Promise<void>;
    /**
     * @example
     * ```ts
     * import { createFileLogger } from "vael:log/file";
     *
     * {
     *   using log = createFileLogger({ name: "svc", path: "svc.log" });
     *   log.info("ready");
     * }
     * ```
     */
    [Symbol.dispose](): void;
    /**
     * @example
     * ```ts
     * import { createFileLogger } from "vael:log/file";
     *
     * await using log = createFileLogger({ name: "svc", path: "svc.log" });
     * log.info("ready");
     * ```
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  export interface SetProviderOptions {
    /** Lock the default provider so subsequent `setDefaultProvider`/`resetDefaultProvider` calls throw `TelemetryError` (`VAEL_TELEMETRY_PROVIDER_LOCKED`). */
    lock?: boolean;
    veto?: (next: LogProviderLike, current: LogProviderLike) => boolean;
  }

  export interface SetLoggerOptions {
    /** Lock the global logger so subsequent `setGlobalLogger`/`resetGlobalLogger` calls throw `TelemetryError` (`VAEL_TELEMETRY_PROVIDER_LOCKED`). */
    lock?: boolean;
    veto?: (next: Logger, current: Logger) => boolean;
  }

  /**
   * Create a logger; inherits the active span's trace correlation.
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
   * Create a logger writing compact (or pretty) JSON through a `JsonProvider`.
   *
   * @example
   * ```ts
   * import { createJsonLogger } from "vael:log/json";
   *
   * const log = createJsonLogger({ name: "svc", destination: (line) => console.log(line) });
   * log.info("ready");
   * ```
   */
  export function createJsonLogger(opts?: LoggerOptions & JsonProviderOptions): Logger;

  /**
   * Create a logger writing to a bounded native log file.
   *
   * @example
   * ```ts
   * import { createFileLogger } from "vael:log/file";
   *
   * {
   *   using log = createFileLogger({ name: "svc", path: "svc.log" });
   *   log.info("ready");
   * }
   * ```
   */
  export function createFileLogger(opts: LoggerOptions & FileProviderOptions): FileLogger;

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
   * Install the realm-wide global logger (honors `{ lock, veto }` and the
   * host telemetry lock). The default global logger is named `"vael"` and
   * follows the default provider.
   *
   * @example
   * ```ts
   * import { createLogger, setGlobalLogger } from "vael:log";
   *
   * setGlobalLogger(createLogger({ name: "svc" }), { lock: true });
   * ```
   */
  export function setGlobalLogger(logger: Logger, opts?: SetLoggerOptions): Logger;

  /**
   * Return the realm-wide global logger (created lazily, named `"vael"`).
   *
   * @example
   * ```ts
   * import { getGlobalLogger } from "vael:log";
   *
   * getGlobalLogger().info("hello from the global logger");
   * ```
   */
  export function getGlobalLogger(): Logger;

  /**
   * Reset the global logger to a fresh default (`"vael"`). Throws
   * `TelemetryError` (`VAEL_TELEMETRY_PROVIDER_LOCKED`) when locked.
   *
   * @example
   * ```ts
   * import { resetGlobalLogger } from "vael:log";
   *
   * console.log(resetGlobalLogger().name);
   * ```
   */
  export function resetGlobalLogger(): Logger;

  /**
   * Parse a log filter specification into a branded `LogFilterInstance`.
   * Directive strings: `"info,auth=debug,auth.jwt=trace,http=warn,noisy=off"`
   * (longest matching prefix wins; `off`/`silent` suppresses). Maps and
   * predicates are accepted too; an existing instance returns itself.
   *
   * @example
   * ```ts
   * import { parseLogFilter } from "vael:log";
   *
   * const filter = parseLogFilter("info,auth=debug,auth.jwt=trace,noisy=off");
   * console.log(filter.test("auth.jwt", "trace"));
   * ```
   */
  export function parseLogFilter(spec?: LogFilter | null): LogFilterInstance;

  /**
   * Alias of `parseLogFilter`.
   *
   * @example
   * ```ts
   * import { createLogFilter } from "vael:log";
   *
   * const filter = createLogFilter({ default: "info", auth: "debug" });
   * console.log(filter.test("auth", "debug"));
   * ```
   */
  export function createLogFilter(spec?: LogFilter | null): LogFilterInstance;

  /**
   * Install the realm-wide global log filter applied after logger- and
   * provider-level checks. Throws `TelemetryError`
   * (`VAEL_TELEMETRY_PROVIDER_LOCKED`) when telemetry is host/provider locked.
   * Passing `null`/`undefined` clears the filter.
   *
   * @example
   * ```ts
   * import { setLogFilter } from "vael:log";
   *
   * setLogFilter("info,auth.jwt=trace,noisy=off");
   * ```
   */
  export function setLogFilter(spec?: LogFilter | null): LogFilterInstance | null;

  /**
   * Return the realm-wide global log filter, or `null` when none is set.
   * A `VAEL_LOG` value containing category directives installs one at boot;
   * plain `VAEL_LOG=debug` only lowers the default console provider level.
   *
   * @example
   * ```ts
   * import { getLogFilter } from "vael:log";
   *
   * console.log(getLogFilter() !== null);
   * ```
   */
  export function getLogFilter(): LogFilterInstance | null;

  /**
   * Clear the realm-wide global log filter. Throws `TelemetryError`
   * (`VAEL_TELEMETRY_PROVIDER_LOCKED`) when telemetry is host/provider locked.
   *
   * @example
   * ```ts
   * import { resetLogFilter } from "vael:log";
   *
   * resetLogFilter();
   * ```
   */
  export function resetLogFilter(): null;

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
