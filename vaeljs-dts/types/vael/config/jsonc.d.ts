/**
 * JSONC file configuration source for `vael:config`.
 *
 * Re-exports the exact same frozen function object as `vael:config`.
 * Requires the Cargo feature `config-jsonc`.
 *
 * @example
 * ```ts
 * import { buildConfigSync } from "vael:config";
 * import { jsoncFile } from "vael:config/jsonc";
 *
 * const cfg = buildConfigSync([jsoncFile({ path: "config.jsonc", optional: true }), jsoncFile("config.jsonc", true), jsoncFile("mine", "config.jsonc", true)]);
 * console.log(cfg.has("a"));
 * ```
 *
 * @since 0.0.0-alpha.19
 */
declare module "vael:config/jsonc" {
  /**
   * Build a JSONC source descriptor for `buildConfig` / `buildConfigSync`. Identical function object to `jsoncFile` from `vael:config`.
   *
   * @example
   * ```ts
   * import { buildConfigSync } from "vael:config";
   * import { jsoncFile } from "vael:config/jsonc";
   * const cfg = buildConfigSync([jsoncFile("config.jsonc", true)]);
   * console.log(cfg.has("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export const jsoncFile: typeof import("vael:config").jsoncFile;
}
