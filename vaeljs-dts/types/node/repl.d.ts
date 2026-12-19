/**
 * Interactive read-eval-print loop (`node:repl`).
 *
 * Available in `vjs` and `vjs-lite` on native targets. `node:repl` depends on
 * `node:vm`, so it is excluded on `wasm32` alongside `node:vm`; import it only
 * from native code.
 *
 * `REPLServer` extends `readline.Interface`. Programmatic `PassThrough` input
 * and output streams work without a TTY (`terminal: false`).
 *
 * @example
 * ```ts
 * import { PassThrough } from "node:stream";
 * import { start } from "node:repl";
 *
 * const input = new PassThrough();
 * const output = new PassThrough();
 * const repl = start({ input, output, terminal: false, useGlobal: false });
 * input.write("1 + 2\n");
 * ```
 *
 * @since 0.0.0-alpha.17
 */
declare module "node:repl" {
  import type { Interface as ReadlineInterface } from "node:readline";

  /**
   * Result of a custom `eval` callback.
   *
   * @since 0.0.0-alpha.17
   */
  export type REPLEval = (
    this: REPLServer,
    evalCmd: string,
    context: object,
    file: string,
    callback: (err: Error | null, result?: unknown) => void,
  ) => void;

  /**
   * Function that renders an evaluated result.
   *
   * @since 0.0.0-alpha.17
   */
  export type REPLWriter = (this: REPLServer, obj: unknown) => string;

  /**
   * Tab-completion callback.
   *
   * @since 0.0.0-alpha.17
   */
  export type REPLCompleter = (
    text: string,
    callback: (err: Error | null, result: [string[], string]) => void,
  ) => void;

  /**
   * External error handler return value.
   *
   * @since 0.0.0-alpha.17
   */
  export type REPLHandlerResult = "ignore" | "print" | "unhandled";

  /**
   * Command registered with `defineCommand()`.
   *
   * @since 0.0.0-alpha.17
   */
  export interface ReplCommand {
    /** Help text shown by `.help`. @since 0.0.0-alpha.17 */
    help?: string;
    /**
     * Command implementation invoked with the text after the keyword.
     *
     * @example
     * ```ts
     * import { REPLServer } from "node:repl";
     * const repl = new REPLServer({ terminal: false });
     * repl.defineCommand("ping", { action(rest) { this.output.write(`pong ${rest}\n`); } });
     * ```
     * @since 0.0.0-alpha.17
     */
    action(this: REPLServer, rest: string): void;
  }

  /**
   * History options accepted by `setupHistory()`.
   *
   * @since 0.0.0-alpha.17
   */
  export interface ReplHistoryOptions {
    /** Path to the history file; an empty string disables persistence. @since 0.0.0-alpha.17 */
    filePath?: string;
    /**
     * Maximum number of retained entries (default `1000`). Not silently
     * clamped; retention is additionally bounded by an 8 MiB in-memory
     * and on-disk byte budget. @since 0.0.0-alpha.17
     */
    size?: number;
    /** Remove an older duplicate entry when the same line is evaluated. @since 0.0.0-alpha.17 */
    removeHistoryDuplicates?: boolean;
    /** Invoked once the history file has been loaded. @since 0.0.0-alpha.17 */
    onHistoryFileLoaded?: (err: Error | null, repl: REPLServer) => void;
  }

