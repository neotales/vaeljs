/**
 * Spans and W3C trace-context propagation over an intrinsic async-context
 * carrier that works identically on V8, QuickJS/Lite, `--no-node-compat`,
 * and `wasm32`. Includes strict `traceparent`/`tracestate` parsing,
 * `Symbol.dispose` span lifecycle, custom JS tracer providers, and
 * `node:diagnostics_channel` TracingChannel auto-instrumentation.
 *
 * @example
 * ```ts
 * import { withSpan, injectTraceHeaders, startSpan } from "vael:trace";
 *
 * await withSpan("http.downstream", { kind: "client" }, async (span) => {
 *   const headers = injectTraceHeaders({});
 *   span.setAttribute("http.host", "api.example");
 * });
 * {
 *   using span = startSpan("parse.manifest");
 * }
 * ```
 *
 * @since 0.0.0-alpha.19
 */
declare module "vael:trace" {
  /** W3C trace context (`traceparent` fields). */
  export interface TraceContext {
    traceId: string;
    spanId: string;
    traceFlags: number;
    sampled?: boolean;
    version?: string;
    tracestate?: string | Record<string, string>;
    parentSpanId?: string;
  }

  export type SpanStatusCode = "unset" | "ok" | "error";
  export interface SpanStatus {
    code: SpanStatusCode;
    message?: string;
  }

  export interface SpanRecord {
    name: string;
    kind: string;
    traceId: string;
    spanId: string;
    parentSpanId?: string;
    traceFlags: number;
    tracestate?: string | Record<string, string>;
    status: SpanStatus;
    attributes: Record<string, unknown>;
    events: Array<{ name: string; timestamp: string; attributes: Record<string, unknown> }>;
    startTime: string;
    endTime?: string;
    durationMs?: number | null;
  }

  /** Community tracer provider contract: any such plain object composes. */
  export interface TracerProviderLike {
    name?: string;
    /**
     * @example
     * ```ts
     * import { defineTracerProvider, type SpanRecord } from "vael:trace";
     *
     * const provider = defineTracerProvider({
     *   onStart(record: SpanRecord) {
     *     console.log("start", record.name);
     *   },
     *   onEnd(record: SpanRecord) {
     *     console.log("end", record.name, record.durationMs);
     *   },
     * });
     * ```
     */
    onStart?(record: SpanRecord): void;
    /**
     * @example
     * ```ts
     * import { defineTracerProvider, type SpanRecord } from "vael:trace";
     *
     * const provider = defineTracerProvider({
     *   onEnd(record: SpanRecord) {
     *     console.log(record.traceId, record.name);
     *   },
     * });
     * ```
     */
    onEnd(record: SpanRecord): void;
    /**
     * @example
     * ```ts
     * import { getTracerProvider } from "vael:trace";
     *
     * await getTracerProvider().flush?.();
     * ```
     */
    flush?(): void | Promise<void>;
    /**
     * @example
     * ```ts
     * import { getTracerProvider } from "vael:trace";
     *
     * await getTracerProvider().shutdown?.();
     * ```
     */
    shutdown?(): void | Promise<void>;
  }

  export interface SpanOptions {
    kind?: string;
    attributes?: Record<string, unknown>;
    parent?: TraceContext | string;
    traceparent?: string;
    sampled?: boolean;
    tracestate?: string | Record<string, string>;
  }

