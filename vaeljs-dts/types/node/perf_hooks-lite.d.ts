/**
 * Node-compatible high-resolution timing and performance measurement utilities
 * (`node:perf_hooks`) for `vjs-lite`.
 *
 * Available in `vjs-lite`. Enabled by default unless
 * `--no-node-compat` is passed. `monitorEventLoopDelay` requires the timers
 * feature; in timer-less builds its `enable()` throws
 * `ERR_NOT_IMPLEMENTED`.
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
  export class PerformanceObserverEntryList {
    /**
     * Return all observed entries in chronological order.
     *
     * @example
     * ```ts
     * import { PerformanceObserver } from "node:perf_hooks";
     *
     * const observer = new PerformanceObserver((list) => {
     *   for (const entry of list.getEntries()) {
     *     console.log(entry.name, entry.duration);
     *   }
     * });
     * observer.observe({ entryTypes: ["mark"] });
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
     * const observer = new PerformanceObserver((list) => {
     *   const matches = list.getEntriesByName("init", "mark");
     *   console.log(matches.length);
     * });
     * observer.observe({ entryTypes: ["mark"] });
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
     * const observer = new PerformanceObserver((list) => {
     *   const measures = list.getEntriesByType("measure");
     *   console.log(measures.length);
     * });
     * observer.observe({ entryTypes: ["measure"] });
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
    /** Minor mark-sweep GC kind constant. @since 0.0.0-alpha.2 */
    readonly NODE_PERFORMANCE_GC_MINOR_MARK_SWEEP: number;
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
    /** User-supplied detail payload (`null` when none was given). @since 0.0.0-alpha.2 */
    readonly detail: unknown;

    /**
     * Return a plain JSON-serializable representation of this entry.
     *
     * @returns Entry summary object.
     * @example
     * ```ts
     * import { performance } from "node:perf_hooks";
     *
     * const mark = performance.mark("checkpoint");
     * console.log(JSON.stringify(mark.toJSON()));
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
     * import { PerformanceObserver, performance } from "node:perf_hooks";
     *
     * const observer = new PerformanceObserver((list) => {
     *   console.log(list.getEntries().map((e) => e.name));
     * });
     * observer.observe({ type: "mark", buffered: true });
     * performance.mark("ready");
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
     * const observer = new PerformanceObserver(() => {});
     * observer.observe({ entryTypes: ["mark"] });
     * observer.disconnect();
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
     * import { PerformanceObserver, performance } from "node:perf_hooks";
     *
     * const observer = new PerformanceObserver(() => {});
     * observer.observe({ entryTypes: ["mark"] });
     * performance.mark("queued");
     * const pending = observer.takeRecords();
     * console.log(pending.length);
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
  export class Performance {
    /** Resource-timing buffer-full handler (`null` until assigned). @since 0.0.0-alpha.2 */
    onresourcetimingbufferfull: ((this: Performance, event: { type: string }) => unknown) | null;
    /** Node process timing details (`nodeTiming` entry). @since 0.0.0-alpha.2 */
    readonly nodeTiming: NodeTiming;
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
     * const t1 = performance.now();
     * console.log(t1 - t0);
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
     * const mark = performance.mark("db:start", { detail: { query: "SELECT 1" } });
     * console.log(mark.startTime);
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
     * const entry = performance.measure("a-to-b", "a", "b");
     * console.log(entry.duration);
     * ```
     * @example
     * ```ts
     * import { performance } from "node:perf_hooks";
     *
     * const start = performance.now();
     * const entry = performance.measure("explicit", { start, duration: 12.5 });
     * console.log(entry.duration); // 12.5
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
     * performance.mark("temp");
     * performance.clearMarks("temp");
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
     * performance.measure("op");
     * performance.clearMeasures("op");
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
     * performance.mark("step-1");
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
     * performance.mark("render");
     * console.log(performance.getEntriesByName("render", "mark").length);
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
     * performance.mark("boot");
     * console.log(performance.getEntriesByType("mark").length);
     * ```
     * @since 0.0.0-alpha.2
     */
    getEntriesByType(type: string): PerformanceEntry[];
    /**
     * Wrap `fn` so connected `function` observers receive timing entries.
     * Entries are delivered to observers only (never stored in the timeline)
     * and no work happens when no `function` observer is connected.
     * @since 0.0.0-alpha.2
     * @example
     * ```ts
     * import { performance } from "node:perf_hooks";
     * const timed = performance.timerify(() => 42);
     * console.log(timed());
     * ```
     */
    timerify<F extends (...args: any[]) => any>(fn: F, options?: TimerifyOptions): F;
    /**
     * Return measured event-loop utilization counters, optionally as deltas
     * from a previous `eventLoopUtilization()` result.
     * @since 0.0.0-alpha.2
     * @example
     * ```ts
     * import { performance } from "node:perf_hooks";
     * const before = performance.eventLoopUtilization();
     * console.log(performance.eventLoopUtilization(before));
     * ```
     */
    eventLoopUtilization(previous?: EventLoopUtilization): EventLoopUtilization;
    /**
     * Remove all resource entries from the timeline.
     * @since 0.0.0-alpha.2
     * @example
     * ```ts
     * import { performance } from "node:perf_hooks";
     * performance.clearResourceTimings();
     * console.log(performance.getEntriesByType("resource").length);
     * ```
     */
    clearResourceTimings(): void;
    /**
     * Record a resource timing entry from `entryInfo`.
     * @since 0.0.0-alpha.2
     * @example
     * ```ts
     * import { performance } from "node:perf_hooks";
     * const entry = performance.markResourceTiming({ name: "boot", startTime: 0, duration: 5 });
     * console.log(entry.name);
     * ```
     */
    markResourceTiming(
      entryInfo: ResourceTimingInfo,
      startTime?: number,
      duration?: number,
      initiatorType?: string,
      deliveryType?: string,
      nextHopProtocol?: string,
      transferSize?: number,
      encodedBodySize?: number,
      decodedBodySize?: number,
    ): PerformanceResourceTiming;
    /**
     * Bound the number of retained resource entries; oldest entries are
     * dropped past the limit and `onresourcetimingbufferfull` fires.
     * @since 0.0.0-alpha.2
     * @example
     * ```ts
     * import { performance } from "node:perf_hooks";
     * performance.setResourceTimingBufferSize(100);
     * ```
     */
    setResourceTimingBufferSize(size: number): void;
    /**
     * Return a JSON representation containing `timeOrigin`.
     *
     * @example
     * ```ts
     * import { performance } from "node:perf_hooks";
     *
     * console.log(performance.toJSON().timeOrigin);
     * ```
     * @since 0.0.0-alpha.2
     */
    toJSON(): { nodeTiming: NodeTiming; timeOrigin: number; eventLoopUtilization: EventLoopUtilization };
  }


  /**
   * Event-loop utilization counters returned by `eventLoopUtilization()`.
   * @since 0.0.0-alpha.2
   */
  export interface EventLoopUtilization {
    /** Cumulative idle milliseconds. @since 0.0.0-alpha.2 */
    readonly idle: number;
    /** Cumulative active (busy) milliseconds. @since 0.0.0-alpha.2 */
    readonly active: number;
    /** `active / (active + idle)`, or `0` when no time has been measured. @since 0.0.0-alpha.2 */
    readonly utilization: number;
  }

  /**
   * Node process timing entry exposed as `performance.nodeTiming`.
   * @since 0.0.0-alpha.2
   */
  export interface NodeTiming {
    readonly name: string;
    readonly entryType: string;
    readonly startTime: number;
    readonly duration: number;
    readonly nodeStart: number;
    readonly v8Start: number;
    readonly bootstrapComplete: number;
    readonly environment: number;
    readonly loopStart: number;
    readonly loopExit: number;
    readonly idleTime: number;
  }

  /**
   * Entry-info object accepted by `performance.markResourceTiming()`.
   * @since 0.0.0-alpha.2
   */
  export interface ResourceTimingInfo {
    readonly name?: string;
    readonly initiatorType?: string;
    readonly startTime?: number;
    readonly duration?: number;
    readonly deliveryType?: string;
    readonly nextHopProtocol?: string;
    readonly transferSize?: number;
    readonly encodedBodySize?: number;
    readonly decodedBodySize?: number;
  }

  /**
   * Resource timing timeline entry.
   * @since 0.0.0-alpha.2
   */
  export class PerformanceResourceTiming extends PerformanceEntry {
    readonly initiatorType: string;
    readonly deliveryType: string;
    readonly nextHopProtocol: string;
    readonly transferSize: number;
    readonly encodedBodySize: number;
    readonly decodedBodySize: number;
    readonly serverTiming: readonly unknown[];
    readonly workerStart: number;
    readonly fetchStart: number;
    readonly domainLookupStart: number;
    readonly domainLookupEnd: number;
    readonly connectStart: number;
    readonly connectEnd: number;
    readonly secureConnectionStart: number;
    readonly redirectStart: number;
    readonly redirectEnd: number;
    readonly requestStart: number;
    readonly responseStart: number;
    readonly responseEnd: number;
  }

  /**
   * Options accepted by `createHistogram()`.
   * @since 0.0.0-alpha.2
   */
  export interface CreateHistogramOptions {
    readonly min?: number;
    readonly max?: number;
    readonly figures?: number;
    readonly significantFigures?: number;
  }

  /**
   * Options accepted by `timerify()`.
   * @since 0.0.0-alpha.2
   */
  export interface TimerifyOptions {
    readonly histogram?: Histogram;
  }

  /**
   * HDR-style histogram returned by `createHistogram()` and chunk snapshots.
   * @since 0.0.0-alpha.2
   */
  export interface Histogram {
    readonly min: number;
    readonly minBigInt: bigint;
    readonly max: number;
    readonly maxBigInt: bigint;
    readonly mean: number;
    readonly stddev: number;
    readonly count: number;
    readonly countBigInt: bigint;
    readonly exceeds: number;
    readonly exceedsBigInt: bigint;
    readonly skewness: number;
    readonly kurtosis: number;
    readonly ewmaMean: number;
    readonly ewmaStddev: number;
    readonly ewmaErrorRate: number;
    readonly percentiles: Map<number, number>;
    /**
     * Record one integer sample (`>= 0`).
     * @since 0.0.0-alpha.2
     * @example
     * ```ts
     * import { createHistogram } from "node:perf_hooks";
     * const histogram = createHistogram();
     * histogram.record(42);
     * console.log(histogram.count);
     * ```
     */
    record(value: number | bigint): void;
    /**
     * Return the value at `percentile` (`0 < percentile <= 100`).
     * @since 0.0.0-alpha.2
     * @example
     * ```ts
     * import { createHistogram } from "node:perf_hooks";
     * const histogram = createHistogram();
     * histogram.record(10);
     * console.log(histogram.percentile(99));
     * ```
     */
    percentile(percentile: number): number;
    /**
     * BigInt variant of `percentile()`.
     * @since 0.0.0-alpha.2
     * @example
     * ```ts
     * import { createHistogram } from "node:perf_hooks";
     * const histogram = createHistogram();
     * histogram.record(10);
     * console.log(histogram.percentileBigInt(99));
     * ```
     */
    percentileBigInt(percentile: number): bigint;
    /**
     * Clear all recorded samples and statistics.
     * @since 0.0.0-alpha.2
     * @example
     * ```ts
     * import { createHistogram } from "node:perf_hooks";
     * const histogram = createHistogram();
     * histogram.record(10);
     * histogram.reset();
     * console.log(histogram.count);
     * ```
     */
    reset(): void;
    /**
     * Return an independent snapshot copy of this histogram.
     * @since 0.0.0-alpha.2
     * @example
     * ```ts
     * import { createHistogram } from "node:perf_hooks";
     * const histogram = createHistogram();
     * histogram.record(10);
     * const snap = histogram.snapshot();
     * console.log(snap.count);
     * ```
     */
    snapshot(): Histogram;
    /**
     * Export this histogram as opaque bytes for `importHistogram()`.
     * @since 0.0.0-alpha.2
          * @example
     * ```ts
     * import { createHistogram } from "node:perf_hooks";
     * const histogram = createHistogram();
     * histogram.record(10);
     * const bytes = histogram.export();
     * console.log(bytes.length);
     * ```
     */
    export(): Uint8Array;
    /**
     * Fraction of samples less than or equal to `value`.
     * @since 0.0.0-alpha.2
     * @example
     * ```ts
     * import { createHistogram } from "node:perf_hooks";
     * const histogram = createHistogram();
     * histogram.record(10);
     * console.log(histogram.cdf(10));
     * ```
     */
    cdf(value: number): number;
    /**
     * Fraction of samples greater than `value`.
     * @since 0.0.0-alpha.2
     * @example
     * ```ts
     * import { createHistogram } from "node:perf_hooks";
     * const histogram = createHistogram();
     * histogram.record(10);
     * console.log(histogram.ccdf(10));
     * ```
     */
    ccdf(value: number): number;
    /**
     * Number of samples falling in the bucket containing `value`.
     * @since 0.0.0-alpha.2
     * @example
     * ```ts
     * import { createHistogram } from "node:perf_hooks";
     * const histogram = createHistogram();
     * histogram.record(10);
     * console.log(histogram.countAt(10));
     * ```
     */
    countAt(value: number): number;
    /**
     * Confidence interval `[low, high]` around the mean.
     * @since 0.0.0-alpha.2
     * @example
     * ```ts
     * import { createHistogram } from "node:perf_hooks";
     * const histogram = createHistogram();
     * histogram.record(10);
     * const [lo, hi] = histogram.meanCI();
     * console.log(lo, hi);
     * ```
     */
    meanCI(): [number, number];
    /**
     * JSON representation of the aggregate statistics.
     * @since 0.0.0-alpha.2
     * @example
     * ```ts
     * import { createHistogram } from "node:perf_hooks";
     * const histogram = createHistogram();
     * histogram.record(10);
     * console.log(histogram.toJSON().count);
     * ```
     */
    toJSON(): Record<string, unknown>;
  }

  /**
   * Options accepted by `createSlidingWindowHistogram()`.
   * Exactly one of `chunkDuration` / `recordsPerChunk` is required.
   * @since 0.0.0-alpha.2
   */
  export interface SlidingWindowHistogramOptions {
    readonly chunks: number;
    readonly chunkDuration?: number;
    readonly recordsPerChunk?: number;
    readonly min?: number;
    readonly max?: number;
    readonly significantFigures?: number;
  }

  /**
   * Sliding-chunk histogram; `snapshot()` merges the retained chunks.
   * @since 0.0.0-alpha.2
   */
  export interface SlidingWindowHistogram {
    /**
     * Record one integer sample into the current chunk.
     * @since 0.0.0-alpha.2
     * @example
     * ```ts
     * import { createSlidingWindowHistogram } from "node:perf_hooks";
     * const sliding = createSlidingWindowHistogram({ chunks: 3, recordsPerChunk: 10 });
     * sliding.record(42);
     * console.log(sliding.snapshot().count);
     * ```
     */
    record(value: number | bigint): void;
    /**
     * Merge the retained chunks into a `Histogram` snapshot.
     * @since 0.0.0-alpha.2
     * @example
     * ```ts
     * import { createSlidingWindowHistogram } from "node:perf_hooks";
     * const sliding = createSlidingWindowHistogram({ chunks: 3, recordsPerChunk: 10 });
     * sliding.record(42);
     * console.log(sliding.snapshot().mean);
     * ```
     */
    snapshot(): Histogram;
    /**
     * Clear all chunks.
     * @since 0.0.0-alpha.2
     * @example
     * ```ts
     * import { createSlidingWindowHistogram } from "node:perf_hooks";
     * const sliding = createSlidingWindowHistogram({ chunks: 3, recordsPerChunk: 10 });
     * sliding.record(42);
     * sliding.reset();
     * console.log(sliding.snapshot().count);
     * ```
     */
    reset(): void;
  }

  /**
   * Options accepted by `monitorEventLoopDelay()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface EventLoopDelayMonitorOptions {
    /** Sampling resolution in milliseconds (default `10`). @since 0.0.0-alpha.2 */
    resolution?: number;
  }

  /**
   * Histogram recording event-loop scheduling delay samples in nanoseconds.
   *
   * @since 0.0.0-alpha.2
   */
  export interface IntervalHistogram {
    /** Minimum observed delay in nanoseconds. @since 0.0.0-alpha.2 */
    readonly min: number;
    /** Maximum observed delay in nanoseconds. @since 0.0.0-alpha.2 */
    readonly max: number;
    /** Arithmetic mean delay in nanoseconds. @since 0.0.0-alpha.2 */
    readonly mean: number;
    /** Standard deviation of delay samples in nanoseconds. @since 0.0.0-alpha.2 */
    readonly stddev: number;
    /** Total number of recorded samples. @since 0.0.0-alpha.2 */
    readonly count: number;
    /** Number of times the event-loop delay exceeded the histogram maximum. @since 0.0.0-alpha.2 */
    readonly exceeds: number;
    /** Map of recorded percentile buckets to nanosecond values. @since 0.0.0-alpha.2 */
    readonly percentiles: Map<number, number>;
    /**
     * Start collecting event-loop delay samples.
     *
     * @example
     * ```ts
     * import { monitorEventLoopDelay } from "node:perf_hooks";
     *
     * const histogram = monitorEventLoopDelay({ resolution: 20 });
     * console.log(histogram.enable());
     * histogram.disable();
     * ```
     * @since 0.0.0-alpha.2
     */
    enable(): boolean;
    /**
     * Stop collecting event-loop delay samples.
     *
     * @example
     * ```ts
     * import { monitorEventLoopDelay } from "node:perf_hooks";
     *
     * const histogram = monitorEventLoopDelay();
     * histogram.enable();
     * console.log(histogram.disable());
     * ```
     * @since 0.0.0-alpha.2
     */
    disable(): boolean;
    /**
     * Reset all collected histogram statistics.
     *
     * @example
     * ```ts
     * import { monitorEventLoopDelay } from "node:perf_hooks";
     *
     * const histogram = monitorEventLoopDelay();
     * histogram.enable();
     * histogram.reset();
     * histogram.disable();
     * ```
     * @since 0.0.0-alpha.2
     */
    reset(): void;
    /**
     * Return the delay value at the given `percentile` (`0 < percentile <= 100`).
     *
     * @example
     * ```ts
     * import { monitorEventLoopDelay } from "node:perf_hooks";
     *
     * const histogram = monitorEventLoopDelay();
     * histogram.enable();
     * console.log(histogram.percentile(99));
     * histogram.disable();
     * ```
     * @since 0.0.0-alpha.2
     */
    percentile(percentile: number): number;
  }


  /**
   * Create an HDR-style histogram for integer samples.
   * @since 0.0.0-alpha.2
       * @example
    * ```ts
    * import { createHistogram } from "node:perf_hooks";
    * const histogram = createHistogram({ min: 0, max: 1000000 });
    * histogram.record(7);
    * console.log(histogram.mean);
    * ```
    */
  export function createHistogram(options?: CreateHistogramOptions): Histogram;

  /**
   * Create a sliding-chunk histogram over a ring of `chunks`.
   * @since 0.0.0-alpha.2
       * @example
    * ```ts
    * import { createSlidingWindowHistogram } from "node:perf_hooks";
    * const sliding = createSlidingWindowHistogram({ chunks: 3, recordsPerChunk: 10 });
    * sliding.record(42);
    * console.log(sliding.snapshot().count);
    * ```
    */
  export function createSlidingWindowHistogram(options: SlidingWindowHistogramOptions): SlidingWindowHistogram;

  /**
   * Return measured event-loop utilization counters, optionally as deltas
   * from a previous result.
   * @since 0.0.0-alpha.2
       * @example
    * ```ts
    * import { eventLoopUtilization } from "node:perf_hooks";
    * const before = eventLoopUtilization();
    * console.log(eventLoopUtilization(before).utilization);
    * ```
    */
  export function eventLoopUtilization(previous?: EventLoopUtilization): EventLoopUtilization;

  /**
   * Import a histogram previously produced by `Histogram.export()`.
   * Experimental.
   * @since 0.0.0-alpha.2
       * @example
    * ```ts
    * import { createHistogram, importHistogram } from "node:perf_hooks";
    * const histogram = createHistogram();
    * histogram.record(7);
    * const restored = importHistogram(histogram.export());
    * console.log(restored.mean);
    * ```
    */
  export function importHistogram(data: Uint8Array): Histogram;

  /**
   * Wrap `fn` so connected `function` observers receive timing entries.
   * @since 0.0.0-alpha.2
   * @example
   * ```ts
   * import { timerify } from "node:perf_hooks";
   * const timed = timerify(() => 42);
   * console.log(timed());
   * ```
   */
  export function timerify<F extends (...args: any[]) => any>(fn: F, options?: TimerifyOptions): F;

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
   * Create an event-loop delay histogram monitor (`vjs` only).
   *
   * @param options Optional sampling resolution configuration.
   * @returns An `IntervalHistogram` monitor (call `.enable()` to begin sampling).
   * @example
   * ```ts
   * import { monitorEventLoopDelay } from "node:perf_hooks";
   *
   * const h = monitorEventLoopDelay({ resolution: 10 });
   * h.enable();
   * console.log(h.mean, h.max);
   * h.disable();
   * ```
   * @since 0.0.0-alpha.2
   */
  export function monitorEventLoopDelay(options?: EventLoopDelayMonitorOptions): IntervalHistogram;

  /**
   * Default export mirroring `node:perf_hooks` named exports.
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
    /** Event-loop delay histogram monitor factory. @since 0.0.0-alpha.2 */
    monitorEventLoopDelay: typeof monitorEventLoopDelay;
    /** `Performance` constructor (illegal to call directly). @since 0.0.0-alpha.2 */
    Performance: typeof Performance;
    /** `PerformanceObserverEntryList` constructor (illegal to call directly). @since 0.0.0-alpha.2 */
    PerformanceObserverEntryList: typeof PerformanceObserverEntryList;
    /** `PerformanceResourceTiming` constructor (illegal to call directly). @since 0.0.0-alpha.2 */
    PerformanceResourceTiming: typeof PerformanceResourceTiming;
    /** Histogram factory. @since 0.0.0-alpha.2 */
    createHistogram: typeof createHistogram;
    /** Sliding-chunk histogram factory. @since 0.0.0-alpha.2 */
    createSlidingWindowHistogram: typeof createSlidingWindowHistogram;
    /** Event-loop utilization counters. @since 0.0.0-alpha.2 */
    eventLoopUtilization: typeof eventLoopUtilization;
    /** Import an exported histogram. @since 0.0.0-alpha.2 */
    importHistogram: typeof importHistogram;
    /** Function timer wrapper. @since 0.0.0-alpha.2 */
    timerify: typeof timerify;
  };
  /**
   * Default export object providing the `node:perf_hooks` API.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
