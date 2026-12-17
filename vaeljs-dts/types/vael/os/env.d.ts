/**
 * Process environment access, `PATH` composition, Bash/Windows variable
 * expansion, bounded command substitution, and reversible shell diffs.
 *
 * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`, including
 * `wasm32` where operations act on an isolated per-runtime store and
 * command substitution throws `VAEL_UNSUPPORTED_PLATFORM`).
 *
 * @example
 * ```ts
 * import { EnvDiff, expand, get, prependPath, set } from "vael:os/env";
 *
 * set("APP_MODE", "production");
 * console.log(get("APP_MODE")); // "production"
 * console.log(expand("mode=${APP_MODE:-dev}")); // "mode=production"
 *
 * prependPath("/opt/tools/bin");
 * const diff = new EnvDiff().set("APP_MODE", "staging").unset("OLD_KEY");
 * console.log(diff.render("bash"));
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:os/env" {
  /**
   * Target shell dialect accepted by `EnvDiff.render`.
   *
   * @since 0.0.0-alpha.8
   */
  export type Shell =
    | "sh"
    | "bash"
    | "zsh"
    | "fish"
    | "powershell"
    | "pwsh"
    | "nushell"
    | "nu";

  /**
   * Command-substitution policy and resource bounds for `expand` and
   * `expandAsync`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface CommandSubstitutionOptions {
    /**
     * Enables `$(command)` substitution when `true`. Leaving this `false`
     * keeps command substitution disabled even when `allowed` is provided.
     *
     * @since 0.0.0-alpha.8
     */
    enabled?: boolean;

    /**
     * Optional allowlist of permitted executables (string matching `argv[0]`)
     * or initial argv token prefixes (`readonly string[]`). Cannot be combined
     * with `shell: true`.
     *
     * @since 0.0.0-alpha.8
     */
    allowed?: readonly (string | readonly string[])[];

    /**
     * Execute commands through the system shell (`sh -c` / `cmd.exe /c`) when
     * `true` (default: `false`). Combining `shell: true` with `allowed` throws
     * `TypeError`.
     *
     * @since 0.0.0-alpha.8
     */
    shell?: boolean;

    /**
     * Maximum command execution time in milliseconds (default: `30_000`,
     * valid range: positive safe integer `1..=86_400_000` [24 hours]).
     *
     * @since 0.0.0-alpha.8
     */
    timeout?: number;

    /**
     * Maximum command stdout size in bytes (default: `1_048_576`,
     * valid range: positive safe integer `1..=67_108_864` [64 MiB]).
     *
     * @since 0.0.0-alpha.8
     */
    maxSize?: number;
  }

  /**
   * Options controlling variable lookup, assignment, Windows syntax, and
   * command substitution in `expand`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface ExpandOptions {
    /**
     * Custom variable lookup callback replacing host/store reads.
     *
     * @since 0.0.0-alpha.8
     */
    get?: (key: string) => string | undefined;

    /**
     * Custom assignment callback invoked by `${VAR:=default}` and `${VAR=default}`.
     *
     * @since 0.0.0-alpha.8
     */
    set?: (key: string, value: string) => void;

    /**
     * Enable `%VAR%` Windows-style variable expansion (default: `false`).
     *
     * @since 0.0.0-alpha.8
     */
    windowsVariables?: boolean;

    /**
     * Enable `${VAR:=default}` and `${VAR=default}` assignments (default: `true`).
     *
     * @since 0.0.0-alpha.8
     */
    unixAssignment?: boolean;

    /**
     * Enable `$(command)` substitution (`boolean` or detailed policy options,
     * default: `false`).
     *
     * @since 0.0.0-alpha.8
     */
    commands?: boolean | CommandSubstitutionOptions;
    /** Expansion output cap in bytes. Default 16 MiB, hard ceiling 64 MiB. */
    maxOutputSize?: number;
  }

  /**
   * Options for `expandAsync`, extending `ExpandOptions` with an asynchronous
   * URL protocol resolver.
   *
   * @since 0.0.0-alpha.8
   */
  export interface ExpandAsyncOptions extends ExpandOptions {
    /**
     * Asynchronous resolver invoked when an expanded variable resolves to a
     * URL-like string (`scheme://...`).
     *
     * @since 0.0.0-alpha.8
     */
    protocolHandler?: (url: string, key: string) => string | Promise<string>;
  }

  /**
   * Error thrown when command substitution inside `expand` or `expandAsync`
   * violates the `commands.allowed` policy.
   *
   * The attempted command is available on `.command` and is never interpolated
   * into `.message`.
   *
   * @since 0.0.0-alpha.8
   */
  export class UnpermittedCommandError extends Error {
    /** Stable error code `"VAEL_ENV_UNPERMITTED_COMMAND"`. @since 0.0.0-alpha.8 */
    readonly code: "VAEL_ENV_UNPERMITTED_COMMAND";

    /** The disallowed command string that triggered the error. @since 0.0.0-alpha.8 */
    readonly command: string;

    /**
     * Create an `UnpermittedCommandError` for a rejected command.
     *
     * @param command Rejected command string.
     * @param message Optional custom error message.
     * @example
     * ```ts
     * import { UnpermittedCommandError } from "vael:os/env";
     *
     * const err = new UnpermittedCommandError("curl https://example.com");
     * console.log(err.code, err.command);
     * ```
     * @since 0.0.0-alpha.8
     */
    constructor(command: string, message?: string);
  }

  /**
   * Reversible builder for staged environment changes that can be rendered into
   * shell-escaped scripts for POSIX shells, Fish, PowerShell, and Nushell.
   *
   * @since 0.0.0-alpha.8
   */
  export class EnvDiff {
    /**
     * Create an empty `EnvDiff`.
     *
     * @throws {RangeError} if the per-runtime `EnvDiff` handle limit is exceeded.
     * @example
     * ```ts
     * import { EnvDiff } from "vael:os/env";
     *
     * const diff = new EnvDiff().set("MODE", "release");
     * console.log(diff.render("bash"));
     * ```
     * @since 0.0.0-alpha.8
     */
    constructor();

    /**
     * Record setting `key` to `value`.
     *
     * @param key Valid environment variable name (`[A-Za-z_][A-Za-z0-9_]*`).
     * @param value Variable value without NUL bytes.
     * @returns `this` for chaining.
     * @throws {TypeError} when `key` or `value` is not a string.
     * @throws {Error} (`"VAEL_ENV_INVALID_KEY"`, `"VAEL_ENV_NUL_VALUE"`) when `key` is invalid or `value` contains NUL bytes.
     * @example
     * ```ts
     * import { EnvDiff } from "vael:os/env";
     *
     * const script = new EnvDiff().set("PORT", "8080").render("sh");
     * console.log(script);
     * ```
     * @since 0.0.0-alpha.8
     */
    set(key: string, value: string): this;

    /**
     * Record unsetting `key`.
     *
     * @param key Valid environment variable name.
     * @returns `this` for chaining.
     * @throws {TypeError} when `key` is not a string.
     * @throws {Error} (`"VAEL_ENV_INVALID_KEY"`) when `key` is invalid.
     * @example
     * ```ts
     * import { EnvDiff } from "vael:os/env";
     *
     * const script = new EnvDiff().unset("OLD_VAR").render("bash");
     * console.log(script);
     * ```
     * @since 0.0.0-alpha.8
     */
    unset(key: string): this;

    /**
     * Record prepending `entry` to a `PATH`-style variable `key`.
     *
     * @param key Target `PATH`-style variable name.
     * @param entry Directory path to prepend.
     * @returns `this` for chaining.
     * @throws {TypeError} when `key` or `entry` is not a string.
     * @throws {Error} (`"VAEL_ENV_INVALID_KEY"`, `"VAEL_ENV_NUL_VALUE"`) when `key` is invalid or `entry` contains NUL bytes.
     * @example
     * ```ts
     * import { EnvDiff } from "vael:os/env";
     *
     * const script = new EnvDiff().pathPrepend("PATH", "/opt/bin").render("zsh");
     * console.log(script);
     * ```
     * @since 0.0.0-alpha.8
     */
    pathPrepend(key: string, entry: string): this;

    /**
     * Record appending `entry` to a `PATH`-style variable `key`.
     *
     * @param key Target `PATH`-style variable name.
     * @param entry Directory path to append.
     * @returns `this` for chaining.
     * @throws {TypeError} when `key` or `entry` is not a string.
     * @throws {Error} (`"VAEL_ENV_INVALID_KEY"`, `"VAEL_ENV_NUL_VALUE"`) when `key` is invalid or `entry` contains NUL bytes.
     * @example
     * ```ts
     * import { EnvDiff } from "vael:os/env";
     *
     * const script = new EnvDiff().pathAppend("PATH", "/usr/local/bin").render("fish");
     * console.log(script);
     * ```
     * @since 0.0.0-alpha.8
     */
    pathAppend(key: string, entry: string): this;

    /**
     * Render all recorded changes as properly quoted commands for `shell`.
     *
     * @param shell Target shell syntax (`"sh"`, `"bash"`, `"zsh"`, `"fish"`, `"powershell"`, `"pwsh"`, `"nushell"`, or `"nu"`).
     * @returns Rendered shell script text.
     * @throws {TypeError} when `shell` is not a string.
     * @throws {Error} (`"VAEL_ENV_INVALID_SHELL"`) when `shell` is not a recognized dialect.
     * @throws {Error} (`"VAEL_ENV_INVALID_OPTION"`) when a recorded path entry or Nushell key is invalid.
     * @example
     * ```ts
     * import { EnvDiff } from "vael:os/env";
     *
     * const diff = new EnvDiff().set("APP_ENV", "prod").unset("DEBUG");
     * console.log(diff.render("pwsh"));
     * ```
     * @since 0.0.0-alpha.8
     */
    render(shell: Shell): string;
  }

  /**
   * Read the value of environment variable `key`, or `undefined` when unset.
   *
   * @param key Environment variable name.
   * @returns Variable value or `undefined`.
   * @throws {TypeError} when `key` is not a string.
   * @example
   * ```ts
   * import { get, set } from "vael:os/env";
   *
   * set("GREETING", "hello");
   * console.log(get("GREETING")); // "hello"
   * ```
   * @since 0.0.0-alpha.8
   */
  export function get(key: string): string | undefined;

  /**
   * Set environment variable `key` to `value`.
   *
   * @param key Valid environment variable name (`[A-Za-z_][A-Za-z0-9_]*`).
   * @param value Value without NUL bytes.
   * @throws {TypeError} when `key` or `value` is not a string.
   * @throws {Error} (`"VAEL_ENV_INVALID_KEY"`, `"VAEL_ENV_NUL_VALUE"`, `"VAEL_ENV_SET_FAILED"`) on invalid key, NUL byte in value, or host environment failure.
   * @example
   * ```ts
   * import { get, set } from "vael:os/env";
   *
   * set("LOG_LEVEL", "info");
   * console.log(get("LOG_LEVEL"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function set(key: string, value: string): void;

  /**
   * Check whether environment variable `key` is set (including empty strings).
   *
   * @param key Environment variable name.
   * @returns `true` if `key` exists.
   * @throws {TypeError} when `key` is not a string.
   * @example
   * ```ts
   * import { has, set } from "vael:os/env";
   *
   * set("FEATURE_X", "");
   * console.log(has("FEATURE_X")); // true
   * ```
   * @since 0.0.0-alpha.8
   */
  export function has(key: string): boolean;

  /**
   * Remove environment variable `key`.
   *
   * @param key Valid environment variable name.
   * @throws {TypeError} when `key` is not a string.
   * @throws {Error} (`"VAEL_ENV_INVALID_KEY"`, `"VAEL_ENV_SET_FAILED"`) on invalid key or host environment failure.
   * @example
   * ```ts
   * import { has, remove, set } from "vael:os/env";
   *
   * set("TEMP_KEY", "1");
   * remove("TEMP_KEY");
   * console.log(has("TEMP_KEY")); // false
   * ```
   * @since 0.0.0-alpha.8
   */
  export function remove(key: string): void;

  /**
   * Snapshot non-empty environment variables as a plain record object.
   *
   * @returns Plain object mapping variable names to their string values.
   * @example
   * ```ts
   * import { set, toObject } from "vael:os/env";
   *
   * set("APP_NAME", "vael");
   * const snapshot = toObject();
   * console.log(snapshot.APP_NAME);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function toObject(): Record<string, string>;

  /**
   * Apply multiple environment updates; keys mapped to `undefined` are removed.
   *
   * @param values Map of variable names to values (or `undefined` to unset).
   * @throws {TypeError} when `values` is not a plain object or contains non-string/non-undefined values.
   * @throws {Error} (`"VAEL_ENV_INVALID_KEY"`, `"VAEL_ENV_NUL_VALUE"`, `"VAEL_ENV_SET_FAILED"`) on invalid key, NUL byte in value, or host failure.
   * @example
   * ```ts
   * import { get, merge } from "vael:os/env";
   *
   * merge({ A: "1", B: "2", OLD: undefined });
   * console.log(get("A"), get("OLD"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function merge(values: Record<string, string | undefined>): void;

  /**
   * Set non-`undefined` entries from `values` only for keys not already set.
   *
   * @param values Candidate variable defaults.
   * @throws {TypeError} when `values` is not a plain object or contains non-string/non-undefined values.
   * @throws {Error} (`"VAEL_ENV_INVALID_KEY"`, `"VAEL_ENV_NUL_VALUE"`, `"VAEL_ENV_SET_FAILED"`) on invalid key, NUL byte in value, or host failure.
   * @example
   * ```ts
   * import { get, set, union } from "vael:os/env";
   *
   * set("PORT", "9000");
   * union({ PORT: "3000", HOST: "localhost" });
   * console.log(get("PORT"), get("HOST")); // "9000" "localhost"
   * ```
   * @since 0.0.0-alpha.8
   */
  export function union(values: Record<string, string | undefined>): void;

  /**
   * Live `Proxy` object forwarding property reads, writes, `delete`, `in`, and
   * key enumeration directly to `get`, `set`, `remove`, `has`, and `toObject`.
   *
   * @since 0.0.0-alpha.8
   */
  export const proxy: Record<string, string | undefined>;

  /**
   * Untrusted environment-variable read for the home directory. Prefer `vael:os/user`.
   * Return the current user's home directory from environment variables
   * (`HOME` on Unix, `USERPROFILE` / `HOMEDRIVE`+`HOMEPATH` on Windows).
   *
   * @returns Home directory path or `undefined`.
   * @example
   * ```ts
   * import { home } from "vael:os/env";
   *
   * console.log(home() ?? "/tmp");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function home(): string | undefined;

  /**
   * Return the host name from environment variables (`HOSTNAME` / `HOST` /
   * `COMPUTERNAME`).
   *
   * @returns Hostname string or `undefined`.
   * @example
   * ```ts
   * import { hostname } from "vael:os/env";
   *
   * console.log(hostname() ?? "localhost");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function hostname(): string | undefined;

  /**
   * Return the configured shell executable from environment variables
   * (`SHELL` on Unix, `COMSPEC` on Windows).
   *
   * @returns Shell path or `undefined`.
   * @example
   * ```ts
   * import { shell } from "vael:os/env";
   *
   * console.log(shell() ?? "/bin/sh");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function shell(): string | undefined;

  /**
   * Return the operating system name from environment variables (`OS` / `OSTYPE`).
   *
   * @returns OS string or `undefined`.
   * @example
   * ```ts
   * import { os } from "vael:os/env";
   *
   * console.log(os() ?? "unknown");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function os(): string | undefined;

  /**
   * Return the current user name from environment variables (`USER` /
   * `LOGNAME` / `USERNAME`).
   *
   * @returns Username string or `undefined`.
   * @example
   * ```ts
   * import { user } from "vael:os/env";
   *
   * console.log(user() ?? "nobody");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function user(): string | undefined;

  /**
   * Return the current `PATH` environment string (or `""` if unset).
   *
   * @returns Raw `PATH` string.
   * @example
   * ```ts
   * import { path } from "vael:os/env";
   *
   * console.log(path());
   * ```
   * @since 0.0.0-alpha.8
   */
  export function path(): string;

  /**
   * Alias of `path()` returning the current `PATH` environment string.
   *
   * @returns Raw `PATH` string.
   * @example
   * ```ts
   * import { getPath } from "vael:os/env";
   *
   * console.log(getPath());
   * ```
   * @since 0.0.0-alpha.8
   */
  export function getPath(): string;

  /**
   * Replace the `PATH` environment variable with `value`.
   *
   * @param value Replacement `PATH` string.
   * @throws {TypeError} when `value` is not a string.
   * @throws {Error} (`"VAEL_ENV_NUL_VALUE"`, `"VAEL_ENV_SET_FAILED"`) if `value` contains NUL bytes or host update fails.
   * @example
   * ```ts
   * import { getPath, setPath } from "vael:os/env";
   *
   * setPath("/usr/local/bin:/usr/bin");
   * console.log(getPath());
   * ```
   * @since 0.0.0-alpha.8
   */
  export function setPath(value: string): void;

  /**
   * Split `value` (or current `PATH` when omitted) into non-empty entries
   * using the platform separator (`:` on Unix, `;` on Windows).
   *
   * @param value Optional path string to split instead of current `PATH`.
   * @returns Array of path entries.
   * @throws {TypeError} when `value` is provided (not `undefined`) and not a string.
   * @example
   * ```ts
   * import { splitPath } from "vael:os/env";
   *
   * console.log(splitPath("/usr/bin:/bin")); // ["/usr/bin", "/bin"]
   * ```
   * @since 0.0.0-alpha.8
   */
  export function splitPath(value?: string): string[];

  /**
   * Join `entries` using the platform `PATH` separator (`:` on Unix, `;` on Windows).
   *
   * @param entries Path entries to join.
   * @returns Joined `PATH` string.
   * @throws {TypeError} when `entries` is not an array of strings.
   * @throws {Error} (`"VAEL_ENV_NUL_VALUE"`) if any entry contains NUL bytes.
   * @example
   * ```ts
   * import { joinPath } from "vael:os/env";
   *
   * console.log(joinPath(["/opt/bin", "/usr/bin"]));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function joinPath(entries: readonly string[]): string;

  /**
   * Prepend `entry` to `PATH` unless it is already the first entry.
   *
   * @param entry Directory entry to prepend.
   * @throws {TypeError} when `entry` is not a string.
   * @throws {Error} (`"VAEL_ENV_NUL_VALUE"`, `"VAEL_ENV_SET_FAILED"`) if `entry` contains NUL bytes or host update fails.
   * @example
   * ```ts
   * import { hasPath, prependPath } from "vael:os/env";
   *
   * prependPath("/opt/bin");
   * console.log(hasPath("/opt/bin")); // true
   * ```
   * @since 0.0.0-alpha.8
   */
  export function prependPath(entry: string): void;

  /**
   * Append `entry` to `PATH` unless it is already the last entry.
   *
   * @param entry Directory entry to append.
   * @throws {TypeError} when `entry` is not a string.
   * @throws {Error} (`"VAEL_ENV_NUL_VALUE"`, `"VAEL_ENV_SET_FAILED"`) if `entry` contains NUL bytes or host update fails.
   * @example
   * ```ts
   * import { appendPath, hasPath } from "vael:os/env";
   *
   * appendPath("/usr/local/bin");
   * console.log(hasPath("/usr/local/bin")); // true
   * ```
   * @since 0.0.0-alpha.8
   */
  export function appendPath(entry: string): void;

  /**
   * Check whether `entry` is present in `PATH` using platform case rules.
   *
   * @param entry Directory entry to test.
   * @returns `true` if `entry` is in `PATH`.
   * @throws {TypeError} when `entry` is not a string.
   * @example
   * ```ts
   * import { appendPath, hasPath } from "vael:os/env";
   *
   * appendPath("/opt/tools");
   * console.log(hasPath("/opt/tools")); // true
   * ```
   * @since 0.0.0-alpha.8
   */
  export function hasPath(entry: string): boolean;

  /**
   * Remove all occurrences of `entry` from `PATH`.
   *
   * @param entry Directory entry to remove.
   * @throws {TypeError} when `entry` is not a string.
   * @throws {Error} (`"VAEL_ENV_SET_FAILED"`) if host `PATH` update fails.
   * @example
   * ```ts
   * import { hasPath, prependPath, removePath } from "vael:os/env";
   *
   * prependPath("/tmp/bin");
   * removePath("/tmp/bin");
   * console.log(hasPath("/tmp/bin")); // false
   * ```
   * @since 0.0.0-alpha.8
   */
  export function removePath(entry: string): void;

  /**
   * Replace occurrences of `oldEntry` in `PATH` with `newEntry`.
   *
   * @param oldEntry Existing entry to replace.
   * @param newEntry Replacement entry.
   * @throws {TypeError} when `oldEntry` or `newEntry` is not a string.
   * @throws {Error} (`"VAEL_ENV_NUL_VALUE"`, `"VAEL_ENV_SET_FAILED"`) if `newEntry` contains NUL bytes or host update fails.
   * @example
   * ```ts
   * import { hasPath, prependPath, replacePath } from "vael:os/env";
   *
   * prependPath("/tmp/v1");
   * replacePath("/tmp/v1", "/tmp/v2");
   * console.log(hasPath("/tmp/v2")); // true
   * ```
   * @since 0.0.0-alpha.8
   */
  export function replacePath(oldEntry: string, newEntry: string): void;

  /**
   * Synchronously expand Bash-style variables (`$VAR`, `${VAR}`, `:-`, `-`,
   * `:=`, `=`, `:?`, `?`, `:+`, `+`, `\$`), opt-in `%VAR%` Windows variables,
   * and opt-in bounded `$(command)` substitutions.
   *
   * @param template Input template string.
   * @param options Optional lookup, assignment, and command-substitution options.
   * @returns Expanded string.
   * @throws {TypeError} on invalid arguments/options, non-string `options.get` return values, or combining `allowed` with `shell: true`.
   * @throws {RangeError} when `commands.timeout` (`1..=86_400_000`) or `commands.maxSize` (`1..=67_108_864`) is outside the valid safe integer range.
   * @throws {UnpermittedCommandError} (`code: "VAEL_ENV_UNPERMITTED_COMMAND"`) when a command violates `commands.allowed`.
   * Synchronous command substitution blocks the event loop, defaults to 1000 ms, and is capped at 5000 ms. `expandAsync` keeps the full timeout. Also throws `VAEL_ENV_SET_FAILED` and `VAEL_ENV_LIMIT_EXCEEDED`.
   * @throws {Error} with `.code` `"VAEL_ENV_SYNTAX"` (malformed template), `"VAEL_ENV_REQUIRED"` (`${VAR:?}` / `${VAR?}`), `"VAEL_ENV_SET_FAILED"`, `"VAEL_ENV_COMMAND_FAILED"`, `"VAEL_ENV_COMMAND_TIMEOUT"`, `"VAEL_ENV_OUTPUT_TOO_LARGE"`, `"VAEL_ENV_LIMIT_EXCEEDED"`, or `"VAEL_UNSUPPORTED_PLATFORM"`.
   * @example
   * ```ts
   * import { expand } from "vael:os/env";
   *
   * const url = expand("https://${HOST:-localhost}:${PORT:-8080}", {
   *   get: (k) => (k === "PORT" ? "9090" : undefined),
   * });
   * console.log(url); // "https://localhost:9090"
   * ```
   * @since 0.0.0-alpha.8
   */
  export function expand(template: string, options?: ExpandOptions): string;

  /**
   * Asynchronously expand `template`, supporting async `protocolHandler`
   * resolution for URL-like (`scheme://...`) variable values and non-blocking
   * command substitutions.
   *
   * @param template Input template string.
   * @param options Optional async lookup, protocol handler, and command options.
   * @returns Promise resolving to the expanded string.
   * @throws {TypeError} on invalid arguments/options, non-string `options.get`/`options.protocolHandler` return values, or combining `allowed` with `shell: true`.
   * @throws {RangeError} when `commands.timeout` (`1..=86_400_000`) or `commands.maxSize` (`1..=67_108_864`) is outside the valid safe integer range.
   * @throws {UnpermittedCommandError} (`code: "VAEL_ENV_UNPERMITTED_COMMAND"`) when a command violates `commands.allowed`.
   * @throws {Error} with `.code` `"VAEL_ENV_SYNTAX"` (malformed template), `"VAEL_ENV_REQUIRED"` (`${VAR:?}` / `${VAR?}`), `"VAEL_ENV_COMMAND_FAILED"`, `"VAEL_ENV_COMMAND_TIMEOUT"`, `"VAEL_ENV_OUTPUT_TOO_LARGE"`, or `"VAEL_UNSUPPORTED_PLATFORM"`.
   * @example
   * ```ts
   * import { expandAsync } from "vael:os/env";
   *
   * const conn = await expandAsync("postgres://${DB_PASS}", {
   *   get: () => "vault://db/pass",
   *   protocolHandler: async (url) => (url === "vault://db/pass" ? "secret" : url),
   * });
   * console.log(conn); // "postgres://secret"
   * ```
   * @since 0.0.0-alpha.8
   */
  export function expandAsync(template: string, options?: ExpandAsyncOptions): Promise<string>;
}
