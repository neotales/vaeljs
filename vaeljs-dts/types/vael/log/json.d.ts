/**
 * JSON Lines (`vael:log/json`) log provider: compact single-line NDJSON
 * by default, optional pretty-printed records, destination/minLevel/filter/
 * redaction/baggage parity with `vael:log`. Available on V8, Lite, and
 * `wasm32` (gated by the `vael-log` feature).
 *
 * Compact NDJSON line:
 *
 * ```json
 * {"timestamp":"2026-01-01T00:00:00.000Z","level":"info","target":"svc","logger":"svc","message":"ready","fields":{"port":8080}}
 * ```
 *
 * Pretty (`pretty: true`, or `formatJson(record, { pretty: true })`):
 *
 * ```json
 * {
 *   "timestamp": "2026-01-01T00:00:00.000Z",
 *   "level": "info",
 *   "target": "svc",
 *   "logger": "svc",
 *   "message": "ready",
 *   "fields": {
 *     "port": 8080
 *   }
 * }
 * ```
 *
 * @example
 * ```ts
 * import { createJsonLogger, formatJson, formatNdjson } from "vael:log/json";
 *
 * const log = createJsonLogger({ name: "svc", destination: (line) => console.log(line) });
 * log.info("this kid's shirt is ", { shirt: "blue" }, " and his ", { "shoe color": "green" });
 * log.info("User {userId} signed in", { userId: 42 });
 * console.log(formatJson({ timestamp: new Date().toISOString(), level: "info", target: "svc", logger: "svc", message: "ready", fields: {} }));
 * console.log(formatNdjson({ timestamp: new Date().toISOString(), level: "info", target: "svc", logger: "svc", message: "ready", fields: {} }));
 * ```
 *
 * @since 0.0.0-alpha.19
 */
declare module "vael:log/json" {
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

  /** Options accepted by `JsonProvider` and `createJsonLogger`. */
  export interface JsonProviderOptions {
    destination?: "stderr" | "stdout" | "split" | ((line: string) => void)
      | { write(text: string): void };
    level?: string | number;
    minLevel?: string | number;
    filter?: LogFilter;
    redactor?: { redact(text: string): string };
    secrets?: string[];
    includeBaggage?: boolean | string[];
    pretty?: boolean;
    name?: string;
    target?: string;
    bindings?: Record<string, unknown> | Record<string, () => unknown>;
  }

  export class JsonProvider {
    /**
     * @example
     * ```ts
     * import { JsonProvider } from "vael:log/json";
     *
     * const provider = new JsonProvider({ pretty: true, destination: (line) => console.log(line) });
     * provider.flushSync();
     * ```
     */
    constructor(opts?: JsonProviderOptions);
    readonly name: string;
    level: string | number;
    minLevel: string | number;
    /**
     * @example
     * ```ts
     * import { JsonProvider } from "vael:log/json";
     *
     * const provider = new JsonProvider({ destination: (line) => console.log(line) });
     * provider.emit({
     *   timestamp: new Date().toISOString(),
     *   level: "info",
     *   target: "svc",
     *   logger: "svc",
     *   message: "ready",
     *   fields: { port: 8080 },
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

  /**
   * Create a logger writing through a `JsonProvider`. Extra logger options
   * (`name`/`target`, `bindings`, `level`/`minLevel`, `filter`,
   * `includeBaggage`) are honored alongside provider options.
   *
   * @example
   * ```ts
   * import { createJsonLogger } from "vael:log/json";
   *
   * const log = createJsonLogger({ name: "svc", minLevel: "info", filter: "info,auth=debug" });
   * log.debug("hidden unless auth");
   * ```
   */
  export function createJsonLogger(opts?: JsonProviderOptions): import("vael:log").Logger;

  /**
   * Format a record as JSON. Compact single-line by default; `pretty: true`
   * indents with two spaces. No trailing newline (see `formatNdjson`).
   *
   * @example
   * ```ts
   * import { formatJson } from "vael:log/json";
   *
   * const line = formatJson(
   *   { timestamp: new Date().toISOString(), level: "info", target: "svc", logger: "svc", message: "ready", fields: {} },
   *   { pretty: true },
   * );
   * console.log(line);
   * ```
   */
  export function formatJson(record: LogRecord, opts?: { pretty?: boolean }): string;

  /**
   * Format a record as one NDJSON line (compact JSON plus `\n`).
   *
   * @example
   * ```ts
   * import { formatNdjson } from "vael:log/json";
   *
   * const line = formatNdjson({
   *   timestamp: new Date().toISOString(),
   *   level: "warn",
   *   target: "svc",
   *   logger: "svc",
   *   message: "careful",
   *   fields: { attempts: 2 },
   * });
   * console.log(line);
   * ```
   */
  export function formatNdjson(record: LogRecord): string;
}
