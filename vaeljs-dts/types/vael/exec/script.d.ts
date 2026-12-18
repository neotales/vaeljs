/**
 * Portable command scripts (`.vrun`) executed without invoking an external
 * shell: pipelines (`|`), short-circuit chains (`&&` / `||`), environment
 * assignments (`export` / `unset`), conditionals, and redirections, backed by
 * `neotales-exec-script`.
 *
 * Available in both `vjs` (`vaeljs`) and native `vjs-lite` (`vaeljs-lite`);
 * not available on `wasm32`. Source is capped at 2 MiB and output capture at
 * the `vael:exec` defaults (16 MiB per stream, 64 MiB hard cap).
 *
 * @example
 * ```ts
 * import { exec, execSync, validate } from "vael:exec/script";
 *
 * validate("echo hello | cat");
 * const out = execSync("export NAME=world; echo hello $NAME");
 * console.log(out.text().trim(), out.isOk(), out.env.NAME);
 *
 * const piped = await exec("printf 'a\\nb\\n' | cat");
 * console.log(piped.lines());
 * ```
 *
 * @since 0.0.0-alpha.24
 */
declare module "vael:exec/script" {
  /**
   * Options accepted by `exec`, `execSync`, `run`, `runSync`, `execFile`,
   * `execFileSync`, `runFile`, and `runFileSync` in `"vael:exec/script"`.
   *
   * @since 0.0.0-alpha.24
   */
  export interface ScriptOptions {
    /**
     * Working directory for the script (inherits parent cwd when omitted).
     * @since 0.0.0-alpha.24
     */
    cwd?: string;

    /**
     * Environment variables set before the script starts. An explicit
     * `undefined` value removes that key.
     * @since 0.0.0-alpha.24
     */
    env?: Record<string, string | undefined>;

    /**
     * Environment variable names to remove before the script starts.
     * @since 0.0.0-alpha.24
     */
    envRemove?: readonly string[];

    /**
     * Clear all inherited environment variables before applying `env`
     * (default `false`).
     * @since 0.0.0-alpha.24
     */
    clearEnv?: boolean;

    /**
     * Positional arguments available to the script (`$1`, `$@`, ...).
     * @since 0.0.0-alpha.24
     */
    args?: readonly string[];

    /**
     * Finite positive execution timeout in milliseconds (maximum 600000).
     * @since 0.0.0-alpha.24
     */
    timeout?: number;

    /**
     * Alias of canonical `timeout`. Mutually exclusive with `timeout`.
     * @since 0.0.0-alpha.24
     */
    timeoutMs?: number;

    /**
     * Maximum bytes retained per captured stream (default 16 MiB,
     * hard cap 64 MiB). Excess bytes are discarded and reported via
     * `stdoutTruncated` / `stderrTruncated`.
     * @since 0.0.0-alpha.24
     */
    maxOutputBytes?: number;

    /**
     * Whether unredirected stdio is inherited instead of captured
     * (default `false` for `exec*`, `true` for `run*`).
     * @since 0.0.0-alpha.24
     */
    inheritStdio?: boolean;

    /**
     * Aborts the script. An already-aborted signal prevents script
     * execution, while aborting an in-flight async script promptly
     * rejects the returned Promise with `VAEL_EXEC_ABORTED` (while the
     * underlying synchronous `.vrun` interpreter step may finish up to
     * its configured `timeoutMs`).
     * @since 0.0.0-alpha.24
     */
    signal?: AbortSignal;
  }

  /**
   * Error thrown by `"vael:exec/script"` operations. This is the same
   * `CommandError` class as `"vael:exec"`.
   *
   * @since 0.0.0-alpha.24
   */
  export class CommandError extends Error {
    /** Error name (`"CommandError"`). @since 0.0.0-alpha.24 */
    override name: "CommandError";
    /** Machine-readable `VAEL_EXEC_*` error code. @since 0.0.0-alpha.24 */
    readonly code: string;
    /** Exit status code from the failed script, when available. @since 0.0.0-alpha.24 */
    readonly exitCode?: number;
    /** `true` when the failure resulted from exceeding `timeout`. @since 0.0.0-alpha.24 */
    readonly timedOut: boolean;
    /** Captured `ScriptOutput` from the failed script, when available. @since 0.0.0-alpha.24 */
    readonly output?: ScriptOutput;
    /**
     * Construct a `CommandError`.
     *
     * @param code Machine-readable error code string.
     * @param message Human-readable error message.
     * @param options Optional failure metadata.
     * @example
     * ```ts
     * import { CommandError } from "vael:exec/script";
     *
     * const err = new CommandError("VAEL_EXEC_NON_ZERO", "script failed", { exitCode: 3 });
     * console.log(err.code, err.exitCode);
     * ```
     * @since 0.0.0-alpha.24
     */
    constructor(code: string, message: string, options?: {
      exitCode?: number;
      signal?: string | null;
      timedOut?: boolean;
      output?: ScriptOutput;
      fileName?: string;
    });
  }

