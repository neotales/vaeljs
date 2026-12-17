/**
 * `vael:keepass` — headless KeePass KDBX 4.1 vault access.
 *
 * Available on native `vjs` and native `vjs-lite`. The module is absent on
 * `wasm32`. File helpers have the host's filesystem authority, the same as
 * `vael:fs`; they are not a sandbox. In `virtual-fs` mode the byte helpers
 * still work and the file helpers throw `VAEL_KEEPASS_UNSUPPORTED`.
 *
 * Passwords, protected field values, OTP seeds, and key-file bytes are never
 * snapshot fields. A snapshot carries a protected length and an explicit
 * `reveal*` method is the only read path. JavaScript strings cannot be
 * zeroized; the Rust temporary is wiped after the copy, and the JavaScript
 * string is the copy.
 *
 * A new database writes KDBX 4.1 with Argon2id, AES-256-CBC, and GZip. An
 * opened database preserves its captured writer settings unless the caller
 * passes `preset: "recommended"`. Argon2 runs on the calling thread; the
 * synchronous methods therefore block the isolate for the whole KDF.
 *
 * @since 0.0.0-alpha.10
 */
declare module "vael:keepass" {
  /**
   * Stable machine-readable failure category.
   * @since 0.0.0-alpha.10
   */
  export type KeePassErrorCode =
    | "VAEL_KEEPASS_TRUNCATED"
    | "VAEL_KEEPASS_MALFORMED"
    | "VAEL_KEEPASS_UNSUPPORTED"
    | "VAEL_KEEPASS_LIMIT"
    | "VAEL_KEEPASS_AUTH"
    | "VAEL_KEEPASS_INVALID"
    | "VAEL_KEEPASS_IO"
    | "VAEL_KEEPASS_CANCELLED"
    | "VAEL_KEEPASS_CLOSED"
    | "VAEL_KEEPASS_NOT_FOUND"
    | "VAEL_KEEPASS_LOSSY"
    | "VAEL_KEEPASS_CYCLE"
    | "VAEL_KEEPASS_UNSAFE_PATH"
    | "VAEL_KEEPASS_RANDOM"
    | "VAEL_KEEPASS_INTERNAL";

  /**
   * Argon2 parameter that exceeded the handle's read budget.
   * @since 0.0.0-alpha.10
   */
  export type KeePassLimitParameter =
    | "argon2Memory"
    | "argon2Time"
    | "argon2Lanes"
    | "argon2Work";

  /**
   * Numeric details for an Argon2 resource-limit failure.
   * @since 0.0.0-alpha.10
   */
  export interface KeePassLimitDetail {
    /** Parameter that exceeded the budget. */
    parameter: KeePassLimitParameter;
    /** Observed value, or `"overflow"` above `Number.MAX_SAFE_INTEGER`. */
    actual: number | "overflow";
    /** Configured ceiling. */
    maximum: number;
  }

  /**
   * Filesystem failure reason.
   * @since 0.0.0-alpha.10
   */
  export type KeePassIoReason =
    | "not-found"
    | "permission"
    | "is-directory"
    | "io";

  /**
   * Master-key material. At least one of `password` and `keyFile` is required.
   *
   * `keyFilePath` is accepted only by `openFile` and `saveFile`. A 32-byte
   * `keyFile` is itself the key component. This module does not write XML key
   * files, and it never returns the derived 32-byte component.
   *
   * @example
   * ```ts
   * import { create } from "vael:keepass";
   * const db = create();
   * const bytes = db.saveSync({ password: "correct horse battery staple" });
   * db.close();
   * void bytes;
   * ```
   * @since 0.0.0-alpha.10
   */
  export interface KeePassCredentials {
    /** Master password. An empty string is rejected. */
    password?: string;
    /** Raw key-file bytes. */
    keyFile?: Uint8Array;
    /** Native key-file path. File helpers only. */
    keyFilePath?: string;
  }

  /**
   * Outer cipher.
   * @since 0.0.0-alpha.10
   */
  export type KeePassCipher = "aes" | "chacha20";
  /**
   * Key-derivation function.
   * @since 0.0.0-alpha.10
   */
  export type KeePassKdf = "argon2id" | "argon2d" | "aes";
  /**
   * Payload compression.
   * @since 0.0.0-alpha.10
   */
  export type KeePassCompression = "gzip" | "none";
  /**
   * Writer preset.
   * @since 0.0.0-alpha.10
   */
  export type KeePassSavePreset = "recommended" | "compatible" | "preserve" | "kdbx3";

