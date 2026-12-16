/**
 * Layered, immutable configuration snapshots for VaelJS.
 *
 * Sources register in ascending precedence (later wins per key; maps
 * deep-merge, everything else replaces). Built-in providers are opt-in
 * per Cargo feature (`config-env`, `config-dotenv`, `config-json`,
 * `config-jsonc`, `config-toml`, `config-yaml`, `config-keepass`); a
 * compiled-out provider throws `VAEL_CONFIG_PROVIDER_DISABLED`. Custom
 * JavaScript providers participate identically in precedence,
 * provenance (`explain`), and secret redaction.
 *
 * Available in `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`).
 *
 * @example
 * ```ts
 * import { loadConfigSync, mapSource } from "vael:config";
 *
 * const cfg = loadConfigSync({ sources: [mapSource({ server: { port: 8080 } })] });
 * console.log(cfg.require("server.port"));
 * ```
 *
 * @since 0.0.0-alpha.19
 */
declare module "vael:config" {
  /** Stable `ConfigError` codes. @since 0.0.0-alpha.19 */
  export type ConfigErrorCode =
    | "VAEL_CONFIG_INVALID_OPTION"
    | "VAEL_CONFIG_NOT_FOUND"
    | "VAEL_CONFIG_PARSE_ERROR"
    | "VAEL_CONFIG_PROVIDER_ERROR"
    | "VAEL_CONFIG_PROVIDER_DISABLED"
    | "VAEL_CONFIG_ASYNC_PROVIDER"
    | "VAEL_CONFIG_VALIDATION_ERROR"
    | "VAEL_CONFIG_LIMIT"
    | "VAEL_CONFIG_TYPE_ERROR";

  /**
   * Sanitized configuration error. Messages never contain secret values.
   *
   * @example
   * ```ts
   * import { ConfigError } from "vael:config";
   * const e = new ConfigError("VAEL_CONFIG_NOT_FOUND", "missing");
   * console.log(e.code);
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export class ConfigError extends Error {
    override name: "ConfigError";
    /** Stable machine-readable code. @since 0.0.0-alpha.19 */
    readonly code: ConfigErrorCode;
    /** Originating source name, when relevant. @since 0.0.0-alpha.19 */
    readonly sourceName?: string;
    /** Standard Schema validation issues, when applicable. @since 0.0.0-alpha.19 */
    readonly issues?: readonly { readonly path: string; readonly message: string }[];
    /**
     * Create a sanitized config error.
     *
     * @example
     * ```ts
     * import { ConfigError } from "vael:config";
     * console.log(new ConfigError("VAEL_CONFIG_LIMIT", "too big").code);
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    constructor(code: ConfigErrorCode, message: string, sourceName?: string);
  }

  /**
   * Branded, redacted handle for a secret configuration value.
   *
   * String conversion, JSON serialization, and inspection all yield
   * `"[REDACTED]"`; read the value only through `expose()`.
   *
   * @example
   * ```ts
   * import { SecretValue } from "vael:config";
   * const s = new SecretValue("hunter2");
   * console.log(String(s), s.expose());
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export class SecretValue {
    /**
     * Create a branded secret from a scalar value.
     *
     * @example
     * ```ts
     * import { SecretValue } from "vael:config";
     * console.log(new SecretValue("x").expose());
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    constructor(value: string | number | boolean | null);
    /**
     * Explicitly reveal the secret text.
     *
     * @example
     * ```ts
     * import { loadConfigSync, mapSource } from "vael:config";
     * const cfg = loadConfigSync({ sources: [mapSource({ pw: "x" }, { name: "m", secretPaths: ["pw"] })] });
     * console.log(cfg.getSecret("pw").expose());
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    expose(): string;
    /**
     * Alias of `expose()`.
     *
     * @example
     * ```ts
     * import { SecretValue } from "vael:config";
     * console.log(new SecretValue("x").reveal());
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    reveal(): string;
    /**
     * Redacted string form.
     *
     * @example
     * ```ts
     * import { SecretValue } from "vael:config";
     * console.log(new SecretValue("x").toString());
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    toString(): "[REDACTED]";
    /**
     * Redacted JSON form.
     *
     * @example
     * ```ts
     * import { SecretValue } from "vael:config";
     * console.log(JSON.stringify(new SecretValue("x")));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    toJSON(): "[REDACTED]";
  }

  /** Context passed to a custom provider's `load`/`loadSync`. @since 0.0.0-alpha.19 */
  export interface ConfigProviderContext {
    /** Provider name. @since 0.0.0-alpha.19 */
    readonly name: string;
    /** Zero-based position in the sources array. @since 0.0.0-alpha.19 */
    readonly index: number;
    /** Alias of `index`. @since 0.0.0-alpha.19 */
    readonly sourceIndex: number;
  }