  /**
   * Captured result of a script execution, mirroring `Output` ergonomics
   * plus the final script environment and truncation flags.
   *
   * @since 0.0.0-alpha.24
   */
  export class ScriptOutput {
    /** Exit code of the final statement. @since 0.0.0-alpha.24 */
    readonly code: number;
    /** Termination signal name, or `null`. @since 0.0.0-alpha.24 */
    readonly signal: string | null;
    /** `true` when the script finished with code `0`. @since 0.0.0-alpha.24 */
    readonly success: boolean;
    /** `true` when execution exceeded `timeout`. @since 0.0.0-alpha.24 */
    readonly timedOut: boolean;
    /** Captured standard output bytes. @since 0.0.0-alpha.24 */
    readonly stdout: Uint8Array;
    /** Captured standard error bytes. @since 0.0.0-alpha.24 */
    readonly stderr: Uint8Array;
    /** `true` when stdout bytes were discarded at the capture cap. @since 0.0.0-alpha.24 */
    readonly stdoutTruncated: boolean;
    /** `true` when stderr bytes were discarded at the capture cap. @since 0.0.0-alpha.24 */
    readonly stderrTruncated: boolean;
    /** Final script environment (frozen plain object). @since 0.0.0-alpha.24 */
    readonly env: Readonly<Record<string, string>>;

    /**
     * Whether the script finished with code `0` and did not time out.
     *
     * @example
     * ```ts
     * import { execSync } from "vael:exec/script";
     *
     * console.log(execSync("true").isOk()); // true
     * console.log(execSync("false").isOk()); // false
     * ```
     * @since 0.0.0-alpha.24
     */
    isOk(): boolean;

    /**
     * Decode captured `stdout` as UTF-8 (lossy).
     * @example
     * ```ts
     * import { execSync } from "vael:exec/script";
     *
     * console.log(execSync("echo hi").text().trim()); // "hi"
     * ```
     * @since 0.0.0-alpha.24
     */
    text(): string;

    /**
     * Split decoded `stdout` into lines.
     * @example
     * ```ts
     * import { execSync } from "vael:exec/script";
     *
     * console.log(execSync("printf 'a\\nb\\n'").lines()); // ["a", "b"]
     * ```
     * @since 0.0.0-alpha.24
     */
    lines(): string[];

    /**
     * Decode captured `stderr` as UTF-8 (lossy).
     *
     * @example
     * ```ts
     * import { execSync } from "vael:exec/script";
     *
     * console.log(execSync("echo warn >&2").errorText().trim());
     * ```
     * @since 0.0.0-alpha.24
     */
    errorText(): string;

    /**
     * Split decoded `stderr` into lines.
     *
     * @example
     * ```ts
     * import { execSync } from "vael:exec/script";
     *
     * console.log(execSync("printf 'e1\\ne2\\n' >&2").errorLines());
     * ```
     * @since 0.0.0-alpha.24
     */
    errorLines(): string[];

    /**
     * Parse decoded `stdout` as JSON.
     *
     * @example
     * ```ts
     * import { execSync } from "vael:exec/script";
     *
     * console.log(execSync("echo '{\"ok\":true}'").json());
     * ```
     * @since 0.0.0-alpha.24
     */
    json<T = unknown>(): T;

    /**
     * Parse decoded `stderr` as JSON.
     *
     * @example
     * ```ts
     * import { execSync } from "vael:exec/script";
     *
     * console.log(execSync("echo '{\"err\":\"bad\"}' >&2").errorJson());
     * ```
     * @since 0.0.0-alpha.24
     */
    errorJson<T = unknown>(): T;

    /**
     * Assert the script succeeded, returning `this` or throwing `CommandError`.
     *
     * @param predicate Optional exit-code predicate.
     * @param failOnStderr If `true`, throw when `stderr` is non-empty.
     * @returns `this` when validation passes.
     * @example
     * ```ts
     * import { execSync } from "vael:exec/script";
     *
     * console.log(execSync("echo ok").validate().text().trim()); // "ok"
     * ```
     * @since 0.0.0-alpha.24
     */
    validate(predicate?: (code: number) => boolean, failOnStderr?: boolean): this;
  }