  /**
   * Writer settings. `preserve` is the default.
   * @since 0.0.0-alpha.10
   */
  export interface KeePassSaveOptions {
    /**
     * `preserve`: reuse the settings captured at open; a new database uses
     * `recommended`. `recommended`: KDBX 4.1, Argon2id, AES-256-CBC, GZip,
     * 64 MiB, time 2, one lane. `compatible`: AES-KDF, 600 000 rounds, GZip.
     * `compatible` is weaker and is explicit only.
     */
    preset?: KeePassSavePreset;
    /** Outer cipher. */
    cipher?: KeePassCipher;
    /** KDF. Argon2d is weaker against side channels. */
    kdf?: KeePassKdf;
    /** Compression. */
    compression?: KeePassCompression;
    /** Argon2 memory in kibibytes. */
    argon2MemoryKib?: number;
    /** Argon2 passes. */
    argon2Time?: number;
    /** Argon2 lanes. */
    argon2Lanes?: number;
    /** AES-KDF rounds. */
    aesKdfRounds?: number;
  }

  /**
   * Read-budget profile. `standard` is tighter than the crate baseline.
   *
   * `"trusted"` raises the ceilings to the crate maximum: up to 1 GiB of
   * Argon2 memory, 100 million AES-KDF rounds, and 64 MiB of decompressed XML.
   * Use it only for vaults you control locally; an untrusted script can spend
   * that much work.
   * @since 0.0.0-alpha.10
   */
  export type KeePassLimitsProfile = "standard" | "trusted";

  /**
   * Partial limit override. Every field may only lower the selected profile.
   *
   * @example
   * ```ts
   * import { create } from "vael:keepass";
   * const db = create({ limits: { maxInputBytes: 1024 * 1024 } });
   * db.close();
   * ```
   * @since 0.0.0-alpha.10
   */
  export interface KeePassLimits {
    /**
     * Maximum complete input size, and the maximum saved KDBX output size.
     * `setAttachment` reserves framing headroom so an accepted pool cannot
     * exceed this cap only after the KDF runs.
     */
    maxInputBytes?: number;
    /** Maximum outer-header size. */
    maxHeaderBytes?: number;
    /** Maximum AES-KDF rounds. */
    maxAesKdfRounds?: number;
    /** Maximum Argon2 memory in kibibytes. */
    maxArgon2MemoryKib?: number;
    /** Maximum Argon2 time cost. */
    maxArgon2Time?: number;
    /** Maximum Argon2 lanes. */
    maxArgon2Lanes?: number;
    /** Maximum Argon2 work. */
    maxArgon2WorkKibPasses?: number;
    /** Maximum decompressed payload bytes. */
    maxDecompressedBytes?: number;
    /** Maximum block count. */
    maxBlocks?: number;
    /** Maximum individual block size. */
    maxBlockBytes?: number;
    /** Maximum XML characters. */
    maxXmlChars?: number;
    /** Maximum XML depth. */
    maxXmlDepth?: number;
    /** Maximum binary-pool bytes. */
    maxBinaryBytes?: number;
    /** Maximum binary-pool record count. */
    maxBinaryRecords?: number;
    /**
     * Maximum groups plus live entries. History snapshots are not counted;
     * they are bounded by `historyMaxItems` and `historyMaxSize`. Creating or
     * restoring a node past this cap throws `KeePassError` with
     * `VAEL_KEEPASS_LIMIT`.
     */
    maxEntries?: number;
  }

  /**
   * Open options.
   * @since 0.0.0-alpha.10
   */
  export interface OpenOptions {
    /** Default `"standard"`. `"trusted"` is the crate ceiling. */
    profile?: KeePassLimitsProfile;
    /** Lower-only overrides for the selected profile. */
    limits?: KeePassLimits;
  }

  /**
   * Create options.
   * @since 0.0.0-alpha.10
   */
  export interface CreateOptions extends OpenOptions {
    /** Database name. */
    name?: string;
    /** Database description. */
    description?: string;
  }

  /**
   * Lowercase hex UUID without dashes.
   * @since 0.0.0-alpha.10
   */
  export type KeePassUuid = string;

  /**
   * KeePass timestamps. Unix milliseconds; KDBX stores seconds, so values are
   * truncated toward zero.
   * @since 0.0.0-alpha.10
   */
  export interface KeePassTimes {
    /** Creation time. */
    created: number;
    /** Last modification time. */
    modified: number;
    /** Last access time. */
    accessed: number;
    /** Expiry time, or `null` when disabled. */
    expires: number | null;
    /** Usage count. */
    usageCount: number;
    /** Location-change time. */
    locationChanged: number;
  }

  /**
   * A protected value in a snapshot.
   * @since 0.0.0-alpha.10
   */
  export interface ProtectedField {
    /** Always `true`. */
    protected: true;
    /** Plaintext length in bytes. */
    length: number;
  }

  /**
   * A plain custom field.
   * @since 0.0.0-alpha.10
   */
  export interface PlainField {
    /** Field key. */
    key: string;
    /** Field value. */
    value: string;
    /** Always `false`. */
    protected: false;
  }