  /**
   * A live span. `using span = startSpan(...)` ends it deterministically via
   * `Symbol.dispose`; use `withSpan` (or `span.run(fn)`) to propagate the
   * async context across `await` boundaries.
   */
  declare class Span {
    /**
     * @example
     * ```ts
     * import { startSpan } from "vael:trace";
     *
     * using span = startSpan("work");
     * const ctx = span.context();
     * console.log(ctx.traceId, ctx.spanId);
     * ```
     */
    context(): TraceContext;
    /**
     * @example
     * ```ts
     * import { startSpan } from "vael:trace";
     *
     * using span = startSpan("db.query");
     * span.setAttribute("db.system", "sqlite");
     * ```
     */
    setAttribute(key: string, value: unknown): this;
    /**
     * @example
     * ```ts
     * import { startSpan } from "vael:trace";
     *
     * using span = startSpan("http.request");
     * span.setAttributes({ "http.method": "GET", "http.status_code": 200 });
     * ```
     */
    setAttributes(attributes: Record<string, unknown>): this;
    /**
     * @example
     * ```ts
     * import { startSpan } from "vael:trace";
     *
     * using span = startSpan("job.run");
     * span.addEvent("checkpoint", { processed: 50 });
     * ```
     */
    addEvent(name: string, attributes?: Record<string, unknown>): this;
    /**
     * @example
     * ```ts
     * import { startSpan } from "vael:trace";
     *
     * using span = startSpan("validate");
     * span.setStatus({ code: "ok" });
     * ```
     */
    setStatus(status: SpanStatus | string): this;
    /**
     * @example
     * ```ts
     * import { startSpan } from "vael:trace";
     *
     * using span = startSpan("parse");
     * span.recordException(new Error("invalid syntax"));
     * ```
     */
    recordException(error: unknown): this;
    /**
     * @example
     * ```ts
     * import { startSpan, getActiveSpan } from "vael:trace";
     *
     * using span = startSpan("scoped");
     * span.run(() => {
     *   console.log(getActiveSpan()?.context().spanId);
     * });
     * ```
     */
    run<T>(fn: () => T): T;
    /**
     * @example
     * ```ts
     * import { startSpan } from "vael:trace";
     *
     * const span = startSpan("manual");
     * span.end();
     * ```
     */
    end(): void;
    /**
     * @example
     * ```ts
     * import { startSpan } from "vael:trace";
     *
     * {
     *   using span = startSpan("auto-ended");
     *   span.setAttribute("step", 1);
     * }
     * ```
     */
    [Symbol.dispose](): void;
  }

  export class ConsoleTracerProvider implements TracerProviderLike {
    /**
     * @example
     * ```ts
     * import { ConsoleTracerProvider, setTracerProvider } from "vael:trace";
     *
     * setTracerProvider(new ConsoleTracerProvider({ destination: "stderr" }));
     * ```
     */
    constructor(opts?: { destination?: "stderr" | "stdout" | ((line: string) => void) | { write(text: string): void } });
    readonly name: string;
    /**
     * @example
     * ```ts
     * import { ConsoleTracerProvider, startSpan } from "vael:trace";
     *
     * const provider = new ConsoleTracerProvider();
     * const span = startSpan("demo");
     * provider.onStart({
     *   name: "demo",
     *   kind: "internal",
     *   traceId: span.context().traceId,
     *   spanId: span.context().spanId,
     *   traceFlags: 1,
     *   status: { code: "unset" },
     *   attributes: {},
     *   events: [],
     *   startTime: new Date().toISOString(),
     * });
     * span.end();
     * ```
     */
    onStart(record: SpanRecord): void;
    /**
     * @example
     * ```ts
     * import { ConsoleTracerProvider, setTracerProvider, withSpan } from "vael:trace";
     *
     * const provider = new ConsoleTracerProvider();
     * setTracerProvider(provider);
     * withSpan("op", () => {});
     * ```
     */
    onEnd(record: SpanRecord): void;
    /**
     * @example
     * ```ts
     * import { ConsoleTracerProvider } from "vael:trace";
     *
     * new ConsoleTracerProvider().flush();
     * ```
     */
    flush(): void;
    /**
     * @example
     * ```ts
     * import { ConsoleTracerProvider } from "vael:trace";
     *
     * new ConsoleTracerProvider().shutdown();
     * ```
     */
    shutdown(): void;
  }

  export class MemoryTracerProvider implements TracerProviderLike {
    /**
     * @example
     * ```ts
     * import { MemoryTracerProvider, setTracerProvider, withSpan } from "vael:trace";
     *
     * const memory = new MemoryTracerProvider();
     * setTracerProvider(memory);
     * withSpan("unit.test", () => {});
     * console.log(memory.spans.length);
     * ```
     */
    constructor();
    readonly name: string;
    spans: SpanRecord[];
    /**
     * @example
     * ```ts
     * import { MemoryTracerProvider, setTracerProvider, startSpan } from "vael:trace";
     *
     * const memory = new MemoryTracerProvider();
     * setTracerProvider(memory);
     * using span = startSpan("started");
     * ```
     */
    onStart(record: SpanRecord): void;
    /**
     * @example
     * ```ts
     * import { MemoryTracerProvider, setTracerProvider, withSpan } from "vael:trace";
     *
     * const memory = new MemoryTracerProvider();
     * setTracerProvider(memory);
     * withSpan("recorded", () => {});
     * console.log(memory.spans[0]?.name);
     * ```
     */
    onEnd(record: SpanRecord): void;
    /**
     * @example
     * ```ts
     * import { MemoryTracerProvider } from "vael:trace";
     *
     * new MemoryTracerProvider().flush();
     * ```
     */
    flush(): void;
    /**
     * @example
     * ```ts
     * import { MemoryTracerProvider } from "vael:trace";
     *
     * new MemoryTracerProvider().shutdown();
     * ```
     */
    shutdown(): void;
  }

