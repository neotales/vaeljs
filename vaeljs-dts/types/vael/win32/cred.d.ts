/**
 * Windows Credential Manager (`advapi32.dll`) generic credential storage.
 *
 * Available on native `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes
 * (not exposed in `wasm32` or `virtual-fs` sandboxes). On non-Windows hosts,
 * `isAvailable()` returns `false` and credential operations reject/throw with
 * `code: "VAEL_UNSUPPORTED_PLATFORM"`. Uses the `{service}/{account}` target
 * naming convention (with an optional explicit `targetName` override) and
 * scrubs secret bytes on drop. Installs no globals.
 *
 * Note on naming/shape vs the portable facade: this module takes a
 * target bag (`{ service, account }`) as its first argument, unlike
 * `vael:os/keyring` which takes positional `(service, account, ...)`.
 * Entry `service`/`account` are nullable here (explicit
 * `targetName` credentials may have neither) and entries carry
 * extra fields (`targetName`, `comment`, `persistence`, `userName`)
 * that the facade does not expose. Verb naming follows the family
 * convention documented per module (`removeSecret` here,
 * `deleteService`/`deleteTask`/`deleteKey` in sibling modules).
 *
 * @example
 * ```ts
 * import {
 *   getSecretString,
 *   isAvailable,
 *   listAccounts,
 *   removeSecret,
 *   saveSecret,
 * } from "vael:win32/cred";
 *
 * if (isAvailable()) {
 *   await saveSecret({ service: "vael-cli", account: "ci-bot" }, "token-xyz");
 *   console.log(await listAccounts("vael-cli"));
 *   console.log(await getSecretString({ service: "vael-cli", account: "ci-bot" }));
 *   await removeSecret({ service: "vael-cli", account: "ci-bot" });
 * }
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:win32/cred" {
  /**
   * Windows Credential Manager persistence scope (`CRED_PERSIST_*`).
   * Unrecognized OS values surface as `` `unknown(<raw u32>)` `` and
   * round-trip verbatim on save; they are never silently reported
   * as `"local-machine"`.
   *
   * @since 0.0.0-alpha.8
   */
  export type CredPersistence =
    | "session"
    | "local-machine"
    | "enterprise"
    | `unknown(${number})`;

  /**
   * Target selector identifying a generic Windows credential either by
   * `targetName` or by `(service, account)` (`"{service}/{account}"`).
   *
   * @since 0.0.0-alpha.8
   */
  export interface CredTarget {
    /**
     * Explicit Credential Manager `TargetName` overriding `service`/`account`.
     *
     * @since 0.0.0-alpha.8
     */
    targetName?: string;

    /**
     * Logical service name combined with `account` as `"{service}/{account}"`.
     *
     * @since 0.0.0-alpha.8
     */
    service?: string;

    /**
     * Logical account name combined with `service` as `"{service}/{account}"`.
     *
     * @since 0.0.0-alpha.8
     */
    account?: string;
  }

  /**
   * Options for saving a generic credential via `saveSecret` / `saveSecretSync`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface SaveSecretOptions extends CredTarget {
    /**
     * Optional `UserName` metadata stored on the credential (defaults to `account`).
     *
     * @since 0.0.0-alpha.8
     */
    userName?: string;

    /**
     * Optional human-readable comment attached to the credential.
     *
     * @since 0.0.0-alpha.8
     */
    comment?: string;

    /**
     * Credential persistence scope (default: `"local-machine"`).
     *
     * @since 0.0.0-alpha.8
     */
    persistence?: CredPersistence;
  }

  /**
   * Enumerated generic credential metadata (secret payload omitted).
   *
   * @since 0.0.0-alpha.8
   */
  export interface CredEntry {
    /**
     * Full Credential Manager `TargetName`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly targetName: string;

    /**
     * Parsed service prefix when `targetName` follows `"{service}/{account}"`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly service: string | null;

    /**
     * Parsed account suffix when `targetName` follows `"{service}/{account}"`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly account: string | null;

    /**
     * Stored `UserName` metadata field, or `null`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly userName: string | null;

    /**
     * Stored `Comment` metadata field, or `null`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly comment: string | null;

    /**
     * Credential persistence scope.
     *
     * @since 0.0.0-alpha.8
     */
    readonly persistence: CredPersistence;

    /**
     * Last modification timestamp in Unix epoch milliseconds, or `null`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly lastWrittenUnixMs: number | null;
  }

  /**
   * Retrieved generic credential record including raw secret bytes.
   *
   * @since 0.0.0-alpha.8
   */
  export interface CredSecret extends CredEntry {
    /**
     * Raw secret payload bytes (maximum 2,560 bytes per Windows Credential Manager limits).
     *
     * @since 0.0.0-alpha.8
     */
    readonly secret: Uint8Array;
  }

  /**
   * Return `true` when running on Windows where Credential Manager APIs are available.
   *
   * @returns `true` on Windows, `false` on all other operating systems.
   * @example
   * ```ts
   * import { isAvailable } from "vael:win32/cred";
   *
   * if (!isAvailable()) {
   *   console.log("Credential Manager unavailable on this OS");
   * }
   * ```
   * @since 0.0.0-alpha.8
   */
  export function isAvailable(): boolean;

  /**
   * Asynchronously read a generic credential and its secret bytes.
   *
   * @param target Target selector (`targetName` or `service` + `account`).
   * @returns Credential record with secret bytes, or `null` if not found.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid target/service/options,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if credential enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Credential Manager failure.
   * @example
   * ```ts
   * import { getSecret } from "vael:win32/cred";
   *
   * const entry = await getSecret({ service: "vael-cli", account: "ci-bot" });
   * console.log(entry?.secret.byteLength ?? 0);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function getSecret(target: CredTarget): Promise<CredSecret | null>;

  /**
   * Synchronously read a generic credential and its secret bytes.
   *
   * @param target Target selector (`targetName` or `service` + `account`).
   * @returns Credential record with secret bytes, or `null` if not found.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid target/service/options,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if credential enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Credential Manager failure.
   * @example
   * ```ts
   * import { getSecretSync } from "vael:win32/cred";
   *
   * const entry = getSecretSync({ targetName: "my-app/api-key" });
   * console.log(entry !== null);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function getSecretSync(target: CredTarget): CredSecret | null;

  /**
   * Asynchronously read a generic credential decoded as UTF-8 text.
   *
   * @param target Target selector (`targetName` or `service` + `account`).
   * @returns Secret UTF-8 string, or `null` if not found.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid target/service/options,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if credential enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Credential Manager failure.
   * @example
   * ```ts
   * import { getSecretString } from "vael:win32/cred";
   *
   * const token = await getSecretString({ service: "vael-cli", account: "ci-bot" });
   * console.log(token !== null);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function getSecretString(target: CredTarget): Promise<string | null>;

  /**
   * Synchronously read a generic credential decoded as UTF-8 text.
   *
   * @param target Target selector (`targetName` or `service` + `account`).
   * @returns Secret UTF-8 string, or `null` if not found.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid target/service/options,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if credential enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Credential Manager failure.
   * @example
   * ```ts
   * import { getSecretStringSync } from "vael:win32/cred";
   *
   * const token = getSecretStringSync({ service: "vael-cli", account: "ci-bot" });
   * console.log(token !== null);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function getSecretStringSync(target: CredTarget): string | null;

  /**
   * Asynchronously store or update a generic credential in Windows Credential Manager.
   *
   * @param options Target and persistence options.
   * @param secret Secret string or bytes (up to 2,560 bytes).
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {RangeError} if a secret exceeds 2,560 bytes (`CRED_MAX_CREDENTIAL_BLOB_SIZE`).
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid target/service/options,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if credential enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Credential Manager failure.
   * @example
   * ```ts
   * import { saveSecret } from "vael:win32/cred";
   *
   * await saveSecret(
   *   { service: "vael-cli", account: "ci-bot", persistence: "local-machine" },
   *   "secret-value",
   * );
   * ```
   * @since 0.0.0-alpha.8
   */
  export function saveSecret(
    options: SaveSecretOptions,
    secret: string | Uint8Array,
  ): Promise<void>;

  /**
   * Synchronously store or update a generic credential in Windows Credential Manager.
   *
   * @param options Target and persistence options.
   * @param secret Secret string or bytes (up to 2,560 bytes).
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {RangeError} if a secret exceeds 2,560 bytes (`CRED_MAX_CREDENTIAL_BLOB_SIZE`).
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid target/service/options,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if credential enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Credential Manager failure.
   * @example
   * ```ts
   * import { saveSecretSync } from "vael:win32/cred";
   *
   * saveSecretSync({ service: "vael-cli", account: "ci-bot" }, new Uint8Array([1, 2, 3]));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function saveSecretSync(
    options: SaveSecretOptions,
    secret: string | Uint8Array,
  ): void;

  /**
   * Asynchronously delete a generic credential.
   *
   * @param target Target selector (`targetName` or `service` + `account`).
   * @returns `true` if deleted, `false` if the credential did not exist.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid target/service/options,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if credential enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Credential Manager failure.
   * @example
   * ```ts
   * import { removeSecret } from "vael:win32/cred";
   *
   * const removed = await removeSecret({ service: "vael-cli", account: "ci-bot" });
   * console.log(removed);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function removeSecret(target: CredTarget): Promise<boolean>;

  /**
   * Synchronously delete a generic credential.
   *
   * @param target Target selector (`targetName` or `service` + `account`).
   * @returns `true` if deleted, `false` if the credential did not exist.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid target/service/options,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if credential enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Credential Manager failure.
   * @example
   * ```ts
   * import { removeSecretSync } from "vael:win32/cred";
   *
   * console.log(removeSecretSync({ targetName: "vael-cli/ci-bot" }));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function removeSecretSync(target: CredTarget): boolean;

  /**
   * Asynchronously enumerate stored generic credentials (metadata only).
   *
   * @param service Optional service prefix filter (`"{service}/*"`).
   * @returns Array of credential metadata descriptors.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid target/service/options,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if credential enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Credential Manager failure.
   * @example
   * ```ts
   * import { listSecrets } from "vael:win32/cred";
   *
   * const items = await listSecrets("vael-cli");
   * console.log(items.map((item) => item.targetName));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function listSecrets(service?: string): Promise<readonly CredEntry[]>;

  /**
   * Synchronously enumerate stored generic credentials (metadata only).
   *
   * @param service Optional service prefix filter (`"{service}/*"`).
   * @returns Array of credential metadata descriptors.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid target/service/options,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if credential enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Credential Manager failure.
   * @example
   * ```ts
   * import { listSecretsSync } from "vael:win32/cred";
   *
   * console.log(listSecretsSync().length);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function listSecretsSync(service?: string): readonly CredEntry[];

  /**
   * Asynchronously list account names stored under `service` (`"{service}/{account}"`).
   *
   * @param service Service prefix name.
   * @returns Account names registered for `service`.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid target/service/options,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if credential enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Credential Manager failure.
   * @example
   * ```ts
   * import { listAccounts } from "vael:win32/cred";
   *
   * const accounts = await listAccounts("vael-cli");
   * console.log(accounts);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function listAccounts(service: string): Promise<readonly string[]>;

  /**
   * Synchronously list account names stored under `service` (`"{service}/{account}"`).
   *
   * @param service Service prefix name.
   * @returns Account names registered for `service`.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid target/service/options,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if credential enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on Win32 Credential Manager failure.
   * @example
   * ```ts
   * import { listAccountsSync } from "vael:win32/cred";
   *
   * console.log(listAccountsSync("vael-cli"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function listAccountsSync(service: string): readonly string[];
}
