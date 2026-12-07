/**
 * Linux freedesktop.org Secret Service (`libsecret-1.so.0`) via lazy runtime
 * `dlopen`.
 *
 * Available on native `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes
 * on Linux hosts with an active D-Bus Secret Service session. Uses the
 * `"org.freedesktop.Secret.Generic"` schema with `"service"` and `"account"`
 * attributes. On non-Linux hosts, `isAvailable()` returns `false` and calls
 * reject/throw with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`. On headless Linux
 * containers without D-Bus, `isAvailable()` returns `false` and calls
 * reject/throw with `"VAEL_LINUX_UNAVAILABLE"`. Installs no globals.
 *
 * @example
 * ```ts
 * import { getSecretString, isAvailable, removeSecret, saveSecret } from "vael:linux/libsecret";
 *
 * if (isAvailable()) {
 *   await saveSecret("my-app", "api-token", "secret-value");
 *   console.log(await getSecretString("my-app", "api-token"));
 *   await removeSecret("my-app", "api-token");
 * }
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:linux/libsecret" {
  /**
   * Options controlling `saveSecret` / `saveSecretSync`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface LibsecretOptions {
    /**
     * Human-readable label shown in keyring managers.
     *
     * @since 0.0.0-alpha.8
     */
    label?: string;

    /**
     * Target Secret Service collection alias or D-Bus path.
     *
     * @since 0.0.0-alpha.8
     */
    collection?: string;
  }

  /**
   * Metadata record returned by `listSecrets` / `listSecretsSync` (never
   * includes secret material).
   *
   * @since 0.0.0-alpha.8
   */
  export interface LibsecretEntry {
    /**
     * Service attribute value.
     *
     * @since 0.0.0-alpha.8
     */
    readonly service: string;

    /**
     * Account attribute value.
     *
     * @since 0.0.0-alpha.8
     */
    readonly account: string;

    /**
     * Optional item label.
     *
     * @since 0.0.0-alpha.8
     */
    readonly label: string | null;

    /**
     * Creation timestamp (Unix seconds), or `null` when unavailable.
     *
     * @since 0.0.0-alpha.8
     */
    readonly created: number | null;

    /**
     * Modification timestamp (Unix seconds), or `null` when unavailable.
     *
     * @since 0.0.0-alpha.8
     */
    readonly modified: number | null;
  }

  /**
   * Return `true` when `libsecret-1.so.0`, `libglib-2.0.so.0`, and an active
   * D-Bus Secret Service session are available on this Linux host.
   *
   * @returns `true` if Secret Service is reachable, `false` otherwise.
   *
   * @example
   * ```ts
   * import { isAvailable } from "vael:linux/libsecret";
   *
   * console.log("libsecret available:", isAvailable());
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isAvailable(): boolean;

  /**
   * Asynchronously read raw secret bytes for `(service, account)`.
   *
   * @param service Service identifier.
   * @param account Account identifier.
   * @returns Promise resolving to a `Uint8Array`, or `null` if not found.
   * @throws {TypeError} when `service` or `account` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, `"VAEL_LINUX_LIMIT_EXCEEDED"`
   *   (payload exceeds `1 MiB`), or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { getSecret, isAvailable } from "vael:linux/libsecret";
   *
   * if (isAvailable()) {
   *   const raw = await getSecret("my-app", "alice");
   *   console.log(raw?.byteLength ?? null);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function getSecret(service: string, account: string): Promise<Uint8Array | null>;

  /**
   * Synchronously read raw secret bytes for `(service, account)`.
   *
   * @param service Service identifier.
   * @param account Account identifier.
   * @returns `Uint8Array`, or `null` if not found.
   * @throws {TypeError} when `service` or `account` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, `"VAEL_LINUX_LIMIT_EXCEEDED"`
   *   (payload exceeds `1 MiB`), or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { getSecretSync, isAvailable } from "vael:linux/libsecret";
   *
   * if (isAvailable()) {
   *   console.log(getSecretSync("my-app", "alice")?.byteLength ?? null);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function getSecretSync(service: string, account: string): Uint8Array | null;

  /**
   * Asynchronously read a UTF-8 secret string for `(service, account)`.
   *
   * @param service Service identifier.
   * @param account Account identifier.
   * @returns Promise resolving to the secret string, or `null` if not found.
   * @throws {TypeError} when `service` or `account` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, `"VAEL_LINUX_LIMIT_EXCEEDED"`,
   *   `"VAEL_LINUX_INVALID_FORMAT"` (non-UTF-8 payload), or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { getSecretString, isAvailable } from "vael:linux/libsecret";
   *
   * if (isAvailable()) {
   *   const token = await getSecretString("my-app", "alice");
   *   console.log(token !== null);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function getSecretString(service: string, account: string): Promise<string | null>;

  /**
   * Synchronously read a UTF-8 secret string for `(service, account)`.
   *
   * @param service Service identifier.
   * @param account Account identifier.
   * @returns Secret string, or `null` if not found.
   * @throws {TypeError} when `service` or `account` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, `"VAEL_LINUX_LIMIT_EXCEEDED"`,
   *   `"VAEL_LINUX_INVALID_FORMAT"` (non-UTF-8 payload), or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { getSecretStringSync, isAvailable } from "vael:linux/libsecret";
   *
   * if (isAvailable()) {
   *   console.log(getSecretStringSync("my-app", "alice") !== null);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function getSecretStringSync(service: string, account: string): string | null;

  /**
   * Asynchronously store or replace secret bytes/string for `(service, account)`.
   *
   * @param service Service identifier.
   * @param account Account identifier.
   * @param secret UTF-8 string or `Uint8Array` secret payload.
   * @param options Optional label and collection settings.
   * @throws {TypeError} when `service` or `account` is not a string, `secret` is
   *   neither a string nor a `Uint8Array`, or `options` has invalid field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, `"VAEL_LINUX_LIMIT_EXCEEDED"`
   *   (payload exceeds `1 MiB`), or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, saveSecret } from "vael:linux/libsecret";
   *
   * if (isAvailable()) {
   *   await saveSecret("my-app", "alice", "token-123", { label: "My App Token" });
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function saveSecret(
    service: string,
    account: string,
    secret: string | Uint8Array,
    options?: LibsecretOptions,
  ): Promise<void>;

  /**
   * Synchronously store or replace secret bytes/string for `(service, account)`.
   *
   * @param service Service identifier.
   * @param account Account identifier.
   * @param secret UTF-8 string or `Uint8Array` secret payload.
   * @param options Optional label and collection settings.
   * @throws {TypeError} when `service` or `account` is not a string, `secret` is
   *   neither a string nor a `Uint8Array`, or `options` has invalid field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, `"VAEL_LINUX_LIMIT_EXCEEDED"`
   *   (payload exceeds `1 MiB`), or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, saveSecretSync } from "vael:linux/libsecret";
   *
   * if (isAvailable()) {
   *   saveSecretSync("my-app", "alice", "token-123");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function saveSecretSync(
    service: string,
    account: string,
    secret: string | Uint8Array,
    options?: LibsecretOptions,
  ): void;

  /**
   * Asynchronously delete any stored secret for `(service, account)`.
   *
   * @param service Service identifier.
   * @param account Account identifier.
   * @returns Promise resolving to `true` if deleted, `false` if absent.
   * @throws {TypeError} when `service` or `account` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, removeSecret } from "vael:linux/libsecret";
   *
   * if (isAvailable()) {
   *   console.log(await removeSecret("my-app", "alice"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function removeSecret(service: string, account: string): Promise<boolean>;

  /**
   * Synchronously delete any stored secret for `(service, account)`.
   *
   * @param service Service identifier.
   * @param account Account identifier.
   * @returns `true` if deleted, `false` if absent.
   * @throws {TypeError} when `service` or `account` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, removeSecretSync } from "vael:linux/libsecret";
   *
   * if (isAvailable()) {
   *   console.log(removeSecretSync("my-app", "alice"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function removeSecretSync(service: string, account: string): boolean;

  /**
   * Asynchronously list stored generic secret metadata, optionally filtered by
   * `service`.
   *
   * @param service Optional service filter.
   * @returns Promise resolving to an array of `LibsecretEntry` records.
   * @throws {TypeError} when `service` is provided and is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, `"VAEL_LINUX_LIMIT_EXCEEDED"`
   *   (listing exceeds `4096` entries), or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, listSecrets } from "vael:linux/libsecret";
   *
   * if (isAvailable()) {
   *   console.log(await listSecrets("my-app"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function listSecrets(service?: string): Promise<readonly LibsecretEntry[]>;

  /**
   * Synchronously list stored generic secret metadata, optionally filtered by
   * `service`.
   *
   * @param service Optional service filter.
   * @returns Frozen array of `LibsecretEntry` records.
   * @throws {TypeError} when `service` is provided and is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, `"VAEL_LINUX_LIMIT_EXCEEDED"`
   *   (listing exceeds `4096` entries), or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, listSecretsSync } from "vael:linux/libsecret";
   *
   * if (isAvailable()) {
   *   console.log(listSecretsSync("my-app"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function listSecretsSync(service?: string): readonly LibsecretEntry[];

  /**
   * Asynchronously list distinct account names stored under `service`.
   *
   * @param service Service identifier.
   * @returns Promise resolving to an array of account names.
   * @throws {TypeError} when `service` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, `"VAEL_LINUX_LIMIT_EXCEEDED"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, listAccounts } from "vael:linux/libsecret";
   *
   * if (isAvailable()) {
   *   console.log(await listAccounts("my-app"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function listAccounts(service: string): Promise<readonly string[]>;

  /**
   * Synchronously list distinct account names stored under `service`.
   *
   * @param service Service identifier.
   * @returns Frozen array of account names.
   * @throws {TypeError} when `service` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, `"VAEL_LINUX_LIMIT_EXCEEDED"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, listAccountsSync } from "vael:linux/libsecret";
   *
   * if (isAvailable()) {
   *   console.log(listAccountsSync("my-app"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function listAccountsSync(service: string): readonly string[];
}
