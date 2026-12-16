// The `trace` built-in module as seen by `import ... from "vael:trace"`.
const trace = Vael.getBuiltInModule("vael:trace");

export const ConsoleTracerProvider = trace.ConsoleTracerProvider;
export const MemoryTracerProvider = trace.MemoryTracerProvider;
export const NoopTracerProvider = trace.NoopTracerProvider;
export const activeContext = trace.activeContext;
export const defineTracerProvider = trace.defineTracerProvider;
export const disableAutoInstrumentation = trace.disableAutoInstrumentation;
export const enableAutoInstrumentation = trace.enableAutoInstrumentation;
export const extractTraceContext = trace.extractTraceContext;
export const formatTraceparent = trace.formatTraceparent;
export const getActiveSpan = trace.getActiveSpan;
export const getTracerProvider = trace.getTracerProvider;
export const injectTraceHeaders = trace.injectTraceHeaders;
export const parseTraceparent = trace.parseTraceparent;
export const parseTracestate = trace.parseTracestate;
export const setTracerProvider = trace.setTracerProvider;
export const startSpan = trace.startSpan;
export const withSpan = trace.withSpan;
