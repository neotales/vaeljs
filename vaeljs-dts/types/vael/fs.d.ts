/**
 * Filesystem operations for both runtime profiles. Breaking change: unsuffixed
 * I/O is asynchronous; use Sync variants for synchronous work. Directory and
 * traversal results are iterables. The former exists, remove and readDir names
 * are unavailable. Text uses strict UTF-8. Read and write maxBytes applies to
 * both async and sync calls. wasm32 / virtual-fs has the same surface but native
 * capabilities including links, permissions and locks return VAEL_FS_UNSUPPORTED.
 * Async failures reject; synchronous failures throw. Iterators execute on first next.
 * Options must be plain own-data objects; unknown keys, accessors, proxies and
 * extra arguments are rejected. Omitted/undefined fields take defaults, not null.
 * Paths are native strings or branded local file URLs, never remote URL hosts;
 * native access is not sandboxed. VFS rejects remaining ".." segments.
 * Async relative paths capture cwd at invocation; iterator inputs snapshot at first next.
 * Native limits include 256 open resources/queued operations per runtime and
 * 32 MiB pending buffers (a sole whole-file read may grow beyond that budget).
 * VFS additionally enforces 128 file inodes, 128 directories, 1 MiB/file,
 * 4 MiB total, depth 32 and 1024 normalized UTF-8 path bytes.
 * @since 0.0.0-alpha.0
 */
