/**
 * Bounded native file sink (`vael:log/file`) for structured logs.
 * Available on V8 and Lite native builds (gated by `vael-log` and
 * `not(wasm32)`); Lite virtual-fs mode fails closed with
 * `TelemetryError` code `VAEL_LOG_FILE_UNSUPPORTED`.
 *
 * Files are opened without following symlinks (`O_NOFOLLOW` on Unix,
 * reparse-point rejection on Windows), created owner-only (`0o600`),
 * writes are capped at 64 KiB per record, at most 64 files may be open
 * per runtime, and optional size-based rotation keeps bounded
 * generations (`path.1` .. `path.N`, renamed symlink-safely).
 *
 * Output formats: `"ndjson"` (default) and `"json"` both emit one
 * compact single-line JSON object per record (NDJSON framing, like
 * `ConsoleProvider`/`JsonProvider`); every line including the
 * trailing `\n` is valid `JSON.parse`-able JSON of at most 64 KiB:
 *
 * ```json
 * {"timestamp":"2026-01-01T00:00:00.000Z","level":"info","target":"svc","logger":"svc","message":"ready","fields":{"port":8080}}
 * ```
 *
 * `"pretty"` instead emits one human-readable text line per record,
 * likewise bounded to at most 64 KiB including the trailing `\n`.
 *
 * @example
 * ```ts
 * import { createFileLogger, FileProvider } from "vael:log/file";
 *
 * {
 *   using log = createFileLogger({
 *     name: "svc",
 *     path: "svc.log",
 *     maxBytes: 1048576,
 *     maxFiles: 3,
 *     filter: "info,auth=debug,noisy=off",
 *   });
 *   log.info("this kid's shirt is ", { shirt: "blue" }, " and his ", { "shoe color": "green" });
 * }
 * {
 *   using provider = new FileProvider({ path: "audit.log", format: "ndjson" });
 * }
 * ```
 *
 * @since 0.0.0-alpha.19
 */
declare module "vael:log/file" {
  /** A structured log record (structurally the `vael:log` `LogRecord`). */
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
   * A level/category filter specification (see `vael:log` `LogFilter`):
   * directive string, level map, predicate, or parsed filter instance.
   */
  export type LogFilter =
    | string
    | { default?: string | number; [category: string]: string | number | undefined }
    | ((target: string, level: string) => boolean)
    | { test(target: string, level: string | number): boolean; enabled(target: string, level: string | number): boolean };

  /** Options accepted by `FileProvider` and `createFileLogger`. */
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
    redactor?: { redact(text: string): string };
    secrets?: string[];
    includeBaggage?: boolean | string[];
    maxBytes?: number;
    maxFiles?: number;
    append?: boolean;
    name?: string;
    target?: string;
    bindings?: Record<string, unknown> | Record<string, () => unknown>;
  }

  export class FileProvider {
    /**
     * @example
     * ```ts
     * import { FileProvider } from "vael:log/file";
     *
     * const provider = new FileProvider({ path: "app.log", format: "ndjson" });
     * provider.flushSync();
     * provider.shutdown();
     * ```
     */
    constructor(opts: FileProviderOptions);
    readonly name: string;
    readonly path: string;
    level: string | number;
    minLevel: string | number;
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

  /**
   * Disposable logger owning a `FileProvider`; returned by
   * `createFileLogger`. Disposing it flushes and closes the file
   * handle so `using log = createFileLogger(...)` never leaks it.
   *
   * @example
   * ```ts
   * import { createFileLogger } from "vael:log/file";
   *
   * {
   *   using log = createFileLogger({ name: "svc", path: "svc.log" });
   *   log.info("ready");
   *   await log.flush();
   * }
   * ```
   */
  export class FileLogger extends import("vael:log").Logger {
    readonly provider: FileProvider;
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

  /**
   * Create a logger writing to a bounded native log file. Extra logger
   * options (`name`/`target`, `bindings`, `level`/`minLevel`, `filter`,
   * `includeBaggage`) are honored alongside provider options.
   *
   * @example
   * ```ts
   * import { createFileLogger } from "vael:log/file";
   *
   * {
   *   using log = createFileLogger({ name: "svc", path: "svc.log", format: "pretty" });
   *   log.info("User {userId} signed in", { userId: 42 });
   * }
   * ```
   */
  export function createFileLogger(opts: FileProviderOptions): FileLogger;
}
