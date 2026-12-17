/**
 * UTC five-field cron scheduler and next-occurrence calculator.
 *
 * Available in the `vjs` (`vaeljs`) runtime only; absent in `vjs-lite` and
 * `wasm32`. Evaluates standard five-field UTC expressions
 * (`minute hour day-of-month month day-of-week`) with overlap and missed-tick
 * protection.
 *
 * Day-of-month and day-of-week follow the POSIX/Vixie rule. A field is
 * unrestricted when its resolved value set covers the whole field range: `*`,
 * a wildcard with step 1, and `1-31` for day-of-month (and `0-7` for
 * day-of-week) all behave as unrestricted. When both fields are restricted, a
 * day matches when either matches; when only one is restricted, that field
 * alone decides.
 *
 * Every occurrence is UTC. There is no local-time mode, DST handling, or
 * time-zone option; `0 9 * * *` is 09:00 UTC. A local 09:00 schedule must be
 * converted to the current UTC offset by the caller (for example with `Intl`
 * or `vael:fmt`) and re-created when the offset changes at a DST transition.
 *
 * Without an `onEvent` observer, a callback error is written as a diagnostic
 * line to stderr and the schedule continues; with an observer it is delivered
 * as a non-fatal `error` event. `onEvent` errors are discarded.
 *
 * @example
 * ```ts
 * import { cron, next } from "vael:cron";
 *
 * const upcoming = next("0 9 * * 1-5", new Date("2026-01-01T00:00:00Z"));
 * console.log(upcoming?.toISOString());
 *
 * const job = cron("* * * * *", () => {
 *   console.log("tick");
 * });
 * job.dispose();
 * ```
 *
 * @since 0.0.0-alpha.0
 */
declare module "vael:cron" {
  /**
   * Error codes reported on `CronError.code`.
   *
   * @since 0.0.0-alpha.0
   */
  export type CronErrorCode =
    | "VAEL_CRON_EXPRESSION"
    | "VAEL_CRON_EXPRESSION_LENGTH"
    | "VAEL_CRON_LIMIT"
    | "VAEL_CRON_NO_OCCURRENCE"
    | "VAEL_CRON_ARGUMENT";

  /**
   * Error thrown for invalid cron expressions, expression length limits, job
   * limits, missing future occurrences, or invalid cron arguments.
   *
   * @since 0.0.0-alpha.0
   */
  export class CronError extends Error {
    /**
     * Error name (`"CronError"`).
     *
     * @since 0.0.0-alpha.0
     */
    override name: "CronError";

    /**
     * Machine-readable cron error code.
     *
     * @since 0.0.0-alpha.0
     */
    code: CronErrorCode;

    /**
     * Construct a `CronError`.
     *
     * @param code Machine-readable `CronErrorCode`.
     * @param message Human-readable error message.
     * @example
     * ```ts
     * import { CronError } from "vael:cron";
     *
     * const err = new CronError("VAEL_CRON_EXPRESSION", "invalid minute field");
     * console.log(err.name, err.code); // "CronError" "VAEL_CRON_EXPRESSION"
     * ```
     * @since 0.0.0-alpha.0
     */
    constructor(code: CronErrorCode, message: string);
  }

  /**
   * Scheduler lifecycle event passed to `options.onEvent`.
   *
   * @since 0.0.0-alpha.0
   */
  export type CronEvent =
    | {
        /** Tick arrived while the previous callback was still running and was skipped. @since 0.0.0-alpha.0 */
        readonly type: "overlap";
        /** Scheduled UTC occurrence time. @since 0.0.0-alpha.0 */
        readonly scheduledTime: Date;
        /** Actual UTC wake-up time. @since 0.0.0-alpha.0 */
        readonly wokeAt: Date;
      }
    | {
        /** Wake-up was late enough that the following occurrence was already due; stale tick was skipped. @since 0.0.0-alpha.0 */
        readonly type: "missed";
        /** Scheduled UTC occurrence time that was missed. @since 0.0.0-alpha.0 */
        readonly scheduledTime: Date;
        /** Actual UTC wake-up time. @since 0.0.0-alpha.0 */
        readonly wokeAt: Date;
        /** Number of stale occurrences skipped by this wake-up. @since 0.0.0-alpha.0 */
        readonly skipped: number;
      }
    | {
        /** Callback threw synchronously, returned a rejected Promise, or the scheduler encountered a wait error. @since 0.0.0-alpha.0 */
        readonly type: "error";
        /** Thrown or rejected value. @since 0.0.0-alpha.0 */
        readonly error: unknown;
        /** `true` if a fatal scheduler error terminated the job; `false` for a callback error. @since 0.0.0-alpha.0 */
        readonly fatal: boolean;
      }
    | {
        /** Job ended and released its host resource. @since 0.0.0-alpha.0 */
        readonly type: "stop";
        /** Why the job stopped. @since 0.0.0-alpha.0 */
        readonly reason: "disposed" | "completed";
      };

