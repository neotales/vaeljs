// The `concurrency` built-in module as seen by
// `import ... from "vael:concurrency"`.
const concurrency = Vael.getBuiltInModule("vael:concurrency");

export const CancellationSignal = concurrency.CancellationSignal;
export const CancellationSource = concurrency.CancellationSource;
export const ConcurrencyError = concurrency.ConcurrencyError;
export const Deferred = concurrency.Deferred;
export const Latch = concurrency.Latch;
export const Mutex = concurrency.Mutex;
export const Queue = concurrency.Queue;
export const Scope = concurrency.Scope;
export const Semaphore = concurrency.Semaphore;
export const all = concurrency.all;
export const allSettled = concurrency.allSettled;
export const hasTimers = concurrency.hasTimers;
export const linkSignals = concurrency.linkSignals;
export const map = concurrency.map;
export const race = concurrency.race;
export const raceOk = concurrency.raceOk;
export const scoped = concurrency.scoped;
export const sleep = concurrency.sleep;
export const timeout = concurrency.timeout;
