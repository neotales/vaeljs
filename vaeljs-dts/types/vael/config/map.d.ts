/**
 * In-memory map configuration source for `vael:config`.
 *
 * Re-exports the exact same frozen function object as `vael:config`.
 * Always compiled in (no Cargo feature required).
 *
 * Overloads: `map(values)`, `map({ name?, values, secret?, secretPaths? })`,
 * and `map(name, values)`. Disambiguation: a one-argument plain object
 * whose own keys are solely from `{ values, name, secret, secretPaths }`
 * with a plain-object `values` is interpreted as `MapOptions`; otherwise
 * it is raw data with the default name `"map"`. To pass raw config data
 * whose top-level key is literally `"values"` (with no other non-option
 * keys), pass `map("my-name", { values: { ... } })` or
 * `map({ values: { values: { ... } } })`.
 * @example
 * ```ts
 * import { buildConfigSync } from "vael:config";
 * import { map } from "vael:config/map";
 *
 * const cfg = buildConfigSync([map("defaults", { a: 1 })]);
 * console.log(cfg.getNumber("a"));
 * ```
 *
 * @since 0.0.0-alpha.19
 */
declare module "vael:config/map" {
  /**
   * Build an in-memory map source descriptor for `buildConfig` / `buildConfigSync`. Identical function object to `map` from `vael:config`.
   *
   * Disambiguation: a one-argument plain object whose own keys are solely
   * from `{ values, name, secret, secretPaths }` with a plain-object
   * `values` is interpreted as `MapOptions`; otherwise it is raw data.
   * To pass raw config data whose top-level key is literally `"values"`,
   * pass `map("my-name", { values: { ... } })` or
   * `map({ values: { values: { ... } } })`.
   * @example
   * ```ts
   * import { buildConfigSync } from "vael:config";
   * import { map } from "vael:config/map";
   * const cfg = buildConfigSync([map({ values: { pw: "x" }, name: "m", secretPaths: ["pw"] })]);
   * console.log(cfg.has("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export const map: typeof import("vael:config").map;
}
