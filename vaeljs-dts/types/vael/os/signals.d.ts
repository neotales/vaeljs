/**
 * Operating system signal handling, async signal waiting, and PID signaling.
 *
 * Available on native `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes
 * (not exposed in `wasm32` or `virtual-fs` sandboxes). Backed by an
 * async-signal-safe self-pipe + `sigaction` dispatcher on Unix and a
 * refcounted `SetConsoleCtrlHandler` + Win32 handle dispatcher on Windows.
 * Installs no globals.
 *
 * @example
 * ```ts
 * import { SIGNALS, on, send } from "vael:os/signals";
 * import { current } from "vael:os/proc";
 *
 * console.log(SIGNALS.SIGINT);
 * const sub = on("SIGUSR1", (sig) => {
 *   console.log("received", sig);
 *   sub.dispose();
 * });
 * send(current().pid, "SIGUSR1");
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:os/signals" {
  /**
   * Canonical OS signal name supported across `vael:os/signals` APIs.
   *
   * @since 0.0.0-alpha.8
   */
  export type SignalName =
    | "SIGINT"
    | "SIGTERM"
    | "SIGHUP"
    | "SIGQUIT"
    | "SIGUSR1"
    | "SIGUSR2"
    | "SIGKILL"
    | "SIGSTOP"
    | "SIGPIPE"
    | "SIGCHLD"
    | "SIGALRM"
    | "SIGBREAK";

  /**
   * Options accepted by {@link waitFor}.
   *
   * @since 0.0.0-alpha.8
   */
  export interface WaitForOptions {
    /**
     * Maximum time to wait in milliseconds (`1..=86_400_000`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly timeout?: number;
  }

  /**
   * Frozen handle representing an active signal listener registered via
   * {@link on} or {@link once}.
   *
   * @since 0.0.0-alpha.8
   */
  export interface SignalSubscription {
    /**
     * Signal name this subscription listens for.
     *
     * @since 0.0.0-alpha.8
     */
    readonly signal: SignalName;

    /**
     * Idempotently unregister this signal listener and release the underlying
     * host signal watcher.
     *
     * @example
     * ```ts
     * import { on } from "vael:os/signals";
     *
     * const sub = on("SIGUSR1", () => {});
     * sub.dispose();
     * ```
     *
     * @since 0.0.0-alpha.8
     */
    dispose(): void;

    /**
     * Explicit resource management disposal alias for {@link dispose}.
     *
     * @example
     * ```ts
     * import { on } from "vael:os/signals";
     *
     * using _sub = on("SIGUSR1", () => {});
     * ```
     *
     * @since 0.0.0-alpha.8
     */
    [Symbol.dispose](): void;
  }

  /**
   * Frozen map of signal names supported on the current host platform to their
   * numeric OS signal values.
   *
   * @since 0.0.0-alpha.8
   */
  export const SIGNALS: Readonly<Partial<Record<SignalName, number>>>;

  /**
   * Register a persistent listener invoked whenever `signal` is delivered to
   * the current OS task.
   *
   * @param signal Signal name to listen for (must be catchable on this host).
   * @param handler Callback invoked with the delivered signal name.
   * @returns Frozen {@link SignalSubscription} handle.
   * @throws {TypeError} when `signal` is unsupported or `handler` is not a function.
   * @throws {RangeError} when `signal` cannot be caught (such as `"SIGKILL"`).
   *
   * @example
   * ```ts
   * import { on } from "vael:os/signals";
   *
   * const sub = on("SIGUSR1", (sig) => console.log(sig));
   * sub.dispose();
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function on(
    signal: SignalName,
    handler: (signal: SignalName) => void,
  ): SignalSubscription;

  /**
   * Register a one-shot listener invoked at most once when `signal` is next
   * delivered to the current OS task.
   *
   * @param signal Signal name to listen for (must be catchable on this host).
   * @param handler Callback invoked with the delivered signal name.
   * @returns Frozen {@link SignalSubscription} handle.
   * @throws {TypeError} when `signal` is unsupported or `handler` is not a function.
   * @throws {RangeError} when `signal` cannot be caught (such as `"SIGKILL"`).
   *
   * @example
   * ```ts
   * import { once } from "vael:os/signals";
   *
   * const sub = once("SIGUSR1", (sig) => console.log("once", sig));
   * sub.dispose();
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function once(
    signal: SignalName,
    handler: (signal: SignalName) => void,
  ): SignalSubscription;

  /**
   * Remove the first active listener registered for `(signal, handler)`.
   *
   * @param signal Signal name.
   * @param handler Callback function previously passed to {@link on} or {@link once}.
   * @returns `true` if a matching active listener was found and disposed, `false` otherwise.
   * @throws {TypeError} when `signal` is unsupported or `handler` is not a function.
   *
   * @example
   * ```ts
   * import { on, off } from "vael:os/signals";
   *
   * const handler = () => {};
   * on("SIGUSR1", handler);
   * console.log(off("SIGUSR1", handler));
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function off(
    signal: SignalName,
    handler: (signal: SignalName) => void,
  ): boolean;

  /**
   * Asynchronously wait for the next delivery of `signal`, optionally bounded
   * by `options.timeout` milliseconds.
   *
   * Rejects with an `Error` having `code === "VAEL_OS_SIGNAL_TIMEOUT"` if the
   * timeout expires first.
   *
   * @param signal Catchable signal name to wait for.
   * @param options Optional timeout settings (`timeout` in `1..=86_400_000` ms).
   * @returns Promise resolving to the delivered {@link SignalName}.
   * @throws {TypeError} when `signal` or `options` has an invalid type.
   * @throws {RangeError} when `signal` is uncatchable or `options.timeout` is out of range.
   *
   * @example
   * ```ts
   * import { waitFor } from "vael:os/signals";
   *
   * try {
   *   await waitFor("SIGALRM", { timeout: 25 });
   * } catch (err) {
   *   console.log((err as Error & { code?: string }).code);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function waitFor(
    signal: SignalName,
    options?: WaitForOptions,
  ): Promise<SignalName>;

  /**
   * Send a signal to a single target PID (`pid >= 1`).
   *
   * This is not limited to the caller or its children. Any task of the same
   * UID can be signaled. `raise` delivers a signal to the caller.
   *
   * Defaults to `"SIGTERM"`. Signal `0` performs a liveness/permission probe.
   * On Windows, supports `0`, `"SIGTERM"`, and `"SIGKILL"` via `OpenProcess`
   * and `TerminateProcess`.
   *
   * @param pid Target PID (safe positive integer `>= 1`).
   * @param signal Signal name or numeric signal (defaults to `"SIGTERM"`).
   * @throws {TypeError} when `pid` or `signal` has an invalid type.
   * @throws {RangeError} when `pid` is not a safe positive integer or `signal` number is out of range.
   * @throws {Error} when the OS signal call fails.
   *
   * @example
   * ```ts
   * import { send } from "vael:os/signals";
   * import { current } from "vael:os/proc";
   *
   * send(current().pid, 0);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function send(pid: number, signal?: SignalName | number): void;

  /**
   * Deliver `signal` to the caller.
   *
   * @example
   * ```ts
   * import { raise } from "vael:os/signals";
   * raise("SIGCONT");
   * ```
   */
  export function raise(signal: SignalName | number): void;
}
