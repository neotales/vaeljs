/**
 * Opt-in native OTLP/HTTP exporter for logs, traces, and metrics.
 *
 * Available only in native `vjs` and `vjs-lite` binaries built with the opt-in
 * `vael-otel` Cargo feature. Importing this module or setting environment
 * variables never transmits anything; data moves only after `configureOtel` or
 * `createOtlpExporter` creates an exporter and telemetry is emitted or flushed.
 *
 * Endpoint prerequisite: an enabled exporter needs a trusted HTTPS endpoint.
 * Supply `endpoint` or `endpoints` in the options, or set
 * `OTEL_EXPORTER_OTLP_ENDPOINT` (base URL; `/v1/logs`, `/v1/traces`,
 * `/v1/metrics` are appended) or the per-signal
 * `OTEL_EXPORTER_OTLP_LOGS_ENDPOINT` / `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` /
 * `OTEL_EXPORTER_OTLP_METRICS_ENDPOINT` variables before creation. There is no
 * implicit `localhost` or external fallback; missing endpoints fail with
 * `VAEL_OTEL_CONFIG`. Non-loopback destinations must use HTTPS and resolve only
 * to public addresses. Loopback (`127.0.0.1`, `::1`, `localhost`) requires an
 * explicit port plus both `allowLoopback: true` and (for `http://`)
 * `allowInsecureLoopback: true`; loopback is denied by default.
 *
 * Lifecycle contract: `flush(timeoutMs)` waits for already accepted telemetry
 * within a default 5000 ms timeout; overlapping flush calls reject with
 * `VAEL_OTEL_BUSY`, and timeout/loss does not roll back records already
 * accepted. `shutdown(timeoutMs)` stops accepting new records, drains accepted
 * work within its timeout, and is idempotent (repeated calls return the same
 * promise). On an exporter handle, synchronous `[Symbol.dispose]()` aborts
 * immediately without draining: pending data is discarded, outstanding
 * lifecycle promises reject with `VAEL_OTEL_CLOSED`, and native cleanup
 * continues in the background. Prefer `await exporter.shutdown()` (or
 * `await exporter[Symbol.asyncDispose]()`) for a graceful drain.
 *
 * All OTLP providers (`OtlpLogProvider`, `OtlpTracerProvider`,
 * `OtlpMeterProvider`, and the composite providers installed by
 * `configureOtel`) share one whole exporter: calling `shutdown()` or `flush()`
 * through any of them addresses the shared exporter for all three signals, not
 * just that provider's signal. Only one owner should shut a shared exporter
 * down. Record hooks (`emit`, `onEnd`) are bounded, scrubbed to a detached
 * copy, and never throw into application code; dropped or malformed records
 * increment bounded counters in `stats()`.
 *
 * @example
 * ```ts
 * import { configureOtel } from "vael:otel";
 * import { createLogger } from "vael:log";
 *
 * // Configure an endpoint explicitly (or set OTEL_EXPORTER_OTLP_ENDPOINT
 * // to the trusted HTTPS base before starting).
 * const exporter = configureOtel({
 *   endpoint: "https://collector.example:4318",
 *   serviceName: "checkout",
 * });
 * try {
 *   createLogger({ name: "checkout" }).info("ready");
 *   await exporter.flush(5000);
 * } finally {
 *   await exporter.shutdown(5000);
 * }
 * ```
 *
 * @since 0.0.0-alpha.20
 */
declare module "vael:otel" {
  import type { LogProviderLike, LogRecord } from "vael:log";
  import type { TracerProviderLike, SpanRecord } from "vael:trace";
  import type { MeterProviderLike, MetricsSnapshot } from "vael:metrics";

  /** Exported signal name: `"logs"`, `"traces"`, or `"metrics"`. */
  export type OtelSignal = "logs" | "traces" | "metrics";

  /** Log severity threshold for the OTLP log provider. */
  export type OtelLevel = "trace" | "debug" | "info" | "warn" | "error" | "silent";

  /**
   * Trace sampler selection. Parent-based modes honor a valid parent's sampled
   * bit; root/no-parent spans use the selected policy. `traceidratio` and
   * `parentbased_traceidratio` use `samplerArg` (`0`..`1`, default `1`).
   */
  export type OtelSampler = "parentbased_always_on" | "parentbased_always_off"
    | "parentbased_traceidratio" | "always_on" | "always_off" | "traceidratio";

