/**
 * Hardened archive creation, listing, reading, and extraction (`tar`, `tar.gz`,
 * `tar.zst`, `tar.xz`, `tar.bz2`, `zip`).
 *
 * Available in both `vjs` (`vaeljs`) and native `vjs-lite` (`vaeljs-lite`)
 * with both synchronous and async worker-thread APIs (`create`, `extract`,
 * `list`, `readEntry`); not available on `wasm32`. Never installed on
 * `globalThis` — import explicitly from `"vael:archive"`.
 *
 * Enforces path-traversal rejection, symlink/hardlink/special-entry blocking,
 * bounded streaming decompression, and compression-bomb ratio detection
 * (`VAEL_ARCHIVE_ZIP_BOMB`). XZ decompression additionally caps the LZMA2
 * dictionary memory a block may declare (72 MiB ceiling, checked before
 * allocation), so a crafted tiny `.tar.xz` declaring a multi-GiB dictionary
 * fails with `VAEL_ARCHIVE_LIMIT_EXCEEDED`.
 *
 * @example
 * ```ts
 * import { detectFormat, packBytesSync, unpackBytesSync } from "vael:archive";
 *
 * const bytes = packBytesSync(
 *   [{ path: "pkg/hello.txt", data: "hello archive" }],
 *   { format: "tar.gz" },
 * );
 * console.log(detectFormat(bytes)); // "tar.gz"
 * const entries = unpackBytesSync(bytes);
 * console.log(entries[0].path, entries[0].size);
 * ```
 *
 * @example
 * ```ts
 * import { packBytesSync, unpackBytesSync } from "vael:archive";
 *
 * const xz = packBytesSync([{ path: "note.txt", data: "hi" }], { format: "tar.xz", level: 9 });
 * const bz2 = packBytesSync([{ path: "note.txt", data: "hi" }], { format: "tbz2", level: 1 });
 * console.log(unpackBytesSync(xz)[0].path, unpackBytesSync(bz2)[0].path); // "note.txt" "note.txt"
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "vael:archive" {
  /**
   * Canonical archive container and compression format identifiers.
   *
   * @since 0.0.0-alpha.2
   */
  export type ArchiveFormat = "tar" | "tar.gz" | "tar.zst" | "tar.xz" | "tar.bz2" | "zip";

  /**
   * Stable machine-readable `VAEL_ARCHIVE_*` error codes exposed on
   * `ArchiveError.code`.
   *
   * @since 0.0.0-alpha.2
   */
  export type ArchiveErrorCode =
    | "VAEL_ARCHIVE_INVALID_FORMAT"
    | "VAEL_ARCHIVE_INVALID_ARCHIVE"
    | "VAEL_ARCHIVE_UNSAFE_PATH"
    | "VAEL_ARCHIVE_UNSUPPORTED_ENTRY_TYPE"
    | "VAEL_ARCHIVE_DUPLICATE_ENTRY"
    | "VAEL_ARCHIVE_LIMIT_EXCEEDED"
    | "VAEL_ARCHIVE_ZIP_BOMB"
    | "VAEL_ARCHIVE_ENTRY_NOT_FOUND"
    | "VAEL_ARCHIVE_ALREADY_EXISTS"
    | "VAEL_ARCHIVE_IO";

  /**
   * Security and resource bounds enforced during archive reading, listing,
   * unpacking, and extraction.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ArchiveLimits {
    /**
     * Maximum number of entries permitted in a single archive
     * (default `10_000`, hard max `100_000`).
     *
     * @since 0.0.0-alpha.2
     */
    maxEntries?: number;

    /**
     * Maximum uncompressed bytes for any single entry
     * (default `64 MiB`, hard max `1 GiB`).
     *
     * @since 0.0.0-alpha.2
     */
    maxFileBytes?: number;

    /**
     * Maximum total uncompressed bytes across all entries
     * (default `256 MiB`, hard max `4 GiB`).
     *
     * @since 0.0.0-alpha.2
     */
    maxTotalBytes?: number;

    /**
     * Maximum allowed `decompressed / compressed` ratio once output exceeds
     * 1 MiB (default `10_000`, hard max `10_000`). The ratio applies to bytes
     * beyond the 1 MiB floor.
     *
     * @since 0.0.0-alpha.2
     */
    maxCompressionRatio?: number;

    /**
     * Maximum normalized archive entry path length in bytes (default `1024`, hard max `4096`).
     *
     * @since 0.0.0-alpha.2
     */
    maxPathLen?: number;

    /**
     * Maximum path segment depth (default `64`, hard max `128`).
     *
     * @since 0.0.0-alpha.2
     */
    maxDepth?: number;

    /**
     * Whether duplicate normalized entry paths are permitted (default `false`).
     *
     * @since 0.0.0-alpha.2
     */
    allowDuplicateEntries?: boolean;
  }

  /**
   * Input entry passed to `packBytesSync()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface PackEntry {
    /**
     * Archive-relative entry path using POSIX `/` separators.
     *
     * @since 0.0.0-alpha.2
     */
    path: string;

    /**
     * File contents as bytes or UTF-8 string (must be empty or omitted when
     * `isDir` is `true`).
     *
     * @since 0.0.0-alpha.2
     */
    data?: Uint8Array | string;

    /**
     * Whether this entry is a directory (`true`) rather than a regular file
     * (`false`, default).
     *
     * @since 0.0.0-alpha.2
     */
    isDir?: boolean;

    /**
     * Optional Unix permission bits (masked to `0o777` on write).
     *
     * @since 0.0.0-alpha.2
     */
    mode?: number;

    /**
     * Optional modification time in Unix epoch seconds.
     *
     * @since 0.0.0-alpha.2
     */
    mtime?: number;
  }

  /**
   * Options accepted by `packBytesSync()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface PackOptions {
    /**
     * Target archive format (`"tar"`, `"tar.gz"`, `"tar.zst"`, `"tar.xz"`,
     * `"tar.bz2"`, or `"zip"`, plus `"tgz"` / `"tzst"` / `"txz"` / `"tar.bz"` /
     * `"tbz2"` / `"tbz"` aliases).
     *
     * @since 0.0.0-alpha.2
     */
    format: ArchiveFormat | "tgz" | "tzst" | "txz" | "tar.bz" | "tbz2" | "tbz";

    /**
     * Optional compression level (`0..=9` for gzip/xz/zip, `1..=9` for bzip2
     * — libbz2 has no level 0 — and `0..=22` for zstd; omitted defaults to 6
     * for gzip/xz/bzip2).
     *
     * @since 0.0.0-alpha.2
     */
    level?: number;

    /**
     * Resource limits applied while packing (same defaults and hard ceilings as
     * `unpackBytesSync`), so in-memory packing can exceed the 64 MiB default
     * per-entry cap up to the hard 1 GiB limit.
     *
     * @since 0.0.0-alpha.15
     */
    limits?: ArchiveLimits;
  }

  /**
   * Options accepted by `unpackBytesSync()`, `list()`, `listSync()`,
   * `readEntry()`, and `readEntrySync()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface UnpackOptions {
    /**
     * Explicit archive format override; auto-detected from magic bytes or
     * filename extension when omitted.
     *
     * @since 0.0.0-alpha.2
     */
    format?: ArchiveFormat | "tgz" | "tzst" | "txz" | "tar.bz" | "tbz2" | "tbz";

    /**
     * Resource and security bounds applied during reading or unpacking.
     *
     * @since 0.0.0-alpha.2
     */
    limits?: ArchiveLimits;
  }

  /**
   * Materialized entry returned by `unpackBytesSync()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface UnpackedEntry {
    /**
     * Validated, normalized archive-relative path.
     *
     * @since 0.0.0-alpha.2
     */
    readonly path: string;

    /**
     * Uncompressed entry size in bytes.
     *
     * @since 0.0.0-alpha.2
     */
    readonly size: number;

    /**
     * `true` when the entry is a directory, `false` for a regular file.
     *
     * @since 0.0.0-alpha.2
     */
    readonly isDir: boolean;

    /**
     * Unix mode bits reported by the archive header, or `null` if absent.
     *
     * @since 0.0.0-alpha.2
     */
    readonly mode: number | null;

    /**
     * Modification time in Unix epoch seconds, or `null` if absent.
     *
     * @since 0.0.0-alpha.2
     */
    readonly mtime: number | null;

    /**
     * Uncompressed payload bytes (empty for directories).
     *
     * @since 0.0.0-alpha.2
     */
    readonly data: Uint8Array;
  }

  /**
   * Entry metadata summary returned by `list()` and `listSync()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ArchiveEntryInfo {
    /**
     * Validated, normalized archive-relative path.
     *
     * @since 0.0.0-alpha.2
     */
    readonly path: string;

    /**
     * Uncompressed entry size in bytes.
     *
     * @since 0.0.0-alpha.2
     */
    readonly size: number;

    /**
     * Compressed entry size in bytes (present for ZIP entries, `null` for TAR).
     *
     * @since 0.0.0-alpha.2
     */
    readonly compressedSize: number | null;

    /**
     * `true` when the entry is a directory, `false` for a regular file.
     *
     * @since 0.0.0-alpha.2
     */
    readonly isDir: boolean;

    /**
     * Unix mode bits reported by the archive header, or `null` if absent.
     *
     * @since 0.0.0-alpha.2
     */
    readonly mode: number | null;

    /**
     * Modification time in Unix epoch seconds, or `null` if absent.
     *
     * @since 0.0.0-alpha.2
     */
    readonly mtime: number | null;
  }

  /**
   * Options controlling `extract()` and `extractSync()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ExtractOptions {
    /**
     * Explicit archive format override; auto-detected from bytes/path when omitted.
     *
     * @since 0.0.0-alpha.2
     */
    format?: ArchiveFormat | "tgz" | "tzst" | "txz" | "tar.bz" | "tbz2" | "tbz";

    /**
     * Whether existing regular files at the destination may be overwritten
     * (default `false`, which fails with `"VAEL_ARCHIVE_ALREADY_EXISTS"`).
     *
     * @since 0.0.0-alpha.2
     */
    overwrite?: boolean;

    /**
     * Number of leading path components to strip from extracted entry paths
     * (default `0`).
     *
     * @since 0.0.0-alpha.2
     */
    stripComponents?: number;

    /**
     * Whether duplicate normalized entry paths are permitted (default `false`).
     *
     * @since 0.0.0-alpha.2
     */
    allowDuplicateEntries?: boolean;

    /**
     * Resource and security bounds applied during extraction.
     *
     * @since 0.0.0-alpha.2
     */
    limits?: ArchiveLimits;
  }

  /**
   * Summary returned by `extract()` and `extractSync()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ExtractResult {
    /**
     * Number of regular files written to disk.
     *
     * @since 0.0.0-alpha.2
     */
    readonly filesExtracted: number;

    /**
     * Number of directories created or ensured on disk.
     *
     * @since 0.0.0-alpha.2
     */
    readonly dirsCreated: number;

    /**
     * Total regular file payload bytes written to disk.
     *
     * @since 0.0.0-alpha.2
     */
    readonly totalBytes: number;
  }

  /**
   * Host file or directory source specification accepted by `create()` and
   * `createSync()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface CreateSource {
    /**
     * Host filesystem path to a regular file or directory.
     *
     * @since 0.0.0-alpha.2
     */
    path: string;

    /**
     * Optional archive-relative prefix or target path (defaults to `path`'s
     * basename).
     *
     * @since 0.0.0-alpha.2
     */
    archivePath?: string;
  }

  /**
   * Options controlling `create()` and `createSync()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface CreateOptions {
    /**
     * Target archive format (`"tar"`, `"tar.gz"`, `"tar.zst"`, `"tar.xz"`,
     * `"tar.bz2"`, or `"zip"`, plus `"tgz"` / `"tzst"` / `"txz"` / `"tar.bz"` /
     * `"tbz2"` / `"tbz"` aliases). When omitted, inferred from the
     * `destPath` file extension.
     *
     * @since 0.0.0-alpha.2
     */
    format?: ArchiveFormat | "tgz" | "tzst" | "txz" | "tar.bz" | "tbz2" | "tbz";

    /**
     * Optional compression level (`0..=9` for `tar`/`tar.gz`/`tar.xz`/`zip`, `1..=9` for
     * `tar.bz2`, `0..=22` for `tar.zst`; omitted defaults to 6 for gzip/xz/bzip2).
     *
     * @since 0.0.0-alpha.2
     */
    level?: number;

    /**
     * Whether an existing file at `destPath` may be atomically replaced
     * (default `false`, which fails with `"VAEL_ARCHIVE_ALREADY_EXISTS"`).
     *
     * @since 0.0.0-alpha.2
     */
    overwrite?: boolean;

    /**
     * Whether to follow symbolic links in host source paths (default `false`,
     * skipping symlinks inside directories and refusing direct symlink sources).
     *
     * @since 0.0.0-alpha.2
     */
    followSymlinks?: boolean;

    /**
     * Optional entry count, byte size, path length, depth, and duplicate-entry
     * bounds enforced while collecting host sources.
     *
     * @since 0.0.0-alpha.2
     */
    limits?: ArchiveLimits;
  }

  /**
   * Summary returned by `create()` and `createSync()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface CreateResult {
    /**
     * Destination archive path written atomically.
     *
     * @since 0.0.0-alpha.2
     */
    readonly path: string;

    /**
     * Total archive entries written (files and directories).
     *
     * @since 0.0.0-alpha.2
     */
    readonly entriesWritten: number;

    /**
     * Total compressed container bytes written to `path`.
     *
     * @since 0.0.0-alpha.2
     */
    readonly archiveBytes: number;
  }

  /**
   * Error thrown by `vael:archive` operations carrying a stable
   * `VAEL_ARCHIVE_*` error code.
   *
   * @since 0.0.0-alpha.2
   */
  export class ArchiveError extends Error {
    /**
     * Error name (`"ArchiveError"`).
     *
     * @since 0.0.0-alpha.2
     */
    override readonly name: "ArchiveError";

    /**
     * Machine-readable `VAEL_ARCHIVE_*` error classification.
     *
     * @since 0.0.0-alpha.2
     */
    readonly code: ArchiveErrorCode;

    /**
     * Construct an `ArchiveError`.
     *
     * @param code Machine-readable `ArchiveErrorCode`.
     * @param message Human-readable error message.
     * @example
     * ```ts
     * import { ArchiveError } from "vael:archive";
     *
     * const err = new ArchiveError("VAEL_ARCHIVE_UNSAFE_PATH", "path traversal rejected");
     * console.log(err.name, err.code);
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(code: ArchiveErrorCode, message: string);
  }

  /**
   * Detect an `ArchiveFormat` from leading archive magic bytes or a filename
   * extension (`.tar`, `.tar.gz`, `.tgz`, `.tar.zst`, `.tzst`, `.tar.xz`, `.txz`,
   * `.tar.bz2`, `.tar.bz`, `.tbz2`, `.tbz`, `.zip`).
   *
   * @remarks Intentionally unprefixed despite being synchronous: it performs no
   * filesystem I/O (only magic-byte/string inspection), and there is no async
   * `detectFormat` counterpart. All disk-touching APIs use the `*Sync` suffix.
   * @param input Raw leading archive bytes or a file path/name string.
   * @returns Detected canonical `ArchiveFormat`, or `null` if unrecognized.
   * @throws {TypeError} when `input` is neither a `Uint8Array` nor a string.
   * @example
   * ```ts
   * import { detectFormat } from "vael:archive";
   *
   * console.log(detectFormat("release.tar.zst")); // "tar.zst"
   * console.log(detectFormat("release.txz")); // "tar.xz"
   * console.log(detectFormat("release.tbz")); // "tar.bz2"
   * console.log(detectFormat(new Uint8Array([0x50, 0x4b, 0x03, 0x04]))); // "zip"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function detectFormat(input: Uint8Array | string): ArchiveFormat | null;

  /**
   * Synchronously pack in-memory entries into a `tar`, `tar.gz`, `tar.zst`,
   * `tar.xz`, `tar.bz2`, or `zip` byte buffer.
   *
   * Validates all entry paths, rejects traversal segments and duplicate paths,
   * and enforces resource limits (defaults for `ArchiveLimits` below, or
   * `options.limits`).
   *
   * @param entries Entries to pack into the archive.
   * @param options Format, optional compression level, and optional limits.
   * @returns Encoded archive bytes.
   * @throws {TypeError} on invalid argument types.
   * @throws {ArchiveError} on invalid format, unsafe path, duplicate entry, or limit exceeded.
   * @example
   * ```ts
   * import { packBytesSync } from "vael:archive";
   *
   * const bytes = packBytesSync(
   *   [{ path: "app/hello.txt", data: "hello\n", mode: 0o644 }],
   *   { format: "tar.gz", level: 6 },
   * );
   * console.log(bytes.byteLength);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function packBytesSync(entries: readonly PackEntry[], options: PackOptions): Uint8Array;

  /**
   * Synchronously unpack an in-memory archive buffer into validated
   * `UnpackedEntry` items.
   *
   * Enforces path-traversal, forbidden-entry, duplicate-entry, size/count, and
   * compression-bomb (`VAEL_ARCHIVE_ZIP_BOMB`) protections.
   *
   * @remarks `limits` bound the *decompressed* payload, not the input archive
   * length: this in-memory API copies the archive bytes into native memory and
   * materializes every entry, so peak memory is roughly input + 2–3× output
   * (Lite copies each payload again when rebuilding JS `Uint8Array`s). Prefer
   * `extract`/`extractSync`/`list` for large archives.
   * @param archiveBytes Raw archive container bytes.
   * @param options Optional format override and resource limits.
   * @returns Array of unpacked entries with payload bytes.
   * @throws {TypeError} on invalid argument types.
   * @throws {ArchiveError} on invalid format, corrupt archive, unsafe path, limit exceeded, or zip bomb.
   * @example
   * ```ts
   * import { packBytesSync, unpackBytesSync } from "vael:archive";
   *
   * const raw = packBytesSync([{ path: "note.txt", data: "hi" }], { format: "zip" });
   * const entries = unpackBytesSync(raw, { limits: { maxEntries: 100 } });
   * console.log(entries[0].path, entries[0].size);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function unpackBytesSync(
    archiveBytes: Uint8Array,
    options?: UnpackOptions,
  ): UnpackedEntry[];

  /**
   * Asynchronously list validated entry metadata in an archive file on disk
   * without retaining entry payloads.
   *
   * Available in both `vjs` (`vaeljs`) and native `vjs-lite` (`vaeljs-lite`);
   * not available on `wasm32`.
   *
   * @param path Path to the archive file on disk.
   * @param options Optional format override and resource limits.
   * @returns Promise resolving to an array of `ArchiveEntryInfo` records.
   * @throws {TypeError} on invalid argument types.
   * @throws {ArchiveError} on invalid format, corrupt archive, unsafe path, limit exceeded, or I/O error.
   * @example
   * ```ts
   * import { list } from "vael:archive";
   *
   * const entries = await list("./release.tar.gz");
   * console.log(entries.map((e) => `${e.path} (${e.size})`));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function list(path: string, options?: UnpackOptions): Promise<ArchiveEntryInfo[]>;

  /**
   * Synchronously list validated entry metadata in an archive file on disk
   * without retaining entry payloads.
   *
   * @param path Path to the archive file on disk.
   * @param options Optional format override and resource limits.
   * @returns Array of `ArchiveEntryInfo` records.
   * @throws {TypeError} on invalid argument types.
   * @throws {ArchiveError} on invalid format, corrupt archive, unsafe path, limit exceeded, or I/O error.
   * @example
   * ```ts
   * import { listSync } from "vael:archive";
   *
   * const entries = listSync("./bundle.zip");
   * console.log(entries.length);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function listSync(path: string, options?: UnpackOptions): ArchiveEntryInfo[];

  /**
   * Asynchronously read and verify a single regular file entry from an archive
   * file on disk.
   *
   * Available in both `vjs` (`vaeljs`) and native `vjs-lite` (`vaeljs-lite`);
   * not available on `wasm32`.
   *
   * @param path Path to the archive file on disk.
   * @param entryPath Normalized archive-relative path of the regular file entry.
   * @param options Optional format override and resource limits.
   * @returns Promise resolving to the uncompressed file bytes.
   * @throws {TypeError} on invalid argument types.
   * @throws {ArchiveError} on missing entry, directory entry, unsafe path, limit exceeded, zip bomb, or I/O error.
   * @example
   * ```ts
   * import { readEntry } from "vael:archive";
   *
   * const bytes = await readEntry("./release.tar.gz", "pkg/manifest.json");
   * console.log(new TextDecoder().decode(bytes));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function readEntry(
    path: string,
    entryPath: string,
    options?: UnpackOptions,
  ): Promise<Uint8Array>;

  /**
   * Synchronously read and verify a single regular file entry from an archive
   * file on disk.
   *
   * @param path Path to the archive file on disk.
   * @param entryPath Normalized archive-relative path of the regular file entry.
   * @param options Optional format override and resource limits.
   * @returns Uncompressed file bytes.
   * @throws {TypeError} on invalid argument types.
   * @throws {ArchiveError} on missing entry, directory entry, unsafe path, limit exceeded, zip bomb, or I/O error.
   * @example
   * ```ts
   * import { readEntrySync } from "vael:archive";
   *
   * const bytes = readEntrySync("./bundle.zip", "README.md");
   * console.log(bytes.byteLength);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function readEntrySync(
    path: string,
    entryPath: string,
    options?: UnpackOptions,
  ): Uint8Array;

  /**
   * Asynchronously extract an archive file into `destDir` with symlink guards,
   * canonical containment checks, and atomic overwrite policy.
   *
   * Available in both `vjs` (`vaeljs`) and native `vjs-lite` (`vaeljs-lite`);
   * not available on `wasm32`.
   *
   * @param archivePath Path to the archive file on disk.
   * @param destDir Destination directory on disk.
   * @param options Optional format, overwrite policy, stripComponents, and limits.
   * @returns Promise resolving to `ExtractResult` summary counts.
   * @throws {TypeError} on invalid argument types.
   * @throws {ArchiveError} on unsafe path, existing target (`overwrite: false`), limit exceeded, zip bomb, or I/O error.
   * @example
   * ```ts
   * import { extract } from "vael:archive";
   *
   * const res = await extract("./release.tar.gz", "./out");
   * console.log(res.filesExtracted, res.totalBytes);
   * ```
   * @example
   * ```ts
   * import { extract } from "vael:archive";
   *
   * const res = await extract("./pkg.tar.zst", "./app", {
   *   stripComponents: 1,
   *   overwrite: true,
   *   limits: { maxFileBytes: 16 * 1024 * 1024 },
   * });
   * console.log(res.dirsCreated, res.filesExtracted);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function extract(
    archivePath: string,
    destDir: string,
    options?: ExtractOptions,
  ): Promise<ExtractResult>;

  /**
   * Synchronously extract an archive file into `destDir` with symlink guards,
   * canonical containment checks, and atomic overwrite policy.
   *
   * @param archivePath Path to the archive file on disk.
   * @param destDir Destination directory on disk.
   * @param options Optional format, overwrite policy, stripComponents, and limits.
   * @returns `ExtractResult` summary counts.
   * @throws {TypeError} on invalid argument types.
   * @throws {ArchiveError} on unsafe path, existing target (`overwrite: false`), limit exceeded, zip bomb, or I/O error.
   * @example
   * ```ts
   * import { extractSync } from "vael:archive";
   *
   * const res = extractSync("./bundle.zip", "./dist");
   * console.log(res.filesExtracted, res.totalBytes);
   * ```
   * @example
   * ```ts
   * import { extractSync } from "vael:archive";
   *
   * const res = extractSync("./release.tar.gz", "./dist", {
   *   stripComponents: 1,
   *   overwrite: true,
   * });
   * console.log(res.filesExtracted);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function extractSync(
    archivePath: string,
    destDir: string,
    options?: ExtractOptions,
  ): ExtractResult;

  /**
   * Asynchronously create an archive file at `destPath` from host files or
   * directories without following symlinks, writing via a sibling temp file
   * and atomic commit.
   *
   * Available in both `vjs` (`vaeljs`) and native `vjs-lite` (`vaeljs-lite`);
   * not available on `wasm32`.
   *
   * @param destPath Destination archive file path.
   * @param sources Host file/directory paths or `CreateSource` mappings.
   * @param options Format, optional compression level, and overwrite flag.
   * @returns Promise resolving to `CreateResult` summary.
   * @throws {TypeError} on invalid argument types.
   * @throws {ArchiveError} on existing destination (`overwrite: false`), unsafe path, or I/O error.
   * @example
   * ```ts
   * import { create } from "vael:archive";
   *
   * const res = await create("./dist.tar.gz", ["./build", "./README.md"]);
   * console.log(res.entriesWritten, res.archiveBytes);
   * ```
   * @example
   * ```ts
   * import { create } from "vael:archive";
   *
   * const res = await create("./release.zip", [
   *   { path: "./target/release/vjs", archivePath: "bin/vjs" },
   *   { path: "./README.md", archivePath: "docs/README.md" },
   * ], { format: "zip", level: 9, overwrite: true });
   * console.log(res.path, res.entriesWritten);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function create(
    destPath: string,
    sources: readonly (string | CreateSource)[],
    options?: CreateOptions,
  ): Promise<CreateResult>;

  /**
   * Synchronously create an archive file at `destPath` from host files or
   * directories without following symlinks, writing via a sibling temp file
   * and atomic commit.
   *
   * @param destPath Destination archive file path.
   * @param sources Host file/directory paths or `CreateSource` mappings.
   * @param options Optional format, compression level, overwrite, symlink, and limit options.
   * @returns `CreateResult` summary.
   * @throws {TypeError} on invalid argument types.
   * @throws {ArchiveError} on existing destination (`overwrite: false`), unsafe path, or I/O error.
   * @example
   * ```ts
   * import { createSync } from "vael:archive";
   *
   * const res = createSync("./backup.tar.zst", ["./config"], { level: 3 });
   * console.log(res.entriesWritten, res.archiveBytes);
   * ```
   * @example
   * ```ts
   * import { createSync } from "vael:archive";
   *
   * const res = createSync("./artifact.zip", [
   *   { path: "./dist/app.js", archivePath: "app/index.js" },
   * ], { overwrite: true });
   * console.log(res.path);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function createSync(
    destPath: string,
    sources: readonly (string | CreateSource)[],
    options?: CreateOptions,
  ): CreateResult;
}
