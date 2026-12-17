// The `fmt/printf` subpath built-in module as seen by
// `import ... from "vael:fmt/printf"`.
const fmtPrintf = Vael.getBuiltInModule("vael:fmt/printf");

export const echo = fmtPrintf.echo;
export const echof = fmtPrintf.echof;
export const eerrorf = fmtPrintf.eerrorf;
export const eprint = fmtPrintf.eprint;
export const eprintf = fmtPrintf.eprintf;
export const errorf = fmtPrintf.errorf;
export const print = fmtPrintf.print;
export const printf = fmtPrintf.printf;
export const setNoColor = fmtPrintf.setNoColor;
export const sprintf = fmtPrintf.sprintf;
export const write = fmtPrintf.write;
export const writeLine = fmtPrintf.writeLine;