  /**
   * Options accepted by `start()` and the `REPLServer` constructor.
   *
   * @since 0.0.0-alpha.17
   */
  export interface ReplOptions {
    /** Prompt written before each line (default `"> "`). @since 0.0.0-alpha.17 */
    prompt?: string;
    /** Readable input stream (defaults independently to `stream.stdin` or `process.stdin`). @since 0.0.0-alpha.17 */
    input?: { on(event: string, listener: (...args: any[]) => void): unknown; pause?: () => void; resume?: () => void; removeListener?: (...args: any[]) => void };
    /** Writable output stream (defaults independently to `stream.stdout` or `process.stdout`). @since 0.0.0-alpha.17 */
    output?: { write(text: string): unknown; isTTY?: boolean };
    /** Treat the streams as a TTY (defaults to `output.isTTY`). @since 0.0.0-alpha.17 */
    terminal?: boolean;
    /** Custom evaluator; when set, the default VM evaluator is not used. @since 0.0.0-alpha.17 */
    eval?: REPLEval;
    /** Emit ANSI colors (defaults to terminal support; suppressed by `NO_COLOR`). @since 0.0.0-alpha.17 */
    useColors?: boolean;
    /** Evaluate in the main realm instead of the REPL context (default `false`). @since 0.0.0-alpha.17 */
    useGlobal?: boolean;
    /** Suppress printing `undefined` results (default `false`). @since 0.0.0-alpha.17 */
    ignoreUndefined?: boolean;
    /** Result renderer (default `repl.writer`). @since 0.0.0-alpha.17 */
    writer?: REPLWriter;
    /** Tab-completion callback. @since 0.0.0-alpha.17 */
    completer?: REPLCompleter;
    /** Evaluation mode (default `REPL_MODE_SLOPPY`). @since 0.0.0-alpha.17 */
    replMode?: typeof REPL_MODE_SLOPPY | typeof REPL_MODE_STRICT;
    /**
     * Abort the current synchronous evaluation on SIGINT: the line
     * fails with `ERR_SCRIPT_EXECUTION_INTERRUPTED` and the prompt
     * returns instead of the process dying. On Lite wasm32 builds,
     * or when the OS SIGINT subscription fails, evaluation fails
     * closed with `ERR_NOT_IMPLEMENTED` instead of running
     * uninterruptible.
     * @since 0.0.0-alpha.17
     */
    breakEvalOnSigint?: boolean;
    /**
     * Allow completers that may block the event loop (default
     * `false`). When `false`, the default completer evaluates its
     * guest-global lookup under a short (100 ms) VM deadline.
     * @since 0.0.0-alpha.17
     */
    allowBlockingCompletions?: boolean;
    /**
     * Allow the `.load`/`.save` file commands and history persistence
     * (default `true`). When `false`, file commands are rejected with
     * `ERR_ACCESS_DENIED` and `setupHistory` reports the same code.
     * @since 0.0.0-alpha.17
     */
    allowFileCommands?: boolean;
    /**
     * Confine `.load`/`.save`/`setupHistory` paths to this root
     * directory (canonicalized once with `realpathSync` at
     * construction). Paths outside it are rejected with
     * `ERR_ACCESS_DENIED`; the check fails closed on any error and
     * rejects any symbolic link on an existing path component below
     * the root. `.load`/`.save` and history I/O go exclusively
     * through a descriptor opened with `O_NOFOLLOW` on Unix (history
     * files are created/forced to mode `0600`). On Unix `O_NOFOLLOW`
     * protects only the final path component against symlink races
     * (including dangling links, which fail at open); ancestor
     * directory components are verified via `lstatSync`/`realpathSync`
     * prior to open, so a concurrent ancestor directory swap
     * between check and open is a documented limitation on Unix
     * as well. On Windows `O_NOFOLLOW` is unavailable and
     * confinement relies on the canonical-root and per-component
     * `lstatSync`/`realpathSync` checks plus a final-component
     * symlink reject, with no kernel-atomic fd anchoring -- a
     * hostile process racing a component swap between check and
     * open is not defended against on Windows.
     * @since 0.0.0-alpha.17
     */
    fileCommandRoot?: string;
    /** Completion preview; accepted for compatibility. @since 0.0.0-alpha.17 */
    preview?: boolean;
    /** Handle evaluation errors without the default renderer. @since 0.0.0-alpha.17 */
    handleError?: (err: unknown) => REPLHandlerResult;
    /** Initial history size passed to `readline.Interface`. @since 0.0.0-alpha.17 */
    historySize?: number;
    /** Legacy duplex `stream`/`socket` alias. @since 0.0.0-alpha.17 */
    stream?: unknown;
    /** Legacy duplex `stream`/`socket` alias. @since 0.0.0-alpha.17 */
    socket?: unknown;
  }

  /**
   * Default sloppy-mode symbol.
   *
   * @since 0.0.0-alpha.17
   */
  export const REPL_MODE_SLOPPY: unique symbol;

