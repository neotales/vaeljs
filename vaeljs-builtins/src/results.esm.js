// The `results` built-in module as seen by
// `import ... from "vael:results"`.
const results = Vael.getBuiltInModule("vael:results");

export const Fail = results.Fail;
export const Ok = results.Ok;
export const Result = results.Result;
export const ResultError = results.ResultError;
export const all = results.all;
export const allSettled = results.allSettled;
export const allSettledSync = results.allSettledSync;
export const allSync = results.allSync;
export const fail = results.fail;
export const failFrom = results.failFrom;
export const fromNullable = results.fromNullable;
export const fromPredicate = results.fromPredicate;
export const gen = results.gen;
export const isFail = results.isFail;
export const isOk = results.isOk;
export const isResult = results.isResult;
export const match = results.match;
export const ok = results.ok;
export const partition = results.partition;
export const partitionSync = results.partitionSync;
export const step = results.step;
export const tryCatch = results.tryCatch;
export const tryCatchSync = results.tryCatchSync;
