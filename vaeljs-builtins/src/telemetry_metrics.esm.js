// The `metrics` built-in module as seen by `import ... from "vael:metrics"`.
const metrics = Vael.getBuiltInModule("vael:metrics");

export const ConsoleMeterProvider = metrics.ConsoleMeterProvider;
export const MemoryMeterProvider = metrics.MemoryMeterProvider;
export const NoopMeterProvider = metrics.NoopMeterProvider;
export const createMeter = metrics.createMeter;
export const defineMeterProvider = metrics.defineMeterProvider;
export const getMeter = metrics.getMeter;
export const getMeterProvider = metrics.getMeterProvider;
export const renderConsoleSummary = metrics.renderConsoleSummary;
export const renderPrometheus = metrics.renderPrometheus;
export const setMeterProvider = metrics.setMeterProvider;
export const snapshotMetrics = metrics.snapshotMetrics;