  /**
   * A redacted entry snapshot.
   * @since 0.0.0-alpha.10
   */
  export interface EntryInfo {
    /** Always `"entry"`. */
    kind: "entry";
    /** Entry UUID. */
    uuid: KeePassUuid;
    /** Parent group UUID. */
    parentUuid: KeePassUuid;
    /** Root-relative path using `/`. Does not repeat the root name. */
    path: string;
    /** Title. `"[protected]"` when `meta.protectTitle` is set or the `Title` field is protected. */
    title: string;
    /** `null` when `meta.protectUsername` is set. */
    username: string | null;
    /** Password length only. Read it with `revealPassword`. */
    password: ProtectedField;
    /** `null` when `meta.protectUrl` is set. */
    url: string | null;
    /** `null` when `meta.protectNotes` is set. */
    notes: string | null;
    /** Tags. */
    tags: string[];
    /** Standard icon id. */
    iconId: number;
    /** Custom icon UUID or `null`. */
    customIconId: KeePassUuid | null;
    /** Timestamps. */
    times: KeePassTimes;
    /** Custom fields only. Protected values are `ProtectedField`. */
    fields: Array<PlainField | (ProtectedField & { key: string })>;
    /** Attachment metadata. Bytes are available through `revealAttachment`. */
    attachments: Array<{ name: string; protected: boolean; length: number }>;
    /** Number of history snapshots. */
    historyCount: number;
    /** Whether fallback OTP reading would find a field. */
    hasOtp: boolean;
    /** Whether the whole vault is losslessly saveable. */
    canSaveLosslessly: boolean;
  }

  /**
   * A group snapshot.
   * @since 0.0.0-alpha.10
   */
  export interface GroupInfo {
    /** Always `"group"`. */
    kind: "group";
    /** Group UUID. */
    uuid: KeePassUuid;
    /** Parent group UUID, or `null` for the root. */
    parentUuid: KeePassUuid | null;
    /** Root-relative path using `/`; empty for the root. */
    path: string;
    /** Group name. */
    name: string;
    /** Group notes. */
    notes: string;
    /** Tags. */
    tags: string[];
    /** Standard icon id. */
    iconId: number;
    /** Custom icon UUID or `null`. */
    customIconId: KeePassUuid | null;
    /** Expansion state. */
    isExpanded: boolean;
    /** Timestamps. */
    times: KeePassTimes;
    /** Direct entry count. */
    entryCount: number;
    /** Direct child group count. */
    groupCount: number;
  }

  /**
   * Database metadata without secrets.
   * @since 0.0.0-alpha.10
   */
  export interface DatabaseMeta {
    /** Database name. */
    name: string;
    /** Database description. */
    description: string;
    /** Generator string. */
    generator: string;
    /** Whether the recycle bin is enabled. */
    recycleBinEnabled: boolean;
    /** Recycle-bin UUID or `null`. */
    recycleBinUuid: KeePassUuid | null;
    /** History item limit, or `null` for unlimited. */
    historyMaxItems: number | null;
    /** History byte limit, or `null` for unlimited. */
    historyMaxSize: number | null;
    /** Whether titles are protected in memory. */
    protectTitle: boolean;
    /** Whether usernames are protected in memory. */
    protectUsername: boolean;
    /** Whether passwords are protected in memory. */
    protectPassword: boolean;
    /** Whether URLs are protected in memory. */
    protectUrl: boolean;
    /** Whether notes are protected in memory. */
    protectNotes: boolean;
    /** Whether the vault is losslessly saveable. */
    canSaveLosslessly: boolean;
    /** KDF captured at load, or `null` for a created vault. */
    loadedKdf: KeePassKdf | null;
    /** Cipher captured at load, or `null` for a created vault. */
    loadedCipher: KeePassCipher | null;
    /** Compression captured at load, or `null` for a created vault. */
    loadedCompression: KeePassCompression | null;
    /**
     * Container version captured at open (`"3.1"`, `"4.0"`, or `"4.1"`), or `null` for a vault created here.
     * `preserve` on a loaded 3.1 vault saves as KDBX 3.1 instead of upgrading.
     */
    loadedVersion: "3.1" | "4.0" | "4.1" | null;
  }

  /**
   * Values for a new entry.
   * @since 0.0.0-alpha.10
   */
  export interface EntryInput {
    /** Title. */
    title: string;
    /** Username. */
    username?: string;
    /** Password. Stored protected. */
    password?: string;
    /** URL. */
    url?: string;
    /** Notes. */
    notes?: string;
    /** Tags. Nonempty, no `;`, no `/`. */
    tags?: string[];
    /** Standard icon id. */
    iconId?: number;
    /** Expiry in Unix milliseconds, or `null` to disable. */
    expires?: number | null;
    /** Custom fields. Standard keys are rejected here. */
    fields?: Array<{ key: string; value: string; protected?: boolean }>;
  }

