/**
 * Node-compatible `Console` class and formatted console logging utilities
 * (`node:console`).
 *
 * Available in both `vjs` and `vjs-lite` runtimes. Enabled by default unless
 * `--no-node-compat` is passed. Never mutates `globalThis.console` — import
 * explicitly from `"node:console"`.
 *
 * @example
 * ```ts
 * import { Console, log, time, timeEnd } from "node:console";
 *
 * time("work");
 * log("hello from node:console");
 * timeEnd("work");
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:console" {
  /**
   * Minimal writable stream interface accepted by `new Console(stdout, stderr)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ConsoleWritableStream {
    /**
     * Write formatted text or bytes to the destination stream.
     *
     * @param chunk Formatted string or byte chunk.
     * @returns `boolean` or `void`.
     * @since 0.0.0-alpha.2
     */
    write(chunk: string | Uint8Array): boolean | void;
  }

  /**
   * Formatting options accepted by `dir()` and `new Console({ inspectOptions })`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ConsoleInspectOptions {
    /** Include non-enumerable properties when inspecting objects. @since 0.0.0-alpha.2 */
    showHidden?: boolean;
    /** Maximum recursion depth (`null` for unlimited). @since 0.0.0-alpha.2 */
    depth?: number | null;
    /** Enable ANSI color output. @since 0.0.0-alpha.2 */
    colors?: boolean;
    /** Invoke custom inspect symbols when available. @since 0.0.0-alpha.2 */
    customInspect?: boolean;
    /** Inspect `Proxy` targets and handlers. @since 0.0.0-alpha.2 */
    showProxy?: boolean;
    /** Maximum array elements formatted. @since 0.0.0-alpha.2 */
    maxArrayLength?: number | null;
    /** Maximum string characters formatted. @since 0.0.0-alpha.2 */
    maxStringLength?: number | null;
    /** Preferred line wrap column width. @since 0.0.0-alpha.2 */
    breakLength?: number;
    /** Compact object formatting threshold. @since 0.0.0-alpha.2 */
    compact?: boolean | number;
    /** Sort object keys alphabetically or with a comparator. @since 0.0.0-alpha.2 */
    sorted?: boolean | ((a: string, b: string) => number);
    /** Inspect getter properties. @since 0.0.0-alpha.2 */
    getters?: boolean | "get" | "set";
  }

  /**
   * Configuration object accepted by `new Console(options)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ConsoleConstructorOptions {
    /** Destination stream for `log`, `info`, `debug`, `dir`, `table`, and `count`. @since 0.0.0-alpha.2 */
    stdout: ConsoleWritableStream;
    /** Destination stream for `warn`, `error`, `trace`, and `assert` failures (defaults to `stdout`). @since 0.0.0-alpha.2 */
    stderr?: ConsoleWritableStream;
    /** Suppress stream write errors when writing to `stdout` or `stderr` (default `true`). @since 0.0.0-alpha.2 */
    ignoreErrors?: boolean;
    /** ANSI color mode (`true`, `false`, or `"auto"`). @since 0.0.0-alpha.2 */
    colorMode?: boolean | "auto";
    /** Default inspection options applied to object arguments. @since 0.0.0-alpha.2 */
    inspectOptions?: ConsoleInspectOptions;
    /** Number of spaces per `group()` indentation level (default `2`). @since 0.0.0-alpha.2 */
    groupIndentation?: number;
  }

  /**
   * Configurable `Console` logger writing formatted output to `stdout` and `stderr` streams.
   *
   * @since 0.0.0-alpha.2
   */
  export class Console {
    /**
     * Construct a `Console` writing to `stdout` and optional `stderr`.
     *
     * @param stdout Stream for standard output methods.
     * @param stderr Optional stream for warning and error output (defaults to `stdout`).
     * @param ignoreErrors Ignore underlying write failures when `true`.
     * @since 0.0.0-alpha.2
     */
    constructor(
      stdout: ConsoleWritableStream,
      stderr?: ConsoleWritableStream,
      ignoreErrors?: boolean,
    );
    /**
     * Construct a `Console` from an options object.
     *
     * @param options Stream and formatting configuration.
     * @since 0.0.0-alpha.2
     */
    constructor(options: ConsoleConstructorOptions);

    /** Log an assertion failure to `stderr` when `value` is falsy. @since 0.0.0-alpha.2 */
    assert(value: unknown, message?: string, ...optionalParams: unknown[]): void;
    /** Clear console output when supported by the target stream. @since 0.0.0-alpha.2 */
    clear(): void;
    /** Increment and log an invocation counter for `label`. @since 0.0.0-alpha.2 */
    count(label?: string): void;
    /** Reset the invocation counter for `label`. @since 0.0.0-alpha.2 */
    countReset(label?: string): void;
    /** Format and write debug arguments to `stdout`. @since 0.0.0-alpha.2 */
    debug(message?: unknown, ...optionalParams: unknown[]): void;
    /** Inspect `item` with optional formatting options and write to `stdout`. @since 0.0.0-alpha.2 */
    dir(item?: unknown, options?: ConsoleInspectOptions): void;
    /** Format and write error arguments to `stderr`. @since 0.0.0-alpha.2 */
    error(message?: unknown, ...optionalParams: unknown[]): void;
    /** Increase indentation level and optionally log a group header. @since 0.0.0-alpha.2 */
    group(...label: unknown[]): void;
    /** Alias for `group()`. @since 0.0.0-alpha.2 */
    groupCollapsed(...label: unknown[]): void;
    /** Decrease the active group indentation level. @since 0.0.0-alpha.2 */
    groupEnd(): void;
    /** Format and write informational arguments to `stdout`. @since 0.0.0-alpha.2 */
    info(message?: unknown, ...optionalParams: unknown[]): void;
    /** Format and write arguments to `stdout`. @since 0.0.0-alpha.2 */
    log(message?: unknown, ...optionalParams: unknown[]): void;
    /** Format `tabularData` as an ASCII table and write to `stdout`. @since 0.0.0-alpha.2 */
    table(tabularData: unknown, properties?: readonly string[]): void;
    /** Start a named high-resolution timer. @since 0.0.0-alpha.2 */
    time(label?: string): void;
    /** Stop a named timer and log elapsed duration to `stdout`. @since 0.0.0-alpha.2 */
    timeEnd(label?: string): void;
    /** Log elapsed duration for an active timer without stopping it. @since 0.0.0-alpha.2 */
    timeLog(label?: string, ...data: unknown[]): void;
    /** Write a formatted stack trace to `stderr`. @since 0.0.0-alpha.2 */
    trace(message?: unknown, ...optionalParams: unknown[]): void;
    /** Format and write warning arguments to `stderr`. @since 0.0.0-alpha.2 */
    warn(message?: unknown, ...optionalParams: unknown[]): void;
  }

  /** Write an assertion failure message to stderr when `value` is falsy. @since 0.0.0-alpha.2 */
  export function assert(value: unknown, message?: string, ...optionalParams: unknown[]): void;
  /** Clear console output when connected to a TTY. @since 0.0.0-alpha.2 */
  export function clear(): void;
  /** Increment and log the invocation count for `label` (default `"default"`). @since 0.0.0-alpha.2 */
  export function count(label?: string): void;
  /** Reset the invocation counter for `label` (default `"default"`). @since 0.0.0-alpha.2 */
  export function countReset(label?: string): void;
  /** Format and write debug output to stdout. @since 0.0.0-alpha.2 */
  export function debug(message?: unknown, ...optionalParams: unknown[]): void;
  /** Inspect `item` using `options` and write to stdout. @since 0.0.0-alpha.2 */
  export function dir(item?: unknown, options?: ConsoleInspectOptions): void;
  /** Format and write error output to stderr. @since 0.0.0-alpha.2 */
  export function error(message?: unknown, ...optionalParams: unknown[]): void;
  /** Increase indentation for subsequent log output and optionally print `label`. @since 0.0.0-alpha.2 */
  export function group(...label: unknown[]): void;
  /** Alias for `group()`. @since 0.0.0-alpha.2 */
  export function groupCollapsed(...label: unknown[]): void;
  /** Decrease the current group indentation level. @since 0.0.0-alpha.2 */
  export function groupEnd(): void;
  /** Format and write informational output to stdout. @since 0.0.0-alpha.2 */
  export function info(message?: unknown, ...optionalParams: unknown[]): void;
  /** Format and write standard output to stdout. @since 0.0.0-alpha.2 */
  export function log(message?: unknown, ...optionalParams: unknown[]): void;
  /** Format `tabularData` as a table and write to stdout. @since 0.0.0-alpha.2 */
  export function table(tabularData: unknown, properties?: readonly string[]): void;
  /** Start a timer keyed by `label` (default `"default"`). @since 0.0.0-alpha.2 */
  export function time(label?: string): void;
  /** Stop timer `label` and log elapsed time to stdout. @since 0.0.0-alpha.2 */
  export function timeEnd(label?: string): void;
  /** Log current elapsed time for active timer `label` along with `data`. @since 0.0.0-alpha.2 */
  export function timeLog(label?: string, ...data: unknown[]): void;
  /** Write `"Trace: ..."` and the current stack trace to stderr. @since 0.0.0-alpha.2 */
  export function trace(message?: unknown, ...optionalParams: unknown[]): void;
  /** Format and write warning output to stderr. @since 0.0.0-alpha.2 */
  export function warn(message?: unknown, ...optionalParams: unknown[]): void;

  /**
   * Default export mirroring `node:console` named exports.
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    /** `Console` constructor. @since 0.0.0-alpha.2 */
    Console: typeof Console;
    /** Assert truthiness. @since 0.0.0-alpha.2 */
    assert: typeof assert;
    /** Clear output. @since 0.0.0-alpha.2 */
    clear: typeof clear;
    /** Increment named counter. @since 0.0.0-alpha.2 */
    count: typeof count;
    /** Reset named counter. @since 0.0.0-alpha.2 */
    countReset: typeof countReset;
    /** Write debug output. @since 0.0.0-alpha.2 */
    debug: typeof debug;
    /** Inspect a value. @since 0.0.0-alpha.2 */
    dir: typeof dir;
    /** Write error output. @since 0.0.0-alpha.2 */
    error: typeof error;
    /** Start an indented group. @since 0.0.0-alpha.2 */
    group: typeof group;
    /** Start a collapsed group. @since 0.0.0-alpha.2 */
    groupCollapsed: typeof groupCollapsed;
    /** End the current group. @since 0.0.0-alpha.2 */
    groupEnd: typeof groupEnd;
    /** Write informational output. @since 0.0.0-alpha.2 */
    info: typeof info;
    /** Write standard output. @since 0.0.0-alpha.2 */
    log: typeof log;
    /** Print tabular data. @since 0.0.0-alpha.2 */
    table: typeof table;
    /** Start a timer. @since 0.0.0-alpha.2 */
    time: typeof time;
    /** Stop a timer and print elapsed time. @since 0.0.0-alpha.2 */
    timeEnd: typeof timeEnd;
    /** Print elapsed time for an active timer. @since 0.0.0-alpha.2 */
    timeLog: typeof timeLog;
    /** Print a stack trace. @since 0.0.0-alpha.2 */
    trace: typeof trace;
    /** Write warning output. @since 0.0.0-alpha.2 */
    warn: typeof warn;
  };
  /**
   * Default export object providing the `node:console` API.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