  /**
   * Stable OTLP error codes. `VAEL_OTEL_CONFIG` marks invalid options or
   * endpoint syntax, `VAEL_OTEL_POLICY` policy rejections (for example
   * loopback without opt-in), `VAEL_OTEL_UNAVAILABLE` missing host capability,
   * `VAEL_OTEL_ALREADY_CONFIGURED` duplicate configuration, `VAEL_OTEL_BUSY`
   * overlapping controls, `VAEL_OTEL_CLOSED` use after close, `VAEL_OTEL_OVERFLOW`
   * local capacity loss, `VAEL_OTEL_ENCODING` malformed records, `VAEL_OTEL_TIMEOUT`
   * expired budget, `VAEL_OTEL_NETWORK` DNS/connect/I/O failure, `VAEL_OTEL_TLS`
   * verification failure, `VAEL_OTEL_HTTP` terminal collector status,
   * `VAEL_OTEL_RESPONSE` invalid acknowledgement, `VAEL_OTEL_PARTIAL` partial
   * rejection, and `VAEL_OTEL_INTERNAL` invariant failure.
   */
  export type OtelErrorCode =
    | "VAEL_OTEL_CONFIG" | "VAEL_OTEL_POLICY" | "VAEL_OTEL_UNAVAILABLE"
    | "VAEL_OTEL_ALREADY_CONFIGURED" | "VAEL_OTEL_BUSY" | "VAEL_OTEL_CLOSED"
    | "VAEL_OTEL_OVERFLOW" | "VAEL_OTEL_ENCODING" | "VAEL_OTEL_TIMEOUT"
    | "VAEL_OTEL_NETWORK" | "VAEL_OTEL_TLS" | "VAEL_OTEL_HTTP"
    | "VAEL_OTEL_RESPONSE" | "VAEL_OTEL_PARTIAL" | "VAEL_OTEL_INTERNAL";

