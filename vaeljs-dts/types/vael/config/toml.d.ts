/**
 * TOML file configuration source for `vael:config`.
 *
 * Re-exports the exact same frozen function object as `vael:config`.
 * Requires the Cargo feature `config-toml`.
 *
 * @example
 * ```ts
 * import { buildConfigSync } from "vael:config";
 * import { tomlFile } from "vael:config/toml";
 *
 * const cfg = buildConfigSync([tomlFile({ path: "config.toml", optional: true }), tomlFile("config.toml", true), tomlFile("mine", "config.toml", true)]);
 * console.log(cfg.has("a"));
 * ```
 *
 * @since 0.0.0-alpha.19
 */
declare module "vael:config/toml" {
  /**
   * Build a TOML source descriptor for `buildConfig` / `buildConfigSync`. Identical function object to `tomlFile` from `vael:config`.
   *
   * @example
   * ```ts
   * import { buildConfigSync } from "vael:config";
   * import { tomlFile } from "vael:config/toml";
   * const cfg = buildConfigSync([tomlFile("config.toml", true)]);
   * console.log(cfg.has("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export const tomlFile: typeof import("vael:config").tomlFile;
}
