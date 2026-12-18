/**
 * Dotenv file configuration source for `vael:config`.
 *
 * Re-exports the exact same frozen function object as `vael:config`.
 * Requires the Cargo feature `config-dotenv`.
 *
 * @example
 * ```ts
 * import { buildConfigSync } from "vael:config";
 * import { dotenvFile } from "vael:config/dotenv";
 *
 * const cfg = buildConfigSync([dotenvFile({ path: ".env", optional: true }), dotenvFile(".env", true), dotenvFile("mine", ".env", true)]);
 * console.log(cfg.has("a"));
 * ```
 *
 * @since 0.0.0-alpha.19
 */
declare module "vael:config/dotenv" {
  /**
   * Build a dotenv source descriptor for `buildConfig` / `buildConfigSync`. Identical function object to `dotenvFile` from `vael:config`.
   *
   * @example
   * ```ts
   * import { buildConfigSync } from "vael:config";
   * import { dotenvFile } from "vael:config/dotenv";
   * const cfg = buildConfigSync([dotenvFile(".env", true)]);
   * console.log(cfg.has("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export const dotenvFile: typeof import("vael:config").dotenvFile;
}
