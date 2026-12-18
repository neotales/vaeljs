/**
 * Node-compatible synchronous and async child process execution without a shell.
 *
 * Available in both `vjs` and native `vjs-lite` runtimes (including async
 * `spawn`, `execFile`, `spawnSync`, and `execFileSync`; not available on `wasm32`).
 * Enabled by default unless `--no-node-compat` is passed.
 *
 * For safety, executables are invoked directly without spawning a shell;
 * passing `shell: true` fails with `ERR_UNSUPPORTED`. On Windows, bare
 * `.bat`/`.cmd` names are refused instead of being executed through
 * `cmd.exe` implicitly (Node CVE-2024-27980 hardening).
 *
 * @example
 * ```ts
 * import { execFile, spawnSync } from "node:child_process";
 *
 * const syncRes = spawnSync("echo", ["hello"], { encoding: "utf8" });
 * console.log(syncRes.status, syncRes.stdout.trim());
 *
 * const { stdout } = await execFile("echo", ["async"], { encoding: "utf8" });
 * console.log(stdout.trim());
 * ```
 *
 * @since 0.0.0-alpha.0
 */
declare module "node:child_process" {
  /**
   * Supported text encodings for child process output.
   *
   * @since 0.0.0-alpha.0
   */
  export type TextEncoding = "utf8" | "utf-8" | "hex" | "base64" | "base64url" | "latin1" | "ascii";

  /**
   * Options controlling working directory, environment, stdin, encoding, and limits.
   *
   * @since 0.0.0-alpha.0
   */
  export interface ChildProcessOptions {
    /**
     * Working directory for the child process (inherits parent cwd when omitted).
     *
     * @since 0.0.0-alpha.0
     */
    cwd?: string;
    /**
     * Environment key/value map for the child process (max 4096 entries).
     *
     * Omitting `env` forwards a snapshot of `process.env`, including runtime
     * overrides and deletions made before the call. Providing `env` replaces
     * that snapshot completely; parent overrides are not merged in.
     *
     * Inherited values are rebuilt from JS strings: POSIX env values that
     * are not valid UTF-8 are lossily replaced (U+FFFD), unlike Node's
     * byte-exact `envp` passthrough (documented limitation).
     *
     * @since 0.0.0-alpha.0
     */
    env?: Record<string, string | undefined>;
    /**
     * Data written to the child process standard input before closing stdin.
     *
     * @since 0.0.0-alpha.0
     */
    input?: string | Uint8Array | ArrayBufferView;
    /**
     * Output encoding for `stdout` and `stderr` (`"buffer"` or `null` returns `Buffer` / `Uint8Array` bytes).
     *
     * @since 0.0.0-alpha.0
     */
    encoding?: TextEncoding | "buffer" | null;
    /**
     * Maximum execution duration in milliseconds before killing and reaping the child process.
     *
     * `0` (like Node) disables the timeout entirely.
     *
     * @since 0.0.0-alpha.0
     */
    timeout?: number;
    /**
     * Abort signal honoured by async `spawn` only (Node ignores it for
     * `spawnSync`/`execFile`/`execFileSync`): a pre-aborted signal fails
     * the spawn with an `AbortError`; a later abort kills the child and
     * emits `error` with `name = "AbortError"`, `code = "ABORT_ERR"`.
     *
     * @since 0.0.0-alpha.2
     */
    signal?: AbortSignal;
    /**
     * Real user ID to run the child as (Unix only). Forwarded to the OS —
     * never silently ignored; a refused privilege drop fails the spawn.
     *
     * @since 0.0.0-alpha.2
     */
    uid?: number;
    /**
     * Real group ID to run the child as (Unix only).
     *
     * @since 0.0.0-alpha.2
     */
    gid?: number;
    /**
     * Supplementary group IDs for the child (Unix only).
     *
     * Auxiliary group switching is unsupported in vaeljs: passing any
     * `groups` value (including an empty array) throws `ERR_UNSUPPORTED`
     * instead of silently inheriting the parent's supplementary groups.
     *
     * @since 0.0.0-alpha.2
     */
    groups?: readonly number[];
    /**
     * `argv[0]` for the child (Unix only).
     *
     * @since 0.0.0-alpha.2
     */
    argv0?: string;
    /**
     * Detached mode: async `spawn` also calls `unref()` on the child.
     *
     * @since 0.0.0-alpha.2
     */
    detached?: boolean;
    /**
     * Accepted for compatibility; VaelJS always kills with SIGKILL on Unix
     * (see `ChildProcess.kill`), so this value does not change the signal.
     *
     * @since 0.0.0-alpha.2
     */
    killSignal?: string | number;
    /**
     * Maximum bytes captured per output stream (`stdout` and `stderr`, default 10 MiB).
     *
     * @since 0.0.0-alpha.0
     */
    maxBuffer?: number;
    /**
     * Standard-stream wiring. A string applies to stdin, stdout, and stderr.
     * A 3-element array is `[stdin, stdout, stderr]`. `null` and `undefined`
     * slots mean `"pipe"`.
     *
     * `"ipc"`, `"overlapped"`, numeric file descriptors, stream objects, and
     * arrays longer than 3 throw `ERR_UNSUPPORTED`.
     *
     * Piped `spawn` streams are capped at `maxBuffer` (default 10 MiB, hard max
     * 64 MiB) on both `vjs` and `vjs-lite`. `"inherit"` is uncapped because it
     * is the parent's stdio. Not available on `wasm32`.
     *
     * @since 0.0.0-alpha.12
     */
    stdio?: StdioOption | readonly [StdioSlot?, StdioSlot?, StdioSlot?];
  }

