/**
 * Node-compatible line-by-line readable stream interface and cursor helpers
 * (`node:readline`).
 *
 * Available in `vjs` only (not available in `vjs-lite`). Enabled by default
 * unless `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import { createInterface } from "node:readline";
 *
 * const rl = createInterface({ input: someReadableStream });
 * for await (const line of rl) {
 *   console.log(line);
 * }
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:readline" {
  /**
   * Direction argument accepted by `clearLine()` (`-1` left, `0` full line, `1` right).
   *
   * @since 0.0.0-alpha.2
   */
  export type Direction = -1 | 0 | 1;

  /**
   * Minimal abort-signal contract accepted by `readline` options and `question()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AbortSignalLike {
    /** Whether the signal has already been aborted. @since 0.0.0-alpha.2 */
    readonly aborted: boolean;
    /** Optional abort reason value. @since 0.0.0-alpha.2 */
    readonly reason?: unknown;
    /** Register an `"abort"` listener. @since 0.0.0-alpha.2 */
    addEventListener(type: string, listener: (...args: any[]) => void, options?: { once?: boolean }): void;
    /** Unregister an `"abort"` listener. @since 0.0.0-alpha.2 */
    removeEventListener?(type: string, listener: (...args: any[]) => void): void;
  }

  /**
   * Minimal readable stream contract accepted by `createInterface()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ReadlineInputStream {
    /** Register a stream event listener. @since 0.0.0-alpha.2 */
    on(eventName: string | symbol, listener: (...args: any[]) => void): unknown;
    /** Pause stream reading. @since 0.0.0-alpha.2 */
    pause?(): unknown;
    /** Resume stream reading. @since 0.0.0-alpha.2 */
    resume?(): unknown;
  }

  /**
   * Minimal writable stream contract accepted by `createInterface()` and cursor helpers.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ReadlineOutputStream {
    /** Write text or bytes to the destination stream. @since 0.0.0-alpha.2 */
    write(chunk: string | Uint8Array, callback?: () => void): boolean;
  }

  /**
   * Parsed keypress event metadata passed to `"keypress"` listeners and `write()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface Key {
    /** Key sequence string. @since 0.0.0-alpha.2 */
    sequence?: string;
    /** Normalized key name (for example `"return"`, `"backspace"`, `"up"`). @since 0.0.0-alpha.2 */
    name?: string;
    /** Whether Ctrl was held. @since 0.0.0-alpha.2 */
    ctrl?: boolean;
    /** Whether Meta/Alt was held. @since 0.0.0-alpha.2 */
    meta?: boolean;
    /** Whether Shift was held. @since 0.0.0-alpha.2 */
    shift?: boolean;
  }

  /**
   * Cursor row and column coordinates returned by `Interface.getCursorPos()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface CursorPos {
    /** Zero-based row position relative to the prompt. @since 0.0.0-alpha.2 */
    rows: number;
    /** Zero-based column position relative to the prompt. @since 0.0.0-alpha.2 */
    cols: number;
  }

  /**
   * Tab-completion callback signature returning `[completions, substring]`.
   *
   * @since 0.0.0-alpha.2
   */
  export type Completer = (
    line: string,
    callback?: (err?: Error | null, result?: [string[], string]) => void,
  ) => [string[], string] | void;

  /**
   * Options accepted by `createInterface(options)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ReadLineOptions {
    /** Readable stream to consume line-by-line. @since 0.0.0-alpha.2 */
    input: ReadlineInputStream;
    /** Optional writable stream for prompts and echoed input. @since 0.0.0-alpha.2 */
    output?: ReadlineOutputStream;
    /** Optional tab-completion callback. @since 0.0.0-alpha.2 */
    completer?: Completer;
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
    signal?: AbortSignalLike;
  }

  /**
   * Line-reading interface returned by `createInterface()`.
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

    /** Return the current prompt string. @since 0.0.0-alpha.2 */
    getPrompt(): string;
    /** Set the prompt string rendered by `prompt()`. @since 0.0.0-alpha.2 */
    setPrompt(prompt: string): void;
    /** Write the configured prompt to `output` and await user input. @since 0.0.0-alpha.2 */
    prompt(preserveCursor?: boolean): void;
    /** Display `query` as a prompt and pass the user's answer line to `callback`. @since 0.0.0-alpha.2 */
    question(query: string, callback: (answer: string) => void): void;
    /** Display `query` with abort options and pass the answer line to `callback`. @since 0.0.0-alpha.2 */
    question(
      query: string,
      options: { signal?: AbortSignalLike },
      callback: (answer: string) => void,
    ): void;
    /** Pause reading from `input`. @since 0.0.0-alpha.2 */
    pause(): this;
    /** Resume reading from `input`. @since 0.0.0-alpha.2 */
    resume(): this;
    /** Close the interface and release ownership of `input` and `output`. @since 0.0.0-alpha.2 */
    close(): void;
    /** Simulate writing `data` or `key` input to the interface. @since 0.0.0-alpha.2 */
    write(data: string | Uint8Array | null, key?: Key): void;
    /** Return the current prompt cursor `{ rows, cols }`. @since 0.0.0-alpha.2 */
    getCursorPos(): CursorPos;
    /** Register an event listener (`"line"`, `"close"`, `"pause"`, `"resume"`, `"SIGINT"`, etc.). @since 0.0.0-alpha.2 */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /** Register a one-time event listener. @since 0.0.0-alpha.2 */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /** Remove an event listener. @since 0.0.0-alpha.2 */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /** Synchronously emit an event. @since 0.0.0-alpha.2 */
    emit(eventName: string | symbol, ...args: any[]): boolean;
    /** Iterate asynchronously over input lines. @since 0.0.0-alpha.2 */
    [Symbol.asyncIterator](): AsyncIterableIterator<string>;
    /** Close the interface when disposed via `using`. @since 0.0.0-alpha.2 */
    [Symbol.dispose](): void;
  }

  /**
   * Promise-based readline API (`node:readline/promises`).
   *
   * @since 0.0.0-alpha.2
   */
  export interface ReadlinePromisesNamespace {
    /** Promise-based `Interface` class. @since 0.0.0-alpha.2 */
    Interface: typeof import("node:readline/promises").Interface;
    /** Queued ANSI cursor/line helper class. @since 0.0.0-alpha.2 */
    Readline: typeof import("node:readline/promises").Readline;
    /** Create a promise-based `Interface`. @since 0.0.0-alpha.2 */
    createInterface: typeof import("node:readline/promises").createInterface;
  }

  /**
   * Clear the current line of `stream` in direction `dir`.
   *
   * @param stream Target writable TTY stream.
   * @param dir `-1` (left), `0` (entire line), or `1` (right).
   * @param callback Optional completion callback.
   * @returns `false` if stream backpressure is active, otherwise `true`.
   * @since 0.0.0-alpha.2
   */
  export function clearLine(
    stream: ReadlineOutputStream,
    dir: Direction,
    callback?: () => void,
  ): boolean;

  /**
   * Clear the screen of `stream` from the cursor position downward.
   *
   * @param stream Target writable TTY stream.
   * @param callback Optional completion callback.
   * @returns `false` if stream backpressure is active, otherwise `true`.
   * @since 0.0.0-alpha.2
   */
  export function clearScreenDown(
    stream: ReadlineOutputStream,
    callback?: () => void,
  ): boolean;

  /**
   * Create a new callback-based `readline.Interface`.
   *
   * @param input Readable stream to consume.
   * @param output Optional writable stream.
   * @param completer Optional tab-completion callback.
   * @param terminal Treat streams as TTY when `true`.
   * @returns New `Interface` instance.
   * @since 0.0.0-alpha.2
   */
  export function createInterface(
    input: ReadlineInputStream,
    output?: ReadlineOutputStream,
    completer?: Completer,
    terminal?: boolean,
  ): Interface;
  /**
   * Create a new callback-based `readline.Interface` from `options`.
   *
   * @param options Interface configuration.
   * @returns New `Interface` instance.
   * @since 0.0.0-alpha.2
   */
  export function createInterface(options: ReadLineOptions): Interface;

  /**
   * Move the cursor to column `x` and optional row `y` on `stream`.
   *
   * @param stream Target writable TTY stream.
   * @param x Zero-based column coordinate.
   * @param y Optional zero-based row coordinate.
   * @param callback Optional completion callback.
   * @returns `false` if stream backpressure is active, otherwise `true`.
   * @since 0.0.0-alpha.2
   */
  export function cursorTo(
    stream: ReadlineOutputStream,
    x: number,
    y?: number,
    callback?: () => void,
  ): boolean;

  /**
   * Cause `stream` to emit `"keypress"` events for decoded input sequences.
   *
   * @param stream Readable input stream.
   * @param readlineInterface Optional associated `Interface`.
   * @since 0.0.0-alpha.2
   */
  export function emitKeypressEvents(
    stream: ReadlineInputStream,
    readlineInterface?: Interface,
  ): void;

  /**
   * Move the cursor relative to its current position by `(dx, dy)` on `stream`.
   *
   * @param stream Target writable TTY stream.
   * @param dx Horizontal column delta.
   * @param dy Vertical row delta.
   * @param callback Optional completion callback.
   * @returns `false` if stream backpressure is active, otherwise `true`.
   * @since 0.0.0-alpha.2
   */
  export function moveCursor(
    stream: ReadlineOutputStream,
    dx: number,
    dy: number,
    callback?: () => void,
  ): boolean;

  /**
   * Promise-based readline API (`node:readline/promises`).
   *
   * @since 0.0.0-alpha.2
   */
  export const promises: ReadlinePromisesNamespace;

  /**
   * Default export mirroring `node:readline` named exports.
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    /** `Interface` constructor. @since 0.0.0-alpha.2 */
    Interface: typeof Interface;
    /** Clear line helper. @since 0.0.0-alpha.2 */
    clearLine: typeof clearLine;
    /** Clear screen downward helper. @since 0.0.0-alpha.2 */
    clearScreenDown: typeof clearScreenDown;
    /** Create a `readline.Interface`. @since 0.0.0-alpha.2 */
    createInterface: typeof createInterface;
    /** Move cursor to absolute position. @since 0.0.0-alpha.2 */
    cursorTo: typeof cursorTo;
    /** Enable `"keypress"` events on a stream. @since 0.0.0-alpha.2 */
    emitKeypressEvents: typeof emitKeypressEvents;
    /** Move cursor relatively. @since 0.0.0-alpha.2 */
    moveCursor: typeof moveCursor;
    /** Promise-based readline API (`node:readline/promises`). @since 0.0.0-alpha.2 */
    readonly promises: ReadlinePromisesNamespace;
  };
  /**
   * Default export object providing the `node:readline` API.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
