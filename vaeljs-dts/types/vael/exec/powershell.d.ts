/**
 * `Windows PowerShell` script runner (`vael:exec/powershell`), backed by the `vaeljs-std` runner builders.
 *
 * Available in both `vjs` (`vaeljs`) and native `vjs-lite` (`vaeljs-lite`);
 * not available on `wasm32`. Inline source for runtimes that need a file
 * (for example `go`, `dotnet`, `uv`, `pwsh`) is materialized into a private
 * temp file lazily at execution time and cleaned up deterministically when
 * the run finishes; creating a `Command` without running it creates no
 * temp files. `shellArgs` is accepted only on `sh`, `bash`, `pwsh`,
 * `powershell`, `cmd`, and `deno`; other runners reject it with
 * `"VAEL_EXEC_INVALID_ARGUMENT"`.
 *
 * @example
 * ```ts
 * import { inline } from "vael:exec/powershell";
 *
 * console.log(inline("Write-Output hi").outputSync().text().trim()); // "hi"
 * ```
 *
 * @since 0.0.0-alpha.24
 */
declare module "vael:exec/powershell" {
  import type {
    ChildProcess,
    CommandOptions,
    CommandStatus,
    Output,
  } from "vael:exec";

  /**
   * Options accepted by every `"vael:exec/powershell"` entry point: the
   * `vael:exec` command options plus runner `shellArgs`.
   *
   * @since 0.0.0-alpha.24
   */
  export interface RunnerOptions extends CommandOptions {
    /**
     * Interpreter flag prefix replacing the runner default prefix.
     * Only allowed on `sh | bash | pwsh | powershell | cmd | deno`;
     * rejected elsewhere with `"VAEL_EXEC_INVALID_ARGUMENT"`.
     *
     * @since 0.0.0-alpha.24
     */
    shellArgs?: readonly string[];
  }