  /**
   * Entry patch. Omitted properties keep their stored value.
   * @since 0.0.0-alpha.10
   */
  export interface EntryPatch {
    /** Title. */
    title?: string;
    /** Username. */
    username?: string;
    /** Password. */
    password?: string;
    /** URL. */
    url?: string;
    /** Notes. */
    notes?: string;
    /** Tags. */
    tags?: string[];
    /** Standard icon id. */
    iconId?: number;
    /** Expiry in Unix milliseconds, or `null` to disable. */
    expires?: number | null;
  }

  /**
   * Values for a new group.
   * @since 0.0.0-alpha.10
   */
  export interface GroupInput {
    /** Name. Nonempty, no `/`. */
    name: string;
    /** Notes. */
    notes?: string;
    /** Tags. */
    tags?: string[];
    /** Standard icon id. */
    iconId?: number;
  }

  /**
   * Delete mode.
   * @since 0.0.0-alpha.10
   */
  export type DeleteMode = "recycle" | "purge";

  /**
   * Delete options.
   * @since 0.0.0-alpha.10
   */
  export interface DeleteOptions {
    /**
     * Default `"recycle"` when the recycle bin is enabled and the node is not
     * already in it; otherwise `"purge"`.
     */
    mode?: DeleteMode;
  }

  /**
   * Merge strategy.
   * @since 0.0.0-alpha.10
   */
  export type MergeStrategy = "keep-target" | "prefer-source" | "newest";

  /**
   * Path query options.
   * @since 0.0.0-alpha.10
   */
  export interface PathQuery {
    /** Default `"ascii-case-insensitive"`. `"ordinal"` is exact UTF-8. */
    comparison?: "ascii-case-insensitive" | "ordinal";
  }

  /**
   * List options.
   * @since 0.0.0-alpha.10
   */
  export interface ListOptions {
    /** Starting group, or the root. */
    group?: KeePassUuid;
    /** Default `true`; `false` returns direct children only. */
    recursive?: boolean;
  }

  /**
   * A non-secret search hit.
   * @since 0.0.0-alpha.10
   */
  export interface SearchHit {
    /** Node kind. */
    kind: "entry" | "group";
    /** Node UUID. */
    uuid: KeePassUuid;
    /** Root-relative path. */
    path: string;
    /** Which non-secret field matched. Never `"password"` or a protected field. */
    field: "title" | "username" | "url" | "notes" | "tag" | "name";
  }

  /**
   * Parsed OTP configuration. The secret is not a field.
   * @since 0.0.0-alpha.10
   */
  export interface OtpConfig {
    /** OTP kind. */
    kind: "totp" | "hotp";
    /** Account label. */
    account: string;
    /** Issuer label, or `null`. */
    issuer: string | null;
    /** HMAC algorithm. */
    algorithm: "SHA1" | "SHA256" | "SHA512";
    /** Code width. */
    digits: 5 | 6 | 8;
    /** Output encoder. */
    encoder: "standard" | "steam";
    /** TOTP period in seconds, or `null`. */
    period: number | null;
    /** HOTP counter, or `null`. */
    counter: number | null;
    /** Decoded secret length in bytes. The secret is not a field. */
    secretLength: number;
  }

  /**
   * TOTP parameters.
   * @since 0.0.0-alpha.10
   */
  export interface TotpParams {
    /** Base32 secret, or raw bytes. */
    secret: string | Uint8Array;
    /** HMAC algorithm. Default `"SHA1"`. */
    algorithm?: "SHA1" | "SHA256" | "SHA512";
    /** Code width. Default `6`. */
    /** `5` is Steam-only; `6` and `8` are the standard encoder. */
    digits?: 5 | 6 | 8;
    /** Seconds. Default 30. Zero is rejected. */
    period?: number;
    /** Output encoder. Default `"standard"`. */
    encoder?: "standard" | "steam";
  }

  /**
   * HOTP parameters.
   * @since 0.0.0-alpha.10
   */
  export interface HotpParams {
    /** Base32 secret, or raw bytes. */
    secret: string | Uint8Array;
    /** HMAC algorithm. Default `"SHA1"`. */
    algorithm?: "SHA1" | "SHA256" | "SHA512";
    /** Code width. Default `6`. */
    /** `5` is Steam-only; `6` and `8` are the standard encoder. */
    digits?: 5 | 6 | 8;
    /** Counter. Not incremented by `hotp`. */
    counter: number;
  }

  /**
   * Error thrown by `vael:keepass` operations.
   *
   * @example
   * ```ts
   * import { create } from "vael:keepass";
   * const db = create();
   * db.close();
   * try {
   *   db.meta();
   * } catch (error) {
   *   if (error instanceof Error && "code" in error && error.code === "VAEL_KEEPASS_CLOSED") {
   *     // expected
   *   }
   * }
   * ```
   * @since 0.0.0-alpha.10
   */
  export class KeePassError extends Error {
    /** Stable failure category. */
    readonly code: KeePassErrorCode;
    /** Argon2 limit details when present. */
    readonly limit?: KeePassLimitDetail;
    /** Filesystem reason on I/O failures. */
    readonly reason?: KeePassIoReason;
  }

