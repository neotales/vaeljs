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
 * Available in `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`), including
 * the per-provider subpaths `vael:config/json`, `vael:config/jsonc`,
 * `vael:config/toml`, `vael:config/yaml`, `vael:config/dotenv`,
 * `vael:config/env`, `vael:config/map`, and `vael:config/keepass`.
 *
 * Reload/watch support is a post-alpha.19 follow-up; snapshots are
 * immutable once built.
 *
 * @example
 * ```ts
 * import { createBuilder, jsonFile, dotenvFile, env } from "vael:config";
 *
 * const cfg = createBuilder()
 *   .add(jsonFile({ path: "./path/to/config.json" }))
 *   .add(dotenvFile("./path/to/.env", true))
 *   .add(env("APP_"))
 *   .buildSync();
 * console.log(cfg.get("server.tls.cert"));
 * console.log(cfg.get("servers.0.host"), cfg.tryNumber("servers.0.port", 8080));
 * console.log(cfg.tryGet("app.env", () => "production"));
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
   * A fallback for a `try*` read: a plain value, or a lazy factory that
   * is invoked only when the requested key is absent.
   *
   * @example
   * ```ts
   * import { buildConfigSync, map } from "vael:config";
   * const cfg = buildConfigSync([map({ a: 1 })]);
   * console.log(cfg.tryGet("missing", () => "fallback"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export type ConfigFallback<T> = T | (() => T);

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
     * import { buildConfigSync, map } from "vael:config";
     * const cfg = buildConfigSync([map({ values: { pw: "x" }, name: "m", secretPaths: ["pw"] })]);
     * console.log(cfg.getSecret("pw")?.expose());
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
     * Async load used by `buildConfig`.
     *
     * @example
     * ```ts
     * import { buildConfig } from "vael:config";
     * const cfg = await buildConfig({ sources: [{ name: "p", load: async () => ({ a: 1 }) }] });
     * console.log(cfg.require("a"));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    load?(ctx: ConfigProviderContext): Record<string, unknown> | Promise<Record<string, unknown>>;
    /**
     * Synchronous load used by `buildConfigSync` (and by `buildConfig`).
     *
     * @example
     * ```ts
     * import { buildConfigSync } from "vael:config";
     * const cfg = buildConfigSync({ sources: [{ name: "p", loadSync: () => ({ a: 1 }) }] });
     * console.log(cfg.require("a"));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    loadSync?(ctx: ConfigProviderContext): Record<string, unknown>;
    /** Dot paths (or `prefix.*` patterns) from this provider to mark secret. @since 0.0.0-alpha.19 */
    readonly secretPaths?: readonly (string | readonly string[])[];
    /** When true, a failing provider contributes an empty source. @since 0.0.0-alpha.19 */
    readonly optional?: boolean;
    /** Alias hooks accepted for parity with provider specs. @since 0.0.0-alpha.19 */
    readonly secret?: boolean;
  }

  /** Common security options shared by source helpers. @since 0.0.0-alpha.19 */
  export interface SourceSecurityOptions {
    /** Mark every leaf from this source as secret. @since 0.0.0-alpha.19 */
    readonly secret?: boolean;
    /** Dot paths (or `prefix.*` patterns) to mark secret. @since 0.0.0-alpha.19 */
    readonly secretPaths?: readonly (string | readonly string[])[];
  }

  /**
   * Options form of `map`: `map({ values, name?, secret?, secretPaths? })`.
   * Disambiguation: a one-argument plain object whose own keys are solely
   * from `{ values, name, secret, secretPaths }` with a plain-object
   * `values` is interpreted as `MapOptions`; otherwise it is raw data with
   * the default name `"map"`. To pass raw config data whose top-level key
   * is literally `"values"` (with no other non-option keys), pass
   * `map("my-name", { values: { ... } })` or
   * `map({ values: { values: { ... } } })`.
   *
   * @since 0.0.0-alpha.19
   */
  export interface MapOptions extends SourceSecurityOptions {
    /** Source name (default `"map"`). @since 0.0.0-alpha.19 */
    readonly name?: string;
    /** The configuration values. @since 0.0.0-alpha.19 */
    readonly values: Record<string, unknown>;
  }

  /** Options for `env`. @since 0.0.0-alpha.19 */
  export interface EnvOptions extends SourceSecurityOptions {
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

  /** Options for `dotenvFile`. @since 0.0.0-alpha.19 */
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
    /** Expand `${VAR}` references in values (default `true`). Conflicts with `noInterpolate`. @since 0.0.0-alpha.19 */
    readonly interpolate?: boolean;
    /** Disable `${VAR}` expansion entirely. Conflicts with `interpolate`. @since 0.0.0-alpha.19 */
    readonly noInterpolate?: boolean;
  }

  /** A built-in source descriptor or a custom provider. @since 0.0.0-alpha.19 */
  export type ConfigSource =
    | ReturnType<typeof map>
    | ReturnType<typeof env>
    | ReturnType<typeof dotenvFile>
    | ReturnType<typeof jsonFile>
    | ReturnType<typeof jsoncFile>
    | ReturnType<typeof tomlFile>
    | ReturnType<typeof yamlFile>
    | ConfigProvider
    | import("vael:config/keepass").KeepassSourceDescriptor;

  /** Options for `buildConfig` / `buildConfigSync`. @since 0.0.0-alpha.19 */
  export interface BuildConfigOptions {
    /** Sources in ascending precedence (later wins). @since 0.0.0-alpha.19 */
    readonly sources: readonly ConfigSource[];
    /** Dot paths (or `prefix.*` patterns) across all sources to mark secret. @since 0.0.0-alpha.19 */
    readonly secretPaths?: readonly (string | readonly string[])[];
    /** Standard Schema v1 validator applied to the snapshot. @since 0.0.0-alpha.19 */
    readonly schema?: StandardSchemaV1<unknown, unknown> | ((value: Record<string, unknown>) => unknown);
    /** Default per-source byte ceiling applied to file sources lacking one. @since 0.0.0-alpha.19 */
    readonly maxBytes?: number;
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
    /** Winning source index, when present. @since 0.0.0-alpha.19 */
    readonly originIndex?: number;
    /** Whether the winning value is secret. @since 0.0.0-alpha.19 */
    readonly secret: boolean;
    /** Merged value type, when present. @since 0.0.0-alpha.19 */
    readonly valueType?: string;
    /** Per-source layers in precedence order. @since 0.0.0-alpha.19 */
    readonly layers: readonly ConfigLayerTrace[];
  }

  /**
   * A prefixed view of a snapshot subtree, returned by `child(prefix)`.
   * All reads are relative to the prefix; secrecy and provenance are
   * inherited from the parent snapshot. The prefix may name a map or an
   * array element (for example `"servers.0"`), and relative paths may
   * descend through arrays by canonical index segments.
   *
   * @since 0.0.0-alpha.19
   */
  export interface ConfigSnapshotChild {
    /**
     * Strict string read of kind `"string"` or `"datetime"`. Returns
     * `undefined` when absent; throws `VAEL_CONFIG_TYPE_ERROR` when the
     * key is present with the wrong type or is secret.
     *
     * @example
     * ```ts
     * cfg.child("server").get("host");
     * cfg.child("first").get("0.childOfFirst");
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    get(path: string): string | undefined;
    /**
     * Strict string read with a fallback used only when absent.
     *
     * @example
     * ```ts
     * cfg.child("server").tryGet("host", () => "localhost");
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    tryGet(path: string, fallback: ConfigFallback<string>): string;
    /**
     * Raw materialized value (secret leaves as `SecretValue`), or
     * `undefined` when absent.
     *
     * @example
     * ```ts
     * cfg.child("server").getValue("tls");
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    getValue(path: string): unknown;
    /**
     * Raw materialized value when present, otherwise the fallback.
     *
     * @example
     * ```ts
     * cfg.child("server").tryValue("tls", { enabled: false });
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    tryValue<T = unknown>(path: string, fallback: ConfigFallback<T>): unknown;
    /**
     * Read a relative dot path or throw `VAEL_CONFIG_NOT_FOUND`.
     *
     * @example
     * ```ts
     * cfg.child("server").require("host");
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    require(path: string): unknown;
    /**
     * Whether a relative dot path exists.
     *
     * @example
     * ```ts
     * cfg.child("server").has("host");
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    has(path: string): boolean;
    /**
     * Strict number read; `undefined` when absent.
     *
     * @example
     * ```ts
     * cfg.child("server").getNumber("port");
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    getNumber(path: string): number | undefined;
    /**
     * Strict number read with a fallback used only when absent.
     *
     * @example
     * ```ts
     * cfg.child("server").tryNumber("port", 8080);
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    tryNumber(path: string, fallback: ConfigFallback<number>): number;
    /**
     * Strict bigint read; `undefined` when absent.
     *
     * @example
     * ```ts
     * cfg.child("server").getBigInt("port");
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    getBigInt(path: string): bigint | undefined;
    /**
     * Strict bigint read with a fallback used only when absent.
     *
     * @example
     * ```ts
     * cfg.child("server").tryBigInt("port", 8080n);
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    tryBigInt(path: string, fallback: ConfigFallback<bigint>): bigint;
    /**
     * Strict boolean read; `undefined` when absent.
     *
     * @example
     * ```ts
     * cfg.child("server").getBoolean("enabled");
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    getBoolean(path: string): boolean | undefined;
    /**
     * Strict boolean read with a fallback used only when absent.
     *
     * @example
     * ```ts
     * cfg.child("server").tryBoolean("enabled", false);
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    tryBoolean(path: string, fallback: ConfigFallback<boolean>): boolean;
    /**
     * Read a relative path as a branded `SecretValue`;
     * `undefined` when absent.
     *
     * @example
     * ```ts
     * cfg.child("server").getSecret("password")?.expose();
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    getSecret(path: string): SecretValue | undefined;
    /**
     * Secret read with a branded fallback used only when absent.
     *
     * @example
     * ```ts
     * import { SecretValue } from "vael:config";
     * cfg.child("server").trySecret("password", new SecretValue("changeme"));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    trySecret(path: string, fallback: ConfigFallback<SecretValue>): SecretValue;
    /**
     * Keys under a relative prefix (or this child).
     *
     * @example
     * ```ts
     * cfg.child("server").keys();
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    keys(prefix?: string): string[];
    /**
     * Winning source name for a relative path, when present.
     *
     * @example
     * ```ts
     * cfg.child("server").origin("host");
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    origin(path: string): string | undefined;
    /**
     * Provenance for a relative path.
     *
     * @example
     * ```ts
     * cfg.child("server").explain("host").origin;
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    explain(path: string): KeyExplanation;
    /**
     * Deeper prefixed view.
     *
     * @example
     * ```ts
     * cfg.child("server").child("tls").get("cert");
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    child(path: string): ConfigSnapshotChild;
    /**
     * Redacted plain object (or array) for this subtree.
     *
     * @example
     * ```ts
     * cfg.child("server").toObject();
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    toObject(): Record<string, unknown>;
    /**
     * Redacted JSON-safe subtree (same as `toObject()`).
     *
     * @example
     * ```ts
     * JSON.stringify(cfg.child("server").toJSON());
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    toJSON(): Record<string, unknown>;
    /**
     * Validate this subtree with a Standard Schema v1 schema.
     *
     * @example
     * ```ts
     * cfg.child("server").validate(schema);
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    validate<T>(schema: StandardSchemaV1<unknown, T> | ((value: Record<string, unknown>) => T)): T;
    /**
     * Safe redacted string form; never exposes secret values.
     *
     * @example
     * ```ts
     * String(cfg.child("server"));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    toString(): string;
  }

  /**
   * Immutable, frozen configuration snapshot. Dot paths descend nested
   * maps (`first.second.third`) and arrays by canonical index segment
   * (`first.0.childOfFirst`, `matrix.0.1`); non-canonical segments such
   * as `"01"` or `"-1"` and out-of-range indices are absent.
   *
   * @example
   * ```ts
   * import { buildConfigSync, map } from "vael:config";
   * const cfg = buildConfigSync([map({ a: 1 })]);
   * console.log(cfg.has("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export class ConfigSnapshot {
    /**
     * Strict string read of kind `"string"` or `"datetime"`. Returns
     * `undefined` when the path is absent; throws
     * `VAEL_CONFIG_TYPE_ERROR` when present with the wrong type, and
     * when the value is secret (use `getSecret()`).
     *
     * @example
     * ```ts
     * import { buildConfigSync, map } from "vael:config";
     * const cfg = buildConfigSync([map({ server: { tls: { cert: "pem" } }, servers: [{ host: "a" }] })]);
     * console.log(cfg.get("server.tls.cert"), cfg.get("servers.0.host"), cfg.get("missing"));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    get(path: string): string | undefined;
    /**
     * Strict string read with a fallback evaluated only when absent.
     * A present key with the wrong type, or a secret key, throws
     * `VAEL_CONFIG_TYPE_ERROR` and never falls back.
     *
     * @example
     * ```ts
     * import { buildConfigSync, map } from "vael:config";
     * const cfg = buildConfigSync([map({ app: {} })]);
     * console.log(cfg.tryGet("app.env", () => "production"));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    tryGet(path: string, fallback: ConfigFallback<string>): string;
    /**
     * Raw materialized value (objects, arrays, and scalars; secret
     * leaves become `SecretValue`), or `undefined` when absent.
     *
     * @example
     * ```ts
     * import { buildConfigSync, map } from "vael:config";
     * const cfg = buildConfigSync([map({ servers: [{ host: "a" }] })]);
     * console.log(cfg.getValue("servers.0.host"), cfg.getValue("servers"));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    getValue(path: string): unknown;
    /**
     * Raw materialized value when present, otherwise the fallback.
     *
     * @example
     * ```ts
     * import { buildConfigSync, map } from "vael:config";
     * const cfg = buildConfigSync([map({ a: 1 })]);
     * console.log(cfg.tryValue("missing", () => ({ enabled: false })));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    tryValue<T = unknown>(path: string, fallback: ConfigFallback<T>): unknown;
    /**
     * Read a dot path, throwing `VAEL_CONFIG_NOT_FOUND` when absent.
     *
     * @example
     * ```ts
     * import { buildConfigSync, map } from "vael:config";
     * const cfg = buildConfigSync([map({ a: 1 })]);
     * console.log(cfg.require("a"));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    require(path: string): unknown;
    /**
     * Whether the dot path exists (including array index paths).
     *
     * @example
     * ```ts
     * import { buildConfigSync, map } from "vael:config";
     * const cfg = buildConfigSync([map({ servers: [{ host: "a" }] })]);
     * console.log(cfg.has("servers.0.host"), cfg.has("servers.01.host"), cfg.has("servers.9.host"));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    has(path: string): boolean;
    /**
     * Strict number read; `undefined` when absent. Integers outside the
     * safe JS range throw `VAEL_CONFIG_TYPE_ERROR` (use `getBigInt()`).
     *
     * @example
     * ```ts
     * import { buildConfigSync, map } from "vael:config";
     * const cfg = buildConfigSync([map({ servers: [{ port: 8080 }] })]);
     * console.log(cfg.getNumber("servers.0.port"));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    getNumber(path: string): number | undefined;
    /**
     * Strict number read with a fallback used only when absent.
     *
     * @example
     * ```ts
     * import { buildConfigSync, map } from "vael:config";
     * const cfg = buildConfigSync([map({ servers: [{ port: 8080 }] })]);
     * console.log(cfg.tryNumber("servers.0.port", 9090), cfg.tryNumber("servers.9.port", 8080));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    tryNumber(path: string, fallback: ConfigFallback<number>): number;
    /**
     * Strict bigint read for integer values, exact at any magnitude;
     * `undefined` when absent.
     *
     * @example
     * ```ts
     * import { buildConfigSync, map } from "vael:config";
     * const cfg = buildConfigSync([map({ big: 42n })]);
     * console.log(cfg.getBigInt("big"));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    getBigInt(path: string): bigint | undefined;
    /**
     * Strict bigint read with a fallback used only when absent.
     *
     * @example
     * ```ts
     * import { buildConfigSync, map } from "vael:config";
     * const cfg = buildConfigSync([map({ big: 42n })]);
     * console.log(cfg.tryBigInt("big", 0n), cfg.tryBigInt("missing", 7n));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    tryBigInt(path: string, fallback: ConfigFallback<bigint>): bigint;
    /**
     * Strict boolean read; `undefined` when absent.
     *
     * @example
     * ```ts
     * import { buildConfigSync, map } from "vael:config";
     * const cfg = buildConfigSync([map({ debug: true })]);
     * console.log(cfg.getBoolean("debug"));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    getBoolean(path: string): boolean | undefined;
    /**
     * Strict boolean read with a fallback used only when absent.
     *
     * @example
     * ```ts
     * import { buildConfigSync, map } from "vael:config";
     * const cfg = buildConfigSync([map({ debug: true })]);
     * console.log(cfg.tryBoolean("debug", false), cfg.tryBoolean("missing", true));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    tryBoolean(path: string, fallback: ConfigFallback<boolean>): boolean;
    /**
     * Read any scalar leaf as a branded `SecretValue`;
     * `undefined` when absent. Throws `VAEL_CONFIG_TYPE_ERROR` when the
     * present value is not a scalar.
     *
     * @example
     * ```ts
     * import { buildConfigSync, map } from "vael:config";
     * const cfg = buildConfigSync([map({ values: { pw: "x" }, name: "m", secretPaths: ["pw"] })]);
     * console.log(cfg.getSecret("pw")?.expose());
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    getSecret(path: string): SecretValue | undefined;
    /**
     * Secret read with a branded fallback used only when absent; the
     * resolved fallback must be a genuine `SecretValue`.
     *
     * @example
     * ```ts
     * import { buildConfigSync, map, SecretValue } from "vael:config";
     * const cfg = buildConfigSync([map({ pw: "x" })]);
     * console.log(cfg.trySecret("pw", new SecretValue("changeme")).expose());
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    trySecret(path: string, fallback: ConfigFallback<SecretValue>): SecretValue;
    /**
     * Top-level keys, or keys under `prefix`.
     *
     * @example
     * ```ts
     * import { buildConfigSync, map } from "vael:config";
     * const cfg = buildConfigSync([map({ a: 1 })]);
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
     * import { buildConfigSync, map } from "vael:config";
     * const cfg = buildConfigSync([map({ a: 1 })]);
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
     * import { buildConfigSync, map } from "vael:config";
     * const cfg = buildConfigSync([map({ a: 1 })]);
     * console.log(JSON.stringify(cfg.toJSON()));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    toJSON(): Record<string, unknown>;
    /**
     * Provenance for a dot path (including array index paths); never
     * exposes secret values.
     *
     * @example
     * ```ts
     * import { buildConfigSync, map } from "vael:config";
     * const cfg = buildConfigSync([map("m", { servers: [{ host: "a" }] })]);
     * console.log(cfg.explain("servers.0.host").origin);
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    explain(path: string): KeyExplanation;
    /**
     * Prefixed view of a subtree; all reads delegate with the prefix.
     * The prefix may be a map or an array element path.
     *
     * @example
     * ```ts
     * import { buildConfigSync, map } from "vael:config";
     * const cfg = buildConfigSync([map({ first: [{ childOfFirst: "x" }] })]);
     * console.log(cfg.child("first.0").get("childOfFirst"), cfg.child("first").get("0.childOfFirst"));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    child(prefix: string): ConfigSnapshotChild;
    /**
     * Winning source name for a dot path in the merged tree, or
     * `undefined` when the path does not exist (including when an
     * ancestor replacement shadows it).
     *
     * @example
     * ```ts
     * import { buildConfigSync, map } from "vael:config";
     * const cfg = buildConfigSync([map({ values: { a: 1 }, name: "base" })]);
     * console.log(cfg.origin("a"));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    origin(path: string): string | undefined;
    /**
     * Validate this snapshot with a Standard Schema v1 schema (or a
     * plain validator function), returning the validated value.
     *
     * @example
     * ```ts
     * import { buildConfigSync, map } from "vael:config";
     * const cfg = buildConfigSync([map({ a: 1 })]);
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
   * Overloads: `map(values)`, `map({ name?, values, secret?, secretPaths? })`,
   * and `map(name, values)`. Disambiguation: a one-argument plain object
   * whose own keys are solely from `{ values, name, secret, secretPaths }`
   * with a plain-object `values` is interpreted as `MapOptions`; otherwise
   * it is raw data with the default name `"map"`. To pass raw config data
   * whose top-level key is literally `"values"` (with no other non-option
   * keys), pass `map("my-name", { values: { ... } })` or
   * `map({ values: { values: { ... } } })`.
   *
   * @example
   * ```ts
   * import { buildConfigSync, map } from "vael:config";
   * const cfg = buildConfigSync([map({ server: { port: 8080 } })]);
   * console.log(cfg.getNumber("server.port"));
   * const named = buildConfigSync([map("defaults", { server: { port: 8080 } })]);
   * const opts = buildConfigSync([map({ values: { pw: "x" }, name: "m", secretPaths: ["pw"] })]);
   * console.log(named.getNumber("server.port"), opts.getSecret("pw")?.expose());
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function map(values: Record<string, unknown>): { readonly kind: "map"; readonly name: string; readonly data: Record<string, unknown>; readonly secret?: boolean; readonly secretPaths?: readonly (string | readonly string[])[] };
  /**
   * In-memory map source from a `MapOptions` object.
   *
   * @example
   * ```ts
   * import { buildConfigSync, map } from "vael:config";
   * const cfg = buildConfigSync([map({ values: { pw: "x" }, name: "m", secretPaths: ["pw"] })]);
   * console.log(cfg.getSecret("pw")?.expose());
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function map(options: MapOptions): { readonly kind: "map"; readonly name: string; readonly data: Record<string, unknown>; readonly secret?: boolean; readonly secretPaths?: readonly (string | readonly string[])[] };
  /**
   * In-memory map source with an explicit name.
   *
   * @example
   * ```ts
   * import { buildConfigSync, map } from "vael:config";
   * const cfg = buildConfigSync([map("defaults", { a: 1 })]);
   * console.log(cfg.getNumber("a"), cfg.origin("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function map(name: string, values: Record<string, unknown>): { readonly kind: "map"; readonly name: string; readonly data: Record<string, unknown>; readonly secret?: boolean; readonly secretPaths?: readonly (string | readonly string[])[] };
  /**
   * Environment source with no arguments (host environment).
   *
   * @example
   * ```ts
   * import { buildConfigSync, env } from "vael:config";
   * const cfg = buildConfigSync([env()]);
   * console.log(cfg.has("HOME"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function env(): { readonly kind: "env"; readonly name: string };
  /**
   * Environment source restricted to a prefix.
   *
   * @example
   * ```ts
   * import { buildConfigSync, env } from "vael:config";
   * const cfg = buildConfigSync([env({ prefix: "APP_", vars: { APP_NAME: "vael" } }), env("APP_")]);
   * console.log(cfg.get("NAME"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function env(prefix: string): { readonly kind: "env"; readonly name: string };
  /**
   * Environment source with an explicit name and prefix.
   *
   * @example
   * ```ts
   * import { buildConfigSync, env } from "vael:config";
   * const cfg = buildConfigSync([env("mine", "APP_")]);
   * console.log(cfg.origin("NAME"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function env(name: string, prefix: string): { readonly kind: "env"; readonly name: string };
  /**
   * Environment source (Cargo feature `config-env`).
   *
   * @example
   * ```ts
   * import { buildConfigSync, env } from "vael:config";
   * const cfg = buildConfigSync([env({ prefix: "APP_", vars: { APP_NAME: "vael" } })]);
   * console.log(cfg.get("NAME"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function env(options: EnvOptions): { readonly kind: "env"; readonly name: string };
  /**
   * Dotenv file source (Cargo feature `config-dotenv`).
   *
   * @example
   * ```ts
   * import { buildConfigSync, dotenvFile } from "vael:config";
   * const cfg = buildConfigSync([dotenvFile({ path: ".env", optional: true }), dotenvFile(".env", true), dotenvFile("mine", ".env", true)]);
   * console.log(cfg.has("NAME"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function dotenvFile(options: DotenvSourceOptions): { readonly kind: "dotenv"; readonly name: string; readonly path: string };
  /**
   * Dotenv file source by path.
   *
   * @example
   * ```ts
   * import { buildConfigSync, dotenvFile } from "vael:config";
   * const cfg = buildConfigSync([dotenvFile(".env", true)]);
   * console.log(cfg.has("NAME"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function dotenvFile(path: string, optional?: boolean): { readonly kind: "dotenv"; readonly name: string; readonly path: string };
  /**
   * Dotenv file source with an explicit name.
   *
   * @example
   * ```ts
   * import { buildConfigSync, dotenvFile } from "vael:config";
   * const cfg = buildConfigSync([dotenvFile("mine", ".env", true)]);
   * console.log(cfg.origin("NAME"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function dotenvFile(name: string, path: string, optional?: boolean): { readonly kind: "dotenv"; readonly name: string; readonly path: string };
  /**
   * JSON file source (Cargo feature `config-json`).
   *
   * @example
   * ```ts
   * import { buildConfigSync, jsonFile } from "vael:config";
   * const cfg = buildConfigSync([jsonFile({ path: "config.json", optional: true }), jsonFile("config.json", true), jsonFile("mine", "config.json", true)]);
   * console.log(cfg.has("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function jsonFile(options: FileSourceOptions): { readonly kind: "json"; readonly name: string; readonly path: string };
  /**
   * JSON file source by path.
   *
   * @example
   * ```ts
   * import { buildConfigSync, jsonFile } from "vael:config";
   * const cfg = buildConfigSync([jsonFile("config.json", true)]);
   * console.log(cfg.has("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function jsonFile(path: string, optional?: boolean): { readonly kind: "json"; readonly name: string; readonly path: string };
  /**
   * JSON file source with an explicit name.
   *
   * @example
   * ```ts
   * import { buildConfigSync, jsonFile } from "vael:config";
   * const cfg = buildConfigSync([jsonFile("mine", "config.json", true)]);
   * console.log(cfg.origin("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function jsonFile(name: string, path: string, optional?: boolean): { readonly kind: "json"; readonly name: string; readonly path: string };
  /**
   * JSONC file source (Cargo feature `config-jsonc`).
   *
   * @example
   * ```ts
   * import { buildConfigSync, jsoncFile } from "vael:config";
   * const cfg = buildConfigSync([jsoncFile({ path: "config.jsonc", optional: true }), jsoncFile("config.jsonc", true), jsoncFile("mine", "config.jsonc", true)]);
   * console.log(cfg.has("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function jsoncFile(options: FileSourceOptions): { readonly kind: "jsonc"; readonly name: string; readonly path: string };
  /**
   * JSONC file source by path.
   *
   * @example
   * ```ts
   * import { buildConfigSync, jsoncFile } from "vael:config";
   * const cfg = buildConfigSync([jsoncFile("config.jsonc", true)]);
   * console.log(cfg.has("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function jsoncFile(path: string, optional?: boolean): { readonly kind: "jsonc"; readonly name: string; readonly path: string };
  /**
   * JSONC file source with an explicit name.
   *
   * @example
   * ```ts
   * import { buildConfigSync, jsoncFile } from "vael:config";
   * const cfg = buildConfigSync([jsoncFile("mine", "config.jsonc", true)]);
   * console.log(cfg.origin("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function jsoncFile(name: string, path: string, optional?: boolean): { readonly kind: "jsonc"; readonly name: string; readonly path: string };
  /**
   * TOML file source (Cargo feature `config-toml`).
   *
   * @example
   * ```ts
   * import { buildConfigSync, tomlFile } from "vael:config";
   * const cfg = buildConfigSync([tomlFile({ path: "config.toml", optional: true }), tomlFile("config.toml", true), tomlFile("mine", "config.toml", true)]);
   * console.log(cfg.has("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function tomlFile(options: FileSourceOptions): { readonly kind: "toml"; readonly name: string; readonly path: string };
  /**
   * TOML file source by path.
   *
   * @example
   * ```ts
   * import { buildConfigSync, tomlFile } from "vael:config";
   * const cfg = buildConfigSync([tomlFile("config.toml", true)]);
   * console.log(cfg.has("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function tomlFile(path: string, optional?: boolean): { readonly kind: "toml"; readonly name: string; readonly path: string };
  /**
   * TOML file source with an explicit name.
   *
   * @example
   * ```ts
   * import { buildConfigSync, tomlFile } from "vael:config";
   * const cfg = buildConfigSync([tomlFile("mine", "config.toml", true)]);
   * console.log(cfg.origin("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function tomlFile(name: string, path: string, optional?: boolean): { readonly kind: "toml"; readonly name: string; readonly path: string };
  /**
   * YAML file source (Cargo feature `config-yaml`).
   *
   * @example
   * ```ts
   * import { buildConfigSync, yamlFile } from "vael:config";
   * const cfg = buildConfigSync([yamlFile({ path: "config.yaml", optional: true }), yamlFile("config.yaml", true), yamlFile("mine", "config.yaml", true)]);
   * console.log(cfg.has("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function yamlFile(options: FileSourceOptions): { readonly kind: "yaml"; readonly name: string; readonly path: string };
  /**
   * YAML file source by path.
   *
   * @example
   * ```ts
   * import { buildConfigSync, yamlFile } from "vael:config";
   * const cfg = buildConfigSync([yamlFile("config.yaml", true)]);
   * console.log(cfg.has("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function yamlFile(path: string, optional?: boolean): { readonly kind: "yaml"; readonly name: string; readonly path: string };
  /**
   * YAML file source with an explicit name.
   *
   * @example
   * ```ts
   * import { buildConfigSync, yamlFile } from "vael:config";
   * const cfg = buildConfigSync([yamlFile("mine", "config.yaml", true)]);
   * console.log(cfg.origin("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function yamlFile(name: string, path: string, optional?: boolean): { readonly kind: "yaml"; readonly name: string; readonly path: string };
  /**
   * Validate and freeze a custom provider spec.
   *
   * @example
   * ```ts
   * import { defineProvider, buildConfigSync } from "vael:config";
   * const p = defineProvider({ name: "mine", loadSync: () => ({ a: 1 }) });
   * console.log(buildConfigSync({ sources: [p] }).require("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function defineProvider(spec: ConfigProvider): ConfigProvider;
  /**
   * Asynchronously build layered sources into a snapshot. Accepts a
   * sources array directly, or a `BuildConfigOptions` object. Supports
   * async and sync custom providers.
   *
   * @example
   * ```ts
   * import { buildConfig, jsonFile, map } from "vael:config";
   * const cfg = await buildConfig([jsonFile({ path: "./path/to/config.json" }), map({ a: 1 })]);
   * console.log(cfg.require("a"));
   * const cfg2 = await buildConfig({ sources: [map({ a: 1 })] });
   * console.log(cfg2.require("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function buildConfig(options: BuildConfigOptions | readonly ConfigSource[]): Promise<ConfigSnapshot>;
  /**
   * Synchronously build layered sources. Throws
   * `VAEL_CONFIG_ASYNC_PROVIDER` when a custom provider only implements
   * async `load`.
   *
   * @example
   * ```ts
   * import { buildConfigSync, jsonFile, map } from "vael:config";
   * const cfg = buildConfigSync([jsonFile({ path: "./path/to/config.json", optional: true }), map({ a: 1 })]);
   * console.log(cfg.require("a"));
   * const cfg2 = buildConfigSync({ sources: [map({ a: 1 })] });
   * console.log(cfg2.require("a"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function buildConfigSync(options: BuildConfigOptions | readonly ConfigSource[]): ConfigSnapshot;
  /**
   * Fluent builder for layered configuration builds.
   *
   * @example
   * ```ts
   * import { createBuilder } from "vael:config";
   * const cfg = createBuilder()
   *   .addMap({ server: { port: 8080 } },)
   *   .buildSync();
   * console.log(cfg.require("server.port"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export class ConfigBuilder {
    /**
     * Add an already-built source descriptor or custom provider.
     *
     * @example
     * ```ts
     * createBuilder().add(map({ a: 1 }));
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    add(source: ConfigSource): this;
    /**
     * Add an in-memory map source from raw values.
     *
     * @example
     * ```ts
     * createBuilder().addMap({ a: 1 });
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    addMap(values: Record<string, unknown>): this;
    /**
     * Add an in-memory map source from `MapOptions`.
     *
     * @example
     * ```ts
     * createBuilder().addMap({ values: { pw: "x" }, name: "m", secretPaths: ["pw"] });
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    addMap(options: MapOptions): this;
    /**
     * Add an in-memory map source with an explicit name.
     *
     * @example
     * ```ts
     * createBuilder().addMap("defaults", { a: 1 });
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    addMap(name: string, values: Record<string, unknown>): this;
    /**
     * Add an environment source with no arguments.
     *
     * @example
     * ```ts
     * createBuilder().addEnv();
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    addEnv(): this;
    /**
     * Add an environment source restricted to a prefix.
     *
     * @example
     * ```ts
     * createBuilder().addEnv("APP_");
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    addEnv(prefix: string): this;
    /**
     * Add an environment source with an explicit name and prefix.
     *
     * @example
     * ```ts
     * createBuilder().addEnv("mine", "APP_");
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    addEnv(name: string, prefix: string): this;
    /**
     * Add an environment source from options.
     *
     * @example
     * ```ts
     * createBuilder().addEnv({ prefix: "APP_" });
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    addEnv(options: EnvOptions): this;
    /**
     * Add a dotenv file source from options.
     *
     * @example
     * ```ts
     * createBuilder().addDotenv({ path: ".env" });
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    addDotenv(options: DotenvSourceOptions): this;
    /**
     * Add a dotenv file source by path.
     *
     * @example
     * ```ts
     * createBuilder().addDotenv(".env", true);
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    addDotenv(path: string, optional?: boolean): this;
    /**
     * Add a dotenv file source with an explicit name.
     *
     * @example
     * ```ts
     * createBuilder().addDotenv("mine", ".env", true);
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    addDotenv(name: string, path: string, optional?: boolean): this;
    /**
     * Add a JSON file source from options.
     *
     * @example
     * ```ts
     * createBuilder().addJson({ path: "config.json" });
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    addJson(options: FileSourceOptions): this;
    /**
     * Add a JSON file source by path.
     *
     * @example
     * ```ts
     * createBuilder().addJson("config.json", true);
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    addJson(path: string, optional?: boolean): this;
    /**
     * Add a JSON file source with an explicit name.
     *
     * @example
     * ```ts
     * createBuilder().addJson("mine", "config.json", true);
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    addJson(name: string, path: string, optional?: boolean): this;
    /**
     * Add a JSONC file source from options.
     *
     * @example
     * ```ts
     * createBuilder().addJsonc({ path: "config.jsonc" });
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    addJsonc(options: FileSourceOptions): this;
    /**
     * Add a JSONC file source by path.
     *
     * @example
     * ```ts
     * createBuilder().addJsonc("config.jsonc", true);
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    addJsonc(path: string, optional?: boolean): this;
    /**
     * Add a JSONC file source with an explicit name.
     *
     * @example
     * ```ts
     * createBuilder().addJsonc("mine", "config.jsonc", true);
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    addJsonc(name: string, path: string, optional?: boolean): this;
    /**
     * Add a TOML file source from options.
     *
     * @example
     * ```ts
     * createBuilder().addToml({ path: "config.toml" });
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    addToml(options: FileSourceOptions): this;
    /**
     * Add a TOML file source by path.
     *
     * @example
     * ```ts
     * createBuilder().addToml("config.toml", true);
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    addToml(path: string, optional?: boolean): this;
    /**
     * Add a TOML file source with an explicit name.
     *
     * @example
     * ```ts
     * createBuilder().addToml("mine", "config.toml", true);
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    addToml(name: string, path: string, optional?: boolean): this;
    /**
     * Add a YAML file source from options.
     *
     * @example
     * ```ts
     * createBuilder().addYaml({ path: "config.yaml" });
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    addYaml(options: FileSourceOptions): this;
    /**
     * Add a YAML file source by path.
     *
     * @example
     * ```ts
     * createBuilder().addYaml("config.yaml", true);
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    addYaml(path: string, optional?: boolean): this;
    /**
     * Add a YAML file source with an explicit name.
     *
     * @example
     * ```ts
     * createBuilder().addYaml("mine", "config.yaml", true);
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    addYaml(name: string, path: string, optional?: boolean): this;
    /**
     * Add a custom provider (validated via `defineProvider`).
     *
     * @example
     * ```ts
     * createBuilder().addProvider({ name: "p", loadSync: () => ({}) });
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    addProvider(spec: ConfigProvider): this;
    /**
     * Set global secret dot paths (or `prefix.*` patterns).
     *
     * @example
     * ```ts
     * createBuilder().secretPaths(["password"]);
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    secretPaths(paths: readonly (string | readonly string[])[]): this;
    /**
     * Set a Standard Schema v1 (or function) validator applied on build.
     *
     * @example
     * ```ts
     * createBuilder().schema(mySchema);
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    schema(schema: StandardSchemaV1<unknown, unknown> | ((value: Record<string, unknown>) => unknown)): this;
    /**
     * Set the default per-source byte ceiling for file sources.
     *
     * @example
     * ```ts
     * createBuilder().maxBytes(1024 * 1024);
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    maxBytes(n: number): this;
    /**
     * Asynchronously build the configured sources.
     *
     * @example
     * ```ts
     * await createBuilder().addMap({ a: 1 }).build();
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    build(): Promise<ConfigSnapshot>;
    /**
     * Synchronously build the configured sources.
     *
     * @example
     * ```ts
     * createBuilder().addMap({ a: 1 }).buildSync();
     * ```
     *
     * @since 0.0.0-alpha.19
     */
    buildSync(): ConfigSnapshot;
  }
  /**
   * Create a new `ConfigBuilder` for fluent layered builds.
   *
   * @example
   * ```ts
   * import { createBuilder, jsonFile, dotenvFile, env } from "vael:config";
   *
   * const syncCfg = createBuilder()
   *   .add(jsonFile({ path: "./path/to/config.json" }))
   *   .add(dotenvFile("./path/to/.env", true))
   *   .add(env("APP_"))
   *   .addMap("defaults", { server: { tls: { cert: "pem" } }, servers: [{ host: "a", port: 443 }] })
   *   .buildSync();
   * console.log(syncCfg.get("server.tls.cert"));
   * console.log(syncCfg.get("servers.0.host"), syncCfg.tryNumber("servers.0.port", 8080));
   * console.log(syncCfg.tryGet("app.env", () => "production"));
   *
   * const asyncCfg = await createBuilder()
   *   .addJson("./path/to/config.json", true)
   *   .addDotenv("mine", "./path/to/.env", true)
   *   .addEnv({ prefix: "APP_" })
   *   .build();
   * console.log(asyncCfg.get("servers.0.host"));
   * ```
   *
   * @since 0.0.0-alpha.19
   */
  export function createBuilder(): ConfigBuilder;
}