  /**
   * Lazy runner command returned by `cmd`, `file`, `inline`, and `script`.
   * Fluent builder mirroring `vael:exec` `Command`; temp scripts are
   * materialized only when an execution method runs.
   *
   * @since 0.0.0-alpha.24
   */
  export interface RunnerCommand {
    /**
     * Append one literal argument.
     *
     * @example
     * ```ts
     * command.arg("value");
     * ```
     * @since 0.0.0-alpha.24
     */
    arg(value: string): this;
    /**
     * Append literal arguments.
     *
     * @example
     * ```ts
     * command.args(["a", "b"]);
     * ```
     * @since 0.0.0-alpha.24
     */
    args(values: readonly string[]): this;
    /**
     * Set the working directory.
     *
     * @example
     * ```ts
     * command.cwd("/tmp");
     * ```
     * @since 0.0.0-alpha.24
     */
    cwd(path: string): this;
    /**
     * Set one environment variable.
     *
     * @example
     * ```ts
     * command.env("KEY", "value");
     * ```
     * @since 0.0.0-alpha.24
     */
    env(key: string, value: string): this;
    /**
     * Set several environment variables.
     *
     * @example
     * ```ts
     * command.envs({ KEY: "value" });
     * ```
     * @since 0.0.0-alpha.24
     */
    envs(vars: Record<string, string | undefined>): this;
    /**
     * Remove one environment variable.
     *
     * @example
     * ```ts
     * command.envRemove("KEY");
     * ```
     * @since 0.0.0-alpha.24
     */
    envRemove(key: string): this;
    /**
     * Clear inherited environment variables.
     *
     * @example
     * ```ts
     * command.envClear();
     * ```
     * @since 0.0.0-alpha.24
     */
    envClear(): this;
    /**
     * Configure stdin wiring or fixed bytes.
     *
     * @example
     * ```ts
     * command.stdin("piped");
     * ```
     * @since 0.0.0-alpha.24
     */
    stdin(mode: "inherit" | "piped" | "null" | string | Uint8Array): this;
    /**
     * Configure stdout wiring.
     *
     * @example
     * ```ts
     * command.stdout("piped");
     * ```
     * @since 0.0.0-alpha.24
     */
    stdout(mode: "inherit" | "piped" | "null"): this;
    /**
     * Configure stderr wiring.
     *
     * @example
     * ```ts
     * command.stderr("piped");
     * ```
     * @since 0.0.0-alpha.24
     */
    stderr(mode: "inherit" | "piped" | "null"): this;
    /**
     * Set the execution timeout in milliseconds.
     *
     * @example
     * ```ts
     * command.timeout(5000);
     * ```
     * @since 0.0.0-alpha.24
     */
    timeout(ms: number): this;
    /**
     * Set the timeout termination signal.
     *
     * @example
     * ```ts
     * command.killSignal("SIGTERM");
     * ```
     * @since 0.0.0-alpha.24
     */
    killSignal(signal: string): this;
    /**
     * Set the kill grace period in milliseconds.
     *
     * @example
     * ```ts
     * command.killGrace(1000);
     * ```
     * @since 0.0.0-alpha.24
     */
    killGrace(ms: number): this;
    /**
     * Set the per-stream output capture cap in bytes.
     *
     * @example
     * ```ts
     * command.maxOutputBytes(65536);
     * ```
     * @since 0.0.0-alpha.24
     */
    maxOutputBytes(bytes: number): this;
    /**
     * Return the materialized `[program, ...args]` argv for this command.
     *
     * @example
     * ```ts
     * console.log(command.toArgs());
     * ```
     * @since 0.0.0-alpha.24
     */
    toArgs(): string[];
    /**
     * Execute capturing output.
     *
     * @example
     * ```ts
     * const out = await command.output();
     * ```
     * @since 0.0.0-alpha.24
     */
    output(): Promise<Output>;
    /**
     * Alias for `output()`.
     *
     * @example
     * ```ts
     * const out2 = await command.exec();
     * ```
     * @since 0.0.0-alpha.24
     */
    exec(): Promise<Output>;
    /**
     * Execute capturing output synchronously.
     *
     * @example
     * ```ts
     * const out3 = command.outputSync();
     * ```
     * @since 0.0.0-alpha.24
     */
    outputSync(): Output;
    /**
     * Alias for `outputSync()`.
     *
     * @example
     * ```ts
     * const out4 = command.execSync();
     * ```
     * @since 0.0.0-alpha.24
     */
    execSync(): Output;
    /**
     * Execute with inherited stdio by default.
     *
     * @example
     * ```ts
     * const st = await command.status();
     * ```
     * @since 0.0.0-alpha.24
     */
    status(): Promise<CommandStatus>;
    /**
     * Alias for `status()`.
     *
     * @example
     * ```ts
     * const st2 = await command.run();
     * ```
     * @since 0.0.0-alpha.24
     */
    run(): Promise<CommandStatus>;
    /**
     * Execute with inherited stdio synchronously.
     *
     * @example
     * ```ts
     * const st3 = command.statusSync();
     * ```
     * @since 0.0.0-alpha.24
     */
    statusSync(): CommandStatus;
    /**
     * Alias for `statusSync()`.
     *
     * @example
     * ```ts
     * const st4 = command.runSync();
     * ```
     * @since 0.0.0-alpha.24
     */
    runSync(): CommandStatus;
    /**
     * Execute, validate, and decode stdout text.
     *
     * @example
     * ```ts
     * console.log(await command.text());
     * ```
     * @since 0.0.0-alpha.24
     */
    text(): Promise<string>;
    /**
     * Execute, validate, and split stdout into lines.
     *
     * @example
     * ```ts
     * console.log(await command.lines());
     * ```
     * @since 0.0.0-alpha.24
     */
    lines(): Promise<string[]>;
    /**
     * Execute, validate, and parse stdout as JSON.
     *
     * @example
     * ```ts
     * console.log(await command.json());
     * ```
     * @since 0.0.0-alpha.24
     */
    json<T = unknown>(): Promise<T>;
    /**
     * Spawn a managed child.
     *
     * @example
     * ```ts
     * const child = command.spawn();
     * ```
     * @since 0.0.0-alpha.24
     */
    spawn(): ChildProcess;
  }

  /**
   * Build a bare-runtime command (`Windows PowerShell` plus literal args).
   *
   * @example
   * ```ts
   * import { cmd } from "vael:exec/powershell";
   *
   * console.log(cmd(["--version"]).outputSync().success);
   * ```
   * @since 0.0.0-alpha.24
   */
  export function cmd(args?: readonly string[] | string, options?: RunnerOptions): RunnerCommand;

