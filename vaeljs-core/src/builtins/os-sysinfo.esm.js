// The `vael:os/sysinfo` built-in module as seen by `import ... from "vael:os/sysinfo"`.
//
// The module object lives in `vael.js`, which the runtime evaluates once per
// realm, and calls private host ops registered by `vaeljs-core/src/os.rs`.

const osSysinfo = Vael.getBuiltInModule("vael:os/sysinfo");

export const hostname = osSysinfo.hostname;
export const uptime = osSysinfo.uptime;
export const cpus = osSysinfo.cpus;
export const memory = osSysinfo.memory;
export const diskUsage = osSysinfo.diskUsage;
export const loadavg = osSysinfo.loadavg;
export const networkInterfaces = osSysinfo.networkInterfaces;
