/**
 * Argv-only subprocess execution, PATH executable lookup, and OS advisory file
 * locking.
 *
 * Available in both `vjs` (`vaeljs`) and native `vjs-lite` (`vaeljs-lite`)
 * with both async and `*Sync` APIs (`exec`, `execSync`, `run`, `runSync`,
 * `spawn`, `splitArgs`, `which`, `whichSync`, `whichAll`, `whichAllSync`, `lockFile`,
 * `lockFileSync`, `cmd`, `Command`, `ChildProcess`, `Output`, `CommandError`,
 * `NotFoundOnPathError`, `FileLock`); not available on `wasm32`.
 *
 * Never invokes a shell (`sh -c` or `cmd.exe /c`). All program names,
 * arguments, working directories, and environment entries are validated against
 * NUL bytes and invalid structure before spawning.
 *
 * @breaking Pre-`0.1.0` behavior change: a string program with no explicit
 * `args` array (for `Command` / `cmd` / `exec` / `execSync` / `run` /
 * `runSync` / `spawn`) is split quote-aware into `[program, ...args]` with
 * zero shell evaluation — the program string is **not** taken as one literal
 * executable path. To run a literal executable path containing spaces, pass
 * it as a one-element argv array (`exec(["/path with spaces/tool"])`) or as
 * the program with an explicit (possibly empty) args array
 * (`exec("/path with spaces/tool", [])`); both forms keep argv literal.
 *
 * @example
 * ```ts
 * import { cmd, exec, execSync, lockFileSync, splitArgs, whichSync } from "vael:exec";
 *
 * const output2 = await exec("git config --list");
 * console.log(output2.lines());
 *
 * const sh = whichSync("sh");
 * if (sh !== null) {
 *   const out = execSync([sh, "-c", "echo hello"]).validate();
 *   console.log(out.text().trim());
 * }
 *
 * const asyncOut = await exec(cmd("echo").arg("world"));
 * console.log(asyncOut.lines());
 *
 * using lock = lockFileSync("./app.lock");
 * console.log(lock.mode);
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "vael:exec" {
  /**
   * Stable machine-readable `VAEL_EXEC_*` error codes exposed on `Error.code`
   * by `vael:exec` operations.
   *
   * @since 0.0.0-alpha.2
   */
  export type ExecErrorCode =
    | "VAEL_EXEC_NOT_FOUND"
    | "VAEL_EXEC_PERMISSION_DENIED"
    | "VAEL_EXEC_INVALID_ARGUMENT"
    | "VAEL_EXEC_TIMEOUT"
    | "VAEL_EXEC_OUTPUT_TOO_LARGE"
    | "VAEL_EXEC_ABORTED"
    | "VAEL_EXEC_OUTPUT_BUDGET_EXCEEDED"
    | "VAEL_EXEC_UNSUPPORTED_SIGNAL"
    | "VAEL_EXEC_LOCK_WOULD_BLOCK"
    | "VAEL_EXEC_LOCK_TIMEOUT"
    | "VAEL_EXEC_NON_ZERO"
    | "VAEL_EXEC_STDERR"
    | "VAEL_EXEC_IO";

  /**
   * Standard stream wiring mode for subprocess `stdin`, `stdout`, and `stderr`.
   *
   * - `"inherit"`: inherit the parent descriptor
   * - `"piped"`: connect an OS pipe
   * - `"null"`: redirect to `/dev/null` or `NUL`
   *
   * @since 0.0.0-alpha.2
   */
  export type StdioMode = "inherit" | "piped" | "null";

  /**
   * Explicit subprocess termination or control signal.
   *
   * @since 0.0.0-alpha.2
   */
  export type Signal =
    | "SIGINT"
    | "SIGTERM"
    | "SIGKILL"
    | "SIGHUP"
    | "SIGQUIT"
    | "SIGUSR1"
    | "SIGUSR2";

  /**
   * Advisory file lock sharing mode.
   *
   * - `"shared"`: concurrent shared reader lock
   * - `"exclusive"`: exclusive writer lock blocking other shared and exclusive locks
   *
   * @since 0.0.0-alpha.2
   */
  export type LockMode = "shared" | "exclusive";

  /**
   * Options accepted by `Command`, `cmd`, `exec`, `execSync`, `run`, `runSync`,
   * and `spawn`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface CommandOptions {
    /**
     * Additional literal argv arguments appended after any arguments passed in
     * the command invocation (never shell-expanded).
     *
     * @since 0.0.0-alpha.2
     */
    args?: readonly string[];

    /**
     * Working directory for the subprocess (inherits parent cwd when omitted).
     *
     * @since 0.0.0-alpha.2
     */
    cwd?: string;

    /**
     * Environment variables set on the subprocess. An explicit `undefined`
     * value removes that key from the inherited environment. Keys that are
     * absent are left unchanged.
     *
     * @since 0.0.0-alpha.2
     */
    env?: Record<string, string | undefined>;

    /**
     * Environment variable names to remove from the subprocess environment.
     *
     * @since 0.0.0-alpha.2
     */
    envRemove?: readonly string[];

    /**
     * Clear all inherited environment variables before applying `env`
     * (default `false`).
     *
     * @since 0.0.0-alpha.2
     */
    clearEnv?: boolean;

    /**
     * Standard input configuration: `"inherit"`, `"piped"`, or `"null"`.
     * Literal bytes use a `Uint8Array` or `{ data: string | Uint8Array }`.
     * Unknown strings such as `"pipe"` are rejected. `exec` / `execSync` reject
     * `stdin: "piped"`; use `spawn()`. On Unix, `"piped"` is a real FIFO
     * (`S_ISFIFO`), not a socketpair.
     *
     * @since 0.0.0-alpha.2
     */
    stdin?: StdioMode | Uint8Array | { data: string | Uint8Array };

    /**
     * Standard output wiring mode (`"inherit"`, `"piped"`, or `"null"`).
     *
     * @since 0.0.0-alpha.2
     */
    stdout?: StdioMode;

    /**
     * Standard error wiring mode (`"inherit"`, `"piped"`, or `"null"`).
     *
     * @since 0.0.0-alpha.2
     */
    stderr?: StdioMode;

    /**
     * Finite positive execution timeout in milliseconds. On expiry, sends
     * `killSignal` and escalates to `"SIGKILL"` after `killGrace` / `killGraceMs`.
     *
     * @since 0.0.0-alpha.2
     */
    timeout?: number;

    /**
     * Alias of canonical `timeout`. Prefer `timeout`. Mutually exclusive with `timeout`.
     * `exec` / `run` report expiry as `timedOut: true` and do not throw
     * `VAEL_EXEC_TIMEOUT`. `Output.validate()` and `readStdout` / `readStderr` /
     * `writeStdin` timeouts throw `VAEL_EXEC_TIMEOUT`.
     *
     * @since 0.0.0-alpha.2
     */
    timeoutMs?: number;

    /**
     * Initial termination signal sent when `timeout` expires (default `"SIGTERM"`).
     *
     * @since 0.0.0-alpha.2
     */
    killSignal?: Signal;

    /**
     * Grace period in milliseconds after `killSignal` before escalating to
     * `"SIGKILL"` (default `2_000`; `0` escalates immediately).
     *
     * @since 0.0.0-alpha.2
     */
    killGrace?: number;

    /**
     * Alias for `killGrace` (mutually exclusive with `killGrace`).
     *
     * @since 0.0.0-alpha.2
     */
    killGraceMs?: number;

    /**
     * Maximum bytes captured per output stream (`stdout` and `stderr`,
     * default `16_777_216` / 16 MiB, hard cap `67_108_864` / 64 MiB).
     *
     * @since 0.0.0-alpha.2
     */
    maxOutputBytes?: number;

    /**
     * Optional per-instance execution logging / audit hook invoked right before
     * spawning the command. Throwing from this hook aborts spawn.
     *
     * @since 0.0.0-alpha.2
     */
    log?: CommandLogHandler;

    /**
     * Aborts the command. An already-aborted signal fails before spawn. Aborting
     * while `exec`, `run`, or a spawned child is in flight cancels that command
     * and terminates the child.
     *
     * @since 0.0.0-alpha.2
     */
    signal?: AbortSignal;
  }

  /**
   * Event metadata passed to a `CommandLogHandler` before a subprocess spawns.
   *
   * @since 0.0.0-alpha.2
   */
  export interface CommandLogEvent {
    /**
     * Resolved executable name or path about to be executed.
     *
     * @since 0.0.0-alpha.2
     */
    readonly file: string;

    /**
     * Frozen snapshot of argument strings passed to the executable (excluding `argv[0]`).
     *
     * @since 0.0.0-alpha.2
     */
    readonly args: readonly string[];

    /**
     * Configured working directory for the command, if explicitly set.
     *
     * @since 0.0.0-alpha.2
     */
    readonly cwd?: string;

    /**
     * Execution entry point mode that triggered the spawn.
     *
     * @since 0.0.0-alpha.2
     */
    readonly mode: "exec" | "execSync" | "run" | "runSync" | "spawn";
  }

  /**
   * Pre-spawn command logging or audit callback.
   *
   * Throwing an error aborts execution before spawning the subprocess.
   *
   * @param file Resolved executable name or path.
   * @param args Frozen argument array (`argv.slice(1)`).
   * @param event Frozen null-prototype event metadata.
   * @since 0.0.0-alpha.2
   */
  export type CommandLogHandler = (
    file: string,
    args: readonly string[],
    event: CommandLogEvent,
  ) => void;

  /**
   * Disposable handle returned by `addLogger` and `Command.addLogger`.
   *
   * Calling `dispose()` or exiting a `using` block removes only this
   * subscription idempotently and flips `active` to `false`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface CommandLogSubscription {
    /**
     * `true` while the handler subscription remains registered and active.
     *
     * @since 0.0.0-alpha.2
     */
    readonly active: boolean;

    /**
     * Unregister this specific log handler subscription idempotently.
     *
     * @example
     * ```ts
     * import { addLogger, execSync } from "vael:exec";
     *
     * const sub = addLogger((file) => console.log("running", file));
     * execSync("echo", ["hello"]);
     * sub.dispose();
     * console.log(sub.active); // false
     * ```
     * @since 0.0.0-alpha.2
     */
    dispose(): void;

    /**
     * Dispose this subscription automatically when exiting a `using` block.
     *
     * @example
     * ```ts
     * import { addLogger, execSync } from "vael:exec";
     *
     * {
     *   using _sub = addLogger((file, args) => console.log(file, args));
     *   execSync("echo", ["scoped"]);
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.dispose](): void;
  }

  /**
   * Executable lookup entry stored in a `PathFinder` registry.
   *
   * @since 0.0.0-alpha.2
   */
  export interface PathFinderOptions {
    /**
     * Canonical executable name for this entry.
     *
     * @since 0.0.0-alpha.2
     */
    name: string;

    /**
     * Executable binary name or explicit path to look up instead of `name`.
     *
     * @since 0.0.0-alpha.2
     */
    executable?: string;

    /**
     * Environment variable name checked for an explicit executable path override.
     *
     * @since 0.0.0-alpha.2
     */
    envVariable?: string;

    /**
     * Cached resolved path returned when `noCache` is not `true`.
     *
     * @since 0.0.0-alpha.2
     */
    cached?: string;

    /**
     * Disable caching resolved paths on this entry when `true`.
     *
     * @since 0.0.0-alpha.2
     */
    noCache?: boolean;

    /**
     * Ordered candidate fallback paths on Windows (supports `${VAR}` and `%VAR%` expansion).
     *
     * @since 0.0.0-alpha.2
     */
    windows?: readonly string[];

    /**
     * Ordered candidate fallback paths on Linux (supports `${VAR}` and `%VAR%` expansion).
     *
     * @since 0.0.0-alpha.2
     */
    linux?: readonly string[];

    /**
     * Ordered candidate fallback paths on macOS (`darwin`; supports `${VAR}` and `%VAR%` expansion).
     *
     * @since 0.0.0-alpha.2
     */
    darwin?: readonly string[];
  }

  /**
   * Subprocess exit status metadata returned by `run`, `runSync`,
   * `ChildProcess.tryWait`, and `ChildProcess.wait`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface CommandStatus {
    /**
     * Exit status code (`128 + signo` if killed by a signal on Unix, `-1` if unavailable).
     *
     * @since 0.0.0-alpha.2
     */
    readonly code: number;

    /**
     * Termination signal name (for example `"SIGTERM"` or `"SIGKILL"`), or `null`
     * when the subprocess exited normally.
     *
     * @since 0.0.0-alpha.2
     */
    readonly signal: string | null;

    /**
     * `true` when the subprocess exited with status `0` and did not time out.
     *
     * @since 0.0.0-alpha.2
     */
    readonly success: boolean;

    /**
     * `true` when execution exceeded `timeout` and the subprocess was terminated.
     *
     * @since 0.0.0-alpha.2
     */
    readonly timedOut: boolean;
  }

  /**
   * Options accepted by `lockFile` and `lockFileSync`.
   *
   * `nonBlocking: true` and `timeout` are mutually exclusive and throw with
   * `"VAEL_EXEC_INVALID_ARGUMENT"` if combined.
   *
   * @since 0.0.0-alpha.2
   */
  export interface LockOptions {
    /**
     * Advisory lock sharing mode (default `"exclusive"`).
     *
     * @since 0.0.0-alpha.2
     */
    mode?: LockMode;

    /**
     * Create the target lock file if it does not already exist (default `true`).
     *
     * @since 0.0.0-alpha.2
     */
    create?: boolean;

    /**
     * Fail immediately with `"VAEL_EXEC_LOCK_WOULD_BLOCK"` if a conflicting
     * lock is held (default `false`).
     *
     * @since 0.0.0-alpha.2
     */
    nonBlocking?: boolean;

    /**
     * Optional bounded wait duration in milliseconds before failing with
     * `"VAEL_EXEC_LOCK_TIMEOUT"`.
     *
     * @since 0.0.0-alpha.2
     */
    timeout?: number;
  }

  /**
   * Optional metadata attached to a `CommandError`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface CommandErrorOptions {
    /** Exit status code from the failed subprocess. @since 0.0.0-alpha.2 */
    readonly exitCode?: number;
    /** Termination signal name, or `null`. @since 0.0.0-alpha.2 */
    readonly signal?: Signal | string | null;
    /** Whether the failure resulted from exceeding `timeout`. @since 0.0.0-alpha.2 */
    readonly timedOut?: boolean;
    /** Captured `Output` from the failed command, when available. @since 0.0.0-alpha.2 */
    readonly output?: Output;
    /** Target executable name/path, when applicable. @since 0.0.0-alpha.2 */
    readonly fileName?: string;
  }

  /**
   * Error thrown by `Output.validate()` or `vael:exec` operations when a
   * subprocess exits with a non-zero status code, signal termination, timeout,
   * or execution error.
   *
   * @since 0.0.0-alpha.2
   */
  export class CommandError extends Error {
    /**
     * Error name (`"CommandError"`).
     *
     * @since 0.0.0-alpha.2
     */
    override name: "CommandError";

    /**
     * Machine-readable error code.
     *
     * @since 0.0.0-alpha.2
     */
    readonly code: ExecErrorCode | string;

    /**
     * Exit status code from the failed subprocess, when available.
     *
     * @since 0.0.0-alpha.2
     */
    readonly exitCode?: number;

    /**
     * Termination signal name, or `null` if not killed by a signal.
     *
     * @since 0.0.0-alpha.2
     */
    readonly signal?: Signal | string | null;

    /**
     * `true` when the failure resulted from exceeding `timeout`.
     *
     * @since 0.0.0-alpha.2
     */
    readonly timedOut: boolean;

    /**
     * Captured `Output` object from the failed subprocess, when available.
     *
     * @since 0.0.0-alpha.2
     */
    readonly output?: Output;

    /**
     * Target executable or path associated with the error, when available.
     *
     * @since 0.0.0-alpha.2
     */
    readonly fileName?: string;

    /**
     * Construct a `CommandError`.
     *
     * @param code Machine-readable `ExecErrorCode` or custom code string.
     * @param message Human-readable error message.
     * @param options Optional failure metadata.
     * @example
     * ```ts
     * import { CommandError } from "vael:exec";
     *
     * const err = new CommandError("VAEL_EXEC_NON_ZERO", "command exited 2", {
     *   exitCode: 2,
     *   fileName: "grep",
     * });
     * console.log(err.code, err.exitCode); // "VAEL_EXEC_NON_ZERO" 2
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(code: ExecErrorCode | string, message: string, options?: CommandErrorOptions);
  }

  /**
   * Error thrown when a target executable cannot be found on `PATH` or at an
   * explicit path (`code: "VAEL_EXEC_NOT_FOUND"`).
   *
   * @since 0.0.0-alpha.2
   */
  export class NotFoundOnPathError extends Error {
    /**
     * Error name (`"NotFoundOnPathError"`).
     *
     * @since 0.0.0-alpha.2
     */
    override name: "NotFoundOnPathError";

    /**
     * Stable error code (`"VAEL_EXEC_NOT_FOUND"`).
     *
     * @since 0.0.0-alpha.2
     */
    readonly code: "VAEL_EXEC_NOT_FOUND";

    /**
     * Program name or path that failed lookup.
     *
     * @since 0.0.0-alpha.2
     */
    readonly fileName: string;

    /**
     * Construct a `NotFoundOnPathError`.
     *
     * @param fileName Program name or path that was not found.
     * @param message Optional custom human-readable error message.
     * @example
     * ```ts
     * import { NotFoundOnPathError } from "vael:exec";
     *
     * const err = new NotFoundOnPathError("my-missing-tool");
     * console.log(err.code, err.fileName); // "VAEL_EXEC_NOT_FOUND" "my-missing-tool"
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(fileName: string, message?: string);
  }

  /**
   * Captured output and termination metadata returned by `exec`, `execSync`,
   * and `ChildProcess.waitWithOutput`.
   *
   * @since 0.0.0-alpha.2
   */
  export class Output implements CommandStatus {
    /**
     * Exit status code (`128 + signo` if terminated by signal on Unix, `-1` if unavailable).
     *
     * @since 0.0.0-alpha.2
     */
    readonly code: number;

    /**
     * Termination signal name (such as `"SIGTERM"` or `"SIGKILL"`), or `null`.
     *
     * @since 0.0.0-alpha.2
     */
    readonly signal: string | null;

    /**
     * `true` when the subprocess exited with code `0` and did not time out.
     *
     * @since 0.0.0-alpha.2
     */
    readonly success: boolean;

    /**
     * `true` when execution exceeded `timeout` and the subprocess was terminated.
     *
     * @since 0.0.0-alpha.2
     */
    readonly timedOut: boolean;

    /**
     * `true` when captured output was truncated at a byte boundary.
     *
     * @since 0.0.0-alpha.2
     */
    readonly truncated: boolean;

    /**
     * Captured standard output bytes.
     *
     * @since 0.0.0-alpha.2
     */
    readonly stdout: Uint8Array;

    /**
     * Captured standard error bytes.
     *
     * @since 0.0.0-alpha.2
     */
    readonly stderr: Uint8Array;

    /**
     * Decode `stdout` as UTF-8 (replacing invalid sequences with `U+FFFD`).
     *
     * @returns Decoded standard output string.
     * @example
     * ```ts
     * import { execSync } from "vael:exec";
     *
     * const out = execSync("echo", ["hello"]);
     * console.log(out.text().trim()); // "hello"
     * ```
     * @since 0.0.0-alpha.2
     */
    text(): string;

    /**
     * Split decoded `stdout` into lines, stripping `\n` and `\r\n` line endings.
     *
     * @returns Array of standard output lines.
     * @example
     * ```ts
     * import { execSync } from "vael:exec";
     *
     * const out = execSync("printf", ["a\\nb\\n"]);
     * console.log(out.lines()); // ["a", "b"]
     * ```
     * @since 0.0.0-alpha.2
     */
    lines(): string[];

    /**
     * Decode `stdout` as UTF-8 and parse it as JSON.
     *
     * @returns Parsed JSON value.
     * @throws {TypeError} if any arguments are supplied.
     * @throws {SyntaxError} if decoded `stdout` is not valid JSON.
     * @example
     * ```ts
     * import { execSync } from "vael:exec";
     *
     * const out = execSync("printf", ['{"ok":true}']);
     * console.log(out.json<{ ok: boolean }>().ok); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    json<T = unknown>(): T;

    /**
     * Decode `stderr` as UTF-8 (replacing invalid sequences with `U+FFFD`).
     *
     * @returns Decoded standard error string.
     * @example
     * ```ts
     * import { execSync } from "vael:exec";
     *
     * const out = execSync("sh", ["-c", "echo warn >&2"]);
     * console.log(out.errorText().trim()); // "warn"
     * ```
     * @since 0.0.0-alpha.2
     */
    errorText(): string;

    /**
     * Split decoded `stderr` into lines, stripping `\n` and `\r\n` line endings.
     *
     * @returns Array of standard error lines.
     * @example
     * ```ts
     * import { execSync } from "vael:exec";
     *
     * const out = execSync("sh", ["-c", "printf 'e1\\ne2\\n' >&2"]);
     * console.log(out.errorLines()); // ["e1", "e2"]
     * ```
     * @since 0.0.0-alpha.2
     */
    errorLines(): string[];

    /**
     * Decode `stderr` as UTF-8 and parse it as JSON.
     *
     * @returns Parsed JSON value.
     * @throws {TypeError} if any arguments are supplied.
     * @throws {SyntaxError} if decoded `stderr` is not valid JSON.
     * @example
     * ```ts
     * import { execSync } from "vael:exec";
     *
     * const out = execSync("sh", ["-c", 'printf \'{"err":"bad"}\' >&2']);
     * console.log(out.errorJson<{ err: string }>().err); // "bad"
     * ```
     * @since 0.0.0-alpha.2
     */
    errorJson<T = unknown>(): T;

    /**
     * Assert that the subprocess succeeded (`this.success === true`, or
     * `predicate(this.code)` returns `true`), returning `this` on success or
     * throwing `CommandError` on failure.
     *
     * @param predicate Optional exit-code predicate `(code: number) => boolean`.
     * @param failOnStderr If `true`, throw `CommandError` (`"VAEL_EXEC_STDERR"`) when `stderr` is non-empty.
     * @returns `this` when validation passes.
     * @throws {CommandError} when validation fails.
     * @example
     * ```ts
     * import { execSync } from "vael:exec";
     *
     * const text = execSync(["echo", "ok"]).validate().text();
     * console.log(text);
     * ```
     * @example
     * ```ts
     * import { execSync } from "vael:exec";
     *
     * const out = execSync("grep", ["-q", "needle", "README.md"])
     *   .validate((code) => code === 0 || code === 1, true);
     * console.log(out.code);
     * ```
     * @since 0.0.0-alpha.2
     */
    validate(predicate?: (code: number) => boolean, failOnStderr?: boolean): this;
  }

  /**
   * Argv-only fluent command specification builder.
   *
   * Never invokes a shell; every argument, path, and environment entry is
   * validated against NUL bytes and invalid structure before spawning.
   *
   * @since 0.0.0-alpha.2
   */
  export class Command {
    /**
     * Construct a `Command` specification for `program`, `(program, args, options?)`, or `(argv, options?)`.
     *
     * @param program Executable name/path or non-empty `[program, ...args]` array. A string program with no explicit `args` array is split quote-aware (zero shell evaluation) into `[program, ...args]`; an argv array or explicit `args` array is kept as literal argv.
     * @param argsOrOptions Literal argument array or command options. When omitted (or an options object), a string `program` is split via `splitArgs` semantics.
     * @param argsOrOptions Literal argument array or command options.
     * @param options Optional command configuration when `argsOrOptions` is an argument array.
     * @throws {Error} (`"VAEL_EXEC_INVALID_ARGUMENT"`) when `program` is empty or contains NUL bytes.
     * @example
     * ```ts
     * import { Command } from "vael:exec";
     *
     * const c = new Command("echo", { args: ["hello"] });
     * console.log(c.execSync().text().trim());
     * ```
     * @example
     * ```ts
     * import { Command } from "vael:exec";
     *
     * const c = new Command("git", ["status", "--short"], { cwd: "." });
     * console.log(c.toArgs());
     * ```
     * @example
     * ```ts
     * import { Command } from "vael:exec";
     *
     * const c = new Command(["uname", "-a"], { timeoutMs: 2_000 });
     * console.log(c.execSync().success);
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(program: string, options?: CommandOptions);
    constructor(program: string, args: readonly string[], options?: CommandOptions);
    constructor(argv: readonly string[], options?: CommandOptions);

    /**
     * Append a single literal argument (never shell-expanded).
     *
     * @param value Literal argument string (must not contain NUL bytes).
     * @returns `this` for fluent chaining.
     * @throws {Error} (`"VAEL_EXEC_INVALID_ARGUMENT"`) if `value` contains a NUL byte.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const out = await cmd("echo").arg("hello world").text();
     * console.log(out.trim());
     * ```
     * @since 0.0.0-alpha.2
     */
    arg(value: string): this;

    /**
     * Append multiple literal arguments in order (never shell-expanded).
     *
     * @param values Array of literal argument strings.
     * @returns `this` for fluent chaining.
     * @throws {Error} (`"VAEL_EXEC_INVALID_ARGUMENT"`) if any argument contains a NUL byte.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const out = cmd("printf").args(["%s-%s", "a", "b"]).execSync();
     * console.log(out.text()); // "a-b"
     * ```
     * @since 0.0.0-alpha.2
     */
    args(values: readonly string[]): this;

    /**
     * Set the subprocess working directory.
     *
     * @param path Non-empty NUL-free directory path.
     * @returns `this` for fluent chaining.
     * @throws {Error} (`"VAEL_EXEC_INVALID_ARGUMENT"`) if `path` is empty or contains NUL bytes.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const dir = (await cmd("pwd").cwd("/tmp").text()).trim();
     * console.log(dir);
     * ```
     * @since 0.0.0-alpha.2
     */
    cwd(path: string): this;

    /**
     * Set or override a single environment variable on the subprocess.
     *
     * @param key Non-empty environment variable name (no `'='` or NUL).
     * @param value Environment variable value (no NUL).
     * @returns `this` for fluent chaining.
     * @throws {Error} (`"VAEL_EXEC_INVALID_ARGUMENT"`) on invalid key or NUL-containing value.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const out = cmd("env").envClear().env("APP_ENV", "prod").execSync();
     * console.log(out.text().trim()); // "APP_ENV=prod"
     * ```
     * @since 0.0.0-alpha.2
     */
    env(key: string, value: string): this;

    /**
     * Set multiple environment variables on the subprocess.
     *
     * @param vars Plain object map (`undefined` values are skipped).
     * @returns `this` for fluent chaining.
     * @throws {Error} (`"VAEL_EXEC_INVALID_ARGUMENT"`) on invalid keys or NUL-containing values.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const out = cmd("env").envClear().envs({ A: "1", B: "2" }).execSync();
     * console.log(out.lines());
     * ```
     * @since 0.0.0-alpha.2
     */
    envs(vars: Record<string, string | undefined>): this;

    /**
     * Remove an inherited or previously configured environment variable.
     *
     * @param key Non-empty environment variable name (no `'='` or NUL).
     * @returns `this` for fluent chaining.
     * @throws {Error} (`"VAEL_EXEC_INVALID_ARGUMENT"`) on invalid key.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const out = await cmd("env").envRemove("SECRET_TOKEN").output();
     * console.log(out.success);
     * ```
     * @since 0.0.0-alpha.2
     */
    envRemove(key: string): this;

    /**
     * Clear all inherited and previously configured environment variables.
     *
     * @returns `this` for fluent chaining.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const out = cmd("env").envClear().env("ONLY", "1").execSync();
     * console.log(out.lines()); // ["ONLY=1"]
     * ```
     * @since 0.0.0-alpha.2
     */
    envClear(): this;

    /**
     * Configure standard input wiring (`"inherit"`, `"piped"`, `"null"`, or
     * fixed bytes written before closing EOF).
     *
     * @param mode Standard input mode or byte payload.
     * @returns `this` for fluent chaining.
     * @throws {TypeError} on wrong arity or invalid `mode` type.
     * @throws {CommandError} (`"VAEL_EXEC_INVALID_ARGUMENT"`) if `mode` string is unrecognized or `Uint8Array` is detached.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const out = await cmd("cat").stdin("hello stdin\n").text();
     * console.log(out.trim()); // "hello stdin"
     * ```
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * await using child = cmd("cat").stdin("piped").stdout("piped").spawn();
     * await child.writeStdin(new Uint8Array([104, 105]));
     * child.closeStdin();
     * console.log((await child.waitWithOutput()).text()); // "hi"
     * ```
     * @since 0.0.0-alpha.2
     */
    stdin(mode: StdioMode | string | Uint8Array): this;

    /**
     * Configure standard output wiring (`"inherit"`, `"piped"`, or `"null"`).
     *
     * @param mode Standard output wiring mode.
     * @returns `this` for fluent chaining.
     * @throws {TypeError} on wrong arity or non-string `mode`.
     * @throws {CommandError} (`"VAEL_EXEC_INVALID_ARGUMENT"`) if `mode` is not `"inherit"`, `"piped"`, or `"null"`.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const status = await cmd("echo", ["quiet"]).stdout("null").status();
     * console.log(status.success); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    stdout(mode: StdioMode): this;

    /**
     * Configure standard error wiring (`"inherit"`, `"piped"`, or `"null"`).
     *
     * @param mode Standard error wiring mode.
     * @returns `this` for fluent chaining.
     * @throws {TypeError} on wrong arity or non-string `mode`.
     * @throws {CommandError} (`"VAEL_EXEC_INVALID_ARGUMENT"`) if `mode` is not `"inherit"`, `"piped"`, or `"null"`.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const out = cmd("ls", ["/nonexistent"]).stderr("piped").execSync();
     * console.log(out.code !== 0, out.errorText().length > 0);
     * ```
     * @since 0.0.0-alpha.2
     */
    stderr(mode: StdioMode): this;

    /**
     * Set a finite positive execution timeout in milliseconds.
     *
     * @param ms Timeout duration in milliseconds (`> 0`).
     * @returns `this` for fluent chaining.
     * @throws {Error} (`"VAEL_EXEC_INVALID_ARGUMENT"`) if `ms <= 0` or non-finite.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const out = await cmd("echo", ["fast"]).timeout(5_000).output();
     * console.log(out.timedOut); // false
     * ```
     * @since 0.0.0-alpha.2
     */
    timeout(ms: number): this;

    /**
     * Set the initial signal sent when `timeout` expires (default `"SIGTERM"`).
     *
     * @param signal Signal name.
     * @returns `this` for fluent chaining.
     * @throws {TypeError} on wrong arity or non-string `signal`.
     * @throws {CommandError} (`"VAEL_EXEC_UNSUPPORTED_SIGNAL"`, `"VAEL_EXEC_INVALID_ARGUMENT"`) if `signal` is unsupported.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const c = cmd("sleep", ["10"]).timeout(200).killSignal("SIGINT");
     * console.log(c.toArgs());
     * ```
     * @since 0.0.0-alpha.2
     */
    killSignal(signal: Signal): this;

    /**
     * Set the grace period in milliseconds after `killSignal` before escalating
     * to `"SIGKILL"` (default `2_000`; `0` escalates immediately).
     *
     * @param ms Grace duration in milliseconds (`>= 0`).
     * @returns `this` for fluent chaining.
     * @throws {TypeError} on wrong arity or non-number `ms`.
     * @throws {CommandError} (`"VAEL_EXEC_INVALID_ARGUMENT"`) if `ms < 0` or non-finite.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const c = cmd("sleep", ["10"]).timeout(200).killGrace(500);
     * console.log(c.toArgs());
     * ```
     * @since 0.0.0-alpha.2
     */
    killGrace(ms: number): this;

    /**
     * Set the maximum captured byte limit per output stream (default 16 MiB,
     * hard cap 64 MiB).
     *
     * @param bytes Maximum bytes per stream (`0..=67_108_864`).
     * @returns `this` for fluent chaining.
     * @throws {Error} (`"VAEL_EXEC_INVALID_ARGUMENT"`) if `bytes` exceeds 64 MiB.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const out = await cmd("echo", ["bounded"]).maxOutputBytes(1024 * 1024).output();
     * console.log(out.truncated); // false
     * ```
     * @since 0.0.0-alpha.2
     */
    maxOutputBytes(bytes: number): this;

    /**
     * Return the full `[program, ...args]` argv vector configured on this
     * command.
     *
     * @returns Copy of the `[program, ...args]` argument array.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * console.log(cmd("git").args(["log", "-n", "1"]).toArgs());
     * ```
     * @since 0.0.0-alpha.2
     */
    toArgs(): string[];

    /**
     * Execute this command asynchronously, capturing `stdout` and `stderr`.
     *
     * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`).
     *
     * @returns Promise resolving to captured `Output`.
     * @throws {NotFoundOnPathError} if the executable cannot be found.
     * @throws {Error} with `code: ExecErrorCode` on spawn, timeout, or output-limit failure.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const out = await cmd("echo", ["hello"]).output();
     * console.log(out.success, out.code, out.text().trim());
     * ```
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const out = await cmd("cat").stdin("input").timeout(2_000).output();
     * console.log(out.validate().text());
     * ```
     * @since 0.0.0-alpha.2
     */
    output(): Promise<Output>;

    /**
     * Alias for `output()`.
     *
     * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`).
     *
     * @returns Promise resolving to captured `Output`.
     * @throws {NotFoundOnPathError} if the executable cannot be found.
     * @throws {CommandError} (`"VAEL_EXEC_NOT_FOUND"`, `"VAEL_EXEC_PERMISSION_DENIED"`, `"VAEL_EXEC_OUTPUT_TOO_LARGE"`, `"VAEL_EXEC_IO"`) on spawn or output-limit failure. Timeout is reported as `timedOut: true` and does not throw.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const out = await cmd("uname", ["-s"]).exec();
     * console.log(out.text().trim());
     * ```
     * @since 0.0.0-alpha.2
     */
    exec(): Promise<Output>;

    /**
     * Execute this command synchronously, capturing `stdout` and `stderr`.
     *
     * @returns Captured `Output`.
     * @throws {NotFoundOnPathError} if the executable cannot be found.
     * @throws {Error} with `code: ExecErrorCode` on spawn, timeout, or output-limit failure.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const out = cmd("echo", ["sync"]).outputSync();
     * console.log(out.validate().text().trim());
     * ```
     * @since 0.0.0-alpha.2
     */
    outputSync(): Output;

    /**
     * Alias for `outputSync()`.
     *
     * @returns Captured `Output`.
     * @throws {NotFoundOnPathError} if the executable cannot be found.
     * @throws {CommandError} (`"VAEL_EXEC_NOT_FOUND"`, `"VAEL_EXEC_PERMISSION_DENIED"`, `"VAEL_EXEC_OUTPUT_TOO_LARGE"`, `"VAEL_EXEC_IO"`) on spawn or output-limit failure. Timeout is reported as `timedOut: true` and does not throw.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const out = cmd("pwd").cwd("/tmp").execSync();
     * console.log(out.text().trim());
     * ```
     * @since 0.0.0-alpha.2
     */
    execSync(): Output;

    /**
     * Execute this command asynchronously with inherited standard streams by default.
     *
     * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`).
     *
     * @returns Promise resolving to `CommandStatus`.
     * @throws {NotFoundOnPathError} if the executable cannot be found.
     * @throws {Error} with `code: ExecErrorCode` on spawn or timeout failure.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const st = await cmd("true").status();
     * console.log(st.success, st.code); // true 0
     * ```
     * @since 0.0.0-alpha.2
     */
    status(): Promise<CommandStatus>;

    /**
     * Alias for `status()`.
     *
     * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`).
     *
     * @returns Promise resolving to `CommandStatus`.
     * @throws {NotFoundOnPathError} if the executable cannot be found.
     * @throws {CommandError} (`"VAEL_EXEC_NOT_FOUND"`, `"VAEL_EXEC_PERMISSION_DENIED"`, `"VAEL_EXEC_IO"`) on spawn failure. Timeout is reported as `timedOut: true` and does not throw.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const st = await cmd("echo", ["running"]).run();
     * console.log(st.success);
     * ```
     * @since 0.0.0-alpha.2
     */
    run(): Promise<CommandStatus>;

    /**
     * Execute this command synchronously with inherited standard streams by default.
     *
     * @returns `CommandStatus`.
     * @throws {NotFoundOnPathError} if the executable cannot be found.
     * @throws {Error} with `code: ExecErrorCode` on spawn or timeout failure.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const st = cmd("true").statusSync();
     * console.log(st.success, st.code); // true 0
     * ```
     * @since 0.0.0-alpha.2
     */
    statusSync(): CommandStatus;

    /**
     * Alias for `statusSync()`.
     *
     * @returns `CommandStatus`.
     * @throws {NotFoundOnPathError} if the executable cannot be found.
     * @throws {CommandError} (`"VAEL_EXEC_NOT_FOUND"`, `"VAEL_EXEC_PERMISSION_DENIED"`, `"VAEL_EXEC_IO"`) on spawn failure. Timeout is reported as `timedOut: true` and does not throw.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const st = cmd("echo", ["ok"]).runSync();
     * console.log(st.success);
     * ```
     * @since 0.0.0-alpha.2
     */
    runSync(): CommandStatus;

    /**
     * Execute asynchronously, validate zero exit status, and decode `stdout` as UTF-8 text.
     *
     * @returns Promise resolving to decoded `stdout` text.
     * @throws {NotFoundOnPathError} if the executable cannot be found.
     * @throws {CommandError} (`"VAEL_EXEC_NON_ZERO"`, `"VAEL_EXEC_TIMEOUT"`, `"VAEL_EXEC_NOT_FOUND"`, `"VAEL_EXEC_PERMISSION_DENIED"`, `"VAEL_EXEC_OUTPUT_TOO_LARGE"`, `"VAEL_EXEC_IO"`) on execution failure or non-zero exit status.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const version = await cmd("uname", ["-r"]).text();
     * console.log(version.trim());
     * ```
     * @since 0.0.0-alpha.2
     */
    text(): Promise<string>;

    /**
     * Execute asynchronously, validate zero exit status, and split `stdout` into lines.
     *
     * @returns Promise resolving to `stdout` lines.
     * @throws {NotFoundOnPathError} if the executable cannot be found.
     * @throws {CommandError} (`"VAEL_EXEC_NON_ZERO"`, `"VAEL_EXEC_TIMEOUT"`, `"VAEL_EXEC_NOT_FOUND"`, `"VAEL_EXEC_PERMISSION_DENIED"`, `"VAEL_EXEC_OUTPUT_TOO_LARGE"`, `"VAEL_EXEC_IO"`) on execution failure or non-zero exit status.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const lines = await cmd("printf", ["one\\ntwo\\n"]).lines();
     * console.log(lines); // ["one", "two"]
     * ```
     * @since 0.0.0-alpha.2
     */
    lines(): Promise<string[]>;

    /**
     * Execute asynchronously, validate zero exit status, and parse `stdout` as JSON.
     *
     * @returns Promise resolving to parsed JSON value.
     * @throws {NotFoundOnPathError} if the executable cannot be found.
     * @throws {CommandError} (`"VAEL_EXEC_NON_ZERO"`, `"VAEL_EXEC_TIMEOUT"`, `"VAEL_EXEC_NOT_FOUND"`, `"VAEL_EXEC_PERMISSION_DENIED"`, `"VAEL_EXEC_OUTPUT_TOO_LARGE"`, `"VAEL_EXEC_IO"`) on execution failure or non-zero exit status.
     * @throws {SyntaxError} if `stdout` is not valid JSON.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const data = await cmd("printf", ['{"count":3}']).json<{ count: number }>();
     * console.log(data.count); // 3
     * ```
     * @since 0.0.0-alpha.2
     */
    json<T = unknown>(): Promise<T>;

    /**
     * Set or clear (`null`) the single per-instance `log` hook on this command.
     *
     * @param handler Pre-spawn hook or `null` to clear.
     * @returns `this` for fluent chaining.
     * @throws {TypeError} if `handler` is neither a function nor `null`.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const out = cmd("echo", ["logged"])
     *   .log((file, args, ev) => console.log(ev.mode, file, args))
     *   .execSync();
     * console.log(out.success);
     * ```
     * @since 0.0.0-alpha.2
     */
    log(handler: CommandLogHandler | null): this;

    /**
     * Attach a disposable per-instance log/audit handler to this command.
     *
     * @param handler Pre-spawn log/audit callback.
     * @returns Frozen `CommandLogSubscription` handle.
     * @throws {TypeError} if `handler` is not a function.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const command = cmd("echo", ["hi"]);
     * using _sub = command.addLogger((file, args) => console.log(file, args));
     * command.execSync();
     * ```
     * @since 0.0.0-alpha.2
     */
    addLogger(handler: CommandLogHandler): CommandLogSubscription;

    /**
     * Clear the per-instance `log` hook and all `addLogger` subscriptions on
     * this command, marking existing subscriptions inactive.
     *
     * @returns `this` for fluent chaining.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * const command = cmd("echo", ["quiet"]).log((f) => console.log(f));
     * command.clearLoggers().execSync();
     * ```
     * @since 0.0.0-alpha.2
     */
    clearLoggers(): this;

    /**
     * Spawn this command as a managed `ChildProcess` handle with piped streams.
     *
     * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`).
     *
     * @returns Spawned `ChildProcess` handle.
     * @throws {NotFoundOnPathError} if the executable cannot be found.
     * @throws {Error} with `code: ExecErrorCode` on spawn failure.
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * await using child = cmd("cat").spawn();
     * await child.writeStdin("ping\n");
     * child.closeStdin();
     * const out = await child.waitWithOutput();
     * console.log(out.text().trim());
     * ```
     * @example
     * ```ts
     * import { cmd } from "vael:exec";
     *
     * await using child = cmd("echo", ["streamed"]).stdout("piped").spawn();
     * const chunk = await child.readStdout();
     * console.log(new TextDecoder().decode(chunk).trim());
     * await child.wait();
     * ```
     * @since 0.0.0-alpha.2
     */
    spawn(): ChildProcess;
  }

  /**
   * Managed streaming subprocess handle returned by `spawn`.
   *
   * Available in both `vjs` (`vaeljs`) and native `vjs-lite` (`vaeljs-lite`);
   * not available on `wasm32`.
   *
   * @since 0.0.0-alpha.2
   */
  export class ChildProcess {
    /**
     * OS-assigned identifier for the spawned subprocess.
     *
     * @since 0.0.0-alpha.2
     */
    readonly pid: number;

    /**
     * Write UTF-8 text or raw bytes to the subprocess's piped `stdin` and flush.
     *
     * @param data Text or bytes to write to `stdin`.
     * @returns Promise resolving when the write and flush complete.
     * @throws {Error} (`"VAEL_EXEC_INVALID_ARGUMENT"` or `"VAEL_EXEC_IO"`) if `stdin` is not piped or closed.
     * @example
     * ```ts
     * import { spawn } from "vael:exec";
     *
     * await using child = spawn("cat");
     * await child.writeStdin("line 1\n");
     * child.closeStdin();
     * console.log((await child.waitWithOutput()).text().trim());
     * ```
     * @example
     * ```ts
     * import { spawn } from "vael:exec";
     *
     * await using child = spawn("wc", ["-c"]);
     * await child.writeStdin(new Uint8Array([1, 2, 3, 4]));
     * child.closeStdin();
     * console.log((await child.waitWithOutput()).text().trim()); // "4"
     * ```
     * @since 0.0.0-alpha.2
     */
    writeStdin(data: string | Uint8Array, options?: { signal?: AbortSignal; timeoutMs?: number }): Promise<void>;

    /**
     * Close the parent's handle to `stdin` (sending EOF to the subprocess).
     *
     * @throws {CommandError} (`"VAEL_EXEC_INVALID_ARGUMENT"`, `"VAEL_EXEC_IO"`) if the handle is disposed or closing fails.
     * @example
     * ```ts
     * import { spawn } from "vael:exec";
     *
     * await using child = spawn("cat");
     * await child.writeStdin("done");
     * child.closeStdin();
     * console.log((await child.waitWithOutput()).text()); // "done"
     * ```
     * @since 0.0.0-alpha.2
     */
    closeStdin(): void;

    /**
     * Waits for at least one byte (or EOF) from piped `stdout`, then returns up
     * to `maxBytes`. This is not a non-blocking "currently available" probe.
     * Pass `{ timeoutMs, signal }` to unblock on timeout (`VAEL_EXEC_TIMEOUT`)
     * or abort (`VAEL_EXEC_ABORTED`). A child that fills the other stream can
     * stall a single-stream read; drain both or use `waitWithOutput()`.
     * Returns an empty `Uint8Array` on EOF.
     *
     * @param maxBytes Maximum bytes to read (capped at 64 MiB).
     * @returns Promise resolving to the read chunk (`Uint8Array`).
     * @throws {Error} (`"VAEL_EXEC_INVALID_ARGUMENT"` or `"VAEL_EXEC_IO"`) if `stdout` is not piped.
     * @example
     * ```ts
     * import { spawn } from "vael:exec";
     *
     * await using child = spawn("echo", ["hello"]);
     * const chunk = await child.readStdout(4096);
     * console.log(new TextDecoder().decode(chunk).trim());
     * await child.wait();
     * ```
     * @example
     * ```ts
     * import { spawn } from "vael:exec";
     *
     * await using child = spawn("printf", ["a\\nb\\n"]);
     * while (true) {
     *   const chunk = await child.readStdout();
     *   if (chunk.byteLength === 0) break;
     *   console.log(chunk.byteLength);
     * }
     * await child.wait();
     * ```
     * @since 0.0.0-alpha.2
     */
    readStdout(maxBytes?: number, options?: { signal?: AbortSignal; timeoutMs?: number }): Promise<Uint8Array>;

    /**
     * Read up to `maxBytes` currently available bytes from piped `stderr`.
     * Returns an empty `Uint8Array` on EOF.
     *
     * @param maxBytes Maximum bytes to read (capped at 64 MiB).
     * @returns Promise resolving to the read chunk (`Uint8Array`).
     * @throws {Error} (`"VAEL_EXEC_INVALID_ARGUMENT"` or `"VAEL_EXEC_IO"`) if `stderr` is not piped.
     * @example
     * ```ts
     * import { spawn } from "vael:exec";
     *
     * await using child = spawn("sh", ["-c", "echo err >&2"]);
     * const chunk = await child.readStderr(4096);
     * console.log(new TextDecoder().decode(chunk).trim());
     * await child.wait();
     * ```
     * @since 0.0.0-alpha.2
     */
    readStderr(maxBytes?: number, options?: { signal?: AbortSignal; timeoutMs?: number }): Promise<Uint8Array>;

    /**
     * Send a termination/control signal to the subprocess (defaults to `"SIGTERM"`).
     * No-ops if the subprocess has already exited and been reaped.
     *
     * @param signal Signal to send (`"SIGTERM"`, `"SIGKILL"`, etc.).
     * @throws {Error} (`"VAEL_EXEC_UNSUPPORTED_SIGNAL"` or `"VAEL_EXEC_IO"`) if signaling fails.
     * @example
     * ```ts
     * import { spawn } from "vael:exec";
     *
     * await using child = spawn("sleep", ["30"]);
     * child.kill();
     * const st = await child.wait();
     * console.log(st.signal); // "SIGTERM"
     * ```
     * @example
     * ```ts
     * import { spawn } from "vael:exec";
     *
     * await using child = spawn("sleep", ["30"]);
     * child.kill("SIGKILL");
     * console.log((await child.wait()).signal); // "SIGKILL"
     * ```
     * @since 0.0.0-alpha.2
     */
    kill(signal?: Signal): void;

    /**
     * Non-blocking poll checking whether the subprocess has exited.
     *
     * @returns `CommandStatus` if exited, or `null` if still running.
     * @throws {CommandError} (`"VAEL_EXEC_INVALID_ARGUMENT"`, `"VAEL_EXEC_IO"`) if the handle is disposed or polling fails.
     * @example
     * ```ts
     * import { spawn } from "vael:exec";
     *
     * await using child = spawn("sleep", ["1"]);
     * console.log(child.tryWait()); // null while running
     * child.kill("SIGTERM");
     * await child.wait();
     * ```
     * @since 0.0.0-alpha.2
     */
    tryWait(): CommandStatus | null;

    /**
     * Wait for the subprocess to exit and reap it.
     *
     * @returns Promise resolving to `CommandStatus`.
     * @throws {CommandError} (`"VAEL_EXEC_INVALID_ARGUMENT"`, `"VAEL_EXEC_IO"`) if the handle is disposed or waiting fails.
     * @example
     * ```ts
     * import { spawn } from "vael:exec";
     *
     * await using child = spawn("true");
     * const status = await child.wait();
     * console.log(status.success, status.code); // true 0
     * ```
     * @since 0.0.0-alpha.2
     */
    wait(options?: { signal?: AbortSignal; timeoutMs?: number }): Promise<CommandStatus>;

    /**
     * Close any remaining `stdin`, concurrently drain `stdout` and `stderr`,
     * and wait for exit (enforcing optional `timeout` and `maxOutputBytes`).
     *
     * @param options Optional `{ maxOutputBytes, timeout }` bounds.
     * @returns Promise resolving to captured `Output`.
     * @throws {TypeError} on invalid `options` types.
     * @throws {CommandError} (`"VAEL_EXEC_INVALID_ARGUMENT"`, `"VAEL_EXEC_TIMEOUT"`, `"VAEL_EXEC_OUTPUT_TOO_LARGE"`, `"VAEL_EXEC_IO"`) if the handle is disposed, timeout expires, or output exceeds bounds.
     * @example
     * ```ts
     * import { spawn } from "vael:exec";
     *
     * await using child = spawn("cat");
     * await child.writeStdin("buffered\n");
     * const out = await child.waitWithOutput();
     * console.log(out.text().trim());
     * ```
     * @example
     * ```ts
     * import { spawn } from "vael:exec";
     *
     * await using child = spawn("echo", ["bounded"]);
     * const out = await child.waitWithOutput({ timeoutMs: 2_000, maxOutputBytes: 65_536 });
     * console.log(out.success, out.truncated);
     * ```
     * @since 0.0.0-alpha.2
     */
    waitWithOutput(options?: {
      /** Maximum bytes captured per output stream. @since 0.0.0-alpha.2 */
      maxOutputBytes?: number;
      /** Finite timeout in milliseconds. @since 0.0.0-alpha.2 */
      timeout?: number;
      /** Alias for `timeout` in milliseconds. @since 0.0.0-alpha.2 */
      timeoutMs?: number;
      /** Aborts the wait and escalates termination. @since 0.0.0-alpha.2 */
      signal?: AbortSignal;
    }): Promise<Output>;

    /**
     * Alias for `waitWithOutput()`.
     *
     * @returns Promise resolving to captured `Output`.
     * @throws {CommandError} (`"VAEL_EXEC_INVALID_ARGUMENT"`, `"VAEL_EXEC_TIMEOUT"`, `"VAEL_EXEC_OUTPUT_TOO_LARGE"`, `"VAEL_EXEC_IO"`) if the handle is disposed, timeout expires, or output exceeds bounds.
     * @example
     * ```ts
     * import { spawn } from "vael:exec";
     *
     * await using child = spawn("echo", ["done"]);
     * const out = await child.output();
     * console.log(out.text().trim());
     * ```
     * @since 0.0.0-alpha.2
     */
    output(): Promise<Output>;

    /**
     * Dispose the child handle when leaving an `await using` block by sending
     * `"SIGTERM"` if still running and waiting for exit.
     *
     * @returns Promise resolving once the subprocess has been reaped.
     * @example
     * ```ts
     * import { spawn } from "vael:exec";
     *
     * {
     *   await using child = spawn("sleep", ["60"]);
     *   console.log(child.pid);
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * Active OS advisory file lock guard returned by `lockFile` and `lockFileSync`.
   *
   * Releases the underlying lock when `unlock()` is called or when disposed via
   * `using` (`[Symbol.dispose]()`).
   *
   * @since 0.0.0-alpha.2
   */
  export class FileLock {
    /**
     * Target lock file path associated with this guard.
     *
     * @since 0.0.0-alpha.2
     */
    readonly path: string;

    /**
     * Lock sharing mode held by this guard (`"shared"` or `"exclusive"`).
     *
     * @since 0.0.0-alpha.2
     */
    readonly mode: LockMode;

    /**
     * `true` while the advisory OS lock is currently held by this guard.
     *
     * @since 0.0.0-alpha.2
     */
    readonly locked: boolean;

    /**
     * Explicitly unlock and close the underlying file handle. Idempotent on
     * subsequent calls after release.
     *
     * @throws {Error} (`"VAEL_EXEC_IO"`) if the OS unlock operation fails.
     * @example
     * ```ts
     * import { lockFileSync } from "vael:exec";
     *
     * const lock = lockFileSync("./job.lock");
     * lock.unlock();
     * console.log(lock.locked); // false
     * ```
     * @since 0.0.0-alpha.2
     */
    unlock(): void;

    /**
     * Release the advisory file lock when exiting a `using` scope.
     *
     * @example
     * ```ts
     * import { lockFileSync } from "vael:exec";
     *
     * {
     *   using lock = lockFileSync("./state.lock");
     *   console.log(lock.locked, lock.mode); // true "exclusive"
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.dispose](): void;

    /**
     * Release the advisory file lock when exiting an `await using` scope.
     *
     * @returns Promise resolving after unlocking.
     * @example
     * ```ts
     * import { lockFile } from "vael:exec";
     *
     * {
     *   await using lock = await lockFile("./state.lock");
     *   console.log(lock.locked, lock.path);
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * Create a fluent `Command` builder without executing it.
   *
   * @param program Executable name/path or `[program, ...args]` array.
   * @param argsOrOptions Optional literal argument array or command configuration.
   * @param options Optional command configuration when `argsOrOptions` is an argument array.
   * @returns Configured `Command` builder.
   * @throws {Error} (`"VAEL_EXEC_INVALID_ARGUMENT"`) if `program` is empty or contains NUL bytes.
   * @example
   * ```ts
   * import { cmd } from "vael:exec";
   *
   * const command = cmd("env").envClear().env("FOO", "bar");
   * console.log(command.toArgs());
   * ```
   * @example
   * ```ts
   * import { cmd } from "vael:exec";
   *
   * const out = await cmd("git", ["status", "--short"], { cwd: "." }).output();
   * console.log(out.success);
   * ```
   * @example
   * ```ts
   * import { cmd } from "vael:exec";
   *
   * const out = cmd(["echo", "hello"], { timeoutMs: 1_000 }).execSync();
   * console.log(out.text().trim());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function cmd(program: string, options?: CommandOptions): Command;
  export function cmd(
    program: string,
    args: readonly string[],
    options?: CommandOptions,
  ): Command;
  export function cmd(argv: readonly string[], options?: CommandOptions): Command;

  /**
   * Execute a command asynchronously and capture `stdout` and `stderr`
   * (defaulting `stdin` to `"null"` and `stdout`/`stderr` to `"piped"`).
   *
   * Available in both `vjs` (`vaeljs`) and native `vjs-lite` (`vaeljs-lite`);
   * not available on `wasm32`.
   *
   * @param command Configured `Command` builder.
   * @returns Promise resolving to captured `Output`.
   * @throws {NotFoundOnPathError} if the executable cannot be found.
   * @throws {Error} with `code: ExecErrorCode` on invalid arguments, timeout, or output overflow.
   * @example
   * ```ts
   * import { cmd, exec } from "vael:exec";
   *
   * const out = await exec(cmd("echo").arg("from-builder"));
   * console.log(out.validate().text().trim());
   * ```
   * @example
   * ```ts
   * import { exec } from "vael:exec";
   *
   * const out = await exec(["uname", "-s"], { timeoutMs: 2_000 });
   * console.log(out.text().trim());
   * ```
   * @example
   * ```ts
   * import { exec } from "vael:exec";
   *
   * const out = await exec("git", ["rev-parse", "--abbrev-ref", "HEAD"], { cwd: "." });
   * console.log(out.text().trim());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function exec(command: Command): Promise<Output>;

  /**
   * Execute an `[program, ...args]` argv array asynchronously and capture
   * `stdout` and `stderr`.
   *
   * @param argv Non-empty `[program, ...args]` array (never shell-expanded).
   * @param options Optional working directory, environment, stdio, and limits.
   * @returns Promise resolving to captured `Output`.
   * @since 0.0.0-alpha.2
   */
  export function exec(argv: readonly string[], options?: CommandOptions): Promise<Output>;

  /**
   * Execute `program` asynchronously with optional `CommandOptions`.
   *
   * @param program Executable name or path.
   * @param options Optional arguments, working directory, environment, stdio, and limits.
   * @returns Promise resolving to captured `Output`.
   * @since 0.0.0-alpha.2
   */
  export function exec(program: string, options?: CommandOptions): Promise<Output>;

  /**
   * Execute `program` with `args` asynchronously and capture `stdout` and `stderr`.
   *
   * @param program Executable name or path.
   * @param args Literal argv arguments.
   * @param options Optional working directory, environment, stdio, and limits.
   * @returns Promise resolving to captured `Output`.
   * @since 0.0.0-alpha.2
   */
  export function exec(
    program: string,
    args: readonly string[],
    options?: CommandOptions,
  ): Promise<Output>;

  /**
   * Execute a command synchronously and capture `stdout` and `stderr`
   * (defaulting `stdin` to `"null"` and `stdout`/`stderr` to `"piped"`).
   *
   * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`).
   *
   * @param command Configured `Command` builder.
   * @returns Captured `Output`.
   * @throws {NotFoundOnPathError} if the executable cannot be found.
   * @throws {Error} with `code: ExecErrorCode` on invalid arguments, timeout, or output overflow.
   * @example
   * ```ts
   * import { cmd, execSync } from "vael:exec";
   *
   * const out = execSync(cmd("echo").arg("sync"));
   * console.log(out.text().trim());
   * ```
   * @example
   * ```ts
   * import { execSync } from "vael:exec";
   *
   * const out = execSync(["echo", "argv"]);
   * console.log(out.validate().text().trim());
   * ```
   * @example
   * ```ts
   * import { execSync } from "vael:exec";
   *
   * const out = execSync("pwd", { cwd: "/tmp" });
   * console.log(out.text().trim());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function execSync(command: Command): Output;

  /**
   * Execute an `[program, ...args]` argv array synchronously and capture
   * `stdout` and `stderr`.
   *
   * @param argv Non-empty `[program, ...args]` array (never shell-expanded).
   * @param options Optional working directory, environment, stdio, and limits.
   * @returns Captured `Output`.
   * @since 0.0.0-alpha.2
   */
  export function execSync(argv: readonly string[], options?: CommandOptions): Output;

  /**
   * Execute `program` synchronously with optional `CommandOptions`.
   *
   * @param program Executable name or path.
   * @param options Optional arguments, working directory, environment, stdio, and limits.
   * @returns Captured `Output`.
   * @since 0.0.0-alpha.2
   */
  export function execSync(program: string, options?: CommandOptions): Output;

  /**
   * Execute `program` with `args` synchronously and capture `stdout` and `stderr`.
   *
   * @param program Executable name or path.
   * @param args Literal argv arguments.
   * @param options Optional working directory, environment, stdio, and limits.
   * @returns Captured `Output`.
   * @since 0.0.0-alpha.2
   */
  export function execSync(
    program: string,
    args: readonly string[],
    options?: CommandOptions,
  ): Output;

  /**
   * Execute a command asynchronously with inherited standard streams by default
   * and return exit status metadata.
   *
   * Available in both `vjs` (`vaeljs`) and native `vjs-lite` (`vaeljs-lite`);
   * not available on `wasm32`.
   *
   * @param command Configured `Command` builder.
   * @returns Promise resolving to `CommandStatus`.
   * @throws {TypeError} on invalid arguments.
   * @throws {NotFoundOnPathError} if the executable cannot be found.
   * @throws {CommandError} (`"VAEL_EXEC_NOT_FOUND"`, `"VAEL_EXEC_PERMISSION_DENIED"`, `"VAEL_EXEC_TIMEOUT"`, `"VAEL_EXEC_IO"`) on spawn or timeout failure.
   * @example
   * ```ts
   * import { cmd, run } from "vael:exec";
   *
   * const status = await run(cmd("true"));
   * console.log(status.success, status.code); // true 0
   * ```
   * @example
   * ```ts
   * import { run } from "vael:exec";
   *
   * const status = await run(["echo", "running"], { stdout: "null" });
   * console.log(status.success);
   * ```
   * @example
   * ```ts
   * import { run } from "vael:exec";
   *
   * const status = await run("ls", ["-la"], { cwd: "/tmp", stdout: "null" });
   * console.log(status.code);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function run(command: Command): Promise<CommandStatus>;

  /**
   * Execute an `[program, ...args]` argv array asynchronously with inherited
   * standard streams by default.
   *
   * @param argv Non-empty `[program, ...args]` array.
   * @param options Optional command configuration.
   * @returns Promise resolving to `CommandStatus`.
   * @since 0.0.0-alpha.2
   */
  export function run(argv: readonly string[], options?: CommandOptions): Promise<CommandStatus>;

  /**
   * Execute `program` asynchronously with inherited standard streams by default.
   *
   * @param program Executable name or path.
   * @param options Optional command configuration.
   * @returns Promise resolving to `CommandStatus`.
   * @since 0.0.0-alpha.2
   */
  export function run(program: string, options?: CommandOptions): Promise<CommandStatus>;

  /**
   * Execute `program` with `args` asynchronously with inherited standard
   * streams by default.
   *
   * @param program Executable name or path.
   * @param args Literal argv arguments.
   * @param options Optional command configuration.
   * @returns Promise resolving to `CommandStatus`.
   * @since 0.0.0-alpha.2
   */
  export function run(
    program: string,
    args: readonly string[],
    options?: CommandOptions,
  ): Promise<CommandStatus>;

  /**
   * Execute a command synchronously with inherited standard streams by default
   * and return exit status metadata.
   *
   * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`).
   *
   * @param command Configured `Command` builder.
   * @returns `CommandStatus`.
   * @throws {TypeError} on invalid arguments.
   * @throws {NotFoundOnPathError} if the executable cannot be found.
   * @throws {CommandError} (`"VAEL_EXEC_NOT_FOUND"`, `"VAEL_EXEC_PERMISSION_DENIED"`, `"VAEL_EXEC_TIMEOUT"`, `"VAEL_EXEC_IO"`) on spawn or timeout failure.
   * @example
   * ```ts
   * import { cmd, runSync } from "vael:exec";
   *
   * const status = runSync(cmd("true"));
   * console.log(status.success); // true
   * ```
   * @example
   * ```ts
   * import { runSync } from "vael:exec";
   *
   * const status = runSync(["echo", "hello"], { stdout: "null" });
   * console.log(status.code); // 0
   * ```
   * @example
   * ```ts
   * import { runSync } from "vael:exec";
   *
   * const status = runSync("ls", ["/tmp"], { stdout: "null" });
   * console.log(status.success);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function runSync(command: Command): CommandStatus;

  /**
   * Execute an `[program, ...args]` argv array synchronously with inherited
   * standard streams by default.
   *
   * @param argv Non-empty `[program, ...args]` array.
   * @param options Optional command configuration.
   * @returns `CommandStatus`.
   * @since 0.0.0-alpha.2
   */
  export function runSync(argv: readonly string[], options?: CommandOptions): CommandStatus;

  /**
   * Execute `program` synchronously with inherited standard streams by default.
   *
   * @param program Executable name or path.
   * @param options Optional command configuration.
   * @returns `CommandStatus`.
   * @since 0.0.0-alpha.2
   */
  export function runSync(program: string, options?: CommandOptions): CommandStatus;

  /**
   * Execute `program` with `args` synchronously with inherited standard
   * streams by default.
   *
   * @param program Executable name or path.
   * @param args Literal argv arguments.
   * @param options Optional command configuration.
   * @returns `CommandStatus`.
   * @since 0.0.0-alpha.2
   */
  export function runSync(
    program: string,
    args: readonly string[],
    options?: CommandOptions,
  ): CommandStatus;

  /**
   * Spawn a `Command` as a managed `ChildProcess` handle with piped streams by
   * default.
   *
   * Available in both `vjs` (`vaeljs`) and native `vjs-lite` (`vaeljs-lite`);
   * not available on `wasm32`.
   *
   * @param command Configured `Command` builder.
   * @returns Spawned `ChildProcess` handle.
   * @throws {TypeError} on invalid arguments.
   * @throws {NotFoundOnPathError} if the executable cannot be found.
   * @throws {CommandError} (`"VAEL_EXEC_NOT_FOUND"`, `"VAEL_EXEC_PERMISSION_DENIED"`, `"VAEL_EXEC_INVALID_ARGUMENT"`, `"VAEL_EXEC_IO"`) on spawn failure.
   * @example
   * ```ts
   * import { cmd, spawn } from "vael:exec";
   *
   * await using child = spawn(cmd("cat"));
   * await child.writeStdin("hello\n");
   * child.closeStdin();
   * console.log((await child.waitWithOutput()).text().trim());
   * ```
   * @example
   * ```ts
   * import { spawn } from "vael:exec";
   *
   * await using child = spawn(["echo", "streamed"]);
   * console.log((await child.output()).text().trim());
   * ```
   * @example
   * ```ts
   * import { spawn } from "vael:exec";
   *
   * await using child = spawn("wc", ["-w"]);
   * await child.writeStdin("one two three");
   * child.closeStdin();
   * console.log((await child.waitWithOutput()).text().trim()); // "3"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function spawn(command: Command): ChildProcess;

  /**
   * Spawn an `[program, ...args]` argv array as a managed `ChildProcess` handle.
   *
   * @param argv Non-empty `[program, ...args]` array.
   * @param options Optional command configuration.
   * @returns Spawned `ChildProcess` handle.
   * @since 0.0.0-alpha.2
   */
  export function spawn(argv: readonly string[], options?: CommandOptions): ChildProcess;

  /**
   * Spawn `program` as a managed `ChildProcess` handle.
   *
   * @param program Executable name or path.
   * @param options Optional command configuration.
   * @returns Spawned `ChildProcess` handle.
   * @since 0.0.0-alpha.2
   */
  export function spawn(program: string, options?: CommandOptions): ChildProcess;

  /**
   * Spawn `program` with `args` as a managed `ChildProcess` handle.
   *
   * @param program Executable name or path.
   * @param args Literal argv arguments.
   * @param options Optional command configuration.
   * @returns Spawned `ChildProcess` handle.
   * @since 0.0.0-alpha.2
   */
  export function spawn(
    program: string,
    args: readonly string[],
    options?: CommandOptions,
  ): ChildProcess;

  /**
   * Split a single command-line string into argv tokens with quote-aware,
   * shell-free parsing (`'...'` / `"..."` quotes and backslash escapes are
   * honored; `;`, `|`, `&&`, `||`, `$(...)`, and backticks stay literal).
   *
   * This is the exact splitting applied when `Command` / `cmd` / `exec` /
   * `execSync` / `run` / `runSync` / `spawn` receive a string program with no
   * explicit `args` array. Array form and explicit `args` arrays are never
   * split.
   *
   * @param commandLine Command-line string (max 256 KiB, no NUL bytes).
   * @returns Fresh plain array of token strings, starting with the program.
   * @throws {CommandError} (`"VAEL_EXEC_INVALID_ARGUMENT"`) on empty or
   *   whitespace-only input, unclosed quotes, NUL bytes, or oversized input.
   * @example
   * ```ts
   * import { splitArgs } from "vael:exec";
   *
   * console.log(splitArgs("git config --list")); // ["git", "config", "--list"]
   * console.log(splitArgs("echo 'hello world' \"a b\"")); // ["echo", "hello world", "a b"]
   * console.log(splitArgs("echo a;b $(x)")); // ["echo", "a;b", "$(x)"]
   * ```
   * @since 0.0.0-alpha.24
   */
  export function splitArgs(commandLine: string): string[];

  /**
   * Asynchronously find the first executable matching `name` on `PATH`
   * (optionally prepended by `prependPath`).
   *
   * Available in both `vjs` (`vaeljs`) and native `vjs-lite` (`vaeljs-lite`);
   * not available on `wasm32`.
   *
   * @param name Bare executable name or explicit path.
   * @param prependPath Optional `PATH`-formatted prefix searched before `PATH`.
   * @returns Promise resolving to the resolved executable path, or `null` if not found.
   * @throws {Error} (`"VAEL_EXEC_INVALID_ARGUMENT"`) if `name` is empty or contains NUL bytes.
   * @example
   * ```ts
   * import { which } from "vael:exec";
   *
   * const gitPath = await which("git");
   * console.log(gitPath);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function which(
    name: string,
    prependPath?: string | { readonly prependPath?: string },
  ): Promise<string | null>;

  /**
   * Synchronously find the first executable matching `name` on `PATH`
   * (optionally prepended by `prependPath`).
   *
   * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`).
   *
   * @param name Bare executable name or explicit path.
   * @param prependPath Optional `PATH`-formatted prefix or options object `{ prependPath? }`.
   * @returns Resolved executable path, or `null` if not found.
   * @throws {Error} (`"VAEL_EXEC_INVALID_ARGUMENT"`) if `name` is empty or contains NUL bytes.
   * @example
   * ```ts
   * import { whichSync } from "vael:exec";
   *
   * const shPath = whichSync("sh", { prependPath: "/usr/local/bin" });
   * console.log(shPath);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function whichSync(
    name: string,
    prependPath?: string | { readonly prependPath?: string },
  ): string | null;

  /**
   * Asynchronously find all executables matching `name` across `prependPath`
   * and `PATH` in search order.
   *
   * Available in both `vjs` (`vaeljs`) and native `vjs-lite` (`vaeljs-lite`);
   * not available on `wasm32`.
   *
   * @param name Bare executable name or explicit path.
   * @param prependPath Optional `PATH`-formatted prefix or options object `{ prependPath? }`.
   * @returns Promise resolving to an array of matching executable paths.
   * @throws {Error} (`"VAEL_EXEC_INVALID_ARGUMENT"`) if `name` is empty or contains NUL bytes.
   * @example
   * ```ts
   * import { whichAll } from "vael:exec";
   *
   * const bins = await whichAll("python3");
   * console.log(bins);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function whichAll(
    name: string,
    prependPath?: string | { readonly prependPath?: string },
  ): Promise<string[]>;

  /**
   * Synchronously find all executables matching `name` across `prependPath`
   * and `PATH` in search order.
   *
   * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`).
   *
   * @param name Bare executable name or explicit path.
   * @param prependPath Optional `PATH`-formatted prefix or options object `{ prependPath? }`.
   * @returns Array of matching executable paths in search order.
   * @throws {Error} (`"VAEL_EXEC_INVALID_ARGUMENT"`) if `name` is empty or contains NUL bytes.
   * @example
   * ```ts
   * import { whichAllSync } from "vael:exec";
   *
   * const bins = whichAllSync("sh");
   * console.log(bins.length);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function whichAllSync(
    name: string,
    prependPath?: string | { readonly prependPath?: string },
  ): string[];

  /**
   * Asynchronously acquire an OS advisory file lock on `path` (rejecting
   * symbolic links).
   *
   * Available in both `vjs` (`vaeljs`) and native `vjs-lite` (`vaeljs-lite`);
   * not available on `wasm32`.
   *
   * @param path Target lock file path (must not be a symlink or end with `.`).
   * @param options Optional `{ mode, create, nonBlocking, timeout }` settings.
   * @returns Promise resolving to an active `FileLock` guard.
   * @throws {Error} with `code` `"VAEL_EXEC_LOCK_WOULD_BLOCK"`, `"VAEL_EXEC_LOCK_TIMEOUT"`, `"VAEL_EXEC_INVALID_ARGUMENT"`, or `"VAEL_EXEC_IO"`.
   * @example
   * ```ts
   * import { lockFile } from "vael:exec";
   *
   * await using lock = await lockFile("./deploy.lock");
   * console.log(lock.mode, lock.locked); // "exclusive" true
   * ```
   * @example
   * ```ts
   * import { lockFile } from "vael:exec";
   *
   * const lock = await lockFile("./cache.lock", { mode: "shared", timeout: 2_000 });
   * try {
   *   console.log(lock.mode);
   * } finally {
   *   lock.unlock();
   * }
   * ```
   * @since 0.0.0-alpha.2
   */
  export function lockFile(path: string, options?: LockOptions): Promise<FileLock>;

  /**
   * Synchronously acquire an OS advisory file lock on `path` (rejecting
   * symbolic links).
   *
   * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`).
   *
   * @param path Target lock file path (must not be a symlink or end with `.`).
   * @param options Optional `{ mode, create, nonBlocking, timeout }` settings.
   * @returns Active `FileLock` guard.
   * @throws {Error} with `code` `"VAEL_EXEC_LOCK_WOULD_BLOCK"`, `"VAEL_EXEC_LOCK_TIMEOUT"`, `"VAEL_EXEC_INVALID_ARGUMENT"`, or `"VAEL_EXEC_IO"`.
   * @example
   * ```ts
   * import { lockFileSync } from "vael:exec";
   *
   * const lock = lockFileSync("./service.lock", { mode: "exclusive", nonBlocking: true });
   * try {
   *   // critical section
   * } finally {
   *   lock.unlock();
   * }
   * ```
   * @example
   * ```ts
   * import { lockFileSync } from "vael:exec";
   *
   * using lock = lockFileSync("./reader.lock", { mode: "shared", timeout: 1_000 });
   * console.log(lock.locked, lock.path);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function lockFileSync(path: string, options?: LockOptions): FileLock;

  /**
   * Executable registry for resolving and caching platform binary paths.
   *
   * @since 0.0.0-alpha.2
   */
  export class PathFinder {
    /**
     * Register or update executable lookup configuration under `name`.
     *
     * @param name Registry key name.
     * @param options Validated `PathFinderOptions` configuration.
     * @returns `this` for chaining.
     * @throws {TypeError} if `name` or `options` is invalid.
     * @example
     * ```ts
     * import { PathFinder } from "vael:exec";
     *
     * const finder = new PathFinder().set("git", {
     *   name: "git",
     *   envVariable: "GIT_BIN",
     *   linux: ["/usr/bin/git"],
     * });
     * console.log(finder.has("git")); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    set(name: string, options: PathFinderOptions): this;

    /**
     * Retrieve a shallow clone of the entry registered under exact key `name`.
     *
     * @param name Registry key name.
     * @returns Cloned `PathFinderOptions` or `undefined`.
     * @example
     * ```ts
     * import { PathFinder } from "vael:exec";
     *
     * const finder = new PathFinder().set("sh", { name: "sh" });
     * console.log(finder.get("sh")?.name); // "sh"
     * ```
     * @since 0.0.0-alpha.2
     */
    get(name: string): PathFinderOptions | undefined;

    /**
     * Return `true` if exact key `name` is registered.
     *
     * @param name Registry key name.
     * @example
     * ```ts
     * import { PathFinder } from "vael:exec";
     *
     * const finder = new PathFinder().set("tar", { name: "tar" });
     * console.log(finder.has("tar"), finder.has("missing")); // true false
     * ```
     * @since 0.0.0-alpha.2
     */
    has(name: string): boolean;

    /**
     * Delete exact key `name` from the registry.
     *
     * @param name Registry key name.
     * @returns `true` if an entry was removed.
     * @example
     * ```ts
     * import { PathFinder } from "vael:exec";
     *
     * const finder = new PathFinder().set("tar", { name: "tar" });
     * console.log(finder.delete("tar")); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    delete(name: string): boolean;

    /**
     * Remove all entries from the registry.
     *
     * @example
     * ```ts
     * import { PathFinder } from "vael:exec";
     *
     * const finder = new PathFinder().set("tar", { name: "tar" });
     * finder.clear();
     * console.log(finder.has("tar")); // false
     * ```
     * @since 0.0.0-alpha.2
     */
    clear(): void;

    /**
     * Find a registered entry by exact key, `options.name`, `options.cached`,
     * or ASCII case-insensitive match.
     *
     * @param name Executable key, name, or cached path.
     * @returns Cloned `PathFinderOptions` or `undefined`.
     * @example
     * ```ts
     * import { PathFinder } from "vael:exec";
     *
     * const finder = new PathFinder().set("Git", { name: "git" });
     * console.log(finder.find("git")?.name); // "git"
     * ```
     * @since 0.0.0-alpha.2
     */
    find(name: string): PathFinderOptions | undefined;

    /**
     * Synchronously resolve `name` to an executable file path via env
     * overrides, cache, `PATH`, and platform fallback candidates.
     *
     * @param name Executable key or name.
     * @returns Resolved executable path, or `undefined` if not found.
     * @throws {TypeError} if `name` is not a string or arity is wrong.
     * @example
     * ```ts
     * import { pathFinder } from "vael:exec";
     *
     * console.log(pathFinder.findExeSync("sh"));
     * ```
     * @since 0.0.0-alpha.2
     */
    findExeSync(name: string): string | undefined;

    /**
     * Asynchronously resolve `name` to an executable file path via env
     * overrides, cache, `PATH`, and platform fallback candidates.
     *
     * Available in both `vjs` (`vaeljs`) and native `vjs-lite` (`vaeljs-lite`);
     * not available on `wasm32`.
     *
     * @param name Executable key or name.
     * @returns Promise resolving to the executable path, or `undefined`.
     * @throws {TypeError} if `name` is not a string or arity is wrong.
     * @example
     * ```ts
     * import { pathFinder } from "vael:exec";
     *
     * console.log(await pathFinder.findExe("git"));
     * ```
     * @since 0.0.0-alpha.2
     */
    findExe(name: string): Promise<string | undefined>;
  }

  /**
   * Default singleton `PathFinder` registry consulted automatically when
   * executing a `Command` whose program matches a registered entry.
   *
   * @since 0.0.0-alpha.2
   */
  export const pathFinder: PathFinder;

  /**
   * Register a global command execution logging / audit handler.
   *
   * @param handler Callback invoked right before any command spawns.
   * @returns Disposable `CommandLogSubscription` guard.
   * @throws {TypeError} if `handler` is not a function.
   * @example
   * ```ts
   * import { addLogger, execSync } from "vael:exec";
   *
   * using _sub = addLogger((file, args) => console.log(file, args));
   * execSync("echo", ["hello"]);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function addLogger(handler: CommandLogHandler): CommandLogSubscription;

  /**
   * Unregister all global command execution log handlers and mark existing
   * subscriptions inactive.
   *
   * @example
   * ```ts
   * import { addLogger, clearLoggers } from "vael:exec";
   *
   * const sub = addLogger((file) => console.log(file));
   * clearLoggers();
   * console.log(sub.active); // false
   * ```
   * @since 0.0.0-alpha.2
   */
  export function clearLoggers(): void;
}
