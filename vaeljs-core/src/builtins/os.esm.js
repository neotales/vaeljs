// The `os` built-in module as seen by `import ... from "vael:os"`.
//
// The module object lives in `vael.js`, which the runtime evaluates once per
// realm. This file only re-exports it, so every named export shares identity
// with `Vael.getBuiltInModule("vael:os")`.

const os = Vael.getBuiltInModule("vael:os");

export const platform = os.platform;
export const arch = os.arch;
export const release = os.release;
