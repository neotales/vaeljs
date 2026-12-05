// The `resilience` built-in module as seen by
// `import ... from "vael:resilience"`.
const resilience = Vael.getBuiltInModule("vael:resilience");

export const Bulkhead = resilience.Bulkhead;
export const CircuitBreaker = resilience.CircuitBreaker;
export const Delay = resilience.Delay;
export const ManualClock = resilience.ManualClock;
export const Pipeline = resilience.Pipeline;
export const Policy = resilience.Policy;
export const RateLimiter = resilience.RateLimiter;
export const ResilienceError = resilience.ResilienceError;
export const SystemClock = resilience.SystemClock;
export const outcomeToResult = resilience.outcomeToResult;
export const retry = resilience.retry;
export const retrySync = resilience.retrySync;
