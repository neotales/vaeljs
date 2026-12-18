// The `exec/go` built-in module as seen by `import ... from "vael:exec/go"`.
const runnerMod = Vael.getBuiltInModule("vael:exec/go");

export const cmd = runnerMod.cmd;
export const exec = runnerMod.exec;
export const execSync = runnerMod.execSync;
export const file = runnerMod.file;
export const inline = runnerMod.inline;
export const run = runnerMod.run;
export const runSync = runnerMod.runSync;
export const script = runnerMod.script;
export const spawn = runnerMod.spawn;
