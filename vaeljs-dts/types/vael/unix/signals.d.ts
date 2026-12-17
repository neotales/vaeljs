/**
 * Full POSIX signal table and PID / pgid signaling (`kill`, `raise`).
 *
 * Available on native `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes
 * on Unix hosts. On non-Unix platforms, `isAvailable()` returns `false` and
 * OS-bound calls throw with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`. Installs no
 * globals.
 *
 * @example
 * ```ts
 * import { isAvailable, kill, signalNumber, UnixSignal } from "vael:unix/signals";
 *
 * if (isAvailable()) {
 *   console.log("SIGTERM =", signalNumber("SIGTERM"));
 *   console.log("All signals:", Object.keys(UnixSignal).length);
 * }
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:unix/signals" {
  /**
   * Canonical POSIX signal names in the standard Unix signal table.
   *
   * @since 0.0.0-alpha.8
   */
  export type UnixSignalName =
    | "SIGHUP"
    | "SIGINT"
    | "SIGQUIT"
    | "SIGILL"
    | "SIGTRAP"
    | "SIGABRT"
    | "SIGBUS"
    | "SIGFPE"
    | "SIGKILL"
    | "SIGUSR1"
    | "SIGSEGV"
    | "SIGUSR2"
    | "SIGPIPE"
    | "SIGALRM"
    | "SIGTERM"
    | "SIGCHLD"
    | "SIGCONT"
    | "SIGSTOP"
    | "SIGTSTP"
    | "SIGTTIN"
    | "SIGTTOU"
    | "SIGURG"
    | "SIGXCPU"
    | "SIGXFSZ"
    | "SIGVTALRM"
    | "SIGPROF"
    | "SIGWINCH";

  /**
   * Options controlling `kill()`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface KillOptions {
    /**
     * Permit `pidOrPgid === -1` (broadcast signal to every signalable target).
     * Defaults to `false` to prevent accidental system-wide signaling.
     *
     * @since 0.0.0-alpha.8
     */
    allowBroadcast?: boolean;
  }

  /**
   * Frozen map of POSIX signal names to canonical signal name strings.
   *
   * @since 0.0.0-alpha.8
   */
  /**
   * Canonical signal-name strings, not numbers.
   *
   * `UnixSignal.SIGTERM === "SIGTERM"`. Use {@link signalNumber} for the
   * platform number, and `vael:os/signals.SIGNALS` when you want a
   * name-to-number map. This identity is intentional and kept for compatibility.
   */
  export const UnixSignal: Readonly<Record<UnixSignalName, UnixSignalName>>;

  /**
   * Return `true` when POSIX signaling is supported on the host platform.
   *
   * @returns `true` on Unix hosts, `false` otherwise.
   *
   * @example
   * ```ts
   * import { isAvailable } from "vael:unix/signals";
   *
   * console.log(isAvailable());
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isAvailable(): boolean;

  /**
   * Return the list of all 27 standard POSIX signal names in the table.
   *
   * @returns Frozen array of canonical `UnixSignalName` values.
   *
   * @example
   * ```ts
   * import { listSignals } from "vael:unix/signals";
   *
   * console.log(listSignals().includes("SIGWINCH"));
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function listSignals(): readonly UnixSignalName[];

  /**
   * Return the platform numeric value for a POSIX signal name.
   *
   * @param signal Canonical signal name (for example `"SIGTERM"` or `"TERM"`).
   * @returns Platform numeric signal constant.
   * @throws {TypeError} when `signal` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"` (non-Unix) or
   *   `"VAEL_UNIX_INVALID_INPUT"` (unrecognized signal name).
   *
   * @example
   * ```ts
   * import { isAvailable, signalNumber } from "vael:unix/signals";
   *
   * if (isAvailable()) {
   *   console.log(signalNumber("SIGTERM"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function signalNumber(signal: UnixSignalName | string): number;

  /**
   * Reverse of {@link signalNumber}. Returns `null` when `num` is not one of
   * the named signals. `kill` and `raise` also accept a numeric signal in
   * `0..=64`, including names outside this table such as `SIGSYS`.
   *
   * @example
   * ```ts
   * import { signalName, signalNumber } from "vael:unix/signals";
   * console.log(signalName(signalNumber("SIGTERM")));
   * ```
   */
  export function signalName(num: number): UnixSignalName | null;

  /**
   * Send `signal` to a target PID (`> 0`), caller's pgid (`0`), or negative
   * pgid (`-pgid <= -2`) via `kill(2)`.
   *
   * Rejects `-1` (broadcast) unless `{ allowBroadcast: true }` is explicitly
   * passed, and always rejects `INT32_MIN`.
   *
   * @param pidOrPgid Positive PID, `0`, or negative `-pgid`.
   * @param signal POSIX signal name (for example `"SIGTERM"`).
   * @param options Optional safety flags.
   * @throws {TypeError} when `pidOrPgid` is not a number, `signal` is not a
   *   string, or `options` has invalid field types.
   * @throws {RangeError} when `pidOrPgid` is non-integer, non-finite, or outside
   *   signed 32-bit integer bounds (`-2147483648..=2147483647`).
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_UNIX_INVALID_INPUT"` (`INT32_MIN`, `-1` without
   *   `allowBroadcast: true`, or unrecognized signal name),
   *   `"VAEL_UNIX_NOT_FOUND"` (`ESRCH`), `"VAEL_UNIX_PERMISSION_DENIED"`
   *   (`EPERM`), or `"VAEL_UNIX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, kill } from "vael:unix/signals";
   *
   * if (isAvailable()) {
   *   // Signal a pgid (`-pgid`) cleanly:
   *   // kill(-12345, "SIGTERM");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function kill(
    pidOrPgid: number,
    signal: UnixSignalName | string,
    options?: KillOptions,
  ): void;

  /**
   * Send `signal` to the caller via `raise(3)`.
   *
   * @param signal POSIX signal name (for example `"SIGUSR1"`).
   * @throws {TypeError} when `signal` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_UNIX_INVALID_INPUT"` (unrecognized signal name),
   *   `"VAEL_UNIX_NOT_FOUND"`, `"VAEL_UNIX_PERMISSION_DENIED"`, or
   *   `"VAEL_UNIX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, raise } from "vael:unix/signals";
   *
   * if (isAvailable()) {
   *   raise("SIGCONT");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function raise(signal: UnixSignalName | string): void;
}