  export class NoopTracerProvider implements TracerProviderLike {
    /**
     * @example
     * ```ts
     * import { NoopTracerProvider, setTracerProvider } from "vael:trace";
     *
     * setTracerProvider(new NoopTracerProvider());
     * ```
     */
    constructor();
    readonly name: string;
    /**
     * @example
     * ```ts
     * import { NoopTracerProvider, setTracerProvider, startSpan } from "vael:trace";
     *
     * setTracerProvider(new NoopTracerProvider());
     * using span = startSpan("noop");
     * ```
     */
    onStart(record: SpanRecord): void;
    /**
     * @example
     * ```ts
     * import { NoopTracerProvider, setTracerProvider, withSpan } from "vael:trace";
     *
     * setTracerProvider(new NoopTracerProvider());
     * withSpan("noop", () => {});
     * ```
     */
    onEnd(record: SpanRecord): void;
    /**
     * @example
     * ```ts
     * import { NoopTracerProvider } from "vael:trace";
     *
     * new NoopTracerProvider().flush();
     * ```
     */
    flush(): void;
    /**
     * @example
     * ```ts
     * import { NoopTracerProvider } from "vael:trace";
     *
     * new NoopTracerProvider().shutdown();
     * ```
     */
    shutdown(): void;
  }

  export interface SetProviderOptions {
    /** Lock the tracer provider so subsequent `setTracerProvider` calls throw `TelemetryError` (`VAEL_TELEMETRY_PROVIDER_LOCKED`). */
    lock?: boolean;
    veto?: (next: TracerProviderLike, current: TracerProviderLike) => boolean;
  }

  /**
   * Run `fn` inside a child span's async context; errors land on the span.
   *
   * @example
   * ```ts
   * import { withSpan } from "vael:trace";
   *
   * const total = await withSpan("checkout", async (span) => {
   *   span.setAttribute("items", 2);
   *   return 42;
   * });
   * ```
   */
  export function withSpan<T>(name: string, fn: (span: Span) => T): T;
  /**
   * Run `fn` inside a child span's async context with explicit span options.
   *
   * @example
   * ```ts
   * import { withSpan } from "vael:trace";
   *
   * await withSpan("rpc.call", { kind: "client" }, async (span) => {
   *   span.setAttribute("rpc.method", "GetUser");
   * });
   * ```
   */
  export function withSpan<T>(name: string, opts: SpanOptions, fn: (span: Span) => T): T;

  /**
   * Start a span without running a callback; end it or use `using`.
   *
   * @example
   * ```ts
   * import { startSpan } from "vael:trace";
   *
   * using span = startSpan("config.load", { kind: "internal" });
   * span.setAttribute("source", "vael.jsonc");
   * ```
   */
  export function startSpan(name: string, opts?: SpanOptions): Span;

  /**
   * The active trace context, or `null` outside any span.
   *
   * @example
   * ```ts
   * import { withSpan, activeContext } from "vael:trace";
   *
   * withSpan("handler", () => {
   *   const ctx = activeContext();
   *   console.log(ctx?.traceId);
   * });
   * ```
   */
  export function activeContext(): TraceContext | null;

  /**
   * The active span, or `null` outside any span.
   *
   * @example
   * ```ts
   * import { withSpan, getActiveSpan } from "vael:trace";
   *
   * withSpan("handler", () => {
   *   getActiveSpan()?.addEvent("validated");
   * });
   * ```
   */
  export function getActiveSpan(): Span | null;

  /**
   * Strict W3C `traceparent` parser; `null` for any invalid header.
   *
   * @example
   * ```ts
   * import { parseTraceparent } from "vael:trace";
   *
   * const ctx = parseTraceparent("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01");
   * console.log(ctx?.traceId);
   * ```
   */
  export function parseTraceparent(header: string | null | undefined): TraceContext | null;

