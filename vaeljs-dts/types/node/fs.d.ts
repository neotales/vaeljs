/**
 * Node-compatible synchronous, callback-based, and promise-based filesystem operations.
 *
 * Available in both `vjs` and native `vjs-lite` runtimes (including
 * `promises` and `node:fs/promises`; not available on `wasm32`). Enabled by
 * default unless `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
 *
 * mkdirSync("/tmp/vael-fs-demo", { recursive: true });
 * writeFileSync("/tmp/vael-fs-demo/hello.txt", "hello vaeljs", "utf8");
 * console.log(readFileSync("/tmp/vael-fs-demo/hello.txt", "utf8"));
 * rmSync("/tmp/vael-fs-demo", { recursive: true, force: true });
 * ```
 *
 * @since 0.0.0-alpha.0
 */
declare module "node:fs" {
  import type { Buffer } from "node:buffer";
  /**
   * Supported text encodings for filesystem string operations.
   *
   * @since 0.0.0-alpha.0
   */
  export type TextEncoding = "utf8" | "utf-8" | "hex" | "base64" | "base64url" | "latin1" | "ascii";
  /**
   * Filesystem path string, UTF-8 `Uint8Array` / `Buffer`, or `file://` URL-like object.
   *
   * `Buffer` from `node:buffer` is a `Uint8Array` subclass and is accepted.
   * `SharedArrayBuffer` views and non-`Uint8Array` typed-array views throw
   * `TypeError` with `code` `"ERR_INVALID_ARG_TYPE"`. A `Uint8Array` / `Buffer`
   * that is not valid UTF-8, or that contains a NUL byte, throws `TypeError`
   * with `code` `"ERR_INVALID_ARG_VALUE"`. Empty paths and string paths
   * containing a NUL byte throw `Error` with `code` `"EINVAL"`.
   *
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   *
   * @since 0.0.0-alpha.0
   */
  export type PathInput = string | Uint8Array | { readonly href: string; readonly protocol: string };
  /**
   * Alias of {@link PathInput}. Accepts a string, `Uint8Array` / `Buffer`, or `file://` URL.
   *
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   *
   * @since 0.0.0-alpha.12
   */
  export type PathLike = PathInput;
  /**
   * Timestamp accepted by `utimes` / `utimesSync`: a `Date`, a finite Unix-seconds
   * number (fractional seconds allowed), or a numeric string.
   *
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   *
   * @since 0.0.0-alpha.12
   */
  export type TimeLike = Date | number | string;
  /**
   * Node-style callback invoked with an error or a result.
   *
   * @since 0.0.0-alpha.12
   */
  export type FsCallback<T = undefined> = (err: Error | null, result?: T) => void;


  /** Options for `stat*`/`fstat*` (NFS-20). */
  export interface StatOptions {
    /** Return `BigIntStats` with `bigint` fields when true. */
    bigint?: boolean;
    /** Return `undefined` instead of throwing when the entry is missing (default true). */
    throwIfNoEntry?: boolean;
  }

  /** `Stats` variant with `bigint` numeric fields (`{ bigint: true }`). */
  export interface BigIntStats {
    readonly dev: bigint;
    readonly mode: bigint;
    readonly nlink: bigint;
    readonly uid: bigint;
    readonly gid: bigint;
    readonly rdev: bigint;
    readonly blksize: bigint;
    readonly ino: bigint;
    readonly size: bigint;
    readonly blocks: bigint;
    readonly atimeMs: bigint;
    readonly mtimeMs: bigint;
    readonly ctimeMs: bigint;
    readonly birthtimeMs: bigint;
    readonly atimeNs: bigint;
    readonly mtimeNs: bigint;
    readonly ctimeNs: bigint;
    readonly birthtimeNs: bigint;
    readonly atime: Date;
    readonly mtime: Date;
    readonly ctime: Date;
    readonly birthtime: Date;
    /**
     * Return whether the entry is a isFile entry.
     * @example
     * ```ts
     * import { statSync } from "node:fs";
     * console.log(statSync("/tmp", { bigint: true }).isFile());
     * ```
     */
    isFile(): boolean;
    /**
     * Return whether the entry is a isDirectory entry.
     * @example
     * ```ts
     * import { statSync } from "node:fs";
     * console.log(statSync("/tmp", { bigint: true }).isFile());
     * ```
     */
    isDirectory(): boolean;
    /**
     * Return whether the entry is a isSymbolicLink entry.
     * @example
     * ```ts
     * import { statSync } from "node:fs";
     * console.log(statSync("/tmp", { bigint: true }).isFile());
     * ```
     */
    isSymbolicLink(): boolean;
    /**
     * Return whether the entry is a isFIFO entry.
     * @example
     * ```ts
     * import { statSync } from "node:fs";
     * console.log(statSync("/tmp", { bigint: true }).isFile());
     * ```
     */
    isFIFO(): boolean;
    /**
     * Return whether the entry is a isSocket entry.
     * @example
     * ```ts
     * import { statSync } from "node:fs";
     * console.log(statSync("/tmp", { bigint: true }).isFile());
     * ```
     */
    isSocket(): boolean;
    /**
     * Return whether the entry is a isBlockDevice entry.
     * @example
     * ```ts
     * import { statSync } from "node:fs";
     * console.log(statSync("/tmp", { bigint: true }).isFile());
     * ```
     */
    isBlockDevice(): boolean;
    /**
     * Return whether the entry is a isCharacterDevice entry.
     * @example
     * ```ts
     * import { statSync } from "node:fs";
     * console.log(statSync("/tmp", { bigint: true }).isFile());
     * ```
     */
    isCharacterDevice(): boolean;
  }

  /** Filesystem statistics returned by `statfsSync`/`statfs`. */
  export interface StatFs {
    readonly type: number;
    readonly bsize: number;
    readonly frsize: number;
    readonly blocks: number;
    readonly bfree: number;
    readonly bavail: number;
    readonly files: number;
    readonly ffree: number;
  }

  /**
   * File write options. Mode applies only on Unix when a file is created and
   * is filtered by the process umask.
   * @since 0.0.0-alpha.16
   */
  /** Options for `readFile`/`readFileSync`. */
  export interface ReadFileOptions {
    encoding?: TextEncoding | null;
    flag?: string | number;
    mode?: number | string;
    signal?: AbortSignalLike;
  }

  export interface WriteFileOptions {
    /** Encoding for string data (default UTF-8). @since 0.0.0-alpha.16 */
    encoding?: TextEncoding | null;
    /** Creation mode as a number or octal string (default `0o666`). @since 0.0.0-alpha.16 */
    mode?: number | string;
    /** Open flag: string or numeric `fs.constants` bitmask (default `"w"`, or `"a"` for appendFile). */
    flag?: string | number;
    /** Aborts the operation when the signal fires. */
    signal?: AbortSignalLike;
  }

  /**
   * Directory creation options. Mode applies to each newly created directory.
   * Inherited options are ignored; own option reads can invoke getters or proxy traps.
   * @since 0.0.0-alpha.16
   */
  export interface MkdirOptions {
    /** Also create missing parents (default `false`). @since 0.0.0-alpha.16 */
    recursive?: boolean;
    /** Unix creation mode, filtered by the process umask (default `0o777`). @since 0.0.0-alpha.16 */
    mode?: number | string;
  }

