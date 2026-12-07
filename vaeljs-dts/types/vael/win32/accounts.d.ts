/**
 * Local Windows user and group management (`NetAPI32.dll`).
 *
 * Available on native `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes
 * (not exposed in `wasm32` or `virtual-fs` sandboxes). On non-Windows hosts,
 * `isAvailable()` returns `false` and account operations reject/throw with
 * `code: "VAEL_UNSUPPORTED_PLATFORM"`. Enforces strict SAM username/groupname
 * validation and scrubs password strings. Installs no globals.
 *
 * @example
 * ```ts
 * import { getUser, isAvailable, listGroups, listUsers } from "vael:win32/accounts";
 *
 * if (isAvailable()) {
 *   const users = await listUsers();
 *   const groups = await listGroups();
 *   console.log(users.length, groups.length, await getUser("Administrator"));
 * }
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:win32/accounts" {
  /**
   * Local Windows user account descriptor.
   *
   * @since 0.0.0-alpha.8
   */
  export interface LocalUserInfo {
    /**
     * SAM account username.
     *
     * @since 0.0.0-alpha.8
     */
    readonly name: string;

    /**
     * User full display name, or `null`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly fullName: string | null;

    /**
     * Account comment/description, or `null`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly comment: string | null;

    /**
     * Configured home directory path, or `null`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly homeDir: string | null;

    /**
     * Whether the account is disabled (`UF_ACCOUNTDISABLE`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly disabled: boolean;

    /**
     * Whether the user cannot change their password (`UF_PASSWD_CANT_CHANGE`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly passwordCantChange: boolean;

    /**
     * Whether the password never expires (`UF_DONT_EXPIRE_PASSWD`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly dontExpirePassword: boolean;

    /**
     * Whether the account is currently locked out (`UF_LOCKOUT`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly lockout: boolean;

    /**
     * Elapsed password age in seconds.
     *
     * @since 0.0.0-alpha.8
     */
    readonly passwordAgeSecs: number;

    /**
     * Numeric privilege level (`0` = Guest, `1` = User, `2` = Administrator).
     *
     * @since 0.0.0-alpha.8
     */
    readonly privilege: number;
  }

  /**
   * Options for creating a local Windows user account via `createUser`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface CreateUserOptions {
    /**
     * SAM username (1..=256 chars, excluding SAM-disallowed punctuation).
     *
     * @since 0.0.0-alpha.8
     */
    name: string;

    /**
     * Initial account password (scrubbed internally after FFI call).
     *
     * @since 0.0.0-alpha.8
     */
    password: string;

    /**
     * Optional full display name.
     *
     * @since 0.0.0-alpha.8
     */
    fullName?: string;

    /**
     * Optional comment/description.
     *
     * @since 0.0.0-alpha.8
     */
    comment?: string;

    /**
     * Optional home directory path.
     *
     * @since 0.0.0-alpha.8
     */
    homeDir?: string;

    /**
     * Create the account in disabled state (default: `false`).
     *
     * @since 0.0.0-alpha.8
     */
    disabled?: boolean;

    /**
     * Set `UF_DONT_EXPIRE_PASSWD` (default: `false`).
     *
     * @since 0.0.0-alpha.8
     */
    dontExpirePassword?: boolean;
  }

  /**
   * Partial update options for `updateUser` / `updateUserSync`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface UpdateUserOptions {
    /**
     * New password (scrubbed internally after FFI call).
     *
     * @since 0.0.0-alpha.8
     */
    password?: string;

    /**
     * Updated comment/description.
     *
     * @since 0.0.0-alpha.8
     */
    comment?: string;

    /**
     * Updated home directory path.
     *
     * @since 0.0.0-alpha.8
     */
    homeDir?: string;

    /**
     * Enable (`false`) or disable (`true`) the account.
     *
     * @since 0.0.0-alpha.8
     */
    disabled?: boolean;
  }

  /**
   * Local Windows group descriptor.
   *
   * @since 0.0.0-alpha.8
   */
  export interface LocalGroupInfo {
    /**
     * Local group name.
     *
     * @since 0.0.0-alpha.8
     */
    readonly name: string;

    /**
     * Optional group comment/description, or `null`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly comment: string | null;
  }

  /**
   * Local group membership descriptor (`DOMAIN\Account`).
   *
   * @since 0.0.0-alpha.8
   */
  export interface LocalGroupMember {
    /**
     * Domain-qualified account name (for example `"MACHINE\\Alice"`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly domainAndName: string;
  }

  /**
   * Return `true` when running on Windows where `NetAPI32` local account APIs
   * are available.
   *
   * @returns `true` on Windows, `false` otherwise.
   * @example
   * ```ts
   * import { isAvailable } from "vael:win32/accounts";
   *
   * console.log(isAvailable());
   * ```
   * @since 0.0.0-alpha.8
   */
  export function isAvailable(): boolean;

  /**
   * Asynchronously enumerate local Windows user accounts.
   *
   * @returns Array of local user descriptors.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid SAM username/group name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` when the target user or group does not exist,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on `NetAPI32` failure.
   * @example
   * ```ts
   * import { listUsers } from "vael:win32/accounts";
   *
   * const users = await listUsers();
   * console.log(users.map((u) => u.name));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function listUsers(): Promise<readonly LocalUserInfo[]>;

  /**
   * Synchronously enumerate local Windows user accounts.
   *
   * @returns Array of local user descriptors.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid SAM username/group name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` when the target user or group does not exist,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on `NetAPI32` failure.
   * @example
   * ```ts
   * import { listUsersSync } from "vael:win32/accounts";
   *
   * console.log(listUsersSync().length);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function listUsersSync(): readonly LocalUserInfo[];

  /**
   * Asynchronously look up a single local Windows user by name (`null` if missing).
   *
   * @param name SAM username.
   * @returns User descriptor, or `null` if not found.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid SAM username/group name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` when the target user or group does not exist,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on `NetAPI32` failure.
   * @example
   * ```ts
   * import { getUser } from "vael:win32/accounts";
   *
   * console.log(await getUser("Administrator"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function getUser(name: string): Promise<LocalUserInfo | null>;

  /**
   * Synchronously look up a single local Windows user by name (`null` if missing).
   *
   * @param name SAM username.
   * @returns User descriptor, or `null` if not found.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid SAM username/group name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` when the target user or group does not exist,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on `NetAPI32` failure.
   * @example
   * ```ts
   * import { getUserSync } from "vael:win32/accounts";
   *
   * console.log(getUserSync("Guest")?.disabled);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function getUserSync(name: string): LocalUserInfo | null;

  /**
   * Asynchronously create a local Windows user account.
   *
   * @param options Account creation parameters.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid SAM username/group name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` when the target user or group does not exist,
   *   `"VAEL_WIN32_ALREADY_EXISTS"` when creating an existing user or group,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on `NetAPI32` failure.
   * @example
   * ```ts
   * import { createUser } from "vael:win32/accounts";
   *
   * await createUser({
   *   name: "vael_runner",
   *   password: "ChangeMe!12345",
   *   comment: "Automation account",
   *   dontExpirePassword: true,
   * });
   * ```
   * @since 0.0.0-alpha.8
   */
  export function createUser(options: CreateUserOptions): Promise<void>;

  /**
   * Synchronously create a local Windows user account.
   *
   * @param options Account creation parameters.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid SAM username/group name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` when the target user or group does not exist,
   *   `"VAEL_WIN32_ALREADY_EXISTS"` when creating an existing user or group,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on `NetAPI32` failure.
   * @example
   * ```ts
   * import { createUserSync } from "vael:win32/accounts";
   *
   * createUserSync({ name: "vael_runner", password: "ChangeMe!12345", disabled: true });
   * ```
   * @since 0.0.0-alpha.8
   */
  export function createUserSync(options: CreateUserOptions): void;

  /**
   * Asynchronously update properties of an existing local Windows user.
   *
   * @param name SAM username.
   * @param options Fields to update.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid SAM username/group name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` when the target user or group does not exist,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on `NetAPI32` failure.
   * @example
   * ```ts
   * import { updateUser } from "vael:win32/accounts";
   *
   * await updateUser("vael_runner", { disabled: false, comment: "Active runner" });
   * ```
   * @since 0.0.0-alpha.8
   */
  export function updateUser(name: string, options: UpdateUserOptions): Promise<void>;

  /**
   * Synchronously update properties of an existing local Windows user.
   *
   * @param name SAM username.
   * @param options Fields to update.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid SAM username/group name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` when the target user or group does not exist,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on `NetAPI32` failure.
   * @example
   * ```ts
   * import { updateUserSync } from "vael:win32/accounts";
   *
   * updateUserSync("vael_runner", { disabled: true });
   * ```
   * @since 0.0.0-alpha.8
   */
  export function updateUserSync(name: string, options: UpdateUserOptions): void;

  /**
   * Asynchronously delete a local Windows user account.
   *
   * @param name SAM username.
   * @returns `true` if deleted, `false` if absent.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid SAM username/group name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` when the target user or group does not exist,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on `NetAPI32` failure.
   * @example
   * ```ts
   * import { deleteUser } from "vael:win32/accounts";
   *
   * console.log(await deleteUser("vael_runner"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function deleteUser(name: string): Promise<boolean>;

  /**
   * Synchronously delete a local Windows user account.
   *
   * @param name SAM username.
   * @returns `true` if deleted, `false` if absent.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid SAM username/group name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` when the target user or group does not exist,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on `NetAPI32` failure.
   * @example
   * ```ts
   * import { deleteUserSync } from "vael:win32/accounts";
   *
   * console.log(deleteUserSync("vael_runner"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function deleteUserSync(name: string): boolean;

  /**
   * Asynchronously enumerate local Windows groups.
   *
   * @returns Array of local group descriptors.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid SAM username/group name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` when the target user or group does not exist,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on `NetAPI32` failure.
   * @example
   * ```ts
   * import { listGroups } from "vael:win32/accounts";
   *
   * const groups = await listGroups();
   * console.log(groups.map((g) => g.name));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function listGroups(): Promise<readonly LocalGroupInfo[]>;

  /**
   * Synchronously enumerate local Windows groups.
   *
   * @returns Array of local group descriptors.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid SAM username/group name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` when the target user or group does not exist,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on `NetAPI32` failure.
   * @example
   * ```ts
   * import { listGroupsSync } from "vael:win32/accounts";
   *
   * console.log(listGroupsSync().length);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function listGroupsSync(): readonly LocalGroupInfo[];

  /**
   * Asynchronously look up a single local Windows group by name (`null` if missing).
   *
   * @param name Local group name.
   * @returns Group descriptor, or `null` if not found.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid SAM username/group name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` when the target user or group does not exist,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on `NetAPI32` failure.
   * @example
   * ```ts
   * import { getGroup } from "vael:win32/accounts";
   *
   * console.log(await getGroup("Administrators"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function getGroup(name: string): Promise<LocalGroupInfo | null>;

  /**
   * Synchronously look up a single local Windows group by name (`null` if missing).
   *
   * @param name Local group name.
   * @returns Group descriptor, or `null` if not found.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid SAM username/group name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` when the target user or group does not exist,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on `NetAPI32` failure.
   * @example
   * ```ts
   * import { getGroupSync } from "vael:win32/accounts";
   *
   * console.log(getGroupSync("Users")?.name);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function getGroupSync(name: string): LocalGroupInfo | null;

  /**
   * Asynchronously create a local Windows group.
   *
   * @param name Local group name.
   * @param comment Optional group description.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid SAM username/group name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` when the target user or group does not exist,
   *   `"VAEL_WIN32_ALREADY_EXISTS"` when creating an existing user or group,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on `NetAPI32` failure.
   * @example
   * ```ts
   * import { createGroup } from "vael:win32/accounts";
   *
   * await createGroup("VaelOperators", "Operators group");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function createGroup(name: string, comment?: string): Promise<void>;

  /**
   * Synchronously create a local Windows group.
   *
   * @param name Local group name.
   * @param comment Optional group description.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid SAM username/group name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` when the target user or group does not exist,
   *   `"VAEL_WIN32_ALREADY_EXISTS"` when creating an existing user or group,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on `NetAPI32` failure.
   * @example
   * ```ts
   * import { createGroupSync } from "vael:win32/accounts";
   *
   * createGroupSync("VaelOperators", "Operators group");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function createGroupSync(name: string, comment?: string): void;

  /**
   * Asynchronously delete a local Windows group.
   *
   * @param name Local group name.
   * @returns `true` if deleted, `false` if absent.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid SAM username/group name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` when the target user or group does not exist,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on `NetAPI32` failure.
   * @example
   * ```ts
   * import { deleteGroup } from "vael:win32/accounts";
   *
   * console.log(await deleteGroup("VaelOperators"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function deleteGroup(name: string): Promise<boolean>;

  /**
   * Synchronously delete a local Windows group.
   *
   * @param name Local group name.
   * @returns `true` if deleted, `false` if absent.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid SAM username/group name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` when the target user or group does not exist,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on `NetAPI32` failure.
   * @example
   * ```ts
   * import { deleteGroupSync } from "vael:win32/accounts";
   *
   * console.log(deleteGroupSync("VaelOperators"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function deleteGroupSync(name: string): boolean;

  /**
   * Asynchronously list members of a local Windows group.
   *
   * @param group Local group name.
   * @returns Array of group member descriptors.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid SAM username/group name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` when the target user or group does not exist,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on `NetAPI32` failure.
   * @example
   * ```ts
   * import { listGroupMembers } from "vael:win32/accounts";
   *
   * console.log(await listGroupMembers("Administrators"));
   * ```
   * @since 0.0.0-alpha.8
   */
  export function listGroupMembers(group: string): Promise<readonly LocalGroupMember[]>;

  /**
   * Synchronously list members of a local Windows group.
   *
   * @param group Local group name.
   * @returns Array of group member descriptors.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid SAM username/group name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` when the target user or group does not exist,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on `NetAPI32` failure.
   * @example
   * ```ts
   * import { listGroupMembersSync } from "vael:win32/accounts";
   *
   * console.log(listGroupMembersSync("Users").length);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function listGroupMembersSync(group: string): readonly LocalGroupMember[];

  /**
   * Asynchronously add a user or domain account to a local Windows group.
   *
   * @param group Local group name.
   * @param member Account name or `"DOMAIN\\Account"`.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid SAM username/group name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` when the target user or group does not exist,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on `NetAPI32` failure.
   * @example
   * ```ts
   * import { addGroupMember } from "vael:win32/accounts";
   *
   * await addGroupMember("VaelOperators", "vael_runner");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function addGroupMember(group: string, member: string): Promise<void>;

  /**
   * Synchronously add a user or domain account to a local Windows group.
   *
   * @param group Local group name.
   * @param member Account name or `"DOMAIN\\Account"`.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid SAM username/group name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` when the target user or group does not exist,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on `NetAPI32` failure.
   * @example
   * ```ts
   * import { addGroupMemberSync } from "vael:win32/accounts";
   *
   * addGroupMemberSync("VaelOperators", "vael_runner");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function addGroupMemberSync(group: string, member: string): void;

  /**
   * Asynchronously remove a user or domain account from a local Windows group.
   *
   * @param group Local group name.
   * @param member Account name or `"DOMAIN\\Account"`.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid SAM username/group name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` when the target user or group does not exist,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on `NetAPI32` failure.
   * @example
   * ```ts
   * import { removeGroupMember } from "vael:win32/accounts";
   *
   * await removeGroupMember("VaelOperators", "vael_runner");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function removeGroupMember(group: string, member: string): Promise<void>;

  /**
   * Synchronously remove a user or domain account from a local Windows group.
   *
   * @param group Local group name.
   * @param member Account name or `"DOMAIN\\Account"`.
   * @throws {TypeError} if argument types are invalid or an options object is a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` on invalid SAM username/group name,
   *   `"VAEL_WIN32_ACCESS_DENIED"` when administrator privileges are required,
   *   `"VAEL_WIN32_NOT_FOUND"` when the target user or group does not exist,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if enumeration exceeds bounds, or
   *   `"VAEL_WIN32_SYSTEM"` on `NetAPI32` failure.
   * @example
   * ```ts
   * import { removeGroupMemberSync } from "vael:win32/accounts";
   *
   * removeGroupMemberSync("VaelOperators", "vael_runner");
   * ```
   * @since 0.0.0-alpha.8
   */
  export function removeGroupMemberSync(group: string, member: string): void;
}