  /**
   * Programmatic OTLP options. Omitted values inherit from allowlisted
   * `OTEL_EXPORTER_OTLP_*` environment variables; programmatic values take
   * precedence. Options are copied on creation: proxies, inherited values,
   * getters/accessors, symbols, `null` values, unknown keys, and invalid
   * scalar types or ranges fail synchronously with `VAEL_OTEL_CONFIG`.
   */
  export interface OtelOptions {
    /**
     * When `true`, skip endpoint validation, environment reads, worker
     * creation, and all transmission; the returned handle has
     * `enabled === false`, `stats().state === "disabled"`, and no-op lifecycle
     * methods. Default `false`; inherits `OTEL_SDK_DISABLED` when omitted.
     */
    disabled?: boolean;
    /**
     * Base endpoint URL for all signals. Retains its path prefix (trailing `/`
     * trimmed) and appends exactly `/v1/traces`, `/v1/logs`, and `/v1/metrics`.
     * Must be absolute HTTPS unless it is canonical loopback with explicit port
     * and both loopback opt-ins. Mutually overridden by `endpoints` per signal;
     * when omitted, per-signal and base `OTEL_EXPORTER_OTLP_*_ENDPOINT`
     * variables are consulted. Missing endpoints fail `VAEL_OTEL_CONFIG`.
     */
    endpoint?: string;
    /**
     * Exact per-signal endpoint URLs (any omitted signal falls back to
     * `endpoint` or the matching environment variable). Exact URLs are used
     * as-is without appending a path. Subject to the same HTTPS/loopback and
     * public-address policy as `endpoint`.
     */
    endpoints?: Readonly<Partial<Record<OtelSignal, string>>>;
    /**
     * OTLP HTTP encoding: `"http/protobuf"` (default) or `"http/json"`.
     * Inherits `OTEL_EXPORTER_OTLP_PROTOCOL`; unsupported values such as
     * `"grpc"` fail `VAEL_OTEL_CONFIG`.
     */
    protocol?: "http/protobuf" | "http/json";
    /**
     * Request encoding: `"gzip"` (default, `Content-Encoding: gzip`) or
     * `"none"` (uncompressed, no `Content-Encoding`). Inherits
     * `OTEL_EXPORTER_OTLP_COMPRESSION`.
     */
    compression?: "gzip" | "none";
    /**
     * Custom request headers as a whole-map replacement (`{}` clears any
     * environment headers). When any effective endpoint is programmatic,
     * `OTEL_EXPORTER_OTLP_HEADERS` is ignored unless `headers` is supplied.
     * A non-empty map must target exactly one normalized origin, is rejected on
     * cleartext endpoints, reserves framing/routing headers, and its values are
     * scrubbed from exported records and never returned by diagnostics.
     */
    headers?: Readonly<Record<string, string>>;
    /**
     * Hard per-request budget in whole milliseconds, `1`..`600000` (default
     * `10000`), covering DNS, connect, TLS, writes, response reads, and retry
     * waits. Inherits `OTEL_EXPORTER_OTLP_TIMEOUT`.
     */
    timeoutMs?: number;
    /**
     * Permit canonical loopback destinations (`127.0.0.1`, `::1`,
     * `localhost`, requiring an explicit port). Default `false`; programmatic
     * only (no environment escape hatch). Loopback also requires HTTPS or
     * `allowInsecureLoopback`.
     */
    allowLoopback?: boolean;
    /**
     * Permit cleartext `http://` only on an opted-in loopback endpoint.
     * Default `false`; requires `allowLoopback: true`; programmatic only.
     * Applicable only when `allowLoopback` is also set.
     */
    allowInsecureLoopback?: boolean;
    /**
     * Value for the `service.name` resource attribute. Must be nonblank and at
     * most 256 bytes. When omitted, `OTEL_SERVICE_NAME`, then
     * `resourceAttributes["service.name"]`, then the default
     * `"unknown_service:vaeljs"` apply.
     */
    serviceName?: string;
    /**
     * Additional resource attributes (`string`, finite `number`, or `boolean`
     * values; max 64 keys, 256-byte keys, 4096-byte string values, 16 KiB
     * total). Overlaid over `OTEL_RESOURCE_ATTRIBUTES`; sensitive keys and URLs
     * are scrubbed. `serviceName` wins for `service.name`.
     */
    resourceAttributes?: Readonly<Record<string, string | number | boolean>>;
    /**
     * Trace sampling policy. Default `"parentbased_always_on"`; inherits
     * `OTEL_TRACES_SAMPLER`. Parent-based modes inherit a valid parent's
     * sampled bit; root spans use the selected root policy.
     */
    sampler?: OtelSampler;
    /**
     * Ratio sampler argument in `[0, 1]` for ratio samplers, default `1`.
     * Only valid when `sampler`/`OTEL_TRACES_SAMPLER` selects
     * `traceidratio` or `parentbased_traceidratio`; rejects with
     * `VAEL_OTEL_CONFIG` for non-ratio samplers or out-of-range values.
     */
    samplerArg?: number;
    /**
     * Minimum log severity forwarded by the OTLP log provider. Default
     * `"info"`; `"silent"` drops all records. Inherits `VAEL_OTEL_LOG_LEVEL`
     * (case-insensitive); independent of `VAEL_LOG` and `RUST_LOG`.
     */
    logLevel?: OtelLevel;
    /**
     * Combined queued item limit for logs, traces, and metric points:
     * `1`..`8192`, default `2048`. Inherits `OTEL_BSP_MAX_QUEUE_SIZE`.
     * Queue pressure drops newest records and increments `dropped`.
     */
    maxQueueSize?: number;
    /**
     * Maximum records per HTTP POST: `1`..`min(1024, maxQueueSize)`, default
     * `min(512, maxQueueSize)`. Inherits `OTEL_BSP_MAX_EXPORT_BATCH_SIZE`.
     */
    maxBatchSize?: number;
    /**
     * Batch scheduling delay in whole milliseconds: `1`..`600000`, default
     * `5000`. Inherits `OTEL_BSP_SCHEDULE_DELAY`. Explicit `flush` and
     * `shutdown` cut earlier.
     */
    scheduleDelayMs?: number;
    /**
     * Periodic metric collection interval in milliseconds:
     * `100`..`3600000`, default `60000`. Inherits
     * `OTEL_METRIC_EXPORT_INTERVAL`. The timer is unrefed so it does not keep
     * the host runtime alive on its own.
     */
    metricIntervalMs?: number;
    /**
     * Metric collection budget in milliseconds: `1`..`600000`, default
     * `30000`. Inherits `OTEL_METRIC_EXPORT_TIMEOUT`. Collection windows are
     * paged (at most 512 points per pass) and mark `overflow` when more remain.
     */
    metricTimeoutMs?: number;
  }

