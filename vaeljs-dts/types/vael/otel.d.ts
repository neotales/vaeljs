/**
 * Opt-in native OTLP/HTTP exporter for logs, traces and metrics.
 *
 * Available only in native `vjs` and `vjs-lite` binaries built with the opt-in
 * `vael-otel` Cargo feature. Merely importing this module or setting
 * environment variables never transmits anything; explicit configuration or
 * exporter creation is required. Endpoints are resolved once per exporter,
 * loopback destinations are denied unless explicitly opted in, and shutdown is
 * explicit. The exporter never installs a global provider by itself.
 *
 * @example
 * ```ts
 * import { configureOtel } from "vael:otel";
 * import { createLogger } from "vael:log";
 *
 * const exporter = configureOtel({ serviceName: "checkout" });
 * try {
 *   createLogger({ name: "checkout" }).info("ready");
 *   await exporter.flush();
 * } finally {
 *   await exporter.shutdown();
 * }
 * ```
 *
 * @since 0.0.0-alpha.20
 */
declare module "vael:otel" {
  import type { LogProviderLike, LogRecord } from "vael:log";
  import type { TracerProviderLike, SpanRecord } from "vael:trace";
  import type { MeterProviderLike, MetricsSnapshot } from "vael:metrics";

  /** Exported signal name.  * @since 0.0.0-alpha.20
/** Exported signal name. */
  export type OtelSignal = "logs" | "traces" | "metrics";
  /** Log severity threshold for the OTLP log provider.  * @since 0.0.0-alpha.20
/** Log severity threshold for the OTLP log provider. */
  export type OtelLevel = "trace" | "debug" | "info" | "warn" | "error" | "silent";
  /** Trace sampler selection.  * @since 0.0.0-alpha.20
/** Trace sampler selection. */
  export type OtelSampler = "parentbased_always_on" | "parentbased_always_off"
    | "parentbased_traceidratio" | "always_on" | "always_off" | "traceidratio";
  /** Stable OTLP error codes.  * @since 0.0.0-alpha.20
/** Stable OTLP error codes. */
  export type OtelErrorCode =
    | "VAEL_OTEL_CONFIG" | "VAEL_OTEL_POLICY" | "VAEL_OTEL_UNAVAILABLE"
    | "VAEL_OTEL_ALREADY_CONFIGURED" | "VAEL_OTEL_BUSY" | "VAEL_OTEL_CLOSED"
    | "VAEL_OTEL_OVERFLOW" | "VAEL_OTEL_ENCODING" | "VAEL_OTEL_TIMEOUT"
    | "VAEL_OTEL_NETWORK" | "VAEL_OTEL_TLS" | "VAEL_OTEL_HTTP"
    | "VAEL_OTEL_RESPONSE" | "VAEL_OTEL_PARTIAL" | "VAEL_OTEL_INTERNAL";

  /** Programmatic OTLP options; omitted values inherit from the environment.  * @since 0.0.0-alpha.20
/** Programmatic OTLP options; omitted values inherit from the environment. */
  export interface OtelOptions {
    disabled?: boolean;
    endpoint?: string;
    endpoints?: Readonly<Partial<Record<OtelSignal, string>>>;
    protocol?: "http/protobuf" | "http/json";
    compression?: "gzip" | "none";
    headers?: Readonly<Record<string, string>>;
    timeoutMs?: number;
    allowLoopback?: boolean;
    allowInsecureLoopback?: boolean;
    serviceName?: string;
    resourceAttributes?: Readonly<Record<string, string | number | boolean>>;
    sampler?: OtelSampler;
    samplerArg?: number;
    logLevel?: OtelLevel;
    maxQueueSize?: number;
    maxBatchSize?: number;
    scheduleDelayMs?: number;
    metricIntervalMs?: number;
    metricTimeoutMs?: number;
  }

