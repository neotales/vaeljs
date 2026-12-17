/**
 * Cross-platform operating system credential keyring facade.
 *
 * Dispatches uniformly to `vael:linux/libsecret` (falling back to
 * `vael:linux/keyring` session keyring) on Linux, `vael:darwin/keychain` on
 * macOS, and Windows Credential Manager on Windows. On unsupported platforms
 * (such as `wasm32`), `isAvailable()` returns `false` and operations
 * reject/throw with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`. Installs no
 * globals.
 *
 * @example
 * ```ts
 * import { getSecretString, isAvailable, removeSecret, saveSecret } from "vael:os/keyring";
 *
 * if (isAvailable()) {
 *   await saveSecret("my-app", "alice", "s3cr3t");
 *   console.log(await getSecretString("my-app", "alice"));
 *   await removeSecret("my-app", "alice");
 * }
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:os/keyring" {
  /**
   * Keyring backend selection (`"auto"` picks the host default).
   *
   * @since 0.0.0-alpha.8
   */
  export type KeyringBackend =
    | "auto"
    | "libsecret"
    | "linux-kernel"
    | "darwin-keychain"
    | "win32-cred";

  /**
   * Optional backend and metadata settings for keyring calls.
   *
   * @since 0.0.0-alpha.8
   */
  export interface KeyringOptions {
    /**
     * Explicit backend override (defaults to `"auto"`).
     *
     * @since 0.0.0-alpha.8
     */
    backend?: KeyringBackend;

    /**
     * Optional human-readable label.
     *
     * @since 0.0.0-alpha.8
     */
    label?: string;

    /**
     * Optional item comment (macOS Keychain).
     *
     * @since 0.0.0-alpha.8
     */
    comment?: string;

    /**
     * Optional Keychain access group (macOS Keychain).
     *
     * @since 0.0.0-alpha.8
     */
    accessGroup?: string;
  }

  /**
   * Keyring metadata entry returned by `listSecrets` / `listSecretsSync`
   * (never contains secret bytes).
   *
   * @since 0.0.0-alpha.8
   */
  export interface KeyringEntry {
    /**
     * Service identifier.
     *
     * @since 0.0.0-alpha.8
     */
    readonly service: string;

    /**
     * Account identifier.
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
  }

  /**
   * Return `true` when an OS keyring backend is available on this host.
   *
   * @returns `true` if supported and available, `false` otherwise.
   *
   * @example
   * ```ts
   * import { isAvailable } from "vael:os/keyring";
   *
   * console.log("OS keyring available:", isAvailable());
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isAvailable(): boolean;
  /**
   * Off-thread availability probe. The result is cached after the first call.
   *
   * @example
   * ```ts
   * import { isAvailableAsync } from "vael:os/keyring";
   * console.log(await isAvailableAsync());
   * ```
   */
  export function isAvailableAsync(): Promise<boolean>;
  /**
   * Zero `bytes`. Rejects SharedArrayBuffer views. JS-heap copies of secrets
   * are not wiped by GC; call this when finished and do not assume the previous
   * engine copy is gone.
   *
   * @example
   * ```ts
   * import { wipeSecret } from "vael:os/keyring";
   * const bytes = new Uint8Array([1, 2, 3]);
   * wipeSecret(bytes);
   * ```
   */
  export function wipeSecret(bytes: Uint8Array): void;

  /**
   * Asynchronously retrieve raw secret bytes for `(service, account)`.
   *
   * @param service Service identifier.
   * @param account Account identifier.
   * @param options Optional backend and metadata options.
   * @returns Promise resolving to a `Uint8Array`, or `null` if absent.
   * @throws {TypeError} when `service` or `account` is not a string, or `options`
   *   has invalid field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_KEYRING_UNAVAILABLE"`, `"VAEL_KEYRING_INVALID_INPUT"`,
   *   `"VAEL_KEYRING_LIMIT_EXCEEDED"`, `"VAEL_KEYRING_PERMISSION_DENIED"`,
   *   `"VAEL_KEYRING_INVALID_FORMAT"`, or `"VAEL_KEYRING_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { getSecret, isAvailable } from "vael:os/keyring";
   *
   * if (isAvailable()) {
   *   const raw = await getSecret("my-app", "alice");
   *   console.log(raw?.byteLength ?? null);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function getSecret(
    service: string,
    account: string,
    options?: KeyringOptions,
  ): Promise<Uint8Array | null>;

  /**
   * Synchronously retrieve raw secret bytes for `(service, account)`.
   *
   * @param service Service identifier.
   * @param account Account identifier.
   * @param options Optional backend and metadata options.
   * @returns `Uint8Array`, or `null` if absent.
   * @throws {TypeError} when `service` or `account` is not a string, or `options`
   *   has invalid field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_KEYRING_UNAVAILABLE"`, `"VAEL_KEYRING_INVALID_INPUT"`,
   *   `"VAEL_KEYRING_LIMIT_EXCEEDED"`, `"VAEL_KEYRING_PERMISSION_DENIED"`,
   *   `"VAEL_KEYRING_INVALID_FORMAT"`, or `"VAEL_KEYRING_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { getSecretSync, isAvailable } from "vael:os/keyring";
   *
   * if (isAvailable()) {
   *   console.log(getSecretSync("my-app", "alice")?.byteLength ?? null);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function getSecretSync(
    service: string,
    account: string,
    options?: KeyringOptions,
  ): Uint8Array | null;

  /**
   * Asynchronously retrieve a UTF-8 secret string for `(service, account)`.
   *
   * @param service Service identifier.
   * @param account Account identifier.
   * @param options Optional backend and metadata options.
   * @returns Promise resolving to the secret string, or `null` if absent.
   * @throws {TypeError} when `service` or `account` is not a string, or `options`
   *   has invalid field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_KEYRING_UNAVAILABLE"`, `"VAEL_KEYRING_INVALID_INPUT"`,
   *   `"VAEL_KEYRING_LIMIT_EXCEEDED"`, `"VAEL_KEYRING_PERMISSION_DENIED"`,
   *   `"VAEL_KEYRING_INVALID_FORMAT"` (non-UTF-8 secret payload), or
   *   `"VAEL_KEYRING_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { getSecretString, isAvailable } from "vael:os/keyring";
   *
   * if (isAvailable()) {
   *   console.log((await getSecretString("my-app", "alice")) !== null);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function getSecretString(
    service: string,
    account: string,
    options?: KeyringOptions,
  ): Promise<string | null>;

  /**
   * Synchronously retrieve a UTF-8 secret string for `(service, account)`.
   *
   * @param service Service identifier.
   * @param account Account identifier.
   * @param options Optional backend and metadata options.
   * @returns Secret string, or `null` if absent.
   * @throws {TypeError} when `service` or `account` is not a string, or `options`
   *   has invalid field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_KEYRING_UNAVAILABLE"`, `"VAEL_KEYRING_INVALID_INPUT"`,
   *   `"VAEL_KEYRING_LIMIT_EXCEEDED"`, `"VAEL_KEYRING_PERMISSION_DENIED"`,
   *   `"VAEL_KEYRING_INVALID_FORMAT"` (non-UTF-8 secret payload), or
   *   `"VAEL_KEYRING_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { getSecretStringSync, isAvailable } from "vael:os/keyring";
   *
   * if (isAvailable()) {
   *   console.log(getSecretStringSync("my-app", "alice") !== null);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function getSecretStringSync(
    service: string,
    account: string,
    options?: KeyringOptions,
  ): string | null;

  /**
   * Asynchronously save or replace secret bytes/string for `(service, account)`.
   *
   * @param service Service identifier.
   * @param account Account identifier.
   * @param secret UTF-8 string or `Uint8Array` payload.
   * @param options Optional backend and metadata options.
   * @throws {TypeError} when `service` or `account` is not a string, `secret` is
   *   neither a string nor a `Uint8Array`, or `options` has invalid field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_KEYRING_UNAVAILABLE"`, `"VAEL_KEYRING_INVALID_INPUT"`,
   *   `"VAEL_KEYRING_LIMIT_EXCEEDED"` (payload exceeds `1 MiB` or quota),
   *   `"VAEL_KEYRING_PERMISSION_DENIED"`, `"VAEL_KEYRING_INVALID_FORMAT"`, or
   *   `"VAEL_KEYRING_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, saveSecret } from "vael:os/keyring";
   *
   * if (isAvailable()) {
   *   await saveSecret("my-app", "alice", "s3cr3t", { label: "My App" });
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function saveSecret(
    service: string,
    account: string,
    secret: string | Uint8Array,
    options?: KeyringOptions,
  ): Promise<void>;

  /**
   * Synchronously save or replace secret bytes/string for `(service, account)`.
   *
   * @param service Service identifier.
   * @param account Account identifier.
   * @param secret UTF-8 string or `Uint8Array` payload.
   * @param options Optional backend and metadata options.
   * @throws {TypeError} when `service` or `account` is not a string, `secret` is
   *   neither a string nor a `Uint8Array`, or `options` has invalid field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_KEYRING_UNAVAILABLE"`, `"VAEL_KEYRING_INVALID_INPUT"`,
   *   `"VAEL_KEYRING_LIMIT_EXCEEDED"` (payload exceeds `1 MiB` or quota),
   *   `"VAEL_KEYRING_PERMISSION_DENIED"`, `"VAEL_KEYRING_INVALID_FORMAT"`, or
   *   `"VAEL_KEYRING_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, saveSecretSync } from "vael:os/keyring";
   *
   * if (isAvailable()) {
   *   saveSecretSync("my-app", "alice", "s3cr3t");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function saveSecretSync(
    service: string,
    account: string,
    secret: string | Uint8Array,
    options?: KeyringOptions,
  ): void;

  /**
   * Asynchronously delete any stored secret for `(service, account)`.
   *
   * @param service Service identifier.
   * @param account Account identifier.
   * @param options Optional backend and metadata options.
   * @returns Promise resolving to `true` if deleted, `false` if absent.
   * @throws {TypeError} when `service` or `account` is not a string, or `options`
   *   has invalid field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_KEYRING_UNAVAILABLE"`, `"VAEL_KEYRING_INVALID_INPUT"`,
   *   `"VAEL_KEYRING_LIMIT_EXCEEDED"`, `"VAEL_KEYRING_PERMISSION_DENIED"`,
   *   `"VAEL_KEYRING_INVALID_FORMAT"`, or `"VAEL_KEYRING_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, removeSecret } from "vael:os/keyring";
   *
   * if (isAvailable()) {
   *   console.log(await removeSecret("my-app", "alice"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function removeSecret(
    service: string,
    account: string,
    options?: KeyringOptions,
  ): Promise<boolean>;

  /**
   * Synchronously delete any stored secret for `(service, account)`.
   *
   * @param service Service identifier.
   * @param account Account identifier.
   * @param options Optional backend and metadata options.
   * @returns `true` if deleted, `false` if absent.
   * @throws {TypeError} when `service` or `account` is not a string, or `options`
   *   has invalid field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_KEYRING_UNAVAILABLE"`, `"VAEL_KEYRING_INVALID_INPUT"`,
   *   `"VAEL_KEYRING_LIMIT_EXCEEDED"`, `"VAEL_KEYRING_PERMISSION_DENIED"`,
   *   `"VAEL_KEYRING_INVALID_FORMAT"`, or `"VAEL_KEYRING_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, removeSecretSync } from "vael:os/keyring";
   *
   * if (isAvailable()) {
   *   console.log(removeSecretSync("my-app", "alice"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function removeSecretSync(
    service: string,
    account: string,
    options?: KeyringOptions,
  ): boolean;

  /**
   * Asynchronously list stored keyring metadata, optionally filtered by
   * `service`.
   *
   * @param service Optional service filter.
   * @param options Optional backend and metadata options.
   * @returns Promise resolving to an array of `KeyringEntry` records.
   * @throws {TypeError} when `service` is provided and is not a string, or
   *   `options` has invalid field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_KEYRING_UNAVAILABLE"`, `"VAEL_KEYRING_INVALID_INPUT"`,
   *   `"VAEL_KEYRING_LIMIT_EXCEEDED"`, `"VAEL_KEYRING_PERMISSION_DENIED"`,
   *   `"VAEL_KEYRING_INVALID_FORMAT"`, or `"VAEL_KEYRING_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, listSecrets } from "vael:os/keyring";
   *
   * if (isAvailable()) {
   *   console.log(await listSecrets("my-app"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function listSecrets(
    service?: string,
    options?: KeyringOptions,
  ): Promise<readonly KeyringEntry[]>;

  /**
   * Synchronously list stored keyring metadata, optionally filtered by
   * `service`.
   *
   * @param service Optional service filter.
   * @param options Optional backend and metadata options.
   * @returns Frozen array of `KeyringEntry` records.
   * @throws {TypeError} when `service` is provided and is not a string, or
   *   `options` has invalid field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_KEYRING_UNAVAILABLE"`, `"VAEL_KEYRING_INVALID_INPUT"`,
   *   `"VAEL_KEYRING_LIMIT_EXCEEDED"`, `"VAEL_KEYRING_PERMISSION_DENIED"`,
   *   `"VAEL_KEYRING_INVALID_FORMAT"`, or `"VAEL_KEYRING_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, listSecretsSync } from "vael:os/keyring";
   *
   * if (isAvailable()) {
   *   console.log(listSecretsSync("my-app"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function listSecretsSync(
    service?: string,
    options?: KeyringOptions,
  ): readonly KeyringEntry[];

  /**
   * Asynchronously list distinct account names stored under `service`.
   *
   * @param service Service identifier.
   * @param options Optional backend and metadata options.
   * @returns Promise resolving to an array of account names.
   * @throws {TypeError} when `service` is not a string or `options` has invalid
   *   field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_KEYRING_UNAVAILABLE"`, `"VAEL_KEYRING_INVALID_INPUT"`,
   *   `"VAEL_KEYRING_LIMIT_EXCEEDED"`, `"VAEL_KEYRING_PERMISSION_DENIED"`,
   *   `"VAEL_KEYRING_INVALID_FORMAT"`, or `"VAEL_KEYRING_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, listAccounts } from "vael:os/keyring";
   *
   * if (isAvailable()) {
   *   console.log(await listAccounts("my-app"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function listAccounts(
    service: string,
    options?: KeyringOptions,
  ): Promise<readonly string[]>;

  /**
   * Synchronously list distinct account names stored under `service`.
   *
   * @param service Service identifier.
   * @param options Optional backend and metadata options.
   * @returns Frozen array of account names.
   * @throws {TypeError} when `service` is not a string or `options` has invalid
   *   field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_KEYRING_UNAVAILABLE"`, `"VAEL_KEYRING_INVALID_INPUT"`,
   *   `"VAEL_KEYRING_LIMIT_EXCEEDED"`, `"VAEL_KEYRING_PERMISSION_DENIED"`,
   *   `"VAEL_KEYRING_INVALID_FORMAT"`, or `"VAEL_KEYRING_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, listAccountsSync } from "vael:os/keyring";
   *
   * if (isAvailable()) {
   *   console.log(listAccountsSync("my-app"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function listAccountsSync(
    service: string,
    options?: KeyringOptions,
  ): readonly string[];
}
