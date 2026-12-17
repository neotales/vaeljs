const m = Vael.getBuiltInModule("vael:unix/signals");

export const UnixSignal = m.UnixSignal;
export const isAvailable = m.isAvailable;
export const listSignals = m.listSignals;
export const signalNumber = m.signalNumber;
export const signalName = m.signalName;
export const kill = m.kill;
export const raise = m.raise;
