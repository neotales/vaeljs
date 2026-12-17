/**
 * macOS Keychain Services (`Security.framework`) generic password storage.
 *
 * Available on native `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes
 * on macOS hosts. On non-macOS platforms, `isAvailable()` returns `false` and
 * operations reject/throw with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`. Installs
 * no globals.
 *
 * @example
 * ```ts
 * import { getSecretString, isAvailable, removeSecret, saveSecret } from "vael:darwin/keychain";
 *
 * if (isAvailable()) {
 *   await saveSecret("com.example.app", "alice", "token-xyz", { label: "Example" });
 *   console.log(await getSecretString("com.example.app", "alice"));
 *   await removeSecret("com.example.app", "alice");
 * }
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:darwin/keychain" {
  /**
   * Keychain accessibility class (`kSecAttrAccessible`), accepted by
   * `saveSecret` via `KeychainOptions.accessible`.
   *
   * @since 0.0.0-alpha.8
   */
  export type KeychainAccessible =
    | "whenUnlocked"
    | "whenUnlockedThisDeviceOnly"
    | "afterFirstUnlock"
    | "afterFirstUnlockThisDeviceOnly";

  /**
   * Optional Keychain Services item attributes.
   *
   * `label` and `comment` are save-only: passing them to
   * `getSecret*` / `removeSecret*` / `listSecrets*` /
   * `listAccounts*` rejects with `"VAEL_DARWIN_INVALID_INPUT"`
   * instead of being silently ignored. `accessGroup` is a lookup
   * filter, and `accessible` is accepted on EVERY operation
   * (`saveSecret*`, `getSecret*`, `removeSecret*`, `listSecrets*`,
   * `listAccounts*`) as a Data Protection keychain selector, so
   * the exact options used for save work symmetrically for
   * get/remove/list.
   *
   * @since 0.0.0-alpha.8
   */
  export interface KeychainOptions {
    /**
     * Human-readable item label (`kSecAttrLabel`). Save-only.
     *
     * @since 0.0.0-alpha.8
     */
    label?: string;

    /**
     * Optional item comment (`kSecAttrComment`). Save-only.
     *
     * @since 0.0.0-alpha.8
     */
    comment?: string;

    /**
     * Optional Keychain access group (`kSecAttrAccessGroup`).
     *
     * Whenever `accessGroup` (or an explicit `accessible`) is present
     * on ANY operation (`saveSecret*`, `getSecret*`, `removeSecret*`,
     * `listSecrets*`, `listAccounts*`), the operation sets
     * `kSecUseDataProtectionKeychain = true`: macOS silently strips
     * `kSecAttrAccessGroup` on the legacy file-based keychain unless
     * the data-protection keychain is selected, so an unscoped query
     * could otherwise silently hit unscoped legacy items instead of
     * the scoped ones. The data-protection keychain requires a
     * code-signed entitlement on macOS; an unsigned CLI binary fails
     * with `errSecMissingEntitlement` (`-34018`), surfaced as
     * `"VAEL_DARWIN_PERMISSION_DENIED"`.
     *
     * @since 0.0.0-alpha.8
     */
    accessGroup?: string;

    /**
     * Accessibility class (`kSecAttrAccessible`). Accepted on every
     * operation: on save it sets the item's accessibility class
     * (when omitted, `"whenUnlockedThisDeviceOnly"` is applied
     * explicitly on add — device-bound, unlocked-only — and updates
     * leave accessibility unchanged unless this is set; background
     * agents that must read after reboot typically need
     * `"afterFirstUnlockThisDeviceOnly"`); on `get`/`remove`/
     * `list`/`list_accounts` it selects the Data Protection
     * keychain exactly as on save, so symmetric options round-trip.
     *
     * When explicitly set, the operation also sets
     * `kSecUseDataProtectionKeychain = true`, because macOS's legacy
     * file-based keychain ignores accessibility classes entirely
     * (and silently strips `accessGroup` — see `accessGroup`).
     * The data-protection keychain requires a code-signed
     * entitlement on macOS; an unsigned CLI binary fails with
     * `errSecMissingEntitlement` (`-34018`), surfaced as
     * `"VAEL_DARWIN_PERMISSION_DENIED"`. Omit `accessible` (the
     * default, with no `accessGroup`) to stay on the legacy
     * keychain, which works unsigned but does not enforce the
     * accessibility class.
     *
     * @since 0.0.0-alpha.8
     */
    accessible?: KeychainAccessible;
  }

  /**
   * Keychain generic password metadata record returned by `listSecrets` /
   * `listSecretsSync` (never contains secret bytes).
   *
   * @since 0.0.0-alpha.8
   */
  export interface KeychainItem {
    /**
     * Service attribute (`kSecAttrService`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly service: string;

    /**
     * Account attribute (`kSecAttrAccount`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly account: string;

    /**
     * Optional label (`kSecAttrLabel`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly label: string | null;

    /**
     * Optional comment (`kSecAttrComment`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly comment: string | null;

    /**
     * Optional access group (`kSecAttrAccessGroup`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly accessGroup: string | null;
  }

  /**
   * Return `true` when macOS Keychain Services is supported on this host.
   *
   * @returns `true` on macOS hosts, `false` otherwise.
   *
   * @example
   * ```ts
   * import { isAvailable } from "vael:darwin/keychain";
   *
   * console.log("macOS Keychain available:", isAvailable());
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isAvailable(): boolean;

  /**
   * Asynchronously retrieve raw secret bytes for `(service, account)`.
   *
   * @param service Service identifier.
   * @param account Account identifier.
   * @param options Optional `accessGroup` filter.
   * @returns Promise resolving to a `Uint8Array`, or `null` if not found.
   * @throws {TypeError} when `service` or `account` is not a string, or `options`
   *   has invalid field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_INVALID_INPUT"`, `"VAEL_DARWIN_PERMISSION_DENIED"`,
   *   `"VAEL_DARWIN_INTERACTION_REQUIRED"`, `"VAEL_DARWIN_LIMIT_EXCEEDED"`, or
   *   `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { getSecret, isAvailable } from "vael:darwin/keychain";
   *
   * if (isAvailable()) {
   *   const bytes = await getSecret("com.example.app", "alice");
   *   console.log(bytes?.byteLength ?? null);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function getSecret(
    service: string,
    account: string,
    options?: KeychainOptions,
  ): Promise<Uint8Array | null>;

  /**
   * Synchronously retrieve raw secret bytes for `(service, account)`.
   *
   * @param service Service identifier.
   * @param account Account identifier.
   * @param options Optional `accessGroup` filter.
   * @returns `Uint8Array`, or `null` if not found.
   * @throws {TypeError} when `service` or `account` is not a string, or `options`
   *   has invalid field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_INVALID_INPUT"`, `"VAEL_DARWIN_PERMISSION_DENIED"`,
   *   `"VAEL_DARWIN_INTERACTION_REQUIRED"`, `"VAEL_DARWIN_LIMIT_EXCEEDED"`, or
   *   `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { getSecretSync, isAvailable } from "vael:darwin/keychain";
   *
   * if (isAvailable()) {
   *   console.log(getSecretSync("com.example.app", "alice")?.byteLength ?? null);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function getSecretSync(
    service: string,
    account: string,
    options?: KeychainOptions,
  ): Uint8Array | null;

  /**
   * Asynchronously retrieve a UTF-8 secret string for `(service, account)`.
   *
   * @param service Service identifier.
   * @param account Account identifier.
   * @param options Optional `accessGroup` filter.
   * @returns Promise resolving to the secret string, or `null` if not found.
   * @throws {TypeError} when `service` or `account` is not a string, or `options`
   *   has invalid field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_INVALID_INPUT"`, `"VAEL_DARWIN_PERMISSION_DENIED"`,
   *   `"VAEL_DARWIN_INTERACTION_REQUIRED"`, `"VAEL_DARWIN_LIMIT_EXCEEDED"`,
   *   `"VAEL_DARWIN_INVALID_FORMAT"` (non-UTF-8 secret payload), or
   *   `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { getSecretString, isAvailable } from "vael:darwin/keychain";
   *
   * if (isAvailable()) {
   *   console.log((await getSecretString("com.example.app", "alice")) !== null);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function getSecretString(
    service: string,
    account: string,
    options?: KeychainOptions,
  ): Promise<string | null>;

  /**
   * Synchronously retrieve a UTF-8 secret string for `(service, account)`.
   *
   * @param service Service identifier.
   * @param account Account identifier.
   * @param options Optional `accessGroup` filter.
   * @returns Secret string, or `null` if not found.
   * @throws {TypeError} when `service` or `account` is not a string, or `options`
   *   has invalid field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_INVALID_INPUT"`, `"VAEL_DARWIN_PERMISSION_DENIED"`,
   *   `"VAEL_DARWIN_INTERACTION_REQUIRED"`, `"VAEL_DARWIN_LIMIT_EXCEEDED"`,
   *   `"VAEL_DARWIN_INVALID_FORMAT"` (non-UTF-8 secret payload), or
   *   `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { getSecretStringSync, isAvailable } from "vael:darwin/keychain";
   *
   * if (isAvailable()) {
   *   console.log(getSecretStringSync("com.example.app", "alice") !== null);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function getSecretStringSync(
    service: string,
    account: string,
    options?: KeychainOptions,
  ): string | null;

  /**
   * Asynchronously store or update secret bytes/string for `(service, account)`.
   *
   * @param service Service identifier.
   * @param account Account identifier.
   * @param secret UTF-8 string or `Uint8Array` payload.
   * @param options Optional `label`, `comment`, and `accessGroup` metadata.
   * @throws {TypeError} when `service` or `account` is not a string, `secret` is
   *   neither a string nor a `Uint8Array`, or `options` has invalid field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_INVALID_INPUT"`, `"VAEL_DARWIN_LIMIT_EXCEEDED"` (payload
   *   exceeds `1 MiB`), `"VAEL_DARWIN_PERMISSION_DENIED"`,
   *   `"VAEL_DARWIN_INTERACTION_REQUIRED"`, or `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, saveSecret } from "vael:darwin/keychain";
   *
   * if (isAvailable()) {
   *   await saveSecret("com.example.app", "alice", "token-xyz", {
   *     label: "API Token",
   *   });
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function saveSecret(
    service: string,
    account: string,
    secret: string | Uint8Array,
    options?: KeychainOptions,
  ): Promise<void>;

  /**
   * Synchronously store or update secret bytes/string for `(service, account)`.
   *
   * @param service Service identifier.
   * @param account Account identifier.
   * @param secret UTF-8 string or `Uint8Array` payload.
   * @param options Optional `label`, `comment`, and `accessGroup` metadata.
   * @throws {TypeError} when `service` or `account` is not a string, `secret` is
   *   neither a string nor a `Uint8Array`, or `options` has invalid field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_INVALID_INPUT"`, `"VAEL_DARWIN_LIMIT_EXCEEDED"` (payload
   *   exceeds `1 MiB`), `"VAEL_DARWIN_PERMISSION_DENIED"`,
   *   `"VAEL_DARWIN_INTERACTION_REQUIRED"`, or `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, saveSecretSync } from "vael:darwin/keychain";
   *
   * if (isAvailable()) {
   *   saveSecretSync("com.example.app", "alice", "token-xyz");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function saveSecretSync(
    service: string,
    account: string,
    secret: string | Uint8Array,
    options?: KeychainOptions,
  ): void;

  /**
   * Asynchronously remove the Keychain entry for `(service, account)`.
   *
   * @param service Service identifier.
   * @param account Account identifier.
   * @param options Optional `accessGroup` filter.
   * @returns Promise resolving to `true` if deleted, `false` if absent.
   * @throws {TypeError} when `service` or `account` is not a string, or `options`
   *   has invalid field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_INVALID_INPUT"`, `"VAEL_DARWIN_PERMISSION_DENIED"`,
   *   `"VAEL_DARWIN_INTERACTION_REQUIRED"`, or `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, removeSecret } from "vael:darwin/keychain";
   *
   * if (isAvailable()) {
   *   console.log(await removeSecret("com.example.app", "alice"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function removeSecret(
    service: string,
    account: string,
    options?: KeychainOptions,
  ): Promise<boolean>;

  /**
   * Synchronously remove the Keychain entry for `(service, account)`.
   *
   * @param service Service identifier.
   * @param account Account identifier.
   * @param options Optional `accessGroup` filter.
   * @returns `true` if deleted, `false` if absent.
   * @throws {TypeError} when `service` or `account` is not a string, or `options`
   *   has invalid field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_INVALID_INPUT"`, `"VAEL_DARWIN_PERMISSION_DENIED"`,
   *   `"VAEL_DARWIN_INTERACTION_REQUIRED"`, or `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, removeSecretSync } from "vael:darwin/keychain";
   *
   * if (isAvailable()) {
   *   console.log(removeSecretSync("com.example.app", "alice"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function removeSecretSync(
    service: string,
    account: string,
    options?: KeychainOptions,
  ): boolean;

  /**
   * Asynchronously list generic password metadata in the Keychain.
   *
   * @param service Optional service filter.
   * @param options Optional `accessGroup` filter.
   * @returns Promise resolving to an array of `KeychainItem` metadata records.
   * @throws {TypeError} when `service` is provided and not a string, or
   *   `options` has invalid field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_INVALID_INPUT"`, `"VAEL_DARWIN_PERMISSION_DENIED"`,
   *   `"VAEL_DARWIN_INTERACTION_REQUIRED"`, `"VAEL_DARWIN_LIMIT_EXCEEDED"`
   *   (listing exceeds `16_384` entries), or `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, listSecrets } from "vael:darwin/keychain";
   *
   * if (isAvailable()) {
   *   console.log(await listSecrets("com.example.app"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function listSecrets(
    service?: string,
    options?: KeychainOptions,
  ): Promise<readonly KeychainItem[]>;

  /**
   * Synchronously list generic password metadata in the Keychain.
   *
   * @param service Optional service filter.
   * @param options Optional `accessGroup` filter.
   * @returns Frozen array of `KeychainItem` metadata records.
   * @throws {TypeError} when `service` is provided and not a string, or
   *   `options` has invalid field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_INVALID_INPUT"`, `"VAEL_DARWIN_PERMISSION_DENIED"`,
   *   `"VAEL_DARWIN_INTERACTION_REQUIRED"`, `"VAEL_DARWIN_LIMIT_EXCEEDED"`
   *   (listing exceeds `16_384` entries), or `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, listSecretsSync } from "vael:darwin/keychain";
   *
   * if (isAvailable()) {
   *   console.log(listSecretsSync("com.example.app"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function listSecretsSync(
    service?: string,
    options?: KeychainOptions,
  ): readonly KeychainItem[];

  /**
   * Asynchronously list distinct account names stored under `service`.
   *
   * @param service Service identifier.
   * @param options Optional `accessGroup` filter.
   * @returns Promise resolving to an array of account names.
   * @throws {TypeError} when `service` is not a string or `options` has invalid
   *   field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_INVALID_INPUT"`, `"VAEL_DARWIN_PERMISSION_DENIED"`,
   *   `"VAEL_DARWIN_INTERACTION_REQUIRED"`, `"VAEL_DARWIN_LIMIT_EXCEEDED"`, or
   *   `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, listAccounts } from "vael:darwin/keychain";
   *
   * if (isAvailable()) {
   *   console.log(await listAccounts("com.example.app"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function listAccounts(
    service: string,
    options?: KeychainOptions,
  ): Promise<readonly string[]>;

  /**
   * Synchronously list distinct account names stored under `service`.
   *
   * @param service Service identifier.
   * @param options Optional `accessGroup` filter.
   * @returns Frozen array of account names.
   * @throws {TypeError} when `service` is not a string or `options` has invalid
   *   field types.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_DARWIN_INVALID_INPUT"`, `"VAEL_DARWIN_PERMISSION_DENIED"`,
   *   `"VAEL_DARWIN_INTERACTION_REQUIRED"`, `"VAEL_DARWIN_LIMIT_EXCEEDED"`, or
   *   `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, listAccountsSync } from "vael:darwin/keychain";
   *
   * if (isAvailable()) {
   *   console.log(listAccountsSync("com.example.app"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function listAccountsSync(
    service: string,
    options?: KeychainOptions,
  ): readonly string[];
}