  /** Detached saturated counters for one signal.  * @since 0.0.0-alpha.20
/** Detached saturated counters for one signal. */
  export interface OtelSignalStats {
    readonly queued: number;
    readonly inFlight: number;
    readonly accepted: number;
    readonly sent: number;
    readonly dropped: number;
    readonly failed: number;
    readonly rejected: number;
    readonly retries: number;
    readonly warnings: number;
    readonly sampledOut: number;
    readonly lastErrorCode?: OtelErrorCode;
  }

  /** Detached frozen exporter statistics snapshot.  * @since 0.0.0-alpha.20
/** Detached frozen exporter statistics snapshot. */
  export interface OtelStats {
    readonly state: "disabled" | "running" | "closing" | "closed";
    readonly logs: OtelSignalStats;
    readonly traces: OtelSignalStats;
    readonly metrics: OtelSignalStats;
  }

  /** Error type carrying a stable `VAEL_OTEL_*` code and safe metadata.  * @since 0.0.0-alpha.20
/** Error type carrying a stable `VAEL_OTEL_*` code and safe metadata. */
  export class OtelError extends Error {
    /**
     * @example
     * ```ts
     * import { OtelError } from "vael:otel";
     *
     * const err = new OtelError("VAEL_OTEL_CONFIG", "invalid OTLP configuration");
     * console.log(err.code);
     * ```
      * @since 0.0.0-alpha.20
     */
    constructor(code: OtelErrorCode, message?: string);
    readonly code: OtelErrorCode;
    readonly signal?: OtelSignal;
    readonly status?: number;
    readonly rejected?: number;
  }

  /** Owner of one native OTLP/HTTP exporter worker.  * @since 0.0.0-alpha.20
/** Owner of one native OTLP/HTTP exporter worker. */
  export class OtlpExporter {
    /**
     * @example
     * ```ts
     * import { OtlpExporter } from "vael:otel";
     *
     * const exporter = new OtlpExporter({ endpoint: "https://collector.example" });
     * await exporter.shutdown();
     * ```
      * @since 0.0.0-alpha.20
     */
    constructor(options?: OtelOptions);
    readonly enabled: boolean;
    /**
     * @example
     * ```ts
     * import { createOtlpExporter } from "vael:otel";
     *
     * const exporter = createOtlpExporter({ disabled: true });
     * console.log(exporter.stats().state);
     * ```
      * @since 0.0.0-alpha.20
     */
    stats(): OtelStats;
    /**
     * @example
     * ```ts
     * import { createOtlpExporter } from "vael:otel";
     *
     * const exporter = createOtlpExporter({ disabled: true });
     * await exporter.flush(1000);
     * ```
      * @since 0.0.0-alpha.20
     */
    flush(timeoutMs?: number): Promise<void>;
    /**
     * @example
     * ```ts
     * import { createOtlpExporter } from "vael:otel";
     *
     * const exporter = createOtlpExporter({ disabled: true });
     * await exporter.shutdown(1000);
     * ```
      * @since 0.0.0-alpha.20
     */
    shutdown(timeoutMs?: number): Promise<void>;
    /**
     * @example
     * ```ts
     * import { createOtlpExporter } from "vael:otel";
     *
     * const exporter = createOtlpExporter({ disabled: true });
     * await exporter[Symbol.asyncDispose]();
     * ```
      * @since 0.0.0-alpha.20
     */
    [Symbol.asyncDispose](): Promise<void>;
    /**
     * @example
     * ```ts
     * import { createOtlpExporter } from "vael:otel";
     *
     * const exporter = createOtlpExporter({ disabled: true });
     * exporter[Symbol.dispose]();
     * ```
      * @since 0.0.0-alpha.20
     */
    [Symbol.dispose](): void;
  }

