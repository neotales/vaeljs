/**
 * Filesystem operations for both runtime profiles. Breaking change: unsuffixed
 * I/O is asynchronous; use Sync variants for synchronous work. Directory and
 * traversal results are iterables. The former exists, remove and readDir names
 * are unavailable. Text uses strict UTF-8. Read and write maxBytes applies to
 * both async and sync calls. wasm32 / virtual-fs has the same surface but native
 * capabilities including links, permissions and locks return VAEL_FS_UNSUPPORTED.
 * Async failures reject; synchronous failures throw. Iterators execute on first next.
 * @since 0.0.0-alpha.15
 */
declare module "vael:fs" {
  export interface ReadFileOptions { maxBytes?: number; signal?: AbortSignal; }
  export type ReadOptions = ReadFileOptions;
  export interface WriteFileOptions {
    append?: boolean;
    create?: boolean;
    createNew?: boolean;
    mode?: number;
    signal?: AbortSignal;
    maxBytes?: number;
  }
  export type WriteOptions = WriteFileOptions;
  export interface AtomicWriteOptions {
    sync?: boolean;
    overwrite?: boolean;
    mode?: number;
    signal?: AbortSignal;
  }
  export interface CopyFileOptions { overwrite?: boolean; }
  export interface CopyOptions { overwrite?: boolean; preserveTimestamps?: boolean; }
  export interface MoveOptions { overwrite?: boolean; }
  export interface MkdirOptions { recursive?: boolean; mode?: number; }
  export interface RemoveOptions { recursive?: boolean; }
  export interface MakeTempOptions { dir?: string; prefix?: string; suffix?: string; }
  export interface SymlinkOptions { type: "file" | "dir" | "junction"; }
  export interface OpenOptions {
    read?: boolean; write?: boolean; append?: boolean; truncate?: boolean;
    create?: boolean; createNew?: boolean; mode?: number;
  }
  export interface SetRawOptions { cbreak: boolean; }
  export interface GlobOptions {
    extended?: boolean; globstar?: boolean; caseInsensitive?: boolean;
  }
  export interface WalkOptions {
    maxDepth?: number;
    includeFiles?: boolean; includeDirs?: boolean; includeSymlinks?: boolean;
    followSymlinks?: boolean; canonicalize?: boolean;
    exts?: string[]; match?: RegExp[]; skip?: RegExp[];
  }
  export interface ExpandGlobOptions extends GlobOptions {
    root?: string; exclude?: string[]; includeDirs?: boolean;
    followSymlinks?: boolean; canonicalize?: boolean;
  }
  export interface DirEntry {
    name: string; isFile: boolean; isDirectory: boolean; isSymlink: boolean;
  }
  export interface WalkEntry extends DirEntry { path: string; }
  export interface FileInfo {
    isFile: boolean; isDirectory: boolean; isSymlink: boolean; size: number;
    mtime: Date | null; atime: Date | null; birthtime: Date | null;
    dev: number; ino: number | null; mode: number | null; nlink: number | null;
    uid: number | null; gid: number | null; rdev: number | null;
    blksize: number | null; blocks: number | null;
    isBlockDevice: boolean | null; isCharDevice: boolean | null;
    isFifo: boolean | null; isSocket: boolean | null;
    modifiedMs: number | null; readonly: boolean;
  }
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
  export interface FsFile extends Disposable {
    readonly readable: ReadableStream<Uint8Array>;
    readonly writable: WritableStream<Uint8Array>;
  /**
   * close.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * const file = {} as import("vael:fs").FsFile; file.close();
   * ```
   * @since 0.0.0-alpha.15
   */
    close(): void;
  /**
   * [Symbol.dispose].
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * const file = {} as import("vael:fs").FsFile; file[Symbol.dispose]();
   * ```
   * @since 0.0.0-alpha.15
   */
    [Symbol.dispose](): void;
  /**
   * isTerminal.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * const file = {} as import("vael:fs").FsFile; file.isTerminal();
   * ```
   * @since 0.0.0-alpha.15
   */
    isTerminal(): boolean;
  /**
   * setRaw. setRaw always throws VAEL_FS_UNSUPPORTED.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * const file = {} as import("vael:fs").FsFile; file.setRaw(true);
   * ```
   * @since 0.0.0-alpha.15
   */
    setRaw(mode: boolean, options?: SetRawOptions): void;
  /**
   * read.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * const file = {} as import("vael:fs").FsFile; await file.read(new Uint8Array(8));
   * ```
   * @since 0.0.0-alpha.15
   */
    read(p: Uint8Array): Promise<number | null>;
  /**
   * readSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * const file = {} as import("vael:fs").FsFile; file.readSync(new Uint8Array(8));
   * ```
   * @since 0.0.0-alpha.15
   */
    readSync(p: Uint8Array): number | null;
  /**
   * write.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * const file = {} as import("vael:fs").FsFile; await file.write(new Uint8Array(8));
   * ```
   * @since 0.0.0-alpha.15
   */
    write(p: Uint8Array): Promise<number>;
  /**
   * writeSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * const file = {} as import("vael:fs").FsFile; file.writeSync(new Uint8Array(8));
   * ```
   * @since 0.0.0-alpha.15
   */
    writeSync(p: Uint8Array): number;
  /**
   * stat.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * const file = {} as import("vael:fs").FsFile; file.stat();
   * ```
   * @since 0.0.0-alpha.15
   */
    stat(): Promise<FileInfo>;
  /**
   * statSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * const file = {} as import("vael:fs").FsFile; file.statSync();
   * ```
   * @since 0.0.0-alpha.15
   */
    statSync(): FileInfo;
  /**
   * sync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * const file = {} as import("vael:fs").FsFile; file.sync();
   * ```
   * @since 0.0.0-alpha.15
   */
    sync(): Promise<void>;
  /**
   * syncSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * const file = {} as import("vael:fs").FsFile; file.syncSync();
   * ```
   * @since 0.0.0-alpha.15
   */
    syncSync(): void;
  /**
   * syncData.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * const file = {} as import("vael:fs").FsFile; file.syncData();
   * ```
   * @since 0.0.0-alpha.15
   */
    syncData(): Promise<void>;
  /**
   * syncDataSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * const file = {} as import("vael:fs").FsFile; file.syncDataSync();
   * ```
   * @since 0.0.0-alpha.15
   */
    syncDataSync(): void;
  /**
   * truncate.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * const file = {} as import("vael:fs").FsFile; file.truncate();
   * ```
   * @since 0.0.0-alpha.15
   */
    truncate(len?: number): Promise<void>;
  /**
   * truncateSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * const file = {} as import("vael:fs").FsFile; file.truncateSync();
   * ```
   * @since 0.0.0-alpha.15
   */
    truncateSync(len?: number): void;
  /**
   * utime.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * const file = {} as import("vael:fs").FsFile; await file.utime(0, 0);
   * ```
   * @since 0.0.0-alpha.15
   */
    utime(atime: number | Date, mtime: number | Date): Promise<void>;
  /**
   * utimeSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * const file = {} as import("vael:fs").FsFile; file.utimeSync(0, 0);
   * ```
   * @since 0.0.0-alpha.15
   */
    utimeSync(atime: number | Date, mtime: number | Date): void;
  /**
   * lock.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * const file = {} as import("vael:fs").FsFile; file.lock();
   * ```
   * @since 0.0.0-alpha.15
   */
    lock(exclusive?: boolean): Promise<void>;
  /**
   * lockSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * const file = {} as import("vael:fs").FsFile; file.lockSync();
   * ```
   * @since 0.0.0-alpha.15
   */
    lockSync(exclusive?: boolean): void;
  /**
   * unlock.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * const file = {} as import("vael:fs").FsFile; file.unlock();
   * ```
   * @since 0.0.0-alpha.15
   */
    unlock(): Promise<void>;
  /**
   * unlockSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * const file = {} as import("vael:fs").FsFile; file.unlockSync();
   * ```
   * @since 0.0.0-alpha.15
   */
    unlockSync(): void;
  }
  /**
   * NotFoundError.
   * @example
   * ```ts
   * import { NotFoundError } from "vael:fs"; new NotFoundError("missing");
   * ```
   * @since 0.0.0-alpha.15
   */
  export class NotFoundError extends Error {
    readonly code: "VAEL_FS_NOT_FOUND";
  /**
   * Construct NotFoundError.
   * @example
   * ```ts
   * import { NotFoundError } from "vael:fs"; new NotFoundError("missing");
   * ```
   * @since 0.0.0-alpha.15
   */
    constructor(message: string, innerError?: Error);
  }
  /**
   * AlreadyExistsError.
   * @example
   * ```ts
   * import { AlreadyExistsError } from "vael:fs"; new AlreadyExistsError("exists");
   * ```
   * @since 0.0.0-alpha.15
   */
  export class AlreadyExistsError extends Error {
    readonly code: "VAEL_FS_ALREADY_EXISTS";
  /**
   * Construct AlreadyExistsError.
   * @example
   * ```ts
   * import { AlreadyExistsError } from "vael:fs"; new AlreadyExistsError("exists");
   * ```
   * @since 0.0.0-alpha.15
   */
    constructor(message: string, innerError?: Error);
  }
  /**
   * SubdirectoryMoveError.
   * @example
   * ```ts
   * import { SubdirectoryMoveError } from "vael:fs"; new SubdirectoryMoveError("src", "dest");
   * ```
   * @since 0.0.0-alpha.15
   */
  export class SubdirectoryMoveError extends Error {
    readonly code: "VAEL_FS_INVALID_ARGUMENT";
  /**
   * Construct SubdirectoryMoveError.
   * @example
   * ```ts
   * import { SubdirectoryMoveError } from "vael:fs"; new SubdirectoryMoveError("src", "dest");
   * ```
   * @since 0.0.0-alpha.15
   */
    constructor(src: string | URL, dest: string | URL);
  }
  /**
   * WalkError.
   * @example
   * ```ts
   * import { WalkError } from "vael:fs"; new WalkError(new Error(), ".");
   * ```
   * @since 0.0.0-alpha.15
   */
  export class WalkError extends Error {
    readonly code: FsErrorCode;
    readonly root: string;
  /**
   * Construct WalkError.
   * @example
   * ```ts
   * import { WalkError } from "vael:fs"; new WalkError(new Error(), ".");
   * ```
   * @since 0.0.0-alpha.15
   */
    constructor(cause: unknown, root: string);
  }
  /**
   * chmod.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { chmod } from "vael:fs"; void chmod;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function chmod(path: string | URL, mode: number): Promise<void>;
  /**
   * chmodSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { chmodSync } from "vael:fs"; void chmodSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function chmodSync(path: string | URL, mode: number): void;
  /**
   * chown.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { chown } from "vael:fs"; void chown;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function chown(path: string | URL, uid: number | null, gid: number | null): Promise<void>;
  /**
   * chownSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { chownSync } from "vael:fs"; void chownSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function chownSync(path: string | URL, uid: number | null, gid: number | null): void;
  /**
   * copy.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { copy } from "vael:fs"; void copy;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function copy(src: string | URL, dest: string | URL, options?: CopyOptions): Promise<void>;
  /**
   * copyFile. Unlike upstream, overwrite defaults to false (VAEL_FS_ALREADY_EXISTS).
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { copyFile } from "vael:fs"; void copyFile;
   * ```
   * @since 0.0.0-alpha.0
   */
  export function copyFile(from: string | URL, to: string | URL, options?: CopyFileOptions): Promise<void>;
  /**
   * copyFileSync. Unlike upstream, overwrite defaults to false (VAEL_FS_ALREADY_EXISTS).
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { copyFileSync } from "vael:fs"; void copyFileSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function copyFileSync(from: string | URL, to: string | URL, options?: CopyFileOptions): void;
  /**
   * copySync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { copySync } from "vael:fs"; void copySync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function copySync(src: string | URL, dest: string | URL, options?: CopyOptions): void;
  /**
   * create.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { create } from "vael:fs"; void create;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function create(path: string | URL): Promise<FsFile>;
  /**
   * createSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { createSync } from "vael:fs"; void createSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function createSync(path: string | URL): FsFile;
  /**
   * cwd.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { cwd } from "vael:fs"; void cwd;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function cwd(): string;
  /**
   * emptyDir.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { emptyDir } from "vael:fs"; void emptyDir;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function emptyDir(dir: string | URL): Promise<void>;
  /**
   * emptyDirSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { emptyDirSync } from "vael:fs"; void emptyDirSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function emptyDirSync(dir: string | URL): void;
  /**
   * ensureDir.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { ensureDir } from "vael:fs"; void ensureDir;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function ensureDir(dir: string | URL): Promise<void>;
  /**
   * ensureDirSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { ensureDirSync } from "vael:fs"; void ensureDirSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function ensureDirSync(dir: string | URL): void;
  /**
   * ensureFile.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { ensureFile } from "vael:fs"; void ensureFile;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function ensureFile(path: string | URL): Promise<void>;
  /**
   * ensureFileSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { ensureFileSync } from "vael:fs"; void ensureFileSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function ensureFileSync(path: string | URL): void;
  /**
   * ensureLink.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { ensureLink } from "vael:fs"; void ensureLink;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function ensureLink(src: string | URL, dest: string | URL): Promise<void>;
  /**
   * ensureLinkSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { ensureLinkSync } from "vael:fs"; void ensureLinkSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function ensureLinkSync(src: string | URL, dest: string | URL): void;
  /**
   * ensureSymlink.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { ensureSymlink } from "vael:fs"; void ensureSymlink;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function ensureSymlink(target: string | URL, linkName: string | URL): Promise<void>;
  /**
   * ensureSymlinkSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { ensureSymlinkSync } from "vael:fs"; void ensureSymlinkSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function ensureSymlinkSync(target: string | URL, linkName: string | URL): void;
  /**
   * expandGlob.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { expandGlob } from "vael:fs"; void expandGlob;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function expandGlob(glob: string | URL, options?: ExpandGlobOptions): AsyncIterableIterator<WalkEntry>;
  /**
   * expandGlobSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { expandGlobSync } from "vael:fs"; void expandGlobSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function expandGlobSync(glob: string | URL, options?: ExpandGlobOptions): IterableIterator<WalkEntry>;
  /**
   * gid.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { gid } from "vael:fs"; void gid;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function gid(): number | null;
  /**
   * isAlreadyExistsError.
   * @example
   * ```ts
   * import { isAlreadyExistsError } from "vael:fs"; void isAlreadyExistsError;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function isAlreadyExistsError(error: unknown): boolean;
  /**
   * isNotFoundError.
   * @example
   * ```ts
   * import { isNotFoundError } from "vael:fs"; void isNotFoundError;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function isNotFoundError(error: unknown): boolean;
  /**
   * isPermissionDeniedError.
   * @example
   * ```ts
   * import { isPermissionDeniedError } from "vael:fs"; void isPermissionDeniedError;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function isPermissionDeniedError(error: unknown): boolean;
  /**
   * isdir. Only missing and not-a-directory errors are suppressed; other errors propagate.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { isdir } from "vael:fs"; void isdir;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function isdir(path: string | URL): Promise<boolean>;
  /**
   * isdirSync. Only missing and not-a-directory errors are suppressed; other errors propagate.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { isdirSync } from "vael:fs"; void isdirSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function isdirSync(path: string | URL): boolean;
  /**
   * isfile. Only missing and not-a-directory errors are suppressed; other errors propagate.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { isfile } from "vael:fs"; void isfile;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function isfile(path: string | URL): Promise<boolean>;
  /**
   * isfileSync. Only missing and not-a-directory errors are suppressed; other errors propagate.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { isfileSync } from "vael:fs"; void isfileSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function isfileSync(path: string | URL): boolean;
  /**
   * link.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { link } from "vael:fs"; void link;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function link(oldpath: string | URL, newpath: string | URL): Promise<void>;
  /**
   * linkSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { linkSync } from "vael:fs"; void linkSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function linkSync(oldpath: string | URL, newpath: string | URL): void;
  /**
   * lstat.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { lstat } from "vael:fs"; void lstat;
   * ```
   * @since 0.0.0-alpha.0
   */
  export function lstat(path: string | URL): Promise<FileInfo>;
  /**
   * lstatSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { lstatSync } from "vael:fs"; void lstatSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function lstatSync(path: string | URL): FileInfo;
  /**
   * mkdir.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { mkdir } from "vael:fs"; void mkdir;
   * ```
   * @since 0.0.0-alpha.0
   */
  export function mkdir(path: string | URL, options?: MkdirOptions): Promise<void>;
  /**
   * mkdirSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { mkdirSync } from "vael:fs"; void mkdirSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function mkdirSync(path: string | URL, options?: MkdirOptions): void;
  /**
   * mkdtemp.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { mkdtemp } from "vael:fs"; void mkdtemp;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function mkdtemp(options?: MakeTempOptions): Promise<string>;
  /**
   * mkdtempSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { mkdtempSync } from "vael:fs"; void mkdtempSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function mkdtempSync(options?: MakeTempOptions): string;
  /**
   * mktemp.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { mktemp } from "vael:fs"; void mktemp;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function mktemp(options?: MakeTempOptions): Promise<string>;
  /**
   * mktempSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { mktempSync } from "vael:fs"; void mktempSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function mktempSync(options?: MakeTempOptions): string;
  /**
   * move.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { move } from "vael:fs"; void move;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function move(src: string | URL, dest: string | URL, options?: MoveOptions): Promise<void>;
  /**
   * moveSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { moveSync } from "vael:fs"; void moveSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function moveSync(src: string | URL, dest: string | URL, options?: MoveOptions): void;
  /**
   * open.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { open } from "vael:fs"; void open;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function open(path: string | URL, options?: OpenOptions): Promise<FsFile>;
  /**
   * openSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { openSync } from "vael:fs"; void openSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function openSync(path: string | URL, options?: OpenOptions): FsFile;
  /**
   * readFile.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { readFile } from "vael:fs"; void readFile;
   * ```
   * @since 0.0.0-alpha.0
   */
  export function readFile(path: string | URL, options?: ReadFileOptions): Promise<Uint8Array>;
  /**
   * readFileSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { readFileSync } from "vael:fs"; void readFileSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function readFileSync(path: string | URL, options?: ReadFileOptions): Uint8Array;
  /**
   * readTextFile. Decodes strict UTF-8; invalid bytes cause VAEL_FS_INVALID_UTF8.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { readTextFile } from "vael:fs"; void readTextFile;
   * ```
   * @since 0.0.0-alpha.0
   */
  export function readTextFile(path: string | URL, options?: ReadFileOptions): Promise<string>;
  /**
   * readTextFileSync. Decodes strict UTF-8; invalid bytes cause VAEL_FS_INVALID_UTF8.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { readTextFileSync } from "vael:fs"; void readTextFileSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function readTextFileSync(path: string | URL, options?: ReadFileOptions): string;
  /**
   * readdir.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { readdir } from "vael:fs"; void readdir;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function readdir(path: string | URL): AsyncIterable<DirEntry>;
  /**
   * readdirSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { readdirSync } from "vael:fs"; void readdirSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function readdirSync(path: string | URL): Iterable<DirEntry>;
  /**
   * readlink.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { readlink } from "vael:fs"; void readlink;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function readlink(path: string | URL): Promise<string>;
  /**
   * readlinkSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { readlinkSync } from "vael:fs"; void readlinkSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function readlinkSync(path: string | URL): string;
  /**
   * realpath.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { realpath } from "vael:fs"; void realpath;
   * ```
   * @since 0.0.0-alpha.0
   */
  export function realpath(path: string | URL): Promise<string>;
  /**
   * realpathSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { realpathSync } from "vael:fs"; void realpathSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function realpathSync(path: string | URL): string;
  /**
   * rename.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { rename } from "vael:fs"; void rename;
   * ```
   * @since 0.0.0-alpha.0
   */
  export function rename(oldPath: string | URL, newPath: string | URL): Promise<void>;
  /**
   * renameSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { renameSync } from "vael:fs"; void renameSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function renameSync(oldPath: string | URL, newPath: string | URL): void;
  /**
   * rm.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { rm } from "vael:fs"; void rm;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function rm(path: string | URL, options?: RemoveOptions): Promise<void>;
  /**
   * rmSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { rmSync } from "vael:fs"; void rmSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function rmSync(path: string | URL, options?: RemoveOptions): void;
  /**
   * stat.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { stat } from "vael:fs"; void stat;
   * ```
   * @since 0.0.0-alpha.0
   */
  export function stat(path: string | URL): Promise<FileInfo>;
  /**
   * statSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { statSync } from "vael:fs"; void statSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function statSync(path: string | URL): FileInfo;
  /**
   * symlink.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { symlink } from "vael:fs"; void symlink;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function symlink(target: string | URL, path: string | URL, options?: SymlinkOptions): Promise<void>;
  /**
   * symlinkSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { symlinkSync } from "vael:fs"; void symlinkSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function symlinkSync(target: string | URL, path: string | URL, options?: SymlinkOptions): void;
  /**
   * truncate.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { truncate } from "vael:fs"; void truncate;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function truncate(path: string | URL, len?: number): Promise<void>;
  /**
   * truncateSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { truncateSync } from "vael:fs"; void truncateSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function truncateSync(path: string | URL, len?: number): void;
  /**
   * uid.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { uid } from "vael:fs"; void uid;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function uid(): number | null;
  /**
   * umask.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { umask } from "vael:fs"; void umask;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function umask(mask?: number): number;
  /**
   * utime.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { utime } from "vael:fs"; void utime;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function utime(path: string | URL, atime: number | Date, mtime: number | Date): Promise<void>;
  /**
   * utimeSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { utimeSync } from "vael:fs"; void utimeSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function utimeSync(path: string | URL, atime: number | Date, mtime: number | Date): void;
  /**
   * walk.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { walk } from "vael:fs"; void walk;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function walk(root: string | URL, options?: WalkOptions): AsyncIterableIterator<WalkEntry>;
  /**
   * walkSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { walkSync } from "vael:fs"; void walkSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function walkSync(root: string | URL, options?: WalkOptions): IterableIterator<WalkEntry>;
  /**
   * writeFile.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { writeFile } from "vael:fs"; void writeFile;
   * ```
   * @since 0.0.0-alpha.0
   */
  export function writeFile(path: string | URL, data: Uint8Array | ReadableStream<Uint8Array>, options?: WriteFileOptions): Promise<void>;
  /**
   * writeFileAtomic.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { writeFileAtomic } from "vael:fs"; void writeFileAtomic;
   * ```
   * @since 0.0.0-alpha.0
   */
  export function writeFileAtomic(path: string | URL, data: Uint8Array | string, options?: AtomicWriteOptions): Promise<void>;
  /**
   * writeFileAtomicSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { writeFileAtomicSync } from "vael:fs"; void writeFileAtomicSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function writeFileAtomicSync(path: string | URL, data: Uint8Array | string, options?: AtomicWriteOptions): void;
  /**
   * writeFileSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { writeFileSync } from "vael:fs"; void writeFileSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function writeFileSync(path: string | URL, data: Uint8Array, options?: WriteFileOptions): void;
  /**
   * writeTextFile.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { writeTextFile } from "vael:fs"; void writeTextFile;
   * ```
   * @since 0.0.0-alpha.0
   */
  export function writeTextFile(path: string | URL, data: string | ReadableStream<string>, options?: WriteFileOptions): Promise<void>;
  /**
   * writeTextFileSync.
   * @throws {TypeError} Invalid argument type or shape.
   * @throws {RangeError} Numeric argument out of range.
   * @throws {Error} Filesystem failures carry a `VAEL_FS_*` code.
   * @example
   * ```ts
   * import { writeTextFileSync } from "vael:fs"; void writeTextFileSync;
   * ```
   * @since 0.0.0-alpha.15
   */
  export function writeTextFileSync(path: string | URL, data: string, options?: WriteFileOptions): void;
}
