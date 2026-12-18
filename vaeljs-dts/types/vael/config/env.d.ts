/**
 * Environment configuration source for `vael:config`.
 *
 * Re-exports the exact same frozen function object as `vael:config`.
 * Requires the Cargo feature `config-env`.
 *
 * @example
 * ```ts
 * import { buildConfigSync } from "vael:config";
 * import { env } from "vael:config/env";
 *
 * const cfg = buildConfigSync([env({ prefix: "APP_", vars: { APP_NAME: "vael" } })]);
 * console.log(cfg.get("NAME"));
 * ```
 *
 * @since 0.0.0-alpha.19
 */
declare module "vael:config/env" {
  /**
   * Build an environment source descriptor for `buildConfig` / `buildConfigSync`. Identical function object to `env` from `vael:config`.
   *
   * @example
   * ```ts
   * import { buildConfigSync } from "vael:config";
   * import { env } from "vael:config/env";
   * const cfg = buildConfigSync([env("APP_")]);
   * console.log(cfg.has("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export const env: typeof import("vael:config").env;
}