  /**
   * Execute inline script `source`, capturing stdout/stderr.
   *
   * @param source Portable script source (max 2 MiB, no NUL bytes).
   * @param options Optional `ScriptOptions` (or positional `args` array plus options).
   * @returns Promise resolving to captured `ScriptOutput`.
   * @example
   * ```ts
   * import { exec } from "vael:exec/script";
   *
   * const out = await exec("echo a | cat && echo done");
   * console.log(out.lines());
   * ```
   * @since 0.0.0-alpha.24
   */
  export function exec(source: string, options?: ScriptOptions): Promise<ScriptOutput>;
  export function exec(source: string, args: readonly string[], options?: ScriptOptions): Promise<ScriptOutput>;

  /**
   * Execute inline script `source` synchronously, capturing stdout/stderr.
   *
   * @example
   * ```ts
   * import { execSync } from "vael:exec/script";
   *
   * console.log(execSync("echo sync").text().trim()); // "sync"
   * ```
   * @since 0.0.0-alpha.24
   */
  export function execSync(source: string, options?: ScriptOptions): ScriptOutput;
  export function execSync(source: string, args: readonly string[], options?: ScriptOptions): ScriptOutput;

  /**
   * Execute inline script `source`, inheriting stdio by default.
   *
   * @example
   * ```ts
   * import { run } from "vael:exec/script";
   *
   * const out = await run("echo inherited");
   * console.log(out.isOk());
   * ```
   * @since 0.0.0-alpha.24
   */
  export function run(source: string, options?: ScriptOptions): Promise<ScriptOutput>;
  export function run(source: string, args: readonly string[], options?: ScriptOptions): Promise<ScriptOutput>;

  /**
   * Execute inline script `source` synchronously, inheriting stdio by default.
   *
   * @example
   * ```ts
   * import { runSync } from "vael:exec/script";
   *
   * console.log(runSync("echo inherited").isOk());
   * ```
   * @since 0.0.0-alpha.24
   */
  export function runSync(source: string, options?: ScriptOptions): ScriptOutput;
  export function runSync(source: string, args: readonly string[], options?: ScriptOptions): ScriptOutput;

  /**
   * Execute the script file at `path` (regular file, max 2 MiB), capturing output.
   *
   * @example
   * ```ts
   * import { execFile } from "vael:exec/script";
   *
   * const out = await execFile("./build.vrun", { args: ["--release"] });
   * console.log(out.code);
   * ```
   * @since 0.0.0-alpha.24
   */
  export function execFile(path: string, options?: ScriptOptions): Promise<ScriptOutput>;
  export function execFile(path: string, args: readonly string[], options?: ScriptOptions): Promise<ScriptOutput>;

  /**
   * Execute the script file at `path` synchronously, capturing output.
   *
   * @example
   * ```ts
   * import { execFileSync } from "vael:exec/script";
   *
   * console.log(execFileSync("./build.vrun").code);
   * ```
   * @since 0.0.0-alpha.24
   */
  export function execFileSync(path: string, options?: ScriptOptions): ScriptOutput;
  export function execFileSync(path: string, args: readonly string[], options?: ScriptOptions): ScriptOutput;

  /**
   * Execute the script file at `path`, inheriting stdio by default.
   *
   * @example
   * ```ts
   * import { runFile } from "vael:exec/script";
   *
   * console.log((await runFile("./build.vrun")).isOk());
   * ```
   * @since 0.0.0-alpha.24
   */
  export function runFile(path: string, options?: ScriptOptions): Promise<ScriptOutput>;
  export function runFile(path: string, args: readonly string[], options?: ScriptOptions): Promise<ScriptOutput>;

  /**
   * Execute the script file at `path` synchronously, inheriting stdio by default.
   *
   * @example
   * ```ts
   * import { runFileSync } from "vael:exec/script";
   *
   * console.log(runFileSync("./build.vrun").isOk());
   * ```
   * @since 0.0.0-alpha.24
   */
  export function runFileSync(path: string, options?: ScriptOptions): ScriptOutput;
  export function runFileSync(path: string, args: readonly string[], options?: ScriptOptions): ScriptOutput;

  /**
   * Parse-check script `source` without running it.
   *
   * @param source Portable script source.
   * @returns `true` when the source parses cleanly.
   * @throws {CommandError} (`"VAEL_EXEC_INVALID_ARGUMENT"`) on syntax errors.
   * @example
   * ```ts
   * import { validate } from "vael:exec/script";
   *
   * console.log(validate("echo ok")); // true
   * ```
   * @since 0.0.0-alpha.24
   */
  export function validate(source: string): true;

  /**
   * Alias for `validate`: parse-check script `source` without running it.
   *
   * @example
   * ```ts
   * import { parse } from "vael:exec/script";
   *
   * console.log(parse("echo ok")); // true
   * ```
   * @since 0.0.0-alpha.24
   */
  export function parse(source: string): true;
}