  /**
   * A community custom configuration provider.
   *
   * @since 0.0.0-alpha.19
   */
  export interface ConfigProvider {
    /** Unique, non-empty provider name. @since 0.0.0-alpha.19 */
    readonly name: string;
    /**
     * Async load used by `loadConfig`.
     *
     * @example
     * ```ts
     * import { loadConfig } from "vael:config";
     * const cfg = await loadConfig({ sources: [{ name: "p", load: async () => ({ a: 1 }) }] });
     * console.log(cfg.require("a"));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    load?(ctx: ConfigProviderContext): Record<string, unknown> | Promise<Record<string, unknown>>;
    /**
     * Synchronous load used by `loadConfigSync` (and by `loadConfig`).
     *
     * @example
     * ```ts
     * import { loadConfigSync } from "vael:config";
     * const cfg = loadConfigSync({ sources: [{ name: "p", loadSync: () => ({ a: 1 }) }] });
     * console.log(cfg.require("a"));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    loadSync?(ctx: ConfigProviderContext): Record<string, unknown>;
    /** Dot paths (or `prefix.*` patterns) from this provider to mark secret. @since 0.0.0-alpha.19 */
    readonly secretPaths?: readonly string[];
    /** When true, a failing provider contributes an empty source. @since 0.0.0-alpha.19 */
    readonly optional?: boolean;
  }

  /** Common security options shared by source helpers. @since 0.0.0-alpha.19 */
  export interface SourceSecurityOptions {
    /** Mark every leaf from this source as secret. @since 0.0.0-alpha.19 */
    readonly secret?: boolean;
    /** Dot paths (or `prefix.*` patterns) to mark secret. @since 0.0.0-alpha.19 */
    readonly secretPaths?: readonly string[];
  }

  /** Options for `mapSource`. @since 0.0.0-alpha.19 */
  export interface MapSourceOptions extends SourceSecurityOptions {
    /** Source name (default `"map"`). @since 0.0.0-alpha.19 */
    readonly name?: string;
  }

  /** Options for `envSource`. @since 0.0.0-alpha.19 */
  export interface EnvSourceOptions extends SourceSecurityOptions {
    /** Source name (default `"env"`). @since 0.0.0-alpha.19 */
    readonly name?: string;
    /** Only variables starting with this prefix (removed before mapping). @since 0.0.0-alpha.19 */
    readonly prefix?: string;
    /** Key separator splitting variables into nested maps. @since 0.0.0-alpha.19 */
    readonly separator?: string;
    /** Keep the whole remainder as one literal key. @since 0.0.0-alpha.19 */
    readonly flat?: boolean;
    /** Case policy for key components. @since 0.0.0-alpha.19 */
    readonly case?: "preserve" | "lower" | "upper";
    /** Explicit variables; defaults to the host environment (Cargo feature `config-env`). @since 0.0.0-alpha.19 */
    readonly vars?: Record<string, string>;
    /** Allowlist of original variable names. @since 0.0.0-alpha.19 */
    readonly allow?: readonly string[];
    /** Alias of `allow`. @since 0.0.0-alpha.19 */
    readonly allowlist?: readonly string[];
  }

  /** Options for file-backed sources. @since 0.0.0-alpha.19 */
  export interface FileSourceOptions extends SourceSecurityOptions {
    /** Source name. @since 0.0.0-alpha.19 */
    readonly name?: string;
    /** File path (Cargo feature per format, e.g. `config-json`). @since 0.0.0-alpha.19 */
    readonly path: string;
    /** Missing file becomes an empty source when true. @since 0.0.0-alpha.19 */
    readonly optional?: boolean;
    /** Per-source byte ceiling (default 4 MiB, max 16 MiB). @since 0.0.0-alpha.19 */
    readonly maxBytes?: number;
  }

