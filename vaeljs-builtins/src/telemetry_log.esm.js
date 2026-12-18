// The `log` built-in module as seen by `import ... from "vael:log"`.
const log = Vael.getBuiltInModule("vael:log");

export const ConsoleProvider = log.ConsoleProvider;
export const FileLogger = log.FileLogger;
export const FileProvider = log.FileProvider;
export const JsonProvider = log.JsonProvider;
export const LogLevel = log.LogLevel;
export const Logger = log.Logger;
export const MemoryProvider = log.MemoryProvider;
export const NoopProvider = log.NoopProvider;
export const SecretRedactor = log.SecretRedactor;
export const TelemetryError = log.TelemetryError;
export const createFileLogger = log.createFileLogger;
export const createJsonLogger = log.createJsonLogger;
export const createLogFilter = log.createLogFilter;
export const createLogger = log.createLogger;
export const defineLogProvider = log.defineLogProvider;
export const getDefaultProvider = log.getDefaultProvider;
export const getGlobalLogger = log.getGlobalLogger;
export const getLogFilter = log.getLogFilter;
export const parseLogFilter = log.parseLogFilter;
export const resetDefaultProvider = log.resetDefaultProvider;
export const resetGlobalLogger = log.resetGlobalLogger;
export const resetLogFilter = log.resetLogFilter;
export const setDefaultProvider = log.setDefaultProvider;
export const setGlobalLogger = log.setGlobalLogger;
export const setLogFilter = log.setLogFilter;
