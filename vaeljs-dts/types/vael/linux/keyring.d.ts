/**
 * Linux kernel `keyctl` session, user, and per-proc keyring secret storage.
 *
 * Available on native `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes
 * on Linux hosts where kernel keyrings are permitted. On non-Linux hosts,
 * `isAvailable()` returns `false` and operations reject/throw with `.code`
 * `"VAEL_UNSUPPORTED_PLATFORM"`. Installs no globals.
 *
 * Scope guarantees (all scopes support save/get/remove/timeout
 * symmetrically):
 *
 * | Scope | Lifetime | Sharing | Typical availability |
 * | --- | --- | --- | --- |
 * | `"process"` | Dies with the owning program | Thread group only | Always; the portable default used below |
 * | `"session"` | Dies with the session | Processes in the same session | Only when a session keyring was installed (e.g. by `pam_keyinit`); absent in many containers/systemd units, where session saves fail with `"VAEL_LINUX_UNAVAILABLE"` |
 * | `"user"` | Persists until removed or reboot | All processes of the same UID | Always (kernel permitting) |
 *
 * Payloads are capped at 32 767 bytes by the kernel `"user"` key
 * type; an empty payload is rejected with
 * `"VAEL_LINUX_INVALID_INPUT"` (use `removeSecret` to delete).
 *
 * @example
 * ```ts
 * import { getSecretString, isAvailable, removeSecret, saveSecret } from "vael:linux/keyring";
 *
 * if (isAvailable()) {
 *   await saveSecret("process", "my-app", "alice", "ephemeral-secret");
 *   console.log(await getSecretString("process", "my-app", "alice"));
 *   await removeSecret("process", "my-app", "alice");
 * }
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:linux/keyring" {
  /**
   * Target Linux kernel keyring scope. See the module header for
   * per-scope lifetime/sharing/availability guarantees.
   *
   * @since 0.0.0-alpha.8
   */
  export type KeyringScope = "session" | "user" | "process";

  /**
   * Metadata entry returned by `listKeys` / `listKeysSync` (never contains
   * secret payload bytes).
   *
   * @since 0.0.0-alpha.8
   */
  export interface KernelKeyEntry {
    /**
     * Kernel key serial number.
     *
     * @since 0.0.0-alpha.8
     */
    readonly id: number;

    /**
     * Kernel key type (typically `"user"`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly keyType: string;

    /**
     * Owning UID.
     *
     * @since 0.0.0-alpha.8
     */
    readonly uid: number;

    /**
     * Owning GID.
     *
     * @since 0.0.0-alpha.8
     */
    readonly gid: number;

    /**
     * Kernel key permission bitmask.
     *
     * @since 0.0.0-alpha.8
     */
    readonly permissions: number;

    /**
     * Full kernel key description.
     *
     * @since 0.0.0-alpha.8
     */
    readonly description: string;

    /**
     * Parsed service name. Descriptions written by this module use the
     * unambiguous length-prefixed form
     * `"vael:<service_len>:<service>:<account>"` (legacy
     * `"{service}:{account}"` descriptions are also parsed).
     *
     * @since 0.0.0-alpha.8
     */
    readonly service: string | null;

    /**
     * Parsed account name (see {@link KeyEntry.service}).
     *
     * @since 0.0.0-alpha.8
     */
    readonly account: string | null;
  }

  /**
   * Return `true` when the Linux kernel `keyctl` syscall is available and
   * permitted in this environment.
   *
   * @returns `true` on supported Linux hosts, `false` otherwise.
   *
   * @example
   * ```ts
   * import { isAvailable } from "vael:linux/keyring";
   *
   * console.log("Kernel keyring available:", isAvailable());
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isAvailable(): boolean;

  /**
   * Asynchronously read secret bytes for `(service, account)` from `scope`.
   *
   * @param scope Kernel keyring scope (`"session"`, `"user"`, or `"process"`).
   * @param service Service identifier.
   * @param account Account identifier.
   * @returns Promise resolving to a `Uint8Array`, or `null` if absent.
   * @throws {TypeError} when `scope`, `service`, or `account` is not a valid
   *   string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"` (kernel `keyctl` unavailable),
   *   `"VAEL_LINUX_INVALID_INPUT"`, `"VAEL_LINUX_PERMISSION_DENIED"`,
   *   `"VAEL_LINUX_LIMIT_EXCEEDED"` (payload exceeds 32 767 bytes),
   *   `"VAEL_LINUX_INVALID_FORMAT"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { getSecret, isAvailable } from "vael:linux/keyring";
   *
   * if (isAvailable()) {
   *   const raw = await getSecret("session", "my-app", "alice");
   *   console.log(raw?.byteLength ?? null);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function getSecret(
    scope: KeyringScope,
    service: string,
    account: string,
  ): Promise<Uint8Array | null>;

  /**
   * Synchronously read secret bytes for `(service, account)` from `scope`.
   *
   * @param scope Kernel keyring scope.
   * @param service Service identifier.
   * @param account Account identifier.
   * @returns `Uint8Array`, or `null` if absent.
   * @throws {TypeError} when `scope`, `service`, or `account` is not a valid
   *   string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, `"VAEL_LINUX_LIMIT_EXCEEDED"`,
   *   `"VAEL_LINUX_INVALID_FORMAT"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { getSecretSync, isAvailable } from "vael:linux/keyring";
   *
   * if (isAvailable()) {
   *   console.log(getSecretSync("session", "my-app", "alice")?.byteLength ?? null);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function getSecretSync(
    scope: KeyringScope,
    service: string,
    account: string,
  ): Uint8Array | null;

  /**
   * Asynchronously read a UTF-8 secret string for `(service, account)` from `scope`.
   *
   * @param scope Kernel keyring scope.
   * @param service Service identifier.
   * @param account Account identifier.
   * @returns Promise resolving to the secret string, or `null` if absent.
   * @throws {TypeError} when `scope`, `service`, or `account` is not a valid
   *   string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, `"VAEL_LINUX_LIMIT_EXCEEDED"`,
   *   `"VAEL_LINUX_INVALID_FORMAT"` (non-UTF-8 payload or malformed kernel
   *   metadata), or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { getSecretString, isAvailable } from "vael:linux/keyring";
   *
   * if (isAvailable()) {
   *   console.log(await getSecretString("session", "my-app", "alice"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function getSecretString(
    scope: KeyringScope,
    service: string,
    account: string,
  ): Promise<string | null>;

  /**
   * Synchronously read a UTF-8 secret string for `(service, account)` from `scope`.
   *
   * @param scope Kernel keyring scope.
   * @param service Service identifier.
   * @param account Account identifier.
   * @returns Secret string, or `null` if absent.
   * @throws {TypeError} when `scope`, `service`, or `account` is not a valid
   *   string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, `"VAEL_LINUX_LIMIT_EXCEEDED"`,
   *   `"VAEL_LINUX_INVALID_FORMAT"` (non-UTF-8 payload or malformed kernel
   *   metadata), or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { getSecretStringSync, isAvailable } from "vael:linux/keyring";
   *
   * if (isAvailable()) {
   *   console.log(getSecretStringSync("session", "my-app", "alice"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function getSecretStringSync(
    scope: KeyringScope,
    service: string,
    account: string,
  ): string | null;

  /**
   * Asynchronously store or update secret bytes/string for `(service, account)`
   * in `scope`.
   *
   * @param scope Kernel keyring scope.
   * @param service Service identifier.
   * @param account Account identifier.
   * @param secret UTF-8 string or `Uint8Array` payload.
   * @throws {TypeError} when `scope`, `service`, or `account` is not a valid
   *   string, or `secret` is neither a string nor a `Uint8Array`.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, `"VAEL_LINUX_LIMIT_EXCEEDED"`
   *   (payload exceeds 32 767 bytes, the kernel `"user"` key cap, or
   *   `EDQUOT` quota), `"VAEL_LINUX_INVALID_FORMAT"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, saveSecret } from "vael:linux/keyring";
   *
   * if (isAvailable()) {
   *   await saveSecret("session", "my-app", "alice", "s3cr3t");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function saveSecret(
    scope: KeyringScope,
    service: string,
    account: string,
    secret: string | Uint8Array,
  ): Promise<void>;

  /**
   * Synchronously store or update secret bytes/string for `(service, account)`
   * in `scope`.
   *
   * @param scope Kernel keyring scope.
   * @param service Service identifier.
   * @param account Account identifier.
   * @param secret UTF-8 string or `Uint8Array` payload.
   * @throws {TypeError} when `scope`, `service`, or `account` is not a valid
   *   string, or `secret` is neither a string nor a `Uint8Array`.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, `"VAEL_LINUX_LIMIT_EXCEEDED"`
   *   (payload exceeds 32 767 bytes, the kernel `"user"` key cap, or
   *   `EDQUOT` quota), `"VAEL_LINUX_INVALID_FORMAT"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, saveSecretSync } from "vael:linux/keyring";
   *
   * if (isAvailable()) {
   *   saveSecretSync("session", "my-app", "alice", "s3cr3t");
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function saveSecretSync(
    scope: KeyringScope,
    service: string,
    account: string,
    secret: string | Uint8Array,
  ): void;

  /**
   * Asynchronously unlink and revoke the key for `(service, account)` in `scope`.
   *
   * @param scope Kernel keyring scope.
   * @param service Service identifier.
   * @param account Account identifier.
   * @returns Promise resolving to `true` if removed, `false` if absent.
   * @throws {TypeError} when `scope`, `service`, or `account` is not a valid
   *   string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, `"VAEL_LINUX_INVALID_FORMAT"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, removeSecret } from "vael:linux/keyring";
   *
   * if (isAvailable()) {
   *   console.log(await removeSecret("session", "my-app", "alice"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function removeSecret(
    scope: KeyringScope,
    service: string,
    account: string,
  ): Promise<boolean>;

  /**
   * Synchronously unlink and revoke the key for `(service, account)` in `scope`.
   *
   * @param scope Kernel keyring scope.
   * @param service Service identifier.
   * @param account Account identifier.
   * @returns `true` if removed, `false` if absent.
   * @throws {TypeError} when `scope`, `service`, or `account` is not a valid
   *   string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, `"VAEL_LINUX_INVALID_FORMAT"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, removeSecretSync } from "vael:linux/keyring";
   *
   * if (isAvailable()) {
   *   console.log(removeSecretSync("session", "my-app", "alice"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function removeSecretSync(
    scope: KeyringScope,
    service: string,
    account: string,
  ): boolean;

  /**
   * Asynchronously list all keys linked in `scope`.
   *
   * @param scope Kernel keyring scope.
   * @returns Promise resolving to an array of `KernelKeyEntry` records.
   * @throws {TypeError} when `scope` is not a valid `KeyringScope` string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, `"VAEL_LINUX_LIMIT_EXCEEDED"`
   *   (more than `4096` keys), `"VAEL_LINUX_INVALID_FORMAT"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, listKeys } from "vael:linux/keyring";
   *
   * if (isAvailable()) {
   *   console.log(await listKeys("session"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function listKeys(scope: KeyringScope): Promise<readonly KernelKeyEntry[]>;

  /**
   * Synchronously list all keys linked in `scope`.
   *
   * @param scope Kernel keyring scope.
   * @returns Frozen array of `KernelKeyEntry` records.
   * @throws {TypeError} when `scope` is not a valid `KeyringScope` string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_PERMISSION_DENIED"`, `"VAEL_LINUX_LIMIT_EXCEEDED"`
   *   (more than `4096` keys), `"VAEL_LINUX_INVALID_FORMAT"`, or
   *   `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, listKeysSync } from "vael:linux/keyring";
   *
   * if (isAvailable()) {
   *   console.log(listKeysSync("session"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function listKeysSync(scope: KeyringScope): readonly KernelKeyEntry[];

  /**
   * Asynchronously set an expiration timeout (in seconds, `0` to clear) on
   * `(service, account)` in `scope`.
   *
   * @param scope Kernel keyring scope.
   * @param service Service identifier.
   * @param account Account identifier.
   * @param timeoutSeconds Expiration duration in seconds (`0` clears timeout).
   * @throws {TypeError} when `scope`, `service`, or `account` is not a valid
   *   string, or `timeoutSeconds` is not a number.
   * @throws {RangeError} when `timeoutSeconds` is negative, non-integer,
   *   non-finite, or exceeds unsigned 32-bit integer bounds.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_PERMISSION_DENIED"`,
   *   `"VAEL_LINUX_INVALID_FORMAT"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, setKeyTimeout } from "vael:linux/keyring";
   *
   * if (isAvailable()) {
   *   await setKeyTimeout("session", "my-app", "alice", 300);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function setKeyTimeout(
    scope: KeyringScope,
    service: string,
    account: string,
    timeoutSeconds: number,
  ): Promise<void>;

  /**
   * Synchronously set an expiration timeout (in seconds, `0` to clear) on
   * `(service, account)` in `scope`.
   *
   * @param scope Kernel keyring scope.
   * @param service Service identifier.
   * @param account Account identifier.
   * @param timeoutSeconds Expiration duration in seconds (`0` clears timeout).
   * @throws {TypeError} when `scope`, `service`, or `account` is not a valid
   *   string, or `timeoutSeconds` is not a number.
   * @throws {RangeError} when `timeoutSeconds` is negative, non-integer,
   *   non-finite, or exceeds unsigned 32-bit integer bounds.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_LINUX_UNAVAILABLE"`, `"VAEL_LINUX_INVALID_INPUT"`,
   *   `"VAEL_LINUX_NOT_FOUND"`, `"VAEL_LINUX_PERMISSION_DENIED"`,
   *   `"VAEL_LINUX_INVALID_FORMAT"`, or `"VAEL_LINUX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, setKeyTimeoutSync } from "vael:linux/keyring";
   *
   * if (isAvailable()) {
   *   setKeyTimeoutSync("session", "my-app", "alice", 300);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function setKeyTimeoutSync(
    scope: KeyringScope,
    service: string,
    account: string,
    timeoutSeconds: number,
  ): void;
}
