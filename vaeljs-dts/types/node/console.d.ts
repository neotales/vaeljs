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
     * @example
     * ```ts
     * import { Console, type ConsoleWritableStream } from "node:console";
     *
     * const lines: string[] = [];
     * const stream: ConsoleWritableStream = {
     *   write(chunk) {
     *     lines.push(String(chunk));
     *     return true;
     *   },
     * };
     * new Console(stream).log("hello");
     * ```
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
    /** Default inspection options applied to object arguments, or a per-stream map. @since 0.0.0-alpha.2 */
    inspectOptions?: ConsoleInspectOptions | Map<ConsoleWritableStream, ConsoleInspectOptions>;
    /** Number of spaces per `group()` indentation level (default `2`). @since 0.0.0-alpha.2 */
    groupIndentation?: number;
  }

  /**
   * Task object returned by {@link createTask}.
   *
   * @since Unreleased
   */
  export interface ConsoleTask {
    /**
     * Run `callback` with `args`, returning its result.
     *
     * @example
     * ```ts
     * import { createTask } from "node:console";
     *
     * const task = createTask("work");
     * console.log(task.run(() => 42)); // 42
     * ```
     * @since Unreleased
     */
    run<TArgs extends any[], TResult>(callback: (...args: TArgs) => TResult, ...args: TArgs): TResult;
  }

  /**
   * Contextual console returned by {@link context}.
   *
   * @since Unreleased
   */
  export type ConsoleContext = Console & {
    /** Alias of `dirxml` exposed on contextual consoles. @since Unreleased */
    dirXml: Console["dirxml"];
    /** Start a CPU profile (no-op without an inspector). @since Unreleased */
    profile: (label?: string) => void;
    /** Stop a CPU profile (no-op without an inspector). @since Unreleased */
    profileEnd: (label?: string) => void;
    /** Stamp a timing mark (no-op without an inspector). @since Unreleased */
    timeStamp: (label?: string) => void;
  };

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
     * @example
     * ```ts
     * import { Console } from "node:console";
     * import process from "node:process";
     *
     * const logger = new Console(process.stdout, process.stderr);
     * logger.log("ready");
     * ```
     * @example
     * ```ts
     * import { Console } from "node:console";
     * import process from "node:process";
     *
     * const logger = new Console({
     *   stdout: process.stdout,
     *   stderr: process.stderr,
     *   colorMode: false,
     * });
     * logger.info("configured");
     * ```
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

    /**
     * Log an assertion failure to `stderr` when `value` is falsy.
     *
     * @example
     * ```ts
     * import { Console } from "node:console";
     * import process from "node:process";
     *
     * const logger = new Console(process.stdout, process.stderr);
     * logger.assert(1 + 1 === 2, "Math failed");
     * ```
     * @since 0.0.0-alpha.2
     */
    assert(value: unknown, message?: unknown, ...optionalParams: unknown[]): void;
    /**
     * Clear console output when supported by the target stream.
     *
     * @example
     * ```ts
     * import { Console } from "node:console";
     * import process from "node:process";
     *
     * const logger = new Console(process.stdout);
     * logger.clear();
     * ```
     * @since 0.0.0-alpha.2
     */
    clear(): void;
    /**
     * Increment and log an invocation counter for `label`.
     *
     * @example
     * ```ts
     * import { Console } from "node:console";
     * import process from "node:process";
     *
     * const logger = new Console(process.stdout);
     * logger.count("request");
     * ```
     * @since 0.0.0-alpha.2
     */
    count(label?: string): void;
    /**
     * Reset the invocation counter for `label`.
     *
     * @example
     * ```ts
     * import { Console } from "node:console";
     * import process from "node:process";
     *
     * const logger = new Console(process.stdout);
     * logger.count("request");
     * logger.countReset("request");
     * ```
     * @since 0.0.0-alpha.2
     */
    countReset(label?: string): void;
    /**
     * Format and write debug arguments to `stdout`.
     *
     * @example
     * ```ts
     * import { Console } from "node:console";
     * import process from "node:process";
     *
     * const logger = new Console(process.stdout);
     * logger.debug("state", { step: 1 });
     * ```
     * @since 0.0.0-alpha.2
     */
    debug(message?: unknown, ...optionalParams: unknown[]): void;
    /**
     * Inspect `item` with optional formatting options and write to `stdout`.
     *
     * @example
     * ```ts
     * import { Console } from "node:console";
     * import process from "node:process";
     *
     * const logger = new Console(process.stdout);
     * logger.dir({ a: { b: 1 } }, { depth: 2 });
     * ```
     * @since 0.0.0-alpha.2
     */
    dir(item?: unknown, options?: ConsoleInspectOptions): void;
    /**
     * Alias of `log()`, writing formatted arguments to `stdout`.
     *
     * @example
     * ```ts
     * import { Console } from "node:console";
     * import process from "node:process";
     *
     * const logger = new Console(process.stdout);
     * logger.dirxml("value", { a: 1 });
     * ```
     * @since Unreleased
     */
    dirxml(message?: unknown, ...optionalParams: unknown[]): void;
    /**
     * Format and write error arguments to `stderr`.
     *
     * @example
     * ```ts
     * import { Console } from "node:console";
     * import process from "node:process";
     *
     * const logger = new Console(process.stdout, process.stderr);
     * logger.error("failed to connect");
     * ```
     * @since 0.0.0-alpha.2
     */
    error(message?: unknown, ...optionalParams: unknown[]): void;
    /**
     * Increase indentation level and optionally log a group header.
     *
     * @example
     * ```ts
     * import { Console } from "node:console";
     * import process from "node:process";
     *
     * const logger = new Console(process.stdout);
     * logger.group("build");
     * logger.log("compiling");
     * logger.groupEnd();
     * ```
     * @since 0.0.0-alpha.2
     */
    group(...label: unknown[]): void;
    /**
     * Alias for `group()`.
     *
     * @example
     * ```ts
     * import { Console } from "node:console";
     * import process from "node:process";
     *
     * const logger = new Console(process.stdout);
     * logger.groupCollapsed("details");
     * logger.log("item");
     * logger.groupEnd();
     * ```
     * @since 0.0.0-alpha.2
     */
    groupCollapsed(...label: unknown[]): void;
    /**
     * Decrease the active group indentation level.
     *
     * @example
     * ```ts
     * import { Console } from "node:console";
     * import process from "node:process";
     *
     * const logger = new Console(process.stdout);
     * logger.group("phase");
     * logger.groupEnd();
     * ```
     * @since 0.0.0-alpha.2
     */
    groupEnd(): void;
    /**
     * Format and write informational arguments to `stdout`.
     *
     * @example
     * ```ts
     * import { Console } from "node:console";
     * import process from "node:process";
     *
     * const logger = new Console(process.stdout);
     * logger.info("server listening on port %d", 8080);
     * ```
     * @since 0.0.0-alpha.2
     */
    info(message?: unknown, ...optionalParams: unknown[]): void;
    /**
     * Format and write arguments to `stdout`.
     *
     * @example
     * ```ts
     * import { Console } from "node:console";
     * import process from "node:process";
     *
     * const logger = new Console(process.stdout);
     * logger.log("hello %s", "vaeljs");
     * ```
     * @since 0.0.0-alpha.2
     */
    log(message?: unknown, ...optionalParams: unknown[]): void;
    /**
     * Format `tabularData` as an ASCII table and write to `stdout`.
     *
     * @example
     * ```ts
     * import { Console } from "node:console";
     * import process from "node:process";
     *
     * const logger = new Console(process.stdout);
     * logger.table([{ name: "a", count: 1 }, { name: "b", count: 2 }]);
     * ```
     * @since 0.0.0-alpha.2
     */
    table(tabularData: unknown, properties?: readonly string[]): void;
    /**
     * Start a named high-resolution timer.
     *
     * @example
     * ```ts
     * import { Console } from "node:console";
     * import process from "node:process";
     *
     * const logger = new Console(process.stdout);
     * logger.time("task");
     * logger.timeEnd("task");
     * ```
     * @since 0.0.0-alpha.2
     */
    time(label?: string): void;
    /**
     * Stop a named timer and log elapsed duration to `stdout`.
     *
     * @example
     * ```ts
     * import { Console } from "node:console";
     * import process from "node:process";
     *
     * const logger = new Console(process.stdout);
     * logger.time("db");
     * logger.timeEnd("db");
     * ```
     * @since 0.0.0-alpha.2
     */
    timeEnd(label?: string): void;
    /**
     * Log elapsed duration for an active timer without stopping it.
     *
     * @example
     * ```ts
     * import { Console } from "node:console";
     * import process from "node:process";
     *
     * const logger = new Console(process.stdout);
     * logger.time("job");
     * logger.timeLog("job", "step 1");
     * logger.timeEnd("job");
     * ```
     * @since 0.0.0-alpha.2
     */
    timeLog(label?: string, ...data: unknown[]): void;
    /**
     * Write a formatted stack trace to `stderr`.
     *
     * @example
     * ```ts
     * import { Console } from "node:console";
     * import process from "node:process";
     *
     * const logger = new Console(process.stdout, process.stderr);
     * logger.trace("checkpoint");
     * ```
     * @since 0.0.0-alpha.2
     */
    trace(message?: unknown, ...optionalParams: unknown[]): void;
    /**
     * Format and write warning arguments to `stderr`.
     *
     * @example
     * ```ts
     * import { Console } from "node:console";
     * import process from "node:process";
     *
     * const logger = new Console(process.stdout, process.stderr);
     * logger.warn("deprecated option");
     * ```
     * @since 0.0.0-alpha.2
     */
    warn(message?: unknown, ...optionalParams: unknown[]): void;
  }

  /**
   * Write an assertion failure message to stderr when `value` is falsy.
   *
   * @example
   * ```ts
   * import { assert } from "node:console";
   *
   * assert(2 > 1, "Expected 2 > 1");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function assert(value: unknown, message?: unknown, ...optionalParams: unknown[]): void;
  /**
   * Clear console output when connected to a TTY.
   *
   * @example
   * ```ts
   * import { clear } from "node:console";
   *
   * clear();
   * ```
   * @since 0.0.0-alpha.2
   */
  export function clear(): void;
  /**
   * Increment and log the invocation count for `label` (default `"default"`).
   *
   * @example
   * ```ts
   * import { count } from "node:console";
   *
   * count("hit");
   * count("hit");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function count(label?: string): void;
  /**
   * Reset the invocation counter for `label` (default `"default"`).
   *
   * @example
   * ```ts
   * import { count, countReset } from "node:console";
   *
   * count("hit");
   * countReset("hit");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function countReset(label?: string): void;
  /**
   * Format and write debug output to stdout.
   *
   * @example
   * ```ts
   * import { debug } from "node:console";
   *
   * debug("debug value:", 42);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function debug(message?: unknown, ...optionalParams: unknown[]): void;
  /**
   * Inspect `item` using `options` and write to stdout.
   *
   * @example
   * ```ts
   * import { dir } from "node:console";
   *
   * dir({ nested: { ok: true } }, { depth: 2, colors: false });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function dir(item?: unknown, options?: ConsoleInspectOptions): void;
  /**
   * Format and write error output to stderr.
   *
   * @example
   * ```ts
   * import { error } from "node:console";
   *
   * error("error code:", 500);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function error(message?: unknown, ...optionalParams: unknown[]): void;
  /**
   * Increase indentation for subsequent log output and optionally print `label`.
   *
   * @example
   * ```ts
   * import { group, groupEnd, log } from "node:console";
   *
   * group("section");
   * log("indented");
   * groupEnd();
   * ```
   * @since 0.0.0-alpha.2
   */
  export function group(...label: unknown[]): void;
  /**
   * Alias for `group()`.
   *
   * @example
   * ```ts
   * import { groupCollapsed, groupEnd, log } from "node:console";
   *
   * groupCollapsed("details");
   * log("line");
   * groupEnd();
   * ```
   * @since 0.0.0-alpha.2
   */
  export function groupCollapsed(...label: unknown[]): void;
  /**
   * Decrease the current group indentation level.
   *
   * @example
   * ```ts
   * import { group, groupEnd } from "node:console";
   *
   * group("section");
   * groupEnd();
   * ```
   * @since 0.0.0-alpha.2
   */
  export function groupEnd(): void;
  /**
   * Format and write informational output to stdout.
   *
   * @example
   * ```ts
   * import { info } from "node:console";
   *
   * info("started on port %d", 3000);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function info(message?: unknown, ...optionalParams: unknown[]): void;
  /**
   * Format and write standard output to stdout.
   *
   * @example
   * ```ts
   * import { log } from "node:console";
   *
   * log("hello %s", "world");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function log(message?: unknown, ...optionalParams: unknown[]): void;
  /**
   * Format `tabularData` as a table and write to stdout.
   *
   * @example
   * ```ts
   * import { table } from "node:console";
   *
   * table([{ id: 1, name: "alpha" }], ["id", "name"]);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function table(tabularData: unknown, properties?: readonly string[]): void;
  /**
   * Start a timer keyed by `label` (default `"default"`).
   *
   * @example
   * ```ts
   * import { time, timeEnd } from "node:console";
   *
   * time("parse");
   * timeEnd("parse");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function time(label?: string): void;
  /**
   * Stop timer `label` and log elapsed time to stdout.
   *
   * @example
   * ```ts
   * import { time, timeEnd } from "node:console";
   *
   * time("work");
   * timeEnd("work");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function timeEnd(label?: string): void;
  /**
   * Log current elapsed time for active timer `label` along with `data`.
   *
   * @example
   * ```ts
   * import { time, timeEnd, timeLog } from "node:console";
   *
   * time("job");
   * timeLog("job", "halfway");
   * timeEnd("job");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function timeLog(label?: string, ...data: unknown[]): void;
  /**
   * Write `"Trace: ..."` and the current stack trace to stderr.
   *
   * @example
   * ```ts
   * import { trace } from "node:console";
   *
   * trace("reached checkpoint");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function trace(message?: unknown, ...optionalParams: unknown[]): void;
  /**
   * Format and write warning output to stderr.
   *
   * @example
   * ```ts
   * import { warn } from "node:console";
   *
   * warn("low disk space");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function warn(message?: unknown, ...optionalParams: unknown[]): void;

  /**
   * Create a contextual console sharing the global console's streams.
   *
   * @param label Optional context label.
   * @returns Contextual console object.
   * @example
   * ```ts
   * import { context } from "node:console";
   *
   * const ctx = context("request");
   * ctx.log("handled");
   * ```
   * @since Unreleased
   */
  export function context(label?: string): ConsoleContext;

  /**
   * Create a task whose `run` invokes a callback synchronously.
   *
   * @param name Task name.
   * @returns Task object with a `run(callback)` method.
   * @example
   * ```ts
   * import { createTask } from "node:console";
   *
   * const task = createTask("work");
   * console.log(task.run(() => 42)); // 42
   * ```
   * @since Unreleased
   */
  export function createTask(name?: string): ConsoleTask;

  /**
   * Alias of `log()`, writing formatted arguments to `stdout`.
   *
   * @example
   * ```ts
   * import { dirxml } from "node:console";
   *
   * dirxml("value", { a: 1 });
   * ```
   * @since Unreleased
   */
  export function dirxml(message?: unknown, ...optionalParams: unknown[]): void;

  /**
   * Start a CPU profile (no-op without an inspector attached).
   *
   * @param label Profile label.
   * @example
   * ```ts
   * import { profile } from "node:console";
   *
   * profile("main");
   * ```
   * @since Unreleased
   */
  export function profile(label?: string): void;

  /**
   * Stop a CPU profile (no-op without an inspector attached).
   *
   * @param label Profile label.
   * @example
   * ```ts
   * import { profileEnd } from "node:console";
   *
   * profileEnd("main");
   * ```
   * @since Unreleased
   */
  export function profileEnd(label?: string): void;

  /**
   * Record a timestamp mark (no-op without an inspector attached).
   *
   * @param label Timestamp label.
   * @example
   * ```ts
   * import { timeStamp } from "node:console";
   *
   * timeStamp("checkpoint");
   * ```
   * @since Unreleased
   */
  export function timeStamp(label?: string): void;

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
    /** Create a contextual console. @since Unreleased */
    context: typeof context;
    /** Create a task object. @since Unreleased */
    createTask: typeof createTask;
    /** Alias of `log()`. @since Unreleased */
    dirxml: typeof dirxml;
    /** Start a CPU profile. @since Unreleased */
    profile: typeof profile;
    /** Stop a CPU profile. @since Unreleased */
    profileEnd: typeof profileEnd;
    /** Record a timestamp mark. @since Unreleased */
    timeStamp: typeof timeStamp;
  };
  /**
   * Default export object providing the `node:console` API.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