  /**
   * One `stdio` mode accepted by `spawn` and the synchronous helpers.
   *
   * @since 0.0.0-alpha.12
   */
  export type StdioOption = "pipe" | "inherit" | "ignore";

  /**
   * One slot of a 3-element `stdio` array. `null` and `undefined` mean `"pipe"`.
   *
   * @since 0.0.0-alpha.12
   */
  export type StdioSlot = StdioOption | null | undefined;

  /**
   * Result returned by `spawnSync`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface SpawnSyncReturns<T = Uint8Array | string | null> {
    /**
     * Process exit code, or `null` if terminated by a signal or spawn failed.
     *
     * @since 0.0.0-alpha.0
     */
    status: number | null;
    /**
     * Signal name (such as `"SIGKILL"`) if terminated by a signal, otherwise `null`.
     *
     * @since 0.0.0-alpha.0
     */
    signal: string | null;
    /**
     * Captured standard output, or `null` when that stdio slot is not `"pipe"`
     * (`"ignore"` or `"inherit"`, including a non-pipe slot in a 3-element array).
     *
     * Decoded string or `Buffer` bytes depending on `options.encoding` when the slot is `"pipe"`.
     *
     * @since 0.0.0-alpha.0
     */
    stdout: T;
    /**
     * Captured standard error, or `null` when that stdio slot is not `"pipe"`.
     *
     * Decoded string or `Buffer` bytes depending on `options.encoding` when the slot is `"pipe"`.
     *
     * @since 0.0.0-alpha.0
     */
    stderr: T;
    /**
     * Error object populated when spawning failed or the child process timed out.
     *
     * @since 0.0.0-alpha.0
     */
    error?: Error;
    /**
     * `true` when the child exceeded `options.timeout` and was terminated.
     *
     * @since 0.0.0-alpha.0
     */
    timedOut: boolean;
    /**
     * OS process id of the spawned child, or `undefined` when the spawn
     * failed before a process existed.
     *
     * @since 0.0.0-alpha.2
     */
    pid: number | undefined;
    /**
     * `[null, stdout, stderr]` (mirrors Node's `output` slot layout).
     *
     * @since 0.0.0-alpha.2
     */
    output: [null, T, T];
  }

  /**
   * Synchronously spawn `command` when every stdio slot is `"ignore"` or `"inherit"`.
   *
   * `stdout` and `stderr` are `null` because those slots are not pipes. A mixed
   * 3-element array can still return `null` for the non-pipe slot; see
   * `SpawnSyncReturns`.
   *
   * @param command Executable name or path.
   * @param args Argument list passed to `command`.
   * @param options Execution options whose `stdio` is `"ignore"` or `"inherit"`.
   * @returns Captured status with `stdout` and `stderr` set to `null`.
   * @example
   * ```ts
   * import { spawnSync } from "node:child_process";
   *
   * const res = spawnSync("echo", ["hidden"], { stdio: "ignore", encoding: "utf8" });
   * console.log(res.status, res.stdout, res.stderr);
   * ```
   * @since 0.0.0-alpha.12
   */
  export function spawnSync(
    command: string,
    args: readonly string[] | undefined,
    options: ChildProcessOptions & { stdio: "ignore" | "inherit" },
  ): SpawnSyncReturns<null>;
  /**
   * Synchronously spawn `command` with non-pipe `stdio` and no explicit args array.
   *
   * @param command Executable name or path.
   * @param options Execution options whose `stdio` is `"ignore"` or `"inherit"`.
   * @returns Captured status with `stdout` and `stderr` set to `null`.
   * @since 0.0.0-alpha.12
   */
  export function spawnSync(
    command: string,
    options: ChildProcessOptions & { stdio: "ignore" | "inherit" },
  ): SpawnSyncReturns<null>;
  /**
   * Synchronously spawn `command` returning raw `Uint8Array` stdout/stderr.
   *
   * Executes `command` directly without a shell (max 4096 `args`). Non-zero exit
   * codes do not throw; inspect `status` and `error` on the returned object.
   *
   * @param command Executable name or path.
   * @param args Argument list passed to `command` (max 4096 entries).
   * @param options Execution options with binary output (`encoding: "buffer" | null` or omitted).
   * @returns Captured exit status, signal, `stdout`, `stderr`, optional `error`, and `timedOut` flag.
   * @throws {TypeError} when arguments or options have invalid types, or `encoding` is unknown (`ERR_UNKNOWN_ENCODING`).
   * @throws {RangeError} when `args`/`env` limits are exceeded or `timeout`/`maxBuffer` is invalid.
   * @throws {Error} with `code = "ERR_UNSUPPORTED"` if `shell` is enabled in `options`.
   * @example
   * ```ts
   * import { Buffer } from "node:buffer";
   * import { spawnSync } from "node:child_process";
   *
   * const res = spawnSync("echo", ["raw-bytes"]);
   * console.log(Buffer.from(res.stdout).toString("utf8").trim());
   * ```
   * @example
   * ```ts
   * import { spawnSync } from "node:child_process";
   *
   * const res = spawnSync("echo", ["hello"], { encoding: "utf8" });
   * console.log(res.status, res.stdout.trim());
   * ```
   * @example
   * ```ts
   * import { spawnSync } from "node:child_process";
   *
   * const res = spawnSync("pwd", { encoding: "utf8" });
   * console.log(res.stdout);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function spawnSync(command: string, args?: readonly string[], options?: ChildProcessOptions & { encoding?: "buffer" | null }): SpawnSyncReturns<Uint8Array>;
  /**
   * Synchronously spawn `command` returning string-decoded stdout/stderr.
   *
   * @param command Executable name or path.
   * @param args Argument list passed to `command` (max 4096 entries), or `undefined`.
   * @param options Execution options specifying a `TextEncoding` for `stdout` and `stderr`.
   * @returns Captured exit status, signal, string `stdout`, string `stderr`, optional `error`, and `timedOut` flag.
   * @throws {TypeError} when arguments or options have invalid types, or `encoding` is unknown (`ERR_UNKNOWN_ENCODING`).
   * @throws {RangeError} when `args`/`env` limits are exceeded or `timeout`/`maxBuffer` is invalid.
   * @throws {Error} with `code = "ERR_UNSUPPORTED"` if `shell` is enabled in `options`.
   * @since 0.0.0-alpha.0
   */
  export function spawnSync(command: string, args: readonly string[] | undefined, options: ChildProcessOptions & { encoding: TextEncoding }): SpawnSyncReturns<string>;
  /**
   * Synchronously spawn `command` with options.
   *
   * @param command Executable name or path.
   * @param options Execution options without an explicit `args` array.
   * @returns Captured exit status, signal, `stdout`, `stderr`, optional `error`, and `timedOut` flag.
   * @throws {TypeError} when arguments or options have invalid types, or `encoding` is unknown (`ERR_UNKNOWN_ENCODING`).
   * @throws {RangeError} when `env` limits are exceeded or `timeout`/`maxBuffer` is invalid.
   * @throws {Error} with `code = "ERR_UNSUPPORTED"` if `shell` is enabled in `options`.
   * @since 0.0.0-alpha.0
   */
  export function spawnSync(command: string, options?: ChildProcessOptions): SpawnSyncReturns<Uint8Array | string>;

  /**
   * Synchronously execute `file` returning raw `Uint8Array` stdout.
   *
   * Unlike `spawnSync`, throws an `Error` (with `status`, `signal`, `stdout`,
   * `stderr`, `timedOut`, and `code`) if the process fails to spawn, times out,
   * or exits with a non-zero status.
   *
   * @param file Executable name or path.
   * @param args Argument list passed to `file` (max 4096 entries).
   * @param options Execution options with binary output.
   * @returns Captured `stdout` bytes.
   * @throws {TypeError} when arguments or options have invalid types, or `encoding` is unknown (`ERR_UNKNOWN_ENCODING`).
   * @throws {RangeError} when `args`/`env` limits are exceeded or `timeout`/`maxBuffer` is invalid.
   * @throws {Error} on non-zero exit, signal termination, timeout (`ETIMEDOUT`), spawn failure (`ENOENT`, `EACCES`, `EIO`), or `ERR_UNSUPPORTED` if `shell` is enabled.
   * @example
   * ```ts
   * import { execFileSync } from "node:child_process";
   *
   * const out = execFileSync("echo", ["hello"], { encoding: "utf8" });
   * console.log(out.trim());
   * ```
   * @example
   * ```ts
   * import { execFileSync } from "node:child_process";
   *
   * const bytes = execFileSync("echo", ["raw"]);
   * console.log(bytes.byteLength);
   * ```
   * @example
   * ```ts
   * import { execFileSync } from "node:child_process";
   *
   * const pwd = execFileSync("pwd", { encoding: "utf8" });
   * console.log(pwd);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function execFileSync(file: string, args?: readonly string[], options?: ChildProcessOptions & { encoding?: "buffer" | null }): Uint8Array;
  /**
   * Synchronously execute `file` returning string-decoded stdout.
   *
   * @param file Executable name or path.
   * @param args Argument list passed to `file` (max 4096 entries), or `undefined`.
   * @param options Execution options specifying a `TextEncoding` for `stdout`.
   * @returns Decoded `stdout` string.
   * @throws {TypeError} when arguments or options have invalid types, or `encoding` is unknown (`ERR_UNKNOWN_ENCODING`).
   * @throws {RangeError} when `args`/`env` limits are exceeded or `timeout`/`maxBuffer` is invalid.
   * @throws {Error} on non-zero exit, signal termination, timeout (`ETIMEDOUT`), spawn failure (`ENOENT`, `EACCES`, `EIO`), or `ERR_UNSUPPORTED` if `shell` is enabled.
   * @since 0.0.0-alpha.0
   */
  export function execFileSync(file: string, args: readonly string[] | undefined, options: ChildProcessOptions & { encoding: TextEncoding }): string;
  /**
   * Synchronously execute `file` with options.
   *
   * @param file Executable name or path.
   * @param options Execution options without an explicit `args` array.
   * @returns Captured `stdout` as `Uint8Array` or decoded `string`.
   * @throws {TypeError} when arguments or options have invalid types, or `encoding` is unknown (`ERR_UNKNOWN_ENCODING`).
   * @throws {RangeError} when `env` limits are exceeded or `timeout`/`maxBuffer` is invalid.
   * @throws {Error} on non-zero exit, signal termination, timeout (`ETIMEDOUT`), spawn failure (`ENOENT`, `EACCES`, `EIO`), or `ERR_UNSUPPORTED` if `shell` is enabled.
   * @since 0.0.0-alpha.0
   */
  export function execFileSync(file: string, options?: ChildProcessOptions): Uint8Array | string;

  /**
   * Executes `file` asynchronously without spawning a shell.
   *
   * Resolves to `{ stdout, stderr }` when called without a callback, or invokes
   * `callback(err, stdout, stderr)` when a trailing callback is provided.
   * Unlike Node.js, it does not return a `ChildProcess` handle. Use `spawn()`
   * when you need writable stdin.
   * Available in both `vjs` and native `vjs-lite` runtimes (not available on
   * `wasm32`).
   *
   * @param file Executable name or path.
   * @param options Execution options.
   * @returns Promise resolving to `{ stdout, stderr }`, or rejecting on spawn failure, timeout, or non-zero exit.
   * @throws {TypeError} synchronously when `file` or `options` have invalid types, or `encoding` is unknown (`ERR_UNKNOWN_ENCODING`).
   * @throws {RangeError} synchronously when `env` limits are exceeded or `timeout`/`maxBuffer` is invalid.
   * @throws {Error} synchronously with `code = "ERR_UNSUPPORTED"` if `shell` is enabled; rejects asynchronously on non-zero exit, timeout (`ETIMEDOUT`), or spawn failure (`ENOENT`, `EACCES`, `EIO`).
   * @example
   * ```ts
   * import { Buffer } from "node:buffer";
   * import { execFile } from "node:child_process";
   *
   * const { stdout } = await execFile("echo", ["hello"], { encoding: "utf8" });
   * console.log(
   *   typeof stdout === "string"
   *     ? stdout.trim()
   *     : Buffer.from(stdout).toString("utf8").trim(),
   * );
   * ```
   * @example
   * ```ts
   * import { execFile } from "node:child_process";
   *
   * const { stdout } = await execFile("pwd", { encoding: "utf8" });
   * console.log(stdout);
   * ```
   * @example
   * ```ts
   * import { execFile } from "node:child_process";
   *
   * execFile("echo", ["cb"], { encoding: "utf8" }, (err, stdout) => {
   *   if (!err) console.log(stdout);
   * });
   * ```
   * @since 0.0.0-alpha.0
   */
  export function execFile(file: string, options?: ChildProcessOptions): Promise<{ stdout: Uint8Array | string; stderr: Uint8Array | string }>;
  /**
   * Execute `file` asynchronously with `args` and optional `options`, returning a `Promise`.
   *
   * @param file Executable name or path.
   * @param args Argument list passed to `file` (max 4096 entries).
   * @param options Execution options.
   * @returns Promise resolving to `{ stdout, stderr }`, or rejecting on spawn failure, timeout, or non-zero exit.
   * @throws {TypeError} synchronously when arguments or options have invalid types, or `encoding` is unknown (`ERR_UNKNOWN_ENCODING`).
   * @throws {RangeError} synchronously when `args`/`env` limits are exceeded or `timeout`/`maxBuffer` is invalid.
   * @throws {Error} synchronously with `code = "ERR_UNSUPPORTED"` if `shell` is enabled; rejects asynchronously on non-zero exit, timeout (`ETIMEDOUT`), or spawn failure (`ENOENT`, `EACCES`, `EIO`).
   * @since 0.0.0-alpha.0
   */
  export function execFile(file: string, args?: readonly string[], options?: ChildProcessOptions): Promise<{ stdout: Uint8Array | string; stderr: Uint8Array | string }>;
  /**
   * Execute `file` asynchronously and invoke `callback(error, stdout, stderr)`.
   *
   * @param file Executable name or path.
   * @param callback Node-style callback invoked with `(error, stdout, stderr)` upon completion.
   * @throws {TypeError} synchronously when `file` is not a string.
   * @since 0.0.0-alpha.0
   */
  export function execFile(
    file: string,
    callback: (error: Error | null, stdout: Uint8Array | string, stderr: Uint8Array | string) => void,
  ): void;
  /**
   * Execute `file` asynchronously with `args` and invoke `callback(error, stdout, stderr)`.
   *
   * @param file Executable name or path.
   * @param args Argument list passed to `file` (max 4096 entries).
   * @param callback Node-style callback invoked with `(error, stdout, stderr)` upon completion.
   * @throws {TypeError} synchronously when `file` or `args` have invalid types.
   * @throws {RangeError} synchronously when `args` exceeds 4096 entries.
   * @since 0.0.0-alpha.0
   */
  export function execFile(
    file: string,
    args: readonly string[],
    callback: (error: Error | null, stdout: Uint8Array | string, stderr: Uint8Array | string) => void,
  ): void;
  /**
   * Execute `file` asynchronously with `args` and `options`, invoking `callback(error, stdout, stderr)`.
   *
   * @param file Executable name or path.
   * @param args Argument list passed to `file` (max 4096 entries).
   * @param options Execution options.
   * @param callback Node-style callback invoked with `(error, stdout, stderr)` upon completion.
   * @throws {TypeError} synchronously when arguments or options have invalid types, or `encoding` is unknown (`ERR_UNKNOWN_ENCODING`).
   * @throws {RangeError} synchronously when `args`/`env` limits are exceeded or `timeout`/`maxBuffer` is invalid.
   * @throws {Error} synchronously with `code = "ERR_UNSUPPORTED"` if `shell` is enabled.
   * @since 0.0.0-alpha.0
   */
  export function execFile(
    file: string,
    args: readonly string[],
    options: ChildProcessOptions,
    callback: (error: Error | null, stdout: Uint8Array | string, stderr: Uint8Array | string) => void,
  ): void;

  /**
   * Streaming child handle returned by `spawn`.
   *
   * Extends `EventEmitter`. `.kill()` is SIGKILL on Unix (`Child::kill`), not
   * Node's default SIGTERM. Piped stdout and stderr are capped (default 10 MiB);
   * exceeding the cap emits `'error'` with `ERR_CHILD_PROCESS_STDIO_MAXBUFFER`
   * and kills the child. Available on `vjs` and native `vjs-lite`, not `wasm32`.
   *
   * @since 0.0.0-alpha.12
   */
  export class ChildProcess {
    /**
     * Create a child handle. User code should call `spawn` instead.
     *
     * @param file Executable path recorded as `spawnfile`.
     * @param args Arguments recorded in `spawnargs`.
     * @example
     * ```ts
     * import { spawn } from "node:child_process";
     * import process from "node:process";
     *
     * const child = spawn(process.execPath, ["script.js"], { stdio: "ignore" });
     * child.on("exit", (code) => console.log(code));
     * ```
     * @since 0.0.0-alpha.12
     */
    constructor(file: string, args: readonly string[]);
    /** OS process id after a successful spawn, otherwise `undefined`. @since 0.0.0-alpha.12 */
    pid: number | undefined;
    /** Writable stdin when stdio is `"pipe"`, otherwise `null`. @since 0.0.0-alpha.12 */
    stdin: import("node:stream").Writable | null;
    /** Readable stdout when stdio is `"pipe"`, otherwise `null`. @since 0.0.0-alpha.12 */
    stdout: import("node:stream").Readable | null;
    /** Readable stderr when stdio is `"pipe"`, otherwise `null`. @since 0.0.0-alpha.12 */
    stderr: import("node:stream").Readable | null;
    /** `[stdin, stdout, stderr]`. @since 0.0.0-alpha.12 */
    stdio: [
      import("node:stream").Writable | null,
      import("node:stream").Readable | null,
      import("node:stream").Readable | null,
    ];
    /** `true` after a successful `.kill()`. @since 0.0.0-alpha.12 */
    killed: boolean;
    /** Exit code, or `null` when signaled or not yet exited. @since 0.0.0-alpha.12 */
    exitCode: number | null;
    /** Signal name such as `"SIGKILL"`, or `null`. @since 0.0.0-alpha.12 */
    signalCode: string | null;
    /** Executable path passed to `spawn`. @since 0.0.0-alpha.12 */
    spawnfile: string;
    /** `[spawnfile, ...args]`. @since 0.0.0-alpha.12 */
    spawnargs: string[];
    /**
     * Terminate the child.
     *
     * Unix sends `SIGKILL` (`Child::kill`), not Node's default `SIGTERM`. Windows
     * calls `TerminateProcess`. The `signal` argument is accepted and ignored.
     * After a successful kill, `signalCode` is `"SIGKILL"` on Unix and `null` on
     * Windows.
     *
     * @param signal Ignored. VaelJS always uses Unix `SIGKILL` / Windows `TerminateProcess`.
     * @returns `true` when a kill was requested, otherwise `false`.
     * @example
     * ```ts
     * import { spawn } from "node:child_process";
     * import process from "node:process";
     *
     * const child = spawn(process.execPath, ["sleep.js"], { stdio: "ignore" });
     * const killed = child.kill();
     * console.log(killed, child.killed);
     * ```
     * @since 0.0.0-alpha.12
     */
    kill(signal?: string): boolean;
    /**
     * Keep the event loop alive while this child is running.
     *
     * @example
     * ```ts
     * import { spawn } from "node:child_process";
     * import process from "node:process";
     *
     * const child = spawn(process.execPath, ["script.js"], { stdio: "ignore" });
     * child.ref();
     * ```
     * @since 0.0.0-alpha.12
     */
    ref(): void;
    /**
     * Allow the event loop to exit while this child is still running.
     *
     * @example
     * ```ts
     * import { spawn } from "node:child_process";
     * import process from "node:process";
     *
     * const child = spawn(process.execPath, ["script.js"], { stdio: "ignore" });
     * child.unref();
     * ```
     * @since 0.0.0-alpha.12
     */
    unref(): void;
    /**
     * Send a message over the IPC channel. IPC is not implemented in
     * VaelJS, so this always throws `ERR_UNSUPPORTED`.
     *
     * @throws {Error} with `code = "ERR_UNSUPPORTED"` always.
     * @example
     * ```ts
     * import { spawn } from "node:child_process";
     *
     * const child = spawn("echo", { stdio: "ignore" });
     * try {
     *   child.send({ hello: "world" });
     * } catch (err) {
     *   console.log((err as { code?: string }).code); // "ERR_UNSUPPORTED"
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    send(message: unknown, sendHandle?: unknown, options?: unknown, callback?: (error: Error | null) => void): boolean;
    /**
     * Register a listener for `'spawn'`, `'exit'`, `'close'`, `'error'`, or any other event.
     *
     * `'exit'` and `'close'` receive `(code, signal)`. `'error'` receives an `Error`.
     * `'close'` fires only after piped stdio has emitted `'end'`.
     *
     * @example
     * ```ts
     * import { spawn } from "node:child_process";
     * import process from "node:process";
     *
     * const child = spawn(process.execPath, ["script.js"], { stdio: "ignore" });
     * child.on("spawn", () => console.log(child.pid));
     * child.on("exit", (code, signal) => console.log(code, signal));
     * child.on("close", (code, signal) => console.log(code, signal));
     * child.on("error", (err) => console.error(err));
     * ```
     * @since 0.0.0-alpha.12
     */
    on(event: "spawn", listener: () => void): this;
    /** Register a listener for `'exit'`. @since 0.0.0-alpha.12 */
    on(event: "exit", listener: (code: number | null, signal: string | null) => void): this;
    /** Register a listener for `'close'`. @since 0.0.0-alpha.12 */
    on(event: "close", listener: (code: number | null, signal: string | null) => void): this;
    /** Register a listener for `'error'`. @since 0.0.0-alpha.12 */
    on(event: "error", listener: (err: Error) => void): this;
    /** Register a listener for any event name. @since 0.0.0-alpha.12 */
    on(event: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register a one-time listener for `'spawn'`, `'exit'`, `'close'`, `'error'`, or any other event.
     *
     * @example
     * ```ts
     * import { spawn } from "node:child_process";
     * import process from "node:process";
     *
     * const child = spawn(process.execPath, ["script.js"], { stdio: "ignore" });
     * child.once("close", (code, signal) => console.log(code, signal));
     * ```
     * @since 0.0.0-alpha.12
     */
    once(event: "spawn", listener: () => void): this;
    /** Register a one-time `'exit'` listener. @since 0.0.0-alpha.12 */
    once(event: "exit", listener: (code: number | null, signal: string | null) => void): this;
    /** Register a one-time `'close'` listener. @since 0.0.0-alpha.12 */
    once(event: "close", listener: (code: number | null, signal: string | null) => void): this;
    /** Register a one-time `'error'` listener. @since 0.0.0-alpha.12 */
    once(event: "error", listener: (err: Error) => void): this;
    /** Register a one-time listener for any event name. @since 0.0.0-alpha.12 */
    once(event: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove a listener for `'spawn'`, `'exit'`, `'close'`, `'error'`, or any other event.
     *
     * @example
     * ```ts
     * import { spawn } from "node:child_process";
     * import process from "node:process";
     *
     * const child = spawn(process.execPath, ["script.js"], { stdio: "ignore" });
     * const onExit = (code: number | null, signal: string | null) => console.log(code, signal);
     * child.on("exit", onExit).off("exit", onExit);
     * ```
     * @since 0.0.0-alpha.12
     */
    off(event: "spawn", listener: () => void): this;
    /** Remove an `'exit'` listener. @since 0.0.0-alpha.12 */
    off(event: "exit", listener: (code: number | null, signal: string | null) => void): this;
    /** Remove a `'close'` listener. @since 0.0.0-alpha.12 */
    off(event: "close", listener: (code: number | null, signal: string | null) => void): this;
    /** Remove an `'error'` listener. @since 0.0.0-alpha.12 */
    off(event: "error", listener: (err: Error) => void): this;
    /** Remove a listener for any event name. @since 0.0.0-alpha.12 */
    off(event: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register a listener. Alias of `on`.
     *
     * @example
     * ```ts
     * import { spawn } from "node:child_process";
     * import process from "node:process";
     *
     * const child = spawn(process.execPath, ["script.js"], { stdio: "ignore" });
     * child.addListener("spawn", () => console.log("spawned"));
     * ```
     * @since 0.0.0-alpha.12
     */
    addListener(event: "spawn", listener: () => void): this;
    /** Register an `'exit'` listener. @since 0.0.0-alpha.12 */
    addListener(event: "exit", listener: (code: number | null, signal: string | null) => void): this;
    /** Register a `'close'` listener. @since 0.0.0-alpha.12 */
    addListener(event: "close", listener: (code: number | null, signal: string | null) => void): this;
    /** Register an `'error'` listener. @since 0.0.0-alpha.12 */
    addListener(event: "error", listener: (err: Error) => void): this;
    /** Register a listener for any event name. @since 0.0.0-alpha.12 */
    addListener(event: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove a listener. Alias of `off`.
     *
     * @example
     * ```ts
     * import { spawn } from "node:child_process";
     * import process from "node:process";
     *
     * const child = spawn(process.execPath, ["script.js"], { stdio: "ignore" });
     * const onError = (err: Error) => console.error(err);
     * child.addListener("error", onError).removeListener("error", onError);
     * ```
     * @since 0.0.0-alpha.12
     */
    removeListener(event: "spawn", listener: () => void): this;
    /** Remove an `'exit'` listener. @since 0.0.0-alpha.12 */
    removeListener(event: "exit", listener: (code: number | null, signal: string | null) => void): this;
    /** Remove a `'close'` listener. @since 0.0.0-alpha.12 */
    removeListener(event: "close", listener: (code: number | null, signal: string | null) => void): this;
    /** Remove an `'error'` listener. @since 0.0.0-alpha.12 */
    removeListener(event: "error", listener: (err: Error) => void): this;
    /** Remove a listener for any event name. @since 0.0.0-alpha.12 */
    removeListener(event: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove every listener, or every listener for one event.
     *
     * @example
     * ```ts
     * import { spawn } from "node:child_process";
     * import process from "node:process";
     *
     * const child = spawn(process.execPath, ["script.js"], { stdio: "ignore" });
     * child.on("exit", () => {});
     * child.removeAllListeners("exit");
     * ```
     * @since 0.0.0-alpha.12
     */
    removeAllListeners(event?: "spawn" | "exit" | "close" | "error" | string | symbol): this;
    /**
     * Synchronously emit `'spawn'`, `'exit'`, `'close'`, `'error'`, or any other event.
     *
     * @example
     * ```ts
     * import { ChildProcess } from "node:child_process";
     *
     * const child = new ChildProcess("echo", ["hi"]);
     * child.on("error", (err) => console.error(err.message));
     * child.emit("error", new Error("spawn failed"));
     * ```
     * @since 0.0.0-alpha.12
     */
    emit(event: "spawn"): boolean;
    /** Emit `'exit'`. @since 0.0.0-alpha.12 */
    emit(event: "exit", code: number | null, signal: string | null): boolean;
    /** Emit `'close'`. @since 0.0.0-alpha.12 */
    emit(event: "close", code: number | null, signal: string | null): boolean;
    /** Emit `'error'`. @since 0.0.0-alpha.12 */
    emit(event: "error", err: Error): boolean;
    /** Emit any event name. @since 0.0.0-alpha.12 */
    emit(event: string | symbol, ...args: any[]): boolean;
    /**
     * Return listeners registered for an event.
     *
     * @example
     * ```ts
     * import { spawn } from "node:child_process";
     * import process from "node:process";
     *
     * const child = spawn(process.execPath, ["script.js"], { stdio: "ignore" });
     * child.on("close", () => {});
     * console.log(child.listeners("close").length);
     * ```
     * @since 0.0.0-alpha.12
     */
    listeners(event: "spawn" | "exit" | "close" | "error" | string | symbol): Array<(...args: any[]) => void>;
    /**
     * Return how many listeners are registered for an event.
     *
     * @example
     * ```ts
     * import { spawn } from "node:child_process";
     * import process from "node:process";
     *
     * const child = spawn(process.execPath, ["script.js"], { stdio: "ignore" });
     * child.on("error", () => {});
     * console.log(child.listenerCount("error"));
     * ```
     * @since 0.0.0-alpha.12
     */
    listenerCount(event: "spawn" | "exit" | "close" | "error" | string | symbol): number;
  }

  /**
   * Spawn `command` without a shell and return a streaming `ChildProcess`.
   *
   * Invalid `shell`, `stdio`, or argument types throw synchronously
   * (`ERR_UNSUPPORTED` for shell and unsupported stdio). A missing executable
   * does not throw: the returned child emits `'error'` asynchronously with
   * `code = "ENOENT"`. `'close'` fires only after the process has exited and
   * every piped stdio stream has ended, including when `maxBuffer` is exceeded.
   *
   * At most 256 child processes may be active at once. A further `spawn` does
   * not throw: the returned child emits `'error'` with `code = "EMFILE"`.
   *
   * `options.timeout`, when set, kills the child when the deadline elapses
   * (Unix `SIGKILL`, Windows `TerminateProcess`). `.kill()` is the same signal.
   * Piped streams are capped at `maxBuffer` (default 10 MiB). `"inherit"` is
   * uncapped. Available on `vjs` and native `vjs-lite`, not on `wasm32`.
   *
   * @param command Executable name or path.
   * @param args Argument list, or options when the second argument is an object.
   * @param options Spawn options, including `stdio` and `env`.
   * @returns A `ChildProcess` handle. Listen for `'spawn'`, `'error'`, `'exit'`, and `'close'`.
   * @throws {TypeError} synchronously when arguments or options have invalid types.
   * @throws {RangeError} synchronously when `args`/`env` limits are exceeded or `timeout`/`maxBuffer` is invalid.
   * @throws {Error} synchronously with `code = "ERR_UNSUPPORTED"` when `shell` is truthy, `stdio` is `"ipc"` or `"overlapped"`, the array is longer than 3, or a slot is a numeric fd or stream object.
   * @example
   * ```ts
   * import { spawn } from "node:child_process";
   * import process from "node:process";
   *
   * const child = spawn(process.execPath, ["script.js"], {
   *   stdio: "inherit",
   *   env: { ...process.env, FOO: "1" },
   * });
   * child.on("exit", (code) => console.log(code));
   * ```
   * @since 0.0.0-alpha.12
   */
  export function spawn(command: string, args?: readonly string[], options?: ChildProcessOptions): ChildProcess;
  /**
   * Spawn `command` with options and no explicit args array.
   *
   * @param command Executable name or path.
   * @param options Spawn options.
   * @returns A streaming `ChildProcess`.
   * @throws {TypeError} synchronously when `options` is not an object.
   * @throws {Error} synchronously with `code = "ERR_UNSUPPORTED"` when `shell` or `stdio` is unsupported.
   * @example
   * ```ts
   * import { spawn } from "node:child_process";
   *
   * const child = spawn("echo", { stdio: "ignore" });
   * child.on("exit", (code) => console.log(code));
   * ```
   * @since 0.0.0-alpha.12
   */
  export function spawn(command: string, options?: ChildProcessOptions): ChildProcess;

  /**
   * Synchronously execute a shell command string (disabled by VaelJS security policy).
   *
   * Validates `command` and `options` using the shared `node:child_process`
   * policy checks (`cwd`, `env`, `timeout`, `maxBuffer <= 64 MiB`, `encoding`,
   * `stdio`, and `shell`), then rejects shell execution with `ERR_UNSUPPORTED`.
   *
   * @param command Command string.
   * @param options Execution options.
   * @throws {TypeError} when arguments or options have invalid types.
   * @throws {RangeError} when limits (`maxBuffer`, `timeout`, `env`) are exceeded.
   * @throws {Error} with `code = "ERR_UNSUPPORTED"` because shell execution is disabled in VaelJS.
   * @example
   * ```ts
   * import { execSync } from "node:child_process";
   *
   * try {
   *   execSync("echo hi");
   * } catch (err) {
   *   console.log((err as { code?: string }).code); // "ERR_UNSUPPORTED"
   * }
   * ```
   * @since 0.0.0-alpha.14
   */
  export function execSync(command: string, options?: ChildProcessOptions): never;

  /**
   * Execute a shell command string (disabled by VaelJS security policy).
   *
   * Validates `command`, `options`, and `callback` using the shared
   * `node:child_process` policy checks, then rejects shell execution with
   * `ERR_UNSUPPORTED`. Not available on `wasm32`.
   *
   * @param command Command string.
   * @param optionsOrCallback Execution options object or completion callback.
   * @param callback Completion callback when `optionsOrCallback` is options.
   * @throws {TypeError} when arguments or options have invalid types.
   * @throws {RangeError} when limits (`maxBuffer`, `timeout`, `env`) are exceeded.
   * @throws {Error} with `code = "ERR_UNSUPPORTED"` because shell execution is disabled in VaelJS.
   * @example
   * ```ts
   * import { exec } from "node:child_process";
   *
   * try {
   *   exec("echo hi");
   * } catch (err) {
   *   console.log((err as { code?: string }).code); // "ERR_UNSUPPORTED"
   * }
   * ```
   * @since 0.0.0-alpha.14
   */
  export function exec(
    command: string,
    optionsOrCallback?: ChildProcessOptions | ((error: Error | null, stdout: Uint8Array | string | null, stderr: Uint8Array | string | null) => void),
    callback?: (error: Error | null, stdout: Uint8Array | string | null, stderr: Uint8Array | string | null) => void,
  ): never;

  /**
   * Fork a Node.js child process with an IPC channel (not implemented).
   *
   * VaelJS has no IPC transport, so this always throws `ERR_UNSUPPORTED`
   * with a clear diagnostic instead of failing as an undefined export.
   *
   * @param modulePath Path to the module to run in the child.
   * @param args Argument list passed to the child.
   * @param options Fork options (only validated before the throw).
   * @throws {Error} with `code = "ERR_UNSUPPORTED"` always.
   * @example
   * ```ts
   * import { fork } from "node:child_process";
   *
   * try {
   *   fork("worker.mjs");
   * } catch (err) {
   *   console.log((err as { code?: string }).code); // "ERR_UNSUPPORTED"
   * }
   * ```
   * @since 0.0.0-alpha.2
   */
  export function fork(modulePath: string, args?: readonly string[], options?: ChildProcessOptions): never;

  /**
   * Default export mirroring `node:child_process` named exports.
   *
   * @since 0.0.0-alpha.0
   */
  const _default: {
    /** Synchronously spawn a child process. @since 0.0.0-alpha.0 */
    spawnSync: typeof spawnSync;
    /** Synchronously execute a file and return stdout. @since 0.0.0-alpha.0 */
    execFileSync: typeof execFileSync;
    /** Synchronously execute a shell command (disabled with `ERR_UNSUPPORTED`). @since 0.0.0-alpha.14 */
    execSync: typeof execSync;
    /** Execute a shell command (disabled with `ERR_UNSUPPORTED`). @since 0.0.0-alpha.14 */
    exec: typeof exec;
    /** Asynchronously execute a file and return stdout/stderr. @since 0.0.0-alpha.0 */
    execFile: typeof execFile;
    /** Streaming spawn. @since 0.0.0-alpha.12 */
    spawn: typeof spawn;
    /** Streaming child class. @since 0.0.0-alpha.12 */
    ChildProcess: typeof ChildProcess;
    /** Fork with IPC (always throws `ERR_UNSUPPORTED`). @since 0.0.0-alpha.2 */
    fork: typeof fork;
  };
  /**
   * Default export object providing `{ spawnSync, execFileSync, execFile }`.
   *
   * @since 0.0.0-alpha.0
   */
  export default _default;
}
