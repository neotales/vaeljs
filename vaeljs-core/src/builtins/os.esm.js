// The `os` built-in module as seen by `import ... from "vael:os"`.
//
// The module object lives in `vael.js`, which the runtime evaluates once per
// realm. This file only re-exports it, so every named export shares identity
// with `Vael.getBuiltInModule("vael:os")`.

const os = Vael.getBuiltInModule("vael:os");

export const platform = os.platform;
export const arch = os.arch;
export const WINDOWS = os.WINDOWS;
export const LINUX = os.LINUX;
export const DARWIN = os.DARWIN;
export const FREEBSD = os.FREEBSD;
export const UNIX = os.UNIX;
export const EOL = os.EOL;
export const PATH_SEP = os.PATH_SEP;
export const DIR_SEP = os.DIR_SEP;
export const DEV_NULL = os.DEV_NULL;
export const EXE_EXT = os.EXE_EXT;
