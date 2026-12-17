// The `fmt/duration` subpath built-in module as seen by
// `import ... from "vael:fmt/duration"`.
const fmtDuration = Vael.getBuiltInModule("vael:fmt/duration");

export const format = fmtDuration.format;
export const formatDuration = fmtDuration.formatDuration;
