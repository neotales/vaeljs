/**
 * Bounded typed metric instruments (counter, up-down counter, gauge,
 * histogram, observable gauge) over a cardinality-guarded registry, with
 * deterministic Prometheus 0.0.4 text and console-summary renderers plus
 * custom JS meter providers.
 *
 * Hard bounds: 2048 instruments per registry, 512 series per instrument
 * (overflow folds into `{ __overflow: "true" }`), 16 labels per series,
 * 64-byte label keys and 256-byte label values.
 *
 * @example
 * ```ts
 * import { createMeter, renderPrometheus } from "vael:metrics";
 *
 * const meter = createMeter("app");
 * const requests = meter.counter("http_requests_total", { description: "Requests" });
 * requests.add(1, { method: "GET", status: "2xx" });
 * const latency = meter.histogram("http_request_duration_seconds");
 * latency.record(0.042, { route: "/api" });
 * console.log(renderPrometheus());
 * ```
 *
 * @since 0.0.0-alpha.19
 */
declare module "vael:metrics" {
  export type MetricLabels = Record<string, string | number | boolean>;

  export interface InstrumentOptions {
    description?: string;
    unit?: string;
    buckets?: number[];
  }

  export interface Instrument {
    readonly name: string;
    readonly type: string;
    readonly meter: string;
    /**
     * @example
     * ```ts
     * const addExample = add;
     * ```
     */
    add(value: number, attrs?: MetricLabels): unknown;
    /**
     * @example
     * ```ts
     * const recordExample = record;
     * ```
     */
    record(value: number, attrs?: MetricLabels): unknown;
    /**
     * @example
     * ```ts
     * const observeExample = observe;
     * ```
     */
    observe(value: number, attrs?: MetricLabels): unknown;
    /**
     * @example
     * ```ts
     * const bindExample = bind;
     * ```
     */
    bind(attrs?: MetricLabels): {
      add(value: number): void;
      record(value: number): void;
      observe(value: number): void;
    };
  }

  export interface ObservableObserver {
    /**
     * @example
     * ```ts
     * const recordExample = record;
     * ```
     */
    record(value: number, attrs?: MetricLabels): void;
    /**
     * @example
     * ```ts
     * const observeExample = observe;
     * ```
     */
    observe(value: number, attrs?: MetricLabels): void;
    /**
     * @example
     * ```ts
     * const addExample = add;
     * ```
     */
    add(value: number, attrs?: MetricLabels): void;
  }

  export interface Meter {
    readonly name: string;
    /**
     * @example
     * ```ts
     * const counterExample = counter;
     * ```
     */
    counter(name: string, opts?: InstrumentOptions): Instrument;
    /**
     * @example
     * ```ts
     * const upDownCounterExample = upDownCounter;
     * ```
     */
    upDownCounter(name: string, opts?: InstrumentOptions): Instrument;
    /**
     * @example
     * ```ts
     * const gaugeExample = gauge;
     * ```
     */
    gauge(name: string, opts?: InstrumentOptions): Instrument;
    /**
     * @example
     * ```ts
     * const histogramExample = histogram;
     * ```
     */
    histogram(name: string, opts?: InstrumentOptions): Instrument;
    /**
     * @example
     * ```ts
     * const observableGaugeExample = observableGauge;
     * ```
     */
    observableGauge(
      name: string,
      callback: (observer: ObservableObserver) => void,
      opts?: InstrumentOptions,
    ): Instrument;
  }

  export interface MetricSample {
    meter: string;
    name: string;
    type: string;
    labels: Record<string, string>;
    value: number;
    timestamp: string;
  }

  /** Community meter provider contract: any such plain object composes. */
  export interface MeterProviderLike {
    name?: string;
    /**
     * @example
     * ```ts
     * const onRecordExample = onRecord;
     * ```
     */
    onRecord?(sample: MetricSample): void;
    /**
     * @example
     * ```ts
     * const snapshotExample = snapshot;
     * ```
     */
    snapshot?(): unknown;
    /**
     * @example
     * ```ts
     * const flushExample = flush;
     * ```
     */
    flush?(): void | Promise<void>;
    /**
     * @example
     * ```ts
     * const shutdownExample = shutdown;
     * ```
     */
    shutdown?(): void | Promise<void>;
  }

  export interface MetricSeriesSnapshot {
    labels: Record<string, string>;
    value?: number;
    count?: number;
    sum?: number;
    min?: number | null;
    max?: number | null;
    buckets?: Array<{ bound: number | string; count: number }>;
  }

  export interface MetricInstrumentSnapshot {
    meter: string;
    name: string;
    type: string;
    description: string;
    unit: string;
    series: MetricSeriesSnapshot[];
  }

  export interface MetricsSnapshot {
    timestamp: string;
    instruments: MetricInstrumentSnapshot[];
    overflow: { cardinality: number; instruments: number };
  }