  /**
   * Strict-mode symbol; prepends `"use strict"` before evaluation.
   *
   * @since 0.0.0-alpha.17
   */
  export const REPL_MODE_STRICT: unique symbol;

  /**
   * Error that asks the REPL to keep reading more input.
   *
   * @since 0.0.0-alpha.17
   */
  export class Recoverable extends SyntaxError {
    /** Original engine `SyntaxError`. @since 0.0.0-alpha.17 */
    err: unknown;
    /** @example
     * ```ts
     * import { Recoverable } from "node:repl";
     * const error = new Recoverable(new SyntaxError("unexpected end of input"));
     * ```
     */
    constructor(err: unknown);
  }

  /**
   * Interactive REPL server extending `readline.Interface`.
   *
   * With `useGlobal: false` each server keeps its declarations
   * (`let`/`const`/`var`/`function`/`class`, including top-level-await
   * declarations) and its undeclared assignments in its own context:
   * on QuickJS the context is a native `node:vm` realm with true
   * lexical identity (a closure from an earlier turn observes later
   * reassignments of `let` bindings). On V8 the evaluator layers the
   * context over the main realm with declaration persistence (stored
   * by value on the context object, passed as parameters to later
   * turns up to 255 persisted names, then resolved through the
   * context extension object) and moves any new host globals a line
   * creates into the context. V8 has no guest realm, however, so
   * closure identity deliberately does NOT hold there: a function
   * created in one turn captures that turn's bindings by value, and
   * reassigning a `let` in a later turn does not update the earlier
   * closure (where Node's REPL would return the new value). V8 REPL
   * code also still runs with the host realm's intrinsics visible,
   * so `globalThis` and `Object.prototype` are shared with the host
   * and other servers - `useGlobal: false` on V8 is state isolation,
   * not a security boundary. Close it by registering `exit`
   * listeners before calling `close()`; close is synchronous.
   *
   * @example
   * ```ts
   * import { PassThrough } from "node:stream";
   * import { REPLServer } from "node:repl";
   *
   * const input = new PassThrough();
   * const output = new PassThrough();
   * const repl = new REPLServer({ input, output, terminal: false });
   * repl.on("exit", () => console.log("bye"));
   * repl.close();
   * ```
   *
   * @since 0.0.0-alpha.17
   */
  export class REPLServer extends ReadlineInterface {
    /** Prompt used for the first line of a command. @since 0.0.0-alpha.17 */
    _initialPrompt: string;
    /** Registered dot commands. @since 0.0.0-alpha.17 */
    commands: Record<string, ReplCommand>;
    /** Evaluation context. @since 0.0.0-alpha.17 */
    context: object;
    /** Result renderer. @since 0.0.0-alpha.17 */
    writer: REPLWriter;
    /** Whether evaluation runs in the main realm. @since 0.0.0-alpha.17 */
    useGlobal: boolean;
    /** Whether `undefined` results are suppressed. @since 0.0.0-alpha.17 */
    ignoreUndefined: boolean;
    /** Current evaluation mode. @since 0.0.0-alpha.17 */
    replMode: typeof REPL_MODE_SLOPPY | typeof REPL_MODE_STRICT;
    /** Whether evaluation is aborted on Ctrl+C. @since 0.0.0-alpha.17 */
    breakEvalOnSigint: boolean;
    /** Whether the server is in editor mode. @since 0.0.0-alpha.17 */
    editorMode: boolean;
    /** Last non-error result, also exposed as `_` in the context. @since 0.0.0-alpha.17 */
    last: unknown;
    /** Last evaluation error, also exposed as `_error` in the context. @since 0.0.0-alpha.17 */
    lastError: unknown;
    /** Evaluated command lines, used by `.save`. @since 0.0.0-alpha.17 */
    lines: string[] & { level: Array<{ line: number; depth: number }> };
    /** Evaluator, defaulting to the VM evaluator. @since 0.0.0-alpha.17 */
    eval: REPLEval;
    /** Whether ANSI colors are emitted (from `useColors`/color depth, `NO_COLOR`-aware). @since 0.0.0-alpha.17 */
    useColors: boolean;
    /** Whether blocking completers are allowed. @since 0.0.0-alpha.17 */
    allowBlockingCompletions: boolean;
    /** Whether `.load`/`.save`/history file access is enabled. @since 0.0.0-alpha.17 */
    allowFileCommands: boolean;
    /** Root directory confining file commands, or `null` for none. @since 0.0.0-alpha.17 */
    fileCommandRoot: string | null;