  /** Log provider that forwards scrubbed records to one exporter.  * @since 0.0.0-alpha.20
/** Log provider that forwards scrubbed records to one exporter. */
  export class OtlpLogProvider implements LogProviderLike {
    /**
     * @example
     * ```ts
     * import { OtlpLogProvider, createOtlpExporter } from "vael:otel";
     * import { createLogger } from "vael:log";
     *
     * const exporter = createOtlpExporter({ disabled: true });
     * const log = createLogger({ name: "app", provider: new OtlpLogProvider(exporter) });
     * log.info("ready");
     * ```
      * @since 0.0.0-alpha.20
     */
    constructor(exporter: OtlpExporter);
    readonly name: "otlp-log";
    readonly level: OtelLevel;
    /**
     * @example
     * ```ts
     * import { OtlpLogProvider, createOtlpExporter } from "vael:otel";
     *
     * const exporter = createOtlpExporter({ disabled: true });
     * const provider = new OtlpLogProvider(exporter);
     * provider.emit({
     *   timestamp: new Date().toISOString(),
     *   level: "info",
     *   target: "app",
     *   logger: "app",
     *   message: "ready",
     *   fields: {},
     * });
     * ```
      * @since 0.0.0-alpha.20
     */
    emit(record: LogRecord): void;
    /**
     * @example
     * ```ts
     * import { OtlpLogProvider, createOtlpExporter } from "vael:otel";
     *
     * const provider = new OtlpLogProvider(createOtlpExporter({ disabled: true }));
     * await provider.flush(1000);
     * ```
      * @since 0.0.0-alpha.20
     */
    flush(timeoutMs?: number): Promise<void>;
    /**
     * @example
     * ```ts
     * import { OtlpLogProvider, createOtlpExporter } from "vael:otel";
     *
     * const provider = new OtlpLogProvider(createOtlpExporter({ disabled: true }));
     * await provider.shutdown(1000);
     * ```
      * @since 0.0.0-alpha.20
     */
    shutdown(timeoutMs?: number): Promise<void>;
  }

  /** Tracer provider that exports ended sampled spans to one exporter.  * @since 0.0.0-alpha.20
/** Tracer provider that exports ended sampled spans to one exporter. */
  export class OtlpTracerProvider implements TracerProviderLike {
    /**
     * @example
     * ```ts
     * import { OtlpTracerProvider, createOtlpExporter } from "vael:otel";
     * import { setTracerProvider } from "vael:trace";
     *
     * const exporter = createOtlpExporter({ disabled: true });
     * setTracerProvider(new OtlpTracerProvider(exporter));
     * ```
      * @since 0.0.0-alpha.20
     */
    constructor(exporter: OtlpExporter);
    readonly name: "otlp-trace";
    /**
     * @example
     * ```ts
     * import { OtlpTracerProvider, createOtlpExporter } from "vael:otel";
     *
     * const provider = new OtlpTracerProvider(createOtlpExporter({ disabled: true }));
     * provider.onStart({
     *   name: "work",
     *   kind: "internal",
     *   traceId: "0102030405060708090a0b0c0d0e0f10",
     *   spanId: "1112131415161718",
     *   traceFlags: 1,
     *   attributes: {},
     *   startTime: new Date().toISOString(),
     * });
     * ```
      * @since 0.0.0-alpha.20
     */
    onStart(record: SpanRecord): void;
    /**
     * @example
     * ```ts
     * import { OtlpTracerProvider, createOtlpExporter } from "vael:otel";
     *
     * const provider = new OtlpTracerProvider(createOtlpExporter({ disabled: true }));
     * const now = new Date().toISOString();
     * provider.onEnd({
     *   name: "work",
     *   kind: "internal",
     *   traceId: "0102030405060708090a0b0c0d0e0f10",
     *   spanId: "1112131415161718",
     *   traceFlags: 1,
     *   attributes: {},
     *   events: [],
     *   status: { code: "unset" },
     *   startTime: now,
     *   endTime: now,
     *   durationMs: 0,
     * });
     * ```
      * @since 0.0.0-alpha.20
     */
    onEnd(record: SpanRecord): void;
    /**
     * @example
     * ```ts
     * import { OtlpTracerProvider, createOtlpExporter } from "vael:otel";
     *
     * const provider = new OtlpTracerProvider(createOtlpExporter({ disabled: true }));
     * await provider.flush(1000);
     * ```
      * @since 0.0.0-alpha.20
     */
    flush(timeoutMs?: number): Promise<void>;
    /**
     * @example
     * ```ts
     * import { OtlpTracerProvider, createOtlpExporter } from "vael:otel";
     *
     * const provider = new OtlpTracerProvider(createOtlpExporter({ disabled: true }));
     * await provider.shutdown(1000);
     * ```
      * @since 0.0.0-alpha.20
     */
    shutdown(timeoutMs?: number): Promise<void>;
  }

