// The `error` built-in module as seen by
// `import ... from "vael:error"`.
const error = Vael.getBuiltInModule("vael:error");

export const CancelledError = error.CancelledError;
export const Panic = error.Panic;
export const TaggedError = error.TaggedError;
export const TimeoutError = error.TimeoutError;
export const UnhandledError = error.UnhandledError;
export const VaelError = error.VaelError;
export const causeChain = error.causeChain;
export const findCause = error.findCause;
export const formatError = error.formatError;
export const hasCode = error.hasCode;
export const isPanic = error.isPanic;
export const isTaggedError = error.isTaggedError;
export const matchError = error.matchError;
export const matchErrorPartial = error.matchErrorPartial;
export const panic = error.panic;
