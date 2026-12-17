// The `fmt/inspect` subpath built-in module as seen by
// `import ... from "vael:fmt/inspect"`.
const fmtInspect = Vael.getBuiltInModule("vael:fmt/inspect");

export const inspect = fmtInspect.inspect;
export const setNoColor = fmtInspect.setNoColor;