  /** Meter provider that exposes snapshots and attaches a bounded reader.  * @since 0.0.0-alpha.20
/** Meter provider that exposes snapshots and attaches a bounded reader. */
  export class OtlpMeterProvider implements MeterProviderLike {
    /**
     * @example
     * ```ts
     * import { OtlpMeterProvider, createOtlpExporter } from "vael:otel";
     * import { setMeterProvider } from "vael:metrics";
     *
     * const exporter = createOtlpExporter({ disabled: true });
     * setMeterProvider(new OtlpMeterProvider(exporter));
     * ```
      * @since 0.0.0-alpha.20
     */
    constructor(exporter: OtlpExporter);
    readonly name: "otlp-metrics";
    /**
     * @example
     * ```ts
     * import { OtlpMeterProvider, createOtlpExporter } from "vael:otel";
     *
     * const provider = new OtlpMeterProvider(createOtlpExporter({ disabled: true }));
     * console.log(provider.snapshot().instruments.length);
     * ```
      * @since 0.0.0-alpha.20
     */
    snapshot(): MetricsSnapshot;
    /**
     * @example
     * ```ts
     * import { OtlpMeterProvider, createOtlpExporter } from "vael:otel";
     *
     * const provider = new OtlpMeterProvider(createOtlpExporter({ disabled: true }));
     * await provider.flush(1000);
     * ```
      * @since 0.0.0-alpha.20
     */
    flush(timeoutMs?: number): Promise<void>;
    /**
     * @example
     * ```ts
     * import { OtlpMeterProvider, createOtlpExporter } from "vael:otel";
     *
     * const provider = new OtlpMeterProvider(createOtlpExporter({ disabled: true }));
     * await provider.shutdown(1000);
     * ```
      * @since 0.0.0-alpha.20
     */
    shutdown(timeoutMs?: number): Promise<void>;
  }

  /**
   * Configure one exporter for all three signals and install composite
   * providers that retain the current providers.
   *
   * @example
   * ```ts
   * import { configureOtel } from "vael:otel";
   *
   * const exporter = configureOtel({ disabled: true });
   * console.log(exporter.enabled);
   * ```
    * @since 0.0.0-alpha.20
   */
  export function configureOtel(options?: OtelOptions): OtlpExporter;
  /**
   * Create a detached exporter without mutating any installed provider.
   *
   * @example
   * ```ts
   * import { createOtlpExporter } from "vael:otel";
   *
   * const exporter = createOtlpExporter({ disabled: true });
   * console.log(exporter.enabled);
   * ```
    * @since 0.0.0-alpha.20
   */
  export function createOtlpExporter(options?: OtelOptions): OtlpExporter;
  /**
   * Flush only the currently configured exporter, if one exists.
   *
   * @example
   * ```ts
   * import { flush } from "vael:otel";
   *
   * await flush(1000);
   * ```
    * @since 0.0.0-alpha.20
   */
  export function flush(timeoutMs?: number): Promise<void>;
  /**
   * Shut down only the currently configured exporter, if one exists.
   *
   * @example
   * ```ts
   * import { shutdown } from "vael:otel";
   *
   * await shutdown(1000);
   * ```
    * @since 0.0.0-alpha.20
   */
  export function shutdown(timeoutMs?: number): Promise<void>;
}
