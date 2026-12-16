/**
 * KeePass KDBX configuration source for `vael:config`.
 *
 * Every resolved KeePass entry is automatically marked secret. Requires
 * the Cargo feature `config-keepass` (enabled by default in `vjs` /
 * `vjs-lite` alongside `vael-keepass`); absent on `wasm32`.
 *
 * @example
 * ```ts
 * import { loadConfig } from "vael:config";
 * import { keepassSource } from "vael:config/keepass";
 *
 * const cfg = await loadConfig({ sources: [
 *   keepassSource({ path: "secrets.kdbx", password: "…" }),
 * ] });
 * console.log(cfg.getSecret("database.primary").expose());
 * ```
 *
 * @since 0.0.0-alpha.19
 */
declare module "vael:config/keepass" {
  /** One explicit entry-field-to-config-path mapping. @since 0.0.0-alpha.19 */
  export interface KeePassMapping {
    /** Entry UUID (hex, optionally dashed, or KeePass base64). @since 0.0.0-alpha.19 */
    readonly entryUuid: string;
    /** Exact field key (e.g. `"Password"`). @since 0.0.0-alpha.19 */
    readonly field: string;
    /** Target dot path. @since 0.0.0-alpha.19 */
    readonly path: string;
  }

  /** Options for `keepassSource`. @since 0.0.0-alpha.19 */
  export interface KeePassSourceOptions {
    /** Source name (default `"keepass"`). @since 0.0.0-alpha.19 */
    readonly name?: string;
    /** Path to the `.kdbx` vault. @since 0.0.0-alpha.19 */
    readonly path: string;
    /** Master password. @since 0.0.0-alpha.19 */
    readonly password?: string;
    /** Key-file path (alone or combined with `password`). @since 0.0.0-alpha.19 */
    readonly keyFile?: string;
    /** Alias of `keyFile`. @since 0.0.0-alpha.19 */
    readonly keyFilePath?: string;
    /** Credential object alternative to the flat fields. @since 0.0.0-alpha.19 */
    readonly credentials?: { readonly password?: string; readonly keyFile?: string; readonly keyFilePath?: string };
    /** Absent vault becomes an empty source when true. @since 0.0.0-alpha.19 */
    readonly optional?: boolean;
    /** Tree-mode root group path. @since 0.0.0-alpha.19 */
    readonly rootGroup?: string;
    /** Alias of `rootGroup`. @since 0.0.0-alpha.19 */
    readonly groupPrefix?: string;
    /** Tree-mode include-path prefixes. @since 0.0.0-alpha.19 */
    readonly includePaths?: readonly string[];
    /** Expose all entry fields as `<title>#<field>` keys. @since 0.0.0-alpha.19 */
    readonly includeFields?: boolean;
    /** Allowlist of exact field keys to expose as `#<field>`. @since 0.0.0-alpha.19 */
    readonly allowFields?: readonly string[];
    /** Include the recycle-bin group. @since 0.0.0-alpha.19 */
    readonly includeRecycleBin?: boolean;
    /** Explicit UUID mappings; when present, tree mode is not used. @since 0.0.0-alpha.19 */
    readonly mappings?: readonly KeePassMapping[];
    /** Additional secret dot paths. @since 0.0.0-alpha.19 */
    readonly secretPaths?: readonly (string | readonly string[])[];
    /** Defaults to `true`: KeePass entries are always secret. @since 0.0.0-alpha.19 */
    readonly secret?: boolean;
    /** Per-source byte ceiling for the vault and keyfile (default 4 MiB, max 16 MiB). @since 0.0.0-alpha.19 */
    readonly maxBytes?: number;
  }

  /**
   * Descriptor returned by `keepassSource`. Credentials are stored in an
   * opaque WeakMap handle and never appear as properties of this object,
   * so serializing or logging the descriptor cannot expose them.
   *
   * @since 0.0.0-alpha.19
   */
  export interface KeepassSourceDescriptor {
    readonly kind: "keepass";
    readonly name: string;
    readonly path: string;
    readonly secret?: boolean;
  }

  /**
   * Build a KeePass source descriptor for `loadConfig` / `loadConfigSync`.
   * Tree mode maps each entry's `Password` field to `<group>.<title>`.
   *
   * @example
   * ```ts
   * import { loadConfig } from "vael:config";
   * import { keepassSource } from "vael:config/keepass";
   *
   * const cfg = await loadConfig({ sources: [
   *   keepassSource({ path: "secrets.kdbx", password: "…" }),
   * ] });
   * console.log(cfg.has("database.primary"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function keepassSource(options: KeePassSourceOptions): KeepassSourceDescriptor;
}
