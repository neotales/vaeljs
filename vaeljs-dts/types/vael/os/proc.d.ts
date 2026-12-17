/**
 * Read-only operating system processes inspection.
 *
 * Available on native `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes
 * (not exposed in `wasm32` or `virtual-fs` sandboxes). Installs no globals.
 *
 * @example
 * ```ts
 * import { current, list, get, findByName, isRunning } from "vael:os/proc";
 *
 * const me = current();
 * console.log(me.pid, me.name, isRunning(me.pid));
 * console.log(get(me.pid)?.exe, findByName(me.name).length, list().length);
 * ```
 *
 * Command lines are world-readable on a default Linux procfs and often contain
 * secrets (`--token`, `--password`). `list`, `get`, and `findByName` include
 * `cmdline` by default for compatibility. Pass `{ includeCmdline: false }` to
 * skip that read. Enumeration stops at 65,536 processes or 32 MiB of record
 * text, whichever comes first.
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:os/proc" {
  /**
   * Frozen operating system task descriptor.
   *
   * @since 0.0.0-alpha.8
   */
  export interface ProcessInfo {
    /**
     * Positive numeric PID (`>= 1`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly pid: number;

    /**
     * Parent PID, or `null` when unavailable (e.g. PID 1 or kernel tasks).
     *
     * @since 0.0.0-alpha.8
     */
    readonly ppid: number | null;

    /**
     * Short or executable name.
     *
     * @since 0.0.0-alpha.8
     */
    readonly name: string;

    /**
     * Full executable path when available and readable, or `null`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly exe: string | null;

    /**
     * Frozen array of command-line arguments (empty when unavailable).
     *
     * @since 0.0.0-alpha.8
     */
    readonly cmdline: readonly string[];

    /**
     * Numeric POSIX user ID, or `null` on Windows / when unavailable.
     *
     * @since 0.0.0-alpha.8
     */
    readonly uid: number | null;
  }

  /**
   * Options accepted by {@link findByName}.
   *
   * @since 0.0.0-alpha.8
   */
  export interface FindByNameOptions {
    /**
     * Whether name matching is case-sensitive. Defaults to `true` on Unix and
     * `false` on Windows.
     *
     * @since 0.0.0-alpha.8
     */
    readonly caseSensitive?: boolean;

    /**
     * Maximum records to return (`1..=65536`).
     */
    readonly maxProcesses?: number;

    /**
     * When `false`, `cmdline` is empty and argv is not read. Defaults to `true`.
     * Leaving this `true` discloses other processes' arguments on Linux.
     */
    readonly includeCmdline?: boolean;
  }

  /**
   * Options for {@link list} and {@link get}.
   */
  export interface ProcQueryOptions {
    readonly maxProcesses?: number;
    readonly includeCmdline?: boolean;
  }

  /**
   * Return metadata for the current running task. For a CLI script, `cmdline`
   * contains the initial script argument vector, including the executable.
   *
   * @returns Frozen {@link ProcessInfo} record for the caller.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} when inspection fails.
   *
   * @example
   * ```ts
   * import { current } from "vael:os/proc";
   *
   * const me = current();
   * console.log(me.pid, me.name);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function current(): ProcessInfo;

  /**
   * Return a frozen array of visible running processes (bounded at 65,536
   * entries).
   *
   * @returns Frozen array of frozen {@link ProcessInfo} records.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} when enumeration fails.
   *
   * @example
   * ```ts
   * import { list } from "vael:os/proc";
   *
   * console.log(list().length);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function list(options?: ProcQueryOptions): readonly ProcessInfo[];

  /**
   * Look up metadata for `pid`, returning `null` if no matching task exists.
   *
   * @param pid Positive safe integer PID (`>= 1`).
   * @returns Frozen {@link ProcessInfo} record, or `null` if not found.
   * @throws {TypeError} when `pid` is not a number.
   * @throws {RangeError} when `pid` is not a positive safe integer or exceeds platform bounds.
   *
   * @example
   * ```ts
   * import { current, get } from "vael:os/proc";
   *
   * console.log(get(current().pid)?.name);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function get(pid: number, options?: ProcQueryOptions): ProcessInfo | null;

  /**
   * Return a frozen array of visible processes whose `name` matches `name`.
   *
   * @param name Task name to match (without NUL bytes).
   * @param options Optional matching settings (`caseSensitive` defaults to `platform !== "windows"`).
   * @returns Frozen array of matching {@link ProcessInfo} records.
   * @throws {TypeError} when `name` or `options` is invalid or contains NUL bytes.
   *
   * @example
   * ```ts
   * import { current, findByName } from "vael:os/proc";
   *
   * const me = current();
   * console.log(findByName(me.name).length);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function findByName(
    name: string,
    options?: FindByNameOptions,
  ): readonly ProcessInfo[];

  /**
   * Return `true` if `pid` is currently running.
   *
   * @param pid Positive safe integer PID (`>= 1`).
   * @returns `true` if running, `false` otherwise.
   * @throws {TypeError} when `pid` is not a number.
   * @throws {RangeError} when `pid` is not a positive safe integer or exceeds platform bounds.
   *
   * @example
   * ```ts
   * import { current, isRunning } from "vael:os/proc";
   *
   * console.log(isRunning(current().pid));
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isRunning(pid: number): boolean;
}