declare module "vael:fs" {
  /**
   * Whole-file read limits; omitted maxBytes means unlimited, subject to backend quotas.
   * @since 0.0.0-alpha.15
   */
  export interface ReadFileOptions {
    /** Nonnegative safe-integer byte ceiling; exceeding it fails VAEL_FS_TOO_LARGE. @since 0.0.0-alpha.0 */
    maxBytes?: number;
    /** Caller-owned cancellation signal; defined signals are rejected by Sync calls. @since 0.0.0-alpha.15 */
    signal?: AbortSignal;
  }
  /** Compatibility name for whole-file read options. @since 0.0.0-alpha.0 */
  export type ReadOptions = ReadFileOptions;
  /** Scalar/stream write policy; failures can leave partial output. @since 0.0.0-alpha.15 */
  export interface WriteFileOptions {
    /** Append rather than truncate; default false. @since 0.0.0-alpha.0 */
    append?: boolean;
    /** Create missing files; default true. @since 0.0.0-alpha.0 */
    create?: boolean;
    /** Exclusive creation, even with create false; incompatible with append. @since 0.0.0-alpha.0 */
    createNew?: boolean;
    /** Integer 0..0o7777; when supplied, also applies to existing destinations. @since 0.0.0-alpha.15 */
    mode?: number;
    /** Async cancellation; Sync calls reject any defined signal. @since 0.0.0-alpha.15 */
    signal?: AbortSignal;
    /** Nonnegative safe-integer encoded-byte ceiling; default unlimited within backend quotas. @since 0.0.0-alpha.15 */
    maxBytes?: number;
  }
  /** Compatibility name for scalar/stream write options. @since 0.0.0-alpha.0 */
  export type WriteOptions = WriteFileOptions;
  /** Sibling-temp publication policy; does not preserve old destination permissions. @since 0.0.0-alpha.0 */
  export interface AtomicWriteOptions {
    /** Flush new file before publication; default true, not a portable power-loss guarantee. @since 0.0.0-alpha.0 */
    sync?: boolean;
    /** Replace the destination entry; default true. False requires exclusive publication support. @since 0.0.0-alpha.0 */
    overwrite?: boolean;
    /** New inode mode, integer 0..0o7777; default 0o600 on Unix, subject to umask. @since 0.0.0-alpha.15 */
    mode?: number;
    /** Async cancellation; cancellation after publication does not roll it back. @since 0.0.0-alpha.15 */
    signal?: AbortSignal;
  }
  /** Single-file copy policy; overwrite defaults to false, unlike upstream. @since 0.0.0-alpha.15 */
  export interface CopyFileOptions { overwrite?: boolean; }
  /** Recursive copy policy; overwrite and preserveTimestamps both default to false. @since 0.0.0-alpha.0 */
  export interface CpOptions {
    /** Replace conflicts/merge directories without traversing destination links; default false. @since 0.0.0-alpha.0 */
    overwrite?: boolean;
    /** Preserve access/modification instants; default false, unsupported preservation fails. @since 0.0.0-alpha.15 */
    preserveTimestamps?: boolean;
  }
  /** Compatibility name for recursive copy options. @since 0.0.0-alpha.0 */
  export type CopyOptions = CpOptions;
  /** Move policy; overwrite defaults to false. @since 0.0.0-alpha.15 */
  export interface MoveOptions { overwrite?: boolean; }
  /** Creation-only mode (default 0o777 on Unix before umask); recursive defaults false. @since 0.0.0-alpha.0 */
  export interface MkdirOptions {
    /** Create parents and accept existing directories; default false. @since 0.0.0-alpha.0 */
    recursive?: boolean;
    /** Creation-only integer 0..0o7777; Windows/VFS do not enforce Unix permissions. @since 0.0.0-alpha.15 */
    mode?: number;
  }
  /** Recursive defaults false; terminal links are never traversed. @since 0.0.0-alpha.0 */
  export interface RmOptions { recursive?: boolean; }
  /** Compatibility name for recursive removal options. @since 0.0.0-alpha.0 */
  export type RemoveOptions = RmOptions;
  /**
   * Persistent temporary path creation. Dir defaults to the OS temp directory
   * (virtual /tmp on VFS); explicit dir must exist. Prefix/suffix default empty
   * and must contain no separators, NUL, or unpaired surrogates.
   * @since 0.0.0-alpha.15
   */
  export interface MakeTempOptions { dir?: string; prefix?: string; suffix?: string; }
  /** Native link type hint; Unix ignores it after validation, junction is unsupported. @since 0.0.0-alpha.15 */
  export interface SymlinkOptions { type: "file" | "dir" | "junction"; }
  /**
   * Read defaults true; other flags default false, mode defaults 0o666 before umask.
   * Append grants write access. Truncate requires write; create/createNew requires
   * write or append. Append+createNew and write+append+truncate are invalid.
   * Mode affects new files only; Windows modes are not ACL guarantees.
   * @since 0.0.0-alpha.15
   */
  export interface OpenOptions {
    read?: boolean; write?: boolean; append?: boolean; truncate?: boolean;
    create?: boolean; createNew?: boolean; mode?: number;
  }
  /** Reserved raw-mode option; setRaw remains unsupported. @since 0.0.0-alpha.15 */
  export interface SetRawOptions { cbreak: boolean; }
  /** Extended/globstar default true; caseInsensitive defaults false. @since 0.0.0-alpha.15 */
  export interface GlobOptions {
    extended?: boolean; globstar?: boolean; caseInsensitive?: boolean;
  }
  /**
   * Preorder traversal filters. All include flags default true, followSymlinks
   * false, canonicalize true. Max depth defaults to 64; larger values/Infinity
   * cannot bypass that hard cap. Skip prunes; exts/match filter emission only.
   * Arrays OR internally; exts and match combine with AND. Empty exts/match
   * emits nothing. Regexes are privately copied; caller lastIndex is unchanged.
   * @since 0.0.0-alpha.15
   */
  export interface WalkOptions {
    maxDepth?: number;
    includeFiles?: boolean; includeDirs?: boolean; includeSymlinks?: boolean;
    followSymlinks?: boolean; canonicalize?: boolean;
    exts?: string[]; match?: RegExp[]; skip?: RegExp[];
  }
  /**
   * Glob search policy: root defaults to captured cwd, exclude to [], includeDirs
   * and canonicalize to true, followSymlinks to false. Absolute patterns are not
   * rebased by root; relative excludes resolve against root and prune directories.
   * @since 0.0.0-alpha.15
   */
  export interface ExpandGlobOptions extends GlobOptions {
    root?: string; exclude?: string[]; includeDirs?: boolean;
    followSymlinks?: boolean; canonicalize?: boolean;
  }
  /** Frozen directory-entry snapshot; name is a basename, never "." or "..". @since 0.0.0-alpha.0 */
  export interface DirEntry {
    /** Original entry fields, reporting the entry itself rather than following links. @since 0.0.0-alpha.0 */
    name: string; isFile: boolean; isDirectory: boolean; isSymlink: boolean;
  }
  /** Frozen traversal entry; walk preserves relative roots, glob returns absolute paths. @since 0.0.0-alpha.15 */
  export interface WalkEntry extends DirEntry { path: string; }
  /**
   * Frozen metadata snapshot; size is bytes. Unavailable timestamps/platform
   * fields are null, not fabricated values. Dates are fresh but internally mutable.
   * Windows Unix-specific fields are null; VFS has virtual inode/timestamps and
   * no permission enforcement. modifiedMs is whole epoch milliseconds.
   * @since 0.0.0-alpha.0
   */
  export interface FileInfo {
    /** Entry kind flags and byte size. @since 0.0.0-alpha.0 */
    isFile: boolean; isDirectory: boolean; isSymlink: boolean; size: number;
    /** Modification/access/birth instants, null when unavailable. @since 0.0.0-alpha.15 */
    mtime: Date | null; atime: Date | null; birthtime: Date | null;
    /** Platform metadata; nullable fields are null when unsupported or not safely representable. @since 0.0.0-alpha.15 */
    dev: number; ino: number | null; mode: number | null; nlink: number | null;
    /** Unix owner/group/device metadata. @since 0.0.0-alpha.15 */
    uid: number | null; gid: number | null; rdev: number | null;
    /** Filesystem block size in bytes and allocated block count. @since 0.0.0-alpha.15 */
    blksize: number | null; blocks: number | null;
    /** Unix special-file flags, null on Windows. @since 0.0.0-alpha.15 */
    isBlockDevice: boolean | null; isCharDevice: boolean | null;
    /** Unix special-file flags, null on Windows. @since 0.0.0-alpha.15 */
    isFifo: boolean | null; isSocket: boolean | null;
    /** Whole epoch milliseconds and native readonly flag. @since 0.0.0-alpha.0 */
    modifiedMs: number | null; readonly: boolean;
  }
  /**
   * Stable own error codes; match codes/classes, never message text.
   * ABORTED, BAD_RESOURCE and UNSUPPORTED were added in 0.0.0-alpha.15.
   * @since 0.0.0-alpha.0
   */
  export type FsErrorCode =
    | "VAEL_FS_NOT_FOUND"
    | "VAEL_FS_ALREADY_EXISTS"
    | "VAEL_FS_PERMISSION_DENIED"
    | "VAEL_FS_IS_A_DIRECTORY"
    | "VAEL_FS_NOT_A_DIRECTORY"
    | "VAEL_FS_DIRECTORY_NOT_EMPTY"
    | "VAEL_FS_INVALID_PATH"
    | "VAEL_FS_INVALID_ARGUMENT"
    | "VAEL_FS_INVALID_UTF8"
    | "VAEL_FS_TOO_LARGE"
    | "VAEL_FS_IO"
    | "VAEL_FS_ABORTED"
    | "VAEL_FS_BAD_RESOURCE"
    | "VAEL_FS_UNSUPPORTED";
  /**
   * Caller-owned open file; close/dispose on every exit, after awaiting active work.
   * One operation may be in flight: concurrent calls fail VAEL_FS_BAD_RESOURCE.
   * Streams share the cursor and own their direction until terminal/cancel/abort;
   * EOF or stream close never closes this file. `seek` moves that shared cursor.
   * `readAt` is positional and does not move it. There is no raw descriptor.
   * Whole-file reads are capped at 32 MiB even when `maxBytes` is omitted.
   * @since 0.0.0-alpha.15
   */
  export interface FsFile extends Disposable, AsyncDisposable {
    /**
     * Cached 64 KiB pull stream; requires read access. Caller still owns file disposal.
     * @throws {Error} VAEL_FS_BAD_RESOURCE for closed/forged/non-readable handles.
     * @since 0.0.0-alpha.15
     */
    readonly readable: ReadableStream<Uint8Array>;
    /**
     * Cached backpressured stream; requires write access and does not auto-close the file.
     * @throws {Error} VAEL_FS_BAD_RESOURCE for closed/forged/non-writable handles.
     * @since 0.0.0-alpha.15
     */
    readonly writable: WritableStream<Uint8Array>;
  /**
   * Release this file and its locks synchronously; repeated close is a no-op.
   * Busy refusal neither cancels active work nor closes the file.
   * @returns Nothing after the idle handle has been released.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for a forged receiver or busy handle.
   * @example
   * ```ts
   * import { mktemp, open, rm } from "vael:fs";
   * const path = await mktemp();
   * try {
   *   const file = await open(path);
   *   try { await file.stat(); } finally { file.close(); }
   * } finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
    close(): void;
  /**
   * Dispose exactly as close does; await all operations before leaving a using scope.
   * @returns Nothing; an already closed file remains closed.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for a forged receiver or busy handle.
   * @example
   * ```ts
   * import { mktemp, open, rm } from "vael:fs";
   * const path = await mktemp();
   * try { using file = await open(path); await file.stat(); }
   * finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
    [Symbol.dispose](): void;
  /**
   * Test whether the native file is a terminal; ordinary files and VFS return false.
   * @returns Whether the live file is attached to a terminal.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for a closed, forged or busy handle.
   * @example
   * ```ts
   * import { mktemp, open, rm } from "vael:fs";
   * const path = await mktemp();
   * try { using file = await open(path); const terminal = file.isTerminal(); }
   * finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
    isTerminal(): boolean;
  /**
   * Validate a raw-mode request, then refuse it on every backend, including terminals.
   * @param mode Whether raw mode is requested.
   * @param options Optional cbreak flag; no raw-mode behavior is implemented.
   * @returns Never returns successfully.
   * @throws {TypeError} Invalid mode or options.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for an invalid/busy handle; otherwise VAEL_FS_UNSUPPORTED.
   * @example
   * ```ts
   * import { mktemp, open, rm } from "vael:fs";
   * const path = await mktemp();
   * try {
   *   using file = await open(path);
   *   try { file.setRaw(true); } catch (error) {
   *     if ((error as { code?: string }).code !== "VAEL_FS_UNSUPPORTED") throw error;
   *   }
   * } finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
    setRaw(mode: boolean, options?: SetRawOptions): void;
  /**
   * Fill a buffer prefix and advance the shared cursor; partial reads are normal.
   * Do not detach or mutate the destination while awaiting completion.
   * @param p Fixed, non-shared Uint8Array of at most 1 MiB; untouched suffix is preserved.
   * @returns Bytes read, null at EOF, or 0 for an empty buffer even at EOF.
   * @throws {TypeError} Invalid/detached/resizable/shared buffer, including detachment while pending.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for closed/busy/non-readable or stream-owned access;
   * VAEL_FS_TOO_LARGE for oversized buffers; VAEL_FS_IO for read failure.
   * @example
   * ```ts
   * import { mktemp, open, writeTextFile, rm } from "vael:fs";
   * const path = await mktemp();
   * try {
   *   await writeTextFile(path, "hello");
   *   using file = await open(path);
   *   const bytes = new Uint8Array(8);
   *   const count = await file.read(bytes);
   * } finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
    read(p: Uint8Array): Promise<number | null>;
  /**
   * Synchronously fill a buffer prefix, advancing the shared cursor.
   * @param p Fixed, non-shared Uint8Array of at most 1 MiB.
   * @returns Partial byte count, null at EOF, or 0 for an empty buffer.
   * @throws {TypeError} Invalid, detached, resizable or shared buffer.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for closed/busy/non-readable or stream-owned access;
   * VAEL_FS_TOO_LARGE for oversized buffers; VAEL_FS_IO for read failure.
   * @example
   * ```ts
   * import { mktempSync, openSync, writeTextFileSync, rmSync } from "vael:fs";
   * const path = mktempSync();
   * try {
   *   writeTextFileSync(path, "hello");
   *   using file = openSync(path);
   *   const count = file.readSync(new Uint8Array(8));
   * } finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
    readSync(p: Uint8Array): number | null;
  /**
   * Write snapshotted bytes at the shared cursor; loop on partial progress.
   * @param p Fixed, non-shared Uint8Array of at most 1 MiB, copied at invocation.
   * @returns Bytes written; may be partial, and is 0 for an empty buffer.
   * @throws {TypeError} Invalid, detached, resizable or shared buffer.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for closed/busy/non-writable or stream-owned access;
   * VAEL_FS_TOO_LARGE for buffer/backend limits; VAEL_FS_IO for write failure.
   * @example
   * ```ts
   * import { mktemp, open, rm } from "vael:fs";
   * const path = await mktemp();
   * try {
   *   using file = await open(path, { write: true });
   *   const bytes = new Uint8Array([104, 105]);
   *   for (let offset = 0; offset < bytes.length;) {
   *     const count = await file.write(bytes.subarray(offset));
   *     if (count === 0) throw new Error("No write progress");
   *     offset += count;
   *   }
   * } finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
    write(p: Uint8Array): Promise<number>;
  /**
   * Synchronously write at the shared cursor; loop on partial progress.
   * @param p Fixed, non-shared Uint8Array of at most 1 MiB.
   * @returns Partial byte count, or 0 for empty input.
   * @throws {TypeError} Invalid, detached, resizable or shared buffer.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for closed/busy/non-writable or stream-owned access;
   * VAEL_FS_TOO_LARGE for buffer/backend limits; VAEL_FS_IO for write failure.
   * @example
   * ```ts
   * import { mktempSync, openSync, rmSync } from "vael:fs";
   * const path = mktempSync();
   * try {
   *   using file = openSync(path, { write: true });
   *   const bytes = new Uint8Array([104, 105]);
   *   for (let offset = 0; offset < bytes.length;) {
   *     const count = file.writeSync(bytes.subarray(offset));
   *     if (count === 0) throw new Error("No write progress");
   *     offset += count;
   *   }
   * } finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
    writeSync(p: Uint8Array): number;
  /**
   * Snapshot metadata for the opened inode, even after its path is renamed/unlinked.
   * @returns Frozen metadata with byte size and nullable platform fields.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for closed/forged/busy handles;
   * VAEL_FS_TOO_LARGE for unrepresentable size; VAEL_FS_IO for metadata failure.
   * @example
   * ```ts
   * import { mktemp, open, rm } from "vael:fs";
   * const path = await mktemp();
   * try { using file = await open(path); const info = await file.stat(); }
   * finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
    stat(): Promise<FileInfo>;
  /**
   * Synchronously snapshot metadata for the opened inode, not its former path.
   * @returns Frozen metadata with byte size and nullable platform fields.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for closed/forged/busy handles;
   * VAEL_FS_TOO_LARGE for unrepresentable size; VAEL_FS_IO for metadata failure.
   * @example
   * ```ts
   * import { mktempSync, openSync, rmSync } from "vael:fs";
   * const path = mktempSync();
   * try { using file = openSync(path); const info = file.statSync(); }
   * finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
    statSync(): FileInfo;
  /**
   * Flush file data and metadata to storage; VFS validates and does no device I/O.
   * @returns Completion of the flush, not a portable directory-entry durability guarantee.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for closed/forged/busy handles;
   * VAEL_FS_IO or VAEL_FS_UNSUPPORTED if the storage flush fails.
   * @example
   * ```ts
   * import { mktemp, open, rm } from "vael:fs";
   * const path = await mktemp();
   * try { using file = await open(path, { write: true }); await file.sync(); }
   * finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
    sync(): Promise<void>;
  /**
   * Synchronously flush file data and metadata; VFS performs a validated no-op.
   * @returns Nothing after flush; does not promise portable directory-entry durability.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for closed/forged/busy handles;
   * VAEL_FS_IO or VAEL_FS_UNSUPPORTED if the storage flush fails.
   * @example
   * ```ts
   * import { mktempSync, openSync, rmSync } from "vael:fs";
   * const path = mktempSync();
   * try { using file = openSync(path, { write: true }); file.syncSync(); }
   * finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
    syncSync(): void;
  /**
   * Flush file content without requiring unrelated metadata; VFS is a validated no-op.
   * @returns Completion of the data flush.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for closed/forged/busy handles;
   * VAEL_FS_IO or VAEL_FS_UNSUPPORTED if the storage flush fails.
   * @example
   * ```ts
   * import { mktemp, open, rm } from "vael:fs";
   * const path = await mktemp();
   * try { using file = await open(path, { write: true }); await file.syncData(); }
   * finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
    syncData(): Promise<void>;
  /**
   * Synchronously flush content without requiring unrelated metadata; VFS is a no-op.
   * @returns Nothing after the validated data flush.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for closed/forged/busy handles;
   * VAEL_FS_IO or VAEL_FS_UNSUPPORTED if the storage flush fails.
   * @example
   * ```ts
   * import { mktempSync, openSync, rmSync } from "vael:fs";
   * const path = mktempSync();
   * try { using file = openSync(path, { write: true }); file.syncDataSync(); }
   * finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
    syncDataSync(): void;
  /**
   * Resize the open writable file, extending with zero bytes; does not seek the cursor.
   * @param len Nonnegative safe-integer byte length; default 0.
   * @returns Completion of resizing.
   * @throws {TypeError} Length is not a number.
   * @throws {RangeError} Length is negative, fractional or not safely representable.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for closed/busy/non-writable handles;
   * VAEL_FS_TOO_LARGE for backend quotas; VAEL_FS_IO for resize failure.
   * @example
   * ```ts
   * import { mktemp, open, rm } from "vael:fs";
   * const path = await mktemp();
   * try { using file = await open(path, { write: true }); await file.truncate(32); }
   * finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
    truncate(len?: number): Promise<void>;
  /**
   * Synchronously resize the writable file, zero-filling extension without seeking.
   * @param len Nonnegative safe-integer byte length; default 0.
   * @returns Nothing after resizing.
   * @throws {TypeError} Length is not a number.
   * @throws {RangeError} Length is negative, fractional or not safely representable.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for closed/busy/non-writable handles;
   * VAEL_FS_TOO_LARGE for backend quotas; VAEL_FS_IO for resize failure.
   * @example
   * ```ts
   * import { mktempSync, openSync, rmSync } from "vael:fs";
   * const path = mktempSync();
   * try { using file = openSync(path, { write: true }); file.truncateSync(32); }
   * finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
    truncateSync(len?: number): void;
  /**
   * Move the shared file cursor to an absolute byte offset.
   * @param position Nonnegative safe-integer byte offset.
   * @returns The resulting cursor position.
   * @throws {TypeError} Position is not a number.
   * @throws {RangeError} Position is negative, fractional, or not a safe integer.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for a closed, forged, or busy handle.
   * @example
   * ```ts
   * import { mktemp, open, rm, writeFile } from "vael:fs";
   * const path = await mktemp();
   * try { await writeFile(path, "abcdef"); using file = await open(path); await file.seek(2); }
   * finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.20
   */
    seek(position: number): Promise<number>;
  /**
   * Synchronously move the shared file cursor.
   * @param position Nonnegative safe-integer byte offset.
   * @returns The resulting cursor position.
   * @throws {TypeError} Position is not a number.
   * @throws {RangeError} Position is negative, fractional, or not a safe integer.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for a closed, forged, or busy handle.
   * @example
   * ```ts
   * import { mktempSync, openSync, rmSync, writeFileSync } from "vael:fs";
   * const path = mktempSync();
   * try { writeFileSync(path, "abcdef"); using file = openSync(path); file.seekSync(2); }
   * finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.20
   */
    seekSync(position: number): number;
  /**
   * Read into a buffer at an absolute offset without moving the shared cursor.
   * @param buffer Destination view, at most 1 MiB.
   * @param position Nonnegative safe-integer byte offset.
   * @returns Bytes copied, or 0 at EOF.
   * @throws {TypeError} Destination view or position is invalid.
   * @throws {RangeError} Position is not a safe integer, or the buffer exceeds 1 MiB.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for a closed, non-readable, or busy handle.
   * @example
   * ```ts
   * import { mktemp, open, rm, writeFile } from "vael:fs";
   * const path = await mktemp();
   * try { await writeFile(path, "abcdef"); using file = await open(path); await file.readAt(new Uint8Array(3), 2); }
   * finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.20
   */
    readAt(buffer: Uint8Array, position: number): Promise<number>;
  /**
   * Synchronously read at an absolute offset without moving the shared cursor.
   * @param buffer Destination view, at most 1 MiB.
   * @param position Nonnegative safe-integer byte offset.
   * @returns Bytes copied, or 0 at EOF.
   * @throws {TypeError} Destination view or position is invalid.
   * @throws {RangeError} Position is not a safe integer, or the buffer exceeds 1 MiB.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for a closed, non-readable, or busy handle.
   * @example
   * ```ts
   * import { mktempSync, openSync, rmSync, writeFileSync } from "vael:fs";
   * const path = mktempSync();
   * try { writeFileSync(path, "abcdef"); using file = openSync(path); file.readAtSync(new Uint8Array(3), 2); }
   * finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.20
   */
    readAtSync(buffer: Uint8Array, position: number): number;
  /**
   * Read from the shared cursor until EOF, capped at 32 MiB.
   * @returns The bytes that were read.
   * @throws {Error} VAEL_FS_TOO_LARGE above 32 MiB, or VAEL_FS_BAD_RESOURCE when closed or busy.
   * @example
   * ```ts
   * import { mktemp, open, rm, writeFile } from "vael:fs";
   * const path = await mktemp();
   * try { await writeFile(path, "hi"); using file = await open(path); await file.readAll(); }
   * finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.20
   */
    readAll(): Promise<Uint8Array>;
  /**
   * Synchronously read from the shared cursor until EOF, capped at 32 MiB.
   * @returns The bytes that were read.
   * @throws {Error} VAEL_FS_TOO_LARGE above 32 MiB, or VAEL_FS_BAD_RESOURCE when closed or busy.
   * @example
   * ```ts
   * import { mktempSync, openSync, rmSync, writeFileSync } from "vael:fs";
   * const path = mktempSync();
   * try { writeFileSync(path, "hi"); using file = openSync(path); file.readAllSync(); }
   * finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.20
   */
    readAllSync(): Uint8Array;
  /**
   * Wait for in-flight work, then close this file.
   * @returns Nothing after the handle is closed.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for a forged or busy receiver.
   * @example
   * ```ts
   * import { mktemp, open, rm } from "vael:fs";
   * const path = await mktemp();
   * try { const file = await open(path); await file[Symbol.asyncDispose](); }
   * finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.20
   */
    [Symbol.asyncDispose](): Promise<void>;
  /**
   * Set access/modification times on this inode, including virtual files.
   * @param atime Access instant: epoch seconds or a valid Date.
   * @param mtime Modification instant: epoch seconds or a valid Date.
   * @returns Completion of the timestamp update.
   * @throws {TypeError} Timestamp is neither a number nor a branded Date.
   * @throws {RangeError} Invalid Date, nonfinite value or absolute epoch seconds over 1e11.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for closed/forged/busy handles;
   * VAEL_FS_PERMISSION_DENIED, VAEL_FS_UNSUPPORTED or VAEL_FS_IO if times cannot be set.
   * @example
   * ```ts
   * import { mktemp, open, rm } from "vael:fs";
   * const path = await mktemp();
   * try { using file = await open(path, { write: true }); await file.utimes(0, 0); }
   * finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
    utimes(atime: number | Date, mtime: number | Date): Promise<void>;
  /**
   * Synchronously set this inode's timestamps, including virtual files.
   * @param atime Access instant: epoch seconds or a valid Date.
   * @param mtime Modification instant: epoch seconds or a valid Date.
   * @returns Nothing after updating timestamps.
   * @throws {TypeError} Timestamp is neither a number nor a branded Date.
   * @throws {RangeError} Invalid Date, nonfinite value or absolute epoch seconds over 1e11.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for closed/forged/busy handles;
   * VAEL_FS_PERMISSION_DENIED, VAEL_FS_UNSUPPORTED or VAEL_FS_IO if times cannot be set.
   * @example
   * ```ts
   * import { mktempSync, openSync, rmSync } from "vael:fs";
   * const path = mktempSync();
   * try { using file = openSync(path, { write: true }); file.utimesSync(0, 0); }
   * finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
    utimesSync(atime: number | Date, mtime: number | Date): void;
  /**
   * Acquire a native advisory lock; nonparticipating writers need not obey it.
   * Lock state belongs to this handle and is released on close.
   * @param exclusive True (default) for exclusive, false for shared locking.
   * @returns Completion when acquired; do not overlap other operations while waiting.
   * @throws {TypeError} Exclusive is not boolean.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for closed/busy/already-locked handles;
   * VAEL_FS_UNSUPPORTED on VFS/wasm or unsupported filesystems; VAEL_FS_IO for lock failure.
   * @example
   * ```ts
   * import { mktemp, open, rm } from "vael:fs";
   * const path = await mktemp();
   * try {
   *   using file = await open(path, { write: true });
   *   try { await file.lock(); await file.unlock(); } catch (error) {
   *     if ((error as { code?: string }).code !== "VAEL_FS_UNSUPPORTED") throw error;
   *   }
   * } finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
    lock(exclusive?: boolean): Promise<void>;
  /**
   * Block for a native advisory lock; never schedule its release on this same event loop.
   * @param exclusive True (default) for exclusive, false for shared locking.
   * @returns Nothing when acquired; close also releases the lock.
   * @throws {TypeError} Exclusive is not boolean.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for closed/busy/already-locked handles;
   * VAEL_FS_UNSUPPORTED on VFS/wasm or unsupported filesystems; VAEL_FS_IO for lock failure.
   * @example
   * ```ts
   * import { mktempSync, openSync, rmSync } from "vael:fs";
   * const path = mktempSync();
   * try {
   *   using file = openSync(path, { write: true });
   *   try { file.lockSync(); file.unlockSync(); } catch (error) {
   *     if ((error as { code?: string }).code !== "VAEL_FS_UNSUPPORTED") throw error;
   *   }
   * } finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
    lockSync(exclusive?: boolean): void;
  /**
   * Release this handle's advisory lock; idle unlocked native handles are a no-op.
   * @returns Completion of unlock.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for closed/forged/busy handles;
   * VAEL_FS_UNSUPPORTED on VFS/wasm even without a lock; VAEL_FS_IO on native failure.
   * @example
   * ```ts
   * import { mktemp, open, rm } from "vael:fs";
   * const path = await mktemp();
   * try {
   *   using file = await open(path, { write: true });
   *   try { await file.lock(); await file.unlock(); } catch (error) {
   *     if ((error as { code?: string }).code !== "VAEL_FS_UNSUPPORTED") throw error;
   *   }
   * } finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
    unlock(): Promise<void>;
  /**
   * Synchronously release this handle's advisory lock; native idle unlock is a no-op.
   * @returns Nothing after unlock.
   * @throws {Error} VAEL_FS_BAD_RESOURCE for closed/forged/busy handles;
   * VAEL_FS_UNSUPPORTED on VFS/wasm even without a lock; VAEL_FS_IO on native failure.
   * @example
   * ```ts
   * import { mktempSync, openSync, rmSync } from "vael:fs";
   * const path = mktempSync();
   * try {
   *   using file = openSync(path, { write: true });
   *   try { file.lockSync(); file.unlockSync(); } catch (error) {
   *     if ((error as { code?: string }).code !== "VAEL_FS_UNSUPPORTED") throw error;
   *   }
   * } finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
    unlockSync(): void;
  }
  /**
   * Missing-path error with fixed VAEL_FS_NOT_FOUND code; directly extends Error.
   * @example
   * ```ts
   * import { NotFoundError } from "vael:fs"; new NotFoundError("missing");
   * ```
   * @since 0.0.0-alpha.15
   */
  export class NotFoundError extends Error {
    /** Stable missing-path code, also recognized by isNotFoundError. @since 0.0.0-alpha.15 */
    readonly code: "VAEL_FS_NOT_FOUND";
  /**
   * Create a missing-path error without performing filesystem I/O.
   * @param message Caller-supplied diagnostic; omit sensitive path text.
   * @param innerError Optional underlying error, retained as cause.
   * @returns A NotFoundError with its own fixed code and name.
   * @throws {TypeError} Invalid constructor argument types or arity.
   * @example
   * ```ts
   * import { NotFoundError } from "vael:fs"; new NotFoundError("missing");
   * ```
   * @since 0.0.0-alpha.15
   */
    constructor(message: string, innerError?: Error);
  }
  /**
   * Exclusive-target collision with fixed VAEL_FS_ALREADY_EXISTS code.
   * @example
   * ```ts
   * import { AlreadyExistsError } from "vael:fs"; new AlreadyExistsError("exists");
   * ```
   * @since 0.0.0-alpha.15
   */
  export class AlreadyExistsError extends Error {
    /** Stable exclusive-collision code. @since 0.0.0-alpha.15 */
    readonly code: "VAEL_FS_ALREADY_EXISTS";
  /**
   * Create a target-collision error without performing filesystem I/O.
   * @param message Caller-supplied diagnostic; omit sensitive path text.
   * @param innerError Optional underlying error, retained as cause.
   * @returns An AlreadyExistsError with its own fixed code and name.
   * @throws {TypeError} Invalid constructor argument types or arity.
   * @example
   * ```ts
   * import { AlreadyExistsError } from "vael:fs"; new AlreadyExistsError("exists");
   * ```
   * @since 0.0.0-alpha.15
   */
    constructor(message: string, innerError?: Error);
  }
  /**
   * Refused directory self/descendant move; code is VAEL_FS_INVALID_ARGUMENT.
   * @example
   * ```ts
   * import { SubdirectoryMoveError } from "vael:fs"; new SubdirectoryMoveError("src", "dest");
   * ```
   * @since 0.0.0-alpha.15
   */
  export class SubdirectoryMoveError extends Error {
    /** Semantic refusal, not a generic native I/O failure. @since 0.0.0-alpha.15 */
    readonly code: "VAEL_FS_INVALID_ARGUMENT";
  /**
   * Describe a refused directory self/descendant move using a path-redacted message.
   * @param src Source directory path or local file URL.
   * @param dest Refused destination path or local file URL.
   * @returns A SubdirectoryMoveError; construction does not move anything.
   * @throws {TypeError} Invalid constructor argument types or arity.
   * @example
   * ```ts
   * import { SubdirectoryMoveError } from "vael:fs"; new SubdirectoryMoveError("src", "dest");
   * ```
   * @since 0.0.0-alpha.15
   */
    constructor(src: string | URL, dest: string | URL);
  }
  /**
   * Traversal failure wrapper; preserves cause and normalized traversal root.
   * The cause's fs code is retained, or VAEL_FS_IO for a foreign/uncoded cause.
   * @example
   * ```ts
   * import { WalkError } from "vael:fs"; new WalkError(new Error(), ".");
   * ```
   * @since 0.0.0-alpha.15
   */
  export class WalkError extends Error {
    /** Safely obtained cause code, defaulting to VAEL_FS_IO. @since 0.0.0-alpha.15 */
    readonly code: FsErrorCode;
    /** Normalized traversal input root, not the failed child's path. @since 0.0.0-alpha.15 */
    readonly root: string;
  /**
   * Wrap a traversal failure without coercing the cause or embedding it in the message.
   * @param cause Underlying failure, retained unmodified.
   * @param root Normalized input root, deliberately exposed as the root property.
   * @returns A WalkError, not a NotFoundError even when its code is VAEL_FS_NOT_FOUND.
   * @throws {TypeError} Root is not a string, or constructor arity is invalid.
   * @example
   * ```ts
   * import { WalkError } from "vael:fs"; new WalkError(new Error(), ".");
   * ```
   * @since 0.0.0-alpha.15
   */
    constructor(cause: unknown, root: string);
  }
  /**
   * Change native permissions; Windows only maps readonly bits, not ACLs.
   * VFS/wasm refuses explicit permission changes.
   * @param path Existing path or local file URL.
   * @param mode Integer permission bits in 0..0o7777.
   * @returns Completion of the permission change.
   * @throws {TypeError} Invalid path/mode type.
   * @throws {RangeError} Mode is not an integer in 0..0o7777.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for an absent target.
   * @throws {Error} VAEL_FS_INVALID_PATH, VAEL_FS_NOT_A_DIRECTORY or
   * VAEL_FS_PERMISSION_DENIED for path access; VAEL_FS_UNSUPPORTED on VFS/wasm;
   * VAEL_FS_IO for other native failures.
   * @example
   * ```ts
   * import { chmod, mktemp, rm } from "vael:fs";
   * const path = await mktemp();
   * try { await chmod(path, 0o600); } catch (error) {
   *   if ((error as { code?: string }).code !== "VAEL_FS_UNSUPPORTED") throw error;
   * } finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function chmod(path: string | URL, mode: number): Promise<void>;
  /**
   * Synchronously change native permissions; Windows only maps readonly bits.
   * @param path Existing path or local file URL.
   * @param mode Integer permission bits in 0..0o7777.
   * @returns Nothing after changing permissions; no ACL guarantee.
   * @throws {TypeError} Invalid path/mode type.
   * @throws {RangeError} Mode is not an integer in 0..0o7777.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for an absent target.
   * @throws {Error} VAEL_FS_INVALID_PATH, VAEL_FS_NOT_A_DIRECTORY or
   * VAEL_FS_PERMISSION_DENIED for path access; VAEL_FS_UNSUPPORTED on VFS/wasm;
   * VAEL_FS_IO for other native failures.
   * @example
   * ```ts
   * import { chmodSync, mktempSync, rmSync } from "vael:fs";
   * const path = mktempSync();
   * try { chmodSync(path, 0o600); } catch (error) {
   *   if ((error as { code?: string }).code !== "VAEL_FS_UNSUPPORTED") throw error;
   * } finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function chmodSync(path: string | URL, mode: number): void;
  /**
   * Change native ownership; null leaves that ID unchanged. Windows only supports
   * null/null; VFS/wasm refuses even that form.
   * @param path Existing path or local file URL.
   * @param uid Owner ID in 0..0xfffffffe, or null to preserve.
   * @param gid Group ID in 0..0xfffffffe, or null to preserve.
   * @returns Completion of the ownership update.
   * @throws {TypeError} Invalid path or ID type.
   * @throws {RangeError} A non-null ID is fractional or outside 0..0xfffffffe.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for an absent native target.
   * @throws {Error} VAEL_FS_PERMISSION_DENIED, VAEL_FS_INVALID_PATH,
   * VAEL_FS_NOT_A_DIRECTORY or VAEL_FS_IO on native failure; VAEL_FS_UNSUPPORTED
   * for unavailable ownership changes.
   * @example
   * ```ts
   * import { chown, mktemp, rm, uid, gid } from "vael:fs";
   * const path = await mktemp();
   * try { await chown(path, uid(), gid()); } catch (error) {
   *   if ((error as { code?: string }).code !== "VAEL_FS_UNSUPPORTED") throw error;
   * } finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function chown(path: string | URL, uid: number | null, gid: number | null): Promise<void>;
  /**
   * Synchronously change native ownership, preserving IDs passed as null.
   * Windows supports only null/null; VFS/wasm refuses all ownership changes.
   * @param path Existing path or local file URL.
   * @param uid Owner ID in 0..0xfffffffe, or null.
   * @param gid Group ID in 0..0xfffffffe, or null.
   * @returns Nothing after updating ownership.
   * @throws {TypeError} Invalid path or ID type.
   * @throws {RangeError} A non-null ID is fractional or outside 0..0xfffffffe.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for an absent native target.
   * @throws {Error} VAEL_FS_PERMISSION_DENIED, VAEL_FS_INVALID_PATH,
   * VAEL_FS_NOT_A_DIRECTORY or VAEL_FS_IO on native failure; VAEL_FS_UNSUPPORTED
   * for unavailable ownership changes.
   * @example
   * ```ts
   * import { chownSync, mktempSync, rmSync, uid, gid } from "vael:fs";
   * const path = mktempSync();
   * try { chownSync(path, uid(), gid()); } catch (error) {
   *   if ((error as { code?: string }).code !== "VAEL_FS_UNSUPPORTED") throw error;
   * } finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function chownSync(path: string | URL, uid: number | null, gid: number | null): void;
  /**
   * Recursively copy files/directories and stored symlink targets without following
   * source links. Default no overwrite; overwrite merges directories without following
   * destination links. Not transactional: failures may leave completed entries.
   * @param src Source path or local file URL.
   * @param dest Destination path or local file URL.
   * @param options Overwrite and timestamp preservation both default false.
   * @returns Completion of the bounded copy (native depth 64, 100,000 inspected entries).
   * @throws {TypeError} Invalid paths or options.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for an absent source/parent.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS for an occupied no-overwrite destination.
   * @throws {Error} VAEL_FS_INVALID_ARGUMENT for same-object/descendant copy;
   * VAEL_FS_INVALID_PATH, VAEL_FS_NOT_A_DIRECTORY or VAEL_FS_PERMISSION_DENIED
   * for path access; VAEL_FS_TOO_LARGE for traversal/quotas; VAEL_FS_UNSUPPORTED
   * for special files or unavailable timestamp/link support; VAEL_FS_IO otherwise.
   * @example
   * ```ts
   * import { cp, mkdtemp, mkdir, rm } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = await mkdtemp();
   * try {
   *   await mkdir(join(dir, "source"));
   *   await cp(join(dir, "source"), join(dir, "backup"));
   * } finally { await rm(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function cp(src: string | URL, dest: string | URL, options?: CpOptions): Promise<void>;
  /**
   * Copy a regular file, following the source link but rejecting destination links.
   * Unlike upstream, overwrite defaults false; source/destination identity is checked
   * before truncation. Newly owned destinations are cleaned up on copy failure.
   * @param from Regular-file source path or local file URL.
   * @param to Destination path or local file URL.
   * @param options Only overwrite is accepted, default false.
   * @returns Completion of the file copy.
   * @throws {TypeError} Invalid paths or options.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for missing source/parent.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS for occupied exclusive destination.
   * @throws {Error} VAEL_FS_INVALID_ARGUMENT for identical objects or destination links;
   * VAEL_FS_IS_A_DIRECTORY, VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_INVALID_PATH or
   * VAEL_FS_PERMISSION_DENIED for path failures; VAEL_FS_TOO_LARGE for quotas;
   * VAEL_FS_IO for copy failure.
   * @example
   * ```ts
   * import { copyFile, mkdtemp, writeTextFile, rm } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = await mkdtemp();
   * try {
   *   await writeTextFile(join(dir, "source"), "hello");
   *   await copyFile(join(dir, "source"), join(dir, "copy"));
   * } finally { await rm(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.0
   */
  export function copyFile(from: string | URL, to: string | URL, options?: CopyFileOptions): Promise<void>;
  /**
   * Synchronously copy a regular file; follow source links, reject destination links.
   * Default no overwrite differs from upstream. Identity is checked before truncation;
   * newly owned destinations are cleaned up on failure.
   * @param from Regular-file source path or local file URL.
   * @param to Destination path or local file URL.
   * @param options Only overwrite is accepted, default false.
   * @returns Nothing after copying.
   * @throws {TypeError} Invalid paths or options.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for missing source/parent.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS for occupied exclusive destination.
   * @throws {Error} VAEL_FS_INVALID_ARGUMENT for identical objects or destination links;
   * VAEL_FS_IS_A_DIRECTORY, VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_INVALID_PATH or
   * VAEL_FS_PERMISSION_DENIED for path failures; VAEL_FS_TOO_LARGE for quotas;
   * VAEL_FS_IO for copy failure.
   * @example
   * ```ts
   * import { copyFileSync, mkdtempSync, writeTextFileSync, rmSync } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = mkdtempSync();
   * try {
   *   writeTextFileSync(join(dir, "source"), "hello");
   *   copyFileSync(join(dir, "source"), join(dir, "copy"));
   * } finally { rmSync(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function copyFileSync(from: string | URL, to: string | URL, options?: CopyFileOptions): void;
  /**
   * Synchronously copy a tree without following source symlinks; default no overwrite.
   * Overwrite merges directories without traversing destination links. Partial completed
   * entries remain on failure; native recursion is capped at depth 64/100,000 entries.
   * @param src Source path or local file URL.
   * @param dest Destination path or local file URL.
   * @param options Overwrite and timestamp preservation both default false.
   * @returns Nothing after copying.
   * @throws {TypeError} Invalid paths or options.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for an absent source/parent.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS for an occupied no-overwrite destination.
   * @throws {Error} VAEL_FS_INVALID_ARGUMENT for same-object/descendant copy;
   * VAEL_FS_INVALID_PATH, VAEL_FS_NOT_A_DIRECTORY or VAEL_FS_PERMISSION_DENIED
   * for path access; VAEL_FS_TOO_LARGE for traversal/quotas; VAEL_FS_UNSUPPORTED
   * for special files or unavailable timestamp/link support; VAEL_FS_IO otherwise.
   * @example
   * ```ts
   * import { cpSync, mkdtempSync, mkdirSync, rmSync } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = mkdtempSync();
   * try {
   *   mkdirSync(join(dir, "source"));
   *   cpSync(join(dir, "source"), join(dir, "backup"));
   * } finally { rmSync(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function cpSync(src: string | URL, dest: string | URL, options?: CpOptions): void;
  /**
   * Open for writing, creating or truncating the file; read access is disabled.
   * @param path File path or local file URL; parent must exist.
   * @returns Caller-owned FsFile; await operations before closing/disposing it.
   * @throws {TypeError} Invalid path type.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for an absent parent.
   * @throws {Error} VAEL_FS_IS_A_DIRECTORY, VAEL_FS_NOT_A_DIRECTORY,
   * VAEL_FS_INVALID_PATH or VAEL_FS_PERMISSION_DENIED for path failures;
   * VAEL_FS_TOO_LARGE for resource/queue/quotas; VAEL_FS_IO on open failure.
   * @example
   * ```ts
   * import { create, mktemp, rm } from "vael:fs";
   * const path = await mktemp();
   * try { using file = await create(path); await file.sync(); }
   * finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function create(path: string | URL): Promise<FsFile>;
  /**
   * Synchronously create/truncate a write-only file.
   * @param path File path or local file URL; parent must exist.
   * @returns Caller-owned FsFile; close or dispose on every exit.
   * @throws {TypeError} Invalid path type.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for an absent parent.
   * @throws {Error} VAEL_FS_IS_A_DIRECTORY, VAEL_FS_NOT_A_DIRECTORY,
   * VAEL_FS_INVALID_PATH or VAEL_FS_PERMISSION_DENIED for path failures;
   * VAEL_FS_TOO_LARGE for resource/quotas; VAEL_FS_IO on open failure.
   * @example
   * ```ts
   * import { createSync, mktempSync, rmSync } from "vael:fs";
   * const path = mktempSync();
   * try { using file = createSync(path); file.syncSync(); }
   * finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function createSync(path: string | URL): FsFile;
  /**
   * Read the runtime's current working directory; VFS always returns "/".
   * @returns Current absolute path, never an empty fallback on failure.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND if the native cwd has disappeared.
   * @throws {Error} VAEL_FS_PERMISSION_DENIED, VAEL_FS_INVALID_UTF8 or VAEL_FS_IO
   * if the native cwd cannot be read or represented.
   * @example
   * ```ts
   * import { cwd } from "vael:fs";
   * const directory = cwd();
   * ```
   * @since 0.0.0-alpha.15
   */
  export function cwd(): string;
  /**
   * Remove children in sorted no-follow order, retaining the directory inode/metadata.
   * Missing directories are created recursively; terminal symlinks are refused.
   * @param dir Directory path or local file URL.
   * @returns Completion; concurrent writers and partial failures are not rolled back.
   * @throws {TypeError} Invalid path type.
   * @throws {Error} VAEL_FS_NOT_A_DIRECTORY for a terminal symlink;
   * VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_INVALID_PATH or VAEL_FS_PERMISSION_DENIED
   * for path failures; VAEL_FS_TOO_LARGE for quotas; VAEL_FS_IO on deletion/creation failure.
   * @example
   * ```ts
   * import { emptyDir, mkdtemp, rm } from "vael:fs";
   * const dir = await mkdtemp();
   * try { await emptyDir(dir); } finally { await rm(dir); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function emptyDir(dir: string | URL): Promise<void>;
  /**
   * Synchronously empty a real directory, retaining its inode and metadata.
   * Create missing directories recursively; never traverse a terminal symlink.
   * @param dir Directory path or local file URL.
   * @returns Nothing after completion; partial removals are not rolled back.
   * @throws {TypeError} Invalid path type.
   * @throws {Error} VAEL_FS_NOT_A_DIRECTORY for a terminal symlink;
   * VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_INVALID_PATH or VAEL_FS_PERMISSION_DENIED
   * for path failures; VAEL_FS_TOO_LARGE for quotas; VAEL_FS_IO on deletion/creation failure.
   * @example
   * ```ts
   * import { emptyDirSync, mkdtempSync, rmSync } from "vael:fs";
   * const dir = mkdtempSync();
   * try { emptyDirSync(dir); } finally { rmSync(dir); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function emptyDirSync(dir: string | URL): void;
  /**
   * Recursively create missing directories, accepting existing directories and directory links.
   * Creation races are rechecked; permission and non-directory ancestor errors propagate.
   * @param dir Directory path or local file URL.
   * @returns Completion without changing permissions on existing directories.
   * @throws {TypeError} Invalid path type.
   * @throws {Error} VAEL_FS_NOT_A_DIRECTORY for wrong-kind paths/ancestors;
   * VAEL_FS_INVALID_PATH, VAEL_FS_PERMISSION_DENIED, VAEL_FS_TOO_LARGE
   * or VAEL_FS_IO if creation/access fails.
   * @example
   * ```ts
   * import { ensureDir, mkdtemp, rm } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = await mkdtemp();
   * try { await ensureDir(join(dir, "cache", "items")); }
   * finally { await rm(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function ensureDir(dir: string | URL): Promise<void>;
  /**
   * Synchronously ensure a directory and its parents, accepting existing directory links.
   * Recheck creation races; do not chmod existing directories.
   * @param dir Directory path or local file URL.
   * @returns Nothing once the directory exists.
   * @throws {TypeError} Invalid path type.
   * @throws {Error} VAEL_FS_NOT_A_DIRECTORY for wrong-kind paths/ancestors;
   * VAEL_FS_INVALID_PATH, VAEL_FS_PERMISSION_DENIED, VAEL_FS_TOO_LARGE
   * or VAEL_FS_IO if creation/access fails.
   * @example
   * ```ts
   * import { ensureDirSync, mkdtempSync, rmSync } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = mkdtempSync();
   * try { ensureDirSync(join(dir, "cache", "items")); }
   * finally { rmSync(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function ensureDirSync(dir: string | URL): void;
  /**
   * Ensure parents and a regular file using race-safe exclusive creation.
   * Never truncate or change an existing regular file; reject terminal symlinks.
   * @param path File path or local file URL.
   * @returns Completion once a regular file exists.
   * @throws {TypeError} Invalid path type.
   * @throws {Error} VAEL_FS_INVALID_ARGUMENT for terminal links/nonregular entries;
   * VAEL_FS_IS_A_DIRECTORY for directories; VAEL_FS_NOT_A_DIRECTORY,
   * VAEL_FS_INVALID_PATH or VAEL_FS_PERMISSION_DENIED for path access;
   * VAEL_FS_TOO_LARGE for quotas; VAEL_FS_IO for creation failure.
   * @example
   * ```ts
   * import { ensureFile, mkdtemp, rm } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = await mkdtemp();
   * try { await ensureFile(join(dir, "logs", "app.log")); }
   * finally { await rm(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function ensureFile(path: string | URL): Promise<void>;
  /**
   * Synchronously ensure a regular file with exclusive, race-safe creation and parents.
   * Preserve existing file contents/mode; never accept a terminal symlink.
   * @param path File path or local file URL.
   * @returns Nothing once a regular file exists.
   * @throws {TypeError} Invalid path type.
   * @throws {Error} VAEL_FS_INVALID_ARGUMENT for terminal links/nonregular entries;
   * VAEL_FS_IS_A_DIRECTORY for directories; VAEL_FS_NOT_A_DIRECTORY,
   * VAEL_FS_INVALID_PATH or VAEL_FS_PERMISSION_DENIED for path access;
   * VAEL_FS_TOO_LARGE for quotas; VAEL_FS_IO for creation failure.
   * @example
   * ```ts
   * import { ensureFileSync, mkdtempSync, rmSync } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = mkdtempSync();
   * try { ensureFileSync(join(dir, "logs", "app.log")); }
   * finally { rmSync(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function ensureFileSync(path: string | URL): void;
  /**
   * Ensure a hard link and its parents; idempotent only for the same non-symlink inode.
   * @param src Existing regular-file source path or local file URL.
   * @param dest Hard-link destination path or local file URL.
   * @returns Completion without replacing conflicting entries.
   * @throws {TypeError} Invalid path types.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for absent source.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS for a different destination object/link.
   * @throws {Error} VAEL_FS_INVALID_ARGUMENT or VAEL_FS_IS_A_DIRECTORY for a nonregular source;
   * VAEL_FS_INVALID_PATH, VAEL_FS_NOT_A_DIRECTORY or VAEL_FS_PERMISSION_DENIED for access;
   * VAEL_FS_UNSUPPORTED on VFS/wasm or unsupported filesystems; VAEL_FS_IO for
   * cross-device/native failure; VAEL_FS_TOO_LARGE for resource limits.
   * @example
   * ```ts
   * import { ensureLink, mkdtemp, writeTextFile, rm } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = await mkdtemp();
   * try {
   *   await writeTextFile(join(dir, "source"), "hello");
   *   await ensureLink(join(dir, "source"), join(dir, "alias"));
   *   await ensureLink(join(dir, "source"), join(dir, "alias"));
   * } catch (error) {
   *   if ((error as { code?: string }).code !== "VAEL_FS_UNSUPPORTED") throw error;
   * } finally { await rm(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function ensureLink(src: string | URL, dest: string | URL): Promise<void>;
  /**
   * Synchronously ensure a hard link and parents; accept only the same non-symlink inode.
   * @param src Existing regular-file source path or local file URL.
   * @param dest Hard-link destination path or local file URL.
   * @returns Nothing; conflicting entries are never replaced.
   * @throws {TypeError} Invalid path types.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for absent source.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS for a different destination object/link.
   * @throws {Error} VAEL_FS_INVALID_ARGUMENT or VAEL_FS_IS_A_DIRECTORY for a nonregular source;
   * VAEL_FS_INVALID_PATH, VAEL_FS_NOT_A_DIRECTORY or VAEL_FS_PERMISSION_DENIED for access;
   * VAEL_FS_UNSUPPORTED on VFS/wasm or unsupported filesystems; VAEL_FS_IO for
   * cross-device/native failure; VAEL_FS_TOO_LARGE for resource limits.
   * @example
   * ```ts
   * import { ensureLinkSync, mkdtempSync, writeTextFileSync, rmSync } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = mkdtempSync();
   * try {
   *   writeTextFileSync(join(dir, "source"), "hello");
   *   ensureLinkSync(join(dir, "source"), join(dir, "alias"));
   *   ensureLinkSync(join(dir, "source"), join(dir, "alias"));
   * } catch (error) {
   *   if ((error as { code?: string }).code !== "VAEL_FS_UNSUPPORTED") throw error;
   * } finally { rmSync(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function ensureLinkSync(src: string | URL, dest: string | URL): void;
  /**
   * Ensure parents and a symlink to a live target; accept an existing link only
   * when its target resolves lexically to the same absolute path.
   * @param target Live target; relative strings resolve from the link's parent.
   * @param linkName Link path or local file URL.
   * @returns Completion without replacing a conflicting entry.
   * @throws {TypeError} Invalid path types.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for a missing target.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS for a conflicting destination.
   * @throws {Error} VAEL_FS_INVALID_PATH, VAEL_FS_NOT_A_DIRECTORY,
   * VAEL_FS_PERMISSION_DENIED or VAEL_FS_IO for native failure;
   * VAEL_FS_UNSUPPORTED on VFS/wasm; VAEL_FS_TOO_LARGE for resource limits.
   * @example
   * ```ts
   * import { ensureSymlink, mkdtemp, writeTextFile, rm } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = await mkdtemp();
   * try {
   *   await writeTextFile(join(dir, "source"), "hello");
   *   await ensureSymlink("source", join(dir, "alias"));
   * } catch (error) {
   *   const code = (error as { code?: string }).code;
   *   if (code !== "VAEL_FS_UNSUPPORTED" && code !== "VAEL_FS_PERMISSION_DENIED") throw error;
   * } finally { await rm(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function ensureSymlink(target: string | URL, linkName: string | URL): Promise<void>;
  /**
   * Synchronously ensure parents and a symlink to a live target; accept only
   * existing links resolving lexically to the same absolute target.
   * @param target Live target; relative strings resolve from the link's parent.
   * @param linkName Link path or local file URL.
   * @returns Nothing; conflicting entries are never replaced.
   * @throws {TypeError} Invalid path types.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for a missing target.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS for a conflicting destination.
   * @throws {Error} VAEL_FS_INVALID_PATH, VAEL_FS_NOT_A_DIRECTORY,
   * VAEL_FS_PERMISSION_DENIED or VAEL_FS_IO for native failure;
   * VAEL_FS_UNSUPPORTED on VFS/wasm; VAEL_FS_TOO_LARGE for resource limits.
   * @example
   * ```ts
   * import { ensureSymlinkSync, mkdtempSync, writeTextFileSync, rmSync } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = mkdtempSync();
   * try {
   *   writeTextFileSync(join(dir, "source"), "hello");
   *   ensureSymlinkSync("source", join(dir, "alias"));
   * } catch (error) {
   *   const code = (error as { code?: string }).code;
   *   if (code !== "VAEL_FS_UNSUPPORTED" && code !== "VAEL_FS_PERMISSION_DENIED") throw error;
   * } finally { rmSync(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function ensureSymlinkSync(target: string | URL, linkName: string | URL): void;
  /**
   * Expand a glob to deduplicated, globally UTF-8-byte-sorted absolute paths.
   * Collect bounded results before first yield; missing branches/no match yield nothing.
   * Search is cycle-safe, depth-limited to 64 and capped at 65,536 inspected entries.
   * @param glob Pattern or local file URL; trailing separator selects directories only.
   * @param options Root/excludes and matcher policy; defaults in ExpandGlobOptions.
   * @returns Single-pass iterator; validation, snapshot and search start at first next().
   * @throws {TypeError} Invalid pattern/options.
   * @throws {Error} VAEL_FS_INVALID_PATH for malformed paths or
   * VAEL_FS_INVALID_ARGUMENT for invalid bracket ranges.
   * @throws {WalkError} VAEL_FS_PERMISSION_DENIED, VAEL_FS_NOT_A_DIRECTORY,
   * VAEL_FS_INVALID_UTF8, VAEL_FS_TOO_LARGE, VAEL_FS_UNSUPPORTED or VAEL_FS_IO
   * during search; only genuinely missing branches are suppressed.
   * @example
   * ```ts
   * import { expandGlob, mkdtemp, writeTextFile, rm } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = await mkdtemp();
   * try {
   *   await writeTextFile(join(dir, "note.txt"), "hello");
   *   const paths: string[] = [];
   *   for await (const entry of expandGlob("*.txt", { root: dir })) paths.push(entry.path);
   * } finally { await rm(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function expandGlob(glob: string | URL, options?: ExpandGlobOptions): AsyncIterableIterator<WalkEntry>;
  /**
   * Synchronously expand to deduplicated, globally UTF-8-byte-sorted absolute paths.
   * Results are collected before yielding, bounded to depth 64/65,536 inspections,
   * with cycle protection; missing branches/no match yield nothing.
   * @param glob Pattern or local file URL; trailing separator selects directories only.
   * @param options Root/excludes and matcher policy; defaults in ExpandGlobOptions.
   * @returns Single-pass iterator; validation/snapshot/search start at first next().
   * @throws {TypeError} Invalid pattern/options.
   * @throws {Error} VAEL_FS_INVALID_PATH for malformed paths or
   * VAEL_FS_INVALID_ARGUMENT for invalid bracket ranges.
   * @throws {WalkError} VAEL_FS_PERMISSION_DENIED, VAEL_FS_NOT_A_DIRECTORY,
   * VAEL_FS_INVALID_UTF8, VAEL_FS_TOO_LARGE, VAEL_FS_UNSUPPORTED or VAEL_FS_IO
   * during search; only genuinely missing branches are suppressed.
   * @example
   * ```ts
   * import { expandGlobSync, mkdtempSync, writeTextFileSync, rmSync } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = mkdtempSync();
   * try {
   *   writeTextFileSync(join(dir, "note.txt"), "hello");
   *   const paths = [...expandGlobSync("*.txt", { root: dir })].map(entry => entry.path);
   * } finally { rmSync(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function expandGlobSync(glob: string | URL, options?: ExpandGlobOptions): IterableIterator<WalkEntry>;
  /**
   * Read the real Unix group ID without changing the running program's identity.
   * @returns Real group ID, or null on Windows/VFS/wasm.
   * @example
   * ```ts
   * import { gid } from "vael:fs";
   * const group = gid();
   * ```
   * @since 0.0.0-alpha.15
   */
  export function gid(): number | null;
  /**
   * Classify a branded collision or own data code VAEL_FS_ALREADY_EXISTS/EEXIST.
   * Never invoke getters/proxy traps or inspect messages/prototypes/causes.
   * @param error Any value, including hostile objects.
   * @returns True for a recognized collision; false otherwise. Never throws.
   * @example
   * ```ts
   * import { AlreadyExistsError, isAlreadyExistsError } from "vael:fs";
   * const collision = isAlreadyExistsError(new AlreadyExistsError("Target occupied"));
   * ```
   * @since 0.0.0-alpha.15
   */
  export function isAlreadyExistsError(error: unknown): boolean;
  /**
   * Classify a branded missing-path error or own data code VAEL_FS_NOT_FOUND/ENOENT.
   * Never invoke getters/proxy traps or inspect messages/prototypes/causes.
   * @param error Any value, including a WalkError carrying a missing-path code.
   * @returns True for recognized absence; false otherwise. Never throws.
   * @example
   * ```ts
   * import { NotFoundError, isNotFoundError } from "vael:fs";
   * const missing = isNotFoundError(new NotFoundError("Missing entry"));
   * ```
   * @since 0.0.0-alpha.15
   */
  export function isNotFoundError(error: unknown): boolean;
  /**
   * Recognize own data code VAEL_FS_PERMISSION_DENIED, EACCES or EPERM.
   * Never invoke getters/proxy traps or inspect messages/prototypes/causes.
   * @param error Any value, including hostile objects.
   * @returns True for recognized denial; false otherwise. Never throws.
   * @example
   * ```ts
   * import { isPermissionDeniedError } from "vael:fs";
   * const denied = isPermissionDeniedError({ code: "EACCES" });
   * ```
   * @since 0.0.0-alpha.15
   */
  export function isPermissionDeniedError(error: unknown): boolean;
  /**
   * Test for a directory, following terminal symlinks; do not treat access errors as absence.
   * @param path Path or local file URL to inspect.
   * @returns True for a directory; false for other kinds, missing or not-a-directory paths.
   * @throws {TypeError} Invalid path type.
   * @throws {Error} VAEL_FS_PERMISSION_DENIED, VAEL_FS_INVALID_PATH,
   * VAEL_FS_TOO_LARGE or VAEL_FS_IO; only NOT_FOUND/NOT_A_DIRECTORY are suppressed.
   * @example
   * ```ts
   * import { isDir, mkdtemp, rm } from "vael:fs";
   * const path = await mkdtemp();
   * try { const directory = await isDir(path); } finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function isDir(path: string | URL): Promise<boolean>;
  /**
   * Synchronously test for a directory, following terminal symlinks.
   * @param path Path or local file URL to inspect.
   * @returns False for missing/wrong-kind paths, not for permission errors.
   * @throws {TypeError} Invalid path type.
   * @throws {Error} VAEL_FS_PERMISSION_DENIED, VAEL_FS_INVALID_PATH,
   * VAEL_FS_TOO_LARGE or VAEL_FS_IO; only NOT_FOUND/NOT_A_DIRECTORY are suppressed.
   * @example
   * ```ts
   * import { isDirSync, mkdtempSync, rmSync } from "vael:fs";
   * const path = mkdtempSync();
   * try { const directory = isDirSync(path); } finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function isDirSync(path: string | URL): boolean;
  /**
   * Test for a regular file, following terminal links; access/path errors propagate.
   * @param path Path or local file URL to inspect.
   * @returns True for a regular file; false for other kinds, missing or not-a-directory paths.
   * @throws {TypeError} Invalid path type.
   * @throws {Error} VAEL_FS_PERMISSION_DENIED, VAEL_FS_INVALID_PATH,
   * VAEL_FS_TOO_LARGE or VAEL_FS_IO; only NOT_FOUND/NOT_A_DIRECTORY are suppressed.
   * @example
   * ```ts
   * import { isFile, mktemp, rm } from "vael:fs";
   * const path = await mktemp();
   * try { const regular = await isFile(path); } finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function isFile(path: string | URL): Promise<boolean>;
  /**
   * Synchronously test for a regular file, following terminal links.
   * @param path Path or local file URL to inspect.
   * @returns False for missing/wrong-kind paths, not for permission errors.
   * @throws {TypeError} Invalid path type.
   * @throws {Error} VAEL_FS_PERMISSION_DENIED, VAEL_FS_INVALID_PATH,
   * VAEL_FS_TOO_LARGE or VAEL_FS_IO; only NOT_FOUND/NOT_A_DIRECTORY are suppressed.
   * @example
   * ```ts
   * import { isFileSync, mktempSync, rmSync } from "vael:fs";
   * const path = mktempSync();
   * try { const regular = isFileSync(path); } finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function isFileSync(path: string | URL): boolean;
  /**
   * Create a new hard-link name, never replacing an occupied destination.
   * @param oldpath Existing source path or local file URL.
   * @param newpath New name path or local file URL; parent must exist.
   * @returns Completion of link creation.
   * @throws {TypeError} Invalid path types.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for absent source/parent.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS for occupied destination.
   * @throws {Error} VAEL_FS_PERMISSION_DENIED, VAEL_FS_INVALID_PATH,
   * VAEL_FS_NOT_A_DIRECTORY or VAEL_FS_IO (including cross-device links);
   * VAEL_FS_UNSUPPORTED on VFS/wasm or unsupported filesystems.
   * @example
   * ```ts
   * import { link, mkdtemp, writeTextFile, rm } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = await mkdtemp();
   * try {
   *   await writeTextFile(join(dir, "source"), "hello");
   *   await link(join(dir, "source"), join(dir, "alias"));
   * } catch (error) {
   *   if ((error as { code?: string }).code !== "VAEL_FS_UNSUPPORTED") throw error;
   * } finally { await rm(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function link(oldpath: string | URL, newpath: string | URL): Promise<void>;
  /**
   * Synchronously create a hard-link name without replacing any destination.
   * @param oldpath Existing source path or local file URL.
   * @param newpath New name path or local file URL; parent must exist.
   * @returns Nothing after link creation.
   * @throws {TypeError} Invalid path types.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for absent source/parent.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS for occupied destination.
   * @throws {Error} VAEL_FS_PERMISSION_DENIED, VAEL_FS_INVALID_PATH,
   * VAEL_FS_NOT_A_DIRECTORY or VAEL_FS_IO (including cross-device links);
   * VAEL_FS_UNSUPPORTED on VFS/wasm or unsupported filesystems.
   * @example
   * ```ts
   * import { linkSync, mkdtempSync, writeTextFileSync, rmSync } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = mkdtempSync();
   * try {
   *   writeTextFileSync(join(dir, "source"), "hello");
   *   linkSync(join(dir, "source"), join(dir, "alias"));
   * } catch (error) {
   *   if ((error as { code?: string }).code !== "VAEL_FS_UNSUPPORTED") throw error;
   * } finally { rmSync(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function linkSync(oldpath: string | URL, newpath: string | URL): void;
  /**
   * Snapshot metadata without following the terminal link/reparse entry.
   * Non-root trailing separators are stripped; trailing "/." is rejected.
   * VFS has no links, so stat and lstat coincide.
   * @param path Entry path or local file URL; ancestor links still resolve normally.
   * @returns Frozen FileInfo; unavailable platform fields are null.
   * @throws {TypeError} Invalid path type.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for a missing entry/parent.
   * @throws {Error} VAEL_FS_INVALID_PATH, VAEL_FS_NOT_A_DIRECTORY,
   * VAEL_FS_PERMISSION_DENIED, VAEL_FS_TOO_LARGE or VAEL_FS_IO for lookup/metadata failure.
   * @example
   * ```ts
   * import { lstat, mktemp, rm } from "vael:fs";
   * const path = await mktemp();
   * try { const info = await lstat(path); } finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.0
   */
  export function lstat(path: string | URL): Promise<FileInfo>;
  /**
   * Synchronously snapshot metadata without following the terminal link/reparse entry.
   * Strip non-root trailing separators; reject trailing "/.". VFS matches statSync.
   * @param path Entry path or local file URL; ancestor links resolve normally.
   * @returns Frozen FileInfo; unavailable platform fields are null.
   * @throws {TypeError} Invalid path type.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for a missing entry/parent.
   * @throws {Error} VAEL_FS_INVALID_PATH, VAEL_FS_NOT_A_DIRECTORY,
   * VAEL_FS_PERMISSION_DENIED, VAEL_FS_TOO_LARGE or VAEL_FS_IO for lookup/metadata failure.
   * @example
   * ```ts
   * import { lstatSync, mktempSync, rmSync } from "vael:fs";
   * const path = mktempSync();
   * try { const info = lstatSync(path); } finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function lstatSync(path: string | URL): FileInfo;
  /**
   * Create a directory; recursive mode also creates parents and accepts existing directories.
   * Mode is creation-only (Unix default 0o777 before umask); VFS validates hints only.
   * @param path Directory path or local file URL.
   * @param options Recursive defaults false; mode is integer 0..0o7777.
   * @returns Completion, not a created-path list.
   * @throws {TypeError} Invalid path/options.
   * @throws {RangeError} Mode is outside the integer permission-bit range.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS for an occupied nonrecursive target.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for a missing nonrecursive parent.
   * @throws {Error} VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_INVALID_PATH,
   * VAEL_FS_PERMISSION_DENIED, VAEL_FS_TOO_LARGE or VAEL_FS_IO on creation failure.
   * @example
   * ```ts
   * import { mkdir, mkdtemp, rm } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = await mkdtemp();
   * try { await mkdir(join(dir, "a", "b"), { recursive: true }); }
   * finally { await rm(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.0
   */
  export function mkdir(path: string | URL, options?: MkdirOptions): Promise<void>;
  /**
   * Synchronously create a directory; recursive mode creates parents/accepts existing directories.
   * Creation-only mode defaults to Unix 0o777 before umask; VFS only validates hints.
   * @param path Directory path or local file URL.
   * @param options Recursive defaults false; mode is integer 0..0o7777.
   * @returns Nothing after creation.
   * @throws {TypeError} Invalid path/options.
   * @throws {RangeError} Mode is outside the integer permission-bit range.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS for an occupied nonrecursive target.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for a missing nonrecursive parent.
   * @throws {Error} VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_INVALID_PATH,
   * VAEL_FS_PERMISSION_DENIED, VAEL_FS_TOO_LARGE or VAEL_FS_IO on creation failure.
   * @example
   * ```ts
   * import { mkdirSync, mkdtempSync, rmSync } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = mkdtempSync();
   * try { mkdirSync(join(dir, "a", "b"), { recursive: true }); }
   * finally { rmSync(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function mkdirSync(path: string | URL, options?: MkdirOptions): void;
  /**
   * Exclusively create a persistent directory with a CSPRNG 32-hex-character name.
   * Unix mode is 0o700 subject to umask; Windows inherits ACLs, not a privacy guarantee.
   * @param options OS temp dir by default (virtual /tmp on VFS); optional prefix/suffix.
   * @returns Caller-owned path; caller must remove it, no automatic cleanup.
   * @throws {TypeError} Invalid options/field types.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for an absent explicit dir.
   * @throws {Error} VAEL_FS_INVALID_PATH for invalid dir/name components;
   * VAEL_FS_NOT_A_DIRECTORY or VAEL_FS_PERMISSION_DENIED for parent access;
   * VAEL_FS_TOO_LARGE for quotas; VAEL_FS_IO for entropy/I/O or 16 exhausted collisions.
   * @example
   * ```ts
   * import { mkdtemp, readdir, rm } from "vael:fs";
   * const dir = await mkdtemp({ prefix: "build-", suffix: ".work" });
   * try {
   *   const names: string[] = [];
   *   for await (const entry of readdir(dir)) names.push(entry.name);
   * } finally { await rm(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function mkdtemp(options?: MakeTempOptions): Promise<string>;
  /**
   * Synchronously create a persistent CSPRNG-named directory exclusively.
   * Unix mode is 0o700 subject to umask; Windows inherits ACLs.
   * @param options OS temp dir by default (virtual /tmp on VFS); optional prefix/suffix.
   * @returns Caller-owned path; remove explicitly after use.
   * @throws {TypeError} Invalid options/field types.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for an absent explicit dir.
   * @throws {Error} VAEL_FS_INVALID_PATH for invalid dir/name components;
   * VAEL_FS_NOT_A_DIRECTORY or VAEL_FS_PERMISSION_DENIED for parent access;
   * VAEL_FS_TOO_LARGE for quotas; VAEL_FS_IO for entropy/I/O or 16 exhausted collisions.
   * @example
   * ```ts
   * import { mkdtempSync, readdirSync, rmSync } from "vael:fs";
   * const dir = mkdtempSync({ prefix: "build-", suffix: ".work" });
   * try { const entries = [...readdirSync(dir)]; }
   * finally { rmSync(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function mkdtempSync(options?: MakeTempOptions): string;
  /**
   * Exclusively create a persistent empty file, closing its handle before returning.
   * Names contain 32 CSPRNG hex characters; Unix mode 0o600 is subject to umask.
   * Windows inherits ACLs, so this is not a portable confidentiality guarantee.
   * @param options OS temp dir by default (virtual /tmp on VFS); optional prefix/suffix.
   * @returns Caller-owned path, not an open handle; caller must remove it.
   * @throws {TypeError} Invalid options/field types.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for an absent explicit dir.
   * @throws {Error} VAEL_FS_INVALID_PATH for invalid dir/name components;
   * VAEL_FS_NOT_A_DIRECTORY or VAEL_FS_PERMISSION_DENIED for parent access;
   * VAEL_FS_TOO_LARGE for quotas/resources; VAEL_FS_IO for entropy/I/O or exhausted collisions.
   * @example
   * ```ts
   * import { mktemp, writeTextFile, rm } from "vael:fs";
   * const path = await mktemp({ prefix: "report-", suffix: ".txt" });
   * try { await writeTextFile(path, "ready"); } finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function mktemp(options?: MakeTempOptions): Promise<string>;
  /**
   * Synchronously create an empty persistent CSPRNG-named file and close its handle.
   * Unix mode 0o600 is subject to umask; Windows inherits ACLs, not private-mode guarantees.
   * @param options OS temp dir by default (virtual /tmp on VFS); optional prefix/suffix.
   * @returns Caller-owned path; explicit removal is required.
   * @throws {TypeError} Invalid options/field types.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for an absent explicit dir.
   * @throws {Error} VAEL_FS_INVALID_PATH for invalid dir/name components;
   * VAEL_FS_NOT_A_DIRECTORY or VAEL_FS_PERMISSION_DENIED for parent access;
   * VAEL_FS_TOO_LARGE for quotas/resources; VAEL_FS_IO for entropy/I/O or exhausted collisions.
   * @example
   * ```ts
   * import { mktempSync, writeTextFileSync, rmSync } from "vael:fs";
   * const path = mktempSync({ prefix: "report-", suffix: ".txt" });
   * try { writeTextFileSync(path, "ready"); } finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function mktempSync(options?: MakeTempOptions): string;
  /**
   * Move without overwriting by default, using atomic no-replace publication.
   * Cross-device moves copy no-follow before removing the source; failures can leave
   * partial destination or both copies. Overwrite may lose the old destination on failure.
   * Identical non-directory objects are a no-op; directory self/descendant moves fail.
   * @param src Source path or local file URL.
   * @param dest Destination path or local file URL.
   * @param options Overwrite defaults false.
   * @returns Completion; this is not a transactional tree operation.
   * @throws {TypeError} Invalid paths/options.
   * @throws {SubdirectoryMoveError} VAEL_FS_INVALID_ARGUMENT for directory self/descendant moves.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for missing source/parent.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS for an occupied exclusive destination.
   * @throws {Error} VAEL_FS_INVALID_PATH, VAEL_FS_NOT_A_DIRECTORY,
   * VAEL_FS_PERMISSION_DENIED or VAEL_FS_IO for move/copy/removal failure;
   * VAEL_FS_TOO_LARGE for native depth 64/100,000 entries or quotas;
   * VAEL_FS_UNSUPPORTED for unavailable no-replace or copy capabilities.
   * @example
   * ```ts
   * import { move, mkdtemp, writeTextFile, rm } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = await mkdtemp();
   * try {
   *   await writeTextFile(join(dir, "draft"), "hello");
   *   await move(join(dir, "draft"), join(dir, "final"));
   * } finally { await rm(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function move(src: string | URL, dest: string | URL, options?: MoveOptions): Promise<void>;
  /**
   * Synchronously move with atomic no-replace publication by default.
   * Cross-device fallback copies no-follow then removes source; failures may leave
   * partial destination/both copies. Overwrite can lose the old destination on failure.
   * Identical non-directory objects are a no-op; directory self/descendant moves fail.
   * @param src Source path or local file URL.
   * @param dest Destination path or local file URL.
   * @param options Overwrite defaults false.
   * @returns Nothing after completion; not a transactional tree operation.
   * @throws {TypeError} Invalid paths/options.
   * @throws {SubdirectoryMoveError} VAEL_FS_INVALID_ARGUMENT for directory self/descendant moves.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for missing source/parent.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS for an occupied exclusive destination.
   * @throws {Error} VAEL_FS_INVALID_PATH, VAEL_FS_NOT_A_DIRECTORY,
   * VAEL_FS_PERMISSION_DENIED or VAEL_FS_IO for move/copy/removal failure;
   * VAEL_FS_TOO_LARGE for native depth 64/100,000 entries or quotas;
   * VAEL_FS_UNSUPPORTED for unavailable no-replace or copy capabilities.
   * @example
   * ```ts
   * import { moveSync, mkdtempSync, writeTextFileSync, rmSync } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = mkdtempSync();
   * try {
   *   writeTextFileSync(join(dir, "draft"), "hello");
   *   moveSync(join(dir, "draft"), join(dir, "final"));
   * } finally { rmSync(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function moveSync(src: string | URL, dest: string | URL, options?: MoveOptions): void;
  /**
   * Open a file with an independent cursor; defaults to read-only, without creation.
   * Reserve a resource before side effects; creation mode affects only new files.
   * @param path File path or local file URL.
   * @param options Access/creation flags; defaults and contradictions in OpenOptions.
   * @returns Caller-owned FsFile; close/dispose after awaiting all its operations.
   * @throws {TypeError} Invalid path/options.
   * @throws {RangeError} Mode is not an integer in 0..0o7777.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for missing file without creation, or parent.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS for createNew collision.
   * @throws {Error} VAEL_FS_INVALID_ARGUMENT for contradictory access flags;
   * VAEL_FS_IS_A_DIRECTORY, VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_INVALID_PATH or
   * VAEL_FS_PERMISSION_DENIED for path failures; VAEL_FS_TOO_LARGE for
   * resource/queue/quotas; VAEL_FS_IO for open failure.
   * @example
   * ```ts
   * import { open, mktemp, rm } from "vael:fs";
   * const path = await mktemp();
   * try { using file = await open(path); const info = await file.stat(); }
   * finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function open(path: string | URL, options?: OpenOptions): Promise<FsFile>;
  /**
   * Synchronously open a file with an independent cursor; read-only/no-create by default.
   * Creation mode affects only new files; reserve resources before side effects.
   * @param path File path or local file URL.
   * @param options Access/creation flags; defaults and contradictions in OpenOptions.
   * @returns Caller-owned FsFile; close/dispose on every exit.
   * @throws {TypeError} Invalid path/options.
   * @throws {RangeError} Mode is not an integer in 0..0o7777.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for missing file without creation, or parent.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS for createNew collision.
   * @throws {Error} VAEL_FS_INVALID_ARGUMENT for contradictory access flags;
   * VAEL_FS_IS_A_DIRECTORY, VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_INVALID_PATH or
   * VAEL_FS_PERMISSION_DENIED for path failures; VAEL_FS_TOO_LARGE for
   * resource/quotas; VAEL_FS_IO for open failure.
   * @example
   * ```ts
   * import { openSync, mktempSync, rmSync } from "vael:fs";
   * const path = mktempSync();
   * try { using file = openSync(path); const info = file.statSync(); }
   * finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function openSync(path: string | URL, options?: OpenOptions): FsFile;
  /**
   * Read the whole file as bytes; maxBytes bounds incremental reading, including growth.
   * On `vjs-lite` (QuickJS), async FIFO reads are capped at 4 MiB per read and 2 concurrent FIFO reads, and reject with `VAEL_FS_TOO_LARGE` if exceeded.
   * @param path File path or local file URL, following terminal links.
   * @param options Byte ceiling (unlimited by default within backend quotas) and async signal.
   * @returns Owned bytes; internal handles are closed before settlement.
   * @throws {TypeError} Invalid path/options/signal.
   * @throws {RangeError} maxBytes is not a nonnegative safe integer.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for absent file/parent.
   * @throws {Error} VAEL_FS_TOO_LARGE for maxBytes/quotas/resource limits;
   * VAEL_FS_ABORTED (AbortError) on cancellation; VAEL_FS_IS_A_DIRECTORY,
   * VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_INVALID_PATH, VAEL_FS_PERMISSION_DENIED
   * or VAEL_FS_IO for access/read failure.
   * @example
   * ```ts
   * import { readFile, mktemp, writeFile, rm } from "vael:fs";
   * const path = await mktemp();
   * try {
   *   await writeFile(path, new Uint8Array([1, 2, 3]));
   *   const bytes = await readFile(path, { maxBytes: 1024 });
   * } finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.0
   */
  export function readFile(path: string | URL, options?: ReadFileOptions): Promise<Uint8Array>;
  /**
   * Synchronously read all bytes, enforcing maxBytes even if the file grows.
   * @param path File path or local file URL, following terminal links.
   * @param options Byte ceiling, unlimited by default within quotas; any defined signal is refused.
   * @returns Owned bytes after closing the internal handle.
   * @throws {TypeError} Invalid path/options.
   * @throws {RangeError} maxBytes is not a nonnegative safe integer.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for absent file/parent.
   * @throws {Error} VAEL_FS_INVALID_ARGUMENT for any defined signal;
   * VAEL_FS_TOO_LARGE for byte/backend limits; VAEL_FS_IS_A_DIRECTORY,
   * VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_INVALID_PATH, VAEL_FS_PERMISSION_DENIED
   * or VAEL_FS_IO for access/read failure.
   * @example
   * ```ts
   * import { readFileSync, mktempSync, writeFileSync, rmSync } from "vael:fs";
   * const path = mktempSync();
   * try {
   *   writeFileSync(path, new Uint8Array([1, 2, 3]));
   *   const bytes = readFileSync(path, { maxBytes: 1024 });
   * } finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function readFileSync(path: string | URL, options?: ReadFileOptions): Uint8Array;
  /**
   * Read and strictly decode UTF-8, preserving BOM contents and rejecting invalid bytes.
   * On `vjs-lite` (QuickJS), async FIFO reads are capped at 4 MiB per read and 2 concurrent FIFO reads, and reject with `VAEL_FS_TOO_LARGE` if exceeded.
   * @param path File path or local file URL, following terminal links.
   * @param options Encoded-byte ceiling, unlimited by default within quotas; optional async signal.
   * @returns Decoded text after closing internal handles.
   * @throws {TypeError} Invalid path/options/signal.
   * @throws {RangeError} maxBytes is not a nonnegative safe integer.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for absent file/parent.
   * @throws {Error} VAEL_FS_INVALID_UTF8 for malformed contents;
   * VAEL_FS_TOO_LARGE for byte/backend limits; VAEL_FS_ABORTED (AbortError)
   * on cancellation; VAEL_FS_IS_A_DIRECTORY, VAEL_FS_NOT_A_DIRECTORY,
   * VAEL_FS_INVALID_PATH, VAEL_FS_PERMISSION_DENIED or VAEL_FS_IO on read failure.
   * @example
   * ```ts
   * import { readTextFile, mktemp, writeTextFile, rm } from "vael:fs";
   * const path = await mktemp();
   * try {
   *   await writeTextFile(path, "hello");
   *   const text = await readTextFile(path, { maxBytes: 1024 });
   * } finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.0
   */
  export function readTextFile(path: string | URL, options?: ReadFileOptions): Promise<string>;
  /**
   * Read a UTF-8 file and parse it as JSON.
   * @param path File path or local file URL.
   * @param options Optional read limits.
   * @returns Parsed JSON value.
   * @example
   * ```ts
   * import { readJson, writeJson, mktemp, rm } from "vael:fs";
   * const path = await mktemp();
   * try { await writeJson(path, { ok: true }); await readJson(path); }
   * finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.20
   */
  export function readJson(path: string | URL, options?: ReadFileOptions): Promise<unknown>;
  /**
   * Synchronously read a UTF-8 file and parse it as JSON.
   * @param path File path or local file URL.
   * @param options Optional read limits.
   * @returns Parsed JSON value.
   * @example
   * ```ts
   * import { readJsonSync, writeJsonSync, mktempSync, rmSync } from "vael:fs";
   * const path = mktempSync();
   * try { writeJsonSync(path, { ok: true }); readJsonSync(path); }
   * finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.20
   */
  export function readJsonSync(path: string | URL, options?: ReadFileOptions): unknown;
  /**
   * Read a UTF-8 file and yield its lines.
   * @param path File path or local file URL.
   * @param options Optional read limits.
   * @returns Async iterator of lines without trailing newlines.
   * @example
   * ```ts
   * import { readTextFileLines, writeTextFile, mktemp, rm } from "vael:fs";
   * const path = await mktemp();
   * try { await writeTextFile(path, "a\nb\n"); for await (const line of readTextFileLines(path)) { line; } }
   * finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.20
   */
  export function readTextFileLines(path: string | URL, options?: ReadFileOptions): AsyncIterableIterator<string>;
  /**
   * Synchronously read a UTF-8 file and return its lines.
   * @param path File path or local file URL.
   * @param options Optional read limits.
   * @returns Frozen array of lines without a trailing empty line.
   * @example
   * ```ts
   * import { readTextFileLinesSync, writeTextFileSync, mktempSync, rmSync } from "vael:fs";
   * const path = mktempSync();
   * try { writeTextFileSync(path, "a\nb\n"); readTextFileLinesSync(path); }
   * finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.20
   */
  export function readTextFileLinesSync(path: string | URL, options?: ReadFileOptions): readonly string[];
  /**
   * Synchronously decode a whole file as strict UTF-8, preserving BOM contents.
   * @param path File path or local file URL, following terminal links.
   * @param options Encoded-byte ceiling, unlimited by default within quotas; defined signals refused.
   * @returns Decoded text, never lossy replacement of malformed bytes.
   * @throws {TypeError} Invalid path/options.
   * @throws {RangeError} maxBytes is not a nonnegative safe integer.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for absent file/parent.
   * @throws {Error} VAEL_FS_INVALID_UTF8 for malformed contents;
   * VAEL_FS_INVALID_ARGUMENT for a defined signal; VAEL_FS_TOO_LARGE for byte/backend
   * limits; VAEL_FS_IS_A_DIRECTORY, VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_INVALID_PATH,
   * VAEL_FS_PERMISSION_DENIED or VAEL_FS_IO on read failure.
   * @example
   * ```ts
   * import { readTextFileSync, mktempSync, writeTextFileSync, rmSync } from "vael:fs";
   * const path = mktempSync();
   * try {
   *   writeTextFileSync(path, "hello");
   *   const text = readTextFileSync(path, { maxBytes: 1024 });
   * } finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function readTextFileSync(path: string | URL, options?: ReadFileOptions): string;
  /**
   * Enumerate a directory in case-sensitive UTF-8-byte order, excluding dot entries.
   * Materialize at first next(), close the native enumeration, then yield frozen snapshots.
   * @param path Directory path or local file URL.
   * @returns Single-pass async iterable, not a Promise or array.
   * @throws {TypeError} Invalid path type, reported at first iteration.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for missing directory.
   * @throws {Error} VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_PERMISSION_DENIED,
   * VAEL_FS_INVALID_PATH, VAEL_FS_INVALID_UTF8 or VAEL_FS_IO for enumeration failure;
   * VAEL_FS_TOO_LARGE above 65,536 entries, without a partial snapshot.
   * @example
   * ```ts
   * import { readdir, mkdtemp, rm } from "vael:fs";
   * const dir = await mkdtemp();
   * try {
   *   const names: string[] = [];
   *   for await (const entry of readdir(dir)) names.push(entry.name);
   * } finally { await rm(dir); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function readdir(path: string | URL): AsyncIterable<DirEntry>;
  /**
   * Synchronously enumerate a UTF-8-byte-sorted directory snapshot, without dot entries.
   * Materialize/close enumeration at first next(); no descriptor is held while yielding.
   * @param path Directory path or local file URL.
   * @returns Single-pass iterable of frozen entries, not an array.
   * @throws {TypeError} Invalid path type at first iteration.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for missing directory.
   * @throws {Error} VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_PERMISSION_DENIED,
   * VAEL_FS_INVALID_PATH, VAEL_FS_INVALID_UTF8 or VAEL_FS_IO for enumeration failure;
   * VAEL_FS_TOO_LARGE above 65,536 entries, without a partial snapshot.
   * @example
   * ```ts
   * import { readdirSync, mkdtempSync, rmSync } from "vael:fs";
   * const dir = mkdtempSync();
   * try { const names = [...readdirSync(dir)].map(entry => entry.name); }
   * finally { rmSync(dir); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function readdirSync(path: string | URL): Iterable<DirEntry>;
  /**
   * Read a native symlink's stored target spelling, not a canonical resolved path.
   * @param path Link path or local file URL.
   * @returns Strict UTF-8 target text, which may be relative to the link parent.
   * @throws {TypeError} Invalid path type.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for an absent link/parent.
   * @throws {Error} VAEL_FS_INVALID_ARGUMENT for a non-link; VAEL_FS_INVALID_PATH,
   * VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_INVALID_UTF8, VAEL_FS_PERMISSION_DENIED
   * or VAEL_FS_IO for access; VAEL_FS_UNSUPPORTED on VFS/wasm.
   * @example
   * ```ts
   * import { readlink, symlink, mkdtemp, rm } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = await mkdtemp();
   * try {
   *   const path = join(dir, "alias");
   *   await symlink("missing-target", path, { type: "file" });
   *   const target = await readlink(path);
   * } catch (error) {
   *   const code = (error as { code?: string }).code;
   *   if (code !== "VAEL_FS_UNSUPPORTED" && code !== "VAEL_FS_PERMISSION_DENIED") throw error;
   * } finally { await rm(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function readlink(path: string | URL): Promise<string>;
  /**
   * Synchronously read stored native symlink target text, without canonicalizing it.
   * @param path Link path or local file URL.
   * @returns Strict UTF-8 stored target, possibly relative to the link parent.
   * @throws {TypeError} Invalid path type.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for an absent link/parent.
   * @throws {Error} VAEL_FS_INVALID_ARGUMENT for a non-link; VAEL_FS_INVALID_PATH,
   * VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_INVALID_UTF8, VAEL_FS_PERMISSION_DENIED
   * or VAEL_FS_IO for access; VAEL_FS_UNSUPPORTED on VFS/wasm.
   * @example
   * ```ts
   * import { readlinkSync, symlinkSync, mkdtempSync, rmSync } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = mkdtempSync();
   * try {
   *   const path = join(dir, "alias");
   *   symlinkSync("missing-target", path, { type: "file" });
   *   const target = readlinkSync(path);
   * } catch (error) {
   *   const code = (error as { code?: string }).code;
   *   if (code !== "VAEL_FS_UNSUPPORTED" && code !== "VAEL_FS_PERMISSION_DENIED") throw error;
   * } finally { rmSync(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function readlinkSync(path: string | URL): string;
  /**
   * Resolve an existing path, following links, to a canonical absolute path.
   * @param path Existing path or local file URL.
   * @returns Strict UTF-8 canonical path, not a URL.
   * @throws {TypeError} Invalid path type.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for absent/dangling targets.
   * @throws {Error} VAEL_FS_INVALID_PATH, VAEL_FS_NOT_A_DIRECTORY,
   * VAEL_FS_PERMISSION_DENIED, VAEL_FS_INVALID_UTF8 or VAEL_FS_IO on resolution failure.
   * @example
   * ```ts
   * import { realpath, mktemp, rm } from "vael:fs";
   * const path = await mktemp();
   * try { const canonical = await realpath(path); } finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.0
   */
  export function realpath(path: string | URL): Promise<string>;
  /**
   * Synchronously resolve links to an existing canonical absolute path.
   * @param path Existing path or local file URL.
   * @returns Strict UTF-8 canonical path, not a URL.
   * @throws {TypeError} Invalid path type.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for absent/dangling targets.
   * @throws {Error} VAEL_FS_INVALID_PATH, VAEL_FS_NOT_A_DIRECTORY,
   * VAEL_FS_PERMISSION_DENIED, VAEL_FS_INVALID_UTF8 or VAEL_FS_IO on resolution failure.
   * @example
   * ```ts
   * import { realpathSync, mktempSync, rmSync } from "vael:fs";
   * const path = mktempSync();
   * try { const canonical = realpathSync(path); } finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function realpathSync(path: string | URL): string;
  /**
   * Rename directly using OS replacement rules; use move for default no-overwrite safety.
   * No cross-device fallback; rename relinks virtual inodes on VFS.
   * @param oldPath Existing source path or local file URL.
   * @param newPath Destination path or local file URL.
   * @returns Completion of rename.
   * @throws {TypeError} Invalid path types.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for missing source/parent.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS where native replacement is refused.
   * @throws {Error} VAEL_FS_INVALID_PATH, VAEL_FS_INVALID_ARGUMENT,
   * VAEL_FS_IS_A_DIRECTORY, VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_DIRECTORY_NOT_EMPTY,
   * VAEL_FS_PERMISSION_DENIED or VAEL_FS_IO (including cross-device failure);
   * VAEL_FS_TOO_LARGE for backend limits.
   * @example
   * ```ts
   * import { rename, mkdtemp, writeTextFile, rm } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = await mkdtemp();
   * try {
   *   await writeTextFile(join(dir, "old"), "hello");
   *   await rename(join(dir, "old"), join(dir, "new"));
   * } finally { await rm(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.0
   */
  export function rename(oldPath: string | URL, newPath: string | URL): Promise<void>;
  /**
   * Synchronously rename under OS replacement rules, with no cross-device fallback.
   * Use moveSync for default no-overwrite safety; VFS relinks virtual inodes.
   * @param oldPath Existing source path or local file URL.
   * @param newPath Destination path or local file URL.
   * @returns Nothing after rename.
   * @throws {TypeError} Invalid path types.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for missing source/parent.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS where native replacement is refused.
   * @throws {Error} VAEL_FS_INVALID_PATH, VAEL_FS_INVALID_ARGUMENT,
   * VAEL_FS_IS_A_DIRECTORY, VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_DIRECTORY_NOT_EMPTY,
   * VAEL_FS_PERMISSION_DENIED or VAEL_FS_IO (including cross-device failure);
   * VAEL_FS_TOO_LARGE for backend limits.
   * @example
   * ```ts
   * import { renameSync, mkdtempSync, writeTextFileSync, rmSync } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = mkdtempSync();
   * try {
   *   writeTextFileSync(join(dir, "old"), "hello");
   *   renameSync(join(dir, "old"), join(dir, "new"));
   * } finally { rmSync(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function renameSync(oldPath: string | URL, newPath: string | URL): void;
  /**
   * Remove a file, link or directory without following terminal links/reparse entries.
   * Strip non-root trailing separators; reject trailing "/.". Missing is an error.
   * @param path Entry path or local file URL; ancestor links resolve normally.
   * @param options Recursive defaults false; empty directories need no recursive flag.
   * @returns Completion; recursive partial removals are not rolled back.
   * @throws {TypeError} Invalid path/options.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for a missing entry.
   * @throws {Error} VAEL_FS_DIRECTORY_NOT_EMPTY for populated nonrecursive directories;
   * VAEL_FS_INVALID_PATH, VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_PERMISSION_DENIED
   * or VAEL_FS_IO on removal failure.
   * @example
   * ```ts
   * import { rm, mktemp } from "vael:fs";
   * const path = await mktemp();
   * await rm(path);
   * ```
   * @since 0.0.0-alpha.15
   */
  export function rm(path: string | URL, options?: RmOptions): Promise<void>;
  /**
   * Synchronously remove an entry, never recursing through terminal links/reparse entries.
   * Strip non-root trailing separators; reject trailing "/.". Missing is an error.
   * @param path Entry path or local file URL; ancestor links resolve normally.
   * @param options Recursive defaults false; empty directories can be removed directly.
   * @returns Nothing after removal; recursive partial deletions are not rolled back.
   * @throws {TypeError} Invalid path/options.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for a missing entry.
   * @throws {Error} VAEL_FS_DIRECTORY_NOT_EMPTY for populated nonrecursive directories;
   * VAEL_FS_INVALID_PATH, VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_PERMISSION_DENIED
   * or VAEL_FS_IO on removal failure.
   * @example
   * ```ts
   * import { rmSync, mktempSync } from "vael:fs";
   * const path = mktempSync();
   * rmSync(path);
   * ```
   * @since 0.0.0-alpha.15
   */
  export function rmSync(path: string | URL, options?: RmOptions): void;
  /**
   * Snapshot metadata for a path, following terminal links; use lstat for the link itself.
   * @param path Existing path or local file URL.
   * @returns Frozen FileInfo; dates/platform fields are null where unavailable.
   * @throws {TypeError} Invalid path type.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for missing/dangling targets.
   * @throws {Error} VAEL_FS_INVALID_PATH, VAEL_FS_NOT_A_DIRECTORY,
   * VAEL_FS_PERMISSION_DENIED, VAEL_FS_TOO_LARGE or VAEL_FS_IO on lookup/metadata failure.
   * @example
   * ```ts
   * import { stat, mktemp, rm } from "vael:fs";
   * const path = await mktemp();
   * try { const info = await stat(path); } finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.0
   */
  export function stat(path: string | URL): Promise<FileInfo>;
  /**
   * Synchronously snapshot metadata, following terminal links.
   * @param path Existing path or local file URL.
   * @returns Frozen FileInfo with null for unavailable dates/platform fields.
   * @throws {TypeError} Invalid path type.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for missing/dangling targets.
   * @throws {Error} VAEL_FS_INVALID_PATH, VAEL_FS_NOT_A_DIRECTORY,
   * VAEL_FS_PERMISSION_DENIED, VAEL_FS_TOO_LARGE or VAEL_FS_IO on lookup/metadata failure.
   * @example
   * ```ts
   * import { statSync, mktempSync, rmSync } from "vael:fs";
   * const path = mktempSync();
   * try { const info = statSync(path); } finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function statSync(path: string | URL): FileInfo;
  /**
   * Create a native symlink exclusively, storing string targets verbatim.
   * @param target Stored target; relative strings resolve from link parent, URLs decode to absolute paths.
   * @param path New link path or local file URL; parent must exist.
   * @param options Windows file/dir hint; omitted type is inferred from a live target.
   * Unix ignores validated hints; junction is unsupported.
   * @returns Completion of link creation.
   * @throws {TypeError} Invalid paths/options.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for missing parent or Windows inference target.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS for an occupied link name.
   * @throws {Error} VAEL_FS_INVALID_PATH, VAEL_FS_NOT_A_DIRECTORY,
   * VAEL_FS_PERMISSION_DENIED (including missing Windows privilege) or VAEL_FS_IO;
   * VAEL_FS_UNSUPPORTED on VFS/wasm or for junctions.
   * @example
   * ```ts
   * import { symlink, mkdtemp, rm } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = await mkdtemp();
   * try { await symlink("future.txt", join(dir, "alias"), { type: "file" }); }
   * catch (error) {
   *   const code = (error as { code?: string }).code;
   *   if (code !== "VAEL_FS_UNSUPPORTED" && code !== "VAEL_FS_PERMISSION_DENIED") throw error;
   * } finally { await rm(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function symlink(target: string | URL, path: string | URL, options?: SymlinkOptions): Promise<void>;
  /**
   * Synchronously create a native symlink exclusively; string targets are stored verbatim.
   * @param target Stored target; relative strings resolve from link parent, URLs decode to absolute paths.
   * @param path New link path or local file URL; parent must exist.
   * @param options Windows file/dir hint, inferred from live target if omitted.
   * Unix ignores validated hints; junction is unsupported.
   * @returns Nothing after link creation.
   * @throws {TypeError} Invalid paths/options.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for missing parent or Windows inference target.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS for an occupied link name.
   * @throws {Error} VAEL_FS_INVALID_PATH, VAEL_FS_NOT_A_DIRECTORY,
   * VAEL_FS_PERMISSION_DENIED (including missing Windows privilege) or VAEL_FS_IO;
   * VAEL_FS_UNSUPPORTED on VFS/wasm or for junctions.
   * @example
   * ```ts
   * import { symlinkSync, mkdtempSync, rmSync } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = mkdtempSync();
   * try { symlinkSync("future.txt", join(dir, "alias"), { type: "file" }); }
   * catch (error) {
   *   const code = (error as { code?: string }).code;
   *   if (code !== "VAEL_FS_UNSUPPORTED" && code !== "VAEL_FS_PERMISSION_DENIED") throw error;
   * } finally { rmSync(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function symlinkSync(target: string | URL, path: string | URL, options?: SymlinkOptions): void;
  /**
   * Resize an existing writable file, extending with zero bytes when larger.
   * @param path File path or local file URL, following terminal links.
   * @param len Nonnegative safe-integer byte length; default 0, not negative clamping.
   * @returns Completion of resize.
   * @throws {TypeError} Invalid path/length type.
   * @throws {RangeError} Length is negative, fractional or not safely representable.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for an absent file/parent.
   * @throws {Error} VAEL_FS_IS_A_DIRECTORY, VAEL_FS_NOT_A_DIRECTORY,
   * VAEL_FS_INVALID_PATH, VAEL_FS_PERMISSION_DENIED or VAEL_FS_IO on resize failure;
   * VAEL_FS_TOO_LARGE for quotas/resource limits.
   * @example
   * ```ts
   * import { truncate, mktemp, rm } from "vael:fs";
   * const path = await mktemp();
   * try { await truncate(path, 128); } finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function truncate(path: string | URL, len?: number): Promise<void>;
  /**
   * Synchronously resize an existing writable file, zero-filling extension.
   * @param path File path or local file URL, following terminal links.
   * @param len Nonnegative safe-integer byte length; default 0.
   * @returns Nothing after resize.
   * @throws {TypeError} Invalid path/length type.
   * @throws {RangeError} Length is negative, fractional or not safely representable.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for an absent file/parent.
   * @throws {Error} VAEL_FS_IS_A_DIRECTORY, VAEL_FS_NOT_A_DIRECTORY,
   * VAEL_FS_INVALID_PATH, VAEL_FS_PERMISSION_DENIED or VAEL_FS_IO on resize failure;
   * VAEL_FS_TOO_LARGE for quotas/resource limits.
   * @example
   * ```ts
   * import { truncateSync, mktempSync, rmSync } from "vael:fs";
   * const path = mktempSync();
   * try { truncateSync(path, 128); } finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function truncateSync(path: string | URL, len?: number): void;
  /**
   * Read the real Unix user ID without changing the running program's identity.
   * @returns Real user ID, or null on Windows/VFS/wasm.
   * @example
   * ```ts
   * import { uid } from "vael:fs";
   * const owner = uid();
   * ```
   * @since 0.0.0-alpha.15
   */
  export function uid(): number | null;
  /**
   * Query or change the Unix creation mask shared by all threads/runtimes in this program.
   * Worker mutation is refused;
   * read-only queries are allowed. Vael creation is synchronized, but foreign native
   * mask changes are not: embedders must synchronize them separately.
   * @param mask Integer 0..0o777; omit to query without a lasting mutation.
   * @returns Current mask for queries, previous mask for mutations.
   * @throws {TypeError} Mask is not a number.
   * @throws {RangeError} Mask is not an integer in 0..0o777.
   * @throws {Error} VAEL_FS_INVALID_ARGUMENT for worker mutation;
   * VAEL_FS_UNSUPPORTED on Windows/VFS/wasm; VAEL_FS_IO on native query/update failure.
   * @example
   * ```ts
   * import { umask } from "vael:fs";
   * try { const currentMask = umask(); } catch (error) {
   *   if ((error as { code?: string }).code !== "VAEL_FS_UNSUPPORTED") throw error;
   * }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function umask(mask?: number): number;
  /**
   * Set file/directory access and modification instants, following terminal links.
   * VFS updates virtual timestamps; numbers are epoch seconds, not milliseconds.
   * @param path Existing path or local file URL.
   * @param atime Access instant as epoch seconds or a valid Date.
   * @param mtime Modification instant as epoch seconds or a valid Date.
   * @returns Completion of the timestamp update.
   * @throws {TypeError} Invalid path or non-number/non-Date timestamps.
   * @throws {RangeError} Invalid Date, nonfinite value or absolute epoch seconds over 1e11.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for absent/dangling targets.
   * @throws {Error} VAEL_FS_INVALID_PATH, VAEL_FS_NOT_A_DIRECTORY,
   * VAEL_FS_PERMISSION_DENIED, VAEL_FS_UNSUPPORTED or VAEL_FS_IO if timestamps cannot be set.
   * @example
   * ```ts
   * import { utimes, mktemp, rm } from "vael:fs";
   * const path = await mktemp();
   * try { await utimes(path, 0, 0); } finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function utimes(path: string | URL, atime: number | Date, mtime: number | Date): Promise<void>;
  /**
   * Synchronously set access/modification instants, following terminal links.
   * VFS updates virtual timestamps; numeric units are epoch seconds.
   * @param path Existing path or local file URL.
   * @param atime Access instant as epoch seconds or a valid Date.
   * @param mtime Modification instant as epoch seconds or a valid Date.
   * @returns Nothing after the timestamp update.
   * @throws {TypeError} Invalid path or non-number/non-Date timestamps.
   * @throws {RangeError} Invalid Date, nonfinite value or absolute epoch seconds over 1e11.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for absent/dangling targets.
   * @throws {Error} VAEL_FS_INVALID_PATH, VAEL_FS_NOT_A_DIRECTORY,
   * VAEL_FS_PERMISSION_DENIED, VAEL_FS_UNSUPPORTED or VAEL_FS_IO if timestamps cannot be set.
   * @example
   * ```ts
   * import { utimesSync, mktempSync, rmSync } from "vael:fs";
   * const path = mktempSync();
   * try { utimesSync(path, 0, 0); } finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function utimesSync(path: string | URL, atime: number | Date, mtime: number | Date): void;
  /**
   * Traverse preorder depth-first with sorted siblings, root depth 0 eligible for emission.
   * Cycle-safe and bounded to depth 64/65,536 inspected entries, including filtered ones.
   * Default no-follow; include flags true, canonicalize true. Skip prunes descent;
   * exts/match filter emission only. Relative roots retain relative emitted paths.
   * @param root Traversal root path or local file URL.
   * @param options Filters and maxDepth; omitted depth is 64, larger/Infinity cannot bypass it.
   * @returns Single-pass async iterator, initialized/snapshotted on first next();
   * concurrent next calls serialize, return() releases traversal state.
   * @throws {TypeError} Invalid root/options/regexes.
   * @throws {RangeError} maxDepth is negative, fractional or otherwise invalid.
   * @throws {Error} VAEL_FS_INVALID_PATH for invalid root syntax before traversal.
   * @throws {WalkError} Traversal failures wrapped once: VAEL_FS_NOT_FOUND,
   * VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_PERMISSION_DENIED, VAEL_FS_INVALID_UTF8,
   * VAEL_FS_TOO_LARGE, VAEL_FS_UNSUPPORTED or VAEL_FS_IO.
   * @example
   * ```ts
   * import { walk, mkdtemp, rm, WalkError } from "vael:fs";
   * const dir = await mkdtemp();
   * try {
   *   const paths: string[] = [];
   *   for await (const entry of walk(dir, { maxDepth: 2 })) paths.push(entry.path);
   * } catch (error) {
   *   if (error instanceof WalkError) throw error.cause;
   *   throw error;
   * } finally { await rm(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function walk(root: string | URL, options?: WalkOptions): AsyncIterableIterator<WalkEntry>;
  /**
   * Synchronously traverse preorder with UTF-8-byte-sorted siblings and eligible root depth 0.
   * Cycle-safe, depth-capped at 64 and bounded to 65,536 inspections, including filtered entries.
   * Default no-follow, include flags true, canonicalize true; skip prunes, exts/match
   * only filter emission. Relative roots retain relative emitted paths.
   * @param root Traversal root path or local file URL.
   * @param options Filters and maxDepth; omitted 64, larger/Infinity cannot bypass hard cap.
   * @returns Single-pass, non-reentrant iterator initialized/snapshotted at first next();
   * return() releases traversal state.
   * @throws {TypeError} Invalid root/options/regexes.
   * @throws {RangeError} maxDepth is negative, fractional or otherwise invalid.
   * @throws {Error} VAEL_FS_INVALID_PATH for invalid root syntax before traversal.
   * @throws {WalkError} Traversal failures wrapped once: VAEL_FS_NOT_FOUND,
   * VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_PERMISSION_DENIED, VAEL_FS_INVALID_UTF8,
   * VAEL_FS_TOO_LARGE, VAEL_FS_UNSUPPORTED or VAEL_FS_IO.
   * @example
   * ```ts
   * import { walkSync, mkdtempSync, rmSync } from "vael:fs";
   * const dir = mkdtempSync();
   * try { const paths = [...walkSync(dir, { maxDepth: 2 })].map(entry => entry.path); }
   * finally { rmSync(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function walkSync(root: string | URL, options?: WalkOptions): IterableIterator<WalkEntry>;
  /**
   * Write bytes, creating/truncating by default; append/createNew are opt-in.
   * Stream input is pulled with backpressure, one chunk at a time (1 MiB/chunk max).
   * Failures/abort can leave created, truncated or partially written output.
   * @param path File path or local file URL, following terminal links.
   * @param data Snapshotted bytes or an unlocked byte stream; owned reader is released on completion.
   * @param options Write flags, optional mode, cumulative maxBytes and async cancellation.
   * @returns Completion after closing the internal handle; no byte count.
   * @throws {TypeError} Invalid paths/options/bytes/stream or wrong chunk type.
   * @throws {RangeError} Invalid mode or nonnegative-safe-integer maxBytes.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for missing parent or create:false target.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS for createNew collision.
   * @throws {Error} VAEL_FS_INVALID_ARGUMENT for append+createNew;
   * VAEL_FS_TOO_LARGE for chunk/cumulative/staging/backend limits;
   * VAEL_FS_ABORTED (AbortError) on cancellation; VAEL_FS_IS_A_DIRECTORY,
   * VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_INVALID_PATH, VAEL_FS_PERMISSION_DENIED
   * or VAEL_FS_IO for write failure.
   * @example
   * ```ts
   * import { writeFile, mktemp, rm } from "vael:fs";
   * const path = await mktemp();
   * try {
   *   await writeFile(path, new Uint8Array([1, 2, 3]), { maxBytes: 1024 });
   * } finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.0
   */
  export function writeFile(path: string | URL, data: Uint8Array | ReadableStream<Uint8Array>, options?: WriteFileOptions): Promise<void>;
  /**
   * Publish a fully written sibling temp, replacing the terminal entry, not its link target.
   * Defaults sync:true, overwrite:true, new Unix mode 0o600 before umask; old permissions
   * are not preserved. Temp cleanup cannot mask the original error. Abort after commit
   * may reject despite publication; sync is not a portable power-loss guarantee.
   * @param path Destination file path or local file URL; parent must exist.
   * @param data Bytes or strictly encoded UTF-8 text, not a stream.
   * @param options Flush/publication/mode policy and optional async cancellation.
   * @returns Completion of publication and owned-temp cleanup.
   * @throws {TypeError} Invalid paths/options/data/signal.
   * @throws {RangeError} Mode is not an integer in 0..0o7777.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for missing parent.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS for occupied overwrite:false destination.
   * @throws {Error} VAEL_FS_INVALID_UTF8 for unpaired text surrogates;
   * VAEL_FS_ABORTED (AbortError) on cancellation; VAEL_FS_UNSUPPORTED when exclusive
   * publication is unavailable; VAEL_FS_TOO_LARGE for staging/quotas; VAEL_FS_IS_A_DIRECTORY,
   * VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_INVALID_PATH, VAEL_FS_PERMISSION_DENIED
   * or VAEL_FS_IO for staging/commit failure.
   * @example
   * ```ts
   * import { writeFileAtomic, mkdtemp, rm } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = await mkdtemp();
   * try { await writeFileAtomic(join(dir, "state.json"), '{"ready":true}'); }
   * finally { await rm(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.0
   */
  export function writeFileAtomic(path: string | URL, data: Uint8Array | string, options?: AtomicWriteOptions): Promise<void>;
  /**
   * Synchronously publish a fully written sibling temp, replacing the entry rather than
   * following its terminal link. Defaults sync/overwrite true, new Unix mode 0o600
   * before umask; old permissions are not preserved. Cleanup preserves the original
   * error; sync does not guarantee portable power-loss durability.
   * @param path Destination file path or local file URL; parent must exist.
   * @param data Bytes or strictly encoded UTF-8 text; streams are not accepted.
   * @param options Flush/publication/mode policy; any defined signal is refused before I/O.
   * @returns Nothing after publication and owned-temp cleanup.
   * @throws {TypeError} Invalid paths/options/data.
   * @throws {RangeError} Mode is not an integer in 0..0o7777.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for missing parent.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS for occupied overwrite:false destination.
   * @throws {Error} VAEL_FS_INVALID_ARGUMENT for a defined signal;
   * VAEL_FS_INVALID_UTF8 for unpaired text surrogates; VAEL_FS_UNSUPPORTED when
   * exclusive publication is unavailable; VAEL_FS_TOO_LARGE for quotas/staging;
   * VAEL_FS_IS_A_DIRECTORY, VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_INVALID_PATH,
   * VAEL_FS_PERMISSION_DENIED or VAEL_FS_IO for staging/commit failure.
   * @example
   * ```ts
   * import { writeFileAtomicSync, mkdtempSync, rmSync } from "vael:fs";
   * import { join } from "vael:path";
   * const dir = mkdtempSync();
   * try { writeFileAtomicSync(join(dir, "state.json"), '{"ready":true}'); }
   * finally { rmSync(dir, { recursive: true }); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function writeFileAtomicSync(path: string | URL, data: Uint8Array | string, options?: AtomicWriteOptions): void;
  /**
   * Synchronously write bytes, creating/truncating by default; failures can leave partial output.
   * @param path File path or local file URL, following terminal links.
   * @param data Fixed, non-shared byte array; streams are not accepted.
   * @param options Append/createNew opt-in, create defaults true; optional mode/maxBytes,
   * with any defined signal refused before I/O.
   * @returns Nothing after closing the internal handle.
   * @throws {TypeError} Invalid paths/options/byte array.
   * @throws {RangeError} Invalid mode or nonnegative-safe-integer maxBytes.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for missing parent or create:false target.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS for createNew collision.
   * @throws {Error} VAEL_FS_INVALID_ARGUMENT for append+createNew or defined signal;
   * VAEL_FS_TOO_LARGE for byte/backend limits; VAEL_FS_IS_A_DIRECTORY,
   * VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_INVALID_PATH, VAEL_FS_PERMISSION_DENIED
   * or VAEL_FS_IO for write failure.
   * @example
   * ```ts
   * import { writeFileSync, mktempSync, rmSync } from "vael:fs";
   * const path = mktempSync();
   * try { writeFileSync(path, new Uint8Array([1, 2, 3]), { maxBytes: 1024 }); }
   * finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function writeFileSync(path: string | URL, data: Uint8Array, options?: WriteFileOptions): void;
  /**
   * Write strict UTF-8, creating/truncating by default; reject scalar unpaired surrogates
   * before I/O. Text streams carry split surrogate pairs between chunks, with backpressure
   * and a 1 MiB encoded chunk limit. Failures/abort may leave partial output.
   * @param path File path or local file URL, following terminal links.
   * @param data Text or unlocked text stream; owned reader is released on completion.
   * @param options Write flags/mode, cumulative encoded maxBytes and async cancellation.
   * @returns Completion after closing the internal handle.
   * @throws {TypeError} Invalid paths/options/text/stream or wrong chunk types.
   * @throws {RangeError} Invalid mode or nonnegative-safe-integer maxBytes.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for missing parent or create:false target.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS for createNew collision.
   * @throws {Error} VAEL_FS_INVALID_UTF8 for malformed text;
   * VAEL_FS_INVALID_ARGUMENT for append+createNew; VAEL_FS_TOO_LARGE for
   * encoded chunk/cumulative/staging/backend limits; VAEL_FS_ABORTED (AbortError)
   * on cancellation; VAEL_FS_IS_A_DIRECTORY, VAEL_FS_NOT_A_DIRECTORY,
   * VAEL_FS_INVALID_PATH, VAEL_FS_PERMISSION_DENIED or VAEL_FS_IO for write failure.
   * @example
   * ```ts
   * import { writeTextFile, mktemp, rm } from "vael:fs";
   * const path = await mktemp();
   * try { await writeTextFile(path, "hello\n", { maxBytes: 1024 }); }
   * finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.0
   */
  export function writeTextFile(path: string | URL, data: string | ReadableStream<string>, options?: WriteFileOptions): Promise<void>;
  /**
   * Atomically write `value` as JSON text.
   * @param path Destination path or local file URL.
   * @param value JSON-serializable value.
   * @param options Atomic write options.
   * @returns Resolves when the name is published.
   * @example
   * ```ts
   * import { writeJson, mktemp, rm } from "vael:fs";
   * const path = await mktemp();
   * try { await writeJson(path, { ok: true }); }
   * finally { await rm(path); }
   * ```
   * @since 0.0.0-alpha.20
   */
  export function writeJson(path: string | URL, value: unknown, options?: AtomicWriteOptions): Promise<void>;
  /**
   * Synchronously and atomically write `value` as JSON text.
   * @param path Destination path or local file URL.
   * @param value JSON-serializable value.
   * @param options Atomic write options.
   * @returns Nothing after the name is published.
   * @example
   * ```ts
   * import { writeJsonSync, mktempSync, rmSync } from "vael:fs";
   * const path = mktempSync();
   * try { writeJsonSync(path, { ok: true }); }
   * finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.20
   */
  export function writeJsonSync(path: string | URL, value: unknown, options?: AtomicWriteOptions): void;
  /**
   * Synchronously write strict UTF-8, rejecting unpaired surrogates before file creation/truncation.
   * Create/truncate by default; operational failure can leave partial output.
   * @param path File path or local file URL, following terminal links.
   * @param data Text, not a stream.
   * @param options Append/createNew opt-in, create defaults true; mode/encoded maxBytes optional.
   * Any defined signal is refused before I/O.
   * @returns Nothing after closing the internal handle.
   * @throws {TypeError} Invalid paths/options/text.
   * @throws {RangeError} Invalid mode or nonnegative-safe-integer maxBytes.
   * @throws {NotFoundError} VAEL_FS_NOT_FOUND for missing parent or create:false target.
   * @throws {AlreadyExistsError} VAEL_FS_ALREADY_EXISTS for createNew collision.
   * @throws {Error} VAEL_FS_INVALID_UTF8 for malformed text; VAEL_FS_INVALID_ARGUMENT
   * for append+createNew or defined signal; VAEL_FS_TOO_LARGE for encoded-byte/backend
   * limits; VAEL_FS_IS_A_DIRECTORY, VAEL_FS_NOT_A_DIRECTORY, VAEL_FS_INVALID_PATH,
   * VAEL_FS_PERMISSION_DENIED or VAEL_FS_IO for write failure.
   * @example
   * ```ts
   * import { writeTextFileSync, mktempSync, rmSync } from "vael:fs";
   * const path = mktempSync();
   * try { writeTextFileSync(path, "hello\n", { maxBytes: 1024 }); }
   * finally { rmSync(path); }
   * ```
   * @since 0.0.0-alpha.15
   */
  export function writeTextFileSync(path: string | URL, data: string, options?: WriteFileOptions): void;
}
