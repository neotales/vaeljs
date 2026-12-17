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
     * Human-readable label shown in keyring managers. Labels are
     * display strings, not identifiers: spaces are allowed and `""`
     * means "no label".
     *
     * @since 0.0.0-alpha.8
     */
    label?: string;

    /**
     * Target Secret Service collection: `"default"`, `"session"`, or an
     * explicit `"/org/freedesktop/secrets/collection/<name>"` D-Bus path.
     * Other values throw `"VAEL_LINUX_INVALID_INPUT"`.
     *
     * @since 0.0.0-alpha.8
     */
    collection?: string;

    /**
     * Per-call timeout in milliseconds driving `GCancellable`
     * cancellation (default 5000; `0` disables the deadline).
     * Expiry surfaces as `"VAEL_LINUX_TIMEOUT"`.
     *
     * @since 0.0.0-alpha.8
     */
    timeoutMs?: number;
  }

  /**
   * Options for collection-scoped lookup operations
   * (`getSecret*` / `removeSecret*` / `listSecrets*` / `listAccounts*`),
   * symmetric with the `collection` accepted by `saveSecret`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface LibsecretLookupOptions {
    /**
     * Restrict the operation to a single collection: `"default"`,
     * `"session"`, or an explicit
     * `"/org/freedesktop/secrets/collection/<name>"` D-Bus path.
     * Omit to search across all collections. Other values throw
     * `"VAEL_LINUX_INVALID_INPUT"`.
     *
     * @since 0.0.0-alpha.8
     */
    collection?: string;

    /**
     * Per-call timeout in milliseconds (default 5000; `0` disables).
     *
     * @since 0.0.0-alpha.8
     */
    timeoutMs?: number;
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
   * Return `true` when `libsecret-1.so.0`, `libglib-2.0.so.0`, and a
   * D-Bus session bus are present on this Linux host.
   *
   * This is a cheap, non-blocking capability check (libraries load +
   * session-bus presence). It performs no D-Bus round trip, so it
   * cannot prove the daemon responds or that a writable collection
   * exists. Use `probe()` / `isAvailableAsync()` for a live check.
   *
   * @returns `true` if the libraries and session bus are present,
   *   `false` otherwise.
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
   * Asynchronously perform a live Secret Service round trip and
   * resolve `true` only when the daemon responds (bounded by the
   * default 5 s cancellable deadline).
   *
   * @example
   * ```ts
   * import { isAvailableAsync } from "vael:linux/libsecret";
   *
   * console.log(await isAvailableAsync());
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isAvailableAsync(): Promise<boolean>;

  /**
   * Synchronously perform a live Secret Service round trip (bounded
   * by the default 5 s cancellable deadline). Prefer
   * `isAvailableAsync()` in event-loop-sensitive code.
   *
   * @example
   * ```ts
   * import { probe } from "vael:linux/libsecret";
   *
   * console.log(probe());
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function probe(): boolean;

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
   *   (payload exceeds `1 MiB`), `"VAEL_LINUX_TIMEOUT"` (deadline
   *   expiry, default 5 s), or `"VAEL_LINUX_SYSTEM"`.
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
  export function getSecret(service: string, account: string, options?: LibsecretLookupOptions): Promise<Uint8Array | null>;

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
   *   (payload exceeds `1 MiB`), `"VAEL_LINUX_TIMEOUT"` (deadline
   *   expiry, default 5 s), or `"VAEL_LINUX_SYSTEM"`.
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
  export function getSecretSync(service: string, account: string, options?: LibsecretLookupOptions): Uint8Array | null;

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
  export function getSecretString(service: string, account: string, options?: LibsecretLookupOptions): Promise<string | null>;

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
  export function getSecretStringSync(service: string, account: string, options?: LibsecretLookupOptions): string | null;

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
   *   (payload exceeds `1 MiB`), `"VAEL_LINUX_TIMEOUT"` (deadline
   *   expiry, default 5 s), or `"VAEL_LINUX_SYSTEM"`.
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
   *   (payload exceeds `1 MiB`), `"VAEL_LINUX_TIMEOUT"` (deadline
   *   expiry, default 5 s), or `"VAEL_LINUX_SYSTEM"`.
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
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, `"VAEL_LINUX_TIMEOUT"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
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
  export function removeSecret(service: string, account: string, options?: LibsecretLookupOptions): Promise<boolean>;

  /**
   * Synchronously delete any stored secret for `(service, account)`.
   *
   * @param service Service identifier.
   * @param account Account identifier.
   * @returns `true` if deleted, `false` if absent.
   * @throws {TypeError} when `service` or `account` is not a string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, `"VAEL_LINUX_TIMEOUT"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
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
  export function removeSecretSync(service: string, account: string, options?: LibsecretLookupOptions): boolean;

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
   *   (listing exceeds `16_384` entries), or `"VAEL_LINUX_SYSTEM"`.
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
  export function listSecrets(service?: string, options?: LibsecretLookupOptions): Promise<readonly LibsecretEntry[]>;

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
   *   (listing exceeds `16_384` entries), or `"VAEL_LINUX_SYSTEM"`.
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
  export function listSecretsSync(service?: string, options?: LibsecretLookupOptions): readonly LibsecretEntry[];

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
  export function listAccounts(service: string, options?: LibsecretLookupOptions): Promise<readonly string[]>;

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
  export function listAccountsSync(service: string, options?: LibsecretLookupOptions): readonly string[];
}