  /**
   * Format a validated context as `00-<traceId>-<spanId>-<flags>`.
   *
   * @example
   * ```ts
   * import { withSpan, activeContext, formatTraceparent } from "vael:trace";
   *
   * withSpan("outbound", () => {
   *   const ctx = activeContext();
   *   if (ctx) console.log(formatTraceparent(ctx));
   * });
   * ```
   */
  export function formatTraceparent(ctx: TraceContext): string;

  /**
   * Strict W3C `tracestate` parser; `null` when invalid or absent.
   *
   * @example
   * ```ts
   * import { parseTracestate } from "vael:trace";
   *
   * const state = parseTracestate("rojo=00f067aa0ba902b7,congo=t61rcWkgMzE");
   * console.log(state?.rojo);
   * ```
   */
  export function parseTracestate(header: string | null | undefined): Record<string, string> | null;

  /**
   * Extract a context from Headers-like, plain-object, Map, or pair-array headers.
   *
   * @example
   * ```ts
   * import { extractTraceContext } from "vael:trace";
   *
   * const ctx = extractTraceContext({
   *   traceparent: "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
   * });
   * console.log(ctx?.spanId);
   * ```
   */
  export function extractTraceContext(headers: unknown): TraceContext | null;

  /**
   * Inject W3C `traceparent` (and `tracestate` when present) for `ctx`
   * (default: the active span).
   *
   * **Mutation contract:** Mutates `headers` in place (supporting `Headers`,
   * `Map`, tuple arrays, and plain objects) and returns the same `headers`
   * reference.
   *
   * @example
   * ```ts
   * import { withSpan, injectTraceHeaders } from "vael:trace";
   *
   * withSpan("http.client", () => {
   *   const headers: Record<string, string> = {};
   *   injectTraceHeaders(headers);
   *   console.log(headers.traceparent);
   * });
   * ```
   */
  export function injectTraceHeaders<T>(headers: T, ctx?: TraceContext): T;

  /**
   * Install the realm-wide tracer provider (honors `{ lock, veto }`).
   *
   * **Provider lock contract:** Once locked (via `{ lock: true }` or host
   * `RuntimeOptions::with_telemetry_provider_lock(true)`), subsequent calls to
   * `setTracerProvider` throw `TelemetryError` with code
   * `VAEL_TELEMETRY_PROVIDER_LOCKED`, and `getTracerProvider()` returns a
   * frozen facade.
   *
   * @example
   * ```ts
   * import { ConsoleTracerProvider, setTracerProvider } from "vael:trace";
   *
   * setTracerProvider(new ConsoleTracerProvider(), { lock: true });
   * ```
   */
  export function setTracerProvider(provider: TracerProviderLike, opts?: SetProviderOptions): TracerProviderLike;

  /**
   * Return the realm-wide tracer provider. When the provider is locked,
   * returns a frozen read-only facade rather than a mutable live instance.
   *
   * @example
   * ```ts
   * import { getTracerProvider } from "vael:trace";
   *
   * console.log(getTracerProvider().name);
   * ```
   */
  export function getTracerProvider(): TracerProviderLike;

  /**
   * Validate and brand a community tracer provider.
   *
   * @example
   * ```ts
   * import { defineTracerProvider, setTracerProvider, type SpanRecord } from "vael:trace";
   *
   * const provider = defineTracerProvider({
   *   name: "custom-tracer",
   *   onEnd(record: SpanRecord) {
   *     console.log(record.name, record.durationMs);
   *   },
   * });
   * setTracerProvider(provider);
   * ```
   */
  export function defineTracerProvider(spec: TracerProviderLike): TracerProviderLike;

  /**
   * Subscribe to TracingChannel channels and emit child spans automatically.
   *
   * @example
   * ```ts
   * import { enableAutoInstrumentation } from "vael:trace";
   *
   * const handle = enableAutoInstrumentation({ channels: ["vael:fetch"] });
   * console.log(handle.enabled, handle.channels);
   * ```
   */
  export function enableAutoInstrumentation(opts?: { channels?: string[] }): { enabled: boolean; channels: string[]; disable(): boolean };

  /**
   * Unsubscribe all active auto-instrumentation TracingChannel listeners.
   *
   * @example
   * ```ts
   * import { enableAutoInstrumentation, disableAutoInstrumentation } from "vael:trace";
   *
   * enableAutoInstrumentation();
   * disableAutoInstrumentation();
   * ```
   */
  export function disableAutoInstrumentation(): boolean;
}
