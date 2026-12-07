// The `vael:os/proc` built-in module as seen by `import ... from "vael:os/proc"`.
//
// The module object lives in `vael.js`, which the runtime evaluates once per
// realm, and calls private host ops registered by `vaeljs-core/src/os.rs`.

const osProc = Vael.getBuiltInModule("vael:os/proc");

export const current = osProc.current;
export const list = osProc.list;
export const get = osProc.get;
export const findByName = osProc.findByName;
export const isRunning = osProc.isRunning;