  /**
   * File metadata returned by `statSync`, `lstatSync`, `stat`, and `lstat`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface Stats {
    /**
     * Size of the file in bytes.
     *
     * @since 0.0.0-alpha.0
     */
    readonly size: number;
    /**
     * POSIX file type and permissions bitmask.
     *
     * @since 0.0.0-alpha.2
     */
    readonly mode: number;
    /**
     * Owning user ID on Unix; `0` on Windows.
     *
     * @since 0.0.0-alpha.21
     */
    readonly uid: number;
    /**
     * Owning group ID on Unix; `0` on Windows.
     *
     * @since 0.0.0-alpha.21
     */
    readonly gid: number;
    /**
     * Device identifier; `0` when unavailable.
     *
     * @since 0.0.0-alpha.21
     */
    readonly dev: number;
    /**
     * Inode number on Unix; `0` on Windows.
     *
     * @since 0.0.0-alpha.21
     */
    readonly ino: number;
    /**
     * Hard-link count on Unix; `0` on Windows.
     *
     * @since 0.0.0-alpha.21
     */
    readonly nlink: number;
    /**
     * Device-special ID on Unix; `0` on Windows.
     *
     * @since 0.0.0-alpha.21
     */
    readonly rdev: number;
    /**
     * Preferred block size on Unix; `0` on Windows.
     *
     * @since 0.0.0-alpha.21
     */
    readonly blksize: number;
    /**
     * Allocated block count on Unix; `0` on Windows.
     *
     * @since 0.0.0-alpha.21
     */
    readonly blocks: number;
    /**
     * Last access timestamp in milliseconds since the Unix epoch.
     *
     * @since 0.0.0-alpha.2
     */
    readonly atimeMs: number;
    /**
     * Last access timestamp as a `Date` instance.
     *
     * @since 0.0.0-alpha.2
     */
    readonly atime: Date;
    /**
     * Last modification timestamp in milliseconds since the Unix epoch.
     *
     * @since 0.0.0-alpha.0
     */
    readonly mtimeMs: number;
    /**
     * Last modification timestamp as a `Date` instance.
     *
     * @since 0.0.0-alpha.0
     */
    readonly mtime: Date;
    /**
     * Last status change timestamp in milliseconds since the Unix epoch.
     *
     * @since 0.0.0-alpha.2
     */
    readonly ctimeMs: number;
    /**
     * Last status change timestamp as a `Date` instance.
     *
     * @since 0.0.0-alpha.2
     */
    readonly ctime: Date;
    /**
     * File creation (birthtime) timestamp in milliseconds since the Unix epoch.
     *
     * @since 0.0.0-alpha.2
     */
    readonly birthtimeMs: number;
    /**
     * File creation (birthtime) timestamp as a `Date` instance.
     *
     * @since 0.0.0-alpha.2
     */
    readonly birthtime: Date;
    /**
     * Return `true` if the entry is a regular file.
     *
     * @returns `true` for a regular file, otherwise `false`.
     * @example
     * ```ts
     * import { statSync } from "node:fs";
     *
     * console.log(statSync("/etc/hosts").isFile());
     * ```
     * @since 0.0.0-alpha.0
     */
    isFile(): boolean;
    /**
     * Return `true` if the entry is a directory.
     *
     * @returns `true` for a directory, otherwise `false`.
     * @example
     * ```ts
     * import { statSync } from "node:fs";
     *
     * console.log(statSync("/tmp").isDirectory()); // true
     * ```
     * @since 0.0.0-alpha.0
     */
    isDirectory(): boolean;
    /**
     * Return `true` if the entry is a symbolic link.
     *
     * @returns `true` for a symbolic link, otherwise `false`.
     * @example
     * ```ts
     * import { lstatSync } from "node:fs";
     *
     * console.log(lstatSync("/tmp").isSymbolicLink());
     * ```
     * @since 0.0.0-alpha.0
     */
    isSymbolicLink(): boolean;
    /**
     * Return `true` if the entry is a FIFO (named pipe).
     *
     * @returns `true` for a FIFO, otherwise `false`.
     * @example
     * ```ts
     * import { statSync } from "node:fs";
     *
     * console.log(statSync("/tmp").isFIFO()); // false
     * ```
     * @since 0.0.0-alpha.2
     */
    isFIFO(): boolean;
    /**
     * Return `true` if the entry is a socket.
     *
     * @returns `true` for a socket, otherwise `false`.
     * @example
     * ```ts
     * import { statSync } from "node:fs";
     *
     * console.log(statSync("/tmp").isSocket()); // false
     * ```
     * @since 0.0.0-alpha.2
     */
    isSocket(): boolean;
    /**
     * Return `true` if the entry is a block device.
     *
     * @returns `true` for a block device, otherwise `false`.
     * @example
     * ```ts
     * import { statSync } from "node:fs";
     *
     * console.log(statSync("/tmp").isBlockDevice()); // false
     * ```
     * @since 0.0.0-alpha.2
     */
    isBlockDevice(): boolean;
    /**
     * Return `true` if the entry is a character device.
     *
     * @returns `true` for a character device, otherwise `false`.
     * @example
     * ```ts
     * import { statSync } from "node:fs";
     *
     * console.log(statSync("/dev/null").isCharacterDevice());
     * ```
     * @since 0.0.0-alpha.2
     */
    isCharacterDevice(): boolean;
  }

  /**
   * Directory entry returned by `readdirSync` / `readdir` with `withFileTypes: true`.
   *
   * @since 0.0.0-alpha.0
   */
  export class Dirent {
    /**
     * Construct a directory entry. User code normally receives these from `readdir`.
     *
     * @example
     * ```ts
     * import { Dirent, readdirSync } from "node:fs";
     *
     * class Named extends Dirent {}
     * console.log(readdirSync("/tmp", { withFileTypes: true })[0] instanceof Dirent);
     * ```
     */
    constructor();
    /**
     * Basename of this directory entry.
     *
     * Always the entry basename, never a relative path. With
     * `{ recursive: true, withFileTypes: true }`, the containing directory is
     * {@link Dirent.parentPath}. String-mode `{ recursive: true }` returns
     * relative paths instead of `Dirent` objects.
     *
     * @since 0.0.0-alpha.0
     */
    readonly name: string;
    /**
     * Path to the parent directory containing this entry.
     *
     * When `readdir` / `readdirSync` is called with `{ recursive: true, withFileTypes: true }`,
     * this is the directory that contains the entry (not the entry's relative path).
     * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
     *
     * @since 0.0.0-alpha.2
     */
    readonly parentPath: string;
    /**
     * Legacy alias of {@link Dirent.parentPath}, matching Node 22.
     *
     * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
     *
     * @since 0.0.0-alpha.12
     */
    readonly path: string;
    /**
     * Return `true` if the entry is a regular file.
     *
     * @returns `true` for a regular file, otherwise `false`.
     * @example
     * ```ts
     * import { readdirSync } from "node:fs";
     *
     * const files = readdirSync("/tmp", { withFileTypes: true }).filter((d) => d.isFile());
     * console.log(files.length);
     * ```
     * @since 0.0.0-alpha.0
     */
    isFile(): boolean;
    /**
     * Return `true` if the entry is a directory.
     *
     * @returns `true` for a directory, otherwise `false`.
     * @example
     * ```ts
     * import { readdirSync } from "node:fs";
     *
     * const dirs = readdirSync("/tmp", { withFileTypes: true }).filter((d) => d.isDirectory());
     * console.log(dirs.length);
     * ```
     * @since 0.0.0-alpha.0
     */
    isDirectory(): boolean;
    /**
     * Return `true` if the entry is a symbolic link.
     *
     * @returns `true` for a symbolic link, otherwise `false`.
     * @example
     * ```ts
     * import { readdirSync } from "node:fs";
     *
     * const links = readdirSync("/tmp", { withFileTypes: true }).filter((d) => d.isSymbolicLink());
     * console.log(links.length);
     * ```
     * @since 0.0.0-alpha.0
     */
    isSymbolicLink(): boolean;
  }

  /**
   * Filesystem access and copy mode constants.
   *
   * @since 0.0.0-alpha.0
   */
  export interface FsConstants {
    /**
     * Flag testing existence of the path (`0`).
     *
     * @since 0.0.0-alpha.0
     */
    readonly F_OK: number;
    /**
     * Flag testing read permission (`4`).
     *
     * @since 0.0.0-alpha.0
     */
    readonly R_OK: number;
    /**
     * Flag testing write permission (`2`).
     *
     * @since 0.0.0-alpha.0
     */
    readonly W_OK: number;
    /**
     * Flag testing execute permission (`1`).
     *
     * @since 0.0.0-alpha.0
     */
    readonly X_OK: number;
    /**
     * Copy flag failing if the destination file already exists (`1`).
     *
     * @since 0.0.0-alpha.0
     */
    readonly COPYFILE_EXCL: number;
    /**
     * Copy flag requesting copy-on-write reflink if supported (`2`).
     *
     * @since 0.0.0-alpha.0
     */
    readonly COPYFILE_FICLONE: number;
    /**
     * Copy flag requiring copy-on-write reflink (`4`).
     *
     * @since 0.0.0-alpha.0
     */
    readonly COPYFILE_FICLONE_FORCE: number;    readonly UV_FS_SYMLINK_DIR: number;
    readonly UV_FS_SYMLINK_JUNCTION: number;
    readonly O_RDONLY: number;
    readonly O_WRONLY: number;
    readonly O_RDWR: number;
    readonly UV_DIRENT_UNKNOWN: number;
    readonly UV_DIRENT_FILE: number;
    readonly UV_DIRENT_DIR: number;
    readonly UV_DIRENT_LINK: number;
    readonly UV_DIRENT_FIFO: number;
    readonly UV_DIRENT_SOCKET: number;
    readonly UV_DIRENT_CHAR: number;
    readonly UV_DIRENT_BLOCK: number;
    readonly S_IFMT: number;
    readonly S_IFREG: number;
    readonly S_IFDIR: number;
    readonly S_IFCHR: number;
    readonly S_IFBLK: number;
    readonly S_IFIFO: number;
    readonly S_IFLNK: number;
    readonly S_IFSOCK: number;
    readonly O_CREAT: number;
    readonly O_EXCL: number;
    readonly UV_FS_O_FILEMAP: number;
    readonly UV_FS_O_TEMPORARY: number;
    readonly UV_FS_O_SHORT_LIVED: number;
    readonly UV_FS_O_SEQUENTIAL: number;
    readonly UV_FS_O_RANDOM: number;
    readonly O_NOCTTY: number;
    readonly O_TRUNC: number;
    readonly O_APPEND: number;
    readonly O_DIRECTORY: number;
    readonly O_NOATIME: number;
    readonly O_NOFOLLOW: number;
    readonly O_SYNC: number;
    readonly O_DSYNC: number;
    readonly O_DIRECT: number;
    readonly O_NONBLOCK: number;
    readonly S_IRWXU: number;
    readonly S_IRUSR: number;
    readonly S_IWUSR: number;
    readonly S_IXUSR: number;
    readonly S_IRWXG: number;
    readonly S_IRGRP: number;
    readonly S_IWGRP: number;
    readonly S_IXGRP: number;
    readonly S_IRWXO: number;
    readonly S_IROTH: number;
    readonly S_IWOTH: number;
    readonly S_IXOTH: number;
    readonly UV_FS_COPYFILE_EXCL: number;
    readonly UV_FS_COPYFILE_FICLONE: number;
    readonly UV_FS_COPYFILE_FICLONE_FORCE: number;

  }

  /**
   * Minimal abort-signal contract accepted by `watch()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AbortSignalLike {
    /** Whether the signal has already been aborted. @since 0.0.0-alpha.2 */
    readonly aborted: boolean;
    /** Optional abort reason value. @since 0.0.0-alpha.2 */
    readonly reason?: unknown;
    /**
     * Register an `"abort"` listener.
     *
     * @param type Event type (`"abort"`).
     * @param listener Callback invoked on abort.
     * @param options Optional listener options.
     * @example
     * ```ts
     * import type { AbortSignalLike } from "node:fs";
     *
     * const ac = new AbortController();
     * const signal: AbortSignalLike = ac.signal;
     * signal.addEventListener("abort", () => console.log("aborted"), { once: true });
     * ```
     * @since 0.0.0-alpha.2
     */
    addEventListener(type: string, listener: (...args: any[]) => void, options?: { once?: boolean }): void;
    /**
     * Unregister an `"abort"` listener.
     *
     * @param type Event type (`"abort"`).
     * @param listener Callback to remove.
     * @example
     * ```ts
     * import type { AbortSignalLike } from "node:fs";
     *
     * const ac = new AbortController();
     * const signal: AbortSignalLike = ac.signal;
     * const onAbort = () => console.log("aborted");
     * signal.addEventListener("abort", onAbort);
     * signal.removeEventListener?.("abort", onAbort);
     * ```
     * @since 0.0.0-alpha.2
     */
    removeEventListener?(type: string, listener: (...args: any[]) => void): void;
  }

  /**
   * Options accepted by `readSync()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ReadSyncOptions {
    /** Byte offset within `buffer` to start writing (default `0`). @since 0.0.0-alpha.2 */
    offset?: number;
    /** Maximum number of bytes to read (default `buffer.byteLength - offset`). @since 0.0.0-alpha.2 */
    length?: number;
    /** File position to read from (`null` uses current file offset). @since 0.0.0-alpha.2 */
    position?: number | null;
  }

  /**
   * Options accepted by `cpSync()`, `cp()`, and `promises.cp()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface CpOptions {
    /** Dereference symbolic links during copy. @since 0.0.0-alpha.2 */
    dereference?: boolean;
    /** Throw `ERR_FS_CP_EEXIST` when `force` is `false` and target exists. @since 0.0.0-alpha.2 */
    errorOnExist?: boolean;
    /** Filter predicate `(src, dest) => boolean | Promise<boolean>`. @since 0.0.0-alpha.2 */
    filter?: (source: string, destination: string) => boolean | Promise<boolean>;
    /** Overwrite existing files (default `true`). @since 0.0.0-alpha.2 */
    force?: boolean;
    /** Copy directories recursively (default `false`). @since 0.0.0-alpha.2 */
    recursive?: boolean;
    /** Preserve file timestamps when `true`. @since 0.0.0-alpha.2 */
    preserveTimestamps?: boolean;
    /** Preserve symlink behavior without following links. @since 0.0.0-alpha.2 */
    verbatimSymlinks?: boolean;
  }

  /** Byte range and file position for a callback-based descriptor read. */
  export interface ReadOptions {
    /** Byte offset within the view (default `0`). */
    offset?: number;
    /** Maximum bytes to read (default `buffer.byteLength - offset`). */
    length?: number;
    /** `null`, `undefined`, or `-1` uses and advances the current file cursor. */
    position?: number | bigint | null;
  }

  /** Write a byte range from an existing view. Inherited options are ignored. */
  export interface WriteOptions {
    /** Byte offset within the view (default `0`). */
    offset?: number;
    /** Maximum bytes to write (default `buffer.byteLength - offset`). */
    length?: number;
    /** `null`, `undefined`, or `-1` uses and advances the current file cursor. */
    position?: number | null;
  }

  /** Transfer completion; I/O failure reports an error, zero bytes, and the original input. */
  export type TransferCallback<T> = (error: Error | null, bytes: number, buffer: T) => void;

  /** Overloads returned by `promisify(read)`. */
  export interface PromisifiedRead {
    /**
     * @example
     * ```ts
     * import { close, openSync, read } from "node:fs";
     * import { promisify } from "node:util";
     * const fd = openSync("note.txt", "r");
     * try { await promisify(read)(fd, new Uint8Array(8), 0, 8, 0n); } finally { close(fd); }
     * ```
     */
    <T extends ArrayBufferView>(fd: number, buffer: T, offset: number, length: number, position: number | bigint | null | undefined): Promise<{ bytesRead: number; buffer: T }>;
    /**
     * @example
     * ```ts
     * import { close, openSync, read } from "node:fs";
     * import { promisify } from "node:util";
     * const fd = openSync("note.txt", "r");
     * try { await promisify(read)(fd, new Uint8Array(8), { position: 1 }); } finally { close(fd); }
     * ```
     */
    <T extends ArrayBufferView>(fd: number, buffer: T, options?: ReadOptions | null): Promise<{ bytesRead: number; buffer: T }>;
    /**
     * @example
     * ```ts
     * import { close, openSync, read } from "node:fs";
     * import { promisify } from "node:util";
     * const fd = openSync("note.txt", "r");
     * try { await promisify(read)(fd, { buffer: new Uint8Array(8) }); } finally { close(fd); }
     * ```
     */
    <T extends ArrayBufferView>(fd: number, options: ReadOptions & { buffer: T }): Promise<{ bytesRead: number; buffer: T }>;
    /**
     * @example
     * ```ts
     * import { close, openSync, read } from "node:fs";
     * import { promisify } from "node:util";
     * const fd = openSync("note.txt", "r");
     * try { await promisify(read)(fd); } finally { close(fd); }
     * ```
     */
    (fd: number, options?: (ReadOptions & { buffer?: undefined }) | null): Promise<{ bytesRead: number; buffer: Buffer }>;
  }

  /** Overloads returned by `promisify(write)`. */
  export interface PromisifiedWrite {
    /**
     * @example
     * ```ts
     * import { close, openSync, write } from "node:fs";
     * import { promisify } from "node:util";
     * const fd = openSync("note.txt", "r+");
     * try { await promisify(write)(fd, Uint8Array.of(65), 0, 1, 0); } finally { close(fd); }
     * ```
     */
    <T extends ArrayBufferView>(fd: number, buffer: T, offset?: number, length?: number, position?: number | null): Promise<{ bytesWritten: number; buffer: T }>;
    /**
     * @example
     * ```ts
     * import { close, openSync, write } from "node:fs";
     * import { promisify } from "node:util";
     * const fd = openSync("note.txt", "r+");
     * try { await promisify(write)(fd, Uint8Array.of(65), { position: 0 }); } finally { close(fd); }
     * ```
     */
    <T extends ArrayBufferView>(fd: number, buffer: T, options: WriteOptions | null): Promise<{ bytesWritten: number; buffer: T }>;
    /**
     * @example
     * ```ts
     * import { close, openSync, write } from "node:fs";
     * import { promisify } from "node:util";
     * const fd = openSync("note.txt", "r+");
     * try { await promisify(write)(fd, "41", 0, "hex"); } finally { close(fd); }
     * ```
     */
    (fd: number, text: string, position?: number | null, encoding?: TextEncoding | null): Promise<{ bytesWritten: number; buffer: string }>;
  }

  /**
   * Options accepted by `createReadStream()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ReadStreamOptions {
    /** Open flags string (default `"r"`). @since 0.0.0-alpha.2 */
    flags?: string;
    /** Output string encoding (`null` for raw `Buffer`). @since 0.0.0-alpha.2 */
    encoding?: TextEncoding | null;
    /** Existing open file descriptor to wrap instead of opening `path`. @since 0.0.0-alpha.2 */
    fd?: number;
    /** File mode if creating a file (default `0o666`). @since 0.0.0-alpha.2 */
    mode?: number;
    /** Automatically close the file descriptor on end/error (default `true`). @since 0.0.0-alpha.2 */
    autoClose?: boolean;
    /** Emit `"close"` after stream destruction (default `true`). @since 0.0.0-alpha.2 */
    emitClose?: boolean;
    /** Starting byte offset in the file (inclusive). @since 0.0.0-alpha.2 */
    start?: number;
    /** Ending byte offset in the file (inclusive). @since 0.0.0-alpha.2 */
    end?: number;
    /** Internal read chunk size in bytes (default `65536`). @since 0.0.0-alpha.2 */
    highWaterMark?: number;
  }

  /**
   * Options accepted by `createWriteStream()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface WriteStreamOptions {
    /** Open flags string (default `"w"`). @since 0.0.0-alpha.2 */
    flags?: string;
    /** Default encoding for written strings (default `"utf8"`). @since 0.0.0-alpha.2 */
    encoding?: TextEncoding;
    /** Existing open file descriptor to wrap instead of opening `path`. @since 0.0.0-alpha.2 */
    fd?: number;
    /** POSIX file mode when creating a file (default `0o666`). @since 0.0.0-alpha.2 */
    mode?: number;
    /** Automatically close the file descriptor on finish/error (default `true`). @since 0.0.0-alpha.2 */
    autoClose?: boolean;
    /** Emit `"close"` after stream destruction (default `true`). @since 0.0.0-alpha.2 */
    emitClose?: boolean;
    /** Starting byte offset in the file. @since 0.0.0-alpha.2 */
    start?: number;
    /** Internal write buffer high-water mark in bytes. @since 0.0.0-alpha.2 */
    highWaterMark?: number;
    /** Flush file data to storage before closing. @since 0.0.0-alpha.2 */
    flush?: boolean;
  }

  /**
   * Readable file stream returned by `createReadStream()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ReadStream {
    /** Total bytes read from the file so far. @since 0.0.0-alpha.2 */
    readonly bytesRead: number;
    /** Path passed to `createReadStream()`. @since 0.0.0-alpha.2 */
    readonly path: string | Uint8Array;
    /** Whether the stream is currently waiting for the file to open. @since 0.0.0-alpha.2 */
    readonly pending: boolean;
    /**
     * Register a stream event listener.
     *
     * @example
     * ```ts
     * import { createReadStream } from "node:fs";
     *
     * const rs = createReadStream("/etc/hosts", "utf8");
     * rs.on("data", (chunk: string) => console.log(chunk.length));
     * ```
     * @since 0.0.0-alpha.2
     */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register a one-time stream event listener.
     *
     * @example
     * ```ts
     * import { createReadStream } from "node:fs";
     *
     * const rs = createReadStream("/etc/hosts");
     * rs.once("end", () => console.log("done"));
     * ```
     * @since 0.0.0-alpha.2
     */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove a stream event listener.
     *
     * @example
     * ```ts
     * import { createReadStream } from "node:fs";
     *
     * const rs = createReadStream("/etc/hosts");
     * const onData = () => {};
     * rs.on("data", onData).off("data", onData);
     * ```
     * @since 0.0.0-alpha.2
     */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Pause `"data"` events.
     *
     * @example
     * ```ts
     * import { createReadStream } from "node:fs";
     *
     * const rs = createReadStream("/etc/hosts");
     * rs.pause();
     * ```
     * @since 0.0.0-alpha.2
     */
    pause(): this;
    /**
     * Resume `"data"` events.
     *
     * @example
     * ```ts
     * import { createReadStream } from "node:fs";
     *
     * const rs = createReadStream("/etc/hosts");
     * rs.pause().resume();
     * ```
     * @since 0.0.0-alpha.2
     */
    resume(): this;
    /**
     * Pipe stream chunks into `destination`.
     *
     * @example
     * ```ts
     * import { createReadStream, createWriteStream } from "node:fs";
     *
     * createReadStream("/etc/hosts").pipe(createWriteStream("/tmp/vael-hosts-copy.txt"));
     * ```
     * @since 0.0.0-alpha.2
     */
    pipe<T extends { write(chunk: any, ...args: any[]): any; end(...args: any[]): any }>(
      destination: T,
      options?: { end?: boolean },
    ): T;
    /**
     * Close and destroy the stream.
     *
     * @example
     * ```ts
     * import { createReadStream } from "node:fs";
     *
     * const rs = createReadStream("/etc/hosts");
     * rs.close(() => console.log("closed"));
     * ```
     * @since 0.0.0-alpha.2
     */
    close(callback?: (err?: Error | null) => void): void;
    /**
     * Destroy the stream.
     *
     * @example
     * ```ts
     * import { createReadStream } from "node:fs";
     *
     * const rs = createReadStream("/etc/hosts");
     * rs.destroy();
     * ```
     * @since 0.0.0-alpha.2
     */
    destroy(error?: Error): this;
    /**
     * Iterate asynchronously over file chunks.
     *
     * @example
     * ```ts
     * import { createReadStream } from "node:fs";
     *
     * for await (const chunk of createReadStream("/etc/hosts", "utf8")) {
     *   console.log(String(chunk).length);
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncIterator](): AsyncIterableIterator<any>;
  }

  /**
   * Writable file stream returned by `createWriteStream()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface WriteStream {
    /** Total bytes written to the file so far. @since 0.0.0-alpha.2 */
    readonly bytesWritten: number;
    /** Path passed to `createWriteStream()`. @since 0.0.0-alpha.2 */
    readonly path: string | Uint8Array;
    /** Whether the stream is currently waiting for the file to open. @since 0.0.0-alpha.2 */
    readonly pending: boolean;
    /**
     * Register a stream event listener.
     *
     * @example
     * ```ts
     * import { createWriteStream } from "node:fs";
     *
     * const ws = createWriteStream("/tmp/vael-ws.txt");
     * ws.on("finish", () => console.log("finished"));
     * ws.end("done\n");
     * ```
     * @since 0.0.0-alpha.2
     */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register a one-time stream event listener.
     *
     * @example
     * ```ts
     * import { createWriteStream } from "node:fs";
     *
     * const ws = createWriteStream("/tmp/vael-ws.txt");
     * ws.once("close", () => console.log("closed"));
     * ws.end();
     * ```
     * @since 0.0.0-alpha.2
     */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove a stream event listener.
     *
     * @example
     * ```ts
     * import { createWriteStream } from "node:fs";
     *
     * const ws = createWriteStream("/tmp/vael-ws.txt");
     * const onClose = () => {};
     * ws.on("close", onClose).off("close", onClose);
     * ws.end();
     * ```
     * @since 0.0.0-alpha.2
     */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Write a string or byte chunk to the file.
     *
     * @example
     * ```ts
     * import { createWriteStream } from "node:fs";
     *
     * const ws = createWriteStream("/tmp/vael-ws.txt");
     * ws.write(new Uint8Array([104, 105]));
     * ws.end();
     * ```
     * @example
     * ```ts
     * import { createWriteStream } from "node:fs";
     *
     * const ws = createWriteStream("/tmp/vael-ws.txt");
     * ws.write("hello\n", "utf8", () => ws.end());
     * ```
     * @since 0.0.0-alpha.2
     */
    write(chunk: string | Uint8Array | ArrayBufferView, callback?: (err?: Error | null) => void): boolean;
    /** Write a string chunk with explicit encoding to the file. @since 0.0.0-alpha.2 */
    write(chunk: string, encoding: TextEncoding, callback?: (err?: Error | null) => void): boolean;
    /**
     * Finish writing and close the file stream.
     *
     * @example
     * ```ts
     * import { createWriteStream } from "node:fs";
     *
     * const ws = createWriteStream("/tmp/vael-ws.txt");
     * ws.write("line\n");
     * ws.end(() => console.log(ws.bytesWritten));
     * ```
     * @example
     * ```ts
     * import { createWriteStream } from "node:fs";
     *
     * const ws = createWriteStream("/tmp/vael-ws.txt");
     * ws.end("final chunk\n", () => console.log("flushed"));
     * ```
     * @since 0.0.0-alpha.2
     */
    end(callback?: () => void): this;
    /** Write a final chunk and close the file stream. @since 0.0.0-alpha.2 */
    end(chunk: string | Uint8Array | ArrayBufferView, callback?: () => void): this;
    /**
     * Close and destroy the stream.
     *
     * @example
     * ```ts
     * import { createWriteStream } from "node:fs";
     *
     * const ws = createWriteStream("/tmp/vael-ws.txt");
     * ws.close(() => console.log("closed"));
     * ```
     * @since 0.0.0-alpha.2
     */
    close(callback?: (err?: Error | null) => void): void;
    /**
     * Destroy the stream.
     *
     * @example
     * ```ts
     * import { createWriteStream } from "node:fs";
     *
     * const ws = createWriteStream("/tmp/vael-ws.txt");
     * ws.destroy();
     * ```
     * @since 0.0.0-alpha.2
     */
    destroy(error?: Error): this;
  }

  /**
   * Options accepted by `watch()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface WatchOptions {
    /** Keep the event loop active while watching (default `true`). @since 0.0.0-alpha.2 */
    persistent?: boolean;
    /** Watch subdirectories recursively when `true`. @since 0.0.0-alpha.2 */
    recursive?: boolean;
    /** Character encoding for emitted `filename` strings. @since 0.0.0-alpha.2 */
    encoding?: TextEncoding | "buffer";
    /** Optional abort signal stopping the watcher. @since 0.0.0-alpha.2 */
    signal?: AbortSignalLike;
  }

  /**
   * Listener callback invoked by `fs.watch()`.
   *
   * @since 0.0.0-alpha.2
   */
  export type WatchListener = (eventType: "rename" | "change", filename: string | null) => void;

  /**
   * Watcher handle returned by `fs.watch()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface FSWatcher {
    /**
     * Register a watcher event listener (`"change"`, `"error"`, `"close"`).
     *
     * @example
     * ```ts
     * import { watch } from "node:fs";
     *
     * const watcher = watch("/tmp");
     * watcher.on("change", (ev, name) => console.log(ev, name));
     * watcher.close();
     * ```
     * @since 0.0.0-alpha.2
     */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register a one-time watcher event listener.
     *
     * @example
     * ```ts
     * import { watch } from "node:fs";
     *
     * const watcher = watch("/tmp");
     * watcher.once("close", () => console.log("watcher closed"));
     * watcher.close();
     * ```
     * @since 0.0.0-alpha.2
     */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove a watcher event listener.
     *
     * @example
     * ```ts
     * import { watch } from "node:fs";
     *
     * const watcher = watch("/tmp");
     * const onChange = () => {};
     * watcher.on("change", onChange).off("change", onChange);
     * watcher.close();
     * ```
     * @since 0.0.0-alpha.2
     */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Stop watching for filesystem changes.
     *
     * @example
     * ```ts
     * import { watch } from "node:fs";
     *
     * const watcher = watch("/tmp");
     * watcher.close();
     * ```
     * @since 0.0.0-alpha.2
     */
    close(): void;
    /**
     * Keep the event loop active while watching.
     *
     * @example
     * ```ts
     * import { watch } from "node:fs";
     *
     * const watcher = watch("/tmp").unref().ref();
     * watcher.close();
     * ```
     * @since 0.0.0-alpha.2
     */
    ref(): this;
    /**
     * Allow the event loop to exit while watching.
     *
     * @example
     * ```ts
     * import { watch } from "node:fs";
     *
     * const watcher = watch("/tmp").unref();
     * watcher.close();
     * ```
     * @since 0.0.0-alpha.2
     */
    unref(): this;
  }

  /**
   * Change event object yielded by `fs.promises.watch()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface FileChangeInfo {
    /** Filesystem change event kind (`"rename"` or `"change"`). @since 0.0.0-alpha.2 */
    eventType: "rename" | "change";
    /** Changed filename relative to the watched path, or `null`. @since 0.0.0-alpha.2 */
    filename: string | null;
  }

  /**
   * Promise-based open file descriptor wrapper returned by `promises.open()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface FileHandle {
    /** Underlying numeric file descriptor. @since 0.0.0-alpha.2 */
    readonly fd: number;
    /**
     * Read bytes from the file handle into `buffer`.
     *
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * await using fh = await promises.open("/etc/hosts", "r");
     * const buf = new Uint8Array(64);
     * const { bytesRead } = await fh.read(buf, 0, buf.length, 0);
     * console.log(bytesRead);
     * ```
     * @since 0.0.0-alpha.2
     */
    read<T extends ArrayBufferView>(
      buffer: T,
      offset?: number | null,
      length?: number | null,
      position?: number | null,
    ): Promise<{ bytesRead: number; buffer: T }>;
    /**
     * Write bytes from `buffer` to the file handle.
     *
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * await using fh = await promises.open("/tmp/vael-fh.bin", "w");
     * const { bytesWritten } = await fh.write(new Uint8Array([1, 2, 3]), 0, 3, 0);
     * console.log(bytesWritten); // 3
     * ```
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * await using fh = await promises.open("/tmp/vael-fh.txt", "w");
     * const { bytesWritten } = await fh.write("hello", 0, "utf8");
     * console.log(bytesWritten); // 5
     * ```
     * @since 0.0.0-alpha.2
     */
    write<T extends ArrayBufferView>(
      buffer: T,
      offset?: number | null,
      length?: number | null,
      position?: number | null,
    ): Promise<{ bytesWritten: number; buffer: T }>;
    /** Write string `data` to the file handle. @since 0.0.0-alpha.2 */
    write(
      data: string,
      position?: number | null,
      encoding?: TextEncoding,
    ): Promise<{ bytesWritten: number; buffer: string }>;
    /**
     * Read remaining contents of the handle as bytes.
     *
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * await using fh = await promises.open("/etc/hosts", "r");
     * console.log((await fh.readFile()).byteLength);
     * ```
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * await using fh = await promises.open("/etc/hosts", "r");
     * console.log((await fh.readFile("utf8")).length);
     * ```
     * @since 0.0.0-alpha.2
     */
    readFile(options?: ReadFileOptions | null): Promise<Uint8Array>;
    /** Read remaining contents of the handle as a decoded string. @since 0.0.0-alpha.2 */
    readFile(options: TextEncoding | ReadFileOptions): Promise<string>;
    /**
     * Write `data` to the file handle.
     *
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * await using fh = await promises.open("/tmp/vael-fh-out.txt", "w");
     * await fh.writeFile("content", "utf8");
     * ```
     * @since 0.0.0-alpha.2
     */
    writeFile(
      data: string | Uint8Array | ArrayBufferView,
      options?: TextEncoding | { encoding?: TextEncoding | null },
    ): Promise<void>;
    /**
     * Append `data` to the file handle.
     *
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * await using fh = await promises.open("/tmp/vael-fh-log.txt", "a");
     * await fh.appendFile("entry\n", "utf8");
     * ```
     * @since 0.0.0-alpha.2
     */
    appendFile(
      data: string | Uint8Array | ArrayBufferView,
      options?: TextEncoding | { encoding?: TextEncoding | null },
    ): Promise<void>;
    /**
     * Return `Stats` for the open file handle.
     *
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * await using fh = await promises.open("/etc/hosts", "r");
     * console.log((await fh.stat()).size);
     * ```
     * @since 0.0.0-alpha.2
     */
    stat(): Promise<Stats>;
    /**
     * Flush modified file data and metadata to disk.
     *
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * await using fh = await promises.open("/tmp/vael-fh-sync.txt", "w");
     * await fh.writeFile("saved", "utf8");
     * await fh.sync();
     * ```
     * @since 0.0.0-alpha.2
     */
    sync(): Promise<void>;
    /**
     * Flush modified file data (without metadata) to disk.
     *
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * await using fh = await promises.open("/tmp/vael-fh-dsync.txt", "w");
     * await fh.writeFile("saved", "utf8");
     * await fh.datasync();
     * ```
     * @since 0.0.0-alpha.2
     */
    datasync(): Promise<void>;
    /**
     * Truncate or extend the file to `len` bytes (default `0`).
     *
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * await using fh = await promises.open("/tmp/vael-fh-trunc.txt", "w+");
     * await fh.writeFile("abcdef", "utf8");
     * await fh.truncate(3);
     * ```
     * @since 0.0.0-alpha.2
     */
    truncate(len?: number): Promise<void>;
    /**
     * Change file permissions on the open handle.
     *
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * await using fh = await promises.open("/tmp/vael-fh-mode.txt", "w");
     * await fh.chmod(0o640);
     * ```
     * @since 0.0.0-alpha.2
     */
    chmod(mode: string | number): Promise<void>;
    /**
     * Close the file handle.
     *
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * const fh = await promises.open("/etc/hosts", "r");
     * await fh.close();
     * ```
     * @since 0.0.0-alpha.2
     */
    close(): Promise<void>;
    /**
     * Close the file handle automatically on `await using`.
     *
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * {
     *   await using fh = await promises.open("/etc/hosts", "r");
     *   console.log(fh.fd);
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * Promise-based filesystem API exposed as `fs.promises`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface FsPromises {
    /**
     * Asynchronously read the entire contents of `path` as bytes.
     *
     * @param path Filesystem path or `file://` URL.
     * @param options Optional object with `encoding: null | undefined` (or `null`).
     * @returns Promise resolving to a `Buffer` (`Uint8Array` subclass) with the file bytes.
     * @throws {TypeError} on invalid `path` or `options` types.
     * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EISDIR"`, `"EINVAL"`, `"ERR_FS_FILE_TOO_LARGE"`, or `"EIO"`.
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * const bytes = await promises.readFile("/etc/hosts");
     * console.log(bytes.byteLength);
     * ```
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * const text = await promises.readFile("/etc/hosts", "utf8");
     * console.log(text.length);
     * ```
     * @since 0.0.0-alpha.0
     */
    readFile(path: PathInput, options?: ReadFileOptions | null): Promise<Uint8Array>;
    /**
     * Asynchronously read the entire contents of `path` as an encoded string.
     *
     * @param path Filesystem path or `file://` URL.
     * @param options Encoding name or `{ encoding }` object.
     * @returns Promise resolving to the decoded string contents.
     * @throws {TypeError} on invalid argument types or unknown encoding (`ERR_UNKNOWN_ENCODING`).
     * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EISDIR"`, `"EINVAL"`, `"ERR_FS_FILE_TOO_LARGE"`, or `"EIO"`.
     * @since 0.0.0-alpha.0
     */
    readFile(path: PathInput, options: TextEncoding | ReadFileOptions): Promise<string>;
    /**
     * Asynchronously write `data` to `path`, replacing the file if it already exists.
     *
     * @param path Destination filesystem path or `file://` URL.
     * @param data String or byte view to write.
     * @param options Encoding for string `data` (default `"utf8"`) or options object.
     * @returns Promise resolving when the write completes.
     * @throws {TypeError} on invalid argument types or unknown encoding (`ERR_UNKNOWN_ENCODING`).
     * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EISDIR"`, `"EINVAL"`, or `"EIO"`.
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * await promises.writeFile("/tmp/vael-out.txt", "hello", "utf8");
     * ```
     * @since 0.0.0-alpha.0
     */
    writeFile(path: PathInput, data: string | Uint8Array | ArrayBufferView, options?: TextEncoding | WriteFileOptions): Promise<void>;
    /**
     * Asynchronously append `data` to `path`, creating the file if it does not exist.
     *
     * @param path Destination filesystem path or `file://` URL.
     * @param data String or byte view to append.
     * @param options Encoding for string `data` (default `"utf8"`) or options object.
     * @returns Promise resolving when the append completes.
     * @throws {TypeError} on invalid argument types or unknown encoding (`ERR_UNKNOWN_ENCODING`).
     * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EISDIR"`, `"EINVAL"`, or `"EIO"`.
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * await promises.appendFile("/tmp/vael-log.txt", "line\n", "utf8");
     * ```
     * @since 0.0.0-alpha.0
     */
    appendFile(path: PathInput, data: string | Uint8Array | ArrayBufferView, options?: TextEncoding | WriteFileOptions): Promise<void>;
    /**
     * Asynchronously return `Stats` for `path`, following symbolic links.
     *
     * @param path Filesystem path or `file://` URL.
     * @returns Promise resolving to `Stats` for the resolved target.
     * @throws {TypeError} when `path` has an invalid type.
     * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * const s = await promises.stat("/tmp");
     * console.log(s.isDirectory());
     * ```
     * @since 0.0.0-alpha.0
     */
    stat(path: PathInput): Promise<Stats>;
    /**
     * Asynchronously return `Stats` for `path`, without following symbolic links.
     *
     * @param path Filesystem path or `file://` URL.
     * @returns Promise resolving to `Stats` for the entry itself.
     * @throws {TypeError} when `path` has an invalid type.
     * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * const s = await promises.lstat("/tmp");
     * console.log(s.isSymbolicLink());
     * ```
     * @since 0.0.0-alpha.0
     */
    lstat(path: PathInput): Promise<Stats>;
    /**
     * Asynchronously read directory entry names.
     *
     * @param path Directory path or `file://` URL.
     * @param options Optional `{ withFileTypes?: false }`.
     * @returns Promise resolving to an array of entry name strings.
     * @throws {TypeError} when `path` has an invalid type.
     * @throws {Error} with `code` `"ENOENT"`, `"ENOTDIR"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * const names = await promises.readdir("/tmp");
     * console.log(names.length);
     * ```
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * const entries = await promises.readdir("/tmp", { withFileTypes: true });
     * console.log(entries.map((e) => e.name));
     * ```
     * @since 0.0.0-alpha.0
     */
    readdir(path: PathInput, options?: { withFileTypes?: false; recursive?: boolean }): Promise<string[]>;
    /**
     * Asynchronously read directory entries as `Dirent` objects.
     *
     * @param path Directory path or `file://` URL.
     * @param options `{ withFileTypes: true }`.
     * @returns Promise resolving to an array of `Dirent` entries.
     * @throws {TypeError} when `path` has an invalid type.
     * @throws {Error} with `code` `"ENOENT"`, `"ENOTDIR"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
     * @since 0.0.0-alpha.0
     */
    readdir(path: PathInput, options: { withFileTypes: true; recursive?: boolean }): Promise<Dirent[]>;
    /**
     * Asynchronously create a directory at `path`.
     *
     * @param path Directory path or `file://` URL.
     * @param options Set `recursive: true` to create missing parent directories and ignore existing directories.
     * @returns Promise resolving when the directory exists.
     * @throws {TypeError} when `path` has an invalid type.
     * @throws {Error} with `code` `"EEXIST"`, `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * await promises.mkdir("/tmp/vael-dir/sub", { recursive: true });
     * ```
     * @since 0.0.0-alpha.0
     */
    mkdir(path: PathInput, options?: number | string | MkdirOptions): Promise<void>;
    /**
     * Asynchronously remove files and directories at `path`.
     *
     * @param path Target path or `file://` URL.
     * @param options Set `recursive: true` to delete directories and `force: true` to ignore missing paths (`ENOENT`).
     * @returns Promise resolving when removal completes.
     * @throws {TypeError} when `path` has an invalid type.
     * @throws {Error} with `code` `"ENOENT"` (unless `force: true`), `"EISDIR"`, `"ENOTEMPTY"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * await promises.rm("/tmp/vael-dir", { recursive: true, force: true });
     * ```
     * @since 0.0.0-alpha.0
     */
    rm(path: PathInput, options?: { recursive?: boolean; force?: boolean }): Promise<void>;
    /**
     * Asynchronously remove a file or symbolic link at `path`.
     *
     * @param path File or symlink path or `file://` URL.
     * @returns Promise resolving when the entry is removed.
     * @throws {TypeError} when `path` has an invalid type.
     * @throws {Error} with `code` `"ENOENT"`, `"EISDIR"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * await promises.writeFile("/tmp/vael-del.txt", "bye");
     * await promises.unlink("/tmp/vael-del.txt");
     * ```
     * @since 0.0.0-alpha.0
     */
    unlink(path: PathInput): Promise<void>;
    /**
     * Asynchronously rename `oldPath` to `newPath`.
     *
     * @param oldPath Existing source path or `file://` URL.
     * @param newPath Destination path or `file://` URL.
     * @returns Promise resolving when the rename completes.
     * @throws {TypeError} when `oldPath` or `newPath` has an invalid type.
     * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * await promises.writeFile("/tmp/vael-a.txt", "data");
     * await promises.rename("/tmp/vael-a.txt", "/tmp/vael-b.txt");
     * ```
     * @since 0.0.0-alpha.0
     */
    rename(oldPath: PathInput, newPath: PathInput): Promise<void>;
    /**
     * Asynchronously copy `src` to `dest`.
     *
     * @param src Source file path or `file://` URL.
     * @param dest Destination file path or `file://` URL.
     * @param mode Optional bitmask (pass `constants.COPYFILE_EXCL` to fail with `EEXIST` if `dest` exists).
     * @returns Promise resolving when the copy completes.
     * @throws {TypeError} when `src` or `dest` has an invalid type.
     * @throws {Error} with `code` `"ENOENT"`, `"EEXIST"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
     * @example
     * ```ts
     * import { constants, promises } from "node:fs";
     *
     * await promises.writeFile("/tmp/vael-src.txt", "copy");
     * await promises.copyFile("/tmp/vael-src.txt", "/tmp/vael-dst.txt", constants.COPYFILE_EXCL);
     * ```
     * @since 0.0.0-alpha.0
     */
    copyFile(src: PathInput, dest: PathInput, mode?: number): Promise<void>;
    /**
     * Asynchronously compute the canonical pathname for `path`.
     *
     * @param path Path or `file://` URL to resolve.
     * @returns Promise resolving to the canonicalized path string.
     * @throws {TypeError} when `path` has an invalid type.
     * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * console.log(await promises.realpath("/tmp"));
     * ```
     * @since 0.0.0-alpha.0
     */
    realpath(path: PathInput): Promise<string>;
    /**
     * Asynchronously create a unique temporary directory starting with `prefix`.
     *
     * Appends 6 random alphanumeric characters to `prefix` and creates the
     * directory (mode `0o700` on Unix). The parent directory must already exist.
     *
     * @param prefix Path prefix for the new temporary directory.
     * @returns Promise resolving to the path of the created directory.
     * @throws {TypeError} when `prefix` is not a string.
     * @throws {Error} with `code` `"EINVAL"` (empty/NUL prefix), `"ENOENT"`, `"EACCES"`, or `"EIO"`.
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * const dir = await promises.mkdtemp("/tmp/vael-");
     * console.log(dir);
     * await promises.rm(dir, { recursive: true, force: true });
     * ```
     * @since 0.0.0-alpha.0
     */
    mkdtemp(prefix: string): Promise<string>;
    /**
     * Asynchronously open `path` and return a `FileHandle`.
     *
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * await using fh = await promises.open("/etc/hosts", "r");
     * console.log(fh.fd);
     * ```
     * @since 0.0.0-alpha.2
     */
    open(path: PathInput, flags?: string | number, mode?: string | number): Promise<FileHandle>;
    /**
     * Asynchronously test user permissions for `path`.
     *
     * @example
     * ```ts
     * import { constants, promises } from "node:fs";
     *
     * await promises.access("/etc/hosts", constants.R_OK);
     * ```
     * @since 0.0.0-alpha.2
     */
    access(path: PathInput, mode?: number): Promise<void>;
    /**
     * Asynchronously create a symbolic link at `path` pointing to `target`.
     *
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * await promises.symlink("/etc/hosts", "/tmp/vael-hosts-sym", "file");
     * ```
     * @since 0.0.0-alpha.2
     */
    symlink(target: PathInput, path: PathInput, type?: "dir" | "file" | "junction"): Promise<void>;
    /**
     * Asynchronously read the target of the symbolic link at `path`.
     *
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * console.log(await promises.readlink("/tmp/vael-hosts-sym"));
     * ```
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * const raw = await promises.readlink("/tmp/vael-hosts-sym", "buffer");
     * console.log(raw.byteLength);
     * ```
     * @since 0.0.0-alpha.2
     */
    readlink(path: PathInput, options?: TextEncoding | { encoding?: TextEncoding } | null): Promise<string>;
    /**
     * Asynchronously read the target of the symbolic link at `path` as bytes.
     *
     * @since 0.0.0-alpha.2
     */
    readlink(path: PathInput, options: "buffer" | { encoding: "buffer" }): Promise<Uint8Array>;
    /**
     * Asynchronously change the permissions of `path`.
     *
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * await promises.writeFile("/tmp/vael-run.sh", "#!/bin/sh\n");
     * await promises.chmod("/tmp/vael-run.sh", 0o755);
     * ```
     * @since 0.0.0-alpha.2
     */
    chmod(path: PathInput, mode: string | number): Promise<void>;
    /**
     * Asynchronously copy files or directories from `src` to `dest`.
     *
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * await promises.cp("/tmp/vael-src", "/tmp/vael-dst", { recursive: true });
     * ```
     * @since 0.0.0-alpha.2
     */
    cp(src: PathInput, dest: PathInput, options?: CpOptions): Promise<void>;
    /**
     * Asynchronously truncate (or extend) the file at `path` to `len` bytes.
     *
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * await promises.writeFile("/tmp/vael-trim.txt", "hello world");
     * await promises.truncate("/tmp/vael-trim.txt", 5);
     * ```
     * @since 0.0.0-alpha.2
     */
    truncate(path: PathInput, len?: number): Promise<void>;
    /**
     * Asynchronously watch `filename` for filesystem changes.
     *
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * const ac = new AbortController();
     * for await (const ev of promises.watch("/tmp", { signal: ac.signal })) {
     *   console.log(ev.eventType, ev.filename);
     *   ac.abort();
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    watch(filename: PathInput, options?: WatchOptions | TextEncoding): AsyncIterableIterator<FileChangeInfo>;
    /**
     * Filesystem access and copy mode constants.
     *
     * @since 0.0.0-alpha.0
     */
    readonly constants: FsConstants;
    /**
     * Change the access and modification times of `path`, following symbolic links.
     *
     * @param path File path, `Uint8Array` / `Buffer`, or `file://` URL.
     * @param atime Access time as a `Date`, Unix seconds, or numeric string.
     * @param mtime Modification time as a `Date`, Unix seconds, or numeric string.
     * @returns Promise resolving when the timestamps are updated.
     * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` for an invalid path or time type.
     * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` for `NaN` or non-finite times.
     * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
     * Directory timestamps may throw `"EACCES"` on Windows.
     * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
     * @example
     * ```ts
     * import { promises } from "node:fs";
     *
     * await promises.writeFile("/tmp/vael-utimes.txt", "t");
     * await promises.utimes("/tmp/vael-utimes.txt", new Date(), new Date());
     * ```
     * @since 0.0.0-alpha.12
     */
    utimes(path: PathInput, atime: TimeLike, mtime: TimeLike): Promise<void>;
  }

  /**
   * Synchronously read the entire contents of `path` as bytes.
   *
   * @param path Filesystem path or `file://` URL.
   * @param options Optional object with `encoding: null | undefined` (or `null`).
   * @returns `Buffer` (`Uint8Array` subclass) containing the file bytes.
   * @throws {TypeError} on invalid `path` or `options` types.
   * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EISDIR"`, `"EINVAL"`, `"ERR_FS_FILE_TOO_LARGE"`, or `"EIO"`.
   * @example
   * ```ts
   * import { readFileSync } from "node:fs";
   *
   * const raw = readFileSync("/etc/hosts");
   * console.log(raw.byteLength);
   * ```
   * @example
   * ```ts
   * import { readFileSync } from "node:fs";
   *
   * const text = readFileSync("/etc/hosts", "utf8");
   * console.log(text.length);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function readFileSync(path: PathInput, options?: ReadFileOptions | null): Uint8Array;
  /**
   * Synchronously read the entire contents of `path` as an encoded string.
   *
   * @param path Filesystem path or `file://` URL.
   * @param options Encoding name or `{ encoding }` object.
   * @returns Decoded string contents of the file.
   * @throws {TypeError} on invalid argument types or unknown encoding (`ERR_UNKNOWN_ENCODING`).
   * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EISDIR"`, `"EINVAL"`, `"ERR_FS_FILE_TOO_LARGE"`, or `"EIO"`.
   * @since 0.0.0-alpha.0
   */
  export function readFileSync(path: PathInput, options: TextEncoding | ReadFileOptions): string;
  /**
   * Synchronously write `data` to `path`, replacing the file if it already exists.
   *
   * @param path Destination filesystem path or `file://` URL.
   * @param data String or byte view to write.
   * @param options Encoding for string `data` (default `"utf8"`) or options object.
   * @throws {TypeError} on invalid argument types or unknown encoding (`ERR_UNKNOWN_ENCODING`).
   * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EISDIR"`, `"EINVAL"`, or `"EIO"`.
   * @example
   * ```ts
   * import { readFileSync, writeFileSync } from "node:fs";
   *
   * writeFileSync("/tmp/vael-note.txt", "saved", "utf8");
   * console.log(readFileSync("/tmp/vael-note.txt", "utf8"));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function writeFileSync(path: PathInput, data: string | Uint8Array | ArrayBufferView, options?: TextEncoding | WriteFileOptions): void;
  /**
   * Synchronously append `data` to `path`, creating the file if it does not exist.
   *
   * @param path Destination filesystem path or `file://` URL.
   * @param data String or byte view to append.
   * @param options Encoding for string `data` (default `"utf8"`) or options object.
   * @throws {TypeError} on invalid argument types or unknown encoding (`ERR_UNKNOWN_ENCODING`).
   * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EISDIR"`, `"EINVAL"`, or `"EIO"`.
   * @example
   * ```ts
   * import { appendFileSync } from "node:fs";
   *
   * appendFileSync("/tmp/vael-note.txt", "\nmore", "utf8");
   * ```
   * @since 0.0.0-alpha.0
   */
  export function appendFileSync(path: PathInput, data: string | Uint8Array | ArrayBufferView, options?: TextEncoding | WriteFileOptions): void;
  /**
   * Synchronously return `true` if `path` exists.
   *
   * @param path Filesystem path or `file://` URL.
   * @returns `true` if `path` exists, otherwise `false`.
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code = "EINVAL"` if `path` is invalid (for example, contains a NUL byte).
   * @example
   * ```ts
   * import { existsSync } from "node:fs";
   *
   * console.log(existsSync("/tmp"));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function existsSync(path: PathInput): boolean;
  /**
   * Synchronously return `Stats` for `path`, following symbolic links.
   *
   * @param path Filesystem path or `file://` URL.
   * @returns `Stats` metadata for the resolved entry.
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @example
   * ```ts
   * import { statSync } from "node:fs";
   *
   * const info = statSync("/tmp");
   * console.log(info.isDirectory(), info.size);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function statSync(path: PathInput, options: StatOptions & { bigint: true }): BigIntStats;
  export function statSync(path: PathInput, options?: StatOptions): Stats;
  /**
   * Synchronously return `Stats` for `path`, without following symbolic links.
   *
   * @param path Filesystem path or `file://` URL.
   * @returns `Stats` metadata for the entry itself (including symlinks).
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @example
   * ```ts
   * import { lstatSync } from "node:fs";
   *
   * const info = lstatSync("/tmp");
   * console.log(info.isSymbolicLink());
   * ```
   * @since 0.0.0-alpha.0
   */
  export function lstatSync(path: PathInput, options: StatOptions & { bigint: true }): BigIntStats;
  export function lstatSync(path: PathInput, options?: StatOptions): Stats;
  /**
   * Synchronously read directory entry names.
   *
   * @param path Directory path or `file://` URL.
   * @param options Optional `{ withFileTypes?: false, recursive?: boolean }`.
   * `recursive: true` returns relative paths using the platform separator and never follows directory symlinks.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @returns Array of entry names, or relative paths when `recursive` is true.
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"ENOENT"`, `"ENOTDIR"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @example
   * ```ts
   * import { readdirSync } from "node:fs";
   *
   * const entries = readdirSync("/tmp");
   * console.log(entries.length);
   * ```
   * @example
   * ```ts
   * import { readdirSync } from "node:fs";
   *
   * const dirents = readdirSync("/tmp", { withFileTypes: true });
   * console.log(dirents.filter((d) => d.isFile()).length);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function readdirSync(path: PathInput, options?: { withFileTypes?: false; recursive?: boolean }): string[];
  /**
   * Synchronously read directory entries as `Dirent` objects.
   *
   * @param path Directory path or `file://` URL.
   * @param options `{ withFileTypes: true, recursive?: boolean }`.
   * With `recursive: true`, `Dirent.name` is the basename and `parentPath` / `path` is the containing directory.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @returns Array of `Dirent` objects inside `path`.
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"ENOENT"`, `"ENOTDIR"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @example
   * ```ts
   * import { readdirSync } from "node:fs";
   *
   * const dirents = readdirSync("/tmp", { recursive: true, withFileTypes: true });
   * const file = dirents.find((entry) => entry.isFile());
   * console.log(file && file.name, file && file.parentPath);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function readdirSync(path: PathInput, options: { withFileTypes: true; recursive?: boolean }): Dirent[];
  /**
   * Synchronously create a directory at `path`.
   *
   * @param path Directory path or `file://` URL.
   * @param options Set `recursive: true` to create missing parent directories and succeed if already present.
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"EEXIST"`, `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @example
   * ```ts
   * import { mkdirSync } from "node:fs";
   *
   * mkdirSync("/tmp/vael-dir/nested", { recursive: true });
   * ```
   * @since 0.0.0-alpha.0
   */
  export function mkdirSync(path: PathInput, options?: number | string | MkdirOptions): void;
  /**
   * Synchronously remove files and directories at `path`.
   *
   * @param path Target path or `file://` URL.
   * @param options Set `recursive: true` to remove directory trees and `force: true` to ignore missing paths (`ENOENT`).
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"ENOENT"` (unless `force: true`), `"EISDIR"`, `"ENOTEMPTY"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @example
   * ```ts
   * import { rmSync } from "node:fs";
   *
   * rmSync("/tmp/vael-dir", { recursive: true, force: true });
   * ```
   * @since 0.0.0-alpha.0
   */
  export function rmSync(path: PathInput, options?: { recursive?: boolean; force?: boolean }): void;
  /**
   * Synchronously remove a directory.
   *
   * @param path Directory to remove.
   * @param options `recursive` removes a tree. `maxRetries` applies only when `recursive` is true. Sync `retryDelay` is not a sleep: retries run immediately and do not busy-spin the isolate.
   * @throws {Error} with `code` `"ENOENT"`, `"ENOTDIR"`, or `"ENOTEMPTY"`.
   * @example
   * ```ts
   * import { mkdirSync, rmdirSync } from "node:fs";
   *
   * mkdirSync("/tmp/vael-rmdir");
   * rmdirSync("/tmp/vael-rmdir");
   * ```
   */
  export function rmdirSync(path: PathInput, options?: { recursive?: boolean; maxRetries?: number; retryDelay?: number }): void;
  /**
   * Synchronously remove a file or symbolic link at `path`.
   *
   * @param path File or symlink path or `file://` URL.
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"ENOENT"`, `"EISDIR"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @example
   * ```ts
   * import { unlinkSync, writeFileSync } from "node:fs";
   *
   * writeFileSync("/tmp/vael-tmp.txt", "temp");
   * unlinkSync("/tmp/vael-tmp.txt");
   * ```
   * @since 0.0.0-alpha.0
   */
  export function unlinkSync(path: PathInput): void;
  /**
   * Synchronously rename `oldPath` to `newPath`.
   *
   * @param oldPath Existing source path or `file://` URL.
   * @param newPath Destination path or `file://` URL.
   * @throws {TypeError} when `oldPath` or `newPath` has an invalid type.
   * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @example
   * ```ts
   * import { renameSync, writeFileSync } from "node:fs";
   *
   * writeFileSync("/tmp/vael-old.txt", "data");
   * renameSync("/tmp/vael-old.txt", "/tmp/vael-new.txt");
   * ```
   * @since 0.0.0-alpha.0
   */
  export function renameSync(oldPath: PathInput, newPath: PathInput): void;
  /**
   * Synchronously copy `src` to `dest`.
   *
   * @param src Source file path or `file://` URL.
   * @param dest Destination file path or `file://` URL.
   * @param mode Optional bitmask (pass `constants.COPYFILE_EXCL` to fail with `EEXIST` if `dest` exists).
   * @throws {TypeError} when `src` or `dest` has an invalid type.
   * @throws {Error} with `code` `"ENOENT"`, `"EEXIST"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @example
   * ```ts
   * import { constants, copyFileSync, writeFileSync } from "node:fs";
   *
   * writeFileSync("/tmp/vael-s.txt", "copy");
   * copyFileSync("/tmp/vael-s.txt", "/tmp/vael-d.txt", constants.COPYFILE_EXCL);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function copyFileSync(src: PathInput, dest: PathInput, mode?: number): void;
  /**
   * Synchronously compute the canonical pathname for `path`.
   *
   * @param path Path or `file://` URL to canonicalize.
   * @returns Resolved canonical path string.
   * @throws {TypeError} when `path` has an invalid type.
   * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * @example
   * ```ts
   * import { realpathSync } from "node:fs";
   *
   * console.log(realpathSync("/tmp"));
   * ```
   * @since 0.0.0-alpha.0
   */
  export function realpathSync(path: PathInput): string;
  /**
   * Synchronously create a unique temporary directory starting with `prefix`.
   *
   * Appends 6 random alphanumeric characters to `prefix` and creates the
   * directory (mode `0o700` on Unix). The parent directory must already exist.
   *
   * @param prefix Path prefix for the new temporary directory.
   * @returns Path of the created temporary directory.
   * @throws {TypeError} when `prefix` is not a string.
   * @throws {Error} with `code` `"EINVAL"` (empty/NUL prefix), `"ENOENT"`, `"EACCES"`, or `"EIO"`.
   * @example
   * ```ts
   * import { mkdtempSync, rmSync } from "node:fs";
   *
   * const dir = mkdtempSync("/tmp/vael-");
   * console.log(dir);
   * rmSync(dir, { recursive: true, force: true });
   * ```
   * @since 0.0.0-alpha.0
   */
  export function mkdtempSync(prefix: string): string;
  /**
   * Synchronously open `path` and return a numeric file descriptor.
   *
   * @param path Filesystem path or `file://` URL.
   * @param flags Open flags string or numeric bitmask (default `"r"`).
   * @param mode POSIX file permissions when creating a file (default `0o666`).
   * @returns Numeric file descriptor.
   * @example
   * ```ts
   * import { closeSync, openSync } from "node:fs";
   *
   * const fd = openSync("/etc/hosts", "r");
   * closeSync(fd);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function openSync(
    path: PathInput,
    flags?: string | number,
    mode?: string | number,
  ): number;
  /**
   * Synchronously read bytes from file descriptor `fd` into `buffer`.
   *
   * @param fd Open file descriptor returned by `openSync`.
   * @param buffer Destination `ArrayBufferView`.
   * @param offset Byte offset in `buffer` to start writing (default `0`).
   * @param length Number of bytes to read.
   * @param position File position to read from (`null` uses current offset).
   * @returns Number of bytes read (`0` at EOF).
   * @example
   * ```ts
   * import { closeSync, openSync, readSync } from "node:fs";
   *
   * const fd = openSync("/etc/hosts", "r");
   * const buf = new Uint8Array(64);
   * console.log(readSync(fd, buf, 0, buf.length, 0));
   * closeSync(fd);
   * ```
   * @example
   * ```ts
   * import { closeSync, openSync, readSync } from "node:fs";
   *
   * const fd = openSync("/etc/hosts", "r");
   * const buf = new Uint8Array(64);
   * console.log(readSync(fd, buf, { offset: 0, length: 32, position: 0 }));
   * closeSync(fd);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function readSync(
    fd: number,
    buffer: ArrayBufferView,
    offset?: number,
    length?: number,
    position?: number | null,
  ): number;
  /**
   * Synchronously read bytes from file descriptor `fd` into `buffer` using `options`.
   *
   * @param fd Open file descriptor returned by `openSync`.
   * @param buffer Destination `ArrayBufferView`.
   * @param options Read offset, length, and position options.
   * @returns Number of bytes read (`0` at EOF).
   * @since 0.0.0-alpha.2
   */
  export function readSync(
    fd: number,
    buffer: ArrayBufferView,
    options?: ReadSyncOptions,
  ): number;
  /**
   * Synchronously write bytes from `buffer` to file descriptor `fd`.
   *
   * @param fd Open file descriptor returned by `openSync`.
   * @param buffer Source `ArrayBufferView`.
   * @param offset Byte offset in `buffer` to start reading (default `0`).
   * @param length Number of bytes to write.
   * @param position File position to write at (`null` uses current offset).
   * @returns Number of bytes written.
   * @example
   * ```ts
   * import { closeSync, openSync, writeSync } from "node:fs";
   *
   * const fd = openSync("/tmp/vael-fd.bin", "w");
   * console.log(writeSync(fd, new Uint8Array([1, 2, 3]), 0, 3, 0));
   * closeSync(fd);
   * ```
   * @example
   * ```ts
   * import { closeSync, openSync, writeSync } from "node:fs";
   *
   * const fd = openSync("/tmp/vael-fd.txt", "w");
   * console.log(writeSync(fd, "hello\n", null, "utf8"));
   * closeSync(fd);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function writeSync(
    fd: number,
    buffer: ArrayBufferView,
    offset?: number,
    length?: number,
    position?: number | null,
  ): number;
  /**
   * Synchronously write string `data` to file descriptor `fd`.
   *
   * @param fd Open file descriptor returned by `openSync`.
   * @param data String to write.
   * @param position File position to write at (`null` uses current offset).
   * @param encoding Character encoding for `data` (default `"utf8"`).
   * @returns Number of bytes written.
   * @since 0.0.0-alpha.2
   */
  export function writeSync(
    fd: number,
    data: string,
    position?: number | null,
    encoding?: TextEncoding,
  ): number;
  /**
   * Synchronously close an open file descriptor `fd`.
   *
   * @param fd Open file descriptor returned by `openSync`.
   * @example
   * ```ts
   * import { closeSync, openSync } from "node:fs";
   *
   * const fd = openSync("/etc/hosts", "r");
   * closeSync(fd);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function closeSync(fd: number): void;
  /**
   * Synchronously return `Stats` for open file descriptor `fd`.
   *
   * @param fd Open file descriptor returned by `openSync`.
   * @returns `Stats` metadata for `fd`.
   * @example
   * ```ts
   * import { closeSync, fstatSync, openSync } from "node:fs";
   *
   * const fd = openSync("/etc/hosts", "r");
   * console.log(fstatSync(fd).size);
   * closeSync(fd);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function fstatSync(fd: number, options: StatOptions & { bigint: true }): BigIntStats;
  export function fstatSync(fd: number, options?: StatOptions | null): Stats;
  /**
   * Synchronously flush all modified file data and metadata for `fd` to storage.
   *
   * @param fd Open file descriptor returned by `openSync`.
   * @example
   * ```ts
   * import { closeSync, fsyncSync, openSync, writeSync } from "node:fs";
   *
   * const fd = openSync("/tmp/vael-sync.txt", "w");
   * writeSync(fd, "durable");
   * fsyncSync(fd);
   * closeSync(fd);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function fsyncSync(fd: number): void;
  /**
   * Synchronously truncate (or extend) the file referenced by `fd` to `len` bytes.
   *
   * @param fd Open file descriptor returned by `openSync`.
   * @param len Target byte length (default `0`).
   * @example
   * ```ts
   * import { closeSync, ftruncateSync, openSync, writeSync } from "node:fs";
   *
   * const fd = openSync("/tmp/vael-ftrunc.txt", "w+");
   * writeSync(fd, "abcdef");
   * ftruncateSync(fd, 3);
   * closeSync(fd);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function ftruncateSync(fd: number, len?: number): void;
  /**
   * Synchronously truncate (or extend) the file at `path` to `len` bytes.
   *
   * @param path Filesystem path or `file://` URL.
   * @param len Target byte length (default `0`).
   * @example
   * ```ts
   * import { truncateSync, writeFileSync } from "node:fs";
   *
   * writeFileSync("/tmp/vael-trunc.txt", "hello world");
   * truncateSync("/tmp/vael-trunc.txt", 5);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function truncateSync(path: PathInput, len?: number): void;
  /**
   * Synchronously test user permissions for `path`, throwing if inaccessible.
   *
   * @param path Filesystem path or `file://` URL.
   * @param mode Optional accessibility bitmask (`F_OK`, `R_OK`, `W_OK`, `X_OK`, default `F_OK`).
   * @example
   * ```ts
   * import { accessSync, constants } from "node:fs";
   *
   * accessSync("/etc/hosts", constants.R_OK);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function accessSync(path: PathInput, mode?: number): void;
  /**
   * Synchronously create a symbolic link at `path` pointing to `target`.
   *
   * @param target Link target path.
   * @param path Symbolic link path to create.
   * @param type Optional Windows symlink hint (`"dir"`, `"file"`, or `"junction"`).
   * @example
   * ```ts
   * import { symlinkSync } from "node:fs";
   *
   * symlinkSync("/etc/hosts", "/tmp/vael-hosts-link", "file");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function symlinkSync(
    target: PathInput,
    path: PathInput,
    type?: "dir" | "file" | "junction",
  ): void;
  /**
   * Synchronously read the target of the symbolic link at `path` as a string.
   *
   * @param path Symbolic link path or `file://` URL.
   * @param options Optional encoding (`"utf8"` default).
   * @returns Symlink target string.
   * @example
   * ```ts
   * import { readlinkSync } from "node:fs";
   *
   * console.log(readlinkSync("/tmp/vael-hosts-link"));
   * ```
   * @example
   * ```ts
   * import { readlinkSync } from "node:fs";
   *
   * console.log(readlinkSync("/tmp/vael-hosts-link", "buffer").byteLength);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function readlinkSync(
    path: PathInput,
    options?: TextEncoding | { encoding?: TextEncoding } | null,
  ): string;
  /**
   * Synchronously read the target of the symbolic link at `path` as raw bytes.
   *
   * @param path Symbolic link path or `file://` URL.
   * @param options `{ encoding: "buffer" }`.
   * @returns Symlink target as `Uint8Array`.
   * @since 0.0.0-alpha.2
   */
  export function readlinkSync(
    path: PathInput,
    options: "buffer" | { encoding: "buffer" },
  ): Uint8Array;
  /**
   * Synchronously change the permissions of `path`.
   *
   * @param path Filesystem path or `file://` URL.
   * @param mode Numeric or octal string file mode.
   * @example
   * ```ts
   * import { chmodSync, writeFileSync } from "node:fs";
   *
   * writeFileSync("/tmp/vael-cli.sh", "#!/bin/sh\n");
   * chmodSync("/tmp/vael-cli.sh", 0o755);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function chmodSync(path: PathInput, mode: string | number): void;
  /**
   * Synchronously copy files or directories from `src` to `dest`.
   *
   * @param src Source file or directory path.
   * @param dest Destination path.
   * @param options Optional copy behavior (`recursive`, `force`, `filter`, etc.).
   * @example
   * ```ts
   * import { cpSync } from "node:fs";
   *
   * cpSync("/tmp/vael-src-dir", "/tmp/vael-dst-dir", { recursive: true, force: true });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function cpSync(src: PathInput, dest: PathInput, options?: Omit<CpOptions, "filter"> & {
    filter?: (source: string, destination: string) => boolean;
  }): void;
  /**
   * Open a readable stream for `path`.
   *
   * @param path Filesystem path or `file://` URL.
   * @param options Optional encoding or stream options.
   * @returns `ReadStream` instance.
   * @example
   * ```ts
   * import { createReadStream } from "node:fs";
   *
   * const stream = createReadStream("/etc/hosts", { encoding: "utf8" });
   * stream.on("data", (chunk: string) => console.log(chunk.length));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function createReadStream(
    path: PathInput,
    options?: TextEncoding | ReadStreamOptions,
  ): ReadStream;
  /**
   * Open a writable stream for `path`.
   *
   * @param path Filesystem path or `file://` URL.
   * @param options Optional encoding or stream options.
   * @returns `WriteStream` instance.
   * @example
   * ```ts
   * import { createWriteStream } from "node:fs";
   *
   * const stream = createWriteStream("/tmp/vael-stream.txt");
   * stream.end("hello stream\n");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function createWriteStream(
    path: PathInput,
    options?: TextEncoding | WriteStreamOptions,
  ): WriteStream;
  /**
   * Watch `filename` (file or directory) for changes.
   *
   * @param filename Filesystem path or `file://` URL to watch.
   * @param options Optional watch settings or encoding string.
   * @param listener Optional listener invoked on `"change"` events.
   * @returns `FSWatcher` handle.
   * @example
   * ```ts
   * import { watch } from "node:fs";
   *
   * const watcher = watch("/tmp", { recursive: false }, (ev, name) => {
   *   console.log(ev, name);
   * });
   * watcher.close();
   * ```
   * @example
   * ```ts
   * import { watch } from "node:fs";
   *
   * const watcher = watch("/tmp", (eventType, filename) => {
   *   console.log(eventType, filename);
   * });
   * watcher.close();
   * ```
   * @since 0.0.0-alpha.2
   */
  export function watch(
    filename: PathInput,
    options?: WatchOptions | TextEncoding,
    listener?: WatchListener,
  ): FSWatcher;
  /**
   * Watch `filename` (file or directory) for changes with a trailing `listener`.
   *
   * @param filename Filesystem path or `file://` URL to watch.
   * @param listener Listener invoked on `"change"` events.
   * @returns `FSWatcher` handle.
   * @since 0.0.0-alpha.2
   */
  export function watch(filename: PathInput, listener: WatchListener): FSWatcher;
  /**
   * Synchronously change access and modification times of `path`, following symbolic links.
   *
   * Regular files work on Linux, macOS, and Windows. Directory timestamps may throw
   * `"EACCES"` on Windows because `File::set_times` needs `FILE_WRITE_ATTRIBUTES`
   * and std cannot open a directory with `FILE_FLAG_BACKUP_SEMANTICS` without unsafe code.
   *
   * @param path File path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param atime Access time as a `Date`, finite Unix seconds (fractions allowed), or numeric string.
   * @param mtime Modification time in the same forms as `atime`. Negative timestamps are pre-epoch.
   * @returns Nothing.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `path` or a time has an invalid type.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when a time is `NaN` or non-finite.
   * @throws {Error} with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { statSync, utimesSync, writeFileSync } from "node:fs";
   *
   * writeFileSync("/tmp/vael-stamp.txt", "x");
   * utimesSync("/tmp/vael-stamp.txt", 1_700_000_000, "1700000000");
   * console.log(statSync("/tmp/vael-stamp.txt").mtimeMs);
   * ```
   * @since 0.0.0-alpha.12
   */
  export function utimesSync(path: PathInput, atime: TimeLike, mtime: TimeLike): void;
  /**
   * Asynchronously read a file and invoke `callback(err, data)`.
   *
   * Missing `callback` throws synchronously. I/O errors, including `"ENOENT"`, are passed to `callback`.
   * `util.promisify(readFile)` works. On `vjs` and native `vjs-lite` the call delegates to `fs.promises`.
   * A sync-only build schedules the sync counterpart on a microtask. Not available on `wasm32`.
   *
   * @param path File path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param options Encoding string or options object. Omit to receive a `Buffer`.
   * @param callback Node-style callback.
   * @returns Nothing. The result is delivered to `callback`.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is missing or not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"ENOENT"`, `"EACCES"`, `"EISDIR"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { readFile, writeFileSync } from "node:fs";
   *
   * writeFileSync("/tmp/vael-cb.txt", "hi");
   * readFile("/tmp/vael-cb.txt", "utf8", (err, text) => {
   *   console.log(err, text);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function readFile(path: PathInput, callback: FsCallback<Uint8Array>): void;
  /**
   * Asynchronously read a file with options and invoke `callback(err, data)`.
   *
   * @param path File path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param options Encoding or options object.
   * @param callback Node-style callback.
   * @returns Nothing. The result is delivered to `callback`.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { readFile } from "node:fs";
   *
   * readFile("/tmp/vael-cb.txt", { encoding: "utf8" }, (err, text) => {
   *   console.log(err, text);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function readFile(path: PathInput, options: TextEncoding | ReadFileOptions, callback: FsCallback<string | Uint8Array>): void;
  /**
   * Asynchronously write a file and invoke `callback(err)`.
   *
   * @param path Destination path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param data String or byte view to write.
   * @param callback Node-style callback. Called as `callback(null)` on success.
   * @returns Nothing.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"ENOENT"`, `"EACCES"`, `"EISDIR"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { writeFile } from "node:fs";
   *
   * writeFile("/tmp/vael-out.txt", "hello", (err) => {
   *   console.log(err);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function writeFile(path: PathInput, data: string | Uint8Array, callback: FsCallback): void;
  /**
   * Asynchronously write a file with options and invoke `callback(err)`.
   *
   * @param path Destination path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param data String or byte view to write.
   * @param options Encoding or options object.
   * @param callback Node-style callback.
   * @returns Nothing.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { writeFile } from "node:fs";
   *
   * writeFile("/tmp/vael-out.txt", "hello", "utf8", (err) => {
   *   console.log(err);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function writeFile(path: PathInput, data: string | Uint8Array, options: TextEncoding | WriteFileOptions, callback: FsCallback): void;
  /**
   * Asynchronously append to a file and invoke `callback(err)`.
   *
   * @param path Destination path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param data String or byte view to append.
   * @param callback Node-style callback. Called as `callback(null)` on success.
   * @returns Nothing.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"ENOENT"`, `"EACCES"`, `"EISDIR"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { appendFile } from "node:fs";
   *
   * appendFile("/tmp/vael-log.txt", "line\n", (err) => {
   *   console.log(err);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function appendFile(path: PathInput, data: string | Uint8Array, callback: FsCallback): void;
  /**
   * Asynchronously append to a file with options and invoke `callback(err)`.
   *
   * @param path Destination path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param data String or byte view to append.
   * @param options Encoding or options object.
   * @param callback Node-style callback.
   * @returns Nothing.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { appendFile } from "node:fs";
   *
   * appendFile("/tmp/vael-log.txt", "line\n", "utf8", (err) => {
   *   console.log(err);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function appendFile(path: PathInput, data: string | Uint8Array, options: TextEncoding | WriteFileOptions, callback: FsCallback): void;
  /**
   * Asynchronously stat `path` and invoke `callback(err, stats)`.
   *
   * @param path Path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param callback Node-style callback.
   * @returns Nothing. `Stats` is delivered to `callback`.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { stat } from "node:fs";
   *
   * stat("/tmp", (err, info) => {
   *   console.log(err, info && info.isDirectory());
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function stat(path: PathInput, callback: FsCallback<Stats>): void;
  /**
   * Asynchronously stat `path` with unused options and invoke `callback(err, stats)`.
   *
   * @param path Path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param options Reserved options object. `bigint` is not supported.
   * @param callback Node-style callback.
   * @returns Nothing.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { stat } from "node:fs";
   *
   * stat("/tmp", {}, (err, info) => {
   *   console.log(err, info && info.size);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function stat(path: PathInput, options: object, callback: FsCallback<Stats>): void;
  /**
   * Asynchronously lstat `path` and invoke `callback(err, stats)`.
   *
   * @param path Path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param callback Node-style callback.
   * @returns Nothing. `Stats` is delivered to `callback`.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { lstat } from "node:fs";
   *
   * lstat("/tmp", (err, info) => {
   *   console.log(err, info && info.isSymbolicLink());
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function lstat(path: PathInput, callback: FsCallback<Stats>): void;
  /**
   * Asynchronously lstat `path` with unused options and invoke `callback(err, stats)`.
   *
   * @param path Path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param options Reserved options object.
   * @param callback Node-style callback.
   * @returns Nothing.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { lstat } from "node:fs";
   *
   * lstat("/tmp", {}, (err, info) => {
   *   console.log(err, info && info.isDirectory());
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function lstat(path: PathInput, options: object, callback: FsCallback<Stats>): void;
  /**
   * Asynchronously create a directory and invoke `callback(err)`.
   *
   * Success calls `callback(null)` with `arguments.length === 1`. No created path is passed.
   *
   * @param path Directory path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param callback Node-style callback. Invoked as `(err: Error | null) => void`.
   * @returns Nothing.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function, or when `path` has an invalid type. Path type errors throw synchronously.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_VALUE"` when a buffer path is not valid UTF-8 or contains a NUL byte. Throws synchronously.
   * @throws {Error} asynchronously via `callback` with `code` `"EEXIST"`, `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { mkdir } from "node:fs";
   *
   * mkdir("/tmp/vael-cb-dir", (err) => {
   *   console.log(err);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function mkdir(path: PathInput, callback: (err: Error | null) => void): void;
  /**
   * Asynchronously create a directory with options and invoke `callback(err)`.
   *
   * Success calls `callback(null)` with `arguments.length === 1`, including when
   * `recursive` is true. Unlike Node, a created path is not passed, because
   * `mkdirSync` returns `undefined`.
   *
   * @param path Directory path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param options Set `recursive: true` to create parents.
   * @param callback Node-style callback. Invoked as `(err: Error | null) => void`.
   * @returns Nothing.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function, or when `path` has an invalid type. Path type errors throw synchronously.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_VALUE"` when a buffer path is not valid UTF-8 or contains a NUL byte. Throws synchronously.
   * @throws {Error} asynchronously via `callback` with `code` `"EEXIST"`, `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { mkdir } from "node:fs";
   *
   * mkdir("/tmp/vael-cb-dir/nested", { recursive: true }, (err) => {
   *   console.log(err);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function mkdir(path: PathInput, options: number | string | MkdirOptions, callback: (err: Error | null) => void): void;

  /**
   * Open `path` and pass its numeric descriptor to the callback. The caller
   * must close the descriptor. Mode affects only Unix file creation.
   * Invalid argument types and invalid modes throw synchronously without
   * invoking the callback; filesystem I/O errors are delivered to the callback.
   * @throws {TypeError} for an invalid callback, path type, flags type, or mode type or octal string.
   * @throws {RangeError} if `mode` is not an unsigned 32-bit integer.
   * @example
   * ```ts
   * import { closeSync, open } from "node:fs";
   * open("note.txt", "wx", 0o600, (error, fd) => {
   *   if (error) throw error;
   *   closeSync(fd);
   * });
   * ```
   * @since 0.0.0-alpha.16
   */
  export function open(path: PathInput, flags: string | number | undefined, mode: string | number | undefined, callback: (err: Error | null, fd: number) => void): void;

  /**
   * Open with the default creation mode and report the descriptor by callback.
   * Invalid argument types throw synchronously without invoking the callback; I/O errors
   * are delivered to the callback. The caller must close a returned descriptor.
   * @throws {TypeError} for an invalid callback, path type, or flags type.
   * @example
   * ```ts
   * import { closeSync, open } from "node:fs";
   * open("note.txt", "r", (error, fd) => {
   *   if (!error) closeSync(fd);
   * });
   * ```
   * @since 0.0.0-alpha.16
   */
  export function open(path: PathInput, flags: string | number | undefined, callback: (err: Error | null, fd: number) => void): void;

  /**
   * Open for reading and report the descriptor by callback.
   * Invalid argument types throw synchronously without invoking the callback; I/O errors
   * are delivered to the callback. The caller must close a returned descriptor.
   * @throws {TypeError} for an invalid callback or path type.
   * @example
   * ```ts
   * import { closeSync, open } from "node:fs";
   * open("note.txt", (error, fd) => {
   *   if (!error) closeSync(fd);
   * });
   * ```
   * @since 0.0.0-alpha.16
   */
  export function open(path: PathInput, callback: (err: Error | null, fd: number) => void): void;

  /**
   * Read at most `length` bytes into `buffer`, starting at the given byte `offset`.
   * An explicit non-negative file position leaves the descriptor cursor unchanged.
   * The callback receives the original view and the byte count (zero at EOF).
   * Invalid arguments throw synchronously; I/O errors are reported asynchronously.
   * `util.promisify(read)` resolves to `{ bytesRead, buffer }`.
   * @example
   * ```ts
   * import { close, openSync, read } from "node:fs";
   * const fd = openSync("note.txt", "r");
   * read(fd, new Uint8Array(16), 0, 16, null, (error, count) => {
   *   close(fd);
   *   if (error) throw error;
   *   console.log(count);
   * });
   * ```
   */
  export function read<T extends ArrayBufferView>(fd: number, buffer: T, offset: number, length: number, position: number | bigint | null | undefined, callback: TransferCallback<T>): void;
  /**
   * Read into the supplied view from the current file cursor.
   * @example
   * ```ts
   * import { close, openSync, read } from "node:fs";
   * const fd = openSync("note.txt", "r");
   * read(fd, new Uint8Array(8), () => close(fd));
   * ```
   */
  export function read<T extends ArrayBufferView>(fd: number, buffer: T, callback: TransferCallback<T>): void;
  /**
   * Read into the supplied view with optional byte range and file position.
   * @example
   * ```ts
   * import { close, openSync, read } from "node:fs";
   * const fd = openSync("note.txt", "r");
   * read(fd, new Uint8Array(8), { position: 4n }, () => close(fd));
   * ```
   */
  export function read<T extends ArrayBufferView>(fd: number, buffer: T, options: ReadOptions | null | undefined, callback: TransferCallback<T>): void;
  /**
   * Read into the view specified by the options. Inherited options are ignored.
   * @example
   * ```ts
   * import { close, openSync, read } from "node:fs";
   * const fd = openSync("note.txt", "r");
   * read(fd, { buffer: new Uint8Array(8), length: 2 }, () => close(fd));
   * ```
   */
  export function read<T extends ArrayBufferView>(fd: number, options: ReadOptions & { buffer: T }, callback: TransferCallback<T>): void;
  /**
   * Read into a newly allocated 16 KiB `Buffer`.
   * @example
   * ```ts
   * import { close, openSync, read } from "node:fs";
   * const fd = openSync("note.txt", "r");
   * read(fd, { length: 2, position: 0 }, () => close(fd));
   * ```
   */
  export function read(fd: number, options: (ReadOptions & { buffer?: undefined }) | null | undefined, callback: TransferCallback<Buffer>): void;
  /**
   * Read from the current cursor into a newly allocated 16 KiB `Buffer`.
   * @example
   * ```ts
   * import { close, openSync, read } from "node:fs";
   * const fd = openSync("note.txt", "r");
   * read(fd, () => close(fd));
   * ```
   */
  export function read(fd: number, callback: TransferCallback<Buffer>): void;

  /**
   * Write bytes from a view. The callback receives the count and the original view.
   * A non-negative file position leaves the descriptor cursor unchanged except
   * in append mode. `util.promisify(write)` resolves to `{ bytesWritten, buffer }`.
   * @example
   * ```ts
   * import { close, openSync, write } from "node:fs";
   * const fd = openSync("note.txt", "r+");
   * write(fd, Uint8Array.of(65, 66), 0, 1, 0, () => close(fd));
   * ```
   */
  export function write<T extends ArrayBufferView>(fd: number, buffer: T, offset: number | undefined, length: number | undefined, position: number | null | undefined, callback: TransferCallback<T>): void;
  /**
   * Write from a byte range in a view at the current file cursor.
   * @example
   * ```ts
   * import { close, openSync, write } from "node:fs";
   * const fd = openSync("note.txt", "r+");
   * write(fd, Uint8Array.of(65, 66), 1, 1, () => close(fd));
   * ```
   */
  export function write<T extends ArrayBufferView>(fd: number, buffer: T, offset: number | undefined, length: number | undefined, callback: TransferCallback<T>): void;
  /**
   * Write from a byte offset in a view to the current file cursor.
   * @example
   * ```ts
   * import { close, openSync, write } from "node:fs";
   * const fd = openSync("note.txt", "r+");
   * write(fd, Uint8Array.of(65, 66), 1, () => close(fd));
   * ```
   */
  export function write<T extends ArrayBufferView>(fd: number, buffer: T, offset: number | undefined, callback: TransferCallback<T>): void;
  /**
   * Write from a view with optional byte range and file position.
   * @example
   * ```ts
   * import { close, openSync, write } from "node:fs";
   * const fd = openSync("note.txt", "r+");
   * write(fd, Uint8Array.of(65), { position: 0 }, () => close(fd));
   * ```
   */
  export function write<T extends ArrayBufferView>(fd: number, buffer: T, options: WriteOptions | null, callback: TransferCallback<T>): void;
  /**
   * Write the entire view at the current file cursor.
   * @example
   * ```ts
   * import { close, openSync, write } from "node:fs";
   * const fd = openSync("note.txt", "r+");
   * write(fd, Uint8Array.of(65), () => close(fd));
   * ```
   */
  export function write<T extends ArrayBufferView>(fd: number, buffer: T, callback: TransferCallback<T>): void;
  /**
   * Encode and write a string. The callback receives the count and the original string.
   * @example
   * ```ts
   * import { close, openSync, write } from "node:fs";
   * const fd = openSync("note.txt", "r+");
   * write(fd, "41", 0, "hex", () => close(fd));
   * ```
   */
  export function write(fd: number, text: string, position: number | null | undefined, encoding: TextEncoding | null | undefined, callback: TransferCallback<string>): void;
  /**
   * Write a UTF-8 string at the specified file position.
   * @example
   * ```ts
   * import { close, openSync, write } from "node:fs";
   * const fd = openSync("note.txt", "r+");
   * write(fd, "A", 0, () => close(fd));
   * ```
   */
  export function write(fd: number, text: string, position: number | null | undefined, callback: TransferCallback<string>): void;
  /**
   * Write a UTF-8 string at the current file cursor.
   * @example
   * ```ts
   * import { close, openSync, write } from "node:fs";
   * const fd = openSync("note.txt", "r+");
   * write(fd, "A", () => close(fd));
   * ```
   */
  export function write(fd: number, text: string, callback: TransferCallback<string>): void;

  /**
   * Close an open descriptor. Do not reuse the descriptor after requesting close.
   * Without a callback, an I/O error is thrown asynchronously.
   * @example
   * ```ts
   * import { close, openSync } from "node:fs";
   * close(openSync("note.txt", "r"), (error) => { if (error) throw error; });
   * ```
   */
  export function close(fd: number, callback?: FsCallback): void;
  /**
   * Report metadata for an open descriptor.
   * @example
   * ```ts
   * import { close, fstat, openSync } from "node:fs";
   * const fd = openSync("note.txt", "r");
   * fstat(fd, (error, info) => { close(fd); if (!error) console.log(info?.size); });
   * ```
   */
  export function fstat(fd: number, callback: FsCallback<Stats>): void;
  /**
   * Report numeric metadata for an open descriptor. `bigint: true` is unsupported.
   * @example
   * ```ts
   * import { close, fstat, openSync } from "node:fs";
   * const fd = openSync("note.txt", "r");
   * fstat(fd, {}, (error, info) => { close(fd); if (!error) console.log(info?.size); });
   * ```
   */
  export function fstat(fd: number, options: StatOptions | null | undefined, callback: FsCallback<Stats | BigIntStats>): void;
  /**
   * Flush a descriptor's pending writes to storage.
   * @example
   * ```ts
   * import { close, fsync, openSync } from "node:fs";
   * const fd = openSync("note.txt", "r+");
   * fsync(fd, (error) => { close(fd); if (error) throw error; });
   * ```
   */
  export function fsync(fd: number, callback: FsCallback): void;
  /**
   * Resize an open writable file, defaulting to zero bytes.
   * @example
   * ```ts
   * import { close, ftruncate, openSync } from "node:fs";
   * const fd = openSync("note.txt", "r+");
   * ftruncate(fd, (error) => { close(fd); if (error) throw error; });
   * ```
   */
  export function ftruncate(fd: number, callback: FsCallback): void;
  /**
   * Resize an open writable file. Negative lengths are treated as zero.
   * @example
   * ```ts
   * import { close, ftruncate, openSync } from "node:fs";
   * const fd = openSync("note.txt", "r+");
   * ftruncate(fd, 12, (error) => { close(fd); if (error) throw error; });
   * ```
   */
  export function ftruncate(fd: number, length: number | undefined, callback: FsCallback): void;
  /**
   * Truncate a file to zero bytes.
   * @example
   * ```ts
   * import { truncate } from "node:fs";
   * truncate("note.txt", (error) => { if (error) throw error; });
   * ```
   */
  export function truncate(path: PathInput, callback: FsCallback): void;
  /**
   * Resize a file. Negative lengths are treated as zero.
   * @example
   * ```ts
   * import { truncate } from "node:fs";
   * truncate("note.txt", 12, (error) => { if (error) throw error; });
   * ```
   */
  export function truncate(path: PathInput, length: number | undefined, callback: FsCallback): void;
  /**
   * Create a symbolic link at `path`.
   * @example
   * ```ts
   * import { symlink } from "node:fs";
   * symlink("note.txt", "note-link", (error) => { if (error) throw error; });
   * ```
   */
  export function symlink(target: PathInput, path: PathInput, callback: FsCallback): void;
  /**
   * Create a symbolic link with a platform-specific link type.
   * @example
   * ```ts
   * import { symlink } from "node:fs";
   * symlink("note.txt", "note-link", "file", (error) => { if (error) throw error; });
   * ```
   */
  export function symlink(target: PathInput, path: PathInput, type: "dir" | "file" | "junction" | null | undefined, callback: FsCallback): void;
  /**
   * Read a symbolic link target as a UTF-8 string.
   * @example
   * ```ts
   * import { readlink } from "node:fs";
   * readlink("note-link", (error, target) => { if (!error) console.log(target); });
   * ```
   */
  export function readlink(path: PathInput, callback: FsCallback<string>): void;
  /**
   * Read a symbolic link target as a string using the requested encoding.
   * @example
   * ```ts
   * import { readlink } from "node:fs";
   * readlink("note-link", "utf8", (error, target) => { if (!error) console.log(target); });
   * ```
   */
  export function readlink(path: PathInput, options: TextEncoding | ReadFileOptions | null | undefined, callback: FsCallback<string>): void;
  /**
   * Read a symbolic link target into a `Buffer`.
   * @example
   * ```ts
   * import { readlink } from "node:fs";
   * readlink("note-link", "buffer", (error, target) => { if (!error) console.log(target?.length); });
   * ```
   */
  export function readlink(path: PathInput, options: "buffer" | { encoding: "buffer" }, callback: FsCallback<Buffer>): void;
  /**
   * Change file permissions using a number or octal string.
   * @example
   * ```ts
   * import { chmod } from "node:fs";
   * chmod("note.txt", 0o600, (error) => { if (error) throw error; });
   * ```
   */
  export function chmod(path: PathInput, mode: number | string, callback: FsCallback): void;
  /**
   * Copy a file, replacing an existing destination by default.
   * @example
   * ```ts
   * import { cp } from "node:fs";
   * cp("note.txt", "copy.txt", (error) => { if (error) throw error; });
   * ```
   */
  export function cp(src: PathInput, dest: PathInput, callback: FsCallback): void;
  /**
   * Copy with options, including recursive copying and an optional filter.
   * On runtimes without native async filesystem support the filter must return a boolean.
   * @example
   * ```ts
   * import { cp } from "node:fs";
   * cp("notes", "archive", { recursive: true, force: false },
   *   (error) => { if (error) throw error; });
   * ```
   */
  export function cp(src: PathInput, dest: PathInput, options: CpOptions | null | undefined, callback: FsCallback): void;

  /**
   * Asynchronously read a directory and invoke `callback(err, names)`.
   *
   * `{ recursive: true }` returns relative paths using the platform separator and does not follow directory symlinks.
   *
   * @param path Directory path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param callback Node-style callback.
   * @returns Nothing. Names or relative paths are delivered to `callback`.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"ENOENT"`, `"ENOTDIR"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { readdir } from "node:fs";
   *
   * readdir("/tmp", (err, names) => {
   *   console.log(err, names && names.length);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function readdir(path: PathInput, callback: FsCallback<string[]>): void;
  /**
   * Asynchronously read a directory with options and invoke `callback(err, entries)`.
   *
   * @param path Directory path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param options `{ recursive?: boolean, withFileTypes?: boolean }`.
   * @param callback Node-style callback.
   * @returns Nothing.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"ENOENT"`, `"ENOTDIR"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { readdir } from "node:fs";
   *
   * readdir("/tmp", { recursive: true }, (err, names) => {
   *   console.log(err, names);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function readdir(path: PathInput, options: { recursive?: boolean; withFileTypes?: boolean }, callback: FsCallback<string[] | Dirent[]>): void;
  /**
   * Asynchronously test access and invoke `callback(err)`.
   *
   * @param path Path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param callback Node-style callback. Called as `callback(null)` on success.
   * @returns Nothing.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { access } from "node:fs";
   *
   * access("/tmp", (err) => {
   *   console.log(err);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function access(path: PathInput, callback: FsCallback): void;
  /**
   * Asynchronously test access with a mode and invoke `callback(err)`.
   *
   * @param path Path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param mode Access mode bitmask (`constants.F_OK`, `R_OK`, `W_OK`, `X_OK`).
   * @param callback Node-style callback.
   * @returns Nothing.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { access, constants } from "node:fs";
   *
   * access("/tmp", constants.R_OK, (err) => {
   *   console.log(err);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function access(path: PathInput, mode: number, callback: FsCallback): void;
  /**
   * Asynchronously create a unique temporary directory and invoke `callback(err, dir)`.
   *
   * @param prefix Path prefix ending where the random suffix should be appended.
   * @param callback Node-style callback.
   * @returns Nothing. The created directory path is delivered to `callback`.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { mkdtemp } from "node:fs";
   * import { tmpdir } from "node:os";
   * import { join } from "node:path";
   *
   * mkdtemp(join(tmpdir(), "vael-"), (err, dir) => {
   *   console.log(err, dir);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function mkdtemp(prefix: string, callback: FsCallback<string>): void;
  /**
   * Asynchronously create a unique temporary directory with unused options and invoke `callback(err, dir)`.
   *
   * @param prefix Path prefix.
   * @param options Reserved options object. Encoding other than utf8 is not applied.
   * @param callback Node-style callback.
   * @returns Nothing.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { mkdtemp } from "node:fs";
   * import { tmpdir } from "node:os";
   * import { join } from "node:path";
   *
   * mkdtemp(join(tmpdir(), "vael-"), {}, (err, dir) => {
   *   console.log(err, dir);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function mkdtemp(prefix: string, options: object, callback: FsCallback<string>): void;
  /**
   * Asynchronously remove a file or directory tree and invoke `callback(err)`.
   *
   * @param path Target path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param callback Node-style callback. Called as `callback(null)` on success.
   * @returns Nothing.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"ENOENT"`, `"EISDIR"`, `"ENOTEMPTY"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { rm } from "node:fs";
   *
   * rm("/tmp/vael-cb-dir", (err) => {
   *   console.log(err);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function rm(path: PathInput, callback: FsCallback): void;
  /**
   * Asynchronously remove a path with options and invoke `callback(err)`.
   *
   * @param path Target path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param options `recursive` removes trees. `force` ignores `"ENOENT"`.
   * @param callback Node-style callback.
   * @returns Nothing.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"ENOENT"`, `"ENOTEMPTY"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { rm } from "node:fs";
   *
   * rm("/tmp/vael-cb-dir", { recursive: true, force: true }, (err) => {
   *   console.log(err);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function rm(path: PathInput, options: { recursive?: boolean; force?: boolean }, callback: FsCallback): void;
  /**
   * Asynchronously unlink a file or symlink and invoke `callback(err)`.
   *
   * @param path File or symlink path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param callback Node-style callback. Called as `callback(null)` on success.
   * @returns Nothing.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"ENOENT"`, `"EISDIR"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { unlink, writeFileSync } from "node:fs";
   *
   * writeFileSync("/tmp/vael-unlink.txt", "x");
   * unlink("/tmp/vael-unlink.txt", (err) => {
   *   console.log(err);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function unlink(path: PathInput, callback: FsCallback): void;
  /**
   * Asynchronously rename a path and invoke `callback(err)`.
   *
   * @param oldPath Existing path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param newPath Destination path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param callback Node-style callback. Called as `callback(null)` on success.
   * @returns Nothing.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { rename, writeFileSync } from "node:fs";
   *
   * writeFileSync("/tmp/vael-old.txt", "x");
   * rename("/tmp/vael-old.txt", "/tmp/vael-new.txt", (err) => {
   *   console.log(err);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function rename(oldPath: PathInput, newPath: PathInput, callback: FsCallback): void;
  /**
   * Asynchronously copy a file and invoke `callback(err)`.
   *
   * @param src Source path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param dest Destination path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param callback Node-style callback. Called as `callback(null)` on success.
   * @returns Nothing.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"ENOENT"`, `"EEXIST"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { copyFile, writeFileSync } from "node:fs";
   *
   * writeFileSync("/tmp/vael-src.txt", "x");
   * copyFile("/tmp/vael-src.txt", "/tmp/vael-dst.txt", (err) => {
   *   console.log(err);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function copyFile(src: PathInput, dest: PathInput, callback: FsCallback): void;
  /**
   * Asynchronously copy a file with a mode and invoke `callback(err)`.
   *
   * @param src Source path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param dest Destination path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param mode Optional bitmask. `constants.COPYFILE_EXCL` fails with `"EEXIST"` if `dest` exists.
   * @param callback Node-style callback.
   * @returns Nothing.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"ENOENT"`, `"EEXIST"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { constants, copyFile } from "node:fs";
   *
   * copyFile("/tmp/vael-src.txt", "/tmp/vael-dst.txt", constants.COPYFILE_EXCL, (err) => {
   *   console.log(err);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function copyFile(src: PathInput, dest: PathInput, mode: number, callback: FsCallback): void;
  /**
   * Asynchronously resolve a canonical path and invoke `callback(err, resolved)`.
   *
   * @param path Path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param callback Node-style callback.
   * @returns Nothing. The canonical path is delivered to `callback`.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { realpath } from "node:fs";
   *
   * realpath("/tmp", (err, resolved) => {
   *   console.log(err, resolved);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function realpath(path: PathInput, callback: FsCallback<string>): void;
  /**
   * Asynchronously resolve a canonical path with unused options and invoke `callback(err, resolved)`.
   *
   * @param path Path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param options Reserved options object.
   * @param callback Node-style callback.
   * @returns Nothing.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { realpath } from "node:fs";
   *
   * realpath("/tmp", {}, (err, resolved) => {
   *   console.log(err, resolved);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function realpath(path: PathInput, options: object, callback: FsCallback<string>): void;
  /**
   * Asynchronously change access and modification times and invoke `callback(err)`.
   *
   * @param path File path, `Uint8Array` / `Buffer`, or `file://` URL.
   * @param atime Access time as a `Date`, Unix seconds, or numeric string.
   * @param mtime Modification time in the same forms as `atime`.
   * @param callback Node-style callback. Called as `callback(null)` on success.
   * @returns Nothing.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is missing or a time has an invalid type.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when a time is `NaN` or non-finite.
   * @throws {Error} asynchronously via `callback` with `code` `"ENOENT"`, `"EACCES"`, `"EINVAL"`, or `"EIO"`.
   * Directory timestamps may fail with `"EACCES"` on Windows. Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { utimes, writeFileSync } from "node:fs";
   *
   * writeFileSync("/tmp/vael-utimes.txt", "x");
   * utimes("/tmp/vael-utimes.txt", new Date(), 1_700_000_000, (err) => {
   *   console.log(err);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function utimes(path: PathInput, atime: TimeLike, mtime: TimeLike, callback: FsCallback): void;
  /**
   * Filesystem access and copy mode constants.
   *
   * @since 0.0.0-alpha.0
   */
  export const constants: FsConstants;
  /**
   * Promise-based filesystem API (`node:fs/promises`).
   *
   * @since 0.0.0-alpha.0
   */
  export const promises: FsPromises;
  /**
   * Asynchronously remove a directory.
   *
   * @param path Directory to remove.
   * @param callback Completion callback.
   * @example
   * ```ts
   * import { mkdirSync, rmdir } from "node:fs";
   *
   * mkdirSync("/tmp/vael-rmdir-cb");
   * rmdir("/tmp/vael-rmdir-cb", (err) => {
   *   if (err) console.error(err.code);
   * });
   * ```
   */
  export function rmdir(path: PathInput, callback: FsCallback): void;
  /**
   * Asynchronously remove a directory with options.
   *
   * @param path Directory to remove.
   * @param options Recursive and retry options.
   * @param callback Completion callback.
   * @example
   * ```ts
   * import { mkdirSync, rmdir } from "node:fs";
   *
   * mkdirSync("/tmp/vael-rmdir-opt");
   * rmdir("/tmp/vael-rmdir-opt", { recursive: true }, (err) => {
   *   if (err) console.error(err.code);
   * });
   * ```
   */
  export function rmdir(path: PathInput, options: { recursive?: boolean; maxRetries?: number; retryDelay?: number }, callback: FsCallback): void;

  /**
   * Default export mirroring `node:fs` named exports.
   *
   * @since 0.0.0-alpha.0
   */
  const _default: {
    /** Synchronously read file contents. @since 0.0.0-alpha.0 */
    readFileSync: typeof readFileSync;
    /** Synchronously write file contents. @since 0.0.0-alpha.0 */
    writeFileSync: typeof writeFileSync;
    /** Synchronously append file contents. @since 0.0.0-alpha.0 */
    appendFileSync: typeof appendFileSync;
    /** Synchronously test whether a path exists. @since 0.0.0-alpha.0 */
    existsSync: typeof existsSync;
    /** Synchronously stat a path, following symlinks. @since 0.0.0-alpha.0 */
    statSync: typeof statSync;
    /** Synchronously stat a path without following symlinks. @since 0.0.0-alpha.0 */
    lstatSync: typeof lstatSync;
    /** Synchronously read directory entries. @since 0.0.0-alpha.0 */
    readdirSync: typeof readdirSync;
    /** Synchronously create a directory. @since 0.0.0-alpha.0 */
    mkdirSync: typeof mkdirSync;
    /** Synchronously remove files or directories. @since 0.0.0-alpha.0 */
    rmSync: typeof rmSync;
    /** Synchronously remove a file or symlink. @since 0.0.0-alpha.0 */
    unlinkSync: typeof unlinkSync;
    /** Synchronously rename a file or directory. @since 0.0.0-alpha.0 */
    renameSync: typeof renameSync;
    /** Synchronously copy a file. @since 0.0.0-alpha.0 */
    copyFileSync: typeof copyFileSync;
    /** Synchronously canonicalize a path. @since 0.0.0-alpha.0 */
    realpathSync: typeof realpathSync;
    /** Synchronously create a unique temporary directory. @since 0.0.0-alpha.0 */
    mkdtempSync: typeof mkdtempSync;
    /** Synchronously open a file descriptor. @since 0.0.0-alpha.2 */
    openSync: typeof openSync;
    /** Open a file descriptor and report it by callback. @since 0.0.0-alpha.16 */
    open: typeof open;
    /** Synchronously read from a file descriptor. @since 0.0.0-alpha.2 */
    readSync: typeof readSync;
    /** Callback-based descriptor read. */
    read: typeof read;
    /** Synchronously write to a file descriptor. @since 0.0.0-alpha.2 */
    writeSync: typeof writeSync;
    /** Callback-based descriptor write. */
    write: typeof write;
    /** Synchronously close a file descriptor. @since 0.0.0-alpha.2 */
    closeSync: typeof closeSync;
    /** Asynchronously close a descriptor. */
    close: typeof close;
    /** Synchronously stat an open file descriptor. @since 0.0.0-alpha.2 */
    fstatSync: typeof fstatSync;
    /** Asynchronously stat a descriptor. */
    fstat: typeof fstat;
    /** Synchronously flush a file descriptor to disk. @since 0.0.0-alpha.2 */
    fsyncSync: typeof fsyncSync;
    /** Asynchronously flush a descriptor. */
    fsync: typeof fsync;
    /** Synchronously truncate an open file descriptor. @since 0.0.0-alpha.2 */
    ftruncateSync: typeof ftruncateSync;
    /** Asynchronously resize a descriptor's file. */
    ftruncate: typeof ftruncate;
    /** Synchronously truncate a file path. @since 0.0.0-alpha.2 */
    truncateSync: typeof truncateSync;
    /** Asynchronously resize a file. */
    truncate: typeof truncate;
    /** Synchronously test file accessibility. @since 0.0.0-alpha.2 */
    accessSync: typeof accessSync;
    /** Synchronously create a symbolic link. @since 0.0.0-alpha.2 */
    symlinkSync: typeof symlinkSync;
    /** Asynchronously create a symbolic link. */
    symlink: typeof symlink;
    /** Synchronously read a symbolic link target. @since 0.0.0-alpha.2 */
    readlinkSync: typeof readlinkSync;
    /** Asynchronously read a symbolic link target. */
    readlink: typeof readlink;
    /** Synchronously change file permissions. @since 0.0.0-alpha.2 */
    chmodSync: typeof chmodSync;
    /** Asynchronously change file permissions. */
    chmod: typeof chmod;
    /** Synchronously copy files or directories. @since 0.0.0-alpha.2 */
    cpSync: typeof cpSync;
    /** Asynchronously copy a file or tree. */
    cp: typeof cp;
    /** Open a readable file stream. @since 0.0.0-alpha.2 */
    createReadStream: typeof createReadStream;
    /** Open a writable file stream. @since 0.0.0-alpha.2 */
    createWriteStream: typeof createWriteStream;
    /** Watch a file or directory for changes. @since 0.0.0-alpha.2 */
    watch: typeof watch;
    /** Synchronously change file timestamps. @since 0.0.0-alpha.12 */
    utimesSync: typeof utimesSync;
    /** Callback form of `readFile`. @since 0.0.0-alpha.12 */
    readFile: typeof readFile;
    /** Callback form of `writeFile`. @since 0.0.0-alpha.12 */
    writeFile: typeof writeFile;
    /** Callback form of `appendFile`. @since 0.0.0-alpha.12 */
    appendFile: typeof appendFile;
    /** Callback form of `stat`. @since 0.0.0-alpha.12 */
    stat: typeof stat;
    /** Callback form of `lstat`. @since 0.0.0-alpha.12 */
    lstat: typeof lstat;
    /** Callback form of `mkdir`. @since 0.0.0-alpha.12 */
    mkdir: typeof mkdir;
    /** Callback form of `readdir`. @since 0.0.0-alpha.12 */
    readdir: typeof readdir;
    /** Callback form of `access`. @since 0.0.0-alpha.12 */
    access: typeof access;
    /** Callback form of `mkdtemp`. @since 0.0.0-alpha.12 */
    mkdtemp: typeof mkdtemp;
    /** Callback form of `rm`. @since 0.0.0-alpha.12 */
    rm: typeof rm;
    /** Callback form of `unlink`. @since 0.0.0-alpha.12 */
    unlink: typeof unlink;
    /** Callback form of `rename`. @since 0.0.0-alpha.12 */
    rename: typeof rename;
    /** Callback form of `copyFile`. @since 0.0.0-alpha.12 */
    copyFile: typeof copyFile;
    /** Callback form of `realpath`. @since 0.0.0-alpha.12 */
    realpath: typeof realpath;
    /** Callback form of `utimes`. @since 0.0.0-alpha.12 */
    utimes: typeof utimes;
    /** Filesystem access and copy mode constants. @since 0.0.0-alpha.0 */
    chownSync: typeof chownSync;
    lchownSync: typeof lchownSync;
    fchownSync: typeof fchownSync;
    lchmodSync: typeof lchmodSync;
    lutimesSync: typeof lutimesSync;
    futimesSync: typeof futimesSync;
    fdatasyncSync: typeof fdatasyncSync;
    fchmodSync: typeof fchmodSync;
    linkSync: typeof linkSync;
    statfsSync: typeof statfsSync;
    readvSync: typeof readvSync;
    writevSync: typeof writevSync;
    openAsBlobSync: typeof openAsBlobSync;
    mkstempSync: typeof mkstempSync;
    mkdtempDisposableSync: typeof mkdtempDisposableSync;
    opendirSync: typeof opendirSync;
    globSync: typeof globSync;
    chown: typeof chown;
    lchown: typeof lchown;
    fchown: typeof fchown;
    lchmod: typeof lchmod;
    lutimes: typeof lutimes;
    futimes: typeof futimes;
    fdatasync: typeof fdatasync;
    fchmod: typeof fchmod;
    link: typeof link;
    statfs: typeof statfs;
    readv: typeof readv;
    writev: typeof writev;
    exists: typeof exists;
    openAsBlob: typeof openAsBlob;
    mkstemp: typeof mkstemp;
    opendir: typeof opendir;
    glob: typeof glob;
    watchFile: typeof watchFile;
    unwatchFile: typeof unwatchFile;
    Dir: typeof Dir;
    StatWatcher: typeof StatWatcher;
    Stats: typeof Stats;
    StatFs: typeof StatFs;
    ReadStream: typeof ReadStream;
    WriteStream: typeof WriteStream;
    FileReadStream: typeof FileReadStream;
    FileWriteStream: typeof FileWriteStream;
    FSWatcher: typeof FSWatcher;
    readonly constants: FsConstants;
    /** Promise-based filesystem API (`node:fs/promises`). @since 0.0.0-alpha.0 */
    readonly promises: FsPromises;
  };

  /**
   * Synchronously change file ownership.
   * @example
   * ```ts
   * import { chownSync } from "node:fs";
   * chownSync("/tmp/file", 1000, 1000);
   * ```
   */
  export function chownSync(path: PathInput, uid: number, gid: number): void;
  /**
   * Asynchronously change file ownership.
   * @example
   * ```ts
   * import { chown } from "node:fs";
   * chown("/tmp/file", 1000, 1000, (err) => {});
   * ```
   */
  export function chown(path: PathInput, uid: number, gid: number, callback: FsCallback): void;
  /**
   * Synchronously change ownership of a symlink itself.
   * @example
   * ```ts
   * import { lchownSync } from "node:fs";
   * lchownSync("/tmp/link", 1000, 1000);
   * ```
   */
  export function lchownSync(path: PathInput, uid: number, gid: number): void;
  /**
   * Asynchronously change ownership of a symlink itself.
   * @example
   * ```ts
   * import { lchown } from "node:fs";
   * lchown("/tmp/link", 1000, 1000, (err) => {});
   * ```
   */
  export function lchown(path: PathInput, uid: number, gid: number, callback: FsCallback): void;
  /**
   * Synchronously change ownership of an open file.
   * @example
   * ```ts
   * import { fchownSync, openSync } from "node:fs";
   * const fd = openSync("/tmp/file", "r");
   * fchownSync(fd, 1000, 1000);
   * ```
   */
  export function fchownSync(fd: number, uid: number, gid: number): void;
  /**
   * Asynchronously change ownership of an open file.
   * @example
   * ```ts
   * import { fchown, openSync } from "node:fs";
   * const fd = openSync("/tmp/file", "r");
   * fchown(fd, 1000, 1000, (err) => {});
   * ```
   */
  export function fchown(fd: number, uid: number, gid: number, callback: FsCallback): void;
  /**
   * Synchronously change permissions of a symlink itself.
   * @example
   * ```ts
   * import { lchmodSync } from "node:fs";
   * lchmodSync("/tmp/link", 0o777);
   * ```
   */
  export function lchmodSync(path: PathInput, mode: number | string): void;
  /**
   * Asynchronously change permissions of a symlink itself.
   * @example
   * ```ts
   * import { lchmod } from "node:fs";
   * lchmod("/tmp/link", 0o777, (err) => {});
   * ```
   */
  export function lchmod(path: PathInput, mode: number | string, callback: FsCallback): void;
  /**
   * Synchronously set access/modification times of a symlink itself.
   * @example
   * ```ts
   * import { lutimesSync } from "node:fs";
   * lutimesSync("/tmp/link", new Date(), new Date());
   * ```
   */
  export function lutimesSync(path: PathInput, atime: Date | number | string, mtime: Date | number | string): void;
  /**
   * Asynchronously set times of a symlink itself.
   * @example
   * ```ts
   * import { lutimes } from "node:fs";
   * lutimes("/tmp/link", new Date(), new Date(), (err) => {});
   * ```
   */
  export function lutimes(path: PathInput, atime: Date | number | string, mtime: Date | number | string, callback: FsCallback): void;
  /**
   * Synchronously set times of an open file.
   * @example
   * ```ts
   * import { futimesSync, openSync } from "node:fs";
   * const fd = openSync("/tmp/file", "r");
   * futimesSync(fd, new Date(), new Date());
   * ```
   */
  export function futimesSync(fd: number, atime: Date | number | string, mtime: Date | number | string): void;
  /**
   * Asynchronously set times of an open file.
   * @example
   * ```ts
   * import { futimes, openSync } from "node:fs";
   * const fd = openSync("/tmp/file", "r");
   * futimes(fd, new Date(), new Date(), (err) => {});
   * ```
   */
  export function futimes(fd: number, atime: Date | number | string, mtime: Date | number | string, callback: FsCallback): void;
  /**
   * Synchronously flush file data to storage.
   * @example
   * ```ts
   * import { fdatasyncSync, openSync } from "node:fs";
   * fdatasyncSync(openSync("/tmp/file", "r"));
   * ```
   */
  export function fdatasyncSync(fd: number): void;
  /**
   * Asynchronously flush file data to storage.
   * @example
   * ```ts
   * import { fdatasync, openSync } from "node:fs";
   * fdatasync(openSync("/tmp/file", "r"), (err) => {});
   * ```
   */
  export function fdatasync(fd: number, callback: FsCallback): void;
  /**
   * Synchronously change permissions of an open file.
   * @example
   * ```ts
   * import { fchmodSync, openSync } from "node:fs";
   * fchmodSync(openSync("/tmp/file", "r"), 0o644);
   * ```
   */
  export function fchmodSync(fd: number, mode: number | string): void;
  /**
   * Asynchronously change permissions of an open file.
   * @example
   * ```ts
   * import { fchmod, openSync } from "node:fs";
   * fchmod(openSync("/tmp/file", "r"), 0o644, (err) => {});
   * ```
   */
  export function fchmod(fd: number, mode: number | string, callback: FsCallback): void;
  /**
   * Synchronously create a hard link.
   * @example
   * ```ts
   * import { linkSync } from "node:fs";
   * linkSync("/tmp/a.txt", "/tmp/b.txt");
   * ```
   */
  export function linkSync(existingPath: PathInput, newPath: PathInput): void;
  /**
   * Asynchronously create a hard link.
   * @example
   * ```ts
   * import { link } from "node:fs";
   * link("/tmp/a.txt", "/tmp/b.txt", (err) => {});
   * ```
   */
  export function link(existingPath: PathInput, newPath: PathInput, callback: FsCallback): void;
  /**
   * Synchronously return filesystem statistics.
   * @example
   * ```ts
   * import { statfsSync } from "node:fs";
   * const stats = statfsSync("/tmp");
   * console.log(stats.bsize);
   * ```
   */
  export function statfsSync(path: PathInput): StatFs;
  /**
   * Asynchronously return filesystem statistics.
   * @example
   * ```ts
   * import { statfs } from "node:fs";
   * statfs("/tmp", (err, stats) => {});
   * ```
   */
  export function statfs(path: PathInput, callback: FsCallback<StatFs>): void;
  /**
   * Asynchronously return filesystem statistics with options.
   * @example
   * ```ts
   * import { statfs } from "node:fs";
   * statfs("/tmp", {}, (err, stats) => {});
   * ```
   */
  export function statfs(path: PathInput, options: object, callback: FsCallback<StatFs>): void;
  /**
   * Synchronously read into multiple buffers.
   * @example
   * ```ts
   * import { readvSync, openSync } from "node:fs";
   * const buf = new Uint8Array(4);
   * readvSync(openSync("/tmp/file", "r"), [buf], 0);
   * ```
   */
  export function readvSync(fd: number, buffers: ArrayBufferView[], position?: number | bigint | null): number;
  /**
   * Asynchronously read into multiple buffers.
   * @example
   * ```ts
   * import { readv, openSync } from "node:fs";
   * readv(openSync("/tmp/file", "r"), [new Uint8Array(4)], 0, (err, n) => {});
   * ```
   */
  export function readv(fd: number, buffers: ArrayBufferView[], position: number | bigint | null, callback: (err: Error | null, bytesRead: number, buffers: ArrayBufferView[]) => void): void;
  /**
   * Synchronously write multiple buffers.
   * @example
   * ```ts
   * import { writevSync, openSync } from "node:fs";
   * writevSync(openSync("/tmp/file", "w"), [new Uint8Array([1])], 0);
   * ```
   */
  export function writevSync(fd: number, buffers: ArrayBufferView[], position?: number | bigint | null): number;
  /**
   * Asynchronously write multiple buffers.
   * @example
   * ```ts
   * import { writev, openSync } from "node:fs";
   * writev(openSync("/tmp/file", "w"), [new Uint8Array([1])], 0, (err, n) => {});
   * ```
   */
  export function writev(fd: number, buffers: ArrayBufferView[], position: number | bigint | null, callback: (err: Error | null, bytesWritten: number, buffers: ArrayBufferView[]) => void): void;
  /**
   * Test whether a path exists, via callback.
   * @example
   * ```ts
   * import { exists } from "node:fs";
   * exists("/tmp/file", (found) => {});
   * ```
   */
  export function exists(path: PathInput, callback: (exists: boolean) => void): void;
  /**
   * Synchronously open a file as a `Blob`.
   * @example
   * ```ts
   * import { openAsBlobSync } from "node:fs";
   * const blob = openAsBlobSync("/tmp/file");
   * ```
   */
  export function openAsBlobSync(path: PathInput, options?: { type?: string; start?: number; end?: number }): Blob;
  /**
   * Open a file as a `Blob` (promise).
   * @example
   * ```ts
   * import { openAsBlob } from "node:fs";
   * const blob = await openAsBlob("/tmp/file");
   * ```
   */
  export function openAsBlob(path: PathInput, options?: { type?: string; start?: number; end?: number }): Promise<Blob>;
  /**
   * Synchronously create a unique temp file from a prefix.
   * @example
   * ```ts
   * import { mkstempSync } from "node:fs";
   * const fd = mkstempSync("/tmp/tmp-");
   * ```
   */
  export function mkstempSync(prefix: string): { path: string; fd: number };
  /**
   * Asynchronously create a unique temp file from a prefix.
   * @example
   * ```ts
   * import { mkstemp } from "node:fs";
   * mkstemp("/tmp/tmp-", (err, fd) => {});
   * ```
   */
  export function mkstemp(prefix: string, callback: FsCallback<{ path: string; fd: number }>): void;
  /**
   * Synchronously create a disposable temp directory.
   * @example
   * ```ts
   * import { mkdtempDisposableSync } from "node:fs";
   * const dir = mkdtempDisposableSync("/tmp/dir-");
   * ```
   */
  export function mkdtempDisposableSync(prefix: string): { path: string; remove(): void; [Symbol.dispose](): void };
  /**
   * Watch a file for changes by polling.
   * @example
   * ```ts
   * import { watchFile } from "node:fs";
   * const watcher = watchFile("/tmp/file", (curr, prev) => {});
   * ```
   */
  export function watchFile(path: PathInput, options: object | ((curr: Stats, prev: Stats) => void), listener?: (curr: Stats, prev: Stats) => void): StatWatcher;
  /**
   * Stop watching a file with `watchFile`.
   * @example
   * ```ts
   * import { unwatchFile } from "node:fs";
   * unwatchFile("/tmp/file");
   * ```
   */
  export function unwatchFile(path: PathInput, listener?: (curr: Stats, prev: Stats) => void): void;
  /**
   * `StatWatcher` returned by `watchFile`.
   * @example
   * ```ts
   * import { watchFile } from "node:fs";
   * const watcher = watchFile("/tmp/file", () => {});
   * ```
   */
  export class StatWatcher {
    /**
     * Allow the process to exit even while watching.
     * @example
     * ```ts
     * import { watchFile } from "node:fs";
     * watchFile("/tmp/file", () => {}).unref();
     * ```
     */
    unref(): this;
    /**
     * Keep the process alive while watching.
     * @example
     * ```ts
     * import { watchFile } from "node:fs";
     * watchFile("/tmp/file", () => {}).ref();
     * ```
     */
    ref(): this;
    /**
     * Stop watching the file: clear the polling timer, remove the path
     * from the watcher registry, and emit `"stop"`.
     * @example
     * ```ts
     * import { watchFile } from "node:fs";
     * watchFile("/tmp/file", () => {}).stop();
     * ```
     */
    stop(): void;
  }
  /**
   * `Stats` class.
   * @example
   * ```ts
   * import { Stats } from "node:fs";
   * console.log(typeof Stats);
   * ```
   */
  export class Stats {
    readonly size: number;
    readonly mode: number;
    readonly uid: number;
    readonly gid: number;
    readonly dev: number;
    readonly ino: number;
    readonly nlink: number;
    readonly rdev: number;
    readonly blksize: number;
    readonly blocks: number;
    readonly atimeMs: number;
    readonly mtimeMs: number;
    readonly ctimeMs: number;
    readonly birthtimeMs: number;
    readonly atime: Date;
    readonly mtime: Date;
    readonly ctime: Date;
    readonly birthtime: Date;
    /**
     * Return whether the entry is a isFile entry.
     * @example
     * ```ts
     * import { statSync } from "node:fs";
     * console.log(statSync("/tmp").isFile());
     * ```
     */
    isFile(): boolean;
    /**
     * Return whether the entry is a isDirectory entry.
     * @example
     * ```ts
     * import { statSync } from "node:fs";
     * console.log(statSync("/tmp").isFile());
     * ```
     */
    isDirectory(): boolean;
    /**
     * Return whether the entry is a isSymbolicLink entry.
     * @example
     * ```ts
     * import { statSync } from "node:fs";
     * console.log(statSync("/tmp").isFile());
     * ```
     */
    isSymbolicLink(): boolean;
    /**
     * Return whether the entry is a isFIFO entry.
     * @example
     * ```ts
     * import { statSync } from "node:fs";
     * console.log(statSync("/tmp").isFile());
     * ```
     */
    isFIFO(): boolean;
    /**
     * Return whether the entry is a isSocket entry.
     * @example
     * ```ts
     * import { statSync } from "node:fs";
     * console.log(statSync("/tmp").isFile());
     * ```
     */
    isSocket(): boolean;
    /**
     * Return whether the entry is a isBlockDevice entry.
     * @example
     * ```ts
     * import { statSync } from "node:fs";
     * console.log(statSync("/tmp").isFile());
     * ```
     */
    isBlockDevice(): boolean;
    /**
     * Return whether the entry is a isCharacterDevice entry.
     * @example
     * ```ts
     * import { statSync } from "node:fs";
     * console.log(statSync("/tmp").isFile());
     * ```
     */
    isCharacterDevice(): boolean;
  }
  /**
   * `StatFs` class.
   * @example
   * ```ts
   * import { StatFs } from "node:fs";
   * console.log(typeof StatFs);
   * ```
   */
  export class StatFs {
    readonly type: number;
    readonly bsize: number;
    readonly frsize: number;
    readonly blocks: number;
    readonly bfree: number;
    readonly bavail: number;
    readonly files: number;
    readonly ffree: number;
  }
  /**
   * `Dir` returned by `opendirSync`/`opendir`.
   * @example
   * ```ts
   * import { opendirSync } from "node:fs";
   * const dir = opendirSync("/tmp");
   * ```
   */
  export class Dir {
    readonly path: string;
    /**
     * Synchronously read the next directory entry.
     * @example
     * ```ts
     * import { opendirSync } from "node:fs";
     * const dir = opendirSync("/tmp");
     * console.log(dir.readSync()?.name);
     * ```
     */
    readSync(): Dirent | null;
    /**
     * Asynchronously read the next directory entry.
     * @example
     * ```ts
     * import { opendirSync } from "node:fs";
     * const dir = opendirSync("/tmp");
     * const entry = await dir.read();
     * ```
     */
    read(callback?: (err: Error | null, dirent: Dirent | null) => void): Promise<Dirent | null> | void;
    /**
     * Synchronously close the directory.
     * @example
     * ```ts
     * import { opendirSync } from "node:fs";
     * opendirSync("/tmp").closeSync();
     * ```
     */
    closeSync(): void;
    /**
     * Asynchronously close the directory.
     * @example
     * ```ts
     * import { opendirSync } from "node:fs";
     * await opendirSync("/tmp").close();
     * ```
     */
    close(): Promise<void>;
    /**
     * Iterate directory entries asynchronously.
     * @example
     * ```ts
     * import { opendirSync } from "node:fs";
     * for await (const entry of opendirSync("/tmp")) {}
     * ```
     */
    [Symbol.asyncIterator](): AsyncIterator<Dirent>;
  }
  /**
   * Synchronously open a directory for iteration.
   * @example
   * ```ts
   * import { opendirSync } from "node:fs";
   * const dir = opendirSync("/tmp");
   * ```
   */
  export function opendirSync(path: PathInput, options?: { encoding?: string | null }): Dir;
  /**
   * Asynchronously open a directory for iteration.
   * @example
   * ```ts
   * import { opendir } from "node:fs";
   * opendir("/tmp", (err, dir) => {});
   * ```
   */
  export function opendir(path: PathInput, callback: FsCallback<Dir>): void;
  /**
   * Asynchronously open a directory with options.
   * @example
   * ```ts
   * import { opendir } from "node:fs";
   * opendir("/tmp", {}, (err, dir) => {});
   * ```
   */
  export function opendir(path: PathInput, options: object, callback: FsCallback<Dir>): void;
  /**
   * Synchronously match filesystem paths against a glob pattern.
   * @example
   * ```ts
   * import { globSync } from "node:fs";
   * const files = globSync("/tmp/*.txt");
   * ```
   */
  export function globSync(pattern: string | string[], options: { cwd?: string | URL; withFileTypes: true; exclude?: string[] | ((entry: string | Dirent) => boolean) }): Dirent[];
  export function globSync(pattern: string | string[], options?: { cwd?: string | URL; withFileTypes?: boolean; exclude?: string[] | ((entry: string | Dirent) => boolean) }): string[];
  /**
   * Match filesystem paths against a glob pattern (callback form).
   * @example
   * ```ts
   * import { glob } from "node:fs";
   * glob("/tmp/*.txt", (err, files) => {});
   * ```
   */
  export function glob(pattern: string | string[], callback: FsCallback<string[]>): void;
  export function glob(pattern: string | string[], options: { cwd?: string | URL; withFileTypes?: boolean; exclude?: string[] | ((entry: string | Dirent) => boolean) }, callback: FsCallback<string[]>): void;
  /**
   * `ReadStream` class.
   * @example
   * ```ts
   * import { ReadStream } from "node:fs";
   * console.log(typeof ReadStream);
   * ```
   */
  export class ReadStream {
  }
  /**
   * `WriteStream` class.
   * @example
   * ```ts
   * import { WriteStream } from "node:fs";
   * console.log(typeof WriteStream);
   * ```
   */
  export class WriteStream {
  }
  /**
   * `FileReadStream` class.
   * @example
   * ```ts
   * import { FileReadStream } from "node:fs";
   * console.log(typeof FileReadStream);
   * ```
   */
  export class FileReadStream {
  }
  /**
   * `FileWriteStream` class.
   * @example
   * ```ts
   * import { FileWriteStream } from "node:fs";
   * console.log(typeof FileWriteStream);
   * ```
   */
  export class FileWriteStream {
  }
  /**
   * `FSWatcher` returned by `watch`.
   * @example
   * ```ts
   * import { watch } from "node:fs";
   * const watcher = watch("/tmp/file", () => {});
   * ```
   */
  export class FSWatcher {
    /**
     * Close the watcher.
     * @example
     * ```ts
     * import { watch } from "node:fs";
     * watch("/tmp/file", () => {}).close();
     * ```
     */
    close(): void;
    /**
     * Keep the process alive while watching.
     * @example
     * ```ts
     * import { watch } from "node:fs";
     * watch("/tmp/file", () => {}).ref();
     * ```
     */
    ref(): this;
    /**
     * Allow the process to exit while watching.
     * @example
     * ```ts
     * import { watch } from "node:fs";
     * watch("/tmp/file", () => {}).unref();
     * ```
     */
    unref(): this;
  }
  /**
   * Default export object providing all `node:fs` functions, `constants`, and `promises`.
   *
   * @since 0.0.0-alpha.0
   */
  export default _default;
}
