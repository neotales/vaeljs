// The `exec/script` built-in module as seen by `import ... from "vael:exec/script"`.
const scriptMod = Vael.getBuiltInModule("vael:exec/script");

export const CommandError = scriptMod.CommandError;
export const ScriptOutput = scriptMod.ScriptOutput;
export const exec = scriptMod.exec;
export const execFile = scriptMod.execFile;
export const execFileSync = scriptMod.execFileSync;
export const execSync = scriptMod.execSync;
export const parse = scriptMod.parse;
export const run = scriptMod.run;
export const runFile = scriptMod.runFile;
export const runFileSync = scriptMod.runFileSync;
export const runSync = scriptMod.runSync;
export const validate = scriptMod.validate;