  /**
   * A KeePass database handle. Not constructable from JavaScript.
   *
   * `toString()` and `toJSON()` return a redacted summary with no titles,
   * usernames, notes, paths, or secrets.
   *
   * @example
   * ```ts
   * import { create } from "vael:keepass";
   * const db = create({ name: "vault" });
   * const meta = db.meta();
   * db.close();
   * void meta;
   * ```
   * @since 0.0.0-alpha.10
   */
  export class Database {
    /** Whether `close()` has run. */
    readonly closed: boolean;
    /**
     * Idempotent. Zeroizes the vault and rejects later methods with `VAEL_KEEPASS_CLOSED`.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); db.close();
     * ```
     */
    close(): void;
    /**
     * Releases the database. Same as `close()`.
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * {
     *   using db = create();
     *   void db.closed;
     * }
     * ```
     */
    [Symbol.dispose](): void;
    /**
     * Returns metadata without secrets.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const info = db.meta(); db.close(); void info;
     * ```
     */
    meta(): DatabaseMeta;
    /**
     * Saves as KDBX 4.1 bytes on the blocking worker pool.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const bytes = await db.save({ password: "pw" }); db.close(); void bytes;
     * ```
     */
    save(credentials: KeePassCredentials, options?: KeePassSaveOptions): Promise<Uint8Array>;
    /**
     * Blocking twin of `save`. Blocks the isolate for the whole KDF.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const bytes = db.saveSync({ password: "pw" }); db.close(); void bytes;
     * ```
     */
    saveSync(credentials: KeePassCredentials, options?: KeePassSaveOptions): Uint8Array;
    /**
     * Saves and atomically replaces the destination. Native only.
     *
     * On Unix the temporary file and the final file are `0o600` (owner-only).
     * On Windows the file inherits the destination directory's DACL; callers
     * that need a stricter ACL can apply one with `vael:fs/acl`.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); await db.saveFile("/tmp/vault.kdbx", { password: "pw" }); db.close();
     * ```
     */
    saveFile(path: string, credentials: KeePassCredentials, options?: KeePassSaveOptions): Promise<void>;
    /**
     * Blocking twin of `saveFile`.
     *
     * On Unix the file is `0o600` (owner-only). On Windows it inherits the
     * parent directory's DACL; pair with `vael:fs/acl` when a strict ACL is
     * required.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); db.saveFileSync("/tmp/vault.kdbx", { password: "pw" }); db.close();
     * ```
     */
    saveFileSync(path: string, credentials: KeePassCredentials, options?: KeePassSaveOptions): void;
    /**
     * Returns the root group. Its `parentUuid` is `null`.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const root = db.rootGroup(); db.close(); void root;
     * ```
     */
    rootGroup(): GroupInfo;
    /**
     * Finds an entry by root-relative path. Returns `null` when absent.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const entry = db.findEntryByPath("mail"); db.close(); void entry;
     * ```
     */
    findEntryByPath(path: string, query?: PathQuery): EntryInfo | null;
    /**
     * Finds a group by root-relative path. An empty path returns the root.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const group = db.findGroupByPath(""); db.close(); void group;
     * ```
     */
    findGroupByPath(path: string, query?: PathQuery): GroupInfo | null;
    /**
     * Finds an entry or group by UUID. Entry wins.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const node = db.findByUuid(db.rootGroup().uuid); db.close(); void node;
     * ```
     */
    findByUuid(uuid: KeePassUuid): EntryInfo | GroupInfo | null;
    /**
     * Lists entries in pre-order. Defaults to the root and `recursive: true`.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const entries = db.listEntries(); db.close(); void entries;
     * ```
     */
    listEntries(options?: ListOptions): EntryInfo[];
    /**
     * Lists descendant groups. The starting group is not included.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const groups = db.listGroups(); db.close(); void groups;
     * ```
     */
    listGroups(options?: ListOptions): GroupInfo[];
    /**
     * Searches non-secret fields by ASCII case-insensitive substring.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const hits = db.search("mail"); db.close(); void hits;
     * ```
     */
    search(query: string, queryOptions?: PathQuery): SearchHit[];
    /**
     * Creates a group under `parentUuid`.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const group = db.createGroup(db.rootGroup().uuid, { name: "Work" }); db.close(); void group;
     * ```
     */
    createGroup(parentUuid: KeePassUuid, input: GroupInput): GroupInfo;
    /**
     * Renames a group. Rejects `/` in the name.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const group = db.createGroup(db.rootGroup().uuid, { name: "Work" }); db.renameGroup(group.uuid, "Personal"); db.close();
     * ```
     */
    renameGroup(uuid: KeePassUuid, name: string): GroupInfo;
    /**
     * Creates an entry. The password is stored protected.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const entry = db.createEntry(db.rootGroup().uuid, { title: "mail", password: "pw" }); db.close(); void entry;
     * ```
     */
    createEntry(groupUuid: KeePassUuid, input: EntryInput): EntryInfo;
    /**
     * Updates an entry, pushing one history snapshot when a stored field changes.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const entry = db.createEntry(db.rootGroup().uuid, { title: "mail" }); db.updateEntry(entry.uuid, { password: "pw" }); db.close();
     * ```
     */
    updateEntry(uuid: KeePassUuid, patch: EntryPatch): EntryInfo;
    /**
     * Upserts a custom field. Standard keys are rejected.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const entry = db.createEntry(db.rootGroup().uuid, { title: "mail" }); db.setField(entry.uuid, { key: "pin", value: "1234", protected: true }); db.close();
     * ```
     */
    setField(uuid: KeePassUuid, field: { key: string; value: string; protected?: boolean }): void;
    /**
     * Removes a custom field.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const entry = db.createEntry(db.rootGroup().uuid, { title: "mail" }); db.setField(entry.uuid, { key: "pin", value: "1234", protected: true }); db.removeField(entry.uuid, "pin"); db.close();
     * ```
     */
    removeField(uuid: KeePassUuid, key: string): void;
    /**
     * Adds or replaces an attachment. `options.protected` defaults to `true`.
     *
     * Replacing an existing name does not consume an extra record slot when
     * compaction or content dedup frees one. History retains the previous
     * attachment record until that snapshot is trimmed, so the pool can still
     * grow across edits.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const entry = db.createEntry(db.rootGroup().uuid, { title: "mail" }); db.setAttachment(entry.uuid, "note.txt", new Uint8Array([1])); db.close();
     * ```
     */
    setAttachment(uuid: KeePassUuid, name: string, data: Uint8Array, options?: { protected?: boolean }): void;
    /**
     * Removes an attachment and compacts the binary pool.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const entry = db.createEntry(db.rootGroup().uuid, { title: "mail" }); db.setAttachment(entry.uuid, "note.txt", new Uint8Array([1, 2, 3])); db.removeAttachment(entry.uuid, "note.txt"); db.close();
     * ```
     */
    removeAttachment(uuid: KeePassUuid, name: string): void;
    /**
     * The only password read.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const entry = db.createEntry(db.rootGroup().uuid, { title: "mail", password: "pw" }); const pw = db.revealPassword(entry.uuid); db.close(); void pw;
     * ```
     */
    revealPassword(uuid: KeePassUuid): string;
    /**
     * Reads a standard or custom field.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const entry = db.createEntry(db.rootGroup().uuid, { title: "mail" }); const title = db.revealField(entry.uuid, "Title"); db.close(); void title;
     * ```
     */
    revealField(uuid: KeePassUuid, key: string): string;
    /**
     * Returns a copy of the attachment bytes.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const entry = db.createEntry(db.rootGroup().uuid, { title: "mail" }); db.setAttachment(entry.uuid, "note.txt", new Uint8Array([1])); const bytes = db.revealAttachment(entry.uuid, "note.txt"); db.close(); void bytes;
     * ```
     */
    revealAttachment(uuid: KeePassUuid, name: string): Uint8Array;
    /**
     * Returns history snapshots, oldest first, with passwords still redacted.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const entry = db.createEntry(db.rootGroup().uuid, { title: "mail" }); const past = db.history(entry.uuid); db.close(); void past;
     * ```
     */
    history(uuid: KeePassUuid): EntryInfo[];
    /**
     * Restores a history snapshot and pushes the replaced live entry.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const entry = db.createEntry(db.rootGroup().uuid, { title: "mail", password: "old" }); db.updateEntry(entry.uuid, { password: "new" }); const restored = db.restoreHistory(entry.uuid, 0); db.close(); void restored;
     * ```
     */
    restoreHistory(uuid: KeePassUuid, index: number): EntryInfo;
    /**
     * Generates a TOTP code for an entry. Covers KeePassXC and KeePass 2.x fields.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const entry = db.createEntry(db.rootGroup().uuid, { title: "mail" }); db.setOtp(entry.uuid, "otpauth://totp/Example:alice?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"); const code = db.totp(entry.uuid); db.close(); void code;
     * ```
     */
    totp(uuid: KeePassUuid, timestamp?: number): string;
    /**
     * Stores an `otpauth://` URI as a protected `otp` field.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const entry = db.createEntry(db.rootGroup().uuid, { title: "mail" }); db.setOtp(entry.uuid, "otpauth://totp/Example:alice?secret=GEZDGNBVGY3TQOJQ"); db.close();
     * ```
     */
    setOtp(uuid: KeePassUuid, uri: string): void;
    /**
     * Builds and stores an OTP URI from parameters. The URI is not returned.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const entry = db.createEntry(db.rootGroup().uuid, { title: "mail" }); db.setOtpParams(entry.uuid, { secret: "GEZDGNBVGY3TQOJQ" }); db.close();
     * ```
     */
    setOtpParams(uuid: KeePassUuid, params: TotpParams | HotpParams): void;
    /**
     * Removes every OTP field (`otp`, `TimeOtp-*`, `HmacOtp-*`, `TOTP Seed`,
     * `TOTP Settings`) from the live entry and from its history snapshots, so a
     * cleared seed is not saved. `hasOtp` is `false` afterwards.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const entry = db.createEntry(db.rootGroup().uuid, { title: "mail" }); db.setOtp(entry.uuid, "otpauth://totp/Example:alice?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"); const removed = db.clearOtp(entry.uuid); db.close(); void removed;
     * ```
     */
    clearOtp(uuid: KeePassUuid): boolean;
    /**
     * Moves an entry or group. Refuses the root, the recycle bin, and cycles.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const entry = db.createEntry(db.rootGroup().uuid, { title: "mail" }); const group = db.createGroup(db.rootGroup().uuid, { name: "Work" }); db.move(entry.uuid, group.uuid); db.close();
     * ```
     */
    move(uuid: KeePassUuid, newParentUuid: KeePassUuid): void;
    /**
     * Deletes an entry by recycle or purge.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const entry = db.createEntry(db.rootGroup().uuid, { title: "mail" }); db.deleteEntry(entry.uuid, { mode: "purge" }); db.close();
     * ```
     */
    deleteEntry(uuid: KeePassUuid, options?: DeleteOptions): void;
    /**
     * Deletes a group by recycle or purge. Refuses the root and the recycle bin.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const group = db.createGroup(db.rootGroup().uuid, { name: "Work" }); db.deleteGroup(group.uuid, { mode: "purge" }); db.close();
     * ```
     */
    deleteGroup(uuid: KeePassUuid, options?: DeleteOptions): void;
    /**
     * Purges every direct child of the recycle bin and returns the count.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const count = db.emptyRecycleBin(); db.close(); void count;
     * ```
     */
    emptyRecycleBin(): number;
    /**
     * Merges another vault. Metadata and deleted objects are not merged.
     *
     * @throws {TypeError} for an invalid argument type, proxy, accessor, or unknown key.
     * @throws {KeePassError} for an operational failure; see its `code`.
     * @since 0.0.0-alpha.10
     * @example
     * ```ts
     * import { create } from "vael:keepass";
     * const db = create(); const other = create(); db.merge(other, "keep-target"); other.close(); db.close();
     * ```
     */
    merge(other: Database, strategy: MergeStrategy): void;
  }

