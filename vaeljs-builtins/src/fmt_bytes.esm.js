// The `fmt/bytes` subpath built-in module as seen by
// `import ... from "vael:fmt/bytes"`.
const fmtBytes = Vael.getBuiltInModule("vael:fmt/bytes");

export const format = fmtBytes.format;
export const formatBytes = fmtBytes.formatBytes;