  /**
   * Options accepted by `cron(expression, callback, options)`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface CronOptions {
    /**
     * Observer invoked with frozen `overlap`, `missed`, `error`, or `stop`
     * events. It is read once and errors thrown by it are discarded so the
     * schedule stays alive.
     *
     * @since 0.0.0-alpha.0
     */
    onEvent?: (event: CronEvent) => void;
  }

  /**
   * Frozen handle controlling a scheduled UTC cron job.
   *
   * Undisposed jobs keep the event loop alive by default; `unref()` releases
   * the event-loop ref while the job remains active, and `ref()` restores it.
   * `[Symbol.dispose]` is also installed as an alias for `dispose` when
   * `Symbol.dispose` exists in the engine.
   *
   * @since 0.0.0-alpha.0
   */
  export interface CronJob {
    /** Validated cron expression text for this job. @since 0.0.0-alpha.0 */
    readonly expression: string;

    /** Whether `dispose()` has ended this job. @since 0.0.0-alpha.0 */
    readonly disposed: boolean;

    /** Whether this job is still active (`!disposed`). @since 0.0.0-alpha.0 */
    readonly active: boolean;

    /**
     * Cancel any pending timer wait and release the host job resource.
     * Idempotent; does not interrupt a callback that is already running.
     *
     * @example
     * ```ts
     * import { cron } from "vael:cron";
     *
     * const job = cron("5 * * * *", () => {
     *   console.log("check");
     * });
     * job.dispose();
     * ```
     * @since 0.0.0-alpha.0
     */
    dispose(): void;

    /**
     * Return the next occurrence strictly after `after` (default: now) for this
     * job's already-parsed expression, or `null` when none exists.
     *
     * @param after Optional reference `Date` or epoch milliseconds.
     * @returns Next matching UTC `Date`, or `null`.
     * @throws {TypeError} when `after` has an invalid type.
     * @throws {RangeError} when `after` is an invalid `Date` or non-finite/out-of-range number.
     * @example
     * ```ts
     * import { cron } from "vael:cron";
     *
     * const job = cron("0 * * * *", () => {});
     * console.log(job.next(new Date("2026-01-01T00:00:00Z"))?.toISOString());
     * job.dispose();
     * ```
     * @since 0.0.0-alpha.0
     */
    next(after?: Date | number): Date | null;

    /**
     * Stop keeping the event loop alive for this job's pending wait.
     *
     * @returns This job for chaining.
     * @example
     * ```ts
     * import { cron } from "vael:cron";
     *
     * const job = cron("0 * * * *", () => {}).unref();
     * job.dispose();
     * ```
     * @since 0.0.0-alpha.0
     */
    unref(): CronJob;

    /**
     * Restore the event-loop ref for this job's pending wait.
     *
     * @returns This job for chaining.
     * @example
     * ```ts
     * import { cron } from "vael:cron";
     *
     * const job = cron("0 * * * *", () => {}).unref().ref();
     * job.dispose();
     * ```
     * @since 0.0.0-alpha.0
     */
    ref(): CronJob;

    /**
     * Alias for `dispose` when the engine provides `Symbol.dispose`.
     *
     * @example
     * ```ts
     * import { cron } from "vael:cron";
     *
     * const job = cron("0 * * * *", () => {});
     * job[Symbol.dispose]();
     * ```
     * @since 0.0.0-alpha.0
     */
    [Symbol.dispose](): void;
  }

  /**
   * Schedule `callback` on a UTC five-field cron expression
   * (`minute hour day-of-month month day-of-week`, max 512 bytes).
   *
   * At most 1024 active jobs may exist concurrently. One callback executes at a
   * time; returned Promises are awaited before the next tick is eligible.
   *
   * @param expression Five-field UTC cron expression (no extended `L`/`W`/`#`/`?`).
   * @param callback Invoked with no arguments on each eligible tick.
   * @param options Optional `{ onEvent }` observer.
   * @returns Frozen `CronJob` handle whose `dispose()` stops future ticks.
   * @throws {TypeError} on invalid arguments or unknown options.
   * @throws {CronError} with `code` `"VAEL_CRON_EXPRESSION"`,
   * `"VAEL_CRON_EXPRESSION_LENGTH"`, `"VAEL_CRON_LIMIT"`,
   * `"VAEL_CRON_NO_OCCURRENCE"`, or `"VAEL_CRON_ARGUMENT"`.
   * @example
   * ```ts
   * import { cron } from "vael:cron";
   *
   * const job = cron("0 * * * *", async () => {
   *   console.log("hourly job");
   * }, {
   *   onEvent: (ev) => console.warn(ev.type),
   * });
   * job.dispose();
   * ```
   * @since 0.0.0-alpha.0
   */
  export function cron(
    expression: string,
    callback: () => void | PromiseLike<unknown>,
    options?: CronOptions,
  ): CronJob;

  /**
   * Compute the first UTC occurrence strictly after `after`, or `null` if none
   * exists within the 100-year (`366 * 100` days) search span or `Date` range.
   *
   * @param expression Five-field UTC cron expression (max 512 bytes).
   * @param after Reference `Date` or epoch milliseconds (defaults to current host UTC time).
   * @returns Next matching UTC `Date`, or `null` when no occurrence exists in range.
   * @throws {TypeError} when `expression` or `after` has an invalid type.
   * @throws {RangeError} when `after` is an invalid `Date`, non-finite, or outside the JavaScript `Date` range (`±8.64e15` ms).
   * @throws {CronError} with `code` `"VAEL_CRON_EXPRESSION"`,
   * `"VAEL_CRON_EXPRESSION_LENGTH"`, or `"VAEL_CRON_ARGUMENT"`.
   * @example
   * ```ts
   * import { next } from "vael:cron";
   *
   * const after = new Date("2026-01-01T00:00:00Z");
   * console.log(next("30 12 * * *", after)?.toISOString());
   * ```
   * @since 0.0.0-alpha.0
   */
  export function next(expression: string, after?: Date | number): Date | null;

  /**
   * Number of live cron jobs in this runtime (out of the 1024-job cap).
   *
   * @returns Count of active jobs.
   * @example
   * ```ts
   * import { activeJobs, cron } from "vael:cron";
   *
   * const job = cron("0 * * * *", () => {});
   * console.log(activeJobs()); // 1
   * job.dispose();
   * ```
   * @since 0.0.0-alpha.0
   */
  export function activeJobs(): number;
}