  /**
   * Creates an empty database with a root group named `"Root"`.
   *
   * Does not run a KDF. The selected limits profile is stored on the handle for
   * the later save.
   *
   * @example
   * ```ts
   * import { create } from "vael:keepass";
   * const db = create({ name: "vault", profile: "standard" });
   * const root = db.rootGroup();
   * db.close();
   * void root;
   * ```
   * @throws {TypeError} for an unknown option, accessor, proxy, array, class
   * instance, or wrong primitive.
   * @throws {KeePassError} with `VAEL_KEEPASS_RANDOM` when the root id cannot
   * be drawn, or `VAEL_KEEPASS_INVALID` for a limit above the profile.
   * @since 0.0.0-alpha.10
   */
  export function create(options?: CreateOptions): Database;

  /**
   * Opens a KDBX byte stream on the blocking worker pool.
   *
   * @example
   * ```ts
   * import { create } from "vael:keepass";
   * const source = create();
   * const bytes = source.saveSync({ password: "correct horse battery staple" });
   * const opened = await import("vael:keepass").then((m) => m.open(bytes, { password: "correct horse battery staple" }));
   * opened.close();
   * source.close();
   * ```
   * @throws {TypeError} for a detached or non-`Uint8Array` input, a missing
   * credential, or an invalid option.
   * @throws {KeePassError} with `VAEL_KEEPASS_AUTH` for a wrong password, a bad
   * key file, or a tampered header. All three share one message.
   * @since 0.0.0-alpha.10
   */
  export function open(bytes: Uint8Array, credentials: KeePassCredentials, options?: OpenOptions): Promise<Database>;