  /**
   * Build a command running the script file at `path`.
   *
   * @example
   * ```ts
   * import { file } from "vael:exec/powershell";
   *
   * console.log(file("./script").outputSync().code);
   * ```
   * @since 0.0.0-alpha.24
   */
  export function file(path: string, args?: readonly string[], options?: RunnerOptions): RunnerCommand;
  export function file(path: string, options?: RunnerOptions): RunnerCommand;

  /**
   * Build a command running inline `source` text.
   *
   * @example
   * ```ts
   * import { inline } from "vael:exec/powershell";
   *
   * console.log(inline("source").outputSync().success);
   * ```
   * @since 0.0.0-alpha.24
   */
  export function inline(source: string, args?: readonly string[], options?: RunnerOptions): RunnerCommand;
  export function inline(source: string, options?: RunnerOptions): RunnerCommand;

  /**
   * Build a command auto-detecting a script file path vs inline source.
   *
   * `file()` always treats its argument as a path and `inline()` always
   * treats its argument as source text. `script()` treats a single-line
   * input as a file only when it contains no shell metacharacters or
   * whitespace indicating inline code (or names an existing regular file)
   * and ends with a known extension (case-insensitive) for this runner;
   * otherwise it is inline source. Prefer `file()`/`inline()` when the
   * distinction matters.
   *
   * @example
   * ```ts
   * import { script } from "vael:exec/powershell";
   *
   * console.log(script("source or ./file").outputSync().success);
   * ```
   * @since 0.0.0-alpha.24
   */
  export function script(pathOrSource: string, args?: readonly string[], options?: RunnerOptions): RunnerCommand;
  export function script(pathOrSource: string, options?: RunnerOptions): RunnerCommand;

  /**
   * Run `pathOrSource` (or a `RunnerCommand`) capturing output:
   * equivalent to `script(pathOrSource, args, options).output()`.
   *
   * @example
   * ```ts
   * import { exec } from "vael:exec/powershell";
   *
   * const out = await exec("source");
   * console.log(out.text());
   * ```
   * @since 0.0.0-alpha.24
   */
  export function exec(pathOrSource: string | RunnerCommand, argsOrOptions?: readonly string[] | RunnerOptions, options?: RunnerOptions): Promise<Output>;

  /**
   * Run `pathOrSource` synchronously capturing output.
   *
   * @example
   * ```ts
   * import { execSync } from "vael:exec/powershell";
   *
   * console.log(execSync("source").text());
   * ```
   * @since 0.0.0-alpha.24
   */
  export function execSync(pathOrSource: string | RunnerCommand, argsOrOptions?: readonly string[] | RunnerOptions, options?: RunnerOptions): Output;

  /**
   * Run `pathOrSource` with inherited stdio by default.
   *
   * @example
   * ```ts
   * import { run } from "vael:exec/powershell";
   *
   * const status = await run("source");
   * console.log(status.success);
   * ```
   * @since 0.0.0-alpha.24
   */
  export function run(pathOrSource: string | RunnerCommand, argsOrOptions?: readonly string[] | RunnerOptions, options?: RunnerOptions): Promise<CommandStatus>;

  /**
   * Run `pathOrSource` synchronously with inherited stdio by default.
   *
   * @example
   * ```ts
   * import { runSync } from "vael:exec/powershell";
   *
   * console.log(runSync("source").success);
   * ```
   * @since 0.0.0-alpha.24
   */
  export function runSync(pathOrSource: string | RunnerCommand, argsOrOptions?: readonly string[] | RunnerOptions, options?: RunnerOptions): CommandStatus;

  /**
   * Spawn `pathOrSource` as a managed child.
   *
   * @example
   * ```ts
   * import { spawn } from "vael:exec/powershell";
   *
   * const child = spawn("source");
   * console.log(child.pid);
   * ```
   * @since 0.0.0-alpha.24
   */
  export function spawn(pathOrSource: string | RunnerCommand, argsOrOptions?: readonly string[] | RunnerOptions, options?: RunnerOptions): ChildProcess;
}