    /** @example
     * ```ts
     * import { PassThrough } from "node:stream";
     * import { REPLServer } from "node:repl";
     * const repl = new REPLServer({ input: new PassThrough(), output: new PassThrough(), terminal: false });
     * ```
     */
    constructor(options?: ReplOptions);
    /** @example
     * ```ts
     * import { REPLServer } from "node:repl";
     * const repl = new REPLServer({ terminal: false });
     * ```
     */
    constructor(
      prompt?: string,
      stream?: unknown,
      eval_?: REPLEval,
      useGlobal?: boolean,
      ignoreUndefined?: boolean,
      replMode?: typeof REPL_MODE_SLOPPY | typeof REPL_MODE_STRICT,
    );

    /**
     * Load a history file and persist submitted lines. The file is
     * opened once (`O_NOFOLLOW` on Unix, mode `0600`, forced with
     * `fchmodSync` on Unix), read and rewritten exclusively through
     * that descriptor, and never via a path-based fallback; a failed
     * open disables persistence.
     *
     * @example
     * ```ts
     * import { REPLServer } from "node:repl";
     * const repl = new REPLServer({ terminal: false });
     * repl.setupHistory({ filePath: ".repl_history", size: 100 }, (err) => {
     *   if (err) console.error(err);
     * });
     * ```
     * @since 0.0.0-alpha.17
     */
    setupHistory(
      historyConfig?: string | ReplHistoryOptions,
      callback?: (err: Error | null, repl: REPLServer) => void,
    ): void;
    /**
     * Discard the buffered multiline command.
     *
     * @example
     * ```ts
     * import { REPLServer } from "node:repl";
     * const repl = new REPLServer({ terminal: false });
     * repl.clearBufferedCommand();
     * ```
     * @since 0.0.0-alpha.17
     */
    clearBufferedCommand(): void;
    /**
     * Render an evaluation error.
     *
     * @example
     * ```ts
     * import { REPLServer } from "node:repl";
     * const repl = new REPLServer({ terminal: false });
     * repl._handleError(new Error("boom"));
     * ```
     * @since 0.0.0-alpha.17
     */
    _handleError(error: unknown): "unhandled" | void;
    /**
     * Close the server and emit `"exit"`.
     *
     * @example
     * ```ts
     * import { REPLServer } from "node:repl";
     * const repl = new REPLServer({ terminal: false });
     * repl.once("exit", () => console.log("bye"));
     * repl.close();
     * ```
     * @since 0.0.0-alpha.17
     */
    close(): void;
    /**
     * Create a fresh evaluation context.
     *
     * @example
     * ```ts
     * import { REPLServer } from "node:repl";
     * const repl = new REPLServer({ terminal: false });
     * const context = repl.createContext();
     * console.log(typeof context);
     * ```
     * @since 0.0.0-alpha.17
     */
    createContext(): object;
    /**
     * Replace the evaluation context and reset `_`/`_error`.
     *
     * @example
     * ```ts
     * import { REPLServer } from "node:repl";
     * const repl = new REPLServer({ terminal: false });
     * repl.resetContext();
     * ```
     * @since 0.0.0-alpha.17
     */
    resetContext(): void;
    /**
     * Write the current prompt.
     *
     * @example
     * ```ts
     * import { REPLServer } from "node:repl";
     * const repl = new REPLServer({ terminal: false });
     * repl.displayPrompt();
     * ```
     * @since 0.0.0-alpha.17
     */
    displayPrompt(preserveCursor?: boolean): void;
    /**
     * Replace the initial prompt.
     *
     * @example
     * ```ts
     * import { REPLServer } from "node:repl";
     * const repl = new REPLServer({ terminal: false });
     * repl.setPrompt("app> ");
     * ```
     * @since 0.0.0-alpha.17
     */
    setPrompt(prompt: string): void;
    /**
     * Invoke the configured completer.
     *
     * @example
     * ```ts
     * import { REPLServer } from "node:repl";
     * const repl = new REPLServer({ terminal: false });
     * repl.complete("con", (err, result) => console.log(err, result));
     * ```
     * @since 0.0.0-alpha.17
     */
    complete(
      text: string,
      callback: (err: Error | null, result: [string[], string]) => void,
    ): void;
    /**
     * Wrap a completion callback for editor mode.
     *
     * @example
     * ```ts
     * import { REPLServer } from "node:repl";
     * const repl = new REPLServer({ terminal: false });
     * const callback = repl.completeOnEditorMode((err, result) => console.log(err, result));
     * callback(null, [["value"], "val"]);
     * ```
     * @since 0.0.0-alpha.17
     */
    completeOnEditorMode(
      callback: (err: Error | null, result: [string[], string]) => void,
    ): (err: Error | null, result: [string[], string]) => void;
    /**
     * Register a dot command. The keyword is invoked as `.keyword rest`.
     *
     * @example
     * ```ts
     * import { REPLServer } from "node:repl";
     * const repl = new REPLServer({ terminal: false });
     * repl.defineCommand("hello", { help: "Say hello", action() { this.output.write("hi\n"); } });
     * ```
     * @since 0.0.0-alpha.17
     */
    defineCommand(keyword: string, cmd: ReplCommand | ((this: REPLServer, rest: string) => void)): void;
  }