  /** Detached saturated counters for one signal. */
  export interface OtelSignalStats {
    /** Items waiting in the local queue on the owner thread's view. */
    readonly queued: number;
    /** Items currently being encoded or sent. */
    readonly inFlight: number;
    /** Items admitted after validation. */
    readonly accepted: number;
    /** Items acknowledged by the collector. */
    readonly sent: number;
    /** Local admission/abort losses (queue overflow, encoding loss, disposal). */
    readonly dropped: number;
    /** Terminal transport or encoding failures. */
    readonly failed: number;
    /** Items explicitly rejected by a partial collector response. */
    readonly rejected: number;
    /** Extra POST attempts across retries (not item count). */
    readonly retries: number;
    /** Zero-count partial warnings or observable collection warnings. */
    readonly warnings: number;
    /** Ended spans skipped by sampling (not log-level filtering). */
    readonly sampledOut: number;
    /** Last safe `VAEL_OTEL_*` error code observed for this signal, if any. */
    readonly lastErrorCode?: OtelErrorCode;
  }

  /** Detached frozen exporter statistics snapshot. */
  export interface OtelStats {
    /**
     * Exporter lifecycle state: `"disabled"` for an inert handle, `"running"`
     * while accepting, `"closing"` during abortive teardown, or `"closed"`
     * after the worker stops. The final snapshot is retained after closing.
     */
    readonly state: "disabled" | "running" | "closing" | "closed";
    /** Log signal counters. */
    readonly logs: OtelSignalStats;
    /** Trace signal counters. */
    readonly traces: OtelSignalStats;
    /** Metric signal counters. */
    readonly metrics: OtelSignalStats;
  }

  /** Error type carrying a stable `VAEL_OTEL_*` code and safe metadata. */
  export class OtelError extends Error {
    /**
     * Constructs an OTLP error with a known `VAEL_OTEL_*` code and an optional
     * safe human-readable message. Unknown codes throw `TypeError`; callers
     * must not place credentials or raw endpoints in `message`.
     *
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
    /** Non-writable stable error code. */
    readonly code: OtelErrorCode;
    /** Signal associated with the failure, when applicable. */
    readonly signal?: OtelSignal;
    /** Collector HTTP status for `VAEL_OTEL_HTTP`, when available. */
    readonly status?: number;
    /** Collector-reported rejected item count for partial responses. */
    readonly rejected?: number;
  }