  export interface SetProviderOptions {
    lock?: boolean;
    veto?: (next: MeterProviderLike, current: MeterProviderLike) => boolean;
  }

  export class ConsoleMeterProvider implements MeterProviderLike {
    /**
     * @example
     * ```ts
     * const constructorExample = constructor;
     * ```
     */
    constructor(opts?: { destination?: "stderr" | "stdout" | ((line: string) => void) | { write(text: string): void } });
    readonly name: string;
    /**
     * @example
     * ```ts
     * const onRecordExample = onRecord;
     * ```
     */
    onRecord(sample: MetricSample): void;
    /**
     * @example
     * ```ts
     * const snapshotExample = snapshot;
     * ```
     */
    snapshot(): MetricsSnapshot;
    /**
     * @example
     * ```ts
     * const flushExample = flush;
     * ```
     */
    flush(): void;
    /**
     * @example
     * ```ts
     * const shutdownExample = shutdown;
     * ```
     */
    shutdown(): void;
  }

  export class MemoryMeterProvider implements MeterProviderLike {
    /**
     * @example
     * ```ts
     * const constructorExample = constructor;
     * ```
     */
    constructor();
    readonly name: string;
    samples: MetricSample[];
    /**
     * @example
     * ```ts
     * const onRecordExample = onRecord;
     * ```
     */
    onRecord(sample: MetricSample): void;
    /**
     * @example
     * ```ts
     * const snapshotExample = snapshot;
     * ```
     */
    snapshot(): MetricsSnapshot;
    /**
     * @example
     * ```ts
     * const clearExample = clear;
     * ```
     */
    clear(): void;
    /**
     * @example
     * ```ts
     * const flushExample = flush;
     * ```
     */
    flush(): void;
    /**
     * @example
     * ```ts
     * const shutdownExample = shutdown;
     * ```
     */
    shutdown(): void;
  }

  export class NoopMeterProvider implements MeterProviderLike {
    /**
     * @example
     * ```ts
     * const constructorExample = constructor;
     * ```
     */
    constructor();
    readonly name: string;
    /**
     * @example
     * ```ts
     * const onRecordExample = onRecord;
     * ```
     */
    onRecord(sample: MetricSample): void;
    /**
     * @example
     * ```ts
     * const snapshotExample = snapshot;
     * ```
     */
    snapshot(): MetricsSnapshot;
    /**
     * @example
     * ```ts
     * const flushExample = flush;
     * ```
     */
    flush(): void;
    /**
     * @example
     * ```ts
     * const shutdownExample = shutdown;
     * ```
     */
    shutdown(): void;
  }

  /** Create a meter bound to the default registry. */
  /**
   * @example
   * ```ts
   * const createMeterExample = createMeter;
   * ```
   */
  export function createMeter(name?: string, opts?: { description?: string; version?: string }): Meter;
  /** Get-or-create the named meter on the default registry. */
  /**
   * @example
   * ```ts
   * const getMeterExample = getMeter;
   * ```
   */
  export function getMeter(name?: string, opts?: { description?: string; version?: string }): Meter;
  /**
   * @example
   * ```ts
   * const setMeterProviderExample = setMeterProvider;
   * ```
   */
  export function setMeterProvider(provider: MeterProviderLike, opts?: SetProviderOptions): MeterProviderLike;
  /**
   * @example
   * ```ts
   * const getMeterProviderExample = getMeterProvider;
   * ```
   */
  export function getMeterProvider(): MeterProviderLike;
  /** Validate and brand a community meter provider. */
  /**
   * @example
   * ```ts
   * const defineMeterProviderExample = defineMeterProvider;
   * ```
   */
  export function defineMeterProvider(spec: MeterProviderLike): MeterProviderLike;
  /** Deterministic Prometheus 0.0.4 text exposition. */
  /**
   * @example
   * ```ts
   * const renderPrometheusExample = renderPrometheus;
   * ```
   */
  export function renderPrometheus(registry?: unknown): string;
  /** Structured snapshot of every instrument and series. */
  /**
   * @example
   * ```ts
   * const snapshotMetricsExample = snapshotMetrics;
   * ```
   */
  export function snapshotMetrics(registry?: unknown): MetricsSnapshot;
  /** Pretty table (default) or single-line NDJSON metrics summary. */
  /**
   * @example
   * ```ts
   * const renderConsoleSummaryExample = renderConsoleSummary;
   * ```
   */
  export function renderConsoleSummary(registry?: unknown, opts?: { format?: "pretty" | "json" | "ndjson" }): string;
  /**
   * @example
   * ```ts
   * const renderConsoleSummaryExample = renderConsoleSummary;
   * ```
   */
  export function renderConsoleSummary(opts?: { format?: "pretty" | "json" | "ndjson" }): string;
}