  /** Options for `dotenvSource`. @since 0.0.0-alpha.19 */
  export interface DotenvSourceOptions extends FileSourceOptions {
    /** Strip this prefix from keys. @since 0.0.0-alpha.19 */
    readonly prefix?: string;
    /** Key separator. @since 0.0.0-alpha.19 */
    readonly separator?: string;
    /** Keep keys flat. @since 0.0.0-alpha.19 */
    readonly flat?: boolean;
    /** Explicit interpolation environment; defaults to the host environment. @since 0.0.0-alpha.19 */
    readonly env?: Record<string, string>;
    /** Alias of `env`. @since 0.0.0-alpha.19 */
    readonly vars?: Record<string, string>;
  }

  /** A built-in source descriptor or a custom provider. @since 0.0.0-alpha.19 */
  export type ConfigSource =
    | ReturnType<typeof mapSource>
    | ReturnType<typeof envSource>
    | ReturnType<typeof dotenvSource>
    | ReturnType<typeof jsonSource>
    | ReturnType<typeof jsoncSource>
    | ReturnType<typeof tomlSource>
    | ReturnType<typeof yamlSource>
    | ConfigProvider
    | import("vael:config/keepass").KeepassSourceDescriptor;

  /** Options for `loadConfig` / `loadConfigSync`. @since 0.0.0-alpha.19 */
  export interface LoadConfigOptions {
    /** Sources in ascending precedence (later wins). @since 0.0.0-alpha.19 */
    readonly sources: readonly ConfigSource[];
    /** Dot paths (or `prefix.*` patterns) across all sources to mark secret. @since 0.0.0-alpha.19 */
    readonly secretPaths?: readonly string[];
    /** Standard Schema v1 validator applied to the snapshot. @since 0.0.0-alpha.19 */
    readonly schema?: StandardSchemaV1<unknown, unknown> | ((value: Record<string, unknown>) => unknown);
  }

  /** Minimal Standard Schema v1 shape (Zod, Valibot, ArkType, …). @since 0.0.0-alpha.19 */
  export interface StandardSchemaV1<Input = unknown, Output = Input> {
    readonly "~standard": {
      readonly version: 1;
      readonly vendor: string;
      validate(value: unknown):
        | { readonly value: Output }
        | { readonly issues: readonly { readonly message: string; readonly path?: readonly (string | number | { readonly key: string | number })[] }[] };
    };
  }

  /** One layer of an `explain()` trace. @since 0.0.0-alpha.19 */
  export interface ConfigLayerTrace {
    /** Source name. @since 0.0.0-alpha.19 */
    readonly source: string;
    /** Alias of `source`. @since 0.0.0-alpha.19 */
    readonly name: string;
    /** Zero-based source position. @since 0.0.0-alpha.19 */
    readonly sourceIndex: number;
    /** Alias of `sourceIndex`. @since 0.0.0-alpha.19 */
    readonly index: number;
    /** Whether this layer provides the winning value. @since 0.0.0-alpha.19 */
    readonly active: boolean;
    /** Whether this layer's value is secret (preview is redacted). @since 0.0.0-alpha.19 */
    readonly secret: boolean;
    /** Value type name. @since 0.0.0-alpha.19 */
    readonly valueType: string;
    /** Redacted preview; never a secret value. @since 0.0.0-alpha.19 */
    readonly preview?: string;
  }

  /** Provenance explanation for one dot path. @since 0.0.0-alpha.19 */
  export interface KeyExplanation {
    /** Queried path. @since 0.0.0-alpha.19 */
    readonly path: string;
    /** Whether the path exists in the merged snapshot. @since 0.0.0-alpha.19 */
    readonly exists: boolean;
    /** Winning source name. @since 0.0.0-alpha.19 */
    readonly origin?: string;
    /** Whether the winning value is secret. @since 0.0.0-alpha.19 */
    readonly secret: boolean;
    /** Merged value type, when present. @since 0.0.0-alpha.19 */
    readonly valueType?: string;
    /** Per-source layers in precedence order. @since 0.0.0-alpha.19 */
    readonly layers: readonly ConfigLayerTrace[];
  }

