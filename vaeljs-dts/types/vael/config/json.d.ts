/**
 * JSON file configuration source for `vael:config`.
 *
 * Re-exports the exact same frozen function object as `vael:config`.
 * Requires the Cargo feature `config-json`.
 *
 * @example
 * ```ts
 * import { buildConfigSync } from "vael:config";
 * import { jsonFile } from "vael:config/json";
 *
 * const cfg = buildConfigSync([jsonFile({ path: "config.json", optional: true }), jsonFile("config.json", true), jsonFile("mine", "config.json", true)]);
 * console.log(cfg.has("a"));
 * ```
 *
 * @since 0.0.0-alpha.19
 */
declare module "vael:config/json" {
  /**
   * Build a JSON source descriptor for `buildConfig` / `buildConfigSync`. Identical function object to `jsonFile` from `vael:config`.
   *
   * @example
   * ```ts
   * import { buildConfigSync } from "vael:config";
   * import { jsonFile } from "vael:config/json";
   * const cfg = buildConfigSync([jsonFile("config.json", true)]);
   * console.log(cfg.has("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export const jsonFile: typeof import("vael:config").jsonFile;
}
