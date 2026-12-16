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
     * import { createMeter } from "vael:metrics";
     *
     * const hits = createMeter("cache").counter("cache_hits_total");
     * hits.add(1, { tier: "l1" });
     * ```
     */
    add(value: number, attrs?: MetricLabels): unknown;
    /**
     * @example
     * ```ts
     * import { createMeter } from "vael:metrics";
     *
     * const latency = createMeter("http").histogram("http_duration_seconds");
     * latency.record(0.015, { route: "/health" });
     * ```
     */
    record(value: number, attrs?: MetricLabels): unknown;
    /**
     * @example
     * ```ts
     * import { createMeter } from "vael:metrics";
     *
     * const depth = createMeter("queue").gauge("queue_depth");
     * depth.observe(12, { queue: "jobs" });
     * ```
     */
    observe(value: number, attrs?: MetricLabels): unknown;
    /**
     * @example
     * ```ts
     * import { createMeter } from "vael:metrics";
     *
     * const counter = createMeter("http").counter("http_requests_total");
     * const ok = counter.bind({ status: "200" });
     * ok.add(1);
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
     * import { createMeter } from "vael:metrics";
     *
     * createMeter("sys").observableGauge("open_handles", (obs) => {
     *   obs.record(7, { kind: "socket" });
     * });
     * ```
     */
    record(value: number, attrs?: MetricLabels): void;
    /**
     * @example
     * ```ts
     * import { createMeter } from "vael:metrics";
     *
     * createMeter("sys").observableGauge("pool_idle", (obs) => {
     *   obs.observe(4, { pool: "primary" });
     * });
     * ```
     */
    observe(value: number, attrs?: MetricLabels): void;
    /**
     * @example
     * ```ts
     * import { createMeter } from "vael:metrics";
     *
     * createMeter("sys").observableGauge("workers_active", (obs) => {
     *   obs.add(2, { role: "io" });
     * });
     * ```
     */
    add(value: number, attrs?: MetricLabels): void;
  }

  export interface Meter {
    readonly name: string;
    /**
     * @example
     * ```ts
     * import { createMeter } from "vael:metrics";
     *
     * const requests = createMeter("api").counter("api_requests_total");
     * requests.add(1, { method: "POST" });
     * ```
     */
    counter(name: string, opts?: InstrumentOptions): Instrument;
    /**
     * @example
     * ```ts
     * import { createMeter } from "vael:metrics";
     *
     * const inflight = createMeter("api").upDownCounter("api_inflight");
     * inflight.add(1);
     * inflight.add(-1);
     * ```
     */
    upDownCounter(name: string, opts?: InstrumentOptions): Instrument;
    /**
     * @example
     * ```ts
     * import { createMeter } from "vael:metrics";
     *
     * const temp = createMeter("sensor").gauge("cpu_temp_celsius");
     * temp.record(54.2);
     * ```
     */
    gauge(name: string, opts?: InstrumentOptions): Instrument;
    /**
     * @example
     * ```ts
     * import { createMeter } from "vael:metrics";
     *
     * const dur = createMeter("db").histogram("db_query_seconds", { buckets: [0.01, 0.1, 1] });
     * dur.record(0.032, { op: "select" });
     * ```
     */
    histogram(name: string, opts?: InstrumentOptions): Instrument;
    /**
     * @example
     * ```ts
     * import { createMeter } from "vael:metrics";
     *
     * createMeter("runtime").observableGauge("queue_size", (obs) => {
     *   obs.observe(3);
     * });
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
     * import { defineMeterProvider, type MetricSample } from "vael:metrics";
     *
     * const provider = defineMeterProvider({
     *   onRecord(sample: MetricSample) {
     *     console.log(sample.name, sample.value);
     *   },
     * });
     * ```
     */
    onRecord?(sample: MetricSample): void;
    /**
     * @example
     * ```ts
     * import { getMeterProvider } from "vael:metrics";
     *
     * const snap = getMeterProvider().snapshot?.();
     * ```
     */
    snapshot?(): unknown;
    /**
     * @example
     * ```ts
     * import { getMeterProvider } from "vael:metrics";
     *
     * await getMeterProvider().flush?.();
     * ```
     */
    flush?(): void | Promise<void>;
    /**
     * @example
     * ```ts
     * import { getMeterProvider } from "vael:metrics";
     *
     * await getMeterProvider().shutdown?.();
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
    /** Lock the meter provider so subsequent `setMeterProvider` calls throw `TelemetryError` (`VAEL_TELEMETRY_PROVIDER_LOCKED`). */
    lock?: boolean;
    veto?: (next: MeterProviderLike, current: MeterProviderLike) => boolean;
  }

  export class ConsoleMeterProvider implements MeterProviderLike {
    /**
     * @example
     * ```ts
     * import { ConsoleMeterProvider, setMeterProvider } from "vael:metrics";
     *
     * setMeterProvider(new ConsoleMeterProvider({ destination: "stderr" }));
     * ```
     */
    constructor(opts?: { destination?: "stderr" | "stdout" | ((line: string) => void) | { write(text: string): void } });
    readonly name: string;
    /**
     * @example
     * ```ts
     * import { ConsoleMeterProvider, setMeterProvider, createMeter } from "vael:metrics";
     *
     * setMeterProvider(new ConsoleMeterProvider());
     * createMeter("app").counter("events_total").add(1);
     * ```
     */
    onRecord(sample: MetricSample): void;
    /**
     * @example
     * ```ts
     * import { ConsoleMeterProvider } from "vael:metrics";
     *
     * const snap = new ConsoleMeterProvider().snapshot();
     * console.log(snap.instruments.length);
     * ```
     */
    snapshot(): MetricsSnapshot;
    /**
     * @example
     * ```ts
     * import { ConsoleMeterProvider } from "vael:metrics";
     *
     * new ConsoleMeterProvider().flush();
     * ```
     */
    flush(): void;
    /**
     * @example
     * ```ts
     * import { ConsoleMeterProvider } from "vael:metrics";
     *
     * new ConsoleMeterProvider().shutdown();
     * ```
     */
    shutdown(): void;
  }

  export class MemoryMeterProvider implements MeterProviderLike {
    /**
     * @example
     * ```ts
     * import { MemoryMeterProvider, setMeterProvider, createMeter } from "vael:metrics";
     *
     * const memory = new MemoryMeterProvider();
     * setMeterProvider(memory);
     * createMeter("test").counter("jobs_total").add(1);
     * console.log(memory.samples.length);
     * ```
     */
    constructor();
    readonly name: string;
    samples: MetricSample[];
    /**
     * @example
     * ```ts
     * import { MemoryMeterProvider, setMeterProvider, createMeter } from "vael:metrics";
     *
     * const memory = new MemoryMeterProvider();
     * setMeterProvider(memory);
     * createMeter("test").counter("ticks").add(1);
     * ```
     */
    onRecord(sample: MetricSample): void;
    /**
     * @example
     * ```ts
     * import { MemoryMeterProvider } from "vael:metrics";
     *
     * const snap = new MemoryMeterProvider().snapshot();
     * console.log(snap.timestamp);
     * ```
     */
    snapshot(): MetricsSnapshot;
    /**
     * @example
     * ```ts
     * import { MemoryMeterProvider } from "vael:metrics";
     *
     * const memory = new MemoryMeterProvider();
     * memory.clear();
     * ```
     */
    clear(): void;
    /**
     * @example
     * ```ts
     * import { MemoryMeterProvider } from "vael:metrics";
     *
     * new MemoryMeterProvider().flush();
     * ```
     */
    flush(): void;
    /**
     * @example
     * ```ts
     * import { MemoryMeterProvider } from "vael:metrics";
     *
     * new MemoryMeterProvider().shutdown();
     * ```
     */
    shutdown(): void;
  }

  export class NoopMeterProvider implements MeterProviderLike {
    /**
     * @example
     * ```ts
     * import { NoopMeterProvider, setMeterProvider } from "vael:metrics";
     *
     * setMeterProvider(new NoopMeterProvider());
     * ```
     */
    constructor();
    readonly name: string;
    /**
     * @example
     * ```ts
     * import { NoopMeterProvider, setMeterProvider, createMeter } from "vael:metrics";
     *
     * setMeterProvider(new NoopMeterProvider());
     * createMeter("app").counter("dropped_total").add(1);
     * ```
     */
    onRecord(sample: MetricSample): void;
    /**
     * @example
     * ```ts
     * import { NoopMeterProvider } from "vael:metrics";
     *
     * const snap = new NoopMeterProvider().snapshot();
     * console.log(snap.instruments.length);
     * ```
     */
    snapshot(): MetricsSnapshot;
    /**
     * @example
     * ```ts
     * import { NoopMeterProvider } from "vael:metrics";
     *
     * new NoopMeterProvider().flush();
     * ```
     */
    flush(): void;
    /**
     * @example
     * ```ts
     * import { NoopMeterProvider } from "vael:metrics";
     *
     * new NoopMeterProvider().shutdown();
     * ```
     */
    shutdown(): void;
  }

  /**
   * Create a meter bound to the default registry.
   *
   * @example
   * ```ts
   * import { createMeter } from "vael:metrics";
   *
   * const meter = createMeter("billing", { version: "1.0.0" });
   * meter.counter("invoices_total").add(1);
   * ```
   */
  export function createMeter(name?: string, opts?: { description?: string; version?: string }): Meter;

  /**
   * Get-or-create the named meter on the default registry.
   *
   * @example
   * ```ts
   * import { getMeter } from "vael:metrics";
   *
   * const meter = getMeter("billing");
   * meter.counter("invoices_total").add(1);
   * ```
   */
  export function getMeter(name?: string, opts?: { description?: string; version?: string }): Meter;

  /**
   * Install the realm-wide meter provider (honors `{ lock, veto }`).
   *
   * **Provider lock contract:** Once locked (via `{ lock: true }` or host
   * `RuntimeOptions::with_telemetry_provider_lock(true)`), subsequent calls to
   * `setMeterProvider` throw `TelemetryError` with code
   * `VAEL_TELEMETRY_PROVIDER_LOCKED`, and `getMeterProvider()` returns a
   * frozen facade.
   *
   * @example
   * ```ts
   * import { ConsoleMeterProvider, setMeterProvider } from "vael:metrics";
   *
   * setMeterProvider(new ConsoleMeterProvider(), { lock: true });
   * ```
   */
  export function setMeterProvider(provider: MeterProviderLike, opts?: SetProviderOptions): MeterProviderLike;

  /**
   * Return the realm-wide meter provider. When the provider is locked,
   * returns a frozen read-only facade rather than a mutable live instance.
   *
   * @example
   * ```ts
   * import { getMeterProvider } from "vael:metrics";
   *
   * console.log(getMeterProvider().name);
   * ```
   */
  export function getMeterProvider(): MeterProviderLike;

  /**
   * Validate and brand a community meter provider.
   *
   * @example
   * ```ts
   * import { defineMeterProvider, setMeterProvider, type MetricSample } from "vael:metrics";
   *
   * const provider = defineMeterProvider({
   *   name: "custom-meter",
   *   onRecord(sample: MetricSample) {
   *     console.log(sample.name, sample.value);
   *   },
   * });
   * setMeterProvider(provider);
   * ```
   */
  export function defineMeterProvider(spec: MeterProviderLike): MeterProviderLike;

  /**
   * Deterministic Prometheus 0.0.4 text exposition.
   *
   * @example
   * ```ts
   * import { createMeter, renderPrometheus } from "vael:metrics";
   *
   * createMeter("app").counter("requests_total").add(1);
   * const body = renderPrometheus();
   * ```
   */
  export function renderPrometheus(registry?: unknown): string;

  /**
   * Structured snapshot of every instrument and series.
   *
   * @example
   * ```ts
   * import { snapshotMetrics } from "vael:metrics";
   *
   * const snap = snapshotMetrics();
   * console.log(snap.overflow.cardinality);
   * ```
   */
  export function snapshotMetrics(registry?: unknown): MetricsSnapshot;

  /**
   * Pretty table (default) or single-line NDJSON metrics summary.
   *
   * @example
   * ```ts
   * import { renderConsoleSummary } from "vael:metrics";
   *
   * console.log(renderConsoleSummary(undefined, { format: "pretty" }));
   * ```
   */
  export function renderConsoleSummary(registry?: unknown, opts?: { format?: "pretty" | "json" | "ndjson" }): string;
  /**
   * Pretty table (default) or single-line NDJSON metrics summary for the default registry.
   *
   * @example
   * ```ts
   * import { renderConsoleSummary } from "vael:metrics";
   *
   * console.log(renderConsoleSummary({ format: "ndjson" }));
   * ```
   */
  export function renderConsoleSummary(opts?: { format?: "pretty" | "json" | "ndjson" }): string;
}