  /**
   * Immutable, frozen configuration snapshot.
   *
   * @example
   * ```ts
   * import { loadConfigSync, mapSource } from "vael:config";
   * const cfg = loadConfigSync({ sources: [mapSource({ a: 1 })] });
   * console.log(cfg.has("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export class ConfigSnapshot {
    /**
     * Read a dot path, returning `fallback` (or `undefined`) when absent.
     *
     * @example
     * ```ts
     * import { loadConfigSync, mapSource } from "vael:config";
     * const cfg = loadConfigSync({ sources: [mapSource({ a: 1 })] });
     * console.log(cfg.get("a"), cfg.get("missing", 0));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    get(path: string, fallback?: unknown): unknown;
    /**
     * Read a dot path, throwing `VAEL_CONFIG_NOT_FOUND` when absent.
     *
     * @example
     * ```ts
     * import { loadConfigSync, mapSource } from "vael:config";
     * const cfg = loadConfigSync({ sources: [mapSource({ a: 1 })] });
     * console.log(cfg.require("a"));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    require(path: string): unknown;
    /**
     * Whether the dot path exists.
     *
     * @example
     * ```ts
     * import { loadConfigSync, mapSource } from "vael:config";
     * const cfg = loadConfigSync({ sources: [mapSource({ a: 1 })] });
     * console.log(cfg.has("a"));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    has(path: string): boolean;
    /**
     * Strict string read; secret paths throw `VAEL_CONFIG_TYPE_ERROR`.
     *
     * @example
     * ```ts
     * import { loadConfigSync, mapSource } from "vael:config";
     * const cfg = loadConfigSync({ sources: [mapSource({ host: "localhost" })] });
     * console.log(cfg.getString("host"));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    getString(path: string): string;
    /**
     * Strict number read.
     *
     * @example
     * ```ts
     * import { loadConfigSync, mapSource } from "vael:config";
     * const cfg = loadConfigSync({ sources: [mapSource({ port: 8080 })] });
     * console.log(cfg.getNumber("port"));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    getNumber(path: string): number;
    /**
     * Strict boolean read.
     *
     * @example
     * ```ts
     * import { loadConfigSync, mapSource } from "vael:config";
     * const cfg = loadConfigSync({ sources: [mapSource({ debug: true })] });
     * console.log(cfg.getBoolean("debug"));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    getBoolean(path: string): boolean;
    /**
     * Alias of `getBoolean`.
     *
     * @example
     * ```ts
     * import { loadConfigSync, mapSource } from "vael:config";
     * const cfg = loadConfigSync({ sources: [mapSource({ debug: true })] });
     * console.log(cfg.getBool("debug"));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    getBool(path: string): boolean;
    /**
     * Read any scalar leaf as a branded `SecretValue`.
     *
     * @example
     * ```ts
     * import { loadConfigSync, mapSource } from "vael:config";
     * const cfg = loadConfigSync({ sources: [mapSource({ pw: "x" }, { name: "m", secretPaths: ["pw"] })] });
     * console.log(cfg.getSecret("pw").expose());
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    getSecret(path: string): SecretValue;
    /**
     * Top-level keys, or keys under `prefix`.
     *
     * @example
     * ```ts
     * import { loadConfigSync, mapSource } from "vael:config";
     * const cfg = loadConfigSync({ sources: [mapSource({ a: 1 })] });
     * console.log(cfg.keys());
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    keys(prefix?: string): string[];
    /**
     * Deep-frozen plain object with secrets replaced by `"[REDACTED]"`.
     *
     * @example
     * ```ts
     * import { loadConfigSync, mapSource } from "vael:config";
     * const cfg = loadConfigSync({ sources: [mapSource({ a: 1 })] });
     * console.log(cfg.toObject());
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    toObject(): Record<string, unknown>;
    /**
     * Redacted JSON-safe snapshot (same as `toObject()`).
     *
     * @example
     * ```ts
     * import { loadConfigSync, mapSource } from "vael:config";
     * const cfg = loadConfigSync({ sources: [mapSource({ a: 1 })] });
     * console.log(JSON.stringify(cfg.toJSON()));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    toJSON(): Record<string, unknown>;
    /**
     * Provenance for a dot path; never exposes secret values.
     *
     * @example
     * ```ts
     * import { loadConfigSync, mapSource } from "vael:config";
     * const cfg = loadConfigSync({ sources: [mapSource({ a: 1 }, { name: "m" })] });
     * console.log(cfg.explain("a").origin);
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    explain(path: string): KeyExplanation;
    /**
     * Validate this snapshot with a Standard Schema v1 schema (or a
     * plain validator function), returning the validated value.
     *
     * @example
     * ```ts
     * import { loadConfigSync, mapSource } from "vael:config";
     * const cfg = loadConfigSync({ sources: [mapSource({ a: 1 })] });
     * const schema = { "~standard": { version: 1, vendor: "t", validate: (v) => ({ value: v }) } };
     * console.log(cfg.validate(schema));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    validate<T>(schema: StandardSchemaV1<unknown, T> | ((value: Record<string, unknown>) => T)): T;
  }

  /**
   * In-memory map source (always compiled in).
   *
   * @example
   * ```ts
   * import { loadConfigSync, mapSource } from "vael:config";
   * const cfg = loadConfigSync({ sources: [mapSource({ a: 1 })] });
   * console.log(cfg.require("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function mapSource(data: Record<string, unknown>, opts?: MapSourceOptions): { readonly kind: "map"; readonly name: string; readonly data: Record<string, unknown>; readonly secret?: boolean; readonly secretPaths?: readonly string[] };
  /**
   * Environment source (Cargo feature `config-env`).
   *
   * @example
   * ```ts
   * import { loadConfigSync, envSource } from "vael:config";
   * const cfg = loadConfigSync({ sources: [envSource({ prefix: "APP_", vars: { APP_NAME: "vael" } })] });
   * console.log(cfg.getString("NAME"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function envSource(opts?: EnvSourceOptions): { readonly kind: "env"; readonly name: string };
  /**
   * Dotenv file source (Cargo feature `config-dotenv`).
   *
   * @example
   * ```ts
   * import { loadConfigSync, dotenvSource } from "vael:config";
   * const cfg = loadConfigSync({ sources: [dotenvSource({ path: ".env", optional: true })] });
   * console.log(cfg.has("NAME"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function dotenvSource(opts: DotenvSourceOptions): { readonly kind: "dotenv"; readonly name: string; readonly path: string };
  /**
   * JSON file source (Cargo feature `config-json`).
   *
   * @example
   * ```ts
   * import { loadConfigSync, jsonSource } from "vael:config";
   * const cfg = loadConfigSync({ sources: [jsonSource({ path: "config.json", optional: true })] });
   * console.log(cfg.has("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function jsonSource(opts: FileSourceOptions | string): { readonly kind: "json"; readonly name: string; readonly path: string };
  /**
   * JSONC file source (Cargo feature `config-jsonc`).
   *
   * @example
   * ```ts
   * import { loadConfigSync, jsoncSource } from "vael:config";
   * const cfg = loadConfigSync({ sources: [jsoncSource({ path: "config.jsonc", optional: true })] });
   * console.log(cfg.has("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function jsoncSource(opts: FileSourceOptions | string): { readonly kind: "jsonc"; readonly name: string; readonly path: string };
  /**
   * TOML file source (Cargo feature `config-toml`).
   *
   * @example
   * ```ts
   * import { loadConfigSync, tomlSource } from "vael:config";
   * const cfg = loadConfigSync({ sources: [tomlSource({ path: "config.toml", optional: true })] });
   * console.log(cfg.has("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function tomlSource(opts: FileSourceOptions | string): { readonly kind: "toml"; readonly name: string; readonly path: string };
  /**
   * YAML file source (Cargo feature `config-yaml`).
   *
   * @example
   * ```ts
   * import { loadConfigSync, yamlSource } from "vael:config";
   * const cfg = loadConfigSync({ sources: [yamlSource({ path: "config.yaml", optional: true })] });
   * console.log(cfg.has("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function yamlSource(opts: FileSourceOptions | string): { readonly kind: "yaml"; readonly name: string; readonly path: string };
  /**
   * Validate and freeze a custom provider spec.
   *
   * @example
   * ```ts
   * import { defineProvider, loadConfigSync } from "vael:config";
   * const p = defineProvider({ name: "mine", loadSync: () => ({ a: 1 }) });
   * console.log(loadConfigSync({ sources: [p] }).require("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function defineProvider(spec: ConfigProvider): ConfigProvider;
  /**
   * Asynchronously load layered sources into a snapshot. Supports async
   * and sync custom providers.
   *
   * @example
   * ```ts
   * import { loadConfig, mapSource } from "vael:config";
   * const cfg = await loadConfig({ sources: [mapSource({ a: 1 })] });
   * console.log(cfg.require("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function loadConfig(options: LoadConfigOptions | readonly ConfigSource[]): Promise<ConfigSnapshot>;
  /**
   * Synchronously load layered sources. Throws
   * `VAEL_CONFIG_ASYNC_PROVIDER` when a custom provider only implements
   * async `load`.
   *
   * @example
   * ```ts
   * import { loadConfigSync, mapSource } from "vael:config";
   * const cfg = loadConfigSync({ sources: [mapSource({ a: 1 })] });
   * console.log(cfg.require("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function loadConfigSync(options: LoadConfigOptions | readonly ConfigSource[]): ConfigSnapshot;
}
