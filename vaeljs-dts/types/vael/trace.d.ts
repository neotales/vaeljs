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
     * const onStartExample = onStart;
     * ```
     */
    onStart?(record: SpanRecord): void;
    /**
     * @example
     * ```ts
     * const onEndExample = onEnd;
     * ```
     */
    onEnd(record: SpanRecord): void;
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
     * const contextExample = context;
     * ```
     */
    context(): TraceContext;
    /**
     * @example
     * ```ts
     * const setAttributeExample = setAttribute;
     * ```
     */
    setAttribute(key: string, value: unknown): this;
    /**
     * @example
     * ```ts
     * const setAttributesExample = setAttributes;
     * ```
     */
    setAttributes(attributes: Record<string, unknown>): this;
    /**
     * @example
     * ```ts
     * const addEventExample = addEvent;
     * ```
     */
    addEvent(name: string, attributes?: Record<string, unknown>): this;
    /**
     * @example
     * ```ts
     * const setStatusExample = setStatus;
     * ```
     */
    setStatus(status: SpanStatus | string): this;
    /**
     * @example
     * ```ts
     * const recordExceptionExample = recordException;
     * ```
     */
    recordException(error: unknown): this;
    /**
     * @example
     * ```ts
     * const runExample = run;
     * ```
     */
    run<T>(fn: () => T): T;
    /**
     * @example
     * ```ts
     * const endExample = end;
     * ```
     */
    end(): void;
    /**
     * @example
     * ```ts
     * const SymboldisposeExample = Symbol.dispose;
     * ```
     */
    [Symbol.dispose](): void;
  }

  export class ConsoleTracerProvider implements TracerProviderLike {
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
     * const onStartExample = onStart;
     * ```
     */
    onStart(record: SpanRecord): void;
    /**
     * @example
     * ```ts
     * const onEndExample = onEnd;
     * ```
     */
    onEnd(record: SpanRecord): void;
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

  export class MemoryTracerProvider implements TracerProviderLike {
    /**
     * @example
     * ```ts
     * const constructorExample = constructor;
     * ```
     */
    constructor();
    readonly name: string;
    spans: SpanRecord[];
    /**
     * @example
     * ```ts
     * const onStartExample = onStart;
     * ```
     */
    onStart(record: SpanRecord): void;
    /**
     * @example
     * ```ts
     * const onEndExample = onEnd;
     * ```
     */
    onEnd(record: SpanRecord): void;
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

  export class NoopTracerProvider implements TracerProviderLike {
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
     * const onStartExample = onStart;
     * ```
     */
    onStart(record: SpanRecord): void;
    /**
     * @example
     * ```ts
     * const onEndExample = onEnd;
     * ```
     */
    onEnd(record: SpanRecord): void;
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

  export interface SetProviderOptions {
    lock?: boolean;
    veto?: (next: TracerProviderLike, current: TracerProviderLike) => boolean;
  }

  /** Run `fn` inside a child span's async context; errors land on the span. */
  /**
   * @example
   * ```ts
   * const withSpanExample = withSpan;
   * ```
   */
  export function withSpan<T>(name: string, fn: (span: Span) => T): T;
  /**
   * @example
   * ```ts
   * const withSpanExample = withSpan;
   * ```
   */
  export function withSpan<T>(name: string, opts: SpanOptions, fn: (span: Span) => T): T;
  /** Start a span without running a callback; end it or use `using`. */
  /**
   * @example
   * ```ts
   * const startSpanExample = startSpan;
   * ```
   */
  export function startSpan(name: string, opts?: SpanOptions): Span;
  /** The active trace context, or `null` outside any span. */
  /**
   * @example
   * ```ts
   * const activeContextExample = activeContext;
   * ```
   */
  export function activeContext(): TraceContext | null;
  /** The active span, or `null` outside any span. */
  /**
   * @example
   * ```ts
   * const getActiveSpanExample = getActiveSpan;
   * ```
   */
  export function getActiveSpan(): Span | null;
  /** Strict W3C `traceparent` parser; `null` for any invalid header. */
  /**
   * @example
   * ```ts
   * const parseTraceparentExample = parseTraceparent;
   * ```
   */
  export function parseTraceparent(header: string | null | undefined): TraceContext | null;
  /** Format a validated context as `00-<traceId>-<spanId>-<flags>`. */
  /**
   * @example
   * ```ts
   * const formatTraceparentExample = formatTraceparent;
   * ```
   */
  export function formatTraceparent(ctx: TraceContext): string;
  /** Strict W3C `tracestate` parser; `null` when invalid or absent. */
  /**
   * @example
   * ```ts
   * const parseTracestateExample = parseTracestate;
   * ```
   */
  export function parseTracestate(header: string | null | undefined): Record<string, string> | null;
  /** Extract a context from Headers-like, plain-object, Map, or pair-array headers. */
  /**
   * @example
   * ```ts
   * const extractTraceContextExample = extractTraceContext;
   * ```
   */
  export function extractTraceContext(headers: unknown): TraceContext | null;
  /** Inject `traceparent`/`tracestate` for `ctx` (default: the active span). */
  /**
   * @example
   * ```ts
   * const injectTraceHeadersExample = injectTraceHeaders;
   * ```
   */
  export function injectTraceHeaders<T>(headers: T, ctx?: TraceContext): T;
  /**
   * @example
   * ```ts
   * const setTracerProviderExample = setTracerProvider;
   * ```
   */
  export function setTracerProvider(provider: TracerProviderLike, opts?: SetProviderOptions): TracerProviderLike;
  /**
   * @example
   * ```ts
   * const getTracerProviderExample = getTracerProvider;
   * ```
   */
  export function getTracerProvider(): TracerProviderLike;
  /** Validate and brand a community tracer provider. */
  /**
   * @example
   * ```ts
   * const defineTracerProviderExample = defineTracerProvider;
   * ```
   */
  export function defineTracerProvider(spec: TracerProviderLike): TracerProviderLike;
  /** Subscribe to TracingChannel channels and emit child spans automatically. */
  /**
   * @example
   * ```ts
   * const enableAutoInstrumentationExample = enableAutoInstrumentation;
   * ```
   */
  export function enableAutoInstrumentation(opts?: { channels?: string[] }): { enabled: boolean; channels: string[]; disable(): boolean };
  /**
   * @example
   * ```ts
   * const disableAutoInstrumentationExample = disableAutoInstrumentation;
   * ```
   */
  export function disableAutoInstrumentation(): boolean;
}