  /**
   * Blocking twin of `open`. Blocks the isolate for the whole KDF.
   *
   * @example
   * ```ts
   * import { create, openSync } from "vael:keepass";
   * const source = create();
   * const bytes = source.saveSync({ password: "correct horse battery staple" });
   * const opened = openSync(bytes, { password: "correct horse battery staple" });
   * opened.close();
   * source.close();
   * ```
   * @throws {TypeError} for a wrong argument type or count.
   * @throws {KeePassError} with `VAEL_KEEPASS_AUTH` on a failed authentication.
   * @since 0.0.0-alpha.10
   */
  export function openSync(bytes: Uint8Array, credentials: KeePassCredentials, options?: OpenOptions): Database;

  /**
   * Opens a vault file. Native only; throws in `virtual-fs` mode.
   *
   * The path has the same filesystem authority as `vael:fs`. A symlink is
   * refused.
   *
   * @example
   * ```ts
   * import { openFile } from "vael:keepass";
   * const db = await openFile("/tmp/vault.kdbx", { password: "correct horse battery staple" });
   * db.close();
   * ```
   * @throws {TypeError} for a wrong argument type or count.
   * @throws {KeePassError} with `VAEL_KEEPASS_UNSAFE_PATH` for a symlink,
   * `VAEL_KEEPASS_IO` for a filesystem failure, or `VAEL_KEEPASS_LIMIT` for an
   * oversized file.
   * @since 0.0.0-alpha.10
   */
  export function openFile(path: string, credentials: KeePassCredentials, options?: OpenOptions): Promise<Database>;

