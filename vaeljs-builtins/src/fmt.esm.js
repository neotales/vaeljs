// The `fmt` built-in module as seen by
// `import ... from "vael:fmt"`.
const fmt = Vael.getBuiltInModule("vael:fmt");

export const echo = fmt.echo;
export const echof = fmt.echof;
export const errorf = fmt.errorf;
export const inspect = fmt.inspect;
export const print = fmt.print;
export const printf = fmt.printf;
export const setNoColor = fmt.setNoColor;
export const sprintf = fmt.sprintf;
export const stripAnsiCode = fmt.stripAnsiCode;