  /**
   * Default result renderer. Its mutable `options` object is passed to
   * `util.inspect`.
   *
   * @example
   * ```ts
   * import { writer } from "node:repl";
   * writer.options.depth = 4;
   * console.log(writer({ nested: { value: 1 } }));
   * ```
   * @since 0.0.0-alpha.17
   */
  export const writer: REPLWriter & {
    options: {
      showHidden?: boolean;
      depth?: number | null;
      colors?: boolean;
      customInspect?: boolean;
      showProxy?: boolean;
      maxArrayLength?: number | null;
      maxStringLength?: number | null;
      breakLength?: number;
      compact?: boolean | number;
      sorted?: boolean | ((a: string, b: string) => number);
      getters?: "get" | "set" | boolean;
      numericSeparator?: boolean;
    };
  };

  /**
   * Start a REPL server.
   *
   * @example
   * ```ts
   * import { PassThrough } from "node:stream";
   * import { start } from "node:repl";
   * const repl = start({ input: new PassThrough(), output: new PassThrough(), terminal: false });
   * ```
   * @since 0.0.0-alpha.17
   */
  export function start(options?: string | ReplOptions): REPLServer;
  /**
   * Legacy positional form: `start(prompt, stream, eval, useGlobal,
   * ignoreUndefined, replMode)`. @since 0.0.0-alpha.17
   */
  export function start(
    prompt?: string,
    stream?: unknown,
    eval_?: REPLEval,
    useGlobal?: boolean,
    ignoreUndefined?: boolean,
    replMode?: typeof REPL_MODE_SLOPPY | typeof REPL_MODE_STRICT,
  ): REPLServer;

  /**
   * Return whether `code` parses, using Node's `_=code` fallback.
   *
   * @example
   * ```ts
   * import { isValidSyntax } from "node:repl";
   * console.log(isValidSyntax("1 + 1")); // true
   * console.log(isValidSyntax("if ("));  // false
   * ```
   * @since 0.0.0-alpha.17
   */
  export function isValidSyntax(code?: unknown): boolean;

  const repl: {
    start: typeof start;
    writer: typeof writer;
    REPLServer: typeof REPLServer;
    REPL_MODE_SLOPPY: typeof REPL_MODE_SLOPPY;
    REPL_MODE_STRICT: typeof REPL_MODE_STRICT;
    Recoverable: typeof Recoverable;
    isValidSyntax: typeof isValidSyntax;
    /**
     * Mutable array of bare built-in module names (no `node:` prefix).
     * Prefix-only modules such as `sea`, `sqlite`, and `test` are omitted.
     * @since 0.0.0-alpha.17
     */
    builtinModules: string[];
    /**
     * Deprecated alias of `builtinModules`.
     * @since 0.0.0-alpha.17
     */
    _builtinLibs: string[];
  };
  export default repl;
}