  /**
   * Blocking twin of `openFile`. Native only.
   *
   * @example
   * ```ts
   * import { openFileSync } from "vael:keepass";
   * const db = openFileSync("/tmp/vault.kdbx", { password: "correct horse battery staple" });
   * db.close();
   * ```
   * @throws {TypeError} for a wrong argument type or count.
   * @throws {KeePassError} with `VAEL_KEEPASS_UNSAFE_PATH` for a symlink.
   * @since 0.0.0-alpha.10
   */
  export function openFileSync(path: string, credentials: KeePassCredentials, options?: OpenOptions): Database;

  /**
   * Parses an `otpauth://` URI. The result has no secret.
   *
   * @example
   * ```ts
   * import { parseOtpUri } from "vael:keepass";
   * const config = parseOtpUri("otpauth://totp/Example:alice?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
   * void config;
   * ```
   * @throws {TypeError} when `uri` is not a string.
   * @throws {KeePassError} with `VAEL_KEEPASS_MALFORMED` for an invalid URI. The
   * URI is not echoed.
   * @since 0.0.0-alpha.10
   */
  export function parseOtpUri(uri: string): OtpConfig;

  /**
   * Generates a TOTP code. `timestamp` is Unix seconds, not milliseconds.
   *
   * @example
   * ```ts
   * import { totp } from "vael:keepass";
   * const code = totp({ secret: "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ" }, 59);
   * void code;
   * ```
   * @throws {TypeError} for an unknown option.
   * @throws {KeePassError} with `VAEL_KEEPASS_INVALID` for a zero period or a
   * Steam encoder whose digit count is not five, and `VAEL_KEEPASS_MALFORMED`
   * for a bad secret.
   * @since 0.0.0-alpha.10
   */
  export function totp(params: TotpParams, timestamp?: number): string;

  /**
   * Generates an HOTP code without incrementing the counter.
   *
   * @example
   * ```ts
   * import { hotp } from "vael:keepass";
   * const code = hotp({ secret: "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ", counter: 0 });
   * void code;
   * ```
   * @throws {TypeError} for a missing counter or an unknown option.
   * @throws {KeePassError} with `VAEL_KEEPASS_MALFORMED` for a bad secret.
   * @since 0.0.0-alpha.10
   */
  export function hotp(params: HotpParams): string;

  /**
   * Verifies a TOTP code. `timestamp` is Unix seconds. The fourth argument is the
   * number of past/future steps to accept, defaults to 1, and is at most 5.
   *
   * @example
   * ```ts
   * import { verifyTotp } from "vael:keepass";
   * const params = { secret: "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ" };
   * const ok = verifyTotp("287082", params, 59, 1);
   * void ok;
   * ```
   * @throws {TypeError} when the step count is above 5 or an option is unknown.
   * @throws {KeePassError} with `VAEL_KEEPASS_INVALID` for a zero period, a
   * Steam encoder whose digit count is not five, or a decoded secret under 16
   * bytes (128 bits), and `VAEL_KEEPASS_MALFORMED` for a bad secret.
   * @since 0.0.0-alpha.10
   */
  export function verifyTotp(code: string, params: TotpParams, timestamp?: number, window?: number): boolean;

  /**
   * Verifies an HOTP code within a forward lookahead. `lookahead` defaults to
   * 0 and is at most 10.
   *
   * @example
   * ```ts
   * import { hotp, verifyHotp } from "vael:keepass";
   * const params = { secret: "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ", counter: 0 };
   * const ok = verifyHotp(hotp(params), params, 0);
   * void ok;
   * ```
   * @throws {TypeError} when `lookahead` is above 10 or an option is invalid.
   * @throws {KeePassError} with `VAEL_KEEPASS_MALFORMED` for a bad secret, or
   * `VAEL_KEEPASS_INVALID` when the decoded secret is under 16 bytes (128 bits).
   * @since 0.0.0-alpha.10
   */
  export function verifyHotp(code: string, params: HotpParams, lookahead?: number): boolean;
}
