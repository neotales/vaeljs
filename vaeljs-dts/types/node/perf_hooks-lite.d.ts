/**
 * Node-compatible high-resolution timing and performance measurement utilities
 * (`node:perf_hooks`) for `vjs-lite`.
 *
 * Available in `vjs-lite` (`vaeljs-lite`). Provides the subset of performance
 * timeline APIs supported in `vjs-lite` (`PerformanceEntry`, `PerformanceMark`,
 * `PerformanceMeasure`, `PerformanceObserver`, `constants`, `performance`).
 * Enabled by default unless `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import { performance, PerformanceObserver } from "node:perf_hooks";
 *
 * const obs = new PerformanceObserver((list) => {
 *   for (const entry of list.getEntries()) {
 *     console.log(entry.name, entry.duration);
 *   }
 * });
 * obs.observe({ entryTypes: ["measure"] });
 * performance.mark("start");
 * performance.mark("end");
 * performance.measure("work", "start", "end");
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:perf_hooks" {
  /**
   * Options accepted by `performance.mark()` and `new PerformanceMark()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface PerformanceMarkOptions {
    /** Arbitrary metadata attached to the mark entry. @since 0.0.0-alpha.2 */
    detail?: unknown;
    /** Custom high-resolution timestamp in milliseconds. @since 0.0.0-alpha.2 */
    startTime?: number;
  }

  /**
   * Options accepted by `performance.measure()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface PerformanceMeasureOptions {
    /** Arbitrary metadata attached to the measure entry. @since 0.0.0-alpha.2 */
    detail?: unknown;
    /** Explicit duration in milliseconds. @since 0.0.0-alpha.2 */
    duration?: number;
    /** End timestamp or mark name. @since 0.0.0-alpha.2 */
    end?: number | string;
    /** Start timestamp or mark name. @since 0.0.0-alpha.2 */
    start?: number | string;
  }

  /**
   * List of `PerformanceEntry` records delivered to a `PerformanceObserver` callback.
   *
   * @since 0.0.0-alpha.2
   */
  export interface PerformanceObserverEntryList {
    /**
     * Return all observed entries in chronological order.
     *
     * @example
     * ```ts
     * import { PerformanceObserver } from "node:perf_hooks";
     *
     * const obs = new PerformanceObserver((list) => {
     *   console.log(list.getEntries().length);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    getEntries(): PerformanceEntry[];
    /**
     * Return observed entries matching `name` and optional `type`.
     *
     * @example
     * ```ts
     * import { PerformanceObserver } from "node:perf_hooks";
     *
     * const obs = new PerformanceObserver((list) => {
     *   console.log(list.getEntriesByName("task", "measure").length);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    getEntriesByName(name: string, type?: string): PerformanceEntry[];
    /**
     * Return observed entries matching `type`.
     *
     * @example
     * ```ts
     * import { PerformanceObserver } from "node:perf_hooks";
     *
     * const obs = new PerformanceObserver((list) => {
     *   console.log(list.getEntriesByType("mark").length);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    getEntriesByType(type: string): PerformanceEntry[];
  }

  /**
   * Callback invoked by a `PerformanceObserver` when new entries are recorded.
   *
   * @since 0.0.0-alpha.2
   */
  export type PerformanceObserverCallback = (
    list: PerformanceObserverEntryList,
    observer: PerformanceObserver,
  ) => void;

  /**
   * Subscription options accepted by `PerformanceObserver.observe()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface PerformanceObserverObserveOptions {
    /** Array of entry types to observe. @since 0.0.0-alpha.2 */
    entryTypes?: string[];
    /** Single entry type to observe. @since 0.0.0-alpha.2 */
    type?: string;
    /** Deliver previously buffered entries immediately when `true`. @since 0.0.0-alpha.2 */
    buffered?: boolean;
  }

  /**
   * Numeric constants exposed on `perf_hooks.constants`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface PerformanceConstants {
    /** Major GC kind constant. @since 0.0.0-alpha.2 */
    readonly NODE_PERFORMANCE_GC_MAJOR: number;
    /** Minor (scavenge) GC kind constant. @since 0.0.0-alpha.2 */
    readonly NODE_PERFORMANCE_GC_MINOR: number;
    /** Incremental GC kind constant. @since 0.0.0-alpha.2 */
    readonly NODE_PERFORMANCE_GC_INCREMENTAL: number;
    /** Weak-callback GC kind constant. @since 0.0.0-alpha.2 */
    readonly NODE_PERFORMANCE_GC_WEAKCB: number;
    /** No GC flags constant. @since 0.0.0-alpha.2 */
    readonly NODE_PERFORMANCE_GC_FLAGS_NO: number;
    /** Retained-memory construct GC flag. @since 0.0.0-alpha.2 */
    readonly NODE_PERFORMANCE_GC_FLAGS_CONSTRUCT_RETAINED: number;
    /** Forced GC flag. @since 0.0.0-alpha.2 */
    readonly NODE_PERFORMANCE_GC_FLAGS_FORCED: number;
    /** Synchronous phantom processing GC flag. @since 0.0.0-alpha.2 */
    readonly NODE_PERFORMANCE_GC_FLAGS_SYNCHRONOUS_PHANTOM_PROCESSING: number;
    /** All-available-garbage GC flag. @since 0.0.0-alpha.2 */
    readonly NODE_PERFORMANCE_GC_FLAGS_ALL_AVAILABLE_GARBAGE: number;
    /** All-external-memory GC flag. @since 0.0.0-alpha.2 */
    readonly NODE_PERFORMANCE_GC_FLAGS_ALL_EXTERNAL_MEMORY: number;
  }

  /**
   * Base performance timeline entry record.
   *
   * @since 0.0.0-alpha.2
   */
  export class PerformanceEntry {
    /** Entry name. @since 0.0.0-alpha.2 */
    readonly name: string;
    /** Entry category (for example `"mark"` or `"measure"`). @since 0.0.0-alpha.2 */
    readonly entryType: string;
    /** High-resolution start time in milliseconds. @since 0.0.0-alpha.2 */
    readonly startTime: number;
    /** Elapsed duration in milliseconds. @since 0.0.0-alpha.2 */
    readonly duration: number;
    /** Optional user-supplied detail payload. @since 0.0.0-alpha.2 */
    readonly detail?: unknown;

    /**
     * Return a plain JSON-serializable representation of this entry.
     *
     * @returns Entry summary object.
     * @example
     * ```ts
     * import { performance } from "node:perf_hooks";
     *
     * const mark = performance.mark("step");
     * console.log(mark.toJSON().name);
     * ```
     * @since 0.0.0-alpha.2
     */
    toJSON(): {
      name: string;
      entryType: string;
      startTime: number;
      duration: number;
      detail?: unknown;
    };
  }

  /**
   * Performance timeline mark created by `performance.mark()`.
   *
   * @since 0.0.0-alpha.2
   */
  export class PerformanceMark extends PerformanceEntry {
    /** Always `"mark"`. @since 0.0.0-alpha.2 */
    override readonly entryType: "mark";
    /** Always `0`. @since 0.0.0-alpha.2 */
    override readonly duration: 0;

    /**
     * Construct a `PerformanceMark`.
     *
     * @param name Mark identifier.
     * @param options Optional mark timestamp and detail payload.
     * @example
     * ```ts
     * import { PerformanceMark } from "node:perf_hooks";
     *
     * const mark = new PerformanceMark("task:start", { detail: { step: 1 } });
     * console.log(mark.name, mark.entryType, mark.detail);
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(name: string, options?: PerformanceMarkOptions);
  }

  /**
   * Performance timeline duration measurement created by `performance.measure()`.
   *
   * @since 0.0.0-alpha.2
   */
  export class PerformanceMeasure extends PerformanceEntry {
    /** Always `"measure"`. @since 0.0.0-alpha.2 */
    override readonly entryType: "measure";
  }

  /**
   * Observer receiving notifications as new `PerformanceEntry` records are
   * added to the timeline.
   *
   * @since 0.0.0-alpha.2
   */
  export class PerformanceObserver {
    /** List of entry types supported by this runtime. @since 0.0.0-alpha.2 */
    static readonly supportedEntryTypes: readonly string[];

    /**
     * Construct a `PerformanceObserver`.
     *
     * @param callback Callback invoked with matching performance entries.
     * @example
     * ```ts
     * import { PerformanceObserver } from "node:perf_hooks";
     *
     * const observer = new PerformanceObserver((list) => {
     *   console.log(list.getEntries().length);
     * });
     * observer.observe({ entryTypes: ["measure"] });
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(callback: PerformanceObserverCallback);

    /**
     * Begin observing entries matching `options`.
     *
     * @param options Entry type filter and buffering configuration.
     * @example
     * ```ts
     * import { PerformanceObserver } from "node:perf_hooks";
     *
     * const obs = new PerformanceObserver(() => {});
     * obs.observe({ entryTypes: ["mark"] });
     * ```
     * @since 0.0.0-alpha.2
     */
    observe(options: PerformanceObserverObserveOptions): void;

    /**
     * Stop receiving performance entry notifications.
     *
     * @example
     * ```ts
     * import { PerformanceObserver } from "node:perf_hooks";
     *
     * const obs = new PerformanceObserver(() => {});
     * obs.observe({ entryTypes: ["mark"] });
     * obs.disconnect();
     * ```
     * @since 0.0.0-alpha.2
     */
    disconnect(): void;

    /**
     * Drain and return any queued entries not yet delivered to the callback.
     *
     * @returns Array of buffered `PerformanceEntry` items.
     * @example
     * ```ts
     * import { PerformanceObserver } from "node:perf_hooks";
     *
     * const obs = new PerformanceObserver(() => {});
     * console.log(obs.takeRecords().length);
     * ```
     * @since 0.0.0-alpha.2
     */
    takeRecords(): PerformanceEntry[];
  }

  /**
   * Performance measurement interface exposed as `perf_hooks.performance`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface Performance {
    /** High-resolution Unix epoch origin timestamp in milliseconds. @since 0.0.0-alpha.2 */
    readonly timeOrigin: number;
    /**
     * Return current high-resolution monotonic timestamp in milliseconds.
     *
     * @example
     * ```ts
     * import { performance } from "node:perf_hooks";
     *
     * const t0 = performance.now();
     * console.log(performance.now() >= t0);
     * ```
     * @since 0.0.0-alpha.2
     */
    now(): number;
    /**
     * Record a named timestamp mark in the performance timeline.
     *
     * @example
     * ```ts
     * import { performance } from "node:perf_hooks";
     *
     * const m = performance.mark("start");
     * console.log(m.entryType);
     * ```
     * @since 0.0.0-alpha.2
     */
    mark(name: string, options?: PerformanceMarkOptions): PerformanceMark;
    /**
     * Record a duration measurement between marks or timestamps.
     *
     * @example
     * ```ts
     * import { performance } from "node:perf_hooks";
     *
     * performance.mark("a");
     * performance.mark("b");
     * const m = performance.measure("ab", "a", "b");
     * console.log(m.duration >= 0);
     * ```
     * @since 0.0.0-alpha.2
     */
    measure(
      name: string,
      startOrMeasureOptions?: string | PerformanceMeasureOptions,
      endMark?: string,
    ): PerformanceMeasure;
    /**
     * Remove named mark(s) or all marks from the timeline.
     *
     * @example
     * ```ts
     * import { performance } from "node:perf_hooks";
     *
     * performance.mark("tmp");
     * performance.clearMarks("tmp");
     * ```
     * @since 0.0.0-alpha.2
     */
    clearMarks(name?: string): void;
    /**
     * Remove named measure(s) or all measures from the timeline.
     *
     * @example
     * ```ts
     * import { performance } from "node:perf_hooks";
     *
     * performance.clearMeasures();
     * ```
     * @since 0.0.0-alpha.2
     */
    clearMeasures(name?: string): void;
    /**
     * Return all recorded entries in chronological order.
     *
     * @example
     * ```ts
     * import { performance } from "node:perf_hooks";
     *
     * console.log(performance.getEntries().length);
     * ```
     * @since 0.0.0-alpha.2
     */
    getEntries(): PerformanceEntry[];
    /**
     * Return recorded entries matching `name` and optional `type`.
     *
     * @example
     * ```ts
     * import { performance } from "node:perf_hooks";
     *
     * console.log(performance.getEntriesByName("start", "mark").length);
     * ```
     * @since 0.0.0-alpha.2
     */
    getEntriesByName(name: string, type?: string): PerformanceEntry[];
    /**
     * Return recorded entries matching `type`.
     *
     * @example
     * ```ts
     * import { performance } from "node:perf_hooks";
     *
     * console.log(performance.getEntriesByType("measure").length);
     * ```
     * @since 0.0.0-alpha.2
     */
    getEntriesByType(type: string): PerformanceEntry[];
    /**
     * Return a JSON representation containing `timeOrigin`.
     *
     * @example
     * ```ts
     * import { performance } from "node:perf_hooks";
     *
     * console.log(performance.toJSON().timeOrigin > 0);
     * ```
     * @since 0.0.0-alpha.2
     */
    toJSON(): { timeOrigin: number };
  }

  /**
   * Performance GC and entry-type constants.
   *
   * @since 0.0.0-alpha.2
   */
  export const constants: PerformanceConstants;

  /**
   * High-resolution performance measurement API.
   *
   * @since 0.0.0-alpha.2
   */
  export const performance: Performance;

  /**
   * Default export mirroring `node:perf_hooks` named exports (`vjs-lite`).
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    /** `PerformanceEntry` constructor. @since 0.0.0-alpha.2 */
    PerformanceEntry: typeof PerformanceEntry;
    /** `PerformanceMark` constructor. @since 0.0.0-alpha.2 */
    PerformanceMark: typeof PerformanceMark;
    /** `PerformanceMeasure` constructor. @since 0.0.0-alpha.2 */
    PerformanceMeasure: typeof PerformanceMeasure;
    /** `PerformanceObserver` constructor. @since 0.0.0-alpha.2 */
    PerformanceObserver: typeof PerformanceObserver;
    /** Performance constants. @since 0.0.0-alpha.2 */
    readonly constants: PerformanceConstants;
    /** High-resolution performance timeline API. @since 0.0.0-alpha.2 */
    readonly performance: Performance;
  };
  /**
   * Default export object providing the `vjs-lite` `node:perf_hooks` API.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
