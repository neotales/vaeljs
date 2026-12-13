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
    /** Maximum number of retained entries (default `1000`). @since 0.0.0-alpha.17 */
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
    /** Abort the current evaluation on Ctrl+C. @since 0.0.0-alpha.17 */
    breakEvalOnSigint?: boolean;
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
   * With `useGlobal: false` the default evaluator keeps each server's bindings
   * in its own context. On V8 the evaluator uses
   * `vm.compileFunction` with context extensions over the main global, so
   * unqualified assignments such as `x = 1` fall through to `globalThis`
   * instead of persisting on `repl.context`; `var`/`let`/`const` declarations
   * do not persist either. On QuickJS the context is a native `node:vm` realm,
   * so declarations and assignments persist on `repl.context`.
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
     * Load a history file and persist submitted lines.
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
  export function isValidSyntax(code: string): boolean;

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
