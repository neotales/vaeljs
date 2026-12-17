/**
 * HTTP retry classification and `Retry-After` header parsing helpers.
 *
 * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes.
 * Provides RFC-compliant `Retry-After` parsing (`delta-seconds`, IMF-fixdate,
 * RFC 850, and ANSI C `asctime`), retryable HTTP status classification, and
 * idempotent HTTP method checks.
 *
 * @example
 * ```ts
 * import { mayRetryMethod, retryAfter, retryStatus } from "vael:resilience/http";
 *
 * if (mayRetryMethod("GET") && retryStatus(429)) {
 *   const delayMs = retryAfter("120", { maxMs: 30_000 }) ?? 1000;
 *   console.log("Retry after ms:", delayMs);
 * }
 * ```
 *
 * @since 0.0.0-alpha.5
 */
declare module "vael:resilience/http" {
  /**
   * Options accepted by `retryAfter(headerValue, options)`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface RetryAfterOptions {
    /**
     * Current epoch timestamp in milliseconds used to compute relative
     * HTTP-date deltas (defaults to `Date.now()`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly nowMs?: number;

    /**
     * Maximum delay cap in milliseconds (`>= 0` or `Infinity`, defaults to
     * `2147483647` to stay within the timer contract).
     *
     * @since 0.0.0-alpha.5
     */
    readonly maxMs?: number;
  }

  /**
   * Options accepted by `retryStatus(status, options)`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface RetryStatusOptions {
    /**
     * Which 5xx range to retry: `"all"` (`500..=599`, default) or
     * `"transient"` (`500`, `502`, `503`, `504` only).
     *
     * @since 0.0.0-alpha.5
     */
    readonly includeServerError?: "all" | "transient";
  }

  /**
   * Return whether an HTTP response `status` code is retryable (`408`, `429`,
   * or `500..=599` by default; opt into the transient-only set with
   * `{ includeServerError: "transient" }`).
   *
   * Non-integer or non-numeric values return `false`.
   *
   * @param status HTTP status code to classify.
   * @param options Optional `{ includeServerError }` mode.
   * @returns `true` if `status` is retryable under the chosen mode.
   * @example
   * ```ts
   * import { retryStatus } from "vael:resilience/http";
   *
   * console.log(retryStatus(429)); // true
   * console.log(retryStatus(404)); // false
   * ```
   * @since 0.0.0-alpha.5
   */
  export function retryStatus(status: number, options?: RetryStatusOptions): boolean;

  /**
   * Parse an HTTP `Retry-After` header value (`delta-seconds` or IMF-fixdate /
   * RFC 850 / `asctime` HTTP-date) into milliseconds clamped to `0..=maxMs`.
   *
   * Returns `null` when `headerValue` is `null`, `undefined`, empty,
   * malformed, or in the past relative to `nowMs`.
   *
   * @param headerValue Raw `Retry-After` header string, `null`, or `undefined`.
   * @param options Optional `{ nowMs, maxMs }` overrides.
   * @returns Delay in milliseconds (`0..=maxMs`), or `null` if absent, invalid, or expired.
   * @throws {TypeError} when `headerValue` is not a string, `null`, or `undefined`, or `options` is invalid.
   * @throws {RangeError} when `nowMs` is non-finite or `maxMs` is negative or `NaN`.
   * @example
   * ```ts
   * import { retryAfter } from "vael:resilience/http";
   *
   * console.log(retryAfter("30")); // 30000
   * console.log(retryAfter("120", { maxMs: 60_000 })); // 60000
   * console.log(retryAfter(null)); // null
   * ```
   * @since 0.0.0-alpha.5
   */
  export function retryAfter(
    headerValue: string | null | undefined,
    options?: RetryAfterOptions,
  ): number | null;

  /**
   * Return whether an HTTP `method` may be safely retried: `GET`, `HEAD`,
   * `OPTIONS`, and `TRACE` unconditionally; `PUT` and `DELETE` only when
   * `bodyRewindable` is truthy.
   *
   * Input is trimmed and matched case-insensitively.
   *
   * @param method HTTP method name (for example `"GET"`, `"POST"`, `"PUT"`).
   * @param bodyRewindable Whether the request body can be replayed on retry (defaults to `false`).
   * @returns `true` if the method is safe to retry.
   * @throws {TypeError} when `method` is not a string.
   * @example
   * ```ts
   * import { mayRetryMethod } from "vael:resilience/http";
   *
   * console.log(mayRetryMethod("GET")); // true
   * console.log(mayRetryMethod("POST")); // false
   * console.log(mayRetryMethod("PUT", true)); // true
   * ```
   * @since 0.0.0-alpha.5
   */
  export function mayRetryMethod(method: string, bodyRewindable?: boolean): boolean;
}
