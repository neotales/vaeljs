// The `vael:os/signals` built-in module as seen by `import ... from "vael:os/signals"`.
//
// The module object lives in `vael.js`, which the runtime evaluates once per
// realm, and calls private host ops registered by `vaeljs-core/src/os.rs`.

const osSignals = Vael.getBuiltInModule("vael:os/signals");

export const SIGNALS = osSignals.SIGNALS;
export const on = osSignals.on;
export const once = osSignals.once;
export const off = osSignals.off;
export const waitFor = osSignals.waitFor;
export const send = osSignals.send;
export const raise = osSignals.raise;
