// The `resilience/http` subpath built-in module as seen by
// `import ... from "vael:resilience/http"`.
const resilienceHttp = Vael.getBuiltInModule("vael:resilience/http");

export const mayRetryMethod = resilienceHttp.mayRetryMethod;
export const retryAfter = resilienceHttp.retryAfter;
export const retryStatus = resilienceHttp.retryStatus;
