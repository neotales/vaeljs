/**
 * Node-compatible promise-based readline interface and buffered cursor helper
 * (`node:readline/promises`).
 *
 * Available in `vjs` only (not available in `vjs-lite`). Enabled by default
 * unless `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import { createInterface } from "node:readline/promises";
 *
 * const rl = createInterface({ input: someReadableStream });
 * const answer = await rl.question("Continue? ");
 * rl.close();
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:readline/promises" {
  /**
   * Tab-completion callback returning `[completions, substring]` synchronously
   * or via `Promise`.
   *
   * @since 0.0.0-alpha.2
   */
  export type AsyncCompleter = (
    line: string,
  ) => [string[], string] | Promise<[string[], string]>;

  /**
   * Options accepted by `readline/promises.createInterface()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ReadLineOptions {
    /** Readable stream to consume line-by-line. @since 0.0.0-alpha.2 */
    input: import("node:readline").ReadlineInputStream;
    /** Optional writable stream for prompts and echoed input. @since 0.0.0-alpha.2 */
    output?: import("node:readline").ReadlineOutputStream;
    /** Optional sync or async tab-completion callback. @since 0.0.0-alpha.2 */
    completer?: AsyncCompleter;
    /** Treat `input`/`output` as a TTY when `true`. @since 0.0.0-alpha.2 */
    terminal?: boolean;
    /** Initial history entries (most recent first). @since 0.0.0-alpha.2 */
    history?: string[];
    /** Maximum number of retained history lines (default `30`). @since 0.0.0-alpha.2 */
    historySize?: number;
    /** Omit consecutive duplicate lines from history when `true`. @since 0.0.0-alpha.2 */
    removeHistoryDuplicates?: boolean;
    /** Prompt string displayed by `prompt()` (default `"> "`). @since 0.0.0-alpha.2 */
    prompt?: string;
    /** Delay in milliseconds before processing standalone `\r` as a line ending. @since 0.0.0-alpha.2 */
    crlfDelay?: number;
    /** Timeout in milliseconds for multi-byte escape sequences. @since 0.0.0-alpha.2 */
    escapeCodeTimeout?: number;
    /** Number of spaces used for tab-completion formatting. @since 0.0.0-alpha.2 */
    tabSize?: number;
    /** Optional abort signal closing the interface when aborted. @since 0.0.0-alpha.2 */
    signal?: import("node:readline").AbortSignalLike;
  }

  /**
   * Promise-based line-reading interface returned by `readline/promises.createInterface()`.
   *
   * @since 0.0.0-alpha.2
   */
  export class Interface {
    /** `true` if the interface is operating in TTY mode. @since 0.0.0-alpha.2 */
    readonly terminal: boolean;
    /** Current buffered line text. @since 0.0.0-alpha.2 */
    readonly line: string;
    /** Current cursor offset within `line`. @since 0.0.0-alpha.2 */
    readonly cursor: number;

    /**
     * Return the current prompt string.
     *
     * @example
     * ```ts
     * import process from "node:process";
     * import { createInterface } from "node:readline/promises";
     *
     * const rl = createInterface({ input: process.stdin, prompt: "sql> " });
     * console.log(rl.getPrompt()); // "sql> "
     * rl.close();
     * ```
     * @since 0.0.0-alpha.2
     */
    getPrompt(): string;
    /**
     * Set the prompt string rendered by `prompt()`.
     *
     * @example
     * ```ts
     * import process from "node:process";
     * import { createInterface } from "node:readline/promises";
     *
     * const rl = createInterface({ input: process.stdin, output: process.stdout });
     * rl.setPrompt("prompt> ");
     * rl.prompt();
     * ```
     * @since 0.0.0-alpha.2
     */
    setPrompt(prompt: string): void;
    /**
     * Write the configured prompt to `output` and await user input.
     *
     * @example
     * ```ts
     * import process from "node:process";
     * import { createInterface } from "node:readline/promises";
     *
     * const rl = createInterface({ input: process.stdin, output: process.stdout, prompt: "> " });
     * rl.prompt(true);
     * ```
     * @since 0.0.0-alpha.2
     */
    prompt(preserveCursor?: boolean): void;
    /**
     * Display `query` as a prompt and resolve with the user's answer line.
     *
     * @param query Prompt text written to `output`.
     * @param options Optional abort signal configuration.
     * @returns Promise resolving to the entered line string.
     * @example
     * ```ts
     * import process from "node:process";
     * import { createInterface } from "node:readline/promises";
     *
     * const rl = createInterface({ input: process.stdin, output: process.stdout });
     * const name = await rl.question("Your name? ");
     * console.log(name);
     * rl.close();
     * ```
     * @example
     * ```ts
     * import process from "node:process";
     * import { createInterface } from "node:readline/promises";
     *
     * const ac = new AbortController();
     * const rl = createInterface({ input: process.stdin, output: process.stdout });
     * const answer = await rl.question("Continue? ", { signal: ac.signal });
     * rl.close();
     * ```
     * @since 0.0.0-alpha.2
     */
    question(
      query: string,
      options?: { signal?: import("node:readline").AbortSignalLike },
    ): Promise<string>;
    /**
     * Pause reading from `input`.
     *
     * @example
     * ```ts
     * import process from "node:process";
     * import { createInterface } from "node:readline/promises";
     *
     * const rl = createInterface({ input: process.stdin });
     * rl.pause();
     * ```
     * @since 0.0.0-alpha.2
     */
    pause(): this;
    /**
     * Resume reading from `input`.
     *
     * @example
     * ```ts
     * import process from "node:process";
     * import { createInterface } from "node:readline/promises";
     *
     * const rl = createInterface({ input: process.stdin });
     * rl.pause().resume();
     * ```
     * @since 0.0.0-alpha.2
     */
    resume(): this;
    /**
     * Close the interface and release ownership of `input` and `output`.
     *
     * @example
     * ```ts
     * import process from "node:process";
     * import { createInterface } from "node:readline/promises";
     *
     * const rl = createInterface({ input: process.stdin });
     * rl.close();
     * ```
     * @since 0.0.0-alpha.2
     */
    close(): void;
    /**
     * Simulate writing `data` or `key` input to the interface.
     *
     * @example
     * ```ts
     * import process from "node:process";
     * import { createInterface } from "node:readline/promises";
     *
     * const rl = createInterface({ input: process.stdin, output: process.stdout });
     * rl.write("status\n");
     * rl.close();
     * ```
     * @since 0.0.0-alpha.2
     */
    write(data: string | Uint8Array | null, key?: import("node:readline").Key): void;
    /**
     * Return the current prompt cursor `{ rows, cols }`.
     *
     * @example
     * ```ts
     * import process from "node:process";
     * import { createInterface } from "node:readline/promises";
     *
     * const rl = createInterface({ input: process.stdin, output: process.stdout });
     * console.log(rl.getCursorPos());
     * rl.close();
     * ```
     * @since 0.0.0-alpha.2
     */
    getCursorPos(): import("node:readline").CursorPos;
    /**
     * Register an event listener.
     *
     * @example
     * ```ts
     * import process from "node:process";
     * import { createInterface } from "node:readline/promises";
     *
     * const rl = createInterface({ input: process.stdin });
     * rl.on("line", (line) => console.log(line));
     * ```
     * @since 0.0.0-alpha.2
     */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register a one-time event listener.
     *
     * @example
     * ```ts
     * import process from "node:process";
     * import { createInterface } from "node:readline/promises";
     *
     * const rl = createInterface({ input: process.stdin });
     * rl.once("close", () => console.log("closed"));
     * ```
     * @since 0.0.0-alpha.2
     */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove an event listener.
     *
     * @example
     * ```ts
     * import process from "node:process";
     * import { createInterface } from "node:readline/promises";
     *
     * const rl = createInterface({ input: process.stdin });
     * const onLine = (line: string) => console.log(line);
     * rl.on("line", onLine).off("line", onLine);
     * ```
     * @since 0.0.0-alpha.2
     */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Synchronously emit an event.
     *
     * @example
     * ```ts
     * import process from "node:process";
     * import { createInterface } from "node:readline/promises";
     *
     * const rl = createInterface({ input: process.stdin });
     * rl.on("pause", () => console.log("paused"));
     * rl.emit("pause");
     * ```
     * @since 0.0.0-alpha.2
     */
    emit(eventName: string | symbol, ...args: any[]): boolean;
    /**
     * Iterate asynchronously over input lines.
     *
     * @example
     * ```ts
     * import process from "node:process";
     * import { createInterface } from "node:readline/promises";
     *
     * const rl = createInterface({ input: process.stdin });
     * for await (const line of rl) {
     *   console.log(line);
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncIterator](): AsyncIterableIterator<string>;
    /**
     * Close the interface when disposed via `using`.
     *
     * @example
     * ```ts
     * import process from "node:process";
     * import { createInterface } from "node:readline/promises";
     *
     * {
     *   using rl = createInterface({ input: process.stdin });
     *   rl.setPrompt("> ");
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.dispose](): void;
  }

  /**
   * Buffered ANSI cursor and screen-clearing helper whose operations flush on `commit()`.
   *
   * @since 0.0.0-alpha.2
   */
  export class Readline {
    /**
     * Construct a `Readline` command buffer bound to `stream`.
     *
     * @param stream Target writable TTY stream.
     * @param options Optional `{ autoCommit }` configuration.
     * @example
     * ```ts
     * import process from "node:process";
     * import { Readline } from "node:readline/promises";
     *
     * const rl = new Readline(process.stdout);
     * rl.cursorTo(0, 0).clearScreenDown();
     * await rl.commit();
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(
      stream: import("node:readline").ReadlineOutputStream,
      options?: { autoCommit?: boolean },
    );

    /**
     * Queue clearing the current line in direction `dir`.
     *
     * @example
     * ```ts
     * import process from "node:process";
     * import { Readline } from "node:readline/promises";
     *
     * const rl = new Readline(process.stdout);
     * await rl.clearLine(0).commit();
     * ```
     * @since 0.0.0-alpha.2
     */
    clearLine(dir: import("node:readline").Direction): this;
    /**
     * Queue clearing the screen downward from the cursor.
     *
     * @example
     * ```ts
     * import process from "node:process";
     * import { Readline } from "node:readline/promises";
     *
     * const rl = new Readline(process.stdout);
     * await rl.clearScreenDown().commit();
     * ```
     * @since 0.0.0-alpha.2
     */
    clearScreenDown(): this;
    /**
     * Flush all queued cursor and clear operations to `stream`.
     *
     * @example
     * ```ts
     * import process from "node:process";
     * import { Readline } from "node:readline/promises";
     *
     * const rl = new Readline(process.stdout);
     * rl.cursorTo(0).clearLine(1);
     * await rl.commit();
     * ```
     * @since 0.0.0-alpha.2
     */
    commit(): Promise<void>;
    /**
     * Queue moving the cursor to absolute coordinates `(x, y)`.
     *
     * @example
     * ```ts
     * import process from "node:process";
     * import { Readline } from "node:readline/promises";
     *
     * const rl = new Readline(process.stdout);
     * await rl.cursorTo(10, 2).commit();
     * ```
     * @since 0.0.0-alpha.2
     */
    cursorTo(x: number, y?: number): this;
    /**
     * Queue moving the cursor relatively by `(dx, dy)`.
     *
     * @example
     * ```ts
     * import process from "node:process";
     * import { Readline } from "node:readline/promises";
     *
     * const rl = new Readline(process.stdout);
     * await rl.moveCursor(0, -1).commit();
     * ```
     * @since 0.0.0-alpha.2
     */
    moveCursor(dx: number, dy: number): this;
    /**
     * Discard all uncommitted operations from the internal queue.
     *
     * @example
     * ```ts
     * import process from "node:process";
     * import { Readline } from "node:readline/promises";
     *
     * const rl = new Readline(process.stdout);
     * rl.clearScreenDown().rollback();
     * ```
     * @since 0.0.0-alpha.2
     */
    rollback(): this;
  }

  /**
   * Create a new promise-based `readline/promises.Interface`.
   *
   * @param input Readable stream to consume.
   * @param output Optional writable stream.
   * @param completer Optional sync or async tab-completion callback.
   * @param terminal Treat streams as TTY when `true`.
   * @returns New promise-based `Interface`.
   * @example
   * ```ts
   * import process from "node:process";
   * import { createInterface } from "node:readline/promises";
   *
   * const rl = createInterface(process.stdin, process.stdout);
   * const answer = await rl.question("Proceed? ");
   * rl.close();
   * ```
   * @example
   * ```ts
   * import process from "node:process";
   * import { createInterface } from "node:readline/promises";
   *
   * const rl = createInterface({
   *   input: process.stdin,
   *   output: process.stdout,
   *   completer: async (line) => [["help", "exit"].filter((c) => c.startsWith(line)), line],
   * });
   * rl.close();
   * ```
   * @since 0.0.0-alpha.2
   */
  export function createInterface(
    input: import("node:readline").ReadlineInputStream,
    output?: import("node:readline").ReadlineOutputStream,
    completer?: AsyncCompleter,
    terminal?: boolean,
  ): Interface;
  /**
   * Create a new promise-based `readline/promises.Interface` from `options`.
   *
   * @param options Interface configuration.
   * @returns New promise-based `Interface`.
   * @since 0.0.0-alpha.2
   */
  export function createInterface(options: ReadLineOptions): Interface;

  /**
   * Default export mirroring `node:readline/promises` named exports.
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    /** Promise-based `Interface` constructor. @since 0.0.0-alpha.2 */
    Interface: typeof Interface;
    /** Buffered `Readline` cursor helper constructor. @since 0.0.0-alpha.2 */
    Readline: typeof Readline;
    /** Create a promise-based `Interface`. @since 0.0.0-alpha.2 */
    createInterface: typeof createInterface;
  };
  /**
   * Default export object providing the `node:readline/promises` API.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
