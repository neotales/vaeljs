/**
 * Deprecated alias for `node:util` with the same runtime exports.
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
  export const types: typeof import("node:util").types;
  const util: typeof import("node:util").default;
  export default util;
}
