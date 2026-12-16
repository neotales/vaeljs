// The `log` built-in module as seen by `import ... from "vael:log"`.
const log = Vael.getBuiltInModule("vael:log");

export const ConsoleProvider = log.ConsoleProvider;
export const LogLevel = log.LogLevel;
export const MemoryProvider = log.MemoryProvider;
export const NoopProvider = log.NoopProvider;
export const SecretRedactor = log.SecretRedactor;
export const TelemetryError = log.TelemetryError;
export const createLogger = log.createLogger;
export const defineLogProvider = log.defineLogProvider;
export const getDefaultProvider = log.getDefaultProvider;
export const resetDefaultProvider = log.resetDefaultProvider;
export const setDefaultProvider = log.setDefaultProvider;
