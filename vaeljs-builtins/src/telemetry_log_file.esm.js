// The `log/file` built-in module as seen by `import ... from "vael:log/file"`.
const logFile = Vael.getBuiltInModule("vael:log/file");

export const FileLogger = logFile.FileLogger;
export const FileProvider = logFile.FileProvider;
export const createFileLogger = logFile.createFileLogger;
