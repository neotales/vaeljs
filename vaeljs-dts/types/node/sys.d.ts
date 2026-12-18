/**
 * Deprecated alias for `node:util` with the same runtime exports.
 *
 * Loading this module emits a one-time `DEP0025` deprecation warning
 * (`sys is deprecated. Use \`node:util\` instead.`) through
 * `process.emitWarning`, matching Node.js v26. The ESM namespace object
 * for `node:sys` is distinct from the `node:util` namespace (also as in
 * Node), while both CJS/default exports are the same shared util object.
 *
 * @since Unreleased
 * @deprecated Use `node:util` instead.
 */
declare module "node:sys" {
  export const format: typeof import("node:util").format;
  export const formatWithOptions: typeof import("node:util").formatWithOptions;
  export const inspect: typeof import("node:util").inspect;
  export const promisify: typeof import("node:util").promisify;
  export const callbackify: typeof import("node:util").callbackify;
  export const deprecate: typeof import("node:util").deprecate;
  export const inherits: typeof import("node:util").inherits;
  export const parseArgs: typeof import("node:util").parseArgs;
  export const parseEnv: typeof import("node:util").parseEnv;
  export const styleText: typeof import("node:util").styleText;
  export const stripVTControlCharacters: typeof import("node:util").stripVTControlCharacters;
  export const TextEncoder: typeof import("node:util").TextEncoder;
  export const TextDecoder: typeof import("node:util").TextDecoder;
  export const isDeepStrictEqual: typeof import("node:util").isDeepStrictEqual;
  export const aborted: typeof import("node:util").aborted;
  export const debuglog: typeof import("node:util").debuglog;
  export const debug: typeof import("node:util").debug;
  export const _errnoException: typeof import("node:util")._errnoException;
  export const _exceptionWithHostPort: typeof import("node:util")._exceptionWithHostPort;
  export const _extend: typeof import("node:util")._extend;
  export const MIMEParams: typeof import("node:util").MIMEParams;
  export const MIMEType: typeof import("node:util").MIMEType;
  export const convertProcessSignalToExitCode: typeof import("node:util").convertProcessSignalToExitCode;
  export const debounce: typeof import("node:util").debounce;
  export const diff: typeof import("node:util").diff;
  export const getCallSites: typeof import("node:util").getCallSites;
  export const getSystemErrorMap: typeof import("node:util").getSystemErrorMap;
  export const getSystemErrorMessage: typeof import("node:util").getSystemErrorMessage;
  export const getSystemErrorName: typeof import("node:util").getSystemErrorName;
  export const isArray: typeof import("node:util").isArray;
  export const isPartialDeepStrictEqual: typeof import("node:util").isPartialDeepStrictEqual;
  export const markPromiseAsHandled: typeof import("node:util").markPromiseAsHandled;
  export const setTraceSigInt: typeof import("node:util").setTraceSigInt;
  export const throttle: typeof import("node:util").throttle;
  export const toUSVString: typeof import("node:util").toUSVString;
  export const transferableAbortController: typeof import("node:util").transferableAbortController;
  export const transferableAbortSignal: typeof import("node:util").transferableAbortSignal;
  export const types: typeof import("node:util").types;
  export type {
    CallSite,
    DebugLogger,
    DebounceOptions,
    DebouncedFunction,
    InspectFunction,
    InspectOptions,
    ParseArgsConfig,
    ParseArgsOptionConfig,
    ParseArgsToken,
    ParsedArgs,
    PromisifyFunction,
    StyleTextFormat,
    StyleTextOptions,
    TextDecodeOptions,
    TextDecoderOptions,
    ThrottleOptions,
    ThrottledFunction,
    UtilAbortSignalLike,
    UtilTypes,
  } from "node:util";
  const util: typeof import("node:util").default;
  export default util;
}
