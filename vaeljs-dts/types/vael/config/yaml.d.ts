/**
 * YAML file configuration source for `vael:config`.
 *
 * Re-exports the exact same frozen function object as `vael:config`.
 * Requires the Cargo feature `config-yaml`.
 *
 * @example
 * ```ts
 * import { buildConfigSync } from "vael:config";
 * import { yamlFile } from "vael:config/yaml";
 *
 * const cfg = buildConfigSync([yamlFile({ path: "config.yaml", optional: true }), yamlFile("config.yaml", true), yamlFile("mine", "config.yaml", true)]);
 * console.log(cfg.has("a"));
 * ```
 *
 * @since 0.0.0-alpha.19
 */
declare module "vael:config/yaml" {
  /**
   * Build a YAML source descriptor for `buildConfig` / `buildConfigSync`. Identical function object to `yamlFile` from `vael:config`.
   *
   * @example
   * ```ts
   * import { buildConfigSync } from "vael:config";
   * import { yamlFile } from "vael:config/yaml";
   * const cfg = buildConfigSync([yamlFile("config.yaml", true)]);
   * console.log(cfg.has("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export const yamlFile: typeof import("vael:config").yamlFile;
}