  /**
   * Owner of one native OTLP/HTTP exporter worker. Detached construction does
   * not inspect or mutate application providers. Calling `shutdown` or
   * `flush` addresses the entire exporter (all three signals), not one signal.
   */
  export class OtlpExporter {
    /**
     * Creates a detached exporter from options. Throws synchronously with
     * `VAEL_OTEL_CONFIG` for invalid options, `VAEL_OTEL_POLICY` for endpoint
     * policy rejection, `VAEL_TELEMETRY_PROVIDER_LOCKED` when the host locked
     * telemetry providers, and `VAEL_OTEL_UNAVAILABLE` for slot/worker limits.
     * The endpoint prerequisite described in the module documentation applies.
     *
     * @example
     * ```ts
     * import { OtlpExporter } from "vael:otel";
     *
     * const exporter = new OtlpExporter({ disabled: true });
     * exporter[Symbol.dispose]();
     * ```
     * @since 0.0.0-alpha.20
     */
    constructor(options?: OtelOptions);
    /** `true` only while the exporter is enabled and accepting records. */
    readonly enabled: boolean;
    /**
     * Returns a detached deeply frozen statistics snapshot. Counters saturate
     * at `Number.MAX_SAFE_INTEGER` and never wrap; the final snapshot remains
     * available after the exporter closes. Does not transmit telemetry.
     *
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
     * Seals the current accepted prefix, collects current metrics once
     * immediately, and waits for that prefix to be sent within `timeoutMs`
     * (default `5000`, `1`..`600000`). Rejects with `VAEL_OTEL_BUSY` for an
     * overlapping flush, `VAEL_OTEL_CONFIG` for an invalid timeout,
     * `VAEL_OTEL_CLOSED` when closing/closed or disposed, and `VAEL_OTEL_TIMEOUT`
     * when the budget expires. Timeout or collector failure rejects but does
     * not undo accepted queue entries; records enqueued after the call are not
     * part of its cut. A disabled exporter resolves immediately.
     *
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
     * Stops accepting records, detaches this exporter's provider branch,
     * collects metrics once immediately, and drains already accepted telemetry
     * within `timeoutMs` (default `5000`, `1`..`600000`). Provider
     * `shutdown()` calls address the whole shared exporter for all signals.
     * Idempotent: repeated calls while closing/closed return the same promise.
     * Rejects with `VAEL_OTEL_TIMEOUT` if the drain budget expires (native
     * teardown continues in the background) or an earlier terminal lifecycle
     * error. Use `[Symbol.dispose]()` only when aborting without a drain is
     * intended.
     *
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
     * Async-disposal alias for `shutdown()` with the default 5000 ms drain
     * timeout. Prefer this (or an explicit `await shutdown`) for graceful exit.
     *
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
     * Synchronously aborts the exporter without draining or waiting: stops
     * the metric timer and scheduled work, cancels the native worker, discards
     * queued unacknowledged telemetry, detaches configured providers, and
     * rejects outstanding `flush`/`shutdown` promises with `VAEL_OTEL_CLOSED`.
     * Native cleanup completes in the background reaper. Idempotent and never
     * throws; prefer `await shutdown()` when pending data must be delivered.
     *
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

  /**
   * Log provider that forwards scrubbed records to one exporter. Its
   * `flush`/`shutdown` methods address the whole shared exporter for all
   * signals, not just logs.
   */
  export class OtlpLogProvider implements LogProviderLike {
    /**
     * Wraps an existing exporter; rejects non-`OtlpExporter` receivers with
     * `TypeError`. The provider does not own a separate exporter or timer.
     *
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
    /** Stable provider name. */
    readonly name: "otlp-log";
    /**
     * Configured log severity threshold (`logLevel`, default `"info"`).
     * Records below this threshold are not forwarded.
     */
    readonly level: OtelLevel;
    /**
     * Forwards one log record if its level meets `level`. The record is copied
     * with own-data reads only, scrubbed for sensitive keys/URLs/secrets, and
     * bounded before encoding. Never throws; malformed or oversized records
     * increment `dropped`. Requires an active shared exporter.
     *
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
     * Flushes the shared exporter for all signals within `timeoutMs` (default
     * `5000`). Same busy/closed/timeout semantics as `OtlpExporter.flush`.
     *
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
     * Shuts down the shared exporter for all signals within `timeoutMs`
     * (default `5000`), draining accepted logs, traces, and metrics together.
     * Idempotent; other signal providers backed by the same exporter become
     * non-accepting as well.
     *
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

  /**
   * Tracer provider that exports ended sampled spans to one exporter. Its
   * `flush`/`shutdown` methods address the whole shared exporter for all
   * signals, not just traces.
   */
  export class OtlpTracerProvider implements TracerProviderLike {
    /**
     * Wraps an existing exporter and registers its private sampler binding
     * when enabled; rejects non-`OtlpExporter` receivers with `TypeError`.
     *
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
    /** Stable provider name. */
    readonly name: "otlp-trace";
    /**
     * No-op start hook satisfying the tracer provider contract. Sampling is
     * consulted through the provider's private sampler binding when spans
     * start, not by exporting in `onStart`.
     *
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
     * Validates and forwards one ended span. Spans without the sampled low bit
     * increment `sampledOut` and are not sent; malformed records increment
     * `dropped`. The copied record is scrubbed and bounded; never throws.
     *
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
     * Flushes the shared exporter for all signals within `timeoutMs` (default
     * `5000`). Same busy/closed/timeout semantics as `OtlpExporter.flush`.
     *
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
     * Shuts down the shared exporter for all signals within `timeoutMs`
     * (default `5000`), draining accepted logs, traces, and metrics together.
     * Idempotent; other signal providers backed by the same exporter become
     * non-accepting as well.
     *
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

  /**
   * Meter provider that exposes snapshots and attaches the bounded rotating
   * metric reader to one exporter. Its `flush`/`shutdown` methods address the
   * whole shared exporter for all signals, not just metrics.
   */
  export class OtlpMeterProvider implements MeterProviderLike {
    /**
     * Wraps an existing exporter and attaches its periodic metric reader when
     * enabled; rejects non-`OtlpExporter` receivers with `TypeError`.
     *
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
    /** Stable provider name. */
    readonly name: "otlp-metrics";
    /**
     * Returns a detached frozen `snapshotMetrics()` introspection value for
     * the shared metrics registry. Taking a snapshot does not transmit or
     * reset series. Export collection is bounded to 512 points per pass and
     * resumes on the next tick.
     *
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
     * Collects current metric points once and flushes the shared exporter for
     * all signals within `timeoutMs` (default `5000`). Same busy/closed/timeout
     * semantics as `OtlpExporter.flush`.
     *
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
     * Stops the periodic metric reader and shuts down the shared exporter for
     * all signals within `timeoutMs` (default `5000`), draining accepted logs,
     * traces, and metrics together. Idempotent; other signal providers backed
     * by the same exporter become non-accepting as well.
     *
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
   * Configures one exporter for all three signals and installs composite log,
   * trace, and metric providers that retain the prior providers and fan out to
   * both. Requires an endpoint from options or the `OTEL_EXPORTER_OTLP_*`
   * environment variables unless `disabled: true`. Rejects atomically with
   * `VAEL_TELEMETRY_PROVIDER_LOCKED` or `VAEL_TELEMETRY_PROVIDER_VETOED` before
   * starting the worker or changing providers, and throws
   * `VAEL_OTEL_ALREADY_CONFIGURED` while an enabled/configured exporter is
   * active. A disabled call does not occupy the singleton slot. The composite
   * providers share one whole exporter: flushing through any provider or
   * through module `flush()` drains all three signals without closing the
   * exporter; shutting down through any provider or through module
   * `shutdown()` closes the shared exporter for all three signals. Closing
   * restores the prior providers when policy allows. Only one owner should
   * close it.
   *
   * @example
   * ```ts
   * import { configureOtel } from "vael:otel";
   * import { createLogger } from "vael:log";
   *
   * // Explicit endpoint; in a clean environment this is required (or set
   * // OTEL_EXPORTER_OTLP_ENDPOINT before creation).
   * const exporter = configureOtel({
   *   endpoint: "https://collector.example:4318",
   *   serviceName: "checkout",
   * });
   * try {
   *   createLogger({ name: "checkout" }).info("ready");
   *   await exporter.flush(5000);
   * } finally {
   *   await exporter.shutdown(5000);
   * }
   * ```
   * @since 0.0.0-alpha.20
   */
  export function configureOtel(options?: OtelOptions): OtlpExporter;
  /**
   * Creates a detached exporter without mutating any installed provider.
   * Requires an endpoint from options or environment unless `disabled: true`;
   * throws the same synchronous configuration/policy/availability errors as
   * `OtlpExporter`. Lifecycle calls on the returned handle address only this
   * exporter; no module-level singleton is installed.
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
   * Flushes only the exporter currently installed by `configureOtel`, if one
   * exists. Detached exporters and unrelated providers are untouched. Resolves
   * immediately when there is no configured handle; rejects with an invalid
   * timeout (`VAEL_OTEL_CONFIG`) or the configured exporter's lifecycle error
   * (`VAEL_OTEL_BUSY`, `VAEL_OTEL_CLOSED`, `VAEL_OTEL_TIMEOUT`).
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
   * Shuts down only the exporter currently installed by `configureOtel`, if
   * one exists, draining all three signals within the default 5000 ms timeout.
   * Resolves immediately when there is no configured handle. Once settlement
   * completes the configured slot is cleared so a new configuration can be
   * installed; detached exporters are untouched.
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
