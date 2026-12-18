/**
 * Portable Executable (`PE32` / `PE32+`) `VS_VERSIONINFO` metadata parser and
 * Windows Authenticode signature verification (`WinVerifyTrust` + `CryptQueryObject`).
 *
 * Pure-Rust `parseVersionInfo(bytes)` and `readVersionInfo(path)` work on
 * **all operating systems** (and `parseVersionInfo` works on `wasm32` as well).
 * Authenticode `verifySignature` / `verifySignatureSync` is Windows-only: on
 * non-Windows hosts, `isAvailable()` (and `canVerifySignature()`) returns
 * `false` and signature verification rejects/throws with
 * `code: "VAEL_UNSUPPORTED_PLATFORM"`. Note `isAvailable()` gates only
 * signature verification, not this module: portable parsing works
 * everywhere, so guard signature calls with `canVerifySignature()`.
 * Installs no globals.
 *
 * @example
 * ```ts
 * import { isAvailable, readVersionInfo, verifySignature } from "vael:win32/pe";
 *
 * const info = await readVersionInfo("./sample.exe");
 * console.log(info.machineArch, info.strings.ProductVersion);
 *
 * if (isAvailable()) {
 *   const sig = await verifySignature("C:\\Windows\\System32\\kernel32.dll");
 *   console.log(sig.valid, sig.subject, sig.thumbprintSha1);
 * }
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:win32/pe" {
  /**
   * Binary `VS_FIXEDFILEINFO` metadata extracted from `RT_VERSION`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface PeFixedFileInfo {
    /**
     * Dotted binary file version (`"major.minor.build.revision"`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly fileVersion: string;

    /**
     * Dotted binary product version (`"major.minor.build.revision"`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly productVersion: string;

    /**
     * Raw `dwFileFlags` bitmask.
     *
     * @since 0.0.0-alpha.8
     */
    readonly fileFlags: number;

    /**
     * Raw `dwFileOS` identifier.
     *
     * @since 0.0.0-alpha.8
     */
    readonly fileOs: number;

    /**
     * Raw `dwFileType` identifier.
     *
     * @since 0.0.0-alpha.8
     */
    readonly fileType: number;

    /**
     * Raw `dwFileSubtype` identifier.
     *
     * @since 0.0.0-alpha.8
     */
    readonly fileSubtype: number;
  }

  /**
   * One language/codepage `StringTable` block inside `StringFileInfo`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface PeStringTable {
    /**
     * Eight-hex-digit language + codepage identifier (e.g. `"040904B0"`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly languageCodepage: string;

    /**
     * Frozen key-value string entries in this table.
     *
     * @since 0.0.0-alpha.8
     */
    readonly entries: Readonly<Record<string, string>>;
  }

  /**
   * Parsed PE COFF/OptionalHeader metadata and `VS_VERSIONINFO` contents.
   *
   * @since 0.0.0-alpha.8
   */
  export interface PeVersionInfo {
    /**
     * Raw COFF `Machine` identifier (e.g. `0x8664` for AMD64).
     *
     * @since 0.0.0-alpha.8
     */
    readonly machine: number;

    /**
     * Normalized architecture vocabulary (`"amd64"`, `"arm64"`, `"386"`, `"arm"`,
     * `"riscv64"`, or `"unknown"`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly machineArch: string;

    /**
     * Raw OptionalHeader `Subsystem` identifier (`2` = GUI, `3` = CUI, `1` = Native).
     *
     * @since 0.0.0-alpha.8
     */
    readonly subsystem: number;

    /**
     * Parsed `VS_FIXEDFILEINFO`, or `null` when absent.
     *
     * @since 0.0.0-alpha.8
     */
    readonly fixed: PeFixedFileInfo | null;

    /**
     * Merged `StringFileInfo` key-value map.
     *
     * @since 0.0.0-alpha.8
     */
    readonly strings: Readonly<Record<string, string>>;

    /**
     * Individual language/codepage `StringTable` blocks.
     *
     * @since 0.0.0-alpha.8
     */
    readonly stringTables: readonly PeStringTable[];
  }

  /**
   * Options controlling Authenticode signature verification in `verifySignature`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface VerifySignatureOptions {
    /**
     * Perform certificate chain revocation checks (default: `true`).
     *
     * @since 0.0.0-alpha.8
     */
    revocationCheck?: boolean;

    /**
     * Reject weak MD2/MD4 signature hashes (`WTD_DISABLE_MD2_MD4`, default: `true`).
     *
     * @since 0.0.0-alpha.8
     */
    disableWeakHashes?: boolean;
  }

  /**
   * Windows Authenticode signature verification outcome and signer metadata.
   *
   * @since 0.0.0-alpha.8
   */
  export interface SignatureInfo {
    /**
     * `true` when `WinVerifyTrust` returned `ERROR_SUCCESS` (`0`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly valid: boolean;

    /**
     * Raw `WinVerifyTrust` status code (`0` = valid).
     *
     * @since 0.0.0-alpha.8
     */
    readonly statusCode: number;

    /**
     * Embedded signer certificate subject display name, or `null`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly subject: string | null;

    /**
     * Embedded signer certificate issuer display name, or `null`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly issuer: string | null;

    /**
     * Embedded signer certificate lowercase SHA-1 hex thumbprint, or `null`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly thumbprintSha1: string | null;
  }

  /**
   * Return `true` when running on Windows where `WinVerifyTrust` signature
   * verification is available. This gates only signature verification,
   * not the portable parsers in this module.
   *
   * @returns `true` on Windows, `false` otherwise.
   * @example
   * ```ts
   * import { isAvailable } from "vael:win32/pe";
   *
   * console.log(isAvailable());
   * ```
   * @since 0.0.0-alpha.8
   */
  export function isAvailable(): boolean;

  /**
   * Return `true` when Authenticode signature verification
   * (`verifySignature` / `verifySignatureSync`) is available on this
   * host. Portable parsing (`parseVersionInfo` / `readVersionInfo`)
   * never depends on this; prefer this over `isAvailable()` when
   * guarding signature calls specifically.
   *
   * @returns `true` on Windows with host bindings, `false` otherwise.
   * @example
   * ```ts
   * import { canVerifySignature } from "vael:win32/pe";
   *
   * console.log(canVerifySignature());
   * ```
   * @since 0.0.0-alpha.8
   */
  export function canVerifySignature(): boolean;

  /**
   * Pure-Rust bounded parser extracting COFF/OptionalHeader fields and
   * `VS_VERSIONINFO` from an in-memory PE byte slice. Works on all platforms
   * including `wasm32`.
   *
   * @param bytes Raw PE32/PE32+ file bytes (up to 64 MiB).
   * @returns Parsed PE version metadata.
   * @throws {TypeError} if `bytes` is not a `Uint8Array`.
   * @throws {Error} with `code: "VAEL_WIN32_LIMIT_EXCEEDED"` if input or resource exceeds safety limits,
   *   `"VAEL_WIN32_NOT_FOUND"` if no `RT_VERSION` resource exists, or
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` if PE headers or `VS_VERSIONINFO` are malformed.
   * @example
   * ```ts
   * import { parseVersionInfo } from "vael:win32/pe";
   * import { readFileSync } from "vael:fs";
   *
   * const bytes = readFileSync("./sample.exe");
   * const info = parseVersionInfo(bytes);
   * console.log(info.machineArch, info.fixed?.fileVersion);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function parseVersionInfo(bytes: Uint8Array): PeVersionInfo;

  /**
   * Asynchronously read a PE file from disk (bounded to 64 MiB) and parse its
   * `VS_VERSIONINFO` metadata. Works on all operating systems.
   *
   * @param path Path to a `.exe` / `.dll` PE image.
   * @returns Parsed PE version metadata.
   * @throws {TypeError} if `path` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on `wasm32`/`virtual-fs`,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` if `path` is empty, contains NUL, or is malformed PE data,
   *   `"VAEL_WIN32_NOT_FOUND"` if the file or `RT_VERSION` resource is missing,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if the file exceeds 64 MiB, or
   *   `"VAEL_WIN32_SYSTEM"` on OS I/O error.
   * @example
   * ```ts
   * import { readVersionInfo } from "vael:win32/pe";
   *
   * const info = await readVersionInfo("./sample.exe");
   * console.log(info.strings.CompanyName);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function readVersionInfo(path: string): Promise<PeVersionInfo>;

  /**
   * Synchronously read a PE file from disk (bounded to 64 MiB) and parse its
   * `VS_VERSIONINFO` metadata. Works on all operating systems.
   *
   * @param path Path to a `.exe` / `.dll` PE image.
   * @returns Parsed PE version metadata.
   * @throws {TypeError} if `path` is not a string.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on `wasm32`/`virtual-fs`,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` if `path` is empty, contains NUL, or is malformed PE data,
   *   `"VAEL_WIN32_NOT_FOUND"` if the file or `RT_VERSION` resource is missing,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error,
   *   `"VAEL_WIN32_LIMIT_EXCEEDED"` if the file exceeds 64 MiB, or
   *   `"VAEL_WIN32_SYSTEM"` on OS I/O error.
   * @example
   * ```ts
   * import { readVersionInfoSync } from "vael:win32/pe";
   *
   * const info = readVersionInfoSync("./sample.exe");
   * console.log(info.fixed?.productVersion);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function readVersionInfoSync(path: string): PeVersionInfo;

  /**
   * Asynchronously verify the Authenticode signature of `path` using
   * `WinVerifyTrust` and extract signer certificate metadata.
   *
   * @param path Path to a signed PE image.
   * @param options Optional verification flags.
   * @returns Signature verification status and signer metadata.
   * @throws {TypeError} if `path` is not a string or `options` is invalid/a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts or `wasm32`/`virtual-fs`,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` if `path` is empty or contains NUL,
   *   `"VAEL_WIN32_NOT_FOUND"` if the target file does not exist,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error, or
   *   `"VAEL_WIN32_SYSTEM"` on underlying Win32 trust/crypto API failure.
   * @example
   * ```ts
   * import { verifySignature } from "vael:win32/pe";
   *
   * const sig = await verifySignature("C:\\Windows\\System32\\kernel32.dll");
   * console.log(sig.valid, sig.subject);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function verifySignature(
    path: string,
    options?: VerifySignatureOptions,
  ): Promise<SignatureInfo>;

  /**
   * Synchronously verify the Authenticode signature of `path` using
   * `WinVerifyTrust` and extract signer certificate metadata.
   *
   * @param path Path to a signed PE image.
   * @param options Optional verification flags.
   * @returns Signature verification status and signer metadata.
   * @throws {TypeError} if `path` is not a string or `options` is invalid/a `Proxy`.
   * @throws {Error} with `code: "VAEL_UNSUPPORTED_PLATFORM"` on non-Windows hosts or `wasm32`/`virtual-fs`,
   *   `"VAEL_WIN32_INVALID_ARGUMENT"` if `path` is empty or contains NUL,
   *   `"VAEL_WIN32_NOT_FOUND"` if the target file does not exist,
   *   `"VAEL_WIN32_ACCESS_DENIED"` on permission error, or
   *   `"VAEL_WIN32_SYSTEM"` on underlying Win32 trust/crypto API failure.
   * @example
   * ```ts
   * import { verifySignatureSync } from "vael:win32/pe";
   *
   * const sig = verifySignatureSync("C:\\Windows\\System32\\kernel32.dll", {
   *   revocationCheck: false,
   * });
   * console.log(sig.valid, sig.thumbprintSha1);
   * ```
   * @since 0.0.0-alpha.8
   */
  export function verifySignatureSync(
    path: string,
    options?: VerifySignatureOptions,
  ): SignatureInfo;
}
